//! Unit tests of the ROOT 6.32.24-faithful `TStreamerInfo` checksum
//! computation (see [`super::compute`] and the parent module docs).

use super::compute::{
    canonicalize_proxy_class_name, canonicalize_template_closers, compute_streamer_info_checksum,
    fold, fold_num, fold_str, normalize_type_name, resolve_cstdint_typedefs,
};
use crate::rdict::streamers::streamer_types::{
    StreamerBase, StreamerBasicType, StreamerSTL, StreamerString,
};
use crate::rdict::{Streamer, StreamerElement, StreamerInfo};
use crate::rmeta::{ESTLType, Enum, EnumNamed};
use crate::root::traits::Named;

fn basic(name: &str, ename: &str, etype: EnumNamed, esize: i32) -> Streamer {
    let mut element = StreamerElement::new(name, etype.into(), esize, 0);
    element.ename = ename.to_string();
    Streamer::BasicType(StreamerBasicType { element })
}

fn string_streamer(name: &str, ename: &str) -> Streamer {
    let mut element = StreamerElement::new(name, EnumNamed::TString.into(), 4, 0);
    element.ename = ename.to_string();
    Streamer::String(StreamerString { element })
}

#[test]
fn empty_class_checksum_is_name_only() {
    // id = fold over "Foo" only.
    let mut id = 0u32;
    for c in b"Foo" {
        id = fold(id, *c);
    }
    assert_eq!(compute_streamer_info_checksum("Foo", &[]), id);
}

#[test]
fn wrapping_matches_root_uint_arithmetic() {
    // A long string forces the u32 accumulator to wrap around 2^32;
    // wrapping_mul/wrapping_add must reproduce C++ UInt_t semantics
    // without panicking in debug builds.
    let name = "X".repeat(10_000);
    let mut id = 0u32;
    for _ in 0..10_000 {
        id = id.wrapping_mul(3).wrapping_add(b'X' as u32);
    }
    assert_eq!(compute_streamer_info_checksum(&name, &[]), id);
}

#[test]
fn multi_field_class_checksum() {
    // A multi-field class: base + 3 basic members + a TString member.
    // The base class checksum recursion (ROOT TClass::GetCheckSum) folds
    // TObject's own checksum in after the base name; use an unknown base
    // here so the reference computation stays self-contained.
    let elems = vec![
        Streamer::Base(StreamerBase {
            element: StreamerElement::new("UnknownBase", Enum::Named(EnumNamed::Base), 0, 0),
            vbase: 1,
        }),
        basic("fA", "int", EnumNamed::Int, 4),
        basic("fB", "double", EnumNamed::Double, 8),
        string_streamer("fS", "string"),
    ];

    // Reference computation, straight from the ROOT algorithm.
    let mut id = 0u32;
    id = fold_str(id, "MyClass");
    id = fold_str(id, "UnknownBase"); // unknown base: name only
    for (mname, mtype) in [("fA", "int"), ("fB", "double"), ("fS", "string")] {
        id = fold_str(id, mname);
        id = fold_str(id, mtype);
    }
    assert_eq!(compute_streamer_info_checksum("MyClass", &elems), id);
}

#[test]
fn array_dimensions_folded() {
    let mut element = StreamerElement::new("fArr", EnumNamed::Int.into(), 40, 0);
    element.ename = "int".to_string();
    element.arr_dim = 2;
    element.max_idx = [10, 4, 0, 0, 0];
    let elems = vec![Streamer::BasicType(StreamerBasicType { element })];

    let mut id = 0u32;
    id = fold_str(id, "WithArray");
    id = fold_str(id, "fArr");
    id = fold_str(id, "int");
    id = fold_num(id, 10);
    id = fold_num(id, 4);
    assert_eq!(compute_streamer_info_checksum("WithArray", &elems), id);
}

#[test]
fn stl_vector_int_type_normalized() {
    // vector<int32_t> member: the type name is normalized with
    // GetLong64_Name (no-op here) and kept as-is (no default allocator
    // argument is written by oxyroot).
    let mut element = StreamerElement::new("v", EnumNamed::Streamer.into(), 24, 0);
    element.ename = "vector<int32_t>".to_string();
    let elems = vec![Streamer::Stl(StreamerSTL {
        element,
        vtype: ESTLType::STLvector,
        ctype: Enum::Named(EnumNamed::Int),
    })];

    let mut id = 0u32;
    id = fold_str(id, "VecBranch");
    id = fold_str(id, "v");
    id = fold_str(id, "vector<int32_t>");
    assert_eq!(compute_streamer_info_checksum("VecBranch", &elems), id);
}

#[test]
fn typedef_names_resolved() {
    // Int_t members must be folded as "int" (ResolveTypedef).
    let elems = vec![basic("fX", "Int_t", EnumNamed::Int, 4)];

    let mut id = 0u32;
    id = fold_str(id, "TypedefClass");
    id = fold_str(id, "fX");
    id = fold_str(id, "int");
    assert_eq!(compute_streamer_info_checksum("TypedefClass", &elems), id);
}

#[test]
fn enum_sentinel_folded() {
    // An enum member (type 3 with a non-builtin type name) gets the
    // id = id * 3 + 1 sentinel before its name.
    let mut element = StreamerElement::new("fE", Enum::from_i32(3), 4, 0);
    element.ename = "MyEnum".to_string();
    let elems = vec![Streamer::BasicType(StreamerBasicType { element })];

    let mut id = 0u32;
    id = fold_str(id, "EnumClass");
    id = fold_num(id, 1); // enum sentinel
    id = fold_str(id, "fE");
    id = fold_str(id, "MyEnum");
    assert_eq!(compute_streamer_info_checksum("EnumClass", &elems), id);
}

#[test]
fn enum_sentinel_not_folded_for_known_types() {
    // A type-3 element whose type name IS a known ROOT type (int) must
    // NOT get the enum sentinel.
    let elems = vec![basic("fA", "int", EnumNamed::Int, 4)];

    let mut id = 0u32;
    id = fold_str(id, "NoEnumClass");
    id = fold_str(id, "fA");
    id = fold_str(id, "int");
    assert_eq!(compute_streamer_info_checksum("NoEnumClass", &elems), id);
}

#[test]
fn range_comment_folded() {
    // A title carrying a "[0:10]" range comment contributes its bytes.
    let mut element = StreamerElement::new("fR", EnumNamed::Int.into(), 4, 0);
    element.ename = "int".to_string();
    element.named = element.named.with_title("[0:10] range".to_string());
    let elems = vec![Streamer::BasicType(StreamerBasicType { element })];

    let mut id = 0u32;
    id = fold_str(id, "RangeClass");
    id = fold_str(id, "fR");
    id = fold_str(id, "int");
    for c in b"0:10" {
        id = fold(id, *c);
    }
    assert_eq!(compute_streamer_info_checksum("RangeClass", &elems), id);
}

#[test]
fn new_from_streamerq_carries_computed_checksum() {
    let elems = vec![basic("fA", "int", EnumNamed::Int, 4)];
    let si = StreamerInfo::new_from_streamerq("GenClass".to_string(), elems);
    assert_eq!(
        si.chksum,
        compute_streamer_info_checksum("GenClass", &si.elems.list)
    );
    assert_ne!(si.chksum, 0, "checksum must not stay 0");
}

#[test]
fn normalize_type_name_cases() {
    assert_eq!(normalize_type_name("Int_t"), "int");
    // Fixed-width names are not ROOT typedefs: ResolveTypedef leaves them
    // unchanged (they are not "long long" spellings either).
    assert_eq!(normalize_type_name("int64_t"), "int64_t");
    // ROOT typedefs resolve to "long long", then GetLong64_Name folds it
    // back to "Long64_t" (the on-file normalized spelling).
    assert_eq!(normalize_type_name("Long64_t"), "Long64_t");
    assert_eq!(normalize_type_name("uint64_t"), "uint64_t");
    assert_eq!(normalize_type_name("vector<int32_t>"), "vector<int32_t>");
    assert_eq!(
        normalize_type_name("vector<int32_t,std::allocator<int32_t>>"),
        "vector<int32_t>"
    );
    assert_eq!(normalize_type_name("std::string"), "string");
    assert_eq!(normalize_type_name("string"), "string");
}

/// The `short_type_drop_stl_default` last-argument lookup is unreachable
/// for empty arguments (`args.len() == kind + 1 >= 2`); these cases pin
/// the hardened let-else path: degenerate template names pass through
/// unchanged instead of panicking.
#[test]
fn short_type_degenerate_args_do_not_panic() {
    // Empty template arguments: `kind + 1 == 0` never matches
    // `args.len() == 0` is false (kind+1 == 1 for vector, args.len() ==
    // 0), so the name is returned as-is.
    assert_eq!(normalize_type_name("vector<>"), "vector<>");
    // A single-argument container (no allocator argument) is unchanged.
    assert_eq!(normalize_type_name("vector<int32_t>"), "vector<int32_t>");
    // Malformed name (no closing bracket) is returned unchanged too.
    assert_eq!(normalize_type_name("vector<int32_t"), "vector<int32_t");
}

#[test]
fn base_checksum_recursion_with_db_class() {
    // A base class known to the streamer database folds its ROOT
    // checksum after the base name (TClass::GetCheckSum, ROOT 6.32.24):
    // fold("MyClass") + fold("TObject") + TObject checksum.
    let tnamed = {
        let si = crate::rdict::streamers::db::DBSTREAMER
            .get("TObject", -1)
            .expect("TObject in the streamer database");
        si.chksum
    };
    let elems = vec![Streamer::Base(StreamerBase {
        element: StreamerElement::new("TObject", Enum::Named(EnumNamed::Base), 0, 0),
        vbase: 1,
    })];

    let mut id = 0u32;
    id = fold_str(id, "Derived");
    id = fold_str(id, "TObject");
    id = fold_num(id, tnamed as i32);

    assert_eq!(compute_streamer_info_checksum("Derived", &elems), id);
    // Sanity: the folded value differs from the name-only fold.
    assert_ne!(id, fold_str(fold_str(0, "Derived"), "TObject"));
}

#[test]
fn unknown_base_folds_name_only() {
    // A base class unknown to the streamer database contributes only its
    // name bytes (ROOT tolerates the mismatch through its legacy
    // MatchLegacyCheckSum / CompareContent fallback).
    let elems = vec![Streamer::Base(StreamerBase {
        element: StreamerElement::new("MyUnknownBase", Enum::Named(EnumNamed::Base), 0, 0),
        vbase: 1,
    })];

    let mut id = 0u32;
    id = fold_str(id, "Holder");
    id = fold_str(id, "MyUnknownBase");

    assert_eq!(compute_streamer_info_checksum("Holder", &elems), id);
}

/// Cross-check against ROOT 6.32.24: the generated streamer database
/// 6.32.24 itself computes for each class (verified empirically with
/// `TClass::GetCheckSum()` in the ROOT 6.32.24 REPL: TAttAxis =
/// 1550843710, TAttLine = 2483504457, TObject = 2417737773, TNamed =
/// 3753331260, TString = 95257). Recomputing the checksum from the DB's
/// own streamed elements must reproduce those values for classes whose
/// streamer elements carry no enum/range/array complications.
#[test]
fn db_checksums_match_root_values() {
    use crate::rdict::streamers::db::DBSTREAMER;

    // (class name, ROOT 6.32.24 fCheckSum) pairs verified with
    // TClass::GetCheckSum() in the ROOT 6.32.24 REPL.
    let cases: [(&str, u32); 5] = [
        ("TAttAxis", 1550843710),
        ("TAttLine", 2483504457),
        ("TObject", 2417737773),
        ("TNamed", 3753331260),
        ("TString", 95257),
    ];

    for (name, expected) in cases {
        let si = DBSTREAMER
            .get(name, -1)
            .unwrap_or_else(|| panic!("class {} missing from the streamer database", name));
        let computed = compute_streamer_info_checksum(si.name(), &si.elems.list);
        assert_eq!(
            computed, expected,
            "checksum mismatch for {}: computed {} != ROOT {}",
            name, computed, expected
        );
    }
}

/// Canonicalization helpers: the `<cstdint>` typedef resolution and the
/// `">>"` -> `"> >"` template-closer canonicalization that make the pure
/// rolling-hash fold reproduce ROOT's collection-proxy checksums.
#[test]
fn canonicalize_proxy_class_name_cases() {
    assert_eq!(resolve_cstdint_typedefs("vector<int32_t>"), "vector<int>");
    assert_eq!(
        resolve_cstdint_typedefs("vector<uint32_t>"),
        "vector<unsigned int>"
    );
    assert_eq!(resolve_cstdint_typedefs("vector<int64_t>"), "vector<long>");
    assert_eq!(
        resolve_cstdint_typedefs("vector<int8_t>"),
        "vector<signed char>"
    );
    assert_eq!(
        resolve_cstdint_typedefs("vector<uint8_t>"),
        "vector<unsigned char>"
    );
    assert_eq!(resolve_cstdint_typedefs("vector<int16_t>"), "vector<short>");
    assert_eq!(
        resolve_cstdint_typedefs("vector<uint16_t>"),
        "vector<unsigned short>"
    );
    // Non-cstdint spellings are left untouched.
    assert_eq!(resolve_cstdint_typedefs("vector<string>"), "vector<string>");
    assert_eq!(resolve_cstdint_typedefs("vector<double>"), "vector<double>");

    // Template-closer canonicalization (looped until stable).
    assert_eq!(
        canonicalize_template_closers("vector<vector<int>>"),
        "vector<vector<int> >"
    );
    assert_eq!(
        canonicalize_template_closers("vector<vector<vector<int>>>"),
        "vector<vector<vector<int> > >"
    );
    // Idempotence: already-canonical names are unchanged.
    assert_eq!(
        canonicalize_template_closers("vector<vector<int> >"),
        "vector<vector<int> >"
    );

    // Full proxy canonicalization: cstdint resolution then closer
    // canonicalization, in that order.
    assert_eq!(
        canonicalize_proxy_class_name("vector<int32_t>"),
        "vector<int>"
    );
    assert_eq!(
        canonicalize_proxy_class_name("vector<vector<int32_t>>"),
        "vector<vector<int> >"
    );
}

/// AC2 coverage: the checksums oxyroot computes for the dynamically
/// generated STL StreamerInfos must equal the ROOT 6.32.24 proxy
/// checksums, measured with `TClass::GetCheckSum()` in the ROOT 6.32.24
/// REPL (each value is exactly `fold(canonical_name)`):
///
/// * `vector<int32_t>`  -> canonical `vector<int>`          = 9976712
/// * `vector<string>`   -> canonical `vector<string>`       = 269382332
/// * `vector<vector<int32_t>>` -> canonical `vector<vector<int> >` = 3104527037
///
/// The values are asserted against `compute_streamer_info_checksum`
/// applied to the StreamerInfos the writer actually generates
/// (`make_streamer_for_marshaler_type`), so the test pins both the
/// canonicalization and the wiring end to end.
#[test]
fn generated_stl_streamer_checksums_match_root_values() {
    use crate::rdict::streamers::make_streamer_for_marshaler_type;
    use crate::root::traits::Named;

    let cases: [(&str, u32); 3] = [
        ("vector<int32_t>", 9976712),
        ("vector<string>", 269382332),
        ("vector<vector<int32_t>>", 3104527037),
    ];

    for (name, expected) in cases {
        // The generated StreamerInfo (what the writer marshals) must
        // carry the ROOT proxy checksum.
        let si = match name {
            "vector<int32_t>" => make_streamer_for_marshaler_type::<Vec<i32>>().unwrap(),
            "vector<string>" => make_streamer_for_marshaler_type::<Vec<String>>().unwrap(),
            _ => make_streamer_for_marshaler_type::<Vec<Vec<i32>>>().unwrap(),
        };
        assert_eq!(si.name(), name, "generated StreamerInfo name");
        assert_eq!(
            si.chksum, expected,
            "generated {} StreamerInfo checksum {} != ROOT {}",
            name, si.chksum, expected
        );

        // And the pure helper reproduces the same value from the name.
        assert_eq!(
            compute_streamer_info_checksum(name, &si.elems.list),
            expected,
            "compute_streamer_info_checksum({}) != ROOT {}",
            name,
            expected
        );
    }
}

/// AC2 coverage (multi-field class): the checksum of a class with data
/// members must fold the members (names, resolved type names, array
/// dimensions), not just the class name.
///
/// Uses the `TNamed` entry of the embedded streamer database (base
/// `TObject` + two `TString` members `fName`/`fTitle`) and asserts exact
/// equality against the ROOT 6.32.24 value measured with
/// `TClass::GetCheckSum()` in the ROOT 6.32.24 REPL (TNamed = 3753331260,
/// TObject = 2417737773, TString = 95257).
#[test]
fn multi_field_class_checksum_matches_root_value() {
    use crate::rdict::streamers::db::DBSTREAMER;

    let tnamed = DBSTREAMER
        .get("TNamed", -1)
        .expect("TNamed in the streamer database");
    let computed = compute_streamer_info_checksum(tnamed.name(), &tnamed.elems.list);
    assert_eq!(
        computed, 3753331260,
        "TNamed checksum {} != ROOT 3753331260",
        computed
    );

    // Sanity: the member folding actually contributes — recomputing with
    // the members removed must differ from the full value.
    let name_only = fold_str(0, "TNamed");
    assert_ne!(computed, name_only, "member folding must contribute");
}
