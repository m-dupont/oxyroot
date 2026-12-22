#![cfg(feature = "derive")]

use oxyroot::{Error, ReadFromTree, RootFile, WriteToTree, WriterTree};
use std::path::PathBuf;

fn temp_root_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "oxyroot_fallible_derive_{}_{}.root",
        label,
        std::process::id()
    ))
}

#[derive(Debug, PartialEq, Clone, ReadFromTree, WriteToTree)]
struct FlatRow {
    id: i32,
    val: f64,
}

#[derive(Debug, PartialEq, Clone, ReadFromTree, WriteToTree)]
struct VarRow {
    id: i32,
    name: String,
    xs: Vec<f32>,
}

#[derive(Debug, PartialEq, Clone, ReadFromTree)]
struct Inner {
    a: i32,
    b: String,
}

#[derive(Debug, PartialEq, Clone, ReadFromTree)]
struct Outer {
    inner: Inner,
    tag: i32,
}

#[derive(Debug, ReadFromTree)]
struct WrongTypeRow {
    id: f64,
    val: f64,
}

#[test]
fn try_from_tree_parity_flat_var_and_nested() {
    let path = temp_root_path("parity");
    let _ = std::fs::remove_file(&path);

    let flat_expected = vec![
        FlatRow { id: 1, val: 1.5 },
        FlatRow { id: 2, val: -2.25 },
        FlatRow { id: 3, val: 42.0 },
    ];
    let var_expected = vec![
        VarRow {
            id: 10,
            name: "alpha".to_string(),
            xs: vec![1.0, 2.0],
        },
        VarRow {
            id: 20,
            name: "beta".to_string(),
            xs: vec![],
        },
        VarRow {
            id: 30,
            name: "gamma".to_string(),
            xs: vec![3.5],
        },
    ];
    let nested_expected = vec![
        Outer {
            inner: Inner {
                a: 7,
                b: "one".to_string(),
            },
            tag: 100,
        },
        Outer {
            inner: Inner {
                a: -8,
                b: "two".to_string(),
            },
            tag: 200,
        },
    ];

    {
        let mut f = RootFile::create(&path).expect("create root file");

        let mut t_flat = WriterTree::new("flat");
        FlatRow::to_tree(flat_expected.clone(), &mut t_flat).expect("write flat");
        t_flat.write(&mut f).expect("flush flat");

        let mut t_var = WriterTree::new("var");
        VarRow::to_tree(var_expected.clone(), &mut t_var).expect("write var");
        t_var.write(&mut f).expect("flush var");

        let mut t_nested = WriterTree::new("nested");
        t_nested.new_branch(
            "inner.a",
            nested_expected
                .iter()
                .map(|r| r.inner.a)
                .collect::<Vec<_>>(),
        );
        t_nested.new_branch(
            "inner.b",
            nested_expected
                .iter()
                .map(|r| r.inner.b.clone())
                .collect::<Vec<_>>(),
        );
        t_nested.new_branch(
            "tag",
            nested_expected.iter().map(|r| r.tag).collect::<Vec<_>>(),
        );
        t_nested.write(&mut f).expect("flush nested");

        f.finish().expect("finish file");
    }

    {
        let mut f = RootFile::open(&path).expect("open root file");

        let t_flat = f.get_tree("flat").expect("get flat");
        let legacy: Vec<FlatRow> = FlatRow::from_tree(&t_flat).expect("from_tree").collect();
        let fallible: Vec<FlatRow> = FlatRow::try_from_tree(&t_flat)
            .expect("try_from_tree")
            .collect::<oxyroot::Result<Vec<_>>>()
            .expect("collect ok");
        assert_eq!(legacy, flat_expected);
        assert_eq!(fallible, legacy);

        let t_var = f.get_tree("var").expect("get var");
        let legacy: Vec<VarRow> = VarRow::from_tree(&t_var).expect("from_tree").collect();
        let fallible: Vec<VarRow> = VarRow::try_from_tree(&t_var)
            .expect("try_from_tree")
            .collect::<oxyroot::Result<Vec<_>>>()
            .expect("collect ok");
        assert_eq!(legacy, var_expected);
        assert_eq!(fallible, legacy);

        let t_nested = f.get_tree("nested").expect("get nested");
        let legacy: Vec<Outer> = Outer::from_tree(&t_nested).expect("from_tree").collect();
        let fallible: Vec<Outer> = Outer::try_from_tree(&t_nested)
            .expect("try_from_tree")
            .collect::<oxyroot::Result<Vec<_>>>()
            .expect("collect ok");
        assert_eq!(legacy, nested_expected);
        assert_eq!(fallible, legacy);
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn try_from_tree_type_mismatch_returns_err_upfront() {
    let path = temp_root_path("type_mismatch");
    let _ = std::fs::remove_file(&path);

    {
        let mut f = RootFile::create(&path).expect("create root file");
        let mut t = WriterTree::new("flat");
        FlatRow::to_tree(vec![FlatRow { id: 1, val: 2.0 }], &mut t).expect("write flat");
        t.write(&mut f).expect("flush flat");
        f.finish().expect("finish file");
    }

    {
        let mut f = RootFile::open(&path).expect("open root file");
        let t = f.get_tree("flat").expect("get flat");
        match WrongTypeRow::try_from_tree(&t) {
            Ok(_) => panic!("expected Err(Error::TypeMismatch) for mismatched field type"),
            Err(Error::TypeMismatch { .. }) => {}
            Err(other) => panic!("expected Error::TypeMismatch, got {other:?}"),
        }
        let w = WrongTypeRow { id: 0.0, val: 0.0 };
        let _ = (w.id, w.val);
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn try_from_tree_corrupt_basket_returns_err_without_panic() {
    let path = temp_root_path("corrupt_basket");
    let _ = std::fs::remove_file(&path);

    let rows = vec![
        FlatRow {
            id: 0x11223344,
            val: 1.0,
        },
        FlatRow {
            id: 0x55667788,
            val: 2.0,
        },
    ];

    {
        let mut f = RootFile::create(&path).expect("create root file");
        let mut t = WriterTree::new("flat");
        FlatRow::to_tree(rows.clone(), &mut t).expect("write flat");
        t.write(&mut f).expect("flush flat");
        f.finish().expect("finish file");
    }

    // Corrupt the compressed/uncompressed basket header or payload bytes in
    // the written file so runtime basket reading fails during iteration.
    // Specifically, corrupt the TBasket's compressed/key bytes right before the
    // known payload bytes if uncompressed, or truncate the file after opening
    // is not enough; instead locate the basket seek position by opening the
    // file first and checking `f.get_tree`. Since we write uncompressed when
    // compression is disabled, locate the exact big-endian i32 marker bytes
    // `0x11223344` in the file and corrupt the TBasket header (nbytes/keylen)
    // right before it.
    let marker = 0x11223344_i32.to_be_bytes();
    let mut bytes = std::fs::read(&path).expect("read temp file");
    let pos = bytes
        .windows(marker.len())
        .position(|w| w == marker)
        .expect("should find uncompressed i32 marker in basket payload");

    // Corrupt the TBasket/TKey header immediately preceding the payload so
    // `basket_seek` still points to it, `TFile`/`TTree` metadata still opens
    // cleanly, and `TBasket` parsing fails during iteration.
    assert!(pos > 16, "marker unexpectedly close to start of file");
    for b in &mut bytes[pos - 16..pos - 8] {
        *b = 0xFF;
    }
    std::fs::write(&path, &bytes).expect("write corrupted file");

    {
        let mut f = RootFile::open(&path).expect("open corrupted root file");
        let t = f.get_tree("flat").expect("get tree from corrupted file");
        let iter = FlatRow::try_from_tree(&t).expect("try_from_tree should open tree");
        let results: Vec<oxyroot::Result<FlatRow>> = iter.collect();
        assert!(
            results.iter().any(|r| r.is_err()),
            "expected at least one Err from try_from_tree on corrupted basket, got {results:?}"
        );
    }

    let _ = std::fs::remove_file(&path);
}
