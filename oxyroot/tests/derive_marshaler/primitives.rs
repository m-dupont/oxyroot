//! Primitive / scalar field descriptors, `class_name()` handling and
//! whole-struct `marshal()` byte-exactness for `#[derive(Marshaler)]`.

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
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "i",
                    root_type: "int",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "f",
                    root_type: "float",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "d",
                    root_type: "double",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "arr",
                    root_type: "float",
                    array_len: Some(4),
                    vec: None,
                    nested: None,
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
                        vec: None,
                        nested: None,
                    },
                    StructField {
                        name: "fArr",
                        root_type: "int16_t",
                        array_len: Some(3),
                        vec: None,
                        nested: None,
                    },
                    StructField {
                        name: "plain",
                        root_type: "uint8_t",
                        array_len: None,
                        vec: None,
                        nested: None,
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
