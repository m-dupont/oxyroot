use super::WBranch;
use crate::rtree::tree::WriterTree;
use crate::{Marshaler, RootFile};

impl<'a> WBranch<'a> {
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
            const INITIAL_BASKET_RESERVE: usize = 32 * 1024;
            let mut basket = self.create_new_basket_for_tree_name(tree_name, file, seek_pdir);
            let reserve = (self.branch.tbranch().basket_size as usize)
                .min(INITIAL_BASKET_RESERVE)
                .saturating_add(64);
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
        self.flush_mid_stream(file)?;
        let mut basket = self.create_new_basket_for_tree_name(tree_name, file, seek_pdir);
        basket.wbuf.reserve(basket_size.saturating_add(64));
        self.basket = Some(basket);
        Ok(())
    }

    /// Batched counterpart of [`write`](#method.write): pull up to
    /// `max_entries` consecutive items into the current basket through ONE
    /// monomorphized [`MarshalerIter::marshal_batch`](super::iter::MarshalerIter::marshal_batch)
    /// call (no per-entry virtual dispatch and no `WriterTree` round-trip),
    /// replicating the EXACT per-entry bookkeeping of `write`:
    ///
    /// * entry counters (`entries`, `entry_number`) bumped once per entry;
    /// * fixed-size basket (no offset table): `marshal_batch_fixed` returns
    ///   aggregate counters and [`WBasket::update_fixed_batch`](crate::rtree::wbasket::WBasket::update_fixed_batch)
    ///   accounts for the whole batch at once, including the `fNevBufSize` clobber;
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
            self.flush_mid_stream(file)?;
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
                    self.flush_mid_stream(file)?;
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
}
