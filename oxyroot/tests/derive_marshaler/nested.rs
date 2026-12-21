//! Nested custom struct fields (Lot 6a) and nested collections (Lot 6b).

use oxyroot::{Marshaler, MarshallerKind, StructField, StructVecElement};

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
