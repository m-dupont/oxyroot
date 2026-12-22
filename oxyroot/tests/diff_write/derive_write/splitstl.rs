// Derive-macro write tests — splitstl lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use anyhow::{Context, Result};
use oxyroot::Marshaler;
use std::fs;
use std::path::Path;
use std::process::Command;

// -----------------------------------------------------------------------
// Lot 7b: split (columnar) writing of a flat custom struct whose fields
// are `String` and 1D `Vec<T>` members — one parent `TBranchElement`
// (`fSplitLevel >= 1`) holding one child `TBranchElement` per field, with
// the ROOT 6.40.06 `TStreamerSTL` / `TStreamerSTLstring` framing
// (`WBuffer::write_stl_string_member` / `write_stl_vec_*`). The emitted
// child hierarchy (fType = 0, fStreamerType = 300 (kSTL),
// fEntryOffsetLen = 1000, child leaf fLenType = 0 / fType = 300) matches
// the ROOT 6.40.06 probe of a split struct with `std::string` and
// `std::vector<T>` members.
//
// The string values cover every `TBufferFile::WriteStdString` length
// class: empty (`00 0A 00`), short ASCII, multi-byte UTF-8, >255 bytes
// (the `FF` escape + 4-byte BE length path) and a plain entry-dependent
// value; the vectors cover empty / 1 / multi-element `Vec<i32>`,
// `Vec<f64>`, `Vec<bool>` and `Vec<String>`.
//
// ROOT verification runs through a **compiled** `rootcling` dictionary +
// linked reader binary (the Lot 6b harness pattern): ROOT's
// `SetBranchAddress` on a split `TBranchElement` child does NOT support a
// `std::vector<T>*` address (the child carries no collection proxy, so
// the vector silently stays empty even for a file ROOT itself wrote —
// verified against the ROOT 6.40.06 reference), while the `TTreeReader`
// / `TTreeReaderArray<T>` API reads the same columnar child branch
// element-by-element. The whole-struct check (`SetBranchAddress("evt",
// &v)`) and the columnar `TTreeReaderArray` checks both run in the
// compiled reader, under both 6.32.24 and 6.40.06 with zero
// warnings/errors.
// -----------------------------------------------------------------------

/// Flat custom struct for the Lot 7b split tests: one `String` member and
/// one 1D `Vec<T>` member per element class ROOT frames differently
/// (`TStreamerSTLstring`, `TStreamerSTL` ctype 3 / 8 / 18 / 61), plus one
/// plain scalar, the shape ROOT's `Unroll` splits into one child branch
/// per field (ROOT does NOT split `vector<string>` further).
#[derive(Marshaler)]
#[oxyroot(class_name = "SplitStlEvt")]
struct SplitStlEvt {
    id: i32,
    label: String,
    counts: Vec<i32>,
    weights: Vec<f64>,
    flags: Vec<bool>,
    tags: Vec<String>,
}

/// Expected `label` of entry `i`: cycles through every string length class
/// ROOT frames differently (empty, short ASCII, multi-byte UTF-8, >255
/// bytes via the `0xFF` escape + 4-byte BE length path) plus a plain
/// entry-dependent value.
fn split_stl_label(i: i32) -> String {
    match i % 5 {
        0 => String::new(),
        1 => "hi".to_string(),
        2 => "h\u{e9}llo \u{1f680}".to_string(),
        3 => "x".repeat(300),
        _ => format!("entry-{}", i),
    }
}

/// Expected `SplitStlEvt` value of entry `i` (shared by the compiled ROOT
/// reader and the oxyroot read-back so both sides compute the same
/// expectation).
fn split_stl_value(i: i32) -> SplitStlEvt {
    SplitStlEvt {
        id: i * 13 - 42,
        label: split_stl_label(i),
        counts: (0..i % 3).map(|j| i * 31 + j).collect(),
        weights: (0..(i % 3) + 1)
            .map(|j| i as f64 * 0.5 + j as f64)
            .collect(),
        flags: (0..(i % 3) + 1).map(|j| (i + j) % 2 == 0).collect(),
        tags: (0..i % 2).map(|j| format!("tag-{}-{}", i, j)).collect(),
    }
}

/// Plain C++ struct definition of the Lot 7b struct, emitted as
/// `SplitStlEvtDict.h` for `rootcling`, matching the Rust struct
/// field-for-field (same order, same types). It carries **no** `ClassDef`
/// macro (the `LinkDef` pragmas generate the dictionary from the plain
/// struct, whose `TClass::GetCheckSum()` equals the foreign-class
/// checksum oxyroot writes).
const SPLIT_STL_DICT_H: &str = r#"#include "TObject.h"
#include <vector>
#include <string>

struct SplitStlEvt {
   Int_t id;
   std::string label;
   std::vector<int> counts;
   std::vector<double> weights;
   std::vector<bool> flags;
   std::vector<std::string> tags;
};
"#;

/// `rootcling` LinkDef for `SplitStlEvtDict.h`.
const SPLIT_STL_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class SplitStlEvt+;
#endif
"#;

/// C++ source of the compiled Lot 7b reader binary, written as
/// `reader7b.C` and compiled together with the generated dictionary. It
/// installs a strict warning handler (any ROOT warning captured while
/// opening + reading the file fails the run, mirroring the
/// `SetErrorHandler` discipline of the cling macros), then checks the
/// entry count, the whole struct through `SetBranchAddress("evt", &v)`
/// AND every columnar child branch through `TTreeReader`/`TTreeReaderArray`
/// (the mirror of [`split_stl_value`]), the split parent metadata
/// (`GetSplitLevel() >= 1`, 6 sub-branches) and the on-file
/// `TStreamerInfo` checksum parity against ROOT's own
/// `TClass::GetCheckSum()` (never hardcoded).
///
/// `{N}` is replaced by the expected entry count and `{BASKETS}` by the
/// optional multi-basket assertion (every child branch must carry more
/// than one basket).
const SPLIT_STL_READER_CPP: &str = r##"#include "SplitStlEvtDict.h"
#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TBranchElement.h"
#include "TClass.h"
#include "TList.h"
#include "TObjString.h"
#include "TSystem.h"
#include "TError.h"
#include "TMath.h"
#include "TVirtualStreamerInfo.h"
#include "TTreeReader.h"
#include "TTreeReaderValue.h"
#include <vector>
#include "TTreeReaderArray.h"
#include <cstdio>
#include <cstring>

static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
  g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static std::string expected_label(Long64_t i) {
   switch (((Int_t)i) % 5) {
  case 0: return "";
  case 1: return "hi";
  case 2: return "h\xC3\xA9llo \xF0\x9F\x9A\x80";
  case 3: return std::string(300, 'x');
  default: return Form("entry-%lld", (Long64_t)i);
   }
}

static bool check_entries(TTree *tree) {
   // --- whole-struct access: the split parent branch, filled as one object.
   SplitStlEvt *v = 0;
   tree->SetBranchAddress("evt", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
  if (tree->GetEntry(i) <= 0) {
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     return false;
  }
  if (!v) {
     printf("VERIFY: evt[%lld] is null\n", (Long64_t)i);
     return false;
  }
  Int_t ei = (Int_t)i * 13 - 42;
  if (v->id != ei) {
     printf("VERIFY: evt[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
     return false;
  }
  std::string el = expected_label(i);
  if (v->label != el) {
     printf("VERIFY: evt[%lld].label = '%s' != '%s'\n", (Long64_t)i, v->label.c_str(), el.c_str());
     return false;
  }
  Int_t nc = ((Int_t)i) % 3;
  if ((Int_t)v->counts.size() != nc) {
     printf("VERIFY: evt[%lld].counts size %d != %d\n", (Long64_t)i, (Int_t)v->counts.size(), nc);
     return false;
  }
  for (Int_t j = 0; j < nc; j++) {
     Int_t e = (Int_t)i * 31 + j;
     if (v->counts[j] != e) {
        printf("VERIFY: evt[%lld].counts[%d] = %d != %d\n", (Long64_t)i, j, v->counts[j], e);
        return false;
     }
  }
  Int_t nw = ((Int_t)i) % 3 + 1;
  if ((Int_t)v->weights.size() != nw) {
     printf("VERIFY: evt[%lld].weights size %d != %d\n", (Long64_t)i, (Int_t)v->weights.size(), nw);
     return false;
  }
  for (Int_t j = 0; j < nw; j++) {
     Double_t e = (Double_t)i * 0.5 + (Double_t)j;
     if (TMath::Abs(v->weights[j] - e) > 1e-12) {
        printf("VERIFY: evt[%lld].weights[%d] = %g != %g\n", (Long64_t)i, j, v->weights[j], e);
        return false;
     }
  }
  Int_t nf = ((Int_t)i) % 3 + 1;
  if ((Int_t)v->flags.size() != nf) {
     printf("VERIFY: evt[%lld].flags size %d != %d\n", (Long64_t)i, (Int_t)v->flags.size(), nf);
     return false;
  }
  for (Int_t j = 0; j < nf; j++) {
     Bool_t e = (Bool_t)((((Int_t)i) + j) % 2 == 0);
     if (v->flags[j] != e) {
        printf("VERIFY: evt[%lld].flags[%d] = %d != %d\n", (Long64_t)i, j, (Int_t)v->flags[j], (Int_t)e);
        return false;
     }
  }
  Int_t nt = ((Int_t)i) % 2;
  if ((Int_t)v->tags.size() != nt) {
     printf("VERIFY: evt[%lld].tags size %d != %d\n", (Long64_t)i, (Int_t)v->tags.size(), nt);
     return false;
  }
  for (Int_t j = 0; j < nt; j++) {
     std::string e = Form("tag-%lld-%d", (Long64_t)i, j);
     if (v->tags[j] != e) {
        printf("VERIFY: evt[%lld].tags[%d] = '%s' != '%s'\n", (Long64_t)i, j, v->tags[j].c_str(), e.c_str());
        return false;
     }
  }
   }

   // --- columnar access: every child branch read back individually.
   //
   // ROOT's idiomatic columnar access for split branches is the
   // `TTreeReader` / `TTreeReaderArray<T>` API (verified against ROOT
   // 6.40.06 and 6.32.24): a `SetBranchAddress("counts", &std::vector<int>*)`
   // on a split `TBranchElement` child is NOT supported by ROOT (the child
   // carries no collection proxy, so the address silently stays empty even
   // for a file ROOT itself wrote), while `TTreeReaderArray<T>` reads the
   // same columnar child branch element-by-element. The split parent
   // metadata is checked here as well (split level >= 1, one child branch per
   // struct field).
   TBranch *bp = tree->GetBranch("evt");
   if (!bp) {
  printf("VERIFY: no split parent branch evt\n");
  return false;
   }
   if (bp->GetSplitLevel() < 1) {
  printf("VERIFY: evt GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
  return false;
   }
   if (bp->GetListOfBranches()->GetEntriesFast() != 6) {
  printf("VERIFY: evt has %d sub-branches, expected 6\n",
         bp->GetListOfBranches()->GetEntriesFast());
  return false;
   }
   TTreeReader reader(tree);
   TTreeReaderValue<Int_t> rid(reader, "id");
   TTreeReaderValue<std::string> rlabel(reader, "label");
   TTreeReaderArray<int> rcounts(reader, "counts");
   TTreeReaderArray<double> rweights(reader, "weights");
   TTreeReaderArray<bool> rflags(reader, "flags");
   TTreeReaderArray<std::string> rtags(reader, "tags");
   while (reader.Next()) {
  Long64_t i = reader.GetCurrentEntry();
  Int_t ei = (Int_t)i * 13 - 42;
  std::string el = expected_label(i);
  if (*rid != ei) {
     printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, *rid, ei);
     return false;
  }
  if (*rlabel != el) {
     printf("VERIFY: label[%lld] = '%s' != '%s'\n", (Long64_t)i, rlabel->c_str(), el.c_str());
     return false;
  }
  Int_t nc = ((Int_t)i) % 3;
  if ((Int_t)rcounts.GetSize() != nc) {
     printf("VERIFY: counts[%lld] size %d != %d\n", (Long64_t)i,
            (Int_t)rcounts.GetSize(), nc);
     return false;
  }
  for (Int_t j = 0; j < nc; j++) {
     Int_t e = (Int_t)i * 31 + j;
     if (rcounts[j] != e) {
        printf("VERIFY: counts[%lld][%d] = %d != %d\n", (Long64_t)i, j, rcounts[j], e);
        return false;
     }
  }
  Int_t nw = ((Int_t)i) % 3 + 1;
  if ((Int_t)rweights.GetSize() != nw) {
     printf("VERIFY: weights[%lld] size %d != %d\n", (Long64_t)i,
            (Int_t)rweights.GetSize(), nw);
     return false;
  }
  for (Int_t j = 0; j < nw; j++) {
     Double_t e = (Double_t)i * 0.5 + (Double_t)j;
     if (TMath::Abs(rweights[j] - e) > 1e-12) {
        printf("VERIFY: weights[%lld][%d] = %g != %g\n", (Long64_t)i, j, rweights[j], e);
        return false;
     }
  }
  Int_t nf = ((Int_t)i) % 3 + 1;
  if ((Int_t)rflags.GetSize() != nf) {
     printf("VERIFY: flags[%lld] size %d != %d\n", (Long64_t)i,
            (Int_t)rflags.GetSize(), nf);
     return false;
  }
  for (Int_t j = 0; j < nf; j++) {
     Bool_t e = (Bool_t)((((Int_t)i) + j) % 2 == 0);
     if (rflags[j] != e) {
        printf("VERIFY: flags[%lld][%d] = %d != %d\n", (Long64_t)i, j,
               (Int_t)rflags[j], (Int_t)e);
        return false;
     }
  }
  Int_t nt = ((Int_t)i) % 2;
  if ((Int_t)rtags.GetSize() != nt) {
     printf("VERIFY: tags[%lld] size %d != %d\n", (Long64_t)i,
            (Int_t)rtags.GetSize(), nt);
     return false;
  }
  for (Int_t j = 0; j < nt; j++) {
     std::string e = Form("tag-%lld-%d", (Long64_t)i, j);
     if (rtags[j] != e) {
        printf("VERIFY: tags[%lld][%d] = '%s' != '%s'\n", (Long64_t)i, j,
               rtags[j].c_str(), e.c_str());
        return false;
     }
  }
   }
   return true;
}

static bool check_streamers(TFile *file, TBranch *bp) {
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the class (schema-evolution parity; never hardcoded — ROOT computes it).
   TClass *cls = TClass::GetClass("SplitStlEvt");
   if (!cls) {
  printf("VERIFY: no TClass SplitStlEvt\n");
  return false;
   }
   TBranchElement *be = (TBranchElement*)bp;
   TVirtualStreamerInfo *info = be->GetInfo();
   if (!info) {
  printf("VERIFY: branch evt has no streamer info\n");
  return false;
   }
   if (info->GetCheckSum() != cls->GetCheckSum()) {
  printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
         info->GetCheckSum(), cls->GetCheckSum());
  return false;
   }
   if (strcmp(info->GetName(), "SplitStlEvt") != 0) {
  printf("VERIFY: on-file streamer info name '%s' != SplitStlEvt\n", info->GetName());
  return false;
   }
   return true;
}

int main() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);

   TFile *file = TFile::Open("o.root", "READ");
   if (!file || file->IsZombie()) {
  printf("VERIFY: cannot open o.root\n");
  return 1;
   }
   TTree *tree = (TTree*)file->Get("mytree");
   if (!tree) {
  printf("VERIFY: no tree mytree\n");
  return 1;
   }
   if (tree->GetEntries() != {N}) {
  printf("VERIFY: entry count %lld != {N}\n", (Long64_t)tree->GetEntries());
  return 1;
   }
   if (!check_entries(tree)) return 1;
   TBranch *bp = tree->GetBranch("evt");
   if (!check_streamers(file, bp)) return 1;
{BASKETS}
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
  TObjString *os = (TObjString*)warnings.At(w);
  printf("VERIFY: warning captured: %s\n", os->GetString().Data());
  return 1;
   }
   g_warnings = 0;
   printf("VERIFY: OK\n");
   file->Close();
   return 0;
}
"##;

/// Multi-basket assertion appended to the reader source when the test
/// forces a small basket size: every child branch of the split parent
/// must carry more than one basket.
const SPLIT_STL_BASKET_SNIPPET: &str = r#"   {
  TBranch *bp = tree->GetBranch("evt");
  TIter bit(bp->GetListOfBranches());
  TBranch *cb;
  while ((cb = (TBranch*)bit.Next())) {
     if (cb->GetWriteBasket() <= 1) {
        printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
        return 1;
     }
  }
   }
"#;

/// Write a `SplitStlEvt` split branch with the given basket size (None =
/// tree default), verify every entry through the oxyroot columnar
/// children, and verify the file in a **compiled** ROOT reader (a real
/// `rootcling` dictionary + a linked binary, see the section header):
/// whole-struct `SetBranchAddress`, individual columnar child access
/// through `TTreeReader`/`TTreeReaderArray`, on-file `TStreamerInfo`
/// checksum parity against ROOT's own `TClass::GetCheckSum()` (never
/// hardcoded) and zero captured ROOT warnings.
///
/// Shared body of [`write_custom_struct_split_string_and_vec`] (default
/// basket size) and
/// [`write_custom_struct_split_string_and_vec_multibasket`] (256-byte
/// baskets forcing several baskets on every variable-length child).
fn write_split_stl_case(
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
            tree.new_branch_with_split("evt", (0..n_entries).map(split_stl_value), 1)
                .context("new_branch_with_split")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: every columnar child branch read back
    // individually through the split parent `evt`.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let ids: Vec<i32> = tree
        .branch("evt")
        .and_then(|evt| evt.branch("id"))
        .context("no child branch id")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let labels: Vec<String> = tree
        .branch("evt")
        .and_then(|evt| evt.branch("label"))
        .context("no child branch label")?
        .as_iter::<String>()?
        .collect::<oxyroot::Result<_>>()?;
    let counts: Vec<Vec<i32>> = tree
        .branch("evt")
        .and_then(|evt| evt.branch("counts"))
        .context("no child branch counts")?
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<_>>()?;
    let weights: Vec<Vec<f64>> = tree
        .branch("evt")
        .and_then(|evt| evt.branch("weights"))
        .context("no child branch weights")?
        .as_iter::<Vec<f64>>()?
        .collect::<oxyroot::Result<_>>()?;
    let flags: Vec<Vec<bool>> = tree
        .branch("evt")
        .and_then(|evt| evt.branch("flags"))
        .context("no child branch flags")?
        .as_iter::<Vec<bool>>()?
        .collect::<oxyroot::Result<_>>()?;
    let tags: Vec<Vec<String>> = tree
        .branch("evt")
        .and_then(|evt| evt.branch("tags"))
        .context("no child branch tags")?
        .as_iter::<Vec<String>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(ids.len(), n_entries as usize, "id count");
    for (i, e) in ids.iter().enumerate() {
        let v = split_stl_value(i as i32);
        assert_eq!(*e, v.id, "id[{}]", i);
        assert_eq!(labels[i], v.label, "label[{}]", i);
        assert_eq!(counts[i], v.counts, "counts[{}]", i);
        assert_eq!(weights[i], v.weights, "weights[{}]", i);
        assert_eq!(flags[i], v.flags, "flags[{}]", i);
        assert_eq!(tags[i], v.tags, "tags[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification through a compiled dictionary + reader binary
    // (the Lot 6b harness pattern; see the section header for why the
    // columnar `std::vector<T>` children are read through
    // `TTreeReader`/`TTreeReaderArray` rather than `SetBranchAddress`).
    // Every generated file lives inside `case`, which is removed on
    // completion, so `/tmp/rust/root_diff_write/` stays empty.
    let dict_h = case.join("SplitStlEvtDict.h");
    let linkdef = case.join("LinkDef.h");
    fs::write(&dict_h, SPLIT_STL_DICT_H).context("write SplitStlEvtDict.h")?;
    fs::write(&linkdef, SPLIT_STL_LINKDEF).context("write LinkDef.h")?;

    let mut reader_src = SPLIT_STL_READER_CPP.replace("{N}", &n_entries.to_string());
    let baskets = if expect_baskets {
        SPLIT_STL_BASKET_SNIPPET.to_string()
    } else {
        String::new()
    };
    reader_src = reader_src.replace("{BASKETS}", &baskets);
    let reader_cpp = case.join("reader7b.C");
    fs::write(&reader_cpp, reader_src).context("write reader7b.C")?;

    let root_config = |arg: &str| -> Result<Vec<String>> {
        let out = Command::new("root-config")
            .arg(arg)
            .current_dir(&*case)
            .output()
            .with_context(|| format!("run root-config {}", arg))?;
        assert!(
            out.status.success(),
            "root-config {} failed (status {:?})\nstderr:\n{}",
            arg,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .map(String::from)
            .collect())
    };
    let cxx = root_config("--cxx")?;
    let cxx = cxx.first().with_context(|| "root-config --cxx is empty")?;
    let cflags = root_config("--cflags")?;
    let libs = root_config("--libs")?;

    let dict_cxx = case.join("SplitStlEvtDict_dict.cxx");
    let dict_rmf = case.join("libSplitStlEvtDict.root");
    let rootcling = Command::new("rootcling")
        .args([
            "-f",
            dict_cxx
                .to_str()
                .context("dict_cxx path is not valid UTF-8")?,
            "-rmf",
            dict_rmf
                .to_str()
                .context("dict_rmf path is not valid UTF-8")?,
            dict_h.to_str().context("dict_h path is not valid UTF-8")?,
            linkdef
                .to_str()
                .context("linkdef path is not valid UTF-8")?,
        ])
        .current_dir(&*case)
        .output()
        .context("run rootcling")?;
    assert!(
        rootcling.status.success(),
        "rootcling failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        rootcling.status.code(),
        String::from_utf8_lossy(&rootcling.stdout),
        String::from_utf8_lossy(&rootcling.stderr)
    );

    let compile = |src: &Path, obj: &Path| -> Result<()> {
        let mut cmd = Command::new(cxx);
        cmd.arg("-fPIC")
            .args(&cflags)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(obj)
            .current_dir(&*case);
        let out = cmd
            .output()
            .with_context(|| format!("compile {}", src.display()))?;
        assert!(
            out.status.success(),
            "compiling {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            src.display(),
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    let dict_obj = case.join("SplitStlEvtDict_dict.o");
    let reader_obj = case.join("reader7b.o");
    compile(&dict_cxx, &dict_obj)?;
    compile(&reader_cpp, &reader_obj)?;
    let reader_bin = case.join("reader7b");
    {
        let mut cmd = Command::new(cxx);
        cmd.arg(&reader_obj)
            .arg(&dict_obj)
            .args(&libs)
            .arg("-lRIO")
            .arg("-o")
            .arg(&reader_bin)
            .current_dir(&*case);
        let out = cmd.output().context("link reader7b")?;
        assert!(
            out.status.success(),
            "linking reader7b failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let out = Command::new(&reader_bin)
        .current_dir(&*case)
        .output()
        .context("run reader7b")?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success() && stdout.contains("VERIFY: OK"),
        "reader7b reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );

    drop(case);
    Ok(())
}

/// Split (columnar) flat struct write with `String` and `Vec<T>` fields at
/// the default basket size: verified by ROOT both through the whole struct
/// and through the columnar leaf branches.
#[test]
fn write_custom_struct_split_string_and_vec() -> Result<()> {
    write_split_stl_case("write_custom_struct_split_string_and_vec", 40, None, false)
}

/// Split (columnar) flat struct write with `String` and `Vec<T>` fields
/// and a 256-byte basket size: the variable-length children overflow the
/// small baskets many times over, so every child branch must carry more
/// than one basket (`GetWriteBasket() > 1`).
#[test]
fn write_custom_struct_split_string_and_vec_multibasket() -> Result<()> {
    write_split_stl_case(
        "write_custom_struct_split_string_and_vec_multibasket",
        600,
        Some(256),
        true,
    )
}
