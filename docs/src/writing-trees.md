# Writing TTrees & Custom Structs

## Which Writer Should I Use?

| API | Data source | Schema | Best for |
|---|---|---|---|
| `WriterTree` (`new_branch`) | Iterators / collections (`IntoIterator`) | Static (compile-time) | Existing slices/vecs, ranges, or split `#[derive(Marshaler)]` structs |
| `TreeFiller` | Event-by-event push (`fill`, `fill_batch`, `fill_iter`) | Static (`#[derive(WriteToTree)]`) | Simulation/analysis loops writing typed rows with optional `auto_save` checkpoints |
| `DynamicTreeFiller` | Event-by-event push (`push`, `end_row`) | Runtime (`add_column::<T>`) | Geant4-style ntuples where columns are configured dynamically |

For choosing where `WriterTree` writes:

| Method | Target location | Key name | When to use |
|---|---|---|---|
| `tree.write(&mut file)` | File root directory | Tree's own name | Flat files |
| `tree.write_at(&mut file, "mc/jets")` | Nested path (auto-creates dirs) | Last path segment (`"jets"`) | One-shot write into a subdirectory |
| `tree.write_in(&mut dir)` | Existing `Directory` handle | Tree's own name | Writing several objects into one directory handle |

## Writing Individual Branches (`WriterTree`)

`WriterTree::new_branch` accepts any [`IntoIterator`] whose items implement `Marshaler` (collections like `vec![...]`, arrays `[...]`, ranges `0..100`, or iterators borrowing local data like `xs.iter().copied()`):

```rust,no_run
use oxyroot::{RootFile, WriterTree};

let mut file = RootFile::create("/tmp/out.root")?;
let mut tree = WriterTree::new("events");

tree.new_branch("id", 0..100_i32);
tree.new_branch("energy", (0..100).map(|i| i as f64 * 0.5));
tree.new_branch("tag", (0..100).map(|i| format!("evt_{i}")));
tree.new_branch("hits", (0..100).map(|i| vec![i, i + 1]));

tree.write(&mut file)?; // or `tree.write_at(&mut file, "a/b/events")?` / `tree.write_in(&mut dir)?`
file.close()?; // or `file.finish()?;` to consume `file`
# Ok::<(), oxyroot::Error>(())
```

> **Note:** Dropping a writable `RootFile` also performs best-effort finalization automatically, though calling `file.close()?` or `file.finish()?` explicitly is still recommended so any I/O error is returned rather than ignored.

### Supported Types on Write

- All Rust numeric primitives (`i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`) and `bool` (`TLeafO`)
- `String` (written as `char*` for top-level branches, or `std::string` inside derived `Marshaler` structs)
- Fixed-size arrays `[T; N]`
- `Vec<T>` (written as `std::vector<T>`, including `Vec<String>` and `Vec<bool>`)
- Custom structs deriving `Marshaler`: a splittable struct is written as a split (columnar) `TBranchElement` hierarchy at `DEFAULT_SPLIT_LEVEL` (`99`) — see the [split-writing section](#writing-custom-structs-as-split-columnar-branches-new_branch_with_split) — while a struct carrying a field ROOT's split writer cannot represent (for instance a `Vec<Inner>` whose element struct has a nested-struct field) transparently falls back to the unsplit `TBranchElement` with `TStreamerInfo`. `new_branch` never panics and never errors; pass `split_level <= 0` to `new_branch_with_split` to force the unsplit layout for a splittable struct.

## Writing Multiple Branches from a Struct (`WriteToTree`)

With `features = ["derive"]`:

```rust,no_run
use oxyroot::{RootFile, WriteToTree, WriterTree};

#[derive(WriteToTree)]
struct Particle {
    px: f64,
    py: f64,
    pdg: i32,
}

let particles = vec![
    Particle { px: 1.0, py: -0.5, pdg: 11 },
    Particle { px: -2.0, py: 3.5, pdg: -13 },
];

let mut file = RootFile::create("/tmp/particles.root")?;
let mut tree = WriterTree::new("particles");
Particle::to_tree(particles, &mut tree)?;
tree.write(&mut file)?;
file.close()?;
# Ok::<(), oxyroot::Error>(())
```

## Writing Custom Structs as `TBranchElement` (`#[derive(Marshaler)]`)

`WriterTree::new_branch` writes a splittable custom struct as a split (columnar) hierarchy at `DEFAULT_SPLIT_LEVEL` (`99`, the ROOT `Unroll` convention) — see the [split-writing section](#writing-custom-structs-as-split-columnar-branches-new_branch_with_split) below — and transparently falls back to the unsplit `TBranchElement` for a struct carrying a field ROOT's split writer cannot represent. To force the **single** unsplit (`splitlevel = 0`) `TBranchElement` layout for a splittable struct, use `new_branch_with_split(name, events, 0)`:

```rust,no_run
use oxyroot::{Marshaler, RootFile, WriterTree};

#[derive(Marshaler)]
#[oxyroot(class_name = "Vertex")]
struct Vertex {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Marshaler)]
#[oxyroot(class_name = "RecoEvent")]
struct RecoEvent {
    id: i32,
    label: String,
    momentum: [f32; 3],
    #[oxyroot(rename = "trackPt")]
    track_pt: Vec<f32>,
    primary_vertex: Vertex,
}

let mut file = RootFile::create("/tmp/reco.root")?;
let mut tree = WriterTree::new("T");
let events: Vec<RecoEvent> = vec![/* RecoEvent { ... } */];
// `split_level = 0` forces the unsplit layout.
tree.new_branch_with_split("event", events, 0)?;
tree.write(&mut file)?;
file.close()?;
# Ok::<(), oxyroot::Error>(())
```

Supported field types inside `#[derive(Marshaler)]`:

- Primitives (`i8`..`u64`, `f32`, `f64`, `bool`)
- `String` (`std::string`)
- Fixed arrays `[T; N]`
- `Vec<T>` (including `Vec<String>` and `Vec<bool>`)
- Nested structs that also derive/implement `Marshaler`, as well as `[Inner; N]` and `Vec<Inner>`

## Writing Custom Structs as Split (Columnar) Branches (`new_branch_with_split`)

`WriterTree::new_branch` applies this split columnar layout by default at `DEFAULT_SPLIT_LEVEL` (`99`) for every splittable custom struct; `WriterTree::new_branch_with_split(name, events, split_level)` is its explicit counterpart, writing a custom struct as ROOT's split columnar layout: a parent `TBranchElement` plus one child `TBranchElement` and `TLeafElement` (with independent baskets) per struct field. The output matches ROOT's own split writing (verified against ROOT 6.32/6.40): readable both by whole-struct `SetBranchAddress`-style access (child branches reference the class `TStreamerInfo`) and by columnar access — `tree.branch("id")` / `tree.branch("pos[3]")` in oxyroot, and ROOT's `TTreeReader` / `TTreeReaderArray` API for `String` / `Vec<T>` children (ROOT's `SetBranchAddress` does not bind a `std::vector<T>*` address on a split `TBranchElement` child).

```rust,no_run
use oxyroot::{Marshaler, RootFile, WriterTree};

#[derive(Marshaler)]
struct Hit {
    id: i32,
    energy: f32,
    pos: [f32; 3],
}

let mut file = RootFile::create("/tmp/split.root")?;
let mut tree = WriterTree::new("T");
let hits: Vec<Hit> = vec![Hit { id: 1, energy: 2.5, pos: [1.0, 2.0, 3.0] }];
// `split_level >= 1` enables split writing (`new_branch` defaults to 99);
// `<= 0` forces the unsplit `TBranchElement` layout.
tree.new_branch_with_split("hits", hits, 1)?;
tree.write(&mut file)?;
file.close()?;
# Ok::<(), oxyroot::Error>(())
```

Constraints:

- Supported field types: primitives, 1D fixed-size arrays `[T; N]` of primitives, `String`, 1D `Vec<T>` of primitives or `String`, and nested custom structs (any depth, e.g. `Outer -> Mid -> Inner`) including `[Inner; N]` fixed arrays of structs. A `Vec<Inner>` field (a vector of custom structs) is split at `split_level >= 2` into ROOT's `kSTLNode` count branch plus one `kSTLMemberNode` column branch per splittable element field (a primitive, a `[T; N]` of primitives or a `String`), at any nesting depth; at `split_level = 1` it stays a single unsplit leaf. An element field of an unsupported kind (a nested struct, a `[Sub; N]` array or a `Vec<T>`) returns `Err` (no panic, no silent downgrade), as does a non-struct top-level type.
- Nested structs with `split_level >= 2` become `kObjectNode` branches carrying the parent class `TStreamerInfo`; inside a `kObjectNode`, all fields are fully split into `split_level = 0` leaf columns with dot-joined names (`"primary.det"`, `"mid.inner.edep"`). An `[Inner; N]` field is written as a single unsplit leaf (`[T; N]`-style, `fStreamerType = 82`). With `split_level = 1`, nested structs are written as unsplit children like `#[derive(Marshaler)]` branches.
- Child branch names follow ROOT's `Unroll` convention: a parent named `"hits"` produces bare children (`"id"`, `"pos[3]"`); a parent named `"hits."` (trailing dot) produces dotted children (`"hits.id"`, `"hits.pos[3]"`).
- Child branches can have more than one basket; the tree's basket size applies per child.

## Basket Size

- `tree.set_basket_size(64 * 1024)` or `WriterTree::new("T").with_basket_size(...)` configures the basket size for subsequent branches (clamped to ROOT's 100-byte minimum; default `32 * 1024`).

## Streaming Push API (`TreeFiller` & `DynamicTreeFiller`)

For event-by-event loops (such as Geant4 simulations) where entries are not known ahead of time as an iterator, use [`TreeFiller`](https://docs.rs/oxyroot/latest/oxyroot/struct.TreeFiller.html) (typed rows via `#[derive(WriteToTree)]`) or [`DynamicTreeFiller`](https://docs.rs/oxyroot/latest/oxyroot/struct.DynamicTreeFiller.html) (runtime schema).

### Typed Rows with `TreeFiller`

```rust
use oxyroot::{RootFile, TreeFiller, WriteToTree};

#[derive(WriteToTree)]
struct Hit {
    id: i32,
    energy: f64,
}

let path = std::env::temp_dir().join("oxyroot_doc_tree_filler.root");
let mut file = RootFile::create(&path)?;
let mut filler = TreeFiller::<Hit>::new(&mut file, "hits")?;

for id in 0..10_i32 {
    filler.fill(&Hit {
        id,
        energy: f64::from(id) * 1.5,
    })?;
}

filler.auto_save()?; // optional incremental TTree checkpoint
filler.finish()?;
file.close()?;
let _ = std::fs::remove_file(&path);
# Ok::<(), oxyroot::Error>(())
```

### Runtime Schema with `DynamicTreeFiller`

```rust
use oxyroot::{DynamicTreeFiller, RootFile};

let path = std::env::temp_dir().join("oxyroot_doc_dynamic_filler.root");
let mut file = RootFile::create(&path)?;
let mut filler = DynamicTreeFiller::new(&mut file, "events")?;
let col_id = filler.add_column::<i32>("id")?;
let col_e = filler.add_column::<f64>("energy")?;

for id in 0..10_i32 {
    filler.push(col_id, &id)?;
    filler.push(col_e, &(f64::from(id) * 1.5))?;
    filler.end_row()?;
}

filler.auto_save()?; // optional incremental TTree checkpoint
filler.finish()?;
file.close()?;
let _ = std::fs::remove_file(&path);
# Ok::<(), oxyroot::Error>(())
```

## Large Files (`> 2 GiB`)

Files created with `RootFile::create` or `RootFile::create_with_compression` **automatically promote** to ROOT's 64-bit layout (`fVersion >= 1_000_000`, `fUnits = 8`, `TKey` v4, 64-bit `TDirectoryFile` and `TFree`) as soon as they exceed `kStartBigFile` (`2_000_000_000` bytes). No special constructor is required, matching ROOT, uproot, and groot.

See [`oxyroot/examples/write_tree.rs`](../oxyroot/examples/write_tree.rs), [`oxyroot/examples/derive_tree.rs`](../oxyroot/examples/derive_tree.rs), [`oxyroot/examples/create_file_with_derive.rs`](../oxyroot/examples/create_file_with_derive.rs), [`oxyroot/examples/custom_struct_marshaler.rs`](../oxyroot/examples/custom_struct_marshaler.rs), and [`oxyroot/examples/split_struct_marshaler.rs`](../oxyroot/examples/split_struct_marshaler.rs).
