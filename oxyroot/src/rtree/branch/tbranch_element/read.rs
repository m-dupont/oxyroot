//! Basket reading for [`TBranchElement`]: the `get_baskets_buffer` iterator
//! (on-disk baskets, embedded baskets with streamer-derived headers).

use super::TBranchElement;
use crate::RBuffer;
use crate::root::traits::Named;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::BranchChunks;
use crate::rtree::leaf::Leaf;
use crate::rtree::streamer_type;
use itertools::izip;
use log::trace;
use std::iter::once;

impl TBranchElement {
    pub(crate) fn get_baskets_buffer(&self) -> Box<dyn Iterator<Item = BranchChunks> + '_> {
        trace!(";TBranchElement.get_baskets_buffer.call:{:?}", true);
        let mut size_leaves = self
            .branch
            .leaves
            .iter()
            .map(|e| e.etype())
            .collect::<Vec<_>>();

        trace!(
            ";TBranchElement.get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

        if size_leaves.len() != self.branch.basket_seek.len() {
            // Lot H5: guard against an empty leaf list before indexing
            // `size_leaves[0]` (would panic on an out-of-range index).
            let Some(&first) = size_leaves.first() else {
                log::error!(
                    ";TBranchElement({}): no leaves to project baskets onto",
                    self.name()
                );
                return Box::new(std::iter::empty());
            };
            for _i in 1..self.branch.basket_seek.len() {
                size_leaves.push(first);
            }
        }

        trace!(
            ";TBranchElement.get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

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
            // Lot H5: inconsistent leaf/basket counts used to hit
            // `unimplemented!()`; log and stop iterating cleanly instead.
            log::error!(
                ";TBranchElement({}): leaves.len() ({}) does not match basket_seek.len() ({})",
                self.name(),
                self.branch.leaves.len(),
                self.branch.basket_seek.len()
            );
            return Box::new(std::iter::empty());
        };

        trace!(
            ";TBranchElement.get_baskets_buffer.size_leaves:{:?}",
            size_leaves
        );

        let embedded_basket = if !self.branch.baskets.is_empty() {
            // Lot H5: the `assert_eq!(self.branch.baskets.len(), 1)` invariant
            // is removed — iterate every embedded basket instead of panicking
            // on a malformed multi-basket branch.

            let element = self.streamer();

            let header_bytes = streamer_type::header_bytes_from_type(
                self.streamer_type(),
                element,
                self.class_name(),
            );

            trace!("header_bytes = {}", header_bytes);

            Some(self.branch.baskets.iter().map(move |b| {
                let key_lenght = b.key().key_len();
                let buf = b.key().buffer();

                let n = buf.len() as i32;

                let offsets = b.offsets().iter().chain(once(&n));
                // let offsets = std::iter::once(&key_lenght).chain(offsets);

                // let byte_offsets = offsets.iter().zip(offsets.iter().skip(1));
                let byte_offsets = offsets.clone().zip(offsets.skip(1));
                // .collect();
                // trace!("byte_offsets = {:?}", byte_offsets);
                // trace!("buf = {:?}", buf);

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.byte_offsets: {:?}",
                    byte_offsets.clone().collect::<Vec<_>>()
                );

                let mut data: Vec<_> = Vec::new();
                for (start, stop) in byte_offsets {
                    // Lot H5: bounds-checked slicing on corrupted offsets.
                    let (Ok(s), Ok(e)) = (usize::try_from(*start), usize::try_from(*stop)) else {
                        log::error!(";TBranchElement({}): negative embedded-basket offset", self.name());
                        continue;
                    };
                    match buf.get(s..e) {
                        Some(b) => data.push(b.to_vec()),
                        None => {
                            log::error!(
                                ";TBranchElement({}): embedded offset window [{s}..{e}] out of range (buf len {})",
                                self.name(),
                                buf.len()
                            );
                            continue;
                        }
                    }
                }

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.buf.len: {}",
                    buf.len()
                );
                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.data.len: {}",
                    data.len()
                );

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.data.value: {:?}",
                    data
                );

                trace!(
                    ";TBranchElement.get_baskets_buffer.embedded_basket.buf.key_lenght: {}",
                    key_lenght
                );

                BranchChunks::IrregularSized((0, data, header_bytes))
            }))
        } else {
            None
        };

        trace!(
            ";TBranchElement.get_baskets_buffer.before_zip.basket_seek:{:?}",
            self.branch.basket_seek
        );
        trace!(
            ";TBranchElement.get_baskets_buffer.before_zip.basket_bytes:{:?}",
            self.branch.basket_bytes
        );
        trace!(
            ";TBranchElement.get_baskets_buffer.before_zip.leaves:{:?}",
            leaves
        );

        let ret = izip!(
            &self.branch.basket_seek,
            &self.branch.basket_bytes,
            size_leaves,
            leaves
        )
        .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
        // Lot H5: `map_while` stops the iteration cleanly on the first
        // unreadable / corrupted basket (logging the error) instead of
        // panicking; entry indices are never silently shifted.
        .map_while(|(start, len, mut chunk_size, leave)| {
            let mut reader = match self.branch.reader().as_ref() {
                Some(r) => r.clone(),
                None => {
                    log::error!(";TBranchElement({}): no file reader to read on-disk basket", self.name());
                    return None;
                }
            };
            let buf = match reader.read_at(*start as u64, *len as u64) {
                Ok(buf) => buf,
                Err(e) => {
                    log::error!(";TBranchElement({}): read_at({start}, {len}) failed: {e}", self.name());
                    return None;
                }
            };
            let mut r = RBuffer::new(&buf, 0);
            let b = match r.read_object_into::<Basket>() {
                Ok(b) => b,
                Err(e) => {
                    log::error!(";TBranchElement({}): basket read failed: {e}", self.name());
                    return None;
                }
            };

            trace!(
                "chunk_size = {}, b.entry_size() = {}",
                chunk_size,
                b.entry_size()
            );

            match leave {
                // In case of string, we have to use n
                Leaf::C(_) | Leaf::Element(_) => {
                    chunk_size = b.entry_size();
                }
                _ => {}
            }
            trace!(
                "chunk_size = {}, b.entry_size() = {}",
                chunk_size,
                b.entry_size()
            );
            trace!(
                "classname = {} streamer_type = {}",
                self.class_name(),
                self.streamer_type(),
            );

            match b.raw_data(&mut reader) {
                Ok(BasketData::TrustNEntries((n, buf))) => {
                    trace!("send ({n},{chunk_size},{:?})", buf);
                    Some(BranchChunks::RegularSized((n, chunk_size, buf)))
                }
                Ok(BasketData::UnTrustNEntries((n, buf, byte_offsets))) => match leave {
                    // In case of string, we have to use n
                    Leaf::C(_) => {
                        trace!("send ({n},{chunk_size},{:?})", buf);
                        Some(BranchChunks::RegularSized((n, chunk_size, buf)))
                    }
                    Leaf::Element(_) => {
                        let element = self.streamer();

                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.element:{:?}",
                            element
                        );
                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.streamer_type:{:?}",
                            self.streamer_type()
                        );

                        let header_bytes = streamer_type::header_bytes_from_type(
                            self.streamer_type(),
                            element,
                            self.class_name(),
                        );

                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.header_bytes:{}",
                            header_bytes
                        );
                        // trace!("buf = {:?}", buf);

                        let byte_offsets = byte_offsets.iter().zip(byte_offsets.iter().skip(1));
                        // .collect();
                        // trace!("byte_offsets = {:?}", byte_offsets);
                        // trace!("buf = {:?}", buf);

                        let mut data: Vec<_> = Vec::new();
                        for (start, stop) in byte_offsets {
                            // Lot H5: bounds-checked slicing on corrupted
                            // offsets instead of unchecked indexing.
                            let (Ok(s), Ok(e)) =
                                (usize::try_from(*start), usize::try_from(*stop))
                            else {
                                log::error!(
                                    ";TBranchElement({}): negative basket offset",
                                    self.name()
                                );
                                return None;
                            };
                            match buf.get(s..e) {
                                Some(b) => data.push(b.to_vec()),
                                None => {
                                    log::error!(
                                        ";TBranchElement({}): offset window [{s}..{e}] out of range (buf len {})",
                                        self.name(),
                                        buf.len()
                                    );
                                    return None;
                                }
                            }
                        }

                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.data.value:{:?}",
                            data
                        );
                        trace!(
                            ";TBranchElement.get_baskets_buffer.UnTrustNEntries.data.len:{:?}",
                            data.len()
                        );

                        // trace!("data = {:?}", data);

                        trace!("send ({n},{chunk_size},{:?})", data);
                        Some(BranchChunks::IrregularSized((n, data, header_bytes)))
                    }
                    _ => {
                        if chunk_size == 0 {
                            log::error!(
                                ";TBranchElement({}): zero chunk_size on basket at {start}",
                                self.name()
                            );
                            return None;
                        }
                        let n = buf.len() / chunk_size as usize;
                        trace!("send ({n},{chunk_size},{:?})", buf);
                        Some(BranchChunks::RegularSized((n as i32, chunk_size, buf)))
                    }
                },
                Err(e) => {
                    log::error!(";TBranchElement({}): basket raw_data failed: {e}", self.name());
                    None
                }
            }
        });
        match embedded_basket {
            None => Box::new(ret),
            Some(after) => Box::new(ret.chain(after)),
        }
    }
}
