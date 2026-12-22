//! Read-back tests for the `string` / `tstring` scalar branches.

use anyhow::Result;
use log::trace;
use oxyroot::RootFile;

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__string() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(tree.branch("string").unwrap().item_type_name(), "string");
    assert_eq!(tree.branch("string").unwrap().interpretation(), "String");

    let v = tree
        .branch("string")
        .expect("No branch string")
        .as_iter::<String>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(v, ["one", "two", "three", "four", "five"]);

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__tstring() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(tree.branch("tstring").unwrap().item_type_name(), "TString");
    assert_eq!(tree.branch("tstring").unwrap().interpretation(), "TString");

    let v = tree
        .branch("tstring")
        .expect("No branch string")
        .as_iter::<String>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(v, ["one", "two", "three", "four", "five"]);

    Ok(())
}
