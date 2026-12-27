//! Compile-fail tests for `#[derive(WriteToTree)]`.

mod common;

const CASES: &[(&str, &str)] = &[
    (
        "write_to_tree_reject_enum",
        "enums are not supported by #[derive(WriteToTree)]",
    ),
    (
        "write_to_tree_reject_union",
        "unions are not supported by #[derive(WriteToTree)]",
    ),
    (
        "write_to_tree_reject_tuple",
        "tuple structs are not supported by #[derive(WriteToTree)]",
    ),
    (
        "write_to_tree_reject_unit",
        "unit structs are not supported by #[derive(WriteToTree)]",
    ),
    (
        "write_to_tree_reject_generic",
        "generic structs are not supported by #[derive(WriteToTree)]",
    ),
];

#[test]
fn write_to_tree_derive_rejects_unsupported_shapes() {
    common::run_compile_fail_cases(CASES);
}
