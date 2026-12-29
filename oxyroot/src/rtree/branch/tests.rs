use super::{Branch, BranchChunks, FactoryItemRead, FlatChunks, StreamingBasketIter, TBranch};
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
        FlatChunks::new(
            vec![3, b'f', b'o', b'o', 3, b'b', b'a', b'r'],
            vec![(0, 4), (4, 8)],
        ),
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
        Ok(BranchChunks::IrregularSized((0, FlatChunks::empty(), 0))),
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
        FlatChunks::new(vec![0, 0, 0, 0, 0, 0, 0, 2], vec![(0, 3), (4, 8)]),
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
// ---------------------------------------------------------------------------
// FixedSliceBasketIter edge-case tests (AC3): multi-basket padding, empty
// baskets, truncated RegularSized, IrregularSized fallback, chunk errors.
// ---------------------------------------------------------------------------

use super::FixedSliceBasketIter;

/// Multi-basket decoding of `f64` and `i32` with trailing padding bytes in a
/// `RegularSized` basket: `buf.truncate(needed)` yields exactly `n` elements,
/// never reading the padding.
#[test]
fn fixed_slice_basket_iter_decodes_multi_basket_with_padding() {
    // f64 basket: 3 entries (24 bytes) + 4 bytes padding = 28 bytes total.
    let f64_chunks = vec![Ok(BranchChunks::RegularSized((
        3,
        8,
        vec![
            // 1.0 as f64 big-endian
            0x3F, 0xF0, 0, 0, 0, 0, 0, 0, // 2.5 as f64 big-endian
            0x40, 0x04, 0, 0, 0, 0, 0, 0, // -3.0 as f64 big-endian
            0xC0, 0x08, 0, 0, 0, 0, 0, 0, // 4 bytes of padding (should never be read)
            0xDE, 0xAD, 0xBE, 0xEF,
        ],
    )))];
    let f64_values = FixedSliceBasketIter::<_, f64>::new(f64_chunks.into_iter())
        .collect::<crate::Result<Vec<_>>>()
        .expect("decode f64 basket with padding");
    assert_eq!(f64_values, vec![1.0, 2.5, -3.0]);

    // i32 basket: 2 entries (8 bytes) + 4 bytes padding.
    let i32_chunks = vec![Ok(BranchChunks::RegularSized((
        2,
        4,
        vec![
            0, 0, 0, 42, // 42
            0xFF, 0xFF, 0xFF, 0xF9, // -7 (two's complement big-endian)
            0xFF, 0xFF, 0xFF, 0xFF, // padding
        ],
    )))];
    let i32_values = FixedSliceBasketIter::<_, i32>::new(i32_chunks.into_iter())
        .collect::<crate::Result<Vec<_>>>()
        .expect("decode i32 basket with padding");
    assert_eq!(i32_values, vec![42, -7]);
}

/// Empty baskets (`n == 0`) interleaved with non-empty baskets are skipped,
/// and decoding continues correctly.
#[test]
fn fixed_slice_basket_iter_skips_empty_baskets() {
    let chunks = vec![
        Ok(BranchChunks::RegularSized((0, 4, Vec::new()))),
        Ok(BranchChunks::IrregularSized((0, FlatChunks::empty(), 0))),
        Ok(BranchChunks::RegularSized((
            2,
            4,
            vec![0, 0, 0, 1, 0, 0, 0, 2],
        ))),
        Ok(BranchChunks::RegularSized((0, 4, Vec::new()))),
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 3]))),
    ];
    let values = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter())
        .collect::<crate::Result<Vec<_>>>()
        .expect("decode after empty baskets");
    assert_eq!(values, vec![1, 2, 3]);
}

/// Truncated `RegularSized` basket (not enough bytes for all `n` entries):
/// valid prefix elements are yielded, then an `Err` matching
/// `StreamingBasketIter`, then the chunk stops and the next chunk is pulled.
#[test]
fn fixed_slice_basket_iter_truncated_regular_falls_back() {
    // Basket claims 3 i32 entries (12 bytes needed) but only 8 bytes present.
    // First 2 entries decode OK, 3rd entry fails (truncated).
    let chunks = vec![
        Ok(BranchChunks::RegularSized((
            3,
            4,
            vec![0, 0, 0, 1, 0, 0, 0, 2], // only 2 entries worth of bytes
        ))),
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 3]))),
    ];
    let results = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter()).collect::<Vec<_>>();
    assert_eq!(results.len(), 4, "expected 4 results (2 ok, 1 err, 1 ok)");
    assert!(matches!(results[0], Ok(1)), "first entry should be Ok(1)");
    assert!(matches!(results[1], Ok(2)), "second entry should be Ok(2)");
    assert!(
        results[2].is_err(),
        "third entry should be Err (truncated), got: {:?}",
        results[2]
    );
    assert!(
        matches!(results[3], Ok(3)),
        "fourth entry (from next basket) should be Ok(3), got: {:?}",
        results[3]
    );
}

/// `IrregularSized` fallback on a primitive type: verifies `header_bytes`
/// skipping and per-entry error continuation match `StreamingBasketIter`.
#[test]
fn fixed_slice_basket_iter_irregular_fallback() {
    // IrregularSized basket with 2 entries. First entry is a valid i32
    // (big-endian 42), second entry is truncated (only 2 bytes, needs 4).
    let chunks = vec![Ok(BranchChunks::IrregularSized((
        2,
        FlatChunks::new(vec![0, 0, 0, 42, 0, 0], vec![(0, 4), (4, 6)]),
        0, // header_bytes = 0 (no skip)
    )))];
    let results = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter()).collect::<Vec<_>>();
    assert_eq!(results.len(), 2, "expected 2 results");
    assert!(matches!(results[0], Ok(42)), "first entry should be Ok(42)");
    assert!(
        results[1].is_err(),
        "second entry should be Err (truncated), got: {:?}",
        results[1]
    );
}

/// Encode `values` as one big-endian per-entry payload, ie the contiguous
/// layout an `IrregularSized` basket stores in its `FlatChunks` buffer.
fn be_entries(values: &[i32]) -> FlatChunks {
    let mut data = Vec::with_capacity(values.len() * 4);
    let mut ranges = Vec::with_capacity(values.len());
    for v in values {
        let start = data.len();
        data.extend_from_slice(&v.to_be_bytes());
        ranges.push((start, data.len()));
    }
    FlatChunks::new(data, ranges)
}

/// Regression guard for `FixedSliceBasketIter::next_slow`: when a fallback
/// basket is exhausted, iteration MUST fall through and pull the next chunk
/// instead of terminating.
///
/// This mirrors `open_g4_ntuples_10000` (`oxyroot/tests/6_from_geant4.rs`),
/// where the `i32` column's first basket yields 7999 `IrregularSized` entries
/// and the trailing basket's 2001 entries were never read: `step_fallback`
/// returns `None` once an `ActiveBasket::Irregular` chunk iterator is
/// exhausted, and `next_slow` used to forward that `None` straight to the
/// caller, ending the column early.
#[test]
fn fixed_slice_basket_iter_continues_after_exhausted_fallback_baskets() {
    let chunks = vec![
        // First fallback basket: 3 entries.
        Ok(BranchChunks::IrregularSized((3, be_entries(&[1, 2, 3]), 0))),
        // Empty `IrregularSized` basket between two non-empty ones: skipped.
        Ok(BranchChunks::IrregularSized((0, FlatChunks::empty(), 0))),
        // Second fallback basket: reachable only via the fall-through.
        Ok(BranchChunks::IrregularSized((2, be_entries(&[4, 5]), 0))),
        // Trailing fast-path basket: reachable only via the fall-through.
        Ok(BranchChunks::RegularSized((
            2,
            4,
            vec![0, 0, 0, 6, 0, 0, 0, 7],
        ))),
    ];
    let values = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter())
        .collect::<crate::Result<Vec<_>>>()
        .expect("decode across consecutive fallback baskets");
    assert_eq!(
        values,
        vec![1, 2, 3, 4, 5, 6, 7],
        "every entry of every basket must be yielded in order"
    );
}

/// A truncated `RegularSized` fallback basket drains (valid prefix, then an
/// `Err`) and iteration continues across ALL following baskets, not just one.
///
/// Extends `fixed_slice_basket_iter_truncated_regular_falls_back` (single
/// following basket) with a following `IrregularSized` basket and a following
/// `RegularSized` basket, pinning the `ActiveBasket::Regular` arm of
/// `step_fallback` against the same fall-through contract.
#[test]
fn fixed_slice_basket_iter_continues_after_truncated_regular_fallback() {
    let chunks = vec![
        // Claims 3 i32 (12 bytes) but carries only 2 entries worth of bytes.
        Ok(BranchChunks::RegularSized((
            3,
            4,
            vec![0, 0, 0, 1, 0, 0, 0, 2],
        ))),
        Ok(BranchChunks::IrregularSized((1, be_entries(&[3]), 0))),
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 4]))),
    ];
    let results = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter()).collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        5,
        "expected 5 results (2 ok, 1 err, 1 ok, 1 ok), got: {:?}",
        results
    );
    assert!(matches!(results[0], Ok(1)), "entry 1 should be Ok(1)");
    assert!(matches!(results[1], Ok(2)), "entry 2 should be Ok(2)");
    assert!(
        results[2].is_err(),
        "entry 3 should be Err (truncated basket), got: {:?}",
        results[2]
    );
    assert!(
        matches!(results[3], Ok(3)),
        "entry 4 (next, IrregularSized basket) should be Ok(3), got: {:?}",
        results[3]
    );
    assert!(
        matches!(results[4], Ok(4)),
        "entry 5 (trailing RegularSized basket) should be Ok(4), got: {:?}",
        results[4]
    );
}

/// Chunk-level `Err` propagation: a `Some(Err(e))` from the chunks iterator
/// is yielded as `Some(Err(e))` and iteration continues for subsequent chunks.
#[test]
fn fixed_slice_basket_iter_propagates_chunk_errors() {
    let chunks = vec![
        Err(Error::Format("basket read failed".to_string())),
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 7]))),
    ];
    let results = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter()).collect::<Vec<_>>();
    assert_eq!(results.len(), 2, "expected 2 results (1 err, 1 ok)");
    assert!(
        matches!(&results[0], Err(Error::Format(msg)) if msg == "basket read failed"),
        "first result should be Err with message, got: {:?}",
        results[0]
    );
    assert!(
        matches!(results[1], Ok(7)),
        "second result should be Ok(7), got: {:?}",
        results[1]
    );
}

// ---------------------------------------------------------------------------
// FlatChunks unit tests: safe slicing semantics on empty, zero-length,
// non-contiguous and out-of-bounds ranges (no panic, `None` on invalid).
// ---------------------------------------------------------------------------

/// Empty and default `FlatChunks`: `len() == 0`, `is_empty()`, every `get`
/// returns `None` — never a panic.
#[test]
fn flat_chunks_empty_and_default_return_none_safely() {
    let empty = FlatChunks::empty();
    assert_eq!(empty.len(), 0);
    assert!(empty.is_empty());
    assert_eq!(empty.get(0), None);
    assert_eq!(empty.get(usize::MAX), None);

    let default = FlatChunks::default();
    assert!(default.is_empty());
    assert_eq!(default.get(0), None);

    // Non-empty data but zero ranges: still empty for iteration purposes.
    let data_only = FlatChunks::new(vec![1, 2, 3], Vec::new());
    assert!(data_only.is_empty());
    assert_eq!(data_only.len(), 0);
    assert_eq!(data_only.get(0), None);
}

/// Zero-length entry ranges `(k, k)`: `get` returns `Some(&[])`, and
/// `RBuffer` decoding of a zero-length entry fails cleanly instead of
/// panicking.
#[test]
fn flat_chunks_zero_length_ranges_yield_empty_slices() {
    let chunks = FlatChunks::new(vec![9, 9, 9], vec![(0, 0), (1, 1), (2, 3)]);
    assert_eq!(chunks.len(), 3);
    assert!(!chunks.is_empty());
    assert_eq!(chunks.get(0), Some(&[][..]));
    assert_eq!(chunks.get(1), Some(&[][..]));
    assert_eq!(chunks.get(2), Some(&[9][..]));
    assert_eq!(chunks.get(3), None);

    // Decoding a zero-length entry through the StreamingBasketIter path must
    // produce an Err, not a panic.
    let results: Vec<crate::Result<i32>> = std::iter::once(Ok(BranchChunks::IrregularSized((
        1,
        FlatChunks::new(vec![], vec![(0, 0)]),
        0,
    ))))
    .flat_map(|chunk| StreamingBasketIter::new(std::iter::once(chunk), |r| r.read_i32()))
    .collect();
    assert_eq!(results.len(), 1);
    assert!(results[0].is_err());
}

/// Non-contiguous ranges with gaps: each entry slices exactly its own
/// range; bytes between ranges are never yielded.
#[test]
fn flat_chunks_non_contiguous_ranges_with_gaps_slice_correctly() {
    // data: [A A A A G G G B B] with ranges [0..4), [7..9) — a 3-byte gap.
    let chunks = FlatChunks::new(
        vec![1, 2, 3, 4, 0xEE, 0xEE, 0xEE, 5, 6],
        vec![(0, 4), (7, 9)],
    );
    assert_eq!(chunks.get(0), Some(&[1, 2, 3, 4][..]));
    assert_eq!(chunks.get(1), Some(&[5, 6][..]));
    assert_eq!(chunks.get(2), None);

    // Out-of-bounds range (end beyond data) yields None safely.
    let bad = FlatChunks::new(vec![1, 2], vec![(0, 5)]);
    assert_eq!(bad.get(0), None);

    // Reversed range (start > end) also yields None (Vec::get contract).
    let rev = FlatChunks::new(vec![1, 2], vec![(2, 0)]);
    assert_eq!(rev.get(0), None);
}

/// StreamingBasketIter and FixedSliceBasketIter parity across a multi-basket
/// sequence mixing RegularSized fast-path baskets, IrregularSized
/// FlatChunks baskets (including an empty one), and truncated entries:
/// both iterators must yield the same results in the same order.
#[test]
fn streaming_and_fixed_slice_iter_parity_mixed_basket_sequence() {
    let make_chunks = || {
        vec![
            // Fast-path RegularSized: two i32.
            Ok(BranchChunks::RegularSized((
                2,
                4,
                vec![0, 0, 0, 1, 0, 0, 0, 2],
            ))),
            // Empty IrregularSized: skipped by both iterators.
            Ok(BranchChunks::IrregularSized((0, FlatChunks::empty(), 0))),
            // IrregularSized FlatChunks with a gap between entries.
            Ok(BranchChunks::IrregularSized((
                2,
                FlatChunks::new(vec![0, 0, 0, 3, 0xDE, 0, 0, 0, 4], vec![(0, 4), (5, 9)]),
                0,
            ))),
            // Truncated irregular entry: first ok, second Err (2 bytes).
            Ok(BranchChunks::IrregularSized((
                2,
                FlatChunks::new(vec![0, 0, 0, 5, 0, 0], vec![(0, 4), (4, 6)]),
                0,
            ))),
            // Trailing RegularSized basket.
            Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 6]))),
        ]
    };

    let streaming: Vec<crate::Result<i32>> =
        StreamingBasketIter::new(make_chunks().into_iter(), |r| r.read_i32()).collect();
    let fixed: Vec<crate::Result<i32>> =
        FixedSliceBasketIter::<_, i32>::new(make_chunks().into_iter()).collect();

    assert_eq!(
        streaming.len(),
        7,
        "expected 7 results (2+0+2+2+1), got {streaming:?}"
    );
    assert_eq!(
        streaming.len(),
        fixed.len(),
        "StreamingBasketIter and FixedSliceBasketIter must agree on the result count"
    );
    assert_eq!(
        streaming
            .iter()
            .map(|r| r.as_ref().map(|v| *v).unwrap_or(-1))
            .collect::<Vec<_>>(),
        fixed
            .iter()
            .map(|r| r.as_ref().map(|v| *v).unwrap_or(-1))
            .collect::<Vec<_>>(),
        "StreamingBasketIter and FixedSliceBasketIter must yield the same values in order"
    );
    let ok_flags: Vec<bool> = streaming.iter().map(|r| r.is_ok()).collect();
    let fixed_ok_flags: Vec<bool> = fixed.iter().map(|r| r.is_ok()).collect();
    assert_eq!(
        ok_flags, fixed_ok_flags,
        "StreamingBasketIter and FixedSliceBasketIter must agree on every Ok/Err position"
    );
    assert!(matches!(streaming[0], Ok(1)));
    assert!(matches!(streaming[1], Ok(2)));
    assert!(matches!(streaming[2], Ok(3)));
    assert!(matches!(streaming[3], Ok(4)));
    assert!(matches!(streaming[4], Ok(5)));
    assert!(streaming[5].is_err(), "truncated entry must be Err");
    assert!(matches!(streaming[6], Ok(6)));
}

/// FixedSliceBasketIter: an IrregularSized basket whose FlatChunks ranges
/// are exhausted (n claims more entries than ranges hold) falls through to
/// the next chunk instead of terminating — the multi-basket exhaustion
/// contract on FlatChunks.
#[test]
fn fixed_slice_basket_iter_falls_through_when_flat_chunks_ranges_exhausted() {
    let chunks = vec![
        // Claims 3 entries but FlatChunks holds only 2 ranges.
        Ok(BranchChunks::IrregularSized((
            3,
            FlatChunks::new(vec![0, 0, 0, 1, 0, 0, 0, 2], vec![(0, 4), (4, 8)]),
            0,
        ))),
        // Next chunk: reachable only via the fall-through.
        Ok(BranchChunks::RegularSized((1, 4, vec![0, 0, 0, 3]))),
    ];
    let results = FixedSliceBasketIter::<_, i32>::new(chunks.into_iter()).collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        3,
        "expected 3 results (2 irregular + 1 regular), got: {results:?}"
    );
    assert!(matches!(results[0], Ok(1)));
    assert!(matches!(results[1], Ok(2)));
    assert!(matches!(results[2], Ok(3)));
}

#[test]
fn select_basket_range_handles_bounds_and_embedded() {
    use super::{BasketRangeSelection, select_basket_range};

    let entries = [0, 100, 250, 400];

    // Empty / reversed / past-end ranges read zero baskets.
    assert_eq!(
        select_basket_range(3, &entries, false, 400, 50, 50),
        BasketRangeSelection {
            on_disk: 0..0,
            include_embedded: false,
            skip_entries: 0,
            take_entries: 0,
        }
    );
    assert_eq!(
        select_basket_range(3, &entries, false, 400, 500, 600),
        BasketRangeSelection {
            on_disk: 0..0,
            include_embedded: false,
            skip_entries: 0,
            take_entries: 0,
        }
    );

    // Inside a single middle basket (basket 1: 100..250).
    assert_eq!(
        select_basket_range(3, &entries, false, 400, 120, 140),
        BasketRangeSelection {
            on_disk: 1..2,
            include_embedded: false,
            skip_entries: 20,
            take_entries: 20,
        }
    );

    // Crossing basket boundary with end clamped past total_entries.
    assert_eq!(
        select_basket_range(3, &entries, false, 400, 240, 999),
        BasketRangeSelection {
            on_disk: 1..3,
            include_embedded: false,
            skip_entries: 140,
            take_entries: 160,
        }
    );

    // Range completely inside embedded baskets (on-disk ends at 400, total 450).
    assert_eq!(
        select_basket_range(3, &entries, true, 450, 410, 430),
        BasketRangeSelection {
            on_disk: 0..0,
            include_embedded: true,
            skip_entries: 10,
            take_entries: 20,
        }
    );

    // Range crossing from last on-disk basket into embedded baskets.
    assert_eq!(
        select_basket_range(3, &entries, true, 450, 390, 420),
        BasketRangeSelection {
            on_disk: 2..3,
            include_embedded: true,
            skip_entries: 140,
            take_entries: 30,
        }
    );
}

#[test]
fn as_iter_range_reads_only_overlapping_baskets() {
    use crate::riofs::file::{ReadAt, RootFileReader};
    use crate::{Branch, Compression, RootFile, WriterTree};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingReadAt {
        bytes: Vec<u8>,
        calls: AtomicUsize,
    }

    impl ReadAt for CountingReadAt {
        fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let start = offset as usize;
            let end = start + buf.len();
            let slice = self.bytes.get(start..end).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "mock read past end")
            })?;
            buf.copy_from_slice(slice);
            Ok(())
        }
    }

    const N: usize = 30_000;
    let path = std::env::temp_dir().join(format!(
        "oxyroot_test_as_iter_range_{}.root",
        std::process::id()
    ));
    {
        let mut file =
            RootFile::create_with_compression(&path, Compression::None).expect("create fixture");
        let mut tree = WriterTree::new("t").with_basket_size(32 * 1024);
        tree.new_branch("x", (0..N).map(|i| i as f64 * 1.5));
        tree.write(&mut file).expect("write tree");
        file.close().expect("close file");
    }
    let bytes = std::fs::read(&path).expect("read fixture bytes");
    let _ = std::fs::remove_file(&path);

    let counting = Arc::new(CountingReadAt {
        bytes,
        calls: AtomicUsize::new(0),
    });
    let mut file = RootFile::from_reader(std::io::Cursor::new(counting.bytes.clone()))
        .expect("open from cursor");
    let tree = file.get_tree("t").expect("get tree");
    let mut branch = tree.branch("x").expect("branch x").clone();
    let total_baskets = match &branch {
        Branch::Base(tb) => tb.basket_bytes.iter().filter(|&&l| l > 0).count(),
        Branch::Element(be) => be.branch.basket_bytes.iter().filter(|&&l| l > 0).count(),
    };
    assert!(total_baskets >= 4, "fixture must span at least 4 baskets");

    branch.set_reader(Some(RootFileReader::from_read_at(counting.clone())));

    // Empty range reads zero baskets.
    counting.calls.store(0, Ordering::Relaxed);
    let empty: Vec<f64> = branch
        .as_iter_range::<f64>(100..100)
        .expect("empty range")
        .collect::<crate::Result<_>>()
        .expect("collect empty");
    assert!(empty.is_empty());
    assert_eq!(counting.calls.load(Ordering::Relaxed), 0);

    // Tail slice reads only 1 basket instead of all baskets.
    let start = (N - 50) as u64;
    let end = (N + 100) as u64; // intentionally past N to test clamping
    counting.calls.store(0, Ordering::Relaxed);
    let tail: Vec<f64> = branch
        .as_iter_range::<f64>(start..end)
        .expect("tail range")
        .collect::<crate::Result<_>>()
        .expect("collect tail");
    let reads = counting.calls.load(Ordering::Relaxed);
    assert_eq!(reads, 1, "tail slice should read exactly 1 basket");
    assert_eq!(tail.len(), 50);
    for (offset, val) in tail.into_iter().enumerate() {
        assert_eq!(val, (start as usize + offset) as f64 * 1.5);
    }
}
