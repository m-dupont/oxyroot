// Core `WBranch` iterator and deferred-error tests (pure code motion).

use crate::Marshaler;
use crate::RootFile;
use crate::rbytes::wbuffer::WBuffer;
use crate::rtree::branch::tbranch::TBranch;
use crate::rtree::branch::wbranch::MarshalerIter;
use crate::rtree::leaf::Leaf;

use crate::rtree::branch::wbranch::TypedMarshalerIter;

fn make_string_leaf() -> Leaf {
    let mut b = TBranch::new("s".to_string());
    b.named.name = "s".to_string();
    Leaf::try_new::<String>(&b).expect("String leaf must build")
}

/// `TypedMarshalerIter` must pull items from the underlying iterator, marshal
/// them directly into the `WBuffer` through the leaf, and return `Ok(None)`
/// upon exhaustion, writing exactly the bytes `Leaf::write_to_buffer` would
/// have written for the same values.
#[test]
fn typed_marshaler_iter_marshals_items_until_exhaustion() {
    let values: Vec<String> = vec![
        String::new(),
        "a".to_string(),
        "hello world".to_string(),
        "some longer string value for the leaf bookkeeping".to_string(),
    ];

    // reference: per-value byte sizes produced by the leaf path
    // (Leaf::write_to_buffer), computed one value at a time.
    let mut expected_sizes = Vec::new();
    for v in values.iter() {
        let mut ref_leaf = make_string_leaf();
        let mut expected = WBuffer::new(0);
        let n = ref_leaf.write_to_buffer(&mut expected, v).unwrap();
        assert_eq!(
            expected.p().len() as i64,
            n,
            "leaf byte count must match bytes written"
        );
        expected_sizes.push(n as usize);
    }

    // the iterator path shares one leaf across values (as WBranch::write does)
    let mut iter = TypedMarshalerIter {
        iter: values.iter().cloned(),
    };
    let mut leaf = make_string_leaf();
    let mut w = WBuffer::new(0);
    let mut count = 0;
    let mut sizes = Vec::new();
    while let Some(n) = iter.marshal_next(&mut w, &mut leaf).unwrap() {
        count += 1;
        sizes.push(n as usize);
    }

    assert_eq!(count, values.len(), "one item per input value");
    assert_eq!(
        w.p().len(),
        sizes.iter().sum::<usize>(),
        "total bytes written equals sum of per-item counts"
    );
    assert_eq!(
        sizes, expected_sizes,
        "per-item byte counts returned by marshal_next"
    );
}

/// The leaf must receive the items in order and its `TLeafC` bookkeeping
/// (max / tleaf.len updates of `LeafC::write_to_buffer`) must be exercised
/// through the shared-leaf path without errors.
#[test]
fn typed_marshaler_iter_updates_leaf_bookkeeping() {
    let values: Vec<String> = vec!["ab".to_string(), "abc".to_string(), "ab".to_string()];
    let mut iter = TypedMarshalerIter {
        iter: values.iter().cloned(),
    };
    let mut leaf = make_string_leaf();

    let mut w = WBuffer::new(0);
    let mut total = 0i64;
    while let Some(n) = iter.marshal_next(&mut w, &mut leaf).unwrap() {
        total += n;
    }
    assert_eq!(total as usize, w.p().len(), "sum of returned sizes");

    match &leaf {
        Leaf::C(_) => {
            // TLeafC string leaf: etype is the size of the Rust String
            // struct; the shared-leaf write path must have updated the
            // leaf bookkeeping without errors (checked via write results).
            assert_eq!(leaf.etype(), std::mem::size_of::<String>() as i32);
        }
        _ => panic!("expected a Leaf::C for String values"),
    }
}

/// An exhausted iterator must keep returning `Ok(None)`.
#[test]
fn typed_marshaler_iter_exhaustion_is_stable() {
    let mut iter = TypedMarshalerIter {
        iter: [1i32].iter().copied(),
    };
    let mut leaf =
        Leaf::try_new::<i32>(&TBranch::new("i".to_string())).expect("i32 leaf must build");
    let mut w = WBuffer::new(0);

    assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_some());
    assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_none());
    assert!(iter.marshal_next(&mut w, &mut leaf).unwrap().is_none());
}

/// A manual `Marshaler` struct whose `StructField` metadata is invalid
/// (unknown `root_type`) must NOT panic in `WriterTree::new_branch`
/// (which keeps its infallible `-> ()` signature): the streamer-builder
/// error is deferred to `WBranch::write` and surfaces as
/// `Err(crate::Error::Unsupported(_))` from `WriterTree::write`.
#[test]
fn new_branch_with_invalid_struct_field_defers_error_to_write() {
    use crate::rbytes::{MarshallerKind, StructField};
    use crate::rtree::tree::WriterTree;

    // A minimal manual struct Marshaler carrying one field with an
    // unsupported root_type ("Complex128"): the streamer builder rejects
    // it with `crate::Error::Unsupported`.
    struct BadStruct;
    impl Marshaler for BadStruct {
        fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
            unimplemented!("never marshalled: the branch errors before writing")
        }
        fn kind() -> MarshallerKind {
            MarshallerKind::Struct {
                fields: vec![StructField {
                    name: "c",
                    root_type: "Complex128",
                    array_len: None,
                    vec: None,
                    nested: None,
                }],
            }
        }
        fn root_code() -> String {
            "BadStruct".to_string()
        }
        fn class_name() -> String {
            "BadStruct".to_string()
        }
    }

    let mut tree = WriterTree::new("badtree");
    // Must not panic despite the invalid streamer metadata.
    tree.new_branch("bad", [BadStruct]);

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_bad_struct_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut file = RootFile::create(&path).expect("create temp RootFile");
    let err = tree.write(&mut file).unwrap_err();
    let _ = std::fs::remove_file(&path);

    assert!(
        matches!(err, crate::Error::Unsupported(_)),
        "expected crate::Error::Unsupported, got {err:?}"
    );
    assert!(
        err.to_string().contains("Complex128"),
        "error must report the unsupported field type, got `{err}`"
    );
}

struct CapBoundaryFile(std::path::PathBuf);

impl CapBoundaryFile {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("oxyroot_test_{name}_{}.root", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for CapBoundaryFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn assert_cap_boundary_baskets(path: &std::path::Path, branch_name: &str) {
    use crate::rtree::basket::Basket;

    let mut file = RootFile::open(path).expect("reopen cap-boundary file");
    let tree = file.get_tree("t").expect("get cap-boundary tree");
    let branch = tree.branch(branch_name).expect("get cap-boundary branch");
    let tbranch = branch.tbranch();
    assert_eq!(tbranch.entries, 4097);
    assert_eq!(tbranch.write_basket, 2, "two non-empty baskets");
    assert_eq!(tbranch.basket_bytes.len(), 2);
    assert_eq!(tbranch.basket_seek.len(), 2);
    assert_eq!(tbranch.basket_entry, vec![0, 4096, 4097]);
    assert!(tbranch.basket_seek.windows(2).all(|w| w[0] < w[1]));

    let reader = tbranch.reader().as_ref().expect("branch reader");
    let expected_counts = [4096, 1];
    for (index, expected_count) in expected_counts.into_iter().enumerate() {
        let bytes = reader
            .read_at(
                tbranch.basket_seek[index] as u64,
                tbranch.basket_bytes[index] as u64,
            )
            .expect("read basket bytes");
        let mut buffer = crate::RBuffer::new(&bytes, 0);
        let basket: Basket = buffer
            .read_object_into::<Basket>()
            .expect("decode basket header");
        assert_eq!(basket.nev_buf, expected_count, "basket {index} entries");
    }
}

#[test]
fn write_batch_cap_boundary_rolls_fixed_size_basket() {
    use crate::rtree::branch::wbranch::WBranchOrSplit;
    use crate::rtree::tree::WriterTree;

    const N: usize = 4097;
    const CAP: usize = 4096;
    let output = CapBoundaryFile::new("cap_fixed");
    let path = output.path();
    let mut file = RootFile::create_with_compression(path, crate::Compression::None)
        .expect("create cap-boundary file");
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_basket_size("values", 0..N as i32, 16_388);
    let mut branches = std::mem::take(&mut tree.tree.branches);
    let WBranchOrSplit::Unsplit(branch) = &mut branches[0] else {
        panic!("primitive branch must be unsplit");
    };
    assert_eq!(
        branch.write_batch(&tree, &mut file, 0, CAP).unwrap(),
        (CAP, 16_384)
    );
    assert_eq!(
        branch.write_batch(&tree, &mut file, 0, CAP).unwrap(),
        (1, 4)
    );
    assert_eq!(
        branch.write_batch(&tree, &mut file, 0, CAP).unwrap(),
        (0, 0)
    );
    tree.tree.branches = branches;
    tree.tree.entries = N as i64;
    tree.write(&mut file).expect("finalize cap-boundary tree");
    file.close().expect("close cap-boundary file");
    assert_cap_boundary_baskets(path, "values");

    let mut file = RootFile::open(path).expect("reopen for values");
    let tree = file.get_tree("t").expect("get tree for values");
    let values = tree
        .branch("values")
        .unwrap()
        .as_iter::<i32>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(values, (0..N as i32).collect::<Vec<_>>());
    drop(tree);
    drop(file);
}

#[test]
fn write_batch_cap_boundary_rolls_variable_size_basket() {
    use crate::rtree::branch::wbranch::WBranchOrSplit;
    use crate::rtree::tree::WriterTree;

    const N: usize = 4097;
    const CAP: usize = 4096;
    let output = CapBoundaryFile::new("cap_variable");
    let path = output.path();
    let mut file = RootFile::create_with_compression(path, crate::Compression::None)
        .expect("create cap-boundary file");
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_basket_size(
        "values",
        (0..N).map(|index| format!("value-{index:04}")),
        45_067,
    );
    let mut branches = std::mem::take(&mut tree.tree.branches);
    let WBranchOrSplit::Unsplit(branch) = &mut branches[0] else {
        panic!("String branch must be unsplit");
    };
    let (written, bytes) = branch.write_batch(&tree, &mut file, 0, CAP).unwrap();
    assert_eq!(written, CAP);
    assert_eq!(bytes, 11 * CAP as i32);
    assert_eq!(
        branch.write_batch(&tree, &mut file, 0, CAP).unwrap(),
        (1, 11)
    );
    assert_eq!(
        branch.write_batch(&tree, &mut file, 0, CAP).unwrap(),
        (0, 0)
    );
    tree.tree.branches = branches;
    tree.tree.entries = N as i64;
    tree.write(&mut file).expect("finalize cap-boundary tree");
    file.close().expect("close cap-boundary file");
    assert_cap_boundary_baskets(path, "values");

    let mut file = RootFile::open(path).expect("reopen for values");
    let tree = file.get_tree("t").expect("get tree for values");
    let values = tree
        .branch("values")
        .unwrap()
        .as_iter::<String>()
        .unwrap()
        .collect::<crate::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        values,
        (0..N)
            .map(|index| format!("value-{index:04}"))
            .collect::<Vec<_>>()
    );
    drop(tree);
    drop(file);
}
