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

mod analysis;
mod codegen;

pub(crate) use codegen::derive_marshaller;

use darling::{FromDeriveInput, FromField, ast};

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
