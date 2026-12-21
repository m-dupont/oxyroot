use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::{Marshaler, MarshallerKind, WBuffer};

/// ROOT 6.32.24 maps the branch leaftype tag `'O'` to a `TLeafO` leaf
/// (`tree/tree/src/TBranch.cxx:366`), so `bool` (`Bool_t`) must use the
/// `"O"` root code, not `"B"` (signed `Char_t` -> `TLeafB`).
#[test]
fn bool_root_code_is_o() {
    assert_eq!(<bool as Marshaler>::root_code(), "O");
}

/// `[T; N]` root codes are formatted `"[N]/{T}"`, so `[bool; N]` must
/// carry the bool `"O"` tag as well.
#[test]
fn bool_array_root_code_uses_o() {
    assert_eq!(<[bool; 3] as Marshaler>::root_code(), "[3]/O");
}

/// `MarshallerKind::Array` for a 1D `[T; N]` keeps the single-extent shape
/// `vec![N]` with the element Rust type name (unchanged behavior).
#[test]
fn array_kind_1d_shape() {
    assert_eq!(
        <[f32; 3] as Marshaler>::kind(),
        MarshallerKind::Array {
            shape: vec![3],
            tys: "f32".to_string(),
        }
    );
}

/// `MarshallerKind::Array` for a nested `[[T; M]; N]` collapses the inner
/// `Array` kind with the **outer extent first**: shape `vec![N, M]`, base
/// element type name. This matches C/ROOT `float[2][3]` (row-major layout).
#[test]
fn array_kind_2d_shape_outer_first() {
    assert_eq!(
        <[[f32; 3]; 2] as Marshaler>::kind(),
        MarshallerKind::Array {
            shape: vec![2, 3],
            tys: "f32".to_string(),
        }
    );
}

/// 3D nesting `[[[T; K]; M]; N]` flattens to shape `vec![N, M, K]`,
/// outer-to-inner.
#[test]
fn array_kind_3d_shape_outer_first() {
    assert_eq!(
        <[[[i32; 4]; 3]; 2] as Marshaler>::kind(),
        MarshallerKind::Array {
            shape: vec![2, 3, 4],
            tys: "i32".to_string(),
        }
    );
}

/// Row-major marshal/unmarshal round-trip for 1D, 2D and 3D fixed arrays:
/// elements are written and read back as N consecutive base values, so
/// `[[f32; 3]; 2]` reads row 0 then row 1, exactly like C/ROOT.
#[test]
fn array_round_trip_row_major() {
    let mut w = WBuffer::new(0);
    let a: [f32; 3] = [1.0, 2.0, 3.0];
    let b: [[f32; 3]; 2] = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]];
    let c: [[[i32; 4]; 3]; 2] = [
        [[1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12]],
        [[13, 14, 15, 16], [17, 18, 19, 20], [21, 22, 23, 24]],
    ];
    a.marshal(&mut w).unwrap();
    b.marshal(&mut w).unwrap();
    c.marshal(&mut w).unwrap();

    let buf = w.buffer();
    let mut r = RBuffer::new(&buf, 0);
    let got_a: [f32; 3] = r.read_object_into().unwrap();
    let got_b: [[f32; 3]; 2] = r.read_object_into().unwrap();
    let got_c: [[[i32; 4]; 3]; 2] = r.read_object_into().unwrap();
    assert_eq!(got_a, a);
    assert_eq!(got_b, b);
    assert_eq!(got_c, c);
}
