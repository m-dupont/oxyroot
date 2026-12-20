// Derive-macro write tests — mydata lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use crate::diff_write::common::{run_verify_macro, verify_footer, verify_prelude};
use anyhow::{Context, Result};
use oxyroot::Marshaler;
use std::fs;

// -----------------------------------------------------------------------
// Lot 5b1: custom struct write (`#[derive(Marshaler)]`) — one unsplit
// (`splitlevel = 0`) `TBranchElement` branch of a flat struct, verified
// entry-by-entry by ROOT.
//
// The ROOT verification macros define the struct **inline** (so cling knows
// the C++ type) and bind the branch through a **pointer** branch address
// (`MyData *v = 0; tree->SetBranchAddress("data", &v);`). With no compiled
// dictionary loaded, ROOT reads the class through the `TStreamerInfo`
// record written on file by oxyroot (the emulated-class path), which is
// exactly the schema-evolution scenario the on-file streamer info must
// support. This works under both ROOT 6.32.24 and 6.40.06 with zero ROOT
// warnings/errors.
// -----------------------------------------------------------------------

/// Reference struct for the custom-struct write tests: the exact shape
/// verified byte-for-byte against a ROOT-written reference file
/// (`TStreamerInfo` checksum 1374275442, `fClassVersion` 1). Field order,
/// types and the `arr` fixed array mirror the ROOT reference.
#[derive(Marshaler)]
#[oxyroot(class_name = "MyData")]
struct MyData {
    b: bool,
    i: i32,
    f: f32,
    d: f64,
    arr: [f32; 4],
}

/// Expected value of `MyData` entry `i` (shared by the ROOT macros and the
/// oxyroot read-back so both sides compute the same expectation).
fn mydata_value(i: i32) -> MyData {
    MyData {
        b: i % 2 == 0,
        i: i * 13 - 42,
        f: (i as f32) * 0.5 - 1.0,
        d: (i as f64) * 0.25 - 2.25,
        arr: [i as f32 + 0.5, 1.5, 2.5, 3.5],
    }
}

/// C++ struct definition emitted at the top of every custom-struct verify
/// macro, matching [`MyData`] field-for-field (same order, same types, same
/// `arr[4]`).cling parses this so the branch address type is known.
const MYDATA_CPP: &str = r#"struct MyData {
   Bool_t b;
   Int_t i;
   Float_t f;
   Double_t d;
   Float_t arr[4];
};
"#;

/// C++ snippet binding the `data` branch through a pointer address and
/// looping over every entry, comparing each field of [`MyData`] against the
/// expected value computed in C++ from the entry index. Fails the macro
/// with `gSystem->Exit(1)` on the first mismatch or a failed `GetEntry`.
fn verify_mydata_entries_snippet() -> String {
    r#"
   MyData *v = 0;
   tree->SetBranchAddress("data", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
  if (tree->GetEntry(i) <= 0) {
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  if (!v) {
     printf("VERIFY: data[%lld] is null\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  Bool_t eb = (Bool_t)((Int_t)i % 2 == 0);
  Int_t ei = (Int_t)i * 13 - 42;
  Float_t ef = (Float_t)i * 0.5 - 1.0;
  Double_t ed = (Double_t)i * 0.25 - 2.25;
  Float_t ea[4] = { (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5, (Float_t)3.5 };
  if (v->b != eb) {
     printf("VERIFY: data[%lld].b = %d != %d\n", (Long64_t)i, (Int_t)v->b, (Int_t)eb);
     gSystem->Exit(1);
     return;
  }
  if (v->i != ei) {
     printf("VERIFY: data[%lld].i = %d != %d\n", (Long64_t)i, v->i, ei);
     gSystem->Exit(1);
     return;
  }
  if (TMath::Abs(v->f - ef) > 1e-6) {
     printf("VERIFY: data[%lld].f = %g != %g\n", (Long64_t)i, (Double_t)v->f, (Double_t)ef);
     gSystem->Exit(1);
     return;
  }
  if (TMath::Abs(v->d - ed) > 1e-12) {
     printf("VERIFY: data[%lld].d = %g != %g\n", (Long64_t)i, v->d, ed);
     gSystem->Exit(1);
     return;
  }
  for (Int_t j = 0; j < 4; j++) {
     if (TMath::Abs(v->arr[j] - ea[j]) > 1e-6) {
        printf("VERIFY: data[%lld].arr[%d] = %g != %g\n", (Long64_t)i, j, (Double_t)v->arr[j], (Double_t)ea[j]);
        gSystem->Exit(1);
        return;
     }
  }
   }
"#
.to_string()
}

/// Write a `MyData` struct branch (one unsplit `TBranchElement`), verify
/// every entry in `oxyroot` and in a ROOT macro.
///
/// Shared body of [`write_custom_struct_primitives`] and
/// [`write_custom_struct_fixed_arrays`]; `basket_size` is `None` for the
/// tree default (single basket) or `Some(256)` to force many baskets.
fn write_mydata_case(
    name: &str,
    n_entries: i32,
    basket_size: Option<i32>,
    expect_baskets: bool,
) -> Result<()> {
    let case = CaseDir::new(name)?;
    let path = {
        let path = case.join("o.root");
        {
            let mut file = oxyroot::RootFile::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            file.set_compression(oxyroot::Compression::None)?;
            let mut tree = match basket_size {
                None => oxyroot::WriterTree::new("mytree"),
                Some(bs) => oxyroot::WriterTree::new("mytree").with_basket_size(bs),
            };
            tree.new_branch_with_split("data", (0..n_entries).map(mydata_value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    //
    // The struct is written as raw members (no per-entry header), so the
    // branch is read back through `get_basket` with a manual decode of the
    // 33-byte layout (bool, i32, f32, f64, f32[4]) — the derive macro does
    // not generate an `Unmarshaler`, and the on-disk framing is exactly the
    // member sequence `Marshaler::marshal` wrote.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<MyData> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| MyData {
            b: r.read_bool().unwrap(),
            i: r.read_i32().unwrap(),
            f: r.read_f32().unwrap(),
            d: r.read_f64().unwrap(),
            arr: [
                r.read_f32().unwrap(),
                r.read_f32().unwrap(),
                r.read_f32().unwrap(),
                r.read_f32().unwrap(),
            ],
        })
        .collect();
    assert_eq!(vals.len(), n_entries as usize, "value count");
    for (i, v) in vals.iter().enumerate() {
        let e = mydata_value(i as i32);
        assert_eq!(v.b, e.b, "data[{}].b", i);
        assert_eq!(v.i, e.i, "data[{}].i", i);
        assert_eq!(v.f, e.f, "data[{}].f", i);
        assert_eq!(v.d, e.d, "data[{}].d", i);
        assert_eq!(v.arr, e.arr, "data[{}].arr", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification of every field of every entry.
    //
    // The struct definition must be emitted **inside** the bare `{` block
    // that `verify_prelude` opens (as its first statement), not at top
    // level before it: cling segfaults on the top-level-struct-then-bare-
    // block combination (isolated in a minimal repro), while the struct as
    // the first statement inside the block runs cleanly under ROOT
    // 6.32.24 and 6.40.06.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.insert_str(2, MYDATA_CPP);
    m.push_str(&verify_mydata_entries_snippet());
    if expect_baskets {
        // The branch must have been written across more than one basket.
        m.push_str(
            r#"
   {
  TBranch *b = tree->GetBranch("data");
  MyData *vv = 0;
  tree->SetBranchAddress("data", &vv);
  for (Long64_t i = 0; i < tree->GetEntries(); i++) tree->GetEntry(i);
  Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
  if (nb <= 1) {
     printf("VERIFY: data has %d baskets, expected > 1\n", nb);
     gSystem->Exit(1);
     return;
  }
   }
"#,
        );
    }
    m.push_str(verify_footer());
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// Custom struct of primitives (`bool`, `i32`, `f32`, `f64`) plus a fixed
/// `f32[4]` array, written as one unsplit `TBranchElement` branch and read
/// back exactly by ROOT (single basket, tree-default basket size).
#[test]
fn write_custom_struct_primitives() -> Result<()> {
    write_mydata_case("write_custom_struct_primitives", 40, None, false)
}

/// Same struct, but with a small (256-byte) basket size forcing the 40
/// entries across many baskets, exercising the multi-basket
/// `TBranchElement` / entry-offset path. ROOT must confirm `> 1` basket.
#[test]
fn write_custom_struct_fixed_arrays() -> Result<()> {
    write_mydata_case("write_custom_struct_fixed_arrays", 2000, Some(256), true)
}

/// Custom struct written under a renamed ROOT class (`class_name`) and
/// renamed data members (`rename`): the on-file `TStreamerInfo` checksum
/// must equal the checksum ROOT computes for the renamed C++ class
/// (`TClass::GetCheckSum`), proving the generated streamer info and the
/// branch metadata agree with ROOT's own schema for that class name.
#[test]
fn write_custom_struct_class_name_and_rename() -> Result<()> {
    /// Struct with a custom ROOT class name and renamed fields.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "RenamedData")]
    struct RenamedData {
        #[oxyroot(rename = "flag")]
        b: bool,
        #[oxyroot(rename = "value")]
        i: i32,
    }

    fn value(i: i32) -> RenamedData {
        RenamedData {
            b: i % 2 == 0,
            i: i * 7 + 3,
        }
    }

    let case = CaseDir::new("write_custom_struct_class_name_and_rename")?;
    let path = {
        let path = case.join("o.root");
        {
            let mut file = oxyroot::RootFile::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            file.set_compression(oxyroot::Compression::None)?;
            let mut tree = oxyroot::WriterTree::new("mytree");
            tree.new_branch_with_split("data", (0..40i32).map(value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back (raw-member decode; see write_mydata_case).
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 40, "entry count");
    let vals: Vec<RenamedData> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| RenamedData {
            b: r.read_bool().unwrap(),
            i: r.read_i32().unwrap(),
        })
        .collect();
    assert_eq!(vals.len(), 40);
    for (i, v) in vals.iter().enumerate() {
        let e = value(i as i32);
        assert_eq!(v.b, e.b, "data[{}].b", i);
        assert_eq!(v.i, e.i, "data[{}].i", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification: define the renamed C++ class inline, read the
    // entries back exactly, and assert the on-file `TStreamerInfo`
    // checksum equals the checksum ROOT computes for `RenamedData`.
    //
    // As in `write_mydata_case`, the struct must be the first statement
    // inside the bare `{` block opened by `verify_prelude` (cling
    // segfaults on a top-level struct definition followed by a bare
    // block).
    let mut m = verify_prelude("o.root", 40);
    m.insert_str(
        2,
        r#"struct RenamedData {
   Bool_t flag;
   Int_t value;
};
"#,
    );
    m.push_str(
        r#"
   RenamedData *v = 0;
   tree->SetBranchAddress("data", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
  if (tree->GetEntry(i) <= 0) {
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  if (!v) {
     printf("VERIFY: data[%lld] is null\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  Bool_t eb = (Bool_t)((Int_t)i % 2 == 0);
  Int_t ei = (Int_t)i * 7 + 3;
  if (v->flag != eb) {
     printf("VERIFY: data[%lld].flag = %d != %d\n", (Long64_t)i, (Int_t)v->flag, (Int_t)eb);
     gSystem->Exit(1);
     return;
  }
  if (v->value != ei) {
     printf("VERIFY: data[%lld].value = %d != %d\n", (Long64_t)i, v->value, ei);
     gSystem->Exit(1);
     return;
  }
   }
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the renamed class (schema-evolution parity).
   {
  TClass *cls = TClass::GetClass("RenamedData");
  if (!cls) {
     printf("VERIFY: no TClass RenamedData\n");
     gSystem->Exit(1);
     return;
  }
  TBranch *b = tree->GetBranch("data");
  TBranchElement *be = (TBranchElement*)b;
  TVirtualStreamerInfo *info = be->GetInfo();
  if (!info) {
     printf("VERIFY: branch data has no streamer info\n");
     gSystem->Exit(1);
     return;
  }
  if (info->GetCheckSum() != cls->GetCheckSum()) {
     printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
            info->GetCheckSum(), cls->GetCheckSum());
     gSystem->Exit(1);
     return;
  }
  if (strcmp(info->GetName(), "RenamedData") != 0) {
     printf("VERIFY: on-file streamer info name '%s' != RenamedData\n", info->GetName());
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

/// Multi-basket custom-struct write: 2000 entries of [`MyData`] (33 bytes
/// each) on a 256-byte basket, forcing hundreds of baskets. Every entry is
/// verified exactly by ROOT and the basket count must exceed 1.
#[test]
fn write_custom_struct_multibasket() -> Result<()> {
    write_mydata_case("write_custom_struct_multibasket", 2000, Some(256), true)
}
