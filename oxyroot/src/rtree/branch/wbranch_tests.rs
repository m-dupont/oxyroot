// Unit tests of `wbranch.rs` and its `split_prepare` half: pure code
// motion out of the `#[cfg(test)] mod tests` that used to live inline at
// the end of `wbranch.rs`. Wired back as a `#[path]`-declared child
// module of `wbranch`, so `super::*` keeps resolving the same items.

#[cfg(feature = "derive")]
use crate::Branch;
use crate::Marshaler;
use crate::RootFile;
use crate::rbytes::wbuffer::WBuffer;
use crate::rtree::branch::tbranch::TBranch;
use crate::rtree::branch::wbranch::MarshalerIter;
use crate::rtree::leaf::Leaf;

// The #[path]-wired test module is a sibling file of `wbranch.rs`: the
// parent's private `use` bindings (Leaf, WBuffer, RootFile, ...) are not
// re-exported through the `use super::*` glob, so name them explicitly.
// The split-probe helpers and accessors below are exercised only through
// derive-gated tests, so their imports ride the same feature gate.
#[cfg(feature = "derive")]
use crate::root::traits::Named;
use crate::rtree::branch::wbranch::TypedMarshalerIter;
#[cfg(feature = "derive")]
use crate::rtree::branch::wbranch::WSplitBranch;
#[cfg(feature = "derive")]
use crate::rtree::branch::wbranch::split_prepare::leaf_ptr;
#[cfg(feature = "derive")]
use crate::rtree::branch::wbranch::split_prepare::*;
#[cfg(feature = "derive")]
use crate::rtree::branch::wbranch::sync_stl_max_len;
use crate::rtree::tree::WriterTree;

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
/// (which keeps its infallible `-> ()` signature): the `rdict::Error`
/// is deferred to `WBranch::write` and surfaces as
/// `Err(crate::Error::Format(_))` from `WriterTree::write`.
#[test]
fn new_branch_with_invalid_struct_field_defers_error_to_write() {
    use crate::rbytes::{MarshallerKind, StructField};
    use crate::rtree::tree::WriterTree;

    // A minimal manual struct Marshaler carrying one field with an
    // unsupported root_type ("Complex128"): the streamer builder rejects
    // it with `rdict::Error::Unsupported`.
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
        matches!(err, crate::Error::Format(_)),
        "expected crate::Error::Format, got {err:?}"
    );
    assert!(
        err.to_string().contains("Complex128"),
        "error must report the unsupported field type, got `{err}`"
    );
}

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
struct SplitStlEvt {
    id: i32,
    label: String,
    counts: Vec<i32>,
    weights: Vec<f64>,
    flags: Vec<bool>,
    tags: Vec<String>,
}

/// Build the split writer for `SplitStlEvt` named `name` (no entries, no
/// write). The tree must be kept alive for the writer to be usable.
#[cfg(feature = "derive")]
fn make_split_stl<'a>(name: &str) -> (WriterTree<'a>, WSplitBranch<'a>) {
    let mut tree = WriterTree::new("t");
    let split = WSplitBranch::new::<SplitStlEvt>(name, std::iter::empty(), &mut tree, 1)
        .expect("split branch must accept String / Vec<T> fields");
    (tree, split)
}

/// The split validation must ACCEPT the Lot 7b field kinds: a `String`
/// field and 1D `Vec<T>` fields of primitives / `String` elements build
/// without error (both bare `"evt"` and trailing-dot `"evt_dot."`
/// naming).
#[test]
#[cfg(feature = "derive")]
fn split_validation_accepts_string_and_vec_fields() {
    let (tree, split) = make_split_stl("evt");
    assert_eq!(split.children().len(), 6, "one child per field");
    drop(split);
    drop(tree);

    let (tree, split) = make_split_stl("evt_dot.");
    let names: Vec<&str> = split.children().iter().map(|c| c.branch().name()).collect();
    assert_eq!(
        names,
        vec![
            "evt_dot.id",
            "evt_dot.label",
            "evt_dot.counts",
            "evt_dot.weights",
            "evt_dot.flags",
            "evt_dot.tags"
        ],
        "trailing-dot naming must keep the <parent>.<field> convention"
    );
    drop(split);
    drop(tree);
}

/// A struct with a nested custom struct field must be ACCEPTED by
/// `new_branch_with_split` since Lot 7c-1: a nested struct field is
/// split into a `kObjectNode` sub-hierarchy at `split_level > 1` and
/// becomes a single unsplit leaf at `split_level = 1` (both build
/// without error; the `Vec<Inner>` rejection stays, see
/// `split_validation_rejects_vec_of_nested_structs`).
#[test]
#[cfg(feature = "derive")]
fn split_validation_accepts_nested_struct_fields() {
    #[derive(Marshaler)]
    #[oxyroot(class_name = "InnerNS")]
    struct InnerNS {
        x: i32,
    }

    #[derive(Marshaler)]
    #[oxyroot(class_name = "WithNested")]
    struct WithNested {
        id: i32,
        inner: InnerNS,
    }

    // Lot 7c-1: a nested struct field is ACCEPTED (split into a
    // `kObjectNode` at `split_level > 1`, single unsplit leaf at
    // `split_level = 1`): both levels must build without error.
    let mut tree = WriterTree::new("t");
    tree.new_branch_with_split("evt", std::iter::empty::<WithNested>(), 1)
        .expect("nested struct field must be accepted at split_level 1");

    let mut tree = WriterTree::new("t");
    tree.new_branch_with_split("evt", std::iter::empty::<WithNested>(), 99)
        .expect("nested struct field must be accepted at split_level 99");
}

/// Lot 7c-2: a `Vec<Inner>` field is ACCEPTED at every `split_level` —
/// kept a single unsplit leaf at `split_level = 1`, split into a
/// `kSTLNode` + `kSTLMemberNode` hierarchy at `split_level >= 2` — and at
/// depth too (a nested struct whose own field is a `Vec<Inner>`), never a
/// panic nor a silent downgrade.
///
/// This REPLACES the pre-Lot-7c-2 assertion that such a field was
/// rejected: the rejection is now scoped to an element struct whose own
/// fields ROOT cannot split inside a member node (see
/// `split_stl_vec_rejects_an_unsplittable_element_field` below), which is
/// the strict subset of the old behaviour that still holds.
#[test]
#[cfg(feature = "derive")]
fn split_validation_accepts_vec_of_nested_structs() {
    #[derive(Marshaler)]
    #[oxyroot(class_name = "InnerNV")]
    struct InnerNV {
        x: i32,
    }

    #[derive(Marshaler)]
    #[oxyroot(class_name = "WithNestedVec")]
    struct WithNestedVec {
        id: i32,
        inners: Vec<InnerNV>,
    }

    for split_level in [1, 2, 99] {
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", std::iter::empty::<WithNestedVec>(), split_level)
            .unwrap_or_else(|e| panic!("split_level {split_level}: {e:?}"));
    }

    // Accepted at depth too: a nested struct whose own field is a
    // `Vec<Inner>`.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "DeepVecHolder")]
    struct DeepVecHolder {
        inner: WithNestedVec,
    }

    for split_level in [1, 2, 99] {
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", std::iter::empty::<DeepVecHolder>(), split_level)
            .unwrap_or_else(|e| panic!("split_level {split_level}: {e:?}"));
    }
}

/// Lot 7c-2: an element struct of a split `Vec<Inner>` whose own field
/// ROOT cannot write inside a `kSTLMemberNode` column (a nested struct, a
/// `[Sub; N]` of structs or a `Vec<T>`) must still be rejected with
/// `Err(crate::Error::Format(_))`, never a panic nor unverified wire
/// bytes.
#[test]
#[cfg(feature = "derive")]
fn split_stl_vec_rejects_an_unsplittable_element_field() {
    // (a) a nested struct inside `Inner`.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "SubSub")]
    struct SubSub {
        y: i32,
    }
    #[derive(Marshaler)]
    #[oxyroot(class_name = "InnerWithNested")]
    struct InnerWithNested {
        sub: SubSub,
    }
    #[derive(Marshaler)]
    #[oxyroot(class_name = "HolderA")]
    struct HolderA {
        id: i32,
        inners: Vec<InnerWithNested>,
    }
    for split_level in [2, 99] {
        let mut tree = WriterTree::new("t");
        let err = tree
            .new_branch_with_split("evt", std::iter::empty::<HolderA>(), split_level)
            .expect_err("a nested struct inside Inner must be rejected");
        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
    }

    // (b) a `Vec<T>` inside `Inner`.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "InnerWithVec")]
    struct InnerWithVec {
        xs: Vec<i32>,
    }
    #[derive(Marshaler)]
    #[oxyroot(class_name = "HolderB")]
    struct HolderB {
        id: i32,
        inners: Vec<InnerWithVec>,
    }
    for split_level in [2, 99] {
        let mut tree = WriterTree::new("t");
        let err = tree
            .new_branch_with_split("evt", std::iter::empty::<HolderB>(), split_level)
            .expect_err("a Vec<T> inside Inner must be rejected");
        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
    }

    // (c) a `[Sub; N]` inside `Inner`.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "InnerWithArr")]
    struct InnerWithArr {
        subs: [SubSub; 2],
    }
    #[derive(Marshaler)]
    #[oxyroot(class_name = "HolderC")]
    struct HolderC {
        id: i32,
        inners: Vec<InnerWithArr>,
    }
    for split_level in [2, 99] {
        let mut tree = WriterTree::new("t");
        let err = tree
            .new_branch_with_split("evt", std::iter::empty::<HolderC>(), split_level)
            .expect_err("a [Sub; N] inside Inner must be rejected");
        assert!(
            matches!(err, crate::Error::Format(_)),
            "expected crate::Error::Format, got {err:?}"
        );
    }
}

/// Lot 7c-2 depth rule at `split_level = 1`: a top-level `Vec<Inner>`
/// stays a SINGLE unsplit leaf (`fType = 0`, `fStreamerType = 300`,
/// `fSplitLevel = 0`) — no `kSTLNode`, no member columns.
#[test]
#[cfg(feature = "derive")]
fn split_vec_stays_unsplit_at_level_one() {
    #[derive(Marshaler)]
    #[oxyroot(class_name = "HitS1")]
    struct HitS1 {
        det: i32,
    }
    #[derive(Marshaler)]
    #[oxyroot(class_name = "EvtS1")]
    struct EvtS1 {
        id: i32,
        hits: Vec<HitS1>,
    }

    let (tree, split) = make_probe_split::<EvtS1>("evt_s1", 1);
    // Field 1 is `hits`: a single `SplitChild::Leaf`, never a `StlVec`.
    assert_eq!(split.children().len(), 2, "id + hits");
    match &split.children()[1] {
        SplitChild::Leaf { path, child } => {
            assert_eq!(path, &vec![1], "the leaf addresses field 1");
            let te = match child.branch() {
                Branch::Element(te) => te,
                other => panic!("expected a TBranchElement, got {other:?}"),
            };
            assert_eq!(te.btype(), 0, "kLeafNode");
            assert_eq!(te.streamer_type(), 300, "kSTL streamer type");
            assert_eq!(te.branch.split_level, 0, "an unsplit leaf carries 0");
        }
        other => panic!("split_level = 1 must keep Vec<Inner> unsplit, got {other:?}"),
    }
    drop(tree);
    drop(split);
}

/// An unsupported scalar field type must still be rejected. `root_type`
/// is the raw C++ type name string: a manual `Marshaler` descriptor
/// carrying an unknown one (ROOT has no `__int128` streamer) exercises
/// the rejection path (the derive itself would not generate it, since
/// `i128` has no `Marshaler` impl at all).
#[test]
fn split_validation_rejects_unsupported_scalar() {
    use crate::rbytes::{MarshallerKind, StructField};

    struct WithBadScalar;
    impl Marshaler for WithBadScalar {
        fn marshal(&self, _w: &mut WBuffer) -> crate::rbytes::Result<i64> {
            unimplemented!("never marshalled: the branch rejects at construction")
        }
        fn kind() -> MarshallerKind {
            MarshallerKind::Struct {
                fields: vec![
                    StructField {
                        name: "id",
                        root_type: "int32_t",
                        array_len: None,
                        vec: None,
                        nested: None,
                    },
                    StructField {
                        name: "big",
                        root_type: "__int128",
                        array_len: None,
                        vec: None,
                        nested: None,
                    },
                ],
            }
        }
        fn root_code() -> String {
            "WithBadScalar".to_string()
        }
        fn class_name() -> String {
            "WithBadScalar".to_string()
        }
    }

    let mut tree = WriterTree::new("t");
    let err = tree
        .new_branch_with_split("evt", std::iter::empty::<WithBadScalar>(), 1)
        .expect_err("unsupported scalar fields must be rejected");
    assert!(
        matches!(err, crate::Error::Format(_)),
        "expected crate::Error::Format, got {err:?}"
    );
}

/// The STL split children (`label`, `counts`, `weights`, `flags`, `tags`)
/// must carry the ROOT 6.40.06 probe metadata (probe `SplitStlEvt`,
/// `/tmp/lot7b_probe/probe.root`):
///
/// * `fStreamerType = 300` (`kSTL`) for BOTH the string and the vector
///   children (NOT 365 `kSTLstring`),
/// * `fType = 0` (`kLeafNode`) — NOT the vector-split `fType = 4`,
/// * `fEntryOffsetLen = 1000` (the tree default; ROOT's
///   `TBranchElement::Init` sets it for `fStreamerType > kFloat16`),
/// * the child leaf carries `fLenType = 0`, `fType = fStreamerType =
///   300` (ROOT's `TLeafElement` ctor copies `fType = type`, the
///   branch streamer type code), `fLen = 1`, `fIsUnsigned = false`
///   (NOT the primitive child's element-size etype),
/// * `fID` = field index, `fParentName` = struct class name,
///   `fSplitLevel = 0`, struct checksum/class version.
///
/// The primitive child (`id`) must keep the Lot 7a primitive metadata
/// (`fStreamerType = 3`, `fEntryOffsetLen = 0`, leaf `fLenType = 4`,
/// leaf `fType = 3`).
#[test]
#[cfg(feature = "derive")]
fn split_stl_children_carry_probe_metadata() {
    let (tree, split) = make_split_stl("evt");

    let all = crate::rdict::streamers::make_all_streamer_infos_for_marshaler_type::<SplitStlEvt>()
        .expect("SplitStlEvt streamer infos");
    let (chksum, clsver) = (all[0].chksum() as i32, all[0].clsver() as i16);

    // (name, streamer type, entry_offset_len, leaf fLenType, leaf fType)
    // from the ROOT 6.40.06 probe output. The leaf `fType` is the branch
    // `fStreamerType` (ROOT `new TLeafElement(this, name, fID,
    // fStreamerType)`): 3 for `id`, 300 for the five STL children.
    let expected: [(&str, i32, i32, i32, i32); 6] = [
        ("id", 3, 0, 4, 3),
        ("label", 300, 1000, 0, 300),
        ("counts", 300, 1000, 0, 300),
        ("weights", 300, 1000, 0, 300),
        ("flags", 300, 1000, 0, 300),
        ("tags", 300, 1000, 0, 300),
    ];
    for (child, (name, stype, eol, etype, ltype)) in split.children().iter().zip(expected.iter()) {
        let branch = child.branch();
        let te = match branch {
            crate::Branch::Element(te) => te,
            _ => panic!("child must be a TBranchElement"),
        };
        assert_eq!(te.name(), *name, "child name");
        assert_eq!(te.streamer_type(), *stype, "child {} fStreamerType", name);
        assert_eq!(
            te.branch_element_type(),
            crate::rtree::branch::tbranch_element::BranchElementType::Leaf,
            "child {} fType = 0",
            name
        );
        assert_eq!(
            te.element_id(),
            expected.iter().position(|e| e.0 == *name).unwrap() as i32,
            "child {} fID",
            name
        );
        assert_eq!(
            te.parent_name(),
            "SplitStlEvt",
            "child {} fParentName",
            name
        );
        assert_eq!(te.branch.split_level, 0, "child {} fSplitLevel", name);
        assert_eq!(
            te.branch.entry_offset_len, *eol,
            "child {} fEntryOffsetLen (probe)",
            name
        );
        assert_eq!(te.chksum(), chksum, "child {} chksum", name);
        assert_eq!(te.clsver(), clsver, "child {} clsver", name);
        assert_eq!(te.branch.leaves.len(), 1, "child {} one leaf", name);
        let leaf = &te.branch.leaves[0];
        assert_eq!(leaf.name(), *name, "child {} leaf name", name);
        assert_eq!(leaf.title(), *name, "child {} leaf title", name);
        assert_eq!(leaf.len(), 1, "child {} leaf len", name);
        assert_eq!(leaf.etype(), *etype, "child {} leaf fLenType", name);
        assert!(
            !leaf.tleaf().is_unsigned(),
            "child {} leaf fIsUnsigned = false",
            name
        );
        if let Leaf::Element(le) = leaf {
            assert_eq!(
                le.id(),
                expected.iter().position(|e| e.0 == *name).unwrap() as i32,
                "child {} leaf fID",
                name
            );
            assert_eq!(le.ltype(), *ltype, "child {} leaf fType", name);
        } else {
            panic!("child {} leaf must be a TLeafElement", name);
        }
    }

    drop(split);
    drop(tree);
}

/// AC5: the split path must never let the maximum entry byte size
/// overwrite the basket's `fNevBufSize` (`nev_size`): a basket holding a
/// single `String` entry larger than 1000 bytes keeps `fNevBufSize ==
/// 1000` (the branch `fEntryOffsetLen`, ROOT's `TBasket.cxx` ctor
/// convention), the entry is not split mid-entry, and the offset table
/// stays exact.
#[test]
#[cfg(feature = "derive")]
fn split_basket_nev_size_stays_exact_for_large_entries() {
    #[derive(Marshaler)]
    #[oxyroot(class_name = "SplitStlEvt")]
    struct SplitStlEvt {
        label: String,
        counts: Vec<i32>,
    }

    let big = "x".repeat(1500);
    let items = [
        SplitStlEvt {
            label: "small".to_string(),
            counts: vec![1],
        },
        SplitStlEvt {
            label: "another small one".to_string(),
            counts: vec![2, 3],
        },
        SplitStlEvt {
            label: big.clone(),
            counts: vec![],
        },
    ];

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_split_nevsize_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t");
        // Drive the entries through the real production path: the tree
        // registers the split parent and pulls one entry per iteration
        // (flushing the child baskets at tree close). Three entries, the
        // third carrying a >1000-byte single `String`. The entry is NOT
        // split mid-entry (ROOT cannot either): the basket buffer simply
        // grows past `basket_size` and flushes at tree close.
        tree.new_branch_with_split("evt", items, 1)
            .expect("String/Vec<i32> fields must be accepted");
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish");
    }

    // The `label` basket must carry `fNevBufSize == 1000` (the child's
    // `fEntryOffsetLen`), NOT the clobbered maximum entry byte size
    // (1511 = 1500 + the 11-byte >254 framing), and `fNevBuf == 3`.
    let (bufsize, nevbufsize, nevbuf) = read_single_basket_header(&path, "label");
    assert_eq!(bufsize, 32768, "basket fBufferSize (tree default)");
    assert_eq!(
        nevbufsize, 1000,
        "basket fNevBufSize must stay at fEntryOffsetLen (1000), \
             not the entry size"
    );
    assert_eq!(nevbuf, 3, "basket fNevBuf = 3 entries");

    let _ = std::fs::remove_file(&path);
}

/// AC5: a basket with more than 1000 entries must grow its offset table
/// like ROOT's `TBasket::Update` (`max(10, 2 * fNevBufSize)`) instead of
/// indexing out of bounds, the serialized offset table must be exact, and
/// every entry must be readable back through oxyroot's own reader.
#[test]
#[cfg(feature = "derive")]
fn split_basket_offset_table_grows_beyond_1000_entries() {
    #[derive(Marshaler)]
    #[oxyroot(class_name = "ManyVec")]
    struct ManyVec {
        counts: Vec<i32>,
    }

    // 1200 entries: more than the initial 1000-slot offset table, so
    // `WBasket::update` must grow it to 2000 (ROOT's `TBasket::Update`
    // doubling policy: `max(10, 2 * fNevBufSize)`).
    let n_entries = 1200usize;
    let items: Vec<ManyVec> = (0..n_entries)
        .map(|i| ManyVec {
            counts: vec![i as i32; (i % 3) + 1],
        })
        .collect();

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_split_offsets_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t");
        // Drive the 1200 entries through the real production path (the
        // tree pulls one entry per iteration and flushes the child
        // baskets at tree close).
        tree.new_branch_with_split("evt", items, 1)
            .expect("Vec<i32> field must be accepted");
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish");

        // The single `counts` basket must carry the grown offset table:
        // `fNevBufSize == 2000` (1000 doubled once, ROOT's
        // `TBasket::Update` policy) and `fNevBuf == 1200`.
        let (_bufsize, nevbufsize, nevbuf) = read_single_basket_header(&path, "counts");
        assert_eq!(
            nevbufsize, 2000,
            "offset table must grow to 2 * 1000 (ROOT TBasket::Update)"
        );
        assert_eq!(nevbuf, n_entries as i32, "basket fNevBuf");

        // Read the file back through oxyroot's reader: every entry of
        // the child branch must be readable with the exact values, which
        // only works if the offset table and the basket header are
        // consistent.
        let mut f = RootFile::open(&path).expect("reopen");
        let tree = f.get_tree("t").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");
        let counts = parent.branch("counts").expect("branch counts");
        let read: Vec<Vec<i32>> = counts
            .as_iter::<Vec<i32>>()
            .expect("counts column iterator")
            .collect();
        assert_eq!(read.len(), n_entries, "all entries readable");
        for (i, v) in read.iter().enumerate() {
            assert_eq!(v, &vec![i as i32; (i % 3) + 1], "entry {} values", i);
        }
        drop(tree);
        drop(f);

        let _ = std::fs::remove_file(&path);
    }
}

/// Read the header of the first `TBasket` of the `name` child branch of
/// the split parent `evt` of the tree `t` in the file at `path`, and
/// return `(fBufferSize, fNevBufSize, fNevBuf)`.
///
/// Basket keys are NOT part of the file directory key list (they live in
/// the branch's own `fBasketSeek` / `fBasketBytes` tables), so the basket
/// is located through the branch metadata: the tree's child branch
/// `evt` -> `name`, whose `basket_seek[0]` is the absolute offset of the
/// first basket key and `basket_bytes[0]` its total length. The decoded
/// `Basket` header fields (`nev_buf`, `nev_size`, `buf_size`) are then
/// asserted directly (in-crate test: the fields are `pub(crate)`).
#[cfg(feature = "derive")]
fn read_single_basket_header(path: &std::path::Path, name: &str) -> (i32, i32, i32) {
    use crate::rtree::basket::Basket;

    let mut f = RootFile::open(path).expect("reopen for basket header");
    let tree = f.get_tree("t").expect("get tree");
    let parent = tree.branch("evt").expect("branch evt");
    let child = parent.branch(name).expect("child branch");
    let tb = child.tbranch();
    assert!(!tb.basket_seek.is_empty(), "child {} has a basket", name);
    assert_eq!(
        tb.basket_seek.len(),
        tb.basket_bytes.len(),
        "child {} basket tables aligned",
        name
    );

    let mut reader = tb.reader().clone().expect("child branch reader");
    let payload = reader
        .read_at(tb.basket_seek[0] as u64, tb.basket_bytes[0] as u64)
        .expect("read basket payload");
    let mut r = crate::RBuffer::new(&payload, 0);
    let basket: Basket = r
        .read_object_into::<Basket>()
        .expect("decode basket header");
    (basket.buf_size, basket.nev_size, basket.nev_buf)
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
struct ProbeHit {
    det: i32,
    edep: f32,
    tag: String,
}

/// Probe-mirror middle struct: `Mid { int mid_id; Hit inner }`.
#[cfg(feature = "derive")]
#[derive(Marshaler, Clone)]
#[oxyroot(class_name = "Mid")]
struct ProbeMid {
    mid_id: i32,
    inner: ProbeHit,
}

/// Probe-mirror top struct: `NestedEvt { int id; Hit primary; Mid mid;
/// Hit pair[2] }` — a nested struct, a deeper nested struct and a
/// `[Inner; 2]` fixed array.
#[cfg(feature = "derive")]
#[derive(Marshaler, Clone)]
#[oxyroot(class_name = "NestedEvt")]
struct ProbeNestedEvt {
    id: i32,
    primary: ProbeHit,
    mid: ProbeMid,
    pair: [ProbeHit; 2],
}

/// 3-level chain mirroring the deep probe: `Outer { int oid; Mid mid }`
/// where `Mid` itself carries a nested `Hit` (path depth 3).
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "Outer")]
struct ProbeOuter {
    oid: i32,
    mid: ProbeMid,
}

/// Build the split writer for `U` named `name` at `split_level` (no
/// entries). The tree must be kept alive for the writer to be usable.
#[cfg(feature = "derive")]
fn make_probe_split<'a, U>(name: &str, split_level: i32) -> (WriterTree<'a>, WSplitBranch<'a>)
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
fn probe_streamers<T: Marshaler>() -> Vec<crate::rdict::StreamerInfo> {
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
struct Hit7c2 {
    det: i32,
    edep: f32,
    pos: [f32; 2],
    tag: String,
}

/// The nested holder of the Lot 7c-2 probe (`Mid` equivalent).
#[derive(Marshaler)]
#[cfg(feature = "derive")]
#[oxyroot(class_name = "Mid7c2")]
struct Mid7c2 {
    mid_id: i32,
    sub_hits: Vec<Hit7c2>,
}

/// The top-level struct of the Lot 7c-2 probe (`VecEvt` equivalent).
#[derive(Marshaler)]
#[cfg(feature = "derive")]
#[oxyroot(class_name = "VecEvt7c2")]
struct VecEvt7c2 {
    id: i32,
    hits: Vec<Hit7c2>,
    mid: Mid7c2,
}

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

/// Assert the exact probe metadata of a leaf `TBranchElement` child.
/// `leaf` is `(name, stype, eol, fID, leaf_len, leaf_lentype, leaf_ltype,
/// chksum, clsver, spl)`: `spl` is the expected `fSplitLevel` —
/// `parent_level - 1` for a direct child of a split parent (probe
/// `evt_s99.id` = 98 at parent 99), 0 for a leaf inside a `kObjectNode`
/// and for `[Inner; N]` (ROOT `CannotSplit` never splits it).
#[cfg(feature = "derive")]
fn assert_probe_leaf(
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

/// End-to-end roundtrip: write split nested-struct trees (3 entries, no
/// compression) and read them back through oxyroot's own reader with exact
/// field equality. Two hierarchies are exercised:
///
/// * `split_level = 1` (probe `evt_s1`): the nested struct fields are
///   SINGLE unsplit leaf `TBranchElement`s carrying the whole struct as one
///   `write_struct_nested_member` class-buffer frame per entry, and the
///   `[Inner; 2]` field is N consecutive per-element frames;
/// * `split_level = 99` (probe `evt_s99`): the nested struct fields split
///   into `kObjectNode` sub-branches whose leaves are read back through
///   the regular primitive / string readers (`primary.det`,
///   `mid.inner.tag`, ...), while `[Inner; 2]` stays an unsplit leaf.
///
/// The probe structs have no derived `Unmarshaler` (derive only generates
/// `Marshaler`), so the read-back decodes the baskets manually, mirroring
/// the derive's marshal order exactly (the `get_basket` pattern of the 104
/// differential tests).
#[test]
#[cfg(feature = "derive")]
fn split_nested_roundtrip_through_reader() {
    let items = [
        ProbeNestedEvt {
            id: 1,
            primary: ProbeHit {
                det: 10,
                edep: 1.5,
                tag: "a".to_string(),
            },
            mid: ProbeMid {
                mid_id: 100,
                inner: ProbeHit {
                    det: 11,
                    edep: 2.5,
                    tag: "bb".to_string(),
                },
            },
            pair: [
                ProbeHit {
                    det: 12,
                    edep: 3.5,
                    tag: "ccc".to_string(),
                },
                ProbeHit {
                    det: 13,
                    edep: 4.5,
                    tag: "dddd".to_string(),
                },
            ],
        },
        ProbeNestedEvt {
            id: 2,
            primary: ProbeHit {
                det: 20,
                edep: 5.5,
                tag: "".to_string(),
            },
            mid: ProbeMid {
                mid_id: 200,
                inner: ProbeHit {
                    det: 21,
                    edep: 6.5,
                    tag: "x".to_string(),
                },
            },
            pair: [
                ProbeHit {
                    det: 22,
                    edep: 7.5,
                    tag: "y".to_string(),
                },
                ProbeHit {
                    det: 23,
                    edep: 8.5,
                    tag: "zz".to_string(),
                },
            ],
        },
        ProbeNestedEvt {
            id: 3,
            primary: ProbeHit {
                det: 30,
                edep: 9.5,
                tag: "longer tag value here".to_string(),
            },
            mid: ProbeMid {
                mid_id: 300,
                inner: ProbeHit {
                    det: 31,
                    edep: 10.5,
                    tag: "z".to_string(),
                },
            },
            pair: [
                ProbeHit {
                    det: 32,
                    edep: 11.5,
                    tag: "q".to_string(),
                },
                ProbeHit {
                    det: 33,
                    edep: 12.5,
                    tag: "w".to_string(),
                },
            ],
        },
    ];

    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_split_nested_rt_{}.root",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    {
        let mut file = RootFile::create(&path).expect("create");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t");
        tree.new_branch_with_split("evt", items.iter().cloned(), 1)
            .expect("nested fields accepted");
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
    }

    {
        let mut f = RootFile::open(&path).expect("reopen");
        let tree = f.get_tree("t").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");

        // Mirror decode of the `pair[2]` leaf: N consecutive
        // `write_struct_nested_array_member` class-buffer frames
        // (`read_struct_nested_member` verifies the masked count and
        // the class version).
        let decode_hit = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeHit> {
            let det = r.read_i32()?;
            let edep = r.read_f32()?;
            let tag = r.read_stl_string_member()?;
            Ok(ProbeHit { det, edep, tag })
        };
        let pair = parent.branch("pair[2]").expect("pair[2] branch");
        let read_pair: Vec<[ProbeHit; 2]> = pair
            .get_basket(|r| {
                let a = r.read_struct_nested_member(decode_hit)?;
                let b = r.read_struct_nested_member(decode_hit)?;
                Ok([a, b])
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("pair[2] basket");
        assert_eq!(read_pair.len(), 3);
        for (i, got) in read_pair.iter().enumerate() {
            assert_eq!(got[0].det, items[i].pair[0].det, "entry {} pair[0].det", i);
            assert_eq!(
                got[0].edep, items[i].pair[0].edep,
                "entry {} pair[0].edep",
                i
            );
            assert_eq!(got[0].tag, items[i].pair[0].tag, "entry {} pair[0].tag", i);
            assert_eq!(got[1].det, items[i].pair[1].det, "entry {} pair[1].det", i);
            assert_eq!(
                got[1].edep, items[i].pair[1].edep,
                "entry {} pair[1].edep",
                i
            );
            assert_eq!(got[1].tag, items[i].pair[1].tag, "entry {} pair[1].tag", i);
        }

        // Mirror decode of the unsplit `primary` whole-struct frame
        // (`write_struct_nested_member` class-buffer framing): at
        // split_level 1 the nested field is a SINGLE leaf branch named
        // after the field (probe `evt_s1`).
        let primary = parent.branch("primary").expect("primary branch");
        let read_primary: Vec<ProbeHit> = primary
            .get_basket(|r| r.read_struct_nested_member(decode_hit))
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("primary basket");
        assert_eq!(read_primary.len(), 3);
        for (i, got) in read_primary.iter().enumerate() {
            assert_eq!(got.det, items[i].primary.det, "entry {} primary.det", i);
            assert_eq!(got.edep, items[i].primary.edep, "entry {} primary.edep", i);
            assert_eq!(got.tag, items[i].primary.tag, "entry {} primary.tag", i);
        }

        // Mirror decode of the unsplit `mid` whole-struct frame (the
        // nested `Mid` carries a nested `Hit` member: the recursion
        // writes the same frame per level).
        let decode_mid = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeMid> {
            let mid_id = r.read_i32()?;
            let inner = r.read_struct_nested_member(decode_hit)?;
            Ok(ProbeMid { mid_id, inner })
        };
        let mid = parent.branch("mid").expect("mid branch");
        let read_mid: Vec<ProbeMid> = mid
            .get_basket(|r| r.read_struct_nested_member(decode_mid))
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("mid basket");
        assert_eq!(read_mid.len(), 3);
        for (i, got) in read_mid.iter().enumerate() {
            assert_eq!(got.mid_id, items[i].mid.mid_id, "entry {} mid.mid_id", i);
            assert_eq!(
                got.inner.det, items[i].mid.inner.det,
                "entry {} mid.inner.det",
                i
            );
            assert_eq!(
                got.inner.edep, items[i].mid.inner.edep,
                "entry {} mid.inner.edep",
                i
            );
            assert_eq!(
                got.inner.tag, items[i].mid.inner.tag,
                "entry {} mid.inner.tag",
                i
            );
        }

        drop(tree);
        drop(f);
    }

    // --- split_level = 99: the nested fields split into kObjectNode
    // sub-branches; the leaves read back through the regular readers.
    {
        let mut file = RootFile::create(&path).expect("create 99");
        file.set_compression(crate::Compression::None)
            .expect("compression");
        let mut tree = WriterTree::new("t99");
        tree.new_branch_with_split("evt", items.iter().cloned(), 99)
            .expect("nested fields accepted");
        tree.write(&mut file).expect("write");
        file.finish().expect("finish");
    }

    {
        let mut f = RootFile::open(&path).expect("reopen 99");
        let tree = f.get_tree("t99").expect("get tree");
        let parent = tree.branch("evt").expect("branch evt");

        // `[Inner; 2]` stays an unsplit leaf at any split level.
        let decode_hit = |r: &mut crate::RBuffer| -> oxyroot::MarshallerResult<ProbeHit> {
            let det = r.read_i32()?;
            let edep = r.read_f32()?;
            let tag = r.read_stl_string_member()?;
            Ok(ProbeHit { det, edep, tag })
        };
        let pair = parent.branch("pair[2]").expect("pair[2] branch");
        let read_pair: Vec<[ProbeHit; 2]> = pair
            .get_basket(|r| {
                let a = r.read_struct_nested_member(decode_hit)?;
                let b = r.read_struct_nested_member(decode_hit)?;
                Ok([a, b])
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .expect("pair[2] basket");
        assert_eq!(read_pair.len(), 3);
        for (i, got) in read_pair.iter().enumerate() {
            assert_eq!(got[0].det, items[i].pair[0].det, "entry {} pair[0].det", i);
            assert_eq!(
                got[0].edep, items[i].pair[0].edep,
                "entry {} pair[0].edep",
                i
            );
            assert_eq!(got[0].tag, items[i].pair[0].tag, "entry {} pair[0].tag", i);
            assert_eq!(got[1].det, items[i].pair[1].det, "entry {} pair[1].det", i);
            assert_eq!(
                got[1].edep, items[i].pair[1].edep,
                "entry {} pair[1].edep",
                i
            );
            assert_eq!(got[1].tag, items[i].pair[1].tag, "entry {} pair[1].tag", i);
        }

        // The `kObjectNode` leaf paths read back the exact split values
        // through the regular primitive / string readers.
        let det = parent
            .branch("primary.det")
            .expect("primary.det leaf branch");
        let read_det: Vec<i32> = det.as_iter::<i32>().expect("det iterator").collect();
        assert_eq!(read_det.len(), 3);
        for (i, got) in read_det.iter().enumerate() {
            assert_eq!(*got, items[i].primary.det, "entry {} primary.det", i);
        }
        let tag = parent
            .branch("primary.tag")
            .expect("primary.tag leaf branch");
        let read_tag: Vec<String> = tag.as_iter::<String>().expect("tag iterator").collect();
        assert_eq!(read_tag.len(), 3);
        for (i, got) in read_tag.iter().enumerate() {
            assert_eq!(got, &items[i].primary.tag, "entry {} primary.tag", i);
        }
        let mid_id = parent.branch("mid.mid_id").expect("mid.mid_id leaf branch");
        let read_mid_id: Vec<i32> = mid_id.as_iter::<i32>().expect("mid_id iterator").collect();
        assert_eq!(read_mid_id.len(), 3);
        for (i, got) in read_mid_id.iter().enumerate() {
            assert_eq!(*got, items[i].mid.mid_id, "entry {} mid.mid_id", i);
        }
        // The ELIDED `mid.inner` nested member of the `mid` kObjectNode
        // is unrolled into three leaf columns read back through the
        // regular primitive / string readers.
        let mid_inner_det = parent
            .branch("mid.inner.det")
            .expect("mid.inner.det leaf branch");
        let read_mid_inner_det: Vec<i32> = mid_inner_det
            .as_iter::<i32>()
            .expect("mid.inner.det iterator")
            .collect();
        assert_eq!(read_mid_inner_det.len(), 3);
        for (i, got) in read_mid_inner_det.iter().enumerate() {
            assert_eq!(*got, items[i].mid.inner.det, "entry {} mid.inner.det", i);
        }
        let mid_inner_edep = parent
            .branch("mid.inner.edep")
            .expect("mid.inner.edep leaf branch");
        let read_mid_inner_edep: Vec<f32> = mid_inner_edep
            .as_iter::<f32>()
            .expect("mid.inner.edep iterator")
            .collect();
        assert_eq!(read_mid_inner_edep.len(), 3);
        for (i, got) in read_mid_inner_edep.iter().enumerate() {
            assert_eq!(*got, items[i].mid.inner.edep, "entry {} mid.inner.edep", i);
        }
        let mid_inner_tag = parent
            .branch("mid.inner.tag")
            .expect("mid.inner.tag leaf branch");
        let read_mid_inner_tag: Vec<String> = mid_inner_tag
            .as_iter::<String>()
            .expect("mid.inner.tag iterator")
            .collect();
        assert_eq!(read_mid_inner_tag.len(), 3);
        for (i, got) in read_mid_inner_tag.iter().enumerate() {
            assert_eq!(got, &items[i].mid.inner.tag, "entry {} mid.inner.tag", i);
        }

        drop(tree);
        drop(f);
    }

    let _ = std::fs::remove_file(&path);
}
