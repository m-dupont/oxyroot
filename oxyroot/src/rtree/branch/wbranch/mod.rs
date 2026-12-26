use crate::rbytes::wbuffer::WBuffer;
use crate::rbytes::{MarshallerKind, RVersioner};
use crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type;
use crate::rdict::streamers::make_streamer_for_marshaler_type;
use crate::rtree::basket::Basket;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, TLeaf};
use crate::rtree::tree::WriterTree;
use crate::rtree::wbasket::{BasketBytesWritten, BatchEntryInfo, BatchMarshalResult, WBasket};
use crate::{Branch, Marshaler, Named, Object, RootFile, rvers};
use log::{Level, log_enabled, trace};
use std::fmt::Debug;
mod split;

pub(crate) struct FixedBatchResult {
    pub(crate) entries: usize,
    pub(crate) bytes_written: i32,
    pub(crate) max_entry_size: i32,
    pub(crate) should_flush: bool,
}

/// Type-erased iterator of marshalable items for a single branch.
///
/// The underlying iterator and item type are erased **once per branch** when the
/// branch is created (see [WBranch::new]), instead of boxing every entry into a
/// boxed trait object. [marshal_next](MarshalerIter::marshal_next) pulls the next
/// item from the iterator on the stack and marshals it directly into `w` through the
/// branch's [Leaf] (preserving the `TLeafC`/`TLeafElement` bookkeeping of
/// `Leaf::write_to_buffer`), returning the number of bytes written, or `Ok(None)`
/// when the underlying iterator is exhausted.
///
/// [marshal_batch](MarshalerIter::marshal_batch) is the batched counterpart: ONE
/// virtual call fills up to `max_entries` entries (or stops at the per-entry
/// flush threshold / iterator exhaustion) inside the monomorphized loop of
/// [TypedMarshalerIter], eliminating the per-entry virtual dispatch and
/// `WBranch` / `WBranchOrSplit` / `WriterTree` round-trips. The per-entry
/// bookkeeping the caller (`WBranch::write_batch`) replicates — entry counters,
/// `fNevBufSize` clobber, basket offsets, flush threshold — is reported back
/// through [`BatchEntryInfo`].
pub(crate) trait MarshalerIter {
    fn marshal_next(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
    ) -> crate::rbytes::Result<Option<i64>>;

    /// Marshal up to `max_entries` consecutive items directly into `w`
    /// through `leaf`, in one monomorphized loop (no per-entry virtual
    /// dispatch). Stops early when the buffer has grown to `max_bytes`
    /// (the basket size: the entry that trips the per-entry flush
    /// threshold `sz_new + n >= max_bytes` IS written, exactly like the
    /// per-entry `WBranch::write` path), when `max_entries` entries were
    /// written or when the iterator is exhausted. Returns the per-entry
    /// bookkeeping of the entries written; an empty `entries` vector
    /// means the iterator is exhausted.
    fn marshal_batch(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
        max_entries: usize,
        max_bytes: usize,
    ) -> crate::rbytes::Result<BatchMarshalResult>;

    /// Marshal a fixed-size basket without allocating per-entry bookkeeping.
    /// An empty result means the iterator was exhausted on its first pull.
    fn marshal_batch_fixed(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
        max_entries: usize,
        max_bytes: usize,
    ) -> crate::rbytes::Result<FixedBatchResult>;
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

    fn marshal_batch(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
        max_entries: usize,
        max_bytes: usize,
    ) -> crate::rbytes::Result<BatchMarshalResult> {
        // Pre-reserve the basket buffer once for the whole batch, so the
        // monomorphized loop below never reallocates mid-basket. The
        // reservation covers the flush threshold (`max_bytes`) plus one
        // entry of overshoot headroom (an entry may cross the threshold
        // by its own size, exactly like `write`).
        w.reserve(max_bytes.saturating_add(max_bytes));
        let mut entries = Vec::with_capacity(max_entries.min(1024));
        // Monomorphized hot loop: ONE virtual call (this method) fills up
        // to a full basket. The loop stops on the entry cap, iterator
        // exhaustion or the per-entry flush threshold of
        // `WBranch::write` (`sz_new + n >= basket_size`, checked per
        // entry with the exact same operands: `sz_new = sz_old + n`), so
        // the entry that trips the threshold IS included in the batch and
        // the basket boundaries stay byte-for-byte identical to the
        // per-entry path. The per-entry bookkeeping (`sz_old`, byte
        // delta) the caller needs to replicate `WBranch::write` /
        // `WBasket::update` is reported back through `BatchEntryInfo`.
        for _ in 0..max_entries {
            let Some(item) = self.iter.next() else {
                break;
            };
            let sz_old = w.len();
            let n = leaf.write_to_buffer(w, &item)?;
            let sz_new = sz_old + n as usize;
            entries.push(BatchEntryInfo {
                sz_old,
                n: n as i32,
            });
            // Per-entry flush threshold of `WBranch::write`
            // (`sz_new + n >= basket_size`), checked with the exact same
            // operands: the entry that trips it IS written (like `write`,
            // which buffers it before flushing), the loop then stops and
            // the caller rolls the basket.
            if sz_new + n as usize >= max_bytes {
                break;
            }
        }
        Ok(BatchMarshalResult { entries })
    }

    fn marshal_batch_fixed(
        &mut self,
        w: &mut WBuffer,
        leaf: &mut Leaf,
        max_entries: usize,
        max_bytes: usize,
    ) -> crate::rbytes::Result<FixedBatchResult> {
        w.reserve(max_bytes.saturating_add(max_bytes));
        let direct_primitive = leaf.is_direct_primitive_write();
        let mut result = FixedBatchResult {
            entries: 0,
            bytes_written: 0,
            max_entry_size: 0,
            should_flush: false,
        };
        if direct_primitive {
            for _ in 0..max_entries {
                let Some(item) = self.iter.next() else {
                    break;
                };
                let sz_old = w.len();
                let n = w.write_object(&item)? as i32;
                result.entries += 1;
                result.bytes_written += n;
                result.max_entry_size = result.max_entry_size.max(n);
                let sz_new = sz_old + n as usize;
                if sz_new + n as usize >= max_bytes {
                    result.should_flush = true;
                    break;
                }
            }
        } else {
            for _ in 0..max_entries {
                let Some(item) = self.iter.next() else {
                    break;
                };
                let sz_old = w.len();
                let n = leaf.write_to_buffer(w, &item)? as i32;
                result.entries += 1;
                result.bytes_written += n;
                result.max_entry_size = result.max_entry_size.max(n);
                let sz_new = sz_old + n as usize;
                if sz_new + n as usize >= max_bytes {
                    result.should_flush = true;
                    break;
                }
            }
        }
        Ok(result)
    }
}

/// Placeholder item iterator of a split child branch (Lot 7a): a split child
/// is driven field by field through [`WBranch::write_split_field`], never
/// through [`marshal_next`](MarshalerIter::marshal_next). Pulling it is a
/// programming error, so it panics instead of silently writing nothing.
struct NeverMarshalerIter;

impl MarshalerIter for NeverMarshalerIter {
    #[cfg_attr(
        not(test),
        expect(
            clippy::panic,
            reason = "never-called placeholder iterator for split child branch"
        )
    )]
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

    fn marshal_batch(
        &mut self,
        _w: &mut WBuffer,
        _leaf: &mut Leaf,
        _max_entries: usize,
        _max_bytes: usize,
    ) -> crate::rbytes::Result<BatchMarshalResult> {
        // Unlike `marshal_next` (a silent no-op would corrupt the split
        // child's baskets), the batch path returns an error instead of
        // panicking: `WBranch::write_batch` never routes a split child
        // here, and an error keeps the failure visible without a panic
        // hook (no `#[expect]` needed).
        Err(crate::rbytes::Error::Format(
            "internal error: a split child branch must be driven through \
             WBranch::write_split_field, not MarshalerIter::marshal_batch"
                .to_string(),
        ))
    }

    fn marshal_batch_fixed(
        &mut self,
        _w: &mut WBuffer,
        _leaf: &mut Leaf,
        _max_entries: usize,
        _max_bytes: usize,
    ) -> crate::rbytes::Result<FixedBatchResult> {
        Err(crate::rbytes::Error::Format(
            "internal error: a split child branch must be driven through \
             WBranch::write_split_field, not MarshalerIter::marshal_batch_fixed"
                .to_string(),
        ))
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

    /// Create a branch driven directly through [`push_item`](Self::push_item)
    /// rather than a pull iterator (zero `Rc<RefCell>`, zero `StateCallBack`).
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
            return Err(err);
        }
        // trace!(";WBranch.write.call:{:?}", true);
        if self.basket.is_none() {
            let basket = self.create_new_basket(tree, file, seek_pdir);
            self.basket = Some(basket);
        }
        let basket = self
            .basket
            .as_mut()
            .ok_or_else(|| crate::riofs::Error::Format("wbranch basket not initialized".into()))?;
        let basket_len = basket.wbuf.len();

        // The per-entry log identifier is only consumed by the `trace!`
        // below, which the `log` crate short-circuits BEFORE formatting when
        // the Trace level is disabled. Build the identifier ONLY when Trace
        // is actually enabled, so the hot write path performs ZERO
        // `format!`/heap allocation per entry when tracing is off, while
        // keeping the emitted trace line byte-identical when it is on.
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

        // Pull the next item through the leaf first (it may return None). The
        // basket offset bookkeeping then uses the buffer size captured right
        // before the item bytes were written; `n` is the byte delta reported by
        // the leaf, identical to sz_new - sz_old.
        assert_eq!(tbranch.leaves.len(), 1);
        let sz_old = basket_len;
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
                if let Some(ident) = &ident {
                    trace!(";WBranch.write.{ident}.sz_new:{:?}", sz_new);
                }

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

    /// Push a single already-available item directly into this branch's
    /// current basket without going through a pull iterator or callback,
    /// flushing the basket to `file` when the ROOT threshold is crossed.
    #[inline]
    pub(crate) fn push_item<U: Marshaler>(
        &mut self,
        item: &U,
        tree_name: &str,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<i32> {
        if self.init_error.is_some() || self.basket.is_none() {
            self.prepare_push_basket(tree_name, file, seek_pdir)?;
        }
        let tbranch = self.branch.tbranch_mut();
        let leaf = tbranch.leaves.first_mut().ok_or_else(|| {
            crate::riofs::Error::Format("WBranch::push_item expects exactly one leaf".into())
        })?;
        let basket = self
            .basket
            .as_mut()
            .ok_or_else(|| crate::riofs::Error::Format("wbranch basket not initialized".into()))?;
        let n = if leaf.is_direct_primitive_write() {
            let n = basket.wbuf.write_object(item)? as i32;
            basket.basket.nev_buf += 1;
            n
        } else {
            let sz_old = basket.wbuf.len();
            let n = leaf.write_to_buffer(&mut basket.wbuf, item)? as i32;
            basket.update(sz_old as i64)?;
            n
        };
        tbranch.entries += 1;
        tbranch.entry_number += 1;
        if n > basket.basket.nev_size {
            basket.basket.nev_size = n;
        }
        let sz_new = basket.wbuf.len();
        let basket_size = tbranch.basket_size as usize;
        if sz_new + n as usize >= basket_size {
            self.flush_and_roll_push_basket(tree_name, file, seek_pdir, basket_size)?;
        }
        Ok(n)
    }

    #[cold]
    #[inline(never)]
    fn prepare_push_basket(
        &mut self,
        tree_name: &str,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<()> {
        if let Some(err) = self.init_error.take() {
            return Err(err);
        }
        if self.branch.tbranch().leaves.len() != 1 {
            return Err(crate::riofs::Error::Format(
                "WBranch::push_item expects exactly one leaf".into(),
            ));
        }
        if self.basket.is_none() {
            let mut basket = self.create_new_basket_for_tree_name(tree_name, file, seek_pdir);
            let reserve = (self.branch.tbranch().basket_size as usize).saturating_add(64);
            basket.wbuf.reserve(reserve);
            self.basket = Some(basket);
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn flush_and_roll_push_basket(
        &mut self,
        tree_name: &str,
        file: &mut RootFile,
        seek_pdir: i64,
        basket_size: usize,
    ) -> crate::riofs::Result<()> {
        self.flush(file)?;
        let mut basket = self.create_new_basket_for_tree_name(tree_name, file, seek_pdir);
        basket.wbuf.reserve(basket_size.saturating_add(64));
        self.basket = Some(basket);
        Ok(())
    }

    /// Batched counterpart of [`write`](#method.write): pull up to
    /// `max_entries` consecutive items into the current basket through ONE
    /// monomorphized [`MarshalerIter::marshal_batch`] call (no per-entry
    /// virtual dispatch and no `WriterTree` round-trip), replicating the
    /// EXACT per-entry bookkeeping of `write`:
    ///
    /// * entry counters (`entries`, `entry_number`) bumped once per entry;
    /// * fixed-size basket (no offset table): `marshal_batch_fixed` returns
    ///   aggregate counters and [`WBasket::update_fixed_batch`] accounts for
    ///   the whole batch at once, including the `fNevBufSize` clobber;
    /// * variable-size basket (offset table): `WBasket::update(sz_old)` is
    ///   called per entry, preserving the exact per-entry `entry_offset`
    ///   bookkeeping and offset-table growth;
    /// * the flush threshold (`sz_new + n >= basket_size`, relative to the
    ///   buffer the entry was written into) is checked per entry inside the
    ///   selected marshaling method, so the batch stops right after the entry
    ///   that trips it and the basket boundaries stay byte-for-byte identical
    ///   to the per-entry path; the basket is then flushed here and replaced
    ///   immediately with a fresh one.
    ///
    /// Returns `(entries_written, bytes_written)`: the number of entries
    /// written (`0` means the underlying iterator is exhausted, the branch
    /// is done) and the total number of bytes those entries contributed to
    /// the baskets, so the tree writer accumulates `tree.tot_bytes` exactly
    /// like the per-entry round-robin loop (ROOT `TTree::fTotBytes`).
    pub(crate) fn write_batch(
        &mut self,
        tree: &WriterTree<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        max_entries: usize,
    ) -> crate::riofs::Result<(usize, i32)> {
        if let Some(err) = self.init_error.take() {
            return Err(err);
        }
        if max_entries == 0 {
            return Ok((0, 0));
        }
        if self.basket.is_none() {
            let basket = self.create_new_basket(tree, file, seek_pdir);
            self.basket = Some(basket);
        }
        assert_eq!(self.branch.tbranch().leaves.len(), 1);

        if self
            .basket
            .as_ref()
            .is_some_and(|basket| basket.is_fixed_size())
        {
            self.write_batch_fixed(tree, file, seek_pdir, max_entries)
        } else {
            self.write_batch_var(tree, file, seek_pdir, max_entries)
        }
    }

    #[inline(never)]
    fn write_batch_fixed(
        &mut self,
        tree: &WriterTree<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        max_entries: usize,
    ) -> crate::riofs::Result<(usize, i32)> {
        let basket_size = self.branch.tbranch().basket_size as usize;
        let result = {
            let basket = self.basket.as_mut().ok_or_else(|| {
                crate::riofs::Error::Format("wbranch basket not initialized".into())
            })?;
            self.iterator.marshal_batch_fixed(
                &mut basket.wbuf,
                &mut self.branch.tbranch_mut().leaves[0],
                max_entries,
                basket_size,
            )?
        };
        if result.entries > 0 {
            let tbranch = self.branch.tbranch_mut();
            tbranch.entries += result.entries as i64;
            tbranch.entry_number += result.entries as i64;
            self.apply_fixed_batch(result.entries as i32, result.max_entry_size);
        }
        if result.should_flush {
            self.flush(file)?;
            self.basket = Some(self.create_new_basket(tree, file, seek_pdir));
        }
        Ok((result.entries, result.bytes_written))
    }

    #[inline(never)]
    fn write_batch_var(
        &mut self,
        tree: &WriterTree<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
        max_entries: usize,
    ) -> crate::riofs::Result<(usize, i32)> {
        let basket_size = self.branch.tbranch().basket_size as usize;
        let mut written = 0usize;
        // Total bytes written by this batch (the per-entry loop's `tot`
        // accumulator), for the tree writer's `tree.tot_bytes`
        // (ROOT `TTree::fTotBytes`).
        let mut bytes_written = 0i32;

        // Variable-size marshaling retains per-entry offsets and `nev_size`
        // updates. It stops at the entry cap, iterator exhaustion, or the
        // same per-entry flush threshold used by `write`.
        let cap = max_entries;
        let entries = {
            let basket = self.basket.as_mut().ok_or_else(|| {
                crate::riofs::Error::Format("wbranch basket not initialized".into())
            })?;
            self.iterator
                .marshal_batch(
                    &mut basket.wbuf,
                    &mut self.branch.tbranch_mut().leaves[0],
                    cap,
                    basket_size,
                )?
                .entries
        };

        if !entries.is_empty() {
            for info in &entries {
                let tbranch = self.branch.tbranch_mut();
                tbranch.entries += 1;
                tbranch.entry_number += 1;

                let basket = self.basket.as_mut().ok_or_else(|| {
                    crate::riofs::Error::Format("wbranch basket not initialized".into())
                })?;
                basket.update(info.sz_old as i64)?;
                if info.n > basket.basket.nev_size {
                    basket.basket.nev_size = info.n;
                }
                bytes_written += info.n;
                written += 1;

                // Per-entry flush threshold of `write`: `sz_new + n >=
                // basket_size` where `sz_new` is the buffer size captured
                // RIGHT AFTER this entry (`sz_old + n`). Flush, then roll
                // to a fresh basket on demand — exactly what `write` does
                // (the next `write` call creates it lazily, so a threshold
                // tripped by the LAST entry of the whole input only
                // produces an empty trailing basket that `flush` skips).
                let sz_new = info.sz_old + info.n as usize;
                if sz_new + info.n as usize >= basket_size {
                    self.flush(file)?;
                    // `flush` clears the buffer but retains basket counters,
                    // so every threshold flush must install a fresh basket
                    // before returning, including at the entry cap.
                    let basket = self.create_new_basket(tree, file, seek_pdir);
                    self.basket = Some(basket);
                    if written >= max_entries {
                        break;
                    }
                }
            }
        }

        // The trailing basket is flushed by the tree writer at close; its
        // empty-basket guard prevents a phantom basket after a final flush.
        Ok((written, bytes_written))
    }

    /// Apply the fixed-size batch counters of `WBranch::write_batch` to the
    /// current basket (no-op when the basket is absent or variable-size).
    fn apply_fixed_batch(&mut self, count: i32, max_entry: i32) {
        if let Some(basket) = self.basket.as_mut()
            && basket.is_fixed_size()
        {
            basket.update_fixed_batch(count, max_entry);
        }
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

    /// Ensure a basket exists (creating one on demand if absent) and return a
    /// mutable reference to it.
    fn ensure_split_basket(
        &mut self,
        split: &WSplitBranch<'_>,
        file: &mut RootFile,
        seek_pdir: i64,
    ) -> crate::riofs::Result<&mut WBasket> {
        if self.basket.is_none() {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            let basket = self.create_new_basket_with_key(key, offset_len);
            self.basket = Some(basket);
        }
        self.basket
            .as_mut()
            .ok_or_else(|| crate::riofs::Error::Format("wbranch basket not initialized".into()))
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
        let basket = self.ensure_split_basket(split, file, seek_pdir)?;
        let sz_old = basket.wbuf.len();
        let n = item.marshal_field_path(path, &mut basket.wbuf)? as i32;
        basket.update(sz_old as i64)?;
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
        let basket = self.ensure_split_basket(split, file, seek_pdir)?;
        let sz_old = basket.wbuf.len();
        let (_n_elems, written) = basket.wbuf.write_stl_vec_len(count)?;
        basket.update(sz_old as i64)?;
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
        let member_idx = self.split_member_idx();
        let basket = self.ensure_split_basket(split, file, seek_pdir)?;
        let sz_old = basket.wbuf.len();
        let n = item.marshal_vec_element_field(vec_path, member_idx, &mut basket.wbuf)? as i32;
        basket.update(sz_old as i64)?;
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
        // (Basket is guaranteed present: split child writers always create it
        // via `ensure_split_basket` before reaching this bookkeeping.)
        let (nev_buf, sz_new) = match &self.basket {
            Some(b) => (b.basket.nev_buf, b.wbuf.len()),
            None => {
                return Err(crate::riofs::Error::Format(
                    "wbranch basket not initialized".into(),
                ));
            }
        };
        if self.branch.tbranch().entry_offset_len == 0 {
            let nev_size = self.basket.as_ref().map(|b| b.basket.nev_size).unwrap_or(0);
            if n > nev_size
                && let Some(b) = self.basket.as_mut()
            {
                b.basket.nev_size = n;
            }
        }
        let offset_term = 2 * (4 * nev_buf) as usize;
        if sz_new + offset_term + (n as usize) >= self.branch.tbranch().basket_size as usize {
            let key = self.split_child_basket_key(split, file, seek_pdir);
            let offset_len = self.branch.tbranch().entry_offset_len;
            self.flush(file)?;
            let basket = self.create_new_basket_with_key(key, offset_len);
            self.basket = Some(basket);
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
        self.create_new_basket_for_tree_name(tree.name(), f, seek_pdir)
    }

    fn create_new_basket_for_tree_name(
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

    pub(crate) fn flush(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        // Surface a deferred streamer-builder error captured at branch
        // creation (see `init_error`), same as in `write`.
        if let Some(err) = self.init_error.take() {
            return Err(err);
        }
        trace!(";WBranch.flush.call:{:?}", true);
        // A branch with no basket has nothing to flush: skip it instead of
        // unwrapping (mirrors the zero-entry branch case of `write`).
        let Some(basket) = self.basket.as_mut() else {
            return Ok(());
        };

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

pub(crate) use split::{WBranchOrSplit, WSplitBranch, sync_stl_max_len};

#[cfg(test)]
mod tests;

// Split-preparation half of the split branch writer (the child-branch
// hierarchy builders and the `PreparedSplitBranch` build context), split
// into cohesive submodules (pure code motion: the moved items keep
// resolving the same `crate::rtree::branch::wbranch::split_prepare::*`
// paths through the re-exports below).
pub(crate) mod split_prepare;
