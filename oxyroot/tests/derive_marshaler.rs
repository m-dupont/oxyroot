//! Unit tests for `#[derive(Marshaler)]` generated code (acceptance
//! criterion 2): the derive must produce a `Marshaler` impl whose `kind()`
//! reports the exact field descriptors (ROOT type names, `array_len`,
//! `rename` handling), whose `class_name()` honours `#[oxyroot(class_name)]`,
//! and whose `marshal()` writes the raw fields in declaration order.
//!
//! Gated behind `#[cfg(feature = "derive")]` like the rest of the derive
//! surface.

#![cfg(feature = "derive")]

use oxyroot::{Marshaler, MarshallerKind, StructField};

/// The reference struct of the acceptance criteria: the exact field layout
/// used for the ROOT checksum-parity check (1374275442) and the differential
/// write tests.
#[derive(Marshaler)]
#[oxyroot(class_name = "MyData")]
struct MyData {
    b: bool,
    i: i32,
    f: f32,
    d: f64,
    arr: [f32; 4],
}

/// `kind()` must report the exact ROOT field descriptors of the reference
/// struct, in declaration order, with the C++ type names ROOT writes for
/// builtin members and `array_len = Some(4)` for the `float[4]` field.
#[test]
fn derived_kind_reports_exact_field_descriptors() {
    match MyData::kind() {
        MarshallerKind::Struct { fields } => {
            let expected = vec![
                StructField {
                    name: "b",
                    root_type: "bool",
                    array_len: None,
                },
                StructField {
                    name: "i",
                    root_type: "int",
                    array_len: None,
                },
                StructField {
                    name: "f",
                    root_type: "float",
                    array_len: None,
                },
                StructField {
                    name: "d",
                    root_type: "double",
                    array_len: None,
                },
                StructField {
                    name: "arr",
                    root_type: "float",
                    array_len: Some(4),
                },
            ];
            assert_eq!(fields, expected);
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }
}

/// `class_name()` and `root_code()` must return the configured ROOT class
/// name (`MyData`), not the Rust struct ident (same here, but the attribute
/// is what the write path uses).
#[test]
fn derived_class_name_uses_attribute() {
    assert_eq!(MyData::class_name(), "MyData");
    assert_eq!(MyData::root_code(), "MyData");
}

/// A struct without `#[oxyroot(class_name)]` must default to the struct
/// ident, and field-level `#[oxyroot(rename)]` must override the data-member
/// name recorded in the field descriptors.
#[derive(Marshaler)]
struct Renamed {
    #[oxyroot(rename = "fB")]
    b: bool,
    #[oxyroot(rename = "fArr")]
    arr: [i16; 3],
    plain: u8,
}

#[test]
fn derived_class_name_defaults_to_ident_and_rename_applies() {
    assert_eq!(Renamed::class_name(), "Renamed");
    match Renamed::kind() {
        MarshallerKind::Struct { fields } => {
            assert_eq!(
                fields,
                vec![
                    StructField {
                        name: "fB",
                        root_type: "bool",
                        array_len: None,
                    },
                    StructField {
                        name: "fArr",
                        root_type: "int16_t",
                        array_len: Some(3),
                    },
                    StructField {
                        name: "plain",
                        root_type: "uint8_t",
                        array_len: None,
                    },
                ]
            );
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }
}

/// `marshal()` must write the fields in declaration order, big-endian, with
/// the exact raw byte layout ROOT expects for the reference struct: no
/// framing (the WriteObjectAny framing is added by the branch write path),
/// no padding, `bool` as a single byte.
///
/// The expected bytes are the payload part of the ROOT 6.40.06 `WriteObjectAny`
/// dump of the reference struct (verified empirically, see
/// `oxyroot/tests/104_root_diff_write.rs`): after the 4-byte count + 4-byte
/// tag + NUL-terminated class name, `40 00 00 27 00 00 51 E9 C7 72 01 FF FF
/// FF D6 3F C0 00 00 C0 02 00 00 00 00 00 3F 00 00 00 3F C0 00 00 40 20 00
/// 00 40 60 00 00` — i.e. `b = true` (01), `i = -42`, `f = 1.5`,
/// `d = -2.25`, `arr = [0.5, 1.5, 2.5, 3.5]`.
#[test]
fn derived_marshal_writes_exact_root_payload() {
    let value = MyData {
        b: true,
        i: -42,
        f: 1.5,
        d: -2.25,
        arr: [0.5, 1.5, 2.5, 3.5],
    };

    let mut w = oxyroot::WBuffer::new(0);
    let n = value.marshal(&mut w).expect("marshal");
    assert_eq!(n, 33, "payload is 1 + 4 + 4 + 8 + 4*4 = 33 bytes");
    // WBuffer::new(0) starts empty and marshal() only appends, so the
    // consumed buffer holds exactly the written bytes.
    let bytes = w.buffer();
    assert_eq!(n as usize, bytes.len(), "byte count matches buffer length");

    let expected: Vec<u8> = vec![
        0x01, // b = true
        0xFF, 0xFF, 0xFF, 0xD6, // i = -42
        0x3F, 0xC0, 0x00, 0x00, // f = 1.5
        0xC0, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // d = -2.25
        0x3F, 0x00, 0x00, 0x00, // arr[0] = 0.5
        0x3F, 0xC0, 0x00, 0x00, // arr[1] = 1.5
        0x40, 0x20, 0x00, 0x00, // arr[2] = 2.5
        0x40, 0x60, 0x00, 0x00, // arr[3] = 3.5
    ];
    assert_eq!(bytes.as_slice(), expected.as_slice());
}

/// A derived `marshal` must be a pure appender: writing into a buffer that
/// already contains bytes (e.g. a framing prefix written earlier by the
/// branch write path) appends the payload right after, leaving the existing
/// bytes untouched — this is what makes the WriteObjectAny framing
/// (byte-count placeholder + tag + class name) composable.
#[derive(Marshaler)]
struct Tiny {
    a: i64,
    b: i64,
}

/// A 5-byte prefix struct to verify appends land after existing bytes.
#[derive(Marshaler)]
struct Prefix {
    x: u8,
    y: u8,
    z: u8,
    w: u8,
    v: u8,
}

#[test]
fn derived_marshal_appends_to_existing_buffer() {
    let mut w = oxyroot::WBuffer::new(0);
    // a framing prefix of 5 bytes already in the buffer
    let p = Prefix {
        x: 0xAA,
        y: 0xAA,
        z: 0xAA,
        w: 0xAA,
        v: 0xAA,
    };
    p.marshal(&mut w).unwrap();
    let value = Tiny { a: 1, b: 2 };
    let n = value.marshal(&mut w).unwrap();
    assert_eq!(n, 16);
    let bytes = w.buffer();
    assert_eq!(bytes.len(), 5 + 16);
    assert_eq!(&bytes[..5], &[0xAA; 5]);
    assert_eq!(
        &bytes[5..],
        &[
            0, 0, 0, 0, 0, 0, 0, 1, // a = 1
            0, 0, 0, 0, 0, 0, 0, 2, // b = 2
        ]
    );
}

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
                },
                StructField {
                    name: "label",
                    root_type: "string",
                    array_len: None,
                },
                StructField {
                    name: "weight",
                    root_type: "double",
                    array_len: None,
                },
                StructField {
                    name: "arr",
                    root_type: "float",
                    array_len: Some(2),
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
