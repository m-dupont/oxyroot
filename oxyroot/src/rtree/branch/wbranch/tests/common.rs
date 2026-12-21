// Shared probe fixtures for the `wbranch` tests (pure code motion).

use crate::Marshaler;
use crate::root::traits::Named;
use crate::rtree::branch::wbranch::WSplitBranch;
use crate::rtree::branch::wbranch::split_prepare::*;
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::WriterTree;

// -----------------------------------------------------------------------
// Lot 7b: split writing of `String` / 1D `Vec<T>` fields
// -----------------------------------------------------------------------

/// The derive-generated `Marshaler` impl references `oxyroot::…` paths;
/// alias the crate to itself so the derive output resolves inside the
/// oxyroot crate itself.
#[cfg(feature = "derive")]
use crate as oxyroot;

/// Probe-mirror struct of the ROOT 6.40.06 `SplitStlEvt` probe: a
/// primitive scalar, a `std::string`, and `std::vector<T>` members of
/// three different element kinds (integer, double, bool) plus a vector
/// of strings — every field kind Lot 7b supports as a split child.
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "SplitStlEvt")]
pub(super) struct SplitStlEvt {
    pub(super) id: i32,
    pub(super) label: String,
    pub(super) counts: Vec<i32>,
    pub(super) weights: Vec<f64>,
    pub(super) flags: Vec<bool>,
    pub(super) tags: Vec<String>,
}

/// Build the split writer for `SplitStlEvt` named `name` (no entries, no
/// write). The tree must be kept alive for the writer to be usable.
#[cfg(feature = "derive")]
pub(super) fn make_split_stl<'a>(name: &str) -> (WriterTree<'a>, WSplitBranch<'a>) {
    let mut tree = WriterTree::new("t");
    let split = WSplitBranch::new::<SplitStlEvt>(name, std::iter::empty(), &mut tree, 1)
        .expect("split branch must accept String / Vec<T> fields");
    (tree, split)
}

// -----------------------------------------------------------------------
// Lot 7c-1: recursive split writing of nested custom structs and
// `[Inner; N]` fixed arrays (ROOT 6.40.06 probe-derived metadata)
// -----------------------------------------------------------------------

/// Probe-mirror innermost struct of the ROOT 6.40.06 `NestedEvt` probe:
/// `Hit { int det; float edep; string tag }`.
#[cfg(feature = "derive")]
#[derive(Marshaler, Clone)]
#[oxyroot(class_name = "Hit")]
pub(super) struct ProbeHit {
    pub(super) det: i32,
    pub(super) edep: f32,
    pub(super) tag: String,
}

/// Probe-mirror middle struct: `Mid { int mid_id; Hit inner }`.
#[cfg(feature = "derive")]
#[derive(Marshaler, Clone)]
#[oxyroot(class_name = "Mid")]
pub(super) struct ProbeMid {
    pub(super) mid_id: i32,
    pub(super) inner: ProbeHit,
}

/// Probe-mirror top struct: `NestedEvt { int id; Hit primary; Mid mid;
/// Hit pair[2] }` — a nested struct, a deeper nested struct and a
/// `[Inner; 2]` fixed array.
#[cfg(feature = "derive")]
#[derive(Marshaler, Clone)]
#[oxyroot(class_name = "NestedEvt")]
pub(super) struct ProbeNestedEvt {
    pub(super) id: i32,
    pub(super) primary: ProbeHit,
    pub(super) mid: ProbeMid,
    pub(super) pair: [ProbeHit; 2],
}

/// 3-level chain mirroring the deep probe: `Outer { int oid; Mid mid }`
/// where `Mid` itself carries a nested `Hit` (path depth 3).
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "Outer")]
pub(super) struct ProbeOuter {
    pub(super) oid: i32,
    pub(super) mid: ProbeMid,
}

/// Build the split writer for `U` named `name` at `split_level` (no
/// entries). The tree must be kept alive for the writer to be usable.
#[cfg(feature = "derive")]
pub(super) fn make_probe_split<'a, U>(
    name: &str,
    split_level: i32,
) -> (WriterTree<'a>, WSplitBranch<'a>)
where
    U: Marshaler + 'a,
{
    let mut tree = WriterTree::new("t");
    let split = WSplitBranch::new::<U>(name, std::iter::empty(), &mut tree, split_level)
        .expect("nested struct fields must be accepted");
    (tree, split)
}

/// The streamer infos of a type, indexed by class name (probe parity:
/// never hardcode checksums).
#[cfg(feature = "derive")]
pub(super) fn probe_streamers<T: Marshaler>() -> Vec<crate::rdict::StreamerInfo> {
    crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<T>()
        .expect("streamer infos")
}

// -----------------------------------------------------------------------
// Lot 7c-2: split `Vec<Inner>` (`kSTLNode` + `kSTLMemberNode`) metadata
// -----------------------------------------------------------------------

/// The element struct of the Lot 7c-2 probe: a primitive scalar, a
/// `float[2]` and a `std::string`. Field indices: `0 = det`, `1 = edep`,
/// `2 = pos`, `3 = tag`.
#[derive(Marshaler)]
#[cfg(feature = "derive")]
#[oxyroot(class_name = "Hit7c2")]
pub(super) struct Hit7c2 {
    pub(super) det: i32,
    pub(super) edep: f32,
    pub(super) pos: [f32; 2],
    pub(super) tag: String,
}

/// The nested holder of the Lot 7c-2 probe (`Mid` equivalent).
#[derive(Marshaler)]
#[cfg(feature = "derive")]
#[oxyroot(class_name = "Mid7c2")]
pub(super) struct Mid7c2 {
    pub(super) mid_id: i32,
    pub(super) sub_hits: Vec<Hit7c2>,
}

/// The top-level struct of the Lot 7c-2 probe (`VecEvt` equivalent).
#[derive(Marshaler)]
#[cfg(feature = "derive")]
#[oxyroot(class_name = "VecEvt7c2")]
pub(super) struct VecEvt7c2 {
    pub(super) id: i32,
    pub(super) hits: Vec<Hit7c2>,
    pub(super) mid: Mid7c2,
}

/// Assert the exact probe metadata of a leaf `TBranchElement` child.
/// `leaf` is `(name, stype, eol, fID, leaf_len, leaf_lentype, leaf_ltype,
/// chksum, clsver, spl)`: `spl` is the expected `fSplitLevel` —
/// `parent_level - 1` for a direct child of a split parent (probe
/// `evt_s99.id` = 98 at parent 99), 0 for a leaf inside a `kObjectNode`
/// and for `[Inner; N]` (ROOT `CannotSplit` never splits it).
#[cfg(feature = "derive")]
pub(super) fn assert_probe_leaf(
    child: &SplitChild<'_>,
    leaf: &(&str, i32, i32, i32, i32, i32, i32, i32, i16, i32),
) {
    let branch = child.branch();
    let te = match branch {
        crate::Branch::Element(te) => te,
        _ => panic!("child must be a TBranchElement"),
    };
    let (name, stype, eol, leaf_id, leaf_len, leaf_lentype, leaf_ltype, chksum, clsver, spl) =
        *leaf;
    assert_eq!(te.name(), name, "child name");
    assert_eq!(
        te.branch_element_type(),
        crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
        "child {} fType = 0 (kLeafNode)",
        name
    );
    assert_eq!(te.streamer_type(), stype, "child {} fStreamerType", name);
    assert_eq!(te.element_id(), leaf_id, "child {} fID", name);
    assert_eq!(te.branch.split_level, spl, "child {} fSplitLevel", name);
    assert_eq!(
        te.branch.entry_offset_len, eol,
        "child {} fEntryOffsetLen (probe: 1000 at construction, ROOT \
             shrinks to 4*fNevBuf at write time; the probe's 12 is the \
             write-time value of a 3-entry basket)",
        name
    );
    assert_eq!(te.chksum(), chksum, "child {} chksum", name);
    assert_eq!(te.clsver(), clsver, "child {} clsver", name);
    assert_eq!(te.branch.leaves.len(), 1, "child {} one leaf", name);
    let leaf = &te.branch.leaves[0];
    assert_eq!(leaf.len(), leaf_len, "child {} leaf fLen", name);
    assert_eq!(leaf.etype(), leaf_lentype, "child {} leaf fLenType", name);
    if let Leaf::Element(le) = leaf {
        assert_eq!(le.id(), leaf_id, "child {} leaf fID", name);
        assert_eq!(le.ltype(), leaf_ltype, "child {} leaf fType", name);
    } else {
        panic!("child {} leaf must be a TLeafElement", name);
    }
}
