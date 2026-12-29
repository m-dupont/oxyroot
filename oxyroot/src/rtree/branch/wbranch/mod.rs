use crate::rbytes::wbuffer::WBuffer;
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
use log::{Level, log_enabled, trace};
use std::fmt::Debug;

mod batch;
mod iter;
mod split;
mod split_child;

use iter::{MarshalerIter, TypedMarshalerIter};

#[cfg(feature = "parallel")]
const PAR_COMPRESS_WAVE: usize = 16;

#[cfg(feature = "parallel")]
pub(super) struct PendingBasket {
    basket: WBasket,
    entries_at_flush: i64,
}

pub(crate) struct WBranch<'a> {
    pub(super) branch: Branch,
    pub(super) iterator: Box<dyn MarshalerIter + 'a>,
    pub(super) basket: Option<WBasket>,
    #[cfg(feature = "parallel")]
    pub(super) pending_baskets: Vec<PendingBasket>,
    /// Deferred `rdict` error captured at branch creation when the
    /// `TStreamerInfo` builder rejects the branch type's `Marshaler`
    /// metadata (unsupported field type, array length overflow, ...).
    /// `WriterTree::new_branch` keeps its infallible `-> ()` signature, so
    /// the error surfaces on the first `write` / `flush` instead of
    /// panicking at construction time.
    pub(super) init_error: Option<crate::rdict::Error>,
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

    /// Create a branch driven directly through [`push_item`](Self::push_item)
    /// rather than a pull iterator (zero `Rc<RefCell>`).
    pub(crate) fn new_push<U>(name: &str, tree: &mut WriterTree<'a>) -> Self
    where
        U: Marshaler + 'a,
    {
        Self::new_with_basket_size::<U>(name, std::iter::empty(), tree, tree.basket_size())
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
            MarshallerKind::Unsupported => {
                init_error.get_or_insert_with(|| {
                    crate::rdict::Error::Unsupported(format!(
                        "type `{}` does not implement Marshaler::kind() for TTree branch writing",
                        U::class_name()
                    ))
                });
                Branch::Base(tbanch)
            }
        };

        trace!(";WBranch.new.rust_type_to_kind:{:?}", U::kind());

        let mut branch = Self {
            branch,
            iterator: Box::new(TypedMarshalerIter { iter: it }),
            basket: None,
            #[cfg(feature = "parallel")]
            pending_baskets: Vec::new(),
            init_error,
        };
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
            return Err(err);
        }
        if self.basket.is_none() {
            let basket = self.create_new_basket(tree, file, seek_pdir);
            self.basket = Some(basket);
        }
        let basket = self
            .basket
            .as_mut()
            .ok_or_else(|| crate::riofs::Error::Format("wbranch basket not initialized".into()))?;
        let basket_len = basket.wbuf.len();

        // Build the identifier ONLY when Trace is enabled, so the hot write
        // path performs ZERO `format!`/heap allocation per entry otherwise.
        let trace_enabled = log_enabled!(Level::Trace);
        let ident = if trace_enabled {
            Some(format!(
                "{}.a{}",
                self.branch.name(),
                self.branch.tbranch().entries
            ))
        } else {
            None
        };
        let tbranch = self.branch.tbranch_mut();

        assert_eq!(tbranch.leaves.len(), 1);
        let sz_old = basket_len;
        let ret = match self
            .iterator
            .marshal_next(&mut basket.wbuf, &mut tbranch.leaves[0])?
        {
            Some(n) => {
                tbranch.entries += 1;
                tbranch.entry_number += 1;

                basket.update(sz_old as i64)?;

                let n = n as i32;
                if n > basket.basket.nev_size {
                    basket.basket.nev_size = n;
                }

                let sz_new = basket.wbuf.len();
                if let Some(ident) = &ident {
                    trace!(";WBranch.write.{ident}.sz_new:{:?}", sz_new);
                }

                if sz_new + n as usize >= tbranch.basket_size as usize {
                    self.flush_mid_stream(file)?;
                    self.basket = Some(self.create_new_basket(tree, file, seek_pdir));
                }

                Some(n)
            }
            None => None,
        };
        Ok(ret)
    }

    pub(super) fn create_new_basket(
        &mut self,
        tree: &WriterTree<'_>,
        f: &RootFile,
        seek_pdir: i64,
    ) -> WBasket {
        self.create_new_basket_for_tree_name(tree.name(), f, seek_pdir)
    }

    pub(super) fn create_new_basket_for_tree_name(
        &mut self,
        tree_name: &str,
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
        let basket = Basket::new_from_branch_name(
            &self.branch,
            cycle,
            basket_size,
            offset_len,
            tree_name,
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

    fn record_flushed_basket(
        &mut self,
        basket: &WBasket,
        written: BasketBytesWritten,
        entries_at_flush: i64,
    ) {
        trace!(";WBranch.flush.basket_bytes_writter:{:?}", written);
        let BasketBytesWritten {
            tot_bytes,
            zip_bytes,
        } = written;
        let tbranch = self.branch.tbranch_mut();
        tbranch.tot_bytes += tot_bytes;
        tbranch.zip_bytes += zip_bytes;
        tbranch.basket_bytes.push(basket.basket.key().n_bytes());
        tbranch.basket_entry.push(entries_at_flush);
        tbranch.basket_seek.push(basket.basket.key().seek_key());

        trace!(";WBranch.flush.basket_bytes:{:?}", tbranch.basket_bytes);
        trace!(";WBranch.flush.basket_entry:{:?}", tbranch.basket_entry);
        trace!(";WBranch.flush.basket_seek:{:?}", tbranch.basket_seek);
    }

    fn retire_basket_metadata(&mut self, nev_buf: i32) {
        let tbranch = self.branch.tbranch_mut();
        tbranch.write_basket += 1;

        // ROOT-faithful `fEntryOffsetLen` shrink (Lot 7c-1).
        if tbranch.entry_offset_len > 10 && 4 * nev_buf < tbranch.entry_offset_len {
            tbranch.entry_offset_len = if nev_buf < 3 { 10 } else { 4 * nev_buf };
        }
    }

    #[cfg(feature = "parallel")]
    fn can_parallel_compress(file: &RootFile, basket_size: i32) -> bool {
        let margin = (i64::from(basket_size.max(32 * 1024)) * PAR_COMPRESS_WAVE as i64 * 2)
            .max(64 * 1024 * 1024);
        file.raw_compression() % 100 != 0
            && rayon::current_num_threads() > 1
            && (file.use_big_keys()
                || file.end().saturating_add(margin) < file.big_file_threshold())
    }

    #[cfg(feature = "parallel")]
    fn drain_pending_baskets(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        use rayon::prelude::*;

        let mut pending = std::mem::take(&mut self.pending_baskets);
        if pending.is_empty() {
            return Ok(());
        }
        if pending.len() == 1 {
            if let Some(mut item) = pending.pop() {
                let written = item.basket.write_to_file(file)?;
                self.record_flushed_basket(&item.basket, written, item.entries_at_flush);
            }
            return Ok(());
        }

        let is_big_file = file.use_big_keys();
        let raw_compression = file.raw_compression();
        let mut raws = Vec::with_capacity(pending.len());
        let mut adjusts = Vec::with_capacity(pending.len());
        for item in &mut pending {
            let (raw, adjust) = item.basket.prepare_payload(is_big_file)?;
            raws.push(raw);
            adjusts.push(adjust);
        }

        let compressed: crate::rcompress::Result<Vec<(i32, Vec<u8>)>> = raws
            .into_par_iter()
            .map(|raw| {
                let obj_len = raw.len() as i32;
                let buf = crate::rcompress::compress(raw, raw_compression)?;
                Ok((obj_len, buf))
            })
            .collect();

        for ((mut item, adjust), (obj_len, buf)) in
            pending.into_iter().zip(adjusts).zip(compressed?)
        {
            let written = item
                .basket
                .write_precompressed_to_file(file, obj_len, buf, adjust)?;
            self.record_flushed_basket(&item.basket, written, item.entries_at_flush);
        }
        Ok(())
    }

    /// Flush the current basket mid-stream, queueing it for parallel
    /// compression when the `parallel` feature and a multi-threaded Rayon
    /// pool are active on a compressed file well below the 2 GiB boundary.
    pub(crate) fn flush_mid_stream(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        if let Some(err) = self.init_error.take() {
            return Err(err);
        }
        #[cfg(feature = "parallel")]
        if Self::can_parallel_compress(file, self.branch.tbranch().basket_size) {
            let Some(basket) = self.basket.take() else {
                return Ok(());
            };
            if basket.basket.nev_buf == 0 && self.branch.tbranch().write_basket > 0 {
                trace!(";WBranch.flush.skip_empty_trailing_basket:{:?}", true);
                return Ok(());
            }
            let nev_buf = basket.basket.nev_buf;
            let entries_at_flush = self.branch.tbranch().entries();
            self.retire_basket_metadata(nev_buf);
            self.pending_baskets.push(PendingBasket {
                basket,
                entries_at_flush,
            });
            if self.pending_baskets.len() >= PAR_COMPRESS_WAVE {
                self.drain_pending_baskets(file)?;
            }
            return Ok(());
        }
        self.flush(file)
    }

    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        // Surface a deferred streamer-builder error captured at branch
        // creation (see `init_error`), same as in `write`.
        if let Some(err) = self.init_error.take() {
            return Err(err);
        }
        trace!(";WBranch.flush.call:{:?}", true);

        #[cfg(feature = "parallel")]
        if Self::can_parallel_compress(file, self.branch.tbranch().basket_size) {
            if let Some(basket) = self.basket.take()
                && !(basket.basket.nev_buf == 0 && self.branch.tbranch().write_basket > 0)
            {
                let nev_buf = basket.basket.nev_buf;
                let entries_at_flush = self.branch.tbranch().entries();
                self.retire_basket_metadata(nev_buf);
                self.pending_baskets.push(PendingBasket {
                    basket,
                    entries_at_flush,
                });
            }
            return self.drain_pending_baskets(file);
        }

        #[cfg(feature = "parallel")]
        self.drain_pending_baskets(file)?;

        // A branch with no basket has nothing to flush: skip it instead of
        // unwrapping (mirrors the zero-entry branch case of `write`).
        let Some(mut basket) = self.basket.take() else {
            return Ok(());
        };

        // Skip a spurious empty trailing basket when the final entry triggered
        // a mid-write flush and the iterator was then exhausted.
        if basket.basket.nev_buf == 0 && self.branch.tbranch().write_basket > 0 {
            trace!(";WBranch.flush.skip_empty_trailing_basket:{:?}", true);
            return Ok(());
        }

        let written = basket.write_to_file(file)?;
        let entries_at_flush = self.branch.tbranch().entries();
        let nev_buf = basket.basket.nev_buf;
        self.record_flushed_basket(&basket, written, entries_at_flush);
        self.retire_basket_metadata(nev_buf);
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

pub(crate) use split::{WBranchOrSplit, WSplitBranch, sync_stl_max_len};

#[cfg(test)]
mod tests;

pub(crate) mod split_prepare;
