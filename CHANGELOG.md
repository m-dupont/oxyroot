# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-12-28

### Added

- **Parallel intra-branch reading (`parallel` feature, powered by `rayon`)**:
  - `Branch::as_par_iter`, `Branch::as_par_iter_range`, `Branch::as_par_batch_iter`, and `Branch::par_collect`.
- **High-throughput columnar & ranged reading APIs**:
  - `Branch::as_batch_iter` for batched fixed-size scalar/array reads.
  - `Branch::as_jagged_iter` for contiguous offset+values reads of `Vec<T>` branches.
  - `Branch::as_string_batch_iter` for contiguous offset+bytes reads of `String` branches.
  - `Branch::as_iter_range` for O(log B) basket-seeking entry range slicing.
- **Optional C codec feature flags**:
  - `lzma`, `lz4`, and `zstd` are now explicit default features; disabling default features (`default-features = false`) produces a 100 % pure-Rust build with no C toolchain required (supporting uncompressed and zlib-compressed `.root` files).
- **Fuzzing & security hardening**:
  - Standalone `cargo-fuzz` harness (`fuzz/`) covering decompression, `RBuffer` unmarshaling, and full `RootFile` / `ReaderTree` / `TH1D` iteration, with CI build and scheduled fuzz jobs.
  - Bounds and `try_reserve` guards in `Key::load`, `read_at_into`, and container unmarshalers (`Vec`, `HashSet`, `HashMap`) to prevent OOM/capacity-overflow panics on malformed inputs, backed by permanent regression tests.
- **Benchmarks**:
  - Host-agnostic remote Criterion runner (`just bench-remote`, `just bench-record`, `just bench-ab`, `just bench-wip`) and cross-engine benchmark harness (`just bench-compare`, `just bench-compare-record`) comparing `oxyroot` against ROOT, `uproot`, and `groot`.

### Changed

- **Breaking**: `Branch::as_iter` and related iterators yield `oxyroot::Result<T>` so I/O, decompression, and format errors propagate cleanly instead of panicking.
- **Breaking**: Oversized `oxyroot::Error` variant payloads are boxed to keep `Result<T>` compact.
- **Breaking**: `MarshallerKind::Unsupported` replaces internal `unimplemented!` fallbacks on unsupported marshaler/unmarshaler paths.
- **Performance**:
  - Eliminated double `read_at` and redundant basket buffer copies during reads.
  - Added fixed-size wire fast paths (`FixedSliceBasketIter`, `FlatChunks`) and allocation-free batched `TTree` writes.
  - Removed `Rc<RefCell>` channel overhead from `#[derive(WriteToTree)]` and pooled Zstd compression contexts.
  - Replaced `Vec::drain` front-shifts with `std::vec::IntoIter` in `ParFixedBatchIter`.
- **Code quality & derive macros**:
  - Hardened `oxyroot_derive` (`ReadFromTree`, `WriteToTree`, `Marshaler`) with structured `syn::Error` diagnostics, 0 `unimplemented!`/`unwrap` in production code, and 26 compile-fail UI tests.
  - Split large `rtree::branch` and `rtree::wbranch` modules into focused submodules.
  - Centralized workspace dependency versions in root `Cargo.toml`.

### Fixed

- Guarded `Key::load` negative `obj_len` and underflowing `n_bytes - key_len` arithmetic.
- Guarded negative/oversized element counts when unmarshaling `Vec<T>`, `HashSet<T>`, and `HashMap<K, V>`.
- Fixed `examples/open_large_file.rs` and `write_free_segments.rs` type inference under workspace feature unification.
- Fixed `just publish` crate publication order (`oxyroot_derive` before `oxyroot`).
