# Reading TTrees

## Opening a File and Inspecting a Tree

```rust,no_run
use oxyroot::RootFile;

let mut file = RootFile::open("oxyroot/examples/from_uproot/data/simple.root")?;
let tree = file.get_tree("tree")?;

// Print branch names, C++ types, and Rust interpretations
tree.show();
# Ok::<(), oxyroot::Error>(())
```

### Reading from Memory or Any `Read + Seek` (`from_bytes` / `from_reader`)

To read `.root` data that is already in memory (`Vec<u8>`, `include_bytes!`, `Arc<[u8]>`, ...) or streamed from any [`std::io::Read`] + [`std::io::Seek`] source (HTTP range readers, XRootD, archives, etc.), use [`RootFile::from_bytes`](https://docs.rs/oxyroot/latest/oxyroot/struct.RootFile.html#method.from_bytes) or [`RootFile::from_reader`](https://docs.rs/oxyroot/latest/oxyroot/struct.RootFile.html#method.from_reader):

```rust,no_run
use std::io::Cursor;
use oxyroot::RootFile;

let bytes = std::fs::read("oxyroot/examples/from_uproot/data/simple.root")?;
let mut file = RootFile::from_bytes(bytes)?;

// Or pass any Read + Seek source directly (not wrapped in BufReader internally):
let bytes = std::fs::read("oxyroot/examples/from_uproot/data/simple.root")?;
let mut file = RootFile::from_reader(Cursor::new(bytes))?;
# Ok::<(), oxyroot::Error>(())
```

## Which Reader Should I Use?

| Method | Return type | Type-checked | Best for |
|---|---|---|---|
| `branch.as_iter::<T>()` | `Result<impl Iterator<Item = Result<T>>>` | Yes | General entry-by-entry reading of any supported type |
| `branch.as_iter_unchecked::<T>()` | `impl Iterator<Item = Result<T>>` | No | Bypassing the upfront C++ typename check for custom/aliased layouts |
| `branch.as_iter_range::<T>(start..end)` | `Result<impl Iterator<Item = Result<T>>>` | Yes | Reading a slice of entries while skipping unrelated baskets in `O(log B)` |
| `branch.as_batch_iter::<T>(n)` | `Result<impl Iterator<Item = Result<Vec<T>>>>` | Yes | Highest sequential throughput for scalars and `[T; N]` |
| `branch.as_jagged_iter::<T>(n)` | `Result<impl Iterator<Item = Result<JaggedBatch<T>>>>` | Yes | Contiguous Arrow-style offset + value buffers for `Vec<T>` |
| `branch.as_string_batch_iter(n)` | `Result<impl Iterator<Item = Result<StringBatch>>>` | Yes | Contiguous Arrow-style offset + UTF-8 buffers for `String` |
| `branch.as_par_*` / `par_collect::<T>()` | Parallel wave iterators / `Result<Vec<T>>` | Yes | Multi-threaded decoding (`features = ["parallel"]`) |
| `branch.get_basket(\|r\| ...)` | `impl Iterator<Item = T>` (panics on error) | No | Low-level manual decoding of custom unsplit C++ structs via `RBuffer` |
| `MyStruct::from_tree(&tree)` | `Result<impl Iterator<Item = Result<MyStruct>>>` | Yes | Reading multiple branches directly into a typed struct (`#[derive(ReadFromTree)]`) |
| `MyStruct::from_tree_range(&tree, start..end)` | `Result<impl Iterator<Item = Result<MyStruct>>>` | Yes | Range-sliced typed struct reading skipping unrelated baskets |
| `Chain::new(paths, "tree")` | `iter_branch`, `iter_branch_range`, `iter_rows`, `iter_rows_range` | Yes | Lazy multi-file reading (1 open file at a time, schema check) |

## Reading Individual Branches (`as_iter`)

[`Branch::as_iter`](https://docs.rs/oxyroot/latest/oxyroot/struct.Branch.html#method.as_iter) streams entries lazily basket-by-basket:

```rust,no_run
# let tree: oxyroot::ReaderTree = todo!();
let ones: Vec<i32> = tree
    .branch("one")
    .unwrap()
    .as_iter::<i32>()?
    .collect::<oxyroot::Result<Vec<_>>>()?;
let threes: Vec<String> = tree
    .branch("three")
    .unwrap()
    .as_iter::<String>()?
    .collect::<oxyroot::Result<Vec<_>>>()?;
# Ok::<(), oxyroot::Error>(())
```

### Supported Branch Types on Read

| C++ / ROOT type | Rust type |
|---|---|
| `bool`, `char`..`Long64_t`, `UChar_t`..`ULong64_t`, `float`, `double` | `bool`, `i8`..`i64`, `u8`..`u64`, `f32`, `f64` |
| `char*`, `TString`, `std::string` | `String` |
| `T[N]` | `[T; N]`, `SizedSlice<T>` |
| `T[N][M]` (N-D fixed array) | `[[T; M]; N]` (row-major, e.g. `float[2][3]` → `[[f32; 3]; 2]`) |
| `std::vector<T>` | `Vec<T>` |
| `T*` (variable-length array) | `Slice<T>` |
| `std::set<T>` | `HashSet<T>` |
| `std::map<K, V>` | `HashMap<K, V>` |

For variable-length C arrays (`T*`) whose length is stored in another counter branch, use `Slice<T>`. Choose between the three array types based on when the length is known:

- **`[T; N]`**: fixed-size C array `T[N]` known at compile time.
- **`SizedSlice<T>`**: C array `T[n]` whose length `n` is known at runtime (passed to `SizedSlice::new(n)`).
- **`Slice<T>`**: variable-length C array `T*` whose entry length comes from the basket framing.

```rust,no_run
# let tree: oxyroot::ReaderTree = todo!();
let pts: Vec<oxyroot::Slice<f32>> = tree
    .branch("Muon_pt")
    .unwrap()
    .as_iter()?
    .collect::<oxyroot::Result<Vec<_>>>()?;
# Ok::<(), oxyroot::Error>(())
```

### Fallible Iteration (No Panics)

Both branch iterators propagate basket I/O, decompression, and unmarshaling errors as `Err(...)` instead of panicking:

- **`Branch::as_iter::<T>()`** — checks type compatibility upfront (returning `Err(Error::TypeMismatch(_))` on mismatch) and yields `oxyroot::Result<T>` per entry.
- **`Branch::as_iter_unchecked::<T>()`** — skips the upfront type check and yields `oxyroot::Result<T>` per entry directly.

```rust,no_run
use oxyroot::RootFile;

fn main() -> oxyroot::Result<()> {
    let mut file = RootFile::open("events.root")?;
    let tree = file.get_tree("events")?;
    for value in tree.branch("pt").unwrap().as_iter::<f64>()? {
        let pt = value?;
        println!("{pt}");
    }
    Ok(())
}
```

### Range Slicing & Batch / Jagged Columnar Reading

In addition to element-by-element iteration, `Branch` provides lazy range slicing and Arrow-compatible batch views with zero heap allocations per entry:

- **`Branch::as_iter_range::<T>(start..end)`** — uses `fBasketEntry` to read and decompress only the baskets overlapping `[start, end)`. Out-of-bounds `end` values are clamped to `entries()`, and empty ranges read zero baskets.
- **`Branch::as_batch_iter::<T>(batch_size)`** — streams fixed-wire-size columns (`f64`, `i32`, `[f64; 4]`, `[[f64; 3]; 2]`, …) as contiguous `Vec<T>` batches.
- **`Branch::as_jagged_iter::<T>(batch_size)`** — streams `Vec<T>` columns (for fixed-wire-size `T`) as [`JaggedBatch<T>`] (`offsets: Vec<u32>`, `values: Vec<T>`), matching Apache Arrow's `ListArray` layout.
- **`Branch::as_string_batch_iter(batch_size)`** — streams `String` / `TString` / `char*` columns as [`StringBatch`] (`offsets: Vec<u32>`, `bytes: Vec<u8>`), matching Apache Arrow's `Utf8Array` layout.

```rust,no_run
use oxyroot::RootFile;

fn main() -> oxyroot::Result<()> {
    let mut file = RootFile::open("events.root")?;
    let tree = file.get_tree("events")?;

    // Read only the baskets overlapping entries 1_000..1_500.
    for value in tree.branch("pt").unwrap().as_iter_range::<f64>(1_000..1_500)? {
        let pt = value?;
        println!("{pt}");
    }

    // Zero-allocation-per-entry jagged view over a Vec<f64> branch.
    for batch in tree.branch("jet_pt").unwrap().as_jagged_iter::<f64>(4096)? {
        let batch = batch?;
        for jets in batch.iter() {
            println!("n_jets={}", jets.len());
        }
    }

    Ok(())
}
```

### Parallel Intra-Branch Reading (`feature = "parallel"`)

Enable the optional `parallel` feature to pull `rayon` in and unlock intra-branch parallel basket reading, decompression, and decoding (preserving exact entry order while reusing lock-free `ReadAt` and thread-local Zstd contexts):

```toml
[dependencies]
oxyroot = { version = "0.3", features = ["parallel"] }
```

Available methods on `Branch` when `parallel` is enabled:

- **`Branch::as_par_iter::<T>()`** — streams entries with bounded parallel waves of baskets (`(threads * 8).clamp(16, 128)`).
- **`Branch::as_par_iter_range::<T>(start..end)`** — parallel counterpart of `as_iter_range`.
- **`Branch::as_par_batch_iter::<T>(batch_size)`** — reads, decompresses, and decodes waves in parallel, yielding contiguous `Vec<T>` batches.
- **`Branch::par_collect::<T>()`** — materializes the whole column into a `Vec<T>` in parallel.

Use `RAYON_NUM_THREADS` (or a custom `rayon::ThreadPool`) to control the worker count.

```rust,no_run
# #[cfg(feature = "parallel")]
use oxyroot::RootFile;

# #[cfg(feature = "parallel")]
fn main() -> oxyroot::Result<()> {
    let mut file = RootFile::open("events.root")?;
    let tree = file.get_tree("events")?;
    let pt: Vec<f64> = tree.branch("pt").unwrap().par_collect::<f64>()?;
    println!("read {} entries in parallel", pt.len());
    Ok(())
}
# #[cfg(not(feature = "parallel"))]
# fn main() {}
```

### Multi-leaf Branches & Geant4 Row-wise Ntuples

When a `TBranch` holds multiple `TLeaf` entries in a single row buffer (for example Geant4 ntuples written with `SetNtupleRowWise(true)`), `oxyroot` exposes each leaf as a readable child branch via `tree.branch("col")` and `#[derive(ReadFromTree)]`. Variable-length vector columns inside row-wise branches can be read as `Slice<T>`.

## Reading Multiple Branches into a Struct (`ReadFromTree`)

Enable `features = ["derive"]`:

```rust,no_run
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
    let event = event?;
    println!("n_jet={}, pts={:?}", event.n_jet, event.pt.inner());
}
# Ok::<(), oxyroot::Error>(())
```

### `#[derive(ReadFromTree)]` Attributes

`#[derive(ReadFromTree)]` supports structs with named fields only. Branch mapping can be customized at the struct or field level:

| Scope | Attribute | Effect |
|---|---|---|
| Struct | `#[oxyroot(branch_prefix = "pfx_")]` | Prepends `"pfx_"` to every field's branch name (inserted after any parent struct's `name.` prefix) |
| Struct | `#[oxyroot(slicable)]` | Allows an element struct to be read as a `Vec<Self>` from parallel split branches (when referenced via `#[oxyroot(slicable = "TypeName")]`); safe to keep on a struct also used as a plain single field |
| Field | `#[oxyroot(rename = "name")]` | Uses `"name"` instead of the Rust field identifier as the base branch name |
| Field | `#[oxyroot(branch_prefix = "pfx_")]` | Sets or overrides the branch prefix for this single field |
| Field | `#[oxyroot(absolute_name = "full")]` | Ignores any parent struct path and any struct-level `branch_prefix`, using `"full"` directly |
| Field | `#[oxyroot(slicable = "TypeName")]` | Marks a `Vec<TypeName>` field whose element struct `TypeName` carries `#[oxyroot(slicable)]`, reading parallel split branches (e.g. `points.x`, `points.y`) into `Vec<TypeName>`. The argument is the **Rust element type name**, not a branch name |

#### Branch Name Resolution Order

For each field, the final branch name is constructed in this order:

1. Start from `parent.<field_or_rename>` (or `<field_or_rename>` at the root struct).
2. Apply struct-level `#[oxyroot(branch_prefix = "...")]` before `<field_or_rename>`.
3. Apply field-level `#[oxyroot(absolute_name = "...")]`, which clears the parent path and any struct-level prefix.
4. Apply field-level `#[oxyroot(branch_prefix = "...")]` last (even after `absolute_name`).

#### Examples

**1. Nested structs**

```rust,no_run
use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(ReadFromTree)]
struct TwoPoints {
    p1: Point, // reads "p1.x" and "p1.y"
    p2: Point, // reads "p2.x" and "p2.y"
}
```

**2. Combining `rename`, `branch_prefix`, and `absolute_name`**

```rust,no_run
use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
#[oxyroot(branch_prefix = "branch_")]
struct Measurements {
    a: i32,                               // reads "branch_a"
    #[oxyroot(rename = "x")]
    b: i32,                               // reads "branch_x"
    #[oxyroot(branch_prefix = "local_")]
    c: f64,                               // reads "local_c"
    #[oxyroot(absolute_name = "zweig_s")]
    s: String,                            // reads "zweig_s"
}
```

**3. Split `std::vector<T>` with `slicable`**

When ROOT stores a split `std::vector<Point>` member (branches `points.x` and `points.y`), annotate the element struct with `#[oxyroot(slicable)]` and the parent `Vec<Point>` field with `#[oxyroot(slicable = "Point")]`:

```rust,no_run
use oxyroot::ReadFromTree;

#[derive(ReadFromTree)]
#[oxyroot(slicable)]
struct Point {
    x: i32, // reads "points.x"
    y: i32, // reads "points.y"
}

#[derive(ReadFromTree)]
struct SeveralPoints {
    #[oxyroot(slicable = "Point")]
    points: Vec<Point>,
}
```

Matching ROOT C++ layout:

```cpp
class Point {
public:
    int x = 0;
    int y = 0;
};

class SeveralPoints {
public:
    std::vector<Point> points;
};
```

## Reading Custom Structs (`Branch::get_basket`)

For unsplit `TBranchElement` structs serialized with ROOT's binary layout, provide a parser closure operating on `RBuffer`:

```rust,no_run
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
# Ok::<(), oxyroot::Error>(())
```

## Reading Across Multiple Files (`Chain`)

When a dataset is split across many `.root` files (style `TChain` / `uproot.iterate`), use `Chain`. It opens **at most one file at a time**, checks branch type consistency across files, and supports global `[start..end)` range slicing while skipping files outside the range:

```rust
use oxyroot::Chain;

let mut chain = Chain::new(
    [
        "examples/from_uproot/data/simple.root",
        "examples/from_uproot/data/simple.root",
    ],
    "tree",
);
assert_eq!(chain.entries()?, 8);

let all: Vec<i32> = chain
    .iter_branch::<i32>("one")?
    .collect::<oxyroot::Result<_>>()?;
let slice: Vec<i32> = chain
    .iter_branch_range::<i32>("one", 3..6)?
    .collect::<oxyroot::Result<_>>()?;
assert_eq!(all.len(), 8);
assert_eq!(slice, vec![4, 1, 2]);
# Ok::<(), oxyroot::Error>(())
```

With `features = ["derive"]`, use `chain.iter_rows::<MyStruct>()` and `chain.iter_rows_range::<MyStruct>(start..end)`.

## Reading `TTree::GetUserInfo`

If a tree carries metadata in `UserInfo`, access it via `tree.user_info()`, which returns `Option<&ReaderList>`. The user-info container types are re-exported directly at the crate root (`oxyroot::{ReaderList, TMap, TMapKey, TObjString}`):

```rust,no_run
use oxyroot::{ReaderList, RootFile, TMap, TMapKey, TObjString};

let mut file = RootFile::open("tree_with_user_info.root")?;
let tree = file.get_tree("tree")?;
if let Some(info) = tree.user_info() {
    let _: &ReaderList = info;
    if let Some(map) = info.get::<TMap>(0) {
        let key = TMapKey::String("key!".to_string());
        if let Some(val) = map.get::<TObjString>(&key) {
            println!("value = {val}");
        }
    }
    if let Some(s) = info.get::<TObjString>(1) {
        println!("info = {s}");
    }
}
# Ok::<(), oxyroot::Error>(())
```

See also [`oxyroot/examples/read_tree.rs`](../oxyroot/examples/read_tree.rs) and [`oxyroot/examples/derive_tree.rs`](../oxyroot/examples/derive_tree.rs).
