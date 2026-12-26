//! Basket reading for [`TBranchElement`]: the `get_baskets_buffer` iterator
//! (on-disk baskets, embedded baskets with streamer-derived headers).

use super::TBranchElement;
use crate::RBuffer;
use crate::root::traits::Named;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::{BranchChunks, FlatChunks, stop_after_err};
use crate::rtree::leaf::Leaf;
use crate::rtree::streamer_type;
use itertools::izip;
use log::trace;
use std::iter::once;

impl TBranchElement {
    pub(crate) fn try_get_baskets_buffer(
        &self,
    ) -> Box<dyn Iterator<Item = crate::Result<BranchChunks>> + '_> {
        let n_on_disk = self
            .branch
            .basket_seek
            .len()
            .min(self.branch.basket_bytes.len());
        self.try_get_baskets_buffer_range(0..n_on_disk, true)
    }

    pub(crate) fn try_get_baskets_buffer_range(
        &self,
        on_disk_range: std::ops::Range<usize>,
        include_embedded: bool,
    ) -> Box<dyn Iterator<Item = crate::Result<BranchChunks>> + '_> {
        trace!(";TBranchElement.try_get_baskets_buffer.call:{:?}", true);
        let n_on_disk = self
            .branch
            .basket_seek
            .len()
            .min(self.branch.basket_bytes.len());
        let range_start = on_disk_range.start.min(n_on_disk);
        let range_end = on_disk_range.end.min(n_on_disk).max(range_start);
        let basket_seek_slice = &self.branch.basket_seek[range_start..range_end];
        let basket_bytes_slice = &self.branch.basket_bytes[range_start..range_end];
        let range_len = basket_seek_slice.len();

        let mut size_leaves = self
            .branch
            .leaves
            .iter()
            .map(|e| e.etype())
            .collect::<Vec<_>>();

        trace!(
            ";TBranchElement.try_get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

        if size_leaves.len() != self.branch.basket_seek.len() {
            let Some(&first) = size_leaves.first() else {
                return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                    "TBranchElement({}): no leaves to project baskets onto",
                    self.name()
                )))));
            };
            size_leaves.clear();
            size_leaves.resize(range_len, first);
        } else {
            size_leaves = size_leaves[range_start..range_end].to_vec();
        }

        let leaves = if self.branch.leaves.len() == 1 {
            let mut v = Vec::with_capacity(range_len);
            for _ in 0..range_len {
                v.push(&self.branch.leaves[0]);
            }
            v
        } else if self.branch.leaves.len() == self.branch.basket_seek.len() {
            self.branch.leaves[range_start..range_end].iter().collect()
        } else {
            return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                "TBranchElement({}): leaves.len() ({}) does not match basket_seek.len() ({})",
                self.name(),
                self.branch.leaves.len(),
                self.branch.basket_seek.len()
            )))));
        };

        let embedded_basket = if include_embedded && !self.branch.baskets.is_empty() {
            let element = self.streamer();

            let header_bytes = streamer_type::header_bytes_from_type(
                self.streamer_type(),
                element,
                self.class_name(),
            );

            trace!("header_bytes = {}", header_bytes);

            Some(self.branch.baskets.iter().map(move |b| {
                let buf = b.key().buffer();
                let n = buf.len() as i32;
                let offsets = b.offsets().iter().chain(once(&n));
                let byte_offsets = offsets.clone().zip(offsets.skip(1));

                // buf is borrowed (&Vec<u8>): one basket-level copy into the
                // shared FlatChunks::data (no per-entry Vec allocations).
                let data = buf.to_vec();
                let mut ranges: Vec<(usize, usize)> = Vec::new();
                for (start, stop) in byte_offsets {
                    let (Ok(s), Ok(e)) = (usize::try_from(*start), usize::try_from(*stop)) else {
                        return Err(crate::error::Error::Format(format!(
                            "TBranchElement({}): negative embedded-basket offset",
                            self.name()
                        )));
                    };
                    if data.get(s..e).is_none() {
                        return Err(crate::error::Error::Format(format!(
                            "TBranchElement({}): embedded offset window [{s}..{e}] out of range (buf len {})",
                            self.name(),
                            buf.len()
                        )));
                    }
                    ranges.push((s, e));
                }

                Ok(BranchChunks::IrregularSized((0, FlatChunks::new(data, ranges), header_bytes)))
            }))
        } else {
            None
        };

        let mut raw_buf = Vec::new();
        let ret = izip!(basket_seek_slice, basket_bytes_slice, size_leaves, leaves)
        .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
        .map(
            move |(start, len, mut chunk_size, leave)| -> crate::Result<BranchChunks> {
                let reader = self.branch.reader().as_ref().ok_or_else(|| {
                    crate::error::Error::Format(format!(
                        "TBranchElement({}): no file reader to read on-disk basket",
                        self.name()
                    ))
                })?;
                reader.read_at_into(*start as u64, *len as usize, &mut raw_buf)?;
                let b = {
                    let mut r = RBuffer::new(&raw_buf, 0);
                    r.read_object_into::<Basket>()?
                };

                match leave {
                    // In case of string, we have to use n
                    Leaf::C(_) | Leaf::Element(_) => {
                        chunk_size = b.entry_size();
                    }
                    _ => {}
                }

                match b.raw_data_from_raw_buf(&mut raw_buf)? {
                    BasketData::TrustNEntries((n, buf)) => {
                        Ok(BranchChunks::RegularSized((n, chunk_size, buf)))
                    }
                    BasketData::UnTrustNEntries((n, buf, byte_offsets)) => match leave {
                        Leaf::C(_) => Ok(BranchChunks::RegularSized((n, chunk_size, buf))),
                        Leaf::Element(_) => {
                            let element = self.streamer();
                            let header_bytes = streamer_type::header_bytes_from_type(
                                self.streamer_type(),
                                element,
                                self.class_name(),
                            );

                            let byte_offsets = byte_offsets.iter().zip(byte_offsets.iter().skip(1));
                            let mut ranges: Vec<(usize, usize)> =
                                Vec::with_capacity(byte_offsets.len());
                            for (start, stop) in byte_offsets {
                                let (Ok(s), Ok(e)) =
                                    (usize::try_from(*start), usize::try_from(*stop))
                                else {
                                    return Err(crate::error::Error::Format(format!(
                                        "TBranchElement({}): negative basket offset",
                                        self.name()
                                    )));
                                };
                                if buf.get(s..e).is_none() {
                                    return Err(crate::error::Error::Format(format!(
                                        "TBranchElement({}): offset window [{s}..{e}] out of range (buf len {})",
                                        self.name(),
                                        buf.len()
                                    )));
                                }
                                ranges.push((s, e));
                            }

                            // Zero-copy: the owned basket buffer moves into
                            // FlatChunks::data, ranges index into it.
                            Ok(BranchChunks::IrregularSized((
                                n,
                                FlatChunks::new(buf, ranges),
                                header_bytes,
                            )))
                        }
                        _ => {
                            if chunk_size == 0 {
                                return Err(crate::error::Error::Format(format!(
                                    "TBranchElement({}): zero chunk_size on basket at {start}",
                                    self.name()
                                )));
                            }
                            let n = buf.len() / chunk_size as usize;
                            Ok(BranchChunks::RegularSized((n as i32, chunk_size, buf)))
                        }
                    },
                }
            },
        );
        match embedded_basket {
            None => Box::new(stop_after_err(ret)),
            Some(after) => Box::new(stop_after_err(ret.chain(after))),
        }
    }

    pub(crate) fn get_baskets_buffer(&self) -> Box<dyn Iterator<Item = BranchChunks> + '_> {
        let name = self.name();
        Box::new(
            self.try_get_baskets_buffer()
                .map_while(move |res| match res {
                    Ok(chunk) => Some(chunk),
                    Err(e) => {
                        log::error!(";TBranchElement({name}): {e}");
                        None
                    }
                }),
        )
    }
}
