//! Read a `TTree` from a `.root` file, print its schema, and iterate over
//! branches of `i32`, `f32`, and `String`.

use oxyroot::RootFile;
use std::path::PathBuf;

fn main() -> oxyroot::Result<()> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/from_uproot/data/simple.root");

    let mut file = RootFile::open(path)?;
    let tree = file.get_tree("tree")?;

    // Print branch names, C++ types, and oxyroot Rust interpretations.
    tree.show();

    let ones: Vec<i32> = tree
        .branch("one")
        .unwrap()
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;
    let twos: Vec<f32> = tree
        .branch("two")
        .unwrap()
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;
    let threes: Vec<String> = tree
        .branch("three")
        .unwrap()
        .as_iter::<String>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    for ((o, t), s) in ones.iter().zip(twos.iter()).zip(threes.iter()) {
        println!("one={o}, two={t}, three={s:?}");
    }

    Ok(())
}
