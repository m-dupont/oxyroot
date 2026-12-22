# Coming from ROOT (C++) & uproot5 (Python)

This page shows side-by-side equivalents for common workflows in **ROOT (C++)**, **uproot5 (Python)**, and **oxyroot (Rust)**.

## 1. Open a File and List Keys

**ROOT (C++)**
```cpp
auto f = TFile::Open("data.root", "READ");
f->ls();
```

**uproot5 (Python)**
```python
import uproot
f = uproot.open("data.root")
print(f.keys())
```

**oxyroot (Rust)**
```rust,no_run
use oxyroot::RootFile;

let f = RootFile::open("data.root")?;
for k in f.keys() {
    println!("{}: {} ({})", k.name(), k.class(), k.title());
}
# Ok::<(), oxyroot::Error>(())
```

---

## 2. Read a `TTree` Branch

**ROOT (C++)**
```cpp
auto t = f->Get<TTree>("events");
double pt = 0;
t->SetBranchAddress("pt", &pt);
for (Long64_t i = 0; i < t->GetEntries(); ++i) {
    t->GetEntry(i);
    // use pt
}
```

**uproot5 (Python)**
```python
pts = f["events"]["pt"].array(library="np")
```

**oxyroot (Rust)**
```rust,no_run
# use oxyroot::RootFile;
let mut f = RootFile::open("data.root")?;
let tree = f.get_tree("events")?;
let pts: Vec<f64> = tree
    .branch("pt")
    .unwrap()
    .as_iter::<f64>()?
    .collect::<oxyroot::Result<_>>()?;
# Ok::<(), oxyroot::Error>(())
```

---

## 3. Write a `TTree` with ZSTD Compression

**ROOT (C++)**
```cpp
auto f = TFile::Open("out.root", "RECREATE", "", 505);
TTree t("events", "");
int id = 0;
std::vector<float> hits;
t.Branch("id", &id);
t.Branch("hits", &hits);
for (int i = 0; i < 10; ++i) {
    id = i;
    hits = {float(i), float(i * 2)};
    t.Fill();
}
t.Write();
f->Close();
```

**uproot5 (Python)**
```python
import uproot, awkward as ak, numpy as np
with uproot.recreate("out.root", compression=uproot.ZSTD(5)) as f:
    f["events"] = {
        "id": np.arange(10, dtype=np.int32),
        "hits": ak.Array([[i, i * 2] for i in range(10)]),
    }
```

**oxyroot (Rust)**
```rust,no_run
use oxyroot::{Compression, RootFile, WriterTree};

let mut f = RootFile::create_with_compression("out.root", Compression::Zstd(5))?;
let mut tree = WriterTree::new("events");
tree.new_branch("id", 0..10_i32);
tree.new_branch("hits", (0..10).map(|i| vec![i as f32, (i * 2) as f32]));
tree.write(&mut f)?;
f.close()?;
# Ok::<(), oxyroot::Error>(())
```

---

## 4. Create, Fill, Label, and Write a `TH1D`

**ROOT (C++)**
```cpp
auto f = TFile::Open("hist.root", "RECREATE");
TH1D h("h1", "Spectrum;E [GeV];Counts", 3, 0.0, 3.0);
h.GetXaxis()->SetBinLabel(1, "muon");
h.GetXaxis()->SetBinLabel(2, "electron");
h.GetXaxis()->SetBinLabel(3, "pion");
h.Sumw2();
h.Fill(0.5, 2.5);
h.Fill(1.5, 1.0);
h.Fill(-1.0); // underflow
h.Write();
f->Close();
```

**uproot5 (Python + hist)**
```python
import hist, uproot
h = hist.Hist(hist.axis.StrCategory(["muon", "electron", "pion"], name="x"), storage=hist.storage.Weight())
h.fill(["muon", "electron"], weight=[2.5, 1.0])
with uproot.recreate("hist.root") as f:
    f["h1"] = h
```

**oxyroot (Rust)**
```rust,no_run
use oxyroot::{RootFile, TH1D};

let mut f = RootFile::create("hist.root")?;
let mut h = TH1D::new("h1", "Spectrum;E [GeV];Counts", 3, 0.0, 3.0);
h.xaxis_mut().set_labels(["muon", "electron", "pion"]);
h.enable_sumw2();
h.fill_weight(0.5, 2.5);
h.fill_weight(1.5, 1.0);
h.fill(-1.0); // underflow
h.write(&mut f)?;
f.close()?;
# Ok::<(), oxyroot::Error>(())
```

---

## 5. Read a `TH1D`: Values, Errors, Edges, and Flow Bins

**ROOT (C++)** *(1-based interior bins)*
```cpp
auto h = f->Get<TH1D>("h1");
double underflow = h->GetBinContent(0);
double bin0      = h->GetBinContent(1);      // first interior bin
double err0      = h->GetBinError(1);
double overflow  = h->GetBinContent(h->GetNbinsX() + 1);
double low0      = h->GetXaxis()->GetBinLowEdge(1);
double entries   = h->GetEntries();
```

**uproot5 (Python)** *(0-based interior bins)*
```python
h = f["h1"]
vals      = h.values()             # interior bins
all_vals  = h.values(flow=True)    # includes under/overflow
errs      = h.errors()
edges     = h.axis().edges()
entries   = h.member("fEntries")
```

**oxyroot (Rust)** *(0-based interior bins)*
```rust,no_run
# use oxyroot::RootFile;
let mut f = RootFile::open("hist.root")?;
let h = f.get_th1d("h1")?; // or: let h: TH1D = f.get("h1")?;

let vals      = h.values();            // &[f64] over 0..nbins
let all_vals  = h.values_with_flow();  // &[f64] over 0..nbins+2
let underflow = h.underflow();
let bin0      = h.bin_content(0);      // first interior bin
let err0      = h.bin_error(0);
let overflow  = h.overflow();
let edges     = h.edges();             // Vec<f64> of length nbins+1
let low0      = h.xaxis().bin_low_edge(0);
let entries   = h.entries();
# Ok::<(), oxyroot::Error>(())
```
