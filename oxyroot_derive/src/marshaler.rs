//! `#[derive(Marshaler)]` for flat custom structs (Lot 5b1 / 5b2).
//!
//! The derived `impl oxyroot::Marshaler` makes a struct writable as ONE
//! unsplit (`splitlevel = 0`) `TBranchElement` branch of a `TTree`, with a
//! generated ROOT-compliant `TStreamerInfo` (one `TStreamerBasicType` element
//! per primitive field, one `TStreamerSTLstring` element per `String` field,
//! `kOffsetL`-based `fType` for `[T; N]` array fields, `fClassVersion = 1`
//! and the exact ROOT `TClass::GetCheckSum` value).
//!
//! Supported shape:
//!
//! * named-field struct only (no tuple / unit / generic struct, no enum, no
//!   union),
//! * field types: the Rust primitives (`i8`..`u64`, `f32`, `f64`, `bool`),
//!   `String` (written through the `TStreamerSTLstring` framing
//!   `WBuffer::write_stl_string_member`), 1D fixed-size arrays `[T; N]` of
//!   primitives, 1D `Vec<T>` / `std::vec::Vec<T>` / `::std::vec::Vec<T>`
//!   collections (written as `TStreamerSTL` elements with the ROOT 6.40.06
//!   in-struct vector framing `WBuffer::write_stl_vec_*`), — Lot 6a —
//!   nested custom struct fields: a plain path type implementing
//!   `oxyroot::Marshaler` with `MarshallerKind::Struct`, written as a
//!   `TStreamerObjectAny` element with the ROOT `WriteClassBuffer`
//!   per-entry framing (`WBuffer::write_struct_nested_member`), and — Lot
//!   6b — `[Inner; N]` fixed arrays and `Vec<Inner>` vectors of custom
//!   structs (`Inner` implementing `oxyroot::Marshaler`), written through
//!   `WBuffer::write_struct_nested_array_member` (N consecutive
//!   per-entry frames, array `TStreamerObjectAny` element) and
//!   `WBuffer::write_struct_vec_nested_member` (object-wise per-element
//!   frames, `TStreamerSTL` `vector<Inner>` element),
//! * struct-level `#[oxyroot(class_name = "MyData")]` to override the ROOT
//!   class name (default: the struct ident),
//! * field-level `#[oxyroot(rename = "fB")]` to override the ROOT data-member
//!   name (default: the field ident).
//!
//! Everything else (nested `Vec<Vec<T>>`, `Option<T>`, `Box<T>`, references,
//! `[T; N]` arrays of `String` or of non-`Marshaler` types, `Vec<[T; N]>`,
//! enums, unions, tuples, 2D arrays, generic types, unknown
//! `#[oxyroot(...)]` keys) is rejected — either with a clear `syn::Error` at
//! compile time or, for a custom struct element type that does not implement
//! `oxyroot::Marshaler`, through the rustc `Marshaler` trait-bound error of
//! the generated code.

use darling::{FromDeriveInput, FromField, ast};
use quote::quote;
use syn::{Data, DeriveInput, Fields, Type};

/// Struct-level options: `#[oxyroot(class_name = "...")]`.
#[derive(FromDeriveInput, Debug)]
#[darling(attributes(oxyroot))]
struct StructOpts {
    class_name: Option<String>,
    data: ast::Data<(), FieldOpts>,
}

/// Field-level options: `#[oxyroot(rename = "...")]`.
#[derive(FromField, Default, Debug, Clone)]
#[darling(default, attributes(oxyroot))]
struct FieldOpts {
    rename: Option<String>,
}

/// A supported field shape: a scalar primitive, a `String` member, a 1D
/// fixed-size array of a primitive, or a 1D `Vec<T>` collection. The
/// `&'static str` is the ROOT C++ type name recorded in
/// `TStreamerElement::fTypeName`.
enum FieldKind {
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
fn primitive_info(ty: &Type) -> Option<&'static str> {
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

fn type_to_string(ty: &Type) -> String {
    quote!(#ty)
        .to_string()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("")
}

/// The last path segment of a type spelled as `a::b::C<...>`, or `None` for
/// anything that is not a plain path (references, arrays, tuples, ...).
fn last_path_segment(s: &str) -> Option<&str> {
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
fn vec_element_info(elem: &str) -> Option<(&'static str, i32, i32)> {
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
fn vec_meta_tokens(elem: &str) -> proc_macro2::TokenStream {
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
fn custom_struct_elem(ty: &Type) -> Option<Type> {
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
fn vec_meta_custom_tokens(inner: &Type) -> proc_macro2::TokenStream {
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
fn nested_info_tokens(ty: &Type, root_name: &str) -> proc_macro2::TokenStream {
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
fn vec_write_stmt(ident: &syn::Ident, elem: &str) -> proc_macro2::TokenStream {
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
fn vec_write_fn_name(elem: &str) -> Option<&'static str> {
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
fn vec_elem(s: &str) -> Option<&str> {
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
fn parse_vec_field(ty: &Type) -> Result<FieldKind, String> {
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
fn analyze_field_type(ty: &Type) -> syn::Result<Option<Result<FieldKind, String>>> {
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

/// Generate the `#[derive(Marshaler)]` impl for a flat struct.
pub(crate) fn derive_marshaller(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    let opts = match StructOpts::from_derive_input(&input) {
        Ok(o) => o,
        Err(e) => return syn::Error::from(e).to_compile_error().into(),
    };

    let name = &input.ident;

    if !input.generics.params.is_empty() {
        return syn::Error::new_spanned(
            &input.generics,
            "generic structs are not supported by #[derive(Marshaler)]",
        )
        .to_compile_error()
        .into();
    }

    // darling rejects unions at parse time (`Data::try_from` errors with
    // "Unions are not supported"), so `opts.data` is either a struct or an
    // enum here. The `FieldOpts` carry the parsed `#[oxyroot(...)]` options;
    // the original `syn::Field`s (from `input.data`) carry the type and the
    // spans, so iterate the original fields in parallel.
    let field_opts: Vec<FieldOpts> = match &opts.data {
        ast::Data::Struct(s) => {
            if s.is_tuple() {
                return syn::Error::new_spanned(
                    &input,
                    "tuple structs are not supported by #[derive(Marshaler)]",
                )
                .to_compile_error()
                .into();
            }
            if s.is_unit() {
                return syn::Error::new_spanned(
                    &input,
                    "unit structs are not supported by #[derive(Marshaler)]",
                )
                .to_compile_error()
                .into();
            }
            s.fields.to_vec()
        }
        ast::Data::Enum(_) => {
            return syn::Error::new_spanned(
                &input,
                "enums are not supported by #[derive(Marshaler)]",
            )
            .to_compile_error()
            .into();
        }
    };

    let syn_fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(named) => named.named.clone(),
            _ => {
                return syn::Error::new_spanned(
                    &input,
                    "tuple structs are not supported by #[derive(Marshaler)]",
                )
                .to_compile_error()
                .into();
            }
        },
        _ => {
            return syn::Error::new_spanned(
                &input,
                "enums and unions are not supported by #[derive(Marshaler)]",
            )
            .to_compile_error()
            .into();
        }
    };

    let class_name = opts.class_name.clone().unwrap_or_else(|| name.to_string());

    let mut field_descs = Vec::new();
    let mut marshal_stmts = Vec::new();
    // One `match` arm per field for the generated `marshal_field` (Lot 7a
    // split writing): each arm reuses the EXACT per-field `marshal_stmts`
    // generated for `marshal`, so concatenating `marshal_field(0..N)` is
    // byte-identical to `marshal`.
    let mut marshal_field_arms = Vec::new();
    // One `match` arm per NESTED struct field for the generated
    // `marshal_field_path` (Lot 7c-1 recursive split writing): a deeper path
    // `[idx, rest @ ..]` dispatches recursively into the nested struct field
    // at declaration index `idx`, calling its own generated
    // `marshal_field_path` with the remaining path. The single-element
    // `[index]` arm is emitted FIRST in the generated match (see below), so a
    // 1-element path `&[idx]` marshals an unsplit nested-struct leaf through
    // `marshal_field` and `rest` is guaranteed non-empty here.
    let mut marshal_field_path_arms = Vec::new();
    // One `match` arm per `Vec<Inner>` field for the generated
    // `marshal_vec_len` (Lot 7c-2 split `Vec<Inner>` writing): the `kSTLNode`
    // column payload is the bare big-endian `i32` element count of the
    // field. Emitted FIRST, before the recursive nested-struct arms, so a
    // 1-element path `&[idx]` addresses the `Vec<Inner>` field itself.
    let mut marshal_vec_len_arms = Vec::new();
    // One `match` arm per `Vec<Inner>` field for the generated
    // `marshal_vec_element_field` (Lot 7c-2): a 1-element path delegates the
    // column to the ELEMENT type's own generated `marshal_slice_field`.
    let mut marshal_vec_elem_arms = Vec::new();
    // One `match` arm per splittable element field for the generated
    // `marshal_slice_field` (Lot 7c-2): the columnar payload of one `Inner`
    // field across a whole entry's vector. Only primitive scalars,
    // `[T; N]` of primitives and `String` fields are splittable; every other
    // kind falls through to the `Err` catch-all.
    let mut marshal_slice_field_arms = Vec::new();

    for (field, fo) in syn_fields.iter().zip(field_opts.iter()) {
        let ident = field.ident.as_ref().expect("named field").clone();
        let root_name = fo.rename.clone().unwrap_or_else(|| ident.to_string());

        let info = match analyze_field_type(&field.ty) {
            Ok(Some(Ok(k))) => k,
            Ok(Some(Err(msg))) => {
                return syn::Error::new_spanned(field, msg)
                    .to_compile_error()
                    .into();
            }
            Ok(None) => {
                return syn::Error::new_spanned(
                    field,
                    format!(
                        "field `{ident}` has a type that is not supported by \
                         #[derive(Marshaler)] (supported: primitives i8..u64, f32, f64, \
                         bool, String, 1D fixed-size arrays [T; N] of those primitives, \
                         1D Vec<T> of those primitives or String, and nested custom \
                         struct fields whose type implements oxyroot::Marshaler)"
                    ),
                )
                .to_compile_error()
                .into();
            }
            Err(msg) => {
                return syn::Error::new_spanned(field, msg)
                    .to_compile_error()
                    .into();
            }
        };

        match &info {
            FieldKind::Scalar(root_type) => {
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: #root_type,
                        array_len: None,
                        vec: None,
                        nested: None,
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::Marshaler::marshal(&self.#ident, w)?;
                });
            }
            FieldKind::String => {
                // `std::string` member: the TStreamerSTLstring framing
                // (`WBuffer::write_stl_string_member`), not the standalone
                // `TLeafC` format produced by `String::marshal`.
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "string",
                        array_len: None,
                        vec: None,
                        nested: None,
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_stl_string_member(w, &self.#ident)?;
                });
            }
            FieldKind::Array(root_type, n) => {
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: #root_type,
                        array_len: Some(#n),
                        vec: None,
                        nested: None,
                    }
                });
                marshal_stmts.push(quote! {
                    for item in self.#ident.iter() {
                        oxyroot::Marshaler::marshal(item, w)?;
                    }
                });
            }
            FieldKind::Vec(ty) => {
                // 1D `Vec<T>` member: the ROOT 6.40.06 in-struct vector
                // framing (`WBuffer::write_stl_vec_*`), NOT the standalone
                // `Vec<T>::marshal` format (bare i32 count + elements).
                let s = type_to_string(ty);
                let elem = vec_elem(&s).expect("elem validated by analyze_field_type");
                let vec_meta = vec_meta_tokens(elem);
                // `root_type` is unused for a Vec field (the streamer
                // element is a `TStreamerSTL` whose `fTypeName` is built
                // from the `vec` metadata as `vector<{root_type}>`), but
                // `StructField` requires it: the canonical element spelling
                // keeps the descriptor self-describing.
                let root_type = vec_element_info(elem)
                    .map(|(root_type, _, _)| root_type)
                    .expect("elem validated by analyze_field_type");
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: #root_type,
                        array_len: None,
                        vec: Some(#vec_meta),
                        nested: None,
                    }
                });
                marshal_stmts.push(vec_write_stmt(&ident, elem));
            }
            FieldKind::Nested(ty) => {
                // Nested custom struct member (Lot 6a): the ROOT class name
                // and the field descriptors of the nested type are resolved
                // from its `Marshaler` impl at runtime and leaked once into
                // `&'static` descriptors (the `TStreamerInfo` records are
                // generated once per branch, so the one-time leak is
                // bounded and intentional). The per-entry payload uses the
                // ROOT `WriteClassBuffer` framing (`WBuffer::
                // write_struct_nested_member`), NOT the bare member
                // sequence of a top-level struct entry.
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "",
                        array_len: None,
                        vec: None,
                        nested: Some({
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
                        }),
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_struct_nested_member(w, &self.#ident)?;
                });
                // Recursive split-writing arm (Lot 7c-1): a deeper path
                // `[idx, rest @ ..]` dispatches into the nested struct field
                // and calls ITS generated `marshal_field_path` with `rest`.
                let field_idx = marshal_field_arms.len();
                marshal_field_path_arms.push(quote! {
                    [#field_idx, rest @ ..] => {
                        oxyroot::Marshaler::marshal_field_path(&self.#ident, rest, w)
                    }
                });
            }
            FieldKind::NestedArray(ty, n) => {
                // `[Inner; N]` field (Lot 6b): one ARRAY `TStreamerObjectAny`
                // streamer element (`fType` = `kOffsetL + kAny` = 82,
                // `fArrayLength = N`, `fSize = N * sizeof(Inner)`) and N
                // consecutive ROOT `WriteClassBuffer` per-entry frames
                // (`WBuffer::write_struct_nested_array_member`), with no
                // outer array frame. The nested type's ROOT class name is
                // resolved at runtime (honouring `#[oxyroot(class_name)]`)
                // and the field descriptors are leaked once into `&'static`
                // descriptors (bounded, intentional one-time leak: the
                // `TStreamerInfo` records are generated once per branch).
                let nested = nested_info_tokens(ty, &root_name);
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "",
                        array_len: Some(#n),
                        vec: None,
                        nested: Some(#nested),
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_struct_nested_array_member(w, &self.#ident[..])?;
                });
            }
            FieldKind::VecNested(ty) => {
                // `Vec<Inner>` field (Lot 6b): one `TStreamerSTL` streamer
                // element (`vector<Inner>`, `fCtype` = 61 `kObject`, ROOT
                // title `" (Inner)"`) and the object-wise per-element
                // framing (`WBuffer::write_struct_vec_nested_member`): each
                // element is a full `[masked u32 count][i16 class version]
                // [member sequence]` frame. The field carries BOTH `vec` and
                // `nested` descriptors (the streamer builder dispatches on
                // the triple explicitly, the `vec` arm wins), so the nested
                // type's own `TStreamerInfo` record is registered too. The
                // ROOT class name is resolved at runtime (honouring
                // `#[oxyroot(class_name)]`) and the descriptors are leaked
                // once into `&'static` (bounded, intentional one-time leak).
                let vec_meta = vec_meta_custom_tokens(ty);
                let nested = nested_info_tokens(ty, &root_name);
                field_descs.push(quote! {
                    oxyroot::StructField {
                        name: #root_name,
                        root_type: "",
                        array_len: None,
                        vec: Some(#vec_meta),
                        nested: Some(#nested),
                    }
                });
                marshal_stmts.push(quote! {
                    oxyroot::WBuffer::write_struct_vec_nested_member(w, &self.#ident[..])?;
                });
            }
        }

        // `marshal_field` arm (Lot 7a): the SAME per-field statements as the
        // `marshal` body, wrapped in a byte-count bracket. Taken from the
        // field's own statement (the last element pushed above), NOT from the
        // accumulated `marshal_stmts` (which include every earlier field).
        let idx = marshal_field_arms.len();
        let field_stmt = marshal_stmts.last().expect("field stmt pushed").clone();
        marshal_field_arms.push(quote! {
            #idx => {
                let beg = w.pos();
                #field_stmt
                Ok(w.pos() - beg)
            }
        });

        let is_nested_field = matches!(info, FieldKind::Nested(_));
        // Lot 7c-2 split `Vec<Inner>` arms.
        //
        // `marshal_vec_len` / `marshal_vec_element_field` arms: ONLY this
        // struct's own `Vec<Inner>` field contributes a 1-element path arm
        // (`[#idx]`), and every nested struct field contributes a recursive
        // `[idx, rest @ ..]` arm. The single-element arms are emitted FIRST
        // in the generated match, so a deeper path always lands on a
        // recursive arm and `rest` is guaranteed non-empty.
        //
        // `marshal_slice_field` arms: ONLY the element-field kinds ROOT can
        // split inside a `kSTLMemberNode` column contribute an arm — a
        // primitive scalar, a `[T; N]` of primitives and a `String`. A
        // nested struct, `[Inner; N]` or `Vec<T>` element field is NOT
        // splittable (ROOT writes such an element as an opaque object), so it
        // falls through to the `Err` catch-all below rather than emitting
        // unverified wire bytes.
        if let FieldKind::VecNested(inner_ty) = &info {
            let field_idx = idx;
            marshal_vec_len_arms.push(quote! {
                [#field_idx] => {
                    let (count, written) = w.write_stl_vec_len(self.#ident.len())?;
                    Ok((count, written))
                }
            });
            marshal_vec_elem_arms.push(quote! {
                [#field_idx] => {
                    <#inner_ty as oxyroot::Marshaler>::marshal_slice_field(
                        &self.#ident,
                        elem_idx,
                        w,
                    )
                }
            });
        }
        if is_nested_field {
            let field_idx = idx;
            marshal_vec_len_arms.push(quote! {
                [#field_idx, rest @ ..] => {
                    oxyroot::Marshaler::marshal_vec_len(&self.#ident, rest, w)
                }
            });
            marshal_vec_elem_arms.push(quote! {
                [#field_idx, rest @ ..] => {
                    oxyroot::Marshaler::marshal_vec_element_field(&self.#ident, rest, elem_idx, w)
                }
            });
        }
        match &info {
            // A primitive scalar column: `n` concatenated big-endian values,
            // and ZERO bytes when the vector is empty (ROOT writes no header
            // for a primitive `kSTLMemberNode` column). `slice` holds the
            // `Inner` elements, so field `#field_idx` of each element is
            // marshaled through the element's own `marshal_field`.
            FieldKind::Scalar(_) => {
                let field_idx = idx;
                marshal_slice_field_arms.push(quote! {
                    #field_idx => {
                        let mut total: i64 = 0;
                        for item in slice {
                            total += oxyroot::Marshaler::marshal_field(
                                item,
                                #field_idx,
                                w,
                            )?;
                        }
                        Ok(total)
                    }
                });
            }
            // A `[T; N]` of primitives column: `n` concatenated `N`-element
            // blocks, ZERO bytes when empty (same rule as a scalar column).
            // The element's `marshal_field(#field_idx)` already writes the
            // whole fixed-size array, so the column is its concatenation.
            FieldKind::Array(_, _) => {
                let field_idx = idx;
                marshal_slice_field_arms.push(quote! {
                    #field_idx => {
                        let mut total: i64 = 0;
                        for item in slice {
                            total += oxyroot::Marshaler::marshal_field(
                                item,
                                #field_idx,
                                w,
                            )?;
                        }
                        Ok(total)
                    }
                });
            }
            // A `String` column: ONE `TStreamerSTLstring` header for the
            // whole column plus `n` bare `TString`s, ALWAYS written (even for
            // an empty vector), because ROOT's read path unconditionally
            // reads the header for the column.
            FieldKind::String => {
                let field_idx = idx;
                marshal_slice_field_arms.push(quote! {
                    #field_idx => {
                        w.write_stl_member_strings(
                            slice.iter().map(|item| item.#ident.as_str()),
                        )
                    }
                });
            }
            _ => {}
        }
    }

    let n_fields = marshal_field_arms.len();

    let expanded = quote! {
        impl oxyroot::Marshaler for #name {
            fn marshal(&self, w: &mut oxyroot::WBuffer) -> oxyroot::MarshallerResult<i64> {
                let beg = w.pos();
                #(#marshal_stmts)*
                Ok(w.pos() - beg)
            }

            fn marshal_field(
                &self,
                index: usize,
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match index {
                    #(#marshal_field_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{} has no field #{} (only {} fields)",
                        #class_name,
                        index,
                        #n_fields
                    ))),
                }
            }

            fn marshal_field_path(
                &self,
                path: &[usize],
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match path {
                    // Single-element path FIRST (Lot 7c-1): marshals ANY
                    // field — including an unsplit nested-struct leaf — via
                    // the per-field `marshal_field`, and guarantees `rest`
                    // is non-empty for the recursive arms below.
                    [index] => self.marshal_field(*index, w),
                    #(#marshal_field_path_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: unsupported field path {:?} \
                         (nested field paths must descend through a nested \
                         struct field)",
                        #class_name,
                        path
                    ))),
                }
            }

            fn kind() -> oxyroot::MarshallerKind {
                oxyroot::MarshallerKind::Struct {
                    fields: vec![
                        #(#field_descs),*
                    ],
                }
            }

            /// Lot 7c-2: the `kSTLNode` element-count column of a split
            /// `Vec<Inner>` field, addressed by a 0-based declaration index
            /// path. A single-element path writes this struct's own
            /// `Vec<Inner>` field count; a deeper path descends recursively
            /// into a nested struct field (the single-element arms are matched
            /// FIRST, so `rest` is non-empty for every deeper arm).
            fn marshal_vec_len(
                &self,
                path: &[usize],
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<(usize, i64)> {
                match path {
                    #(#marshal_vec_len_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: unsupported split Vec<Inner> length path {:?} \
                         (paths must address a `Vec<Inner>` field, at top level or \
                         through a nested struct field)",
                        #class_name,
                        path
                    ))),
                }
            }

            /// Lot 7c-2: one columnar `kSTLMemberNode` field of a split
            /// `Vec<Inner>`. `vec_path` addresses the `Vec<Inner>` field (with
            /// the same recursion rules as
            /// [`marshal_vec_len`](oxyroot::Marshaler::marshal_vec_len)) and
            /// `elem_idx` is the 0-based declaration index of the ELEMENT
            /// field whose column is written; a single-element path delegates
            /// to the element type's `marshal_slice_field`.
            fn marshal_vec_element_field(
                &self,
                vec_path: &[usize],
                elem_idx: usize,
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match vec_path {
                    #(#marshal_vec_elem_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: unsupported split Vec<Inner> element path \
                         {:?}[{}] (paths must address a `Vec<Inner>` field, at \
                         top level or through a nested struct field)",
                        #class_name,
                        vec_path,
                        elem_idx
                    ))),
                }
            }

            /// Lot 7c-2: the `kSTLMemberNode` column of ONE element field of
            /// this element type, across a whole entry's vector. Only the
            /// kinds ROOT splits inside a member node contribute an arm —
            /// primitive scalars and `[T; N]` of primitives write their
            /// concatenated values (ZERO bytes for an empty vector), and
            /// `String` writes one `TStreamerSTLstring` header plus the
            /// `n` bare `TString`s (always, even for an empty vector). Any
            /// other element field kind (nested struct, `[Inner; N]`,
            /// `Vec<T>`) is rejected rather than emitting unverified bytes.
            fn marshal_slice_field(
                slice: &[Self],
                field_idx: usize,
                w: &mut oxyroot::WBuffer,
            ) -> oxyroot::MarshallerResult<i64> {
                match field_idx {
                    #(#marshal_slice_field_arms,)*
                    _ => Err(oxyroot::MarshallerError::Misc(format!(
                        "{}: field #{} is not splittable as a `kSTLMemberNode` \
                         column (only primitive scalars, `[T; N]` of primitives and \
                         `String` element fields are supported)",
                        #class_name,
                        field_idx
                    ))),
                }
            }

            fn class_name() -> String {
                #class_name.to_string()
            }

            fn root_code() -> String {
                #class_name.to_string()
            }
        }
    };

    expanded.into()
}
