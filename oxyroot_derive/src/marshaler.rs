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
//!   `WBuffer::write_stl_string_member`), and 1D fixed-size arrays `[T; N]`
//!   of primitives,
//! * struct-level `#[oxyroot(class_name = "MyData")]` to override the ROOT
//!   class name (default: the struct ident),
//! * field-level `#[oxyroot(rename = "fB")]` to override the ROOT data-member
//!   name (default: the field ident).
//!
//! Everything else (Vec, nested structs, enums, unions, 2D arrays,
//! references, `[String; N]` arrays, unknown `#[oxyroot(...)]` keys) is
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

/// A supported field shape: a scalar primitive, a `String` member, or a 1D
/// fixed-size array of a primitive. The `&'static str` is the ROOT C++ type
/// name recorded in `TStreamerElement::fTypeName`.
enum FieldKind {
    Scalar(&'static str),
    String,
    Array(&'static str, usize),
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
            return Ok(Some(Err(format!(
                "type `{s}` is not supported (Vec fields are not supported yet by \
                 #[derive(Marshaler)])"
            ))))
        }
        _ => {}
    }

    // Anything else (nested struct, enum, tuple, generic, ...).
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
                         bool, String, and 1D fixed-size arrays [T; N] of those primitives)"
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
                    }
                });
                marshal_stmts.push(quote! {
                    for item in self.#ident.iter() {
                        oxyroot::Marshaler::marshal(item, w)?;
                    }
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
