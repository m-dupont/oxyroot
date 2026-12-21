//! 1D `Vec<T>` fields (Lot 5b3): descriptors and STL vector framing.

use oxyroot::{Marshaler, MarshallerKind, StructField, StructVecElement};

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
