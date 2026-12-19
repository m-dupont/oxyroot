use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rbytes::{RVersioner, ensure_maximum_supported_version};
use crate::rcont::objarray::{ReaderObjArray, WriterObjArray};
use crate::riofs::file::{RootFileReader, RootFileStreamerInfoContext};
use crate::root::traits::Named;
use crate::root::traits::Object;
use crate::rtree::basket::{Basket, BasketData};
use crate::rtree::branch::BranchChunks;
use crate::rtree::branch::tbranch_props::TBranchProps;
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::tio_features::TioFeatures;
use crate::{Branch, Marshaler, RBuffer, Unmarshaler, factory_fn_register_impl, rbase, rvers};
use itertools::izip;
use log::trace;
use regex::Regex;
use std::rc::Rc;
use std::sync::LazyLock;

pub(crate) const DEFAULT_BASKET_SIZE: i32 = 32 * 1024;
// pub(crate) const DEFAULT_SPLIT_LEVEL: i32 = 99;
pub(crate) const DEFAULT_MAX_BASKETS: i32 = 10;

/// Minimum basket size (in bytes) accepted by ROOT 6.32.24.
///
/// ROOT's `TBranch` constructors clamp the requested basket size up to 100
/// bytes: `fBasketSize((basketsize < 100) ? 100 : basketsize)`
/// (`root-6.32.24/tree/tree/src/TBranch.cxx`, both `TBranch::TBranch`
/// constructors). Note `TBranch::SetBasketSize` uses a stricter runtime floor
/// (`100 + fName.Length() + fEntryOffsetLen`), but the constructor floor is
/// what `oxyroot` mirrors here.
pub(crate) const MIN_BASKET_SIZE: i32 = 100;

/// Clamp a requested basket size up to [`MIN_BASKET_SIZE`], mirroring ROOT
/// 6.32.24's `TBranch` constructor behavior (`TBranch.cxx`:
/// `fBasketSize((basketsize < 100) ? 100 : basketsize)`). Values at or above
/// the floor are returned unchanged; negative or zero values can never
/// underflow a basket buffer.
pub(crate) fn clamp_basket_size(size: i32) -> i32 {
    size.max(MIN_BASKET_SIZE)
}

#[derive(Debug, Clone)]
enum MultiLeafFieldKind {
    FixedBytes,
    LeafC,
}

#[derive(Debug, Clone)]
struct MultiLeafSchemaEntry {
    kind: MultiLeafFieldKind,
    fixed_len: usize,
    etype: usize,
    unsigned: bool,
    count_leaf_idx: Option<usize>,
    is_count_source: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MultiLeafProjection {
    leaf_index: usize,
    schema: Vec<MultiLeafSchemaEntry>,
}

fn extract_dynamic_count_name(title: &str) -> Option<&str> {
    let open = title.find('[')?;
    let rest = &title[open + 1..];
    let close = rest.find(']')?;
    let inner = &rest[..close];
    if inner.is_empty() || inner.bytes().all(|b| b.is_ascii_digit()) {
        None
    } else {
        Some(inner)
    }
}

/// Lot H5: returns `None` (instead of panicking) on a count-leaf byte size
/// the schema cannot decode.
fn decode_count_value(slice: &[u8], unsigned: bool) -> Option<usize> {
    match slice {
        [b0] => {
            if unsigned {
                Some(*b0 as usize)
            } else {
                Some((*b0 as i8).max(0) as usize)
            }
        }
        [b0, b1] => {
            let arr = [*b0, *b1];
            if unsigned {
                Some(u16::from_be_bytes(arr) as usize)
            } else {
                Some(i16::from_be_bytes(arr).max(0) as usize)
            }
        }
        [b0, b1, b2, b3] => {
            let arr = [*b0, *b1, *b2, *b3];
            if unsigned {
                Some(u32::from_be_bytes(arr) as usize)
            } else {
                Some(i32::from_be_bytes(arr).max(0) as usize)
            }
        }
        [b0, b1, b2, b3, b4, b5, b6, b7] => {
            let arr = [*b0, *b1, *b2, *b3, *b4, *b5, *b6, *b7];
            if unsigned {
                Some(u64::from_be_bytes(arr) as usize)
            } else {
                Some(i64::from_be_bytes(arr).max(0) as usize)
            }
        }
        _ => {
            log::error!(
                ";decode_count_value: unsupported count leaf byte size: {}",
                slice.len()
            );
            None
        }
    }
}

/// Lot H5: returns `None` (instead of panicking on out-of-range slicing) when
/// the entry payload is truncated relative to the projection schema.
fn project_one_entry(
    entry: &[u8],
    proj: &MultiLeafProjection,
    full_row: bool,
) -> Option<(Vec<u8>, usize)> {
    let end_idx = if full_row {
        proj.schema.len()
    } else {
        proj.leaf_index + 1
    };
    let mut counts: Vec<Option<usize>> = vec![None; proj.schema.len()];
    let mut pos = 0usize;
    let mut target = Vec::new();

    for (i, field) in proj.schema[..end_idx].iter().enumerate() {
        match field.kind {
            MultiLeafFieldKind::LeafC => {
                let Some(&b0) = entry.get(pos) else {
                    log::error!(
                        ";project_one_entry: truncated entry at pos {pos} (len {})",
                        entry.len()
                    );
                    return None;
                };
                let (hdr_len, str_len) = if b0 == 255 {
                    let Some(bytes) = entry.get(pos + 1..pos + 5) else {
                        log::error!(
                            ";project_one_entry: truncated long-string header at pos {pos} (len {})",
                            entry.len()
                        );
                        return None;
                    };
                    (
                        5usize,
                        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize,
                    )
                } else {
                    (1usize, b0 as usize)
                };
                let Some(slice) = entry.get(pos..pos + hdr_len + str_len) else {
                    log::error!(
                        ";project_one_entry: truncated string payload at pos {pos} (len {})",
                        entry.len()
                    );
                    return None;
                };
                pos += hdr_len + str_len;
                if i == proj.leaf_index {
                    target = slice.to_vec();
                }
            }
            MultiLeafFieldKind::FixedBytes => {
                let elem_count = match field.count_leaf_idx {
                    Some(cidx) => {
                        // Lot H5: bounds-checked count lookup (the index is
                        // always < schema.len() == counts.len() by
                        // construction; the guard keeps malformed schemas
                        // non-panicking).
                        let Some(count) = counts.get(cidx).copied().flatten() else {
                            log::error!(
                                ";project_one_entry: missing count value at schema index {cidx}"
                            );
                            return None;
                        };
                        count * field.fixed_len
                    }
                    None => field.fixed_len,
                };
                let byte_len = elem_count * field.etype;
                let Some(slice) = entry.get(pos..pos + byte_len) else {
                    log::error!(
                        ";project_one_entry: truncated fixed-bytes payload at pos {pos} (len {})",
                        entry.len()
                    );
                    return None;
                };
                if field.is_count_source {
                    counts[i] = decode_count_value(slice, field.unsigned);
                }
                pos += byte_len;
                if i == proj.leaf_index {
                    target = slice.to_vec();
                }
            }
        }
    }

    Some((target, pos))
}

fn extract_projected_leaf_entries(
    raw: &[u8],
    n: i32,
    offsets: Option<&[i32]>,
    proj: &MultiLeafProjection,
) -> Vec<Vec<u8>> {
    if n <= 0 {
        return Vec::new();
    }
    let count = n as usize;
    let mut out = Vec::with_capacity(count);
    if let Some(offs) = offsets {
        for w in offs.windows(2).take(count) {
            // Lot H5: bounds-checked slicing; a corrupted offset window stops
            // the extraction instead of panicking.
            let (Some(start), Some(stop)) = (
                w.first().and_then(|v| usize::try_from(*v).ok()),
                w.get(1).and_then(|v| usize::try_from(*v).ok()),
            ) else {
                log::error!(";extract_projected_leaf_entries: negative basket offset");
                break;
            };
            let Some(entry) = raw.get(start..stop) else {
                log::error!(
                    ";extract_projected_leaf_entries: offset window [{start}..{stop}] out of range (raw len {})",
                    raw.len()
                );
                break;
            };
            match project_one_entry(entry, proj, false) {
                Some((val, _)) => out.push(val),
                None => break,
            }
        }
    } else {
        let mut cursor = 0usize;
        while out.len() < count {
            let Some(raw_rest) = raw.get(cursor..) else {
                log::error!(
                    ";extract_projected_leaf_entries: cursor {cursor} out of range (raw len {})",
                    raw.len()
                );
                break;
            };
            match project_one_entry(raw_rest, proj, true) {
                Some((val, consumed)) => {
                    cursor += consumed;
                    out.push(val);
                }
                None => break,
            }
        }
    }
    out
}

struct EmbeddedBasketRaw<'a> {
    n: i32,
    raw: &'a [u8],
    offsets: Option<Vec<i32>>,
}

fn embedded_basket_raw_and_offsets(b: &Basket) -> Option<EmbeddedBasketRaw<'_>> {
    if b.nev_buf() <= 0 {
        return None;
    }
    let key_len = b.key().key_len();
    let buf = b.key().buffer();
    if buf.len() < key_len as usize {
        return None;
    }
    let raw = &buf[key_len as usize..];
    let n = b.nev_buf() as usize;
    let offsets = if !b.offsets().is_empty() {
        let mut v: Vec<i32> = b.offsets().iter().map(|&o| o - key_len).collect();
        if v.len() == n {
            v.push(raw.len() as i32);
        } else if v.len() > n {
            v.truncate(n + 1);
            v[n] = raw.len() as i32;
        }
        Some(v)
    } else {
        None
    };
    Some(EmbeddedBasketRaw {
        n: b.nev_buf(),
        raw,
        offsets,
    })
}

#[derive(Default, Debug, Clone)]
pub struct TBranch {
    pub(crate) named: rbase::Named,
    pub(crate) attfill: rbase::AttFill,

    /// compression level and algorithm
    pub(crate) compress: i32,
    /// initial size of BASKET buffer
    pub(crate) basket_size: i32,
    /// initial length of entryOffset table in the basket buffers
    pub(crate) entry_offset_len: i32,
    /// last basket number written
    pub(crate) write_basket: i32,
    /// current entry number (last one filled in this branch)
    pub(crate) entry_number: i64,
    /// IO features for newly-created baskets
    pub(crate) iobits: TioFeatures,
    /// offset of this branch
    offset: i32,
    /// maximum number of baskets so far
    pub(crate) max_baskets: i32,
    /// branch split level
    pub(crate) split_level: i32,
    /// number of entries
    pub(crate) entries: i64,
    /// number of the first entry in this branch
    first_entry: i64,
    /// total number of bytes in all leaves before compression
    pub(crate) tot_bytes: i64,
    /// total number of bytes in all leaves after compression
    pub(crate) zip_bytes: i64,

    pub(crate) branches: Vec<Branch>,
    pub(crate) leaves: Vec<Leaf>,
    pub(crate) baskets: Rc<Vec<Basket>>,

    /// length of baskets on file
    pub(crate) basket_bytes: Vec<i32>,
    /// table of first entry in each basket
    pub(crate) basket_entry: Vec<i64>,
    /// addresses of baskets on file
    pub(crate) basket_seek: Vec<i64>,
    /// named of file where buffers are stored (empty if in same file as TREE header)
    fname: String,

    reader: Option<RootFileReader>,
    pub(crate) sinfos: Option<RootFileStreamerInfoContext>,

    pub(crate) leaf_projection: Option<MultiLeafProjection>,

    pub(crate) props: TBranchProps,
}

impl From<Branch> for TBranch {
    fn from(b: Branch) -> Self {
        match b {
            Branch::Base(bb) => bb,
            Branch::Element(be) => be.branch,
        }
    }
}

impl<'a> From<&'a Branch> for &'a TBranch {
    fn from(b: &'a Branch) -> Self {
        match b {
            Branch::Base(bb) => bb,
            Branch::Element(be) => &be.branch,
        }
    }
}

impl TBranch {
    // pub fn branches(&self) -> impl Iterator<Item = &Branch> {
    //     self.branches.iter() //.map(|b| b.into())
    // }

    pub fn new(name: String) -> Self {
        TBranch {
            named: rbase::Named::default().with_name(name),
            ..Default::default()
        }
    }

    pub fn branches(&self) -> &Vec<Branch> {
        &self.branches //.map(|b| b.into())
    }

    pub fn branch(&self, name: &str) -> Option<&Branch> {
        for b in self.branches.iter() {
            if b.name() == name {
                return Some(b);
            }

            if let Some(bb) = b.branch(name) {
                return Some(bb);
            }
        }

        None
    }

    pub(crate) fn set_reader(&mut self, reader: Option<RootFileReader>) {
        for branch in self.branches.iter_mut() {
            // Lot H5: propagate the reader as-is (including `None`) instead of
            // `.unwrap()`-ing: `set_reader(None)` used to panic on child
            // branches.
            branch.set_reader(reader.clone());
        }

        self.reader = reader;
    }

    pub(crate) fn set_streamer_info(&mut self, sinfos: RootFileStreamerInfoContext) {
        for branch in self.branches.iter_mut() {
            branch.set_streamer_info(sinfos.clone());
        }

        self.sinfos = Some(sinfos);
    }

    pub(crate) fn synthesize_multi_leaf_subbranches(&mut self) {
        // Lot 7a split writing: a split parent branch (`fSplitLevel >= 1` with
        // one placeholder parent leaf and non-empty `fBranches`) carries its
        // data in its sub-branches, not in a multi-leaf basket: the
        // multi-leaf projection synthesis applies only to unsplit branches
        // (ROOT `TBranch::Streamer` does the same split-level bump).
        if self.split_level > 0 || !self.branches.is_empty() || self.leaves.len() <= 1 {
            return;
        }

        let mut schema: Vec<MultiLeafSchemaEntry> = Vec::with_capacity(self.leaves.len());
        for (idx, leaf) in self.leaves.iter().enumerate() {
            let kind = match leaf {
                Leaf::C(_) => MultiLeafFieldKind::LeafC,
                Leaf::B(_)
                | Leaf::S(_)
                | Leaf::I(_)
                | Leaf::L(_)
                | Leaf::F(_)
                | Leaf::D(_)
                | Leaf::O(_) => MultiLeafFieldKind::FixedBytes,
                Leaf::Base(_) | Leaf::Element(_) => return,
            };

            let etype = leaf.etype();
            if matches!(kind, MultiLeafFieldKind::FixedBytes) && etype <= 0 {
                return;
            }

            let count_leaf_idx = if matches!(kind, MultiLeafFieldKind::FixedBytes) {
                let count_name = leaf
                    .count_name()
                    .or_else(|| extract_dynamic_count_name(leaf.title()));
                if let Some(cname) = count_name {
                    let found = (0..idx).find(|&j| {
                        self.leaves[j].name() == cname
                            && matches!(
                                self.leaves[j],
                                Leaf::B(_) | Leaf::S(_) | Leaf::I(_) | Leaf::L(_)
                            )
                    });
                    let Some(cidx) = found else {
                        return;
                    };
                    schema[cidx].is_count_source = true;
                    Some(cidx)
                } else {
                    None
                }
            } else {
                None
            };

            let fixed_len = if matches!(kind, MultiLeafFieldKind::LeafC) {
                0
            } else {
                leaf.len().max(1) as usize
            };

            schema.push(MultiLeafSchemaEntry {
                kind,
                fixed_len,
                etype: etype.max(0) as usize,
                unsigned: leaf.unsigned().unwrap_or(false),
                count_leaf_idx,
                is_count_source: false,
            });
        }

        for (idx, leaf) in self.leaves.iter().enumerate() {
            let child = TBranch {
                named: rbase::Named::default()
                    .with_name(leaf.name().to_string())
                    .with_title(leaf.title().to_string()),
                entries: self.entries,
                leaves: vec![leaf.clone()],
                baskets: Rc::clone(&self.baskets),
                basket_bytes: self.basket_bytes.clone(),
                basket_entry: self.basket_entry.clone(),
                basket_seek: self.basket_seek.clone(),
                leaf_projection: Some(MultiLeafProjection {
                    leaf_index: idx,
                    schema: schema.clone(),
                }),
                ..Default::default()
            };
            self.branches.push(Branch::Base(child));
        }
    }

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

                // Lot H5: the capture group and the dimension parse used to
                // `.unwrap()`; an unparseable dimension now degrades to the
                // "dimension 0" (`Some(0)`) case, matching the previous
                // no-capture behavior.
                let dim = if m.is_some() {
                    Some(
                        RE_ITEM_DIM_PATTERN
                            .captures(leave.title())
                            .and_then(|m| m.get(1))
                            .and_then(|g| g.as_str().parse::<i32>().ok())
                            .unwrap_or(0),
                    )
                } else {
                    None
                };

                if let Some(s) = leave.type_name() {
                    return match dim {
                        None => s.to_string(),
                        Some(dim) => {
                            if dim > 0 {
                                format!("{}[{}]", s, dim)
                            } else {
                                format!("{}[]", s)
                            }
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

impl Named for TBranch {
    fn name(&self) -> &'_ str {
        self.named.name()
    }
}

impl Unmarshaler for TBranch {
    fn unmarshal(&mut self, r: &mut RBuffer) -> crate::rbytes::Result<()> {
        let _beg = r.pos();
        trace!(";TBranch.unmarshal.{_beg}.beg: {}", _beg);
        let hdr = r.read_header(self.class())?;

        ensure_maximum_supported_version(hdr.vers, crate::rvers::BRANCH, self.class())?;

        if hdr.vers >= 10 {
            r.read_object(&mut self.named)?;
            r.read_object(&mut self.attfill)?;
            self.compress = r.read_i32()?;
            self.basket_size = r.read_i32()?;
            trace!(
                ";TBranch.unmarshal.{_beg}.basket_size: {}",
                self.basket_size
            );
            self.entry_offset_len = r.read_i32()?;
            trace!(
                ";TBranch.unmarshal.{_beg}.entry_offset_len: {}",
                self.entry_offset_len
            );
            self.write_basket = r.read_i32()?;
            self.entry_number = r.read_i64()?;
            trace!(
                ";TBranch.unmarshal.{_beg}.write_basket: {}",
                self.write_basket
            );
            trace!(
                ";TBranch.unmarshal.{_beg}.entry_number: {}",
                self.entry_number
            );

            if hdr.vers >= 13 {
                r.read_object(&mut self.iobits)?;
            }

            self.offset = r.read_i32()?;
            trace!(";TBranch.unmarshal.{_beg}.offset: {}", self.offset);
            self.max_baskets = r.read_i32()?;

            if self.write_basket as usize >= self.max_baskets as usize {
                return Err(crate::rbytes::Error::Misc(format!(
                    ";TBranch.unmarshal.{}: write_basket ({}) >= max_baskets ({})",
                    _beg, self.write_basket, self.max_baskets
                )));
            }

            self.split_level = r.read_i32()?;
            trace!(
                ";TBranch.unmarshal.{_beg}.split_level: {}",
                self.split_level
            );
            self.entries = r.read_i64()?;

            if hdr.vers >= 11 {
                self.first_entry = r.read_i64()?;
            }

            self.tot_bytes = r.read_i64()?;
            self.zip_bytes = r.read_i64()?;
            trace!(";TBranch.unmarshal.{_beg}.tot_bytes: {}", self.tot_bytes);
            trace!(";TBranch.unmarshal.{_beg}.zip_bytes: {}", self.zip_bytes);

            {
                let mut branches = r.read_object_into::<ReaderObjArray>()?;
                self.branches = branches
                    .take_objs()
                    .into_iter()
                    .map(Branch::try_from)
                    .collect::<Result<Vec<_>, _>>()?;
            }

            {
                let mut leaves = r.read_object_into::<ReaderObjArray>()?;
                if !leaves.objs.is_empty() {
                    self.leaves = leaves
                        .take_objs()
                        .into_iter()
                        .map(Leaf::try_from)
                        .collect::<Result<Vec<_>, _>>()?;
                }

                for leaf in self.leaves.iter() {
                    trace!(";TBranch.unmarshal.do_leaf:{:?}", leaf);
                }
            }

            {
                let mut baskets = r.read_object_into::<ReaderObjArray>()?;
                if !baskets.objs.is_empty() {
                    self.baskets = Rc::new(
                        baskets
                            .take_objs()
                            .into_iter()
                            .map(Basket::try_from)
                            .collect::<Result<Vec<_>, _>>()?,
                    );
                }
            }

            {
                let _ = r.read_i8()?;
                let mut b = vec![0; self.max_baskets as usize];
                r.read_array_i32(b.as_mut_slice())?;

                self.basket_bytes
                    .extend_from_slice(&b.as_slice()[..self.write_basket as usize]);
            }

            {
                let _ = r.read_i8()?;
                let mut b = vec![0_i64; self.max_baskets as usize];
                r.read_array_i64(b.as_mut_slice())?;

                self.basket_entry
                    .extend_from_slice(&b.as_slice()[..(self.write_basket + 1) as usize]);
            }

            {
                let _ = r.read_i8()?;
                let mut b = vec![0_i64; self.max_baskets as usize];
                r.read_array_i64(b.as_mut_slice())?;

                self.basket_seek
                    .extend_from_slice(&b.as_slice()[..self.write_basket as usize]);
            }

            trace!(
                ";TBranch.unmarshal.baskets.basket_bytes:{:?}",
                self.basket_bytes
            );
            trace!(
                ";TBranch.unmarshal.baskets.basket_entry:{:?}",
                self.basket_entry
            );
            trace!(
                ";TBranch.unmarshal.baskets.basket_seek:{:?}",
                self.basket_seek
            );

            self.fname = r.read_string()?.to_string();
        } else if hdr.vers >= 6 {
            r.read_object(&mut self.named)?;
            if hdr.vers > 7 {
                r.read_object(&mut self.attfill)?;
            }

            self.compress = r.read_i32()?;
            self.basket_size = r.read_i32()?;
            self.entry_offset_len = r.read_i32()?;
            self.write_basket = r.read_i32()?;
            self.entry_number = r.read_i32()? as i64;
            self.offset = r.read_i32()?;
            self.max_baskets = r.read_i32()?;

            if self.write_basket as usize >= self.max_baskets as usize {
                return Err(crate::rbytes::Error::Misc(format!(
                    ";TBranch.unmarshal.{}: write_basket ({}) >= max_baskets ({})",
                    _beg, self.write_basket, self.max_baskets
                )));
            }

            if hdr.vers > 6 {
                self.split_level = r.read_i32()?;
            }

            self.entries = r.read_f64()? as i64;
            self.tot_bytes = r.read_f64()? as i64;
            self.zip_bytes = r.read_f64()? as i64;

            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos_read_branches: {}",
                _beg,
                r.pos()
            );

            {
                let mut branches = r.read_object_into::<ReaderObjArray>()?;
                self.branches = branches
                    .take_objs()
                    .into_iter()
                    .map(Branch::try_from)
                    .collect::<Result<Vec<_>, _>>()?;
            }

            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos_read_leaves: {}",
                _beg,
                r.pos()
            );

            {
                let mut leaves = r.read_object_into::<ReaderObjArray>()?;
                if !leaves.objs.is_empty() {
                    self.leaves = leaves
                        .take_objs()
                        .into_iter()
                        .map(Leaf::try_from)
                        .collect::<Result<Vec<_>, _>>()?;
                }
            }

            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos.before_read_baskets: {}",
                _beg,
                r.pos()
            );

            {
                let mut baskets = r.read_object_into::<ReaderObjArray>()?;
                if !baskets.objs.is_empty() {
                    self.baskets = Rc::new(
                        baskets
                            .take_objs()
                            .into_iter()
                            .map(Basket::try_from)
                            .collect::<Result<Vec<_>, _>>()?,
                    );
                }
            }

            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos.after_read_baskets: {}",
                _beg,
                r.pos()
            );

            trace!(
                ";tBranch.unmarshal.{}..vers>6.baskets.len: {}",
                _beg,
                self.baskets.len()
            );

            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos.basket_bytes: {}",
                _beg,
                r.pos()
            );
            {
                let _ = r.read_i8()?;
                let mut b = vec![0; self.max_baskets as usize];
                r.read_array_i32(b.as_mut_slice())?;

                self.basket_bytes.extend_from_slice(b.as_slice());

                trace!(
                    ";tBranch.unmarshal.{}..vers>6.basket_bytes.max_baskets: {}",
                    _beg, self.max_baskets
                );
                trace!(
                    ";tBranch.unmarshal.{}..vers>6.basket_bytes.write_basket: {}",
                    _beg, self.write_basket
                );
                trace!(
                    ";tBranch.unmarshal.{}..vers>6.basket_bytes.size: {}",
                    _beg,
                    self.basket_bytes.len()
                );
            }
            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos.basket_entry: {}",
                _beg,
                r.pos()
            );
            {
                let _ = r.read_i8()?;
                let mut b = vec![0_i32; self.max_baskets as usize];
                r.read_array_i32(b.as_mut_slice())?;
                self.basket_entry.reserve(b.len());

                for v in b {
                    self.basket_entry.push(v as i64);
                }

                // self.basket_entry
                //     .extend_from_slice(&b.as_slice()[..(self.write_basket + 1) as usize]);
            }
            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos.basket_seek: {}",
                _beg,
                r.pos()
            );
            {
                match r.read_i8()? {
                    2 => {
                        let mut b = vec![0_i64; self.max_baskets as usize];
                        r.read_array_i64(b.as_mut_slice())?;

                        self.basket_seek
                            .extend_from_slice(&b.as_slice()[..self.write_basket as usize]);
                    }
                    _ => {
                        let mut b = vec![0_i32; self.max_baskets as usize];
                        r.read_array_i32(b.as_mut_slice())?;
                        self.basket_seek.reserve(b.len());

                        for v in b {
                            self.basket_seek.push(v as i64);
                        }
                    }
                }
            }

            trace!(
                ";tBranch.unmarshal.{}..vers>6.pos.after_basket_seek: {}",
                _beg,
                r.pos()
            );

            self.fname = r.read_string()?.to_string();

            trace!(";tBranch.unmarshal.{}..vers>6.fname: {}", _beg, self.fname);

            trace!("self = {:?}", self);
        } else {
            return Err(crate::rbytes::Error::Misc(format!(
                "not yet implemented: TBranch.unmarshal unsupported version {}",
                hdr.vers
            )));
        }

        if self.split_level == 0 && !self.branches.is_empty() {
            self.split_level = 1;
        }

        r.check_header(&hdr)?;

        self.synthesize_multi_leaf_subbranches();

        Ok(())
    }
}

impl Marshaler for TBranch {
    fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
        let len = w.len().saturating_sub(1);
        let beg = w.pos();
        trace!(";TBranch.marshal.buf.pos:{:?}", w.pos());
        let mut b_max_baskets = self.write_basket + 1;
        if b_max_baskets < DEFAULT_MAX_BASKETS {
            b_max_baskets = DEFAULT_MAX_BASKETS;
        }
        trace!(";TBranch.marshal.b_max_baskets:{:?}", b_max_baskets);
        trace!(";TBranch.marshal.write_basket:{:?}", self.write_basket);
        trace!(";TBranch.marshal.zip_bytes:{:?}", self.zip_bytes);
        trace!(";TBranch.marshal.basket_size:{:?}", self.basket_size);
        trace!(";TBranch.marshal.compress:{:?}", self.compress);
        trace!(";TBranch.marshal.compress:{:?}", self.compress);
        trace!(";TBranch.marshal.leaves.len:{:?}", self.leaves.len());
        let hdr = w.write_header(self.class(), Self::rversion(self))?;
        trace!(";TBranch.marshal.hdr.vers:{:?}", hdr.vers);
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);
        trace!(";TBranch.marshal.buf.len:{:?}", w.p()[len..].len());

        w.write_object(&self.named)?;

        trace!(";TBranch.marshal.buf..value:{:?}", &w.p()[len..]);
        w.write_object(&self.attfill)?;
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);

        w.write_i32(self.compress)?;
        w.write_i32(self.basket_size)?;
        trace!(";TBranch.marshal.buf.len:{:?}", w.p()[len..].len());
        w.write_i32(self.entry_offset_len)?;
        trace!(
            ";TBranch.marshal.entry_offset_len:{:?}",
            self.entry_offset_len
        );
        w.write_i32(self.write_basket)?;
        trace!(";TBranch.marshal.entry_number:{:?}", self.entry_number);
        w.write_i64(self.entry_number)?;
        w.write_object(&self.iobits)?;

        w.write_i32(self.offset)?;
        w.write_i32(b_max_baskets)?;
        w.write_i32(self.split_level)?;
        trace!(";TBranch.marshal.split_level:{:?}", self.split_level);
        trace!(";TBranch.marshal.split_level:{:?}", self.split_level);
        w.write_i64(self.entries)?;
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);
        w.write_i64(self.first_entry)?;
        w.write_i64(self.tot_bytes)?;
        w.write_i64(self.zip_bytes)?;

        trace!(";TBranch.marshal.tot_bytes:{:?}", self.tot_bytes);
        trace!(";TBranch.marshal.buf.len:{:?}", w.p()[len..].len());
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);
        trace!(";TBranch.marshal.buf.pos.before_branches:{:?}", w.pos());
        {
            // Lot 7a split writing: the sub-branches of a split parent branch
            // are serialized as a `TObjArray` of `TBranchElement` objects
            // (ROOT `TBranch::Streamer` writes `fBranches` the same way), each
            // keyed by its address so the `refs_p`/`refs_s` reference tables
            // of the enclosing `WBuffer` deduplicate them (see
            // `WriterTree::new_branch_with_split`, which attaches the finalized
            // child branches to the parent before marshalling).
            let mut branches = WriterObjArray::new();
            for b in self.branches.iter() {
                // Lot 7c-2 split `Vec<Inner>` writing: a branch carrying a
                // synthetic reference key (the `kSTLNode` of a split
                // `Vec<Inner>` hierarchy) is pushed under that key — a
                // `RefKey::Id`, surviving the `attach_children` clones — so
                // the `fBranchCount` back-reference words of the
                // `kSTLMemberNode` columns (written BEFORE this array, inside
                // the member branches' own `TBranchElement::marshal`) resolve
                // through the `WBuffer` reference table. Every other branch
                // keeps the `RefKey::Ptr` address key.
                match b {
                    Branch::Base(tb) => match b.self_ref_key() {
                        Some(key) => branches.push(tb, key),
                        None => branches.push(tb, RefKey::Ptr(std::ptr::addr_of!(*tb) as usize)),
                    },
                    Branch::Element(te) => match b.self_ref_key() {
                        Some(key) => branches.push(te, key),
                        None => branches.push(te, RefKey::Ptr(std::ptr::addr_of!(*te) as usize)),
                    },
                }
            }
            w.write_object(&branches)?;
        }
        trace!(";TBranch.marshal.buf.len:{:?}", w.p()[len..].len());
        trace!(";TBranch.marshal.buf.pos.before_leaves:{:?}", w.pos());
        {
            let mut leaves = WriterObjArray::new();
            // let tbranches = std::mem::take()
            for b in self.leaves.iter() {
                trace!(";TBranch.marshal.do_leaf:{:?}", b);
                // Lot 7c-2: every leaf — including the `kSTLNode` count leaf of
                // a split `Vec<Inner>` — is serialized INLINE under its address
                // key, so the branch carries its own leaves on disk and
                // oxyroot's reader can project its baskets onto them.
                leaves.push(b, RefKey::Ptr(std::ptr::addr_of!(*b) as usize));
            }
            w.write_object(&leaves)?;
        }
        trace!(";TBranch.marshal.buf.pos.after_leaves:{:?}", w.pos());
        {
            let baskets = WriterObjArray::new();
            if !self.baskets.is_empty() {
                return Err(crate::rbytes::Error::Misc(
                    "not yet implemented: TBranch::marshal with baskets".to_string(),
                ));
            }
            w.write_object(&baskets)?;
        }
        trace!(";TBranch.marshal.buf.pos.after_baskets:{:?}", w.pos());

        {
            let sli = &self.basket_bytes[0..self.write_basket as usize];
            trace!(";TBranch.marshal.sli.basket_bytes.value:{:?}", sli);
            trace!(";TBranch.marshal.sli.basket_bytes.len:{:?}", sli.len());
            trace!(
                ";TBranch.marshal.sli.basket_bytes.max_baskets:{:?}",
                b_max_baskets
            );
            w.write_i8(1)?;
            w.write_array_i32(sli)?;
            let n = b_max_baskets as usize - sli.len();
            if n > 0 {
                let v = vec![0; n];
                w.write_array_i32(&v)?;
            }
        }
        trace!(
            ";TBranch.marshal.buf.pos.after_sli_basket_bytes:{:?}",
            w.pos()
        );
        trace!(";TBranch.marshal.buf.len:{:?}", w.p()[len..].len());
        {
            let sli = &self.basket_entry[0..(self.write_basket + 1) as usize];
            trace!(";TBranch.marshal.sli.basket_entry.value:{:?}", sli);
            w.write_i8(1)?;
            w.write_array_i64(sli)?;
            let n = b_max_baskets as usize - sli.len();
            if n > 0 {
                let v = vec![0; n];
                w.write_array_i64(&v)?;
            }
        }
        trace!(";TBranch.marshal.buf.len:{:?}", w.p()[len..].len());
        trace!(
            ";TBranch.marshal.buf.pos.after_sli_basket_entry:{:?}",
            w.pos()
        );

        {
            let sli = &self.basket_seek[0..self.write_basket as usize];
            trace!(";TBranch.marshal.sli.basket_seek.value:{:?}", sli);
            w.write_i8(1)?;
            w.write_array_i64(sli)?;
            let n = b_max_baskets as usize - sli.len();
            if n > 0 {
                let v = vec![0; n];
                w.write_array_i64(&v)?;
            }
        }
        trace!(
            ";TBranch.marshal.buf.pos.after_sli_basket_seek:{:?}",
            w.pos()
        );
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);
        w.write_string(&self.fname)?;
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);
        w.set_header(hdr)?;
        trace!(";TBranch.marshal.buf.value:{:?}", &w.p()[len..]);
        Ok(w.pos() - beg)
    }
}

factory_fn_register_impl!(TBranch, "TBranch");

impl RVersioner for TBranch {
    fn rversion(&self) -> i16 {
        rvers::BRANCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtree::leaf::{LeafElement, TLeaf};

    /// Truncated or malformed input to `TBranch::unmarshal` must return
    /// `Err`, never panic.
    #[test]
    fn tbranch_unmarshal_truncated_returns_error() {
        // empty buffer: read_header fails with Err
        let mut r = RBuffer::new(&[], 0);
        let err = TBranch::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );

        // a few bytes only: the TNamed sub-object read must fail with Err
        let buf = [0_u8; 8];
        let mut r = RBuffer::new(&buf, 0);
        let err = TBranch::default().unmarshal(&mut r).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// `TBranch::marshal` with sub-branches used to hit `unimplemented!()`;
    /// Lot 7a made it serialize `fBranches` as a `TObjArray` of the
    /// sub-branches (ROOT `TBranch::Streamer` does the same), so the
    /// serialization must now round-trip: the sub-branch names survive a
    /// marshal / unmarshal cycle. The branch is seeded like a freshly
    /// created split parent (`basket_entry = [0]`, `write_basket = 0`,
    /// `max_baskets` default) so the basket tables marshal cleanly.
    #[test]
    fn tbranch_marshal_with_branches_round_trips() {
        let mut branch = TBranch::default();
        // any Branch variant is enough to make `branches` non-empty
        let mut sub = TBranch::new("sub".to_string());
        // the sub-branch is marshalled as a `TObjArray` member, so it needs
        // the same seeded basket tables as the parent (see below)
        sub.basket_bytes.push(0);
        sub.basket_entry.push(0);
        sub.basket_seek.push(0);
        sub.max_baskets = 1;
        branch.branches.push(Branch::Base(sub));
        // `TBranch::marshal` slices `basket_bytes[0..write_basket]`,
        // `basket_entry[0..write_basket + 1]` and
        // `basket_seek[0..write_basket]`; seed the tables exactly like a
        // freshly created, not-yet-flushed branch (as `WBranch::new` does).
        branch.basket_bytes.push(0);
        branch.basket_entry.push(0);
        branch.basket_seek.push(0);
        branch.max_baskets = 1;

        let mut w = WBuffer::new(0);
        branch.marshal(&mut w).expect("marshal with branches");
        let bytes = w.buffer();
        assert!(!bytes.is_empty(), "marshal must write bytes");

        let mut r = RBuffer::new(&bytes, 0);
        let mut back = TBranch::default();
        back.unmarshal(&mut r).expect("unmarshal");
        assert_eq!(
            back.branches.len(),
            1,
            "the sub-branch must survive the round-trip"
        );
        assert_eq!(
            back.branches[0].name(),
            "sub",
            "the sub-branch name must survive the round-trip"
        );
    }

    /// `TBranch::marshal` with baskets used to hit `unimplemented!()`: it must
    /// now return `Err`.
    #[test]
    fn tbranch_marshal_with_baskets_returns_error() {
        let branch = TBranch {
            baskets: Rc::new(vec![Basket::default()]),
            ..Default::default()
        };

        let mut w = WBuffer::new(0);
        let err = branch.marshal(&mut w).unwrap_err();
        assert!(
            matches!(err, crate::rbytes::Error::Misc(_)),
            "expected Error::Misc, got {err:?}"
        );
    }

    /// `clamp_basket_size` must clamp negative values, `0`, and
    /// `MIN_BASKET_SIZE - 1` up to `MIN_BASKET_SIZE`, and preserve
    /// `MIN_BASKET_SIZE`, `DEFAULT_BASKET_SIZE`, and larger values unchanged.
    #[test]
    fn clamp_basket_size_clamps_below_min_preserves_above() {
        assert_eq!(clamp_basket_size(i32::MIN), MIN_BASKET_SIZE);
        assert_eq!(clamp_basket_size(-1), MIN_BASKET_SIZE);
        assert_eq!(clamp_basket_size(0), MIN_BASKET_SIZE);
        assert_eq!(clamp_basket_size(1), MIN_BASKET_SIZE);
        assert_eq!(clamp_basket_size(MIN_BASKET_SIZE - 1), MIN_BASKET_SIZE);
        assert_eq!(clamp_basket_size(MIN_BASKET_SIZE), MIN_BASKET_SIZE);
        assert_eq!(clamp_basket_size(256), 256);
        assert_eq!(clamp_basket_size(DEFAULT_BASKET_SIZE), DEFAULT_BASKET_SIZE);
        assert_eq!(clamp_basket_size(i32::MAX), i32::MAX);
    }

    #[test]
    fn extract_projected_leaf_entries_scalars_strings_fixed_and_slices() {
        use crate::Slice;

        let schema = vec![
            MultiLeafSchemaEntry {
                kind: MultiLeafFieldKind::FixedBytes,
                fixed_len: 1,
                etype: 4,
                unsigned: false,
                count_leaf_idx: None,
                is_count_source: false,
            },
            MultiLeafSchemaEntry {
                kind: MultiLeafFieldKind::LeafC,
                fixed_len: 0,
                etype: 0,
                unsigned: false,
                count_leaf_idx: None,
                is_count_source: false,
            },
            MultiLeafSchemaEntry {
                kind: MultiLeafFieldKind::FixedBytes,
                fixed_len: 3,
                etype: 4,
                unsigned: false,
                count_leaf_idx: None,
                is_count_source: false,
            },
            MultiLeafSchemaEntry {
                kind: MultiLeafFieldKind::FixedBytes,
                fixed_len: 1,
                etype: 4,
                unsigned: false,
                count_leaf_idx: None,
                is_count_source: true,
            },
            MultiLeafSchemaEntry {
                kind: MultiLeafFieldKind::FixedBytes,
                fixed_len: 1,
                etype: 4,
                unsigned: false,
                count_leaf_idx: Some(3),
                is_count_source: false,
            },
        ];

        let long_str = "x".repeat(260);
        let rows: Vec<(i32, &str, [i32; 3], Vec<i32>)> = vec![
            (10, "", [1, 2, 3], vec![]),
            (20, "abc", [4, 5, 6], vec![100]),
            (30, &long_str, [7, 8, 9], vec![200, 300, 400]),
        ];

        let mut raw = Vec::new();
        let mut offsets = vec![0i32];
        for (id, s, arr, vec_i) in &rows {
            raw.extend_from_slice(&id.to_be_bytes());
            if s.len() < 255 {
                raw.push(s.len() as u8);
            } else {
                raw.push(255);
                raw.extend_from_slice(&(s.len() as u32).to_be_bytes());
            }
            raw.extend_from_slice(s.as_bytes());
            for v in arr {
                raw.extend_from_slice(&v.to_be_bytes());
            }
            raw.extend_from_slice(&(vec_i.len() as i32).to_be_bytes());
            for v in vec_i {
                raw.extend_from_slice(&v.to_be_bytes());
            }
            offsets.push(raw.len() as i32);
        }

        for offs in [Some(offsets.as_slice()), None] {
            let empty = extract_projected_leaf_entries(
                &raw,
                0,
                offs,
                &MultiLeafProjection {
                    leaf_index: 0,
                    schema: schema.clone(),
                },
            );
            assert!(empty.is_empty());

            let i_chunks = extract_projected_leaf_entries(
                &raw,
                3,
                offs,
                &MultiLeafProjection {
                    leaf_index: 0,
                    schema: schema.clone(),
                },
            );
            let i_vals: Vec<i32> = i_chunks
                .iter()
                .map(|c| RBuffer::new(c, 0).read_object_into::<i32>().unwrap())
                .collect();
            assert_eq!(i_vals, vec![10, 20, 30]);

            let s_chunks = extract_projected_leaf_entries(
                &raw,
                3,
                offs,
                &MultiLeafProjection {
                    leaf_index: 1,
                    schema: schema.clone(),
                },
            );
            let s_vals: Vec<String> = s_chunks
                .iter()
                .map(|c| RBuffer::new(c, 0).read_object_into::<String>().unwrap())
                .collect();
            assert_eq!(
                s_vals,
                vec!["".to_string(), "abc".to_string(), long_str.clone()]
            );

            let arr_chunks = extract_projected_leaf_entries(
                &raw,
                3,
                offs,
                &MultiLeafProjection {
                    leaf_index: 2,
                    schema: schema.clone(),
                },
            );
            let arr_vals: Vec<[i32; 3]> = arr_chunks
                .iter()
                .map(|c| RBuffer::new(c, 0).read_object_into::<[i32; 3]>().unwrap())
                .collect();
            assert_eq!(arr_vals, vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]]);

            let v_chunks = extract_projected_leaf_entries(
                &raw,
                3,
                offs,
                &MultiLeafProjection {
                    leaf_index: 4,
                    schema: schema.clone(),
                },
            );
            let v_vals: Vec<Vec<i32>> = v_chunks
                .iter()
                .map(|c| {
                    RBuffer::new(c, 0)
                        .read_object_into::<Slice<i32>>()
                        .unwrap()
                        .into_vec()
                })
                .collect();
            assert_eq!(v_vals, vec![vec![], vec![100], vec![200, 300, 400]]);
        }
    }

    #[test]
    fn extract_dynamic_count_name_distinguishes_identifiers_from_digits() {
        assert_eq!(extract_dynamic_count_name("vi[vi_count]"), Some("vi_count"));
        assert_eq!(extract_dynamic_count_name("mat[n][3]"), Some("n"));
        assert_eq!(extract_dynamic_count_name("arr[4]"), None);
        assert_eq!(extract_dynamic_count_name("plain"), None);
    }

    /// Lot H5: `TBranch::set_reader(None)` used to `.unwrap()` on child
    /// branches: it must propagate `None` to the children without panicking.
    #[test]
    fn set_reader_none_propagates_to_children_without_panicking() {
        let mut child = TBranch::new("child".to_string());
        child.basket_bytes.push(0);
        child.basket_entry.push(0);
        child.basket_seek.push(0);
        child.max_baskets = 1;

        let mut branch = TBranch::new("parent".to_string());
        branch.basket_bytes.push(0);
        branch.basket_entry.push(0);
        branch.basket_seek.push(0);
        branch.max_baskets = 1;
        branch.branches.push(Branch::Base(child));

        // Clearing the reader must not panic.
        branch.set_reader(None);
        assert!(branch.reader().is_none());
        assert!(branch.branches[0].tbranch().reader().is_none());
    }

    /// Lot H5: `TBranch::item_type_name` on a single `Leaf::Element` (whose
    /// `type_name()` is `None`) used to `panic!("can not be here")`: it must
    /// now return `"unknown"` without panicking.
    #[test]
    fn item_type_name_element_leaf_returns_unknown_without_panicking() {
        let mut branch = TBranch::new("b".to_string());
        branch.leaves.push(Leaf::Element(LeafElement::new(
            TLeaf::default().with_title("e".to_string()),
        )));
        assert_eq!(branch.item_type_name(), "unknown");
    }

    /// Lot H5: `decode_count_value` used to `panic!` on unsupported byte
    /// sizes and `.unwrap()` the `try_into()` conversions: it must now return
    /// `None` for unsupported lengths and decode valid ones.
    #[test]
    fn decode_count_value_invalid_length_returns_none() {
        // Unsupported length (3): None, never a panic.
        assert_eq!(decode_count_value(&[1, 2, 3], false), None);
        assert_eq!(decode_count_value(&[1, 2, 3], true), None);
        assert_eq!(decode_count_value(&[], true), None);

        // Supported lengths still decode.
        assert_eq!(decode_count_value(&[7], false), Some(7));
        assert_eq!(decode_count_value(&[0xFF], false), Some(0)); // i8 saturates at 0
        assert_eq!(decode_count_value(&[0x01, 0x00], false), Some(256));
        assert_eq!(decode_count_value(&[0, 0, 0, 5], false), Some(5));
        assert_eq!(decode_count_value(&[0, 0, 0, 0, 0, 0, 0, 9], true), Some(9));
    }

    /// Lot H5: `extract_projected_leaf_entries` on a truncated payload used
    /// to panic on unchecked slicing: it must stop cleanly and return the
    /// entries decoded so far (without shifting or fabricating entries).
    #[test]
    fn extract_projected_leaf_entries_truncated_payload_stops_cleanly() {
        let schema = vec![MultiLeafSchemaEntry {
            kind: MultiLeafFieldKind::FixedBytes,
            fixed_len: 1,
            etype: 4,
            unsigned: false,
            count_leaf_idx: None,
            is_count_source: false,
        }];
        let proj = MultiLeafProjection {
            leaf_index: 0,
            schema,
        };

        // One well-formed 4-byte entry followed by a truncated one: only the
        // first entry is extracted, no panic.
        let raw = [0, 0, 0, 1, 0, 0];
        let chunks = extract_projected_leaf_entries(&raw, 2, None, &proj);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], vec![0, 0, 0, 1]);

        // A corrupted (negative) offset window also stops the extraction.
        let offs = [0i32, -5];
        let chunks = extract_projected_leaf_entries(&raw, 1, Some(&offs), &proj);
        assert!(chunks.is_empty());
    }
}
