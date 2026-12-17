# Architecture & Testing

## Workspace Crates

| Crate | Purpose |
|---|---|
| `oxyroot` | Core library: `RootFile`, `RBuffer`/`WBuffer`, compression, `TTree`/`TBranch`, `TH1D`/`TAxis`, `TStreamerInfo` |
| `oxyroot_derive` | Proc-macros `#[derive(ReadFromTree, WriteToTree, Marshaler)]` |
| `oxyroot-ls` | CLI tool to inspect `.root` keys, `TTree` schemas, and `TH1D` summaries |
| `oxyroot-dump` | CLI tool to dump `TTree` branch entries |
| `oxyroot-genstreamers` | Code generator extracting ROOT `TStreamerInfo` metadata into `streamers_db_generated.rs` |
| `test_suite` | Integration tests using ROOT-generated C++ class fixtures |

## Binary Serialization Layer

- **`RBuffer` / `WBuffer`**: Big-endian ROOT byte-stream reader and writer handling `kByteCountMask` frames, class tags (`kNewClassTag` / `kClassMask` / `kMapOffset` references), and versioned headers.
- **`FACTORY` & `DBSTREAMER`**: Type-erased object factory (`FactoryItemRead`) for deserializing `TObject` subclasses by C++ class name, paired with `StreamerInfo` metadata written into the file footer on `RootFile::close`.
- **Histograms (`rhist`)**: `TH1D`, `H1`, and `TAxis` live in `oxyroot/src/rhist/`, with `TAttAxis`, `TObjString`, `ArrayD`, and `THashList` in `rbase`/`rcont` and histogram streamers in `oxyroot/src/rhist/streamers.rs`.

## Verification & Differential Testing

Every release and CI pipeline runs:

- Pure-Rust unit tests (`cargo test -p oxyroot --lib`) and doctests (`cargo test -p oxyroot --doc --all-features`)
- Format, `clippy -D warnings`, `RUSTFLAGS="-D warnings" cargo check`, and `RUSTDOCFLAGS="-D warnings" cargo doc`
- Differential read/write integration tests against real C++ ROOT builds (ROOT 6.26, 6.28, 6.30, 6.32, and 6.40), verifying byte-level and semantic round-trips in both directions (`ROOT -> oxyroot` and `oxyroot -> ROOT`) across all compression codecs.
- Differential read integration tests against **Geant4 11.5.0** (`carlomt/geant4:11.5.0`, [`oxyroot/tests/107_geant4_io.rs`](https://github.com/m-dupont/oxyroot/blob/master/oxyroot/tests/107_geant4_io.rs) and standalone C++ generators in [`oxyroot/tests/107_geant4_io/`](https://github.com/m-dupont/oxyroot/tree/master/oxyroot/tests/107_geant4_io)), covering column-wise & row-wise ntuples, `TH1D` histograms, and subdirectories.
