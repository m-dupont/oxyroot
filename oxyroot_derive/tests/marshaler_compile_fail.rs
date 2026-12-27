//! Compile-fail tests for `#[derive(Marshaler)]` (acceptance criterion 2).

mod common;

/// One fixture: file name and the diagnostic substring the macro must emit.
const CASES: &[(&str, &str)] = &[
    ("marshaler_reject_string", "use `String` instead"),
    ("marshaler_reject_vec", "supports only 1D `Vec<T>` members"),
    (
        "marshaler_reject_vec_nested",
        "supports only 1D `Vec<T>` members",
    ),
    (
        "marshaler_reject_vec_custom_struct",
        "the trait bound `Inner: Marshaler` is not satisfied",
    ),
    (
        "marshaler_reject_nested",
        "the trait bound `Inner: Marshaler` is not satisfied",
    ),
    (
        "marshaler_reject_array_elem_nested",
        "the trait bound `Inner: Marshaler` is not satisfied",
    ),
    ("marshaler_reject_enum", "enums are not supported"),
    ("marshaler_reject_tuple", "tuple structs are not supported"),
    ("marshaler_reject_unit", "unit structs are not supported"),
    (
        "marshaler_reject_generic",
        "generic structs are not supported",
    ),
    (
        "marshaler_reject_2d_array",
        "cannot parse array element type",
    ),
    ("marshaler_reject_reference", "references are not allowed"),
    ("marshaler_reject_unknown_key", "Unknown field"),
    (
        "marshaler_reject_array_elem",
        "array element type `String` is not supported",
    ),
];

#[test]
fn marshaler_derive_rejects_unsupported_shapes() {
    common::run_compile_fail_cases(CASES);
}
