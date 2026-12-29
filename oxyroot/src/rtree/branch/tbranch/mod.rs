mod marshal;
mod projection;
mod read;
#[cfg(test)]
mod tests;

use crate::riofs::file::{RootFileReader, RootFileStreamerInfoContext};
use crate::rtree::basket::Basket;
use crate::rtree::branch::tbranch_props::TBranchProps;
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::tio_features::TioFeatures;
use crate::{Branch, rbase};
use std::sync::Arc;

pub(crate) use projection::{
    MultiLeafFieldKind, MultiLeafProjection, MultiLeafSchemaEntry, extract_dynamic_count_name,
};

pub(crate) const DEFAULT_BASKET_SIZE: i32 = 256 * 1024;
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
    pub(crate) baskets: Arc<Vec<Basket>>,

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
                baskets: Arc::clone(&self.baskets),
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
}
