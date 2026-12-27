use crate::rbytes::UnmarshalerInto;
use crate::rbytes::rbuffer::RBuffer;
use crate::rtree::branch::chunks::BranchChunks;
use crate::rtree::branch::iter::ActiveBasket;
use std::marker::PhantomData;

// ---------------------------------------------------------------------------
// FixedSliceBasketIter: zero-`RBuffer` fast path for fixed-size primitives
// in `RegularSized` baskets.
// ---------------------------------------------------------------------------

/// Fast-path basket iterator for fixed-size primitive types (`T` with
/// `T::fixed_wire_size().is_some()`).
///
/// Decodes contiguous big-endian `RegularSized` basket slices directly via
/// [`UnmarshalerInto::decode_fixed`] without constructing an [`RBuffer`] per
/// element. Falls back to the exact
/// [`StreamingBasketIter`](crate::rtree::branch::iter::StreamingBasketIter)
/// `RBuffer`-based stepping for:
///
/// * truncated `RegularSized` baskets (not enough bytes for all `n` entries),
/// * `IrregularSized` baskets (per-entry `RBuffer` with `header_bytes`),
/// * chunk-level errors (propagated as `Some(Err(e))`, iteration continues).
///
/// Error semantics match
/// [`StreamingBasketIter`](crate::rtree::branch::iter::StreamingBasketIter)
/// exactly:
/// * chunk `Some(Err(e))` → yield `Err(e)`, iteration continues;
/// * `Regular` decode error → yield `Err`, drop basket, next chunk;
/// * `Irregular` decode error → yield `Err`, stay active.
///
/// When a fallback basket is exhausted (all its entries decoded, or its chunk
/// vector drained), `next_slow` falls through and pulls the next chunk, so
/// every basket of the column is read; iteration ends only once the chunk
/// iterator itself is exhausted.
pub(super) struct FixedSliceBasketIter<I, T> {
    chunks: I,
    /// Fast-path buffer: truncated to `n * elem_size` so trailing basket
    /// padding is never read.
    pub(super) buf: Vec<u8>,
    /// Entry boundary offset/buffer for fast batch decoding (`FixedBatchIter`).
    pub(super) offset: usize,
    /// Entries remaining in the current fast-path basket.
    pub(super) remaining: i32,
    /// Fallback basket for truncated `RegularSized` or `IrregularSized`
    /// baskets, stepped with the exact `RBuffer` logic of `StreamingBasketIter`.
    pub(super) fallback: Option<ActiveBasket>,
    _marker: PhantomData<fn() -> T>,
}

impl<I, T> FixedSliceBasketIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    pub(super) fn new(chunks: I) -> Self {
        Self {
            chunks,
            buf: Vec::new(),
            offset: 0,
            remaining: 0,
            fallback: None,
            _marker: PhantomData,
        }
    }

    /// Decode one element from the fast-path buffer at `self.offset`.
    #[inline]
    fn decode_fast(&mut self) -> Option<crate::Result<T>> {
        let elem_size = T::fixed_wire_size()?;
        let next_offset = self.offset.checked_add(elem_size)?;
        let slice = self.buf.get(self.offset..next_offset)?;
        let val = T::decode_fixed(slice)?;
        self.offset = next_offset;
        self.remaining -= 1;
        if self.remaining == 0 {
            self.buf.clear();
            self.offset = 0;
        }
        Some(Ok(val))
    }

    /// Step the fallback `ActiveBasket` using the exact `RBuffer` logic of
    /// `StreamingBasketIter`, decoding via `UnmarshalerInto::unmarshal_into`.
    fn step_fallback(&mut self) -> Option<crate::Result<T>> {
        match self.fallback.as_mut() {
            Some(ActiveBasket::Regular {
                buf,
                pos,
                remaining,
                refs,
            }) => {
                let (result, new_pos) = {
                    let mut r = RBuffer::new(buf, 0);
                    r.set_pos(*pos);
                    if refs.is_some() {
                        r.swap_refs(refs);
                    }
                    let result = T::unmarshal_into(&mut r);
                    if r.has_refs() {
                        r.swap_refs(refs);
                    }
                    (result, r.pos())
                };
                *pos = new_pos;
                *remaining -= 1;
                if result.is_err() || *remaining == 0 {
                    self.fallback = None;
                }
                Some(result)
            }
            Some(ActiveBasket::Irregular {
                chunks,
                idx,
                header_bytes,
            }) => match chunks.get(*idx) {
                Some(entry_buf) => {
                    *idx += 1;
                    let result = {
                        let mut r = RBuffer::new(entry_buf, 0);
                        r.set_skip_header(Some(*header_bytes));
                        T::unmarshal_into(&mut r)
                    };
                    Some(result)
                }
                None => {
                    self.fallback = None;
                    // Signal exhaustion; caller loops to pull next chunk.
                    None
                }
            },
            None => None,
        }
    }

    /// Cold path: pull the next chunk or step the fallback.
    #[cold]
    #[inline(never)]
    fn next_slow(&mut self) -> Option<crate::Result<T>> {
        // If a fallback basket is active, step it; if exhausted, fall through
        // to pull the next chunk.
        if let Some(item) = self.step_fallback() {
            return Some(item);
        }

        // Pull the next chunk.
        let elem_size = T::fixed_wire_size()?;

        loop {
            match self.chunks.next()? {
                Err(e) => return Some(Err(e)),
                Ok(BranchChunks::RegularSized((n, _chunk_size, mut buf))) => {
                    if n <= 0 {
                        continue;
                    }
                    let needed = (n as usize).checked_mul(elem_size);
                    match needed {
                        Some(len) if len <= buf.len() => {
                            // Fast path: truncate to exactly n*elem_size so
                            // trailing basket padding is never read.
                            buf.truncate(len);
                            self.buf = buf;
                            self.offset = 0;
                            self.remaining = n;
                            // Decode the first element immediately.
                            return self.decode_fast();
                        }
                        _ => {
                            // Truncated basket or overflow: fall back to
                            // RBuffer-based stepping for exact error semantics.
                            self.fallback = Some(ActiveBasket::Regular {
                                buf,
                                pos: 0,
                                remaining: n,
                                refs: None,
                            });
                            return self.step_fallback();
                        }
                    }
                }
                Ok(BranchChunks::IrregularSized((_n, data_chuncked, header_bytes))) => {
                    if data_chuncked.is_empty() {
                        continue;
                    }
                    self.fallback = Some(ActiveBasket::Irregular {
                        chunks: data_chuncked,
                        idx: 0,
                        header_bytes,
                    });
                    return self.step_fallback();
                }
            }
        }
    }
}

impl<I, T> Iterator for FixedSliceBasketIter<I, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    T: UnmarshalerInto<Item = T>,
{
    type Item = crate::Result<T>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // Fast path: try to decode from the buffered slice.
        if self.remaining > 0
            && let Some(result) = self.decode_fast()
        {
            return Some(result);
        }
        // Cold path: pull next chunk or step fallback.
        self.next_slow()
    }
}
