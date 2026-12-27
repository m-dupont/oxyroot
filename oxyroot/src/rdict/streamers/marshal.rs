use crate::Marshaler;
use crate::rbytes::{MarshallerKind, MarshallerKindStd, StructField, StructVecElement};
use crate::rdict::StreamerElement;
use crate::rdict::streamers::streamer_types::{
    StreamerBasicType, StreamerObjectAny, StreamerSTL, StreamerSTLstring,
};
use crate::rdict::{Streamer, StreamerInfo};
use crate::rmeta::{ESTLType, Enum, EnumNamed};
use log::trace;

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
        MarshallerKind::Unsupported => {
            return Err(crate::rdict::Error::Unsupported(format!(
                "no TStreamerInfo builder for unsupported marshaler kind `{}`",
                T::class_name()
            )));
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
