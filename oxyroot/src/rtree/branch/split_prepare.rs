// Split-preparation half of the split (columnar) branch writer: the
// child-branch hierarchy builders of a split `TBranchElement` and the
// `PreparedSplitBranch` produced by `WSplitBranch::prepare_split_branch`.
//
// Pure code motion out of `wbranch.rs` (same crate module, same items,
// same visibility). `super::*` resolves the sibling `WBranch` /
// `WSplitBranch` items kept in `wbranch.rs`.

use super::sync_stl_max_len;
use super::{WBranch, WSplitBranch};
use crate::rbytes::MarshallerKind;
use crate::rbytes::wbuffer::{RefKey, WBuffer};
use crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type;
use crate::root::traits::Named;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, LeafElement, TLeaf};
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
struct SplitPreparation {
    /// `TioFeatures` (`TBranch::fIobits`) of the owning tree.
    iobits: crate::rtree::tree::tio_features::TioFeatures,
    /// Basket size (in bytes) of the owning tree (clamped by the builders).
    basket_size: i32,
    /// Name of the owning tree (baked into every child basket key).
    tree_name: String,
    /// `TStreamerInfo` records collected while building the split children.
    streamers: Vec<crate::rdict::StreamerInfo>,
}

impl SplitPreparation {
    /// Create the build context from the tree metadata the child branch
    /// builders read, with an empty streamer buffer.
    fn new(tree: &WriterTree<'_>) -> Self {
        Self {
            iobits: tree.iobits(),
            basket_size: tree.basket_size(),
            tree_name: tree.name().to_string(),
            streamers: Vec::new(),
        }
    }

    /// Buffer one `TStreamerInfo` record collected while building the split
    /// children (applied to the tree only when the whole build succeeded).
    fn add_streamer(&mut self, si: crate::rdict::StreamerInfo) {
        self.streamers.push(si);
    }
}

/// Class-level metadata shared by every `TBranchElement` child of a split
/// hierarchy (ROOT `Unroll`: the child branches carry the parent class name
/// and the parent class `TStreamerInfo` checksum/class version).
struct SplitCtx<'a> {
    /// Name of the class the struct item being written belongs to.
    class_name: &'a str,
    /// `fCheckSum` of the owning class `TStreamerInfo`.
    chksum: u32,
    /// `fClassVersion` of the owning class `TStreamerInfo`.
    clsver: i16,
    /// `fSplitLevel` carried by the children of this class (ROOT `Unroll`:
    /// a direct child of a split parent carries `parent_level - 1`; inside
    /// a `kObjectNode` — unrolled with `child_level = 0` — every leaf child
    /// carries 0; `[Inner; N]` always carries 0, ROOT `CannotSplit`).
    child_level: i32,
    /// Name prefix prepended to every child branch name (ROOT `Unroll`
    /// naming: a parent named `"hits."` produces `"hits.id"`; inside a
    /// `kObjectNode` the node's own name plays this role).
    dot_prefix: &'a str,
}

impl SplitCtx<'_> {
    /// The per-level context of a nested struct unrolled inside a
    /// `kObjectNode`: the `kObjectNode`'s own name is the name prefix of
    /// its children, ROOT `Unroll` is called with splitlevel 0 (every leaf
    /// child carries 0) and the leaf children carry the nested class's own
    /// `TStreamerInfo` checksum/class version.
    fn group_child<'s>(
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
struct StreamedSplitCtx<'a, 'b> {
    ctx: &'b SplitCtx<'a>,
    streamer: &'b crate::rdict::StreamerInfo,
}

/// Per-field metadata threaded through the recursive split-child builders
/// (`build_split_children` / `unroll_group_fields` / `build_kobject_node`):
/// the field index of the field being built and the `TStreamerInfo` whose
/// element index is that field.
struct SplitLeafCtx<'b> {
    /// Index of the field in its owning struct's `TStreamerInfo`.
    idx: usize,
    /// `TStreamerInfo` of the field's owning class.
    streamer: &'b crate::rdict::StreamerInfo,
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

/// ROOT `Unroll` child branch name of a field of a struct split at level
/// `parent_level`: a parent name without a trailing dot yields bare child
/// names (`"evt"` -> `"id"`, `"pos[3]"`), a parent name ending with a dot
/// yields `<parent>.<field>` (probe-confirmed at every nesting depth); the
/// array dimension `[N]` of an array field is appended to the child name.
fn split_child_name(dot_prefix: &str, f: &crate::rbytes::StructField) -> String {
    let base = if dot_prefix.is_empty() {
        f.name.to_string()
    } else {
        format!("{}.{}", dot_prefix, f.name)
    };
    match f.array_len {
        Some(n) => format!("{}[{}]", base, n),
        None => base,
    }
}

/// Recursively build the `SplitChild` hierarchy of a split struct (Lot 7c-1,
/// ROOT 6.40.06 `TBranchElement::Unroll` ELIDED model, probe-confirmed):
///
/// * `parent_level` is the `fSplitLevel` of the split parent struct. A direct
///   child of the split parent carries `parent_level - 1` (probe: `id` sl = 98
///   at parent 99); an object-element field with `parent_level > 1` splits
///   into a `kObjectNode` sub-branch (`fType = 2`, `fStreamerType = 62`
///   `kAny`, `fSplitLevel = parent_level - 1`, `fEntryOffsetLen = 1000`, no
///   leaves) carrying the PARENT class name/checksum (ROOT `Unroll` elides the
///   nested class — `clParent` is threaded unchanged);
/// * INSIDE a `kObjectNode` (recursed with `parent_level = 0`) EVERY field is
///   a leaf `TBranchElement` with `fSplitLevel = 0` (ROOT `Unroll` is called
///   with splitlevel 0 inside the object node), and a nested struct field is
///   ELIDED: its fields are unrolled directly into the kObjectNode's children
///   (dot-joined names, the nested class's own `TStreamerInfo` checksum, the
///   kObjectNode's OWN element class as `fParentName` — ROOT reference
///   `rootwrite.root`: `mid.mid_id` parentname=Mid7c, elided `mid.inner.*`
///   parentname=Mid7c);
/// * `[Inner; N]` is ALWAYS a single unsplit leaf `TBranchElement`
///   (`fStreamerType = 82` `kOffsetL + kAny`, `fSplitLevel = 0`, leaf
///   `fLen = N` / `fLeafType = 82`), never split (probe);
/// * a `String`, 1D `Vec<T>` (primitive elements) or `[T; N]`-primitive field
///   is a leaf child (Lot 7a/7b); a `Vec<Inner>` field is split into a
///   `kSTLNode` + `kSTLMemberNode` hierarchy when the remaining split level
///   is `>= 2` and kept a single unsplit leaf at level 1 (Lot 7c-2). A
///   `Vec<Inner>` whose ELEMENT struct carries a field ROOT cannot split is
///   rejected with `Err`.
///
/// The `children` vector is filled in field order; `path` is the FULL field
/// path of the fields relative to the TOP struct item (a `kObjectNode`
/// group's children carry the group's field index prepended, so the write
/// loop can pass the plain growing `base` as the marshal path).
fn build_split_children<'a>(
    fields: &[crate::rbytes::StructField],
    streamer: &crate::rdict::StreamerInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let dot_prefix = ctx.dot_prefix;
    for (idx, f) in fields.iter().enumerate() {
        let child_name = split_child_name(dot_prefix, f);
        if let Some(nested) = &f.nested {
            if f.vec.is_some() {
                // `Vec<Inner>` field (Lot 7c-2): the derive sets BOTH the
                // `vec` collection descriptor and the `nested` struct
                // descriptor on such a field (the streamer builder dispatches
                // on the `vec` arm, so the `TStreamerSTL` `vector<Inner>`
                // element wins).
                //
                // The depth rule (ROOT 6.40.06 probe): at a REMAINING split
                // level of 1 the vector stays a SINGLE unsplit leaf (the whole
                // `std::vector<Inner>` is one class-buffer frame per entry,
                // marshaled through `marshal_field_path` ->
                // `write_struct_vec_nested_member`); at a remaining level of
                // 2 or more it splits into a `kSTLNode` count branch plus one
                // `kSTLMemberNode` column branch per splittable element field.
                if parent_level > 1 {
                    build_stl_vec_child(
                        &StlVecNames {
                            stl_name: &child_name,
                            // A top-level field: the path is just its index.
                            path: vec![idx],
                        },
                        idx,
                        nested,
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level,
                            dot_prefix,
                        },
                        prep,
                        children,
                        parent_level,
                    )?;
                } else {
                    // Remaining split level <= 1: single unsplit leaf.
                    let stype = match field_streamer_type(streamer, idx) {
                        Some(stype) => stype,
                        None => {
                            return Err(crate::Error::Format(format!(
                                "WriterTree::new_branch_with_split: field '{}' of struct '{}' \
                                 has no resolvable streamer element type",
                                f.name, class_name
                            )));
                        }
                    };
                    let child = build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx { idx, streamer },
                        stype,
                        class_name,
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level,
                            dot_prefix,
                        },
                        prep,
                    )?;
                    children.push(SplitChild::Leaf {
                        path: vec![idx],
                        child: Box::new(child),
                    });
                }
                continue;
            }
            if f.array_len.is_some() {
                // `[Inner; N]` fixed array of a nested struct: the derive
                // sets BOTH the nested descriptor and the array length. ROOT
                // 6.40.06 always writes such a field as a SINGLE unsplit
                // leaf `TBranchElement` (probe: `fStreamerType = 82`
                // `kOffsetL + kAny`, leaf `fLen = N`, `fEntryOffsetLen =
                // 1000`), never a `kObjectNode`, at any split level: route
                // it through the plain leaf builder below.
                let stype = match field_streamer_type(streamer, idx) {
                    Some(stype) => stype,
                    None => {
                        return Err(crate::Error::Format(format!(
                            "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                             resolvable streamer element type",
                            f.name, class_name
                        )));
                    }
                };
                children.push(SplitChild::Leaf {
                    path: vec![idx],
                    child: build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx { idx, streamer },
                        stype,
                        class_name,
                        // `[Inner; N]` is `CannotSplit` in ROOT (an offset
                        // array of `kAny` objects, `TStreamerElement::
                        // CannotSplit`): it ALWAYS carries `fSplitLevel = 0`,
                        // even as a direct child of a split parent (probe:
                        // `pair[2]` sl = 0 at parent 99).
                        &SplitCtx {
                            class_name,
                            chksum,
                            clsver,
                            child_level: 0,
                            dot_prefix,
                        },
                        prep,
                    )?
                    .into(),
                });
                continue;
            }
            // Nested struct field: validate its own fields recursively first.
            // A `Vec<Inner>` field is split (Lot 7c-2), so what this rejects
            // is a `Vec<Inner>` whose ELEMENT struct carries a field ROOT
            // cannot split inside a `kSTLMemberNode` column.
            validate_nested_fields(nested.fields, nested.class_name)?;
            if parent_level > 1 {
                // Nested struct field of a struct split at level > 1: split
                // into a `kObjectNode` sub-branch (ROOT 6.40.06 probe).
                build_kobject_node(
                    &child_name,
                    idx,
                    nested,
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        // The `kObjectNode`'s own `fSplitLevel` is
                        // `parent_level - 1` (ROOT `Unroll`); the ctx is
                        // only used for the class name / checksum /
                        // class version here.
                        child_level: parent_level - 1,
                        dot_prefix,
                    },
                    prep,
                    children,
                    parent_level,
                )?;
            } else {
                // Remaining split level <= 1: single unsplit leaf
                // `TBranchElement` carrying the whole nested struct as one
                // class-buffer frame per entry (probe `evt_s1.primary`).
                let child = build_unsplit_struct_leaf(
                    &child_name,
                    f,
                    SplitLeafCtx { idx, streamer },
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        child_level,
                        dot_prefix,
                    },
                    prep,
                )?;
                children.push(SplitChild::Leaf {
                    path: vec![idx],
                    child: Box::new(child),
                });
            }
        } else {
            // Primitive / String / Vec<T>-primitive / [T; N]-primitive /
            // [Inner; N] (routed explicitly above) field: plain leaf child
            // branch.
            let stype = match field_streamer_type(streamer, idx) {
                Some(stype) => stype,
                None => {
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                         resolvable streamer element type",
                        f.name, class_name
                    )));
                }
            };
            children.push(SplitChild::Leaf {
                path: vec![idx],
                child: build_leaf_child(
                    &child_name,
                    f,
                    SplitLeafCtx { idx, streamer },
                    stype,
                    class_name,
                    &SplitCtx {
                        class_name,
                        chksum,
                        clsver,
                        child_level,
                        dot_prefix,
                    },
                    prep,
                )?
                .into(),
            });
        }
    }
    Ok(())
}

/// Recursively unroll the fields of a nested struct inside a `kObjectNode`
/// (ROOT 6.40.06 `TBranchElement::Unroll` elided model): a primitive/`String`
/// field is a leaf child branch; a plain nested struct field is ELIDED — its
/// own fields are unrolled directly into the same `kObjectNode` children
/// (dot-joined names, the nested class's own `TStreamerInfo` checksum and
/// class version, the `kObjectNode`'s own element class as `fParentName` —
/// ROOT reference: `mid.mid_id` parentname=Mid7c, elided `mid.inner.*`
/// parentname=Mid7c); a `[Inner; N]` field is a single unsplit leaf child. A
/// `Vec<Inner>` field is split into a `kSTLNode` + `kSTLMemberNode` hierarchy
/// at this depth (Lot 7c-2), with its full path relative to the TOP struct
/// item; an ELEMENT field ROOT cannot split is rejected with `Err`.
///
/// `base_path` is the FULL field path of the unrolled struct relative to the
/// TOP struct item (the `kObjectNode`'s own field index): every leaf child
/// gets `base_path ++ [idx]` as its `path`, so the write loop can pass the
/// plain growing `base` as the marshal path.
fn unroll_group_fields<'a>(
    fields: &[crate::rbytes::StructField],
    lctx: &StreamedSplitCtx<'_, '_>,
    class_name: &str,
    parent_class: &str,
    base_path: &[usize],
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
) -> crate::Result<()> {
    let dot_prefix = lctx.ctx.dot_prefix;
    // Per-level context of the unrolled struct: its own `TStreamerInfo`
    // checksum/class version, splitlevel 0 children (ROOT `Unroll` is
    // called with splitlevel 0 inside a `kObjectNode`), and its own name as
    // the children's name prefix.
    let level_ctx = lctx.ctx.group_child(lctx.streamer, class_name, dot_prefix);
    for (idx, f) in fields.iter().enumerate() {
        let child_name = split_child_name(dot_prefix, f);
        let mut path = base_path.to_vec();
        path.push(idx);
        if let Some(nested) = &f.nested {
            if f.vec.is_some() {
                // `Vec<Inner>` field of a struct unrolled inside a
                // `kObjectNode` (Lot 7c-2). The derive sets BOTH the `vec`
                // collection descriptor and the `nested` struct descriptor on
                // such a field, so this arm IS reachable (the streamer
                // builder dispatches on the `vec` arm).
                //
                // The Ground Truth probe splits a `Vec<Inner>` reached through
                // a nested struct exactly like a top-level one: a `kSTLNode`
                // count branch (`mid.sub_hits`, `evt_dot.mid.sub_hits`) plus
                // one `kSTLMemberNode` column per splittable element field.
                build_stl_vec_child(
                    &StlVecNames {
                        stl_name: &child_name,
                        // The FULL path of the `Vec<Inner>` relative to the
                        // TOP struct item is `path` itself (already built as
                        // `base_path ++ [idx]` by the group unrolling).
                        path: path.clone(),
                    },
                    idx,
                    nested,
                    &level_ctx,
                    prep,
                    children,
                    // Inside a `kObjectNode` the unroll runs with
                    // `child_level = 0`, but a split `std::vector` still needs
                    // a non-zero level to trigger the `kSTLNode` hierarchy:
                    // ROOT splits it whenever the field is reached through a
                    // branch built at splitlevel > 1. The `kSTLNode` carries
                    // `parent_level - 1` like every other split child.
                    2,
                )?;
                continue;
            }
            if f.array_len.is_some() {
                // `[Inner; N]` fixed array: single unsplit leaf child
                // (ROOT `CannotSplit`, `fSplitLevel = 0`), like the top-level
                // arm of `build_split_children`.
                let stype = match field_streamer_type(lctx.streamer, idx) {
                    Some(stype) => stype,
                    None => {
                        return Err(crate::Error::Format(format!(
                            "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                             resolvable streamer element type",
                            f.name, class_name
                        )));
                    }
                };
                children.push(SplitChild::Leaf {
                    path,
                    child: build_leaf_child(
                        &child_name,
                        f,
                        SplitLeafCtx {
                            idx,
                            streamer: lctx.streamer,
                        },
                        stype,
                        parent_class,
                        &level_ctx,
                        prep,
                    )?
                    .into(),
                });
                continue;
            }
            // ELIDED nested struct field: unroll its fields directly into
            // the kObjectNode's children (ROOT `Unroll` elides the class:
            // `clParent` stays the kObjectNode's parent class at every
            // depth, the leaf checksum follows the owning struct's
            // `TStreamerInfo`).
            let nested_infos = crate::rdict::streamers::make_struct_streamer_infos(
                ni_class(nested),
                nested.fields,
            )
            .map_err(|e| crate::Error::Format(e.to_string()))?;
            for si in &nested_infos.1 {
                prep.add_streamer(si.clone());
            }
            let nested_ctx = level_ctx.group_child(&nested_infos.0, ni_class(nested), &child_name);
            unroll_group_fields(
                nested.fields,
                &StreamedSplitCtx {
                    ctx: &nested_ctx,
                    streamer: &nested_infos.0,
                },
                ni_class(nested),
                parent_class,
                &path,
                prep,
                children,
            )?;
            continue;
        }
        // Primitive / String / Vec<T>-primitive field: plain leaf child.
        let stype = match field_streamer_type(lctx.streamer, idx) {
            Some(stype) => stype,
            None => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                     resolvable streamer element type",
                    f.name, class_name
                )));
            }
        };
        children.push(SplitChild::Leaf {
            path,
            child: build_leaf_child(
                &child_name,
                f,
                SplitLeafCtx {
                    idx,
                    streamer: lctx.streamer,
                },
                stype,
                parent_class,
                &level_ctx,
                prep,
            )?
            .into(),
        });
    }
    Ok(())
}

/// Naming metadata of a split `Vec<Inner>` hierarchy (Lot 7c-2): the branch
/// name of the `kSTLNode`, the leaf name ROOT gives it (`"<name>_"`) and the
/// full field path of the `Vec<Inner>` relative to the TOP struct item.
struct StlVecNames<'b> {
    /// Branch name of the `kSTLNode` (`"<stl>"`, dot-prefixed under a
    /// trailing-dot parent: `evt_dot.hits`, `mid.sub_hits`).
    stl_name: &'b str,
    /// FULL field path of the `Vec<Inner>` relative to the TOP struct item.
    path: Vec<usize>,
}

/// Build the split `std::vector<Inner>` hierarchy of a `Vec<Inner>` field
/// (Lot 7c-2): a `kSTLNode` count branch (`TBranchElement` `fType = 4`,
/// `fStreamerType = 300`, `fSplitLevel = parent_level - 1`,
/// `fEntryOffsetLen = 1000`, one leaf `"<name>_"`) plus one `kSTLMemberNode`
/// column branch (`fType = 41`, `fSplitLevel = 0`) per splittable element
/// field of `Inner`.
///
/// ROOT 6.40.06 wire metadata (probe-verified, see the Lot 7c-2 ground
/// truth):
///
/// - `kSTLNode`: `fClassName` / `fParentName` / `fCheckSum` / `fClassVersion`
///   are the ENCLOSING struct's, `fID` the 0-based field index in the
///   enclosing struct, `title` `"<name>_"`, one `TLeafElement` named and
///   titled `"<name>_"` with `fLen = 1`, `fLenType = 0`, `fType = 300` and
///   `fMaximum` = the largest `vec.len()` seen. Its basket payload is the bare
///   big-endian `i32` element count of each entry.
/// - `kSTLMemberNode`: `fClassName` / `fParentName` / `fCheckSum` /
///   `fClassVersion` are the ELEMENT struct's (`Inner`), `fID` the 0-based
///   field index in `Inner`, `fStreamerType` the `TStreamerElement::GetType()`
///   of that element field, branch name `"<stl>.<field>"` (with the `[N]`
///   suffix for a `[T; N]` field), leaf name `"<stl>.<field>"` WITHOUT the
///   `[N]` and leaf title `"<field>[<stl>_]"`, `fLen` 1 (or `N`), `fLenType`
///   the element size (0 for a `String`), and the SAME `fMaximum` as the
///   owning `kSTLNode`.
fn build_stl_vec_child<'a>(
    names: &StlVecNames<'_>,
    idx: usize,
    nested: &crate::rbytes::NestedStructInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let child_name = names.stl_name;
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;

    // Validate the element struct's fields FIRST: only the kinds ROOT splits
    // inside a `kSTLMemberNode` column are supported.
    validate_stl_element_fields(nested)?;

    // The element struct's own `TStreamerInfo` records (the top-level
    // registration already collected every nested level, this is idempotent);
    // the columns carry the ELEMENT class's checksum / class version.
    let inner_infos =
        crate::rdict::streamers::make_struct_streamer_infos(nested.class_name, nested.fields)
            .map_err(|e| crate::Error::Format(e.to_string()))?;
    for si in &inner_infos.1 {
        prep.add_streamer(si.clone());
    }
    let inner_streamer = inner_infos.0.clone();
    let (inner_chksum, inner_clsver) = (inner_streamer.chksum(), inner_streamer.clsver());

    // Lot 7c-2 split `Vec<Inner>` back-references: ROOT's `fBranchCount`
    // (`TBranchElement.h:83`) and `fLeafCount` (`TLeaf.h:80`) are PERSISTENT
    // fields, streamed by `TBranchElement::Streamer` / `TLeaf::Streamer` and
    // reconstructed by ROOT ONLY on the write side (`BuildTitle` ->
    // `SetBranchCount` / `SetLeafCount`, TBranchElement.cxx:1222, :5603) —
    // never on the read path. `TBranchElement::GetCollectionProxy`
    // dereferences `fBranchCount` without a null check for `fType == 41`
    // (TBranchElement.cxx:2645-2647), so a nil slot on a `kSTLMemberNode`
    // column SIGSEGVs ROOT's reader. The two synthetic keys below register
    // the `kSTLNode` branch and its count leaf under clone-safe
    // `RefKey::Id`s (a raw heap address would not survive the
    // `attach_children` clones) so the back-reference words emitted by the
    // member columns resolve through the `WBuffer` reference table.
    let branch_id =
        crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let stl_branch_key = RefKey::Id(branch_id);

    // --- the `kSTLNode` count branch ---------------------------------------
    // ROOT names the STL node's own leaf `"<name>_"` (the trailing underscore
    // disambiguates the count leaf from the member column leaves).
    let stl_leaf_name = format!("{child_name}_");
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // ROOT `Unroll` propagation: a split child of a split parent carries
    // `parent_level - 1` (probe: `hits` sl = 98 at parent 99).
    ctbranch.split_level = parent_level - 1;
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = format!("{child_name}_");
    // The STL node's own leaf: `fLen = 1`, `fLenType = 0`, `fID` = the field
    // index in the enclosing struct, `fType = 300` (`kSTL`).
    let mut stl_leaf = Leaf::Element(LeafElement::new(
        TLeaf::default()
            .with_name(stl_leaf_name.clone())
            .with_title(stl_leaf_name.clone())
            .with_len(1)
            .with_etype(0),
    ));
    match &mut stl_leaf {
        Leaf::Element(le) => {
            le.set_id(idx as i32);
            le.set_ltype(300);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the \
                 kSTLNode leaf of '{}'",
                child_name
            )));
        }
    }
    // The count leaf is serialized INLINE in this branch's own `fLeaves`
    // (Lot 7c-2): ROOT reconstructs a split `std::vector`'s counter leaf from
    // the branch itself on the read path, and oxyroot's reader needs the leaf
    // present there to project the count baskets. The member columns'
    // `fLeafCount` slots stay nil (ROOT `TLeaf::GetLeafCounter` rebuilds them
    // from the tree's leaf list).
    ctbranch.leaves.push(stl_leaf);

    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(4); // kSTLNode
    cbranch.set_split_streamer_meta(idx as i32, 300); // kSTL
    cbranch.set_parent_class_name(class_name);
    cbranch.set_class_metadata(chksum, clsver);
    // Lot 7c-2 ROOT `fClonesName` parity: ROOT writes the ELEMENT struct class
    // name on a `kSTLNode` counter branch (ROOT 6.40.06 reference file: the
    // `hits` counter branch carries `clonesName = "HitR"`). ROOT's read path
    // builds the emulated-collection fallback `vector<%s>` from `fClonesName`
    // (`TBranchElement::GetCollectionProxy`, root-6.40.06
    // `TBranchElement.cxx:2629`); an empty name makes ROOT look up `vector<>`,
    // find no `TClass`, and SIGSEGV dereferencing the null pointer. The member
    // columns (`kSTLMemberNode`) keep the empty string ROOT writes there.
    cbranch.set_clones_name(nested.class_name);
    // The `kSTLNode` branch itself is serialized inline under `stl_branch_key`
    // (first entry of the parent `fBranches`); every member column's
    // `fBranchCount` slot back-references it through that key.
    cbranch.set_self_ref_key(stl_branch_key);
    let count_branch = WBranch::new_split_child(Branch::Element(cbranch));

    // --- the `kSTLMemberNode` column branches ------------------------------
    let mut members: Vec<(usize, WBranch<'a>)> = Vec::with_capacity(nested.fields.len());
    for (m_idx, mf) in nested.fields.iter().enumerate() {
        if !is_splittable_stl_element_field(mf) {
            continue;
        }
        let stype = match field_streamer_type(&inner_streamer, m_idx) {
            Some(stype) => stype,
            None => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: element field '{}' of struct '{}' \
                     has no resolvable streamer element type",
                    mf.name, nested.class_name
                )));
            }
        };
        // Branch name `"<stl>.<field>"` WITH the `[N]` suffix for a `[T; N]`
        // field (probe: `hits.pos[2]`); leaf name WITHOUT it (ROOT strips the
        // array dimension from the leaf name and keeps the bare field name in
        // the title: `pos[hits_]`). `mf.name` is the bare field name, so the
        // `[N]` suffix goes on the BRANCH name only.
        let member_branch_name = match mf.array_len {
            Some(n) => format!("{child_name}.{}[{}]", mf.name, n),
            None => format!("{child_name}.{}", mf.name),
        };
        let bare_leaf_name = format!("{child_name}.{}", mf.name);
        let member = build_stl_member_branch(
            &StlMemberNames {
                branch_name: &member_branch_name,
                leaf_name: &bare_leaf_name,
                stl_leaf_name: &stl_leaf_name,
            },
            m_idx,
            mf,
            stype,
            &StlMemberCtx {
                inner_class: nested.class_name,
                inner_chksum,
                inner_clsver: inner_clsver as i16,
                stl_branch_key,
            },
            prep,
        )?;
        members.push((m_idx, member));
    }

    children.push(SplitChild::StlVec {
        // The FULL field path of the `Vec<Inner>` relative to the TOP struct
        // item (the enclosing structs' field indices when reached through a
        // `kObjectNode`, then this field's own index).
        path: names.path.clone(),
        count_branch: Box::new(count_branch),
        members,
        max_len: 0,
    });
    Ok(())
}

/// Per-column metadata threaded through [`build_stl_member_branch`] (Lot
/// 7c-2): the element struct's ROOT class name, checksum and class version,
/// shared by every `kSTLMemberNode` column of one split `Vec<Inner>`.
struct StlMemberCtx<'b> {
    /// ROOT class name of the element struct (`Inner`).
    inner_class: &'b str,
    /// `fCheckSum` of the element struct's `TStreamerInfo`.
    inner_chksum: u32,
    /// `fClassVersion` of the element struct's `TStreamerInfo`.
    inner_clsver: i16,
    /// Synthetic reference key of the owning `kSTLNode` branch (Lot 7c-2):
    /// every `kSTLMemberNode` column back-references it through its
    /// persistent `fBranchCount` slot.
    stl_branch_key: RefKey,
}

/// Naming metadata of ONE `kSTLMemberNode` column of a split `Vec<Inner>`
/// (Lot 7c-2): the branch name (`"<stl>.<field>"`, WITH the `[N]` suffix for
/// a `[T; N]` field), the leaf name (the SAME name WITHOUT the `[N]`) and the
/// owning `kSTLNode`'s leaf name (`"<stl>_"`, which the leaf title brackets).
struct StlMemberNames<'b> {
    /// Branch name of the column.
    branch_name: &'b str,
    /// Leaf name of the column (no `[N]` suffix).
    leaf_name: &'b str,
    /// Leaf name of the owning `kSTLNode` (`"<stl>_"`).
    stl_leaf_name: &'b str,
}

/// Build ONE `kSTLMemberNode` column branch of a split `Vec<Inner>`
/// (Lot 7c-2): `fType = 41`, `fSplitLevel = 0`, the ELEMENT struct's class
/// metadata, branch name `"<stl>.<field>"` and leaf name / title
/// `"<stl>.<bare>"` / `"<field>[<stl>_]"`.
fn build_stl_member_branch<'a>(
    mnames: &StlMemberNames<'_>,
    m_idx: usize,
    mf: &crate::rbytes::StructField,
    stype: i32,
    mctx: &StlMemberCtx<'_>,
    prep: &SplitPreparation,
) -> crate::Result<WBranch<'a>> {
    let member_branch_name = mnames.branch_name;
    let mut ctbranch = TBranch::new(member_branch_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // A member column is a leaf of the element struct: `fSplitLevel = 0`.
    ctbranch.split_level = 0;
    // Variable-length column: ROOT keeps `fEntryOffsetLen = 1000` so the
    // basket carries an offset table (a `String` column can write a
    // multi-byte header even for an empty vector, and a primitive column can
    // write ZERO bytes for one).
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = member_branch_name.to_string();

    let len = match mf.array_len {
        Some(n) => n as i32,
        None => 1,
    };
    let is_string = mf.root_type == "string" || mf.root_type == "std::string";
    // The leaf title `"<field>[<stl>_]"` (Ground Truth: `det[hits_]`,
    // `pos[hits_]`, `tag[evt_dot.mid.sub_hits_]`) — the bare field name
    // WITHOUT the `[N]` suffix, plus the STL node's leaf name in brackets.
    let leaf_title = format!("{}[{}]", mf.name, mnames.stl_leaf_name);
    let tleaf = TLeaf::default()
        .with_name(mnames.leaf_name.to_string())
        .with_title(leaf_title)
        .with_len(len)
        .with_etype(if is_string {
            0
        } else {
            field_element_size(mf.root_type)
        });
    let mut leaf = Leaf::Element(LeafElement::new(tleaf));
    match &mut leaf {
        Leaf::Element(le) => {
            le.set_id(m_idx as i32);
            le.set_ltype(stype);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the \
                 kSTLMemberNode leaf of '{}'",
                member_branch_name
            )));
        }
    }
    // The member column's `fLeafCount` slot stays nil (Lot 7c-2): ROOT's
    // `TLeaf::GetLeafCounter` rebuilds the counter leaf from the tree's leaf
    // list on the read path (`TLeaf.cxx:248`), so nothing has to be persisted
    // here — and a nil slot keeps oxyroot's reader from chasing a
    // back-reference word it cannot resolve.
    ctbranch.leaves.push(leaf);

    let mut cbranch = TBranchElement::new(mctx.inner_class.to_string(), ctbranch);
    cbranch.set_branch_element_type(41); // kSTLMemberNode
    cbranch.set_split_streamer_meta(m_idx as i32, stype);
    cbranch.set_parent_class_name(mctx.inner_class);
    cbranch.set_class_metadata(mctx.inner_chksum, mctx.inner_clsver);
    // Lot 7c-2 split `Vec<Inner>` back-reference: the persistent
    // `fBranchCount` slot of a `kSTLMemberNode` branch points at the
    // `kSTLNode` branch (ROOT `TBranchElement::SetBranchCount`,
    // TBranchElement.cxx:5603, reached from `BuildTitle` :1222), serialized
    // earlier under the clone-safe synthetic key; `TBranchElement::marshal`
    // emits the bare 4-byte reference word instead of nil.
    cbranch.set_branch_count_ref(mctx.stl_branch_key);

    Ok(WBranch::new_split_child(Branch::Element(cbranch)))
}

/// Whether an element field of a split `Vec<Inner>` can be written as a
/// `kSTLMemberNode` column (Lot 7c-2): a primitive scalar, a `[T; N]` of
/// primitives or a `String`. ROOT writes any other element kind (a nested
/// struct, a `[Sub; N]` array or a `Vec<T>`) as an opaque object inside the
/// member node, which oxyroot does not emit yet.
fn is_splittable_stl_element_field(f: &crate::rbytes::StructField) -> bool {
    if f.vec.is_some() || f.nested.is_some() {
        return false;
    }
    if f.root_type == "string" || f.root_type == "std::string" {
        return true;
    }
    match f.array_len {
        // A `[T; N]` of primitives is splittable; a `[Sub; N]` of structs is
        // not (it would carry a `nested` descriptor, filtered above).
        Some(_) => crate::rdict::streamers::basic_type_info(f.root_type).is_some(),
        None => crate::rdict::streamers::basic_type_info(f.root_type).is_some(),
    }
}

/// Validate the element struct of a split `Vec<Inner>` (Lot 7c-2): every
/// field must be a primitive scalar, a `[T; N]` of primitives or a `String`.
/// A nested struct, a `[Sub; N]` array of structs or a `Vec<T>` inside
/// `Inner` is rejected with `Err(crate::Error::Format(_))` rather than
/// emitting unverified wire bytes.
fn validate_stl_element_fields(nested: &crate::rbytes::NestedStructInfo) -> crate::Result<()> {
    for f in nested.fields {
        if !is_splittable_stl_element_field(f) {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: field '{}' of element struct '{}' is a \
                 std::vector, a nested struct or a fixed array of nested structs, which split \
                 `Vec<Inner>` writing does not support (only primitive scalars, [T; N] of \
                 primitives and std::string element fields are supported)",
                f.name, nested.class_name
            )));
        }
    }
    Ok(())
}

/// Recursively validate the fields of a nested struct type reachable from a
/// split branch: every field must be a supported leaf kind (primitive
/// scalar, `String`, 1D `Vec<T>`-primitive, `[T; N]`-primitive) or a nested
/// struct / `[Inner; N]` field (validated recursively).
///
/// A `Vec<Inner>` field (Lot 7c-2) is NO LONGER rejected here: the split
/// writer builds a `kSTLNode` + `kSTLMemberNode` hierarchy for it at a
/// remaining split level `>= 2` and keeps it a single unsplit leaf at level
/// 1. What this validator still rejects is a `Vec<Inner>` whose ELEMENT
///    struct carries a field ROOT cannot split inside a `kSTLMemberNode`
///    column (a nested struct, a `[Sub; N]` of structs or a `Vec<T>`),
///    checked by [`validate_stl_element_fields`] when the hierarchy is
///    built.
fn validate_nested_fields(
    fields: &[crate::rbytes::StructField],
    class_name: &str,
) -> crate::Result<()> {
    for f in fields {
        if f.vec.is_some() {
            // A `Vec<T>` of primitives / `std::string` is a plain variable-length
            // leaf child (Lot 7b); a `Vec<Inner>` of nested structs carries BOTH
            // the `vec` and the `nested` descriptor and is split by
            // `build_stl_vec_child` (Lot 7c-2). Either way there is nothing to
            // recurse into from here: a primitive `Vec<T>` has no nested
            // descriptor, and a `Vec<Inner>`'s element fields are validated by
            // `validate_stl_element_fields` at build time.
            continue;
        }
        if let Some(nested) = &f.nested {
            // `[Inner; N]` (a nested descriptor WITH an array length) is a
            // single unsplit leaf: its element type is fixed, nothing to
            // recurse into beyond the descriptor's own fields (which the
            // top-level registration already validated through
            // `make_all_streamer_infos_for_marshaler_type`). A plain
            // nested struct field is recursed into.
            if f.array_len.is_none() {
                validate_nested_fields(nested.fields, nested.class_name)?;
            }
            continue;
        }
        if f.root_type != "string"
            && crate::rdict::streamers::basic_type_info(f.root_type).is_none()
        {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: field '{}' of struct '{}' has \
                 unsupported type '{}' for split writing (only primitive scalars, 1D \
                 fixed-size arrays of primitives, std::string, 1D std::vector of \
                 primitives/std::string, nested custom structs and [Inner; N] arrays \
                 are supported)",
                f.name, class_name, f.root_type
            )));
        }
    }
    Ok(())
}

/// ROOT class name of a nested struct descriptor (helper for the recursive
/// unroll, avoids the borrow of `nested` fields while calling
/// `make_struct_streamer_infos`).
fn ni_class(ni: &crate::rbytes::NestedStructInfo) -> &'static str {
    ni.class_name
}

/// Build a nested-struct `kObjectNode` sub-branch and recursively unroll its
/// fields (ROOT 6.40.06 `TBranchElement::Unroll` ELIDED model, probe-confirmed
/// against the ROOT-written reference `rootwrite.root`):
///
/// * the `kObjectNode` carries the PARENT class name (`fClassName` and
///   `fCheckSum`/`fClassVersion` are the parent struct's) — ROOT elides the
///   nested class: `clParent` is threaded unchanged into the recursive
///   `Unroll` call (`tree/tree/src/TBranchElement.cxx`, "Splitting a normal
///   class" branch);
/// * `fID` = the field index in the PARENT's `TStreamerInfo`,
///   `fStreamerType = 62` (`kAny`), `fSplitLevel = parent_level - 1`,
///   `fEntryOffsetLen = 1000`, no leaves of its own;
/// * inside the node EVERY field is unrolled into a leaf child with
///   `fSplitLevel = 0` (ROOT `Unroll` splitlevel 0), deeper nested structs
///   being ELIDED into the same children ([`unroll_group_fields`]).
///
/// `child_name` is the `kObjectNode`'s own branch name; the unroll names the
/// sub-branches relative to it (`<child_name>.<field>`), reproducing ROOT's
/// dot-prefixed full-path convention at every depth.
fn build_kobject_node<'a>(
    child_name: &str,
    idx: usize,
    ni: &crate::rbytes::NestedStructInfo,
    ctx: &SplitCtx<'_>,
    prep: &mut SplitPreparation,
    children: &mut Vec<SplitChild<'a>>,
    parent_level: i32,
) -> crate::Result<()> {
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    ctbranch.split_level = parent_level - 1;
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = child_name.to_string();

    // The nested struct's `TStreamerInfo` records are registered with the
    // tree (the top-level registration already collected every nested level,
    // this is idempotent); the `kObjectNode` itself carries the PARENT
    // class's checksum/class version (ROOT `Unroll` elides the nested class:
    // probe `evt_s99.primary` chksum = NestedEvt's, not Hit's).
    let nested_infos =
        crate::rdict::streamers::make_struct_streamer_infos(ni.class_name, ni.fields)
            .map_err(|e| crate::Error::Format(e.to_string()))?;
    for si in &nested_infos.1 {
        prep.add_streamer(si.clone());
    }
    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(2); // kObjectNode
    cbranch.set_split_streamer_meta(idx as i32, 62); // kAny
    cbranch.set_parent_class_name(class_name);
    cbranch.set_class_metadata(chksum, clsver);

    // Unroll the nested struct's fields into the `kObjectNode`'s children
    // (elided model: deeper nested structs unroll directly, see
    // `unroll_group_fields`). The fields are validated recursively first (a
    // `Vec<Inner>` at any depth is split into a `kSTLNode` + `kSTLMemberNode`
    // hierarchy by `unroll_group_fields`, Lot 7c-2). The unroll names the
    // sub-branches relative to the `kObjectNode`'s OWN name (`child_name`),
    // so ROOT's dot-prefixed full-path convention (`evt_dot.primary.det`) is
    // reproduced at every depth.
    let mut sub: Vec<SplitChild<'a>> = Vec::with_capacity(ni.fields.len());
    let kobj_ctx = SplitCtx {
        class_name,
        chksum,
        clsver,
        child_level: parent_level - 1,
        // Inside a `kObjectNode` the unroll names the sub-branches relative
        // to the node's OWN name (ROOT dot-prefixed full-path convention).
        dot_prefix: child_name,
    };
    unroll_group_fields(
        ni.fields,
        &StreamedSplitCtx {
            ctx: &kobj_ctx,
            streamer: &nested_infos.0,
        },
        ni.class_name,
        // The children of a `kObjectNode` carry the kObjectNode's OWN
        // element class as `fParentName` at every depth (ROOT reference
        // `rootwrite.root`: `mid.mid_id` parentname=Mid7c, the elided
        // `mid.inner.*` parentname=Mid7c too).
        ni.class_name,
        &[idx],
        prep,
        &mut sub,
    )?;

    children.push(SplitChild::Group {
        branch: Box::new(Branch::Element(cbranch)),
        children: sub.into_boxed_slice(),
    });
    Ok(())
}

/// Build the single unsplit leaf `TBranchElement` carrying a whole nested
/// struct as one class-buffer frame per entry (probe `evt_s1.primary` and
/// the `mid`/`inner` leaves of a `kObjectNode`).
fn build_unsplit_struct_leaf<'a>(
    child_name: &str,
    f: &crate::rbytes::StructField,
    lctx: SplitLeafCtx<'_>,
    ctx: &SplitCtx<'_>,
    prep: &SplitPreparation,
) -> crate::Result<WBranch<'a>> {
    let idx = lctx.idx;
    let streamer = lctx.streamer;
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // ROOT `Unroll` propagation: the unsplit nested-struct leaf of a split
    // parent carries the parent's remaining level (`parent_level % 100`,
    // probe: `evt_s1.primary` sl = 0, `evt_s99.pair[2]` sl = 0; inside a
    // `kObjectNode` it is 0).
    ctbranch.split_level = child_level;
    ctbranch.entry_offset_len = 1000;
    ctbranch.named.title = child_name.to_string();

    // The streamer element type of the nested field (`kAny` = 62 for a
    // plain nested struct, `kOffsetL + kAny` = 82 for `[Inner; N]`).
    let stype = match field_streamer_type(streamer, idx) {
        Some(stype) => stype,
        None => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: field '{}' of struct '{}' has no \
                 resolvable streamer element type",
                f.name, class_name
            )));
        }
    };

    // One placeholder leaf (`fLen = 1` / `fLenType = 0` / `fID` = field
    // index / `fLeafType` = the branch streamer type, probe).
    let tleaf = TLeaf::default()
        .with_name(child_name.to_string())
        .with_title(child_leaf_title(child_name, f))
        .with_len(1)
        .with_etype(0);
    let mut leaf = Leaf::Element(LeafElement::new(tleaf));
    match &mut leaf {
        Leaf::Element(le) => {
            le.set_id(idx as i32);
            le.set_ltype(stype);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the nested \
                 struct leaf of '{}'",
                child_name
            )));
        }
    }
    ctbranch.leaves.push(leaf);

    // The nested struct's own `TStreamerInfo` is registered by the caller
    // (the top-level `make_all_streamer_infos_for_marshaler_type` already
    // collected every nested level); the unsplit leaf branch carries the
    // OWNING struct's checksum/class version and `fParentName` (ROOT
    // `TBranchElement` sub-branch: `fBranchClass` = the class whose element
    // this branch is, probe `evt_s1.primary` class = NestedEvt).
    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(0);
    cbranch.set_split_streamer_meta(idx as i32, stype);
    cbranch.set_parent_class_name(class_name);
    cbranch.set_class_metadata(chksum, clsver);

    Ok(WBranch::new_split_child(Branch::Element(cbranch)))
}

/// Build a plain leaf child `TBranchElement` (primitive scalar, `String`,
/// 1D `Vec<T>`-primitive, `[T; N]`-primitive or `[Inner; N]` field): the Lot
/// 7a/7b construction, kept in one helper so the recursive builder and the
/// top level share the exact metadata (probe-confirmed).
fn build_leaf_child<'a>(
    child_name: &str,
    f: &crate::rbytes::StructField,
    lctx: SplitLeafCtx<'_>,
    stype: i32,
    parent_class: &str,
    ctx: &SplitCtx<'_>,
    prep: &SplitPreparation,
) -> crate::Result<WBranch<'a>> {
    let idx = lctx.idx;
    let class_name = ctx.class_name;
    let chksum = ctx.chksum;
    let clsver = ctx.clsver;
    let child_level = ctx.child_level;
    let mut ctbranch = TBranch::new(child_name.to_string());
    ctbranch.iobits = prep.iobits;
    ctbranch.basket_size = clamp_basket_size(prep.basket_size);
    ctbranch.max_baskets = DEFAULT_MAX_BASKETS;
    ctbranch.basket_entry.push(0);
    // ROOT `Unroll` propagation: a leaf child of a split parent carries the
    // parent's remaining split level (`parent_level % 100`, probe:
    // `evt_s99.id` sl = 98 at parent 99); inside a `kObjectNode`
    // (`parent_level = 0`) it is 0.
    ctbranch.split_level = child_level;
    ctbranch.named.title = child_name.to_string();

    // Child leaf: ROOT strips the `[N]` array dimension from the branch
    // name for the leaf name and keeps the full branch name as the leaf
    // title (probe: `CLEAF name='pos' title='pos[3]'`).
    let len = match f.array_len {
        Some(n) => n as i32,
        None => 1,
    };
    let unsigned = is_unsigned_root_type(f.root_type);
    let leaf_name = match child_name.find('[') {
        Some(pos) => &child_name[..pos],
        None => child_name,
    };

    // Lot 7b/7c-1: an STL field (`String`, `Vec<T>`), a nested-struct
    // field or a `[Inner; N]` field is variable-length: the branch
    // `fEntryOffsetLen` is the tree default (1000, ROOT
    // `TBranchElement::Init` for `fStreamerType > kFloat16`), the child
    // leaf carries `fLenType = 0` and `fType` = the branch streamer type
    // code (`new TLeafElement(this, name, fID, fStreamerType)`), `fLen = 1`
    // (`[Inner; N]`: `fLen = N`), `fIsUnsigned = false`. A primitive child
    // keeps `fEntryOffsetLen = 0` and the element-size etype.
    let is_stl = f.vec.is_some()
        || f.root_type == "string"
        || f.root_type == "std::string"
        || f.nested.is_some();
    if is_stl {
        ctbranch.entry_offset_len = 1000;
    }
    let tleaf = TLeaf::default()
        .with_name(leaf_name.to_string())
        .with_title(child_leaf_title(child_name, f))
        .with_len(len)
        .with_etype(if is_stl {
            0
        } else {
            field_element_size(f.root_type)
        })
        .with_unsigned(unsigned && !is_stl);
    let mut leaf = Leaf::Element(LeafElement::new(tleaf));
    match &mut leaf {
        Leaf::Element(le) => {
            le.set_id(idx as i32);
            le.set_ltype(stype);
        }
        _ => {
            return Err(crate::Error::Format(format!(
                "WriterTree::new_branch_with_split: internal error building the child \
                 leaf of '{}'",
                child_name
            )));
        }
    }
    ctbranch.leaves.push(leaf);

    let mut cbranch = TBranchElement::new(class_name.to_string(), ctbranch);
    cbranch.set_branch_element_type(0);
    cbranch.set_parent_class_name(parent_class);
    cbranch.set_class_metadata(chksum, clsver);
    cbranch.set_split_streamer_meta(idx as i32, stype);

    Ok(WBranch::new_split_child(Branch::Element(cbranch)))
}

/// Whether a ROOT C++ type name denotes an unsigned builtin (the leaf carries
/// the `fIsUnsigned` flag, probe: `mask` ushort -> `unsigned=1`).
fn is_unsigned_root_type(root_type: &str) -> bool {
    matches!(
        root_type,
        "uint8_t"
            | "uint16_t"
            | "unsigned char"
            | "uint32_t"
            | "unsigned int"
            | "uint64_t"
            | "UChar_t"
            | "UShort_t"
            | "UInt_t"
            | "ULong64_t"
    )
}

/// Element size in bytes of a ROOT C++ builtin type, stored in the leaf
/// `fLenType` field (`TLeaf::fLenType`; the leaf `fType` carries the
/// `TBranchElement::fStreamerType` streamer element type code instead, see
/// `WSplitBranch::new`).
fn field_element_size(root_type: &str) -> i32 {
    match crate::rdict::streamers::basic_type_info(root_type) {
        Some((_, size)) => size,
        None => 0,
    }
}

/// `TLeaf` title of a split child leaf: exactly the child branch name (probe:
/// `CLEAF name='pos' title='pos[3]'`, `CLEAF name='id' title='id'`) — the
/// `[N]` array dimension is already part of the child branch name.
fn child_leaf_title(child_name: &str, _f: &crate::rbytes::StructField) -> String {
    child_name.to_string()
}

/// Resolve the `TBranchElement::fStreamerType` of a split child branch from
/// the streamer element at index `idx` of the struct's `TStreamerInfo`:
/// ROOT writes `TStreamerElement::GetType()` (the element `fType` code, e.g.
/// 3 `kInt`, 5 `kFloat`, 25 `kOffsetL + kFloat` for `float[N]`). STL fields
/// resolve to 300 (`kSTL`): `TStreamerSTL` elements and `TStreamerSTLstring`
/// elements (whose constructor sets `fType = kSTL`, Lot 7b probe) both carry
/// 300, matching the probe's `streamertype=300` on every STL child branch.
fn field_streamer_type(streamer: &crate::rdict::StreamerInfo, idx: usize) -> Option<i32> {
    let element = streamer.element_by_id(idx)?;
    Some(element.element().etype().to_i32())
}

/// Raw memory address key of a leaf object, matching the `RefKey::Ptr` used
/// by `WriterTree::marshal` and `TBranch::marshal` when serializing it.
pub(crate) fn leaf_ptr(leaf: &Leaf) -> usize {
    std::ptr::from_ref(leaf) as usize
}

/// The `RefKey` a leaf is serialized under when building the `TTree::fLeaves`
/// array and the `TBranch::fLeaves` arrays: the raw address key, matching the
/// `RefKey::Ptr` `TBranch::marshal` and `WriterTree::marshal` use. Both walk
/// the SAME post-`attach_children` clone objects, so the addresses agree and
/// the `refs_p` reference table deduplicates the tree-level entries against
/// the branch-level ones (Lot 7c-2: the `kSTLNode` count leaf is serialized
/// inline in the kSTLNode's own `fLeaves`, no synthetic key needed).
fn leaf_key(leaf: &Leaf) -> RefKey {
    RefKey::Ptr(leaf_ptr(leaf))
}

/// The fully-validated, fully-built child hierarchy of a split branch,
/// WITHOUT its per-entry iterator (Lot 7c-3).
///
/// Produced by
/// [`WSplitBranch::prepare_split_branch`](crate::rtree::branch::wbranch::WSplitBranch::prepare_split_branch),
/// which mutates nothing on the tree and never consumes the iterator;
/// completed into a [`WSplitBranch`] by [`WSplitBranch::from_prepared`] once
/// the iterator is available. This split lets [`WriterTree::new_branch`]
/// attempt the split build and fall back to the unsplit writer on `Err`
/// without a panicking dispatch and without a double iterator consumption,
/// and it carries the [`SplitPreparation`] streamer buffer so the tree only
/// receives the `TStreamerInfo` records of a FULLY successful build.
pub(crate) struct PreparedSplitBranch<'a> {
    /// Parent split branch (`Branch::Element`), children already attached as
    /// clones (exactly the state [`WSplitBranch::from_prepared`] boxes).
    pub(crate) branch: Branch,
    /// The live child branches of the parent, in field order.
    pub(crate) children: Vec<SplitChild<'a>>,
    /// ROOT class name of the split struct.
    pub(crate) class_name: String,
    /// `fSplitLevel` of the parent branch.
    pub(crate) split_level: i32,
    /// Tree name baked into every child basket key.
    pub(crate) tree_name: String,
    /// `TStreamerInfo` records collected during the build (buffered, NOT yet
    /// registered on the tree; applied by
    /// [`WriterTree::register_split_streamers`] on success only).
    streamers: Vec<crate::rdict::StreamerInfo>,
}

impl PreparedSplitBranch<'_> {
    /// Drain the buffered `TStreamerInfo` records (Lot 7c-3) so the caller
    /// ([`WriterTree::new_branch`]) can register them on the tree BEFORE
    /// moving this value into [`WSplitBranch::from_prepared`] (which does not
    /// carry the buffer over to the writer).
    pub(crate) fn take_streamers(&mut self) -> Vec<crate::rdict::StreamerInfo> {
        std::mem::take(&mut self.streamers)
    }
}

impl<'a> WSplitBranch<'a> {
    /// Build a [`PreparedSplitBranch`] for the custom struct `U`: the full
    /// split validation plus the construction of the whole child branch
    /// hierarchy, WITHOUT touching the tree and WITHOUT consuming the
    /// iterator (Lot 7c-3).
    ///
    /// This is the fallible half of [`WSplitBranch::new`], factored out so
    /// [`WriterTree::new_branch`] can attempt the split build and fall back
    /// to the unsplit writer when it returns `Err` (a primitive, `String`,
    /// `Vec<T>`, `[T; N]` or a struct carrying a field ROOT cannot split),
    /// without a panicking dispatch and without the failed attempt leaving
    /// streamer records behind: every `TStreamerInfo` the build collects is
    /// buffered in the [`SplitPreparation`] carried by the prepared branch
    /// and only applied to the tree (by
    /// [`WriterTree::register_split_streamers`]) once the build fully
    /// succeeded.
    ///
    /// Returns `Err(crate::Error::Format(_))` (never panics) for a non-struct
    /// type or for a struct carrying any field kind the split writer does
    /// not support.
    pub(crate) fn prepare_split_branch<U>(
        name: &str,
        tree: &mut WriterTree<'a>,
        split_level: i32,
    ) -> crate::Result<PreparedSplitBranch<'a>>
    where
        U: Marshaler + 'a,
    {
        let kind = U::kind();
        let fields = match &kind {
            MarshallerKind::Struct { fields } => fields,
            _ => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: type '{}' is not a flat custom struct; \
                     split writing requires a struct of primitive scalars, 1D fixed-size \
                     arrays of primitives, std::string and 1D std::vector of \
                     primitives/std::string",
                    std::any::type_name::<U>()
                )));
            }
        };

        // Split-struct validation (Lot 7b/7c-1/7c-2): every field must be a
        // primitive scalar, a 1D fixed-size array of primitives, a
        // `std::string`, a 1D `std::vector` of primitives / `std::string`, a
        // nested custom struct (Lot 7c-1: split into a `kObjectNode`
        // sub-hierarchy when the remaining split level exceeds 1, single
        // unsplit leaf otherwise), a `[Inner; N]` fixed array of a nested
        // struct (single unsplit leaf at any split level) or a `Vec<Inner>`
        // of nested structs (Lot 7c-2: split into a `kSTLNode` +
        // `kSTLMemberNode` hierarchy at a remaining level `>= 2`, single
        // unsplit leaf at level 1).
        //
        // A `Vec<Inner>` element struct whose own fields ROOT cannot split
        // inside a member node (nested struct, `[Sub; N]` of structs, `Vec<T>`)
        // is rejected by `validate_stl_element_fields` when the hierarchy is
        // built, NOT here, so this loop only rejects the genuinely
        // unsupported shapes.
        for f in fields {
            if let Some(ve) = &f.vec {
                // A 1D `Vec<T>` of primitives / `std::string` is a plain
                // variable-length leaf child (Lot 7b). A `Vec<Inner>` of
                // nested structs carries BOTH the `vec` collection descriptor
                // and the `nested` struct descriptor (the derive emits both;
                // the streamer builder dispatches on the `vec` arm) and is
                // split by `build_stl_vec_child` (Lot 7c-2).
                let is_vec_of_nested_structs = ve.inner_class_name.is_some() && f.nested.is_some();
                if !is_vec_of_nested_structs && f.nested.is_some() {
                    // A `Vec<T>` field with a `nested` descriptor but WITHOUT
                    // `inner_class_name` is a malformed manual descriptor
                    // (no element class to split into columns): reject it.
                    return Err(crate::Error::Format(format!(
                        "WriterTree::new_branch_with_split: field '{}' of struct '{}' carries \
                         both a vector and a nested struct descriptor without an element class \
                         name, which split writing does not support",
                        f.name,
                        std::any::type_name::<U>()
                    )));
                }
            } else if f.nested.is_none()
                && f.root_type != "string"
                && crate::rdict::streamers::basic_type_info(f.root_type).is_none()
            {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: field '{}' of struct '{}' has \
                     unsupported type '{}' for split writing (only primitive scalars, 1D \
                     fixed-size arrays of primitives, std::string, 1D std::vector of \
                     primitives/std::string, nested custom structs and [Inner; N] arrays \
                     are supported)",
                    f.name,
                    std::any::type_name::<U>(),
                    f.root_type
                )));
            }
        }

        // `U::class_name()` returns an owned `String` (derive generates
        // `String::from(...)`); the `TBranchElement` constructors take owned
        // names, so keep the local owned and clone where a second copy is
        // needed (child `fParentName`).
        let class_name = U::class_name();

        // Streamer infos of the struct (a flat struct has no nested levels by
        // construction of the validation above, so this is the root record
        // only). The parent branch carries its checksum/class version.
        let all = make_all_streamer_infos_for_marshaler_type::<U>()
            .map_err(|e| crate::Error::Format(e.to_string()))?;
        let streamer = all[0].clone();
        // Buffer the streamer infos in the build context instead of pushing
        // them straight into the tree: a later build step may still fail
        // (the split `Vec<Inner>` element / nested struct validations), and
        // the tree must stay untouched so a `new_branch` fallback does not
        // double-register them (Lot 7c-3).
        let mut prep = SplitPreparation::new(tree);
        for si in &all {
            prep.add_streamer(si.clone());
        }
        let (chksum, clsver) = (streamer.chksum(), streamer.clsver());

        // --- parent split branch -------------------------------------------
        let mut ptbranch = TBranch::new(name.to_string());
        ptbranch.iobits = prep.iobits;
        ptbranch.basket_size = prep.basket_size;
        ptbranch.max_baskets = DEFAULT_MAX_BASKETS;
        // ROOT's split parent never fills its own basket: `fWriteBasket`
        // stays 0 and `fBasketEntry` holds a single entry (0).
        ptbranch.basket_entry.push(0);
        ptbranch.split_level = split_level;
        ptbranch.entry_offset_len = 1000;
        ptbranch.named.title = name.to_string();

        // Placeholder parent leaf: ROOT writes one leaf named after the
        // parent branch itself (`fLen = 1`, `fLenType = 0`, `fID = -2`,
        // `fLeafType = -1`, probe `LEAF name='evt' ... id=-2 leaf_type=-1`).
        // Build it directly (instead of `Leaf::new::<U>`, which stamps the
        // whole-struct `sizeof` into `fLenType`) with the probe's exact
        // placeholder metadata.
        let mut parent_leaf = Leaf::Element(LeafElement::new(
            TLeaf::default()
                .with_name(name.to_string())
                .with_title(name.to_string())
                .with_len(1)
                .with_etype(0),
        ));
        match &mut parent_leaf {
            Leaf::Element(le) => {
                le.set_id(-2);
                le.set_ltype(-1);
            }
            _ => {
                return Err(crate::Error::Format(format!(
                    "WriterTree::new_branch_with_split: internal error building the parent \
                     placeholder leaf of '{}'",
                    name
                )));
            }
        }
        ptbranch.leaves.push(parent_leaf);

        let mut branch = TBranchElement::new(class_name.clone(), ptbranch);
        // Probe: parent `fType = 0`, `fStreamerType = -1`, `fID = -2`.
        branch.set_branch_element_type(0);
        branch.set_split_streamer_meta(-2, -1);
        branch.set_parent_class_name("");
        branch.set_class_metadata(chksum, clsver as i16);
        // The split parent is a top-level tree entry.
        branch.set_is_top_level(Some(true));

        // --- child branches, one per field ---------------------------------
        // ROOT `Unroll` naming (probe-confirmed): a parent name without a
        // trailing dot yields bare child names (`"evt"` -> `"id"`, `"pos[3]"`),
        // a parent name ending with a dot yields `<parent>.<field>`.
        let mut children: Vec<SplitChild<'a>> = Vec::with_capacity(fields.len());
        let dot_prefix = if name.ends_with('.') {
            name.trim_end_matches('.').to_string()
        } else {
            String::new()
        };
        build_split_children(
            fields,
            &streamer,
            &SplitCtx {
                class_name: &class_name,
                chksum,
                clsver: clsver as i16,
                // ROOT `Unroll` splitlevel propagation (probe-confirmed,
                // ROOT 6.40.06 `TBranchElement::Unroll`): a direct child of
                // a split parent carries `parent_level - 1` (probe:
                // `evt_s99.id` sl = 98 at parent 99, `evt_s1.id` sl = 0 at
                // parent 1).
                child_level: if split_level > 0 { split_level - 1 } else { 0 },
                dot_prefix: &dot_prefix,
            },
            &mut prep,
            &mut children,
            split_level,
        )?;

        // Attach the child branches to the parent `fBranches` right away, as
        // clones: the clones carry the metadata (and the leaves) the parent
        // serializes, and the tree's `fLeaves` array references THE SAME
        // clone leaf objects by `RefKey::Ptr` (see `child_leaf_addresses`),
        // so ROOT's reference table deduplicates them into one leaf per
        // field.
        let attached: Vec<Branch> = children.iter().map(split_child_branch).collect();
        let mut branch = Branch::Element(branch);
        branch.set_branches(attached);

        Ok(PreparedSplitBranch {
            branch,
            children,
            class_name,
            split_level,
            tree_name: prep.tree_name,
            streamers: prep.streamers,
        })
    }
}
