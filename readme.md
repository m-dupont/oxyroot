# oxyroot

[![Crates.io](https://img.shields.io/crates/v/oxyroot.svg)](https://crates.io/crates/oxyroot)
[![Documentation](https://docs.rs/oxyroot/badge.svg)](https://docs.rs/oxyroot)

A pure-Rust library for reading and writing CERN [`.root`](https://root.cern/) binary files, commonly used in particle physics.

## CLI tools

- [oxyroot-ls](https://crates.io/crates/oxyroot-ls): List the keys, `TTree` branch schemas, and `TH1D` histogram summaries in a `.root` file.
- [oxyroot-dump](https://crates.io/crates/oxyroot-dump): Dump the branch contents of `TTree`s in a `.root` file (skipping non-`TTree` keys cleanly).

## Inspiration

- [groot](https://github.com/go-hep/hep/tree/main/groot) for the ROOT binary I/O architecture and package layout.
- [uproot](https://github.com/scikit-hep/uproot5) for the ergonomic branch/iterator and 0-based histogram interface.

## Capabilities & Limitations

`oxyroot` currently supports:

- **Reading and writing `TTree` / `TBranch`** (primitives, `String`/`TString`, fixed arrays `[T; N]`, `Vec<T>` including `Vec<String>` and `Vec<bool>`, custom structs via `#[derive(Marshaler)]` including nested structs, `[Inner; N]`, `Vec<Inner>`, plus `ReadFromTree` / `WriteToTree`).
- **Reading and writing `TH1D` histograms** (uniform and variable binning via `TAxis`, `sumw2` weighted errors, underflow/overflow, bin labels, and tolerant skipping of attached fit functions such as `TF1` on read).
- **Compression** on read and write: uncompressed (`0`), zlib (`1` / `101..=109`), LZMA (`201..=209`), LZ4 (`401..=409`), and ZSTD (`501..=509`) via `RootFile::set_compression`.

Current limitations:

- Objects are read and written at the top level of a `RootFile` (subdirectories / nested `TDirectoryFile` are not supported yet).
- Only 1-D double-precision histograms (`TH1D`) are supported among `TH*` classes (`TH1F`, `TH2*`, `TH3*` are not implemented yet).

## See also

Another Rust implementation of a ROOT reader is [`root-io`](https://crates.io/crates/root-io).

## Getting started

### Example: Iterate over a `TTree` branch containing `i32` values

```rust
use oxyroot::RootFile;

let s = "examples/from_uproot/data/HZZ.root";
let mut file = RootFile::open(s).unwrap();
let tree = file.get_tree("events").unwrap();
let njet = tree.branch("NJet").unwrap().as_iter::<i32>().unwrap();
njet.for_each(|v| println!("v = {v}"));
```

### Example: Write `i32` values to a branch (with optional compression)

```rust
use oxyroot::{RootFile, WriterTree};

let s = "/tmp/simple.root";
let mut file = RootFile::create(s).expect("Can not create file");
// Optional: select compression (e.g. 505 = ZSTD level 5, 404 = LZ4, 207 = LZMA, 0 = raw)
file.set_compression(505).expect("Invalid compression");

let mut tree = WriterTree::new("mytree");
tree.new_branch("it", 0..15);
tree.write(&mut file).expect("Can not write tree");
file.close().expect("Can not close file");
```

### Example: Write and read a `TH1D` histogram

```rust
use oxyroot::{RootFile, TH1D};

let s = "/tmp/hist.root";
{
    let mut file = RootFile::create(s).expect("Can not create file");
    let mut h = TH1D::new("h1", "Gaussian;x;Events", 10, -5.0, 5.0);
    h.fill(-1.2);
    h.fill_weight(0.5, 2.5);
    h.write(&mut file).expect("Can not write histogram");
    file.close().expect("Can not close file");
}

let mut file = RootFile::open(s).expect("Can not open file");
let h = file.get_th1d("h1").expect("Can not read histogram");
println!("entries={}, mean={}, std_dev={}", h.entries(), h.mean(), h.std_dev());
```

### Example: Iterate over a branch containing `Vec<i32>` (`std::vector<int32_t>`)

```rust
use oxyroot::RootFile;

let s = "tests/stl_containers/stl_containers.root";
let tree = RootFile::open(s).unwrap().get_tree("tree").unwrap();
let vector_int32 = tree
    .branch("vector_int32")
    .unwrap()
    .as_iter::<Vec<i32>>()
    .unwrap()
    .collect::<Vec<_>>();
assert_eq!(
    vector_int32,
    [
        vec![1],
        vec![1, 2],
        vec![1, 2, 3],
        vec![1, 2, 3, 4],
        vec![1, 2, 3, 4, 5]
    ]
);
```

### Example: Read several branches into a struct using `ReadFromTree`

Requires the `derive` feature:

```rust
use oxyroot::{ReadFromTree, RootFile};

#[derive(ReadFromTree)]
struct Point {
    // will read from branch "x"
    x: f64,
    // will read from branch "y"
    y: f64,
}

let s = "tests/point/point.root";
let tree = RootFile::open(s).unwrap().get_tree("tree").unwrap();
let points = Point::from_tree(&tree).unwrap();

for point in points {
    println!("x = {}, y = {}", point.x, point.y);
}
```

### Example: Write several branches using `WriteToTree`

```rust
use oxyroot::{RootFile, WriteToTree, WriterTree};

#[derive(WriteToTree)]
struct Point {
    // will write to branch "x"
    x: f64,
    // will write to branch "y"
    y: f64,
}

let s = "/tmp/points.root";
let mut f = RootFile::create(s).unwrap();
let mut tree = WriterTree::new("tree");

let points = vec![Point { x: 1.0, y: 2.0 }, Point { x: 3.0, y: 4.0 }];
Point::to_tree(points.into_iter(), &mut tree).unwrap();

tree.write(&mut f).unwrap();
f.close().unwrap();
```

### Example: Write a custom struct as an unsplit `TBranchElement` (`#[derive(Marshaler)]`)

```rust
use oxyroot::{Marshaler, RootFile, WriterTree};

#[derive(Marshaler)]
struct Event {
    id: i32,
    energy: f64,
    label: String,
    hits: Vec<f32>,
}

let mut f = RootFile::create("/tmp/events.root").unwrap();
let mut tree = WriterTree::new("tree");
let events = vec![Event {
    id: 1,
    energy: 42.5,
    label: "signal".to_string(),
    hits: vec![1.0, 2.0],
}];
tree.new_branch("event", events.into_iter());
tree.write(&mut f).unwrap();
f.close().unwrap();
```

## Features

- `derive`: Enables the `#[derive(ReadFromTree, WriteToTree, Marshaler)]` procedural macros.
- `zlib-ng`: `oxyroot` uses [`flate2`](https://crates.io/crates/flate2) with the pure-Rust `miniz_oxide` backend by default; enable `zlib-ng` for higher zlib throughput using the `zlib-ng` C library.

```toml
[dependencies]
oxyroot = { version = "0.1", features = ["derive", "zlib-ng"] }
```
