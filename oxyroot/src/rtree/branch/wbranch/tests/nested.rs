// Nested-struct split hierarchy probe and round-trip tests.

use super::common::*;
use crate::root::traits::Named;
use crate::rtree::branch::wbranch::split_prepare::*;

use crate::rtree::branch::wbranch::split_prepare::leaf_ptr;

/// `split_level = 1` probe parity (ROOT 6.40.06 `evt_s1`): the nested
/// struct fields (`primary`, `mid`) and the `[Inner; 2]` array (`pair`)
/// are each a SINGLE unsplit leaf `TBranchElement`
/// (`fType = 0`, `fSplitLevel = 0`, `fEntryOffsetLen = 1000` at
/// construction, one placeholder leaf `fLen = 1` / `fLenType = 0` /
/// `fID` = field index / `fLeafType` = branch streamer type), the
/// primitive `id` keeps `fEntryOffsetLen = 0`, and every leaf branch
/// carries the TOP struct's checksum/class version (probe: the leaf
/// chksum is the owning struct's, not the nested struct's).
#[test]
#[cfg(feature = "derive")]
fn split_nested_splitlevel1_matches_probe() {
    let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt", 1);

    let top = probe_streamers::<ProbeNestedEvt>()[0].clone();
    let (top_chksum, top_clsver) = (top.chksum() as i32, top.clsver() as i16);

    assert_eq!(split.children().len(), 4, "one child per field");

    // id (primitive leaf)
    assert_probe_leaf(
        &split.children()[0],
        &(
            "id", 3, // kInt
            0, // eol
            0, // fID
            1, // leaf len
            4, // leaf lentype (element size)
            3, // leaf fType
            top_chksum, top_clsver, 0,
        ),
    );
    // primary (unsplit Inner leaf, streamer type 62 kAny)
    assert_probe_leaf(
        &split.children()[1],
        &("primary", 62, 1000, 1, 1, 0, 62, top_chksum, top_clsver, 0),
    );
    // mid (unsplit Mid leaf)
    assert_probe_leaf(
        &split.children()[2],
        &("mid", 62, 1000, 2, 1, 0, 62, top_chksum, top_clsver, 0),
    );
    // pair[2] ([Inner; 2] leaf, streamer type 82 = kOffsetL + kAny,
    // leaf fLen = 2)
    assert_probe_leaf(
        &split.children()[3],
        &("pair[2]", 82, 1000, 3, 2, 0, 82, top_chksum, top_clsver, 0),
    );

    drop(split);
    drop(tree);
}

/// `split_level = 99` probe parity (ROOT 6.40.06 `evt_s99`): the nested
/// struct fields (`primary`, `mid`) split into `kObjectNode` sub-branches
/// (`fType = 2`, `fStreamerType = 62`, `fSplitLevel = 98`,
/// `fEntryOffsetLen = 1000`, NO leaf of their own, NOT in
/// `TTree::fLeaves`), carrying the PARENT struct's checksum (elided),
/// with `fParentName` = the top class; inside each `kObjectNode` EVERY
/// field is a leaf `TBranchElement` with `fSplitLevel = 0` (ROOT
/// `Unroll` splitlevel 0); the primitive `id` stays a leaf with
/// `fSplitLevel = 98` (a direct child of the top parent keeps `SL - 1`);
/// `[Inner; 2]` stays an unsplit leaf at any split level.
#[test]
#[cfg(feature = "derive")]
fn split_nested_splitlevel99_matches_probe() {
    let (tree, mut split) = make_probe_split::<ProbeNestedEvt>("evt", 99);

    let all = probe_streamers::<ProbeNestedEvt>();
    let top = &all[0];
    let hit = all.iter().find(|s| s.name() == "Hit").expect("Hit record");
    let mid = all.iter().find(|s| s.name() == "Mid").expect("Mid record");

    // --- id: direct child of the top parent, fSplitLevel = 98 -------
    {
        let te = match split.children()[0].branch() {
            crate::Branch::Element(te) => te,
            _ => panic!("id must be a TBranchElement"),
        };
        assert_eq!(te.name(), "id");
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Leaf
        );
        assert_eq!(te.streamer_type(), 3);
        assert_eq!(te.element_id(), 0);
        assert_eq!(te.branch.split_level, 98, "id fSplitLevel = SL - 1");
        assert_eq!(te.branch.entry_offset_len, 0);
        assert_eq!(te.chksum(), top.chksum() as i32);
    }

    // --- primary / mid: kObjectNode sub-branches (ELIDED model: the
    // node carries the PARENT class name/checksum, ROOT `Unroll` elides
    // the nested class) -------------------------------
    for (child, fid) in [
        (&split.children()[1], 1usize),
        (&split.children()[2], 2usize),
    ] {
        let branch = child.branch();
        let te = match branch {
            crate::Branch::Element(te) => te,
            _ => panic!("nested field must be a TBranchElement"),
        };
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Object,
            "{} fType = 2 (kObjectNode)",
            te.name()
        );
        assert_eq!(te.streamer_type(), 62, "{} fStreamerType = kAny", te.name());
        assert_eq!(te.branch.split_level, 98, "{} fSplitLevel", te.name());
        assert_eq!(te.branch.entry_offset_len, 1000, "{} eol", te.name());
        assert_eq!(te.branch.leaves.len(), 0, "{} carries no leaf", te.name());
        assert_eq!(
            te.element_id(),
            fid as i32,
            "{} fID = field index in the parent streamer info",
            te.name()
        );
        assert_eq!(
            te.chksum(),
            top.chksum() as i32,
            "{} chksum = parent (elided)",
            te.name()
        );
        assert_eq!(
            te.clsver(),
            top.clsver() as i16,
            "{} clsver = parent (elided)",
            te.name()
        );
        assert_eq!(
            te.class_name(),
            "NestedEvt",
            "{} fClassName = parent (elided)",
            te.name()
        );
        assert_eq!(
            te.parent_name(),
            "NestedEvt",
            "{} fParentName = parent",
            te.name()
        );
        assert!(
            !te.is_top_level().unwrap_or(false),
            "{} not top level",
            te.name()
        );
    }

    // --- children of the primary kObjectNode (Hit leaves) ----------
    match &split.children()[1] {
        SplitChild::Group { children, .. } => {
            assert_eq!(children.len(), 3, "Hit has 3 fields");
            // det (primitive, eol 0), edep (primitive, eol 0), tag (String, eol 1000)
            let expected: [(&str, i32, i32, i32, i32, i32); 3] = [
                ("primary.det", 3, 0, 0, 4, 3),
                ("primary.edep", 5, 0, 1, 4, 5),
                ("primary.tag", 300, 1000, 2, 0, 300),
            ];
            for (child, (name, stype, eol, fid, lentype, ltype)) in
                children.iter().zip(expected.iter())
            {
                assert_probe_leaf(
                    child,
                    &(
                        *name,
                        *stype,
                        *eol,
                        *fid,
                        1,
                        *lentype,
                        *ltype,
                        hit.chksum() as i32,
                        hit.clsver() as i16,
                        0,
                    ),
                );
                let te = match child.branch() {
                    crate::Branch::Element(te) => te,
                    _ => panic!("leaf must be a TBranchElement"),
                };
                assert_eq!(te.parent_name(), "Hit", "{} fParentName", name);
            }
        }
        other => panic!(
            "primary must split into a kObjectNode group, got {:?}",
            other
        ),
    }

    // --- children of the mid kObjectNode (ELIDED model: `mid.mid_id`
    // is a Mid leaf; the nested `inner` struct is ELIDED into three Hit
    // leaf columns `mid.inner.det/edep/tag` carrying the Hit checksum
    // and the kObjectNode's OWN element class `Mid` as fParentName —
    // ROOT reference `rootwrite.root`: `mid.mid_id` parentname=Mid7c,
    // `mid.inner.*` parentname=Mid7c)
    match &split.children()[2] {
        SplitChild::Group { children, .. } => {
            assert_eq!(children.len(), 4, "Mid has 2 fields, inner unrolls to 3");
            // mid.mid_id (primitive)
            assert_probe_leaf(
                &children[0],
                &(
                    "mid.mid_id",
                    3,
                    0,
                    0,
                    1,
                    4,
                    3,
                    mid.chksum() as i32,
                    mid.clsver() as i16,
                    0,
                ),
            );
            let te = match children[0].branch() {
                crate::Branch::Element(te) => te,
                _ => panic!("leaf must be a TBranchElement"),
            };
            assert_eq!(te.parent_name(), "Mid");
            // mid.inner.*: elided Hit leaves (ROOT reference: class=Hit,
            // parentname=Mid — the kObjectNode's own element class,
            // chksum=Hit).
            let expected: [(&str, i32, i32, i32, i32, i32); 3] = [
                ("mid.inner.det", 3, 0, 0, 4, 3),
                ("mid.inner.edep", 5, 0, 1, 4, 5),
                ("mid.inner.tag", 300, 1000, 2, 0, 300),
            ];
            for (child, (name, stype, eol, fid, lentype, ltype)) in
                children[1..].iter().zip(expected.iter())
            {
                assert_probe_leaf(
                    child,
                    &(
                        *name,
                        *stype,
                        *eol,
                        *fid,
                        1,
                        *lentype,
                        *ltype,
                        hit.chksum() as i32,
                        hit.clsver() as i16,
                        0,
                    ),
                );
                let te = match child.branch() {
                    crate::Branch::Element(te) => te,
                    _ => panic!("leaf must be a TBranchElement"),
                };
                assert_eq!(te.parent_name(), "Mid", "{} fParentName", name);
            }
        }
        other => panic!("mid must split into a kObjectNode group, got {:?}", other),
    }

    // --- pair[2]: [Inner; 2] never splits ---------------------------
    assert_probe_leaf(
        &split.children()[3],
        &(
            "pair[2]",
            82,
            1000,
            3,
            2,
            0,
            82,
            top.chksum() as i32,
            top.clsver() as i16,
            0,
        ),
    );

    // --- TTree::fLeaves: top placeholder + terminal leaves only ----
    // (kObjectNodes contribute nothing; probe `rootwrite.root`: 10
    // unique leaves — 1 placeholder + `id` + Hit(3) + Mid(1) + elided
    // Hit(3) + pair = 10).
    // `attach_children` first: the `fLeaves` walk goes through the parent
    // `fBranches` attachment (the same clone objects the tree marshals
    // and `attach_children` refreshes at flush time), so the recursive
    // `kObjectNode` children must be attached for the walk to see them.
    split.attach_children();
    let leaves = split.child_leaf_addresses();
    let names: Vec<&str> = leaves.iter().map(|(l, _)| l.name()).collect();
    assert_eq!(
        names,
        vec![
            "evt",            // top-level placeholder
            "id",             // primitive leaf
            "primary.det",    // Hit leaf
            "primary.edep",   // Hit leaf
            "primary.tag",    // Hit leaf
            "mid.mid_id",     // Mid leaf
            "mid.inner.det",  // elided Hit leaf
            "mid.inner.edep", // elided Hit leaf
            "mid.inner.tag",  // elided Hit leaf
            "pair",           // [Inner; 2] leaf
        ],
        "fLeaves = top placeholder + terminal leaves only"
    );
    // The reference keys must match the leaf objects the child branches
    // serialize in their own `fLeaves` (every leaf carries its own
    // `RefKey::Ptr` address key; the Lot 7c-2 `kSTLNode` count leaf is
    // serialized inline in its branch's own `fLeaves` and carries a
    // `RefKey::Ptr` key like any other leaf).
    for (leaf, key) in leaves.iter() {
        match key {
            crate::rbytes::wbuffer::RefKey::Ptr(addr) => {
                assert_eq!(*addr, leaf_ptr(leaf), "leaf address is its own RefKey::Ptr");
            }
            other => panic!("non-Split-Vec<Inner> leaf must carry a Ptr key, got {other:?}"),
        }
    }

    drop(split);
    drop(tree);
}

/// 3-level chain probe parity (`Outer -> Mid -> Hit`, ELIDED model):
/// the nested fields split into `kObjectNode`s at `split_level > 1`;
/// inside a `kObjectNode` every field is a leaf with `fSplitLevel = 0`,
/// and the deeper `inner` struct is ELIDED into three Hit leaf columns
/// (`mid.inner.det/edep/tag`) carrying the Hit checksum and the
/// kObjectNode's OWN element class (`Mid`) as `fParentName` (ROOT
/// reference: `mid.mid_id` parentname=Mid, elided `mid.inner.*`
/// parentname=Mid).
#[test]
#[cfg(feature = "derive")]
fn split_nested_three_levels_matches_probe() {
    let (tree, mut split) = make_probe_split::<ProbeOuter>("out", 99);

    let all = probe_streamers::<ProbeOuter>();
    let top = &all[0];
    let mid = all.iter().find(|s| s.name() == "Mid").expect("Mid");
    let hit = all.iter().find(|s| s.name() == "Hit").expect("Hit");

    // oid: direct child leaf, fSplitLevel = 98.
    {
        let te = match split.children()[0].branch() {
            crate::Branch::Element(te) => te,
            _ => panic!("oid must be a TBranchElement"),
        };
        assert_eq!(te.name(), "oid");
        assert_eq!(te.streamer_type(), 3);
        assert_eq!(te.branch.split_level, 98);
        assert_eq!(te.branch.entry_offset_len, 0);
        assert_eq!(te.chksum(), top.chksum() as i32);
    }

    // mid: kObjectNode carrying the PARENT (Outer) checksum (elided).
    {
        let te = match split.children()[1].branch() {
            crate::Branch::Element(te) => te,
            _ => panic!("mid must be a TBranchElement"),
        };
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Object
        );
        assert_eq!(te.streamer_type(), 62);
        assert_eq!(te.branch.split_level, 98);
        assert_eq!(te.branch.entry_offset_len, 1000);
        assert_eq!(te.branch.leaves.len(), 0);
        assert_eq!(te.chksum(), top.chksum() as i32);
        assert_eq!(te.class_name(), "Outer");
        assert_eq!(te.parent_name(), "Outer");
    }

    // Children of the mid kObjectNode: mid_id (Mid leaf) and the
    // ELIDED inner struct (three Hit leaves, fParentName = Outer).
    match &split.children()[1] {
        SplitChild::Group { children, .. } => {
            assert_eq!(children.len(), 4);
            assert_probe_leaf(
                &children[0],
                &(
                    "mid.mid_id",
                    3,
                    0,
                    0,
                    1,
                    4,
                    3,
                    mid.chksum() as i32,
                    mid.clsver() as i16,
                    0,
                ),
            );
            let te = match children[0].branch() {
                crate::Branch::Element(te) => te,
                _ => panic!("leaf must be a TBranchElement"),
            };
            assert_eq!(te.parent_name(), "Mid");
            let expected: [(&str, i32, i32, i32, i32, i32); 3] = [
                ("mid.inner.det", 3, 0, 0, 4, 3),
                ("mid.inner.edep", 5, 0, 1, 4, 5),
                ("mid.inner.tag", 300, 1000, 2, 0, 300),
            ];
            for (child, (name, stype, eol, fid, lentype, ltype)) in
                children[1..].iter().zip(expected.iter())
            {
                assert_probe_leaf(
                    child,
                    &(
                        *name,
                        *stype,
                        *eol,
                        *fid,
                        1,
                        *lentype,
                        *ltype,
                        hit.chksum() as i32,
                        hit.clsver() as i16,
                        0,
                    ),
                );
                let te = match child.branch() {
                    crate::Branch::Element(te) => te,
                    _ => panic!("leaf must be a TBranchElement"),
                };
                assert_eq!(te.parent_name(), "Mid", "{} fParentName", name);
            }
        }
        _ => panic!("mid must split into a kObjectNode group"),
    }

    // fLeaves: top placeholder + oid + mid_id + elided Hit(3) (the
    // kObjectNode contributes nothing).
    // `attach_children` first (see `split_nested_splitlevel99_matches_probe`).
    split.attach_children();
    let names: Vec<&str> = split
        .child_leaf_addresses()
        .iter()
        .map(|(l, _)| l.name())
        .collect();
    assert_eq!(
        names,
        vec![
            "out",
            "oid",
            "mid.mid_id",
            "mid.inner.det",
            "mid.inner.edep",
            "mid.inner.tag"
        ]
    );

    drop(split);
    drop(tree);
}

/// Trailing-dot naming at every depth (probe `evt_dot.` / `edot.`):
/// every child name is prefixed `<parent>.` (dot-joined full paths),
/// including the leaves inside the `kObjectNode`s.
#[test]
#[cfg(feature = "derive")]
fn split_nested_trailing_dot_naming_matches_probe() {
    let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt_dot.", 99);

    let names: Vec<&str> = split.children().iter().map(|c| c.branch().name()).collect();
    assert_eq!(
        names,
        vec![
            "evt_dot.id",
            "evt_dot.primary",
            "evt_dot.mid",
            "evt_dot.pair[2]"
        ],
        "top-level children keep the <parent>.<field> convention"
    );

    // Children of the primary kObjectNode: dot-prefixed full paths.
    match &split.children()[1] {
        SplitChild::Group { children, .. } => {
            let names: Vec<&str> = children.iter().map(|c| c.branch().name()).collect();
            assert_eq!(
                names,
                vec![
                    "evt_dot.primary.det",
                    "evt_dot.primary.edep",
                    "evt_dot.primary.tag"
                ]
            );
        }
        _ => panic!("primary must split into a kObjectNode group"),
    }

    // Children of the mid kObjectNode (ELIDED: the inner struct unrolls
    // into dot-prefixed Hit leaf columns).
    match &split.children()[2] {
        SplitChild::Group { children, .. } => {
            let names: Vec<&str> = children.iter().map(|c| c.branch().name()).collect();
            assert_eq!(
                names,
                vec![
                    "evt_dot.mid.mid_id",
                    "evt_dot.mid.inner.det",
                    "evt_dot.mid.inner.edep",
                    "evt_dot.mid.inner.tag"
                ]
            );
        }
        _ => panic!("mid must split into a kObjectNode group"),
    }

    drop(split);
    drop(tree);
}

/// `split_level = 2` boundary (probe rule: a nested field splits into a
/// `kObjectNode` iff the parent's own split level > 1): at level 2 the
/// nested fields become `kObjectNode`s (children `fSplitLevel = 1`) and
/// their fields are leaves; at level 1 they stay single unsplit leaves.
#[test]
#[cfg(feature = "derive")]
fn split_nested_splitlevel2_boundary() {
    let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt", 2);
    match &split.children()[1] {
        SplitChild::Group { branch, .. } => {
            let te = match &**branch {
                crate::Branch::Element(te) => te,
                _ => panic!("kObjectNode must be a TBranchElement"),
            };
            assert_eq!(te.branch.split_level, 1, "kObjectNode fSplitLevel = P - 1");
        }
        other => panic!("nested field must split at split_level 2, got {:?}", other),
    }
    drop(split);
    drop(tree);

    let (tree, split) = make_probe_split::<ProbeNestedEvt>("evt", 1);
    match &split.children()[1] {
        SplitChild::Leaf { .. } => {}
        other => panic!(
            "nested field must stay a leaf at split_level 1, got {:?}",
            other
        ),
    }
    drop(split);
    drop(tree);
}
