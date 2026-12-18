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

fn decode_count_value(slice: &[u8], unsigned: bool) -> usize {
    match slice.len() {
        1 => {
            if unsigned {
                slice[0] as usize
            } else {
                (slice[0] as i8).max(0) as usize
            }
        }
        2 => {
            let arr: [u8; 2] = slice.try_into().unwrap();
            if unsigned {
                u16::from_be_bytes(arr) as usize
            } else {
                i16::from_be_bytes(arr).max(0) as usize
            }
        }
        4 => {
            let arr: [u8; 4] = slice.try_into().unwrap();
            if unsigned {
                u32::from_be_bytes(arr) as usize
            } else {
                i32::from_be_bytes(arr).max(0) as usize
            }
        }
        8 => {
            let arr: [u8; 8] = slice.try_into().unwrap();
            if unsigned {
                u64::from_be_bytes(arr) as usize
            } else {
                i64::from_be_bytes(arr).max(0) as usize
            }
        }
        other => panic!("unsupported count leaf byte size: {other}"),
    }
}

fn project_one_entry(entry: &[u8], proj: &MultiLeafProjection, full_row: bool) -> (Vec<u8>, usize) {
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
                let b0 = entry[pos];
                let (hdr_len, str_len) = if b0 == 255 {
                    (
                        5usize,
                        u32::from_be_bytes(entry[pos + 1..pos + 5].try_into().unwrap()) as usize,
                    )
                } else {
                    (1usize, b0 as usize)
                };
                let slice = &entry[pos..pos + hdr_len + str_len];
                pos += hdr_len + str_len;
                if i == proj.leaf_index {
                    target = slice.to_vec();
                }
            }
            MultiLeafFieldKind::FixedBytes => {
                let elem_count = match field.count_leaf_idx {
                    Some(cidx) => counts[cidx].unwrap_or(0) * field.fixed_len,
                    None => field.fixed_len,
                };
                let byte_len = elem_count * field.etype;
                let slice = &entry[pos..pos + byte_len];
                if field.is_count_source {
                    counts[i] = Some(decode_count_value(slice, field.unsigned));
                }
                pos += byte_len;
                if i == proj.leaf_index {
                    target = slice.to_vec();
                }
            }
        }
    }

    (target, pos)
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
            let entry = &raw[w[0] as usize..w[1] as usize];
            out.push(project_one_entry(entry, proj, false).0);
        }
    } else {
        let mut cursor = 0usize;
        for _ in 0..count {
            let (val, consumed) = project_one_entry(&raw[cursor..], proj, true);
            cursor += consumed;
            out.push(val);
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
            branch.set_reader(Some(reader.as_ref().unwrap().clone()));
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
            let on_disk = izip!(&self.basket_seek, &self.basket_bytes)
                .filter(|(_start, len)| **len > 0)
                .map(move |(start, len)| {
                    let mut reader = self.reader.as_ref().unwrap().clone();
                    let buf = reader.read_at(*start as u64, *len as u64).unwrap();
                    let mut r = RBuffer::new(&buf, 0);
                    let b = r.read_object_into::<Basket>().unwrap();
                    match b.raw_data(&mut reader) {
                        BasketData::TrustNEntries((n, buf)) => BranchChunks::IrregularSized((
                            n,
                            extract_projected_leaf_entries(&buf, n, None, proj),
                            0,
                        )),
                        BasketData::UnTrustNEntries((n, buf, byte_offsets)) => {
                            BranchChunks::IrregularSized((
                                n,
                                extract_projected_leaf_entries(&buf, n, Some(&byte_offsets), proj),
                                0,
                            ))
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
            let on_disk = izip!(&self.basket_seek, &self.basket_bytes)
                .filter(|(_start, len)| **len > 0)
                .map(|(start, len)| {
                    let mut reader = self.reader.as_ref().unwrap().clone();
                    let buf = reader.read_at(*start as u64, *len as u64).unwrap();
                    let mut r = RBuffer::new(&buf, 0);
                    let b = r.read_object_into::<Basket>().unwrap();
                    match b.raw_data(&mut reader) {
                        BasketData::TrustNEntries((n, buf)) => {
                            BranchChunks::RegularSized((n, 1, buf))
                        }
                        BasketData::UnTrustNEntries((n, buf, byte_offsets)) => {
                            let data: Vec<_> = byte_offsets
                                .windows(2)
                                .take(n.max(0) as usize)
                                .map(|w| buf[w[0] as usize..w[1] as usize].to_vec())
                                .collect();
                            BranchChunks::IrregularSized((n, data, 0))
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
            for _i in 1..self.basket_seek.len() {
                size_leaves.push(size_leaves[0]);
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
            unimplemented!();
        };

        trace!(
            "{} {} {} {}",
            self.basket_seek.len(),
            self.basket_bytes.len(),
            size_leaves.len(),
            self.leaves.len()
        );

        let embedded_basket = if !self.baskets.is_empty() {
            assert_eq!(self.baskets.len(), 1);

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

        let ret = izip!(&self.basket_seek, &self.basket_bytes, size_leaves, leaves)
            .filter(|(_start, len, _chunk_size, _leave)| **len > 0)
            .map(|(start, len, mut chunk_size, leave)| {
                assert_ne!(*len, 0);
                let mut reader = self.reader.as_ref().unwrap().clone();
                let buf = reader.read_at(*start as u64, *len as u64).unwrap();
                let mut r = RBuffer::new(&buf, 0);
                let b = r.read_object_into::<Basket>().unwrap();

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
                    BasketData::TrustNEntries((n, buf)) => {
                        trace!("send ({n},{chunk_size},{:?})", buf);
                        BranchChunks::RegularSized((n, chunk_size, buf))
                    }
                    BasketData::UnTrustNEntries((n, buf, byte_offsets)) => match leave {
                        Leaf::C(_) => {
                            // In case of string, we have to use n
                            trace!("send ({n},{chunk_size},{:?})", buf);
                            BranchChunks::RegularSized((n, chunk_size, buf))
                        }
                        Leaf::Element(_) => {
                            panic!("I dont want to be here (Element should be in TBranchElement)");
                        }
                        _ => {
                            let n_elements_in_buffer = buf.len() / chunk_size as usize;
                            // trial and error...
                            if n_elements_in_buffer == self.entries as usize {
                                // assert_eq!(n, self.entries as usize);
                                trace!("send ({n},{chunk_size},{:?})", buf);
                                BranchChunks::RegularSized((
                                    n_elements_in_buffer as i32,
                                    chunk_size,
                                    buf,
                                ))
                            } else {
                                let byte_offsets =
                                    byte_offsets.iter().zip(byte_offsets.iter().skip(1));
                                let data: Vec<_> = byte_offsets
                                    .map(|(start, stop)| {
                                        let b = &buf[*start as usize..*stop as usize];
                                        b.to_vec()
                                    })
                                    .collect();
                                BranchChunks::IrregularSized((n, data, 0))
                            }
                        } // _ => {
                          //     trace!("leave = {:?}", leave);
                          //     let n = buf.len() / chunk_size as usize;
                          //     trace!("send ({n},{chunk_size},{:?})", buf);
                          //     BranchChunks::RegularSized((n as i32, chunk_size, buf))
                          // }
                    },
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
            let leave = self.leaves.first().unwrap();
            trace!("leave = {:?}", leave);

            static RE_TITLE_HAS_DIMS: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"^([^\[\]]*)(\[[^\[\]]+\])+").unwrap());
            static RE_ITEM_DIM_PATTERN: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"\[([1-9][0-9]*)\]").unwrap());

            let m = RE_TITLE_HAS_DIMS.captures(leave.title());
            trace!("RE_TITLE_HAS_DIMS = {:?}", m);

            let dim = if m.is_some() {
                if let Some(m) = RE_ITEM_DIM_PATTERN.captures(leave.title()) {
                    trace!("m = {:?}", m);
                    let dim: &str = m.get(1).unwrap().as_str();
                    Some(dim.parse::<i32>().unwrap())
                } else {
                    Some(0)
                }
            } else {
                None
            };

            match leave.type_name() {
                Some(s) => match dim {
                    None => {
                        return s.to_string();
                    }
                    Some(dim) => {
                        if dim > 0 {
                            return format!("{}[{}]", s, dim);
                        } else {
                            return format!("{}[]", s);
                        }
                    }
                },
                None => panic!("can not be here"),
            };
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

            // todo!();
            // r.read_object(&mut self.named)?;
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

        // todo!()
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
                match b {
                    Branch::Base(tb) => {
                        branches.push(tb, RefKey::Ptr(std::ptr::addr_of!(*tb) as usize))
                    }
                    Branch::Element(te) => {
                        branches.push(te, RefKey::Ptr(std::ptr::addr_of!(*te) as usize))
                    }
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
            // for b in self.baskets.iter() {
            //     panic!(";TBranch.marshal.do_basket:{:?}", b);
            //     // baskets.objs.push(b);
            // }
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
}
