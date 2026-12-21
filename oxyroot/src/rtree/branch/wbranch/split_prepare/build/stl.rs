// Split `std::vector<Inner>` hierarchy builders of the split (columnar)
// branch writer (Lot 7c-2): the `kSTLNode` count branch plus one
// `kSTLMemberNode` column branch per splittable element field, and the
// element-field validation helpers shared with the top-level unroll.
//
// Pure code motion out of the former `split_prepare.rs` (same crate
// paths, same items, same visibility).

use super::super::super::WBranch;
use super::super::types::{SplitChild, SplitCtx, SplitPreparation};
use super::leaf::{field_element_size, field_streamer_type};
use crate::Branch;
use crate::rbytes::wbuffer::RefKey;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, LeafElement, TLeaf};

/// Naming metadata of a split `Vec<Inner>` hierarchy (Lot 7c-2): the branch
/// name of the `kSTLNode`, the leaf name ROOT gives it (`"<name>_"`) and the
/// full field path of the `Vec<Inner>` relative to the TOP struct item.
pub(super) struct StlVecNames<'b> {
    /// Branch name of the `kSTLNode` (`"<stl>"`, dot-prefixed under a
    /// trailing-dot parent: `evt_dot.hits`, `mid.sub_hits`).
    pub(super) stl_name: &'b str,
    /// FULL field path of the `Vec<Inner>` relative to the TOP struct item.
    pub(super) path: Vec<usize>,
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
pub(super) fn build_stl_vec_child<'a>(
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
pub(super) fn validate_nested_fields(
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
