// Split `Vec<Inner>` hierarchy probe tests.

use super::common::*;
use crate::Branch;
use crate::root::traits::Named;
use crate::rtree::branch::wbranch::split_prepare::*;
use crate::rtree::leaf::Leaf;

use crate::rtree::branch::wbranch::sync_stl_max_len;

/// A `Vec<Inner>` at `split_level >= 2` splits into a `kSTLNode` count
/// branch (`fType = 4`) plus one `kSTLMemberNode` column (`fType = 41`)
/// per splittable element field, with the exact ROOT 6.40.06 metadata of
/// the Lot 7c-2 ground truth: names, titles, `fID`, `fStreamerType`,
/// `fSplitLevel`, `fEntryOffsetLen` and the element class's checksum.
#[test]
#[cfg(feature = "derive")]
fn split_stl_vec_hierarchy_matches_the_ground_truth() {
    let (tree, mut split) = make_probe_split::<VecEvt7c2>("evt_s99", 99);
    split.attach_children();

    let all = probe_streamers::<VecEvt7c2>();
    let hit = all.iter().find(|s| s.name() == "Hit7c2").expect("Hit7c2");
    let mid = all.iter().find(|s| s.name() == "Mid7c2").expect("Mid7c2");

    // Field 1 is `hits`: a `SplitChild::StlVec` with 4 member columns.
    let stl = match &split.children()[1] {
        SplitChild::StlVec {
            path,
            count_branch,
            members,
            max_len,
        } => (path, count_branch, members, *max_len),
        other => panic!("field 'hits' must split into a StlVec, got {other:?}"),
    };
    let (path, count_branch, members, max_len) = stl;
    assert_eq!(path, &vec![1], "the StlVec addresses field 1");
    assert_eq!(max_len, 0, "max_len starts at 0 (no entry written yet)");

    // --- the `kSTLNode` count branch ----------------------------------
    let te = match count_branch.branch() {
        Branch::Element(te) => te,
        other => panic!("the kSTLNode must be a TBranchElement, got {other:?}"),
    };
    assert_eq!(te.name(), "hits", "kSTLNode name");
    assert_eq!(te.branch.named.title, "hits_", "kSTLNode title");
    assert_eq!(te.btype(), 4, "kSTLNode fType = 4");
    assert_eq!(te.streamer_type(), 300, "kSTLNode fStreamerType = 300");
    assert_eq!(te.element_id(), 1, "kSTLNode fID = field index");
    assert_eq!(te.branch.split_level, 98, "kSTLNode fSplitLevel = 98");
    assert_eq!(te.branch.entry_offset_len, 1000, "kSTLNode fEntryOffsetLen");
    assert_eq!(
        te.class_name(),
        "VecEvt7c2",
        "the kSTLNode carries the ENCLOSING struct"
    );
    assert_eq!(te.parent_name(), "VecEvt7c2", "kSTLNode fParentName");
    // The `kSTLNode` carries the ENCLOSING struct's checksum (ROOT
    // `Unroll`: the STL node belongs to the struct owning the field),
    // while the member columns carry the ELEMENT struct's.
    let vec_evt = all
        .iter()
        .find(|s| s.name() == "VecEvt7c2")
        .expect("VecEvt7c2");
    assert_eq!(
        te.chksum(),
        vec_evt.chksum() as i32,
        "kSTLNode fCheckSum = the enclosing struct"
    );
    assert_eq!(
        te.clsver(),
        vec_evt.clsver() as i16,
        "kSTLNode fClassVersion = the enclosing struct"
    );
    // One leaf `<name>_`, len 1, lentype 0, ltype 300.
    assert_eq!(te.branch.leaves.len(), 1, "the kSTLNode owns one leaf");
    let leaf = &te.branch.leaves[0];
    assert_eq!(leaf.name(), "hits_", "kSTLNode leaf name");
    assert_eq!(leaf.title(), "hits_", "kSTLNode leaf title");
    assert_eq!(leaf.len(), 1, "kSTLNode leaf fLen = 1");
    assert_eq!(leaf.etype(), 0, "kSTLNode leaf fLenType = 0");
    if let Leaf::Element(le) = leaf {
        assert_eq!(le.ltype(), 300, "kSTLNode leaf fType = 300");
        assert_eq!(le.id(), 1, "kSTLNode leaf fID = field index");
    } else {
        panic!("the kSTLNode leaf must be a TLeafElement");
    }

    // --- the `kSTLMemberNode` columns ---------------------------------
    // (field index, branch name, branch title, fStreamerType, leaf name,
    //  leaf title, leaf len, leaf len type)
    let expected: Vec<(usize, &str, i32, &str, &str, i32, i32)> = vec![
        (0, "hits.det", 3, "hits.det", "det[hits_]", 1, 4),
        (1, "hits.edep", 5, "hits.edep", "edep[hits_]", 1, 4),
        // `[T; N]`: the branch name carries `[N]`, the leaf name does NOT.
        (2, "hits.pos[2]", 25, "hits.pos", "pos[hits_]", 2, 4),
        (3, "hits.tag", 300, "hits.tag", "tag[hits_]", 1, 0),
    ];
    assert_eq!(
        members.len(),
        expected.len(),
        "one column per splittable element field"
    );
    for (m, exp) in members.iter().zip(expected.iter()) {
        let (idx, branch_name, stype, leaf_name, leaf_title, leaf_len, leaf_lentype) = *exp;
        let (m_idx, mbranch) = m;
        assert_eq!(*m_idx, idx, "column field index");
        let te = match mbranch.branch() {
            Branch::Element(te) => te,
            other => panic!("a member column must be a TBranchElement, got {other:?}"),
        };
        assert_eq!(te.name(), branch_name, "column name");
        assert_eq!(te.btype(), 41, "column {} fType = 41", branch_name);
        assert_eq!(
            te.streamer_type(),
            stype,
            "column {} fStreamerType",
            branch_name
        );
        assert_eq!(te.element_id(), idx as i32, "column {} fID", branch_name);
        assert_eq!(
            te.branch.split_level, 0,
            "column {} fSplitLevel = 0",
            branch_name
        );
        assert_eq!(
            te.branch.entry_offset_len, 1000,
            "column {} fEntryOffsetLen",
            branch_name
        );
        assert_eq!(
            te.class_name(),
            "Hit7c2",
            "column {} carries the ELEMENT struct",
            branch_name
        );
        assert_eq!(
            te.parent_name(),
            "Hit7c2",
            "column {} fParentName = the element struct",
            branch_name
        );
        assert_eq!(
            te.chksum(),
            hit.chksum() as i32,
            "column {} fCheckSum = the ELEMENT struct",
            branch_name
        );
        assert_eq!(
            te.branch.leaves.len(),
            1,
            "column {} owns one leaf",
            branch_name
        );
        let leaf = &te.branch.leaves[0];
        assert_eq!(leaf.name(), leaf_name, "column {} leaf name", branch_name);
        assert_eq!(
            leaf.title(),
            leaf_title,
            "column {} leaf title",
            branch_name
        );
        assert_eq!(leaf.len(), leaf_len, "column {} leaf fLen", branch_name);
        assert_eq!(
            leaf.etype(),
            leaf_lentype,
            "column {} leaf fLenType",
            branch_name
        );
        if let Leaf::Element(le) = leaf {
            assert_eq!(le.ltype(), stype, "column {} leaf fType", branch_name);
            assert_eq!(le.id(), idx as i32, "column {} leaf fID", branch_name);
        } else {
            panic!("column {} leaf must be a TLeafElement", branch_name);
        }
    }

    // The `mid.sub_hits` field (index 2 of `VecEvt7c2`) splits too, as a
    // `kObjectNode` group holding its own `StlVec`.
    let group = match &split.children()[2] {
        SplitChild::Group { children, .. } => children,
        other => panic!("field 'mid' must split into a kObjectNode group, got {other:?}"),
    };
    // Inside the `kObjectNode`: `mid_id` (a leaf) + `sub_hits` (a StlVec).
    assert_eq!(group.len(), 2, "mid_id + sub_hits");
    match &group[1] {
        SplitChild::StlVec {
            path,
            count_branch,
            members,
            ..
        } => {
            assert_eq!(path, &vec![2, 1], "the nested StlVec path is mid.sub_hits");
            let te = match count_branch.branch() {
                Branch::Element(te) => te,
                other => panic!("expected a TBranchElement, got {other:?}"),
            };
            assert_eq!(te.name(), "mid.sub_hits", "nested kSTLNode name");
            assert_eq!(
                te.branch.named.title, "mid.sub_hits_",
                "nested kSTLNode title"
            );
            assert_eq!(te.btype(), 4, "nested kSTLNode fType = 4");
            assert_eq!(te.element_id(), 1, "nested kSTLNode fID");
            assert_eq!(
                te.class_name(),
                "Mid7c2",
                "the nested kSTLNode carries Mid7c2"
            );
            assert_eq!(members.len(), 4, "4 member columns");
            // The first column is `mid.sub_hits.det`, titled `det[...]`.
            let (_, mbranch) = &members[0];
            let te = match mbranch.branch() {
                Branch::Element(te) => te,
                other => panic!("expected a TBranchElement, got {other:?}"),
            };
            assert_eq!(te.name(), "mid.sub_hits.det", "nested column name");
            assert_eq!(te.btype(), 41, "nested column fType = 41");
            let leaf = &te.branch.leaves[0];
            assert_eq!(
                leaf.title(),
                "det[mid.sub_hits_]",
                "nested column leaf title"
            );
            assert_eq!(leaf.etype(), 4, "nested column leaf fLenType");
        }
        other => panic!("mid.sub_hits must be a StlVec, got {other:?}"),
    }
    let _ = mid;

    // `TTree::fLeaves`: the top placeholder, then per field the STL leaf
    // immediately followed by its member leaves (the ground-truth order).
    let names: Vec<&str> = split
        .child_leaf_addresses()
        .iter()
        .map(|(l, _)| l.name())
        .collect();
    assert_eq!(
        names,
        vec![
            "evt_s99",          // top-level placeholder
            "id",               // primitive leaf
            "hits_",            // kSTLNode leaf
            "hits.det",         // member leaf
            "hits.edep",        // member leaf
            "hits.pos",         // member leaf (NO `[2]`)
            "hits.tag",         // member leaf
            "mid.mid_id",       // elided Mid leaf
            "mid.sub_hits_",    // nested kSTLNode leaf
            "mid.sub_hits.det", // nested member leaf
            "mid.sub_hits.edep",
            "mid.sub_hits.pos",
            "mid.sub_hits.tag",
        ],
        "fLeaves order: the STL leaf then its member leaves"
    );

    drop(tree);
    drop(split);
}

/// Lot 7c-2 trailing-dot naming: a parent named `"evt_dot."` produces
/// dotted child names, and a `Vec<Inner>` inside it keeps the dot-prefixed
/// STL / member naming (`evt_dot.hits`, leaf `evt_dot.hits_`, column
/// `evt_dot.hits.det` titled `det[evt_dot.hits_]`).
#[test]
#[cfg(feature = "derive")]
fn split_stl_vec_honours_the_trailing_dot_naming() {
    let (tree, mut split) = make_probe_split::<VecEvt7c2>("evt_dot.", 99);
    split.attach_children();

    let stl = match &split.children()[1] {
        SplitChild::StlVec {
            count_branch,
            members,
            ..
        } => (count_branch, members),
        other => panic!("field 'hits' must split into a StlVec, got {other:?}"),
    };
    let te = match stl.0.branch() {
        Branch::Element(te) => te,
        other => panic!("expected a TBranchElement, got {other:?}"),
    };
    assert_eq!(te.name(), "evt_dot.hits", "dotted kSTLNode name");
    assert_eq!(
        te.branch.named.title, "evt_dot.hits_",
        "dotted kSTLNode title"
    );
    assert_eq!(
        te.branch.leaves[0].name(),
        "evt_dot.hits_",
        "dotted kSTLNode leaf"
    );

    let (_, mbranch) = &stl.1[3];
    let te = match mbranch.branch() {
        Branch::Element(te) => te,
        other => panic!("expected a TBranchElement, got {other:?}"),
    };
    assert_eq!(te.name(), "evt_dot.hits.tag", "dotted column name");
    let leaf = &te.branch.leaves[0];
    assert_eq!(leaf.name(), "evt_dot.hits.tag", "dotted column leaf name");
    assert_eq!(
        leaf.title(),
        "tag[evt_dot.hits_]",
        "dotted column leaf title (bare field name, no [N])"
    );

    drop(tree);
    drop(split);
}

/// Lot 7c-2 `fMaximum` propagation: the maximum element count is synced to
/// the `fMaximum` of the `kSTLNode` AND of every `kSTLMemberNode` branch
/// on flush (ROOT bounds the container size its reader accepts by
/// `fMaximum`, and `TLeafElement::GetMaximum()` delegates to the branch).
#[test]
#[cfg(feature = "derive")]
fn split_stl_vec_syncs_the_maximum_on_flush() {
    let (tree, mut split) = make_probe_split::<VecEvt7c2>("evt_s99", 99);

    // Simulate the writer's `max_len` bookkeeping (the largest `vec.len()`
    // seen across the entries), then flush: every branch of the hierarchy
    // must report it through `set_maximum`.
    const MAX: i32 = 7;
    if let SplitChild::StlVec {
        count_branch,
        members,
        max_len,
        ..
    } = &mut split.children_mut()[1]
    {
        *max_len = MAX;
        sync_stl_max_len(count_branch, MAX).expect("sync the kSTLNode maximum");
        for (_, m) in members.iter_mut() {
            sync_stl_max_len(m, MAX).expect("sync the member column maximum");
        }
    } else {
        panic!("field 'hits' must split into a StlVec");
    }

    let stl_branch = split.children()[1].branch().clone();
    let te = match &stl_branch {
        Branch::Element(te) => te,
        other => panic!("expected a TBranchElement, got {other:?}"),
    };
    assert_eq!(te.maximum(), MAX, "the kSTLNode fMaximum is synced");
    for child in stl_branch.branches() {
        let te = match child {
            Branch::Element(te) => te,
            other => panic!("expected a TBranchElement, got {other:?}"),
        };
        assert_eq!(te.maximum(), MAX, "column {} fMaximum is synced", te.name());
    }

    drop(tree);
    drop(split);
}
