//! Unit tests for `#[derive(Marshaler)]` generated code (acceptance
//! criterion 2): the derive must produce a `Marshaler` impl whose `kind()`
//! reports the exact field descriptors (ROOT type names, `array_len`,
//! `rename` handling), whose `class_name()` honours `#[oxyroot(class_name)]`,
//! and whose `marshal()` writes the raw fields in declaration order.
//!
//! Gated behind `#[cfg(feature = "derive")]` like the rest of the derive
//! surface.
//!
//! # Module layout
//!
//! The suite is split into focused modules under `oxyroot/tests/derive_marshaler/`:
//!
//! * `common` — the shared fixtures (`FlatAll`, `ManualMarshaler`);
//! * `primitives` — scalar/array field descriptors, `class_name()` handling
//!   and whole-struct `marshal()` byte-exactness;
//! * `strings` — `String` members (Lot 5b2): descriptors and STL framing;
//! * `vecs` — 1D `Vec<T>` members (Lot 5b3): descriptors and STL vector framing;
//! * `nested` — nested custom struct fields (Lot 6a) and nested
//!   collections (Lot 6b): class-buffer and STL nested framing;
//! * `marshal_field` — Lot 7a: per-field marshaling by declaration index;
//! * `marshal_field_path` — Lot 7c-1: recursive field addressing by a
//!   0-based declaration index path.

#![cfg(feature = "derive")]

mod derive_marshaler {
    pub(crate) mod common;
    #[cfg(test)]
    mod marshal_field;
    #[cfg(test)]
    mod marshal_field_path;
    #[cfg(test)]
    mod nested;
    #[cfg(test)]
    mod primitives;
    #[cfg(test)]
    mod strings;
    #[cfg(test)]
    mod vecs;
}
