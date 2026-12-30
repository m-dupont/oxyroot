# AGENTS.md — oxyroot

## Project Overview
`oxyroot` is a Rust workspace (6 crates: `oxyroot`, `oxyroot_derive`, `oxyroot-ls`, `oxyroot-dump`, `oxyroot-genstreamers`, `test_suite`) for reading and writing CERN `.root` binary files (inspired by `groot` and `uproot`)[cite: 1, 2].

## Build, Lint & Test Commands
- Check formatting (no file modifications):
  `cargo fmt --all -- --check`
- Run Clippy on all targets and features with warnings denied:
  `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- Check all targets and features with warnings denied:
  `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets --all-features`
- Run unit tests:
  `cargo test -p oxyroot --lib`
- Run full workspace test suite (requires ROOT installed in the environment for ROOT-backed tests):
  `cargo test --workspace --all-features`
- Build CLI binaries:
  `cargo build --workspace --bin oxyroot-ls --bin oxyroot-dump`
- Build rustdoc with warnings denied:
  `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features`
- Run doctests:
  `cargo test -p oxyroot --doc --all-features`

## Conventions & Invariants
- **Workspace dependencies:** Put shared external dependencies in `[workspace.dependencies]` in the root `Cargo.toml` and reference them via `.workspace = true` in member manifests. Keep internal path dependencies (`oxyroot`, `oxyroot_derive`) intact for `cargo publish`[cite: 1].
- **Features:** Preserve both `derive` and `zlib-ng` features in `oxyroot/Cargo.toml` and ensure builds/tests cover `--all-features`[cite: 1].
- **Do not hand-edit generated files:** Never manually edit `oxyroot/src/rdict/streamers/streamers_db_generated.rs`[cite: 1, 2].
- **Temporary files:** Tests writing to `/tmp` must clean up any temporary directories they create before finishing.
- **Documentation:** Whenever adding or changing public APIs, supported ROOT types, compression modes, derive attributes, or CLI behavior, keep documentation synchronized across `readme.md` (support matrices), `oxyroot/src/lib.rs` and item/module rustdoc, `oxyroot/examples/`, and the mdBook user guide in `docs/src/`, and verify with `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features` and `cargo test -p oxyroot --doc --all-features`.
- **Visibility & public API documentation:** Default to private or `pub(crate)` for modules, types, traits, and functions. Expose an item as `pub` only when it is intentionally part of the public API (or `#[doc(hidden)] pub` strictly when required by `oxyroot_derive` or `fuzz/`). Every public item must have rustdoc with concrete examples; whenever a public API overlaps with another part of the API, document the concrete scenarios and trade-offs both in rustdoc and in the mdBook user guide (`docs/src/`).
- **Formatting:** Always run `cargo fmt --all -- --check` before committing any Rust change (fix diffs with `cargo fmt --all` first) so the CI `lint` stage never fails on formatting.
- **No warning suppression or test weakening:** Do not add `#[allow(...)]` attributes, delete/weaken existing tests, or remove assertions just to make checks pass. Fix root causes or ask before relaxing scope.
- **Fuzzing & crash regressions:** Every crash, panic, or OOM found by a `cargo-fuzz` target (such as the `Key::load` capacity overflow) must be frozen as a permanent unit regression test in `oxyroot/src/` so it runs under `cargo test` on stable and never regresses.
- **ROOT test macros (`.C`):** Never emit bare top-level function calls (e.g. `verify();`) outside a function body in generated ROOT `.C` macros. `root -l -b -q <name>.C` automatically invokes `void <name>()`; bare top-level calls are invalid C++ and fail under ROOT 6.28/6.30 Cling ("C++ requires a type specifier for all declarations") even when ROOT 6.32+ tolerates them.

## Scope Discipline
- Keep changes minimal and scoped to the requested task; do not refactor unrelated modules or alter public APIs unless explicitly requested.

## ROOT C++ Reference Source (Read-Only)
If available locally at `/home/mdupont/repos/roots/src/root-6.32.24`, use it as the authoritative reference for CERN ROOT binary format, serialization, compression, and streamer behavior.
- **Strictly read-only:** Never modify, format, or create files inside the ROOT source tree.
- **When to consult:** Before guessing any binary layout, version byte-count rule, compression header, or streamer convention, verify against the C++ implementation.
- **Key reference paths:**
  - `io/io/src/TBufferFile.cxx` — `ReadVersion`, `WriteVersion`, `CheckByteCount`, object/class serialization.
  - `io/io/src/TFile.cxx` & `io/io/src/TKey.cxx` — file header, `TDirectory`, `TKey` layout.
  - `io/io/src/TStreamerInfo.cxx` & `TStreamerElement.cxx` — streamer info metadata and schema evolution.
  - `core/zip/src/RZip.cxx` — `R__zip`, `R__unzip`, `R__unzip_header` (9-byte block headers, Zlib).
  - `core/lz4/src/ZipLZ4.cxx` & `core/lzma/src/ZipLZMA.cxx` — LZ4 (8-byte checksum prefix) and LZMA block framing.
  - `tree/tree/src/TTree.cxx`, `TBranch.cxx`, `TBranchElement.cxx`, `TBasket.cxx` — tree/branch/basket binary layout.