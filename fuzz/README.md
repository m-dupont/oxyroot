# Fuzzing `oxyroot`

This standalone crate holds `cargo-fuzz` targets outside the main workspace so
stable builds are unaffected.

## Setup

```bash
cargo install cargo-fuzz
```

## Targets

- `decompress` — exercises `oxyroot::decompress` with a bounded output buffer
  (up to 1 MiB).
- `rbuffer_unmarshal` — exercises `RBuffer` decoding across `String`,
  `Vec<T>`, `Vec<Vec<i32>>`, `Slice<T>`, `HashMap`, `HashSet`, fixed arrays,
  and `TH1D`.
- `open_and_iterate` — opens arbitrary bytes via `RootFile::from_bytes`,
  walks subdirectories (`TDirectoryFile`, depth <= 4), reads `TH1D` histograms,
  and iterates `TTree` branches with `as_iter`, `as_batch_iter`,
  `as_jagged_iter`, `as_string_batch_iter`, `as_iter_range`, `as_par_iter`, and
  `as_par_batch_iter`.

## Run

```bash
cargo +nightly fuzz run decompress -- -max_total_time=180 -rss_limit_mb=4096
cargo +nightly fuzz run rbuffer_unmarshal -- -max_total_time=180 -rss_limit_mb=4096
cargo +nightly fuzz run open_and_iterate -- -max_total_time=180 -rss_limit_mb=4096
```

## Regression Policy

Every crash, panic, or OOM discovered by fuzzing must be frozen as a permanent
unit regression test inside `oxyroot/src/` so it runs under `cargo test` on
stable and never regresses.
