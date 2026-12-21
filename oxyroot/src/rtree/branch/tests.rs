use super::{Branch, FactoryItemRead, TBranch};
use crate::error::Error;
use crate::{RootFile, WriterTree};
use std::path::PathBuf;

fn temp_root_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "oxyroot_branch_try_iter_{tag}_{}.root",
        std::process::id()
    ))
}

#[test]
fn try_from_non_branch_factory_object_returns_error() {
    // a factory object that is neither TBranch nor TBranchElement (here
    // a TNamed) must convert to Err(rbytes::Error::Misc(_)) naming the
    // unexpected class instead of panicking.
    let named: Box<dyn FactoryItemRead> = Box::new(crate::rbase::Named::default());
    let err = Branch::try_from(named).unwrap_err();
    match err {
        crate::rbytes::Error::Misc(msg) => {
            assert!(
                msg.contains("TNamed"),
                "error must mention the unexpected class `TNamed`, got: {msg}"
            );
            assert!(
                msg.contains("unsupported branch class"),
                "error must describe the unsupported class, got: {msg}"
            );
        }
        other => panic!("expected rbytes::Error::Misc, got: {other:?}"),
    }
}

#[test]
fn try_as_iter_parity_regular_and_irregular_branches() {
    let path = temp_root_path("parity");
    let _ = std::fs::remove_file(&path);

    let expected_ints = vec![-10_i32, 0, 42, 12345];
    let expected_strs = vec![
        "".to_string(),
        "hello".to_string(),
        "world".to_string(),
        "oxyroot fallible iter".to_string(),
    ];

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t");
        tree.new_branch("nums", expected_ints.clone());
        tree.new_branch("strs", expected_strs.clone());
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("t").expect("get tree");

        let nums = tree.branch("nums").expect("nums branch");
        let from_as_iter: Vec<i32> = nums.as_iter::<i32>().expect("as_iter i32").collect();
        let from_try_iter: Vec<i32> = nums
            .try_as_iter::<i32>()
            .expect("try_as_iter i32")
            .collect::<crate::Result<Vec<_>>>()
            .expect("all i32 entries ok");
        let from_try_unchecked: Vec<i32> = nums
            .try_as_iter_unchecked::<i32>()
            .collect::<crate::Result<Vec<_>>>()
            .expect("all unchecked i32 entries ok");
        assert_eq!(from_try_iter, from_as_iter);
        assert_eq!(from_try_unchecked, from_as_iter);
        assert_eq!(from_try_iter, expected_ints);

        let strs = tree.branch("strs").expect("strs branch");
        let s_as_iter: Vec<String> = strs.as_iter::<String>().expect("as_iter String").collect();
        let s_try_iter: Vec<String> = strs
            .try_as_iter::<String>()
            .expect("try_as_iter String")
            .collect::<crate::Result<Vec<_>>>()
            .expect("all String entries ok");
        let s_try_unchecked: Vec<String> = strs
            .try_as_iter_unchecked::<String>()
            .collect::<crate::Result<Vec<_>>>()
            .expect("all unchecked String entries ok");
        assert_eq!(s_try_iter, s_as_iter);
        assert_eq!(s_try_unchecked, s_as_iter);
        assert_eq!(s_try_iter, expected_strs);
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn try_as_iter_type_mismatch_returns_error() {
    let path = temp_root_path("mismatch");
    let _ = std::fs::remove_file(&path);

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t");
        tree.new_branch("nums", vec![1_i32, 2, 3]);
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("t").expect("get tree");
        let nums = tree.branch("nums").expect("nums branch");

        let err = match nums.try_as_iter::<f64>() {
            Ok(_) => panic!("expected TypeMismatch error"),
            Err(e) => e,
        };
        assert!(
            matches!(err, Error::TypeMismatch { .. }),
            "expected Error::TypeMismatch, got: {err:?}"
        );
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn try_as_iter_unchecked_decode_error_returns_err_instead_of_panic() {
    let path = temp_root_path("decode_err");
    let _ = std::fs::remove_file(&path);

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t");
        tree.new_branch("nums", vec![1_i32]);
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("t").expect("get tree");
        let nums = tree.branch("nums").expect("nums branch");

        // 4-byte i32 payload decoded as 8-byte f64 triggers an EOF error.
        let results: Vec<crate::Result<f64>> = nums.try_as_iter_unchecked::<f64>().collect();
        assert_eq!(results.len(), 1);
        assert!(
            results[0].is_err(),
            "expected Err on short buffer decode, got: {:?}",
            results[0]
        );
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn try_as_iter_missing_reader_returns_err_instead_of_panic() {
    let branch = Branch::Base(TBranch::new("no_reader".to_string()));
    let results: Vec<crate::Result<i32>> = branch.try_as_iter_unchecked::<i32>().collect();
    assert_eq!(results.len(), 1);
    assert!(
        matches!(results[0], Err(Error::Format(_))),
        "expected Err(Error::Format(_)) for missing reader, got: {:?}",
        results[0]
    );
}

#[test]
fn try_get_baskets_buffer_corrupt_basket_yields_err_instead_of_truncating() {
    let path = temp_root_path("corrupt_basket");
    let _ = std::fs::remove_file(&path);

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t");
        tree.new_branch("nums", vec![1_i32, 2, 3]);
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("t").expect("get tree");
        let mut nums = tree.branch("nums").expect("nums branch").clone();
        // Point the basket seek far past EOF so read_at fails.
        nums.tbranch_mut().basket_seek = vec![u32::MAX as i64];

        let fallible: Vec<crate::Result<_>> = nums.try_get_baskets_buffer().collect();
        assert_eq!(fallible.len(), 1);
        assert!(
            fallible[0].is_err(),
            "expected Err from try_get_baskets_buffer on corrupt seek, got ok"
        );

        // Non-fallible get_baskets_buffer preserves its silent truncate behavior.
        let legacy: Vec<_> = nums.get_baskets_buffer().collect();
        assert!(legacy.is_empty());
    }

    let _ = std::fs::remove_file(&path);
}
