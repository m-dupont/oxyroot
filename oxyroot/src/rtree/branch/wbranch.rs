use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{MarshallerKind, RVersioner};
use crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type;
use crate::rdict::streamers::make_streamer_for_marshaler_type;
use crate::rtree::basket::Basket;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, LeafElement, TLeaf};
use crate::rtree::tree::WriterTree;
use crate::rtree::wbasket::{BasketBytesWritten, WBasket};
use crate::{Branch, Marshaler, Named, Object, RootFile, rvers};
use log::trace;
use std::fmt::Debug;

/// Type-erased iterator of marshalable items for a single branch.
///
/// The underlying iterator and item type are erased **once per branch** when the
/// branch is created (see [WBranch::new]), instead of boxing every entry into a
/// boxed trait object. [marshal_next](MarshalerIter::marshal_next) pulls the next
/// item from the iterator on the stack and marshals it directly into `w` through the
/// branch's [Leaf] (preserving the `TLeafC`/`TLeafElement` bookkeeping of
/// `Leaf::write_to_buffer`), returning the number of bytes written, or `Ok(None)`
/// when the underlying iterator is exhausted.
pub(crate) trait MarshalerIter {
    fn marshal_next(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
    ) -> crate::rbytes::Result<Option<i64>>;
}

/// Adapter erasing the item type of a typed iterator of [Marshaler] items.
///
/// The item is pulled on the stack and written through `leaf` without any
/// per-entry heap allocation.
struct TypedMarshalerIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    iter: I,
}

impl<I> MarshalerIter for TypedMarshalerIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    fn marshal_next(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
    ) -> crate::rbytes::Result<Option<i64>> {
        let Some(item) = self.iter.next() else {
            return Ok(None);
        };
        let n = leaf.write_to_buffer(w, &item)?;
        Ok(Some(n))
    }
}

/// Placeholder item iterator of a split child branch (Lot 7a): a split child
/// is driven field by field through [`WBranch::write_split_field`], never
/// through [`marshal_next`](MarshalerIter::marshal_next). Pulling it is a
/// programming error, so it panics instead of silently writing nothing.
struct NeverMarshalerIter;

impl MarshalerIter for NeverMarshalerIter {
    fn marshal_next(
        &mut self,
        _w: &mut WBuffer,
        _leaf: &mut Leaf,
    ) -> crate::rbytes::Result<Option<i64>> {
        panic!(
            "internal error: a split child branch must be driven through \
             WBranch::write_split_field, not MarshalerIter::marshal_next"
        )
    }
}

/// Placeholder item iterator of a split parent while its type-erased field
/// iterator is temporarily swapped out of [`WSplitBranch`] (see
/// [`WSplitBranch::write`]). Pulling it is a programming error, so it panics
/// instead of silently writing nothing.
struct NeverSplitFieldIter;

impl SplitFieldIter for NeverSplitFieldIter {
    fn fill_next(
        &mut self,
        _split: &WSplitBranch<'_>,
        _file: &mut RootFile,
        _seek_pdir: i64,
        _children: &mut [SplitChild<'_>],
    ) -> crate::riofs::Result<Option<i32>> {
        panic!(
            "internal error: a split parent branch must be driven through \
             its type-erased field iterator, not the placeholder iterator"
        )
    }
}

pub struct WBranch<'a> {
    branch: Branch,
    iterator: Box<dyn MarshalerIter + 'a>,
    basket: Option<WBasket>,
    /// Deferred `rdict` error captured at branch creation when the
    /// `TStreamerInfo` builder rejects the branch type's `Marshaler`
    /// metadata (unsupported field type, array length overflow, ...).
    /// `WriterTree::new_branch` keeps its infallible `-> ()` signature, so
    /// the error surfaces on the first `write` / `flush` instead of
    /// panicking at construction time.
    init_error: Option<crate::rdict::Error>,
}

impl WBranch<'_> {
    pub fn branch(&self) -> &Branch {
        &self.branch
    }

    /// Mutable access to the [`TBranchElement`] backing this branch, or
    /// `None` when it is a plain [`TBranch`] (Lot 7c-2 split `Vec<Inner>`
    /// writing): every split child of a custom struct is a `TBranchElement`,
    /// so the split writer syncs the ROOT `fMaximum` of a `kSTLNode` /
    /// `kSTLMemberNode` column through this accessor.
    pub(crate) fn branch_mut_element(&mut self) -> Option<&mut TBranchElement> {
        self.branch.tbranch_element_mut()
    }
}

impl Debug for WBranch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let b = self.basket.as_ref().map(|b| &b.basket);
        f.debug_struct("WBranch")
            .field("branch", &self.branch)
            .field("wbasket", &b)
            .finish()
    }
}

impl<'a> WBranch<'a> {
    pub(crate) fn new<U>(
        name: &str,
        it: impl Iterator<Item = U> + 'a,
        tree: &mut WriterTree<'a>,
    ) -> Self
    where
        U: Marshaler + 'a,
    {
        Self::new_with_basket_size(name, it, tree, tree.basket_size())
    }

    /// Create a branch with an explicit basket size (in bytes), overriding the
    /// tree's default basket size for this branch only. Values below ROOT
    /// 6.32.24's minimum ([`MIN_BASKET_SIZE`](crate::rtree::branch::tbranch::MIN_BASKET_SIZE))
    /// are clamped up via [`clamp_basket_size`].
    pub(crate) fn new_with_basket_size<U>(
        name: &str,
        it: impl Iterator<Item = U> + 'a,
        tree: &mut WriterTree<'a>,
        basket_size: i32,
    ) -> Self
    where
        U: Marshaler + 'a,
    {
        trace!(";WBranch.new.name:{:?}", name);
        trace!(";WBranch.new.code:{:?}", U::root_code());

        let mut tbanch = TBranch::new(name.to_string());

        tbanch.iobits = tree.iobits();
        // branch.compress = f.compression();
        tbanch.basket_size = clamp_basket_size(basket_size);
        tbanch.max_baskets = DEFAULT_MAX_BASKETS;
        tbanch.basket_entry.push(0);

        tbanch.named.title = format!("{}/{}", name, U::root_code());

        // Lot H5: leaf construction is fallible (`Leaf::try_new`); on failure
        // the error is deferred through `init_error` (first error wins: an
        // error already set by the streamer builders below is never
        // overwritten) and `tbanch.leaves` keeps a `TLeaf::default()`
        // placeholder so its state stays coherent — `write`/`flush` surface
        // `init_error` immediately, so the placeholder is never marshalled.
        let mut init_error: Option<crate::rdict::Error> = None;
        let leaf = match Leaf::try_new::<U>(&tbanch) {
            Ok(leaf) => leaf,
            Err(e) => {
                init_error.get_or_insert(e);
                Leaf::Base(TLeaf::default())
            }
        };
        trace!("WBranch.new.leaf:{:?}", leaf);
        trace!(";WBranch.new.title:{:?}", tbanch.named.title);

        let branch = match U::kind() {
            MarshallerKind::Primitive => Branch::Base(tbanch),

            MarshallerKind::Slice { .. } => {
                tbanch.entry_offset_len = 1000;
                let class_name = U::class_name();
                trace!(";WBranch.new.class_name:{:?}", U::class_name());
                match make_streamer_for_marshaler_type::<U>() {
                    Ok(streamer) => {
                        tree.add_streamer(streamer);
                        let branch = TBranchElement::new(class_name, tbanch);
                        Branch::Element(branch)
                    }
                    Err(e) => {
                        // Defer the error to write/flush: keep an infallible
                        // `new_branch` signature with a placeholder branch.
                        // First error wins (never overwrite a leaf-construction
                        // error already recorded).
                        init_error.get_or_insert(e);
                        Branch::Base(tbanch)
                    }
                }
            }
            MarshallerKind::String => {
                tbanch.entry_offset_len = 1000;
                Branch::Base(tbanch)
            }
            MarshallerKind::Struct { .. } => {
                tbanch.entry_offset_len = 1000;
                let class_name = U::class_name();
                trace!(";WBranch.new.struct.class_name:{:?}", class_name);
                // Lot 6a: a struct type may carry nested struct fields; the
                // tree needs one `TStreamerInfo` per struct level (root +
                // every nested level, deduplicated by class name in
                // first-encounter depth-first order). The root record is
                // the one the branch carries its class metadata from.
                match make_all_streamer_infos_for_marshaler_type::<U>() {
                    Ok(all) => {
                        let streamer = all[0].clone();
                        for si in &all {
                            tree.add_streamer(si.clone());
                        }

                        // ROOT writes the branch class checksum and class
                        // version on the branch itself
                        // (`TBranchElement::SetObject`,
                        // `tree/tree/src/TBranchElement.cxx`): an unsplit
                        // struct branch carries the `TStreamerInfo`
                        // checksum/class version so ROOT can verify the
                        // branch against the streamer info when reading the
                        // file back.
                        let (chksum, clsver) = (streamer.chksum(), streamer.clsver());
                        let mut branch = TBranchElement::new(class_name, tbanch);
                        branch.set_class_metadata(chksum, clsver as i16);

                        Branch::Element(branch)
                    }
                    Err(e) => {
                        // Defer the error to write/flush (see the Slice arm).
                        // First error wins (never overwrite a
                        // leaf-construction error already recorded).
                        init_error.get_or_insert(e);
                        Branch::Base(tbanch)
                    }
                }
            }
            MarshallerKind::Array { .. } => Branch::Base(tbanch),
        };

        trace!(";WBranch.new.rust_type_to_kind:{:?}", U::kind());

        let mut branch = Self {
            branch,
            iterator: Box::new(TypedMarshalerIter { iter: it }),
            basket: None,
            init_error,
        };
        // branch.basket = Some(branch.create_new_basket(tree, None));
        branch.branch.tbranch_mut().leaves.push(leaf);
        trace!("WBranch.new.branch:{:?}", branch);
        branch
    }

    pub fn write(
        &mut self,
        tree: &WriterTree<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<Option<i32>> {
        // Surface a deferred streamer-builder error captured at branch
        // creation (see `init_error`): `WriterTree::write` maps it to
        // `crate::Error::Format`.
        if let Some(err) = self.init_error.take() {
            return Err(crate::riofs::Error::Rdict(err));
        }
        // trace!(";WBranch.write.call:{:?}", true);
        let basket = match &mut self.basket {
            None => {
                self.basket = Some(self.create_new_basket(tree, file, seek_pdir));
                self.basket.as_mut().unwrap() // safe because we juste created it
            }
            Some(b) => b,
        };

        let ident = format!("{}.a{}", self.branch.name(), self.branch.tbranch().entries);
        let tbranch = self.branch.tbranch_mut();

        // Pull the next item through the leaf first (it may return None). The
        // basket offset bookkeeping then uses the buffer size captured right
        // before the item bytes were written; `n` is the byte delta reported by
        // the leaf, identical to sz_new - sz_old.
        assert_eq!(tbranch.leaves.len(), 1);
        let sz_old = basket.wbuf.len();
        let ret = match self
            .iterator
            .marshal_next(&mut basket.wbuf, &mut tbranch.leaves[0])?
        {
            Some(n) => {
                // trace!(";WBranch.write.{ident}.item:{:?}", n);
                // self.branch.write(item);
                tbranch.entries += 1;
                tbranch.entry_number += 1;

                basket.update(sz_old as i64)?;

                let n = n as i32;
                if n > basket.basket.nev_size {
                    basket.basket.nev_size = n;
                }

                let sz_new = basket.wbuf.len();
                trace!(";WBranch.write.{ident}.sz_new:{:?}", sz_new);

                if sz_new + n as usize >= tbranch.basket_size as usize {
                    self.flush(file)?;
                    self.basket = Some(self.create_new_basket(tree, file, seek_pdir));
                }

                Some(n)
            }
            None => None,
        };
        Ok(ret)
    }

    /// Create a child branch writer for a split columnar branch (Lot 7a): the
    /// `TBranchElement` is already built (with its single leaf) by the caller
    /// ([`WSplitBranch::new`]); this writer only carries the basket machinery.
    /// The branch has no type-erased item iterator: entries are pushed field
    /// by field through [`write_split_field`](#method.write_split_field) by the
    /// split parent.
    pub(crate) fn new_split_child(branch: Branch) -> Self {
        Self {
            branch,
            iterator: Box::new(NeverMarshalerIter),
            basket: None,
            init_error: None,
        }
    }

    /// Write the field addressed by the declaration index `path` of one
    /// struct item into this split child branch's current basket (creating
    /// it on demand), mirroring [`write`](#method.write) bookkeeping
    /// (entries, entry_number, basket offsets, basket_size overflow flush).
    /// The field bytes come from
    /// [`Marshaler::marshal_field_path`](crate::Marshaler::marshal_field_path)
    /// (Lot 7c-1 recursive split writing: `path` addresses a leaf field at
    /// arbitrary nesting depth, a single-element path `&[idx]` marshaling an
    /// unsplit nested-struct leaf or `[Inner; N]` array through the same
    /// class-buffer framing `marshal_field` would write).
    ///
    /// `split` provides the tree name and `seek_pdir` baked into the child
    /// basket keys; the basket key version is bumped for big files by
    /// `Key::new_key_for_basket_internal` itself.
    pub(crate) fn write_split_field_path<T>(
        &mut self,
        path: &[usize],
        item: &T,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32>
    where
        T: Marshaler + Sized,
    {
        if self.basket.is_none() {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.basket = Some(self.create_new_basket_with_key(key, offset_len));
        }

        let sz_old = self.basket.as_ref().unwrap().wbuf.len();
        let n = item
            .marshal_field_path(path, &mut self.basket.as_mut().unwrap().wbuf)
            .map_err(crate::riofs::Error::Rbytes)? as i32;

        self.basket.as_mut().unwrap().update(sz_old as i64)?;
        self.finish_split_field_write(n, split, file, seek_pdir)
    }

    /// Write the `kSTLNode` element-count entry of a split `Vec<Inner>`
    /// column (Lot 7c-2): the bare big-endian `i32` element count of this
    /// entry, through the same split-child basket machinery as
    /// [`write_split_field_path`](#method.write_split_field_path).
    ///
    /// `count` is the element count the caller already marshaled for its
    /// `fMaximum` bookkeeping, so the value written and the maximum tracked
    /// come from a single source of truth.
    pub(crate) fn write_split_stl_len(
        &mut self,
        count: usize,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        if self.basket.is_none() {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.basket = Some(self.create_new_basket_with_key(key, offset_len));
        }

        let sz_old = self.basket.as_ref().unwrap().wbuf.len();
        let (_n_elems, written) = self
            .basket
            .as_mut()
            .unwrap()
            .wbuf
            .write_stl_vec_len(count)
            .map_err(crate::riofs::Error::Rbytes)?;

        self.basket.as_mut().unwrap().update(sz_old as i64)?;
        self.finish_split_field_write(written as i32, split, file, seek_pdir)
    }

    /// Write one `kSTLMemberNode` column entry of a split `Vec<Inner>`
    /// column (Lot 7c-2): the values of a single element field across the
    /// WHOLE entry's vector, marshaled by
    /// [`Marshaler::marshal_vec_element_field`](crate::Marshaler::marshal_vec_element_field).
    ///
    /// A primitive or `[T; N]`-of-primitives column writes ZERO bytes when the
    /// vector is empty; a `String` column always writes its
    /// `TStreamerSTLstring` header. Either way the entry offset is recorded
    /// and the entry counters bumped, so a 0-byte entry stays readable through
    /// the basket offset table (`entry_offset_len = 1000` on every split
    /// column).
    pub(crate) fn write_split_stl_member<T>(
        &mut self,
        vec_path: &[usize],
        item: &T,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32>
    where
        T: Marshaler + Sized,
    {
        if self.basket.is_none() {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.basket = Some(self.create_new_basket_with_key(key, offset_len));
        }

        let sz_old = self.basket.as_ref().unwrap().wbuf.len();
        let n = item
            .marshal_vec_element_field(
                vec_path,
                self.split_member_idx(),
                &mut self.basket.as_mut().unwrap().wbuf,
            )
            .map_err(crate::riofs::Error::Rbytes)? as i32;

        self.basket.as_mut().unwrap().update(sz_old as i64)?;
        self.finish_split_field_write(n, split, file, seek_pdir)
    }

    /// The element-struct field index of a `kSTLMemberNode` column, read from
    /// the branch's own ROOT `fID` (Lot 7c-2): the split writer sets it to
    /// the 0-based field index of the element field inside the element
    /// struct, which is exactly the index
    /// [`Marshaler::marshal_slice_field`](crate::Marshaler::marshal_slice_field)
    /// expects.
    fn split_member_idx(&self) -> usize {
        self.branch
            .tbranch_element()
            .map(|el| el.element_id())
            .unwrap_or(0) as usize
    }

    /// Post-write bookkeeping of [`write_split_field_path`]: entry counters,
    /// the `fNevBufSize` clobber gate (`entry_offset_len == 0`, Lot 7b) and
    /// the ROOT-faithful basket overflow flush policy.
    fn finish_split_field_write(
        &mut self,
        n: i32,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        let tbranch = self.branch.tbranch_mut();
        tbranch.entries += 1;
        tbranch.entry_number += 1;

        // Basket header `fNevBufSize` (Lot 7b): for a primitive split child
        // (`entry_offset_len == 0`, no offset table) ROOT's reader strides the
        // basket payload by `fNevBufSize` (`TBasket::GetEntryPointer`,
        // `tree/tree/src/TBasket.cxx`: `offset = fKeylen + entry*fNevBufSize`),
        // so `fNevBufSize` must carry the fixed per-entry byte size — the
        // maximum entry size, exactly the pre-Lot-7b clobber (verified against
        // the ROOT 6.40.06 reference: a split `int` child basket is written
        // with `fNevBufSize = 4`). For a variable-length child
        // (`entry_offset_len > 0`: String / `Vec<T>`) ROOT keeps
        // `fNevBufSize` equal to the branch `fEntryOffsetLen` (`TBasket.cxx`
        // ctor `fNevBufSize(branch->GetEntryOffsetLen())`) and reads entries
        // through the offset table instead, so the clobber must NOT run there
        // (it would corrupt the header and let a >1000-entry basket index the
        // offset table out of bounds).
        if self.branch.tbranch().entry_offset_len == 0 {
            let nev_size = self.basket.as_ref().unwrap().basket.nev_size;
            if n > nev_size {
                self.basket.as_mut().unwrap().basket.nev_size = n;
            }
        }

        // Basket overflow (Lot 7b, ROOT-faithful policy): flush the current
        // basket when the next entry could overflow it, exactly like ROOT's
        // `TBranch::FillImpl` (`tree/tree/src/TBranch.cxx`):
        //
        // ```text
        // nsize  = entry_offset_len ? nevbuf * 4 : 0
        // flush  = lnew + 2 * nsize + nbytes >= fBasketSize
        // ```
        //
        // where `lnew` is the buffered size after this entry (`sz_new`) and
        // `nbytes` the just-written entry (`n`). The `2 * nsize` term accounts
        // for the `nevbuf + 1` offset table written at the end of the basket
        // buffer (`TBasket::WriteBuffer`), so the offset table never spills
        // past the basket size. A single entry larger than `basket_size` is
        // NOT split mid-entry (ROOT cannot either: the basket buffer grows
        // past `fBasketSize` and the basket flushes with the next entry).
        // `nev_buf` is small (bounded by `fEntryOffsetLen` growth), so the
        // i32 -> usize conversion is exact.
        let offset_term = 2 * (4 * self.basket.as_ref().unwrap().basket.nev_buf) as usize;
        let sz_new = self.basket.as_ref().unwrap().wbuf.len();
        if sz_new + offset_term + (n as usize) >= self.branch.tbranch().basket_size as usize {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.flush(file)?;
            self.basket = Some(self.create_new_basket_with_key(key, offset_len));
        }

        Ok(n)
    }

    /// Build the basket key of the next split child basket (child branch
    /// name, tree name, `"TBasket"` class, cycle); the key version is bumped
    /// for big files by `Key::new_key_for_basket_internal` itself.
    fn split_child_basket_key(
        &self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Key {
        let cycle = self.branch.tbranch().write_basket as i16 + 1;
        crate::riofs::Key::new_key_for_basket_internal(
            self.branch.name().to_string(),
            split.tree_name.clone(),
            "TBasket".to_string(),
            cycle,
            file,
            seek_pdir,
        )
    }

    /// Flush the current basket of a split child branch at tree close: writes
    /// the basket to the file only when it holds at least one entry (a child
    /// branch whose iterator was never pulled keeps its never-flushed basket,
    /// mirroring the unsplit [`flush`](#method.flush) empty-basket skip).
    pub(crate) fn flush_split_child(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        if self
            .basket
            .as_ref()
            .map(|b| b.basket.nev_buf == 0)
            .unwrap_or(true)
        {
            trace!(";WBranch.flush_split_child.skip_empty:{:?}", true);
            return Ok(());
        }
        self.flush(file)
    }

    fn create_new_basket(
        &mut self,
        tree: &WriterTree<'_>,
        f: &RootFile,
        seek_pdir: i64,
    ) -> WBasket {
        trace!(";WBranch.create_new_basket.call:{:?}", true);
        trace!(
            ";WBranch.create_new_basket.b.write_basket:{:?}",
            self.branch.tbranch_mut().write_basket
        );
        let cycle = self.branch.tbranch_mut().write_basket as i16 + 1;
        let basket_size = self.branch.tbranch_mut().basket_size;
        let offset_len = self.branch.tbranch_mut().entry_offset_len;
        let basket = Basket::new_from_branch(
            &self.branch,
            cycle,
            basket_size,
            offset_len,
            tree,
            f,
            seek_pdir,
        );
        self.register_new_basket(&basket);
        trace!(";WBranch.create_new_basket.basket:{:?}", basket);
        WBasket::new(basket)
    }

    /// Create a new basket for this branch with a prebuilt basket key.
    ///
    /// The key is built by the caller (the split writer, [`WSplitBranch`])
    /// because a split child branch shares the tree's `seek_pdir` context
    /// while the [`create_new_basket`](#method.create_new_basket) path takes
    /// it from the tree/file pair.
    pub(crate) fn create_new_basket_with_key(
        &mut self,
        key: crate::riofs::Key,
        offset_len: i32,
    ) -> WBasket {
        let basket_size = self.branch.tbranch_mut().basket_size;
        let basket = Basket::new_from_key(&self.branch, key, basket_size, offset_len);
        self.register_new_basket(&basket);
        WBasket::new(basket)
    }

    /// `max_baskets` bookkeeping of a freshly created basket (shared by the
    /// tree/file and prebuilt-key creation paths).
    fn register_new_basket(&mut self, basket: &Basket) {
        trace!(";WBranch.create_new_basket.basket:{:?}", basket);
        let n = self.branch.tbranch_mut().write_basket;
        if n > self.branch.tbranch_mut().max_baskets {
            self.branch.tbranch_mut().max_baskets = n;
        }
        trace!(
            ";WBranch.create_new_basket.b.max_baskets:{:?}",
            self.branch.tbranch_mut().max_baskets
        );
    }

    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        // Surface a deferred streamer-builder error captured at branch
        // creation (see `init_error`), same as in `write`.
        if let Some(err) = self.init_error.take() {
            return Err(crate::riofs::Error::Rdict(err));
        }
        trace!(";WBranch.flush.call:{:?}", true);
        let basket = self.basket.as_mut().unwrap();

        // Skip a spurious empty trailing basket: when the final entry of the
        // iterator triggers the mid-write flush in `WBranch::write`, a fresh
        // empty `WBasket` is allocated and the iterator is then exhausted
        // before anything is buffered in it. Writing it would append a basket
        // with 0 entries (and, for `Slice`/`String` branches whose `offsets`
        // are pre-sized to `entry_offset_len`, a bogus `nev_buf + 1` offset
        // table). ROOT's own writer never persists such a basket, so skip it.
        // The `write_basket > 0` condition keeps a branch with zero entries
        // (whose only basket has never been flushed) behaving exactly as
        // before.
        if basket.basket.nev_buf == 0 && self.branch.tbranch().write_basket > 0 {
            trace!(";WBranch.flush.skip_empty_trailing_basket:{:?}", true);
            return Ok(());
        }

        let b = basket.write_to_file(file)?;
        trace!(";WBranch.flush.basket_bytes_writter:{:?}", b);
        let BasketBytesWritten {
            tot_bytes,
            zip_bytes,
        } = b;
        self.branch.tbranch_mut().tot_bytes += tot_bytes;
        self.branch.tbranch_mut().zip_bytes += zip_bytes;

        self.branch
            .tbranch_mut()
            .basket_bytes
            .push(basket.basket.key().n_bytes());

        let n = self.branch.tbranch_mut().entries();
        self.branch.tbranch_mut().basket_entry.push(n);
        self.branch
            .tbranch_mut()
            .basket_seek
            .push(basket.basket.key().seek_key());

        trace!(
            ";WBranch.flush.basket_bytes:{:?}",
            self.branch.tbranch_mut().basket_bytes
        );

        trace!(
            ";WBranch.flush.basket_entry:{:?}",
            self.branch.tbranch_mut().basket_entry
        );

        trace!(
            ";WBranch.flush.basket_seek:{:?}",
            self.branch.tbranch_mut().basket_seek
        );

        self.branch.tbranch_mut().write_basket += 1;

        // ROOT-faithful `fEntryOffsetLen` shrink (Lot 7c-1): after a basket
        // write, `TBranch::WriteBasketImpl` (`tree/tree/src/TBranch.cxx`)
        // shrinks `fEntryOffsetLen` when the offset table is larger than the
        // basket actually filled (`fEntryOffsetLen > 10 && 4 * fNevBuf <
        // fEntryOffsetLen` -> `fEntryOffsetLen = fNevBuf < 3 ? 10 : 4 *
        // fNevBuf`), so a small basket does not advertise a 1000-entry
        // offset table on the branch (probe: `pair[2]` and the String leaves
        // carry `fEntryOffsetLen = 12` for a 3-entry basket). The basket's
        // own header keeps its written `fNevBufSize` (ROOT never rewrites
        // it), so the reader still uses the offset table of the basket that
        // was actually written.
        let tbranch = self.branch.tbranch_mut();
        if tbranch.entry_offset_len > 10 && 4 * basket.basket.nev_buf < tbranch.entry_offset_len {
            tbranch.entry_offset_len = if basket.basket.nev_buf < 3 {
                10
            } else {
                4 * basket.basket.nev_buf
            };
        }
        Ok(())
    }
}

impl Marshaler for WBranch<'_> {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let _len = w.len().saturating_sub(1);
        trace!(";WBranch.marshal.buf.pos:{:?}", w.pos());
        match &self.branch {
            Branch::Base(tb) => tb.marshal(w),
            Branch::Element(te) => te.marshal(w),
        }

        // todo!()
    }
}

impl Object for WBranch<'_> {
    fn class(&self) -> &'_ str {
        self.branch.class()
    }
}

impl Named for WBranch<'_> {
    fn name(&self) -> &'_ str {
        self.branch.name()
    }
}

impl RVersioner for WBranch<'_> {
    fn rversion(&self) -> i16 {
        rvers::BRANCH
    }
}

// ---------------------------------------------------------------------------
// Lot 7a: split (columnar) writing of flat custom structs
// ---------------------------------------------------------------------------

/// A branch entry of [`WriterTree`]: either an unsplit [`WBranch`] or a split
/// columnar parent with one child branch per struct field (Lot 7a, see
/// [`WriterTree::new_branch_with_split`]).
pub(crate) enum WBranchOrSplit<'a> {
    /// Unsplit branch (the classic [`WBranch`] path, `split_level = 0`).
    /// Boxed to keep the enum size small (`clippy::large_enum_variant`).
    Unsplit(Box<WBranch<'a>>),
    /// Split parent branch (`fSplitLevel >= 1`): one `TBranchElement` parent
    /// holding one child `TBranchElement` + `TLeafElement` per struct field,
    /// each child with its own baskets. Boxed to keep the enum size close to
    /// the unsplit variant (`clippy::large_enum_variant`).
    Split(Box<WSplitBranch<'a>>),
}

impl<'a> WBranchOrSplit<'a> {
    pub(crate) fn branch(&self) -> &Branch {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.branch(),
            WBranchOrSplit::Split(ws) => ws.branch(),
        }
    }

    /// Borrow the writer side of the branch entry (unsplit [`WBranch`] or the
    /// split parent's children), used by the tree writer loop to pull entries.
    /// The returned borrow is typed `&mut WBranchOrSplit<'a>` (not an object
    /// reference) so the object lifetime and the `'a` item lifetime of the
    /// tree stay distinct.
    pub(crate) fn writer_mut(&mut self) -> &mut WBranchOrSplit<'a> {
        self
    }

    /// Collect the child leaves of a split parent branch with the `RefKey::Ptr`
    /// addresses used when serializing the child branches (Lot 7a split
    /// writing): the `TTree::fLeaves` array must carry every child leaf at the
    /// same address as the child branch's own `fLeaves` entry, so ROOT's
    /// reference table deduplicates them. Unsplit branches contribute nothing.
    pub(crate) fn collect_split_child_leaves(&self) -> Vec<(&Leaf, RefKey)> {
        match self {
            WBranchOrSplit::Unsplit(_) => Vec::new(),
            WBranchOrSplit::Split(ws) => ws.child_leaf_addresses(),
        }
    }

    /// Write one entry (pull the next item of every branch iterator into the
    /// current baskets); returns `Ok(None)` when every iterator is exhausted.
    pub(crate) fn write(
        &mut self,
        tree: &mut WriterTree<'a>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<Option<i32>> {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.write(tree, file, seek_pdir),
            WBranchOrSplit::Split(ws) => ws.write(tree, file, seek_pdir),
        }
    }

    /// Flush the current basket(s) at tree close.
    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        match self {
            WBranchOrSplit::Unsplit(wb) => wb.flush(file),
            WBranchOrSplit::Split(ws) => ws.flush_children(file),
        }
    }
}

/// Split (columnar) writer of a flat custom struct (Lot 7a): a parent
/// `TBranchElement` carrying one placeholder leaf plus one child
/// `TBranchElement` + `TLeafElement` per struct field, each child with its own
/// baskets.
///
/// The emitted hierarchy matches ROOT's own split writing exactly (verified
/// against the ROOT 6.40.06 probe of a split `FlatEvt` struct):
///
/// * parent `TBranchElement`: `fID = -2`, `fType = 0`, `fStreamerType = -1`,
///   `fSplitLevel = split_level`, `fEntryOffsetLen = 1000`, `fWriteBasket = 0`
///   (the parent never fills its own basket), `fBranches` = the child branches,
///   one placeholder parent leaf (`fLen = 1`, `fLenType = 0`, `fID = -2`,
///   `fLeafType = -1`), and the `TStreamerInfo` checksum/class version of the
///   struct class;
/// * each child `TBranchElement`: `fID = field index`, `fType = 0`,
///   `fStreamerType = TStreamerElement::GetType()` (the streamer element type
///   code, e.g. 3 `kInt`, 25 `kOffsetL + kFloat` for `float[N]`),
///   `fParentName = <struct class name>`, `fSplitLevel = 0`, its own baskets
///   and its own `TLeafElement` (`fID = field index`, `fLen` = field length,
///   `fLenType` = element type code, `fIsUnsigned` for unsigned types);
/// * child branch names follow ROOT's `Unroll` convention: bare field names
///   (`"evt"` -> `"id"`, `"pos[3]"`) when the parent name does not end with a
///   dot, `<parent>.<field>` when it does (`"evt_dot."` -> `"evt_dot.id"`);
///   the child leaf name/title likewise (`"pos"` / `"pos[3]"`).
pub(crate) struct WSplitBranch<'a> {
    /// Parent split branch (`Branch::Element`): carries the placeholder leaf,
    /// `fBranches` (the finalized child branches, attached at the first entry)
    /// and the struct class metadata.
    branch: Branch,
    /// The live child branches of the parent, in field order (Lot 7c-1: a
    /// nested-struct field splits into a `SplitChild::Group`
    /// `kObjectNode` with its own recursive children, every other field is a
    /// `SplitChild::Leaf` basket writer).
    children: Vec<SplitChild<'a>>,
    /// Type-erased per-entry iterator of the struct items: each entry is
    /// pulled once and pushed to every child branch in field order.
    iterator: Box<dyn SplitFieldIter + 'a>,
    /// ROOT class name of the split struct (child `fParentName`, and the
    /// `TStreamerInfo` the parent carries its checksum from).
    class_name: String,
    /// `fSplitLevel` of the parent branch.
    split_level: i32,
    /// Tree name baked into every child basket key.
    tree_name: String,
    /// Directory seek position of the tree, baked into every child basket key.
    seek_pdir: i64,
}

impl Debug for WSplitBranch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WSplitBranch")
            .field("branch", &self.branch)
            .field("children", &self.children)
            .field("class_name", &self.class_name)
            .field("split_level", &self.split_level)
            .finish()
    }
}

impl<'a> WSplitBranch<'a> {
    pub(crate) fn branch(&self) -> &Branch {
        &self.branch
    }

    /// The live child branches of the parent, in field order.
    #[cfg(test)]
    pub(crate) fn children(&self) -> &[SplitChild<'_>] {
        &self.children
    }

    /// Mutable access to the split children (Lot 7c-2): used by the unit tests
    /// to drive the `max_len` bookkeeping and the `fMaximum` sync of a
    /// `SplitChild::StlVec` without writing an entry. The returned slice keeps
    /// the writer's item lifetime `'a` (mutable references are invariant, so
    /// the lifetime must be named explicitly rather than elided).
    #[cfg(test)]
    pub(crate) fn children_mut(&mut self) -> &mut [SplitChild<'a>] {
        &mut self.children
    }

    /// The child leaves of the parent with the `RefKey` used when
    /// serializing the child branches themselves, so the `TTree::fLeaves`
    /// array and each child `TBranchElement::fLeaves` share the same reference
    /// keys and ROOT's reference table deduplicates them. The keys are the
    /// ones of the leaf objects attached in the parent `fBranches`
    /// ([`attach_children`](#method.attach_children)), the same objects the
    /// child branches serialize in their own `fLeaves`: the `RefKey::Ptr`
    /// heap address of the leaf for every leaf, including the `kSTLNode`
    /// count leaf of a split `Vec<Inner>` hierarchy (Lot 7c-2: the count
    /// leaf is serialized INLINE in its branch's own `fLeaves`, so it
    /// carries the same `RefKey::Ptr` address key as any other leaf).
    ///
    /// Lot 7c-1: the walk is RECURSIVE through the `kObjectNode` groups —
    /// every terminal leaf branch of the hierarchy contributes one entry
    /// (a `kObjectNode` carries no leaf of its own and is NOT part of
    /// `TTree::fLeaves`, ROOT 6.40.06 probe: `tree->GetListOfLeaves()`).
    pub(crate) fn child_leaf_addresses(&self) -> Vec<(&Leaf, RefKey)> {
        collect_branch_leaves(&self.branch, true)
    }
}

/// Recursively collect the leaves of a split branch hierarchy for the
/// `TTree::fLeaves` array, with the `RefKey` used when serializing each
/// branch: the placeholder leaf of a top-level split parent
/// (`with_placeholder = true`, the parent is the tree entry) and every
/// terminal leaf branch. A `kObjectNode` sub-branch (`fType = 2`) carries no
/// leaf of its own and contributes nothing (ROOT `TTree::GetListOfLeaves`
/// walks the branch hierarchy and collects every leaf; the probe confirms
/// the `kObjectNode` itself is not in the tree leaf list).
fn collect_branch_leaves(branch: &Branch, with_placeholder: bool) -> Vec<(&Leaf, RefKey)> {
    let mut out = Vec::new();
    if with_placeholder {
        for leaf in branch.tbranch().leaves.iter() {
            out.push((leaf, leaf_key(leaf)));
        }
    }
    for child in branch.branches() {
        // Every child contributes its OWN leaves (the child branch's
        // `fLeaves`); a `kObjectNode` (fType = 2) carries no leaf of its own
        // and only contributes its recursive children (ROOT
        // `TTree::GetListOfLeaves` walks the whole hierarchy).
        for leaf in child.tbranch().leaves.iter() {
            out.push((leaf, leaf_key(leaf)));
        }
        out.extend(collect_branch_leaves(child, false));
    }
    out
}

/// ROOT `Unroll` child branch name of a field of a struct split at level
/// `parent_level`: a parent name without a trailing dot yields bare child
/// names (`"evt"` -> `"id"`, `"pos[3]"`), a parent name ending with a dot
/// yields `<parent>.<field>` (probe-confirmed at every nesting depth); the
/// array dimension `[N]` of an array field is appended to the child name.
fn split_child_name(dot_prefix: &str, f: &crate::rbytes::StructField) -> String {
    let base = if dot_prefix.is_empty() {
        f.name.to_string()
    } else {
        format!("{}.{}", dot_prefix, f.name)
    };
    match f.array_len {
        Some(n) => format!("{}[{}]", base, n),
        None => base,
    }
}

/// Recursively build the `SplitChild` hierarchy of a split struct (Lot 7c-1,
/// ROOT 6.40.06 `TBranchElement::Unroll` ELIDED model, probe-confirmed):
///
/// * `parent_level` is the `fSplitLevel` of the split parent struct. A direct
///   child of the split parent carries `parent_level - 1` (probe: `id` sl = 98
///   at parent 99); an object-element field with `parent_level > 1` splits
///   into a `kObjectNode` sub-branch (`fType = 2`, `fStreamerType = 62`
///   `kAny`, `fSplitLevel = parent_level - 1`, `fEntryOffsetLen = 1000`, no
///   leaves) carrying the PARENT class name/checksum (ROOT `Unroll` elides the
///   nested class — `clParent` is threaded unchanged);
/// * INSIDE a `kObjectNode` (recursed with `parent_level = 0`) EVERY field is
///   a leaf `TBranchElement` with `fSplitLevel = 0` (ROOT `Unroll` is called
///   with splitlevel 0 inside the object node), and a nested struct field is
///   ELIDED: its fields are unrolled directly into the kObjectNode's children
///   (dot-joined names, the nested class's own `TStreamerInfo` checksum, the
///   kObjectNode's OWN element class as `fParentName` — ROOT reference
///   `rootwrite.root`: `mid.mid_id` parentname=Mid7c, elided `mid.inner.*`
///   parentname=Mid7c);
/// * `[Inner; N]` is ALWAYS a single unsplit leaf `TBranchElement`
///   (`fStreamerType = 82` `kOffsetL + kAny`, `fSplitLevel = 0`, leaf
///   `fLen = N` / `fLeafType = 82`), never split (probe);
/// * a `String`, 1D `Vec<T>` (primitive elements) or `[T; N]`-primitive field
///   is a leaf child (Lot 7a/7b); a `Vec<Inner>` field is split into a
///   `kSTLNode` + `kSTLMemberNode` hierarchy when the remaining split level
///   is `>= 2` and kept a single unsplit leaf at level 1 (Lot 7c-2). A
///   `Vec<Inner>` whose ELEMENT struct carries a field ROOT cannot split is
///   rejected with `Err`.
///
/// The `children` vector is filled in field order; `path` is the FULL field
/// path of the fields relative to the TOP struct item (a `kObjectNode`
/// group's children carry the group's field index prepended, so the write
/// loop can pass the plain growing `base` as the marshal path).
fn build_split_children<'a>(
    fields: &[crate::rbytes::StructField],
    streamer: &crate::rdict::StreamerInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let dot_prefix = ctx.dot_prefix;
    for (idx, f) in fields.iter().enumerate() {
        let child_name = split_child_name(dot_prefix, f);
        if let Some(nested) = &f.nested {
            if f.vec.is_some() {
                // `Vec<Inner>` field (Lot 7c-2): the derive sets BOTH the
                // `vec` collection descriptor and the `nested` struct
                // descriptor on such a field (the streamer builder dispatches
                // on the `vec` arm, so the `TStreamerSTL` `vector<Inner>`
                // element wins).
                //
                // The depth rule (ROOT 6.40.06 probe): at a REMAINING split
                // level of 1 the vector stays a SINGLE unsplit leaf (the whole
                // `std::vector<Inner>` is one class-buffer frame per entry,
                // marshaled through `marshal_field_path` ->
                // `write_struct_vec_nested_member`); at a remaining level of
                // 2 or more it splits into a `kSTLNode` count branch plus one
                // `kSTLMemberNode` column branch per splittable element field.
                if parent_level > 1 {
                    build_stl_vec_child(
                        &StlVecNames {
                            stl_name: &child_name,
                            // A top-level field: the path is just its index.
                            path: vec![idx],
                        },
                        idx,
                        nested,
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level,
                            dot_prefix,
                        },
                        prep,
                        children,
                        parent_level,
                    )?;
                } else {
                    // Remaining split level <= 1: single unsplit leaf.
                    let stype = match field_streamer_type(streamer, idx) {
                        Some(stype) => stype,
                        None => {
                            return Err(crate::Error::Format(format!(
                                "WriterTree::new_branch_with_split: field '{}' of struct '{}' \
                                 has no resolvable streamer element type",
                                f.name, class_name
                            )));
                        }
                    };
                    let child = build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx { idx, streamer },
                        stype,
                        class_name,
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level,
                            dot_prefix,
                        },
                        prep,
                    )?;
                    children.push(SplitChild::Leaf {
                        path: vec![idx],
                        child: Box::new(child),
                    });
                }
                continue;
            }
            if f.array_len.is_some() {
                // `[Inner; N]` fixed array of a nested struct: the derive
                // sets BOTH the nested descriptor and the array length. ROOT
                // 6.40.06 always writes such a field as a SINGLE unsplit
                // leaf `TBranchElement` (probe: `fStreamerType = 82`
                // `kOffsetL + kAny`, leaf `fLen = N`, `fEntryOffsetLen =
                // 1000`), never a `kObjectNode`, at any split level: route
                // it through the plain leaf builder below.
                let stype = match field_streamer_type(streamer, idx) {
                    Some(stype) => stype,
                    None => {
                        return Err(crate::Error::Format(format!(
                            "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                             resolvable streamer element type",
                            f.name, class_name
                        )));
                    }
                };
                children.push(SplitChild::Leaf {
                    path: vec![idx],
                    child: build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx { idx, streamer },
                        stype,
                        class_name,
                        // `[Inner; N]` is `CannotSplit` in ROOT (an offset
                        // array of `kAny` objects, `TStreamerElement::
                        // CannotSplit`): it ALWAYS carries `fSplitLevel = 0`,
                        // even as a direct child of a split parent (probe:
                        // `pair[2]` sl = 0 at parent 99).
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level: 0,
                            dot_prefix,
                        },
                        prep,
                    )?
                    .into(),
                });
                continue;
            }
            // Nested struct field: validate its own fields recursively first.
            // A `Vec<Inner>` field is split (Lot 7c-2), so what this rejects
            // is a `Vec<Inner>` whose ELEMENT struct carries a field ROOT
            // cannot split inside a `kSTLMemberNode` column.
            validate_nested_fields(nested.fields, nested.class_name)?;
            if parent_level > 1 {
                // Nested struct field of a struct split at level > 1: split
                // into a `kObjectNode` sub-branch (ROOT 6.40.06 probe).
                build_kobject_node(
                    &child_name,
                    idx,
                    nested,
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        // The `kObjectNode`'s own `fSplitLevel` is
                        // `parent_level - 1` (ROOT `Unroll`); the ctx is
                        // only used for the class name / checksum /
                        // class version here.
                        child_level: parent_level - 1,
                        dot_prefix,
                    },
                    prep,
                    children,
                    parent_level,
                )?;
            } else {
                // Remaining split level <= 1: single unsplit leaf
                // `TBranchElement` carrying the whole nested struct as one
                // class-buffer frame per entry (probe `evt_s1.primary`).
                let child = build_unsplit_struct_leaf(
                    &child_name,
                    f,
                    SplitLeafCtx { idx, streamer },
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        child_level,
                        dot_prefix,
                    },
                    prep,
                )?;
                children.push(SplitChild::Leaf {
                    path: vec![idx],
                    child: Box::new(child),
                });
            }
        } else {
            // Primitive / String / Vec<T>-primitive / [T; N]-primitive /
            // [Inner; N] (routed explicitly above) field: plain leaf child
            // branch.
            let stype = match field_streamer_type(streamer, idx) {
                Some(stype) => stype,
                None => {
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                         resolvable streamer element type",
                        f.name, class_name
                    )));
                }
            };
            children.push(SplitChild::Leaf {
                path: vec![idx],
                child: build_leaf_child(
                    &child_name,
                    f,
                    SplitLeafCtx { idx, streamer },
                    stype,
                    class_name,
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        child_level,
                        dot_prefix,
                    },
                    prep,
                )?
                .into(),
            });
        }
    }
    Ok(())
}

/// Recursively unroll the fields of a nested struct inside a `kObjectNode`
/// (ROOT 6.40.06 `TBranchElement::Unroll` elided model): a primitive/`String`
/// field is a leaf child branch; a plain nested struct field is ELIDED — its
/// own fields are unrolled directly into the same `kObjectNode` children
/// (dot-joined names, the nested class's own `TStreamerInfo` checksum and
/// class version, the `kObjectNode`'s own element class as `fParentName` —
/// ROOT reference: `mid.mid_id` parentname=Mid7c, elided `mid.inner.*`
/// parentname=Mid7c); a `[Inner; N]` field is a single unsplit leaf child. A
/// `Vec<Inner>` field is split into a `kSTLNode` + `kSTLMemberNode` hierarchy
/// at this depth (Lot 7c-2), with its full path relative to the TOP struct
/// item; an ELEMENT field ROOT cannot split is rejected with `Err`.
///
/// `base_path` is the FULL field path of the unrolled struct relative to the
/// TOP struct item (the `kObjectNode`'s own field index): every leaf child
/// gets `base_path ++ [idx]` as its `path`, so the write loop can pass the
/// plain growing `base` as the marshal path.
fn unroll_group_fields<'a>(
    fields: &[crate::rbytes::StructField],
    lctx: &StreamedSplitCtx<'_, '_>,
    class_name: &str,
    parent_class: &str,
    base_path: &[usize],
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
) -> crate::Result<()> {
    let dot_prefix = lctx.ctx.dot_prefix;
    // Per-level context of the unrolled struct: its own `TStreamerInfo`
    // checksum/class version, splitlevel 0 children (ROOT `Unroll` is
    // called with splitlevel 0 inside a `kObjectNode`), and its own name as
    // the children's name prefix.
    let level_ctx = lctx.ctx.group_child(lctx.streamer, class_name, dot_prefix);
    for (idx, f) in fields.iter().enumerate() {
        let child_name = split_child_name(dot_prefix, f);
        let mut path = base_path.to_vec();
        path.push(idx);
        if let Some(nested) = &f.nested {
            if f.vec.is_some() {
                // `Vec<Inner>` field of a struct unrolled inside a
                // `kObjectNode` (Lot 7c-2). The derive sets BOTH the `vec`
                // collection descriptor and the `nested` struct descriptor on
                // such a field, so this arm IS reachable (the streamer
                // builder dispatches on the `vec` arm).
                //
                // The Ground Truth probe splits a `Vec<Inner>` reached through
                // a nested struct exactly like a top-level one: a `kSTLNode`
                // count branch (`mid.sub_hits`, `evt_dot.mid.sub_hits`) plus
                // one `kSTLMemberNode` column per splittable element field.
                build_stl_vec_child(
                    &StlVecNames {
                        stl_name: &child_name,
                        // The FULL path of the `Vec<Inner>` relative to the
                        // TOP struct item is `path` itself (already built as
                        // `base_path ++ [idx]` by the group unrolling).
                        path: path.clone(),
                    },
                    idx,
                    nested,
                    &level_ctx,
                    prep,
                    children,
                    // Inside a `kObjectNode` the unroll runs with
                    // `child_level = 0`, but a split `std::vector` still needs
                    // a non-zero level to trigger the `kSTLNode` hierarchy:
                    // ROOT splits it whenever the field is reached through a
                    // branch built at splitlevel > 1. The `kSTLNode` carries
                    // `parent_level - 1` like every other split child.
                    2,
                )?;
                continue;
            }
            if f.array_len.is_some() {
                // `[Inner; N]` fixed array: single unsplit leaf child
                // (ROOT `CannotSplit`, `fSplitLevel = 0`), like the top-level
                // arm of `build_split_children`.
                let stype = match field_streamer_type(lctx.streamer, idx) {
                    Some(stype) => stype,
                    None => {
                        return Err(crate::Error::Format(format!(
                            "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                             resolvable streamer element type",
                            f.name, class_name
                        )));
                    }
                };
                children.push(SplitChild::Leaf {
                    path,
                    child: build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx {
                            idx,
                            streamer: lctx.streamer,
                        },
                        stype,
                        parent_class,
                        &level_ctx,
                        prep,
                    )?
                    .into(),
                });
                continue;
            }
            // ELIDED nested struct field: unroll its fields directly into
            // the kObjectNode's children (ROOT `Unroll` elides the class:
            // `clParent` stays the kObjectNode's parent class at every
            // depth, the leaf checksum follows the owning struct's
            // `TStreamerInfo`).
            let nested_infos = crate::rdict::streamers::make_struct_streamer_infos(
                ni_class(nested),
                nested.fields,
            )
            .map_err(|e| crate::Error::Format(e.to_string()))?;
            for si in &nested_infos.1 {
                prep.add_streamer(si.clone());
            }
            let nested_ctx = level_ctx.group_child(&nested_infos.0, ni_class(nested), &child_name);
            unroll_group_fields(
                nested.fields,
                &StreamedSplitCtx {
                    ctx: &nested_ctx,
                    streamer: &nested_infos.0,
                },
                ni_class(nested),
                parent_class,
                &path,
                prep,
                children,
            )?;
            continue;
        }
        // Primitive / String / Vec<T>-primitive field: plain leaf child.
        let stype = match field_streamer_type(lctx.streamer, idx) {
            Some(stype) => stype,
            None => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                     resolvable streamer element type",
                    f.name, class_name
                )));
            }
        };
        children.push(SplitChild::Leaf {
            path,
            child: build_leaf_child(
                &child_name,
                f,
                SplitLeafCtx {
                    idx,
                    streamer: lctx.streamer,
                },
                stype,
                parent_class,
                &level_ctx,
                prep,
            )?
            .into(),
        });
    }
    Ok(())
}

/// Naming metadata of a split `Vec<Inner>` hierarchy (Lot 7c-2): the branch
/// name of the `kSTLNode`, the leaf name ROOT gives it (`"<name>_"`) and the
/// full field path of the `Vec<Inner>` relative to the TOP struct item.
struct StlVecNames<'b> {
    /// Branch name of the `kSTLNode` (`"<stl>"`, dot-prefixed under a
    /// trailing-dot parent: `evt_dot.hits`, `mid.sub_hits`).
    stl_name: &'b str,
    /// FULL field path of the `Vec<Inner>` relative to the TOP struct item.
    path: Vec<usize>,
}

/// Build the split `std::vector<Inner>` hierarchy of a `Vec<Inner>` field
/// (Lot 7c-2): a `kSTLNode` count branch (`TBranchElement` `fType = 4`,
/// `fStreamerType = 300`, `fSplitLevel = parent_level - 1`,
/// `fEntryOffsetLen = 1000`, one leaf `"<name>_"`) plus one `kSTLMemberNode`
/// column branch (`fType = 41`, `fSplitLevel = 0`) per splittable element
/// field of `Inner`.
///
/// ROOT 6.40.06 wire metadata (probe-verified, see the Lot 7c-2 ground
/// truth):
///
/// - `kSTLNode`: `fClassName` / `fParentName` / `fCheckSum` / `fClassVersion`
///   are the ENCLOSING struct's, `fID` the 0-based field index in the
///   enclosing struct, `title` `"<name>_"`, one `TLeafElement` named and
///   titled `"<name>_"` with `fLen = 1`, `fLenType = 0`, `fType = 300` and
///   `fMaximum` = the largest `vec.len()` seen. Its basket payload is the bare
///   big-endian `i32` element count of each entry.
/// - `kSTLMemberNode`: `fClassName` / `fParentName` / `fCheckSum` /
///   `fClassVersion` are the ELEMENT struct's (`Inner`), `fID` the 0-based
///   field index in `Inner`, `fStreamerType` the `TStreamerElement::GetType()`
///   of that element field, branch name `"<stl>.<field>"` (with the `[N]`
///   suffix for a `[T; N]` field), leaf name `"<stl>.<field>"` WITHOUT the
///   `[N]` and leaf title `"<field>[<stl>_]"`, `fLen` 1 (or `N`), `fLenType`
///   the element size (0 for a `String`), and the SAME `fMaximum` as the
///   owning `kSTLNode`.
fn build_stl_vec_child<'a>(
    names: &StlVecNames<'_>,
    idx: usize,
    nested: &crate::rbytes::NestedStructInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let child_name = names.stl_name;
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;

    // Validate the element struct's fields FIRST: only the kinds ROOT splits
    // inside a `kSTLMemberNode` column are supported.
    validate_stl_element_fields(nested)?;

    // The element struct's own `TStreamerInfo` records (the top-level
    // registration already collected every nested level, this is idempotent);
    // the columns carry the ELEMENT class's checksum / class version.
    let inner_infos =
        crate::rdict::streamers::make_struct_streamer_infos(nested.class_name, nested.fields)
            .map_err(|e| crate::Error::Format(e.to_string()))?;
    for si in &inner_infos.1 {
        prep.add_streamer(si.clone());
    }
    let inner_streamer = inner_infos.0.clone();
    let (inner_chksum, inner_clsver) = (inner_streamer.chksum(), inner_streamer.clsver());

    // Lot 7c-2 split `Vec<Inner>` back-references: ROOT's `fBranchCount`
    // (`TBranchElement.h:83`) and `fLeafCount` (`TLeaf.h:80`) are PERSISTENT
    // fields, streamed by `TBranchElement::Streamer` / `TLeaf::Streamer` and
    // reconstructed by ROOT ONLY on the write side (`BuildTitle` ->
    // `SetBranchCount` / `SetLeafCount`, TBranchElement.cxx:1222, :5603) —
    // never on the read path. `TBranchElement::GetCollectionProxy`
    // dereferences `fBranchCount` without a null check for `fType == 41`
    // (TBranchElement.cxx:2645-2647), so a nil slot on a `kSTLMemberNode`
    // column SIGSEGVs ROOT's reader. The two synthetic keys below register
    // the `kSTLNode` branch and its count leaf under clone-safe
    // `RefKey::Id`s (a raw heap address would not survive the
    // `attach_children` clones) so the back-reference words emitted by the
    // member columns resolve through the `WBuffer` reference table.
    let branch_id =
        crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let stl_branch_key = RefKey::Id(branch_id);

    // --- the `kSTLNode` count branch ---------------------------------------
    // ROOT names the STL node's own leaf `"<name>_"` (the trailing underscore
    // disambiguates the count leaf from the member column leaves).
    let stl_leaf_name = format!("{child_name}_");
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // ROOT `Unroll` propagation: a split child of a split parent carries
    // `parent_level - 1` (probe: `hits` sl = 98 at parent 99).
    ctbranch.split_level = parent_level - 1;
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = format!("{child_name}_");
    // The STL node's own leaf: `fLen = 1`, `fLenType = 0`, `fID` = the field
    // index in the enclosing struct, `fType = 300` (`kSTL`).
    let mut stl_leaf = Leaf::Element(LeafElement::new(
        TLeaf::default()
            .with_name(stl_leaf_name.clone())
            .with_title(stl_leaf_name.clone())
            .with_len(1)
            .with_etype(0),
    ));
    match &mut stl_leaf {
        Leaf::Element(le) => {
            le.set_id(idx as i32);
            le.set_ltype(300);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the \
                 kSTLNode leaf of '{}'",
                child_name
            )));
        }
    }
    // The count leaf is serialized INLINE in this branch's own `fLeaves`
    // (Lot 7c-2): ROOT reconstructs a split `std::vector`'s counter leaf from
    // the branch itself on the read path, and oxyroot's reader needs the leaf
    // present there to project the count baskets. The member columns'
    // `fLeafCount` slots stay nil (ROOT `TLeaf::GetLeafCounter` rebuilds them
    // from the tree's leaf list).
    ctbranch.leaves.push(stl_leaf);

    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(4); // kSTLNode
    cbranch.set_split_streamer_meta(idx as i32, 300); // kSTL
    cbranch.set_parent_class_name(class_name);
    cbranch.set_class_metadata(chksum, clsver);
    // Lot 7c-2 ROOT `fClonesName` parity: ROOT writes the ELEMENT struct class
    // name on a `kSTLNode` counter branch (ROOT 6.40.06 reference file: the
    // `hits` counter branch carries `clonesName = "HitR"`). ROOT's read path
    // builds the emulated-collection fallback `vector<%s>` from `fClonesName`
    // (`TBranchElement::GetCollectionProxy`, root-6.40.06
    // `TBranchElement.cxx:2629`); an empty name makes ROOT look up `vector<>`,
    // find no `TClass`, and SIGSEGV dereferencing the null pointer. The member
    // columns (`kSTLMemberNode`) keep the empty string ROOT writes there.
    cbranch.set_clones_name(nested.class_name);
    // The `kSTLNode` branch itself is serialized inline under `stl_branch_key`
    // (first entry of the parent `fBranches`); every member column's
    // `fBranchCount` slot back-references it through that key.
    cbranch.set_self_ref_key(stl_branch_key);
    let count_branch = WBranch::new_split_child(Branch::Element(cbranch));

    // --- the `kSTLMemberNode` column branches ------------------------------
    let mut members: Vec<(usize, WBranch<'a>)> = Vec::with_capacity(nested.fields.len());
    for (m_idx, mf) in nested.fields.iter().enumerate() {
        if !is_splittable_stl_element_field(mf) {
            continue;
        }
        let stype = match field_streamer_type(&inner_streamer, m_idx) {
            Some(stype) => stype,
            None => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: element field '{}' of struct '{}' \
                     has no resolvable streamer element type",
                    mf.name, nested.class_name
                )));
            }
        };
        // Branch name `"<stl>.<field>"` WITH the `[N]` suffix for a `[T; N]`
        // field (probe: `hits.pos[2]`); leaf name WITHOUT it (ROOT strips the
        // array dimension from the leaf name and keeps the bare field name in
        // the title: `pos[hits_]`). `mf.name` is the bare field name, so the
        // `[N]` suffix goes on the BRANCH name only.
        let member_branch_name = match mf.array_len {
            Some(n) => format!("{child_name}.{}[{}]", mf.name, n),
            None => format!("{child_name}.{}", mf.name),
        };
        let bare_leaf_name = format!("{child_name}.{}", mf.name);
        let member = build_stl_member_branch(
            &StlMemberNames {
                branch_name: &member_branch_name,
                leaf_name: &bare_leaf_name,
                stl_leaf_name: &stl_leaf_name,
            },
            m_idx,
            mf,
            stype,
            &StlMemberCtx {
                inner_class: nested.class_name,
                inner_chksum,
                inner_clsver: inner_clsver as i16,
                stl_branch_key,
            },
            prep,
        )?;
        members.push((m_idx, member));
    }

    children.push(SplitChild::StlVec {
        // The FULL field path of the `Vec<Inner>` relative to the TOP struct
        // item (the enclosing structs' field indices when reached through a
        // `kObjectNode`, then this field's own index).
        path: names.path.clone(),
        count_branch: Box::new(count_branch),
        members,
        max_len: 0,
    });
    Ok(())
}

/// Per-column metadata threaded through [`build_stl_member_branch`] (Lot
/// 7c-2): the element struct's ROOT class name, checksum and class version,
/// shared by every `kSTLMemberNode` column of one split `Vec<Inner>`.
struct StlMemberCtx<'b> {
    /// ROOT class name of the element struct (`Inner`).
    inner_class: &'b str,
    /// `fCheckSum` of the element struct's `TStreamerInfo`.
    inner_chksum: u32,
    /// `fClassVersion` of the element struct's `TStreamerInfo`.
    inner_clsver: i16,
    /// Synthetic reference key of the owning `kSTLNode` branch (Lot 7c-2):
    /// every `kSTLMemberNode` column back-references it through its
    /// persistent `fBranchCount` slot.
    stl_branch_key: RefKey,
}

/// Naming metadata of ONE `kSTLMemberNode` column of a split `Vec<Inner>`
/// (Lot 7c-2): the branch name (`"<stl>.<field>"`, WITH the `[N]` suffix for
/// a `[T; N]` field), the leaf name (the SAME name WITHOUT the `[N]`) and the
/// owning `kSTLNode`'s leaf name (`"<stl>_"`, which the leaf title brackets).
struct StlMemberNames<'b> {
    /// Branch name of the column.
    branch_name: &'b str,
    /// Leaf name of the column (no `[N]` suffix).
    leaf_name: &'b str,
    /// Leaf name of the owning `kSTLNode` (`"<stl>_"`).
    stl_leaf_name: &'b str,
}

/// Build ONE `kSTLMemberNode` column branch of a split `Vec<Inner>`
/// (Lot 7c-2): `fType = 41`, `fSplitLevel = 0`, the ELEMENT struct's class
/// metadata, branch name `"<stl>.<field>"` and leaf name / title
/// `"<stl>.<bare>"` / `"<field>[<stl>_]"`.
fn build_stl_member_branch<'a>(
    mnames: &StlMemberNames<'_>,
    m_idx: usize,
    mf: &crate::rbytes::StructField,
    stype: i32,
    mctx: &StlMemberCtx<'_>,
    prep: &SplitPreparation,
) -> crate::Result<WBranch<'a>> {
    let member_branch_name = mnames.branch_name;
    let mut ctbranch = TBranch::new(member_branch_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // A member column is a leaf of the element struct: `fSplitLevel = 0`.
    ctbranch.split_level = 0;
    // Variable-length column: ROOT keeps `fEntryOffsetLen = 1000` so the
    // basket carries an offset table (a `String` column can write a
    // multi-byte header even for an empty vector, and a primitive column can
    // write ZERO bytes for one).
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = member_branch_name.to_string();

    let len = match mf.array_len {
        Some(n) => n as i32,
        None => 1,
    };
    let is_string = mf.root_type == "string" || mf.root_type == "std::string";
    // The leaf title `"<field>[<stl>_]"` (Ground Truth: `det[hits_]`,
    // `pos[hits_]`, `tag[evt_dot.mid.sub_hits_]`) — the bare field name
    // WITHOUT the `[N]` suffix, plus the STL node's leaf name in brackets.
    let leaf_title = format!("{}[{}]", mf.name, mnames.stl_leaf_name);
    let tleaf = TLeaf::default()
        .with_name(mnames.leaf_name.to_string())
        .with_title(leaf_title)
        .with_len(len)
        .with_etype(if is_string {
            0
        } else {
            field_element_size(mf.root_type)
        });
    let mut leaf = Leaf::Element(LeafElement::new(tleaf));
    match &mut leaf {
        Leaf::Element(le) => {
            le.set_id(m_idx as i32);
            le.set_ltype(stype);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the \
                 kSTLMemberNode leaf of '{}'",
                member_branch_name
            )));
        }
    }
    // The member column's `fLeafCount` slot stays nil (Lot 7c-2): ROOT's
    // `TLeaf::GetLeafCounter` rebuilds the counter leaf from the tree's leaf
    // list on the read path (`TLeaf.cxx:248`), so nothing has to be persisted
    // here — and a nil slot keeps oxyroot's reader from chasing a
    // back-reference word it cannot resolve.
    ctbranch.leaves.push(leaf);

    let mut cbranch = TBranchElement::new(mctx.inner_class.to_string(), ctbranch);
    cbranch.set_branch_element_type(41); // kSTLMemberNode
    cbranch.set_split_streamer_meta(m_idx as i32, stype);
    cbranch.set_parent_class_name(mctx.inner_class);
    cbranch.set_class_metadata(mctx.inner_chksum, mctx.inner_clsver);
    // Lot 7c-2 split `Vec<Inner>` back-reference: the persistent
    // `fBranchCount` slot of a `kSTLMemberNode` branch points at the
    // `kSTLNode` branch (ROOT `TBranchElement::SetBranchCount`,
    // TBranchElement.cxx:5603, reached from `BuildTitle` :1222), serialized
    // earlier under the clone-safe synthetic key; `TBranchElement::marshal`
    // emits the bare 4-byte reference word instead of nil.
    cbranch.set_branch_count_ref(mctx.stl_branch_key);

    Ok(WBranch::new_split_child(Branch::Element(cbranch)))
}

/// Whether an element field of a split `Vec<Inner>` can be written as a
/// `kSTLMemberNode` column (Lot 7c-2): a primitive scalar, a `[T; N]` of
/// primitives or a `String`. ROOT writes any other element kind (a nested
/// struct, a `[Sub; N]` array or a `Vec<T>`) as an opaque object inside the
/// member node, which oxyroot does not emit yet.
fn is_splittable_stl_element_field(f: &crate::rbytes::StructField) -> bool {
    if f.vec.is_some() || f.nested.is_some() {
        return false;
    }
    if f.root_type == "string" || f.root_type == "std::string" {
        return true;
    }
    match f.array_len {
        // A `[T; N]` of primitives is splittable; a `[Sub; N]` of structs is
        // not (it would carry a `nested` descriptor, filtered above).
        Some(_) => crate::rdict::streamers::basic_type_info(f.root_type).is_some(),
        None => crate::rdict::streamers::basic_type_info(f.root_type).is_some(),
    }
}

/// Validate the element struct of a split `Vec<Inner>` (Lot 7c-2): every
/// field must be a primitive scalar, a `[T; N]` of primitives or a `String`.
/// A nested struct, a `[Sub; N]` array of structs or a `Vec<T>` inside
/// `Inner` is rejected with `Err(crate::Error::Format(_))` rather than
/// emitting unverified wire bytes.
fn validate_stl_element_fields(nested: &crate::rbytes::NestedStructInfo) -> crate::Result<()> {
    for f in nested.fields {
        if !is_splittable_stl_element_field(f) {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: field '{}' of element struct '{}' is a \
                 std::vector, a nested struct or a fixed array of nested structs, which split \
                 `Vec<Inner>` writing does not support (only primitive scalars, [T; N] of \
                 primitives and std::string element fields are supported)",
                f.name, nested.class_name
            )));
        }
    }
    Ok(())
}

/// Recursively validate the fields of a nested struct type reachable from a
/// split branch: every field must be a supported leaf kind (primitive
/// scalar, `String`, 1D `Vec<T>`-primitive, `[T; N]`-primitive) or a nested
/// struct / `[Inner; N]` field (validated recursively).
///
/// A `Vec<Inner>` field (Lot 7c-2) is NO LONGER rejected here: the split
/// writer builds a `kSTLNode` + `kSTLMemberNode` hierarchy for it at a
/// remaining split level `>= 2` and keeps it a single unsplit leaf at level
/// 1. What this validator still rejects is a `Vec<Inner>` whose ELEMENT
///    struct carries a field ROOT cannot split inside a `kSTLMemberNode`
///    column (a nested struct, a `[Sub; N]` of structs or a `Vec<T>`),
///    checked by [`validate_stl_element_fields`] when the hierarchy is
///    built.
fn validate_nested_fields(
    fields: &[crate::rbytes::StructField],
    class_name: &str,
) -> crate::Result<()> {
    for f in fields {
        if f.vec.is_some() {
            // A `Vec<T>` of primitives / `std::string` is a plain variable-length
            // leaf child (Lot 7b); a `Vec<Inner>` of nested structs carries BOTH
            // the `vec` and the `nested` descriptor and is split by
            // `build_stl_vec_child` (Lot 7c-2). Either way there is nothing to
            // recurse into from here: a primitive `Vec<T>` has no nested
            // descriptor, and a `Vec<Inner>`'s element fields are validated by
            // `validate_stl_element_fields` at build time.
            continue;
        }
        if let Some(nested) = &f.nested {
            // `[Inner; N]` (a nested descriptor WITH an array length) is a
            // single unsplit leaf: its element type is fixed, nothing to
            // recurse into beyond the descriptor's own fields (which the
            // top-level registration already validated through
            // `make_all_streamer_infos_for_marshaler_type`). A plain
            // nested struct field is recursed into.
            if f.array_len.is_none() {
                validate_nested_fields(nested.fields, nested.class_name)?;
            }
            continue;
        }
        if f.root_type != "string"
            && crate::rdict::streamers::basic_type_info(f.root_type).is_none()
        {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: field '{}' of struct '{}' has \
                 unsupported type '{}' for split writing (only primitive scalars, 1D \
                 fixed-size arrays of primitives, std::string, 1D std::vector of \
                 primitives/std::string, nested custom structs and [Inner; N] arrays \
                 are supported)",
                f.name, class_name, f.root_type
            )));
        }
    }
    Ok(())
}

/// ROOT class name of a nested struct descriptor (helper for the recursive
/// unroll, avoids the borrow of `nested` fields while calling
/// `make_struct_streamer_infos`).
fn ni_class(ni: &crate::rbytes::NestedStructInfo) -> &'static str {
    ni.class_name
}

/// Build a nested-struct `kObjectNode` sub-branch and recursively unroll its
/// fields (ROOT 6.40.06 `TBranchElement::Unroll` ELIDED model, probe-confirmed
/// against the ROOT-written reference `rootwrite.root`):
///
/// * the `kObjectNode` carries the PARENT class name (`fClassName` and
///   `fCheckSum`/`fClassVersion` are the parent struct's) — ROOT elides the
///   nested class: `clParent` is threaded unchanged into the recursive
///   `Unroll` call (`tree/tree/src/TBranchElement.cxx`, "Splitting a normal
///   class" branch);
/// * `fID` = the field index in the PARENT's `TStreamerInfo`,
///   `fStreamerType = 62` (`kAny`), `fSplitLevel = parent_level - 1`,
///   `fEntryOffsetLen = 1000`, no leaves of its own;
/// * inside the node EVERY field is unrolled into a leaf child with
///   `fSplitLevel = 0` (ROOT `Unroll` splitlevel 0), deeper nested structs
///   being ELIDED into the same children ([`unroll_group_fields`]).
///
/// `child_name` is the `kObjectNode`'s own branch name; the unroll names the
/// sub-branches relative to it (`<child_name>.<field>`), reproducing ROOT's
/// dot-prefixed full-path convention at every depth.
fn build_kobject_node<'a>(
    child_name: &str,
    idx: usize,
    ni: &crate::rbytes::NestedStructInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    ctbranch.split_level = parent_level - 1;
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = child_name.to_string();

    // The nested struct's `TStreamerInfo` records are registered with the
    // tree (the top-level registration already collected every nested level,
    // this is idempotent); the `kObjectNode` itself carries the PARENT
    // class's checksum/class version (ROOT `Unroll` elides the nested class:
    // probe `evt_s99.primary` chksum = NestedEvt's, not Hit's).
    let nested_infos =
        crate::rdict::streamers::make_struct_streamer_infos(ni.class_name, ni.fields)
            .map_err(|e| crate::Error::Format(e.to_string()))?;
    for si in &nested_infos.1 {
        prep.add_streamer(si.clone());
    }
    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(2); // kObjectNode
    cbranch.set_split_streamer_meta(idx as i32, 62); // kAny
    cbranch.set_parent_class_name(class_name);
    cbranch.set_class_metadata(chksum, clsver);

    // Unroll the nested struct's fields into the `kObjectNode`'s children
    // (elided model: deeper nested structs unroll directly, see
    // `unroll_group_fields`). The fields are validated recursively first (a
    // `Vec<Inner>` at any depth is split into a `kSTLNode` + `kSTLMemberNode`
    // hierarchy by `unroll_group_fields`, Lot 7c-2). The unroll names the
    // sub-branches relative to the `kObjectNode`'s OWN name (`child_name`),
    // so ROOT's dot-prefixed full-path convention (`evt_dot.primary.det`) is
    // reproduced at every depth.
    let mut sub: Vec<SplitChild<'a>> = Vec::with_capacity(ni.fields.len());
    let kobj_ctx = SplitCtx {
        class_name,
        chksum,
        clsver,
        child_level: parent_level - 1,
        // Inside a `kObjectNode` the unroll names the sub-branches relative
        // to the node's OWN name (ROOT dot-prefixed full-path convention).
        dot_prefix: child_name,
    };
    unroll_group_fields(
        ni.fields,
        &StreamedSplitCtx {
            ctx: &kobj_ctx,
            streamer: &nested_infos.0,
        },
        ni.class_name,
        // The children of a `kObjectNode` carry the kObjectNode's OWN
        // element class as `fParentName` at every depth (ROOT reference
        // `rootwrite.root`: `mid.mid_id` parentname=Mid7c, the elided
        // `mid.inner.*` parentname=Mid7c too).
        ni.class_name,
        &[idx],
        prep,
        &mut sub,
    )?;

    children.push(SplitChild::Group {
        branch: Box::new(Branch::Element(cbranch)),
        children: sub.into_boxed_slice(),
    });
    Ok(())
}

/// Build the single unsplit leaf `TBranchElement` carrying a whole nested
/// struct as one class-buffer frame per entry (probe `evt_s1.primary` and
/// the `mid`/`inner` leaves of a `kObjectNode`).
fn build_unsplit_struct_leaf<'a>(
    child_name: &str,
    f: &crate::rbytes::StructField,
    lctx: SplitLeafCtx<'_>,
    ctx: &SplitCtx<'_>,
    prep: &SplitPreparation,
) -> crate::Result<WBranch<'a>> {
    let idx = lctx.idx;
    let streamer = lctx.streamer;
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // ROOT `Unroll` propagation: the unsplit nested-struct leaf of a split
    // parent carries the parent's remaining level (`parent_level % 100`,
    // probe: `evt_s1.primary` sl = 0, `evt_s99.pair[2]` sl = 0; inside a
    // `kObjectNode` it is 0).
    ctbranch.split_level = child_level;
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = child_name.to_string();

    // The streamer element type of the nested field (`kAny` = 62 for a
    // plain nested struct, `kOffsetL + kAny` = 82 for `[Inner; N]`).
    let stype = match field_streamer_type(streamer, idx) {
        Some(stype) => stype,
        None => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                 resolvable streamer element type",
                f.name, class_name
            )));
        }
    };

    // One placeholder leaf (`fLen = 1` / `fLenType = 0` / `fID` = field
    // index / `fLeafType` = the branch streamer type, probe).
    let tleaf = TLeaf::default()
        .with_name(child_name.to_string())
        .with_title(child_leaf_title(child_name, f))
        .with_len(1)
        .with_etype(0);
    let mut leaf = Leaf::Element(LeafElement::new(tleaf));
    match &mut leaf {
        Leaf::Element(le) => {
            le.set_id(idx as i32);
            le.set_ltype(stype);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the nested \
                 struct leaf of '{}'",
                child_name
            )));
        }
    }
    ctbranch.leaves.push(leaf);

    // The nested struct's own `TStreamerInfo` is registered by the caller
    // (the top-level `make_all_streamer_infos_for_marshaler_type` already
    // collected every nested level); the unsplit leaf branch carries the
    // OWNING struct's checksum/class version and `fParentName` (ROOT
    // `TBranchElement` sub-branch: `fBranchClass` = the class whose element
    // this branch is, probe `evt_s1.primary` class = NestedEvt).
    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(0);
    cbranch.set_split_streamer_meta(idx as i32, stype);
    cbranch.set_parent_class_name(class_name);
    cbranch.set_class_metadata(chksum, clsver);

    Ok(WBranch::new_split_child(Branch::Element(cbranch)))
}

/// Build a plain leaf child `TBranchElement` (primitive scalar, `String`,
/// 1D `Vec<T>`-primitive, `[T; N]`-primitive or `[Inner; N]` field): the Lot
/// 7a/7b construction, kept in one helper so the recursive builder and the
/// top level share the exact metadata (probe-confirmed).
fn build_leaf_child<'a>(
    child_name: &str,
    f: &crate::rbytes::StructField,
    lctx: SplitLeafCtx<'_>,
    stype: i32,
    parent_class: &str,
    ctx: &SplitCtx<'_>,
    prep: &SplitPreparation,
) -> crate::Result<WBranch<'a>> {
    let idx = lctx.idx;
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // ROOT `Unroll` propagation: a leaf child of a split parent carries the
    // parent's remaining split level (`parent_level % 100`, probe:
    // `evt_s99.id` sl = 98 at parent 99); inside a `kObjectNode`
    // (`parent_level = 0`) it is 0.
    ctbranch.split_level = child_level;
    ctbranch.named.title = child_name.to_string();

    // Child leaf: ROOT strips the `[N]` array dimension from the branch
    // name for the leaf name and keeps the full branch name as the leaf
    // title (probe: `CLEAF name='pos' title='pos[3]'`).
    let len = match f.array_len {
        Some(n) => n as i32,
        None => 1,
    };
    let unsigned = is_unsigned_root_type(f.root_type);
    let leaf_name = match child_name.find('[') {
        Some(pos) => &child_name[..pos],
        None => child_name,
    };

    // Lot 7b/7c-1: an STL field (`String`, `Vec<T>`), a nested-struct
    // field or a `[Inner; N]` field is variable-length: the branch
    // `fEntryOffsetLen` is the tree default (1000, ROOT
    // `TBranchElement::Init` for `fStreamerType > kFloat16`), the child
    // leaf carries `fLenType = 0` and `fType` = the branch streamer type
    // code (`new TLeafElement(this, name, fID, fStreamerType)`), `fLen = 1`
    // (`[Inner; N]`: `fLen = N`), `fIsUnsigned = false`. A primitive child
    // keeps `fEntryOffsetLen = 0` and the element-size etype.
    let is_stl = f.vec.is_some()
        || f.root_type == "string"
        || f.root_type == "std::string"
        || f.nested.is_some();
    if is_stl {
        ctbranch.entry_offset_len = 1000;
    }
    let tleaf = TLeaf::default()
        .with_name(leaf_name.to_string())
        .with_title(child_leaf_title(child_name, f))
        .with_len(len)
        .with_etype(if is_stl {
            0
        } else {
            field_element_size(f.root_type)
        })
        .with_unsigned(unsigned && !is_stl);
    let mut leaf = Leaf::Element(LeafElement::new(tleaf));
    match &mut leaf {
        Leaf::Element(le) => {
            le.set_id(idx as i32);
            le.set_ltype(stype);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the child \
                 leaf of '{}'",
                child_name
            )));
        }
    }
    ctbranch.leaves.push(leaf);

    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(0);
    cbranch.set_parent_class_name(parent_class);
    cbranch.set_class_metadata(chksum, clsver);
    cbranch.set_split_streamer_meta(idx as i32, stype);

    Ok(WBranch::new_split_child(Branch::Element(cbranch)))
}

/// The fully-validated, fully-built child hierarchy of a split branch,
/// WITHOUT its per-entry iterator (Lot 7c-3).
///
/// Produced by
/// [`WSplitBranch::prepare_split_branch`](WSplitBranch::prepare_split_branch),
/// which mutates nothing on the tree and never consumes the iterator;
/// completed into a [`WSplitBranch`] by [`WSplitBranch::from_prepared`] once
/// the iterator is available. This split lets [`WriterTree::new_branch`]
/// attempt the split build and fall back to the unsplit writer on `Err`
/// without a panicking dispatch and without a double iterator consumption,
/// and it carries the [`SplitPreparation`] streamer buffer so the tree only
/// receives the `TStreamerInfo` records of a FULLY successful build.
pub(crate) struct PreparedSplitBranch<'a> {
    /// Parent split branch (`Branch::Element`), children already attached as
    /// clones (exactly the state [`WSplitBranch::from_prepared`] boxes).
    branch: Branch,
    /// The live child branches of the parent, in field order.
    children: Vec<SplitChild<'a>>,
    /// ROOT class name of the split struct.
    class_name: String,
    /// `fSplitLevel` of the parent branch.
    split_level: i32,
    /// Tree name baked into every child basket key.
    tree_name: String,
    /// `TStreamerInfo` records collected during the build (buffered, NOT yet
    /// registered on the tree; applied by
    /// [`WriterTree::register_split_streamers`] on success only).
    streamers: Vec<crate::rdict::StreamerInfo>,
}

impl PreparedSplitBranch<'_> {
    /// Drain the buffered `TStreamerInfo` records (Lot 7c-3) so the caller
    /// ([`WriterTree::new_branch`]) can register them on the tree BEFORE
    /// moving this value into [`WSplitBranch::from_prepared`] (which does not
    /// carry the buffer over to the writer).
    pub(crate) fn take_streamers(&mut self) -> Vec<crate::rdict::StreamerInfo> {
        std::mem::take(&mut self.streamers)
    }
}

impl<'a> WSplitBranch<'a> {
    /// Build a split branch writer for a flat custom struct `U`.
    ///
    /// Composes [`prepare_split_branch`](Self::prepare_split_branch) (the
    /// fallible validation + child build, which mutates nothing on the tree
    /// before it succeeds) and [`from_prepared`](Self::from_prepared) (the
    /// infallible iterator boxing), so [`WriterTree::new_branch`] and
    /// [`WriterTree::new_branch_with_split`] share one source of truth.
    ///
    /// Returns `Err(crate::Error::Format(_))` (never panics, never silently
    /// downgrades) for a non-struct type or for a struct carrying any field
    /// kind that is not a primitive scalar, a 1D fixed-size array of
    /// primitives, a `std::string` or a 1D `std::vector` of
    /// primitives/`std::string` (Lot 7b: nested struct fields are still
    /// rejected).
    pub(crate) fn new<U>(
        name: &str,
        it: impl Iterator<Item = U> + 'a,
        tree: &mut WriterTree<'a>,
        split_level: i32,
    ) -> crate::Result<Self>
    where
        U: Marshaler + 'a,
    {
        let mut prepared = Self::prepare_split_branch::<U>(name, tree, split_level)?;
        // Apply the buffered streamer infos only once the whole build
        // succeeded (Lot 7c-3).
        for si in prepared.take_streamers() {
            tree.add_streamer(si);
        }
        Ok(Self::from_prepared(prepared, it))
    }

    /// Build a [`PreparedSplitBranch`] for the custom struct `U`: the full
    /// split validation plus the construction of the whole child branch
    /// hierarchy, WITHOUT touching the tree and WITHOUT consuming the
    /// iterator (Lot 7c-3).
    ///
    /// This is the fallible half of [`WSplitBranch::new`], factored out so
    /// [`WriterTree::new_branch`] can attempt the split build and fall back
    /// to the unsplit writer when it returns `Err` (a primitive, `String`,
    /// `Vec<T>`, `[T; N]` or a struct carrying a field ROOT cannot split),
    /// without a panicking dispatch and without the failed attempt leaving
    /// streamer records behind: every `TStreamerInfo` the build collects is
    /// buffered in the [`SplitPreparation`] carried by the prepared branch
    /// and only applied to the tree (by
    /// [`WriterTree::register_split_streamers`]) once the build fully
    /// succeeded.
    ///
    /// Returns `Err(crate::Error::Format(_))` (never panics) for a non-struct
    /// type or for a struct carrying any field kind the split writer does
    /// not support.
    pub(crate) fn prepare_split_branch<U>(
        name: &str,
        tree: &mut WriterTree<'a>,
        split_level: i32,
    ) -> crate::Result<PreparedSplitBranch<'a>>
    where
        U: Marshaler + 'a,
    {
        let kind = U::kind();
        let fields = match &kind {
            MarshallerKind::Struct { fields } => fields,
            _ => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: type '{}' is not a flat custom struct; \
                     split writing requires a struct of primitive scalars, 1D fixed-size \
                     arrays of primitives, std::string and 1D std::vector of \
                     primitives/std::string",
                    std::any::type_name::<U>()
                )));
            }
        };

        // Split-struct validation (Lot 7b/7c-1/7c-2): every field must be a
        // primitive scalar, a 1D fixed-size array of primitives, a
        // `std::string`, a 1D `std::vector` of primitives / `std::string`, a
        // nested custom struct (Lot 7c-1: split into a `kObjectNode`
        // sub-hierarchy when the remaining split level exceeds 1, single
        // unsplit leaf otherwise), a `[Inner; N]` fixed array of a nested
        // struct (single unsplit leaf at any split level) or a `Vec<Inner>`
        // of nested structs (Lot 7c-2: split into a `kSTLNode` +
        // `kSTLMemberNode` hierarchy at a remaining level `>= 2`, single
        // unsplit leaf at level 1).
        //
        // A `Vec<Inner>` element struct whose own fields ROOT cannot split
        // inside a member node (nested struct, `[Sub; N]` of structs, `Vec<T>`)
        // is rejected by `validate_stl_element_fields` when the hierarchy is
        // built, NOT here, so this loop only rejects the genuinely
        // unsupported shapes.
        for f in fields {
            if let Some(ve) = &f.vec {
                // A 1D `Vec<T>` of primitives / `std::string` is a plain
                // variable-length leaf child (Lot 7b). A `Vec<Inner>` of
                // nested structs carries BOTH the `vec` collection descriptor
                // and the `nested` struct descriptor (the derive emits both;
                // the streamer builder dispatches on the `vec` arm) and is
                // split by `build_stl_vec_child` (Lot 7c-2).
                let is_vec_of_nested_structs = ve.inner_class_name.is_some() && f.nested.is_some();
                if !is_vec_of_nested_structs && f.nested.is_some() {
                    // A `Vec<T>` field with a `nested` descriptor but WITHOUT
                    // `inner_class_name` is a malformed manual descriptor
                    // (no element class to split into columns): reject it.
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' carries \
                         both a vector and a nested struct descriptor without an element class \
                         name, which split writing does not support",
                        f.name,
                        std::any::type_name::<U>()
                    )));
                }
            } else if f.nested.is_none()
                && f.root_type != "string"
                && crate::rdict::streamers::basic_type_info(f.root_type).is_none()
            {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' has \
                     unsupported type '{}' for split writing (only primitive scalars, 1D \
                     fixed-size arrays of primitives, std::string, 1D std::vector of \
                     primitives/std::string, nested custom structs and [Inner; N] arrays \
                     are supported)",
                    f.name,
                    std::any::type_name::<U>(),
                    f.root_type
                )));
            }
        }

        // `U::class_name()` returns an owned `String` (derive generates
        // `String::from(...)`); the `TBranchElement` constructors take owned
        // names, so keep the local owned and clone where a second copy is
        // needed (child `fParentName`).
        let class_name = U::class_name();

        // Streamer infos of the struct (a flat struct has no nested levels by
        // construction of the validation above, so this is the root record
        // only). The parent branch carries its checksum/class version.
        let all = make_all_streamer_infos_for_marshaler_type::<U>()
            .map_err(|e| crate::Error::Format(e.to_string()))?;
        let streamer = all[0].clone();
        // Buffer the streamer infos in the build context instead of pushing
        // them straight into the tree: a later build step may still fail
        // (the split `Vec<Inner>` element / nested struct validations), and
        // the tree must stay untouched so a `new_branch` fallback does not
        // double-register them (Lot 7c-3).
        let mut prep = SplitPreparation::new(tree);
        for si in &all {
            prep.add_streamer(si.clone());
        }
        let (chksum, clsver) = (streamer.chksum(), streamer.clsver());

        // --- parent split branch -------------------------------------------
        let mut ptbranch = TBranch::new(name.to_string());
        ptbranch.iobits = prep.iobits;
        ptbranch.basket_size = prep.basket_size;
        ptbranch.max_baskets = DEFAULT_MAX_BASKETS;
        // ROOT's split parent never fills its own basket: `fWriteBasket`
        // stays 0 and `fBasketEntry` holds a single entry (0).
        ptbranch.basket_entry.push(0);
        ptbranch.split_level = split_level;
        ptbranch.entry_offset_len = 1000;
        ptbranch.named.title = name.to_string();

        // Placeholder parent leaf: ROOT writes one leaf named after the
        // parent branch itself (`fLen = 1`, `fLenType = 0`, `fID = -2`,
        // `fLeafType = -1`, probe `LEAF name='evt' ... id=-2 leaf_type=-1`).
        // Build it directly (instead of `Leaf::new::<U>`, which stamps the
        // whole-struct `sizeof` into `fLenType`) with the probe's exact
        // placeholder metadata.
        let mut parent_leaf = Leaf::Element(LeafElement::new(
            TLeaf::default()
                .with_name(name.to_string())
                .with_title(name.to_string())
                .with_len(1)
                .with_etype(0),
        ));
        match &mut parent_leaf {
            Leaf::Element(le) => {
                le.set_id(-2);
                le.set_ltype(-1);
            }
            _ => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: internal error building the parent \
                     placeholder leaf of '{}'",
                    name
                )));
            }
        }
        ptbranch.leaves.push(parent_leaf);

        let mut branch = TBranchElement::new(class_name.clone(), ptbranch);
        // Probe: parent `fType = 0`, `fStreamerType = -1`, `fID = -2`.
        branch.set_branch_element_type(0);
        branch.set_split_streamer_meta(-2, -1);
        branch.set_parent_class_name("");
        branch.set_class_metadata(chksum, clsver as i16);
        // The split parent is a top-level tree entry.
        branch.set_is_top_level(Some(true));

        // --- child branches, one per field ---------------------------------
        // ROOT `Unroll` naming (probe-confirmed): a parent name without a
        // trailing dot yields bare child names (`"evt"` -> `"id"`, `"pos[3]"`),
        // a parent name ending with a dot yields `<parent>.<field>`.
        let mut children: Vec<SplitChild<'a>> = Vec::with_capacity(fields.len());
        let dot_prefix = if name.ends_with('.') {
            name.trim_end_matches('.').to_string()
        } else {
            String::new()
        };
        build_split_children(
            fields,
            &streamer,
            &SplitCtx {
                class_name: &class_name,
                chksum,
                clsver: clsver as i16,
                // ROOT `Unroll` splitlevel propagation (probe-confirmed,
                // ROOT 6.40.06 `TBranchElement::Unroll`): a direct child of
                // a split parent carries `parent_level - 1` (probe:
                // `evt_s99.id` sl = 98 at parent 99, `evt_s1.id` sl = 0 at
                // parent 1).
                child_level: if split_level > 0 { split_level - 1 } else { 0 },
                dot_prefix: &dot_prefix,
            },
            &mut prep,
            &mut children,
            split_level,
        )?;

        // Attach the child branches to the parent `fBranches` right away, as
        // clones: the clones carry the metadata (and the leaves) the parent
        // serializes, and the tree's `fLeaves` array references THE SAME
        // clone leaf objects by `RefKey::Ptr` (see `child_leaf_addresses`),
        // so ROOT's reference table deduplicates them into one leaf per
        // field.
        let attached: Vec<Branch> = children.iter().map(split_child_branch).collect();
        let mut branch = Branch::Element(branch);
        branch.set_branches(attached);

        Ok(PreparedSplitBranch {
            branch,
            children,
            class_name,
            split_level,
            tree_name: prep.tree_name,
            streamers: prep.streamers,
        })
    }

    /// Finish a prepared split branch by boxing the type-erased iterator
    /// (Lot 7c-3): the infallible half of [`WSplitBranch::new`].
    ///
    /// The iterator is consumed EXACTLY once, here: [`WriterTree::new_branch`]
    /// calls [`prepare_split_branch`](Self::prepare_split_branch) first (which
    /// never touches the iterator) and only on success passes the iterator to
    /// this method, so the fallback path (`WBranch::new`) consumes the very
    /// same iterator in the other branch of the dispatch.
    pub(crate) fn from_prepared<U>(
        prepared: PreparedSplitBranch<'a>,
        it: impl Iterator<Item = U> + 'a,
    ) -> Self
    where
        U: Marshaler + 'a,
    {
        Self {
            branch: prepared.branch,
            children: prepared.children,
            iterator: Box::new(TypedSplitFieldIter { iter: it }),
            class_name: prepared.class_name,
            split_level: prepared.split_level,
            tree_name: prepared.tree_name,
            seek_pdir: 0,
        }
    }

    /// Write one entry: pull the next struct item and push every field to its
    /// child branch. Returns the number of bytes written to the baskets, or
    /// `None` when the iterator is exhausted.
    ///
    /// The type-erased iterator and the children are `mem::swap`ped out of
    /// `self` for the duration of the pull (and swapped back afterwards), so
    /// the iterator's `split` / `children` arguments can borrow both without
    /// conflicting borrows on `self`.
    pub(crate) fn write(
        &mut self,
        _tree: &mut WriterTree<'a>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<Option<i32>> {
        self.seek_pdir = seek_pdir;

        // Pull the next struct item through the type-erased field iterator:
        // the entry bytes are pushed to each child branch's current basket
        // (creating a new one on demand) and the child branch/leaf
        // bookkeeping (entries, offsets, basket_size overflow) is updated.
        let mut iterator = std::mem::replace(&mut self.iterator, Box::new(NeverSplitFieldIter));
        let mut children = std::mem::take(&mut self.children);
        let ret = iterator.fill_next(self, file, seek_pdir, &mut children);
        // ROOT's split parent counts its entries (`TBranchElement::FillImpl`
        // does `++fEntries` for a split parent with sub-branches), so the
        // parent branch carries the number of entries written.
        let entries = children.first().map(|c| c.entries()).unwrap_or(0);
        self.branch.tbranch_mut().entries = entries;
        self.iterator = iterator;
        self.children = children;

        ret
    }

    /// Flush every child branch's current basket (called at tree close).
    pub(crate) fn flush_children(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        for child in self.children.iter_mut() {
            child.flush_child(file)?;
        }
        Ok(())
    }

    /// Re-clone the (now final) child branches into the parent `fBranches`
    /// right before the tree is marshalled (Lot 7a split writing).
    ///
    /// The attachment built by [`WSplitBranch::new`] is a snapshot: entries,
    /// basket bookkeeping and basket byte counts keep accumulating in the
    /// writer's live child branches afterwards, so the attachment is stale by
    /// the time the tree is serialized. This method refreshes it (after every
    /// child basket has been flushed) so the marshalled parent carries the
    /// final child branch state, and the tree's `fLeaves` array references
    /// the same clone leaf objects (`child_leaf_addresses`).
    pub(crate) fn attach_children(&mut self) {
        let attached: Vec<Branch> = self.children.iter().map(split_child_branch).collect();
        self.branch.set_branches(attached);
    }
}

/// Clone the serialized `Branch` of a live `SplitChild` (Lot 7c-1: recursing
/// into the `kObjectNode` groups' children so the parent `fBranches` carries
/// the final state of the whole sub-hierarchy).
fn split_child_branch(child: &SplitChild<'_>) -> Branch {
    match child {
        SplitChild::Leaf { child, .. } => child.branch().clone(),
        SplitChild::Group { branch, children } => {
            let mut b = (**branch).clone();
            let attached: Vec<Branch> = children.iter().map(split_child_branch).collect();
            b.set_branches(attached);
            b
        }
        // A split `Vec<Inner>` (Lot 7c-2) yields ONE branch too: the
        // `kSTLNode` count branch, with every `kSTLMemberNode` column attached
        // into its OWN `fBranches` (ROOT `TBranchElement::Unroll` does the
        // same for a split `std::vector`, so the members are sub-branches of
        // the STL node and NOT siblings in the parent's `fBranches`).
        SplitChild::StlVec {
            count_branch,
            members,
            ..
        } => {
            let mut b = count_branch.branch().clone();
            let attached: Vec<Branch> = members.iter().map(|(_, m)| m.branch().clone()).collect();
            b.set_branches(attached);
            b
        }
    }
}

impl SplitChild<'_> {
    /// The serialized `Branch` of this child (a leaf branch writer for a
    /// `Leaf` child, the `kObjectNode` branch itself for a `Group`, the
    /// `kSTLNode` count branch for a `StlVec`).
    #[cfg(test)]
    pub(crate) fn branch(&self) -> &Branch {
        match self {
            SplitChild::Leaf { child, .. } => child.branch(),
            SplitChild::Group { branch, .. } => branch,
            SplitChild::StlVec { count_branch, .. } => count_branch.branch(),
        }
    }
}

/// Whether a ROOT C++ type name denotes an unsigned builtin (the leaf carries
/// the `fIsUnsigned` flag, probe: `mask` ushort -> `unsigned=1`).
fn is_unsigned_root_type(root_type: &str) -> bool {
    matches!(
        root_type,
        "uint8_t"
            | "uint16_t"
            | "unsigned char"
            | "uint32_t"
            | "unsigned int"
            | "uint64_t"
            | "UChar_t"
            | "UShort_t"
            | "UInt_t"
            | "ULong64_t"
    )
}

/// Element size in bytes of a ROOT C++ builtin type, stored in the leaf
/// `fLenType` field (`TLeaf::fLenType`; the leaf `fType` carries the
/// `TBranchElement::fStreamerType` streamer element type code instead, see
/// `WSplitBranch::new`).
fn field_element_size(root_type: &str) -> i32 {
    match crate::rdict::streamers::basic_type_info(root_type) {
        Some((_, size)) => size,
        None => 0,
    }
}

/// `TLeaf` title of a split child leaf: exactly the child branch name (probe:
/// `CLEAF name='pos' title='pos[3]'`, `CLEAF name='id' title='id'`) — the
/// `[N]` array dimension is already part of the child branch name.
fn child_leaf_title(child_name: &str, _f: &crate::rbytes::StructField) -> String {
    child_name.to_string()
}

/// Resolve the `TBranchElement::fStreamerType` of a split child branch from
/// the streamer element at index `idx` of the struct's `TStreamerInfo`:
/// ROOT writes `TStreamerElement::GetType()` (the element `fType` code, e.g.
/// 3 `kInt`, 5 `kFloat`, 25 `kOffsetL + kFloat` for `float[N]`). STL fields
/// resolve to 300 (`kSTL`): `TStreamerSTL` elements and `TStreamerSTLstring`
/// elements (whose constructor sets `fType = kSTL`, Lot 7b probe) both carry
/// 300, matching the probe's `streamertype=300` on every STL child branch.
fn field_streamer_type(streamer: &crate::rdict::StreamerInfo, idx: usize) -> Option<i32> {
    let element = streamer.element_by_id(idx)?;
    Some(element.element().etype().to_i32())
}

/// Raw memory address key of a leaf object, matching the `RefKey::Ptr` used
/// by `WriterTree::marshal` and `TBranch::marshal` when serializing it.
fn leaf_ptr(leaf: &Leaf) -> usize {
    std::ptr::from_ref(leaf) as usize
}

/// The `RefKey` a leaf is serialized under when building the `TTree::fLeaves`
/// array and the `TBranch::fLeaves` arrays: the raw address key, matching the
/// `RefKey::Ptr` `TBranch::marshal` and `WriterTree::marshal` use. Both walk
/// the SAME post-`attach_children` clone objects, so the addresses agree and
/// the `refs_p` reference table deduplicates the tree-level entries against
/// the branch-level ones (Lot 7c-2: the `kSTLNode` count leaf is serialized
/// inline in the kSTLNode's own `fLeaves`, no synthetic key needed).
fn leaf_key(leaf: &Leaf) -> RefKey {
    RefKey::Ptr(leaf_ptr(leaf))
}

// ---------------------------------------------------------------------------
// Lot 7c-1: recursive split children (nested custom structs and
// `[Inner; N]` fixed arrays)
// ---------------------------------------------------------------------------

/// A child of a split `TBranchElement` hierarchy (Lot 7c-1): either a plain
/// leaf branch (`TBranchElement` `fType = 0`, one basket) or a nested-struct
/// `kObjectNode` sub-branch (`TBranchElement` `fType = 2`,
/// `fStreamerType = 62` `kAny`, `fEntryOffsetLen = 1000`, no leaves of its
/// own, no basket) grouping its own recursive leaf sub-branches.
pub(crate) enum SplitChild<'a> {
    /// Plain leaf child branch (primitive scalar, `String`, 1D fixed array
    /// of primitives, unsplit nested struct or `[Inner; N]` field): one
    /// basket writer driven through `Marshaler::marshal_field_path` with the
    /// field path of its leaf.
    Leaf {
        /// Path of the addressed field, relative to the struct of the
        /// closest enclosing split parent (`WSplitBranch::path`).
        path: Vec<usize>,
        /// The leaf branch writer (basket machinery; boxed: `WBranch` is
        /// large, boxing keeps the enum size close to the `Group` variant's).
        child: Box<WBranch<'a>>,
    },
    /// Nested-struct `kObjectNode` sub-branch (ROOT `TBranchElement::Init`
    /// with `fSplitLevel > 1`): its own recursive children, all leaves with
    /// `fSplitLevel = 0` (ROOT `Unroll` is called with splitlevel 0 inside
    /// the object node, deep probe: every field of a `kObjectNode` is a
    /// single leaf branch regardless of the node's own split level).
    Group {
        /// The `kObjectNode` branch itself (`fType = 2`, no basket: the
        /// parent counts the entries for a sub-branch-bearing branch; boxed:
        /// `Branch` is larger than the `Leaf` variant).
        branch: Box<Branch>,
        /// Recursive children of the `kObjectNode`, in field order (boxed:
        /// a deep hierarchy would otherwise make the `Group` variant much
        /// larger than the `Leaf` variant).
        children: Box<[SplitChild<'a>]>,
    },
    /// Split `std::vector<Inner>` column hierarchy (Lot 7c-2): a ROOT
    /// `kSTL` (`TStreamerSTL`) split parent branch (`TBranchElement`
    /// `fType = 4`, `fStreamerType = 300`, `fSplitLevel = parent_level - 1`)
    /// whose basket payload is the bare big-endian `i32` element count of
    /// each entry, plus one `kSTLMemberNode` (`fType = 41`) child branch per
    /// splittable element field, each carrying that field's values across the
    /// whole entry's vector.
    ///
    /// This is the only `SplitChild` variant owning MORE THAN ONE branch:
    /// [`split_child_branch`] attaches every member `Branch` into the
    /// `kSTLNode`'s own `fBranches`, so the variant still yields exactly one
    /// `Branch` to the parent's `fBranches` (ROOT's `TBranchElement::Unroll`
    /// does the same for a split `std::vector`).
    ///
    /// Only emitted when the remaining split level is `>= 2`; at
    /// `split_level = 1` a `Vec<Inner>` stays a single unsplit leaf
    /// ([`SplitChild::Leaf`], marshaled through
    /// `Marshaler::marshal_field_path` -> `write_struct_vec_nested_member`).
    StlVec {
        /// Full 0-based field path of the `Vec<Inner>` field, relative to the
        /// TOP-level struct item (same convention as
        /// [`SplitChild::Leaf::path`]): addressed by
        /// `Marshaler::marshal_vec_len` / `marshal_vec_element_field`.
        path: Vec<usize>,
        /// The `kSTLNode` branch writer (its own basket holds the element
        /// counts; boxed: `WBranch` is large).
        count_branch: Box<WBranch<'a>>,
        /// The `kSTLMemberNode` column writers, one per splittable element
        /// field, in the element struct's declaration order. Each entry is
        /// `(field index inside the element struct, branch writer)`.
        members: Vec<(usize, WBranch<'a>)>,
        /// Maximum `vec.len()` seen across every entry so far, propagated to
        /// the ROOT `fMaximum` of the `kSTLNode` AND of every
        /// `kSTLMemberNode` on flush (ROOT `TBranchElement::fMaximum` bounds
        /// the container size its reader accepts:
        /// `if ((n < 0) || (n > fMaximum)) Error(...)`). `0` when the vector
        /// was never non-empty.
        max_len: i32,
    },
}

/// Write-side context of a split branch being BUILT (Lot 7c-3): the tree
/// metadata the child branch builders read (I/O features, basket size, tree
/// name) plus the `TStreamerInfo` records collected during the build.
///
/// The streamer records are BUFFERED here instead of being pushed straight
/// into the tree (the previous `WriterTree::add_streamer` behaviour) so a
/// build that fails half-way — for instance an element field of a split
/// `Vec<Inner>` that ROOT cannot split — leaves the tree untouched.
/// [`WriterTree::new_branch`] then falls back to the unsplit writer
/// (which registers its own streamer infos) without the failed split attempt
/// having double-registered them: `RootFileStreamerInfoContext::push` does
/// not dedup, only the file-level `add_streamer_info` deduplicates by name
/// at tree close. The buffered records are applied to the tree by
/// [`WriterTree::register_split_streamers`] once the split build succeeded.
struct SplitPreparation {
    /// `TioFeatures` (`TBranch::fIobits`) of the owning tree.
    iobits: crate::rtree::tree::tio_features::TioFeatures,
    /// Basket size (in bytes) of the owning tree (clamped by the builders).
    basket_size: i32,
    /// Name of the owning tree (baked into every child basket key).
    tree_name: String,
    /// `TStreamerInfo` records collected while building the split children.
    streamers: Vec<crate::rdict::StreamerInfo>,
}

impl SplitPreparation {
    /// Create the build context from the tree metadata the child branch
    /// builders read, with an empty streamer buffer.
    fn new(tree: &WriterTree<'_>) -> Self {
        Self {
            iobits: tree.iobits(),
            basket_size: tree.basket_size(),
            tree_name: tree.name().to_string(),
            streamers: Vec::new(),
        }
    }

    /// Buffer one `TStreamerInfo` record collected while building the split
    /// children (applied to the tree only when the whole build succeeded).
    fn add_streamer(&mut self, si: crate::rdict::StreamerInfo) {
        self.streamers.push(si);
    }
}

/// Class-level metadata shared by every `TBranchElement` child of a split
/// hierarchy (ROOT `Unroll`: the child branches carry the parent class name
/// and the parent class `TStreamerInfo` checksum/class version).
struct SplitCtx<'a> {
    /// Name of the class the struct item being written belongs to.
    class_name: &'a str,
    /// `fCheckSum` of the owning class `TStreamerInfo`.
    chksum: u32,
    /// `fClassVersion` of the owning class `TStreamerInfo`.
    clsver: i16,
    /// `fSplitLevel` carried by the children of this class (ROOT `Unroll`:
    /// a direct child of a split parent carries `parent_level - 1`; inside
    /// a `kObjectNode` — unrolled with `child_level = 0` — every leaf child
    /// carries 0; `[Inner; N]` always carries 0, ROOT `CannotSplit`).
    child_level: i32,
    /// Name prefix prepended to every child branch name (ROOT `Unroll`
    /// naming: a parent named `"hits."` produces `"hits.id"`; inside a
    /// `kObjectNode` the node's own name plays this role).
    dot_prefix: &'a str,
}

impl SplitCtx<'_> {
    /// The per-level context of a nested struct unrolled inside a
    /// `kObjectNode`: the `kObjectNode`'s own name is the name prefix of
    /// its children, ROOT `Unroll` is called with splitlevel 0 (every leaf
    /// child carries 0) and the leaf children carry the nested class's own
    /// `TStreamerInfo` checksum/class version.
    fn group_child<'s>(
        &self,
        streamer: &'s crate::rdict::StreamerInfo,
        class_name: &'s str,
        dot_prefix: &'s str,
    ) -> SplitCtx<'s> {
        SplitCtx {
            class_name,
            chksum: streamer.chksum(),
            clsver: streamer.clsver() as i16,
            child_level: 0,
            dot_prefix,
        }
    }
}

/// A `SplitCtx` paired with the `TStreamerInfo` of the unrolled struct: the
/// streamer is the per-level metadata source (`chksum`/`clsver` of the
/// children and the leaf element types), so `unroll_group_fields` does not
/// need it as a separate parameter.
struct StreamedSplitCtx<'a, 'b> {
    ctx: &'b SplitCtx<'a>,
    streamer: &'b crate::rdict::StreamerInfo,
}

/// Per-field metadata threaded through the recursive split-child builders
/// (`build_split_children` / `unroll_group_fields` / `build_kobject_node`):
/// the field index of the field being built and the `TStreamerInfo` whose
/// element index is that field.
struct SplitLeafCtx<'b> {
    /// Index of the field in its owning struct's `TStreamerInfo`.
    idx: usize,
    /// `TStreamerInfo` of the field's owning class.
    streamer: &'b crate::rdict::StreamerInfo,
}

impl std::fmt::Debug for SplitChild<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SplitChild::Leaf { path, child } => f
                .debug_struct("SplitChild::Leaf")
                .field("path", path)
                .field("child", child)
                .finish(),
            SplitChild::Group { branch, children } => f
                .debug_struct("SplitChild::Group")
                .field("branch", branch)
                .field("children", children)
                .finish(),
            SplitChild::StlVec {
                path,
                count_branch,
                members,
                max_len,
            } => f
                .debug_struct("SplitChild::StlVec")
                .field("path", path)
                .field("count_branch", count_branch)
                .field("members", members)
                .field("max_len", max_len)
                .finish(),
        }
    }
}

impl<'a> SplitChild<'a> {
    /// Flush the baskets of this child at tree close (a `Group` recurses
    /// into its children, a `StlVec` flushes its count branch and every
    /// member column after syncing the ROOT `fMaximum`).
    fn flush_child(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        match self {
            SplitChild::Leaf { child, .. } => child.flush_split_child(file),
            SplitChild::Group { children, .. } => {
                for c in children.iter_mut() {
                    c.flush_child(file)?;
                }
                Ok(())
            }
            SplitChild::StlVec {
                count_branch,
                members,
                max_len,
                ..
            } => {
                sync_stl_max_len(count_branch, *max_len)?;
                for (_, m) in members.iter_mut() {
                    sync_stl_max_len(m, *max_len)?;
                }
                count_branch.flush_split_child(file)?;
                for (_, m) in members.iter_mut() {
                    m.flush_split_child(file)?;
                }
                Ok(())
            }
        }
    }

    /// Count the entries of this child subtree (a `Group` takes the number
    /// of its first child, matching ROOT's sub-branch entry counting).
    fn entries(&self) -> i64 {
        match self {
            SplitChild::Leaf { child, .. } => child.branch().tbranch().entries,
            SplitChild::Group { children, .. } => {
                children.first().map(|c| c.entries()).unwrap_or(0)
            }
            // The `kSTLNode` count branch and every member column are filled
            // once per entry, so they all carry the same entry count.
            SplitChild::StlVec { count_branch, .. } => count_branch.branch().tbranch().entries,
        }
    }
}

/// Propagate the maximum element count of a split `Vec<Inner>` column to the
/// ROOT `fMaximum` of its `TBranchElement` (Lot 7c-2).
///
/// ROOT bounds the container size its read path accepts by `fMaximum`
/// (`TBranchElement::ReadLeaves`: `if ((n < 0) || (n > fMaximum)) Error(...)`
/// in root-6.40.06 `TBranchElement.cxx:4353`), and
/// `TLeafElement::GetMaximum()` simply delegates to the owning branch
/// (`TLeafElement.h:57`), so ONE write per branch covers both the branch and
/// its leaf: `TLeaf` itself has no serialized `fMaximum` and
/// `TLeaf::GetMaximum()` is hardcoded `return 0` (`TLeaf.h:137`).
fn sync_stl_max_len(branch: &mut WBranch<'_>, max_len: i32) -> crate::riofs::Result<()> {
    match branch.branch_mut_element() {
        Some(el) => {
            el.set_maximum(max_len);
            Ok(())
        }
        None => Err(crate::riofs::Error::Rbytes(crate::rbytes::Error::Misc(
            format!(
                "WBranch: split Vec<Inner> column '{}' is not a TBranchElement, \
                 cannot sync its ROOT fMaximum",
                branch.branch().name()
            ),
        ))),
    }
}

/// Write the field `idx` of one struct item `item` into the `SplitChild`
/// `child` of a split parent whose struct item sits at `base` (empty path
/// at the top level): a leaf child marshals `marshal_field_path(base ++
/// path)`; a `Group` (nested-struct `kObjectNode`, ELIDED model) resolves
/// the nested struct item once (`item.marshal_field_path(base ++ [idx])`,
/// frame discarded — the descriptor lookup validates the path) and recurses
/// into its children with it.
fn write_split_child<T>(
    idx: usize,
    child: &mut SplitChild<'_>,
    item: &T,
    base: &[usize],
    split: &WSplitBranch<'_>,
    file: &mut RootFile,
    seek_pdir: i64,
) -> crate::riofs::Result<i32>
where
    T: Marshaler + Sized,
{
    let mut full_path = base.to_vec();
    full_path.push(idx);
    match child {
        SplitChild::Leaf { path, child } => {
            // The leaf's `path` is the FULL field path of the leaf relative
            // to the TOP struct item (a `kObjectNode` group child carries
            // the group's field index prepended by `unroll_group_fields`),
            // so the write loop marshals through it directly instead of the
            // growing `base` (which would be wrong inside a group: the
            // group's own children are not indexed from the group struct).
            child.write_split_field_path(path, item, split, file, seek_pdir)
        }
        SplitChild::Group { children, .. } => {
            // Resolve the nested struct type of this `kObjectNode` once per
            // entry: the recursive leaf children marshal their own bytes
            // from the same item through `marshal_field_path` (the frame is
            // not written here, only the descriptor lookup validates).
            item.marshal_field_path(&full_path, &mut WBuffer::new(0))
                .map_err(crate::riofs::Error::Rbytes)?;
            let mut total = 0i32;
            for c in children.iter_mut() {
                let n = write_split_child(0, c, item, &full_path, split, file, seek_pdir)?;
                total += n;
            }
            Ok(total)
        }
        SplitChild::StlVec {
            path,
            count_branch,
            members,
            max_len,
        } => {
            // The `path` is the FULL field path of the `Vec<Inner>` field
            // relative to the TOP struct item (the same convention as
            // `SplitChild::Leaf::path`), so the count and the columns are
            // marshaled through it directly instead of the growing `base`.
            let (count, _) = item
                .marshal_vec_len(path, &mut WBuffer::new(0))
                .map_err(crate::riofs::Error::Rbytes)?;
            // ROOT keeps `fMaximum` up to date while filling
            // (`TBranchElement.cxx:1493`); the columns are synced on flush.
            *max_len = (*max_len).max(i32::try_from(count).unwrap_or(i32::MAX));

            let mut total = 0i32;
            // 1. The `kSTLNode` element-count column: a bare big-endian `i32`
            //    per entry, through the SAME split-child basket machinery as a
            //    leaf child (`entry_offset_len = 1000`, so the basket keeps an
            //    offset table; the count column always writes 4 bytes).
            {
                let n = count_branch.write_split_stl_len(count, split, file, seek_pdir)?;
                total += n;
            }
            // 2. Every `kSTLMemberNode` column, in element field order. A
            //    primitive column writes ZERO bytes when the vector is empty;
            //    `write_split_stl_member` records the entry offset and bumps
            //    the entry counters either way, so the basket stays readable.
            for (_, m) in members.iter_mut() {
                let n = m.write_split_stl_member(path, item, split, file, seek_pdir)?;
                total += n;
            }
            Ok(total)
        }
    }
}

/// Type-erased per-entry iterator of a split branch: pulls one struct item
/// from the underlying typed iterator and pushes every field to its child
/// branch basket.
pub(crate) trait SplitFieldIter {
    fn fill_next(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        children: &mut [SplitChild<'_>],
    ) -> crate::riofs::Result<Option<i32>>;
}

/// Adapter erasing the item type of a typed iterator of [Marshaler] struct
/// items for a split branch. Each entry is pushed to every child branch in
/// field order through `Marshaler::marshal_field`.
struct TypedSplitFieldIter<I>
where
    I: Iterator,
{
    iter: I,
}

impl<I> SplitFieldIter for TypedSplitFieldIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    fn fill_next(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        children: &mut [SplitChild<'_>],
    ) -> crate::riofs::Result<Option<i32>> {
        let Some(item) = self.iter.next() else {
            return Ok(None);
        };
        let mut total = 0i32;
        for (idx, child) in children.iter_mut().enumerate() {
            let n = write_split_child(idx, child, &item, &[], split, file, seek_pdir)?;
            total += n;
        }
        Ok(Some(total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtree::branch::tbranch::TBranch;

    fn make_string_leaf() -> Leaf {
        let mut b = TBranch::new("s".to_string());
        b.named.name = "s".to_string();
        Leaf::try_new::<String>(&b).expect("String leaf must build")
    }

    /// `TypedMarshalerIter` must pull items from the underlying iterator, marshal
    /// them directly into the `WBuffer` through the leaf, and return `Ok(None)`
    /// upon exhaustion, writing exactly the bytes `Leaf::write_to_buffer` would
    /// have written for the same values.
    #[test]
    fn typed_marshaler_iter_marshals_items_until_exhaustion() {
        let values: Vec<String> = vec![
            String::new(),
            "a".to_string(),
            "hello world".to_string(),
            "some longer string value for the leaf bookkeeping".to_string(),
        ];

        // reference: per-value byte sizes produced by the leaf path
        // (Leaf::write_to_buffer), computed one value at a time.
        let mut expected_sizes = Vec::new();
        for v in values.iter() {
            let mut ref_leaf = make_string_leaf();
            let mut expected = WBuffer::new(0);
            let n = ref_leaf.write_to_buffer(&mut expected, v).unwrap();
            assert_eq!(
                expected.p().len() as i64,
                n,
                "leaf byte count must match bytes written"
            );
            expected_sizes.push(n as usize);
        }

        // the iterator path shares one leaf across values (as WBranch::write does)
        let mut iter = TypedMarshalerIter {
            iter: values.iter().cloned(),
        };
        let mut leaf = make_string_leaf();
        let mut w = WBuffer::new(0);
        let mut count = 0;
        let mut sizes = Vec::new();
        while let Some(n) = iter.marshal_next(&mut w, &mut leaf).unwrap() {
            count += 1;
            sizes.push(n as usize);
        }

        assert_eq!(count, values.len(), "one item per input value");
        assert_eq!(
            w.p().len(),
            sizes.iter().sum::<usize>(),
            "total bytes written equals sum of per-item counts"
        );
        assert_eq!(
            sizes, expected_sizes,
            "per-item byte counts returned by marshal_next"
        );
    }

    /// The leaf must receive the items in order and its `TLeafC` bookkeeping
    /// (max / tleaf.len updates of `LeafC::write_to_buffer`) must be exercised
    /// through the shared-leaf path without errors.
    #[test]
    fn typed_marshaler_iter_updates_leaf_bookkeeping() {
        let values: Vec<String> = vec!["ab".to_string(), "abc".to_string(), "ab".to_string()];
        let mut iter = TypedMarshalerIter {
            iter: values.iter().cloned(),
        };
        let mut leaf = make_string_leaf();

        let mut w = WBuffer::new(0);
        let mut total = 0i64;
        while let Some(n) = iter.marshal_next(&mut w, &mut leaf).unwrap() {
            total += n;
        }
        assert_eq!(total as usize, w.p().len(), "sum of returned sizes");

        match &leaf {
            Leaf::C(_) => {
                // TLeafC string leaf: etype is the size of the Rust String
                // struct; the shared-leaf write path must have updated the
                // leaf bookkeeping without errors (checked via write results).
                assert_eq!(leaf.etype(), std::mem::size_of::<String>() as i32);
            }
            _ => panic!("expected a Leaf::C for String values"),
        }
    }

    /// An exhausted iterator must keep returning `Ok(None)`.
    #[test]
    fn typed_marshaler_iter_exhaustion_is_stable() {
        let mut iter = TypedMarshalerIter {
            iter: [1i32].iter().copied(),
        };
        let mut leaf =
            Leaf::try_new::<i32>(&TBranch::new("i".to_string())).expect("i32 leaf must build");
        let mut w = WBuffer::new(0);

        assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_some());
        assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_none());
        assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_none());
    }

    /// A manual `Marshaler` struct whose `StructField` metadata is invalid
    /// (unknown `root_type`) must NOT panic in `WriterTree::new_branch`
    /// (which keeps its infallible `-> ()` signature): the `rdict::Error`
    /// is deferred to `WBranch::write` and surfaces as
    /// `Err(crate::Error::Format(_))` from `WriterTree::write`.
    #[test]
    fn new_branch_with_invalid_struct_field_defers_error_to_write() {
        use crate::rbytes::{MarshallerKind, StructField};
        use crate::rtree::tree::WriterTree;

        // A minimal manual struct Marshaler carrying one field with an
        // unsupported root_type ("Complex128"): the streamer builder rejects
        // it with `rdict::Error::Unsupported`.
        struct BadStruct;
        impl Marshaler for BadStruct {
            fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
                unimplemented!("never marshalled: the branch errors before writing")
            }
            fn kind() -> MarshallerKind {
                MarshallerKind::Struct {
                    fields: vec![StructField {
                        name: "c",
                        root_type: "Complex128",
                        array_len: None,
                        vec: None,
                        nested: None,
                    }],
                }
            }
            fn root_code() -> String {
                "BadStruct".to_string()
            }
            fn class_name() -> String {
                "BadStruct".to_string()
            }
        }

        let mut tree = WriterTree::new("badtree");
        // Must not panic despite the invalid streamer metadata.
        tree.new_branch("bad", [BadStruct]);

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_bad_struct_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let err = tree.write(&mut file).unwrap_err();
        let _ = std::fs::remove_file(&path);

        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
        assert!(
            err.to_string().contains("Complex128"),
            "error must report the unsupported field type, got `{err}`"
        );
    }

    // -----------------------------------------------------------------------
    // Lot 7b: split writing of `String` / 1D `Vec<T>` fields
    // -----------------------------------------------------------------------

    /// The derive-generated `Marshaler` impl references `oxyroot::…` paths;
    /// alias the crate to itself so the derive output resolves inside the
    /// oxyroot crate itself.
    #[cfg(feature = "derive")]
    use crate as oxyroot;

    /// Probe-mirror struct of the ROOT 6.40.06 `SplitStlEvt` probe: a
    /// primitive scalar, a `std::string`, and `std::vector<T>` members of
    /// three different element kinds (integer, double, bool) plus a vector
    /// of strings — every field kind Lot 7b supports as a split child.
    #[cfg(feature = "derive")]
    #[derive(Marshaler)]
    #[oxyroot(class_name = "SplitStlEvt")]
    struct SplitStlEvt {
        id: i32,
        label: String,
        counts: Vec<i32>,
        weights: Vec<f64>,
        flags: Vec<bool>,
        tags: Vec<String>,
    }

    /// Build the split writer for `SplitStlEvt` named `name` (no entries, no
    /// write). The tree must be kept alive for the writer to be usable.
    #[cfg(feature = "derive")]
    fn make_split_stl<'a>(name: &str) -> (WriterTree<'a>, WSplitBranch<'a>) {
        let mut tree = WriterTree::new("t");
        let split = WSplitBranch::new::<SplitStlEvt>(name, std::iter::empty(), &mut tree, 1)
            .expect("split branch must accept String / Vec<T> fields");
        (tree, split)
    }

    /// The split validation must ACCEPT the Lot 7b field kinds: a `String`
    /// field and 1D `Vec<T>` fields of primitives / `String` elements build
    /// without error (both bare `"evt"` and trailing-dot `"evt_dot."`
    /// naming).
    #[test]
    #[cfg(feature = "derive")]
    fn split_validation_accepts_string_and_vec_fields() {
        let (tree, split) = make_split_stl("evt");
        assert_eq!(split.children().len(), 6, "one child per field");
        drop(split);
        drop(tree);

        let (tree, split) = make_split_stl("evt_dot.");
        let names: Vec<&str> = split.children().iter().map(|c| c.branch().name()).collect();
        assert_eq!(
            names,
            vec![
                "evt_dot.id",
                "evt_dot.label",
                "evt_dot.counts",
                "evt_dot.weights",
                "evt_dot.flags",
                "evt_dot.tags"
            ],
            "trailing-dot naming must keep the <parent>.<field> convention"
        );
        drop(split);
        drop(tree);
    }

    /// A struct with a nested custom struct field must be ACCEPTED by
    /// `new_branch_with_split` since Lot 7c-1: a nested struct field is
    /// split into a `kObjectNode` sub-hierarchy at `split_level > 1` and
    /// becomes a single unsplit leaf at `split_level = 1` (both build
    /// without error; the `Vec<Inner>` rejection stays, see
    /// `split_validation_rejects_vec_of_nested_structs`).
    #[test]
    #[cfg(feature = "derive")]
    fn split_validation_accepts_nested_struct_fields() {
        #[derive(Marshaler)]
        #[oxyroot(class_name = "InnerNS")]
        struct InnerNS {
            x: i32,
        }

        #[derive(Marshaler)]
        #[oxyroot(class_name = "WithNested")]
        struct WithNested {
            id: i32,
            inner: InnerNS,
        }

        // Lot 7c-1: a nested struct field is ACCEPTED (split into a
        // `kObjectNode` at `split_level > 1`, single unsplit leaf at
        // `split_level = 1`): both levels must build without error.
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", std::iter::empty::<WithNested>(), 1)
            .expect("nested struct field must be accepted at split_level 1");

        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", std::iter::empty::<WithNested>(), 99)
            .expect("nested struct field must be accepted at split_level 99");
    }

    /// Lot 7c-2: a `Vec<Inner>` field is ACCEPTED at every `split_level` —
    /// kept a single unsplit leaf at `split_level = 1`, split into a
    /// `kSTLNode` + `kSTLMemberNode` hierarchy at `split_level >= 2` — and at
    /// depth too (a nested struct whose own field is a `Vec<Inner>`), never a
    /// panic nor a silent downgrade.
    ///
    /// This REPLACES the pre-Lot-7c-2 assertion that such a field was
    /// rejected: the rejection is now scoped to an element struct whose own
    /// fields ROOT cannot split inside a member node (see
    /// `split_stl_vec_rejects_an_unsplittable_element_field` below), which is
    /// the strict subset of the old behaviour that still holds.
    #[test]
    #[cfg(feature = "derive")]
    fn split_validation_accepts_vec_of_nested_structs() {
        #[derive(Marshaler)]
        #[oxyroot(class_name = "InnerNV")]
        struct InnerNV {
            x: i32,
        }

        #[derive(Marshaler)]
        #[oxyroot(class_name = "WithNestedVec")]
        struct WithNestedVec {
            id: i32,
            inners: Vec<InnerNV>,
        }

        for split_level in [1, 2, 99] {
            let mut tree = WriterTree::new("t");
            tree.new_branch_with_split("evt", std::iter::empty::<WithNestedVec>(), split_level)
                .unwrap_or_else(|e| panic!("split_level {split_level}: {e:?}"));
        }

        // Accepted at depth too: a nested struct whose own field is a
        // `Vec<Inner>`.
        #[derive(Marshaler)]
        #[oxyroot(class_name = "DeepVecHolder")]
        struct DeepVecHolder {
            inner: WithNestedVec,
        }

        for split_level in [1, 2, 99] {
            let mut tree = WriterTree::new("t");
            tree.new_branch_with_split("evt", std::iter::empty::<DeepVecHolder>(), split_level)
                .unwrap_or_else(|e| panic!("split_level {split_level}: {e:?}"));
        }
    }

    /// Lot 7c-2: an element struct of a split `Vec<Inner>` whose own field
    /// ROOT cannot write inside a `kSTLMemberNode` column (a nested struct, a
    /// `[Sub; N]` of structs or a `Vec<T>`) must still be rejected with
    /// `Err(crate::Error::Format(_))`, never a panic nor unverified wire
    /// bytes.
    #[test]
    #[cfg(feature = "derive")]
    fn split_stl_vec_rejects_an_unsplittable_element_field() {
        // (a) a nested struct inside `Inner`.
        #[derive(Marshaler)]
        #[oxyroot(class_name = "SubSub")]
        struct SubSub {
            y: i32,
        }
        #[derive(Marshaler)]
        #[oxyroot(class_name = "InnerWithNested")]
        struct InnerWithNested {
            sub: SubSub,
        }
        #[derive(Marshaler)]
        #[oxyroot(class_name = "HolderA")]
        struct HolderA {
            id: i32,
            inners: Vec<InnerWithNested>,
        }
        for split_level in [2, 99] {
            let mut tree = WriterTree::new("t");
            let err = tree
                .new_branch_with_split("evt", std::iter::empty::<HolderA>(), split_level)
                .expect_err("a nested struct inside Inner must be rejected");
            assert!(
                matches!(err, crate::Error::Format(_)),
                "expected crate::Error::Format, got {err:?}"
            );
        }

        // (b) a `Vec<T>` inside `Inner`.
        #[derive(Marshaler)]
        #[oxyroot(class_name = "InnerWithVec")]
        struct InnerWithVec {
            xs: Vec<i32>,
        }
        #[derive(Marshaler)]
        #[oxyroot(class_name = "HolderB")]
        struct HolderB {
            id: i32,
            inners: Vec<InnerWithVec>,
        }
        for split_level in [2, 99] {
            let mut tree = WriterTree::new("t");
            let err = tree
                .new_branch_with_split("evt", std::iter::empty::<HolderB>(), split_level)
                .expect_err("a Vec<T> inside Inner must be rejected");
            assert!(
                matches!(err, crate::Error::Format(_)),
                "expected crate::Error::Format, got {err:?}"
            );
        }

        // (c) a `[Sub; N]` inside `Inner`.
        #[derive(Marshaler)]
        #[oxyroot(class_name = "InnerWithArr")]
        struct InnerWithArr {
            subs: [SubSub; 2],
        }
        #[derive(Marshaler)]
        #[oxyroot(class_name = "HolderC")]
        struct HolderC {
            id: i32,
            inners: Vec<InnerWithArr>,
        }
        for split_level in [2, 99] {
            let mut tree = WriterTree::new("t");
            let err = tree
                .new_branch_with_split("evt", std::iter::empty::<HolderC>(), split_level)
                .expect_err("a [Sub; N] inside Inner must be rejected");
            assert!(
                matches!(err, crate::Error::Format(_)),
                "expected crate::Error::Format, got {err:?}"
            );
        }
    }

    /// Lot 7c-2 depth rule at `split_level = 1`: a top-level `Vec<Inner>`
    /// stays a SINGLE unsplit leaf (`fType = 0`, `fStreamerType = 300`,
    /// `fSplitLevel = 0`) — no `kSTLNode`, no member columns.
    #[test]
    #[cfg(feature = "derive")]
    fn split_vec_stays_unsplit_at_level_one() {
        #[derive(Marshaler)]
        #[oxyroot(class_name = "HitS1")]
        struct HitS1 {
            det: i32,
        }
        #[derive(Marshaler)]
        #[oxyroot(class_name = "EvtS1")]
        struct EvtS1 {
            id: i32,
            hits: Vec<HitS1>,
        }

        let (tree, split) = make_probe_split::<EvtS1>("evt_s1", 1);
        // Field 1 is `hits`: a single `SplitChild::Leaf`, never a `StlVec`.
        assert_eq!(split.children().len(), 2, "id + hits");
        match &split.children()[1] {
            SplitChild::Leaf { path, child } => {
                assert_eq!(path, &vec![1], "the leaf addresses field 1");
                let te = match child.branch() {
                    Branch::Element(te) => te,
                    other => panic!("expected a TBranchElement, got {other:?}"),
                };
                assert_eq!(te.btype(), 0, "kLeafNode");
                assert_eq!(te.streamer_type(), 300, "kSTL streamer type");
                assert_eq!(te.branch.split_level, 0, "an unsplit leaf carries 0");
            }
            other => panic!("split_level = 1 must keep Vec<Inner> unsplit, got {other:?}"),
        }
        drop(tree);
        drop(split);
    }

    /// An unsupported scalar field type must still be rejected. `root_type`
    /// is the raw C++ type name string: a manual `Marshaler` descriptor
    /// carrying an unknown one (ROOT has no `__int128` streamer) exercises
    /// the rejection path (the derive itself would not generate it, since
    /// `i128` has no `Marshaler` impl at all).
    #[test]
    fn split_validation_rejects_unsupported_scalar() {
        use crate::rbytes::{MarshallerKind, StructField};

        struct WithBadScalar;
        impl Marshaler for WithBadScalar {
            fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
                unimplemented!("never marshalled: the branch rejects at construction")
            }
            fn kind() -> MarshallerKind {
                MarshallerKind::Struct {
                    fields: vec![
                        StructField {
                            name: "id",
                            root_type: "int32_t",
                            array_len: None,
                            vec: None,
                            nested: None,
                        },
                        StructField {
                            name: "big",
                            root_type: "__int128",
                            array_len: None,
                            vec: None,
                            nested: None,
                        },
                    ],
                }
            }
            fn root_code() -> String {
                "WithBadScalar".to_string()
            }
            fn class_name() -> String {
                "WithBadScalar".to_string()
            }
        }

        let mut tree = WriterTree::new("t");
        let err = tree
            .new_branch_with_split("evt", std::iter::empty::<WithBadScalar>(), 1)
            .expect_err("unsupported scalar fields must be rejected");
        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
    }

    /// The STL split children (`label`, `counts`, `weights`, `flags`, `tags`)
    /// must carry the ROOT 6.40.06 probe metadata (probe `SplitStlEvt`,
    /// `/tmp/lot7b_probe/probe.root`):
    ///
    /// * `fStreamerType = 300` (`kSTL`) for BOTH the string and the vector
    ///   children (NOT 365 `kSTLstring`),
    /// * `fType = 0` (`kLeafNode`) — NOT the vector-split `fType = 4`,
    /// * `fEntryOffsetLen = 1000` (the tree default; ROOT's
    ///   `TBranchElement::Init` sets it for `fStreamerType > kFloat16`),
    /// * the child leaf carries `fLenType = 0`, `fType = fStreamerType =
    ///   300` (ROOT's `TLeafElement` ctor copies `fType = type`, the
    ///   branch streamer type code), `fLen = 1`, `fIsUnsigned = false`
    ///   (NOT the primitive child's element-size etype),
    /// * `fID` = field index, `fParentName` = struct class name,
    ///   `fSplitLevel = 0`, struct checksum/class version.
    ///
    /// The primitive child (`id`) must keep the Lot 7a primitive metadata
    /// (`fStreamerType = 3`, `fEntryOffsetLen = 0`, leaf `fLenType = 4`,
    /// leaf `fType = 3`).
    #[test]
    #[cfg(feature = "derive")]
    fn split_stl_children_carry_probe_metadata() {
        let (tree, split) = make_split_stl("evt");

        let all =
            crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<SplitStlEvt>()
                .expect("SplitStlEvt streamer infos");
        let (chksum, clsver) = (all[0].chksum() as i32, all[0].clsver() as i16);

        // (name, streamer type, entry_offset_len, leaf fLenType, leaf fType)
        // from the ROOT 6.40.06 probe output. The leaf `fType` is the branch
        // `fStreamerType` (ROOT `new TLeafElement(this, name, fID,
        // fStreamerType)`): 3 for `id`, 300 for the five STL children.
        let expected: [(&str, i32, i32, i32, i32); 6] = [
            ("id", 3, 0, 4, 3),
            ("label", 300, 1000, 0, 300),
            ("counts", 300, 1000, 0, 300),
            ("weights", 300, 1000, 0, 300),
            ("flags", 300, 1000, 0, 300),
            ("tags", 300, 1000, 0, 300),
        ];
        for (child, (name, stype, eol, etype, ltype)) in
            split.children().iter().zip(expected.iter())
        {
            let branch = child.branch();
            let te = match branch {
                crate::Branch::Element(te) => te,
                _ => panic!("child must be a TBranchElement"),
            };
            assert_eq!(te.name(), *name, "child name");
            assert_eq!(te.streamer_type(), *stype, "child {} fStreamerType", name);
            assert_eq!(
                te.branch_element_type(),
                crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
                "child {} fType = 0",
                name
            );
            assert_eq!(
                te.element_id(),
                expected.iter().position(|e| e.0 == *name).unwrap() as i32,
                "child {} fID",
                name
            );
            assert_eq!(
                te.parent_name(),
                "SplitStlEvt",
                "child {} fParentName",
                name
            );
            assert_eq!(te.branch.split_level, 0, "child {} fSplitLevel", name);
            assert_eq!(
                te.branch.entry_offset_len, *eol,
                "child {} fEntryOffsetLen (probe)",
                name
            );
            assert_eq!(te.chksum(), chksum, "child {} chksum", name);
            assert_eq!(te.clsver(), clsver, "child {} clsver", name);
            assert_eq!(te.branch.leaves.len(), 1, "child {} one leaf", name);
            let leaf = &te.branch.leaves[0];
            assert_eq!(leaf.name(), *name, "child {} leaf name", name);
            assert_eq!(leaf.title(), *name, "child {} leaf title", name);
            assert_eq!(leaf.len(), 1, "child {} leaf len", name);
            assert_eq!(leaf.etype(), *etype, "child {} leaf fLenType", name);
            assert!(
                !leaf.tleaf().is_unsigned(),
                "child {} leaf fIsUnsigned = false",
                name
            );
            if let Leaf::Element(le) = leaf {
                assert_eq!(
                    le.id(),
                    expected.iter().position(|e| e.0 == *name).unwrap() as i32,
                    "child {} leaf fID",
                    name
                );
                assert_eq!(le.ltype(), *ltype, "child {} leaf fType", name);
            } else {
                panic!("child {} leaf must be a TLeafElement", name);
            }
        }

        drop(split);
        drop(tree);
    }

    /// AC5: the split path must never let the maximum entry byte size
    /// overwrite the basket's `fNevBufSize` (`nev_size`): a basket holding a
    /// single `String` entry larger than 1000 bytes keeps `fNevBufSize ==
    /// 1000` (the branch `fEntryOffsetLen`, ROOT's `TBasket.cxx` ctor
    /// convention), the entry is not split mid-entry, and the offset table
    /// stays exact.
    #[test]
    #[cfg(feature = "derive")]
    fn split_basket_nev_size_stays_exact_for_large_entries() {
        #[derive(Marshaler)]
        #[oxyroot(class_name = "SplitStlEvt")]
        struct SplitStlEvt {
            label: String,
            counts: Vec<i32>,
        }

        let big = "x".repeat(1500);
        let items = [
            SplitStlEvt {
                label: "small".to_string(),
                counts: vec![1],
            },
            SplitStlEvt {
                label: "another small one".to_string(),
                counts: vec![2, 3],
            },
            SplitStlEvt {
                label: big.clone(),
                counts: vec![],
            },
        ];

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_split_nevsize_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("t");
            // Drive the entries through the real production path: the tree
            // registers the split parent and pulls one entry per iteration
            // (flushing the child baskets at tree close). Three entries, the
            // third carrying a >1000-byte single `String`. The entry is NOT
            // split mid-entry (ROOT cannot either): the basket buffer simply
            // grows past `basket_size` and flushes at tree close.
            tree.new_branch_with_split("evt", items, 1)
                .expect("String/Vec<i32> fields must be accepted");
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish");
        }

        // The `label` basket must carry `fNevBufSize == 1000` (the child's
        // `fEntryOffsetLen`), NOT the clobbered maximum entry byte size
        // (1511 = 1500 + the 11-byte >254 framing), and `fNevBuf == 3`.
        let (bufsize, nevbufsize, nevbuf) = read_single_basket_header(&path, "label");
        assert_eq!(bufsize, 32768, "basket fBufferSize (tree default)");
        assert_eq!(
            nevbufsize, 1000,
            "basket fNevBufSize must stay at fEntryOffsetLen (1000), \
             not the entry size"
        );
        assert_eq!(nevbuf, 3, "basket fNevBuf = 3 entries");

        let _ = std::fs::remove_file(&path);
    }

    /// AC5: a basket with more than 1000 entries must grow its offset table
    /// like ROOT's `TBasket::Update` (`max(10, 2 * fNevBufSize)`) instead of
    /// indexing out of bounds, the serialized offset table must be exact, and
    /// every entry must be readable back through oxyroot's own reader.
    #[test]
    #[cfg(feature = "derive")]
    fn split_basket_offset_table_grows_beyond_1000_entries() {
        #[derive(Marshaler)]
        #[oxyroot(class_name = "ManyVec")]
        struct ManyVec {
            counts: Vec<i32>,
        }

        // 1200 entries: more than the initial 1000-slot offset table, so
        // `WBasket::update` must grow it to 2000 (ROOT's `TBasket::Update`
        // doubling policy: `max(10, 2 * fNevBufSize)`).
        let n_entries = 1200usize;
        let items: Vec<ManyVec> = (0..n_entries)
            .map(|i| ManyVec {
                counts: vec![i as i32; (i % 3) + 1],
            })
            .collect();

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_split_offsets_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let mut file = RootFile::create(&path).expect("create temp RootFile");
            let mut tree = WriterTree::new("t");
            // Drive the 1200 entries through the real production path (the
            // tree pulls one entry per iteration and flushes the child
            // baskets at tree close).
            tree.new_branch_with_split("evt", items, 1)
                .expect("Vec<i32> field must be accepted");
            tree.write(&mut file).expect("write tree");
            file.finish().expect("finish");

            // The single `counts` basket must carry the grown offset table:
            // `fNevBufSize == 2000` (1000 doubled once, ROOT's
            // `TBasket::Update` policy) and `fNevBuf == 1200`.
            let (_bufsize, nevbufsize, nevbuf) = read_single_basket_header(&path, "counts");
            assert_eq!(
                nevbufsize, 2000,
                "offset table must grow to 2 * 1000 (ROOT TBasket::Update)"
            );
            assert_eq!(nevbuf, n_entries as i32, "basket fNevBuf");

            // Read the file back through oxyroot's reader: every entry of
            // the child branch must be readable with the exact values, which
            // only works if the offset table and the basket header are
            // consistent.
            let mut f = RootFile::open(&path).expect("reopen");
            let tree = f.get_tree("t").expect("get tree");
            let parent = tree.branch("evt").expect("branch evt");
            let counts = parent.branch("counts").expect("branch counts");
            let read: Vec<Vec<i32>> = counts
                .as_iter::<Vec<i32>>()
                .expect("counts column iterator")
                .collect();
            assert_eq!(read.len(), n_entries, "all entries readable");
            for (i, v) in read.iter().enumerate() {
                assert_eq!(v, &vec![i as i32; (i % 3) + 1], "entry {} values", i);
            }
            drop(tree);
            drop(f);

            let _ = std::fs::remove_file(&path);
        }
    }

    /// Read the header of the first `TBasket` of the `name` child branch of
    /// the split parent `evt` of the tree `t` in the file at `path`, and
    /// return `(fBufferSize, fNevBufSize, fNevBuf)`.
    ///
    /// Basket keys are NOT part of the file directory key list (they live in
    /// the branch's own `fBasketSeek` / `fBasketBytes` tables), so the basket
    /// is located through the branch metadata: the tree's child branch
    /// `evt` -> `name`, whose `basket_seek[0]` is the absolute offset of the
    /// first basket key and `basket_bytes[0]` its total length. The decoded
    /// `Basket` header fields (`nev_buf`, `nev_size`, `buf_size`) are then
    /// asserted directly (in-crate test: the fields are `pub(crate)`).
    #[cfg(feature = "derive")]
    fn read_single_basket_header(path: &std::path::Path, name: &str) -> (i32, i32, i32) {
        use crate::rtree::basket::Basket;

        let mut f = RootFile::open(path).expect("reopen for basket header");
        let tree = f.get_tree("t").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");
        let child = parent.branch(name).expect("child branch");
        let tb = child.tbranch();
        assert!(!tb.basket_seek.is_empty(), "child {} has a basket", name);
        assert_eq!(
            tb.basket_seek.len(),
            tb.basket_bytes.len(),
            "child {} basket tables aligned",
            name
        );

        let mut reader = tb.reader().clone().expect("child branch reader");
        let payload = reader
            .read_at(tb.basket_seek[0] as u64, tb.basket_bytes[0] as u64)
            .expect("read basket payload");
        let mut r = crate::RBuffer::new(&payload, 0);
        let basket: Basket = r
            .read_object_into::<Basket>()
            .expect("decode basket header");
        (basket.buf_size, basket.nev_size, basket.nev_buf)
    }

    // -----------------------------------------------------------------------
    // Lot 7c-1: recursive split writing of nested custom structs and
    // `[Inner; N]` fixed arrays (ROOT 6.40.06 probe-derived metadata)
    // -----------------------------------------------------------------------

    /// Probe-mirror innermost struct of the ROOT 6.40.06 `NestedEvt` probe:
    /// `Hit { int det; float edep; string tag }`.
    #[cfg(feature = "derive")]
    #[derive(Marshaler, Clone)]
    #[oxyroot(class_name = "Hit")]
    struct ProbeHit {
        det: i32,
        edep: f32,
        tag: String,
    }

    /// Probe-mirror middle struct: `Mid { int mid_id; Hit inner }`.
    #[cfg(feature = "derive")]
    #[derive(Marshaler, Clone)]
    #[oxyroot(class_name = "Mid")]
    struct ProbeMid {
        mid_id: i32,
        inner: ProbeHit,
    }

    /// Probe-mirror top struct: `NestedEvt { int id; Hit primary; Mid mid;
    /// Hit pair[2] }` — a nested struct, a deeper nested struct and a
    /// `[Inner; 2]` fixed array.
    #[cfg(feature = "derive")]
    #[derive(Marshaler, Clone)]
    #[oxyroot(class_name = "NestedEvt")]
    struct ProbeNestedEvt {
        id: i32,
        primary: ProbeHit,
        mid: ProbeMid,
        pair: [ProbeHit; 2],
    }

    /// 3-level chain mirroring the deep probe: `Outer { int oid; Mid mid }`
    /// where `Mid` itself carries a nested `Hit` (path depth 3).
    #[cfg(feature = "derive")]
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Outer")]
    struct ProbeOuter {
        oid: i32,
        mid: ProbeMid,
    }

    /// Build the split writer for `U` named `name` at `split_level` (no
    /// entries). The tree must be kept alive for the writer to be usable.
    #[cfg(feature = "derive")]
    fn make_probe_split<'a, U>(name: &str, split_level: i32) -> (WriterTree<'a>, WSplitBranch<'a>)
    where
        U: Marshaler + 'a,
    {
        let mut tree = WriterTree::new("t");
        let split = WSplitBranch::new::<U>(name, std::iter::empty(), &mut tree, split_level)
            .expect("nested struct fields must be accepted");
        (tree, split)
    }

    /// The streamer infos of a type, indexed by class name (probe parity:
    /// never hardcode checksums).
    #[cfg(feature = "derive")]
    fn probe_streamers<T: Marshaler>() -> Vec<crate::rdict::StreamerInfo> {
        crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<T>()
            .expect("streamer infos")
    }

    // -----------------------------------------------------------------------
    // Lot 7c-2: split `Vec<Inner>` (`kSTLNode` + `kSTLMemberNode`) metadata
    // -----------------------------------------------------------------------

    /// The element struct of the Lot 7c-2 probe: a primitive scalar, a
    /// `float[2]` and a `std::string`. Field indices: `0 = det`, `1 = edep`,
    /// `2 = pos`, `3 = tag`.
    #[derive(Marshaler)]
    #[cfg(feature = "derive")]
    #[oxyroot(class_name = "Hit7c2")]
    struct Hit7c2 {
        det: i32,
        edep: f32,
        pos: [f32; 2],
        tag: String,
    }

    /// The nested holder of the Lot 7c-2 probe (`Mid` equivalent).
    #[derive(Marshaler)]
    #[cfg(feature = "derive")]
    #[oxyroot(class_name = "Mid7c2")]
    struct Mid7c2 {
        mid_id: i32,
        sub_hits: Vec<Hit7c2>,
    }

    /// The top-level struct of the Lot 7c-2 probe (`VecEvt` equivalent).
    #[derive(Marshaler)]
    #[cfg(feature = "derive")]
    #[oxyroot(class_name = "VecEvt7c2")]
    struct VecEvt7c2 {
        id: i32,
        hits: Vec<Hit7c2>,
        mid: Mid7c2,
    }

    /// A `Vec<Inner>` at `split_level >= 2` splits into a `kSTLNode` count
    /// branch (`fType = 4`) plus one `kSTLMemberNode` column (`fType = 41`)
    /// per splittable element field, with the exact ROOT 6.40.06 metadata of
    /// the Lot 7c-2 ground truth: names, titles, `fID`, `fStreamerType`,
    /// `fSplitLevel`, `fEntryOffsetLen` and the element class's checksum.
    #[test]
    #[cfg(feature = "derive")]
    fn split_stl_vec_hierarchy_matches_the_ground_truth() {
        let (tree, mut split) = make_probe_split::<VecEvt7c2>("evt_s99", 99);
        split.attach_children();

        let all = probe_streamers::<VecEvt7c2>();
        let hit = all.iter().find(|s| s.name() == "Hit7c2").expect("Hit7c2");
        let mid = all.iter().find(|s| s.name() == "Mid7c2").expect("Mid7c2");

        // Field 1 is `hits`: a `SplitChild::StlVec` with 4 member columns.
        let stl = match &split.children()[1] {
            SplitChild::StlVec {
                path,
                count_branch,
                members,
                max_len,
            } => (path, count_branch, members, *max_len),
            other => panic!("field 'hits' must split into a StlVec, got {other:?}"),
        };
        let (path, count_branch, members, max_len) = stl;
        assert_eq!(path, &vec![1], "the StlVec addresses field 1");
        assert_eq!(max_len, 0, "max_len starts at 0 (no entry written yet)");

        // --- the `kSTLNode` count branch ----------------------------------
        let te = match count_branch.branch() {
            Branch::Element(te) => te,
            other => panic!("the kSTLNode must be a TBranchElement, got {other:?}"),
        };
        assert_eq!(te.name(), "hits", "kSTLNode name");
        assert_eq!(te.branch.named.title, "hits_", "kSTLNode title");
        assert_eq!(te.btype(), 4, "kSTLNode fType = 4");
        assert_eq!(te.streamer_type(), 300, "kSTLNode fStreamerType = 300");
        assert_eq!(te.element_id(), 1, "kSTLNode fID = field index");
        assert_eq!(te.branch.split_level, 98, "kSTLNode fSplitLevel = 98");
        assert_eq!(te.branch.entry_offset_len, 1000, "kSTLNode fEntryOffsetLen");
        assert_eq!(
            te.class_name(),
            "VecEvt7c2",
            "the kSTLNode carries the ENCLOSING struct"
        );
        assert_eq!(te.parent_name(), "VecEvt7c2", "kSTLNode fParentName");
        // The `kSTLNode` carries the ENCLOSING struct's checksum (ROOT
        // `Unroll`: the STL node belongs to the struct owning the field),
        // while the member columns carry the ELEMENT struct's.
        let vec_evt = all
            .iter()
            .find(|s| s.name() == "VecEvt7c2")
            .expect("VecEvt7c2");
        assert_eq!(
            te.chksum(),
            vec_evt.chksum() as i32,
            "kSTLNode fCheckSum = the enclosing struct"
        );
        assert_eq!(
            te.clsver(),
            vec_evt.clsver() as i16,
            "kSTLNode fClassVersion = the enclosing struct"
        );
        // One leaf `<name>_`, len 1, lentype 0, ltype 300.
        assert_eq!(te.branch.leaves.len(), 1, "the kSTLNode owns one leaf");
        let leaf = &te.branch.leaves[0];
        assert_eq!(leaf.name(), "hits_", "kSTLNode leaf name");
        assert_eq!(leaf.title(), "hits_", "kSTLNode leaf title");
        assert_eq!(leaf.len(), 1, "kSTLNode leaf fLen = 1");
        assert_eq!(leaf.etype(), 0, "kSTLNode leaf fLenType = 0");
        if let Leaf::Element(le) = leaf {
            assert_eq!(le.ltype(), 300, "kSTLNode leaf fType = 300");
            assert_eq!(le.id(), 1, "kSTLNode leaf fID = field index");
        } else {
            panic!("the kSTLNode leaf must be a TLeafElement");
        }

        // --- the `kSTLMemberNode` columns ---------------------------------
        // (field index, branch name, branch title, fStreamerType, leaf name,
        //  leaf title, leaf len, leaf len type)
        let expected: Vec<(usize, &str, i32, &str, &str, i32, i32)> = vec![
            (0, "hits.det", 3, "hits.det", "det[hits_]", 1, 4),
            (1, "hits.edep", 5, "hits.edep", "edep[hits_]", 1, 4),
            // `[T; N]`: the branch name carries `[N]`, the leaf name does NOT.
            (2, "hits.pos[2]", 25, "hits.pos", "pos[hits_]", 2, 4),
            (3, "hits.tag", 300, "hits.tag", "tag[hits_]", 1, 0),
        ];
        assert_eq!(
            members.len(),
            expected.len(),
            "one column per splittable element field"
        );
        for (m, exp) in members.iter().zip(expected.iter()) {
            let (idx, branch_name, stype, leaf_name, leaf_title, leaf_len, leaf_lentype) = *exp;
            let (m_idx, mbranch) = m;
            assert_eq!(*m_idx, idx, "column field index");
            let te = match mbranch.branch() {
                Branch::Element(te) => te,
                other => panic!("a member column must be a TBranchElement, got {other:?}"),
            };
            assert_eq!(te.name(), branch_name, "column name");
            assert_eq!(te.btype(), 41, "column {} fType = 41", branch_name);
            assert_eq!(
                te.streamer_type(),
                stype,
                "column {} fStreamerType",
                branch_name
            );
            assert_eq!(te.element_id(), idx as i32, "column {} fID", branch_name);
            assert_eq!(
                te.branch.split_level, 0,
                "column {} fSplitLevel = 0",
                branch_name
            );
            assert_eq!(
                te.branch.entry_offset_len, 1000,
                "column {} fEntryOffsetLen",
                branch_name
            );
            assert_eq!(
                te.class_name(),
                "Hit7c2",
                "column {} carries the ELEMENT struct",
                branch_name
            );
            assert_eq!(
                te.parent_name(),
                "Hit7c2",
                "column {} fParentName = the element struct",
                branch_name
            );
            assert_eq!(
                te.chksum(),
                hit.chksum() as i32,
                "column {} fCheckSum = the ELEMENT struct",
                branch_name
            );
            assert_eq!(
                te.branch.leaves.len(),
                1,
                "column {} owns one leaf",
                branch_name
            );
            let leaf = &te.branch.leaves[0];
            assert_eq!(leaf.name(), leaf_name, "column {} leaf name", branch_name);
            assert_eq!(
                leaf.title(),
                leaf_title,
                "column {} leaf title",
                branch_name
            );
            assert_eq!(leaf.len(), leaf_len, "column {} leaf fLen", branch_name);
            assert_eq!(
                leaf.etype(),
                leaf_lentype,
                "column {} leaf fLenType",
                branch_name
            );
            if let Leaf::Element(le) = leaf {
                assert_eq!(le.ltype(), stype, "column {} leaf fType", branch_name);
                assert_eq!(le.id(), idx as i32, "column {} leaf fID", branch_name);
            } else {
                panic!("column {} leaf must be a TLeafElement", branch_name);
            }
        }

        // The `mid.sub_hits` field (index 2 of `VecEvt7c2`) splits too, as a
        // `kObjectNode` group holding its own `StlVec`.
        let group = match &split.children()[2] {
            SplitChild::Group { children, .. } => children,
            other => panic!("field 'mid' must split into a kObjectNode group, got {other:?}"),
        };
        // Inside the `kObjectNode`: `mid_id` (a leaf) + `sub_hits` (a StlVec).
        assert_eq!(group.len(), 2, "mid_id + sub_hits");
        match &group[1] {
            SplitChild::StlVec {
                path,
                count_branch,
                members,
                ..
            } => {
                assert_eq!(path, &vec![2, 1], "the nested StlVec path is mid.sub_hits");
                let te = match count_branch.branch() {
                    Branch::Element(te) => te,
                    other => panic!("expected a TBranchElement, got {other:?}"),
                };
                assert_eq!(te.name(), "mid.sub_hits", "nested kSTLNode name");
                assert_eq!(
                    te.branch.named.title, "mid.sub_hits_",
                    "nested kSTLNode title"
                );
                assert_eq!(te.btype(), 4, "nested kSTLNode fType = 4");
                assert_eq!(te.element_id(), 1, "nested kSTLNode fID");
                assert_eq!(
                    te.class_name(),
                    "Mid7c2",
                    "the nested kSTLNode carries Mid7c2"
                );
                assert_eq!(members.len(), 4, "4 member columns");
                // The first column is `mid.sub_hits.det`, titled `det[...]`.
                let (_, mbranch) = &members[0];
                let te = match mbranch.branch() {
                    Branch::Element(te) => te,
                    other => panic!("expected a TBranchElement, got {other:?}"),
                };
                assert_eq!(te.name(), "mid.sub_hits.det", "nested column name");
                assert_eq!(te.btype(), 41, "nested column fType = 41");
                let leaf = &te.branch.leaves[0];
                assert_eq!(
                    leaf.title(),
                    "det[mid.sub_hits_]",
                    "nested column leaf title"
                );
                assert_eq!(leaf.etype(), 4, "nested column leaf fLenType");
            }
            other => panic!("mid.sub_hits must be a StlVec, got {other:?}"),
        }
        let _ = mid;

        // `TTree::fLeaves`: the top placeholder, then per field the STL leaf
        // immediately followed by its member leaves (the ground-truth order).
        let names: Vec<&str> = split
            .child_leaf_addresses()
            .iter()
            .map(|(l, _)| l.name())
            .collect();
        assert_eq!(
            names,
            vec![
                "evt_s99",          // top-level placeholder
                "id",               // primitive leaf
                "hits_",            // kSTLNode leaf
                "hits.det",         // member leaf
                "hits.edep",        // member leaf
                "hits.pos",         // member leaf (NO `[2]`)
                "hits.tag",         // member leaf
                "mid.mid_id",       // elided Mid leaf
                "mid.sub_hits_",    // nested kSTLNode leaf
                "mid.sub_hits.det", // nested member leaf
                "mid.sub_hits.edep",
                "mid.sub_hits.pos",
                "mid.sub_hits.tag",
            ],
            "fLeaves order: the STL leaf then its member leaves"
        );

        drop(tree);
        drop(split);
    }

    /// Lot 7c-2 trailing-dot naming: a parent named `"evt_dot."` produces
    /// dotted child names, and a `Vec<Inner>` inside it keeps the dot-prefixed
    /// STL / member naming (`evt_dot.hits`, leaf `evt_dot.hits_`, column
    /// `evt_dot.hits.det` titled `det[evt_dot.hits_]`).
    #[test]
    #[cfg(feature = "derive")]
    fn split_stl_vec_honours_the_trailing_dot_naming() {
        let (tree, mut split) = make_probe_split::<VecEvt7c2>("evt_dot.", 99);
        split.attach_children();

        let stl = match &split.children()[1] {
            SplitChild::StlVec {
                count_branch,
                members,
                ..
            } => (count_branch, members),
            other => panic!("field 'hits' must split into a StlVec, got {other:?}"),
        };
        let te = match stl.0.branch() {
            Branch::Element(te) => te,
            other => panic!("expected a TBranchElement, got {other:?}"),
        };
        assert_eq!(te.name(), "evt_dot.hits", "dotted kSTLNode name");
        assert_eq!(
            te.branch.named.title, "evt_dot.hits_",
            "dotted kSTLNode title"
        );
        assert_eq!(
            te.branch.leaves[0].name(),
            "evt_dot.hits_",
            "dotted kSTLNode leaf"
        );

        let (_, mbranch) = &stl.1[3];
        let te = match mbranch.branch() {
            Branch::Element(te) => te,
            other => panic!("expected a TBranchElement, got {other:?}"),
        };
        assert_eq!(te.name(), "evt_dot.hits.tag", "dotted column name");
        let leaf = &te.branch.leaves[0];
        assert_eq!(leaf.name(), "evt_dot.hits.tag", "dotted column leaf name");
        assert_eq!(
            leaf.title(),
            "tag[evt_dot.hits_]",
            "dotted column leaf title (bare field name, no [N])"
        );

        drop(tree);
        drop(split);
    }

    /// Lot 7c-2 `fMaximum` propagation: the maximum element count is synced to
    /// the `fMaximum` of the `kSTLNode` AND of every `kSTLMemberNode` branch
    /// on flush (ROOT bounds the container size its reader accepts by
    /// `fMaximum`, and `TLeafElement::GetMaximum()` delegates to the branch).
    #[test]
    #[cfg(feature = "derive")]
    fn split_stl_vec_syncs_the_maximum_on_flush() {
        let (tree, mut split) = make_probe_split::<VecEvt7c2>("evt_s99", 99);

        // Simulate the writer's `max_len` bookkeeping (the largest `vec.len()`
        // seen across the entries), then flush: every branch of the hierarchy
        // must report it through `set_maximum`.
        const MAX: i32 = 7;
        if let SplitChild::StlVec {
            count_branch,
            members,
            max_len,
            ..
        } = &mut split.children_mut()[1]
        {
            *max_len = MAX;
            sync_stl_max_len(count_branch, MAX).expect("sync the kSTLNode maximum");
            for (_, m) in members.iter_mut() {
                sync_stl_max_len(m, MAX).expect("sync the member column maximum");
            }
        } else {
            panic!("field 'hits' must split into a StlVec");
        }

        let stl_branch = split.children()[1].branch().clone();
        let te = match &stl_branch {
            Branch::Element(te) => te,
            other => panic!("expected a TBranchElement, got {other:?}"),
        };
        assert_eq!(te.maximum(), MAX, "the kSTLNode fMaximum is synced");
        for child in stl_branch.branches() {
            let te = match child {
                Branch::Element(te) => te,
                other => panic!("expected a TBranchElement, got {other:?}"),
            };
            assert_eq!(te.maximum(), MAX, "column {} fMaximum is synced", te.name());
        }

        drop(tree);
        drop(split);
    }

    /// Assert the exact probe metadata of a leaf `TBranchElement` child.
    /// `leaf` is `(name, stype, eol, fID, leaf_len, leaf_lentype, leaf_ltype,
    /// chksum, clsver, spl)`: `spl` is the expected `fSplitLevel` —
    /// `parent_level - 1` for a direct child of a split parent (probe
    /// `evt_s99.id` = 98 at parent 99), 0 for a leaf inside a `kObjectNode`
    /// and for `[Inner; N]` (ROOT `CannotSplit` never splits it).
    #[cfg(feature = "derive")]
    fn assert_probe_leaf(
        child: &SplitChild<'_>,
        leaf: &(&str, i32, i32, i32, i32, i32, i32, i32, i16, i32),
    ) {
        let branch = child.branch();
        let te = match branch {
            crate::Branch::Element(te) => te,
            _ => panic!("child must be a TBranchElement"),
        };
        let (name, stype, eol, leaf_id, leaf_len, leaf_lentype, leaf_ltype, chksum, clsver, spl) =
            *leaf;
        assert_eq!(te.name(), name, "child name");
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
            "child {} fType = 0 (kLeafNode)",
            name
        );
        assert_eq!(te.streamer_type(), stype, "child {} fStreamerType", name);
        assert_eq!(te.element_id(), leaf_id, "child {} fID", name);
        assert_eq!(te.branch.split_level, spl, "child {} fSplitLevel", name);
        assert_eq!(
            te.branch.entry_offset_len, eol,
            "child {} fEntryOffsetLen (probe: 1000 at construction, ROOT \
             shrinks to 4*fNevBuf at write time; the probe's 12 is the \
             write-time value of a 3-entry basket)",
            name
        );
        assert_eq!(te.chksum(), chksum, "child {} chksum", name);
        assert_eq!(te.clsver(), clsver, "child {} clsver", name);
        assert_eq!(te.branch.leaves.len(), 1, "child {} one leaf", name);
        let leaf = &te.branch.leaves[0];
        assert_eq!(leaf.len(), leaf_len, "child {} leaf fLen", name);
        assert_eq!(leaf.etype(), leaf_lentype, "child {} leaf fLenType", name);
        if let Leaf::Element(le) = leaf {
            assert_eq!(le.id(), leaf_id, "child {} leaf fID", name);
            assert_eq!(le.ltype(), leaf_ltype, "child {} leaf fType", name);
        } else {
            panic!("child {} leaf must be a TLeafElement", name);
        }
    }

    /// `split_level = 1` probe parity (ROOT 6.40.06 `evt_s1`): the nested
    /// struct fields (`primary`, `mid`) and the `[Inner; 2]` array (`pair`)
    /// are each a SINGLE unsplit leaf `TBranchElement`
    /// (`fType = 0`, `fSplitLevel = 0`, `fEntryOffsetLen = 1000` at
    /// construction, one placeholder leaf `fLen = 1` / `fLenType = 0` /
    /// `fID` = field index / `fLeafType` = branch streamer type), the
    /// primitive `id` keeps `fEntryOffsetLen = 0`, and every leaf branch
    /// carries the TOP struct's checksum/class version (probe: the leaf
    /// chksum is the owning struct's, not the nested struct's).
    #[test]
    #[cfg(feature = "derive")]
    fn split_nested_splitlevel1_matches_probe() {
        let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt", 1);

        let top = probe_streamers::<ProbeNestedEvt>()[0].clone();
        let (top_chksum, top_clsver) = (top.chksum() as i32, top.clsver() as i16);

        assert_eq!(split.children().len(), 4, "one child per field");

        // id (primitive leaf)
        assert_probe_leaf(
            &split.children()[0],
            &(
                "id", 3, // kInt
                0, // eol
                0, // fID
                1, // leaf len
                4, // leaf lentype (element size)
                3, // leaf fType
                top_chksum, top_clsver, 0,
            ),
        );
        // primary (unsplit Inner leaf, streamer type 62 kAny)
        assert_probe_leaf(
            &split.children()[1],
            &("primary", 62, 1000, 1, 1, 0, 62, top_chksum, top_clsver, 0),
        );
        // mid (unsplit Mid leaf)
        assert_probe_leaf(
            &split.children()[2],
            &("mid", 62, 1000, 2, 1, 0, 62, top_chksum, top_clsver, 0),
        );
        // pair[2] ([Inner; 2] leaf, streamer type 82 = kOffsetL + kAny,
        // leaf fLen = 2)
        assert_probe_leaf(
            &split.children()[3],
            &("pair[2]", 82, 1000, 3, 2, 0, 82, top_chksum, top_clsver, 0),
        );

        drop(split);
        drop(tree);
    }

    /// `split_level = 99` probe parity (ROOT 6.40.06 `evt_s99`): the nested
    /// struct fields (`primary`, `mid`) split into `kObjectNode` sub-branches
    /// (`fType = 2`, `fStreamerType = 62`, `fSplitLevel = 98`,
    /// `fEntryOffsetLen = 1000`, NO leaf of their own, NOT in
    /// `TTree::fLeaves`), carrying the PARENT struct's checksum (elided),
    /// with `fParentName` = the top class; inside each `kObjectNode` EVERY
    /// field is a leaf `TBranchElement` with `fSplitLevel = 0` (ROOT
    /// `Unroll` splitlevel 0); the primitive `id` stays a leaf with
    /// `fSplitLevel = 98` (a direct child of the top parent keeps `SL - 1`);
    /// `[Inner; 2]` stays an unsplit leaf at any split level.
    #[test]
    #[cfg(feature = "derive")]
    fn split_nested_splitlevel99_matches_probe() {
        let (tree, mut split) = make_probe_split::<ProbeNestedEvt>("evt", 99);

        let all = probe_streamers::<ProbeNestedEvt>();
        let top = &all[0];
        let hit = all.iter().find(|s| s.name() == "Hit").expect("Hit record");
        let mid = all.iter().find(|s| s.name() == "Mid").expect("Mid record");

        // --- id: direct child of the top parent, fSplitLevel = 98 -------
        {
            let te = match split.children()[0].branch() {
                crate::Branch::Element(te) => te,
                _ => panic!("id must be a TBranchElement"),
            };
            assert_eq!(te.name(), "id");
            assert_eq!(
                te.branch_element_type(),
                crate::rtree::branch::tbranch_element::BranchElementType::Leaf
            );
            assert_eq!(te.streamer_type(), 3);
            assert_eq!(te.element_id(), 0);
            assert_eq!(te.branch.split_level, 98, "id fSplitLevel = SL - 1");
            assert_eq!(te.branch.entry_offset_len, 0);
            assert_eq!(te.chksum(), top.chksum() as i32);
        }

        // --- primary / mid: kObjectNode sub-branches (ELIDED model: the
        // node carries the PARENT class name/checksum, ROOT `Unroll` elides
        // the nested class) -------------------------------
        for (child, fid) in [
            (&split.children()[1], 1usize),
            (&split.children()[2], 2usize),
        ] {
            let branch = child.branch();
            let te = match branch {
                crate::Branch::Element(te) => te,
                _ => panic!("nested field must be a TBranchElement"),
            };
            assert_eq!(
                te.branch_element_type(),
                crate::rtree::branch::tbranch_element::BranchElementType::Object,
                "{} fType = 2 (kObjectNode)",
                te.name()
            );
            assert_eq!(te.streamer_type(), 62, "{} fStreamerType = kAny", te.name());
            assert_eq!(te.branch.split_level, 98, "{} fSplitLevel", te.name());
            assert_eq!(te.branch.entry_offset_len, 1000, "{} eol", te.name());
            assert_eq!(te.branch.leaves.len(), 0, "{} carries no leaf", te.name());
            assert_eq!(
                te.element_id(),
                fid as i32,
                "{} fID = field index in the parent streamer info",
                te.name()
            );
            assert_eq!(
                te.chksum(),
                top.chksum() as i32,
                "{} chksum = parent (elided)",
                te.name()
            );
            assert_eq!(
                te.clsver(),
                top.clsver() as i16,
                "{} clsver = parent (elided)",
                te.name()
            );
            assert_eq!(
                te.class_name(),
                "NestedEvt",
                "{} fClassName = parent (elided)",
                te.name()
            );
            assert_eq!(
                te.parent_name(),
                "NestedEvt",
                "{} fParentName = parent",
                te.name()
            );
            assert!(
                !te.is_top_level().unwrap_or(false),
                "{} not top level",
                te.name()
            );
        }

        // --- children of the primary kObjectNode (Hit leaves) ----------
        match &split.children()[1] {
            SplitChild::Group { children, .. } => {
                assert_eq!(children.len(), 3, "Hit has 3 fields");
                // det (primitive, eol 0), edep (primitive, eol 0), tag (String, eol 1000)
                let expected: [(&str, i32, i32, i32, i32, i32); 3] = [
                    ("primary.det", 3, 0, 0, 4, 3),
                    ("primary.edep", 5, 0, 1, 4, 5),
                    ("primary.tag", 300, 1000, 2, 0, 300),
                ];
                for (child, (name, stype, eol, fid, lentype, ltype)) in
                    children.iter().zip(expected.iter())
                {
                    assert_probe_leaf(
                        child,
                        &(
                            *name,
                            *stype,
                            *eol,
                            *fid,
                            1,
                            *lentype,
                            *ltype,
                            hit.chksum() as i32,
                            hit.clsver() as i16,
                            0,
                        ),
                    );
                    let te = match child.branch() {
                        crate::Branch::Element(te) => te,
                        _ => panic!("leaf must be a TBranchElement"),
                    };
                    assert_eq!(te.parent_name(), "Hit", "{} fParentName", name);
                }
            }
            other => panic!(
                "primary must split into a kObjectNode group, got {:?}",
                other
            ),
        }

        // --- children of the mid kObjectNode (ELIDED model: `mid.mid_id`
        // is a Mid leaf; the nested `inner` struct is ELIDED into three Hit
        // leaf columns `mid.inner.det/edep/tag` carrying the Hit checksum
        // and the kObjectNode's OWN element class `Mid` as fParentName —
        // ROOT reference `rootwrite.root`: `mid.mid_id` parentname=Mid7c,
        // `mid.inner.*` parentname=Mid7c)
        match &split.children()[2] {
            SplitChild::Group { children, .. } => {
                assert_eq!(children.len(), 4, "Mid has 2 fields, inner unrolls to 3");
                // mid.mid_id (primitive)
                assert_probe_leaf(
                    &children[0],
                    &(
                        "mid.mid_id",
                        3,
                        0,
                        0,
                        1,
                        4,
                        3,
                        mid.chksum() as i32,
                        mid.clsver() as i16,
                        0,
                    ),
                );
                let te = match children[0].branch() {
                    crate::Branch::Element(te) => te,
                    _ => panic!("leaf must be a TBranchElement"),
                };
                assert_eq!(te.parent_name(), "Mid");
                // mid.inner.*: elided Hit leaves (ROOT reference: class=Hit,
                // parentname=Mid — the kObjectNode's own element class,
                // chksum=Hit).
                let expected: [(&str, i32, i32, i32, i32, i32); 3] = [
                    ("mid.inner.det", 3, 0, 0, 4, 3),
                    ("mid.inner.edep", 5, 0, 1, 4, 5),
                    ("mid.inner.tag", 300, 1000, 2, 0, 300),
                ];
                for (child, (name, stype, eol, fid, lentype, ltype)) in
                    children[1..].iter().zip(expected.iter())
                {
                    assert_probe_leaf(
                        child,
                        &(
                            *name,
                            *stype,
                            *eol,
                            *fid,
                            1,
                            *lentype,
                            *ltype,
                            hit.chksum() as i32,
                            hit.clsver() as i16,
                            0,
                        ),
                    );
                    let te = match child.branch() {
                        crate::Branch::Element(te) => te,
                        _ => panic!("leaf must be a TBranchElement"),
                    };
                    assert_eq!(te.parent_name(), "Mid", "{} fParentName", name);
                }
            }
            other => panic!("mid must split into a kObjectNode group, got {:?}", other),
        }

        // --- pair[2]: [Inner; 2] never splits ---------------------------
        assert_probe_leaf(
            &split.children()[3],
            &(
                "pair[2]",
                82,
                1000,
                3,
                2,
                0,
                82,
                top.chksum() as i32,
                top.clsver() as i16,
                0,
            ),
        );

        // --- TTree::fLeaves: top placeholder + terminal leaves only ----
        // (kObjectNodes contribute nothing; probe `rootwrite.root`: 10
        // unique leaves — 1 placeholder + `id` + Hit(3) + Mid(1) + elided
        // Hit(3) + pair = 10).
        // `attach_children` first: the `fLeaves` walk goes through the parent
        // `fBranches` attachment (the same clone objects the tree marshals
        // and `attach_children` refreshes at flush time), so the recursive
        // `kObjectNode` children must be attached for the walk to see them.
        split.attach_children();
        let leaves = split.child_leaf_addresses();
        let names: Vec<&str> = leaves.iter().map(|(l, _)| l.name()).collect();
        assert_eq!(
            names,
            vec![
                "evt",            // top-level placeholder
                "id",             // primitive leaf
                "primary.det",    // Hit leaf
                "primary.edep",   // Hit leaf
                "primary.tag",    // Hit leaf
                "mid.mid_id",     // Mid leaf
                "mid.inner.det",  // elided Hit leaf
                "mid.inner.edep", // elided Hit leaf
                "mid.inner.tag",  // elided Hit leaf
                "pair",           // [Inner; 2] leaf
            ],
            "fLeaves = top placeholder + terminal leaves only"
        );
        // The reference keys must match the leaf objects the child branches
        // serialize in their own `fLeaves` (every leaf carries its own
        // `RefKey::Ptr` address key; the Lot 7c-2 `kSTLNode` count leaf is
        // serialized inline in its branch's own `fLeaves` and carries a
        // `RefKey::Ptr` key like any other leaf).
        for (leaf, key) in leaves.iter() {
            match key {
                crate::rbytes::wbuffer::RefKey::Ptr(addr) => {
                    assert_eq!(*addr, leaf_ptr(leaf), "leaf address is its own RefKey::Ptr");
                }
                other => panic!("non-Split-Vec<Inner> leaf must carry a Ptr key, got {other:?}"),
            }
        }

        drop(split);
        drop(tree);
    }

    /// 3-level chain probe parity (`Outer -> Mid -> Hit`, ELIDED model):
    /// the nested fields split into `kObjectNode`s at `split_level > 1`;
    /// inside a `kObjectNode` every field is a leaf with `fSplitLevel = 0`,
    /// and the deeper `inner` struct is ELIDED into three Hit leaf columns
    /// (`mid.inner.det/edep/tag`) carrying the Hit checksum and the
    /// kObjectNode's OWN element class (`Mid`) as `fParentName` (ROOT
    /// reference: `mid.mid_id` parentname=Mid, elided `mid.inner.*`
    /// parentname=Mid).
    #[test]
    #[cfg(feature = "derive")]
    fn split_nested_three_levels_matches_probe() {
        let (tree, mut split) = make_probe_split::<ProbeOuter>("out", 99);

        let all = probe_streamers::<ProbeOuter>();
        let top = &all[0];
        let mid = all.iter().find(|s| s.name() == "Mid").expect("Mid");
        let hit = all.iter().find(|s| s.name() == "Hit").expect("Hit");

        // oid: direct child leaf, fSplitLevel = 98.
        {
            let te = match split.children()[0].branch() {
                crate::Branch::Element(te) => te,
                _ => panic!("oid must be a TBranchElement"),
            };
            assert_eq!(te.name(), "oid");
            assert_eq!(te.streamer_type(), 3);
            assert_eq!(te.branch.split_level, 98);
            assert_eq!(te.branch.entry_offset_len, 0);
            assert_eq!(te.chksum(), top.chksum() as i32);
        }

        // mid: kObjectNode carrying the PARENT (Outer) checksum (elided).
        {
            let te = match split.children()[1].branch() {
                crate::Branch::Element(te) => te,
                _ => panic!("mid must be a TBranchElement"),
            };
            assert_eq!(
                te.branch_element_type(),
                crate::rtree::branch::tbranch_element::BranchElementType::Object
            );
            assert_eq!(te.streamer_type(), 62);
            assert_eq!(te.branch.split_level, 98);
            assert_eq!(te.branch.entry_offset_len, 1000);
            assert_eq!(te.branch.leaves.len(), 0);
            assert_eq!(te.chksum(), top.chksum() as i32);
            assert_eq!(te.class_name(), "Outer");
            assert_eq!(te.parent_name(), "Outer");
        }

        // Children of the mid kObjectNode: mid_id (Mid leaf) and the
        // ELIDED inner struct (three Hit leaves, fParentName = Outer).
        match &split.children()[1] {
            SplitChild::Group { children, .. } => {
                assert_eq!(children.len(), 4);
                assert_probe_leaf(
                    &children[0],
                    &(
                        "mid.mid_id",
                        3,
                        0,
                        0,
                        1,
                        4,
                        3,
                        mid.chksum() as i32,
                        mid.clsver() as i16,
                        0,
                    ),
                );
                let te = match children[0].branch() {
                    crate::Branch::Element(te) => te,
                    _ => panic!("leaf must be a TBranchElement"),
                };
                assert_eq!(te.parent_name(), "Mid");
                let expected: [(&str, i32, i32, i32, i32, i32); 3] = [
                    ("mid.inner.det", 3, 0, 0, 4, 3),
                    ("mid.inner.edep", 5, 0, 1, 4, 5),
                    ("mid.inner.tag", 300, 1000, 2, 0, 300),
                ];
                for (child, (name, stype, eol, fid, lentype, ltype)) in
                    children[1..].iter().zip(expected.iter())
                {
                    assert_probe_leaf(
                        child,
                        &(
                            *name,
                            *stype,
                            *eol,
                            *fid,
                            1,
                            *lentype,
                            *ltype,
                            hit.chksum() as i32,
                            hit.clsver() as i16,
                            0,
                        ),
                    );
                    let te = match child.branch() {
                        crate::Branch::Element(te) => te,
                        _ => panic!("leaf must be a TBranchElement"),
                    };
                    assert_eq!(te.parent_name(), "Mid", "{} fParentName", name);
                }
            }
            _ => panic!("mid must split into a kObjectNode group"),
        }

        // fLeaves: top placeholder + oid + mid_id + elided Hit(3) (the
        // kObjectNode contributes nothing).
        // `attach_children` first (see `split_nested_splitlevel99_matches_probe`).
        split.attach_children();
        let names: Vec<&str> = split
            .child_leaf_addresses()
            .iter()
            .map(|(l, _)| l.name())
            .collect();
        assert_eq!(
            names,
            vec![
                "out",
                "oid",
                "mid.mid_id",
                "mid.inner.det",
                "mid.inner.edep",
                "mid.inner.tag"
            ]
        );

        drop(split);
        drop(tree);
    }

    /// Trailing-dot naming at every depth (probe `evt_dot.` / `edot.`):
    /// every child name is prefixed `<parent>.` (dot-joined full paths),
    /// including the leaves inside the `kObjectNode`s.
    #[test]
    #[cfg(feature = "derive")]
    fn split_nested_trailing_dot_naming_matches_probe() {
        let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt_dot.", 99);

        let names: Vec<&str> = split.children().iter().map(|c| c.branch().name()).collect();
        assert_eq!(
            names,
            vec![
                "evt_dot.id",
                "evt_dot.primary",
                "evt_dot.mid",
                "evt_dot.pair[2]"
            ],
            "top-level children keep the <parent>.<field> convention"
        );

        // Children of the primary kObjectNode: dot-prefixed full paths.
        match &split.children()[1] {
            SplitChild::Group { children, .. } => {
                let names: Vec<&str> = children.iter().map(|c| c.branch().name()).collect();
                assert_eq!(
                    names,
                    vec![
                        "evt_dot.primary.det",
                        "evt_dot.primary.edep",
                        "evt_dot.primary.tag"
                    ]
                );
            }
            _ => panic!("primary must split into a kObjectNode group"),
        }

        // Children of the mid kObjectNode (ELIDED: the inner struct unrolls
        // into dot-prefixed Hit leaf columns).
        match &split.children()[2] {
            SplitChild::Group { children, .. } => {
                let names: Vec<&str> = children.iter().map(|c| c.branch().name()).collect();
                assert_eq!(
                    names,
                    vec![
                        "evt_dot.mid.mid_id",
                        "evt_dot.mid.inner.det",
                        "evt_dot.mid.inner.edep",
                        "evt_dot.mid.inner.tag"
                    ]
                );
            }
            _ => panic!("mid must split into a kObjectNode group"),
        }

        drop(split);
        drop(tree);
    }

    /// `split_level = 2` boundary (probe rule: a nested field splits into a
    /// `kObjectNode` iff the parent's own split level > 1): at level 2 the
    /// nested fields become `kObjectNode`s (children `fSplitLevel = 1`) and
    /// their fields are leaves; at level 1 they stay single unsplit leaves.
    #[test]
    #[cfg(feature = "derive")]
    fn split_nested_splitlevel2_boundary() {
        let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt", 2);
        match &split.children()[1] {
            SplitChild::Group { branch, .. } => {
                let te = match &**branch {
                    crate::Branch::Element(te) => te,
                    _ => panic!("kObjectNode must be a TBranchElement"),
                };
                assert_eq!(te.branch.split_level, 1, "kObjectNode fSplitLevel = P - 1");
            }
            other => panic!("nested field must split at split_level 2, got {:?}", other),
        }
        drop(split);
        drop(tree);

        let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt", 1);
        match &split.children()[1] {
            SplitChild::Leaf { .. } => {}
            other => panic!(
                "nested field must stay a leaf at split_level 1, got {:?}",
                other
            ),
        }
        drop(split);
        drop(tree);
    }

    /// End-to-end roundtrip: write split nested-struct trees (3 entries, no
    /// compression) and read them back through oxyroot's own reader with exact
    /// field equality. Two hierarchies are exercised:
    ///
    /// * `split_level = 1` (probe `evt_s1`): the nested struct fields are
    ///   SINGLE unsplit leaf `TBranchElement`s carrying the whole struct as one
    ///   `write_struct_nested_member` class-buffer frame per entry, and the
    ///   `[Inner; 2]` field is N consecutive per-element frames;
    /// * `split_level = 99` (probe `evt_s99`): the nested struct fields split
    ///   into `kObjectNode` sub-branches whose leaves are read back through
    ///   the regular primitive / string readers (`primary.det`,
    ///   `mid.inner.tag`, ...), while `[Inner; 2]` stays an unsplit leaf.
    ///
    /// The probe structs have no derived `Unmarshaler` (derive only generates
    /// `Marshaler`), so the read-back decodes the baskets manually, mirroring
    /// the derive's marshal order exactly (the `get_basket` pattern of the 104
    /// differential tests).
    #[test]
    #[cfg(feature = "derive")]
    fn split_nested_roundtrip_through_reader() {
        let items = [
            ProbeNestedEvt {
                id: 1,
                primary: ProbeHit {
                    det: 10,
                    edep: 1.5,
                    tag: "a".to_string(),
                },
                mid: ProbeMid {
                    mid_id: 100,
                    inner: ProbeHit {
                        det: 11,
                        edep: 2.5,
                        tag: "bb".to_string(),
                    },
                },
                pair: [
                    ProbeHit {
                        det: 12,
                        edep: 3.5,
                        tag: "ccc".to_string(),
                    },
                    ProbeHit {
                        det: 13,
                        edep: 4.5,
                        tag: "dddd".to_string(),
                    },
                ],
            },
            ProbeNestedEvt {
                id: 2,
                primary: ProbeHit {
                    det: 20,
                    edep: 5.5,
                    tag: "".to_string(),
                },
                mid: ProbeMid {
                    mid_id: 200,
                    inner: ProbeHit {
                        det: 21,
                        edep: 6.5,
                        tag: "x".to_string(),
                    },
                },
                pair: [
                    ProbeHit {
                        det: 22,
                        edep: 7.5,
                        tag: "y".to_string(),
                    },
                    ProbeHit {
                        det: 23,
                        edep: 8.5,
                        tag: "zz".to_string(),
                    },
                ],
            },
            ProbeNestedEvt {
                id: 3,
                primary: ProbeHit {
                    det: 30,
                    edep: 9.5,
                    tag: "longer tag value here".to_string(),
                },
                mid: ProbeMid {
                    mid_id: 300,
                    inner: ProbeHit {
                        det: 31,
                        edep: 10.5,
                        tag: "z".to_string(),
                    },
                },
                pair: [
                    ProbeHit {
                        det: 32,
                        edep: 11.5,
                        tag: "q".to_string(),
                    },
                    ProbeHit {
                        det: 33,
                        edep: 12.5,
                        tag: "w".to_string(),
                    },
                ],
            },
        ];

        let path = std::env::temp_dir().join(format!(
            "oxyroot_test_split_nested_rt_{}.root",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let mut file = RootFile::create(&path).expect("create");
            file.set_compression(crate::Compression::None)
                .expect("compression");
            let mut tree = WriterTree::new("t");
            tree.new_branch_with_split("evt", items.iter().cloned(), 1)
                .expect("nested fields accepted");
            tree.write(&mut file).expect("write");
            file.finish().expect("finish");
        }

        {
            let mut f = RootFile::open(&path).expect("reopen");
            let tree = f.get_tree("t").expect("get tree");
            let parent = tree.branch("evt").expect("branch evt");

            // Mirror decode of the `pair[2]` leaf: N consecutive
            // `write_struct_nested_array_member` class-buffer frames
            // (`read_struct_nested_member` verifies the masked count and
            // the class version).
            let decode_hit = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeHit> {
                let det = r.read_i32()?;
                let edep = r.read_f32()?;
                let tag = r.read_stl_string_member()?;
                Ok(ProbeHit { det, edep, tag })
            };
            let pair = parent.branch("pair[2]").expect("pair[2] branch");
            let read_pair: Vec<[ProbeHit; 2]> = pair
                .get_basket(|r| {
                    let a = r.read_struct_nested_member(decode_hit)?;
                    let b = r.read_struct_nested_member(decode_hit)?;
                    Ok([a, b])
                })
                .collect::<oxyroot::MarshallerResult<Vec<_>>>()
                .expect("pair[2] basket");
            assert_eq!(read_pair.len(), 3);
            for (i, got) in read_pair.iter().enumerate() {
                assert_eq!(got[0].det, items[i].pair[0].det, "entry {} pair[0].det", i);
                assert_eq!(
                    got[0].edep, items[i].pair[0].edep,
                    "entry {} pair[0].edep",
                    i
                );
                assert_eq!(got[0].tag, items[i].pair[0].tag, "entry {} pair[0].tag", i);
                assert_eq!(got[1].det, items[i].pair[1].det, "entry {} pair[1].det", i);
                assert_eq!(
                    got[1].edep, items[i].pair[1].edep,
                    "entry {} pair[1].edep",
                    i
                );
                assert_eq!(got[1].tag, items[i].pair[1].tag, "entry {} pair[1].tag", i);
            }

            // Mirror decode of the unsplit `primary` whole-struct frame
            // (`write_struct_nested_member` class-buffer framing): at
            // split_level 1 the nested field is a SINGLE leaf branch named
            // after the field (probe `evt_s1`).
            let primary = parent.branch("primary").expect("primary branch");
            let read_primary: Vec<ProbeHit> = primary
                .get_basket(|r| r.read_struct_nested_member(decode_hit))
                .collect::<oxyroot::MarshallerResult<Vec<_>>>()
                .expect("primary basket");
            assert_eq!(read_primary.len(), 3);
            for (i, got) in read_primary.iter().enumerate() {
                assert_eq!(got.det, items[i].primary.det, "entry {} primary.det", i);
                assert_eq!(got.edep, items[i].primary.edep, "entry {} primary.edep", i);
                assert_eq!(got.tag, items[i].primary.tag, "entry {} primary.tag", i);
            }

            // Mirror decode of the unsplit `mid` whole-struct frame (the
            // nested `Mid` carries a nested `Hit` member: the recursion
            // writes the same frame per level).
            let decode_mid = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeMid> {
                let mid_id = r.read_i32()?;
                let inner = r.read_struct_nested_member(decode_hit)?;
                Ok(ProbeMid { mid_id, inner })
            };
            let mid = parent.branch("mid").expect("mid branch");
            let read_mid: Vec<ProbeMid> = mid
                .get_basket(|r| r.read_struct_nested_member(decode_mid))
                .collect::<oxyroot::MarshallerResult<Vec<_>>>()
                .expect("mid basket");
            assert_eq!(read_mid.len(), 3);
            for (i, got) in read_mid.iter().enumerate() {
                assert_eq!(got.mid_id, items[i].mid.mid_id, "entry {} mid.mid_id", i);
                assert_eq!(
                    got.inner.det, items[i].mid.inner.det,
                    "entry {} mid.inner.det",
                    i
                );
                assert_eq!(
                    got.inner.edep, items[i].mid.inner.edep,
                    "entry {} mid.inner.edep",
                    i
                );
                assert_eq!(
                    got.inner.tag, items[i].mid.inner.tag,
                    "entry {} mid.inner.tag",
                    i
                );
            }

            drop(tree);
            drop(f);
        }

        // --- split_level = 99: the nested fields split into kObjectNode
        // sub-branches; the leaves read back through the regular readers.
        {
            let mut file = RootFile::create(&path).expect("create 99");
            file.set_compression(crate::Compression::None)
                .expect("compression");
            let mut tree = WriterTree::new("t99");
            tree.new_branch_with_split("evt", items.iter().cloned(), 99)
                .expect("nested fields accepted");
            tree.write(&mut file).expect("write");
            file.finish().expect("finish");
        }

        {
            let mut f = RootFile::open(&path).expect("reopen 99");
            let tree = f.get_tree("t99").expect("get tree");
            let parent = tree.branch("evt").expect("branch evt");

            // `[Inner; 2]` stays an unsplit leaf at any split level.
            let decode_hit = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeHit> {
                let det = r.read_i32()?;
                let edep = r.read_f32()?;
                let tag = r.read_stl_string_member()?;
                Ok(ProbeHit { det, edep, tag })
            };
            let pair = parent.branch("pair[2]").expect("pair[2] branch");
            let read_pair: Vec<[ProbeHit; 2]> = pair
                .get_basket(|r| {
                    let a = r.read_struct_nested_member(decode_hit)?;
                    let b = r.read_struct_nested_member(decode_hit)?;
                    Ok([a, b])
                })
                .collect::<oxyroot::MarshallerResult<Vec<_>>>()
                .expect("pair[2] basket");
            assert_eq!(read_pair.len(), 3);
            for (i, got) in read_pair.iter().enumerate() {
                assert_eq!(got[0].det, items[i].pair[0].det, "entry {} pair[0].det", i);
                assert_eq!(
                    got[0].edep, items[i].pair[0].edep,
                    "entry {} pair[0].edep",
                    i
                );
                assert_eq!(got[0].tag, items[i].pair[0].tag, "entry {} pair[0].tag", i);
                assert_eq!(got[1].det, items[i].pair[1].det, "entry {} pair[1].det", i);
                assert_eq!(
                    got[1].edep, items[i].pair[1].edep,
                    "entry {} pair[1].edep",
                    i
                );
                assert_eq!(got[1].tag, items[i].pair[1].tag, "entry {} pair[1].tag", i);
            }

            // The `kObjectNode` leaf paths read back the exact split values
            // through the regular primitive / string readers.
            let det = parent
                .branch("primary.det")
                .expect("primary.det leaf branch");
            let read_det: Vec<i32> = det.as_iter::<i32>().expect("det iterator").collect();
            assert_eq!(read_det.len(), 3);
            for (i, got) in read_det.iter().enumerate() {
                assert_eq!(*got, items[i].primary.det, "entry {} primary.det", i);
            }
            let tag = parent
                .branch("primary.tag")
                .expect("primary.tag leaf branch");
            let read_tag: Vec<String> = tag.as_iter::<String>().expect("tag iterator").collect();
            assert_eq!(read_tag.len(), 3);
            for (i, got) in read_tag.iter().enumerate() {
                assert_eq!(got, &items[i].primary.tag, "entry {} primary.tag", i);
            }
            let mid_id = parent.branch("mid.mid_id").expect("mid.mid_id leaf branch");
            let read_mid_id: Vec<i32> = mid_id.as_iter::<i32>().expect("mid_id iterator").collect();
            assert_eq!(read_mid_id.len(), 3);
            for (i, got) in read_mid_id.iter().enumerate() {
                assert_eq!(*got, items[i].mid.mid_id, "entry {} mid.mid_id", i);
            }
            // The ELIDED `mid.inner` nested member of the `mid` kObjectNode
            // is unrolled into three leaf columns read back through the
            // regular primitive / string readers.
            let mid_inner_det = parent
                .branch("mid.inner.det")
                .expect("mid.inner.det leaf branch");
            let read_mid_inner_det: Vec<i32> = mid_inner_det
                .as_iter::<i32>()
                .expect("mid.inner.det iterator")
                .collect();
            assert_eq!(read_mid_inner_det.len(), 3);
            for (i, got) in read_mid_inner_det.iter().enumerate() {
                assert_eq!(*got, items[i].mid.inner.det, "entry {} mid.inner.det", i);
            }
            let mid_inner_edep = parent
                .branch("mid.inner.edep")
                .expect("mid.inner.edep leaf branch");
            let read_mid_inner_edep: Vec<f32> = mid_inner_edep
                .as_iter::<f32>()
                .expect("mid.inner.edep iterator")
                .collect();
            assert_eq!(read_mid_inner_edep.len(), 3);
            for (i, got) in read_mid_inner_edep.iter().enumerate() {
                assert_eq!(*got, items[i].mid.inner.edep, "entry {} mid.inner.edep", i);
            }
            let mid_inner_tag = parent
                .branch("mid.inner.tag")
                .expect("mid.inner.tag leaf branch");
            let read_mid_inner_tag: Vec<String> = mid_inner_tag
                .as_iter::<String>()
                .expect("mid.inner.tag iterator")
                .collect();
            assert_eq!(read_mid_inner_tag.len(), 3);
            for (i, got) in read_mid_inner_tag.iter().enumerate() {
                assert_eq!(got, &items[i].mid.inner.tag, "entry {} mid.inner.tag", i);
            }

            drop(tree);
            drop(f);
        }

        let _ = std::fs::remove_file(&path);
    }
}
