// Derive-macro write tests — sdata lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use crate::diff_write::common::{run_verify_macro, verify_footer, verify_prelude};
use anyhow::{Context, Result};
use oxyroot::Marshaler;
use std::fs;

// -----------------------------------------------------------------------
// Lot 5b2: custom struct with a `String` (`std::string`) member — one
// unsplit (`splitlevel = 0`) `TBranchElement` branch whose variable-length
// string members are written through the ROOT 6.40.06 `TStreamerSTLstring`
// framing (`WBuffer::write_stl_string_member`), verified entry-by-entry by
// ROOT under both 6.32.24 and 6.40.06 with zero warnings/errors.
//
// The on-file `TStreamerInfo` checksum must equal the checksum ROOT
// computes for the same C++ class (`TClass::GetCheckSum`), proving the
// generated `TStreamerSTLstring` element metadata (fType = 300 (kSTL),
// fTypeName = "string", fSize = 32, inner fSTLtype = fCtype = 365) and the
// branch framing agree with ROOT's own schema.
// -----------------------------------------------------------------------

/// Struct with a `std::string` member for the Lot 5b2 tests. Mirrors the
/// ROOT reference `SData` struct (`int32_t id; std::string label; double
/// weight;`, `TStreamerInfo` checksum 3422124623) field-for-field.
#[derive(Marshaler)]
#[oxyroot(class_name = "SData")]
struct SData {
    id: i32,
    label: String,
    weight: f64,
}

/// The `label` values cycled through by the string tests, covering every
/// length class ROOT frames differently: empty (block `00 0A 00`), short
/// ASCII (single length byte), multi-byte UTF-8, and >255 bytes (the
/// `0xFF` escape + 4-byte BE length path).
fn sdata_label(i: i32) -> String {
    match i % 5 {
        0 => String::new(),
        1 => "hi".to_string(),
        2 => "h\u{e9}llo \u{1f680}".to_string(),
        3 => "x".repeat(300),
        _ => format!("entry-{}", i),
    }
}

/// Expected value of `SData` entry `i` (shared by the ROOT macros and the
/// oxyroot read-back so both sides compute the same expectation).
fn sdata_value(i: i32) -> SData {
    SData {
        id: i * 13 - 7,
        label: sdata_label(i),
        weight: (i as f64) * 0.25,
    }
}

/// C++ struct definition emitted inside the verify macro, matching
/// [`SData`] field-for-field (same order, same types). cling pre-includes
/// `<string>`, so `std::string` is available without an explicit include.
const SDATA_CPP: &str = r#"struct SData {
   Int_t id;
   std::string label;
   Double_t weight;
};
"#;

/// Write an `SData` struct branch (one unsplit `TBranchElement` with a
/// variable-length `std::string` member), verify every entry in `oxyroot`
/// and in a ROOT macro, and assert the on-file `TStreamerInfo` checksum
/// equals the checksum ROOT computes for `SData`.
///
/// Shared body of [`write_custom_struct_with_string`] and
/// [`write_custom_struct_with_string_multibasket`]; `basket_size` is
/// `None` for the tree default (single basket) or `Some(256)` to force
/// many baskets across the variable-length entries.
fn write_sdata_case(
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
            tree.new_branch_with_split("data", (0..n_entries).map(sdata_value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    //
    // The struct is written as raw members (no per-entry header), so the
    // branch is read back through `get_basket` with a manual decode: the
    // `id` and `weight` members are bare big-endian scalars and the
    // `label` member is decoded with `read_stl_string_member` (the mirror
    // of `write_stl_string_member`).
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<SData> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| SData {
            id: r.read_i32().unwrap(),
            label: r.read_stl_string_member().unwrap(),
            weight: r.read_f64().unwrap(),
        })
        .collect();
    assert_eq!(vals.len(), n_entries as usize, "value count");
    for (i, v) in vals.iter().enumerate() {
        let e = sdata_value(i as i32);
        assert_eq!(v.id, e.id, "data[{}].id", i);
        assert_eq!(v.label, e.label, "data[{}].label", i);
        assert_eq!(v.weight, e.weight, "data[{}].weight", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification of every field of every entry, plus the
    // on-file streamer-info checksum parity.
    //
    // As in `write_mydata_case`, the struct definition must be the first
    // statement inside the bare `{` block opened by `verify_prelude`
    // (cling segfaults on a top-level struct definition followed by a bare
    // block).
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.insert_str(2, SDATA_CPP);
    m.push_str(
        r#"
   SData *v = 0;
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
  Int_t ei = (Int_t)i * 13 - 7;
  Double_t ew = (Double_t)i * 0.25;
  std::string el;
  switch ((Int_t)i % 5) {
     case 0: el = ""; break;
     case 1: el = "hi"; break;
     case 2: el = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
     case 3: el = std::string(300, 'x'); break;
     default: {
        char buf[64];
        snprintf(buf, sizeof(buf), "entry-%d", (Int_t)i);
        el = buf;
     }
  }
  if (v->id != ei) {
     printf("VERIFY: data[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
     gSystem->Exit(1);
     return;
  }
  if (v->label != el) {
     printf("VERIFY: data[%lld].label = '%s' (len %d) != '%s' (len %d)\n",
            (Long64_t)i, v->label.c_str(), (Int_t)v->label.size(),
            el.c_str(), (Int_t)el.size());
     gSystem->Exit(1);
     return;
  }
  if (TMath::Abs(v->weight - ew) > 1e-12) {
     printf("VERIFY: data[%lld].weight = %g != %g\n", (Long64_t)i, v->weight, ew);
     gSystem->Exit(1);
     return;
  }
   }
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the class (schema-evolution parity for the TStreamerSTLstring element).
   {
  TClass *cls = TClass::GetClass("SData");
  if (!cls) {
     printf("VERIFY: no TClass SData\n");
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
  if (strcmp(info->GetName(), "SData") != 0) {
     printf("VERIFY: on-file streamer info name '%s' != SData\n", info->GetName());
     gSystem->Exit(1);
     return;
  }
   }
"#,
    );
    if expect_baskets {
        // The branch must have been written across more than one basket.
        m.push_str(
            r#"
   {
  TBranch *b = tree->GetBranch("data");
  SData *vv = 0;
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

/// Custom struct with a `String` member written as one unsplit
/// `TBranchElement` branch (single basket, tree-default basket size):
/// empty / ASCII / multi-byte UTF-8 / >255-byte strings across 40 entries,
/// read back exactly by ROOT with the on-file checksum parity asserted.
#[test]
fn write_custom_struct_with_string() -> Result<()> {
    write_sdata_case("write_custom_struct_with_string", 40, None, false)
}

/// Same struct with a small (256-byte) basket size forcing the 600
/// variable-length entries across many baskets, exercising the multi-basket
/// `TBranchElement` / entry-offset path with variable-size string members.
/// ROOT must confirm `> 1` basket.
#[test]
fn write_custom_struct_with_string_multibasket() -> Result<()> {
    write_sdata_case(
        "write_custom_struct_with_string_multibasket",
        600,
        Some(256),
        true,
    )
}
