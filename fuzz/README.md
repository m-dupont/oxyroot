# Fuzzing `oxyroot`

This standalone crate holds `cargo-fuzz` targets outside the main workspace so
stable builds are unaffected.

## Setup

```bash
cargo install cargo-fuzz
```

## Targets

- `decompress` — exercises `oxyroot::rcompress::decompress` with a bounded
  output buffer (up to 1 MiB).
- `open_and_iterate` — opens arbitrary bytes via `RootFile::from_bytes`, lists
  root keys, opens `TTree` objects, and iterates branches up to 1024 entries.

## Run

```bash
cargo +nightly fuzz run decompress -- -max_total_time=300
cargo +nightly fuzz run open_and_iterate -- -max_total_time=300
```
