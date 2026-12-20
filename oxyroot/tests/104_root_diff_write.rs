//! Differential write suite: `.root` files written by `oxyroot` and verified by
//! **both** an `oxyroot` read-back and a generated ROOT 6.32.24 C++ macro.
//!
//! Every `verify.C` macro opens the file with `TFile::Open`, refuses a zombie
//! file, checks the entry count, loops over every entry calling
//! `tree->GetEntry(i)` (failing on `<= 0`) and compares every branch value.
//! Any mismatch calls `gSystem->Exit(1)`, so the Rust side catches it through
//! `output.status.success()`.
//!
//! # Temp directories
//!
//! Each test works in its own unique `/tmp/rust/root_diff_write/<pid>-<test_name>`
//! directory and removes it on completion, so parallel `cargo test` runs never
//! race and no stray files are left behind.
//!
//! # Supported write matrix
//!
//! `oxyroot`'s writer supports the scalar types `i8 i16 i32 i64 u8 u16 u32 u64
//! f32 f64 bool`, `String`, fixed arrays `[T; N]`, `Vec<T>` for numeric `T`
//! and `Vec<String>` / `Vec<bool>` (their `TStreamerSTL` metadata is generated
//! with the ROOT 6.32.24 ctype values: `fCtype = 61` (`kObject`) for
//! `vector<string>` and `fCtype = 18` (`kBool`) for `vector<bool>`).
//!
//! The write compression settings exercised below are `0` (raw), `101`
//! (zlib), `404` (LZ4), `505` (ZSTD) and `207` (LZMA).
//!
//! # Module layout
//!
//! The suite is split into focused modules under `oxyroot/tests/diff_write/`:
//!
//! * `common` — the shared harness (`CaseDir`, `run_verify_macro`,
//!   `verify_prelude` / `verify_footer`, the C++ snippet helpers);
//! * `primitives` — the `scalar_test!` matrix and the hand-written `bool`
//!   test;
//! * `stl` — `String` and `Vec<T>` branches;
//! * `compression` — cardinality / multi-basket flush across compressions;
//! * `basket_sizes` — configurable basket size & multi-basket differential;
//! * `derive_write` — the `#[derive(Marshaler)]` write tests, one submodule
//!   per LOT (gated behind `#[cfg(feature = "derive")]`);
//! * `tdd_red` — the TDD-Red fixtures and the remaining hand-written tests;
//! * `hygiene` — `no_stray_files_left`;
//! * `lot_7c3` — the Lot 7c-3 default-split + unsplit-fallback tests.

mod diff_write {
    #[cfg(test)]
    mod basket_sizes;
    pub(crate) mod common;
    #[cfg(test)]
    mod compression;
    #[cfg(feature = "derive")]
    #[path = "derive_write/mod.rs"]
    mod derive_write;
    #[cfg(test)]
    mod hygiene;
    #[cfg(test)]
    mod lot_7c3;
    #[cfg(test)]
    mod primitives;
    #[cfg(test)]
    mod stl;
    #[cfg(test)]
    mod tdd_red;
}
