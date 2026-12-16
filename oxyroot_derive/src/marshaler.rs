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
//!   in-struct vector framing `WBuffer::write_stl_vec_*`), and — Lot 6a —
//!   nested custom struct fields: a plain path type implementing
//!   `oxyroot::Marshaler` with `MarshallerKind::Struct`, written as a
//!   `TStreamerObjectAny` element with the ROOT `WriteClassBuffer`
//!   per-entry framing (`WBuffer::write_struct_nested_member`),
//! * struct-level `#[oxyroot(class_name = "MyData")]` to override the ROOT
//!   class name (default: the struct ident),
//! * field-level `#[oxyroot(rename = "fB")]` to override the ROOT data-member
//!   name (default: the field ident).
//!
//! Everything else (nested `Vec<Vec<T>>` / `Vec<CustomStruct>`, `Option<T>`,
//! `Box<T>`, references, `[T; N]` arrays of non-primitives, enums, unions,
//! tuples, 2D arrays, generic types, unknown `#[oxyroot(...)]` keys) is
//! rejected with a clear `syn::Error` at compile time.

use darling::{ast, FromDeriveInput, FromField};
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

    Err(format!(
        "type `{s}` is not supported (#[derive(Marshaler)] supports only 1D \
         `Vec<T>` members with T a primitive (i8..u64, f32, f64, bool) or \
         `String`; nested `Vec<Vec<T>>`, `Vec<CustomStruct>`, `Option<T>` and \
         references are not allowed)"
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
    if let Type::Path(p) = ty {
        if p.qself.is_none()
            && !matches!(p.path.segments.last(), Some(seg) if seg.arguments != syn::PathArguments::None)
        {
            return Ok(Some(Ok(FieldKind::Nested(Box::new(ty.clone())))));
        }
    }

    // Array shapes: `[T; N]` (supported when T is a primitive and N a
    // positive literal), `[T]`, `[[T; N]; M]`, `[String; N]` and others
    // (rejected with a precise message).
    if let Some(rest) = s.strip_prefix('[') {
        if let Some(close) = rest.find(']') {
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
                return Ok(Some(Err(format!(
                    "array element type `{elem}` is not supported (#[derive(Marshaler)] \
                     supports only 1D fixed-size arrays `[T; N]` of primitives and `String` \
                     members; `[String; N]` arrays are not supported)"
                ))));
            }
            return Ok(Some(Err(format!(
                "type `{s}` is not supported (#[derive(Marshaler)] supports only 1D \
                 fixed-size arrays `[T; N]` of primitives and `String` members)"
            ))));
        }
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
            ))))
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
                    .into()
            }
        };

        match info {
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
                let s = type_to_string(&ty);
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
            }
        }
    }

    let expanded = quote! {
        impl oxyroot::Marshaler for #name {
            fn marshal(&self, w: &mut oxyroot::WBuffer) -> oxyroot::MarshallerResult<i64> {
                let beg = w.pos();
                #(#marshal_stmts)*
                Ok(w.pos() - beg)
            }

            fn kind() -> oxyroot::MarshallerKind {
                oxyroot::MarshallerKind::Struct {
                    fields: vec![
                        #(#field_descs),*
                    ],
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
