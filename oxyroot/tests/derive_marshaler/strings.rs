//! `String` fields (Lot 5b2): descriptors and STL framing.

use oxyroot::{Marshaler, MarshallerKind, StructField};

// ----------------------------------------------------------------------
// String fields (Lot 5b2): `String` members are accepted and written
// through the ROOT 6.40.06 in-struct `TStreamerSTLstring` framing.
// ----------------------------------------------------------------------

/// A struct mixing primitives, an array and `String` fields, with
/// `#[oxyroot(class_name)]` and `#[oxyroot(rename)]` applied: the field
/// descriptors must report `root_type: "string"` for every `String` field
/// (the name ROOT folds into the `TStreamerInfo` checksum) and honour the
/// rename attribute.
#[derive(Marshaler)]
#[oxyroot(class_name = "SData")]
struct WithString {
    id: i32,
    #[oxyroot(rename = "label")]
    lbl: String,
    weight: f64,
    #[oxyroot(rename = "arr")]
    vals: [f32; 2],
}

/// `kind()` must report `root_type: "string"` for a `String` field (the
/// `TStreamerSTLstring` element name ROOT folds into the checksum), with
/// `array_len: None`, and honour the `rename` attribute; primitives and
/// arrays keep their descriptors unchanged.
#[test]
fn derived_kind_reports_string_field_descriptors() {
    match WithString::kind() {
        MarshallerKind::Struct { fields } => {
            let expected = vec![
                StructField {
                    name: "id",
                    root_type: "int",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "label",
                    root_type: "string",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "weight",
                    root_type: "double",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "arr",
                    root_type: "float",
                    array_len: Some(2),
                    vec: None,
                    nested: None,
                },
            ];
            assert_eq!(fields, expected);
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }
}

/// `class_name()` must still honour `#[oxyroot(class_name)]` when the struct
/// carries `String` fields.
#[test]
fn derived_string_struct_class_name_uses_attribute() {
    assert_eq!(WithString::class_name(), "SData");
}

/// `marshal()` must write a `String` member with the ROOT 6.40.06 in-struct
/// `TStreamerSTLstring` framing — NOT the standalone `TLeafC` format of the
/// top-level `String::marshal`:
///
/// ```text
/// [masked u32 count of the whole string block][00][0A][length][raw bytes]
/// ```
///
/// verified byte-for-byte against a ROOT-written basket (the reference dump
/// is the same one `rbytes::wbuffer`'s unit test asserts: `"hi"` ->
/// `40 00 00 05 00 0A 02 68 69`, `""` -> `40 00 00 03 00 0A 00`, a 300-byte
/// string -> `40 00 01 33 00 0A FF 00 00 01 2C` + 300 raw bytes). The
/// primitive members keep their bare big-endian encoding.
#[test]
fn derived_marshal_string_field_uses_stl_framing() {
    // empty string: count 3, block `00 0A 00`
    let v = WithString {
        id: 7,
        lbl: String::new(),
        weight: 2.5,
        vals: [1.0, 2.0],
    };
    let mut w = oxyroot::WBuffer::new(0);
    let n = v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    assert_eq!(n as usize, bytes.len());

    let mut expected: Vec<u8> = vec![0x00, 0x00, 0x00, 0x07]; // id = 7
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x03, 0x00, 0x0A, 0x00]); // ""
    expected.extend_from_slice(&2.5f64.to_be_bytes()); // weight = 2.5
    expected.extend_from_slice(&[0x3F, 0x80, 0x00, 0x00]); // vals[0] = 1.0
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x00]); // vals[1] = 2.0
    assert_eq!(bytes.as_slice(), expected.as_slice());

    // ASCII string "hi": count 5, block `00 0A 02 68 69`
    let v = WithString {
        id: 1,
        lbl: "hi".to_string(),
        weight: 1.5,
        vals: [0.0, 0.0],
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    let hi_block: &[u8] = &[0x40, 0x00, 0x00, 0x05, 0x00, 0x0A, 0x02, b'h', b'i'];
    assert!(
        bytes.windows(hi_block.len()).any(|w| w == hi_block),
        "the `hi` string block must appear verbatim in {bytes:x?}"
    );

    // long string (300 bytes): count 0x133 (307), 0xFF escape + BE length
    let v = WithString {
        id: 2,
        lbl: "x".repeat(300),
        weight: 3.0,
        vals: [0.0, 0.0],
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    let long_block: Vec<u8> = [
        &[
            0x40, 0x00, 0x01, 0x33, 0x00, 0x0A, 0xFF, 0x00, 0x00, 0x01, 0x2C,
        ][..],
        &[b'x'; 300][..],
    ]
    .concat();
    assert!(
        bytes
            .windows(long_block.len())
            .any(|w| w == long_block.as_slice()),
        "the 300-byte string block must appear verbatim in the output"
    );

    // multi-byte UTF-8 "héllo 🚀" (h é l l o space 🚀 = 1+2+1+1+1+1+4 = 11 bytes):
    // count = 2 + 1 + 11 = 14, single length byte (11 < 255).
    let v = WithString {
        id: 3,
        lbl: "héllo 🚀".to_string(),
        weight: 4.0,
        vals: [0.0, 0.0],
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    let utf8_block: Vec<u8> = [
        &[0x40, 0x00, 0x00, 0x0E, 0x00, 0x0A, 0x0B][..],
        "héllo 🚀".as_bytes(),
    ]
    .concat();
    assert!(
        bytes
            .windows(utf8_block.len())
            .any(|w| w == utf8_block.as_slice()),
        "the UTF-8 string block must appear verbatim in the output"
    );
}

/// The `String` framing must round-trip through the matching reader helper
/// (`RBuffer::read_stl_string_member`) for every length class, proving the
/// writer and reader agree on the framing (this is the closure used by the
/// differential read-back tests).
#[test]
fn derived_marshal_string_field_roundtrips_through_reader() {
    for s in [
        String::new(),
        "hi".to_string(),
        "x".repeat(300),
        "héllo 🚀".to_string(),
        "y".repeat(255),
    ] {
        let v = WithString {
            id: 42,
            lbl: s.clone(),
            weight: 0.0,
            vals: [0.0, 0.0],
        };
        let mut w = oxyroot::WBuffer::new(0);
        v.marshal(&mut w).unwrap();
        let bytes = w.buffer();

        // skip the 4-byte id, then read the string member
        let mut r = oxyroot::RBuffer::new(&bytes, 0);
        let id = r.read_i32().unwrap();
        assert_eq!(id, 42);
        let got = r.read_stl_string_member().unwrap();
        assert_eq!(got, s);
    }
}
