# Reading TTrees

## Opening a File and Inspecting a Tree

```rust
use oxyroot::RootFile;

let mut file = RootFile::open("oxyroot/examples/from_uproot/data/simple.root")?;
let tree = file.get_tree("tree")?;

// Print branch names, C++ types, and Rust interpretations
tree.show();
```

### Reading from Memory or Any `Read + Seek` (`from_bytes` / `from_reader`)

To read `.root` data that is already in memory (`Vec<u8>`, `include_bytes!`, `Arc<[u8]>`, ...) or streamed from any [`std::io::Read`] + [`std::io::Seek`] source (HTTP range readers, XRootD, archives, etc.), use [`RootFile::from_bytes`](https://docs.rs/oxyroot/latest/oxyroot/struct.RootFile.html#method.from_bytes) or [`RootFile::from_reader`](https://docs.rs/oxyroot/latest/oxyroot/struct.RootFile.html#method.from_reader):

```rust
use std::io::Cursor;
use oxyroot::RootFile;

let bytes = std::fs::read("oxyroot/examples/from_uproot/data/simple.root")?;
let mut file = RootFile::from_bytes(bytes)?;

// Or pass any Read + Seek source directly (not wrapped in BufReader internally):
let bytes = std::fs::read("oxyroot/examples/from_uproot/data/simple.root")?;
let mut file = RootFile::from_reader(Cursor::new(bytes))?;
```

## Reading Individual Branches (`as_iter`)

[`Branch::as_iter`](https://docs.rs/oxyroot/latest/oxyroot/struct.Branch.html#method.as_iter) streams entries lazily basket-by-basket:

```rust
let ones: Vec<i32> = tree.branch("one").unwrap().as_iter::<i32>()?.collect();
let threes: Vec<String> = tree.branch("three").unwrap().as_iter::<String>()?.collect();
```

### Supported Branch Types on Read

| C++ / ROOT type | Rust type |
|---|---|
| `bool`, `char`..`Long64_t`, `UChar_t`..`ULong64_t`, `float`, `double` | `bool`, `i8`..`i64`, `u8`..`u64`, `f32`, `f64` |
| `char*`, `TString`, `std::string` | `String` |
| `T[N]` | `[T; N]`, `SizedSlice<T>` |
| `std::vector<T>` | `Vec<T>` |
| `T*` (variable-length array) | `Slice<T>` |
| `std::set<T>` | `HashSet<T>` |
| `std::map<K, V>` | `HashMap<K, V>` |

For variable-length C arrays (`T*`) whose length is stored in another counter branch, use `Slice<T>`:

```rust
let pts: Vec<oxyroot::Slice<f32>> = tree.branch("Muon_pt").unwrap().as_iter()?.collect();
```

## Reading Multiple Branches into a Struct (`ReadFromTree`)

Enable `features = ["derive"]`:

```rust
use oxyroot::{ReadFromTree, RootFile};

#[derive(ReadFromTree)]
struct Event {
    #[oxyroot(rename = "NJet")]
    n_jet: i32,
    #[oxyroot(branch_prefix = "Jet_")]
    pt: oxyroot::Slice<f32>,
}

let mut file = RootFile::open("HZZ.root")?;
let tree = file.get_tree("events")?;
for event in Event::from_tree(&tree)? {
    println!("n_jet={}, pts={:?}", event.n_jet, event.pt.inner());
}
```

### `#[derive(ReadFromTree)]` Attributes

| Scope | Attribute | Effect |
|---|---|---|
| Struct | `#[oxyroot(branch_prefix = "pfx_")]` | Prepends `"pfx_"` to every field's branch name |
| Struct | `#[oxyroot(slicable)]` | Allows slicing across counter-indexed branches |
| Field | `#[oxyroot(rename = "name")]` | Reads from branch `"name"` instead of the Rust field identifier |
| Field | `#[oxyroot(branch_prefix = "pfx_")]` | Overrides the prefix for a single field |
| Field | `#[oxyroot(absolute_name = "full")]` | Uses `"full"` verbatim, ignoring any struct-level prefix |
| Field | `#[oxyroot(slicable = "branch")]` | Links a `Vec` / nested field to its counter/slice branch |

## Reading Custom Structs (`Branch::get_basket`)

For unsplit `TBranchElement` structs serialized with ROOT's binary layout, provide a parser closure operating on `RBuffer`:

```rust
use oxyroot::{RBuffer, RootFile};

struct Point {
    x: i32,
    y: i32,
}

let mut file = RootFile::open("points.root")?;
let tree = file.get_tree("T")?;
let points = tree.branch("point").unwrap().get_basket(|r: &mut RBuffer| Point {
    x: r.read_i32().unwrap(),
    y: r.read_i32().unwrap(),
});
```

## Reading `TTree::GetUserInfo`

If a tree carries metadata in `UserInfo`, access it via `tree.user_info()` (e.g. `TMap` or `TObjString` entries).

See also [`oxyroot/examples/read_tree.rs`](../oxyroot/examples/read_tree.rs) and [`oxyroot/examples/derive_tree.rs`](../oxyroot/examples/derive_tree.rs).
