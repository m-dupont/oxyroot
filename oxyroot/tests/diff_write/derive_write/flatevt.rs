// Derive-macro write tests — flatevt lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use crate::diff_write::common::{run_verify_macro, verify_footer, verify_prelude};
use anyhow::{Context, Result};
use oxyroot::Marshaler;
use std::fs;

// -----------------------------------------------------------------------
// Lot 7a: split (columnar) writing of a flat custom struct — one parent
// `TBranchElement` (`fSplitLevel >= 1`) holding one child `TBranchElement`
// + `TLeafElement` per field, each child with its own baskets
// (`WriterTree::new_branch_with_split`). The emitted hierarchy matches
// ROOT's own split writing (verified against the ROOT 6.40.06 probe of a
// split `FlatEvt` struct), and ROOT reads it back both through the whole
// struct and through the individual columnar leaf branches, under both
// 6.32.24 and 6.40.06 with zero warnings/errors.
// -----------------------------------------------------------------------

/// Flat custom struct for the Lot 7a split tests: one scalar of every
/// primitive width plus two fixed arrays (a `float[3]` and an unsigned
/// `ushort[2]`), the shape ROOT's `Unroll` splits into one child branch
/// per field.
#[derive(Marshaler)]
#[oxyroot(class_name = "FlatEvt")]
struct FlatEvt {
    id: i32,
    energy: f32,
    weight: f64,
    flag: bool,
    pos: [f32; 3],
    mask: [u16; 2],
}

/// Expected value of `FlatEvt` entry `i` (shared by the ROOT macros and
/// the oxyroot read-back so both sides compute the same expectation).
fn flatevt_value(i: i32) -> FlatEvt {
    FlatEvt {
        id: i * 13 - 42,
        energy: i as f32 * 0.5,
        weight: i as f64 * 0.25,
        flag: i % 2 == 0,
        pos: [i as f32 + 0.5, 1.5, 2.5],
        mask: [i as u16, 7],
    }
}

/// Write a `FlatEvt` split branch named `branch_name` with `split_level`
/// and the given basket size (None = tree default), verify every entry
/// through the oxyroot columnar children, and verify the file in ROOT:
/// whole-struct `SetBranchAddress`, individual columnar leaf-branch
/// access, on-file `TStreamerInfo` checksum parity against ROOT's own
/// `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
/// warnings.
///
/// Shared body of [`write_custom_struct_split_flat`] (bare `"evt"`
/// naming) and [`write_custom_struct_split_flat_multibasket`]
/// (trailing-dot `"evt_dot."` naming + 256-byte baskets).
fn write_fltevt_split_case(
    name: &str,
    branch_name: &str,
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
            tree.new_branch_with_split(branch_name, (0..n_entries).map(flatevt_value), 1)
                .context("new_branch_with_split")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // ROOT `Unroll` naming (probe-confirmed): a parent branch name
    // without a trailing dot yields bare child names (`"evt"` -> `"id"`,
    // `"pos[3]"`); a parent name ending with a dot yields `<parent>.<field>`
    // (`"evt_dot."` -> `"evt_dot.id"`).
    let child = |field: &str| {
        if branch_name.ends_with('.') {
            format!("{}{}", branch_name, field)
        } else {
            field.to_string()
        }
    };
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let ids: Vec<i32> = tree
        .branch(&child("id"))
        .with_context(|| format!("no child branch {}", child("id")))?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let energies: Vec<f32> = tree
        .branch(&child("energy"))
        .with_context(|| format!("no child branch {}", child("energy")))?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    let weights: Vec<f64> = tree
        .branch(&child("weight"))
        .with_context(|| format!("no child branch {}", child("weight")))?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let flags: Vec<bool> = tree
        .branch(&child("flag"))
        .with_context(|| format!("no child branch {}", child("flag")))?
        .as_iter::<bool>()?
        .collect::<oxyroot::Result<_>>()?;
    let poss: Vec<[f32; 3]> = tree
        .branch(&child("pos[3]"))
        .with_context(|| format!("no child branch {}", child("pos[3]")))?
        .as_iter::<[f32; 3]>()?
        .collect::<oxyroot::Result<_>>()?;
    let masks: Vec<[u16; 2]> = tree
        .branch(&child("mask[2]"))
        .with_context(|| format!("no child branch {}", child("mask[2]")))?
        .as_iter::<[u16; 2]>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(ids.len(), n_entries as usize, "id count");
    for (i, e) in ids.iter().enumerate() {
        let v = flatevt_value(i as i32);
        assert_eq!(*e, v.id, "id[{}]", i);
        assert_eq!(energies[i], v.energy, "energy[{}]", i);
        assert_eq!(weights[i], v.weight, "weight[{}]", i);
        assert_eq!(flags[i], v.flag, "flag[{}]", i);
        assert_eq!(poss[i], v.pos, "pos[{}]", i);
        assert_eq!(masks[i], v.mask, "mask[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification with a top-level warning handler: every ROOT
    // warning captured while opening + reading fails the test (a checksum
    // mismatch in `BuildCheck` is reported as a warning). The handler is
    // declared at top level (cling does not allow function definitions
    // inside the macro body) and the whole verification runs inside a
    // named `verify()` function, which `root -l -b -q verify.C` invokes
    // automatically by filename — a bare top-level `verify();` call must
    // NOT be emitted (cling segfaults on a top-level error handler
    // combined with a bare `{ ... }` macro block, and a bare top-level
    // call is invalid C++ rejected by ROOT 6.28/6.30).
    let mut m = String::new();
    m.push_str(
        r#"#include "TError.h"
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
  g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
"#,
    );
    // The struct definition must be at the macro's top level, BEFORE
    // `void verify()`: a struct defined inside a function body is
    // compiled by cling into a real C++ object, which `SetBranchAddress`
    // then rejects, while a top-level struct is interpreted by cling and
    // the branch reads back through the emulated TClass.
    m.push_str(
        r#"struct FlatEvt {
   Int_t id;
   Float_t energy;
   Double_t weight;
   Bool_t flag;
   Float_t pos[3];
   UShort_t mask[2];
};
void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
    );
    m.push_str(&verify_prelude("o.root", n_entries as i64));
    let block = format!(
        r#"
   // --- whole-struct access: the split parent branch, filled as one object.
   FlatEvt *v = 0;
   tree->SetBranchAddress("{BRANCH}", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {{
  if (tree->GetEntry(i) <= 0) {{
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }}
  if (!v) {{
     printf("VERIFY: {BRANCH}[%lld] is null\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }}
  Int_t ei = (Int_t)i * 13 - 42;
  Float_t ee = (Float_t)i * 0.5;
  Double_t ew = (Double_t)i * 0.25;
  Bool_t ef = (Bool_t)((Int_t)i % 2 == 0);
  Float_t ep[3] = {{ (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5 }};
  UShort_t em[2] = {{ (UShort_t)i, (UShort_t)7 }};
  if (v->id != ei) {{
     printf("VERIFY: {BRANCH}[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
     gSystem->Exit(1);
     return;
  }}
  if (TMath::Abs(v->energy - ee) > 1e-6) {{
     printf("VERIFY: {BRANCH}[%lld].energy = %g != %g\n", (Long64_t)i, (Double_t)v->energy, (Double_t)ee);
     gSystem->Exit(1);
     return;
  }}
  if (TMath::Abs(v->weight - ew) > 1e-12) {{
     printf("VERIFY: {BRANCH}[%lld].weight = %g != %g\n", (Long64_t)i, v->weight, ew);
     gSystem->Exit(1);
     return;
  }}
  if (v->flag != ef) {{
     printf("VERIFY: {BRANCH}[%lld].flag = %d != %d\n", (Long64_t)i, (Int_t)v->flag, (Int_t)ef);
     gSystem->Exit(1);
     return;
  }}
  for (Int_t j = 0; j < 3; j++) {{
     if (TMath::Abs(v->pos[j] - ep[j]) > 1e-6) {{
        printf("VERIFY: {BRANCH}[%lld].pos[%d] = %g != %g\n", (Long64_t)i, j, (Double_t)v->pos[j], (Double_t)ep[j]);
        gSystem->Exit(1);
        return;
     }}
  }}
  for (Int_t j = 0; j < 2; j++) {{
     if (v->mask[j] != em[j]) {{
        printf("VERIFY: {BRANCH}[%lld].mask[%d] = %d != %d\n", (Long64_t)i, j, (Int_t)v->mask[j], (Int_t)em[j]);
        gSystem->Exit(1);
        return;
     }}
  }}
   }}

   // --- columnar access: every child branch read back individually.
   TBranch *bp = tree->GetBranch("{BRANCH}");
   if (!bp) {{
  printf("VERIFY: no split parent branch {BRANCH}\n");
  gSystem->Exit(1);
  return;
   }}
   if (bp->GetSplitLevel() < 1) {{
  printf("VERIFY: {BRANCH} GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
  gSystem->Exit(1);
  return;
   }}
   if (bp->GetListOfBranches()->GetEntriesFast() != 6) {{
  printf("VERIFY: {BRANCH} has %d sub-branches, expected 6\n",
         bp->GetListOfBranches()->GetEntriesFast());
  gSystem->Exit(1);
  return;
   }}
   Int_t cid = 0;
   Float_t cen = 0;
   Double_t cwt = 0;
   Bool_t cfl = 0;
   Float_t cpos[3];
   UShort_t cmask[2];
   // `__CHILD__` is substituted below with the probe-confirmed ROOT `Unroll`
   // child branch name prefix: bare names for a parent without a trailing
   // dot, `<parent>.` for a parent ending with a dot.
   tree->SetBranchAddress("__CHILD__id", &cid);
   tree->SetBranchAddress("__CHILD__energy", &cen);
   tree->SetBranchAddress("__CHILD__weight", &cwt);
   tree->SetBranchAddress("__CHILD__flag", &cfl);
   tree->SetBranchAddress("__CHILD__pos[3]", &cpos);
   tree->SetBranchAddress("__CHILD__mask[2]", &cmask);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {{
  if (tree->GetEntry(i) <= 0) {{
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }}
  Int_t ei = (Int_t)i * 13 - 42;
  Float_t ee = (Float_t)i * 0.5;
  Double_t ew = (Double_t)i * 0.25;
  Bool_t ef = (Bool_t)((Int_t)i % 2 == 0);
  Float_t ep[3] = {{ (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5 }};
  UShort_t em[2] = {{ (UShort_t)i, (UShort_t)7 }};
  if (cid != ei) {{
     printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, cid, ei);
     gSystem->Exit(1);
     return;
  }}
  if (TMath::Abs(cen - ee) > 1e-6) {{
     printf("VERIFY: energy[%lld] = %g != %g\n", (Long64_t)i, (Double_t)cen, (Double_t)ee);
     gSystem->Exit(1);
     return;
  }}
  if (TMath::Abs(cwt - ew) > 1e-12) {{
     printf("VERIFY: weight[%lld] = %g != %g\n", (Long64_t)i, cwt, ew);
     gSystem->Exit(1);
     return;
  }}
  if (cfl != ef) {{
     printf("VERIFY: flag[%lld] = %d != %d\n", (Long64_t)i, (Int_t)cfl, (Int_t)ef);
     gSystem->Exit(1);
     return;
  }}
  for (Int_t j = 0; j < 3; j++) {{
     if (TMath::Abs(cpos[j] - ep[j]) > 1e-6) {{
        printf("VERIFY: pos[%lld][%d] = %g != %g\n", (Long64_t)i, j, (Double_t)cpos[j], (Double_t)ep[j]);
        gSystem->Exit(1);
        return;
     }}
  }}
  for (Int_t j = 0; j < 2; j++) {{
     if (cmask[j] != em[j]) {{
        printf("VERIFY: mask[%lld][%d] = %d != %d\n", (Long64_t)i, j, (Int_t)cmask[j], (Int_t)em[j]);
        gSystem->Exit(1);
        return;
     }}
  }}
   }}
"#,
        BRANCH = branch_name,
    );
    // ROOT `Unroll` child branch names (probe-confirmed): a parent branch
    // name without a trailing dot yields bare child names (`"evt"` ->
    // `"id"`), a parent name ending with a dot yields `<parent>.<field>`
    // (`"evt_dot."` -> `"evt_dot.id"`).
    let child_prefix = if branch_name.ends_with('.') {
        branch_name.to_string()
    } else {
        String::new()
    };
    m.push_str(&block.replace("__CHILD__", &child_prefix));
    let checksum_snippet = r#"
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the class (schema-evolution parity; never hardcoded — ROOT computes it).
   {
  TClass *cls = TClass::GetClass("FlatEvt");
  if (!cls) {
     printf("VERIFY: no TClass FlatEvt\n");
     gSystem->Exit(1);
     return;
  }
  TBranch *bp = tree->GetBranch("__BRANCH__");
  TBranchElement *be = (TBranchElement*)bp;
  TVirtualStreamerInfo *info = be->GetInfo();
  if (!info) {
     printf("VERIFY: branch __BRANCH__ has no streamer info\n");
     gSystem->Exit(1);
     return;
  }
  if (info->GetCheckSum() != cls->GetCheckSum()) {
     printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
            info->GetCheckSum(), cls->GetCheckSum());
     gSystem->Exit(1);
     return;
  }
  if (strcmp(info->GetName(), "FlatEvt") != 0) {
     printf("VERIFY: on-file streamer info name '%s' != FlatEvt\n", info->GetName());
     gSystem->Exit(1);
     return;
  }
   }
   // No ROOT warning may have been emitted while reading the file: any
   // captured warning fails the test (a checksum mismatch in BuildCheck is
   // reported as a warning).
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
  TObjString *os = (TObjString*)warnings.At(w);
  printf("VERIFY: warning captured: %s\n", os->GetString().Data());
  gSystem->Exit(1);
  return;
   }
   g_warnings = 0;
"#;
    m.push_str(&checksum_snippet.replace("__BRANCH__", branch_name));
    if expect_baskets {
        // Every child branch must have been written across more than one
        // basket: the on-disk basket count is `TBranch::GetWriteBasket()`
        // (the index of the last basket written to disk), not the
        // in-memory `GetListOfBaskets()` array (which is empty on a
        // freshly opened file until baskets are loaded).
        m.push_str(
            &r#"
   {
  TBranch *bp = tree->GetBranch("__BRANCH__");
  TIter bit(bp->GetListOfBranches());
  TBranch *cb;
  while ((cb = (TBranch*)bit.Next())) {
     if (cb->GetWriteBasket() <= 1) {
        printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
        gSystem->Exit(1);
        return;
     }
  }
   }
"#
            .replace("__BRANCH__", branch_name),
        );
    }
    m.push_str(verify_footer());
    m.push_str("}\n");
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// Split (columnar) flat struct write with the bare `"evt"` branch name
/// (ROOT `Unroll` bare-name convention): one parent `TBranchElement`
/// (`fSplitLevel = 1`) + one child `TBranchElement` per field, verified
/// by ROOT both through the whole struct and the columnar leaf branches.
#[test]
fn write_custom_struct_split_flat() -> Result<()> {
    write_fltevt_split_case("write_custom_struct_split_flat", "evt", 40, None, false)
}

/// Split flat struct write with the trailing-dot `"evt_dot."` branch name
/// (probe-confirmed `<parent>.<field>` child naming: `evt_dot.id`, ...)
/// and a 256-byte basket size forcing the 2000 entries across many
/// baskets on every child branch.
#[test]
fn write_custom_struct_split_flat_multibasket() -> Result<()> {
    write_fltevt_split_case(
        "write_custom_struct_split_flat_multibasket",
        "evt_dot.",
        2000,
        Some(256),
        true,
    )
}
