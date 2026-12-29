use crate::Marshaler;
use crate::rbytes::wbuffer::WBuffer;
use crate::rtree::leaf::Leaf;
use crate::rtree::wbasket::{BatchEntryInfo, BatchMarshalResult};

pub(crate) struct FixedBatchResult {
    pub(crate) entries: usize,
    pub(crate) bytes_written: i32,
    pub(crate) max_entry_size: i32,
    pub(crate) should_flush: bool,
}

/// Type-erased iterator of marshalable items for a single branch.
///
/// The underlying iterator and item type are erased **once per branch** when the
/// branch is created (see [`WBranch::new`](super::WBranch::new)), instead of
/// boxing every entry into a boxed trait object.
/// [marshal_next](MarshalerIter::marshal_next) pulls the next item from the
/// iterator on the stack and marshals it directly into `w` through the branch's
/// [Leaf] (preserving the `TLeafC`/`TLeafElement` bookkeeping of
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
pub(super) struct TypedMarshalerIter<I>
where
    I: Iterator,
    I::Item: Marshaler,
{
    pub(super) iter: I,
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
        let target = max_bytes.saturating_add(64);
        let reserve = if w.len() == 0 {
            target.min(32 * 1024 + 64)
        } else {
            target.saturating_sub(w.len())
        };
        w.reserve(reserve);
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
        let target = max_bytes.saturating_add(64);
        let reserve = if w.len() == 0 {
            target.min(32 * 1024 + 64)
        } else {
            target.saturating_sub(w.len())
        };
        w.reserve(reserve);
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
/// is driven field by field through `WBranch::write_split_field_path`, never
/// through [`marshal_next`](MarshalerIter::marshal_next). Pulling it is a
/// programming error, so it panics instead of silently writing nothing.
pub(super) struct NeverMarshalerIter;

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
