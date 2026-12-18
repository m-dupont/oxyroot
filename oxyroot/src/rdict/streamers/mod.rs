use crate::Marshaler;
use crate::rbytes::{MarshallerKind, MarshallerKindStd, StructField, StructVecElement};
use crate::rdict::StreamerElement;
use crate::rdict::streamers::streamer_types::{
    StreamerBasicType, StreamerObjectAny, StreamerSTL, StreamerSTLstring,
};
use crate::rdict::{Streamer, StreamerInfo};
use crate::rmeta::{ESTLType, Enum, EnumNamed};
use log::trace;

pub(crate) mod db;
pub(crate) mod streamer_types;
pub(crate) mod streamers_db_gen_helpers;
mod streamers_db_generated;

/// Map a `Marshaler::class_name()` value-class name (e.g. `int32_t`,
/// `string`, `vector<int32_t>`) to the ROOT type name used in the
/// `TStreamerSTL` proxy-element title built by `TStreamerInfo::Build`
/// (`io/io/src/TStreamerInfo.cxx`): `TDataType::GetTypeName(proxy.GetType())`
/// for basic types, or `proxy->GetValueClass()->GetName()` for class types.
///
/// The title is purely cosmetic (it does not affect the collection-proxy
/// checksum, which folds only the canonicalized class name), but matching it
/// byte-for-byte keeps oxyroot-written records indistinguishable from
/// ROOT-written ones.
fn value_class_name(class_name: &str) -> &str {
    match class_name {
        "int8_t" => "Char_t",
        "uint8_t" => "UChar_t",
        "int16_t" => "Short_t",
        "uint16_t" => "UShort_t",
        "int32_t" => "Int_t",
        "uint32_t" => "UInt_t",
        "int64_t" => "Long64_t",
        "uint64_t" => "ULong64_t",
        "float" => "Float_t",
        "double" => "Double_t",
        "bool" => "Bool_t",
        // Class types (`string`, nested `vector<...>`): ROOT's collection
        // proxy has a value class whose name is identical to the value
        // class name oxyroot records in `class_name`.
        _ => class_name,
    }
}

/// Map a ROOT C++ builtin type name (as recorded in
/// [`StructField::root_type`]) to the oxyroot [`EnumNamed`] ctype and its
/// element size in bytes.
///
/// The mapping matches what ROOT 6.40.06 writes for a plain C++ struct of
/// builtin members (verified empirically with a `bool`/`int`/`float`/`double`/
/// `float arr[4]` struct dumped from a ROOT-written file: `TStreamerBasicType`
/// `fType` = 18 (`kBool`), 3 (`kInt`), 5 (`kFloat`), 8 (`kDouble`)).
pub(crate) fn basic_type_info(root_type: &str) -> Option<(EnumNamed, i32)> {
    match root_type {
        "bool" => Some((EnumNamed::Bool, 1)),
        "int8_t" | "Char_t" => Some((EnumNamed::Char, 1)),
        "uint8_t" | "UChar_t" => Some((EnumNamed::UChar, 1)),
        "int16_t" | "Short_t" => Some((EnumNamed::Short, 2)),
        "uint16_t" | "UShort_t" => Some((EnumNamed::UShort, 2)),
        "int32_t" | "int" | "Int_t" => Some((EnumNamed::Int, 4)),
        "uint32_t" | "unsigned int" | "UInt_t" => Some((EnumNamed::UInt, 4)),
        "int64_t" | "Long64_t" => Some((EnumNamed::Long64, 8)),
        "uint64_t" | "ULong64_t" => Some((EnumNamed::ULong64, 8)),
        "float" | "Float_t" => Some((EnumNamed::Float, 4)),
        "double" | "Double_t" => Some((EnumNamed::Double, 8)),
        _ => None,
    }
}

/// Build the `TStreamerSTL` streamer element of a `std::vector<T>` data
/// member of a custom struct, exactly as ROOT 6.40.06 writes it:
///
/// * element `fType` = 300 (`kSTL`, the `TStreamerSTL` streamer class
///   itself), `fSize` = 24 (`sizeof(std::vector<T>)`) — except 40 for
///   `vector<bool>`, which is bitset-backed (`sizeof(std::vector<bool>)`),
///   `fArrayDim = 0`, `fArrayLength = 0`, `fMaxIndex = [0; 5]`,
///   `fTypeName` = `vector<{root_type}>` with the canonical C++ element
///   spelling ROOT folds into the checksum (`signed char`, `long`, ...),
/// * `fTypeName` = `vector<Inner>` for a `std::vector<Inner>` member holding
///   a custom struct (`inner_class_name`, Lot 6b),
/// * the `TStreamerSTL` carries `fSTLtype = 1` (`kSTLvector`) and `fCtype` =
///   the element `TDataType` code (`kObject` = 61 for `string` AND for any
///   custom struct element), title `""` for a primitive/`string` element and
///   `" (Inner)"` for a custom struct element (Lot 6b: ROOT writes the
///   element class name as the title of a `vector<Inner>` STL element,
///   verified against the ROOT 6.40.06 probe).
///
/// There is NO standalone `TStreamerInfo` for any `vector<...>`: only the
/// struct's record, with one `TStreamerSTL` element per vector member.
fn vec_streamer_info(name: &str, ve: &StructVecElement) -> Streamer {
    let title;
    // `vector<Inner>` (custom struct element, Lot 6b): ROOT writes the
    // element class name as the title of the STL element (` (Inner)`).
    if let Some(inner_class_name) = ve.inner_class_name {
        title = format!(" ({})", inner_class_name);
    } else {
        title = String::new();
    }
    // fSize = sizeof(std::vector<T>) = 24 for primitives and string;
    // sizeof(std::vector<bool>) = 40 (bitset-backed specialization).
    let container_size = if ve.root_type == "bool" { 40 } else { 24 };

    let mut element = StreamerElement::new(
        name,
        EnumNamed::Stl.into(),
        container_size,
        crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    );
    element.ename = match ve.inner_class_name {
        Some(inner_class_name) => format!("vector<{}>", inner_class_name),
        None => format!("vector<{}>", ve.root_type),
    };
    element.arr_dim = 0;
    element.arr_len = 0;
    element.max_idx = [0; 5];
    element.esize = container_size;
    element.named = element.named.with_title(title);

    let stl = StreamerSTL {
        element,
        vtype: ESTLType::STLvector,
        ctype: Enum::from_i32(ve.ctype),
    };
    Streamer::Stl(stl)
}

/// Build the `TStreamerInfo` of a custom struct (primitive fields, 1D
/// fixed-size arrays of primitives or of custom structs, `std::string`
/// members, 1D `std::vector` members and — Lot 6a — nested custom struct
/// members) from its field descriptors.
///
/// The record mirrors what ROOT 6.40.06 writes for an equivalent plain C++
/// struct (verified empirically, see the module tests):
///
/// * one element per field, in declaration order. The dispatch is EXPLICIT on
///   the `(vec, nested, array_len)` triple of the field descriptor (Lot 6b):
///   * a `std::vector<T>` field (`vec.is_some()`) -> one `TStreamerSTL`
///     element (`fType = 300` / `kSTL`, `fSTLtype = 1` / `kSTLvector`, see
///     [`vec_streamer_info`]); a `Vec<Inner>` field carries BOTH `vec` and
///     `nested`, and the `vec` arm wins (a collection, not a single object);
///   * a `[Inner; N]` field (`nested.is_some()` + `array_len.is_some()`) ->
///     one array `TStreamerObjectAny` element (`fType = kOffsetL + kAny` =
///     82, `fArrayDim = 1`, `fArrayLength = N`, `fMaxIndex = [N, 0, 0, 0,
///     0]`, `fSize = N * sizeof(Inner)`, see [`array_object_any_streamer_info`]);
///   * a nested custom struct field (`nested.is_some()`, Lot 6a) -> one
///     `TStreamerObjectAny` element (`fType` = `kAny` = 62, `fTypeName` =
///     the nested ROOT class name, see [`object_any_streamer_info`]);
///   * a `std::string` field -> one `TStreamerSTLstring` element
///     (`root_type == "string"`, see [`string_streamer_info`]);
///   * a primitive field -> one `TStreamerBasicType` element, or — for a
///     `[T; N]` primitive array field — one `kOffsetL`-based element;
/// * scalar field: `fType` = the basic ctype (e.g. 3 `kInt`, 18 `kBool`),
///   `fArrayDim = 0`, `fArrayLength = 0`, `fMaxIndex = [0; 5]`,
///   `fSize` = element size;
/// * `fTypeName` (`ename`) keeps the C++ type name (ROOT does not resolve
///   typedefs on write for builtin members: `int`, `float`, `double`, `bool`,
///   `int8_t`, ...);
/// * `fClassVersion = 1`, the class version ROOT reports for a foreign struct
///   built by its dictionary (`TClass::GetClass("MyData")->GetClassVersion()
///   == 1`, verified in the ROOT 6.40.06 REPL);
/// * `fCheckSum` computed by [`compute_streamer_info_checksum`], which folds
///   the class name, then per element the member name, the `ResolveTypedef`-
///   resolved type name and the array dimensions — bit-for-bit equal to
///   ROOT's `TClass::GetCheckSum()` (verified: 1374275442 for the reference
///   `MyData` struct above; 3422124623 for the mixed `SData` struct with a
///   `std::string` member; 3154780264 for the Lot 6b probe `Outer` struct).
pub(crate) fn make_struct_streamer_info(
    class_name: &str,
    fields: &[StructField],
) -> crate::rdict::error::Result<StreamerInfo> {
    let elems = fields
        .iter()
        .map(|f| {
            // EXPLICIT `(vec, nested, array_len)` dispatch (Lot 6b): the
            // `vec` arm comes FIRST so a `Vec<Inner>` field (which carries
            // BOTH `vec` and `nested`) is emitted as a `TStreamerSTL`
            // collection, never as the `TStreamerObjectAny` of a single
            // nested object. The `nested` arm then splits on `array_len`:
            // `[Inner; N]` (array_len set) is an ARRAY `TStreamerObjectAny`
            // (`kOffsetL + kAny`, ROOT probe: fType 82), while a plain
            // nested struct field (array_len None) is a single-object
            // `TStreamerObjectAny` (`kAny` = 62).
            if let Some(ve) = &f.vec {
                return Ok(vec_streamer_info(f.name, ve));
            }

            if let Some(ni) = &f.nested {
                return match f.array_len {
                    Some(n) => array_object_any_streamer_info(f.name, ni, n, class_name),
                    None => object_any_streamer_info(f.name, ni.class_name, ni.fields),
                };
            }

            // `std::string` member: a dedicated `TStreamerSTLstring` element
            // (verified against a ROOT 6.40.06-written `SData` struct and the
            // split `SplitStlEvt` probe: `fType = 300 (kSTL)`,
            // `fTypeName = "string"`, `fSize = 32` = `sizeof(std::string)`,
            // inner `fSTLtype = fCtype = 365`). The
            // `std::string` spelling is accepted too: the checksum folds the
            // normalized `string` name either way, and ROOT writes the short
            // spelling on file for a foreign struct.
            if f.root_type == "string" || f.root_type == "std::string" {
                return Ok(string_streamer_info(f.name));
            }

            let (basic, elem_size) = basic_type_info(f.root_type).ok_or_else(|| {
                crate::rdict::Error::Unsupported(format!(
                    "unsupported struct field type '{}' for field '{}' of struct {}",
                    f.root_type, f.name, class_name
                ))
            })?;

            let (etype, arr_dim, arr_len, max_idx, esize) = match f.array_len {
                None => (crate::rmeta::Enum::Named(basic), 0, 0, [0; 5], elem_size),
                Some(n) => {
                    let n = i32::try_from(n).map_err(|_| {
                        crate::rdict::Error::Unsupported(format!(
                            "struct field '{}' of struct {}: array length {} exceeds i32",
                            f.name, class_name, n
                        ))
                    })?;
                    let offset_l = EnumNamed::OffsetL as i32;
                    let esize = n.checked_mul(elem_size).ok_or_else(|| {
                        crate::rdict::Error::Unsupported(format!(
                            "struct field '{}' of struct {}: array size {} * {} overflows i32",
                            f.name, class_name, n, elem_size
                        ))
                    })?;
                    (
                        // kOffsetL + basic ctype, e.g. 20 + 5 = 25 for float[N]
                        crate::rmeta::Enum::Int(offset_l + basic as i32),
                        1,
                        n,
                        [n, 0, 0, 0, 0],
                        esize,
                    )
                }
            };

            let mut element = StreamerElement::new(f.name, etype, esize, 0);
            element.ename = f.root_type.to_string();
            element.arr_dim = arr_dim;
            element.arr_len = arr_len;
            element.max_idx = max_idx;
            // fSize holds the FULL data-member length on file (TStreamerElement
            // v2+ semantics, see TStreamerElement::Streamer reading path and
            // the empirical dump: float arr[4] -> fSize = 16).
            element.esize = esize;

            Ok(Streamer::BasicType(StreamerBasicType { element }))
        })
        .collect::<crate::rdict::error::Result<Vec<Streamer>>>()?;

    // fClassVersion = 1: the class version ROOT reports for a foreign struct
    // built by its dictionary (verified `TClass::GetClass("MyData")->
    // GetClassVersion() == 1` in the ROOT 6.40.06 REPL).
    Ok(StreamerInfo::new_from_streamerq_with_clsver(
        class_name.to_string(),
        elems,
        1,
    ))
}

/// Build the `TStreamerObjectAny` streamer element of a nested custom struct
/// data member (Lot 6a), exactly as ROOT 6.40.06 writes it for a non-TObject
/// class data member (`TStreamerInfo::Build` emits a `TStreamerObjectAny`
/// for such members, `io/io/src/TStreamerInfo.cxx:592`; the element type
/// code is `TStreamerInfo::kAny` = 62):
///
/// * element `fType` = 62 (`kAny`, the `TStreamerObjectAny` element type),
///   `fSize` = the nested type's C++ `sizeof` (sum of its own field sizes,
///   computed recursively by [`struct_member_size`]), `fArrayDim = 0`,
///   `fArrayLength = 0`, `fMaxIndex = [0; 5]`, `fTypeName` = the nested ROOT
///   class name, title `""`.
///
/// The nested type contributes its OWN `TStreamerInfo` record to the file
/// (collected by [`collect_nested_streamer_infos`]); only the `kAny` element
/// appears in the parent's record.
fn object_any_streamer_info(
    name: &str,
    nested_class_name: &str,
    nested_fields: &[StructField],
) -> crate::rdict::error::Result<Streamer> {
    let size = struct_member_size(nested_fields, nested_class_name)?;

    let mut element = StreamerElement::new(
        name,
        EnumNamed::Any.into(),
        size,
        crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    );
    element.ename = nested_class_name.to_string();
    element.arr_dim = 0;
    element.arr_len = 0;
    element.max_idx = [0; 5];
    element.esize = size;

    Ok(Streamer::ObjectAny(StreamerObjectAny { element }))
}

/// Build the array `TStreamerObjectAny` streamer element of a `[Inner; N]`
/// data member (Lot 6b), exactly as ROOT 6.40.06 writes it for an array of a
/// non-TObject class data member (decoded from the ROOT-written probe file:
/// `Inner fixed[2]` -> `fType` = 82 = `kOffsetL (20) + kAny (62)`,
/// `fTypeName` = `Inner`, `fSize` = `2 * sizeof(Inner)` = 144, `fArrayDim =
/// 1`, `fArrayLength = 2`, `fMaxIndex = [2, 0, 0, 0, 0]`).
///
/// `context` is the name of the struct owning the field, used in the error
/// message when the array length does not fit an `i32`.
fn array_object_any_streamer_info(
    name: &str,
    ni: &crate::rbytes::NestedStructInfo,
    array_len: usize,
    context: &str,
) -> crate::rdict::error::Result<Streamer> {
    let elem_size = struct_member_size(ni.fields, ni.class_name)?;
    let n = i32::try_from(array_len).map_err(|_| {
        crate::rdict::Error::Unsupported(format!(
            "struct field '{}' of struct {}: array length {} exceeds i32",
            name, context, array_len
        ))
    })?;
    let esize = n.checked_mul(elem_size).ok_or_else(|| {
        crate::rdict::Error::Unsupported(format!(
            "struct field '{}' of struct {}: array size {} * {} overflows i32",
            name, context, n, elem_size
        ))
    })?;
    let offset_l = EnumNamed::OffsetL as i32;

    let mut element = StreamerElement::new(
        name,
        // kOffsetL + kAny, e.g. 20 + 62 = 82 for `[Inner; N]`.
        Enum::Int(offset_l + EnumNamed::Any as i32),
        esize,
        crate::rdict::streamers::db::ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
    );
    element.ename = ni.class_name.to_string();
    element.arr_dim = 1;
    element.arr_len = n;
    element.max_idx = [n, 0, 0, 0, 0];
    // fSize holds the FULL data-member length on file (N * sizeof(Inner)).
    element.esize = esize;

    Ok(Streamer::ObjectAny(StreamerObjectAny { element }))
}

/// Recursively compute the C++ `sizeof` of a custom struct from its field
/// descriptors, as recorded in the `TStreamerObjectAny` element `fSize` of a
/// nested member: primitives contribute their own size, `[T; N]` fields
/// `N * element size`, `std::string` members 32 (`sizeof(std::string)`),
/// `std::vector<T>` members 24 (`sizeof(std::vector<T>)`, 40 for the
/// bitset-backed `vector<bool>`), and nested struct members recurse.
fn struct_member_size(fields: &[StructField], context: &str) -> crate::rdict::error::Result<i32> {
    fields
        .iter()
        .map(|f| {
            if let Some(ni) = &f.nested {
                let size = struct_member_size(ni.fields, ni.class_name)?;
                // `[Inner; N]` field (Lot 6b): the member length is
                // `N * sizeof(Inner)` (mirrors the `TStreamerObjectAny`
                // element `fSize` of the array arm).
                return match f.array_len {
                    Some(n) => {
                        let n = i32::try_from(n).map_err(|_| {
                            crate::rdict::Error::Unsupported(format!(
                                "struct field '{}' of struct {}: array length {} exceeds i32",
                                f.name, context, n
                            ))
                        })?;
                        size.checked_mul(n).ok_or_else(|| {
                            crate::rdict::Error::Unsupported(format!(
                                "struct field '{}' of struct {}: array size {} * {} overflows i32",
                                f.name, context, size, n
                            ))
                        })
                    }
                    None => Ok(size),
                };
            }
            if let Some(ve) = &f.vec {
                return Ok(if ve.root_type == "bool" { 40 } else { 24 });
            }
            if f.root_type == "string" || f.root_type == "std::string" {
                return Ok(32);
            }
            let (_, elem_size) = basic_type_info(f.root_type).ok_or_else(|| {
                crate::rdict::Error::Unsupported(format!(
                    "unsupported struct field type '{}' for field '{}' of struct {}",
                    f.root_type, f.name, context
                ))
            })?;
            match f.array_len {
                Some(n) => {
                    let n = i32::try_from(n).map_err(|_| {
                        crate::rdict::Error::Unsupported(format!(
                            "struct field '{}' of struct {}: array length {} exceeds i32",
                            f.name, context, n
                        ))
                    })?;
                    elem_size.checked_mul(n).ok_or_else(|| {
                        crate::rdict::Error::Unsupported(format!(
                            "struct field '{}' of struct {}: array size {} * {} overflows i32",
                            f.name, context, elem_size, n
                        ))
                    })
                }
                None => Ok(elem_size),
            }
        })
        .sum()
}

/// Build the `TStreamerSTLstring` streamer element of a `std::string` data
/// member of a flat custom struct, exactly as ROOT 6.40.06 writes it:
///
/// * element `fType` = 300 (`kSTL`, the `TStreamerSTL` base element type;
///   `TStreamerSTLstring` inherits it unchanged — verified both from the
///   `TStreamerSTLstring` constructor, `core/meta/src/TStreamerElement.cxx`
///   (`fType = TVirtualStreamerInfo::kSTL` when the element is not a pointer)
///   and empirically from a split `SplitStlEvt` struct probe: the `label`
///   element reads back as `fType = 300`, `fNewType = 300`, class
///   `TStreamerSTLstring`), `fSize` = 32 (`sizeof(std::string)`),
///   `fArrayDim = 0`, `fArrayLength = 0`, `fMaxIndex = [0; 5]`,
///   `fTypeName` = `"string"`, title `""`;
/// * the wrapped `TStreamerSTL` carries `fSTLtype = fCtype = 365`
///   (`kSTLstring` / `ESTLType::STLstdstring`).
///
/// The `fTypeName = "string"` spelling is what ROOT folds into the
/// `TStreamerInfo` checksum (empirically verified: the fold of
/// `"SDataidintlabelstringweightdouble"` equals the on-file `fCheckSum`
/// 3422124623), and `normalize_type_name` maps `std::string` -> `string` as
/// well, so both spellings fold identically. The checksum is independent of
/// `fType` (`rdict::checksum::compute_streamer_info_checksum` folds element
/// names, type names and array dimensions only), so the 500 -> 300 correction
/// is checksum-neutral.
fn string_streamer_info(name: &str) -> Streamer {
    let mut element = StreamerElement::new(name, EnumNamed::Stl.into(), 32, 0);
    element.ename = "string".to_string();
    element.arr_dim = 0;
    element.arr_len = 0;
    element.max_idx = [0; 5];
    element.esize = 32;

    let stl = StreamerSTL {
        element,
        vtype: ESTLType::STLstdstring,
        ctype: EnumNamed::STLstring.into(),
    };
    Streamer::STLstring(StreamerSTLstring { streamer_stl: stl })
}

pub(crate) fn make_streamer_for_marshaler_type<T: Marshaler>()
-> crate::rdict::error::Result<StreamerInfo> {
    match T::kind() {
        MarshallerKind::Struct { ref fields } => {
            // Lot 6a: a struct type may carry nested struct fields; the
            // writer needs one `TStreamerInfo` per struct level, deduplicated
            // by class name in first-encounter order. `make_struct_streamer_
            // infos` returns the root record plus every nested record; the
            // root record is the one the branch carries (the nested records
            // are registered by `WBranch` through `add_streamers`).
            make_struct_streamer_infos(&T::class_name(), fields).map(|(root, _)| root)
        }
        _ => make_streamer_for_marshaler_type_non_struct::<T>(),
    }
}

/// Build EVERY `TStreamerInfo` a branch type needs: for a custom struct
/// (with or without nested struct fields) the root record followed by one
/// record per nested struct level (deduplicated by class name,
/// first-encounter depth-first order), and for every other kind the single
/// record of [`make_streamer_for_marshaler_type`].
///
/// The writer (`WBranch::new`) registers all of them with the tree; the ROOT
/// record is the one the branch carries its class metadata from.
pub(crate) fn make_all_streamer_infos_for_marshaler_type<T: Marshaler>()
-> crate::rdict::error::Result<Vec<StreamerInfo>> {
    match T::kind() {
        MarshallerKind::Struct { ref fields } => {
            make_struct_streamer_infos(&T::class_name(), fields).map(|(_, all)| all)
        }
        _ => Ok(vec![make_streamer_for_marshaler_type_non_struct::<T>()?]),
    }
}

/// Build every `TStreamerInfo` a custom struct type needs: the record of the
/// root struct itself followed by one record per nested struct level,
/// deduplicated by class name (first encounter wins) so a struct with two
/// fields of the same nested type contributes exactly ONE record for that
/// type, in deterministic first-encounter depth-first order.
///
/// Returns `(root_record, all_records)` where `all_records` starts with the
/// root record. The root record is built by [`make_struct_streamer_info`];
/// the nested records are collected depth-first by
/// [`collect_nested_streamer_infos`].
///
/// `RootFile::add_streamer_info` additionally deduplicates by class name at
/// file level, so this in-memory deduplication keeps the per-tree streamer
/// list exact (deterministic count and order for unit tests) independently
/// of the file-level behaviour.
pub(crate) fn make_struct_streamer_infos(
    class_name: &str,
    fields: &[StructField],
) -> crate::rdict::error::Result<(StreamerInfo, Vec<StreamerInfo>)> {
    let root = make_struct_streamer_info(class_name, fields)?;
    let mut all = vec![root.clone()];
    let mut seen: Vec<String> = vec![class_name.to_string()];
    collect_nested_streamer_infos(fields, &mut seen, &mut all)?;
    Ok((root, all))
}

/// Depth-first collection of the `TStreamerInfo` records of every nested
/// struct type reachable from `fields`, appending each NEW class name (not
/// in `seen`) to `all` in first-encounter order. Recursion terminates
/// because the `seen` guard prevents re-entering a class already collected
/// (a cyclic descriptor graph would otherwise loop forever).
fn collect_nested_streamer_infos(
    fields: &[StructField],
    seen: &mut Vec<String>,
    all: &mut Vec<StreamerInfo>,
) -> crate::rdict::error::Result<()> {
    for f in fields {
        let Some(ni) = &f.nested else { continue };
        if seen.iter().any(|s| s == ni.class_name) {
            continue;
        }
        seen.push(ni.class_name.to_string());
        let si = make_struct_streamer_info(ni.class_name, ni.fields)?;
        all.push(si.clone());
        // Recurse into the nested type's own nested fields.
        collect_nested_streamer_infos(ni.fields, seen, all)?;
    }
    Ok(())
}

fn make_streamer_for_marshaler_type_non_struct<T: Marshaler>()
-> crate::rdict::error::Result<StreamerInfo> {
    let st = match T::kind() {
        MarshallerKind::Primitive => {
            return Err(crate::rdict::Error::Unsupported(format!(
                "no TStreamerInfo builder for marshaler kind `{}`",
                T::class_name()
            )));
        }
        MarshallerKind::Array { .. } => {
            return Err(crate::rdict::Error::Unsupported(format!(
                "no TStreamerInfo builder for marshaler kind `{}`",
                T::class_name()
            )));
        }
        MarshallerKind::Slice { std } => match std {
            MarshallerKindStd::Vector { class_name } => {
                trace!(
                    ";make_streamer_for_marshaler_type.slice.vector:{:?}",
                    T::class_name()
                );
                trace!(
                    ";make_streamer_for_marshaler_type.slice.value:{:?}",
                    class_name
                );
                let ename = T::class_name();
                let etype = EnumNamed::from_string(&class_name).map_err(|e| {
                    crate::rdict::Error::Unsupported(format!(
                        "unsupported vector element type `{class_name}`: {e:?}"
                    ))
                })?;

                // ROOT writes the single `TStreamerSTL` element of a
                // collection-proxy `TStreamerInfo` (built in
                // `TStreamerInfo::Build`, `io/io/src/TStreamerInfo.cxx`) as
                // `TStreamerSTL("This", "<T> Used to call the proper
                // TStreamerInfo case", 0, <class name>, ...)`:
                //
                // * the element name `"This"` is the marker
                //   `TFile::ReadStreamerInfo` uses to recognise an STL record
                //   (`io/io/src/TFile.cxx`: `isstl = element->GetName() ==
                //   "This"`); without it the record is treated as a regular
                //   class and rejected with `illegal uid=-2`,
                // * the title `<T> Used to call the proper TStreamerInfo
                //   case` (T = the value-class name, e.g. `Int_t`, `string`)
                //   is the exact ROOT `TStreamerInfo::Build` title,
                // * `ename` (ROOT `TStreamerElement::fTypeName`) keeps the
                //   container class name, which is what the checksum folds
                //   (collection-proxy checksums fold only the canonicalized
                //   class name, so neither the name nor the title affects
                //   `fCheckSum`).
                let mut se = StreamerElement::new("This", EnumNamed::Streamer.into(), 24, 0);
                se.named = se.named.with_title(format!(
                    "<{}> Used to call the proper TStreamerInfo case",
                    value_class_name(&class_name)
                ));
                se.ename = ename;

                let si = StreamerSTL {
                    element: se,
                    vtype: ESTLType::STLvector,
                    ctype: etype.into(),
                };
                Streamer::Stl(si)
            }
        },
        MarshallerKind::String => {
            return Err(crate::rdict::Error::Unsupported(format!(
                "no TStreamerInfo builder for marshaler kind `{}`",
                T::class_name()
            )));
        }
        MarshallerKind::Struct { fields } => {
            return make_struct_streamer_info(&T::class_name(), &fields);
        }
    };

    // ROOT (6.32.24 and 6.40.06, on both libstdc++ and libc++) writes STL
    // collection-proxy StreamerInfos (vector<int>, vector<string>, ...) with
    // fClassVersion = 6 (verified with TClass::GetClass("vector<int>")
    // -> GetClassVersion() == 6 in both ROOT builds). A record carrying
    // clsver = 0 (the Default-derived value) is rejected by
    // TFile::ReadStreamerInfo with "illegal uid=-2", so dynamically
    // generated STL vector streamers must carry class version 6.
    //
    // The checksum is NOT affected by fClassVersion: ROOT's
    // TStreamerInfo::GetCheckSum recomputation only hashes the streamer
    // elements, so the values computed by compute_streamer_info_checksum
    // (9976712 for vector<int>, 269382332 for vector<string>) are
    // preserved bit-for-bit.
    Ok(StreamerInfo::new_from_streamerq_with_clsver(
        T::class_name(),
        vec![st],
        6,
    ))
}

#[cfg(test)]
mod tests {
    use crate::rbytes::{Marshaler, StructField, StructVecElement, Unmarshaler};
    use crate::rdict::streamers::make_streamer_for_marshaler_type;
    use crate::rdict::streamers::make_struct_streamer_info;
    use crate::rdict::streamers::make_struct_streamer_infos;
    use crate::rdict::streamers::streamer_types::StreamerSTL;
    use crate::rdict::{Streamer, StreamerElement, StreamerInfo};
    use crate::rmeta::{ESTLType, Enum, EnumNamed};
    use crate::root::traits::{Named, Object};

    /// Extract the single `Streamer::Stl` element of a `StreamerInfo` produced
    /// by `make_streamer_for_marshaler_type` for a `Vec<T>` branch.
    fn single_stl(si: &StreamerInfo) -> (&StreamerSTL, &Streamer) {
        assert_eq!(si.elems.list.len(), 1, "one streamer element expected");
        match &si.elems.list[0] {
            Streamer::Stl(stl) => (stl, &si.elems.list[0]),
            other => panic!("expected Streamer::Stl, got class {}", other.class()),
        }
    }

    /// Assert that `vtype` is `ESTLType::STLvector` (ROOT `kSTLvector = 1`).
    /// `ESTLType` derives neither `PartialEq` nor `ToPrimitive`, so the
    /// variant is matched directly.
    fn assert_vtype_is_stl_vector(vtype: &ESTLType) {
        assert!(
            matches!(vtype, ESTLType::STLvector),
            "vtype must be ESTLType::STLvector (ROOT kSTLvector = 1), got {:?}",
            vtype
        );
    }

    /// `make_streamer_for_marshaler_type::<Vec<String>>()` must succeed (no
    /// panic) and produce a `TStreamerSTL` with `vtype = STLvector` and
    /// `ctype = EnumNamed::Object` (61), matching what ROOT 6.32.24 writes
    /// for `vector<string>` members (fSTLtype = 1, fCtype = 61, observed in
    /// ROOT-written files such as tests/stl_containers/stl_containers.root).
    #[test]
    fn make_streamer_for_vec_string_matches_root_6_32_24() {
        let si = make_streamer_for_marshaler_type::<Vec<String>>().unwrap();
        assert_eq!(si.name(), "vector<string>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype); // ROOT::kSTLvector = 1
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<string> ctype must be kObject (61) as written by ROOT"
        );
        // `make_streamer_for_marshaler_type` names the streamer element
        // `"This"` (the marker `TFile::ReadStreamerInfo` uses to recognise an
        // STL record) and sets its `ename` (the C++ type name ROOT stores in
        // `TStreamerElement::fTypeName`) to the container class name, which
        // is what ROOT writes for a `vector<string>` member
        // (`fTypeName = "vector<string>"`).
        assert_eq!(stl.element.name(), "This");
        assert_eq!(
            stl.element.title(),
            "<string> Used to call the proper TStreamerInfo case"
        );
        assert_eq!(stl.element.ename, "vector<string>");
    }

    /// `make_streamer_for_marshaler_type::<Vec<bool>>()` must succeed (no
    /// panic) and produce a `TStreamerSTL` with `vtype = STLvector` and
    /// `ctype = EnumNamed::Bool` (18), matching ROOT 6.32.24's
    /// `TStreamerSTL` proxy constructor (`fCtype = proxy.GetType()` for the
    /// basic type bool).
    #[test]
    fn make_streamer_for_vec_bool_matches_root_6_32_24() {
        let si = make_streamer_for_marshaler_type::<Vec<bool>>().unwrap();
        assert_eq!(si.name(), "vector<bool>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype); // ROOT::kSTLvector = 1
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Bool),
            "vector<bool> ctype must be kBool (18) as written by ROOT"
        );
        assert_eq!(stl.element.name(), "This");
        assert_eq!(
            stl.element.title(),
            "<Bool_t> Used to call the proper TStreamerInfo case"
        );
        assert_eq!(stl.element.ename, "vector<bool>");
    }

    /// `make_streamer_for_marshaler_type` must succeed (no panic) for nested
    /// `Vec<Vec<T>>` and produce a `TStreamerSTL` with `vtype = STLvector`
    /// and `ctype = EnumNamed::Object` (61), matching ROOT 6.32.24: the
    /// `vector<vector<int> >` StreamerInfo observed in
    /// tests/stl_containers/stl_containers.root carries one TStreamerSTL
    /// element with fSTLtype = 1 (kSTLvector) and fCtype = 61 (kObject),
    /// because the collection proxy's value class (`vector<int>`) is a
    /// non-pointer class (TStreamerElement.cxx proxy constructor).
    #[test]
    fn make_streamer_for_nested_vec_matches_root_6_32_24() {
        // Vec<Vec<i32>>: element class_name "vector<int32_t>" must resolve
        // to Object (61) instead of panicking in EnumNamed::from_string.
        let si = make_streamer_for_marshaler_type::<Vec<Vec<i32>>>().unwrap();
        assert_eq!(si.name(), "vector<vector<int32_t>>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype); // ROOT::kSTLvector = 1
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<vector<int32_t>> ctype must be kObject (61) as written by ROOT"
        );
        assert_eq!(stl.element.name(), "This");
        assert_eq!(
            stl.element.title(),
            "<vector<int32_t>> Used to call the proper TStreamerInfo case"
        );
        assert_eq!(stl.element.ename, "vector<vector<int32_t>>");

        // Vec<Vec<f64>>
        let si = make_streamer_for_marshaler_type::<Vec<Vec<f64>>>().unwrap();
        assert_eq!(si.name(), "vector<vector<double>>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype);
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<vector<double>> ctype must be kObject (61) as written by ROOT"
        );

        // Vec<Vec<String>>
        let si = make_streamer_for_marshaler_type::<Vec<Vec<String>>>().unwrap();
        assert_eq!(si.name(), "vector<vector<string>>");
        let (stl, _) = single_stl(&si);
        assert_vtype_is_stl_vector(&stl.vtype);
        assert_eq!(
            stl.ctype,
            Enum::Named(EnumNamed::Object),
            "vector<vector<string>> ctype must be kObject (61) as written by ROOT"
        );
    }

    /// STL collection-proxy `TStreamerInfo` records must carry
    /// `fClassVersion = 6`, the class version ROOT reports for
    /// `vector<int>` / `vector<string>` proxies (verified with
    /// `TClass::GetClass("vector<int>")->GetClassVersion() == 6` in both
    /// ROOT 6.32.24 and ROOT 6.40.06, on `libstdc++` and `libc++`). A
    /// record with the `Default`-derived `clsver = 0` is rejected by
    /// `TFile::ReadStreamerInfo` with `illegal uid=-2`.
    #[test]
    fn make_streamer_for_vec_carries_clsver_6() {
        for si in [
            make_streamer_for_marshaler_type::<Vec<i32>>().unwrap(),
            make_streamer_for_marshaler_type::<Vec<String>>().unwrap(),
            make_streamer_for_marshaler_type::<Vec<Vec<i32>>>().unwrap(),
        ] {
            assert_eq!(
                si.clsver(),
                6,
                "{} StreamerInfo clsver must be 6 (ROOT proxy class version), got {}",
                si.name(),
                si.clsver()
            );
        }
    }

    /// The `clsver = 6` change must not perturb the ROOT-computed
    /// `fCheckSum`: `vector<int>` = 9976712 and `vector<string>` = 269382332
    /// (measured with `TClass::GetCheckSum()` in the ROOT 6.32.24 REPL),
    /// bit-for-bit identical to `compute_streamer_info_checksum`.
    #[test]
    fn make_streamer_for_vec_checksum_parity_with_clsver_6() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        let vi = make_streamer_for_marshaler_type::<Vec<i32>>().unwrap();
        assert_eq!(vi.clsver(), 6);
        assert_eq!(vi.chksum(), 9976712);
        assert_eq!(
            compute_streamer_info_checksum("vector<int>", &vi.elems.list),
            9976712
        );

        let vs = make_streamer_for_marshaler_type::<Vec<String>>().unwrap();
        assert_eq!(vs.clsver(), 6);
        assert_eq!(vs.chksum(), 269382332);
        assert_eq!(
            compute_streamer_info_checksum("vector<string>", &vs.elems.list),
            269382332
        );
    }

    // ------------------------------------------------------------------
    // Flat custom struct TStreamerInfo (Lot 5b1)
    // ------------------------------------------------------------------

    /// A flat custom struct field descriptor for the unit tests: the ROOT
    /// C++ type name is written directly (as `#[derive(Marshaler)]` would
    /// generate it), so the struct builder can be tested without the derive.
    fn field(name: &'static str, root_type: &'static str, array_len: Option<usize>) -> StructField {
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
    fn vec_field(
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
    fn nested_field(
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

    /// `make_struct_streamer_info` must produce one `TStreamerBasicType`
    /// element per field with the exact `fType` / `fSize` / array metadata
    /// ROOT 6.40.06 writes for the equivalent C++ struct (empirical dump of a
    /// ROOT-written file: `bool` -> 18 size 1, `int` -> 3 size 4, `float` ->
    /// 5 size 4, `double` -> 8 size 8, `float arr[4]` -> 25 (`kOffsetL` 20 +
    /// 5) size 16 with `fArrayDim = 1`, `fArrayLength = 4`,
    /// `fMaxIndex = [4, 0, 0, 0, 0]`).
    #[test]
    fn make_struct_streamer_info_matches_root_6_40_06() {
        let fields = vec![
            field("b", "bool", None),
            field("i", "int", None),
            field("f", "float", None),
            field("d", "double", None),
            field("arr", "float", Some(4)),
        ];
        let si = make_struct_streamer_info("MyData", &fields).unwrap();

        assert_eq!(si.name(), "MyData");
        // ROOT reports class version 1 for a foreign struct built by its
        // dictionary (TClass::GetClass("MyData")->GetClassVersion() == 1).
        assert_eq!(si.clsver(), 1);
        assert_eq!(si.elems.list.len(), 5, "one element per field");

        // (name, fType, fTypeName, fSize) as recorded on file by ROOT 6.40.06.
        let expected = [
            ("b", 18, "bool", 1),     // kBool
            ("i", 3, "int", 4),       // kInt
            ("f", 5, "float", 4),     // kFloat
            ("d", 8, "double", 8),    // kDouble
            ("arr", 25, "float", 16), // kOffsetL + kFloat, full member length
        ];
        for (s, (ename, etype, ename_ty, esize)) in si.elems.list.iter().zip(expected.iter()) {
            let el = s.element();
            assert_eq!(el.name(), *ename, "element name");
            assert_eq!(el.etype().to_i32(), *etype, "element {} fType", ename);
            assert_eq!(el.esize, *esize, "element {} fSize", ename);
            assert_eq!(el.ename, *ename_ty, "element {} fTypeName", ename);
        }

        // Scalar fields: no array metadata.
        let scalar = si.elems.list[0].element();
        assert_eq!(scalar.arr_dim, 0);
        assert_eq!(scalar.arr_len, 0);
        assert_eq!(scalar.max_idx, [0; 5]);

        // Array field: kOffsetL-based fType, fArrayDim = 1, fArrayLength = 4,
        // fMaxIndex = [4, 0, 0, 0, 0], fSize = 4 * 4 = 16.
        let arr = si.elems.list[4].element();
        assert_eq!(arr.etype(), &Enum::Int(25));
        assert_eq!(arr.arr_dim, 1);
        assert_eq!(arr.arr_len, 4);
        assert_eq!(arr.max_idx, [4, 0, 0, 0, 0]);
        assert_eq!(arr.esize, 16);
    }

    /// Every supported primitive field type must map to the ROOT ctype and
    /// element size ROOT writes for the corresponding C++ member.
    #[test]
    fn make_struct_streamer_info_all_primitive_types() {
        let fields = vec![
            field("f_b", "bool", None),
            field("f_i8", "int8_t", None),
            field("f_u8", "uint8_t", None),
            field("f_i16", "int16_t", None),
            field("f_u16", "uint16_t", None),
            field("f_i32", "int", None),
            field("f_u32", "unsigned int", None),
            field("f_i64", "int64_t", None),
            field("f_u64", "uint64_t", None),
            field("f_f32", "float", None),
            field("f_f64", "double", None),
        ];
        let si = make_struct_streamer_info("AllPrims", &fields).unwrap();
        assert_eq!(si.elems.list.len(), fields.len());

        // (fType, fSize) per ROOT TDataType codes.
        let expected: [(&str, i32, i32); 11] = [
            ("f_b", 18, 1),   // bool
            ("f_i8", 1, 1),   // int8_t
            ("f_u8", 11, 1),  // uint8_t
            ("f_i16", 2, 2),  // int16_t
            ("f_u16", 12, 2), // uint16_t
            ("f_i32", 3, 4),  // int
            ("f_u32", 13, 4), // unsigned int
            ("f_i64", 16, 8), // int64_t
            ("f_u64", 17, 8), // uint64_t
            ("f_f32", 5, 4),  // float
            ("f_f64", 8, 8),  // double
        ];
        for (s, (ename, etype, esize)) in si.elems.list.iter().zip(expected.iter()) {
            let el = s.element();
            assert_eq!(el.name(), *ename, "element name");
            assert_eq!(el.etype().to_i32(), *etype, "fType of {}", ename);
            assert_eq!(el.esize, *esize, "fSize of {}", ename);
            assert_eq!(el.arr_dim, 0);
        }
    }

    /// A `u16[3]` array field must carry `fType = kOffsetL (20) + kUShort
    /// (12) = 32`, `fSize = 3 * 2 = 6`, `fArrayDim = 1`, `fArrayLength = 3`,
    /// `fMaxIndex = [3, 0, 0, 0, 0]`.
    #[test]
    fn make_struct_streamer_info_array_field_u16() {
        let fields = vec![field("a", "uint16_t", Some(3))];
        let si = make_struct_streamer_info("ArrU16", &fields).unwrap();
        let el = si.elems.list[0].element();
        assert_eq!(el.etype(), &Enum::Int(32));
        assert_eq!(el.esize, 6);
        assert_eq!(el.arr_dim, 1);
        assert_eq!(el.arr_len, 3);
        assert_eq!(el.max_idx, [3, 0, 0, 0, 0]);
        assert_eq!(el.ename, "uint16_t");
    }

    /// The checksum of the reference struct must be bit-for-bit equal to the
    /// ROOT-computed value (1374275442, measured with `TClass::GetCheckSum()`
    /// in the ROOT 6.40.06 REPL), for both the `MyData` spelling and the
    /// custom-name spelling (the checksum folds the class name, so it must
    /// change when the class name changes).
    #[test]
    fn make_struct_streamer_info_checksum_parity_with_root() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        let fields = vec![
            field("b", "bool", None),
            field("i", "int", None),
            field("f", "float", None),
            field("d", "double", None),
            field("arr", "float", Some(4)),
        ];
        let si = make_struct_streamer_info("MyData", &fields).unwrap();
        assert_eq!(si.chksum(), 1374275442);
        assert_eq!(
            compute_streamer_info_checksum("MyData", &si.elems.list),
            1374275442
        );

        // Same field layout, different class name: the checksum must follow
        // the class name exactly (ROOT folds the name first).
        let si2 = make_struct_streamer_info("CustomName", &fields).unwrap();
        assert_ne!(
            si2.chksum(),
            1374275442,
            "class name must fold into the checksum"
        );
        assert_eq!(
            compute_streamer_info_checksum("CustomName", &si2.elems.list),
            si2.chksum()
        );
    }

    // ------------------------------------------------------------------
    // Flat custom struct with a std::string member (Lot 5b2)
    // ------------------------------------------------------------------

    /// A `String` field must produce one `TStreamerSTLstring` element with
    /// exactly the metadata ROOT 6.40.06 writes for a `std::string` data
    /// member (decoded from the on-file streamer info of a ROOT-written
    /// `SplitStlEvt` struct: element `fType = 300` (`kSTL`), `fTypeName =
    /// "string"`, `fSize = 32` (`sizeof(std::string)`), `fArrayDim = 0`,
    /// `fArrayLength = 0`, `fMaxIndex = [0; 5]`, title `""`; wrapped
    /// `TStreamerSTL` `fSTLtype = fCtype = 365` (`kSTLstring`)).
    #[test]
    fn make_struct_streamer_info_string_field_matches_root_6_40_06() {
        let fields = vec![field("label", "string", None)];
        let si = make_struct_streamer_info("SData", &fields).unwrap();
        assert_eq!(si.elems.list.len(), 1);

        match &si.elems.list[0] {
            Streamer::STLstring(stlstring) => {
                let el = stlstring.streamer_stl.element();
                assert_eq!(el.name(), "label");
                assert_eq!(
                    el.etype().to_i32(),
                    300,
                    "element fType must be kSTL (300), as ROOT writes it"
                );
                assert_eq!(el.esize, 32, "fSize must be sizeof(std::string) = 32");
                assert_eq!(el.ename, "string", "fTypeName must be 'string'");
                assert_eq!(el.arr_dim, 0);
                assert_eq!(el.arr_len, 0);
                assert_eq!(el.max_idx, [0; 5]);

                let stl = &stlstring.streamer_stl;
                assert!(
                    matches!(stl.vtype, ESTLType::STLstdstring),
                    "vtype must be STLstdstring (365), got {:?}",
                    stl.vtype
                );
                assert_eq!(
                    stl.ctype,
                    Enum::Named(EnumNamed::STLstring),
                    "ctype must be kSTLstring (365)"
                );
            }
            other => panic!("expected Streamer::STLstring, got {}", other.class()),
        }
    }

    /// The checksum of a mixed struct with a `std::string` member must be
    /// bit-for-bit equal to the ROOT 6.40.06 value (3422124623, measured
    /// with `TClass::GetCheckSum()` on the ROOT-written `SData` struct
    /// `int32_t id; std::string label; double weight;`), for both the
    /// `string` and the `std::string` element type-name spellings (the
    /// checksum normalization maps both to `string`).
    #[test]
    fn make_struct_streamer_info_string_checksum_parity_with_root() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        let fields = vec![
            field("id", "int", None),
            field("label", "string", None),
            field("weight", "double", None),
        ];
        let si = make_struct_streamer_info("SData", &fields).unwrap();
        assert_eq!(
            si.chksum(),
            3422124623,
            "SData checksum must match the ROOT 6.40.06 value"
        );
        assert_eq!(
            compute_streamer_info_checksum("SData", &si.elems.list),
            3422124623
        );

        // A `std::string`-spelled field type name folds identically.
        let fields_std = vec![
            field("id", "int", None),
            field("label", "std::string", None),
            field("weight", "double", None),
        ];
        let si_std = make_struct_streamer_info("SData", &fields_std).unwrap();
        assert_eq!(
            si_std.chksum(),
            3422124623,
            "std::string spelling must fold to the same checksum"
        );
    }

    // ------------------------------------------------------------------
    // Flat custom struct with 1D std::vector members (Lot 5b3)
    // ------------------------------------------------------------------

    /// A `Vec<T>` field must produce one `TStreamerSTL` element with exactly
    /// the metadata ROOT 6.40.06 writes for a `std::vector<T>` data member
    /// (decoded from the on-file streamer info of the ROOT-written `ProbeAll`
    /// probe struct): element `fType = 300` (`kSTL`), `fSize = 24`
    /// (`sizeof(std::vector<T>)`) — except 40 for `vector<bool>` —
    /// `fTypeName = "vector<canonical>"`, `fArrayDim = 0`,
    /// `fArrayLength = 0`, `fMaxIndex = [0; 5]`, title `""`; `fSTLtype = 1`
    /// (`kSTLvector`) and `fCtype` = the element `TDataType` code (61 for
    /// `string`).
    #[test]
    fn make_struct_streamer_info_vec_field_matches_root_6_40_06() {
        // int32_t member: vector<int>, fCtype 3 (kInt), fSize 24.
        let fields = vec![vec_field("v_i32", "int", 3, 4)];
        let si = make_struct_streamer_info("VecI32", &fields).unwrap();
        assert_eq!(si.elems.list.len(), 1);
        match &si.elems.list[0] {
            Streamer::Stl(stl) => {
                let el = stl.element();
                assert_eq!(el.name(), "v_i32");
                assert_eq!(
                    el.etype().to_i32(),
                    300,
                    "element fType must be kSTL (300), not kStreamer (500)"
                );
                assert_eq!(el.esize, 24, "fSize must be sizeof(std::vector<T>) = 24");
                assert_eq!(el.ename, "vector<int>", "fTypeName must be 'vector<int>'");
                assert_eq!(el.arr_dim, 0);
                assert_eq!(el.arr_len, 0);
                assert_eq!(el.max_idx, [0; 5]);
                assert_eq!(el.title(), "", "title must be empty");
                assert!(
                    matches!(stl.vtype, ESTLType::STLvector),
                    "vtype must be STLvector (1), got {:?}",
                    stl.vtype
                );
                assert_eq!(
                    stl.ctype,
                    Enum::Named(EnumNamed::Int),
                    "fCtype must be kInt (3)"
                );
            }
            other => panic!("expected Streamer::Stl, got {}", other.class()),
        }

        // string member: vector<string>, fCtype 61 (kObject).
        let fields = vec![vec_field("v_str", "string", 61, 24)];
        let si = make_struct_streamer_info("VecStr", &fields).unwrap();
        match &si.elems.list[0] {
            Streamer::Stl(stl) => {
                assert_eq!(stl.element().ename, "vector<string>");
                assert_eq!(stl.element().esize, 24);
                assert_eq!(
                    stl.ctype,
                    Enum::Named(EnumNamed::Object),
                    "vector<string> fCtype must be kObject (61)"
                );
            }
            other => panic!("expected Streamer::Stl, got {}", other.class()),
        }

        // bool member: vector<bool>, fSize 40 (bitset-backed
        // sizeof(std::vector<bool>)), fCtype 18 (kBool).
        let fields = vec![vec_field("v_bool", "bool", 18, 1)];
        let si = make_struct_streamer_info("VecBool", &fields).unwrap();
        match &si.elems.list[0] {
            Streamer::Stl(stl) => {
                assert_eq!(stl.element().ename, "vector<bool>");
                assert_eq!(
                    stl.element().esize,
                    40,
                    "fSize must be sizeof(std::vector<bool>) = 40"
                );
                assert_eq!(
                    stl.ctype,
                    Enum::Named(EnumNamed::Bool),
                    "fCtype must be kBool (18)"
                );
            }
            other => panic!("expected Streamer::Stl, got {}", other.class()),
        }
    }

    /// Every supported `Vec<T>` element type must map to the exact canonical
    /// ROOT `fTypeName` spelling and `fCtype` ROOT 6.40.06 writes (decoded
    /// from the `ProbeAll` probe struct on this linuxx8664gcc platform, where
    /// `int64_t` = `long`): `vector<signed char>` (1),
    /// `vector<unsigned char>` (11), `vector<short>` (2),
    /// `vector<unsigned short>` (12), `vector<int>` (3),
    /// `vector<unsigned int>` (13), `vector<long>` (4),
    /// `vector<unsigned long>` (14), `vector<float>` (5),
    /// `vector<double>` (8), `vector<bool>` (18) and `vector<string>` (61).
    #[test]
    fn make_struct_streamer_info_vec_all_element_types() {
        let fields = vec![
            vec_field("v_b", "bool", 18, 1),
            vec_field("v_i8", "signed char", 1, 1),
            vec_field("v_u8", "unsigned char", 11, 1),
            vec_field("v_i16", "short", 2, 2),
            vec_field("v_u16", "unsigned short", 12, 2),
            vec_field("v_i32", "int", 3, 4),
            vec_field("v_u32", "unsigned int", 13, 4),
            vec_field("v_i64", "long", 4, 8),
            vec_field("v_u64", "unsigned long", 14, 8),
            vec_field("v_f32", "float", 5, 4),
            vec_field("v_f64", "double", 8, 8),
            vec_field("v_str", "string", 61, 24),
        ];
        let si = make_struct_streamer_info("AllVecs", &fields).unwrap();
        assert_eq!(si.elems.list.len(), fields.len());

        let expected: [(&str, &str, i32, i32); 12] = [
            ("v_b", "vector<bool>", 18, 40),
            ("v_i8", "vector<signed char>", 1, 24),
            ("v_u8", "vector<unsigned char>", 11, 24),
            ("v_i16", "vector<short>", 2, 24),
            ("v_u16", "vector<unsigned short>", 12, 24),
            ("v_i32", "vector<int>", 3, 24),
            ("v_u32", "vector<unsigned int>", 13, 24),
            ("v_i64", "vector<long>", 4, 24),
            ("v_u64", "vector<unsigned long>", 14, 24),
            ("v_f32", "vector<float>", 5, 24),
            ("v_f64", "vector<double>", 8, 24),
            ("v_str", "vector<string>", 61, 24),
        ];
        for (s, (ename, ename_ty, ctype, esize)) in si.elems.list.iter().zip(expected.iter()) {
            match s {
                Streamer::Stl(stl) => {
                    let el = stl.element();
                    assert_eq!(el.name(), *ename, "element name");
                    assert_eq!(
                        el.etype().to_i32(),
                        300,
                        "fType of {ename} must be kSTL (300)"
                    );
                    assert_eq!(el.ename, *ename_ty, "fTypeName of {}", ename);
                    assert_eq!(el.esize, *esize, "fSize of {}", ename);
                    assert_eq!(stl.ctype.to_i32(), *ctype, "fCtype of {}", ename);
                    assert!(
                        matches!(stl.vtype, ESTLType::STLvector),
                        "vtype of {ename} must be STLvector"
                    );
                }
                other => panic!("expected Streamer::Stl for {ename}, got {}", other.class()),
            }
        }
    }

    /// The checksum of the `ProbeAll` probe struct must be bit-for-bit equal
    /// to the ROOT 6.40.06 value (1864811920, measured with
    /// `TClass::GetCheckSum()` on the ROOT-written file), for the exact 23-
    /// member probe layout (`int id` + 22 `std::vector<T>` members, see
    /// `/tmp/lot5b3_probe/probe_write.C`). The canonical `vector<...>`
    /// spellings above are exactly what the checksum folds, including the
    /// `vector<Long64_t>` / `vector<ULong64_t>` spellings of the explicit
    /// `long long` members (which canonicalize differently from the
    /// `int64_t` = `long` spelling on this platform).
    #[test]
    fn make_struct_streamer_info_vec_checksum_parity_with_root() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        // The exact `ProbeAll` probe layout: `int id` plus one
        // `std::vector<T>` member per element type, in declaration order.
        // The `root_type` spellings are the canonical on-file `fTypeName`
        // values of the probe dump (verified in Step 1).
        let fields = vec![
            field("id", "int", None),
            vec_field("v_i8", "char", 1, 1),
            vec_field("v_i8s", "signed char", 1, 1),
            vec_field("v_u8", "unsigned char", 11, 1),
            vec_field("v_i16", "short", 2, 2),
            vec_field("v_u16", "unsigned short", 12, 2),
            vec_field("v_i32", "int", 3, 4),
            vec_field("v_u32", "unsigned int", 13, 4),
            vec_field("v_i64", "long", 4, 8),
            vec_field("v_u64", "unsigned long", 14, 8),
            vec_field("v_i64ll", "Long64_t", 16, 8),
            vec_field("v_u64ll", "ULong64_t", 17, 8),
            vec_field("v_i8t", "signed char", 1, 1),
            vec_field("v_i16t", "short", 2, 2),
            vec_field("v_i32t", "int", 3, 4),
            vec_field("v_i64t", "long", 4, 8),
            vec_field("v_u8t", "unsigned char", 11, 1),
            vec_field("v_u16t", "unsigned short", 12, 2),
            vec_field("v_u32t", "unsigned int", 13, 4),
            vec_field("v_u64t", "unsigned long", 14, 8),
            vec_field("v_f32", "float", 5, 4),
            vec_field("v_f64", "double", 8, 8),
            vec_field("v_bool", "bool", 18, 1),
            vec_field("v_str", "string", 61, 24),
        ];

        let si = make_struct_streamer_info("ProbeAll", &fields).unwrap();
        assert_eq!(
            si.chksum(),
            1864811920,
            "ProbeAll checksum must match the ROOT 6.40.06 value"
        );
        assert_eq!(
            compute_streamer_info_checksum("ProbeAll", &si.elems.list),
            1864811920
        );
    }

    /// A struct mixing primitives, arrays, `String` and `Vec<T>` fields must
    /// emit one element per field in declaration order with the right
    /// streamer class.
    #[test]
    fn make_struct_streamer_info_mixed_fields() {
        let fields = vec![
            field("id", "int", None),
            field("vals", "float", Some(2)),
            field("label", "string", None),
            field("weight", "double", None),
        ];
        let si = make_struct_streamer_info("Mixed", &fields).unwrap();
        assert_eq!(si.elems.list.len(), 4, "one element per field");

        let classes: Vec<&str> = si.elems.list.iter().map(|s| s.class()).collect();
        assert_eq!(
            classes,
            vec![
                "TStreamerBasicType",
                "TStreamerBasicType",
                "TStreamerSTLstring",
                "TStreamerBasicType"
            ]
        );

        let names: Vec<&str> = si.elems.list.iter().map(|s| s.name()).collect();
        assert_eq!(names, vec!["id", "vals", "label", "weight"]);

        // The array element keeps its kOffsetL-based fType.
        assert_eq!(si.elems.list[1].element().etype().to_i32(), 25);
        assert_eq!(si.elems.list[1].element().esize, 8);
    }

    /// `StreamerSTLstring::marshal` must write the record the way ROOT does:
    /// header version 2 (`STREAMER_STLSTRING`), then the wrapped
    /// `TStreamerSTL` record (header version 3, element, `fSTLtype`,
    /// `fCtype`), and `unmarshal` must decode it back exactly.
    #[test]
    fn streamer_stlstring_marshal_roundtrip() {
        use crate::rbytes::{Marshaler, RVersioner, Unmarshaler};
        use crate::rdict::streamers::streamer_types::StreamerSTLstring;

        let mut element = StreamerElement::new("label", EnumNamed::Streamer.into(), 32, 0);
        element.ename = "string".to_string();
        let stlstring = StreamerSTLstring {
            streamer_stl: StreamerSTL {
                element,
                vtype: ESTLType::STLstdstring,
                ctype: EnumNamed::STLstring.into(),
            },
        };

        // The class version of the record is STREAMER_STLSTRING (2), not the
        // wrapped TStreamerSTL version (3).
        assert_eq!(stlstring.rversion(), crate::rvers::STREAMER_STLSTRING);

        // marshal must not panic (it used to be todo!()) and produce bytes.
        let mut w = crate::rbytes::WBuffer::new(0);
        let n = stlstring.marshal(&mut w).expect("marshal");
        assert!(n > 0);

        // The header of the record carries version 2.
        let bytes = w.buffer();
        let vers = u16::from_be_bytes([bytes[4], bytes[5]]);
        assert_eq!(vers, crate::rvers::STREAMER_STLSTRING as u16);

        // unmarshal must decode it back exactly.
        let mut r = crate::RBuffer::new(&bytes, 0);
        let mut decoded = StreamerSTLstring::default();
        decoded.unmarshal(&mut r).expect("unmarshal");
        assert_eq!(decoded.streamer_stl.element.name(), "label");
        assert_eq!(decoded.streamer_stl.element.ename, "string");
        assert_eq!(decoded.streamer_stl.element.esize, 32);
        assert!(matches!(decoded.streamer_stl.vtype, ESTLType::STLstdstring));
        assert_eq!(
            decoded.streamer_stl.ctype,
            Enum::Named(EnumNamed::STLstring)
        );
    }

    // ------------------------------------------------------------------
    // Nested custom struct TStreamerInfo (Lot 6a)
    // ------------------------------------------------------------------

    /// A nested struct field must produce one `TStreamerObjectAny` element
    /// with exactly the metadata ROOT 6.40.06 writes for a non-TObject class
    /// data member: element `fType` = 62 (`kAny`), `fSize` = the nested
    /// type's C++ `sizeof` (sum of its own field sizes, computed
    /// recursively), `fTypeName` = the nested ROOT class name, `fArrayDim`
    /// = 0, `fArrayLength` = 0, `fMaxIndex` = `[0; 5]`, title `""`.
    #[test]
    fn make_struct_streamer_info_nested_field_object_any() {
        // Inner { x: i32, d: f64 } => sizeof = 4 + 8 = 12.
        let inner = [field("x", "int", None), field("d", "double", None)];
        let fields = vec![
            field("id", "int", None),
            nested_field("inner", "Inner", inner.to_vec()),
        ];
        let si = make_struct_streamer_info("Outer", &fields).unwrap();
        assert_eq!(si.elems.list.len(), 2);

        // The nested element is a TStreamerObjectAny with fType = 62.
        let el = si.elems.list[1].element();
        assert_eq!(el.name(), "inner");
        assert_eq!(
            el.etype().to_i32(),
            62,
            "nested element fType must be kAny (62)"
        );
        assert_eq!(el.ename, "Inner", "fTypeName = the nested ROOT class name");
        assert_eq!(el.esize, 12, "fSize = sizeof(Inner) = 4 + 8");
        assert_eq!(el.arr_dim, 0);
        assert_eq!(el.arr_len, 0);
        assert_eq!(el.max_idx, [0; 5]);

        // fSize is computed RECURSIVELY: a 3-level chain
        // Outer -> Middle { inner: Inner, leaf: Leaf { t: bool } } records
        // sizeof(Middle) = sizeof(Inner) + sizeof(Leaf) = 12 + 1.
        let leaf = [field("t", "bool", None)];
        let middle = [
            nested_field("inner", "Inner", inner.to_vec()),
            nested_field("leaf", "Leaf", leaf.to_vec()),
        ];
        let si3 =
            make_struct_streamer_info("Outer3", &[nested_field("m", "Middle", middle.to_vec())])
                .unwrap();
        let el3 = si3.elems.list[0].element();
        assert_eq!(el3.esize, 13, "fSize recurses through every nested level");
    }

    /// `make_struct_streamer_infos` must emit one record per struct level,
    /// deduplicated by class name in deterministic first-encounter
    /// depth-first order: `Outer { first: Inner, second: Inner }` yields
    /// EXACTLY 2 records (`Outer`, `Inner`), never a duplicate `Inner`; and
    /// a 3-level chain yields 3 records in declaration order
    /// (`Outer`, `Middle`, `Leaf`). Every record carries `fClassVersion = 1`
    /// and a `fCheckSum` bit-for-bit equal to
    /// `compute_streamer_info_checksum` (no hardcoded checksums).
    #[test]
    fn make_struct_streamer_infos_dedup_exact_count_and_order() {
        use crate::rdict::checksum::compute_streamer_info_checksum;

        let inner = [field("x", "int", None)];

        // Outer { first: Inner, second: Inner }: exactly 2 records.
        let fields = vec![
            nested_field("first", "Inner", inner.to_vec()),
            nested_field("second", "Inner", inner.to_vec()),
        ];
        let (root, all) = make_struct_streamer_infos("Outer", &fields).unwrap();
        assert_eq!(root.name(), "Outer");
        assert_eq!(
            all.len(),
            2,
            "duplicate nested type must collapse to ONE record"
        );
        assert_eq!(all[0].name(), "Outer");
        assert_eq!(all[1].name(), "Inner");
        for si in &all {
            assert_eq!(si.clsver(), 1, "{} clsver must be 1", si.name());
            assert_eq!(
                si.chksum(),
                compute_streamer_info_checksum(si.name(), &si.elems.list),
                "checksum parity for {}",
                si.name()
            );
        }

        // 3-level chain Outer -> Middle -> Leaf: 3 records, declaration order.
        let leaf = [field("t", "bool", None)];
        let middle = [nested_field("leaf", "Leaf", leaf.to_vec())];
        let outer = [nested_field("m", "Middle", middle.to_vec())];
        let (_root, all) = make_struct_streamer_infos("Outer3", &outer).unwrap();
        let names: Vec<&str> = all.iter().map(|si| si.name()).collect();
        assert_eq!(names, vec!["Outer3", "Middle", "Leaf"]);

        // A struct with TWO DIFFERENT nested types emits one record per
        // type, in first-encounter order.
        let fields = vec![
            nested_field("a", "Inner", inner.to_vec()),
            nested_field("b", "Other", leaf.to_vec()),
        ];
        let (_root, all) = make_struct_streamer_infos("Multi", &fields).unwrap();
        let names: Vec<&str> = all.iter().map(|si| si.name()).collect();
        assert_eq!(names, vec!["Multi", "Inner", "Other"]);

        // A struct without nested fields yields exactly one record.
        let fields = vec![field("x", "int", None)];
        let (_root, all) = make_struct_streamer_infos("Flat", &fields).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name(), "Flat");
    }

    /// The `TStreamerObjectAny` record must be serializable through its
    /// `Marshaler` impl (the header + element round-trips byte-for-byte
    /// through `RBuffer`), so the nested streamer element can actually be
    /// written to a file and read back by ROOT and oxyroot.
    #[test]
    fn streamer_object_any_marshal_roundtrip() {
        use crate::rdict::streamers::streamer_types::StreamerObjectAny;

        // Inner { x: i32, d: f64 } => fSize 12, fType 62.
        let inner = [field("x", "int", None), field("d", "double", None)];
        let fields = vec![nested_field("inner", "Inner", inner.to_vec())];
        let si = make_struct_streamer_info("Outer", &fields).unwrap();

        // Extract the ObjectAny element of the record.
        let object_any = match &si.elems.list[0] {
            Streamer::ObjectAny(oa) => oa.clone(),
            other => panic!("expected Streamer::ObjectAny, got {}", other.class()),
        };
        assert_eq!(object_any.element.etype().to_i32(), 62);
        assert_eq!(object_any.element.ename, "Inner");
        assert_eq!(object_any.element.esize, 12);

        // Marshal the element, then unmarshal it back: the on-file framing
        // (TStreamerObjectAny header version 2 + TStreamerElement + header
        // check) must round-trip exactly.
        let mut w = crate::rbytes::wbuffer::WBuffer::new(0);
        object_any.marshal(&mut w).expect("marshal");
        let bytes = w.buffer();

        let mut r = crate::rbytes::rbuffer::RBuffer::new(&bytes, 0);
        let mut decoded = StreamerObjectAny::default();
        decoded.unmarshal(&mut r).expect("unmarshal");
        assert_eq!(decoded.element.name(), "inner");
        assert_eq!(decoded.element.etype().to_i32(), 62, "fType kAny (62)");
        assert_eq!(decoded.element.ename, "Inner");
        assert_eq!(decoded.element.esize, 12);
        assert_eq!(decoded.element.arr_dim, 0);
        assert_eq!(decoded.element.arr_len, 0);
        assert_eq!(decoded.element.max_idx, [0; 5]);
        assert_eq!(r.pos() as usize, bytes.len(), "no bytes left over");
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
}
