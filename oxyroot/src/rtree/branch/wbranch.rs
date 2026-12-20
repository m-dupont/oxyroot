use self::split_prepare::{
    PreparedSplitBranch, SplitChild, collect_branch_leaves, split_child_branch, write_split_child,
};
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{MarshallerKind, RVersioner};
use crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type;
use crate::rdict::streamers::make_streamer_for_marshaler_type;
use crate::rtree::basket::Basket;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, TLeaf};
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
    #[cfg(feature = "derive")]
    pub(crate) fn children(&self) -> &[SplitChild<'_>] {
        &self.children
    }

    /// Mutable access to the split children (Lot 7c-2): used by the unit tests
    /// to drive the `max_len` bookkeeping and the `fMaximum` sync of a
    /// `SplitChild::StlVec` without writing an entry. The returned slice keeps
    /// the writer's item lifetime `'a` (mutable references are invariant, so
    /// the lifetime must be named explicitly rather than elided).
    #[cfg(test)]
    #[cfg(feature = "derive")]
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

impl<'a> WSplitBranch<'a> {
    /// Build a split branch writer for a flat custom struct `U`.
    ///
    /// Composes [`prepare_split_branch`](split_prepare::WSplitBranch::prepare_split_branch) (the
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

    /// Finish a prepared split branch by boxing the type-erased iterator
    /// (Lot 7c-3): the infallible half of [`WSplitBranch::new`].
    ///
    /// The iterator is consumed EXACTLY once, here: [`WriterTree::new_branch`]
    /// calls [`prepare_split_branch`](split_prepare::WSplitBranch::prepare_split_branch) first (which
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

impl SplitChild<'_> {
    /// The serialized `Branch` of this child (a leaf branch writer for a
    /// `Leaf` child, the `kObjectNode` branch itself for a `Group`, the
    /// `kSTLNode` count branch for a `StlVec`).
    #[cfg(test)]
    #[cfg(feature = "derive")]
    pub(crate) fn branch(&self) -> &Branch {
        match self {
            SplitChild::Leaf { child, .. } => child.branch(),
            SplitChild::Group { branch, .. } => branch,
            SplitChild::StlVec { count_branch, .. } => count_branch.branch(),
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
pub(crate) fn sync_stl_max_len(branch: &mut WBranch<'_>, max_len: i32) -> crate::riofs::Result<()> {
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
#[path = "wbranch_tests.rs"]
mod tests;

// Split-preparation half of the split branch writer (the child-branch
// hierarchy builders and the `PreparedSplitBranch` build context). A
// CHILD module of `wbranch` (file kept at `branch/split_prepare.rs`)
// so the moved items keep resolving the same `super::` paths as before
// the split.
#[path = "split_prepare.rs"]
pub(crate) mod split_prepare;
