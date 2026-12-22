//! Rolling-hash computation of the ROOT 6.32.24 `TStreamerInfo` checksum
//! (see the parent module documentation for the exact algorithm).

use crate::rdict::{Streamer, StreamerElement, StreamerInfo};
use crate::root::traits::Named;
use log::trace;

/// Fold one byte into the rolling checksum: `id = id * 3 + c`.
///
/// Uses wrapping arithmetic so the modulo-2^32 wraparound of ROOT's C++
/// `UInt_t` arithmetic is reproduced exactly (and never panics, even in debug
/// builds where plain `*`/`+` would trap on overflow).
pub(super) fn fold(id: u32, c: u8) -> u32 {
    id.wrapping_mul(3).wrapping_add(c as u32)
}

/// Fold every byte of `s` into the rolling checksum.
pub(super) fn fold_str(id: u32, s: &str) -> u32 {
    s.bytes().fold(id, fold)
}

/// Fold a numeric value into the rolling checksum: `id = id * 3 + value`.
pub(super) fn fold_num(id: u32, v: i32) -> u32 {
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
pub(super) fn canonicalize_template_closers(name: &str) -> String {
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
pub(super) fn resolve_cstdint_typedefs(name: &str) -> String {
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
pub(super) fn canonicalize_proxy_class_name(name: &str) -> String {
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
            // `args.len() == kind + 1 == 2` here, so `last()` is always
            // present; still avoid a bare `unwrap()` (let-else keeps the
            // guard exhaustive without a panic path).
            let Some(last) = args.last() else {
                return name.to_string();
            };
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
                    if let Some((_, iv)) = split_template(inner)
                        && iv.len() == 2
                        && remove_std(&iv[0]) == remove_std(&args[0])
                        && remove_std(&iv[1]) == remove_std(&args[1])
                    {
                        args.pop();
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
pub(super) fn normalize_type_name(name: &str) -> String {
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
    if known && let Some(base) = crate::rdict::streamers::db::DBSTREAMER.get(base_name, -1) {
        id = fold_num(id, base.chksum as i32);
    }

    id
}

/// Compute the ROOT 6.32.24 `TStreamerInfo` checksum for `name` and its
/// streamer `elements`.
///
/// See the parent module documentation for the exact algorithm; this is the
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
