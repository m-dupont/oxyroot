//! Basket reading for [`TBranch`]: the `get_baskets_buffer` iterator (on-disk
//! baskets, embedded baskets and multi-leaf projection) and the lightweight
//! accessors (`entries`, `item_type_name`, `reader`).

use super::TBranch;
use super::projection::{embedded_basket_raw_and_offsets, extract_projected_leaf_entries};
use crate::RBuffer;
use crate::riofs::file::RootFileReader;
use crate::root::traits::Named;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::BranchChunks;
use crate::rtree::leaf::Leaf;
use itertools::izip;
use log::trace;
use regex::Regex;
use std::sync::LazyLock;

impl TBranch {
    pub(crate) fn get_baskets_buffer(&self) -> Box<dyn Iterator<Item = BranchChunks> + '_> {
        trace!(";TBranch.get_baskets_buffer.call:{:?}", true);
        trace!("We are in branch = {}", self.name());

        if let Some(proj) = self.leaf_projection.as_ref() {
            // Lot H5: `map_while` stops the iteration cleanly on the first
            // unreadable / corrupted basket (logging the error) instead of
            // panicking or silently shifting entry indices.
            let on_disk = izip!(&self.basket_seek, &self.basket_bytes)
                .filter(|(_start, len)| **len > 0)
                .map_while(move |(start, len)| {
                    let mut reader = match self.reader.as_ref() {
                        Some(r) => r.clone(),
                        None => {
                            log::error!(
                                ";TBranch({}): no file reader to read on-disk basket",
                                self.name()
                            );
                            return None;
                        }
                    };
                    let buf = match reader.read_at(*start as u64, *len as u64) {
                        Ok(buf) => buf,
                        Err(e) => {
                            log::error!(
                                ";TBranch({}): read_at({start}, {len}) failed: {e}",
                                self.name()
                            );
                            return None;
                        }
                    };
                    let mut r = RBuffer::new(&buf, 0);
                    let b = match r.read_object_into::<Basket>() {
                        Ok(b) => b,
                        Err(e) => {
                            log::error!(";TBranch({}): basket read failed: {e}", self.name());
                            return None;
                        }
                    };
                    match b.raw_data(&mut reader) {
                        Ok(BasketData::TrustNEntries((n, buf))) => {
                            Some(BranchChunks::IrregularSized((
                                n,
                                extract_projected_leaf_entries(&buf, n, None, proj),
                                0,
                            )))
                        }
                        Ok(BasketData::UnTrustNEntries((n, buf, byte_offsets))) => {
                            Some(BranchChunks::IrregularSized((
                                n,
                                extract_projected_leaf_entries(&buf, n, Some(&byte_offsets), proj),
                                0,
                            )))
                        }
                        Err(e) => {
                            log::error!(";TBranch({}): basket raw_data failed: {e}", self.name());
                            None
                        }
                    }
                });

            let embedded = self.baskets.iter().filter_map(move |b| {
                let eb = embedded_basket_raw_and_offsets(b)?;
                Some(BranchChunks::IrregularSized((
                    eb.n,
                    extract_projected_leaf_entries(eb.raw, eb.n, eb.offsets.as_deref(), proj),
                    0,
                )))
            });

            return Box::new(on_disk.chain(embedded));
        }

        if self.leaves.len() > 1 {
            // Lot H5: `map_while` stops the iteration cleanly on the first
            // unreadable / corrupted basket instead of panicking.
            let on_disk = izip!(&self.basket_seek, &self.basket_bytes)
                .filter(|(_start, len)| **len > 0)
                .map_while(|(start, len)| {
                    let mut reader = match self.reader.as_ref() {
                        Some(r) => r.clone(),
                        None => {
                            log::error!(";TBranch: no file reader to read on-disk basket");
                            return None;
                        }
                    };
                    let buf = match reader.read_at(*start as u64, *len as u64) {
                        Ok(buf) => buf,
                        Err(e) => {
                            log::error!(";TBranch: read_at({start}, {len}) failed: {e}");
                            return None;
                        }
                    };
                    let mut r = RBuffer::new(&buf, 0);
                    let b = match r.read_object_into::<Basket>() {
                        Ok(b) => b,
                        Err(e) => {
                            log::error!(";TBranch: basket read failed: {e}");
                            return None;
                        }
                    };
                    match b.raw_data(&mut reader) {
                        Ok(BasketData::TrustNEntries((n, buf))) => {
                            Some(BranchChunks::RegularSized((n, 1, buf)))
                        }
                        Ok(BasketData::UnTrustNEntries((n, buf, byte_offsets))) => {
                            let mut data: Vec<_> = Vec::new();
                            for w in byte_offsets.windows(2).take(n.max(0) as usize) {
                                // Lot H5: bounds-checked slicing on a
                                // corrupted offset window.
                                let (Some(s), Some(e)) = (
                                    usize::try_from(w[0]).ok(),
                                    usize::try_from(w[1]).ok(),
                                ) else {
                                    log::error!(";TBranch: negative basket offset");
                                    return None;
                                };
                                match buf.get(s..e) {
                                    Some(chunk) => data.push(chunk.to_vec()),
                                    None => {
                                        log::error!(
                                            ";TBranch: offset window [{s}..{e}] out of range (buf len {})",
                                            buf.len()
                                        );
                                        return None;
                                    }
                                }
                            }
                            Some(BranchChunks::IrregularSized((n, data, 0)))
                        }
                        Err(e) => {
                            log::error!(";TBranch: basket raw_data failed: {e}");
                            None
                        }
                    }
                });

            let embedded = self.baskets.iter().filter_map(|b| {
                let eb = embedded_basket_raw_and_offsets(b)?;
                if let Some(byte_offsets) = eb.offsets {
                    let data: Vec<_> = byte_offsets
                        .windows(2)
                        .take(eb.n.max(0) as usize)
                        .map(|w| eb.raw[w[0] as usize..w[1] as usize].to_vec())
                        .collect();
                    Some(BranchChunks::IrregularSized((eb.n, data, 0)))
                } else {
                    Some(BranchChunks::RegularSized((eb.n, 1, eb.raw.to_vec())))
                }
            });

            return Box::new(on_disk.chain(embedded));
        }

        let mut size_leaves = self.leaves.iter().map(|e| e.etype()).collect::<Vec<_>>();

        trace!("leaves = {:?}", self.leaves.len());

        trace!(
            "get_baskets_buffer: (start = {:?}, len = {:?}, chunk_size = {:?})",
            self.basket_seek, self.basket_bytes, size_leaves
        );

        if size_leaves.len() != self.basket_seek.len() {
            // Lot H5: guard against an empty leaf list before indexing
            // `size_leaves[0]` (would panic on an out-of-range index).
            let Some(&first) = size_leaves.first() else {
                log::error!(
                    ";TBranch({}): no leaves to project baskets onto",
                    self.name()
                );
                return Box::new(std::iter::empty());
            };
            for _i in 1..self.basket_seek.len() {
                size_leaves.push(first);
            }
        }

        let leaves = if self.leaves.len() == 1 {
            let mut v = Vec::with_capacity(self.basket_seek.len());
            for _ in 0..self.basket_seek.len() {
                v.push(&self.leaves[0]);
            }
            v
        } else if self.leaves.len() == self.basket_seek.len() {
            let mut v = Vec::with_capacity(self.basket_seek.len());
            for l in self.leaves.iter() {
                v.push(l);
            }
            v
        } else {
            // Lot H5: inconsistent leaf/basket counts used to hit
            // `unimplemented!()`; log and stop iterating cleanly instead.
            log::error!(
                ";TBranch({}): leaves.len() ({}) does not match basket_seek.len() ({})",
                self.name(),
                self.leaves.len(),
                self.basket_seek.len()
            );
            return Box::new(std::iter::empty());
        };

        trace!(
            "{} {} {} {}",
            self.basket_seek.len(),
            self.basket_bytes.len(),
            size_leaves.len(),
            self.leaves.len()
        );

        let embedded_basket = if !self.baskets.is_empty() {
            // Lot H5: the `assert_eq!(self.baskets.len(), 1)` invariant is
            // removed — iterate every embedded basket instead of panicking on
            // a malformed multi-basket branch.
            Some(self.baskets.iter().map(|b| {
                let key_lenght = b.key().key_len() as usize;
                let buf = b
                    .key()
                    .buffer()
                    .iter()
                    .skip(key_lenght)
                    .cloned()
                    .collect::<Vec<_>>();
                let n = b.nev_buf();
                let chunk_size = 1;

                BranchChunks::RegularSized((n, chunk_size, buf))
            }))
        } else {
            None
        };

        // Lot H5: `map_while` stops the iteration cleanly on the first
        // unreadable / corrupted basket (logging the error) instead of
        // panicking; entry indices are never silently shifted.
        let ret = izip!(&self.basket_seek, &self.basket_bytes, size_leaves, leaves)
            .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
            .map_while(|(start, len, mut chunk_size, leave)| {
                let mut reader = match self.reader.as_ref() {
                    Some(r) => r.clone(),
                    None => {
                        log::error!(";TBranch({}): no file reader to read on-disk basket", self.name());
                        return None;
                    }
                };
                let buf = match reader.read_at(*start as u64, *len as u64) {
                    Ok(buf) => buf,
                    Err(e) => {
                        log::error!(";TBranch({}): read_at({start}, {len}) failed: {e}", self.name());
                        return None;
                    }
                };
                let mut r = RBuffer::new(&buf, 0);
                let b = match r.read_object_into::<Basket>() {
                    Ok(b) => b,
                    Err(e) => {
                        log::error!(";TBranch({}): basket read failed: {e}", self.name());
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

                match b.raw_data(&mut reader) {
                    Ok(BasketData::TrustNEntries((n, buf))) => {
                        trace!("send ({n},{chunk_size},{:?})", buf);
                        Some(BranchChunks::RegularSized((n, chunk_size, buf)))
                    }
                    Ok(BasketData::UnTrustNEntries((n, buf, byte_offsets))) => match leave {
                        Leaf::C(_) => {
                            // In case of string, we have to use n
                            trace!("send ({n},{chunk_size},{:?})", buf);
                            Some(BranchChunks::RegularSized((n, chunk_size, buf)))
                        }
                        Leaf::Element(_) => {
                            // Lot H5: used to `panic!`; an Element leaf in a
                            // plain TBranch is a malformed state — log and
                            // stop the iteration cleanly.
                            log::error!(
                                ";TBranch({}): unexpected Element leaf in a plain TBranch basket",
                                self.name()
                            );
                            None
                        }
                        _ => {
                            if chunk_size == 0 {
                                log::error!(
                                    ";TBranch({}): zero chunk_size on basket at {start}",
                                    self.name()
                                );
                                return None;
                            }
                            let n_elements_in_buffer = buf.len() / chunk_size as usize;
                            // trial and error...
                            if n_elements_in_buffer == self.entries as usize {
                                trace!("send ({n},{chunk_size},{:?})", buf);
                                Some(BranchChunks::RegularSized((
                                    n_elements_in_buffer as i32,
                                    chunk_size,
                                    buf,
                                )))
                            } else {
                                let mut data: Vec<_> = Vec::new();
                                for (start, stop) in
                                    byte_offsets.iter().zip(byte_offsets.iter().skip(1))
                                {
                                    let (Ok(s), Ok(e)) = (
                                        usize::try_from(*start),
                                        usize::try_from(*stop),
                                    ) else {
                                        log::error!(";TBranch({}): negative basket offset", self.name());
                                        return None;
                                    };
                                    match buf.get(s..e) {
                                        Some(chunk) => data.push(chunk.to_vec()),
                                        None => {
                                            log::error!(
                                                ";TBranch({}): offset window [{s}..{e}] out of range (buf len {})",
                                                self.name(),
                                                buf.len()
                                            );
                                            return None;
                                        }
                                    }
                                }
                                Some(BranchChunks::IrregularSized((n, data, 0)))
                            }
                        }
                    },
                    Err(e) => {
                        log::error!(";TBranch({}): basket raw_data failed: {e}", self.name());
                        None
                    }
                }
            });
        match embedded_basket {
            None => Box::new(ret),
            Some(after) => Box::new(ret.chain(after)),
        }
    }

    pub fn entries(&self) -> i64 {
        self.entries
    }

    pub fn item_type_name(&self) -> String {
        let unknown = "unknown";

        // trace!("len = {} leaves = {:?}", self.leaves.len(), self.leaves);

        if self.leaves.len() == 1 {
            // Lot H5: `leaves.len() == 1` guarantees `first()` is `Some`, but
            // use a safe pattern anyway (no `.unwrap()`).
            if let Some(leave) = self.leaves.first() {
                trace!("leave = {:?}", leave);

                static RE_TITLE_HAS_DIMS: LazyLock<Regex> =
                    LazyLock::new(|| Regex::new(r"^([^\[\]]*)(\[[^\[\]]+\])+").unwrap());
                static RE_ITEM_DIM_PATTERN: LazyLock<Regex> =
                    LazyLock::new(|| Regex::new(r"\[([1-9][0-9]*)\]").unwrap());

                let m = RE_TITLE_HAS_DIMS.captures(leave.title());
                trace!("RE_TITLE_HAS_DIMS = {:?}", m);

                // Lot H5 / 2D fixed arrays: collect EVERY numeric bracket
                // group of the leaf title in outer-to-inner order (e.g.
                // `mat[2][3]` -> `[2, 3]`, `m[2][3][4]` -> `[2, 3, 4]`)
                // instead of only the first one. A title with brackets but
                // no numeric group (variable-length `arr[n]`) degrades to
                // the "dimension 0" (`Some(vec![0])`) case, matching the
                // previous single-dimension behavior.
                let dims = if m.is_some() {
                    let mut dims: Vec<i32> = RE_ITEM_DIM_PATTERN
                        .captures_iter(leave.title())
                        .filter_map(|c| c.get(1).and_then(|g| g.as_str().parse::<i32>().ok()))
                        .collect();
                    if dims.is_empty() {
                        dims.push(0);
                    }
                    Some(dims)
                } else {
                    None
                };

                if let Some(s) = leave.type_name() {
                    return match dims {
                        None => s.to_string(),
                        Some(dims) => {
                            let mut ty = s.to_string();
                            for d in &dims {
                                if *d > 0 {
                                    ty.push_str(&format!("[{}]", d));
                                } else {
                                    ty.push_str("[]");
                                }
                            }
                            ty
                        }
                    };
                }
                // Lot H5: a leaf without a type name (e.g. `Leaf::Element`
                // with `type_name() == None`) used to panic; fall through to
                // the generic "unknown" type name instead.
            }
        }

        unknown.to_string()
    }
    pub(crate) fn reader(&self) -> &Option<RootFileReader> {
        &self.reader
    }
}
