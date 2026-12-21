//! Lot 7a: `marshal_field` per-field marshaling by declaration index.

use oxyroot::Marshaler;

use super::common::{FlatAll, ManualMarshaler};

// ----------------------------------------------------------------------
// Lot 7a: `marshal_field` — per-field marshaling by 0-based declaration
// index, used by the split `TBranchElement` writer.
// ----------------------------------------------------------------------

/// `marshal_field(i)` must produce the exact byte slice of field `i` alone
/// (big-endian primitives, bare array elements), for every primitive and
/// `[T; N]` field of a flat struct.
#[test]
fn derived_marshal_field_writes_exact_field_bytes() {
    let v = FlatAll {
        b: true,
        i8_: -8,
        u8_: 200,
        i16_: -300,
        u16_: 60000,
        i32_: -70000,
        u32_: 4_000_000_000,
        i64_: -5_000_000_000,
        u64_: u64::MAX,
        f32_: 1.5,
        f64_: -2.25,
        arr_f32: [0.5, 1.5, 2.5],
        arr_u16: [100, 200],
    };

    // Expected per-field byte slices (declaration order), built with the
    // same big-endian encodings the primitives use (verified against the
    // existing `derived_marshal_writes_exact_root_payload` dump: bool = 1
    // byte, i32 = 4 BE bytes, f32/f64 = IEEE-754 BE, arrays = consecutive
    // element bytes).
    let mut expected: Vec<Vec<u8>> = vec![vec![0x01]]; // b = true
    expected.push(v.i8_.to_be_bytes().to_vec());
    expected.push(v.u8_.to_be_bytes().to_vec());
    expected.push(v.i16_.to_be_bytes().to_vec());
    expected.push(v.u16_.to_be_bytes().to_vec());
    expected.push(v.i32_.to_be_bytes().to_vec());
    expected.push(v.u32_.to_be_bytes().to_vec());
    expected.push(v.i64_.to_be_bytes().to_vec());
    expected.push(v.u64_.to_be_bytes().to_vec());
    expected.push(v.f32_.to_be_bytes().to_vec());
    expected.push(v.f64_.to_be_bytes().to_vec());
    let mut arr_f32 = Vec::new();
    for x in v.arr_f32 {
        arr_f32.extend_from_slice(&x.to_be_bytes());
    }
    expected.push(arr_f32);
    let mut arr_u16 = Vec::new();
    for x in v.arr_u16 {
        arr_u16.extend_from_slice(&x.to_be_bytes());
    }
    expected.push(arr_u16);

    for (i, exp) in expected.iter().enumerate() {
        let mut w = oxyroot::WBuffer::new(0);
        let n = v.marshal_field(i, &mut w).unwrap();
        assert_eq!(
            n as usize,
            exp.len(),
            "field {i}: byte count must match the expected slice"
        );
        assert_eq!(w.buffer().as_slice(), exp.as_slice(), "field {i} bytes");
    }
}

/// Concatenating `marshal_field(0..N)` over every field index must be
/// byte-identical to `marshal()` for a flat struct.
#[test]
fn derived_marshal_field_concatenation_equals_marshal() {
    let v = FlatAll {
        b: false,
        i8_: 1,
        u8_: 2,
        i16_: -3,
        u16_: 4,
        i32_: 5,
        u32_: 6,
        i64_: -7,
        u64_: 8,
        f32_: 9.5,
        f64_: 10.25,
        arr_f32: [1.0, 2.0, 3.0],
        arr_u16: [7, 8],
    };

    let mut w_split = oxyroot::WBuffer::new(0);
    let mut total = 0i64;
    for i in 0..13 {
        let n = v.marshal_field(i, &mut w_split).unwrap();
        total += n;
    }

    let mut w_whole = oxyroot::WBuffer::new(0);
    let n_whole = v.marshal(&mut w_whole).unwrap();

    assert_eq!(w_split.buffer(), w_whole.buffer());
    assert_eq!(total, n_whole);
}

/// `marshal_field` must return `Err` for out-of-bounds indices (and the
/// default trait implementation must return `Err` for a manual `Marshaler`
/// that does not override it — backwards compatibility).
#[test]
fn derived_marshal_field_out_of_bounds_returns_err() {
    let v = FlatAll {
        b: true,
        i8_: 0,
        u8_: 0,
        i16_: 0,
        u16_: 0,
        i32_: 0,
        u32_: 0,
        i64_: 0,
        u64_: 0,
        f32_: 0.0,
        f64_: 0.0,
        arr_f32: [0.0; 3],
        arr_u16: [0; 2],
    };
    for i in [13, 14, usize::MAX] {
        let err = v
            .marshal_field(i, &mut oxyroot::WBuffer::new(0))
            .expect_err("out-of-bounds field index must fail");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("FlatAll"),
            "error must name the struct class, got {msg}"
        );
    }
}

#[test]
fn marshal_field_default_impl_returns_err() {
    let m = ManualMarshaler;
    let err = m
        .marshal_field(0, &mut oxyroot::WBuffer::new(0))
        .expect_err("default marshal_field must fail");
    let msg = format!("{err:?}");
    assert!(
        msg.contains("ManualMarshaler"),
        "error must name the class, got {msg}"
    );
}
