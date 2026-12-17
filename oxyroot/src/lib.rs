/*!
This crate provides a pure-Rust interface to read and write data in the CERN [ROOT](https://root.cern/) `.root` binary file format,
covering `TTree`/`Branch` datasets and `TH1D` 1-D histograms.
It is inspired by [groot](https://pkg.go.dev/go-hep.org/x/hep/groot) (Go) and [uproot](https://github.com/scikit-hep/uproot5) (Python).

# Reading and Writing `TTree`s

The `TTree` API is iterator-based:
- By branch:
  - [`Branch::as_iter`](Branch::as_iter) reads a branch into any type implementing [`Unmarshaler`].
  - [`WriterTree::new_branch`](WriterTree::new_branch) registers an iterator or collection (`IntoIterator`) whose items implement [`Marshaler`], and [`WriterTree::write`](WriterTree::write) writes the tree to a [`RootFile`].
- By struct across multiple branches, using [`ReadFromTree`] and [`WriteToTree`] (which can be derived with `features = ["derive"]`).
- By unsplit `TBranchElement` struct, using [`Marshaler`] (also derivable with `features = ["derive"]`).

# Reading and Writing `TH1D` Histograms

[`TH1D`] (with [`TAxis`]) can be created with uniform or variable binning, filled with unit or weighted entries (with automatic `sumw2` tracking), labeled, written with [`TH1D::write`](TH1D::write) or [`RootFile::put`](RootFile::put), and read back with [`RootFile::get_th1d`](RootFile::get_th1d) or [`RootFile::get`](RootFile::get). Interior bin accessors are 0-based (`0..nbins`), with [`TH1D::underflow`](TH1D::underflow) and [`TH1D::overflow`](TH1D::overflow) exposed separately.

# Subdirectories (`TDirectoryFile`)

Hierarchical paths such as `"mc/jets/pt"` work directly with [`RootFile::get`], [`RootFile::get_tree`], [`RootFile::get_th1d`], [`RootFile::put`], and [`WriterTree::write_at`]. For directory navigation or listing, use [`RootFile::dir`] and [`RootFile::mkdir`] to obtain a [`Directory`] handle.

# Opening from Memory or Custom Readers

Besides local files via [`RootFile::open`], use [`RootFile::from_bytes`] for in-memory byte buffers (`Vec<u8>`, `&'static [u8]`, `Arc<[u8]>`, ...) or [`RootFile::from_reader`] for any [`std::io::Read`] + [`std::io::Seek`] source.

# Compression

[`RootFile::create`] defaults to [`Compression::Zlib(1)`](Compression::Zlib). Use [`RootFile::create_with_compression`] or [`RootFile::set_compression`] to select [`Compression::None`], [`Compression::Zlib`], [`Compression::Lzma`], [`Compression::Lz4`], or [`Compression::Zstd`].

# Error Handling

All public fallible operations return [`Result<T>`](Result) with the unified [`Error`] enum, so `?` works seamlessly across [`RootFile`], [`ReaderTree`], [`WriterTree`], [`Branch`], and [`TH1D`].

# Example: Iter over a branch tree containing `i32` values

```rust
use oxyroot::RootFile;
let s = "examples/from_uproot/data/simple.root";
let tree = RootFile::open(s).expect("Can not open file").get_tree("tree").unwrap();
let one = tree.branch("one").unwrap().as_iter::<i32>().expect("wrong type");
one.for_each(|v| println!("v = {v}"));
```

# Example: Read custom struct from branches

```no_run
use oxyroot::{ReadFromTree, RootFile};

#[derive(ReadFromTree)]
struct MyStruct {
     a: i32,     // will be read from branch "a" as 32 bits integer
     s: String,  // will be read from branch "s" as String
}
let tree = RootFile::open("in.root").unwrap().get_tree("tree").unwrap();
MyStruct::from_tree(&tree).unwrap().for_each(|m: MyStruct| { /* do something with m */ });
```

More information and examples here: [`ReadFromTree`].

# Example: Show branches from a tree

```rust
use oxyroot::RootFile;
let s = "examples/from_uproot/data/simple.root";
let tree = RootFile::open(s).expect("Can not open file").get_tree("tree").unwrap();
tree.show();
```

will display

```ignore
name                           | typename                       | interpretation
-------------------------------+-------------------------------+-------------------------------
one                            | int32_t                        | i32
two                            | float                          | f32
three                          | char*                          | String
```

# Example: Write `i32` values in a branch

```rust
use oxyroot::{RootFile, WriterTree};
let s = "/tmp/oxyroot_doctest_simple.root";
let mut file = RootFile::create(s).expect("Can not create file");
let mut tree = WriterTree::new("mytree");
let it = 0..15;
tree.new_branch("it", it);
tree.write(&mut file).expect("Can not write tree");
file.close().expect("Can not close file");
# std::fs::remove_file(s).ok();
```

# Example: Write and read a `TH1D` histogram

```rust
use oxyroot::{RootFile, TH1D};

let s = "/tmp/oxyroot_doctest_hist.root";
{
    let mut file = RootFile::create(s).expect("Can not create file");
    let mut hist = TH1D::new("h1", "Example;x;Counts", 4, 0.0, 4.0);
    hist.fill(0.5);
    hist.fill_weight(2.5, 2.0);
    hist.write(&mut file).expect("Can not write histogram");
    file.close().expect("Can not close file");
}

let mut file = RootFile::open(s).expect("Can not open file");
let hist = file.get_th1d("h1").expect("Can not read histogram");
assert_eq!(hist.values(), &[1.0, 0.0, 2.0, 0.0]);
# std::fs::remove_file(s).ok();
```

# Example: Iter over a branch tree containing `Vec<i32>` (aka `std::vector<int32_t>`) values

```rust
use oxyroot::RootFile;
let s = "tests/stl_containers/stl_containers.root";
let tree = RootFile::open(s).expect("Can not open file").get_tree("tree").unwrap();
let vector_int32 = tree.branch("vector_int32")
                   .unwrap().as_iter::<Vec<i32>>().expect("wrong type")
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

# Which types can be read from a branch?

## Primitives and C++ STL standards

oxyroot can iterate over branches which contain:
- primitive types like `i32`, `f64`, `bool`, ...
- `String` (from `TString`, `char*`, or `std::string`)
- `Vec<T>` (from `std::vector` or array)
- `HashMap<K, V>` and `HashSet<T>`

| C++ | Rust |
|---------|---------|
| `std::string` | [`String`] |
| `std::vector` | [`Vec`] |
| `std::map` | [`HashMap`](std::collections::HashMap) |
| `std::set` | [`HashSet`](std::collections::HashSet) |
| `T*` | [`Slice<T>`](Slice) |
| `T[N]` | [`array`] |
| `TString` | [`String`] |

Examples can be found in tests.

## Structures

Structures serialized in a `Branch` can also be read with custom parsing closures:

```C++
struct sd_t {
         Int_t a;
         Int_t b;
};

sd_t sd;
tree->Branch("v_i", &sd, 3200000, 0);
```

The `sd` struct can be read with code like this:

```no_run
use oxyroot::{RBuffer, RootFile};

struct Sd {
    a: i32,
    b: i32,
}

let parse = |r: &mut RBuffer| Sd {
    a: r.read_i32().unwrap(),
    b: r.read_i32().unwrap(),
};

let s = "tests_data/doc/struct_sd.root";
let tree = RootFile::open(s).expect("Can not open file").get_tree("T").unwrap();

let mut b = tree.branch("v_i").unwrap().get_basket(parse);

for _ in -10..10 {
    let _sd = b.next().unwrap();
}
```

# Which types can be written to a branch?

oxyroot can write branches containing:
- Primitive types (`i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64`, `bool`)
- `String` (written as `char*` for top-level branches, or `std::string` inside derived structs)
- Fixed-size arrays `[T; N]`
- `Vec<T>` (written as `std::vector<T>`, including `Vec<String>` and `Vec<bool>`)
- Custom structs implementing [`Marshaler`] (via `#[derive(Marshaler)]` with `features = ["derive"]`), including nested structs, `[Inner; N]`, and `Vec<Inner>`
- `HashMap` (not yet implemented for writing)
 */

#![allow(dead_code)]
#![deny(unused_must_use)]
// #![deny(unused_imports)]

// Show which crate feature enables conditionally compiled APIs in documentation.
#![cfg_attr(doc_cfg, feature(doc_cfg))]

extern crate core;

mod error;
pub mod rbase;

mod rbytes;
mod rcolors;
mod rcompress;
pub mod rcont;
mod rdict;
pub mod rhist;
mod riofs;
mod rmeta;
mod root;
pub mod rtree;
mod rtypes;
mod rusty;
mod rvers;
mod utils;

pub use rcompress::Compression;
pub use rcompress::Error as CompressionError;
pub use rhist::{TAxis, TH1D};
pub use riofs::file::RootFile;
pub use riofs::KeyInfo;
pub use riofs::{Directory, ReadableObject, WritableObject};
pub use rtree::branch::Branch;
pub use rtree::tree::reader::ReaderTree;

pub use rtree::tree::traits::ReadFromTree;
pub use rtree::tree::traits::ReadFromTreeResult;
pub use rtree::tree::traits::WriteToTree;

pub use rtree::tree::WriterTree;
// pub use rtree::tree::Tree;

pub use rbytes::rbuffer::RBuffer;
pub use rbytes::Unmarshaler;
pub use rbytes::UnmarshalerInto;

pub use rbytes::Error as MarshallerError;
pub use rbytes::Marshaler;
pub use rbytes::Result as MarshallerResult;

#[doc(hidden)]
pub use rbytes::MarshallerKind;
#[doc(hidden)]
pub use rbytes::NestedStructInfo;
#[doc(hidden)]
pub use rbytes::StructField;
#[doc(hidden)]
pub use rbytes::StructVecElement;

#[doc(hidden)]
pub use rbytes::wbuffer::WBuffer;

pub use rusty::SizedSlice;
pub use rusty::Slice;

pub use root::traits::Named;
pub use root::traits::Object;

pub use error::Error;
pub use error::Result;

/// Derive macro available if oxyroot is built with `features = ["derive"]`.
#[cfg(feature = "derive")]
#[cfg_attr(doc_cfg, doc(cfg(feature = "derive")))]
pub use oxyroot_derive::{Marshaler, ReadFromTree, WriteToTree};

pub use rtree::tree::branch_name::BranchName;
pub use rtree::tree::StateCallBack;

#[cfg(doctest)]
mod doc_tests {
    #[doc = include_str!("../../readme.md")]
    mod readme {}

    #[doc = include_str!("../../docs/src/compression.md")]
    mod compression {}

    #[doc = include_str!("../../docs/src/histograms.md")]
    mod histograms {}

    #[doc = include_str!("../../docs/src/from-root-and-uproot.md")]
    mod from_root_and_uproot {}

    #[cfg(feature = "derive")]
    #[doc = include_str!("../../docs/src/reading-trees.md")]
    mod reading_trees {}

    #[cfg(feature = "derive")]
    #[doc = include_str!("../../docs/src/writing-trees.md")]
    mod writing_trees {}
}
