// Fallible half of the split branch build (Lot 7c-3): the
// `PreparedSplitBranch` build context and
// `WSplitBranch::prepare_split_branch`, which validate the struct and
// build the whole child branch hierarchy without touching the tree and
// without consuming the iterator.
//
// Pure code motion out of the former `split_prepare.rs` (same crate
// paths, same items, same visibility).

use super::super::WSplitBranch;
use super::build::build_split_children;
use super::types::{SplitChild, SplitCtx, SplitPreparation, split_child_branch};
use crate::rbytes::MarshallerKind;
use crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type;
use crate::rtree::branch::tbranch::DEFAULT_MAX_BASKETS;
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, LeafElement, TLeaf};
use crate::rtree::tree::WriterTree;
use crate::{Branch, Marshaler};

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
