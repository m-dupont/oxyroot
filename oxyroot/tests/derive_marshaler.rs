//! Unit tests for `#[derive(Marshaler)]` generated code (acceptance
//! criterion 2): the derive must produce a `Marshaler` impl whose `kind()`
//! reports the exact field descriptors (ROOT type names, `array_len`,
//! `rename` handling), whose `class_name()` honours `#[oxyroot(class_name)]`,
//! and whose `marshal()` writes the raw fields in declaration order.
//!
//! Gated behind `#[cfg(feature = "derive")]` like the rest of the derive
//! surface.

#![cfg(feature = "derive")]

use oxyroot::{Marshaler, MarshallerKind, StructField, StructVecElement};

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

// ----------------------------------------------------------------------
// Vec fields (Lot 5b3): 1D `Vec<T>` members are accepted, written through
// the ROOT 6.40.06 in-struct `TStreamerSTL` vector framing, and reported
// with the exact `StructVecElement` metadata ROOT writes.
// ----------------------------------------------------------------------

/// A struct with 1D `Vec<T>` members of several element types, plus
/// `#[oxyroot(class_name)]` and `#[oxyroot(rename)]` applied to a Vec
/// field: the field descriptors must report `vec: Some(StructVecElement {
/// .. })` with the canonical ROOT element spelling, ctype and element size
/// (verified against the ROOT 6.40.06-written `ProbeAll` probe struct), and
/// honour the rename attribute.
#[derive(Marshaler)]
#[oxyroot(class_name = "VecData")]
struct WithVecs {
    id: i32,
    #[oxyroot(rename = "v_i32")]
    vi: Vec<i32>,
    #[oxyroot(rename = "v_bool")]
    vb: Vec<bool>,
    #[oxyroot(rename = "v_str")]
    vs: Vec<String>,
    #[oxyroot(rename = "v_u64")]
    vu: Vec<u64>,
    #[oxyroot(rename = "v_f64")]
    vf: Vec<f64>,
}

/// `kind()` must report the exact `StructVecElement` metadata of every
/// `Vec<T>` field (canonical ROOT element spelling, `fCtype`, element size),
/// with `array_len: None` and the `rename` attribute honoured.
#[test]
fn derived_kind_reports_vec_field_descriptors() {
    match WithVecs::kind() {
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
                    name: "v_i32",
                    root_type: "int",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "int",
                        ctype: 3,
                        esize: 4,
                        inner_class_name: None,
                    }),
                    nested: None,
                },
                StructField {
                    name: "v_bool",
                    root_type: "bool",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "bool",
                        ctype: 18,
                        esize: 1,
                        inner_class_name: None,
                    }),
                    nested: None,
                },
                StructField {
                    name: "v_str",
                    root_type: "string",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "string",
                        ctype: 61,
                        esize: 0,
                        inner_class_name: None,
                    }),
                    nested: None,
                },
                StructField {
                    name: "v_u64",
                    root_type: "unsigned long",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "unsigned long",
                        ctype: 14,
                        esize: 8,
                        inner_class_name: None,
                    }),
                    nested: None,
                },
                StructField {
                    name: "v_f64",
                    root_type: "double",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "double",
                        ctype: 8,
                        esize: 8,
                        inner_class_name: None,
                    }),
                    nested: None,
                },
            ];
            assert_eq!(fields, expected);
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }
}

/// `class_name()` must still honour `#[oxyroot(class_name)]` when the struct
/// carries `Vec<T>` fields.
#[test]
fn derived_vec_struct_class_name_uses_attribute() {
    assert_eq!(WithVecs::class_name(), "VecData");
}

/// `marshal()` must write a `Vec<i32>` member with the ROOT 6.40.06
/// in-struct vector framing — NOT the standalone `Vec<T>::marshal` format
/// (bare i32 count + elements):
///
/// ```text
/// [masked u32 byte count][u16 version = 0x000A][i32 n_elems][n * 4 raw BE elements]
/// ```
///
/// verified byte-for-byte against the ROOT 6.40.06 `ProbeAll` probe dump:
/// an empty `vector<int>` is `40 00 00 06 00 0A 00 00 00 00` (10 bytes),
/// and a 3-element vector `[1, -2, 3]` is `40 00 00 12 00 0A 00 00 00 03`
/// + 12 raw BE bytes (count 0x12 = 18 = 2 + 4 + 12).
#[test]
fn derived_marshal_vec_field_uses_stl_framing() {
    // empty Vec<i32>: 10-byte header only
    let v = WithVecs {
        id: 1,
        vi: Vec::new(),
        vb: Vec::new(),
        vs: Vec::new(),
        vu: Vec::new(),
        vf: Vec::new(),
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    let empty_header: &[u8] = &[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00];
    // The empty header appears 5 times (one per Vec member), right after the
    // 4-byte id.
    // The 5 empty vector headers occupy the 50 bytes right after the id, at
    // non-overlapping 10-byte offsets.
    assert_eq!(&bytes[4..54], empty_header.repeat(5), "{bytes:x?}");

    // Vec<i32> = [1, -2, 3]: count 22, 12 raw bytes
    let v = WithVecs {
        id: 1,
        vi: vec![1, -2, 3],
        vb: Vec::new(),
        vs: Vec::new(),
        vu: Vec::new(),
        vf: Vec::new(),
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    let mut expected: Vec<u8> = vec![0x00, 0x00, 0x00, 0x01]; // id = 1
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x12, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x03]);
    expected.extend_from_slice(&1i32.to_be_bytes());
    expected.extend_from_slice(&(-2i32).to_be_bytes());
    expected.extend_from_slice(&3i32.to_be_bytes());
    // 4 empty vector headers follow
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]);
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]);
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]);
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(bytes.as_slice(), expected.as_slice());

    // Vec<bool> = [true, false, true]: one byte per element (01 00 01),
    // count = 2 + 4 + 3 = 9.
    let v = WithVecs {
        id: 1,
        vi: Vec::new(),
        vb: vec![true, false, true],
        vs: Vec::new(),
        vu: Vec::new(),
        vf: Vec::new(),
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    let bool_block: &[u8] = &[
        0x40, 0x00, 0x00, 0x09, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x03, 0x01, 0x00, 0x01,
    ];
    assert!(
        bytes.windows(bool_block.len()).any(|w| w == bool_block),
        "the bool vector block must appear verbatim in {bytes:x?}"
    );
}

/// `marshal()` must write a `Vec<String>` member with the ROOT 6.40.06
/// in-struct framing: the vector header (`[masked count][00 0A][n]`) followed
/// by per-element bare `WriteStdString` blocks (NO per-element `00 0A`).
#[test]
fn derived_marshal_vec_string_field_uses_stl_framing() {
    let v = WithVecs {
        id: 1,
        vi: Vec::new(),
        vb: Vec::new(),
        vs: vec!["hi".to_string(), String::new()],
        vu: Vec::new(),
        vf: Vec::new(),
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    // count = 2 (version) + 4 (n) + 3 ("hi" block) + 1 ("" block) = 10
    let expected: Vec<u8> = [
        &[0x40, 0x00, 0x00, 0x0A, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x02][..],
        &[0x02, b'h', b'i'][..],
        &[0x00][..],
    ]
    .concat();
    assert!(
        bytes
            .windows(expected.len())
            .any(|w| w == expected.as_slice()),
        "the vector<string> block must appear verbatim in {bytes:x?}"
    );
}

/// The `Vec<T>` framing must round-trip through the matching reader helpers
/// (`RBuffer::read_stl_vec_*`) for every element type and length class
/// (empty, single, multi, long strings), proving the writer and reader agree
/// on the framing (this is the closure used by the differential read-back
/// tests).
#[test]
fn derived_marshal_vec_field_roundtrips_through_reader() {
    let v = WithVecs {
        id: 42,
        vi: vec![-1, 0, 1, i32::MIN, i32::MAX],
        vb: vec![false, true, true, false],
        vs: vec![
            String::new(),
            "hi".to_string(),
            "x".repeat(300),
            "héllo 🚀".to_string(),
        ],
        vu: vec![u64::MAX, 0, 7],
        vf: vec![f64::MIN, f64::MAX, 2.5],
    };
    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();

    let mut r = oxyroot::RBuffer::new(&bytes, 0);
    assert_eq!(r.read_i32().unwrap(), 42);
    assert_eq!(r.read_stl_vec_i32().unwrap(), v.vi);
    assert_eq!(r.read_stl_vec_bool().unwrap(), v.vb);
    assert_eq!(r.read_stl_vec_string().unwrap(), v.vs);
    assert_eq!(r.read_stl_vec_u64().unwrap(), v.vu);
    assert_eq!(r.read_stl_vec_f64().unwrap(), v.vf);
    assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
}

// ----------------------------------------------------------------------
// Nested custom struct fields (Lot 6a): a plain path-typed field whose
// type implements `Marshaler` with `MarshallerKind::Struct` is accepted,
// written through the ROOT `WriteClassBuffer` per-entry framing
// (`WBuffer::write_struct_nested_member`) and reported with the exact
// `NestedStructInfo` metadata (ROOT class name + field descriptors) the
// `TStreamerObjectAny` element and the nested type's own `TStreamerInfo`
// record need.
// ----------------------------------------------------------------------

/// The innermost leaf struct of the 3-level nesting chain.
#[derive(Marshaler)]
#[oxyroot(class_name = "Leaf")]
struct LeafData {
    tag: i32,
    d: f64,
}

/// The middle struct: a nested `Leaf` plus a `String` and a `Vec<i32>`
/// member (proving `write_struct_nested_member` is uniformly recursive:
/// the nested level's own members keep the regular in-struct framing).
#[derive(Marshaler)]
#[oxyroot(class_name = "Middle")]
struct MiddleData {
    id: i32,
    #[oxyroot(rename = "leaf")]
    lf: LeafData,
    lbl: String,
    vals: Vec<i32>,
}

/// The outer struct: a nested `Middle`, a duplicated `Middle` (dedup of
/// the same class name must collapse to ONE record) and a primitive.
#[derive(Marshaler)]
#[oxyroot(class_name = "Outer")]
struct OuterData {
    first: MiddleData,
    second: MiddleData,
    n: i32,
}

/// `kind()` must report `nested: Some(NestedStructInfo { .. })` for a
/// nested struct field, with the nested type's ROOT class name (honouring
/// its own `#[oxyroot(class_name)]`) and its exact field descriptors
/// (recursively: the nested `Leaf` field of `Middle` is itself reported
/// with its own `NestedStructInfo`).
#[test]
fn derived_kind_reports_nested_field_descriptors() {
    match MiddleData::kind() {
        MarshallerKind::Struct { fields } => {
            assert_eq!(fields.len(), 4);
            // id
            assert_eq!(
                fields[0],
                StructField {
                    name: "id",
                    root_type: "int",
                    array_len: None,
                    vec: None,
                    nested: None,
                }
            );
            // nested Leaf (renamed)
            let nested = fields[1].nested.as_ref().expect("nested descriptor");
            assert_eq!(nested.class_name, "Leaf");
            assert_eq!(
                nested.fields,
                [
                    StructField {
                        name: "tag",
                        root_type: "int",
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
                ]
            );
            // lbl
            assert_eq!(
                fields[2],
                StructField {
                    name: "lbl",
                    root_type: "string",
                    array_len: None,
                    vec: None,
                    nested: None,
                }
            );
            // vals
            assert_eq!(
                fields[3],
                StructField {
                    name: "vals",
                    root_type: "int",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "int",
                        ctype: 3,
                        esize: 4,
                        inner_class_name: None,
                    }),
                    nested: None,
                }
            );
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }

    // The nested descriptor identity is stable across calls (same class
    // name, same fields) — the descriptors are pure data, not per-call
    // state.
    match MiddleData::kind() {
        MarshallerKind::Struct { fields } => {
            let a = fields[1].nested.as_ref().unwrap().clone();
            let b = fields[1].nested.as_ref().unwrap().clone();
            assert_eq!(a, b);
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }
}

/// `marshal()` must write a nested struct member with the ROOT
/// `WriteClassBuffer` per-entry framing — NOT the bare member sequence of a
/// top-level struct entry:
///
/// ```text
/// [masked u32 count][i16 class version = 1][nested struct's bare member sequence]
/// ```
///
/// where the masked u32 count covers everything AFTER the count field
/// (ROOT `TBufferFile::SetByteCount` semantics): the version field (2 bytes)
/// plus the nested member sequence. Verified byte-for-byte on a
/// `Middle { id: 7, lf: Leaf { tag: -1, d: 1.0 }, lbl: "x", vals: [] }`:
///
/// * `id` = 7 (bare 4-byte BE),
/// * the `leaf` block: count `40 00 00 0E` (14 = 2 + 12), version `00 01`,
///   then `Leaf`'s bare members (`FF FF FF FF` + 8-byte BE 1.0),
/// * the `lbl` block: the regular in-struct string framing,
/// * the `vals` block: the regular in-struct empty-vector framing.
#[test]
fn derived_marshal_nested_field_uses_class_buffer_framing() {
    let v = MiddleData {
        id: 7,
        lf: LeafData { tag: -1, d: 1.0 },
        lbl: "x".to_string(),
        vals: Vec::new(),
    };
    let mut w = oxyroot::WBuffer::new(0);
    let n = v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    assert_eq!(n as usize, bytes.len());

    let mut expected: Vec<u8> = vec![0x00, 0x00, 0x00, 0x07]; // id = 7
    // nested Leaf block: count 14 = version (2) + tag (4) + d (8)
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0E]);
    expected.extend_from_slice(&[0x00, 0x01]); // class version 1 (i16 BE)
    expected.extend_from_slice(&(-1i32).to_be_bytes()); // tag
    expected.extend_from_slice(&1.0f64.to_be_bytes()); // d
    // lbl "x": count 4 = 00 0A + length + 'x'
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x04, 0x00, 0x0A, 0x01, b'x']);
    // vals []: the 10-byte empty-vector header
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x06, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x00]);
    assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
}

/// The nested framing must round-trip through `RBuffer::
/// read_struct_nested_member` at BOTH nesting levels of a 3-level chain
/// (`Outer -> Middle -> Leaf`), proving `write_struct_nested_member` is
/// uniformly recursive: the writer and the reader agree on the per-level
/// `[masked u32 count][i16 version = 1][member sequence]` frame.
#[test]
fn derived_nested_framing_roundtrips_through_reader_at_both_levels() {
    let v = OuterData {
        first: MiddleData {
            id: 1,
            lf: LeafData { tag: 11, d: 1.5 },
            lbl: "one".to_string(),
            vals: vec![-5, 5],
        },
        second: MiddleData {
            id: 2,
            lf: LeafData {
                tag: i32::MIN,
                d: f64::MAX,
            },
            lbl: String::new(),
            vals: vec![],
        },
        n: 3,
    };

    let mut w = oxyroot::WBuffer::new(0);
    v.marshal(&mut w).unwrap();
    let bytes = w.buffer();

    // Manual member-by-member decode, mirroring the derive's marshal order.
    let mut r = oxyroot::RBuffer::new(&bytes, 0);

    // first: nested Middle (level 1), then second: nested Middle, then n.
    let first = r
        .read_struct_nested_member(|r| {
            let id = r.read_i32()?;
            let lf = r.read_struct_nested_member(|r| {
                Ok(LeafData {
                    tag: r.read_i32()?,
                    d: r.read_f64()?,
                })
            })?;
            let lbl = r.read_stl_string_member()?;
            let vals = r.read_stl_vec_i32()?;
            Ok(MiddleData { id, lf, lbl, vals })
        })
        .unwrap();
    assert_eq!(first.id, 1);
    assert_eq!(first.lf.tag, 11);
    assert_eq!(first.lf.d, 1.5);
    assert_eq!(first.lbl, "one");
    assert_eq!(first.vals, vec![-5, 5]);

    let second = r
        .read_struct_nested_member(|r| {
            let id = r.read_i32()?;
            let lf = r.read_struct_nested_member(|r| {
                Ok(LeafData {
                    tag: r.read_i32()?,
                    d: r.read_f64()?,
                })
            })?;
            let lbl = r.read_stl_string_member()?;
            let vals = r.read_stl_vec_i32()?;
            Ok(MiddleData { id, lf, lbl, vals })
        })
        .unwrap();
    assert_eq!(second.id, 2);
    assert_eq!(second.lf.tag, i32::MIN);
    assert_eq!(second.lf.d, f64::MAX);
    assert!(second.lbl.is_empty());
    assert!(second.vals.is_empty());

    assert_eq!(r.read_i32().unwrap(), 3);
    assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
}

// ----------------------------------------------------------------------
// Lot 6b: `[Inner; N]` fixed arrays and `Vec<Inner>` vectors of custom
// structs — accepted by the derive, reported with the exact nested +
// (array_len | vec) descriptors, and written through the
// `write_struct_nested_array_member` / `write_struct_vec_nested_member`
// framing.
// ----------------------------------------------------------------------

/// The inner element struct of the Lot 6b test structs.
#[derive(Marshaler, Clone, Copy, Debug, PartialEq)]
#[oxyroot(class_name = "Inner")]
struct InnerData {
    code: i32,
    pt: f64,
}

/// A struct with a `[Inner; N]` array member and a `Vec<Inner>` member,
/// with `#[oxyroot(rename)]` applied to both: the descriptors must carry
/// `nested` + `array_len: Some(N)` for the array and BOTH `vec` (with
/// `inner_class_name = Some("Inner")`) and `nested` for the vector, and
/// honour the rename attribute.
#[derive(Marshaler)]
#[oxyroot(class_name = "Outer6b")]
struct WithNestedCollections {
    id: i32,
    #[oxyroot(rename = "fixed")]
    fx: [InnerData; 2],
    #[oxyroot(rename = "items")]
    it: Vec<InnerData>,
}

/// `kind()` must report the exact Lot 6b descriptors: `[Inner; N]` as
/// `nested` + `array_len: Some(2)` (no `vec`), `Vec<Inner>` as `vec` (with
/// `inner_class_name = Some("Inner")`, ctype 61, esize 24) AND `nested`
/// (the nested type's own record is registered too), with the rename
/// attribute honoured.
#[test]
fn derived_kind_reports_nested_collection_descriptors() {
    match WithNestedCollections::kind() {
        MarshallerKind::Struct { fields } => {
            assert_eq!(fields.len(), 3);
            // id
            assert_eq!(
                fields[0],
                StructField {
                    name: "id",
                    root_type: "int",
                    array_len: None,
                    vec: None,
                    nested: None,
                }
            );
            // fixed: [Inner; 2]
            assert_eq!(fields[1].name, "fixed");
            assert_eq!(fields[1].array_len, Some(2));
            assert!(fields[1].vec.is_none());
            let nested = fields[1].nested.as_ref().expect("nested descriptor");
            assert_eq!(nested.class_name, "Inner");
            assert_eq!(
                nested.fields,
                [
                    StructField {
                        name: "code",
                        root_type: "int",
                        array_len: None,
                        vec: None,
                        nested: None,
                    },
                    StructField {
                        name: "pt",
                        root_type: "double",
                        array_len: None,
                        vec: None,
                        nested: None,
                    },
                ]
            );
            // items: Vec<Inner>
            assert_eq!(fields[2].name, "items");
            assert_eq!(fields[2].array_len, None);
            let ve = fields[2].vec.as_ref().expect("vec descriptor");
            assert_eq!(ve.inner_class_name, Some("Inner"));
            assert_eq!(ve.ctype, 61);
            assert_eq!(ve.esize, 24);
            let nested = fields[2].nested.as_ref().expect("nested descriptor");
            assert_eq!(nested.class_name, "Inner");
        }
        other => panic!("expected MarshallerKind::Struct, got {other:?}"),
    }
}

/// `marshal()` must write a `[Inner; N]` member as N CONSECUTIVE per-element
/// `WriteClassBuffer` frames (no outer array frame) and a `Vec<Inner>`
/// member as the object-wise `[masked count][u16 0x000A][i32 n][frames]`
/// block — verified byte-for-byte against the decoded probe layout.
#[test]
fn derived_marshal_nested_collections_uses_class_buffer_framing() {
    let v = WithNestedCollections {
        id: 7,
        fx: [
            InnerData { code: 1, pt: 0.5 },
            InnerData { code: -1, pt: -0.5 },
        ],
        it: vec![InnerData { code: 9, pt: 2.5 }],
    };
    let mut w = oxyroot::WBuffer::new(0);
    let n = v.marshal(&mut w).unwrap();
    let bytes = w.buffer();
    assert_eq!(n as usize, bytes.len());

    let mut expected: Vec<u8> = vec![0x00, 0x00, 0x00, 0x07]; // id = 7
    // fixed[0]: count = 2 + 4 + 8 = 14, version 1, code, pt
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0E, 0x00, 0x01]);
    expected.extend_from_slice(&1i32.to_be_bytes());
    expected.extend_from_slice(&0.5f64.to_be_bytes());
    // fixed[1]: consecutive frame, no outer array wrapper
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0E, 0x00, 0x01]);
    expected.extend_from_slice(&(-1i32).to_be_bytes());
    expected.extend_from_slice(&(-0.5f64).to_be_bytes());
    // items: [masked count][00 0A][n = 1][one element frame]
    // The element frame is 18 bytes (count field 4 + count value 14 =
    // version (2) + code (4) + pt (8)), so the vector count is
    // 2 + 4 + 18 = 24.
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x18, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x01]);
    expected.extend_from_slice(&[0x40, 0x00, 0x00, 0x0E, 0x00, 0x01]);
    expected.extend_from_slice(&9i32.to_be_bytes());
    expected.extend_from_slice(&2.5f64.to_be_bytes());
    assert_eq!(bytes.as_slice(), expected.as_slice(), "{bytes:x?}");
}

/// The Lot 6b framing must round-trip through the reader helpers
/// (`read_struct_nested_array_member` / `read_struct_vec_nested_member`)
/// for the empty, single and multi-element length classes, proving the
/// writer and reader agree.
#[test]
fn derived_nested_collections_roundtrip_through_reader() {
    for (fx, it) in [
        ([InnerData { code: 0, pt: 0.0 }; 2], Vec::new()),
        (
            [
                InnerData { code: 3, pt: 1.5 },
                InnerData { code: -3, pt: -1.5 },
            ],
            vec![InnerData { code: 7, pt: 2.5 }],
        ),
        (
            [InnerData {
                code: i32::MIN,
                pt: f64::MIN,
            }; 2],
            vec![
                InnerData { code: 1, pt: 0.0 },
                InnerData { code: 2, pt: 0.0 },
                InnerData { code: 3, pt: 0.0 },
            ],
        ),
    ] {
        let v = WithNestedCollections {
            id: 42,
            fx,
            it: it.clone(),
        };
        let mut w = oxyroot::WBuffer::new(0);
        v.marshal(&mut w).unwrap();
        let bytes = w.buffer();

        let mut r = oxyroot::RBuffer::new(&bytes, 0);
        assert_eq!(r.read_i32().unwrap(), 42);
        let got_fx = r
            .read_struct_nested_array_member(2, |r| {
                Ok(InnerData {
                    code: r.read_i32()?,
                    pt: r.read_f64()?,
                })
            })
            .unwrap();
        assert_eq!(got_fx, fx.to_vec());
        let got_it = r
            .read_struct_vec_nested_member(|r| {
                Ok(InnerData {
                    code: r.read_i32()?,
                    pt: r.read_f64()?,
                })
            })
            .unwrap();
        assert_eq!(got_it, it);
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
    }
}

// ----------------------------------------------------------------------
// Lot 7a: `marshal_field` — per-field marshaling by 0-based declaration
// index, used by the split `TBranchElement` writer.
// ----------------------------------------------------------------------

/// A flat struct covering every supported primitive scalar and 1D fixed
/// array shape, used to verify `marshal_field` byte-exactness per field.
#[derive(Marshaler)]
#[oxyroot(class_name = "FlatAll")]
struct FlatAll {
    b: bool,
    i8_: i8,
    u8_: u8,
    i16_: i16,
    u16_: u16,
    i32_: i32,
    u32_: u32,
    i64_: i64,
    u64_: u64,
    f32_: f32,
    f64_: f64,
    arr_f32: [f32; 3],
    arr_u16: [u16; 2],
}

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

/// A manual `Marshaler` impl that does not override `marshal_field` must
/// keep compiling through the default trait method, which returns `Err`.
struct ManualMarshaler;

impl Marshaler for ManualMarshaler {
    fn marshal(&self, _w: &mut oxyroot::WBuffer) -> oxyroot::MarshallerResult<i64> {
        Ok(0)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Primitive
    }
    fn class_name() -> String {
        "ManualMarshaler".to_string()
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
