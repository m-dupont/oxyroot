// Split validation, STL-child metadata and basket tests.

use super::common::*;
#[cfg(feature = "derive")]
use crate as oxyroot;
use crate::Branch;
use crate::Marshaler;
use crate::RootFile;
use crate::rbytes::wbuffer::WBuffer;
use crate::root::traits::Named;
use crate::rtree::branch::wbranch::split_prepare::*;
use crate::rtree::leaf::Leaf;
use crate::rtree::tree::WriterTree;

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
    assert_eq!(bufsize, 256 * 1024, "basket fBufferSize (tree default)");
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
            .collect::<crate::Result<Vec<_>>>()
            .expect("counts entries ok");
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

    let reader = tb.reader().clone().expect("child branch reader");
    let payload = reader
        .read_at(tb.basket_seek[0] as u64, tb.basket_bytes[0] as u64)
        .expect("read basket payload");
    let mut r = crate::RBuffer::new(&payload, 0);
    let basket: Basket = r
        .read_object_into::<Basket>()
        .expect("decode basket header");
    (basket.buf_size, basket.nev_size, basket.nev_buf)
}
