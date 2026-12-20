# Introduction

`oxyroot` is a pure-Rust library for reading and writing CERN [`.root`](https://root.cern/) binary files without requiring a C++ ROOT installation at runtime.

It draws inspiration from:

- **[groot](https://github.com/go-hep/hep/tree/main/groot)** (Go) for the `.root` binary format layer, `RBuffer`/`WBuffer`, `StreamerInfo`, and module organization.
- **[uproot5](https://github.com/scikit-hep/uproot5)** (Python) for iterator-oriented branch decoding and 0-based histogram accessors.

## What You Can Do Today

- **Read & write `TTree`s** using strongly typed Rust iterators, `#[derive(ReadFromTree, WriteToTree)]`, and `#[derive(Marshaler)]` for custom C++-style structs (`TBranchElement`, split columnar by default at `split_level = 99` or unsplit).
- **Read Geant4 (`G4AnalysisManager` / `g4tools`) `.root` files** directly — column-wise & row-wise ntuples, `TH1D` histograms, and subdirectories ([Reading Geant4 Files](geant4.md)).
- **Read & write `TH1D` histograms** with uniform or variable binning (`TAxis`), weighted errors (`sumw2`), alphanumeric bin labels, and underflow/overflow bins.
- **Read & write compressed payloads** across uncompressed (`0`), zlib (`1`/`101..=109`), LZMA (`201..=209`), LZ4 (`401..=409`), and ZSTD (`501..=509`).
- **Inspect files from the terminal** using `oxyroot-ls` and `oxyroot-dump`.

## Compatibility

`oxyroot` is tested differentially in CI against ROOT **6.26**, **6.28**, **6.30**, **6.32**, and **6.40**, as well as **Geant4 11.5.0**.
