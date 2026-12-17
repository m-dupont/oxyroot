# Writing TTrees & Custom Structs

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
- Custom structs deriving `Marshaler` (written as unsplit `TBranchElement` with `TStreamerInfo`)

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

To write a struct into a **single** unsplit (`splitlevel = 0`) `TBranchElement` branch readable directly by ROOT (generating ROOT-compatible `TStreamerInfo` checksums and metadata):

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
tree.new_branch("event", events);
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

## Basket Size & Progress Callbacks

- `tree.set_basket_size(64 * 1024)` or `WriterTree::new("T").with_basket_size(...)` configures the basket size for subsequent branches (clamped to ROOT's 100-byte minimum; default `32 * 1024`).
- `tree.add_callback(Box::new(|state| { ... }))` notifies you before/after each entry and branch via `StateCallBack`.

See [`oxyroot/examples/write_tree.rs`](../oxyroot/examples/write_tree.rs), [`oxyroot/examples/derive_tree.rs`](../oxyroot/examples/derive_tree.rs), and [`oxyroot/examples/custom_struct_marshaler.rs`](../oxyroot/examples/custom_struct_marshaler.rs).
