//! Basket reading for [`TBranch`]: the `get_baskets_buffer` iterator (on-disk
//! baskets, embedded baskets and multi-leaf projection) and the lightweight
//! accessors (`entries`, `item_type_name`, `reader`).

use super::TBranch;
use super::projection::{embedded_basket_raw_and_offsets, extract_projected_leaf_entries};
use crate::RBuffer;
use crate::riofs::file::RootFileReader;
use crate::root::traits::Named;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::{BranchChunks, FlatChunks, stop_after_err};
use crate::rtree::leaf::Leaf;
use itertools::izip;
use log::trace;
use regex::Regex;
use std::sync::LazyLock;

impl TBranch {
    pub(crate) fn try_get_baskets_buffer(
        &self,
    ) -> Box<dyn Iterator<Item = crate::Result<BranchChunks>> + '_> {
        trace!(";TBranch.try_get_baskets_buffer.call:{:?}", true);
        trace!("We are in branch = {}", self.name());

        if let Some(proj) = self.leaf_projection.as_ref() {
            let mut raw_buf = Vec::new();
            let on_disk = izip!(&self.basket_seek, &self.basket_bytes)
                .filter(|(_start, len)| **len > 0)
                .map(move |(start, len)| -> crate::Result<BranchChunks> {
                    let reader = self.reader.as_ref().ok_or_else(|| {
                        crate::error::Error::Format(format!(
                            "TBranch({}): no file reader to read on-disk basket",
                            self.name()
                        ))
                    })?;
                    reader.read_at_into(*start as u64, *len as usize, &mut raw_buf)?;
                    let b = {
                        let mut r = RBuffer::new(&raw_buf, 0);
                        r.read_object_into::<Basket>()?
                    };
                    match b.raw_data_from_raw_buf(&mut raw_buf)? {
                        BasketData::TrustNEntries((n, buf)) => Ok(BranchChunks::IrregularSized((
                            n,
                            extract_projected_leaf_entries(&buf, n, None, proj),
                            0,
                        ))),
                        BasketData::UnTrustNEntries((n, buf, byte_offsets)) => {
                            Ok(BranchChunks::IrregularSized((
                                n,
                                extract_projected_leaf_entries(&buf, n, Some(&byte_offsets), proj),
                                0,
                            )))
                        }
                    }
                });

            let embedded = self.baskets.iter().filter_map(move |b| {
                let eb = embedded_basket_raw_and_offsets(b)?;
                Some(Ok(BranchChunks::IrregularSized((
                    eb.n,
                    extract_projected_leaf_entries(eb.raw, eb.n, eb.offsets.as_deref(), proj),
                    0,
                ))))
            });

            return Box::new(stop_after_err(on_disk.chain(embedded)));
        }

        if self.leaves.len() > 1 {
            let mut raw_buf = Vec::new();
            let on_disk = izip!(&self.basket_seek, &self.basket_bytes)
                .filter(|(_start, len)| **len > 0)
                .map(move |(start, len)| -> crate::Result<BranchChunks> {
                    let reader = self.reader.as_ref().ok_or_else(|| {
                        crate::error::Error::Format(
                            "TBranch: no file reader to read on-disk basket".to_string(),
                        )
                    })?;
                    reader.read_at_into(*start as u64, *len as usize, &mut raw_buf)?;
                    let b = {
                        let mut r = RBuffer::new(&raw_buf, 0);
                        r.read_object_into::<Basket>()?
                    };
                    match b.raw_data_from_raw_buf(&mut raw_buf)? {
                        BasketData::TrustNEntries((n, buf)) => {
                            Ok(BranchChunks::RegularSized((n, 1, buf)))
                        }
                        BasketData::UnTrustNEntries((n, buf, byte_offsets)) => {
                            let mut ranges: Vec<(usize, usize)> =
                                Vec::with_capacity(n.max(0) as usize);
                            for w in byte_offsets.windows(2).take(n.max(0) as usize) {
                                let (Ok(s), Ok(e)) = (usize::try_from(w[0]), usize::try_from(w[1]))
                                else {
                                    return Err(crate::error::Error::Format(
                                        "TBranch: negative basket offset".to_string(),
                                    ));
                                };
                                if buf.get(s..e).is_none() {
                                    return Err(crate::error::Error::Format(format!(
                                        "TBranch: offset window [{s}..{e}] out of range (buf len {})",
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
                                0,
                            )))
                        }
                    }
                });

            let embedded = self.baskets.iter().filter_map(|b| {
                let eb = embedded_basket_raw_and_offsets(b)?;
                if let Some(byte_offsets) = eb.offsets {
                    // eb.raw is borrowed: one basket-level copy into the
                    // shared FlatChunks::data (no per-entry Vec allocations).
                    let data = eb.raw.to_vec();
                    let mut ranges: Vec<(usize, usize)> =
                        Vec::with_capacity(eb.n.max(0) as usize);
                    for w in byte_offsets.windows(2).take(eb.n.max(0) as usize) {
                        let (Ok(s), Ok(e)) = (usize::try_from(w[0]), usize::try_from(w[1])) else {
                            return Some(Err(crate::error::Error::Format(
                                "TBranch: negative embedded basket offset".to_string(),
                            )));
                        };
                        if data.get(s..e).is_none() {
                            return Some(Err(crate::error::Error::Format(format!(
                                "TBranch: embedded offset window [{s}..{e}] out of range (buf len {})",
                                eb.raw.len()
                            ))));
                        }
                        ranges.push((s, e));
                    }
                    Some(Ok(BranchChunks::IrregularSized((
                        eb.n,
                        FlatChunks::new(data, ranges),
                        0,
                    ))))
                } else {
                    Some(Ok(BranchChunks::RegularSized((eb.n, 1, eb.raw.to_vec()))))
                }
            });

            return Box::new(stop_after_err(on_disk.chain(embedded)));
        }

        let mut size_leaves = self.leaves.iter().map(|e| e.etype()).collect::<Vec<_>>();

        trace!("leaves = {:?}", self.leaves.len());

        trace!(
            "try_get_baskets_buffer: (start = {:?}, len = {:?}, chunk_size = {:?})",
            self.basket_seek, self.basket_bytes, size_leaves
        );

        if size_leaves.len() != self.basket_seek.len() {
            let Some(&first) = size_leaves.first() else {
                return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                    "TBranch({}): no leaves to project baskets onto",
                    self.name()
                )))));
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
            return Box::new(std::iter::once(Err(crate::error::Error::Format(format!(
                "TBranch({}): leaves.len() ({}) does not match basket_seek.len() ({})",
                self.name(),
                self.leaves.len(),
                self.basket_seek.len()
            )))));
        };

        trace!(
            "{} {} {} {}",
            self.basket_seek.len(),
            self.basket_bytes.len(),
            size_leaves.len(),
            self.leaves.len()
        );

        let embedded_basket = if !self.baskets.is_empty() {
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

                Ok(BranchChunks::RegularSized((n, chunk_size, buf)))
            }))
        } else {
            None
        };

        let mut raw_buf = Vec::new();
        let ret = izip!(&self.basket_seek, &self.basket_bytes, size_leaves, leaves)
            .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
            .map(
                move |(start, len, mut chunk_size, leave)| -> crate::Result<BranchChunks> {
                    let reader = self.reader.as_ref().ok_or_else(|| {
                        crate::error::Error::Format(format!(
                            "TBranch({}): no file reader to read on-disk basket",
                            self.name()
                        ))
                    })?;
                    reader.read_at_into(*start as u64, *len as usize, &mut raw_buf)?;
                    let b = {
                        let mut r = RBuffer::new(&raw_buf, 0);
                        r.read_object_into::<Basket>()?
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

                    match b.raw_data_from_raw_buf(&mut raw_buf)? {
                        BasketData::TrustNEntries((n, buf)) => {
                            trace!("send ({n},{chunk_size},{:?})", buf);
                            Ok(BranchChunks::RegularSized((n, chunk_size, buf)))
                        }
                        BasketData::UnTrustNEntries((n, buf, byte_offsets)) => match leave {
                            Leaf::C(_) => {
                                trace!("send ({n},{chunk_size},{:?})", buf);
                                Ok(BranchChunks::RegularSized((n, chunk_size, buf)))
                            }
                            Leaf::Element(_) => Err(crate::error::Error::Format(format!(
                                "TBranch({}): unexpected Element leaf in a plain TBranch basket",
                                self.name()
                            ))),
                            _ => {
                                if chunk_size == 0 {
                                    return Err(crate::error::Error::Format(format!(
                                        "TBranch({}): zero chunk_size on basket at {start}",
                                        self.name()
                                    )));
                                }
                                let n_elements_in_buffer = buf.len() / chunk_size as usize;
                                // trial and error...
                                if n_elements_in_buffer == self.entries as usize {
                                    trace!("send ({n},{chunk_size},{:?})", buf);
                                    Ok(BranchChunks::RegularSized((
                                        n_elements_in_buffer as i32,
                                        chunk_size,
                                        buf,
                                    )))
                                } else {
                                    let mut ranges: Vec<(usize, usize)> =
                                        Vec::with_capacity(byte_offsets.len().saturating_sub(1));
                                    for (start, stop) in
                                        byte_offsets.iter().zip(byte_offsets.iter().skip(1))
                                    {
                                        let (Ok(s), Ok(e)) =
                                            (usize::try_from(*start), usize::try_from(*stop))
                                        else {
                                            return Err(crate::error::Error::Format(format!(
                                                "TBranch({}): negative basket offset",
                                                self.name()
                                            )));
                                        };
                                        if buf.get(s..e).is_none() {
                                            return Err(crate::error::Error::Format(format!(
                                                "TBranch({}): offset window [{s}..{e}] out of range (buf len {})",
                                                self.name(),
                                                buf.len()
                                            )));
                                        }
                                        ranges.push((s, e));
                                    }
                                    // Zero-copy: the owned basket buffer moves
                                    // into FlatChunks::data.
                                    Ok(BranchChunks::IrregularSized((
                                        n,
                                        FlatChunks::new(buf, ranges),
                                        0,
                                    )))
                                }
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
                        log::error!(";TBranch({name}): {e}");
                        None
                    }
                }),
        )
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

                #[cfg_attr(
                    not(test),
                    expect(clippy::expect_used, reason = "compile-time constant regex literal")
                )]
                static RE_TITLE_HAS_DIMS: LazyLock<Regex> = LazyLock::new(|| {
                    Regex::new(r"^([^\[\]]*)(\[[^\[\]]+\])+").expect("valid static regex")
                });
                #[cfg_attr(
                    not(test),
                    expect(clippy::expect_used, reason = "compile-time constant regex literal")
                )]
                static RE_ITEM_DIM_PATTERN: LazyLock<Regex> =
                    LazyLock::new(|| Regex::new(r"\[([1-9][0-9]*)\]").expect("valid static regex"));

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
