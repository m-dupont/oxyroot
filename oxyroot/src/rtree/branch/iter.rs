use crate::rbytes::rbuffer::{RBuffer, RBufferRefsItem};
use crate::rtree::branch::chunks::{BranchChunks, FlatChunks};
use log::trace;
use std::collections::HashMap;
use std::marker::PhantomData;

pub(super) enum ActiveBasket {
    Regular {
        buf: Vec<u8>,
        pos: i64,
        remaining: i32,
        refs: BasketRefs,
    },
    Irregular {
        chunks: FlatChunks,
        idx: usize,
        header_bytes: i32,
    },
}

type BasketRefs = Option<HashMap<i64, RBufferRefsItem>>;

pub(super) struct StreamingBasketIter<I, F, T> {
    chunks: I,
    active: Option<ActiveBasket>,
    func: F,
    marker: PhantomData<fn() -> T>,
}

impl<I, F, T> StreamingBasketIter<I, F, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    F: Fn(&mut RBuffer) -> crate::Result<T>,
{
    pub(super) fn new(chunks: I, func: F) -> Self {
        Self {
            chunks,
            active: None,
            func,
            marker: PhantomData,
        }
    }
}

impl<I, F, T> Iterator for StreamingBasketIter<I, F, T>
where
    I: Iterator<Item = crate::Result<BranchChunks>>,
    F: Fn(&mut RBuffer) -> crate::Result<T>,
{
    type Item = crate::Result<T>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.active.as_mut() {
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
                        let result = (self.func)(&mut r);
                        if r.has_refs() {
                            r.swap_refs(refs);
                        }
                        (result, r.pos())
                    };
                    *pos = new_pos;
                    *remaining -= 1;
                    // Drop the basket buffer as soon as it is exhausted (or a
                    // decode error stops it) so memory is freed promptly.
                    if result.is_err() || *remaining == 0 {
                        self.active = None;
                    }
                    return Some(result);
                }
                Some(ActiveBasket::Irregular {
                    chunks,
                    idx,
                    header_bytes,
                }) => {
                    let Some(entry_buf) = chunks.get(*idx) else {
                        self.active = None;
                        continue;
                    };
                    *idx += 1;
                    let result = {
                        let mut r = RBuffer::new(entry_buf, 0);
                        r.set_skip_header(Some(*header_bytes));
                        (self.func)(&mut r)
                    };
                    return Some(result);
                }
                None => match self.chunks.next()? {
                    Err(e) => return Some(Err(e)),
                    Ok(BranchChunks::RegularSized((n, _chunk_size, buf))) => {
                        if n <= 0 {
                            continue;
                        }
                        self.active = Some(ActiveBasket::Regular {
                            buf,
                            pos: 0,
                            remaining: n,
                            refs: None,
                        });
                    }
                    Ok(BranchChunks::IrregularSized((_n, data_chuncked, header_bytes))) => {
                        trace!(
                            ";Branch.try_get_baskets.unzip.IrregularSized.start.header_bytes:{:?}",
                            header_bytes
                        );
                        if data_chuncked.is_empty() {
                            continue;
                        }
                        self.active = Some(ActiveBasket::Irregular {
                            chunks: data_chuncked,
                            idx: 0,
                            header_bytes,
                        });
                    }
                },
            }
        }
    }
}

/// Yield items from `iter`, stopping immediately after the first `Err` so
/// downstream consumers never observe shifted entries after a basket failure.
pub(crate) fn stop_after_err<'a, T: 'a>(
    mut iter: impl Iterator<Item = crate::Result<T>> + 'a,
) -> impl Iterator<Item = crate::Result<T>> + 'a {
    let mut stopped = false;
    std::iter::from_fn(move || {
        if stopped {
            return None;
        }
        match iter.next() {
            Some(Ok(v)) => Some(Ok(v)),
            Some(Err(e)) => {
                stopped = true;
                Some(Err(e))
            }
            None => None,
        }
    })
}
