use super::*;
#[cfg(test)]
use crate::rtree::branch::MIN_BASKET_SIZE;

/// A fresh `WriterTree` defaults to `DEFAULT_BASKET_SIZE`,
/// `with_basket_size` / `set_basket_size` update the default with
/// clamping, and `new_branch` vs `new_branch_with_basket_size` assign the
/// expected `basket_size` to each branch without mutating previously
/// created branches.
#[test]
fn writer_tree_basket_size_default_clamp_and_propagation() {
    // default
    let tree = WriterTree::new("t");
    assert_eq!(tree.basket_size(), DEFAULT_BASKET_SIZE);

    // builder style with clamping
    let tree = WriterTree::new("t").with_basket_size(256);
    assert_eq!(tree.basket_size(), 256);
    let tree = tree.with_basket_size(-5);
    assert_eq!(tree.basket_size(), MIN_BASKET_SIZE);

    // mutable setter with clamping
    let mut tree = WriterTree::new("t");
    tree.set_basket_size(512);
    assert_eq!(tree.basket_size(), 512);
    tree.set_basket_size(0);
    assert_eq!(tree.basket_size(), MIN_BASKET_SIZE);
    tree.set_basket_size(1024);

    // propagation to branches: default vs per-branch override, and no
    // mutation of previously created branches
    let mut tree = WriterTree::new("t"); // default 32 * 1024
    tree.new_branch("v_default", 0..10i32);
    tree.set_basket_size(256);
    tree.new_branch("v_after_set", 0..10i32);
    tree.new_branch_with_basket_size("v_override", 0..10i32, 512);
    tree.new_branch_with_basket_size("v_clamped", 0..10i32, -1);

    let sizes: Vec<i32> = tree
        .tree
        .branches
        .iter()
        .map(|b| b.branch().tbranch().basket_size)
        .collect();
    assert_eq!(
        sizes,
        vec![DEFAULT_BASKET_SIZE, 256, 512, MIN_BASKET_SIZE],
        "each branch must carry the basket size in effect when it was created"
    );
    // the tree default itself is untouched by per-branch overrides
    assert_eq!(tree.basket_size(), 256);
}

#[test]
fn writer_tree_borrows_non_static_iterators_and_callbacks() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_non_static_writer_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    let xs = vec![10_i32, 20, 30];
    let mut callback_count = 0_usize;

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("borrowed");
        tree.new_branch("x", xs.iter().copied());
        tree.new_branch("half", xs.iter().map(|&v| v as f64 * 0.5));
        tree.add_callback(Box::new(|_| {
            callback_count += 1;
        }));
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    assert!(callback_count > 0);
    // `xs` remained borrowed cleanly and is still owned/usable afterwards.
    assert_eq!(xs, vec![10, 20, 30]);

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("borrowed").expect("get tree");
        let got_x: Vec<i32> = tree
            .branch("x")
            .unwrap()
            .as_iter::<i32>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap();
        let got_half: Vec<f64> = tree
            .branch("half")
            .unwrap()
            .as_iter::<f64>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(got_x, vec![10, 20, 30]);
        assert_eq!(got_half, vec![5.0, 10.0, 15.0]);
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn writer_tree_accepts_into_iterator_collections() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_into_iter_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    let vec_vals = vec![1_i32, 2, 3];
    let arr_vals = [10.0_f64, 20.0, 30.0];

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("cols");
        tree.new_branch("v", vec_vals);
        tree.new_branch_with_basket_size("a", arr_vals, 256);
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("cols").expect("get tree");
        let got_v: Vec<i32> = tree
            .branch("v")
            .unwrap()
            .as_iter::<i32>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap();
        let got_a: Vec<f64> = tree
            .branch("a")
            .unwrap()
            .as_iter::<f64>()
            .unwrap()
            .collect::<crate::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(got_v, vec![1, 2, 3]);
        assert_eq!(got_a, vec![10.0, 20.0, 30.0]);
    }

    let _ = std::fs::remove_file(&path);
}

// -----------------------------------------------------------------------
// Lot 7a: split (columnar) writing of flat custom structs
// -----------------------------------------------------------------------

#[cfg(feature = "derive")]
use crate::Marshaler;
#[cfg(feature = "derive")]
use crate::rtree::leaf::Leaf;
use crate::{RootFile, WriterTree};

// The derive-generated `Marshaler` impl references `oxyroot::…` paths;
// alias the crate to itself so the derive output resolves inside the
// oxyroot crate itself.
#[cfg(feature = "derive")]
use crate as oxyroot;

/// Flat custom struct mirroring the ROOT 6.40.06 probe `FlatEvt`: one
/// scalar of every primitive width plus two fixed arrays (a `float[3]`
/// and an unsigned `ushort[2]`), the shape the split writer must support.
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "FlatEvt")]
struct FlatEvt {
    id: i32,
    energy: f32,
    weight: f64,
    flag: bool,
    pos: [f32; 3],
    mask: [u16; 2],
}

#[cfg(feature = "derive")]
fn flatevt_value(i: i32) -> FlatEvt {
    FlatEvt {
        id: i * 13 - 42,
        energy: i as f32 * 0.5,
        weight: i as f64 * 0.25,
        flag: i % 2 == 0,
        pos: [i as f32 + 0.5, 1.5, 2.5],
        mask: [i as u16, 7],
    }
}

/// Build a split branch of `FlatEvt` named `name` with `split_level` and
/// write the tree (3 entries) to `path`; returns the tree for inspection.
#[cfg(feature = "derive")]
fn write_split_tree(path: &std::path::Path, name: &str, split_level: i32) {
    let mut file = RootFile::create(path).expect("create");
    file.set_compression(crate::Compression::None)
        .expect("compression");
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_split(name, (0..3i32).map(flatevt_value), split_level)
        .expect("split branch");
    tree.write(&mut file).expect("write");
    file.finish().expect("finish");
}

/// The parent `TBranchElement` must carry the probe metadata: `fID = -2`,
/// `fType = 0`, `fStreamerType = -1`, `fSplitLevel = split_level`,
/// `fEntryOffsetLen = 1000`, `fWriteBasket = 0`, one placeholder parent
/// leaf (`fLen = 1`, `fLenType = 0`, `fID = -2`, `fLeafType = -1`) and the
/// struct `TStreamerInfo` checksum / class version.
#[test]
#[cfg(feature = "derive")]
fn split_parent_branch_carries_probe_metadata() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_split_parent_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    write_split_tree(&path, "evt", 1);

    let mut f = RootFile::open(&path).expect("open");
    let tree = f.get_tree("t").expect("get tree");
    let b = tree.branch("evt").expect("branch evt");
    let te = match b {
        crate::Branch::Element(te) => te,
        other => panic!("evt must be a TBranchElement, got {:?}", other.class()),
    };
    assert_eq!(te.element_id(), -2, "parent fID");
    assert_eq!(
        te.branch_element_type(),
        crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
        "parent fType = 0 (kLeafNode)"
    );
    assert_eq!(te.streamer_type(), -1, "parent fStreamerType");
    let tb = &te.branch;
    assert_eq!(tb.split_level, 1, "parent fSplitLevel");
    assert_eq!(tb.entry_offset_len, 1000, "parent fEntryOffsetLen");
    assert_eq!(tb.write_basket, 0, "parent fWriteBasket");
    assert_eq!(tb.basket_entry, vec![0], "parent fBasketEntry");
    assert_eq!(tb.branches.len(), 6, "parent fBranches = 6 children");
    assert_eq!(tb.leaves.len(), 1, "parent has one placeholder leaf");
    let leaf = &tb.leaves[0];
    assert_eq!(leaf.name(), "evt", "placeholder leaf name");
    assert_eq!(leaf.etype(), 0, "placeholder leaf etype (TLeaf lenType)");
    assert_eq!(leaf.len(), 1, "placeholder leaf fLen = 1 (TLeaf len field)");
    // Probe: the placeholder parent leaf carries `fLenType = 0`,
    // `fID = -2`, `fLeafType = -1`.
    if let Leaf::Element(le) = leaf {
        assert_eq!(le.ltype, -1, "placeholder leaf fLeafType = -1");
        assert_eq!(le.id(), -2, "placeholder leaf fID = -2");
    } else {
        panic!("placeholder leaf must be a TLeafElement");
    }
    // The streamer info checksum of `FlatEvt` must be carried by the
    // parent (computed, never hardcoded).
    let all = crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<FlatEvt>()
        .expect("FlatEvt streamer infos");
    let si = &all[0];
    assert_eq!(si.name(), "FlatEvt");
    let expected_chksum = si.chksum();
    assert_eq!(te.chksum(), expected_chksum as i32, "parent chksum");
    assert_eq!(te.clsver(), si.clsver() as i16, "parent clsver");

    drop(tree);
    drop(f);
    let _ = std::fs::remove_file(&path);
}

/// Every child branch must carry the probe metadata (bare-name
/// convention): name, title, `fID = field index`, `fType = 0`,
/// `fStreamerType = TStreamerElement::GetType()`, `fParentName =
/// "FlatEvt"`, `fSplitLevel = 0`, one `TLeafElement` with the right
/// name/title/len/lentype/id/unsigned flag, and the struct checksum.
#[test]
#[cfg(feature = "derive")]
fn split_child_branches_carry_probe_metadata() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_split_children_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    write_split_tree(&path, "evt", 1);

    let mut f = RootFile::open(&path).expect("open");
    let tree = f.get_tree("t").expect("get tree");
    let parent = tree.branch("evt").expect("branch evt");
    let children = parent.branches().collect::<Vec<_>>();
    assert_eq!(children.len(), 6, "six field children");

    // (name, streamer type code, leaf len, leaf fLenType element size,
    // unsigned) from the ROOT 6.40.06 probe (`/tmp/lot7a_probe/probe_out.txt`).
    // ROOT writes the branch `fStreamerType` into the child leaf's `fType`
    // (`tree/tree/src/TBranchElement.cxx`:
    // `new TLeafElement(this, name, fID, fStreamerType)`), so the leaf
    // `fType` equals the streamer type code column below.
    let expected: [(&str, i32, i32, i32, bool); 6] = [
        ("id", 3, 1, 4, false),
        ("energy", 5, 1, 4, false),
        ("weight", 8, 1, 8, false),
        ("flag", 18, 1, 1, false),
        ("pos[3]", 25, 3, 4, false),
        ("mask[2]", 32, 2, 2, true),
    ];
    for (child, (name, stype, len, lentype, unsigned)) in children.iter().zip(expected.iter()) {
        let te = match child {
            crate::Branch::Element(te) => te,
            other => panic!("child {} must be a TBranchElement", other.name()),
        };
        assert_eq!(te.name(), *name, "child name");
        assert_eq!(te.branch.named.title(), *name, "child title");
        assert_eq!(
            te.element_id(),
            expected.iter().position(|e| e.0 == *name).unwrap() as i32,
            "child fID"
        );
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
            "child {} fType = 0",
            name
        );
        assert_eq!(te.streamer_type(), *stype, "child {} fStreamerType", name);
        assert_eq!(te.parent_name(), "FlatEvt", "child {} fParentName", name);
        assert_eq!(te.branch.split_level, 0, "child {} fSplitLevel", name);
        // ROOT carries the struct's TStreamerInfo checksum / class version
        // on every branch of the split hierarchy (probe); compute it from
        // the same streamer the writer registered (never hardcoded).
        let si = crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<FlatEvt>()
            .expect("FlatEvt streamer infos");
        assert_eq!(
            te.chksum(),
            si[0].chksum() as i32,
            "child {} chksum (probe)",
            name
        );
        assert_eq!(
            te.clsver(),
            si[0].clsver() as i16,
            "child {} clsver (probe)",
            name
        );
        assert_eq!(te.branch.leaves.len(), 1, "child {} has one leaf", name);
        let leaf = &te.branch.leaves[0];
        let expected_leaf_name = match name.rfind('[') {
            Some(pos) => &name[..pos],
            None => *name,
        };
        assert_eq!(leaf.name(), expected_leaf_name, "child {} leaf name", name);
        assert_eq!(leaf.title(), *name, "child {} leaf title", name);
        assert_eq!(leaf.len(), *len, "child {} leaf len", name);
        assert_eq!(
            leaf.etype(),
            *lentype,
            "child {} leaf fLenType (element size)",
            name
        );
        // `Leaf::unsigned` returns `None` for `TLeafElement` leaves; the
        // probe's unsigned flag lives in the on-file `TLeaf::fIsUnsigned`.
        assert_eq!(
            leaf.tleaf().is_unsigned(),
            *unsigned,
            "child {} leaf unsigned",
            name
        );
        if let Leaf::Element(le) = leaf {
            let idx = expected.iter().position(|e| e.0 == *name).unwrap() as i32;
            assert_eq!(le.id(), idx, "child {} leaf fID", name);
            // ROOT writes the branch `fStreamerType` as the leaf `fType`.
            assert_eq!(le.ltype(), *stype, "child {} leaf fType", name);
        }
    }

    drop(tree);
    drop(f);
    let _ = std::fs::remove_file(&path);
}

// -----------------------------------------------------------------------
// Lot 7c-3: `new_branch` defaults to split-99 for splittable structs,
// transparent unsplit fallback otherwise (no panic, no duplicate
// streamers)
// -----------------------------------------------------------------------

/// The element struct of an UNSPLITTABLE `Vec<Inner>`: its `Vec<String>`
/// field makes `validate_stl_element_fields` reject the split `Vec<Inner>`
/// hierarchy, so a struct carrying it as a field cannot split and must
/// fall back to the unsplit writer through `new_branch`.
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "VecEvt7c3Inner")]
struct VecEvt7c3Inner {
    tags: Vec<String>,
}

/// Top struct carrying the unsplittable `Vec<Inner>` field: at
/// `DEFAULT_SPLIT_LEVEL = 99` (remaining level `>= 2`) the field MUST
/// split into a `kSTLNode` + `kSTLMemberNode` hierarchy, which
/// `validate_stl_element_fields` rejects because the element struct
/// carries a `Vec<String>` field.
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "VecEvt7c3")]
struct VecEvt7c3 {
    hits: Vec<VecEvt7c3Inner>,
}

/// `new_branch` on a splittable custom struct must create a SPLIT branch
/// at `DEFAULT_SPLIT_LEVEL` (`fSplitLevel = 99` on the parent).
#[test]
#[cfg(feature = "derive")]
fn new_branch_splits_splittable_struct_at_default_level() {
    let mut tree = WriterTree::new("t");
    tree.new_branch("evt", (0..3i32).map(flatevt_value));
    match &tree.tree.branches[0] {
        WBranchOrSplit::Split(ws) => {
            assert_eq!(
                ws.branch().tbranch().split_level,
                DEFAULT_SPLIT_LEVEL,
                "splittable struct must split at DEFAULT_SPLIT_LEVEL"
            );
            assert_eq!(
                DEFAULT_SPLIT_LEVEL, 99,
                "DEFAULT_SPLIT_LEVEL is the ROOT Unroll convention"
            );
        }
        other => panic!(
            "splittable struct must create a Split branch, got {:?}",
            other.branch().class()
        ),
    }
    drop(tree);
}

/// `new_branch` on an UNSPLITTABLE custom struct (a `Vec<Inner>` whose
/// element struct carries a `String` field) must fall back to the unsplit
/// writer WITHOUT panicking, and the failed split attempt must not leave
/// duplicate streamer records on the tree.
#[test]
#[cfg(feature = "derive")]
fn new_branch_falls_back_to_unsplit_for_unsplittable_struct() {
    let mut tree = WriterTree::new("t");
    // Must not panic: the split build fails (the element struct's `String`
    // field cannot split inside a `kSTLMemberNode` column) and the
    // unsplit writer takes over.
    tree.new_branch(
        "evt",
        (0..3i32).map(|i| VecEvt7c3 {
            hits: vec![VecEvt7c3Inner {
                tags: vec![format!("tag{i}a"), format!("tag{i}b")],
            }],
        }),
    );
    match &tree.tree.branches[0] {
        WBranchOrSplit::Unsplit(_) => {}
        other => panic!(
            "unsplittable struct must fall back to Unsplit, got {:?}",
            other.branch().class()
        ),
    }
    // The failed split attempt must not have registered anything: the
    // unsplit writer registered exactly the struct's own streamer records
    // (`VecEvt7c3` + `VecEvt7c3Inner`), with no duplicate.
    let sinfos = tree.tree.sinfos.as_ref().expect("sinfos");
    let names: Vec<&str> = sinfos.list().iter().map(|si| si.name()).collect();
    assert_eq!(
        names,
        vec!["VecEvt7c3", "VecEvt7c3Inner"],
        "the failed split attempt must not leave duplicate streamer records"
    );
    drop(tree);
}

/// `new_branch` on a primitive provider must create an UNSPLIT branch
/// (`split_level = 0`), never a split one.
#[test]
fn new_branch_keeps_primitives_unsplit() {
    let mut tree = WriterTree::new("t");
    tree.new_branch("v", 0..5i32);
    match &tree.tree.branches[0] {
        WBranchOrSplit::Unsplit(wb) => {
            assert_eq!(
                wb.branch().tbranch().split_level,
                0,
                "a primitive branch must stay unsplit"
            );
        }
        other => panic!(
            "primitive provider must create an Unsplit branch, got {:?}",
            other.branch().class()
        ),
    }
    drop(tree);
}

/// `new_branch_with_split(.., 0)` on a splittable struct must keep the
/// explicit unsplit opt-out: an `Unsplit` branch, not a split one.
#[test]
#[cfg(feature = "derive")]
fn new_branch_with_split_zero_forces_unsplit() {
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_split("evt", (0..3i32).map(flatevt_value), 0)
        .expect("split_level 0 must be accepted");
    match &tree.tree.branches[0] {
        WBranchOrSplit::Unsplit(_) => {}
        other => panic!(
            "split_level 0 must force Unsplit, got {:?}",
            other.branch().class()
        ),
    }
    drop(tree);
}

// -----------------------------------------------------------------------
// Batched write path fidelity: `tree.tot_bytes` (ROOT `TTree::fTotBytes`)
// -----------------------------------------------------------------------

/// The batched write path (no callbacks) must accumulate `tree.tot_bytes`
/// exactly like the per-entry round-robin loop: the sum of every entry's
/// marshaled byte count across all branches. This is the ROOT
/// `TTree::fTotBytes` field ("Total number of bytes in all branches before
/// compression", `tree/tree/inc/TTree.h`), serialized right after
/// `fEntries` and read back by ROOT's `TTree::Streamer`
/// (`b >> djunk; fTotBytes = (Long64_t)djunk;`).
///
/// The batched path collects the per-round byte totals inside
/// `WBranch::write_batch` (which reports `(entries_written, bytes_written)`)
/// and adds them to `tree.tot_bytes` in `WriterTree::write_in_dir`, so the
/// on-disk `fTotBytes` is identical whether the tree is written through the
/// batched loop (no callbacks) or the per-entry loop (callbacks
/// registered). The assertion below pins the exact value for a two-branch
/// f64 + i32 tree written through the batched path: 3 branches x 8 bytes
/// per f64 entry + 5 x 4 bytes per i32 entry.
#[test]
fn batched_write_accumulates_tree_tot_bytes() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_tot_bytes_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    const N_F64: usize = 3;
    const N_I32: usize = 5;

    // Write once through the batched path (no callback registered) and
    // once through the per-entry path (one callback registered), then
    // compare the on-disk `fTotBytes` of both files.
    let tot_batched;
    let tot_per_entry;

    {
        let mut file = RootFile::create(&path).expect("create");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t");
        tree.new_branch("v_f64", (0..N_F64).map(|i| i as f64 * 0.5));
        tree.new_branch("v_i32", (0..N_I32).map(|i| i as i32 * 13));
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
        // `tree.tot_bytes` is the in-memory accumulator the writer kept.
        tot_batched = tree.tree.tot_bytes;
    }

    // Expected: every f64 entry marshals 8 bytes, every i32 entry 4 bytes.
    let expected = (N_F64 * 8 + N_I32 * 4) as i64;
    assert_eq!(
        tot_batched, expected,
        "batched write must accumulate tree.tot_bytes (ROOT fTotBytes) \
         as the sum of every entry's marshaled byte count"
    );

    // Per-entry path (callback registered) must produce the SAME value.
    let path2 = std::env::temp_dir().join(format!(
        "oxyroot_test_tot_bytes_cb_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path2);
    {
        let mut file = RootFile::create(&path2).expect("create");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t");
        tree.new_branch("v_f64", (0..N_F64).map(|i| i as f64 * 0.5));
        tree.new_branch("v_i32", (0..N_I32).map(|i| i as i32 * 13));
        tree.add_callback(Box::new(|_| {}));
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
        tot_per_entry = tree.tree.tot_bytes;
    }

    assert_eq!(
        tot_batched, tot_per_entry,
        "batched and per-entry write paths must produce the same \
         tree.tot_bytes (ROOT fTotBytes)"
    );
    assert_eq!(tot_per_entry, expected);

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&path2);
}
