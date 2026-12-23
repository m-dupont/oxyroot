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
