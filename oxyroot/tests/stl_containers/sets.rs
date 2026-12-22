//! Read-back tests for `std::set` branches.

use anyhow::Result;
use log::trace;
use oxyroot::RootFile;
use std::collections::HashSet;

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__set_int32() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("set_int32").unwrap().item_type_name(),
        "set<int32_t>"
    );
    assert_eq!(
        tree.branch("set_int32").unwrap().interpretation(),
        "HashSet<i32>"
    );

    let v = tree
        .branch("set_int32")
        .expect("No branch set_int32")
        .as_iter::<HashSet<i32>>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(
        v,
        [
            HashSet::from([1]),
            HashSet::from([1, 2]),
            HashSet::from([1, 2, 3]),
            HashSet::from([1, 2, 3, 4]),
            HashSet::from([1, 2, 3, 4, 5])
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__set_string() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("set_string").unwrap().item_type_name(),
        "set<string>"
    );
    assert_eq!(
        tree.branch("set_string").unwrap().interpretation(),
        "HashSet<String>"
    );

    let v = tree
        .branch("set_string")
        .expect("No branch set_string")
        .as_iter::<HashSet<String>>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(
        v,
        [
            HashSet::from(["one"].map(|s| s.to_string())),
            HashSet::from(["one", "two"].map(|s| s.to_string())),
            HashSet::from(["one", "two", "three"].map(|s| s.to_string())),
            HashSet::from(["one", "two", "three", "four"].map(|s| s.to_string())),
            HashSet::from(["one", "two", "three", "four", "five"].map(|s| s.to_string()))
        ]
    );

    Ok(())
}
