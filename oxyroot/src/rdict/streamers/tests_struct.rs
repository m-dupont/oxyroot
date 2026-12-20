use crate::rbytes::{StructField, StructVecElement};
use crate::rdict::Streamer;
use crate::rdict::streamers::make_streamer_for_marshaler_type;
use crate::rdict::streamers::make_struct_streamer_info;
use crate::rdict::streamers::tests::assert_vtype_is_stl_vector;
use crate::rmeta::{Enum, EnumNamed};
use crate::root::traits::{Named, Object};

// ------------------------------------------------------------------
// Flat custom struct TStreamerInfo (Lot 5b1)
// ------------------------------------------------------------------

/// A flat custom struct field descriptor for the unit tests: the ROOT
/// C++ type name is written directly (as `#[derive(Marshaler)]` would
/// generate it), so the struct builder can be tested without the derive.
pub(crate) fn field(
    name: &'static str,
    root_type: &'static str,
    array_len: Option<usize>,
) -> StructField {
    StructField {
        name,
        root_type,
        array_len,
        vec: None,
        nested: None,
    }
}

/// A 1D `Vec<T>` field descriptor for the unit tests: `root_type` is the
/// canonical ROOT C++ element name ROOT folds into the checksum inside
/// `vector<...>` (verified against the ROOT 6.40.06-written `ProbeAll`
/// probe struct), `ctype` the ROOT `TStreamerSTL::fCtype` and `esize` the
/// element size in bytes (1 for `bool`).
pub(crate) fn vec_field(
    name: &'static str,
    root_type: &'static str,
    ctype: i32,
    esize: i32,
) -> StructField {
    StructField {
        name,
        root_type,
        array_len: None,
        vec: Some(StructVecElement {
            root_type,
            ctype,
            esize,
            inner_class_name: None,
        }),
        nested: None,
    }
}

/// A nested custom struct field descriptor for the unit tests (Lot 6a):
/// the nested ROOT class name and the nested field descriptors (leaked
/// into `&'static`, mirroring the `Box::leak` the `#[derive(Marshaler)]`
/// macro generates), as the derive produces them for a plain path-typed
/// field implementing `Marshaler`.
pub(crate) fn nested_field(
    name: &'static str,
    class_name: &'static str,
    fields: Vec<StructField>,
) -> StructField {
    StructField {
        name,
        root_type: "",
        array_len: None,
        vec: None,
        nested: Some(crate::rbytes::NestedStructInfo {
            class_name,
            fields: Box::leak(fields.into_boxed_slice()),
        }),
    }
}

// ------------------------------------------------------------------
// Lot 6b: `[Inner; N]` arrays and `Vec<Inner>` vectors of custom structs
// ------------------------------------------------------------------

/// A `Vec<Inner>` field descriptor for the unit tests (Lot 6b): BOTH the
/// `vec` collection metadata (`inner_class_name = Some(Inner)`) AND the
/// nested struct descriptor are set, exactly as the `#[derive(Marshaler)]`
/// macro produces them — the dispatch under test must pick the `vec`
/// (TStreamerSTL) arm and NEVER the nested-only TStreamerObjectAny arm.
fn vec_nested_field(name: &'static str, class_name: &'static str) -> StructField {
    StructField {
        name,
        root_type: "",
        array_len: None,
        vec: Some(StructVecElement {
            root_type: "",
            ctype: 61,
            esize: 24,
            inner_class_name: Some(class_name),
        }),
        nested: Some(crate::rbytes::NestedStructInfo {
            class_name,
            fields: Box::leak(vec![field("x", "int", None)].into_boxed_slice()),
        }),
    }
}

/// An `[Inner; N]` field descriptor for the unit tests (Lot 6b): the
/// nested struct descriptor plus `array_len = Some(N)` (no `vec`),
/// exactly as the derive produces them.
fn nested_array_field(name: &'static str, class_name: &'static str, n: usize) -> StructField {
    StructField {
        name,
        root_type: "",
        array_len: Some(n),
        vec: None,
        nested: Some(crate::rbytes::NestedStructInfo {
            class_name,
            fields: Box::leak(vec![field("x", "int", None)].into_boxed_slice()),
        }),
    }
}

/// A `Vec<Inner>` field (`vec` + `nested` both set) must dispatch to the
/// `TStreamerSTL` arm — `fType = 300` (`kSTL`), `fTypeName =
/// "vector<Inner>"`, `fCtype = 61` (`kObject`), title `" (Inner)"` — and
/// NEVER to the `TStreamerObjectAny` of a single nested object (the
/// dispatch-hazard guard of the explicit `(vec, nested, array_len)`
/// dispatch).
#[test]
fn make_struct_streamer_info_vec_nested_dispatches_to_stl() {
    let si = make_struct_streamer_info("Outer", &[vec_nested_field("items", "Inner")]).unwrap();
    assert_eq!(si.elems.list.len(), 1);
    match &si.elems.list[0] {
        Streamer::Stl(stl) => {
            assert_eq!(stl.element.etype().to_i32(), 300, "fType kSTL");
            assert_eq!(stl.element.ename, "vector<Inner>");
            assert_eq!(stl.element.esize, 24);
            assert_eq!(stl.element.arr_dim, 0);
            assert_eq!(stl.element.arr_len, 0);
            assert_eq!(stl.ctype, Enum::Named(EnumNamed::Object));
            assert_vtype_is_stl_vector(&stl.vtype);
            assert_eq!(stl.element.title(), " (Inner)");
        }
        other => panic!(
            "Vec<Inner> must dispatch to Streamer::Stl, got class {}",
            other.class()
        ),
    }
}

/// A `[Inner; N]` field (`nested` + `array_len` set) must dispatch to the
/// ARRAY `TStreamerObjectAny` arm — `fType = 82` (`kOffsetL + kAny`),
/// `fTypeName = "Inner"`, `fArrayDim = 1`, `fArrayLength = N`,
/// `fMaxIndex = [N, 0, 0, 0, 0]`, `fSize = N * sizeof(Inner)` — and never
/// to the scalar-struct arm.
#[test]
fn make_struct_streamer_info_nested_array_dispatches_to_array_object_any() {
    // `Inner` here has one `int` member (sizeof 4), so `fixed[2]` has
    // fSize = 8.
    let si =
        make_struct_streamer_info("Outer", &[nested_array_field("fixed", "Inner", 2)]).unwrap();
    assert_eq!(si.elems.list.len(), 1);
    match &si.elems.list[0] {
        Streamer::ObjectAny(oa) => {
            let el = &oa.element;
            assert_eq!(el.etype().to_i32(), 82, "fType kOffsetL + kAny");
            assert_eq!(el.ename, "Inner");
            assert_eq!(el.arr_dim, 1);
            assert_eq!(el.arr_len, 2);
            assert_eq!(el.max_idx, [2, 0, 0, 0, 0]);
            assert_eq!(el.esize, 8, "fSize = N * sizeof(Inner)");
        }
        other => panic!(
            "[Inner; N] must dispatch to Streamer::ObjectAny, got class {}",
            other.class()
        ),
    }
}

/// The exact probe `Inner` field descriptors of the Lot 6b ROOT probe
/// (`Inner { Int_t code; std::string tag; std::vector<Int_t> vals;
/// Leaf pt; }`, 72 bytes in C++: 4 + 32 + 24 + 8 + 4 bytes of struct
/// alignment). The `fSize` of the `[Inner; N]` array element and of a
/// single `Inner` member is `N * sizeof(Inner)` / `sizeof(Inner)`, so
/// the test descriptors must carry the full probe `Inner` layout.
fn probe_inner_fields() -> Vec<StructField> {
    vec![
        field("code", "int", None),
        field("tag", "string", None),
        vec_field("vals", "int", 3, 4),
        nested_field(
            "pt",
            "Leaf",
            vec![field("x", "float", None), field("y", "float", None)],
        ),
        // 4 bytes of C++ struct alignment padding: not a data member on
        // the wire, but part of `sizeof(Inner)` (72).
        field("pad", "int", None),
    ]
}

/// The Lot 6b probe struct (`Outer { Int_t id; Inner fixed[2];
/// std::vector<Inner> items; }` with `Inner` = 72 bytes) must produce
/// the exact streamer element metadata decoded from the ROOT 6.40.06
/// probe file: `id` basic 3 size 4; `fixed` ObjectAny type 82 typename
/// `Inner` size 144 arrdim 1 arrlen 2 maxidx0 2; `items` STL type 300
/// typename `vector<Inner>` size 24 ctype 61 title `' (Inner)'`.
#[test]
fn make_struct_streamer_info_lot6b_probe_matches_root_6_40_06() {
    // The probe `Inner` embedded in the `[Inner; N]` / `Vec<Inner>`
    // fields: the array element fSize is N * sizeof(Inner).
    // The `[Inner; N]` array element carries the probe `Inner`
    // descriptor (its fSize is N * sizeof(Inner) = 144).
    let inner_ni = crate::rbytes::NestedStructInfo {
        class_name: "Inner",
        fields: Box::leak(probe_inner_fields().into_boxed_slice()),
    };
    let outer_fields = vec![
        field("id", "int", None),
        StructField {
            name: "fixed",
            root_type: "",
            array_len: Some(2),
            vec: None,
            nested: Some(inner_ni),
        },
        vec_nested_field("items", "Inner"),
    ];
    let si = make_struct_streamer_info("Outer", &outer_fields).unwrap();

    let elems = &si.elems.list;
    assert_eq!(elems.len(), 3);

    // id: basic type 3, size 4.
    let id = elems[0].element();
    assert_eq!(id.etype().to_i32(), 3);
    assert_eq!(id.esize, 4);

    // fixed: array ObjectAny type 82, typename Inner, size 2 * 72 = 144,
    // arrdim 1, arrlen 2, maxidx0 2.
    let fixed = elems[1].element();
    assert_eq!(fixed.etype().to_i32(), 82);
    assert_eq!(fixed.ename, "Inner");
    assert_eq!(fixed.esize, 144);
    assert_eq!(fixed.arr_dim, 1);
    assert_eq!(fixed.arr_len, 2);
    assert_eq!(fixed.max_idx, [2, 0, 0, 0, 0]);

    // items: STL type 300, typename vector<Inner>, size 24, ctype 61,
    // title ' (Inner)'.
    match &elems[2] {
        Streamer::Stl(stl) => {
            assert_eq!(stl.element.etype().to_i32(), 300);
            assert_eq!(stl.element.ename, "vector<Inner>");
            assert_eq!(stl.element.esize, 24);
            assert_eq!(stl.ctype, Enum::Named(EnumNamed::Object));
            assert_eq!(stl.element.title(), " (Inner)");
        }
        other => panic!("items must be Streamer::Stl, got {}", other.class()),
    }
}

/// The Lot 6b probe checksums: `compute_streamer_info_checksum` must
/// reproduce ROOT's `TClass::GetCheckSum()` values measured on the
/// ROOT-written 6.40.06 probe file — `Outer` = 3154780264 and
/// `Inner` = 2899435821 (the probe `Inner` has a 4-byte trailing
/// alignment pad, which is NOT a data member and must NOT be folded:
/// the fold is `"Inner" + "code" + "int" + "tag" + "string" + "vals" +
/// "vector<int>" + "pt" + "Leaf"`, and `"Outer" + "id" + "int" +
/// "fixed" + "Inner" + [2] + "items" + "vector<Inner>"` for `Outer`).
#[test]
fn make_struct_streamer_info_lot6b_probe_checksum_parity() {
    use crate::rdict::checksum::compute_streamer_info_checksum;

    // The probe `Inner` record (no alignment pad in the fold).
    let inner_si = make_struct_streamer_info(
        "Inner",
        &[
            field("code", "int", None),
            field("tag", "string", None),
            vec_field("vals", "int", 3, 4),
            nested_field(
                "pt",
                "Leaf",
                vec![field("x", "float", None), field("y", "float", None)],
            ),
        ],
    )
    .unwrap();
    assert_eq!(
        compute_streamer_info_checksum("Inner", &inner_si.elems.list),
        2899435821
    );

    // The probe `Outer` record.
    let outer_fields = vec![
        field("id", "int", None),
        nested_array_field("fixed", "Inner", 2),
        vec_nested_field("items", "Inner"),
    ];
    let si = make_struct_streamer_info("Outer", &outer_fields).unwrap();
    assert_eq!(
        compute_streamer_info_checksum("Outer", &si.elems.list),
        3154780264
    );
}

/// Lot H2: `make_struct_streamer_info` must return
/// `Err(rdict::Error::Unsupported)` for a field whose `root_type` is not
/// a supported primitive (here `"Complex128"`), never panic.
#[test]
fn make_struct_streamer_info_unsupported_field_type_returns_error() {
    let fields = vec![field("c", "Complex128", None)];
    let err = make_struct_streamer_info("Bad", &fields).unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "expected Unsupported, got {err:?}"
    );
    assert!(
        err.to_string().contains("Complex128"),
        "error must report the unsupported type, got `{err}`"
    );
}

/// Lot H2: an array length exceeding `i32` (both a primitive `[T; N]`
/// field and a nested `[Inner; N]` field) must return
/// `Err(rdict::Error::Unsupported)`, never panic on the former
/// `unwrap_or_else(|| panic!(...))`.
#[test]
fn make_struct_streamer_info_array_len_overflow_returns_error() {
    // Primitive array field: array_len = usize::MAX exceeds i32.
    let fields = vec![field("big", "float", Some(usize::MAX))];
    let err = make_struct_streamer_info("PrimOverflow", &fields).unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "primitive array overflow: expected Unsupported, got {err:?}"
    );

    // Nested array field: `[Inner; usize::MAX]` must error too (the
    // array arm goes through `array_object_any_streamer_info`).
    let fields = vec![nested_array_field("big", "Inner", usize::MAX)];
    let err = make_struct_streamer_info("NestedOverflow", &fields).unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "nested array overflow: expected Unsupported, got {err:?}"
    );
}

/// Lot H2: `make_streamer_for_marshaler_type` must return
/// `Err(rdict::Error::Unsupported)` for marshaler kinds that have no
/// `TStreamerInfo` builder (here `Primitive` via `i32` and `String`),
/// never hit the former `todo!()`.
#[test]
fn make_streamer_for_marshaler_type_unsupported_kind_returns_error() {
    let err = make_streamer_for_marshaler_type::<i32>().unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "primitive marshaler kind: expected Unsupported, got {err:?}"
    );

    let err = make_streamer_for_marshaler_type::<String>().unwrap_err();
    assert!(
        matches!(err, crate::rdict::Error::Unsupported(_)),
        "string marshaler kind: expected Unsupported, got {err:?}"
    );
}
