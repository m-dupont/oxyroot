use crate::rbytes::rbuffer::RBuffer;
use crate::rbytes::{Marshaler, MarshallerKind, Unmarshaler, UnmarshalerInto, WBuffer};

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

/// Regression test for the `fuzz_rbuffer_unmarshal` crash (`[64, 255, 255, 255, 255, 64]`):
/// negative or oversized container counts must return `Err(Error::Format)` instead
/// of panicking with `capacity overflow` or OOM.
#[test]
fn container_unmarshal_rejects_negative_and_oversized_lengths() {
    use std::collections::{HashMap, HashSet};

    for bad_len in [-1i32, i32::MIN, 1_000_000_000i32] {
        let mut payload = bad_len.to_be_bytes().to_vec();
        payload.push(0x40);

        let mut r = RBuffer::new(&payload, 0);
        assert!(matches!(
            r.read_object_into::<Vec<Vec<i32>>>(),
            Err(crate::rbytes::Error::Format(_))
        ));

        let mut r = RBuffer::new(&payload, 0);
        assert!(matches!(
            r.read_object_into::<HashSet<i32>>(),
            Err(crate::rbytes::Error::Format(_))
        ));

        let mut r = RBuffer::new(&payload, 0);
        assert!(matches!(
            r.read_object_into::<HashMap<String, i32>>(),
            Err(crate::rbytes::Error::Format(_))
        ));
    }
}

#[test]
fn manual_marshaler_defaults_are_non_panicking() {
    struct ManualOnly(i32);

    impl Marshaler for ManualOnly {
        fn marshal(&self, w: &mut WBuffer) -> crate::rbytes::Result<i64> {
            self.0.marshal(w)
        }
    }

    assert_eq!(ManualOnly::kind(), MarshallerKind::Unsupported);
    assert_eq!(ManualOnly::root_code(), "");
    assert!(ManualOnly::class_name().contains("ManualOnly"));

    let mut tree = crate::WriterTree::new("t");
    tree.new_branch("m", std::iter::once(ManualOnly(42)));
    let out = std::env::temp_dir().join(format!(
        "oxyroot_q2_manual_marshaler_{}.root",
        std::process::id()
    ));
    let mut file = crate::RootFile::create(&out).expect("create");
    assert!(tree.write(&mut file).is_err());
    let _ = std::fs::remove_file(&out);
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
// ---------------------------------------------------------------------------
// Fixed-size primitive decode (`Unmarshaler::fixed_wire_size` /
// `decode_fixed`): value parity against `Unmarshaler::unmarshal` through an
// `RBuffer`, and `None` on wrong slice lengths.
// ---------------------------------------------------------------------------

/// Decode `bytes` through the legacy `RBuffer` path and compare with
/// `decode_fixed`. Parity must hold for every boundary value.
fn assert_fixed_parity<T: Unmarshaler + Default + PartialEq + std::fmt::Debug>(bytes: &[u8]) {
    let mut via_buffer = T::default();
    let mut r = RBuffer::new(bytes, 0);
    T::unmarshal(&mut via_buffer, &mut r).expect("unmarshal via RBuffer");
    let via_fixed = T::decode_fixed(bytes).expect("decode_fixed on exact-length slice");
    assert_eq!(
        via_fixed,
        via_buffer,
        "decode_fixed parity broken for {} on bytes {:?}",
        std::any::type_name::<T>(),
        bytes
    );
}

/// `fixed_wire_size` must equal `size_of::<T>()` for every fixed-size
/// primitive, and `decode_fixed` must reject slices of the wrong length.
#[test]
fn fixed_wire_size_matches_size_of_and_rejects_wrong_lengths() {
    macro_rules! check {
        ($t:ty) => {{
            let size = std::mem::size_of::<$t>();
            assert_eq!(
                <$t as Unmarshaler>::fixed_wire_size(),
                Some(size),
                "fixed_wire_size mismatch for {}",
                std::any::type_name::<$t>()
            );
            // Exact-length slice decodes; one byte short / one long returns None.
            let exact = vec![0xABu8; size];
            assert!(<$t as Unmarshaler>::decode_fixed(&exact).is_some());
            assert!(<$t as Unmarshaler>::decode_fixed(&exact[..size - 1]).is_none());
            let mut long = exact.clone();
            long.push(0);
            assert!(<$t as Unmarshaler>::decode_fixed(&long).is_none());
            assert!(<$t as Unmarshaler>::decode_fixed(&[]).is_none());
        }};
    }
    check!(i8);
    check!(u8);
    check!(i16);
    check!(u16);
    check!(i32);
    check!(u32);
    check!(i64);
    check!(u64);
    check!(f32);
    check!(f64);
    check!(bool);
}

/// `bool::decode_fixed` mirrors `RBuffer::read_bool` (`read_i8()? != 0`):
/// ANY non-zero byte decodes to `true`, values greater than 1 included.
#[test]
fn bool_decode_fixed_accepts_any_non_zero_byte() {
    assert_eq!(<bool as Unmarshaler>::decode_fixed(&[0]), Some(false));
    for b in [1u8, 2, 0x7F, 0x80, 0xFF] {
        assert_eq!(
            <bool as Unmarshaler>::decode_fixed(&[b]),
            Some(true),
            "byte {b:#04x} must decode to true (read_bool = read_i8 != 0)"
        );
    }
}

/// Integer parity across min, max, 0, -1 and a few representative values.
#[test]
fn fixed_decode_integer_parity() {
    assert_fixed_parity::<i8>(&i8::MIN.to_be_bytes());
    assert_fixed_parity::<i8>(&i8::MAX.to_be_bytes());
    assert_fixed_parity::<i8>(&0i8.to_be_bytes());
    assert_fixed_parity::<i8>(&(-1i8).to_be_bytes());
    assert_fixed_parity::<i8>(&42i8.to_be_bytes());

    assert_fixed_parity::<u8>(&u8::MIN.to_be_bytes());
    assert_fixed_parity::<u8>(&u8::MAX.to_be_bytes());
    assert_fixed_parity::<u8>(&0u8.to_be_bytes());
    assert_fixed_parity::<u8>(&255u8.to_be_bytes());

    assert_fixed_parity::<i16>(&i16::MIN.to_be_bytes());
    assert_fixed_parity::<i16>(&i16::MAX.to_be_bytes());
    assert_fixed_parity::<i16>(&0i16.to_be_bytes());
    assert_fixed_parity::<i16>(&(-1i16).to_be_bytes());
    assert_fixed_parity::<i16>(&12345i16.to_be_bytes());

    assert_fixed_parity::<u16>(&u16::MIN.to_be_bytes());
    assert_fixed_parity::<u16>(&u16::MAX.to_be_bytes());
    assert_fixed_parity::<u16>(&0u16.to_be_bytes());
    assert_fixed_parity::<u16>(&65535u16.to_be_bytes());

    assert_fixed_parity::<i32>(&i32::MIN.to_be_bytes());
    assert_fixed_parity::<i32>(&i32::MAX.to_be_bytes());
    assert_fixed_parity::<i32>(&0i32.to_be_bytes());
    assert_fixed_parity::<i32>(&(-1i32).to_be_bytes());
    assert_fixed_parity::<i32>(&123456789i32.to_be_bytes());

    assert_fixed_parity::<u32>(&u32::MIN.to_be_bytes());
    assert_fixed_parity::<u32>(&u32::MAX.to_be_bytes());
    assert_fixed_parity::<u32>(&0u32.to_be_bytes());
    assert_fixed_parity::<u32>(&4294967295u32.to_be_bytes());

    assert_fixed_parity::<i64>(&i64::MIN.to_be_bytes());
    assert_fixed_parity::<i64>(&i64::MAX.to_be_bytes());
    assert_fixed_parity::<i64>(&0i64.to_be_bytes());
    assert_fixed_parity::<i64>(&(-1i64).to_be_bytes());
    assert_fixed_parity::<i64>(&1234567890123i64.to_be_bytes());

    assert_fixed_parity::<u64>(&u64::MIN.to_be_bytes());
    assert_fixed_parity::<u64>(&u64::MAX.to_be_bytes());
    assert_fixed_parity::<u64>(&0u64.to_be_bytes());
    assert_fixed_parity::<u64>(&18446744073709551615u64.to_be_bytes());
}

/// Float parity across 0, -0, 1, -1, NaN (several bit patterns), infinities,
/// subnormals and representative values. NaN payloads are compared bit-wise
/// (both paths go through `from_be_bytes`, so the bits are identical).
#[test]
fn fixed_decode_float_parity() {
    fn assert_f32_bits(bytes: [u8; 4]) {
        let mut via_buffer = f32::default();
        let mut r = RBuffer::new(&bytes, 0);
        f32::unmarshal(&mut via_buffer, &mut r).expect("unmarshal f32 via RBuffer");
        let via_fixed = <f32 as Unmarshaler>::decode_fixed(&bytes).expect("decode_fixed f32");
        assert_eq!(
            via_fixed.to_bits(),
            via_buffer.to_bits(),
            "f32 bit parity broken for {:08x}",
            u32::from_be_bytes(bytes)
        );
    }
    fn assert_f64_bits(bytes: [u8; 8]) {
        let mut via_buffer = f64::default();
        let mut r = RBuffer::new(&bytes, 0);
        f64::unmarshal(&mut via_buffer, &mut r).expect("unmarshal f64 via RBuffer");
        let via_fixed = <f64 as Unmarshaler>::decode_fixed(&bytes).expect("decode_fixed f64");
        assert_eq!(
            via_fixed.to_bits(),
            via_buffer.to_bits(),
            "f64 bit parity broken for {:016x}",
            u64::from_be_bytes(bytes)
        );
    }

    // f32 boundaries and specials.
    assert_f32_bits(0.0f32.to_be_bytes());
    assert_f32_bits((-0.0f32).to_be_bytes());
    assert_f32_bits(1.0f32.to_be_bytes());
    assert_f32_bits((-1.0f32).to_be_bytes());
    assert_f32_bits(f32::MAX.to_be_bytes());
    assert_f32_bits(f32::MIN.to_be_bytes());
    assert_f32_bits(f32::MIN_POSITIVE.to_be_bytes()); // smallest normal
    assert_f32_bits(f32::from_bits(1).to_be_bytes()); // smallest subnormal
    assert_f32_bits(f32::INFINITY.to_be_bytes());
    assert_f32_bits(f32::NEG_INFINITY.to_be_bytes());
    assert_f32_bits(f32::NAN.to_be_bytes());
    assert_f32_bits(f32::from_bits(0x7FC0_0001).to_be_bytes()); // quiet NaN payload
    assert_f32_bits(f32::from_bits(0x7F80_0001).to_be_bytes()); // signaling NaN
    assert_f32_bits(f32::from_bits(0x4049_0FDB).to_be_bytes()); // arbitrary non-special value

    // f64 boundaries and specials.
    assert_f64_bits(0.0f64.to_be_bytes());
    assert_f64_bits((-0.0f64).to_be_bytes());
    assert_f64_bits(1.0f64.to_be_bytes());
    assert_f64_bits((-1.0f64).to_be_bytes());
    assert_f64_bits(f64::MAX.to_be_bytes());
    assert_f64_bits(f64::MIN.to_be_bytes());
    assert_f64_bits(f64::MIN_POSITIVE.to_be_bytes()); // smallest normal
    assert_f64_bits(f64::from_bits(1).to_be_bytes()); // smallest subnormal
    assert_f64_bits(f64::INFINITY.to_be_bytes());
    assert_f64_bits(f64::NEG_INFINITY.to_be_bytes());
    assert_f64_bits(f64::NAN.to_be_bytes());
    assert_f64_bits(f64::from_bits(0x7FF0_0000_0000_0001).to_be_bytes()); // quiet NaN payload
    assert_f64_bits(f64::from_bits(0x7FF0_0000_0000_0002).to_be_bytes()); // signaling NaN
    assert_f64_bits(f64::from_bits(0x4005_68A8_2B29_9FCE).to_be_bytes()); // arbitrary non-special value
}

/// `UnmarshalerInto` forwards `fixed_wire_size` / `decode_fixed` from the
/// blanket impl (this is the surface `Branch::as_iter` dispatches on).
#[test]
fn unmarshaler_into_forwards_fixed_hooks() {
    assert_eq!(<i32 as UnmarshalerInto>::fixed_wire_size(), Some(4));
    assert_eq!(<f64 as UnmarshalerInto>::fixed_wire_size(), Some(8));
    assert_eq!(<bool as UnmarshalerInto>::fixed_wire_size(), Some(1));
    assert_eq!(
        <i32 as UnmarshalerInto>::decode_fixed(&i32::MAX.to_be_bytes()),
        Some(i32::MAX)
    );
    assert_eq!(
        <f64 as UnmarshalerInto>::decode_fixed(&(-1.5f64).to_be_bytes()),
        Some(-1.5)
    );
    assert_eq!(<bool as UnmarshalerInto>::decode_fixed(&[0x42]), Some(true));
    // Wrong length still returns None through the forwarding.
    assert_eq!(<i32 as UnmarshalerInto>::decode_fixed(&[0, 0, 0]), None);
}

/// Non-fixed-size types keep the default `None` / `None` hooks: `String`
/// must NOT claim a fixed wire size.
#[test]
fn string_keeps_default_no_fixed_wire_size() {
    assert_eq!(<String as Unmarshaler>::fixed_wire_size(), None);
    assert_eq!(<String as Unmarshaler>::decode_fixed(b"abc"), None);
    assert_eq!(<String as UnmarshalerInto>::fixed_wire_size(), None);
    assert_eq!(<String as UnmarshalerInto>::decode_fixed(b"abc"), None);
}
