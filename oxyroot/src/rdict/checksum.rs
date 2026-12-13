//! ROOT 6.32.24-faithful `TStreamerInfo::fCheckSum` computation.
//!
//! This module reproduces the checksum that ROOT 6.32.24 stores in the
//! `fCheckSum` field of a `TStreamerInfo` when it builds a streamer from a
//! class dictionary. It implements the streamer-element recomputation
//! flavor of [`TStreamerInfo::GetCheckSum`] (`io/io/src/TStreamerInfo.cxx`,
//! ROOT 6.32.24, line 3291) with `code = kCurrentCheckSum` (mapped to
//! `kLatestCheckSum`), i.e. the value ROOT recomputes from the streamed
//! elements and compares against the `fCheckSum` stored in a file when
//! reading it (`TStreamerInfo::BuildCheck`, `io/io/src/TStreamerInfo.cxx`).
//!
//! # Algorithm (ROOT 6.32.24)
//!
//! `UInt_t id = 0;` then a rolling hash `id = id * 3 + c` (modulo 2^32; the
//! `u32::wrapping_mul`/`wrapping_add` pair reproduces the C++ `UInt_t`
//! wraparound exactly and never panics, even in debug builds):
//!
//! 1. every byte of the class name (`GetName()`);
//! 2. for every base-class element (`TStreamerBase`), in element order: the
//!    bytes of the base class name; when the base class name is known to
//!    oxyroot's streamer database (`DBSTREAMER`), the base class checksum
//!    (`fBaseCheckSum`, `TStreamerElement.cxx:641`) is folded in as well
//!    (`id = id * 3 + base checksum`). Bases whose class is unknown to the
//!    database contribute their name only — ROOT's `BuildCheck` tolerates
//!    the resulting mismatch through its legacy `MatchLegacyCheckSum` /
//!    `CompareContent` fallback;
//! 3. for every other element, in element order:
//!    * the enum sentinel `id = id * 3 + 1` when the element type is
//!      `kEnum` (3) and the type name is not a known ROOT type
//!      (`gROOT->GetType(name) == 0`);
//!    * the bytes of the element (data member) name;
//!    * the bytes of the element type name after `TClassEdit::ResolveTypedef`
//!      and, for STL containers, `TClassEdit::ShortType(type, kDropStlDefault
//!      | kLong64)` normalization (`GetLong64_Name` otherwise);
//!    * for each array dimension `i < fArrayDim`: `id = id * 3 + fMaxIndex[i]`;
//!    * the bytes between `[` and `]` of the element title comment
//!      (`TVirtualStreamerInfo::GetElementCounterStart`).
//!
//! See `TStreamerInfo::GetCheckSum` (`io/io/src/TStreamerInfo.cxx:3291`) and
//! `TClass::GetCheckSum` (`core/meta/src/TClass.cxx:6580`) in the ROOT
//! 6.32.24 sources for the authoritative reference.

use crate::rdict::{Streamer, StreamerElement, StreamerInfo};
use crate::root::traits::Named;
use log::trace;

/// Fold one byte into the rolling checksum: `id = id * 3 + c`.
///
/// Uses wrapping arithmetic so the modulo-2^32 wraparound of ROOT's C++
/// `UInt_t` arithmetic is reproduced exactly (and never panics, even in debug
/// builds where plain `*`/`+` would trap on overflow).
fn fold(id: u32, c: u8) -> u32 {
    id.wrapping_mul(3).wrapping_add(c as u32)
}

/// Fold every byte of `s` into the rolling checksum.
fn fold_str(id: u32, s: &str) -> u32 {
    s.bytes().fold(id, fold)
}

/// Fold a numeric value into the rolling checksum: `id = id * 3 + value`.
fn fold_num(id: u32, v: i32) -> u32 {
    id.wrapping_mul(3).wrapping_add(v as u32)
}

/// `TClassEdit::IsSTLCont(name)` (ROOT 6.32.24): whether `name` is one of the
/// known STL container templates.
fn is_stl_cont(name: &str) -> bool {
    const CONTAINERS: [&str; 13] = [
        "vector",
        "list",
        "deque",
        "set",
        "multiset",
        "map",
        "multimap",
        "forward_list",
        "unordered_set",
        "unordered_multiset",
        "unordered_map",
        "unordered_multimap",
        "bitset",
    ];
    CONTAINERS
        .iter()
        .any(|c| name.starts_with(c) && name[c.len()..].starts_with('<') && name.ends_with('>'))
}

/// `TClassEdit::RemoveStd(s)`: drop a leading `std::` prefix.
fn remove_std(s: &str) -> &str {
    s.strip_prefix("std::").unwrap_or(s)
}

/// Canonicalize adjacent template closers `">>"` as `"> >"` (applied until
/// the name is stable).
///
/// ROOT's collection-proxy class names are spelled with the classic space
/// between adjacent closing angle brackets (`TClass::GetName()` returns
/// `vector<vector<int> >`), and the proxy checksums ROOT computes fold that
/// exact spelling: `TClass::GetCheckSum("vector<vector<int> >")` = 3104527037
/// (measured with `TClass::GetCheckSum()` in the ROOT 6.32.24 REPL), while
/// the compact `vector<vector<int>>` spelling folds to a different value.
/// oxyroot carries the compact spelling (`Vec<Vec<i32>>::class_name()`), so
/// the checksum helper canonicalizes the name before folding it — the same
/// pure rolling-hash algorithm then reproduces ROOT's proxy checksums
/// naturally (9976712, 269382332, 3104527037) for any nesting depth.
///
/// Applied to every class name and element type name: replacing `>>` with
/// `> >` on its own is not idempotent on three or more closers (`>>>`
/// contains one `>>` that becomes `> >`, recreating a new `>>`), so the
/// replacement is looped until the name is stable.
fn canonicalize_template_closers(name: &str) -> String {
    let mut s = name.to_string();
    loop {
        let next = s.replace(">>", "> >");
        if next == s {
            return s;
        }
        s = next;
    }
}

/// Resolve the C++ `<cstdint>` fixed-width typedefs to the builtin type
/// spellings ROOT's interpreter uses in canonical (proxy) class names.
///
/// ROOT's cling lookup resolves fixed-width typedefs inside container names:
/// measured with `TClass::GetClass("vector<int32_t>")->GetName()` /
/// `GetCheckSum()` in the ROOT 6.32.24 REPL, `vector<int32_t>` canonicalizes
/// to `vector<int>` (checksum 9976712 = `fold("vector<int>")`),
/// `vector<int64_t>` to `vector<long>` (29930537), `vector<int8_t>` to
/// `vector<signed char>` (1034546933), and so on. oxyroot's writer emits the
/// fixed-width spellings (`Vec<i32>::class_name()` = `vector<int32_t>`), so
/// the checksum helper resolves them before folding — the same pure
/// rolling-hash algorithm then reproduces ROOT's proxy checksums.
///
/// The `uint*` spellings are replaced before the `int*` ones because
/// `"uint32_t"` contains `"int32_t"` as a substring (a naive per-name
/// replacement would corrupt the unsigned names otherwise).
fn resolve_cstdint_typedefs(name: &str) -> String {
    let mut s = name.to_string();
    for (from, to) in [
        ("uint64_t", "unsigned long"),
        ("int64_t", "long"),
        ("uint32_t", "unsigned int"),
        ("int32_t", "int"),
        ("uint16_t", "unsigned short"),
        ("int16_t", "short"),
        ("uint8_t", "unsigned char"),
        ("int8_t", "signed char"),
    ] {
        s = s.replace(from, to);
    }
    s
}

/// Canonicalize an STL collection-proxy class name the way ROOT spells it
/// before computing its checksum: resolve the `<cstdint>` fixed-width
/// typedefs ([`resolve_cstdint_typedefs`]) and the adjacent template closers
/// ([`canonicalize_template_closers`]). The result is the name ROOT's
/// `TClass::GetName()` returns for the proxy, whose rolling-hash fold is the
/// proxy checksum ROOT computes (see [`compute_streamer_info_checksum`]).
fn canonicalize_proxy_class_name(name: &str) -> String {
    canonicalize_template_closers(&resolve_cstdint_typedefs(name))
}

/// `TClassEdit::ResolveTypedef(name, kTRUE)` restricted to ROOT's builtin
/// typedefs.
///
/// The full ROOT implementation consults the interpreter for user typedefs
/// (`TClingLookupHelper__ExistingTypeCheck`); for the desugared type names
/// oxyroot carries in `StreamerElement::ename` (the normalized C++ type names
/// written by the writer, e.g. `int32_t`, `string`) only ROOT's builtin
/// `TDataType` table is relevant. Each builtin typedef resolves to its
/// `fTrueName` (`TDataType::AddBuiltins`, `core/meta/src/TDataType.cxx`):
/// `Int_t` -> `int`, `Long64_t` -> `long long`, ... A name that is not a
/// builtin typedef is returned unchanged (identity).
fn resolve_typedef(name: &str) -> String {
    match name {
        "Char_t" => "char".to_string(),
        "UChar_t" => "unsigned char".to_string(),
        "Short_t" => "short".to_string(),
        "UShort_t" => "unsigned short".to_string(),
        "Int_t" => "int".to_string(),
        "UInt_t" => "unsigned int".to_string(),
        "Long_t" => "long".to_string(),
        "ULong_t" => "unsigned long".to_string(),
        "Long64_t" => "long long".to_string(),
        "ULong64_t" => "unsigned long long".to_string(),
        "Float_t" => "float".to_string(),
        "Double_t" => "double".to_string(),
        "Bool_t" => "bool".to_string(),
        // Identity typedefs (TDataType::AddBuiltins adds "typedef int int"
        // and friends): Float16_t/Double32_t resolve to themselves.
        "Float16_t" => "Float16_t".to_string(),
        "Double32_t" => "Double32_t".to_string(),
        "char*" => "char*".to_string(),
        // `std::`-prefixed spellings of builtin types resolve to the bare
        // builtin name (TCling's ExistingTypeCheck finds the std type and
        // TDataType::GetFullTypeName returns the unqualified name).
        "std::string" => "string".to_string(),
        "std::vector" => "vector".to_string(),
        "std::basic_string<char, std::char_traits<char>, std::allocator<char>>" => {
            "string".to_string()
        }
        _ => name.to_string(),
    }
}

/// `TClassEdit::GetLong64_Name(name)`: replace `unsigned long long` by
/// `ULong64_t` and `long long` by `Long64_t` inside the name.
///
/// Mirrors `core/foundation/src/TClassEdit.cxx:919`: the replacements are
/// done in two passes (`unsigned long long` first, then `long long`), each
/// pass scanning left to right and restarting after every replacement, so
/// overlapping occurrences are handled exactly as ROOT does.
fn get_long64_name(name: &str) -> String {
    let mut result = name.to_string();
    while let Some(pos) = result.find("unsigned long long") {
        result.replace_range(pos..pos + "unsigned long long".len(), "ULong64_t");
    }
    while let Some(pos) = result.find("long long") {
        result.replace_range(pos..pos + "long long".len(), "Long64_t");
    }
    result
}

/// `TClassEdit::IsDefAlloc(allocname, classname)` (single-class overload,
/// `core/foundation/src/TClassEdit.cxx:621`): whether `allocname` is the
/// default allocator for the container `classname`.
fn is_def_alloc(allocname: &str, classname: &str) -> bool {
    let a = remove_std(allocname);
    if a == "alloc" || a == "__default_alloc_template<true,0>" || a == "__malloc_alloc_template<0>"
    {
        return true;
    }
    const ALLOC_LEN: usize = "allocator<".len();
    if !a.starts_with("allocator<") || !a.ends_with('>') {
        return false;
    }
    // allocator<T> is the default allocator for container T.
    let inner = &a[ALLOC_LEN..a.len() - 1];
    remove_std(inner) == remove_std(classname)
}

/// Split a template type name into its base and template arguments.
///
/// Returns `None` when the name is not a well-formed `name<args>` template.
/// Arguments are split at top-level commas (angle brackets and string/char
/// literals are tracked so commas inside nested templates or literals do not
/// split).
fn split_template(name: &str) -> Option<(&str, Vec<String>)> {
    let lt = name.find('<')?;
    if !name.ends_with('>') {
        return None;
    }
    let base = &name[..lt];
    let args_str = &name[lt + 1..name.len() - 1];

    let mut args: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut in_lit: Option<char> = None;
    let mut escaped = false;
    for c in args_str.chars() {
        match in_lit {
            Some(q) => {
                current.push(c);
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    in_lit = None;
                }
            }
            None => match c {
                '\'' | '"' => {
                    in_lit = Some(c);
                    current.push(c);
                }
                '<' => {
                    depth += 1;
                    current.push(c);
                }
                '>' => {
                    depth -= 1;
                    current.push(c);
                }
                ',' if depth == 0 => {
                    args.push(current.trim().to_string());
                    current.clear();
                }
                _ => current.push(c),
            },
        }
    }
    if !current.trim().is_empty() {
        args.push(current.trim().to_string());
    }
    Some((base, args))
}

/// `TClassEdit::ShortType(name, kDropStlDefault | kLong64)` restricted to the
/// default-allocator dropping this mode implies: for an STL container with an
/// explicitly written default allocator argument, the argument is dropped;
/// every other template argument is kept as-is.
fn short_type_drop_stl_default(name: &str) -> String {
    let (base, mut args) = match split_template(name) {
        Some(parts) => parts,
        None => return name.to_string(),
    };

    let kind = match remove_std(base) {
        "vector" | "list" | "forward_list" | "deque" | "set" | "multiset" | "unordered_set"
        | "unordered_multiset" => 1,
        "map" | "multimap" | "unordered_map" | "unordered_multimap" => 2,
        _ => return name.to_string(),
    };

    // kDropDefaultAlloc: drop the last argument when it is the default
    // allocator of the container (vector/list/...: 1 type arg, map/...: 2).
    if args.len() == kind + 1 {
        if kind == 1 {
            let class_for_check = args.first().map(String::as_str).unwrap_or("");
            let last = args.last().unwrap();
            if is_def_alloc(last, class_for_check) {
                args.pop();
            }
        } else {
            // map/multimap: allocator<key, value> must match both args.
            if args.len() == 3 {
                let last = args[2].as_str();
                let a = remove_std(last);
                const ALLOC_LEN: usize = "allocator<".len();
                if a.starts_with("allocator<") && a.ends_with('>') {
                    let inner = &a[ALLOC_LEN..a.len() - 1];
                    if let Some((_, iv)) = split_template(inner) {
                        if iv.len() == 2
                            && remove_std(&iv[0]) == remove_std(&args[0])
                            && remove_std(&iv[1]) == remove_std(&args[1])
                        {
                            args.pop();
                        }
                    }
                }
            }
        }
    }

    let mut out = String::new();
    out.push_str(base);
    out.push('<');
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(a);
    }
    out.push('>');
    out
}

/// Normalize an element type name the way `TStreamerInfo::GetCheckSum` does
/// before folding it: `TClassEdit::ResolveTypedef`, then `GetLong64_Name` +
/// STL `ShortType(kDropStlDefault | kLong64)` normalization for STL
/// containers (`GetLong64_Name` alone otherwise).
fn normalize_type_name(name: &str) -> String {
    let resolved = resolve_typedef(name);
    if is_stl_cont(&resolved) {
        short_type_drop_stl_default(&get_long64_name(&resolved))
    } else {
        get_long64_name(&resolved)
    }
}

/// `TVirtualStreamerInfo::GetElementCounterStart(title)`: the position of the
/// first `[` in the title, but only if every preceding character is a comment
/// delimiter (`/`) or whitespace (`core/meta/src/TVirtualStreamerInfo.cxx:99`).
fn element_counter_start(title: &str) -> Option<usize> {
    for (i, c) in title.char_indices() {
        if c == '[' {
            return Some(i);
        }
        if c != '/' && !c.is_whitespace() {
            return None;
        }
    }
    None
}

/// Fold the `[...]` range-comment characters of an element title, when the
/// title carries one (ROOT `code > kNoRangeCheck` path).
fn fold_range_comment(id: u32, title: &str) -> u32 {
    let Some(start) = element_counter_start(title) else {
        return id;
    };
    let rest = &title[start + 1..];
    let Some(end) = rest.find(']') else {
        return id;
    };
    rest[..end].bytes().fold(id, fold)
}

/// ROOT `TDataType::kEnum` sentinel applicability: an element of type 3 whose
/// type name is not a known ROOT type is treated as an enum by
/// `TStreamerInfo::GetCheckSum` (`gROOT->GetType(name) == 0`).
///
/// The known ROOT types are the builtin `TDataType` names plus the named
/// `EnumNamed` ctype values oxyroot maps builtin type names to
/// (`rmeta::EnumNamed::from_string`).
fn is_enum_element(element: &StreamerElement) -> bool {
    if element.etype().to_i32() != 3 {
        return false;
    }
    let ename = element.ename.as_str();
    !matches!(
        ename,
        "int"
            | "Int_t"
            | "int32_t"
            | "uint32_t"
            | "int8_t"
            | "uint8_t"
            | "unsigned int"
            | "UInt_t"
            | "short"
            | "Short_t"
            | "int16_t"
            | "unsigned short"
            | "UShort_t"
            | "uint16_t"
            | "int64_t"
            | "uint64_t"
            | "float"
            | "double"
            | "bool"
            | "string"
    ) && !is_stl_cont(ename)
}

/// ROOT `TClass::GetCheckSum` base folding: after the base class name bytes,
/// the base class checksum is folded in (`id = id * 3 + base checksum`,
/// `core/meta/src/TClass.cxx:6635`) when the base class is known.
///
/// ROOT obtains the base checksum from the live dictionary
/// (`TBaseClass::GetClassPointer()->GetCheckSum()`); oxyroot resolves it from
/// the embedded streamer database instead (`crate::rdict::streamers::db`,
/// which stores ROOT's own `fCheckSum` per class). A base class that is not
/// in the database contributes only its name: ROOT's `BuildCheck` tolerates
/// the resulting mismatch through its legacy `MatchLegacyCheckSum` /
/// `CompareContent` fallback (`io/io/src/TStreamerInfo.cxx:1010`).
fn fold_base(id: u32, base_name: &str) -> u32 {
    let mut id = fold_str(id, base_name);

    // Recursion guard: skip the base-checksum fold when the base class is
    // unknown to the database (DbStreamer::get panics on unknown names).
    let known = !base_name.is_empty()
        && crate::rdict::streamers::db::DBSTREAMER
            .keys()
            .any(|k| k == &format!("{}-", base_name) || k.starts_with(&format!("{}-", base_name)));
    if known {
        if let Some(base) = crate::rdict::streamers::db::DBSTREAMER.get(base_name, -1) {
            id = fold_num(id, base.chksum as i32);
        }
    }

    id
}

/// Compute the ROOT 6.32.24 `TStreamerInfo` checksum for `name` and its
/// streamer `elements`.
///
/// See the module documentation for the exact algorithm; this is the
/// streamer-element recomputation flavor of ROOT's `TStreamerInfo::GetCheckSum`
/// (the value stored in the file's `fCheckSum` when ROOT builds the streamer
/// from the class dictionary, and the value ROOT recomputes and compares
/// against when reading the file).
///
/// # Collection-proxy special case
///
/// For an STL container class written by oxyroot's writer (`vector<int32_t>`,
/// `vector<string>`, `vector<vector<int32_t>>`, ...), the checksum is the pure
/// rolling-hash fold of the ROOT-canonicalized class name (see
/// [`canonicalize_proxy_class_name`]): ROOT resolves the `<cstdint>` fixed-
/// width typedefs and spells nested template closers with the classic space
/// (`vector<vector<int> >`), and the proxy checksums ROOT computes are folds
/// of that exact spelling — measured with `TClass::GetCheckSum()` in the ROOT
/// 6.32.24 REPL: `vector<int>` (= `vector<int32_t>` canonicalized) = 9976712,
/// `vector<string>` = 269382332, `vector<vector<int> >` (=
/// `vector<vector<int32_t>>` canonicalized) = 3104527037. The single
/// `TStreamerSTL` element of a generated proxy StreamerInfo is not folded
/// (ROOT's proxy `TClass::GetCheckSum` skips bases and has no data members,
/// `core/meta/src/TClass.cxx:6613`), so the class name alone is the faithful
/// value. ROOT's `BuildCheck` returns early for STL collection classes without
/// comparing checksums (`io/io/src/TStreamerInfo.cxx:777`), so the value
/// written here is never mismatched on read-back.
pub(crate) fn compute_streamer_info_checksum(name: &str, elements: &[Streamer]) -> u32 {
    // Collection-proxy classes: fold of the ROOT-canonicalized class name
    // only (the single TStreamerSTL element is not folded by ROOT; see above).
    if is_stl_cont(name) {
        return fold_str(0, &canonicalize_proxy_class_name(name));
    }

    let mut id = 0u32;

    // 1. class name.
    id = fold_str(id, name);

    // 2. base classes: element name, then base class checksum when the base
    // class is known to the streamer database.
    for el in elements.iter().filter(|s| matches!(s, Streamer::Base(_))) {
        id = fold_base(id, el.name());
    }

    // 3. non-base elements, in element order.
    for el in elements.iter().filter(|s| !matches!(s, Streamer::Base(_))) {
        let element = el.element();

        if is_enum_element(element) {
            id = fold_num(id, 1);
        }

        id = fold_str(id, el.name());

        let type_name = normalize_type_name(&element.ename);
        id = fold_str(id, &type_name);

        let dim = element.arr_dim.max(0) as usize;
        for &max_idx in element.max_idx.iter().take(dim) {
            id = fold_num(id, max_idx);
        }

        id = fold_range_comment(id, element.title());
    }

    trace!(";compute_streamer_info_checksum.{:?}.chksum:{}", name, id);
    id
}

/// Compute and store the ROOT-faithful checksum of a freshly generated
/// `StreamerInfo` (see [`compute_streamer_info_checksum`]).
pub(crate) fn set_streamer_info_checksum(si: &mut StreamerInfo, name: &str) {
    si.chksum = compute_streamer_info_checksum(name, &si.elems.list);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rdict::streamers::streamer_types::{
        StreamerBase, StreamerBasicType, StreamerSTL, StreamerString,
    };
    use crate::rdict::{StreamerElement, StreamerInfo};
    use crate::rmeta::{ESTLType, Enum, EnumNamed};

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
                "vector<int32_t>" => make_streamer_for_marshaler_type::<Vec<i32>>(),
                "vector<string>" => make_streamer_for_marshaler_type::<Vec<String>>(),
                _ => make_streamer_for_marshaler_type::<Vec<Vec<i32>>>(),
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
}
