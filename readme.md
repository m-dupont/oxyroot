# oxyroot

[![Crates.io](https://img.shields.io/crates/v/oxyroot.svg)](https://crates.io/crates/oxyroot)
[![Documentation](https://docs.rs/oxyroot/badge.svg)](https://docs.rs/oxyroot)

A pure-Rust library for reading and writing CERN [`.root`](https://root.cern/) binary files (tested in CI against ROOT 6.26–6.40 and Geant4 11.5.0 `G4AnalysisManager` / `g4tools`).

Inspired by [groot](https://github.com/go-hep/hep/tree/main/groot) (Go) for the `.root` binary layer and [uproot](https://github.com/scikit-hep/uproot5) (Python) for the ergonomic branch/iterator and 0-based histogram interface.

---

## Support Matrices

### ROOT Objects

| ROOT Class | Read | Write | Notes |
|---|---|---|---|
| `TTree` / `TBranch` | Yes | Yes | Iterator-based branch reading/writing, multi-leaf / Geant4 row-wise ntuples, `ReadFromTree` / `WriteToTree` |
| `TBranchElement` (custom structs) | Custom parser | Yes | `#[derive(Marshaler)]` generates `TStreamerInfo` (including nested structs) |
| `TH1D` / `TAxis` | Yes | Yes | Uniform & variable bins, `sumw2`, labels, under/overflow; skips attached `TF1`/`TPaveStats` on read |
| `TMap`, `TObjString`, `TList`, `THashList` | Yes | Partial | `TObjString` & `THashList` read/write (axis labels); `TMap` read-only |
| Subdirectories (`TDirectoryFile`) | Yes | Yes | Hierarchical paths (`"a/b/obj"`), `file.dir(...)`, `file.mkdir(...)`, `WriterTree::write_in`/`write_at` |
| `TH1F`, `TH1I`, `TH2*`, `TH3*` | No | No | Planned |

### C++ ↔ Rust Type Mapping (Branches)

| C++ / ROOT Type | Read (`as_iter` / `ReadFromTree`) | Write (`new_branch` / `WriteToTree` / `Marshaler`) |
|---|---|---|
| `bool`, `char`..`Long64_t`, `UChar_t`..`ULong64_t`, `float`, `double` | `bool`, `i8`..`i64`, `u8`..`u64`, `f32`, `f64` | `bool`, `i8`..`i64`, `u8`..`u64`, `f32`, `f64` |
| `char*`, `TString`, `std::string` | `String` | `String` (`char*` top-level; `std::string` in `#[derive(Marshaler)]`) |
| `T[N]` | `[T; N]`, `SizedSlice<T>` | `[T; N]` |
| `T[N][M]` (N-D fixed array) | `[[T; M]; N]` (row-major) | — |
| `std::vector<T>` | `Vec<T>` | `Vec<T>` (including `Vec<String>` and `Vec<bool>`) |
| `T*` (variable-length C array) | `Slice<T>` | — |
| `std::set<T>`, `std::map<K, V>` | `HashSet<T>`, `HashMap<K, V>` | — |
| Custom struct (`splitlevel = 0`) | `Branch::get_basket(closure)` | `#[derive(Marshaler)]` via `WriterTree::new_branch_with_split(..., 0)` (incl. nested structs, `[Inner; N]`, `Vec<Inner>`) |
| Custom struct, split (columnar, `splitlevel >= 1`) | `tree.branch("child")` (per-field leaf branches) | `WriterTree::new_branch` (default `DEFAULT_SPLIT_LEVEL = 99` for a splittable struct, transparent unsplit fallback for the rest) or `WriterTree::new_branch_with_split` (primitives, `[T; N]`, `String`, 1D `Vec<T>`, nested custom structs incl. `[Inner; N]` arrays, `Vec<Inner>` split into `kSTLNode` + `kSTLMemberNode` at `splitlevel >= 2`) |

### Compression (`Compression` / `RootFile::set_compression`)

| `Compression` variant | ROOT `fCompress` | Read | Write |
|---|---|---|---|
| `Compression::None` | `0` (or `<= 0`) | Yes | Yes |
| `Compression::Zlib(1..=9)` *(default: `Zlib(1)`)* | `1`..=`9` / `101`..=`109` | Yes | Yes |
| `Compression::Lzma(1..=9)` | `201`..=`209` | Yes | Yes |
| `Compression::Lz4(1..=9)` | `401`..=`409` | Yes | Yes |
| `Compression::Zstd(1..=9)` | `501`..=`509` | Yes | Yes |

---

## Quick Start

### Read and write a `TTree`

```rust
use oxyroot::{Compression, RootFile, WriterTree};

// Write
let mut file = RootFile::create_with_compression("/tmp/simple.root", Compression::Zstd(5)).unwrap();
let mut tree = WriterTree::new("mytree");
tree.new_branch("it", 0..15_i32);
tree.write(&mut file).unwrap();
file.close().unwrap();

// Read
let mut file = RootFile::open("/tmp/simple.root").unwrap();
let tree = file.get_tree("mytree").unwrap();
let vals: Vec<i32> = tree
    .branch("it")
    .unwrap()
    .as_iter::<i32>()
    .unwrap()
    .collect::<oxyroot::Result<Vec<_>>>()
    .unwrap();
assert_eq!(vals.len(), 15);
```

Both `Branch::as_iter::<T>()` (checked type) and `Branch::as_iter_unchecked::<T>()` (unchecked type) are fallible by default and yield `Result<T>` per entry so basket I/O, decompression, and decode errors propagate instead of panicking:

```rust,no_run
# let tree: oxyroot::ReaderTree = todo!();
let mut values: Vec<oxyroot::Result<f64>> = Vec::new();
for result in tree.branch("pt").unwrap().as_iter::<f64>().unwrap() {
    values.push(result);
}
```

For selective and high-throughput columnar reading, `Branch` also provides:
- `Branch::as_iter_range::<T>(start..end)` to read and decompress only baskets overlapping the requested entry range.
- `Branch::as_batch_iter::<T>(batch_size)` for contiguous `Vec<T>` batches over fixed-wire-size scalars and `[T; N]` / N-D arrays.
- `Branch::as_jagged_iter::<T>(batch_size)` (`JaggedBatch<T>`) and `Branch::as_string_batch_iter(batch_size)` (`StringBatch`) for Arrow-compatible, zero-allocation-per-entry container batches.
- With `features = ["parallel"]`, `Branch::as_par_iter::<T>()`, `as_par_iter_range::<T>(start..end)`, `as_par_batch_iter::<T>(batch_size)`, and `par_collect::<T>()` for order-preserving intra-branch parallel reading via `rayon`.

### Read and write a `TH1D` histogram

```rust
use oxyroot::{RootFile, TH1D};

let mut file = RootFile::create("/tmp/hist.root").unwrap();
let mut h = TH1D::new("h1", "Gaussian;x;Events", 10, -5.0, 5.0);
h.fill(-1.2);
h.fill_weight(0.5, 2.5);
h.write(&mut file).unwrap();
file.close().unwrap();

let mut file = RootFile::open("/tmp/hist.root").unwrap();
let h = file.get_th1d("h1").unwrap();
println!("entries={}, mean={}, std_dev={}", h.entries(), h.mean(), h.std_dev());
```

### Derive macros (`features = ["derive"]`)

- `#[derive(ReadFromTree)]` / `#[derive(WriteToTree)]`: map multiple branches to/from a Rust struct.
- `#[derive(Marshaler)]`: serialize a Rust struct (including `String`, `[T; N]`, `Vec<T>`, nested structs) with `TStreamerInfo`. `WriterTree::new_branch` writes a splittable struct as a split columnar hierarchy at `DEFAULT_SPLIT_LEVEL` (`99`) and transparently falls back to a single unsplit `TBranchElement` for a struct carrying a field ROOT's split writer cannot represent; `new_branch_with_split(..., 0)` forces the unsplit layout.
- `WriterTree::new_branch_with_split`: write a custom struct (primitives, `[T; N]` arrays, `String`, 1D `Vec<T>` members, and nested custom structs including `[Inner; N]` fixed arrays) as a split (columnar) `TBranchElement` hierarchy — a parent branch plus one child branch and independent baskets per field — matching ROOT's own split output (verified against ROOT 6.32/6.40). Nested structs become `kObjectNode` branches whose sub-branches are fully split columns with dot-joined names.

See [`oxyroot/examples/derive_tree.rs`](oxyroot/examples/derive_tree.rs) and [`oxyroot/examples/custom_struct_marshaler.rs`](oxyroot/examples/custom_struct_marshaler.rs).

---

## Coming from ROOT (C++) or uproot5 (Python)?

| Task | ROOT (C++) | uproot5 (Python) | oxyroot (Rust) |
|---|---|---|---|
| Open file | `TFile::Open("f.root")` | `uproot.open("f.root")` | `RootFile::open("f.root")?` |
| Open from bytes / reader | `TMemFile` | `uproot.open(io.BytesIO(buf))` | `RootFile::from_bytes(buf)?` / `RootFile::from_reader(r)?` |
| Read `TTree` branch | `t->SetBranchAddress(...)` | `f["tree"]["x"].array()` | `tree.branch("x").unwrap().as_iter::<f64>()?` (yields `Result<f64>`) |
| Read `TH1D` | `f->Get<TH1D>("h")` | `f["h"]` | `file.get_th1d("h")?` or `file.get::<TH1D>("h")?` |
| Interior bins | `h->GetBinContent(1..=N)` (1-based) | `h.values()` (0-based) | `h.values()` / `h.bin_content(0..N)` (0-based) |
| Underflow / overflow | `GetBinContent(0)` / `GetBinContent(N+1)` | `h.values(flow=True)` | `h.underflow()` / `h.overflow()` / `h.values_with_flow()` |
| Write `TH1D` | `h->Write()` | `f["h"] = h` | `h.write(&mut file)?` or `file.put("h", &h)?` |

See the full side-by-side cookbook in [the User Guide](docs/src/from-root-and-uproot.md).

---

## Runnable Examples & Documentation

Run any example directly with Cargo:

```bash
cargo run -p oxyroot --all-features --example read_tree
cargo run -p oxyroot --all-features --example write_tree
cargo run -p oxyroot --all-features --example derive_tree
cargo run -p oxyroot --all-features --example custom_struct_marshaler
cargo run -p oxyroot --all-features --example histograms_th1d
```

- **Examples directory**: [`oxyroot/examples/`](oxyroot/examples/) (incl. [`split_struct_marshaler.rs`](oxyroot/examples/split_struct_marshaler.rs): split columnar writing of a flat custom struct)
- **Geant4 User Guide**: [Reading Geant4 Files](docs/src/geant4.md) (column-wise & row-wise ntuples, `TH1D`, subdirectories)
- **User Guide (mdBook)**: [m-dupont.github.io/oxyroot](https://m-dupont.github.io/oxyroot/) (source: [`docs/src/SUMMARY.md`](docs/src/SUMMARY.md))
- **API Reference**: [docs.rs/oxyroot](https://docs.rs/oxyroot)

---

## CLI tools

- [`oxyroot-ls`](oxyroot-ls/readme.md) ([crates.io](https://crates.io/crates/oxyroot-ls)): List keys, `TTree` branch schemas, and `TH1D` summaries in a `.root` file.
- [`oxyroot-dump`](oxyroot-dump/readme.md) ([crates.io](https://crates.io/crates/oxyroot-dump)): Dump the branch contents of `TTree`s in a `.root` file.

## Features

Enabled by default (C codec backends for full ROOT compression compatibility):

- `lzma`: LZMA compression/decompression via `liblzma`.
- `lz4`: LZ4 compression/decompression via `lz4` + `xxhash-rust`.
- `zstd`: Zstandard compression/decompression via `zstd`.

Optional features (off by default):

- `derive`: Enables `#[derive(ReadFromTree, WriteToTree, Marshaler)]`.
- `zlib-ng`: Uses the `zlib-ng` C backend for [`flate2`](https://crates.io/crates/flate2) instead of the default pure-Rust `miniz_oxide` backend.
- `parallel`: Enables intra-branch parallel basket reading and decoding via [`rayon`](https://crates.io/crates/rayon) (`as_par_iter`, `as_par_iter_range`, `as_par_batch_iter`, `par_collect`).

```toml
[dependencies]
oxyroot = { version = "0.3", features = ["derive", "zlib-ng", "parallel"] }
```

For a 100 % pure-Rust build with no C compiler required (uncompressed and zlib-compressed files):

```toml
[dependencies]
oxyroot = { version = "0.3", default-features = false }
```

## Benchmarks

`oxyroot` ships **two distinct benchmark suites**:

| Suite | Purpose | Code | Fixtures | Commands |
| --- | --- | --- | --- | --- |
| **Criterion (internal)** | Track `oxyroot` performance across commits & A/B test changes | `oxyroot/benches/{read,write}.rs` | Generated on the fly by `oxyroot` (32 KiB default baskets) | `just bench-local`, `just bench-wip`, `just bench-ab`, `just bench-remote` |
| **Cross-engine** | Compare `oxyroot` against ROOT, `uproot`, and `groot` on the same files | `benches/compare/run.py` | Generated once by ROOT C++ (large auto-sized baskets) | `just bench-compare` |

### 1. Criterion suite (internal tracking & A/B)

#### Local runs

```bash
cargo bench -p oxyroot --all-features           # full Criterion suite
just bench-quick read_primitives                # fast iteration (0.2s/0.5s/10 samples)
just bench-local                                # full local suite via just
```

#### Remote host runs (SSH)

To run reproducible benchmarks on a dedicated remote Linux machine without committing host-specific settings:

```bash
cp .env.example .env                            # edit OXYROOT_BENCH_SSH (gitignored)
```

Settings in `.env` (`OXYROOT_BENCH_SSH`, `OXYROOT_BENCH_HOST`, `OXYROOT_BENCH_GIT_REMOTE`, `OXYROOT_BENCH_REPO_URL`, `OXYROOT_BENCH_DIR`, `OXYROOT_BENCH_CORES`, `OXYROOT_BENCH_THISROOT`) can also be overridden via environment variables or CLI flags (`CLI > env > .env`).

- **Fast WIP check** (rsyncs local working tree, never modifies history):
  ```bash
  just bench-wip read_primitives/open_f64
  ```
- **Alternating A/B comparison** (compares `<base>` vs `HEAD` in the same SSH session, does not modify history; requires a clean working tree):
  ```bash
  just bench-ab HEAD~1 read_large 2             # compare previous commit vs HEAD (2 rounds)
  just bench-ab master read_primitives 2        # compare master vs current feature branch
  ```
- **Official recorded run** (requires a clean working tree; pushes `HEAD` to `refs/heads/_bench`, runs the full suite, appends a snapshot to `benches/history/<host>.jsonl`, and prints the comparison against the previous snapshot):
  ```bash
  just bench-remote "short-label"               # record & print report (uncommitted)
  just bench-record "short-label"               # record, print report, and commit history JSONL
  ```

#### Inspecting history

Only `just bench-remote`, `just bench-record`, and `python3 scripts/bench_track.py record` write to `benches/history/<host>.jsonl`:

```bash
just bench-list                                 # list snapshots in benches/history/<host>.jsonl
just bench-report -2 -1                         # compare the two latest snapshots
```

### 2. Cross-engine comparison (ROOT / uproot / groot)

Runs `oxyroot`, ROOT (`TTreeReader` + `RDataFrame`), `uproot`, and `groot` on shared ROOT-generated fixtures, checks numerical parity across all engines, and prints a Markdown summary table plus the delta against the last recorded snapshot in `benches/history/compare-<host>.jsonl`:

```bash
just bench-compare                              # run & print table + delta (does not record)
just bench-compare 1 7                          # custom warmup / measured runs
just bench-compare-record "short-label"         # run, print table + delta, and commit history JSONL
```

## See also

- [`root-io`](https://crates.io/crates/root-io)
