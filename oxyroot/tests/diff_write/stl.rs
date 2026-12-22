// `String` and `Vec<T>` differential write tests (Step 3.1): the string
// length classes and the numeric vector element types, each verified by an
// `oxyroot` read-back AND a ROOT 6.32.24 `verify.C` macro.
//
// Pure code motion out of `oxyroot/tests/104_root_diff_write.rs`.

use crate::diff_write::common::*;
use anyhow::{Context, Result};
use std::fs;

// ---------------------------------------------------------------------------
// String branches (empty / ASCII / multi-byte UTF-8)
// ---------------------------------------------------------------------------

/// The three `String` values cycled through by the string test.
const STRINGS: [&str; 3] = ["", "ascii only", "\u{e9}\u{4e2d}\u{1f600} utf8"];

/// Write a `String` branch and verify it in `oxyroot` and in ROOT.
///
/// ROOT reads a `TBranch` of `char*`/`TString` leaves through a
/// `std::string` branch address; the multi-byte UTF-8 case is compared byte for
/// byte so the encoding is checked exactly rather than by character count.
#[test]
fn write_string_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_string_verified_by_root")?;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch(
            "v_s",
            (0..30i32).map(|i| STRINGS[(i % 3) as usize].to_string()),
        );
    })?;

    // (a) oxyroot read-back.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 30, "entry count");
    let vals: Vec<String> = tree
        .branch("v_s")
        .context("no branch v_s")?
        .as_iter::<String>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), 30);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, STRINGS[i % 3], "v_s[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification, comparing the exact bytes of each string.
    //
    // oxyroot writes `String` as a `TLeafC` (`char*` leaf), so ROOT needs a
    // `char*` branch address rather than a `std::string`.
    let mut m = verify_prelude("o.root", 30);
    m.push_str(
        r#"   char v[1024];
   v[0] = 0;
   tree->SetBranchAddress("v_s", &v);
   const char *expected[3] = { "", "ascii only", "\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80\x20\x75\x74\x66\x38" };
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (strcmp(v, expected[i % 3]) != 0) {
         printf("VERIFY: v_s[%lld] = '%s' != '%s'\n", (Long64_t)i, v, expected[i % 3]);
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
// ---------------------------------------------------------------------------
// Vec<T> branches (numeric element types only)
// ---------------------------------------------------------------------------

/// Number of entries in the vector tests.
const VEC_N: i32 = 50;

/// Expected element count of entry `i` in the vector tests: 1..=5, so every
/// entry has a different (and non-empty except for `i % 5 == 4`) size.
pub(crate) fn vec_len(i: i32) -> usize {
    (i % 5 + 1) as usize
}

/// Write a `Vec<i32>` branch and verify size + every element in `oxyroot` and
/// in a ROOT 6.32.24 macro.
#[test]
fn write_vec_i32_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_i32_verified_by_root")?;
    let make_vec = |i: i32| {
        (0..vec_len(i))
            .map(|j| i * 13 + j as i32)
            .collect::<Vec<i32>>()
    };

    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..VEC_N).map(make_vec));
    })?;

    // (a) oxyroot read-back.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), VEC_N as i64, "entry count");
    let vals: Vec<Vec<i32>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), VEC_N as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            assert_eq!(*got, i as i32 * 13 + j as i32, "v_vec[{}][{}]", i, j);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification.
    let mut m = verify_prelude("o.root", VEC_N as i64);
    m.push_str(
        r#"   std::vector<int> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Int_t e = (Int_t)i * 13 + j;
         if ((*v)[j] != e) {
            printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*v)[j], e);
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

/// Write a `Vec<f64>` branch and verify it in `oxyroot` and in ROOT.
#[test]
fn write_vec_f64_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_f64_verified_by_root")?;
    let make_vec = |i: i32| {
        (0..vec_len(i))
            .map(|j| (i * 7 + j as i32) as f64 * 0.25)
            .collect::<Vec<f64>>()
    };

    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..VEC_N).map(make_vec));
    })?;

    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), VEC_N as i64, "entry count");
    let vals: Vec<Vec<f64>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<f64>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), VEC_N as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            // exactly representable, so an exact comparison is safe
            assert_eq!(
                *got,
                (i as i32 * 7 + j as i32) as f64 * 0.25,
                "v_vec[{}][{}]",
                i,
                j
            );
        }
    }
    drop(tree);
    drop(f);

    let mut m = verify_prelude("o.root", VEC_N as i64);
    m.push_str(
        r#"   std::vector<double> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Double_t e = ((Double_t)i * 7 + j) * 0.25;
         if (TMath::Abs((*v)[j] - e) > 1e-12) {
            printf("VERIFY: v_vec[%lld][%d] = %g != %g\n", (Long64_t)i, j, (*v)[j], e);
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

/// Write a `Vec<u8>` branch and verify it in `oxyroot` and in ROOT.
#[test]
fn write_vec_u8_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_u8_verified_by_root")?;
    let make_vec = |i: i32| {
        (0..vec_len(i))
            .map(|j| (i * 3 + j as i32) as u8)
            .collect::<Vec<u8>>()
    };

    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..VEC_N).map(make_vec));
    })?;

    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), VEC_N as i64, "entry count");
    let vals: Vec<Vec<u8>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<u8>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), VEC_N as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            assert_eq!(*got, (i * 3 + j) as u8, "v_vec[{}][{}]", i, j);
        }
    }
    drop(tree);
    drop(f);

    let mut m = verify_prelude("o.root", VEC_N as i64);
    m.push_str(
        r#"   std::vector<unsigned char> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Int_t e = i * 3 + j;
         if ((*v)[j] != e) {
            printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*v)[j], e);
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
