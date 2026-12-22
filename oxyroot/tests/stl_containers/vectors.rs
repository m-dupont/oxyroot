//! Read-back tests for `std::vector` branches (1D, nested, vector<set>).

use anyhow::Result;
use log::trace;
use oxyroot::RootFile;
use std::collections::HashSet;

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_int32() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_int32").unwrap().item_type_name(),
        "vector<int32_t>"
    );

    assert_eq!(
        tree.branch("vector_int32").unwrap().interpretation(),
        "Vec<i32>"
    );

    let v = tree
        .branch("vector_int32")
        .expect("No branch vector_int32")
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(
        v,
        [
            vec![1],
            vec![1, 2],
            vec![1, 2, 3],
            vec![1, 2, 3, 4],
            vec![1, 2, 3, 4, 5]
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_string() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_string").unwrap().item_type_name(),
        "vector<string>"
    );
    assert_eq!(
        tree.branch("vector_string").unwrap().interpretation(),
        "Vec<String>"
    );

    let v = tree
        .branch("vector_string")
        .expect("No branch vector_string")
        .as_iter::<Vec<String>>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(
        v,
        [
            vec!["one"],
            vec!["one", "two"],
            vec!["one", "two", "three"],
            vec!["one", "two", "three", "four"],
            vec!["one", "two", "three", "four", "five"]
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_tstring() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_tstring").unwrap().item_type_name(),
        "vector<TString>"
    );
    assert_eq!(
        tree.branch("vector_tstring").unwrap().interpretation(),
        "Vec<TString>"
    );

    let v = tree
        .branch("vector_tstring")
        .expect("No branch vector_tstring")
        .as_iter::<Vec<String>>()?
        .collect::<oxyroot::Result<Vec<_>>>()?;

    assert_eq!(
        v,
        [
            vec!["one"],
            vec!["one", "two"],
            vec!["one", "two", "three"],
            vec!["one", "two", "three", "four"],
            vec!["one", "two", "three", "four", "five"]
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_vector_i32() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_vector_int32").unwrap().item_type_name(),
        "vector<vector<int32_t>>"
    );
    assert_eq!(
        tree.branch("vector_vector_int32").unwrap().interpretation(),
        "Vec<Vec<i32>>"
    );

    let v = tree
        .branch("vector_vector_int32")
        .expect("No branch vector_vector_int32")
        .as_iter::<Vec<Vec<i32>>>()?
        .map(|a| a.map(|v| v.to_vec()))
        .collect::<oxyroot::Result<Vec<_>>>()?;

    trace!("v = {:?}", v);

    assert_eq!(
        v,
        [
            vec![vec![1]],
            vec![vec![1], vec![1, 2]],
            vec![vec![1], vec![1, 2], vec![1, 2, 3]],
            vec![vec![1], vec![1, 2], vec![1, 2, 3], vec![1, 2, 3, 4]],
            vec![
                vec![1],
                vec![1, 2],
                vec![1, 2, 3],
                vec![1, 2, 3, 4],
                vec![1, 2, 3, 4, 5],
            ],
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_vector_string() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_vector_string")
            .unwrap()
            .item_type_name(),
        "vector<vector<string>>"
    );
    assert_eq!(
        tree.branch("vector_vector_string")
            .unwrap()
            .interpretation(),
        "Vec<Vec<String>>"
    );

    let v = tree
        .branch("vector_vector_string")
        .expect("No branch vector_vector_string")
        .as_iter::<Vec<Vec<String>>>()?
        .map(|a| a.map(|v| v.to_vec()))
        .collect::<oxyroot::Result<Vec<_>>>()?;

    trace!("v = {:?}", v);

    assert_eq!(
        v,
        [
            vec![vec!["one"]],
            vec![vec!["one"], vec!["one", "two"]],
            vec![vec!["one"], vec!["one", "two"], vec!["one", "two", "three"]],
            vec![
                vec!["one"],
                vec!["one", "two"],
                vec!["one", "two", "three"],
                vec!["one", "two", "three", "four"],
            ],
            vec![
                vec!["one"],
                vec!["one", "two"],
                vec!["one", "two", "three"],
                vec!["one", "two", "three", "four"],
                vec!["one", "two", "three", "four", "five"],
            ]
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_vector_tstring() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_vector_tstring")
            .unwrap()
            .item_type_name(),
        "vector<vector<TString>>"
    );

    assert_eq!(
        tree.branch("vector_vector_tstring")
            .unwrap()
            .interpretation(),
        "Vec<Vec<TString>>"
    );

    let v = tree
        .branch("vector_vector_tstring")
        .expect("No branch vector_vector_tstring")
        .as_iter::<Vec<Vec<String>>>()?
        .map(|a| a.map(|v| v.to_vec()))
        .collect::<oxyroot::Result<Vec<_>>>()?;

    trace!("v = {:?}", v);

    assert_eq!(
        v,
        [
            vec![vec!["one"]],
            vec![vec!["one"], vec!["one", "two"]],
            vec![vec!["one"], vec!["one", "two"], vec!["one", "two", "three"]],
            vec![
                vec!["one"],
                vec!["one", "two"],
                vec!["one", "two", "three"],
                vec!["one", "two", "three", "four"],
            ],
            vec![
                vec!["one"],
                vec!["one", "two"],
                vec!["one", "two", "three"],
                vec!["one", "two", "three", "four"],
                vec!["one", "two", "three", "four", "five"],
            ]
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_set_int32() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_set_int32").unwrap().item_type_name(),
        "vector<set<int32_t>>"
    );
    assert_eq!(
        tree.branch("vector_set_int32").unwrap().interpretation(),
        "Vec<HashSet<i32>>"
    );

    let v = tree
        .branch("vector_set_int32")
        .expect("No branch vector_set_int32")
        .as_iter::<Vec<HashSet<i32>>>()?
        .map(|a| a.map(|v| v.to_vec()))
        .collect::<oxyroot::Result<Vec<_>>>()?;

    trace!("v = {:?}", v);

    assert_eq!(
        v,
        [
            vec![HashSet::from([1])],
            vec![HashSet::from([1]), HashSet::from([1, 2])],
            vec![
                HashSet::from([1]),
                HashSet::from([1, 2]),
                HashSet::from([1, 2, 3])
            ],
            vec![
                HashSet::from([1]),
                HashSet::from([1, 2]),
                HashSet::from([1, 2, 3]),
                HashSet::from([1, 2, 3, 4])
            ],
            vec![
                HashSet::from([1]),
                HashSet::from([1, 2]),
                HashSet::from([1, 2, 3]),
                HashSet::from([1, 2, 3, 4]),
                HashSet::from([1, 2, 3, 4, 5]),
            ],
        ]
    );

    Ok(())
}

#[test]
#[allow(non_snake_case)]
fn tree_with_stl_containers__vector_set_string() -> Result<()> {
    // From https://raw.githubusercontent.com/scikit-hep/scikit-hep-testdata/main/dev/make-root/stl_containers.C

    let s = "tests/stl_containers/stl_containers.root";

    // RootFile::open("old.root").unwrap();
    let mut f = RootFile::open(s)?;

    f.keys_name().map(|k| trace!("key = {}", k)).for_each(drop);

    let tree = f.get_tree("tree")?;

    assert_eq!(
        tree.branch("vector_set_string").unwrap().item_type_name(),
        "vector<set<string>>"
    );
    assert_eq!(
        tree.branch("vector_set_string").unwrap().interpretation(),
        "Vec<HashSet<String>>"
    );

    let v = tree
        .branch("vector_set_string")
        .expect("No branch vector_set_string")
        .as_iter::<Vec<HashSet<String>>>()?
        .map(|a| a.map(|v| v.to_vec()))
        .collect::<oxyroot::Result<Vec<_>>>()?;

    trace!("v = {:?}", v);

    let good = [
        vec![HashSet::from(["one"])],
        vec![HashSet::from(["one"]), HashSet::from(["one", "two"])],
        vec![
            HashSet::from(["one"]),
            HashSet::from(["one", "two"]),
            HashSet::from(["one", "three", "two"]),
        ],
        vec![
            HashSet::from(["one"]),
            HashSet::from(["one", "two"]),
            HashSet::from(["one", "three", "two"]),
            HashSet::from(["four", "one", "three", "two"]),
        ],
        vec![
            HashSet::from(["one"]),
            HashSet::from(["one", "two"]),
            HashSet::from(["one", "three", "two"]),
            HashSet::from(["four", "one", "three", "two"]),
            HashSet::from(["five", "four", "one", "three", "two"]),
        ],
    ];

    v.iter()
        .zip(good.iter())
        .for_each(|(row_read, row_provided)| {
            row_provided
                .iter()
                .zip(row_provided.iter())
                .for_each(|(set_read, set_provided)| {
                    assert_eq!(set_read, set_provided);
                });

            trace!("row_read = {:?}", row_read);
            trace!("row_provided = {:?}", row_provided);
        });

    Ok(())
}
