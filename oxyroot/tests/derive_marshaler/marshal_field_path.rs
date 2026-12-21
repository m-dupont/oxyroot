//! Lot 7c-1: `marshal_field_path` recursive field addressing.

use oxyroot::Marshaler;

use super::common::{FlatAll, ManualMarshaler};

// ----------------------------------------------------------------------
// Lot 7c-1: `marshal_field_path` — recursive field addressing by a
// 0-based declaration index path, used by the split nested-struct
// `TBranchElement` writer (unsplit `Inner` leaves at split_level = 1 and
// split leaves at any depth).
// ----------------------------------------------------------------------

/// Innermost struct of the 2-level path-test chain.
#[derive(Marshaler)]
#[oxyroot(class_name = "PathHit")]
struct PathHit {
    det: i32,
    edep: f32,
    tag: String,
}

/// 2-level chain: `PathHolder { id: i32, hit: PathHit, label: String }`.
#[derive(Marshaler)]
#[oxyroot(class_name = "PathHolder")]
struct PathHolder {
    id: i32,
    hit: PathHit,
    label: String,
}

/// 3-level chain: `PathDeep { k: i32, holder: PathHolder }` with
/// `PathHolder.hit` itself nested (path depth 3 at `holder.hit.*`).
#[derive(Marshaler)]
#[oxyroot(class_name = "PathDeep")]
struct PathDeep {
    k: i32,
    holder: PathHolder,
}

fn sample_path_hit() -> PathHit {
    PathHit {
        det: -42,
        edep: 1.25,
        tag: "hit".to_string(),
    }
}

fn sample_path_holder() -> PathHolder {
    PathHolder {
        id: 7,
        hit: sample_path_hit(),
        label: "lab".to_string(),
    }
}

/// A 1-element path `&[i]` must marshal byte-identically to `marshal_field(i)`,
/// for primitive AND nested-struct (and `String`) fields: this is the exact
/// dispatch the split writer uses for unsplit `Inner` leaves at
/// `split_level = 1`.
#[test]
fn derived_marshal_field_path_single_element_matches_marshal_field() {
    let h = sample_path_holder();
    for i in 0..3 {
        let mut w_path = oxyroot::WBuffer::new(0);
        let n_path = h.marshal_field_path(&[i], &mut w_path).unwrap();
        let mut w_field = oxyroot::WBuffer::new(0);
        let n_field = h.marshal_field(i, &mut w_field).unwrap();
        assert_eq!(n_path, n_field, "field {i}: byte count must match");
        assert_eq!(
            w_path.buffer(),
            w_field.buffer(),
            "field {i}: bytes must match marshal_field"
        );
    }
    // A flat struct behaves identically (the `[index]` arm comes first).
    let flat = FlatAll {
        b: true,
        i8_: -1,
        u8_: 2,
        i16_: -3,
        u16_: 4,
        i32_: -5,
        u32_: 6,
        i64_: -7,
        u64_: 8,
        f32_: 1.5,
        f64_: -2.5,
        arr_f32: [9.0, 8.0, 7.0],
        arr_u16: [1, 2],
    };
    let mut w_path = oxyroot::WBuffer::new(0);
    let n = flat.marshal_field_path(&[3], &mut w_path).unwrap();
    let mut w_field = oxyroot::WBuffer::new(0);
    let n2 = flat.marshal_field(3, &mut w_field).unwrap();
    assert_eq!(n, n2);
    assert_eq!(w_path.buffer(), w_field.buffer());
}

/// A 2-element path `&[i, j]` must marshal byte-identically to marshaling
/// field `j` of the nested struct field at index `i` (2-level chain
/// `PathHolder.hit.det` and friends).
#[test]
fn derived_marshal_field_path_two_levels_byte_exact() {
    let h = sample_path_holder();
    let hit = sample_path_hit();

    // PathHolder.hit (index 1) -> PathHit.{det, edep, tag}
    for j in 0..3 {
        let mut w_path = oxyroot::WBuffer::new(0);
        let n_path = h.marshal_field_path(&[1, j], &mut w_path).unwrap();
        let mut w_direct = oxyroot::WBuffer::new(0);
        let n_direct = hit.marshal_field(j, &mut w_direct).unwrap();
        assert_eq!(n_path, n_direct, "PathHit field {j}: count");
        assert_eq!(
            w_path.buffer(),
            w_direct.buffer(),
            "PathHit field {j}: bytes must be the bare field bytes \
             (leaf framing), no class-buffer frame"
        );
    }
}

/// A 3-element path `&[i, j, k]` must marshal byte-identically through the
/// full 3-level chain `PathDeep.holder.hit.*`.
#[test]
fn derived_marshal_field_path_three_levels_byte_exact() {
    let d = PathDeep {
        k: 99,
        holder: sample_path_holder(),
    };
    let hit = sample_path_hit();

    // PathDeep.holder (index 1) -> PathHolder.hit (index 1) -> PathHit fields
    for j in 0..3 {
        let mut w_path = oxyroot::WBuffer::new(0);
        let n_path = d.marshal_field_path(&[1, 1, j], &mut w_path).unwrap();
        let mut w_direct = oxyroot::WBuffer::new(0);
        let n_direct = hit.marshal_field(j, &mut w_direct).unwrap();
        assert_eq!(n_path, n_direct, "PathHit field {j}: count");
        assert_eq!(
            w_path.buffer(),
            w_direct.buffer(),
            "PathHit field {j}: bytes at depth 3"
        );
    }
    // Depth 2 at the intermediate level: PathDeep.holder.id.
    let mut w_path = oxyroot::WBuffer::new(0);
    let n = d.marshal_field_path(&[1, 0], &mut w_path).unwrap();
    let mut w_field = oxyroot::WBuffer::new(0);
    let n2 = d.holder.marshal_field(0, &mut w_field).unwrap();
    assert_eq!(n, n2);
    assert_eq!(w_path.buffer(), w_field.buffer());
    // Depth 1: the unsplit `holder` leaf itself (full `write_struct_nested_member`
    // class-buffer frame, exactly like `marshal_field`).
    let mut w_path = oxyroot::WBuffer::new(0);
    let n = d.marshal_field_path(&[1], &mut w_path).unwrap();
    let mut w_field = oxyroot::WBuffer::new(0);
    let n2 = d.marshal_field(1, &mut w_field).unwrap();
    assert_eq!(n, n2);
    assert_eq!(w_path.buffer(), w_field.buffer());
}

/// `marshal_field_path` must return `Err` for an empty path, out-of-bounds
/// indices at any level, and paths descending through a NON-nested field
/// (e.g. `&[0, 0]` where field 0 is a primitive).
#[test]
fn derived_marshal_field_path_rejects_bad_paths() {
    let h = sample_path_holder();
    let d = PathDeep {
        k: 1,
        holder: sample_path_holder(),
    };

    // Empty path: no field is addressed (the generated `[index]` arm does
    // not match `[]`).
    assert!(
        h.marshal_field_path(&[], &mut oxyroot::WBuffer::new(0))
            .is_err(),
        "empty path must fail"
    );
    // Out-of-bounds at the top level.
    for i in [3, usize::MAX] {
        assert!(
            h.marshal_field_path(&[i], &mut oxyroot::WBuffer::new(0))
                .is_err(),
            "out-of-bounds top-level index {i} must fail"
        );
    }
    // Descent through a non-nested (primitive) field.
    assert!(
        h.marshal_field_path(&[0, 0], &mut oxyroot::WBuffer::new(0))
            .is_err(),
        "path through primitive field 0 must fail"
    );
    // Descent through a `String` field.
    assert!(
        h.marshal_field_path(&[2, 0], &mut oxyroot::WBuffer::new(0))
            .is_err(),
        "path through String field 2 must fail"
    );
    // Out-of-bounds at depth 2.
    for j in [3, usize::MAX] {
        assert!(
            d.marshal_field_path(&[1, j], &mut oxyroot::WBuffer::new(0))
                .is_err(),
            "out-of-bounds nested index {j} must fail"
        );
    }
    // Out-of-bounds at depth 3.
    assert!(
        d.marshal_field_path(&[1, 1, 3], &mut oxyroot::WBuffer::new(0))
            .is_err(),
        "out-of-bounds depth-3 index must fail"
    );
    // Deeper-than-existing path through a leaf-level struct.
    assert!(
        h.marshal_field_path(&[1, 0, 0], &mut oxyroot::WBuffer::new(0))
            .is_err(),
        "path deeper than the nested struct must fail"
    );
}

/// The default trait `marshal_field_path` must only support the
/// single-element path (delegating to `marshal_field`) and return `Err`
/// for deeper paths — manual implementations keep working unchanged.
#[test]
fn marshal_field_path_default_impl_supports_single_element_only() {
    let m = ManualMarshaler;
    // Single-element path delegates to the (failing) default marshal_field.
    assert!(
        m.marshal_field_path(&[0], &mut oxyroot::WBuffer::new(0))
            .is_err(),
        "default single-element path delegates to default marshal_field (Err)"
    );
    let err = m
        .marshal_field_path(&[0, 0], &mut oxyroot::WBuffer::new(0))
        .expect_err("default deeper path must fail");
    let msg = format!("{err:?}");
    assert!(
        msg.contains("ManualMarshaler"),
        "error must name the class, got {msg}"
    );
}
