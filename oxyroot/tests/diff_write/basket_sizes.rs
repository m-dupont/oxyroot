// Configurable basket size & multi-basket differential tests (Step 3.4):
// the `WriterTree::with_basket_size` / `new_branch_with_basket_size` API,
// verified by an `oxyroot` read-back AND a ROOT 6.32.24 `verify.C` macro.
//
// Pure code motion out of `oxyroot/tests/104_root_diff_write.rs`.

use crate::diff_write::common::*;
use crate::diff_write::stl::vec_len;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Step 3.4: configurable basket size & multi-basket differential tests
//
// These exercise the `WriterTree::with_basket_size` / `set_basket_size` /
// `new_branch_with_basket_size` API: a 256-byte tree default forcing more
// than `DEFAULT_MAX_BASKETS` (10) baskets on a fixed-size `i32` branch, a
// per-branch 512-byte override on an `f64` branch, a variable-size `Vec<i32>`
// branch on the 256-byte default (entry-offset path), and an exact-boundary
// case where the final entry triggers a mid-write flush (63 `i32` entries at
// 256 bytes: entry #63 brings the buffer to 252 bytes and `252 + 4 >= 256`
// flushes basket #1, leaving an empty trailing basket that must NOT be
// written — ROOT's `GetWriteBasket()` must stay at 1).
// ---------------------------------------------------------------------------

/// Basket size used by the tree-default multi-basket test: small enough that
/// the `i32` branch overflows it many times over, producing more than
/// `DEFAULT_MAX_BASKETS` (10) baskets, and large enough to stay above ROOT
/// 6.32.24's minimum basket size of 100 bytes (`TBranch.cxx`).
///
/// Note `WBranch::write` flushes when `sz_new + n >= basket_size`, i.e. one
/// item-size *before* the configured size is reached (4 bytes early for an
/// `i32`), so a 256-byte basket holds 63 `i32` entries and 700 entries yield
/// 11 full baskets (`GetWriteBasket() == 11 > 10`).
const CUSTOM_BASKET_SIZE: i32 = 256;

/// Number of `i32` entries in the tree-default multi-basket test: with 63
/// `i32` per 256-byte basket (see [`CUSTOM_BASKET_SIZE`]), 700 entries force
/// 11 baskets — one more than `DEFAULT_MAX_BASKETS`.
const CUSTOM_MULTI_BASKET_N: i32 = 700;

/// Per-branch basket-size override used by the same test.
const CUSTOM_BRANCH_BASKET_SIZE: i32 = 512;

/// Write a tree with a non-default basket size.
///
/// Same as [`write_tree`] but builds the `WriterTree` through the
/// builder-style `with_basket_size` (which consumes and returns `Self`, so
/// the `FnOnce(&mut WriterTree)` closure of `write_tree` cannot express it).
fn write_tree_with_basket_size<F>(dir: &Path, basket_size: i32, add_branches: F) -> Result<PathBuf>
where
    F: FnOnce(&mut oxyroot::WriterTree<'_>),
{
    let path = dir.join("o.root");
    {
        let mut file = oxyroot::RootFile::create(&path)
            .with_context(|| format!("create {}", path.display()))?;
        file.set_compression(oxyroot::Compression::None)
            .with_context(|| "set_compression(None)")?;
        let mut tree = oxyroot::WriterTree::new("mytree").with_basket_size(basket_size);
        add_branches(&mut tree);
        tree.write(&mut file).context("write tree")?;
        file.close().context("close file")?;
    }
    Ok(path)
}

/// C++ snippet asserting the configured basket size and basket count of a
/// branch, via ROOT 6.32.24's `TBranch::GetBasketSize()` and
/// `TBranch::GetWriteBasket()` (`TBranch.h`: `GetBasketSize` returns the
/// clamped `fBasketSize`; `GetWriteBasket` returns the index of the last
/// basket, so `N` baskets written to disk have `GetWriteBasket() == N` when
/// the trailing in-memory basket is empty/skipped, or `N - 1` when the last
/// basket is the current write basket). Fails the macro with `gSystem->Exit(1)`
/// on any mismatch.
///
/// `$branch` is the branch name, `$size` the expected `GetBasketSize()`,
/// `$min_write_basket` / `$max_write_basket` the inclusive accepted range of
/// `GetWriteBasket()`.
macro_rules! verify_basket_snippet {
    ($branch:expr, $size:expr, $min:expr, $max:expr) => {
        format!(
            r#"   {{
      TBranch *b = tree->GetBranch("{B}");
      if (!b) {{
         printf("VERIFY: no branch {B}\n");
         gSystem->Exit(1);
         return;
      }}
      if (b->GetBasketSize() != {S}) {{
         printf("VERIFY: {B} GetBasketSize() %d != {S}\n", b->GetBasketSize());
         gSystem->Exit(1);
         return;
      }}
      if (b->GetWriteBasket() < {MIN} || b->GetWriteBasket() > {MAX}) {{
         printf("VERIFY: {B} GetWriteBasket() %d not in [{MIN}, {MAX}]\n", b->GetWriteBasket());
         gSystem->Exit(1);
         return;
      }}
   }}
"#,
            B = $branch,
            S = $size,
            MIN = $min,
            MAX = $max,
        )
    };
}

/// Custom-basket-size multi-basket write, verified by both `oxyroot`
/// read-back and ROOT 6.32.24.
///
/// Three branches share one tree with the 256-byte tree default:
/// - `v_i32`: 700 `i32` entries on the tree default (256 bytes), forcing more
///   than 10 baskets (past `DEFAULT_MAX_BASKETS`); ROOT must confirm
///   `GetBasketSize() == 256` and `GetWriteBasket() > 10`.
/// - `v_f64_custom`: 700 `f64` entries with a per-branch 512-byte override
///   (`new_branch_with_basket_size`); ROOT must confirm
///   `GetBasketSize() == 512` and `GetWriteBasket() > 1`.
/// - `v_vec`: 700 variable-size `Vec<i32>` entries on the tree default
///   (256 bytes), exercising the variable-size `TBranchElement` /
///   `entry_offset_len` multi-basket path; ROOT must confirm
///   `GetBasketSize() == 256` and `GetWriteBasket() > 1`.
///
/// All three branches carry the same number of entries (`WriterTree::write`
/// interleaves the iterators and finishes when all are exhausted).
#[test]
fn write_custom_basket_size_multi_basket_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_custom_basket_size_multi_basket_verified_by_root")?;
    let path = write_tree_with_basket_size(&case, CUSTOM_BASKET_SIZE, |tree| {
        tree.new_branch("v_i32", (0..CUSTOM_MULTI_BASKET_N).map(|i| i * 13));
        tree.new_branch_with_basket_size(
            "v_f64_custom",
            (0..CUSTOM_MULTI_BASKET_N).map(|i| (i as f64) * 0.25),
            CUSTOM_BRANCH_BASKET_SIZE,
        );
        tree.new_branch(
            "v_vec",
            (0..CUSTOM_MULTI_BASKET_N).map(|i| {
                (0..vec_len(i))
                    .map(|j| i * 13 + j as i32)
                    .collect::<Vec<i32>>()
            }),
        );
    })?;

    // (a) oxyroot read-back: exact entry counts and exact per-entry values on
    // all three branches.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), CUSTOM_MULTI_BASKET_N as i64, "entry count");

    let v_i32: Vec<i32> = tree
        .branch("v_i32")
        .context("no branch v_i32")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(v_i32.len(), CUSTOM_MULTI_BASKET_N as usize, "v_i32 count");
    for (i, v) in v_i32.iter().enumerate() {
        assert_eq!(*v, i as i32 * 13, "v_i32[{}]", i);
    }

    let v_f64: Vec<f64> = tree
        .branch("v_f64_custom")
        .context("no branch v_f64_custom")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(
        v_f64.len(),
        CUSTOM_MULTI_BASKET_N as usize,
        "v_f64_custom count"
    );
    for (i, v) in v_f64.iter().enumerate() {
        assert_eq!(*v, (i as f64) * 0.25, "v_f64_custom[{}]", i);
    }

    let v_vec: Vec<Vec<i32>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(v_vec.len(), CUSTOM_MULTI_BASKET_N as usize, "v_vec count");
    for (i, v) in v_vec.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            assert_eq!(*got, i as i32 * 13 + j as i32, "v_vec[{}][{}]", i, j);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification: entry count and every value, plus the configured
    // basket sizes and basket counts.
    let mut m = verify_prelude("o.root", CUSTOM_MULTI_BASKET_N as i64);
    m.push_str(&verify_basket_snippet!(
        "v_i32",
        CUSTOM_BASKET_SIZE,
        11,
        i32::MAX
    ));
    m.push_str(&verify_basket_snippet!(
        "v_f64_custom",
        CUSTOM_BRANCH_BASKET_SIZE,
        2,
        i32::MAX
    ));
    m.push_str(&verify_basket_snippet!(
        "v_vec",
        CUSTOM_BASKET_SIZE,
        2,
        i32::MAX
    ));
    m.push_str(
        r#"   Int_t vi = 0;
   Double_t vf = 0;
   std::vector<int> *vv = 0;
   tree->SetBranchAddress("v_i32", &vi);
   tree->SetBranchAddress("v_f64_custom", &vf);
   tree->SetBranchAddress("v_vec", &vv);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (vi != (Int_t)i * 13) {
         printf("VERIFY: v_i32[%lld] = %d != %d\n", (Long64_t)i, vi, (Int_t)i * 13);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(vf - (Double_t)i * 0.25) > 1e-12) {
         printf("VERIFY: v_f64_custom[%lld] = %g != %g\n", (Long64_t)i, vf, (Double_t)i * 0.25);
         gSystem->Exit(1);
         return;
      }
      if (!vv) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)vv->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)vv->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Int_t e = (Int_t)i * 13 + j;
         if ((*vv)[j] != e) {
            printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*vv)[j], e);
            gSystem->Exit(1);
            return;
         }
      }
   }
"#,
    );
    m.push_str(verify_footer());
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// Exact-boundary flush test: the final entry triggers a mid-write flush.
///
/// With `basket_size = 256` and exactly 63 `i32` entries (4 bytes each),
/// entry #63 brings the buffer to 252 bytes, so `252 + 4 >= 256` flushes
/// basket #1 *on the final entry* and allocates a fresh empty basket. The
/// iterator is then exhausted, and `WriterTree::close` must not write that
/// empty trailing basket: ROOT must read back exactly 63 entries with
/// `GetWriteBasket() == 1` (one full basket, no spurious trailing basket).
#[test]
fn write_exact_boundary_final_entry_flush_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_exact_boundary_final_entry_flush_verified_by_root")?;
    let path = write_tree_with_basket_size(&case, CUSTOM_BASKET_SIZE, |tree| {
        tree.new_branch("v_i", (0..63i32).map(|i| i * 13));
    })?;

    // (a) oxyroot read-back: exact entry count and every value.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 63, "entry count");
    let vals: Vec<i32> = tree
        .branch("v_i")
        .context("no branch v_i")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), 63, "value count");
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(*v, i as i32 * 13, "v_i[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification: 63 entries, every value, configured basket size,
    // and exactly one basket (no spurious empty trailing basket).
    let mut m = verify_prelude("o.root", 63);
    m.push_str(&verify_basket_snippet!("v_i", CUSTOM_BASKET_SIZE, 1, 1));
    m.push_str(
        r#"   Int_t v = 0;
   tree->SetBranchAddress("v_i", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t e = (Int_t)i * 13;
      if (v != e) {
         printf("VERIFY: v_i[%lld] = %d != %d\n", (Long64_t)i, v, e);
         gSystem->Exit(1);
         return;
      }
   }
"#,
    );
    m.push_str(verify_footer());
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}
