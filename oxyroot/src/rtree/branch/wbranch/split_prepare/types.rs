// Split-child hierarchy of the split (columnar) branch writer (Lot 7c-1):
// the `SplitChild` enum, the write-side build contexts and the per-child
// write / clone / flush / leaf-collect logic, plus the leaf reference keys
// shared by the builders and the serializer.
//
// Pure code motion out of the former `split_prepare.rs` (same crate
// paths, same items, same visibility).
//
// `super::build` provides the naming / streamer-type / leaf-key helpers
// used by the leaf collectors below.

use super::super::{WBranch, WSplitBranch, sync_stl_max_len};
use super::build::leaf::leaf_key;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::root::traits::Named;
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::WriterTree;
use crate::{Branch, Marshaler, RootFile};

// ---------------------------------------------------------------------------
// Lot 7c-1: recursive split children (nested custom structs and
// `[Inner; N]` fixed arrays)
// ---------------------------------------------------------------------------

/// A child of a split `TBranchElement` hierarchy (Lot 7c-1): either a plain
/// leaf branch (`TBranchElement` `fType = 0`, one basket) or a nested-struct
/// `kObjectNode` sub-branch (`TBranchElement` `fType = 2`,
/// `fStreamerType = 62` `kAny`, `fEntryOffsetLen = 1000`, no leaves of its
/// own, no basket) grouping its own recursive leaf sub-branches.
pub(crate) enum SplitChild<'a> {
    /// Plain leaf child branch (primitive scalar, `String`, 1D fixed array
    /// of primitives, unsplit nested struct or `[Inner; N]` field): one
    /// basket writer driven through `Marshaler::marshal_field_path` with the
    /// field path of its leaf.
    Leaf {
        /// Path of the addressed field, relative to the struct of the
        /// closest enclosing split parent (`WSplitBranch::path`).
        path: Vec<usize>,
        /// The leaf branch writer (basket machinery; boxed: `WBranch` is
        /// large, boxing keeps the enum size close to the `Group` variant's).
        child: Box<WBranch<'a>>,
    },
    /// Nested-struct `kObjectNode` sub-branch (ROOT `TBranchElement::Init`
    /// with `fSplitLevel > 1`): its own recursive children, all leaves with
    /// `fSplitLevel = 0` (ROOT `Unroll` is called with splitlevel 0 inside
    /// the object node, deep probe: every field of a `kObjectNode` is a
    /// single leaf branch regardless of the node's own split level).
    Group {
        /// The `kObjectNode` branch itself (`fType = 2`, no basket: the
        /// parent counts the entries for a sub-branch-bearing branch; boxed:
        /// `Branch` is larger than the `Leaf` variant).
        branch: Box<Branch>,
        /// Recursive children of the `kObjectNode`, in field order (boxed:
        /// a deep hierarchy would otherwise make the `Group` variant much
        /// larger than the `Leaf` variant).
        children: Box<[SplitChild<'a>]>,
    },
    /// Split `std::vector<Inner>` column hierarchy (Lot 7c-2): a ROOT
    /// `kSTL` (`TStreamerSTL`) split parent branch (`TBranchElement`
    /// `fType = 4`, `fStreamerType = 300`, `fSplitLevel = parent_level - 1`)
    /// whose basket payload is the bare big-endian `i32` element count of
    /// each entry, plus one `kSTLMemberNode` (`fType = 41`) child branch per
    /// splittable element field, each carrying that field's values across the
    /// whole entry's vector.
    ///
    /// This is the only `SplitChild` variant owning MORE THAN ONE branch:
    /// [`split_prepare::split_child_branch`] attaches every member `Branch` into the
    /// `kSTLNode`'s own `fBranches`, so the variant still yields exactly one
    /// `Branch` to the parent's `fBranches` (ROOT's `TBranchElement::Unroll`
    /// does the same for a split `std::vector`).
    ///
    /// Only emitted when the remaining split level is `>= 2`; at
    /// `split_level = 1` a `Vec<Inner>` stays a single unsplit leaf
    /// ([`SplitChild::Leaf`], marshaled through
    /// `Marshaler::marshal_field_path` -> `write_struct_vec_nested_member`).
    StlVec {
        /// Full 0-based field path of the `Vec<Inner>` field, relative to the
        /// TOP-level struct item (same convention as
        /// [`SplitChild::Leaf::path`]): addressed by
        /// `Marshaler::marshal_vec_len` / `marshal_vec_element_field`.
        path: Vec<usize>,
        /// The `kSTLNode` branch writer (its own basket holds the element
        /// counts; boxed: `WBranch` is large).
        count_branch: Box<WBranch<'a>>,
        /// The `kSTLMemberNode` column writers, one per splittable element
        /// field, in the element struct's declaration order. Each entry is
        /// `(field index inside the element struct, branch writer)`.
        members: Vec<(usize, WBranch<'a>)>,
        /// Maximum `vec.len()` seen across every entry so far, propagated to
        /// the ROOT `fMaximum` of the `kSTLNode` AND of every
        /// `kSTLMemberNode` on flush (ROOT `TBranchElement::fMaximum` bounds
        /// the container size its reader accepts:
        /// `if ((n < 0) || (n > fMaximum)) Error(...)`). `0` when the vector
        /// was never non-empty.
        max_len: i32,
    },
}

/// Write-side context of a split branch being BUILT (Lot 7c-3): the tree
/// metadata the child branch builders read (I/O features, basket size, tree
/// name) plus the `TStreamerInfo` records collected during the build.
///
/// The streamer records are BUFFERED here instead of being pushed straight
/// into the tree (the previous `WriterTree::add_streamer` behaviour) so a
/// build that fails half-way — for instance an element field of a split
/// `Vec<Inner>` that ROOT cannot split — leaves the tree untouched.
/// [`WriterTree::new_branch`] then falls back to the unsplit writer
/// (which registers its own streamer infos) without the failed split attempt
/// having double-registered them: `RootFileStreamerInfoContext::push` does
/// not dedup, only the file-level `add_streamer_info` deduplicates by name
/// at tree close. The buffered records are applied to the tree by
/// [`WriterTree::register_split_streamers`] once the split build succeeded.
pub(crate) struct SplitPreparation {
    /// `TioFeatures` (`TBranch::fIobits`) of the owning tree.
    pub(super) iobits: crate::rtree::tree::tio_features::TioFeatures,
    /// Basket size (in bytes) of the owning tree (clamped by the builders).
    pub(super) basket_size: i32,
    /// Name of the owning tree (baked into every child basket key).
    pub(super) tree_name: String,
    /// `TStreamerInfo` records collected while building the split children.
    pub(super) streamers: Vec<crate::rdict::StreamerInfo>,
}

impl SplitPreparation {
    /// Create the build context from the tree metadata the child branch
    /// builders read, with an empty streamer buffer.
    pub(super) fn new(tree: &WriterTree<'_>) -> Self {
        Self {
            iobits: tree.iobits(),
            basket_size: tree.basket_size(),
            tree_name: tree.name().to_string(),
            streamers: Vec::new(),
        }
    }

    /// Buffer one `TStreamerInfo` record collected while building the split
    /// children (applied to the tree only when the whole build succeeded).
    pub(super) fn add_streamer(&mut self, si: crate::rdict::StreamerInfo) {
        self.streamers.push(si);
    }
}

/// Class-level metadata shared by every `TBranchElement` child of a split
/// hierarchy (ROOT `Unroll`: the child branches carry the parent class name
/// and the parent class `TStreamerInfo` checksum/class version).
pub(crate) struct SplitCtx<'a> {
    /// Name of the class the struct item being written belongs to.
    pub(super) class_name: &'a str,
    /// `fCheckSum` of the owning class `TStreamerInfo`.
    pub(super) chksum: u32,
    /// `fClassVersion` of the owning class `TStreamerInfo`.
    pub(super) clsver: i16,
    /// `fSplitLevel` carried by the children of this class (ROOT `Unroll`:
    /// a direct child of a split parent carries `parent_level - 1`; inside
    /// a `kObjectNode` — unrolled with `child_level = 0` — every leaf child
    /// carries 0; `[Inner; N]` always carries 0, ROOT `CannotSplit`).
    pub(super) child_level: i32,
    /// Name prefix prepended to every child branch name (ROOT `Unroll`
    /// naming: a parent named `"hits."` produces `"hits.id"`; inside a
    /// `kObjectNode` the node's own name plays this role).
    pub(super) dot_prefix: &'a str,
}

impl SplitCtx<'_> {
    /// The per-level context of a nested struct unrolled inside a
    /// `kObjectNode`: the `kObjectNode`'s own name is the name prefix of
    /// its children, ROOT `Unroll` is called with splitlevel 0 (every leaf
    /// child carries 0) and the leaf children carry the nested class's own
    /// `TStreamerInfo` checksum/class version.
    pub(super) fn group_child<'s>(
        &self,
        streamer: &'s crate::rdict::StreamerInfo,
        class_name: &'s str,
        dot_prefix: &'s str,
    ) -> SplitCtx<'s> {
        SplitCtx {
            class_name,
            chksum: streamer.chksum(),
            clsver: streamer.clsver() as i16,
            child_level: 0,
            dot_prefix,
        }
    }
}

/// A `SplitCtx` paired with the `TStreamerInfo` of the unrolled struct: the
/// streamer is the per-level metadata source (`chksum`/`clsver` of the
/// children and the leaf element types), so `unroll_group_fields` does not
/// need it as a separate parameter.
pub(crate) struct StreamedSplitCtx<'a, 'b> {
    pub(super) ctx: &'b SplitCtx<'a>,
    pub(super) streamer: &'b crate::rdict::StreamerInfo,
}

/// Per-field metadata threaded through the recursive split-child builders
/// (`build_split_children` / `unroll_group_fields` / `build_kobject_node`):
/// the field index of the field being built and the `TStreamerInfo` whose
/// element index is that field.
pub(crate) struct SplitLeafCtx<'b> {
    /// Index of the field in its owning struct's `TStreamerInfo`.
    pub(super) idx: usize,
    /// `TStreamerInfo` of the field's owning class.
    pub(super) streamer: &'b crate::rdict::StreamerInfo,
}

impl std::fmt::Debug for SplitChild<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SplitChild::Leaf { path, child } => f
                .debug_struct("SplitChild::Leaf")
                .field("path", path)
                .field("child", child)
                .finish(),
            SplitChild::Group { branch, children } => f
                .debug_struct("SplitChild::Group")
                .field("branch", branch)
                .field("children", children)
                .finish(),
            SplitChild::StlVec {
                path,
                count_branch,
                members,
                max_len,
            } => f
                .debug_struct("SplitChild::StlVec")
                .field("path", path)
                .field("count_branch", count_branch)
                .field("members", members)
                .field("max_len", max_len)
                .finish(),
        }
    }
}

impl<'a> SplitChild<'a> {
    /// Flush the baskets of this child at tree close (a `Group` recurses
    /// into its children, a `StlVec` flushes its count branch and every
    /// member column after syncing the ROOT `fMaximum`).
    pub(crate) fn flush_child(&mut self, file: &mut RootFile) -> crate::riofs::Result<()> {
        match self {
            SplitChild::Leaf { child, .. } => child.flush_split_child(file),
            SplitChild::Group { children, .. } => {
                for c in children.iter_mut() {
                    c.flush_child(file)?;
                }
                Ok(())
            }
            SplitChild::StlVec {
                count_branch,
                members,
                max_len,
                ..
            } => {
                sync_stl_max_len(count_branch, *max_len)?;
                for (_, m) in members.iter_mut() {
                    sync_stl_max_len(m, *max_len)?;
                }
                count_branch.flush_split_child(file)?;
                for (_, m) in members.iter_mut() {
                    m.flush_split_child(file)?;
                }
                Ok(())
            }
        }
    }

    /// Count the entries of this child subtree (a `Group` takes the number
    /// of its first child, matching ROOT's sub-branch entry counting).
    pub(crate) fn entries(&self) -> i64 {
        match self {
            SplitChild::Leaf { child, .. } => child.branch().tbranch().entries,
            SplitChild::Group { children, .. } => {
                children.first().map(|c| c.entries()).unwrap_or(0)
            }
            // The `kSTLNode` count branch and every member column are filled
            // once per entry, so they all carry the same entry count.
            SplitChild::StlVec { count_branch, .. } => count_branch.branch().tbranch().entries,
        }
    }
}

/// Write the field `idx` of one struct item `item` into the `SplitChild`
/// `child` of a split parent whose struct item sits at `base` (empty path
/// at the top level): a leaf child marshals `marshal_field_path(base ++
/// path)`; a `Group` (nested-struct `kObjectNode`, ELIDED model) resolves
/// the nested struct item once (`item.marshal_field_path(base ++ [idx])`,
/// frame discarded — the descriptor lookup validates the path) and recurses
/// into its children with it.
pub(crate) fn write_split_child<T>(
    idx: usize,
    child: &mut SplitChild<'_>,
    item: &T,
    base: &[usize],
    split: &WSplitBranch<'_>,
    file: &mut RootFile,
    seek_pdir: i64,
) -> crate::riofs::Result<i32>
where
    T: Marshaler + Sized,
{
    let mut full_path = base.to_vec();
    full_path.push(idx);
    match child {
        SplitChild::Leaf { path, child } => {
            // The leaf's `path` is the FULL field path of the leaf relative
            // to the TOP struct item (a `kObjectNode` group child carries
            // the group's field index prepended by `unroll_group_fields`),
            // so the write loop marshals through it directly instead of the
            // growing `base` (which would be wrong inside a group: the
            // group's own children are not indexed from the group struct).
            child.write_split_field_path(path, item, split, file, seek_pdir)
        }
        SplitChild::Group { children, .. } => {
            // Resolve the nested struct type of this `kObjectNode` once per
            // entry: the recursive leaf children marshal their own bytes
            // from the same item through `marshal_field_path` (the frame is
            // not written here, only the descriptor lookup validates).
            item.marshal_field_path(&full_path, &mut WBuffer::new(0))
                .map_err(crate::riofs::Error::Rbytes)?;
            let mut total = 0i32;
            for c in children.iter_mut() {
                let n = write_split_child(0, c, item, &full_path, split, file, seek_pdir)?;
                total += n;
            }
            Ok(total)
        }
        SplitChild::StlVec {
            path,
            count_branch,
            members,
            max_len,
        } => {
            // The `path` is the FULL field path of the `Vec<Inner>` field
            // relative to the TOP struct item (the same convention as
            // `SplitChild::Leaf::path`), so the count and the columns are
            // marshaled through it directly instead of the growing `base`.
            let (count, _) = item
                .marshal_vec_len(path, &mut WBuffer::new(0))
                .map_err(crate::riofs::Error::Rbytes)?;
            // ROOT keeps `fMaximum` up to date while filling
            // (`TBranchElement.cxx:1493`); the columns are synced on flush.
            *max_len = (*max_len).max(i32::try_from(count).unwrap_or(i32::MAX));

            let mut total = 0i32;
            // 1. The `kSTLNode` element-count column: a bare big-endian `i32`
            //    per entry, through the SAME split-child basket machinery as a
            //    leaf child (`entry_offset_len = 1000`, so the basket keeps an
            //    offset table; the count column always writes 4 bytes).
            {
                let n = count_branch.write_split_stl_len(count, split, file, seek_pdir)?;
                total += n;
            }
            // 2. Every `kSTLMemberNode` column, in element field order. A
            //    primitive column writes ZERO bytes when the vector is empty;
            //    `write_split_stl_member` records the entry offset and bumps
            //    the entry counters either way, so the basket stays readable.
            for (_, m) in members.iter_mut() {
                let n = m.write_split_stl_member(path, item, split, file, seek_pdir)?;
                total += n;
            }
            Ok(total)
        }
    }
}

/// Clone the serialized `Branch` of a live `SplitChild` (Lot 7c-1: recursing
/// into the `kObjectNode` groups' children so the parent `fBranches` carries
/// the final state of the whole sub-hierarchy).
pub(crate) fn split_child_branch(child: &SplitChild<'_>) -> Branch {
    match child {
        SplitChild::Leaf { child, .. } => child.branch().clone(),
        SplitChild::Group { branch, children } => {
            let mut b = (**branch).clone();
            let attached: Vec<Branch> = children.iter().map(split_child_branch).collect();
            b.set_branches(attached);
            b
        }
        // A split `Vec<Inner>` (Lot 7c-2) yields ONE branch too: the
        // `kSTLNode` count branch, with every `kSTLMemberNode` column attached
        // into its OWN `fBranches` (ROOT `TBranchElement::Unroll` does the
        // same for a split `std::vector`, so the members are sub-branches of
        // the STL node and NOT siblings in the parent's `fBranches`).
        SplitChild::StlVec {
            count_branch,
            members,
            ..
        } => {
            let mut b = count_branch.branch().clone();
            let attached: Vec<Branch> = members.iter().map(|(_, m)| m.branch().clone()).collect();
            b.set_branches(attached);
            b
        }
    }
}

/// Recursively collect the leaves of a split branch hierarchy for the
/// `TTree::fLeaves` array, with the `RefKey` used when serializing each
/// branch: the placeholder leaf of a top-level split parent
/// (`with_placeholder = true`, the parent is the tree entry) and every
/// terminal leaf branch. A `kObjectNode` sub-branch (`fType = 2`) carries no
/// leaf of its own and contributes nothing (ROOT `TTree::GetListOfLeaves`
/// walks the branch hierarchy and collects every leaf; the probe confirms
/// the `kObjectNode` itself is not in the tree leaf list).
pub(crate) fn collect_branch_leaves(
    branch: &Branch,
    with_placeholder: bool,
) -> Vec<(&Leaf, RefKey)> {
    let mut out = Vec::new();
    if with_placeholder {
        for leaf in branch.tbranch().leaves.iter() {
            out.push((leaf, leaf_key(leaf)));
        }
    }
    for child in branch.branches() {
        // Every child contributes its OWN leaves (the child branch's
        // `fLeaves`); a `kObjectNode` (fType = 2) carries no leaf of its own
        // and only contributes its recursive children (ROOT
        // `TTree::GetListOfLeaves` walks the whole hierarchy).
        for leaf in child.tbranch().leaves.iter() {
            out.push((leaf, leaf_key(leaf)));
        }
        out.extend(collect_branch_leaves(child, false));
    }
    out
}
