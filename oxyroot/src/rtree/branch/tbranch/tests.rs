use super::projection::{
    MultiLeafFieldKind, MultiLeafProjection, MultiLeafSchemaEntry, decode_count_value,
    extract_dynamic_count_name, extract_projected_leaf_entries,
};
use super::{DEFAULT_BASKET_SIZE, MIN_BASKET_SIZE, TBranch, clamp_basket_size};
use crate::rbytes::Unmarshaler;
use crate::rbytes::wbuffer::WBuffer;
use crate::rtree::basket::Basket;
use crate::rtree::leaf::Leaf;
use crate::rtree::leaf::{LeafElement, LeafF, TLeaf};
use crate::{Branch, Marshaler, RBuffer};
use std::sync::Arc;

/// Truncated or malformed input to `TBranch::unmarshal` must return
/// `Err`, never panic.
#[test]
fn tbranch_unmarshal_truncated_returns_error() {
    // empty buffer: read_header fails with Err
    let mut r = RBuffer::new(&[], 0);
    let err = TBranch::default().unmarshal(&mut r).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );

    // a few bytes only: the TNamed sub-object read must fail with Err
    let buf = [0_u8; 8];
    let mut r = RBuffer::new(&buf, 0);
    let err = TBranch::default().unmarshal(&mut r).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// `TBranch::marshal` with sub-branches used to hit `unimplemented!()`;
/// Lot 7a made it serialize `fBranches` as a `TObjArray` of the
/// sub-branches (ROOT `TBranch::Streamer` does the same), so the
/// serialization must now round-trip: the sub-branch names survive a
/// marshal / unmarshal cycle. The branch is seeded like a freshly
/// created split parent (`basket_entry = [0]`, `write_basket = 0`,
/// `max_baskets` default) so the basket tables marshal cleanly.
#[test]
fn tbranch_marshal_with_branches_round_trips() {
    let mut branch = TBranch::default();
    // any Branch variant is enough to make `branches` non-empty
    let mut sub = TBranch::new("sub".to_string());
    // the sub-branch is marshalled as a `TObjArray` member, so it needs
    // the same seeded basket tables as the parent (see below)
    sub.basket_bytes.push(0);
    sub.basket_entry.push(0);
    sub.basket_seek.push(0);
    sub.max_baskets = 1;
    branch.branches.push(Branch::Base(sub));
    // `TBranch::marshal` slices `basket_bytes[0..write_basket]`,
    // `basket_entry[0..write_basket + 1]` and
    // `basket_seek[0..write_basket]`; seed the tables exactly like a
    // freshly created, not-yet-flushed branch (as `WBranch::new` does).
    branch.basket_bytes.push(0);
    branch.basket_entry.push(0);
    branch.basket_seek.push(0);
    branch.max_baskets = 1;

    let mut w = WBuffer::new(0);
    branch.marshal(&mut w).expect("marshal with branches");
    let bytes = w.buffer();
    assert!(!bytes.is_empty(), "marshal must write bytes");

    let mut r = RBuffer::new(&bytes, 0);
    let mut back = TBranch::default();
    back.unmarshal(&mut r).expect("unmarshal");
    assert_eq!(
        back.branches.len(),
        1,
        "the sub-branch must survive the round-trip"
    );
    assert_eq!(
        back.branches[0].name(),
        "sub",
        "the sub-branch name must survive the round-trip"
    );
}

/// `TBranch::marshal` with baskets used to hit `unimplemented!()`: it must
/// now return `Err`.
#[test]
fn tbranch_marshal_with_baskets_returns_error() {
    let branch = TBranch {
        baskets: Arc::new(vec![Basket::default()]),
        ..Default::default()
    };

    let mut w = WBuffer::new(0);
    let err = branch.marshal(&mut w).unwrap_err();
    assert!(
        matches!(err, crate::rbytes::Error::Format(_)),
        "expected Error::Format, got {err:?}"
    );
}

/// `clamp_basket_size` must clamp negative values, `0`, and
/// `MIN_BASKET_SIZE - 1` up to `MIN_BASKET_SIZE`, and preserve
/// `MIN_BASKET_SIZE`, `DEFAULT_BASKET_SIZE`, and larger values unchanged.
#[test]
fn clamp_basket_size_clamps_below_min_preserves_above() {
    assert_eq!(clamp_basket_size(i32::MIN), MIN_BASKET_SIZE);
    assert_eq!(clamp_basket_size(-1), MIN_BASKET_SIZE);
    assert_eq!(clamp_basket_size(0), MIN_BASKET_SIZE);
    assert_eq!(clamp_basket_size(1), MIN_BASKET_SIZE);
    assert_eq!(clamp_basket_size(MIN_BASKET_SIZE - 1), MIN_BASKET_SIZE);
    assert_eq!(clamp_basket_size(MIN_BASKET_SIZE), MIN_BASKET_SIZE);
    assert_eq!(clamp_basket_size(256), 256);
    assert_eq!(clamp_basket_size(DEFAULT_BASKET_SIZE), DEFAULT_BASKET_SIZE);
    assert_eq!(clamp_basket_size(i32::MAX), i32::MAX);
}

#[test]
fn extract_projected_leaf_entries_scalars_strings_fixed_and_slices() {
    use crate::Slice;

    let schema = vec![
        MultiLeafSchemaEntry {
            kind: MultiLeafFieldKind::FixedBytes,
            fixed_len: 1,
            etype: 4,
            unsigned: false,
            count_leaf_idx: None,
            is_count_source: false,
        },
        MultiLeafSchemaEntry {
            kind: MultiLeafFieldKind::LeafC,
            fixed_len: 0,
            etype: 0,
            unsigned: false,
            count_leaf_idx: None,
            is_count_source: false,
        },
        MultiLeafSchemaEntry {
            kind: MultiLeafFieldKind::FixedBytes,
            fixed_len: 3,
            etype: 4,
            unsigned: false,
            count_leaf_idx: None,
            is_count_source: false,
        },
        MultiLeafSchemaEntry {
            kind: MultiLeafFieldKind::FixedBytes,
            fixed_len: 1,
            etype: 4,
            unsigned: false,
            count_leaf_idx: None,
            is_count_source: true,
        },
        MultiLeafSchemaEntry {
            kind: MultiLeafFieldKind::FixedBytes,
            fixed_len: 1,
            etype: 4,
            unsigned: false,
            count_leaf_idx: Some(3),
            is_count_source: false,
        },
    ];

    let long_str = "x".repeat(260);
    let rows: Vec<(i32, &str, [i32; 3], Vec<i32>)> = vec![
        (10, "", [1, 2, 3], vec![]),
        (20, "abc", [4, 5, 6], vec![100]),
        (30, &long_str, [7, 8, 9], vec![200, 300, 400]),
    ];

    let mut raw = Vec::new();
    let mut offsets = vec![0i32];
    for (id, s, arr, vec_i) in &rows {
        raw.extend_from_slice(&id.to_be_bytes());
        if s.len() < 255 {
            raw.push(s.len() as u8);
        } else {
            raw.push(255);
            raw.extend_from_slice(&(s.len() as u32).to_be_bytes());
        }
        raw.extend_from_slice(s.as_bytes());
        for v in arr {
            raw.extend_from_slice(&v.to_be_bytes());
        }
        raw.extend_from_slice(&(vec_i.len() as i32).to_be_bytes());
        for v in vec_i {
            raw.extend_from_slice(&v.to_be_bytes());
        }
        offsets.push(raw.len() as i32);
    }

    for offs in [Some(offsets.as_slice()), None] {
        let empty = extract_projected_leaf_entries(
            &raw,
            0,
            offs,
            &MultiLeafProjection {
                leaf_index: 0,
                schema: schema.clone(),
            },
        );
        assert!(empty.is_empty());

        let i_chunks = extract_projected_leaf_entries(
            &raw,
            3,
            offs,
            &MultiLeafProjection {
                leaf_index: 0,
                schema: schema.clone(),
            },
        );
        let i_vals: Vec<i32> = (0..i_chunks.len())
            .filter_map(|k| i_chunks.get(k))
            .map(|c| RBuffer::new(c, 0).read_object_into::<i32>().unwrap())
            .collect();
        assert_eq!(i_vals, vec![10, 20, 30]);

        let s_chunks = extract_projected_leaf_entries(
            &raw,
            3,
            offs,
            &MultiLeafProjection {
                leaf_index: 1,
                schema: schema.clone(),
            },
        );
        let s_vals: Vec<String> = (0..s_chunks.len())
            .filter_map(|k| s_chunks.get(k))
            .map(|c| RBuffer::new(c, 0).read_object_into::<String>().unwrap())
            .collect();
        assert_eq!(
            s_vals,
            vec!["".to_string(), "abc".to_string(), long_str.clone()]
        );

        let arr_chunks = extract_projected_leaf_entries(
            &raw,
            3,
            offs,
            &MultiLeafProjection {
                leaf_index: 2,
                schema: schema.clone(),
            },
        );
        let arr_vals: Vec<[i32; 3]> = (0..arr_chunks.len())
            .filter_map(|k| arr_chunks.get(k))
            .map(|c| RBuffer::new(c, 0).read_object_into::<[i32; 3]>().unwrap())
            .collect();
        assert_eq!(arr_vals, vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]]);

        let v_chunks = extract_projected_leaf_entries(
            &raw,
            3,
            offs,
            &MultiLeafProjection {
                leaf_index: 4,
                schema: schema.clone(),
            },
        );
        let v_vals: Vec<Vec<i32>> = (0..v_chunks.len())
            .filter_map(|k| v_chunks.get(k))
            .map(|c| {
                RBuffer::new(c, 0)
                    .read_object_into::<Slice<i32>>()
                    .unwrap()
                    .into_vec()
            })
            .collect();
        assert_eq!(v_vals, vec![vec![], vec![100], vec![200, 300, 400]]);
    }
}

#[test]
fn extract_dynamic_count_name_distinguishes_identifiers_from_digits() {
    assert_eq!(extract_dynamic_count_name("vi[vi_count]"), Some("vi_count"));
    assert_eq!(extract_dynamic_count_name("mat[n][3]"), Some("n"));
    assert_eq!(extract_dynamic_count_name("arr[4]"), None);
    assert_eq!(extract_dynamic_count_name("plain"), None);
}

/// Lot H5: `TBranch::set_reader(None)` used to `.unwrap()` on child
/// branches: it must propagate `None` to the children without panicking.
#[test]
fn set_reader_none_propagates_to_children_without_panicking() {
    let mut child = TBranch::new("child".to_string());
    child.basket_bytes.push(0);
    child.basket_entry.push(0);
    child.basket_seek.push(0);
    child.max_baskets = 1;

    let mut branch = TBranch::new("parent".to_string());
    branch.basket_bytes.push(0);
    branch.basket_entry.push(0);
    branch.basket_seek.push(0);
    branch.max_baskets = 1;
    branch.branches.push(Branch::Base(child));

    // Clearing the reader must not panic.
    branch.set_reader(None);
    assert!(branch.reader().is_none());
    assert!(branch.branches[0].tbranch().reader().is_none());
}

/// Lot H5: `TBranch::item_type_name` on a single `Leaf::Element` (whose
/// `type_name()` is `None`) used to `panic!("can not be here")`: it must
/// now return `"unknown"` without panicking.
#[test]
fn item_type_name_element_leaf_returns_unknown_without_panicking() {
    let mut branch = TBranch::new("b".to_string());
    branch.leaves.push(Leaf::Element(LeafElement::new(
        TLeaf::default().with_title("e".to_string()),
    )));
    assert_eq!(branch.item_type_name(), "unknown");
}

/// Multi-dimensional fixed-array leaf titles must format with EVERY numeric
/// extent in outer-to-inner order (`mat[2][3]` -> `float[2][3]`,
/// `m[2][3][4]` -> `float[2][3][4]`), while scalar, 1D fixed and
/// variable-length (`arr[n]`) titles keep their previous formatting.
#[test]
fn item_type_name_formats_all_fixed_extents_outer_to_inner() {
    let case = |title: &str| {
        let mut branch = TBranch::new("b".to_string());
        branch.leaves.push(Leaf::F(LeafF::new(
            TLeaf::default().with_title(title.to_string()),
        )));
        branch.item_type_name()
    };

    // Scalar: no brackets.
    assert_eq!(case("x"), "float");
    // 1D fixed (unchanged behavior).
    assert_eq!(case("arr[4]"), "float[4]");
    // 2D fixed: both extents, outer-to-inner.
    assert_eq!(case("mat[2][3]"), "float[2][3]");
    // 3D fixed.
    assert_eq!(case("m[2][3][4]"), "float[2][3][4]");
    // Variable-length: brackets without a numeric group degrade to `[]`
    // (previous single-dimension behavior preserved).
    assert_eq!(case("arr[n]"), "float[]");
}

/// Lot H5: `decode_count_value` used to `panic!` on unsupported byte
/// sizes and `.unwrap()` the `try_into()` conversions: it must now return
/// `None` for unsupported lengths and decode valid ones.
#[test]
fn decode_count_value_invalid_length_returns_none() {
    // Unsupported length (3): None, never a panic.
    assert_eq!(decode_count_value(&[1, 2, 3], false), None);
    assert_eq!(decode_count_value(&[1, 2, 3], true), None);
    assert_eq!(decode_count_value(&[], true), None);

    // Supported lengths still decode.
    assert_eq!(decode_count_value(&[7], false), Some(7));
    assert_eq!(decode_count_value(&[0xFF], false), Some(0)); // i8 saturates at 0
    assert_eq!(decode_count_value(&[0x01, 0x00], false), Some(256));
    assert_eq!(decode_count_value(&[0, 0, 0, 5], false), Some(5));
    assert_eq!(decode_count_value(&[0, 0, 0, 0, 0, 0, 0, 9], true), Some(9));
}

/// Lot H5: `extract_projected_leaf_entries` on a truncated payload used
/// to panic on unchecked slicing: it must stop cleanly and return the
/// entries decoded so far (without shifting or fabricating entries).
#[test]
fn extract_projected_leaf_entries_truncated_payload_stops_cleanly() {
    let schema = vec![MultiLeafSchemaEntry {
        kind: MultiLeafFieldKind::FixedBytes,
        fixed_len: 1,
        etype: 4,
        unsigned: false,
        count_leaf_idx: None,
        is_count_source: false,
    }];
    let proj = MultiLeafProjection {
        leaf_index: 0,
        schema,
    };

    // One well-formed 4-byte entry followed by a truncated one: only the
    // first entry is extracted, no panic.
    let raw = [0, 0, 0, 1, 0, 0];
    let chunks = extract_projected_leaf_entries(&raw, 2, None, &proj);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks.get(0), Some(&[0, 0, 0, 1][..]));

    // A corrupted (negative) offset window also stops the extraction.
    let offs = [0i32, -5];
    let chunks = extract_projected_leaf_entries(&raw, 1, Some(&offs), &proj);
    assert!(chunks.is_empty());
}
