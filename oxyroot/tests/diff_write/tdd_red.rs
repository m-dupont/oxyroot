// TDD-Red fixtures and the remaining hand-written differential tests
// (pure code motion out of `oxyroot/tests/104_root_diff_write.rs`): the
// `Vec<String>` / `Vec<bool>` / `Vec<Vec<T>>` writes, the on-file
// `TStreamerInfo` checksum parity and the LZMA compression write.
//
// `compression_roundtrip` lives in the sibling `compression` module.

use crate::diff_write::common::*;
use crate::diff_write::compression::compression_roundtrip;
use crate::diff_write::stl::vec_len;
use anyhow::{Context, Result};
use std::fs;

// ---------------------------------------------------------------------------
// TDD-Red fixture for the remaining confirmed writer gap
//
// It keeps its full strict assertion and is `#[ignore]`d with the exact
// observed failure, so it is ready to un-ignore once the writer supports it.
// Nothing here is weakened.
// ---------------------------------------------------------------------------

/// `Vec<String>` write, verified by both `oxyroot` read-back and ROOT 6.32.24.
///
/// Covers empty vectors, empty strings, plain ASCII and multi-byte UTF-8
/// strings. The `TStreamerSTL` metadata written for the branch uses the ROOT
/// 6.32.24 ctype values (`fSTLtype = 1` / `kSTLvector`, `fCtype = 61` /
/// `kObject`, as observed in ROOT-written `vector<string>` files).
#[test]
fn write_vec_string_tdd_red() -> Result<()> {
    let case = CaseDir::new("write_vec_string_tdd_red")?;

    /// Expected value of entry `i`: cycles through an empty vector, a vector
    /// of ASCII strings, a vector with an empty string, and a vector of
    /// multi-byte UTF-8 strings (including the empty string).
    fn expected(i: i32) -> Vec<String> {
        match i % 4 {
            0 => Vec::new(),
            1 => (0..vec_len(i)).map(|j| format!("s{}-{}", i, j)).collect(),
            2 => vec![String::new(), String::new()],
            _ => vec![
                String::new(),
                "\u{e9}\u{4e2d}\u{1f600}".to_string(),
                format!("utf8-{}-end", i),
            ],
        }
    }

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<String>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<String>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every string, compared
    // byte for byte so the UTF-8 encoding is checked exactly.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   std::vector<std::string> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   const char *expected[4][3] = {
      { "", "", "" },
      { "ASCII", "", "" },
      { "", "", "" },
      { "\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80", "", "" }
   };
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
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = (Int_t)(i % 5) + 1;
      else if (kind == 2) nl = 2;
      else nl = 3;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         for (Int_t j = 0; j < nl; j++) {
            std::string e = Form("s%d-%d", (Int_t)i, j);
            if ((*v)[j] != e) {
               printf("VERIFY: v_vec[%lld][%d] = '%s' != '%s'\n", (Long64_t)i, j, (*v)[j].c_str(), e.c_str());
               gSystem->Exit(1);
               return;
            }
         }
      } else if (kind == 2) {
         for (Int_t j = 0; j < nl; j++) {
            if ((*v)[j] != std::string("")) {
               printf("VERIFY: v_vec[%lld][%d] = '%s' != ''\n", (Long64_t)i, j, (*v)[j].c_str());
               gSystem->Exit(1);
               return;
            }
         }
      } else if (kind == 3) {
         if ((*v)[0] != std::string("")) {
            printf("VERIFY: v_vec[%lld][0] = '%s' != ''\n", (Long64_t)i, (*v)[0].c_str());
            gSystem->Exit(1);
            return;
         }
         if ((*v)[1] != std::string(expected[3][0])) {
            printf("VERIFY: v_vec[%lld][1] = '%s' != '%s'\n", (Long64_t)i, (*v)[1].c_str(), expected[3][0]);
            gSystem->Exit(1);
            return;
         }
         std::string e2 = Form("utf8-%d-end", (Int_t)i);
         if ((*v)[2] != e2) {
            printf("VERIFY: v_vec[%lld][2] = '%s' != '%s'\n", (Long64_t)i, (*v)[2].c_str(), e2.c_str());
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

/// `Vec<bool>` write, verified by both `oxyroot` read-back and ROOT 6.32.24.
///
/// Covers empty vectors, single-element `[true]` / `[false]` vectors and mixed
/// multi-element patterns. The `TStreamerSTL` metadata written for the branch
/// uses the ROOT 6.32.24 ctype values (`fSTLtype = 1` / `kSTLvector`,
/// `fCtype = 18` / `kBool`).
#[test]
fn write_vec_bool_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_bool_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty vector, `[true]`,
    /// `[false]`, and a mixed multi-element pattern.
    fn expected(i: i32) -> Vec<bool> {
        match i % 4 {
            0 => Vec::new(),
            1 => vec![true],
            2 => vec![false],
            _ => (0..vec_len(i)).map(|j| (i + j as i32) % 2 == 0).collect(),
        }
    }

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<bool>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<bool>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every bool.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   std::vector<bool> *v = 0;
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
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else if (kind == 2) nl = 1;
      else nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((*v)[0] != true) {
            printf("VERIFY: v_vec[%lld][0] = false != true\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         if ((*v)[0] != false) {
            printf("VERIFY: v_vec[%lld][0] = true != false\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 3) {
         for (Int_t j = 0; j < nl; j++) {
            Bool_t e = ((Int_t)i + j) % 2 == 0;
            if ((*v)[j] != e) {
               printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (Int_t)(*v)[j], (Int_t)e);
               gSystem->Exit(1);
               return;
            }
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

// ---------------------------------------------------------------------------
// Nested Vec<Vec<T>> branches (ROOT 6.32.24 `vector<vector<T>>`)
// ---------------------------------------------------------------------------

/// Write a `Vec<Vec<i32>>` branch and verify entry count + every nested value
/// in `oxyroot` and in a ROOT 6.32.24 macro (`std::vector<std::vector<int>>*`).
///
/// Covers empty outer vectors, outer vectors containing an empty inner
/// vector, jagged multi-element inner vectors, negative values and the
/// `i32::MIN` / `i32::MAX` extremes.
#[test]
fn write_vec_vec_i32_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_vec_i32_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty outer vector, an
    /// outer vector with one empty inner vector, jagged inner vectors with
    /// negative values, and the i32 extremes.
    fn expected(i: i32) -> Vec<Vec<i32>> {
        match i % 4 {
            0 => Vec::new(),
            1 => vec![Vec::new()],
            2 => (0..vec_len(i))
                .map(|j| (0..=j as i32).map(|k| -(i * 13 + k)).collect::<Vec<i32>>())
                .collect(),
            _ => {
                let mut v = vec![vec![i32::MIN, i32::MAX], vec![0]];
                for j in 0..vec_len(i) {
                    v.push(vec![i * 7 + j as i32, -(i * 3 + j as i32)]);
                }
                v
            }
        }
    }

    let n_entries = 24i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<Vec<i32>>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<Vec<i32>>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every nested value.
    //
    // cling has no compiled CollectionProxy for `vector<vector<int>>`, so an
    // interpreted macro must generate the dictionary first (the same call the
    // ROOT-written reference fixture tests/stl_containers/stl_containers.C
    // uses before its `Branch` call), otherwise `SetBranchAddress` refuses the
    // branch address.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   gInterpreter->GenerateDictionary("vector<vector<int> >", "vector");
   std::vector<std::vector<int> > *v = 0;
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
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else if (kind == 2) nl = (Int_t)(i % 5) + 1;
      else nl = (Int_t)(i % 5) + 3;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((Int_t)(*v)[0].size() != 0) {
            printf("VERIFY: v_vec[%lld][0] size %d != 0\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         for (Int_t j = 0; j < nl; j++) {
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != j + 1) {
               printf("VERIFY: v_vec[%lld][%d] size %d != %d\n", (Long64_t)i, j, nj, j + 1);
               gSystem->Exit(1);
               return;
            }
            for (Int_t k = 0; k < nj; k++) {
               Int_t e = -((Int_t)i * 13 + k);
               if ((*v)[j][k] != e) {
                  printf("VERIFY: v_vec[%lld][%d][%d] = %d != %d\n", (Long64_t)i, j, k, (*v)[j][k], e);
                  gSystem->Exit(1);
                  return;
               }
            }
         }
      } else if (kind == 3) {
         if ((Int_t)(*v)[0].size() != 2 || (*v)[0][0] != INT_MIN || (*v)[0][1] != INT_MAX) {
            printf("VERIFY: v_vec[%lld][0] must be [INT_MIN, INT_MAX]\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
         if ((Int_t)(*v)[1].size() != 1 || (*v)[1][0] != 0) {
            printf("VERIFY: v_vec[%lld][1] must be [0]\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
         for (Int_t j = 2; j < nl; j++) {
            Int_t jj = j - 2;
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != 2) {
               printf("VERIFY: v_vec[%lld][%d] size %d != 2\n", (Long64_t)i, j, nj);
               gSystem->Exit(1);
               return;
            }
            Int_t e0 = (Int_t)i * 7 + jj;
            Int_t e1 = -((Int_t)i * 3 + jj);
            if ((*v)[j][0] != e0 || (*v)[j][1] != e1) {
               printf("VERIFY: v_vec[%lld][%d] = (%d, %d) != (%d, %d)\n", (Long64_t)i, j, (*v)[j][0], (*v)[j][1], e0, e1);
               gSystem->Exit(1);
               return;
            }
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

/// Write a `Vec<Vec<f64>>` branch and verify entry count + every nested value
/// in `oxyroot` and in a ROOT 6.32.24 macro
/// (`std::vector<std::vector<double>>*`).
///
/// Covers empty outer vectors, outer vectors containing an empty inner
/// vector, jagged inner lengths and exactly-representable floating-point
/// values (so both sides can compare exactly).
#[test]
fn write_vec_vec_f64_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_vec_f64_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty outer vector, an
    /// outer vector with one empty inner vector, and jagged inner vectors of
    /// exactly-representable doubles (quarters).
    fn expected(i: i32) -> Vec<Vec<f64>> {
        match i % 3 {
            0 => Vec::new(),
            1 => vec![Vec::new()],
            _ => (0..vec_len(i))
                .map(|j| {
                    (0..=j as i32)
                        .map(|k| ((i * 7 + k) as f64) * 0.25)
                        .collect::<Vec<f64>>()
                })
                .collect(),
        }
    }

    let n_entries = 24i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<Vec<f64>>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<Vec<f64>>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every nested value.
    //
    // cling has no compiled CollectionProxy for `vector<vector<double>>`, so
    // an interpreted macro must generate the dictionary first (the same call
    // the ROOT-written reference fixture tests/stl_containers/stl_containers.C
    // uses before its `Branch` call).
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   gInterpreter->GenerateDictionary("vector<vector<double> >", "vector");
   std::vector<std::vector<double> > *v = 0;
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
      Int_t kind = (Int_t)(i % 3);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((Int_t)(*v)[0].size() != 0) {
            printf("VERIFY: v_vec[%lld][0] size %d != 0\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         for (Int_t j = 0; j < nl; j++) {
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != j + 1) {
               printf("VERIFY: v_vec[%lld][%d] size %d != %d\n", (Long64_t)i, j, nj, j + 1);
               gSystem->Exit(1);
               return;
            }
            for (Int_t k = 0; k < nj; k++) {
               Double_t e = ((Double_t)i * 7 + k) * 0.25;
               if (TMath::Abs((*v)[j][k] - e) > 1e-12) {
                  printf("VERIFY: v_vec[%lld][%d][%d] = %g != %g\n", (Long64_t)i, j, k, (*v)[j][k], e);
                  gSystem->Exit(1);
                  return;
               }
            }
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

/// Write a `Vec<Vec<String>>` branch and verify entry count + every nested
/// string in `oxyroot` and in a ROOT 6.32.24 macro
/// (`std::vector<std::vector<std::string>>*`).
///
/// Covers empty outer vectors, outer vectors containing an empty inner
/// vector, empty strings, plain ASCII and multi-byte UTF-8 strings (compared
/// byte for byte on the ROOT side).
#[test]
fn write_vec_vec_string_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_vec_string_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty outer vector, an
    /// outer vector with one empty inner vector, inner vectors of empty
    /// strings, and inner vectors of ASCII / multi-byte UTF-8 strings.
    fn expected(i: i32) -> Vec<Vec<String>> {
        match i % 4 {
            0 => Vec::new(),
            1 => vec![Vec::new()],
            2 => vec![vec![String::new(), String::new()]],
            _ => {
                let mut v = vec![vec![String::new()]];
                for j in 0..vec_len(i) {
                    v.push(vec![
                        format!("s{}-{}", i, j),
                        "\u{e9}\u{4e2d}\u{1f600}".to_string(),
                    ]);
                }
                v
            }
        }
    }

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<Vec<String>>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<Vec<String>>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every nested string,
    // compared byte for byte so the UTF-8 encoding is checked exactly.
    //
    // cling has no compiled CollectionProxy for `vector<vector<string>>`, so
    // an interpreted macro must generate the dictionary first (the same call
    // the ROOT-written reference fixture tests/stl_containers/stl_containers.C
    // uses before its `Branch` call), otherwise `SetBranchAddress` refuses the
    // branch address.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   gInterpreter->GenerateDictionary("vector<vector<string> >", "vector;string");
   std::vector<std::vector<std::string> > *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   const char *utf8 = "\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80";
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
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else if (kind == 2) nl = 1;
      else nl = (Int_t)(i % 5) + 2;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((Int_t)(*v)[0].size() != 0) {
            printf("VERIFY: v_vec[%lld][0] size %d != 0\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         if ((Int_t)(*v)[0].size() != 2) {
            printf("VERIFY: v_vec[%lld][0] size %d != 2\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
         for (Int_t k = 0; k < 2; k++) {
            if ((*v)[0][k] != std::string("")) {
               printf("VERIFY: v_vec[%lld][0][%d] = '%s' != ''\n", (Long64_t)i, k, (*v)[0][k].c_str());
               gSystem->Exit(1);
               return;
            }
         }
      } else if (kind == 3) {
         if ((Int_t)(*v)[0].size() != 1 || (*v)[0][0] != std::string("")) {
            printf("VERIFY: v_vec[%lld][0] must be ['']\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
         for (Int_t j = 1; j < nl; j++) {
            Int_t jj = j - 1;
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != 2) {
               printf("VERIFY: v_vec[%lld][%d] size %d != 2\n", (Long64_t)i, j, nj);
               gSystem->Exit(1);
               return;
            }
            std::string e0 = Form("s%d-%d", (Int_t)i, jj);
            if ((*v)[j][0] != e0) {
               printf("VERIFY: v_vec[%lld][%d][0] = '%s' != '%s'\n", (Long64_t)i, j, (*v)[j][0].c_str(), e0.c_str());
               gSystem->Exit(1);
               return;
            }
            if ((*v)[j][1] != std::string(utf8)) {
               printf("VERIFY: v_vec[%lld][%d][1] = '%s' != '%s'\n", (Long64_t)i, j, (*v)[j][1].c_str(), utf8);
               gSystem->Exit(1);
               return;
            }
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

// ---------------------------------------------------------------------------
// Generated TStreamerInfo checksum verification (Lot 4, AC4)
// ---------------------------------------------------------------------------

/// Write a tree with a `Vec<i32>` and a `Vec<String>` branch (both generate
/// their `TStreamerInfo` on the fly — one `TStreamerSTL` element each), then
/// open the file in ROOT 6.32.24 and 6.40.06 and assert that the written
/// StreamerInfo records load cleanly: no checksum-mismatch warning, no
/// BuildCheck error, and the on-file records (`f->GetStreamerInfoList()`)
/// carry the exact expected `fClassVersion` (6 — the ROOT collection-proxy
/// class version, without which `TFile::ReadStreamerInfo` rejects the record
/// with `illegal uid=-2`) and `fCheckSum` (`vector<int>` = 9976712,
/// `vector<string>` = 269382332, both verified with `TClass::GetCheckSum()`
/// in the ROOT 6.32.24 and 6.40.06 REPLs) for both collection classes.
///
/// The macro runs through `root -l -b -q` (the `root -e` interpreter path
/// segfaults in this environment, so it is never used), and every failure
/// calls `gSystem->Exit(1)`, which the Rust side catches through
/// `output.status.success()` in [`run_verify_macro`].
#[test]
fn write_streamer_info_checksum_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_streamer_info_checksum_verified_by_root")?;

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch(
            "v_i32",
            (0..n_entries).map(|i| {
                (0..vec_len(i))
                    .map(|j| i * 13 + j as i32)
                    .collect::<Vec<i32>>()
            }),
        );
        tree.new_branch(
            "v_str",
            (0..n_entries).map(|i| {
                (0..vec_len(i))
                    .map(|j| format!("s{}-{}", i, j))
                    .collect::<Vec<String>>()
            }),
        );
    })?;

    // (a) oxyroot read-back: exact entry count and per-entry values for both
    // generated-streamer branches.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vi: Vec<Vec<i32>> = tree
        .branch("v_i32")
        .context("no branch v_i32")?
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<_>>()?;
    let vs: Vec<Vec<String>> = tree
        .branch("v_str")
        .context("no branch v_str")?
        .as_iter::<Vec<String>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vi.len(), n_entries as usize);
    assert_eq!(vs.len(), n_entries as usize);
    for i in 0..n_entries {
        let expected_i: Vec<i32> = (0..vec_len(i)).map(|j| i * 13 + j as i32).collect();
        let expected_s: Vec<String> = (0..vec_len(i)).map(|j| format!("s{}-{}", i, j)).collect();
        assert_eq!(vi[i as usize], expected_i, "v_i32[{}]", i);
        assert_eq!(vs[i as usize], expected_s, "v_str[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification:
    //  * capture every ROOT warning while opening + reading (a checksum
    //    mismatch in BuildCheck is reported as a warning),
    //  * assert the on-file StreamerInfo checksums equal the ROOT-computed
    //    values for the collection classes (no checksum warnings at all),
    //  * read every entry of both branches.
    //
    // The warning handler must be declared at top level: cling does not
    // allow function definitions inside the macro body. Cling additionally
    // segfaults when a top-level error handler is combined with a bare
    // `{ ... }` macro block, so all the verification logic lives in a named
    // wrapper function that is called explicitly at the end (the pattern
    // verified end-to-end with ROOT 6.32.24).
    let mut m = String::new();
    m.push_str(
        r#"#include "TError.h"
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
    );
    m.push_str(&verify_prelude("o.root", n_entries as i64));
    m.push_str(
        r#"
   // Read every entry of both generated-streamer branches: this is what
   // makes ROOT load the on-file StreamerInfo records (TClass::GetClass on
   // the collection proxies has no streamer infos before the first read).
   std::vector<int> *vi = 0;
   std::vector<std::string> *vs = 0;
   tree->SetBranchAddress("v_i32", &vi);
   tree->SetBranchAddress("v_str", &vs);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
   }
"#,
    );
    // The on-file record names are the Rust value-class names (`Vec<i32>`
    // marshals as `vector<int32_t>`, exactly like the names the writer emits
    // for the branch class), not ROOT's `vector<int>` spelling; the checksum
    // is the ROOT-computed one for the canonicalized proxy name.
    m.push_str(&verify_stl_streamer_info_snippet(
        &["vector<int32_t>", "vector<string>"],
        &[6, 6],
        &[9976712, 269382332],
    ));
    m.push_str(
        r#"
   // No checksum-mismatch warning may have been emitted: any warning whose
   // message mentions a checksum is a failure (ROOT prints
   // "has a different checksum than the previously loaded StreamerInfo").
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      if (strstr(os->GetString().Data(), "checksum") || strstr(os->GetString().Data(), "Checksum")) {
         gSystem->Exit(1);
         return;
      }
   }
   g_warnings = 0;
"#,
    );
    m.push_str(verify_footer());

    m.push_str("}\n");
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// LZMA (`Compression::Lzma(7)`) compression on write.
///
/// `rcompress::compress` produces ROOT LZMA blocks (9-byte `'X','Z',0`
/// header + `.xz` stream, mirroring `R__zipLZMA` in `core/lzma/src/ZipLZMA.c`)
/// for algorithm 2, and `RootFile::set_compression` accepts `Compression::Lzma(1..=9)`.
/// The read side (`103_root_diff_read.rs`) exercises ROOT-written 207 files; this
/// test exercises oxyroot-written ones.
#[test]
fn write_lzma_compression_tdd_red() -> Result<()> {
    // Strict assertion: this must either write a valid 207 file (with ROOT
    // verifying all 2000 entries) or fail loudly.
    compression_roundtrip(
        "write_lzma_compression_tdd_red",
        2000,
        oxyroot::Compression::Lzma(7),
    )?;
    Ok(())
}
