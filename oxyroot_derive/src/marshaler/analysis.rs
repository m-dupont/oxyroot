use quote::quote;
use syn::Type;

/// A supported field shape: a scalar primitive, a `String` member, a 1D
/// fixed-size array of a primitive, or a 1D `Vec<T>` collection. The
/// `&'static str` is the ROOT C++ type name recorded in
/// `TStreamerElement::fTypeName`.
pub(super) enum FieldKind {
    Scalar(&'static str),
    String,
    Array(&'static str, usize),
    /// 1D `Vec<T>` member: the field type (boxed to keep the enum small),
    /// from which the element type string is extracted (`Vec<i32>` -> `i32`)
    /// and validated against [`vec_element_info`].
    Vec(Box<Type>),
    /// Nested custom struct member (Lot 6a): the field type, a plain path
    /// whose type must implement `oxyroot::Marshaler` with
    /// `MarshallerKind::Struct` (checked by rustc at the use site). The
    /// generated code emits a `TStreamerObjectAny` streamer element and the
    /// ROOT `WriteClassBuffer` per-entry framing.
    Nested(Box<Type>),
    /// `[Inner; N]` fixed-size array of custom struct elements (Lot 6b):
    /// `Inner` must implement `oxyroot::Marshaler` with
    /// `MarshallerKind::Struct` (checked by rustc at the use site). The
    /// generated code emits an ARRAY `TStreamerObjectAny` element
    /// (`kOffsetL + kAny`), N consecutive ROOT `WriteClassBuffer`
    /// per-entry frames, and the nested type's own `TStreamerInfo` record.
    NestedArray(Box<Type>, usize),
    /// `Vec<Inner>` collection of custom struct elements (Lot 6b): `Inner`
    /// must implement `oxyroot::Marshaler` with `MarshallerKind::Struct`
    /// (checked by rustc at the use site). The generated code emits a
    /// `TStreamerSTL` element (`vector<Inner>`, `fCtype` = 61) and the
    /// object-wise per-element framing, plus the nested type's own
    /// `TStreamerInfo` record.
    VecNested(Box<Type>),
}

/// Map a supported primitive Rust type to its ROOT C++ type name.
///
/// The ROOT type names are the C++ type names ROOT writes in
/// `TStreamerElement::fTypeName` for a plain C++ struct of builtin members
/// (verified empirically against ROOT 6.40.06: `bool`, `int`, `float`,
/// `double`, `int8_t`, `uint16_t`, ...).
pub(super) fn primitive_info(ty: &Type) -> Option<&'static str> {
    let s = type_to_string(ty);
    match s.as_str() {
        "i8" => Some("int8_t"),
        "u8" => Some("uint8_t"),
        "i16" => Some("int16_t"),
        "u16" => Some("uint16_t"),
        "i32" => Some("int"),
        "u32" => Some("unsigned int"),
        "i64" => Some("int64_t"),
        "u64" => Some("uint64_t"),
        "f32" => Some("float"),
        "f64" => Some("double"),
        "bool" => Some("bool"),
        _ => None,
    }
}

pub(super) fn type_to_string(ty: &Type) -> String {
    quote!(#ty)
        .to_string()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("")
}

/// The last path segment of a type spelled as `a::b::C<...>`, or `None` for
/// anything that is not a plain path (references, arrays, tuples, ...).
pub(super) fn last_path_segment(s: &str) -> Option<&str> {
    let head = s.split('<').next()?;
    head.rsplit("::").next()
}

/// The canonical ROOT C++ element type name ROOT folds into the
/// `TStreamerInfo` checksum inside `vector<...>` for a supported `Vec<T>`
/// element type, as `(root_type, ctype, esize)` — exactly the
/// [`StructVecElement`](oxyroot::StructVecElement) metadata ROOT 6.40.06
/// writes for a `std::vector<T>` data member (verified empirically against
/// the ROOT-written `ProbeAll` probe struct on linuxx8664gcc: `int8_t` ->
/// `signed char` / ctype 1, `int16_t` -> `short` / 2, `int32_t` -> `int` /
/// 3, `int64_t` -> `long` / 4, `uint8_t` -> `unsigned char` / 11,
/// `uint16_t` -> `unsigned short` / 12, `uint32_t` -> `unsigned int` / 13,
/// `uint64_t` -> `unsigned long` / 14, `float` -> 5, `double` -> 8, `bool`
/// -> `vector<bool>` / 18, `string` -> `vector<string>` / kObject 61).
///
/// `Option::None` means the element type is not supported (nested
/// `Vec<Vec<T>>`, `Vec<CustomStruct>`, ...).
pub(super) fn vec_element_info(elem: &str) -> Option<(&'static str, i32, i32)> {
    match elem {
        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "f32" | "f64" | "bool"
        | "String" => {}
        _ => return None,
    }
    let root_type = match elem {
        "i8" => "signed char",
        "u8" => "unsigned char",
        "i16" => "short",
        "u16" => "unsigned short",
        "i32" => "int",
        "u32" => "unsigned int",
        "i64" => "long",
        "u64" => "unsigned long",
        "f32" => "float",
        "f64" => "double",
        "bool" => "bool",
        "String" => "string",
        _ => unreachable!("filtered above"),
    };
    let ctype = match elem {
        "i8" => 1,
        "u8" => 11,
        "i16" => 2,
        "u16" => 12,
        "i32" => 3,
        "u32" => 13,
        "i64" => 4,
        "u64" => 14,
        "f32" => 5,
        "f64" => 8,
        "bool" => 18,
        "String" => 61,
        _ => unreachable!("filtered above"),
    };
    // Element size in bytes (1 for `bool`: ROOT stores one byte per element
    // of a `vector<bool>`, NOT bit-packed).
    let esize = match elem {
        "i8" | "u8" | "bool" => 1,
        "i16" | "u16" => 2,
        "i32" | "u32" | "f32" => 4,
        "i64" | "u64" | "f64" => 8,
        "String" => 0,
        _ => unreachable!("filtered above"),
    };
    Some((root_type, ctype, esize))
}

/// Generate the `oxyroot::StructVecElement` value tokens for a supported
/// `Vec<T>` element type (`T` a primitive or `String`), carrying the exact
/// ROOT 6.40.06 `TStreamerSTL` metadata (canonical element type name folded
/// into the checksum, `fCtype`, element size in bytes).
pub(super) fn vec_meta_tokens(elem: &str) -> proc_macro2::TokenStream {
    let (root_type, ctype, esize) = vec_element_info(elem).expect("elem validated");
    let root_type = syn::LitStr::new(root_type, proc_macro2::Span::call_site());
    quote! {
        oxyroot::StructVecElement {
            root_type: #root_type,
            ctype: #ctype,
            esize: #esize,
            inner_class_name: None,
        }
    }
}

/// The plain path spelling of a custom struct type (`Inner` or
/// `a::b::Inner`), or `None` when the type is anything else (references,
/// arrays, tuples, `Option`/`Box`/`Vec` wrappers, ...).
///
/// This is the accept gate of Lot 6b: `Vec<Inner>` elements and `[Inner; N]`
/// element types must be plain paths implementing `oxyroot::Marshaler`
/// (checked by rustc at the use site through the `Marshaler` trait bound the
/// generated code puts on the element type).
pub(super) fn custom_struct_elem(ty: &Type) -> Option<Type> {
    if let Type::Path(p) = ty
        && p.qself.is_none()
        && !matches!(
            p.path.segments.last(),
            Some(seg) if seg.arguments != syn::PathArguments::None
        )
    {
        return Some(ty.clone());
    }
    None
}

/// The ROOT C++ element spelling of a custom struct element (Lot 6b): the
/// element's ROOT class name, resolved at runtime from
/// `<Inner as oxyroot::Marshaler>::class_name()` (honouring the nested
/// type's own `#[oxyroot(class_name = "...")]`). `vec_element_info` does not
/// cover custom structs, so this spelling is used for the `fTypeName` fold
/// of a `vector<Inner>` element.
pub(super) fn vec_meta_custom_tokens(inner: &Type) -> proc_macro2::TokenStream {
    quote! {
        oxyroot::StructVecElement {
            root_type: "",
            ctype: 61,
            esize: 24,
            inner_class_name: Some({
                let s = <#inner as oxyroot::Marshaler>::class_name();
                Box::leak(s.into_boxed_str())
            }),
        }
    }
}

/// The runtime resolution block of a nested struct descriptor: the nested
/// type's `MarshallerKind::Struct` field descriptors (or a tailored panic
/// when the type is not a struct), leaked once into `&'static` descriptors
/// (the `TStreamerInfo` records are generated once per branch, so the
/// one-time leak is bounded and intentional). Shared by the plain nested
/// field, the `[Inner; N]` array field and the `Vec<Inner>` field of Lot 6b.
pub(super) fn nested_info_tokens(ty: &Type, root_name: &str) -> proc_macro2::TokenStream {
    quote! {
        {
            let class_name: &'static str =
                Box::leak(<#ty as oxyroot::Marshaler>::class_name().into_boxed_str());
            let fields: &'static [oxyroot::StructField] = Box::leak(
                match <#ty as oxyroot::Marshaler>::kind() {
                    oxyroot::MarshallerKind::Struct { fields } => fields,
                    _ => panic!(
                        "field `{}`: nested type `{}` must be a struct \
                         (#[derive(Marshaler)] or a manual impl with \
                         MarshallerKind::Struct)",
                        #root_name,
                        <#ty as oxyroot::Marshaler>::class_name()
                    ),
                }
                .into_boxed_slice()
            );
            oxyroot::NestedStructInfo { class_name, fields }
        }
    }
}

/// Generate the `marshal` statement of a 1D `Vec<T>` field: the ROOT 6.40.06
/// in-struct vector framing (`WBuffer::write_stl_vec_{primitive,string}`),
/// NOT the standalone `Vec<T>::marshal` format (bare i32 count + elements,
/// no byte-count header, no version bytes).
pub(super) fn vec_write_stmt(ident: &syn::Ident, elem: &str) -> proc_macro2::TokenStream {
    let write_fn = match vec_write_fn_name(elem) {
        Some(name) => name,
        None => panic!("Vec field `{ident}` elem `{elem}` was validated by analyze_field_type"),
    };
    let write_fn = syn::Ident::new_raw(write_fn, ident.span());
    quote! {
        oxyroot::WBuffer::#write_fn(w, &self.#ident[..])?;
    }
}

/// The `WBuffer::write_stl_vec_*` helper name for a `Vec<T>` field element
/// type, or `None` for an unsupported element.
///
/// Signed and unsigned elements of the same width use helpers with the
/// identical framing (big-endian element bytes inside the masked
/// byte-count + `00 0A` + count block); only the element signature differs.
pub(super) fn vec_write_fn_name(elem: &str) -> Option<&'static str> {
    Some(match elem {
        "i8" => "write_stl_vec_i8",
        "u8" => "write_stl_vec_u8",
        "i16" => "write_stl_vec_i16",
        "u16" => "write_stl_vec_u16",
        "i32" => "write_stl_vec_i32",
        "u32" => "write_stl_vec_u32",
        "i64" => "write_stl_vec_i64",
        "u64" => "write_stl_vec_u64",
        "f32" => "write_stl_vec_f32",
        "f64" => "write_stl_vec_f64",
        "bool" => "write_stl_vec_bool",
        "String" => "write_stl_vec_string",
        _ => return None,
    })
}

/// Extract the element type string of a `Vec<...>` field type spelled as
/// `a::b::Vec<elem>` (e.g. `Vec<i32>` -> `i32`,
/// `std::vec::Vec<String>` -> `String`).
///
/// Returns `None` for a malformed name (no template argument, or an unclosed
/// argument list).
pub(super) fn vec_elem(s: &str) -> Option<&str> {
    let open = s.find('<')?;
    if !s.ends_with('>') {
        return None;
    }
    let elem = s[open + 1..s.len() - 1].trim();
    if elem.is_empty() {
        return None;
    }
    Some(elem)
}

/// Parse a `Vec<...>` / `std::vec::Vec<...>` field type.
///
/// Accepts exactly a 1D `Vec<T>` with `T` a supported primitive or
/// `String` (the `Vec` spelling may be plain, `std::vec::`- or
/// `::std::vec::`-qualified — [`type_to_string`] normalizes them all to the
/// last path segment `Vec`). Everything else is rejected with a tailored
/// message: nested `Vec<Vec<T>>`, `Vec<CustomStruct>`, `Vec<Option<T>>`,
/// `Vec<&[T]>`, ...
pub(super) fn parse_vec_field(ty: &Type) -> Result<FieldKind, String> {
    let s = type_to_string(ty);
    let elem = vec_elem(&s).ok_or_else(|| {
        format!("type `{s}` is not well-formed (unclosed template argument list)")
    })?;

    // `vec_element_info` only validates the element type here; the
    // `(root_type, ctype, esize)` metadata is re-derived from the element
    // ident in the code generator (`FieldKind::Vec`).
    if vec_element_info(elem).is_some() {
        return Ok(FieldKind::Vec(Box::new(ty.clone())));
    }

    // `Vec<Inner>` (Lot 6b): a plain path element is accepted as a custom
    // struct element — the `Marshaler` trait bound (checked by rustc at the
    // use site) rejects non-struct and non-`Marshaler` element types. The
    // element metadata (`vector<Inner>`, `fCtype` = 61) is generated by the
    // `FieldKind::VecNested` arm.
    let open = s
        .find('<')
        .expect("`vec_elem` succeeded, so the template argument is present");
    if let Ok(elem_ty) = syn::parse_str::<Type>(&s[open + 1..s.len() - 1])
        && custom_struct_elem(&elem_ty).is_some()
    {
        return Ok(FieldKind::VecNested(Box::new(elem_ty)));
    }

    Err(format!(
        "type `{s}` is not supported (#[derive(Marshaler)] supports only 1D \
         `Vec<T>` members with T a primitive (i8..u64, f32, f64, bool), \
         `String`, or a custom struct implementing `oxyroot::Marshaler`; \
         nested `Vec<Vec<T>>`, `Vec<Option<T>>` and references are not \
         allowed)"
    ))
}

/// Analyze a field type.
///
/// Returns:
/// * `Ok(Some(Ok(kind)))` for a supported shape,
/// * `Ok(Some(Err(msg)))` for a recognized-but-unsupported shape with a
///   tailored message,
/// * `Ok(None)` for any other (unsupported) type,
/// * `Err(msg)` for a malformed shape (unparseable array element, ...).
pub(super) fn analyze_field_type(ty: &Type) -> syn::Result<Option<Result<FieldKind, String>>> {
    if let Some(root_type) = primitive_info(ty) {
        return Ok(Some(Ok(FieldKind::Scalar(root_type))));
    }

    let s = type_to_string(ty);

    // String member: supported, written through the `TStreamerSTLstring`
    // framing (`WBuffer::write_stl_string_member`).
    if matches!(last_path_segment(&s), Some("String")) {
        return Ok(Some(Ok(FieldKind::String)));
    }

    // Nested custom struct member (Lot 6a): a plain path type (possibly
    // `::`-qualified, never a reference/array/tuple/template) is accepted
    // when it implements `oxyroot::Marshaler` (the trait bound is checked by
    // rustc at the use site, generated by the code generator). `String` and
    // every other shape (references, arrays, tuples, `Option`/`Box`/`Vec`
    // wrappers, ...) is rejected above or below with a tailored message.
    if let Type::Path(p) = ty
        && p.qself.is_none()
        && !matches!(p.path.segments.last(), Some(seg) if seg.arguments != syn::PathArguments::None)
    {
        return Ok(Some(Ok(FieldKind::Nested(Box::new(ty.clone())))));
    }

    // Array shapes: `[T; N]` (supported when T is a primitive and N a
    // positive literal), `[T]`, `[[T; N]; M]`, `[String; N]` and others
    // (rejected with a precise message).
    if let Some(rest) = s.strip_prefix('[')
        && let Some(close) = rest.find(']')
    {
        let inner = &rest[..close];
        if let Some((elem, len)) = inner.rsplit_once(';') {
            let elem = elem.trim();
            let len = len.trim();
            let elem_ty: Type = syn::parse_str(elem).map_err(|e| {
                syn::Error::new_spanned(
                    ty,
                    format!("cannot parse array element type `{elem}`: {e}"),
                )
            })?;
            if let Some(root_type) = primitive_info(&elem_ty) {
                return Ok(Some(match len.parse::<usize>() {
                    Ok(n) if n > 0 => Ok(FieldKind::Array(root_type, n)),
                    _ => Err(format!(
                        "array length `{len}` must be a positive integer literal"
                    )),
                }));
            }
            // `[Inner; N]` (Lot 6b): a plain path element is accepted as
            // a custom struct element — the `Marshaler` trait bound
            // (checked by rustc at the use site) rejects non-struct and
            // non-`Marshaler` element types. `String` (a standard library
            // type, never a `Marshaler` struct) is rejected explicitly
            // above with the tailored message, keeping `[String; N]`
            // unsupported. The streamer element is an ARRAY
            // `TStreamerObjectAny` (`kOffsetL + kAny`) and the per-entry
            // payload is N consecutive `WriteClassBuffer` frames.
            if last_path_segment(elem) != Some("String")
                && let Some(inner) = custom_struct_elem(&elem_ty)
            {
                return Ok(Some(match len.parse::<usize>() {
                    Ok(n) if n > 0 => Ok(FieldKind::NestedArray(Box::new(inner), n)),
                    _ => Err(format!(
                        "array length `{len}` must be a positive integer literal"
                    )),
                }));
            }
            return Ok(Some(Err(format!(
                "array element type `{elem}` is not supported (#[derive(Marshaler)] \
                 supports only 1D fixed-size arrays `[T; N]` of primitives, `String` \
                 members and custom structs implementing `oxyroot::Marshaler`; \
                 `[String; N]` arrays are not supported)"
            ))));
        }
        return Ok(Some(Err(format!(
            "type `{s}` is not supported (#[derive(Marshaler)] supports only 1D \
             fixed-size arrays `[T; N]` of primitives and `String` members)"
        ))));
    }

    // References: `&T`, `&'a mut T`, `&'a T`.
    if let Type::Reference(r) = ty {
        // `&str` gets a tailored hint: it is the shape users most often try
        // for a `std::string` member.
        let inner = type_to_string(&r.elem);
        if last_path_segment(&inner) == Some("str") {
            return Ok(Some(Err(format!(
                "type `{s}` is not supported (use `String` instead: &str and other \
                 references are not allowed in #[derive(Marshaler)] structs)"
            ))));
        }
        return Ok(Some(Err(format!(
            "type `{s}` is not supported (references are not allowed in \
             #[derive(Marshaler)] structs)"
        ))));
    }

    match last_path_segment(&s) {
        Some("str") => {
            return Ok(Some(Err(format!(
                "type `{s}` is not supported (use `String` instead: &str and other \
                 references are not allowed in #[derive(Marshaler)] structs)"
            ))));
        }
        Some("Vec") => {
            return Ok(Some(parse_vec_field(ty)));
        }
        _ => {}
    }

    // Anything else (enum, tuple, ... shapes that reached this point:
    // plain paths are accepted as nested struct fields above, every other
    // unsupported shape was rejected earlier).
    Ok(None)
}
