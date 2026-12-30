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
fn writer_tree_borrows_non_static_iterators() {
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_non_static_writer_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    let xs = vec![10_i32, 20, 30];

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("borrowed");
        tree.new_branch("x", xs.iter().copied());
        tree.new_branch("half", xs.iter().map(|&v| v as f64 * 0.5));
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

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
        tree.set_force_per_entry(true);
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

struct TestRootFile(std::path::PathBuf);

impl TestRootFile {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("oxyroot_test_{name}_{}.root", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn reset(&self) {
        std::fs::remove_file(&self.0).expect("remove previous parity output");
    }
}

impl Drop for TestRootFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct TreeSnapshot {
    entries: i64,
    tot_bytes: i64,
    branches: Vec<BranchSnapshot>,
}

#[derive(Debug, PartialEq, Eq)]
struct BranchSnapshot {
    name: String,
    entries: i64,
    tot_bytes: i64,
    basket_bytes: Vec<i32>,
    basket_entry: Vec<i64>,
    basket_seek: Vec<i64>,
}

fn tree_counters(path: &std::path::Path) -> (i64, i64) {
    use crate::Unmarshaler;

    let file = RootFile::open(path).expect("open for tree counters");
    let key = file
        .dir_info()
        .keys()
        .iter()
        .find(|key| key.name() == "t")
        .expect("tree key");
    let offset = key.seek_key() as usize;
    let bytes = std::fs::read(path).expect("read for tree counters");
    let mut key_reader = crate::RBuffer::new(&bytes[offset..], 0);
    let mut decoded_key = crate::riofs::Key::default();
    decoded_key
        .unmarshal(&mut key_reader)
        .expect("decode tree key");
    let mut reader_handle = file.reader().unwrap().clone();
    let payload = key.bytes(&mut reader_handle, None).expect("tree payload");
    let mut reader = crate::RBuffer::new(&payload, decoded_key.key_len() as u32);
    reader.read_header("TTree").expect("tree header");
    reader
        .read_object(&mut crate::rbase::Named::default())
        .expect("tree name");
    reader
        .read_object(&mut crate::rbase::AttLine::default())
        .expect("tree line style");
    reader
        .read_object(&mut crate::rbase::AttFill::default())
        .expect("tree fill style");
    reader
        .read_object(&mut crate::rbase::AttMarker::default())
        .expect("tree marker style");
    let entries = reader.read_i64().expect("tree fEntries");
    let tot_bytes = reader.read_i64().expect("tree fTotBytes");
    (entries, tot_bytes)
}

fn snapshot_tree(path: &std::path::Path) -> TreeSnapshot {
    let mut file = RootFile::open(path).expect("open parity output");
    let tree = file.get_tree("t").expect("get parity tree");
    let (entries, tot_bytes) = tree_counters(path);
    TreeSnapshot {
        entries,
        tot_bytes,
        branches: tree
            .branches()
            .map(|branch| {
                let tbranch = branch.tbranch();
                BranchSnapshot {
                    name: branch.name().to_string(),
                    entries: tbranch.entries,
                    tot_bytes: tbranch.tot_bytes,
                    basket_bytes: tbranch.basket_bytes.clone(),
                    basket_entry: tbranch.basket_entry.clone(),
                    basket_seek: tbranch.basket_seek.clone(),
                }
            })
            .collect(),
    }
}

fn mask_key_timestamp(bytes: &mut [u8], offset: usize) {
    use crate::Unmarshaler;

    let key_bytes = bytes
        .get(offset..)
        .expect("key offset within parity output");
    let mut reader = crate::RBuffer::new(key_bytes, 0);
    let mut key = crate::riofs::Key::default();
    key.unmarshal(&mut reader)
        .expect("decode key for timestamp mask");
    assert!(offset + 10 <= bytes.len());
    // TKey layout: n_bytes(i32), version(i16), obj_len(i32), TDatime(u32).
    bytes[offset + 10..offset + 14].fill(0);
    assert!(key.key_len() > 0);
}

fn normalized_file_bytes(path: &std::path::Path) -> Vec<u8> {
    let mut bytes = std::fs::read(path).expect("read parity output");
    let mut file = RootFile::open(path).expect("open parity output for normalization");
    let header = &file.header;
    let directory = file.dir_info();
    let mut key_offsets = vec![100usize, directory.seek_keys as usize];
    key_offsets.extend(directory.keys().iter().map(|key| key.seek_key() as usize));
    key_offsets.push(header.seek_free as usize);
    key_offsets.push(header.seek_info as usize);
    let tree = file.get_tree("t").expect("get tree for normalization");
    for branch in tree.branches() {
        key_offsets.extend(
            branch
                .tbranch()
                .basket_seek
                .iter()
                .map(|offset| *offset as usize),
        );
    }
    drop(tree);
    drop(file);

    key_offsets.sort_unstable();
    key_offsets.dedup();
    assert!(
        !key_offsets.contains(&0),
        "all records must have valid offsets"
    );
    for offset in key_offsets {
        mask_key_timestamp(&mut bytes, offset);
    }

    // The directory key list contains a second serialized copy of every key.
    // Mask those embedded TDatime fields as well; all other bytes stay compared.
    let file = RootFile::open(path).expect("reopen for embedded key timestamps");
    let seek_keys = file.dir_info().seek_keys as usize;
    let mut key_reader = crate::RBuffer::new(&bytes[seek_keys..], 0);
    let mut directory_key = crate::riofs::Key::default();
    crate::Unmarshaler::unmarshal(&mut directory_key, &mut key_reader)
        .expect("decode directory list key");
    let payload_offset = seek_keys + directory_key.key_len() as usize;
    let payload_length = directory_key.obj_len() as usize;
    let payload_end = payload_offset + payload_length;
    let key_count = i32::from_be_bytes(
        bytes[payload_offset..payload_offset + 4]
            .try_into()
            .expect("directory key count bytes"),
    );
    let mut offset = payload_offset + 4;
    for _ in 0..key_count {
        mask_key_timestamp(&mut bytes, offset);
        let mut reader = crate::RBuffer::new(&bytes[offset..payload_end], 0);
        let mut key = crate::riofs::Key::default();
        crate::Unmarshaler::unmarshal(&mut key, &mut reader).expect("decode embedded key");
        offset += reader.pos() as usize;
    }
    assert_eq!(offset, payload_end, "directory key list fully consumed");
    drop(file);

    // TDirectoryFile starts after the file key and its name field. Its first
    // fields are version(i16), ctime(u32), mtime(u32).
    let file = RootFile::open(path).expect("reopen for directory timestamps");
    let directory_offset = 100 + file.header.n_bytes_name as usize;
    assert!(directory_offset + 10 <= bytes.len());
    bytes[directory_offset + 2..directory_offset + 10].fill(0);
    drop(file);
    bytes
}

fn write_single_scalar(path: &std::path::Path, compression: crate::Compression, per_entry: bool) {
    const N: usize = 20_000;
    let mut file =
        RootFile::create_with_compression(path, compression).expect("create scalar file");
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_basket_size("values", 0..N as i32, 256);
    if per_entry {
        tree.set_force_per_entry(true);
    }
    tree.write(&mut file).expect("write scalar tree");
    file.finish().expect("finish scalar file");
}

#[test]
fn batched_single_branch_file_parity_across_compression() {
    let mut cases = vec![("none", crate::Compression::None)];
    if cfg!(feature = "lz4") {
        cases.push(("lz4", crate::Compression::Lz4(4)));
    }
    if cfg!(feature = "zstd") {
        cases.push(("zstd", crate::Compression::Zstd(5)));
    }
    for (name, compression) in cases {
        let output = TestRootFile::new(&format!("single_parity_{name}"));
        write_single_scalar(output.path(), compression, false);
        let batched_snapshot = snapshot_tree(output.path());
        let batched_bytes = normalized_file_bytes(output.path());
        assert!(batched_snapshot.branches[0].basket_seek.len() > 1);

        output.reset();
        write_single_scalar(output.path(), compression, true);
        let per_entry_snapshot = snapshot_tree(output.path());
        let per_entry_bytes = normalized_file_bytes(output.path());
        assert_eq!(batched_snapshot, per_entry_snapshot, "{name} metadata");
        assert_eq!(
            batched_bytes.len(),
            per_entry_bytes.len(),
            "{name} file length"
        );
        if let Some(index) = batched_bytes
            .iter()
            .zip(&per_entry_bytes)
            .position(|(left, right)| left != right)
        {
            panic!(
                "{name} normalized bytes differ at {index}: batched {:02x?}, per-entry {:02x?}",
                &batched_bytes[index..(index + 16).min(batched_bytes.len())],
                &per_entry_bytes[index..(index + 16).min(per_entry_bytes.len())]
            );
        }
    }
}

fn write_multi_scalar(path: &std::path::Path, per_entry: bool) {
    const N: usize = 5000;
    let mut file =
        RootFile::create_with_compression(path, crate::Compression::None).expect("create file");
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_basket_size("ints", 0..N as i32, 256);
    tree.new_branch_with_basket_size("floats", (0..N).map(|index| index as f64 * 0.5), 512);
    if per_entry {
        tree.set_force_per_entry(true);
    }
    tree.write(&mut file).expect("write multi-scalar tree");
    file.finish().expect("finish multi-scalar file");
}

#[test]
fn batched_multi_branch_structural_and_readback_parity() {
    let output = TestRootFile::new("multi_scalar_parity");
    write_multi_scalar(output.path(), false);
    let batched = snapshot_tree(output.path());
    output.reset();
    write_multi_scalar(output.path(), true);
    let per_entry = snapshot_tree(output.path());
    assert_eq!(batched.entries, per_entry.entries);
    assert_eq!(batched.tot_bytes, per_entry.tot_bytes);
    assert_eq!(batched.branches.len(), per_entry.branches.len());
    for (batched, per_entry) in batched.branches.iter().zip(&per_entry.branches) {
        assert_eq!(batched.name, per_entry.name);
        assert_eq!(batched.entries, per_entry.entries);
        assert_eq!(batched.tot_bytes, per_entry.tot_bytes);
        assert_eq!(batched.basket_bytes.len(), per_entry.basket_bytes.len());
        assert_eq!(batched.basket_entry, per_entry.basket_entry);
    }

    let mut file = RootFile::open(output.path()).expect("reopen multi-scalar output");
    let tree = file.get_tree("t").expect("get multi-scalar tree");
    let ints = tree
        .branch("ints")
        .unwrap()
        .as_iter::<i32>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    let floats = tree
        .branch("floats")
        .unwrap()
        .as_iter::<f64>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(ints, (0..5000).collect::<Vec<_>>());
    assert_eq!(
        floats,
        (0..5000)
            .map(|index| index as f64 * 0.5)
            .collect::<Vec<_>>()
    );
}

fn write_mixed(path: &std::path::Path, per_entry: bool) {
    const N: usize = 5000;
    let mut file =
        RootFile::create_with_compression(path, crate::Compression::None).expect("create file");
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_basket_size("scalar", 0..N as i32, 256);
    tree.new_branch_with_basket_size("array", (0..N).map(|index| [index as i32; 4]), 1024);
    tree.new_branch_with_basket_size(
        "vector",
        (0..N).map(|index| vec![index as f64, index as f64 + 0.5]),
        1024,
    );
    tree.new_branch_with_basket_size("string", (0..N).map(|index| format!("row-{index}")), 1024);
    if per_entry {
        tree.set_force_per_entry(true);
    }
    tree.write(&mut file).expect("write mixed tree");
    file.finish().expect("finish mixed file");
}

fn assert_mixed_values(path: &std::path::Path) {
    let mut file = RootFile::open(path).expect("reopen mixed output");
    let tree = file.get_tree("t").expect("get mixed tree");
    let scalar = tree
        .branch("scalar")
        .unwrap()
        .as_iter::<i32>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    let array = tree
        .branch("array")
        .unwrap()
        .as_iter::<[i32; 4]>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    let vector = tree
        .branch("vector")
        .unwrap()
        .as_iter::<Vec<f64>>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    let string = tree
        .branch("string")
        .unwrap()
        .as_iter::<String>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(scalar, (0..5000).collect::<Vec<_>>());
    assert_eq!(array, (0..5000).map(|index| [index; 4]).collect::<Vec<_>>());
    assert_eq!(
        vector,
        (0..5000)
            .map(|index| vec![index as f64, index as f64 + 0.5])
            .collect::<Vec<_>>()
    );
    assert_eq!(
        string,
        (0..5000)
            .map(|index| format!("row-{index}"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn batched_mixed_branch_structural_and_readback_parity() {
    let output = TestRootFile::new("mixed_parity");
    write_mixed(output.path(), false);
    let batched = snapshot_tree(output.path());
    assert_mixed_values(output.path());
    output.reset();
    write_mixed(output.path(), true);
    let per_entry = snapshot_tree(output.path());
    assert_mixed_values(output.path());
    assert_eq!(batched.entries, per_entry.entries);
    assert_eq!(batched.tot_bytes, per_entry.tot_bytes);
    assert_eq!(batched.branches.len(), per_entry.branches.len());
    for (batched, per_entry) in batched.branches.iter().zip(&per_entry.branches) {
        assert_eq!(batched.name, per_entry.name);
        assert_eq!(batched.entries, per_entry.entries);
        assert_eq!(batched.tot_bytes, per_entry.tot_bytes);
        assert_eq!(batched.basket_bytes.len(), per_entry.basket_bytes.len());
        assert_eq!(batched.basket_entry, per_entry.basket_entry);
    }
}

/// An explicit 256 KiB basket size writes 100_000 `f64` entries (~800 KiB raw)
/// into far fewer baskets than the 32 KiB default (~4 vs ~25) and round-trips
/// identically through `as_iter`, `as_batch_iter`, and `as_par_batch_iter`
/// (when `parallel` is enabled).
#[test]
fn writer_tree_explicit_256k_basket_roundtrip_and_count() {
    const N: usize = 100_000;
    let output = TestRootFile::new("explicit_256k_baskets");
    let expected: Vec<f64> = (0..N).map(|i| i as f64 * 0.5 + 1.25).collect();

    {
        let mut file = RootFile::create_with_compression(output.path(), crate::Compression::None)
            .expect("create");
        let mut tree = WriterTree::new("t").with_basket_size(256 * 1024);
        assert_eq!(tree.basket_size(), 256 * 1024);
        tree.new_branch("v", expected.iter().copied());
        tree.write(&mut file).expect("write");
        file.close().expect("close");
    }

    let snap = snapshot_tree(output.path());
    assert_eq!(snap.entries, N as i64);
    assert_eq!(snap.branches.len(), 1);
    let basket_count = snap.branches[0].basket_bytes.len();
    assert!(
        (3..=5).contains(&basket_count),
        "expected ~4 baskets at 256 KiB for 800 KiB of f64, got {basket_count}"
    );

    let mut file = RootFile::open(output.path()).expect("open");
    let tree = file.get_tree("t").expect("tree");
    let branch = tree.branch("v").expect("branch");

    let got_iter: Vec<f64> = branch
        .as_iter::<f64>()
        .expect("as_iter")
        .collect::<crate::Result<Vec<_>>>()
        .expect("collect iter");
    assert_eq!(got_iter, expected);

    let got_batch: Vec<f64> = branch
        .as_batch_iter::<f64>(4096)
        .expect("as_batch_iter")
        .flat_map(|b| b.expect("batch"))
        .collect();
    assert_eq!(got_batch, expected);

    #[cfg(feature = "parallel")]
    {
        let got_par: Vec<f64> = branch
            .as_par_batch_iter::<f64>(4096)
            .expect("as_par_batch_iter")
            .flat_map(|b| b.expect("par batch"))
            .collect();
        assert_eq!(got_par, expected);
    }
}

#[cfg(feature = "parallel")]
#[test]
fn writer_tree_parallel_compression_roundtrip_lz4_and_zstd() {
    const N: usize = 100_000;
    let f64s: Vec<f64> = (0..N).map(|i| i as f64 * 0.5 + 1.25).collect();
    let i32s: Vec<i32> = (0..N).map(|i| ((i as i32) * 13) % 997).collect();

    for (tag, comp) in [
        ("par_comp_lz4", crate::Compression::Lz4(4)),
        ("par_comp_zstd", crate::Compression::Zstd(5)),
    ] {
        let output = TestRootFile::new(tag);
        {
            let mut file = RootFile::create_with_compression(output.path(), comp).expect("create");
            let mut tree = WriterTree::new("t");
            tree.new_branch("v_f64", f64s.iter().copied());
            tree.new_branch("v_i32", i32s.iter().copied());
            tree.write(&mut file).expect("write");
            file.close().expect("close");
        }

        let snap = snapshot_tree(output.path());
        assert_eq!(snap.entries, N as i64);
        assert!(
            snap.branches[0].basket_bytes.len() > 16,
            "expected >16 baskets to exercise PAR_COMPRESS_WAVE for {tag}"
        );

        let mut file = RootFile::open(output.path()).expect("open");
        let tree = file.get_tree("t").expect("tree");
        let got_f64: Vec<f64> = tree
            .branch("v_f64")
            .expect("v_f64")
            .as_iter::<f64>()
            .expect("iter f64")
            .collect::<crate::Result<Vec<_>>>()
            .expect("collect f64");
        let got_i32: Vec<i32> = tree
            .branch("v_i32")
            .expect("v_i32")
            .as_iter::<i32>()
            .expect("iter i32")
            .collect::<crate::Result<Vec<_>>>()
            .expect("collect i32");
        assert_eq!(got_f64, f64s, "f64 parity mismatch for {tag}");
        assert_eq!(got_i32, i32s, "i32 parity mismatch for {tag}");
    }
}

#[derive(Clone, Debug, PartialEq)]
struct TestEvent {
    id: i32,
    energy: f64,
    label: String,
    hits: Vec<f64>,
}

impl crate::WriteToTree for TestEvent {
    fn to_branch_tree<'a>(
        it: impl IntoIterator<Item = Self, IntoIter: 'a>,
        tree: &mut WriterTree<'a>,
        branch_name: Option<&str>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        let mut layout = Vec::new();
        Self::register_row_branches(tree, branch_name, &mut layout)?;
        let mut it = it.into_iter();
        tree.add_row_writer(move |ctx| {
            for row in it.by_ref() {
                let mut cursor = 0;
                Self::write_row(&row, &layout, &mut cursor, ctx)?;
                ctx.record_entry();
            }
            Ok(())
        });
        Ok(())
    }

    fn register_row_branches<'a>(
        tree: &mut WriterTree<'a>,
        branch_name: Option<&str>,
        layout: &mut Vec<usize>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        let prefix = branch_name.unwrap_or("");
        <i32 as crate::WriteToTree>::register_row_branches(
            tree,
            Some(&format!("{prefix}id")),
            layout,
        )?;
        <f64 as crate::WriteToTree>::register_row_branches(
            tree,
            Some(&format!("{prefix}energy")),
            layout,
        )?;
        <String as crate::WriteToTree>::register_row_branches(
            tree,
            Some(&format!("{prefix}label")),
            layout,
        )?;
        <Vec<f64> as crate::WriteToTree>::register_row_branches(
            tree,
            Some(&format!("{prefix}hits")),
            layout,
        )?;
        Ok(())
    }

    fn write_row<'a>(
        &self,
        layout: &[usize],
        cursor: &mut usize,
        ctx: &mut RowWriteCtx<'a, '_, '_>,
    ) -> crate::Result<()>
    where
        Self: Sized + 'a,
    {
        <i32 as crate::WriteToTree>::write_row(&self.id, layout, cursor, ctx)?;
        <f64 as crate::WriteToTree>::write_row(&self.energy, layout, cursor, ctx)?;
        <String as crate::WriteToTree>::write_row(&self.label, layout, cursor, ctx)?;
        <Vec<f64> as crate::WriteToTree>::write_row(&self.hits, layout, cursor, ctx)?;
        Ok(())
    }
}

fn sample_events(n: usize) -> Vec<TestEvent> {
    (0..n)
        .map(|i| TestEvent {
            id: i as i32,
            energy: i as f64 * 0.5 + 1.25,
            label: format!("evt_{i}"),
            hits: vec![i as f64, i as f64 + 0.25],
        })
        .collect()
}

fn read_test_events(path: &std::path::Path, tree_path: &str) -> Vec<TestEvent> {
    let mut file = RootFile::open(path).expect("open");
    let tree = file.get_tree(tree_path).expect("get tree");
    let ids: Vec<i32> = tree
        .branch("id")
        .unwrap()
        .as_iter::<i32>()
        .unwrap()
        .collect::<crate::Result<_>>()
        .unwrap();
    let energies: Vec<f64> = tree
        .branch("energy")
        .unwrap()
        .as_iter::<f64>()
        .unwrap()
        .collect::<crate::Result<_>>()
        .unwrap();
    let labels: Vec<String> = tree
        .branch("label")
        .unwrap()
        .as_iter::<String>()
        .unwrap()
        .collect::<crate::Result<_>>()
        .unwrap();
    let hits: Vec<Vec<f64>> = tree
        .branch("hits")
        .unwrap()
        .as_iter::<Vec<f64>>()
        .unwrap()
        .collect::<crate::Result<_>>()
        .unwrap();
    ids.into_iter()
        .zip(energies)
        .zip(labels)
        .zip(hits)
        .map(|(((id, energy), label), hits)| TestEvent {
            id,
            energy,
            label,
            hits,
        })
        .collect()
}

#[test]
fn tree_filler_fill_batch_and_iter_roundtrip() {
    let expected = sample_events(4_000);
    let mut comps = vec![("none", crate::Compression::None)];
    if cfg!(feature = "lz4") {
        comps.push(("lz4", crate::Compression::Lz4(4)));
    }
    if cfg!(feature = "zstd") {
        comps.push(("zstd", crate::Compression::Zstd(5)));
    }

    for (tag, comp) in comps {
        let output = TestRootFile::new(&format!("tree_filler_{tag}"));
        {
            let mut file = RootFile::create_with_compression(output.path(), comp).expect("create");
            let mut filler =
                TreeFiller::<TestEvent>::new_with_basket_size(&mut file, "t", 2048).expect("new");
            for ev in &expected[..1_000] {
                filler.fill(ev).expect("fill");
            }
            filler
                .fill_batch(&expected[1_000..3_000])
                .expect("fill_batch");
            filler
                .fill_iter(expected[3_000..].iter().cloned())
                .expect("fill_iter");
            assert_eq!(filler.entries(), expected.len() as i64);
            filler.finish().expect("finish");
            file.close().expect("close");
        }
        assert_eq!(read_test_events(output.path(), "t"), expected, "case {tag}");
    }
}

#[test]
fn tree_filler_auto_save_cycles_and_resume() {
    let expected = sample_events(3_000);
    let output = TestRootFile::new("tree_filler_autosave");
    {
        let mut file = RootFile::create_with_compression(output.path(), crate::Compression::None)
            .expect("create");
        let mut filler = TreeFiller::<TestEvent>::new_with_basket_size(&mut file, "t", 4096)
            .expect("new")
            .with_auto_save_bytes(8 * 1024);
        filler.fill_batch(&expected[..1_500]).expect("first half");
        filler.auto_save().expect("explicit auto_save");
        filler.fill_batch(&expected[1_500..]).expect("second half");
        assert_eq!(filler.entries(), expected.len() as i64);
        filler.finish().expect("finish");
        file.close().expect("close");
    }

    let mut file = RootFile::open(output.path()).expect("open");
    let cycles: Vec<i16> = file
        .keys()
        .iter()
        .filter(|k| k.name() == "t")
        .map(|k| k.cycle())
        .collect();
    assert!(
        cycles.len() >= 2,
        "expected multiple TTree cycles, got {cycles:?}"
    );
    let tree = file.get_tree("t").expect("get tree");
    assert_eq!(tree.entries(), expected.len() as i64);
    drop(tree);
    drop(file);

    assert_eq!(read_test_events(output.path(), "t"), expected);
}

#[test]
fn tree_filler_new_at_subdirectory() {
    let expected = sample_events(128);
    let output = TestRootFile::new("tree_filler_subdir");
    {
        let mut file = RootFile::create_with_compression(output.path(), crate::Compression::None)
            .expect("create");
        let mut filler =
            TreeFiller::<TestEvent>::new_at(&mut file, "sim/hits/events").expect("new_at");
        filler.fill_batch(&expected).expect("fill_batch");
        filler.finish().expect("finish");
        file.close().expect("close");
    }
    assert_eq!(read_test_events(output.path(), "sim/hits/events"), expected);
}

#[test]
fn dynamic_tree_filler_roundtrip_autosave_and_guards() {
    let expected = sample_events(500);
    let output = TestRootFile::new("dynamic_tree_filler");
    {
        let mut file = RootFile::create_with_compression(output.path(), crate::Compression::None)
            .expect("create");
        let mut filler = DynamicTreeFiller::new_at(&mut file, "dyn/events")
            .expect("new_at")
            .with_basket_size(2048);

        assert!(
            filler.end_row().is_err(),
            "end_row with no columns must fail"
        );

        let c_id = filler.add_column::<i32>("id").expect("col id");
        let c_energy = filler.add_column::<f64>("energy").expect("col energy");
        let c_label = filler.add_column::<String>("label").expect("col label");
        let c_hits = filler.add_column::<Vec<f64>>("hits").expect("col hits");

        for (i, ev) in expected.iter().enumerate() {
            filler.push(c_id, &ev.id).expect("push id");
            if i == 0 {
                assert!(
                    filler.add_column::<i32>("late").is_err(),
                    "add_column after push must fail"
                );
                assert!(
                    filler.push(c_id, &ev.id).is_err(),
                    "duplicate push in same row must fail"
                );
                assert!(filler.end_row().is_err(), "incomplete end_row must fail");
                assert!(filler.auto_save().is_err(), "auto_save mid-row must fail");
            }
            filler.push(c_energy, &ev.energy).expect("push energy");
            filler.push(c_label, &ev.label).expect("push label");
            filler.push(c_hits, &ev.hits).expect("push hits");
            filler.end_row().expect("end_row");
            if i == 250 {
                filler.auto_save().expect("mid-stream auto_save");
            }
        }
        assert_eq!(filler.entries(), expected.len() as i64);
        filler.finish().expect("finish");
        file.close().expect("close");
    }

    assert_eq!(read_test_events(output.path(), "dyn/events"), expected);

    // Partial row must be rejected by finish().
    let partial_out = TestRootFile::new("dynamic_tree_filler_partial");
    let mut file = RootFile::create_with_compression(partial_out.path(), crate::Compression::None)
        .expect("create");
    let mut filler = DynamicTreeFiller::new(&mut file, "t").expect("new");
    let c_id = filler.add_column::<i32>("id").expect("col id");
    let _c_x = filler.add_column::<f64>("x").expect("col x");
    filler.push(c_id, &1).expect("push id");
    assert!(filler.finish().is_err(), "finish mid-row must fail");
}
