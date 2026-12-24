use super::{Branch, BranchChunks, FactoryItemRead, StreamingBasketIter, TBranch};
use crate::error::Error;
use crate::rbytes::rbuffer::RBufferRefsItem;
use crate::{RootFile, WriterTree};
use std::collections::HashMap;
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
    // a TNamed) must convert to Err(rbytes::Error::Format(_)) naming the
    // unexpected class instead of panicking.
    let named: Box<dyn FactoryItemRead> = Box::new(crate::rbase::Named::default());
    let err = Branch::try_from(named).unwrap_err();
    match err {
        crate::rbytes::Error::Format(msg) => {
            assert!(
                msg.contains("TNamed"),
                "error must mention the unexpected class `TNamed`, got: {msg}"
            );
            assert!(
                msg.contains("unsupported branch class"),
                "error must describe the unsupported class, got: {msg}"
            );
        }
        other => panic!("expected rbytes::Error::Format, got: {other:?}"),
    }
}

#[test]
fn as_iter_parity_regular_and_irregular_branches() {
    let path = temp_root_path("parity");
    let _ = std::fs::remove_file(&path);

    let expected_ints = (0..100).map(|i| i * 3 - 150).collect::<Vec<_>>();
    let expected_strs = vec![
        "".to_string(),
        "hello".to_string(),
        "world".to_string(),
        "oxyroot fallible iter".to_string(),
    ];

    {
        let mut file = RootFile::create(&path).expect("create temp RootFile");
        let mut tree = WriterTree::new("t").with_basket_size(64);
        tree.new_branch("nums", expected_ints.clone());
        tree.new_branch("strs", expected_strs.clone());
        tree.new_branch("vecs", vec![vec![1.0_f64, 2.5], vec![], vec![-3.0, 4.0]]);
        tree.write(&mut file).expect("write tree");
        file.finish().expect("finish file");
    }

    {
        let mut file = RootFile::open(&path).expect("reopen temp RootFile");
        let tree = file.get_tree("t").expect("get tree");

        let nums = tree.branch("nums").expect("nums branch");
        let from_as_iter: Vec<i32> = nums
            .as_iter::<i32>()
            .expect("as_iter i32")
            .collect::<crate::Result<Vec<_>>>()
            .expect("all i32 entries ok");
        let from_unchecked: Vec<i32> = nums
            .as_iter_unchecked::<i32>()
            .collect::<crate::Result<Vec<_>>>()
            .expect("all unchecked i32 entries ok");
        assert_eq!(from_unchecked, from_as_iter);
        assert_eq!(from_as_iter, expected_ints);
        assert!(nums.tbranch().basket_seek.len() > 1);

        let strs = tree.branch("strs").expect("strs branch");
        let s_as_iter: Vec<String> = strs
            .as_iter::<String>()
            .expect("as_iter String")
            .collect::<crate::Result<Vec<_>>>()
            .expect("all String entries ok");
        let s_unchecked: Vec<String> = strs
            .as_iter_unchecked::<String>()
            .collect::<crate::Result<Vec<_>>>()
            .expect("all unchecked String entries ok");
        assert_eq!(s_unchecked, s_as_iter);
        assert_eq!(s_as_iter, expected_strs);

        let vecs = tree.branch("vecs").expect("vecs branch");
        let from_vecs = vecs
            .as_iter::<Vec<f64>>()
            .expect("as_iter Vec<f64>")
            .collect::<crate::Result<Vec<_>>>()
            .expect("all Vec<f64> entries ok");
        assert_eq!(from_vecs, vec![vec![1.0, 2.5], vec![], vec![-3.0, 4.0]]);
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn as_iter_type_mismatch_returns_error() {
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

        let err = match nums.as_iter::<f64>() {
            Ok(_) => panic!("expected TypeMismatch error"),
            Err(e) => e,
        };
        assert!(
            matches!(err, Error::TypeMismatch(_)),
            "expected Error::TypeMismatch, got: {err:?}"
        );
    }

    let _ = std::fs::remove_file(&path);
}

#[test]
fn as_iter_unchecked_decode_error_returns_err_instead_of_panic() {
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
        let results: Vec<crate::Result<f64>> = nums.as_iter_unchecked::<f64>().collect();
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
fn streaming_basket_iter_decodes_multiple_regular_baskets() {
    let chunks = vec![
        Ok(BranchChunks::RegularSized((
            2,
            4,
            vec![0, 0, 0, 1, 0, 0, 0, 2],
        ))),
        Ok(BranchChunks::RegularSized((
            2,
            4,
            vec![0, 0, 0, 3, 0, 0, 0, 4],
        ))),
    ];
    let values = StreamingBasketIter::new(chunks.into_iter(), |r| r.read_i32())
        .collect::<crate::Result<Vec<_>>>()
        .expect("decode regular baskets");
    assert_eq!(values, vec![1, 2, 3, 4]);
}

#[test]
fn streaming_basket_iter_decodes_irregular_entries() {
    let chunks = vec![Ok(BranchChunks::IrregularSized((
        2,
        vec![vec![3, b'f', b'o', b'o'], vec![3, b'b', b'a', b'r']],
        0,
    )))];
    let values =
        StreamingBasketIter::new(chunks.into_iter(), |r| r.read_string().map(str::to_owned))
            .collect::<crate::Result<Vec<_>>>()
            .expect("decode irregular basket");
    assert_eq!(values, vec!["foo", "bar"]);
}

#[test]
fn streaming_basket_iter_preserves_regular_reference_table() {
    let chunks = vec![Ok(BranchChunks::RegularSized((2, 0, Vec::new())))];
    let mut iter = StreamingBasketIter::new(chunks.into_iter(), |r| {
        match r.refs.as_mut() {
            // First entry of the basket: no refs yet, so the decoder starts
            // a fresh table (exercising the lazy `None` path).
            None => {
                let mut refs = HashMap::new();
                refs.insert(42, RBufferRefsItem::SkippedClass("TNamed".to_string()));
                r.refs = Some(refs);
            }
            // Second entry: the previous entry's refs were carried over.
            Some(refs) => {
                assert!(refs.iter().any(|(k, v)| matches!(
                    (*k, v),
                    (42, RBufferRefsItem::SkippedClass(c)) if c == "TNamed"
                )));
            }
        }
        r.skip(1)?;
        Ok(())
    });
    assert!(matches!(iter.next(), Some(Ok(()))));
    assert!(matches!(iter.next(), Some(Ok(()))));
    assert!(iter.next().is_none());
}

#[test]
fn streaming_basket_iter_skips_empty_baskets() {
    let chunks = vec![
        Ok(BranchChunks::RegularSized((0, 4, Vec::new()))),
        Ok(BranchChunks::IrregularSized((0, Vec::new(), 0))),
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 7]))),
    ];
    let values = StreamingBasketIter::new(chunks.into_iter(), |r| r.read_i32())
        .collect::<crate::Result<Vec<_>>>()
        .expect("decode after empty baskets");
    assert_eq!(values, vec![7]);
}

#[test]
fn streaming_basket_iter_propagates_chunk_errors() {
    let chunks = vec![Err(Error::Format("basket read failed".to_string()))];
    let results =
        StreamingBasketIter::new(chunks.into_iter(), |r| r.read_i32()).collect::<Vec<_>>();
    assert_eq!(results.len(), 1);
    assert!(matches!(&results[0], Err(Error::Format(msg)) if msg == "basket read failed"));
}

#[test]
fn streaming_basket_iter_preserves_regular_and_irregular_error_behavior() {
    let regular = vec![
        Ok(BranchChunks::RegularSized((2, 4, vec![0, 0, 0, 1]))),
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 2]))),
    ];
    let regular_results =
        StreamingBasketIter::new(regular.into_iter(), |r| r.read_i32()).collect::<Vec<_>>();
    assert_eq!(regular_results.len(), 3);
    assert!(matches!(regular_results[0], Ok(1)));
    assert!(regular_results[1].is_err());
    assert!(matches!(regular_results[2], Ok(2)));

    let irregular = vec![Ok(BranchChunks::IrregularSized((
        2,
        vec![vec![0, 0, 0], vec![0, 0, 0, 2]],
        0,
    )))];
    let irregular_results =
        StreamingBasketIter::new(irregular.into_iter(), |r| r.read_i32()).collect::<Vec<_>>();
    assert_eq!(irregular_results.len(), 2);
    assert!(irregular_results[0].is_err());
    assert!(matches!(irregular_results[1], Ok(2)));
}

#[test]
fn as_iter_missing_reader_returns_err_instead_of_panic() {
    let branch = Branch::Base(TBranch::new("no_reader".to_string()));
    let results: Vec<crate::Result<i32>> = branch.as_iter_unchecked::<i32>().collect();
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
