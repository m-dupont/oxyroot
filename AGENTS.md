# AGENTS.md — oxyroot

## Project Overview
`oxyroot` is a Rust workspace (6 crates: `oxyroot`, `oxyroot_derive`, `oxyroot-ls`, `oxyroot-dump`, `oxyroot-genstreamers`, `test_suite`) for reading and writing CERN `.root` binary files (inspired by `groot` and `uproot`)[cite: 1, 2].

## Build, Lint & Test Commands
- Check all targets and features with warnings denied:
  `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets --all-features`
- Run unit tests:
  `cargo test -p oxyroot --lib`
- Run full workspace test suite (requires ROOT installed in the environment for ROOT-backed tests):
  `cargo test --workspace --all-features`
- Build CLI binaries:
  `cargo build --workspace --bin oxyroot-ls --bin oxyroot-dump`

## Conventions & Invariants
- **Workspace dependencies:** Put shared external dependencies in `[workspace.dependencies]` in the root `Cargo.toml` and reference them via `.workspace = true` in member manifests. Keep internal path dependencies (`oxyroot`, `oxyroot_derive`) intact for `cargo publish`[cite: 1].
- **Features:** Preserve both `derive` and `zlib-ng` features in `oxyroot/Cargo.toml` and ensure builds/tests cover `--all-features`[cite: 1].
- **Do not hand-edit generated files:** Never manually edit `oxyroot/src/rdict/streamers/streamers_db_generated.rs`[cite: 1, 2].
- **Temporary files:** Tests writing to `/tmp` must clean up any temporary directories they create before finishing.
- **No warning suppression or test weakening:** Do not add `#[allow(...)]` attributes, delete/weaken existing tests, or remove assertions just to make checks pass. Fix root causes or ask before relaxing scope.

## Scope Discipline
- Keep changes minimal and scoped to the requested task; do not refactor unrelated modules or alter public APIs unless explicitly requested.
