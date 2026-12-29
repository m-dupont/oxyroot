# Histograms (`TH1D` & `TAxis`)

`oxyroot` supports reading and writing ROOT 1-D double-precision histograms (`TH1D`, ROOT versions 1–3, `TH1` versions 5–8, `TAxis` versions 6–10) both at the file root and inside nested `TDirectoryFile` subdirectories.

## Indexing Convention: 0-Based Interior Bins

Following Rust slice conventions and `uproot5`:

- Interior bins are indexed **`0..nbins`** (`h.values()`, `h.bin_content(i)`, `h.set_bin_content(i, v)`, `h.bin_error(i)`, `h.set_bin_error(i, e)`, `h.xaxis().bin_center(i)`).
- Underflow and overflow are kept separate via `h.underflow()`, `h.set_underflow(v)`, `h.overflow()`, `h.set_overflow(v)`, and `h.values_with_flow()` (length `nbins + 2`).
- `h.xaxis().find_bin(x)` returns `Option<usize>` (`Some(0..nbins)` when in range, `None` for underflow, overflow, or `NaN`).

> **Note for ROOT C++ users:** In ROOT C++, bin `0` is underflow, `1..=nbins` are interior bins, and `nbins + 1` is overflow. Thus ROOT's `GetBinContent(1)` corresponds to `h.bin_content(0)` in `oxyroot`.

## Creating, Filling, and Writing a `TH1D`

```rust,no_run
use oxyroot::{RootFile, TH1D};

let mut file = RootFile::create("/tmp/hist.root")?;

// Uniform binning: 10 bins in [-5.0, 5.0)
let mut h = TH1D::new("h1", "Gaussian;x [GeV];Events", 10, -5.0, 5.0);
h.fill(-1.2);
h.fill_weight(0.5, 2.5); // automatically enables sumw2 because weight != 1.0

// Write using h.name(), or a custom key/path name
h.write(&mut file)?;
h.write_as(&mut file, "h1_copy")?;
// Equivalent generic API (also works on Directory handles via `dir.put`):
file.put("h1_generic", &h)?;
file.put("mc/jets/h1", &h)?;

// Both `file.close()?` (`&mut self`) and `file.finish()?` (consumes `file`)
// perform the same finalization; prefer `finish()` at the end of a scope.
file.close()?;
# Ok::<(), oxyroot::Error>(())
```

### `TH1D::write` / `write_as` vs `RootFile::put` / `Directory::put`

`TH1D::write(&mut file)` and `TH1D::write_as(&mut file, name)` are convenience wrappers around `file.put(self.name(), self)` and `file.put(name, self)`. Use `RootFile::put` when writing generically over `WritableObject` or into nested paths (missing parent directories are created automatically), and `Directory::put` when you already hold a `Directory` handle from `file.mkdir(...)`.

### `RootFile::close` vs `RootFile::finish`

Both flush directory keys, `TStreamerInfo` records, free segments, and the file header to disk. Use `close(&mut self)` when borrowing `&mut RootFile`, and `finish(self)` when transferring ownership at the end of a scope so nothing can write to the file afterward.

## Variable Binning, `sumw2`, and Axis Labels

```rust
use oxyroot::TH1D;

// Variable-width bins: 3 bins [0, 1), [1, 3), [3, 7)
let mut h_var = TH1D::new_variable("hv", "Variable;pT;Events", &[0.0, 1.0, 3.0, 7.0]);
h_var.fill_weight(2.0, 3.0);
assert!(h_var.has_sumw2());
let integral_w = h_var.integral_with_width(); // equivalent to ROOT Integral("width")

// Alphanumeric bin labels
let mut h_lab = TH1D::new("h_lab", "Categories;;Count", 3, 0.0, 3.0);
h_lab.xaxis_mut().set_labels(["muon", "electron", "pion"]);
h_lab.set_bin_content(0, 12.0);
```

## Reading a `TH1D`

```rust,no_run
use oxyroot::{RootFile, TH1D};

let mut file = RootFile::open("/tmp/hist.root")?;

// Dedicated helper or generic get::<TH1D>
let h = file.get_th1d("h1")?;
let h2: TH1D = file.get("h1_copy")?;

println!("nbins={}, entries={}, mean={}, std_dev={}", h.nbins(), h.entries(), h.mean(), h.std_dev());
println!("values={:?}, errors={:?}", h.values(), h.errors());
println!("edges={:?}", h.edges());
# Ok::<(), oxyroot::Error>(())
```

## Reading Fitted Histograms from ROOT

When a histogram has been fitted in ROOT (`h->Fit("gaus")`), ROOT attaches `TF1` and `TPaveStats` objects into `TH1::fFunctions`. `oxyroot` tolerantly skips unregistered classes in `fFunctions` and `TAxis::fModLabs` using ROOT's byte counts, so fitted histograms can be read without error.

See [`oxyroot/examples/histograms_th1d.rs`](../oxyroot/examples/histograms_th1d.rs).
