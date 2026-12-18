use crate::rbytes::wbuffer::WBuffer;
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
        _children: &mut [WBranch<'_>],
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

    /// Write the field `idx` of one struct item into this split child
    /// branch's current basket (creating it on demand), mirroring
    /// [`write`](#method.write) bookkeeping (entries, entry_number, basket
    /// offsets, basket_size overflow flush). The field bytes come from
    /// [`Marshaler::marshal_field`](crate::Marshaler::marshal_field).
    ///
    /// `split` provides the tree name and `seek_pdir` baked into the child
    /// basket keys; the basket key version is bumped for big files by
    /// `Key::new_key_for_basket_internal` itself.
    pub(crate) fn write_split_field<T>(
        &mut self,
        idx: usize,
        item: &T,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32>
    where
        T: Marshaler + Sized,
    {
        assert_eq!(
            self.branch.tbranch().leaves.len(),
            1,
            "split child branch has one leaf"
        );

        // Lazily create the current basket with a prebuilt key (child branch
        // name, tree name, "TBasket" class, cycle). `new_key_for_basket_internal`
        // already bumps the key version for big files.
        if self.basket.is_none() {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.basket = Some(self.create_new_basket_with_key(key, offset_len));
        }

        let sz_old = self.basket.as_ref().unwrap().wbuf.len();
        let n = item
            .marshal_field(idx, &mut self.basket.as_mut().unwrap().wbuf)
            .map_err(crate::riofs::Error::Rbytes)? as i32;

        let tbranch = self.branch.tbranch_mut();
        tbranch.entries += 1;
        tbranch.entry_number += 1;

        self.basket.as_mut().unwrap().update(sz_old as i64)?;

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
    pub(crate) fn collect_split_child_leaves(&self) -> Vec<(&Leaf, usize)> {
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
    /// The live child branches of the parent, in field order: one basket
    /// writer per struct field.
    children: Vec<WBranch<'a>>,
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

impl WSplitBranch<'_> {
    pub(crate) fn branch(&self) -> &Branch {
        &self.branch
    }

    /// The live child branches of the parent, in field order.
    pub(crate) fn children(&self) -> &[WBranch<'_>] {
        &self.children
    }

    /// Tree name baked into every child basket key (Lot 7a split writing).
    pub(crate) fn tree_name(&self) -> &str {
        &self.tree_name
    }

    /// The child leaves of the parent with the `RefKey::Ptr` addresses used
    /// when serializing the child branches themselves, so the `TTree::fLeaves`
    /// array and each child `TBranchElement::fLeaves` share the same reference
    /// keys and ROOT's reference table deduplicates them. The addresses are
    /// the ones of the leaf objects attached in the parent `fBranches`
    /// ([`attach_children`](#method.attach_children)), the same objects the
    /// child branches serialize in their own `fLeaves`.
    pub(crate) fn child_leaf_addresses(&self) -> Vec<(&Leaf, usize)> {
        self.branch
            .branches()
            .map(|child| {
                let leaf = &child.tbranch().leaves[0];
                (leaf, leaf_ptr(leaf))
            })
            .collect()
    }
}

impl<'a> WSplitBranch<'a> {
    /// Build a split branch writer for a flat custom struct `U`.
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
        let kind = U::kind();
        let fields = match &kind {
            MarshallerKind::Struct { fields } => fields,
            _ => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: type '{}' is not a flat custom struct; \
                     split writing requires a struct of primitive scalars, 1D fixed-size \
                     arrays of primitives, std::string and 1D std::vector of \
                     primitives/std::string",
                    U::class_name()
                )));
            }
        };

        // Flat-struct validation (Lot 7b): every field must be a primitive
        // scalar, a 1D fixed-size array of primitives, a `std::string` or a
        // 1D `std::vector` of primitives / `std::string`. Nested struct
        // fields are rejected explicitly.
        for f in fields {
            if f.nested.is_some() {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' is a nested \
                     struct, which split writing does not support yet",
                    f.name,
                    U::class_name()
                )));
            }
            if let Some(ve) = &f.vec {
                // A 1D `Vec<T>` split child is only supported when the
                // element type is a primitive or `std::string` (`ve.ctype`
                // 61 `kObject` marks a `string` element): a vector of nested
                // structs would need per-element object framing.
                if ve.inner_class_name.is_some() {
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' is a \
                         std::vector of nested structs, which split writing does not support yet",
                        f.name,
                        U::class_name()
                    )));
                }
            } else if f.root_type != "string"
                && crate::rdict::streamers::basic_type_info(f.root_type).is_none()
            {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' has \
                     unsupported type '{}' for split writing (only primitive scalars, 1D \
                     fixed-size arrays of primitives, std::string and 1D std::vector of \
                     primitives/std::string are supported)",
                    f.name,
                    U::class_name(),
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
        for si in &all {
            tree.add_streamer(si.clone());
        }
        let (chksum, clsver) = (streamer.chksum(), streamer.clsver());

        // --- parent split branch -------------------------------------------
        let mut ptbranch = TBranch::new(name.to_string());
        ptbranch.iobits = tree.iobits();
        ptbranch.basket_size = tree.basket_size();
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
        let mut children: Vec<WBranch<'a>> = Vec::with_capacity(fields.len());
        for (idx, f) in fields.iter().enumerate() {
            // ROOT `Unroll` naming (probe-confirmed): a parent name without a
            // trailing dot yields bare child names (`"evt"` -> `"id"`,
            // `"pos[3]"`), a parent name ending with a dot yields
            // `<parent>.<field>`; the array dimension `[N]` of an array field
            // is appended to the child name.
            let child_name = if name.ends_with('.') {
                match f.array_len {
                    Some(n) => format!("{}{}[{}]", name, f.name, n),
                    None => format!("{}{}", name, f.name),
                }
            } else {
                match f.array_len {
                    Some(n) => format!("{}[{}]", f.name, n),
                    None => f.name.to_string(),
                }
            };
            let mut ctbranch = TBranch::new(child_name.clone());
            ctbranch.iobits = tree.iobits();
            ctbranch.basket_size = clamp_basket_size(tree.basket_size());
            ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
            ctbranch.basket_entry.push(0);
            ctbranch.split_level = 0;
            ctbranch.named.title = child_name.clone();

            // Child leaf: ROOT strips the `[N]` array dimension from the
            // branch name for the leaf name and keeps the full branch name as
            // the leaf title (probe: `CLEAF name='pos' title='pos[3]'`,
            // `CLEAF name='mask' title='mask[2]'`), so the leaf name is the
            // branch name truncated at the first `[`.
            let len = match f.array_len {
                Some(n) => n as i32,
                None => 1,
            };
            let unsigned = is_unsigned_root_type(f.root_type);
            let leaf_name = match child_name.find('[') {
                Some(pos) => &child_name[..pos],
                None => child_name.as_str(),
            };
            // ROOT writes the branch `fStreamerType` into the child leaf's
            // `fType` (`tree/tree/src/TBranchElement.cxx`:
            // `new TLeafElement(this, name, fID, fStreamerType)`), so the
            // streamer element type code is resolved once here and used both
            // for the leaf `fType` and the branch `fStreamerType`.
            let stype = match field_streamer_type(&streamer, idx) {
                Some(stype) => stype,
                None => {
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                         resolvable streamer element type",
                        f.name,
                        U::class_name()
                    )));
                }
            };
            // Lot 7b: a `String` or 1D `Vec<T>` field is an STL child
            // (`fStreamerType = 300` / `kSTL`), whose metadata differs from
            // the primitive child's (ROOT 6.40.06 probe of a split struct
            // with `std::string` / `std::vector<T>` members):
            //
            // * the branch `fEntryOffsetLen` is the tree default (1000) —
            //   `TBranchElement::Init` sets it for `fStreamerType >
            //   kFloat16` (300 qualifies), while a primitive child keeps 0
            //   (the probe's `entryOffsetLen = 12` on the STL children is
            //   ROOT's `WriteBasketImpl` shrinking `fEntryOffsetLen` to
            //   `4 * fNevBuf` at write time, not the initial value: the
            //   written TBasket header still carries `fNevBufSize = 1000`,
            //   `TBasket.cxx` ctor `fNevBufSize(branch->GetEntryOffsetLen())`),
            // * the child leaf carries `fLenType = 0` (NOT the primitive's
            //   element-size etype) and `fType = 300` (`kSTL`, the branch
            //   `fStreamerType`: ROOT's `TLeafElement` ctor copies `fType =
            //   type` from `new TLeafElement(this, name, fID,
            //   fStreamerType)`), `fLen = 1`, `fIsUnsigned = false` — every
            //   STL field of the probe (`label` string,
            //   `counts`/`weights`/`flags`/`tags` vectors) reports `CHILDLEAF
            //   ... len=1 lentype=0`,
            // * ROOT does NOT split `std::vector<std::string>` further
            //   (`TBranchElement.cxx` `Unroll`: `cansplit = false` when the
            //   value class is `string`), so such a child stays a single
            //   `fType = 0` `TBranchElement` like every other STL child.
            let is_stl = f.vec.is_some() || f.root_type == "string" || f.root_type == "std::string";
            if is_stl {
                ctbranch.entry_offset_len = 1000;
            }
            let tleaf = TLeaf::default()
                .with_name(leaf_name.to_string())
                .with_title(child_leaf_title(&child_name, f))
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
                    // Probe: ROOT writes the branch `fStreamerType` into the
                    // child leaf's `fType` (`TBranchElement.cxx`: `new
                    // TLeafElement(this, name, fID, fStreamerType)`, and the
                    // `TLeafElement` ctor copies `fType = type`), so every
                    // child leaf carries the branch streamer type code: 3
                    // for `id`, 300 (`kSTL`) for the string and vector
                    // children (probe `streamertype=300`). The probe's
                    // `lentype=0` on STL children is the leaf `fLenType`
                    // (above), NOT the leaf `fType`.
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

            let mut cbranch = TBranchElement::new(class_name.clone(), ctbranch);
            // Probe: child `fType = 0`, `fStreamerType` = streamer element
            // type code, `fID` = field index, `fParentName` = struct class
            // name, `fSplitLevel = 0`.
            cbranch.set_branch_element_type(0);
            cbranch.set_parent_class_name(&class_name);
            cbranch.set_class_metadata(chksum, clsver as i16);
            cbranch.set_split_streamer_meta(idx as i32, stype);

            children.push(WBranch::new_split_child(Branch::Element(cbranch)));
        }

        // Attach the child branches to the parent `fBranches` right away, as
        // clones: the clones carry the metadata (and the leaves) the parent
        // serializes, and the tree's `fLeaves` array references THE SAME
        // clone leaf objects by `RefKey::Ptr` (see `child_leaf_addresses`),
        // so ROOT's reference table deduplicates them into one leaf per
        // field.
        let attached: Vec<Branch> = children
            .iter()
            .map(|child| child.branch().clone())
            .collect();
        let mut branch = Branch::Element(branch);
        branch.set_branches(attached);

        let tree_name = tree.name().to_string();

        Ok(Self {
            branch,
            children,
            iterator: Box::new(TypedSplitFieldIter { iter: it }),
            class_name,
            split_level,
            tree_name,
            seek_pdir: 0,
        })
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
        let entries = children
            .first()
            .map(|c| c.branch().tbranch().entries)
            .unwrap_or(0);
        self.branch.tbranch_mut().entries = entries;
        self.iterator = iterator;
        self.children = children;

        ret
    }

    /// Flush every child branch's current basket (called at tree close).
    pub(crate) fn flush_children(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        for child in self.children.iter_mut() {
            child.flush_split_child(file)?;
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
        let attached: Vec<Branch> = self
            .children
            .iter()
            .map(|child| child.branch().clone())
            .collect();
        self.branch.set_branches(attached);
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

/// Type-erased per-entry iterator of a split branch: pulls one struct item
/// from the underlying typed iterator and pushes every field to its child
/// branch basket.
pub(crate) trait SplitFieldIter {
    fn fill_next(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        children: &mut [WBranch<'_>],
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
        children: &mut [WBranch<'_>],
    ) -> crate::riofs::Result<Option<i32>> {
        let Some(item) = self.iter.next() else {
            return Ok(None);
        };
        let mut total = 0i32;
        for (idx, child) in children.iter_mut().enumerate() {
            let n = child.write_split_field(idx, &item, split, file, seek_pdir)?;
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

    /// A struct with a nested custom struct field must still be rejected by
    /// `new_branch_with_split` with `Err(crate::Error::Format(_))` (never a
    /// panic, never a silent downgrade to unsplit).
    #[test]
    #[cfg(feature = "derive")]
    fn split_validation_rejects_nested_struct_fields() {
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

        let mut tree = WriterTree::new("t");
        let err = tree
            .new_branch_with_split("evt", std::iter::empty::<WithNested>(), 1)
            .expect_err("nested struct fields must be rejected");
        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
        assert!(
            err.to_string().contains("nested"),
            "error must report the nested struct field, got `{err}`"
        );
    }

    /// A `Vec<Inner>` (vector of nested structs) field must also be rejected
    /// with `Err(crate::Error::Format(_))`.
    #[test]
    #[cfg(feature = "derive")]
    fn split_validation_rejects_vec_of_nested_structs() {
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

        let mut tree = WriterTree::new("t");
        let err = tree
            .new_branch_with_split("evt", std::iter::empty::<WithNestedVec>(), 1)
            .expect_err("vectors of nested structs must be rejected");
        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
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
                other => panic!("child {} must be a TBranchElement", other.name()),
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
}
