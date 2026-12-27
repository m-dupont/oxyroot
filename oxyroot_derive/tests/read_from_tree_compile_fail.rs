//! Compile-fail tests for `#[derive(ReadFromTree)]`.

mod common;

const CASES: &[(&str, &str)] = &[
    (
        "read_from_tree_reject_enum",
        "enums are not supported by #[derive(ReadFromTree)]",
    ),
    (
        "read_from_tree_reject_union",
        "unions are not supported by #[derive(ReadFromTree)]",
    ),
    (
        "read_from_tree_reject_tuple",
        "tuple structs are not supported by #[derive(ReadFromTree)]",
    ),
    (
        "read_from_tree_reject_unit",
        "unit structs are not supported by #[derive(ReadFromTree)]",
    ),
    (
        "read_from_tree_reject_generic",
        "generic structs are not supported by #[derive(ReadFromTree)]",
    ),
    ("read_from_tree_reject_unknown_key", "Unknown field"),
    ("read_from_tree_reject_invalid_slicable", "invalid type"),
];

#[test]
fn read_from_tree_derive_rejects_unsupported_shapes() {
    common::run_compile_fail_cases(CASES);
}
