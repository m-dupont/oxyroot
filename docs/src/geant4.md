# Reading Geant4 Files

Geant4's `G4AnalysisManager` (backed by `g4tools` / `tools::wroot`) writes CERN `.root` binary files directly without requiring a C++ ROOT installation. `oxyroot` reads these files natively and is tested differentially in CI against **Geant4 11.5.0** (`carlomt/geant4:11.5.0`).

## Compatibility Matrix

| Geant4 Output (`G4AnalysisManager`) | Support | Rust Mapping / Notes |
|---|---|---|
| Column-wise ntuples (single & multi-basket) | Yes | `i32`, `f32`, `f64`, `String`, `Vec<T>`, `std::vector<std::string>` (`String` delimited by `'\n'`) |
| Row-wise ntuples (`SetNtupleRowWise(true)`) | Yes | Child branches via `tree.branch("col")` or `#[derive(ReadFromTree)]`; vectors as `Slice<T>` alongside `<col>_count` |
| `TH1D` histograms (`CreateH1`) | Yes | Uniform & variable bins, `sumw2`, axis titles, underflow/overflow |
| Subdirectories (`SetHistoDirectoryName` / `SetNtupleDirectoryName`) | Yes | `file.dir(...)`, `file.get_th1d("histos/h1")`, `file.get_tree("ntuples/nt")` |
| Zlib compression (`SetCompressionLevel(0..=9)`) | Yes | Uncompressed (`0`) and zlib (`1..=9`) |
| `TH1F`, `TH2*`, `TH3*`, `TProfile`, `TProfile2D` | No | Not yet implemented |

## Examples

### 1. Column-wise Ntuple

By default (`SetNtupleRowWise(false)`), Geant4 writes one branch per column:

**Geant4 (C++)** ([`gen_col_wise.cc`](https://github.com/m-dupont/oxyroot/blob/master/oxyroot/tests/107_geant4_io/gen_col_wise.cc)):

```cpp
#include "G4AnalysisManager.hh"
#include <string>
#include <vector>

auto* man = G4AnalysisManager::Instance();
man->SetDefaultFileType("root");
man->SetBasketSize(256);

std::vector<int> vi;
std::vector<std::string> vs;

const G4int nt = man->CreateNtuple("nt_multi", "Multi-basket col-wise");
man->CreateNtupleIColumn(nt, "i");
man->CreateNtupleDColumn(nt, "d");
man->CreateNtupleSColumn(nt, "s");
man->CreateNtupleIColumn(nt, "vi", vi);
man->CreateNtupleSColumn(nt, "vs", vs);
man->FinishNtuple(nt);

man->OpenFile("col_wise.root");
for (int k = 0; k < 120; ++k) {
    man->FillNtupleIColumn(nt, 0, k);
    man->FillNtupleDColumn(nt, 1, static_cast<double>(k) * 2.25);
    man->FillNtupleSColumn(nt, 2, "row_" + std::to_string(k));
    vi = {k * 10, k * 10 + 1};
    vs = {"e0", "e1"};
    man->AddNtupleRow(nt);
}
man->Write();
man->CloseFile();
```

**Reading with `oxyroot` (Rust):**

```rust,no_run
use oxyroot::RootFile;

let mut file = RootFile::open("col_wise.root")?;
let tree = file.get_tree("nt_multi")?;

let i_vals: Vec<i32> = tree.branch("i").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;
let d_vals: Vec<f64> = tree.branch("d").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;
let s_vals: Vec<String> = tree.branch("s").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;
let vec_i: Vec<Vec<i32>> = tree.branch("vi").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;

// Geant4 writes std::vector<std::string> columns as '\n'-joined strings
let vec_s: Vec<Vec<String>> = tree
    .branch("vs")
    .unwrap()
    .as_iter::<String>()?
    .map(|joined| {
        let joined = joined?;
        Ok(if joined.is_empty() {
            Vec::new()
        } else {
            joined.split('\n').map(str::to_owned).collect()
        })
    })
    .collect::<oxyroot::Result<_>>()?;
# let _ = (i_vals, d_vals, s_vals, vec_i, vec_s);
# Ok::<(), oxyroot::Error>(())
```

### 2. Row-wise Ntuple (`SetNtupleRowWise(true)`)

When Geant4 is configured with `man->SetNtupleRowWise(true)`, all columns are packed into a single multi-leaf branch (`row_wise_branch`). `oxyroot` exposes each leaf as a readable child branch via `tree.branch("col")` and `#[derive(ReadFromTree)]`:

**Geant4 (C++)** ([`gen_row_wise.cc`](https://github.com/m-dupont/oxyroot/blob/master/oxyroot/tests/107_geant4_io/gen_row_wise.cc)):

```cpp
#include "G4AnalysisManager.hh"
#include <string>
#include <vector>

auto* man = G4AnalysisManager::Instance();
man->SetDefaultFileType("root");
man->SetNtupleRowWise(true);
man->SetBasketSize(256);

std::vector<int> vi;
std::vector<double> vd;

const G4int nt = man->CreateNtuple("rw_nt", "Row-wise ntuple");
man->CreateNtupleIColumn(nt, "i");
man->CreateNtupleFColumn(nt, "f");
man->CreateNtupleDColumn(nt, "d");
man->CreateNtupleSColumn(nt, "s");
man->CreateNtupleIColumn(nt, "vi", vi);
man->CreateNtupleDColumn(nt, "vd", vd);
man->FinishNtuple(nt);

man->OpenFile("row_wise.root");
for (int row = 0; row < 80; ++row) {
    man->FillNtupleIColumn(nt, 0, row * 2);
    man->FillNtupleFColumn(nt, 1, static_cast<float>(row) * 0.25f);
    man->FillNtupleDColumn(nt, 2, static_cast<double>(row) * 1.5);
    man->FillNtupleSColumn(nt, 3, "row_" + std::to_string(row));
    vi = {row * 100, row * 100 + 1};
    vd = {static_cast<double>(row), static_cast<double>(row) + 0.1};
    man->AddNtupleRow(nt);
}
man->Write();
man->CloseFile();
```

**Reading with `oxyroot` (Rust):**

```rust,no_run
use oxyroot::{ReadFromTree, RootFile, Slice};

#[derive(ReadFromTree)]
struct Row {
    i: i32,
    f: f32,
    d: f64,
    s: String,
    vi: Slice<i32>,
    vd: Slice<f64>,
}

let mut file = RootFile::open("row_wise.root")?;
let tree = file.get_tree("rw_nt")?;

// Struct-based reading (requires `features = ["derive"]`)
let rows: Vec<Row> = Row::from_tree(&tree)?.collect::<oxyroot::Result<_>>()?;

// Or column-by-column directly
let vi_slices: Vec<Slice<i32>> = tree.branch("vi").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;
# let _ = (rows, vi_slices);
# Ok::<(), oxyroot::Error>(())
```

### 3. `TH1D` Histograms and Subdirectories

Files created with `SetHistoDirectoryName("histos")` and `SetNtupleDirectoryName("ntuples")` can be read directly by hierarchical path or by navigating directories:

**Geant4 (C++)** ([`gen_subdirs.cc`](https://github.com/m-dupont/oxyroot/blob/master/oxyroot/tests/107_geant4_io/gen_subdirs.cc), see also [`gen_th1d.cc`](https://github.com/m-dupont/oxyroot/blob/master/oxyroot/tests/107_geant4_io/gen_th1d.cc) for uniform and variable-width bins):

```cpp
#include "G4AnalysisManager.hh"

auto* man = G4AnalysisManager::Instance();
man->SetDefaultFileType("root");
man->SetHistoDirectoryName("histos");
man->SetNtupleDirectoryName("ntuples");

const G4int h_sub = man->CreateH1("h_sub", "Subdir histo", 3, 0.0, 3.0);
const G4int nt_sub = man->CreateNtuple("nt_sub", "Subdir ntuple");
man->CreateNtupleIColumn(nt_sub, "i");
man->FinishNtuple(nt_sub);

man->OpenFile("subdirs.root");
man->FillH1(h_sub, 0.5);
man->FillH1(h_sub, 2.5, 2.0);
for (int k = 0; k < 6; ++k) {
    man->FillNtupleIColumn(nt_sub, 0, k * 3);
    man->AddNtupleRow(nt_sub);
}
man->Write();
man->CloseFile();
```

**Reading with `oxyroot` (Rust):**

```rust,no_run
use oxyroot::RootFile;

let mut file = RootFile::open("subdirs.root")?;

let histos_dir = file.dir("histos")?;
println!("Histograms: {:?}", histos_dir.keys_name());

let hist = file.get_th1d("histos/h_sub")?;
println!("entries={}, values={:?}", hist.entries(), hist.values());

let tree = file.get_tree("ntuples/nt_sub")?;
let col_i: Vec<i32> = tree.branch("i").unwrap().as_iter()?.collect::<oxyroot::Result<_>>()?;
# let _ = col_i;
# Ok::<(), oxyroot::Error>(())
```

## Type & Layout Notes

- **`std::vector<T>` (column-wise vs. row-wise)**: In column-wise mode (`SetNtupleRowWise(false)`), Geant4 uses `TBranchElement` with standard ROOT `std::vector<T>` encoding, so read columns as `Vec<T>`. In row-wise mode (`SetNtupleRowWise(true)`), Geant4 stores a variable-length `TLeaf` paired with an integer `<col>_count` leaf, so read vector columns as [`Slice<T>`](https://docs.rs/oxyroot/latest/oxyroot/struct.Slice.html).
- **`std::vector<std::string>`**: In `g4tools`, `std::vector<std::string>` columns serialize entries into a single `char*` (`TLeafC`) string separated by `'\n'`. Read the branch as `String` and split on `'\n'` when needed.
- **Reference C++ Generators**: Standalone `g++` / CMake Geant4 C++ programs covering all supported scenarios live in [`oxyroot/tests/107_geant4_io/`](https://github.com/m-dupont/oxyroot/tree/master/oxyroot/tests/107_geant4_io) alongside [`oxyroot/tests/107_geant4_io.rs`](https://github.com/m-dupont/oxyroot/blob/master/oxyroot/tests/107_geant4_io.rs).
