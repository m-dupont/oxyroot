// Leaf / `kObjectNode` child-branch builders of the split (columnar)
// branch writer and the shared metadata helpers: the nested-struct
// `kObjectNode` sub-branch, the single unsplit nested-struct leaf, the
// plain leaf child, the ROOT type / streamer-type metadata lookups and
// the leaf reference keys used by the serializer.
//
// Pure code motion out of the former `split_prepare.rs` (same crate
// paths, same items, same visibility).

use super::super::super::WBranch;
use super::super::types::{SplitChild, SplitCtx, SplitLeafCtx, SplitPreparation, StreamedSplitCtx};
use super::unroll::unroll_group_fields;
use crate::Branch;
use crate::rbytes::wbuffer::RefKey;
use crate::rtree::branch::tbranch::{DEFAULT_MAX_BASKETS, clamp_basket_size};
use crate::rtree::branch::{TBranch, TBranchElement};
use crate::rtree::leaf::{Leaf, LeafElement, TLeaf};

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
pub(super) fn build_kobject_node<'a>(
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
pub(super) fn build_unsplit_struct_leaf<'a>(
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
pub(super) fn build_leaf_child<'a>(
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
pub(super) fn field_element_size(root_type: &str) -> i32 {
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
pub(super) fn field_streamer_type(
    streamer: &crate::rdict::StreamerInfo,
    idx: usize,
) -> Option<i32> {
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
pub(crate) fn leaf_key(leaf: &Leaf) -> RefKey {
    RefKey::Ptr(leaf_ptr(leaf))
}
