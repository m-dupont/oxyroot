//! Basket reading for [`TBranchElement`]: the `get_baskets_buffer` iterator
//! (on-disk baskets, embedded baskets with streamer-derived headers).

use super::TBranchElement;
use crate::RBuffer;
use crate::root::traits::Named;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::{BranchChunks, stop_after_err};
use crate::rtree::leaf::Leaf;
use crate::rtree::streamer_type;
use itertools::izip;
use log::trace;
use std::iter::once;

impl TBranchElement {
    pub(crate) fn try_get_baskets_buffer(
        &self,
    ) -> Box<dyn Iterator<Item = crate::Result<BranchChunks>> + '_> {
        trace!(";TBranchElement.try_get_baskets_buffer.call:{:?}", true);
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
            for _i in 1..self.branch.basket_seek.len() {
                size_leaves.push(first);
            }
        }

        let leaves = if self.branch.leaves.len() == 1 {
            let mut v = Vec::new();
            for _ in 0..self.branch.basket_seek.len() {
                v.push(&self.branch.leaves[0]);
            }
            v
        } else if self.branch.leaves.len() == self.branch.basket_seek.len() {
            let mut v = Vec::new();
            for l in self.branch.leaves.iter() {
                v.push(l);
            }
            v
        } else {
            return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                "TBranchElement({}): leaves.len() ({}) does not match basket_seek.len() ({})",
                self.name(),
                self.branch.leaves.len(),
                self.branch.basket_seek.len()
            )))));
        };

        let embedded_basket = if !self.branch.baskets.is_empty() {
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

                let mut data: Vec<_> = Vec::new();
                for (start, stop) in byte_offsets {
                    let (Ok(s), Ok(e)) = (usize::try_from(*start), usize::try_from(*stop)) else {
                        return Err(crate::error::Error::Format(format!(
                            "TBranchElement({}): negative embedded-basket offset",
                            self.name()
                        )));
                    };
                    match buf.get(s..e) {
                        Some(b) => data.push(b.to_vec()),
                        None => {
                            return Err(crate::error::Error::Format(format!(
                                "TBranchElement({}): embedded offset window [{s}..{e}] out of range (buf len {})",
                                self.name(),
                                buf.len()
                            )));
                        }
                    }
                }

                Ok(BranchChunks::IrregularSized((0, data, header_bytes)))
            }))
        } else {
            None
        };

        let ret = izip!(
            &self.branch.basket_seek,
            &self.branch.basket_bytes,
            size_leaves,
            leaves
        )
        .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
        .map(
            |(start, len, mut chunk_size, leave)| -> crate::Result<BranchChunks> {
                let mut reader = self.branch.reader().as_ref().cloned().ok_or_else(|| {
                    crate::error::Error::Format(format!(
                        "TBranchElement({}): no file reader to read on-disk basket",
                        self.name()
                    ))
                })?;
                let buf = reader.read_at(*start as u64, *len as u64)?;
                let mut r = RBuffer::new(&buf, 0);
                let b = r.read_object_into::<Basket>()?;

                match leave {
                    // In case of string, we have to use n
                    Leaf::C(_) | Leaf::Element(_) => {
                        chunk_size = b.entry_size();
                    }
                    _ => {}
                }

                match b.raw_data(&mut reader)? {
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
                            let mut data: Vec<_> = Vec::new();
                            for (start, stop) in byte_offsets {
                                let (Ok(s), Ok(e)) =
                                    (usize::try_from(*start), usize::try_from(*stop))
                                else {
                                    return Err(crate::error::Error::Format(format!(
                                        "TBranchElement({}): negative basket offset",
                                        self.name()
                                    )));
                                };
                                match buf.get(s..e) {
                                    Some(b) => data.push(b.to_vec()),
                                    None => {
                                        return Err(crate::error::Error::Format(format!(
                                            "TBranchElement({}): offset window [{s}..{e}] out of range (buf len {})",
                                            self.name(),
                                            buf.len()
                                        )));
                                    }
                                }
                            }

                            Ok(BranchChunks::IrregularSized((n, data, header_bytes)))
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
