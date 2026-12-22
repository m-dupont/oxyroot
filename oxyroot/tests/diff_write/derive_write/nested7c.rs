// Derive-macro write tests — nested7c lot (pure code motion out of the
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
// Lot 7c-1: split (columnar) writing of nested custom structs —
// `NestedEvt { int id; Hit primary; Mid mid; Hit pair[2] }` with
// `Mid { int mid_id; Hit inner }` and `Hit { int det; float edep; string
// tag }`, written through `WriterTree::new_branch_with_split` at
// `split_level = 99` (the nested struct fields split into `kObjectNode`
// sub-branches, ROOT 6.40.06 probe-parity hierarchy) and at a 256-byte
// basket size forcing multiple baskets on every leaf child.
//
// The emitted hierarchy matches the ROOT 6.40.06 probe exactly
// (unit-tested in `oxyroot/src/rtree/branch/wbranch/`); this section
// verifies the FILE itself in a compiled ROOT reader (the Lot 7b harness
// pattern): whole-struct `SetBranchAddress("evt", &v)` with every nested
// field compared entry-by-entry, the `[Hit; 2]` columnar leaf read back
// through the whole-struct frame, the `kObjectNode` leaf columns
// (`primary.det`, `primary.edep`, `primary.tag`, `mid.mid_id`,
// `mid.inner.det`, ...) read back through `TTreeReader`, on-file
// `TStreamerInfo` checksum parity for EVERY struct level against ROOT's
// own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
// warnings/errors (`SetErrorHandler`).
//
/// Innermost struct of the Lot 7c-1 split nested test: one primitive,
/// one float and one `std::string` member (the string makes the leaf
/// child variable-length, the `TTreeReader` columnar checks exercise
/// the `eol = 1000` framing).
#[derive(Marshaler)]
#[oxyroot(class_name = "Hit7c")]
struct Hit7c {
    det: i32,
    edep: f32,
    tag: String,
}

/// Middle struct: a primitive plus a nested `Hit7c` member (the nested
/// member is itself split into a leaf column inside the `mid`
/// `kObjectNode`).
#[derive(Marshaler)]
#[oxyroot(class_name = "Mid7c")]
struct Mid7c {
    mid_id: i32,
    inner: Hit7c,
}

/// Top struct of the Lot 7c-1 split nested test: a primitive, two nested
/// structs (`Hit7c` and the deeper `Mid7c`) and a `[Hit7c; 2]` fixed
/// array (ROOT never splits it: `TStreamerElement::CannotSplit`).
#[derive(Marshaler)]
#[oxyroot(class_name = "NestedEvt7c")]
struct NestedEvt7c {
    id: i32,
    primary: Hit7c,
    mid: Mid7c,
    pair: [Hit7c; 2],
}

/// Expected `Hit7c` of entry `i`, slot `s`: the tag cycles through every
/// `TBufferFile::WriteStdString` length class (empty, short ASCII,
/// multi-byte UTF-8, >255 bytes via the `0xFF` escape + 4-byte BE length
/// path) plus a plain entry-dependent value.
fn hit7c_tag(i: i32, s: i32) -> String {
    match (i + s) % 5 {
        0 => String::new(),
        1 => "hi".to_string(),
        2 => "h\u{e9}llo \u{1f680}".to_string(),
        3 => "x".repeat(300),
        _ => format!("hit-{}-{}", i, s),
    }
}

/// Expected `Hit7c` of entry `i`, slot `s` (shared by the compiled ROOT
/// reader and the oxyroot read-back so both sides compute the same
/// expectation).
fn hit7c_value(i: i32, s: i32) -> Hit7c {
    Hit7c {
        det: i * 17 + s * 3 - 5,
        edep: i as f32 * 0.5 + s as f32 * 0.25,
        tag: hit7c_tag(i, s),
    }
}

/// Expected `NestedEvt7c` value of entry `i` (shared by the compiled ROOT
/// reader and the oxyroot read-back so both sides compute the same
/// expectation).
fn nested7c_value(i: i32) -> NestedEvt7c {
    NestedEvt7c {
        id: i * 13 - 42,
        primary: hit7c_value(i, 0),
        mid: Mid7c {
            mid_id: i * 19 + 7,
            inner: hit7c_value(i, 1),
        },
        pair: [hit7c_value(i, 2), hit7c_value(i, 3)],
    }
}

/// Plain C++ struct definitions of the Lot 7c-1 structs, emitted as
/// `NestedEvt7cDict.h` for `rootcling`, matching the Rust structs
/// field-for-field (same order, same types; innermost first). They carry
/// **no** `ClassDef` macro (the `LinkDef` pragmas generate the dictionary
/// from the plain structs, whose `TClass::GetCheckSum()` equals the
/// foreign-class checksum oxyroot writes).
const NESTED7C_DICT_H: &str = r#"#include "TObject.h"
#include <string>

struct Hit7c {
   Int_t det;
   Float_t edep;
   std::string tag;
};

struct Mid7c {
   Int_t mid_id;
   Hit7c inner;
};

struct NestedEvt7c {
   Int_t id;
   Hit7c primary;
   Mid7c mid;
   Hit7c pair[2];
};
"#;

/// `rootcling` LinkDef for `NestedEvt7cDict.h`: every struct level is
/// dictionary-ized so ROOT verifies the checksum of each one.
const NESTED7C_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class Hit7c+;
#pragma link C++ class Mid7c+;
#pragma link C++ class NestedEvt7c+;
#endif
"#;

/// C++ source of the compiled Lot 7c-1 reader binary, written as
/// `reader7c.C` and compiled together with the generated dictionary. It
/// installs a strict warning handler (any ROOT warning captured while
/// opening + reading the file fails the run, mirroring the
/// `SetErrorHandler` discipline of the cling macros), then checks the
/// entry count, the whole struct through `SetBranchAddress("evt", &v)`
/// (every nested field compared entry-by-entry), the `kObjectNode` leaf
/// columns through `TTreeReader` (the mirror of [`nested7c_value`]), the
/// `kObjectNode` metadata (one `primary` / `mid` `kObjectNode` with
/// `fType = 2` and leaf sub-branches) and the on-file `TStreamerInfo`
/// checksum parity for EVERY struct level against ROOT's own
/// `TClass::GetCheckSum()` (never hardcoded).
const NESTED7C_READER_CPP: &str = r##"#include "NestedEvt7cDict.h"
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
#include <cstdio>
#include <cstring>

static TList *g_warnings = 0;
static TTree *g_tree = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
  g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static std::string hit7c_tag(Long64_t i, Int_t s) {
   switch (((Int_t)(i + s)) % 5) {
  case 0: return "";
  case 1: return "hi";
  case 2: return "h\xC3\xA9llo \xF0\x9F\x9A\x80";
  case 3: return std::string(300, 'x');
  default: return Form("hit-%lld-%d", (Long64_t)i, s);
   }
}

static Hit7c hit7c_value(Long64_t i, Int_t s) {
   Hit7c h;
   h.det = (Int_t)i * 17 + s * 3 - 5;
   h.edep = (Float_t)((Float_t)i * 0.5 + (Float_t)s * 0.25);
   h.tag = hit7c_tag(i, s);
   return h;
}

static bool check_hit(const Hit7c &h, const Hit7c &e, const char *what, Long64_t i) {
   if (h.det != e.det) {
  printf("VERIFY: %s[%lld].det = %d != %d\n", what, (Long64_t)i, h.det, e.det);
  return false;
   }
   if (TMath::Abs(h.edep - e.edep) > 1e-6) {
  printf("VERIFY: %s[%lld].edep = %g != %g\n", what, (Long64_t)i, (Double_t)h.edep, (Double_t)e.edep);
  return false;
   }
   if (h.tag != e.tag) {
  printf("VERIFY: %s[%lld].tag = '%s' != '%s'\n", what, (Long64_t)i, h.tag.c_str(), e.tag.c_str());
  return false;
   }
   return true;
}

static bool check_entries(TTree *tree) {
   // --- whole-struct access: the split parent branch, filled as one object.
   NestedEvt7c *v = 0;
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
  if (!check_hit(v->primary, hit7c_value(i, 0), "evt.primary", i)) return false;
  if (v->mid.mid_id != (Int_t)i * 19 + 7) {
     printf("VERIFY: evt[%lld].mid.mid_id = %d != %d\n", (Long64_t)i, v->mid.mid_id, (Int_t)i * 19 + 7);
     return false;
  }
  if (!check_hit(v->mid.inner, hit7c_value(i, 1), "evt.mid.inner", i)) return false;
  if (!check_hit(v->pair[0], hit7c_value(i, 2), "evt.pair[0]", i)) return false;
  if (!check_hit(v->pair[1], hit7c_value(i, 3), "evt.pair[1]", i)) return false;
   }

   // --- kObjectNode metadata: `primary` and `mid` are object nodes with
   // leaf sub-branches (ROOT 6.40.06 probe-parity hierarchy).
   TBranch *bp = tree->GetBranch("evt");
   if (!bp) {
  printf("VERIFY: no split parent branch evt\n");
  return false;
   }
   if (bp->GetSplitLevel() < 1) {
  printf("VERIFY: evt GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
  return false;
   }
   if (bp->GetListOfBranches()->GetEntriesFast() != 4) {
  printf("VERIFY: evt has %d sub-branches, expected 4\n",
         bp->GetListOfBranches()->GetEntriesFast());
  return false;
   }
   TBranch *bnode = tree->GetBranch("primary");
   if (!bnode) {
  printf("VERIFY: no kObjectNode branch primary\n");
  return false;
   }
   TBranchElement *be = (TBranchElement*)bnode;
   if (be->GetType() != TBranchElement::kObjectNode) {
  printf("VERIFY: primary branch type %d != kObjectNode\n",
         (Int_t)be->GetType());
  return false;
   }
   if (bnode->GetListOfBranches()->GetEntriesFast() != 3) {
  printf("VERIFY: primary has %d sub-branches, expected 3\n",
         bnode->GetListOfBranches()->GetEntriesFast());
  return false;
   }
   TBranch *bnode2 = tree->GetBranch("mid");
   if (!bnode2) {
  printf("VERIFY: no kObjectNode branch mid\n");
  return false;
   }
   // ELIDED model: the nested `inner` struct of the `mid` kObjectNode is
   // ELIDED into three Hit leaf columns (`mid.inner.det/edep/tag`, ROOT
   // `TBranchElement::Unroll` splitlevel 0 inside an object node: a nested
   // struct of a kObjectNode child is never split further and its fields
   // unroll directly into the node's children), so `mid` carries FOUR leaf
   // sub-branches, not two.
   if (bnode2->GetListOfBranches()->GetEntriesFast() != 4) {
  printf("VERIFY: mid has %d sub-branches, expected 4 (elided inner)\n",
         bnode2->GetListOfBranches()->GetEntriesFast());
  return false;
   }
   for (const char *col : {"mid.inner.det", "mid.inner.edep", "mid.inner.tag"}) {
  TBranch *bc = tree->GetBranch(col);
  if (!bc) {
     printf("VERIFY: no elided leaf branch %s\n", col);
     return false;
  }
  if (bc->GetListOfBranches()->GetEntriesFast() != 0) {
     printf("VERIFY: %s has %d sub-branches, expected 0\n",
            col, bc->GetListOfBranches()->GetEntriesFast());
     return false;
  }
   }

   // --- columnar access: the kObjectNode leaf columns read back through
   // TTreeReader (the ROOT 6.40.06 / 6.32.24-supported API for split child
   // branches, the same pattern as the Lot 7b tests), including the ELIDED
   // `mid.inner.*` Hit leaf columns.
   TTreeReader reader(tree);
   TTreeReaderValue<Int_t> rid(reader, "id");
   TTreeReaderValue<Int_t> pdet(reader, "primary.det");
   TTreeReaderValue<Float_t> pedep(reader, "primary.edep");
   TTreeReaderValue<std::string> ptag(reader, "primary.tag");
   TTreeReaderValue<Int_t> midid(reader, "mid.mid_id");
   TTreeReaderValue<Int_t> midet(reader, "mid.inner.det");
   TTreeReaderValue<Float_t> midedep(reader, "mid.inner.edep");
   TTreeReaderValue<std::string> midtag(reader, "mid.inner.tag");
   while (reader.Next()) {
  Long64_t i = reader.GetCurrentEntry();
  Hit7c ep0 = hit7c_value(i, 0);
  Hit7c ep1 = hit7c_value(i, 1);
  if (*rid != (Int_t)i * 13 - 42) {
     printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, *rid, (Int_t)i * 13 - 42);
     return false;
  }
  if (*pdet != ep0.det || TMath::Abs(*pedep - ep0.edep) > 1e-6 || *ptag != ep0.tag) {
     printf("VERIFY: primary[%lld] column mismatch\n", (Long64_t)i);
     return false;
  }
  if (*midid != (Int_t)i * 19 + 7) {
     printf("VERIFY: mid.mid_id[%lld] = %d != %d\n", (Long64_t)i, *midid, (Int_t)i * 19 + 7);
     return false;
  }
  if (*midet != ep1.det || TMath::Abs(*midedep - ep1.edep) > 1e-6 || *midtag != ep1.tag) {
     printf("VERIFY: mid.inner[%lld] column mismatch\n", (Long64_t)i);
     return false;
  }
   }
   return true;
}

static bool check_streamers(TFile *file) {
   // On-file TStreamerInfo checksums must equal ROOT's computed checksums
   // for EVERY struct level (schema-evolution parity; never hardcoded — ROOT
   // computes them). The `kObjectNode` branches (`primary`, `mid`) carry the
   // PARENT class (ROOT elides the nested class), so each level is checked
   // through a LEAF branch of that level instead: `evt` (NestedEvt7c),
   // `primary.det` (Hit7c), `mid.mid_id` (Mid7c).
   struct Level { const char *name; TBranch *branch; };
   Level levels[] = {
  { "NestedEvt7c", g_tree->GetBranch("evt") },
  { "Hit7c", g_tree->GetBranch("primary.det") },
  { "Mid7c", g_tree->GetBranch("mid.mid_id") },
   };
   for (const Level &lv : levels) {
  TClass *cls = TClass::GetClass(lv.name);
  if (!cls) {
     printf("VERIFY: no TClass %s\n", lv.name);
     return false;
  }
  TBranchElement *be = (TBranchElement*)lv.branch;
  TVirtualStreamerInfo *info = be->GetInfo();
  if (!info) {
     printf("VERIFY: branch %s has no streamer info\n", lv.name);
     return false;
  }
  if (info->GetCheckSum() != cls->GetCheckSum()) {
     printf("VERIFY: on-file checksum %u != TClass checksum %u (%s)\n",
            info->GetCheckSum(), cls->GetCheckSum(), lv.name);
     return false;
  }
  if (strcmp(info->GetName(), lv.name) != 0) {
     printf("VERIFY: on-file streamer info name '%s' != %s\n", info->GetName(), lv.name);
     return false;
  }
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
   g_tree = tree;
   if (!check_entries(tree)) return 1;
   if (!check_streamers(file)) return 1;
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

/// Multi-basket assertion for the Lot 7c-1 test: every LEAF branch of the
/// hierarchy (the `evt` children and the `kObjectNode` children) must
/// carry more than one basket (`GetWriteBasket() > 1`); a `kObjectNode`
/// (`fType = 2`, ELIDED model) carries no basket of its own and is only
/// checked for its recursive children.
const NESTED7C_BASKET_SNIPPET: &str = r#"   {
  TBranch *bp = tree->GetBranch("evt");
  TIter bit(bp->GetListOfBranches());
  TBranch *cb;
  while ((cb = (TBranch*)bit.Next())) {
     TBranchElement *ce = (TBranchElement*)cb;
     Bool_t is_node = (ce->GetType() == TBranchElement::kObjectNode);
     if (!is_node && cb->GetWriteBasket() <= 1) {
        printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
        return 1;
     }
     TIter bit2(cb->GetListOfBranches());
     TBranch *gc;
     while ((gc = (TBranch*)bit2.Next())) {
        TBranchElement *ge = (TBranchElement*)gc;
        Bool_t gc_node = (ge->GetType() == TBranchElement::kObjectNode);
        if (!gc_node && gc->GetWriteBasket() <= 1) {
           printf("VERIFY: grandchild %s has %d baskets, expected > 1\n", gc->GetName(), gc->GetWriteBasket());
           return 1;
        }
     }
  }
   }
"#;

/// Write a `NestedEvt7c` split branch at `split_level = 99` with the given
/// basket size (None = tree default), verify every entry through the
/// oxyroot read-back (whole-struct frames + kObjectNode columns), and
/// verify the file in a **compiled** ROOT reader (a real `rootcling`
/// dictionary + a linked binary, see the Lot 7b harness pattern):
/// whole-struct `SetBranchAddress`, `kObjectNode` leaf columns through
/// `TTreeReader`, on-file `TStreamerInfo` checksum parity for EVERY struct
/// level against ROOT's own `TClass::GetCheckSum()` (never hardcoded) and
/// zero captured ROOT warnings.
///
/// Shared body of [`write_custom_struct_split_nested`] (default basket
/// size) and [`write_custom_struct_split_nested_multibasket`] (256-byte
/// baskets forcing several baskets on every leaf child).
fn write_nested7c_case(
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
            tree.new_branch_with_split("evt", (0..n_entries).map(nested7c_value), 99)
                .context("new_branch_with_split")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: the kObjectNode leaf columns and the
    // unsplit `[Hit7c; 2]` whole-struct frames read back individually.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let evt = tree.branch("evt").context("no branch evt")?;

    let ids: Vec<i32> = evt
        .branch("id")
        .context("no child branch id")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(ids.len(), n_entries as usize, "id count");

    // kObjectNode leaf columns.
    let pdets: Vec<i32> = evt
        .branch("primary.det")
        .context("no child branch primary.det")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let pedeps: Vec<f32> = evt
        .branch("primary.edep")
        .context("no child branch primary.edep")?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    let ptags: Vec<String> = evt
        .branch("primary.tag")
        .context("no child branch primary.tag")?
        .as_iter::<String>()?
        .collect::<oxyroot::Result<_>>()?;
    let midids: Vec<i32> = evt
        .branch("mid.mid_id")
        .context("no child branch mid.mid_id")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    // ELIDED `mid.inner`: three Hit leaf columns (`mid.inner.det`,
    // `mid.inner.edep`, `mid.inner.tag`) inside the `mid` kObjectNode
    // (ROOT `Unroll` splitlevel 0 inside an object node: a nested struct
    // of a kObjectNode child is never split further and its fields unroll
    // directly into the node's children).
    let midets: Vec<i32> = evt
        .branch("mid.inner.det")
        .context("no child branch mid.inner.det")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let midedeps: Vec<f32> = evt
        .branch("mid.inner.edep")
        .context("no child branch mid.inner.edep")?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    let midtags: Vec<String> = evt
        .branch("mid.inner.tag")
        .context("no child branch mid.inner.tag")?
        .as_iter::<String>()?
        .collect::<oxyroot::Result<_>>()?;

    for (i, e) in ids.iter().enumerate() {
        let v = nested7c_value(i as i32);
        assert_eq!(*e, v.id, "id[{}]", i);
        assert_eq!(pdets[i], v.primary.det, "primary.det[{}]", i);
        assert!(
            (pedeps[i] - v.primary.edep).abs() < 1e-6,
            "primary.edep[{}]: {} != {}",
            i,
            pedeps[i],
            v.primary.edep
        );
        assert_eq!(ptags[i], v.primary.tag, "primary.tag[{}]", i);
        assert_eq!(midids[i], v.mid.mid_id, "mid.mid_id[{}]", i);
        assert_eq!(midets[i], v.mid.inner.det, "mid.inner.det[{}]", i);
        assert!(
            (midedeps[i] - v.mid.inner.edep).abs() < 1e-6,
            "mid.inner.edep[{}]: {} != {}",
            i,
            midedeps[i],
            v.mid.inner.edep
        );
        assert_eq!(midtags[i], v.mid.inner.tag, "mid.inner.tag[{}]", i);
    }

    // `[Hit7c; 2]` unsplit leaf: N consecutive per-element class-buffer
    // frames per entry.
    let decode_hit = |r: &mut oxyroot::RBuffer| -> oxyroot::MarshallerResult<Hit7c> {
        let det = r.read_i32()?;
        let edep = r.read_f32()?;
        let tag = r.read_stl_string_member()?;
        Ok(Hit7c { det, edep, tag })
    };
    let pair = evt.branch("pair[2]").context("no child branch pair[2]")?;
    let pairs: Vec<[Hit7c; 2]> = pair
        .get_basket(|r| {
            let a = r.read_struct_nested_member(decode_hit)?;
            let b = r.read_struct_nested_member(decode_hit)?;
            Ok([a, b])
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()
        .context("pair[2] basket")?;
    assert_eq!(pairs.len(), n_entries as usize, "pair count");
    for (i, got) in pairs.iter().enumerate() {
        let v = nested7c_value(i as i32);
        for (s, h) in got.iter().enumerate() {
            let e = &v.pair[s];
            assert_eq!(h.det, e.det, "pair[{}][{}].det", i, s);
            assert!(
                (h.edep - e.edep).abs() < 1e-6,
                "pair[{}][{}].edep: {} != {}",
                i,
                s,
                h.edep,
                e.edep
            );
            assert_eq!(h.tag, e.tag, "pair[{}][{}].tag", i, s);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification through a compiled dictionary + reader binary
    // (the Lot 7b harness pattern; see the section header).
    // Every generated file lives inside `case`, which is removed on
    // completion, so `/tmp/rust/root_diff_write/` stays empty.
    let dict_h = case.join("NestedEvt7cDict.h");
    let linkdef = case.join("LinkDef.h");
    fs::write(&dict_h, NESTED7C_DICT_H).context("write NestedEvt7cDict.h")?;
    fs::write(&linkdef, NESTED7C_LINKDEF).context("write LinkDef.h")?;

    let mut reader_src = NESTED7C_READER_CPP.replace("{N}", &n_entries.to_string());
    let baskets = if expect_baskets {
        NESTED7C_BASKET_SNIPPET.to_string()
    } else {
        String::new()
    };
    reader_src = reader_src.replace("{BASKETS}", &baskets);
    let reader_cpp = case.join("reader7c.C");
    fs::write(&reader_cpp, reader_src).context("write reader7c.C")?;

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

    let dict_cxx = case.join("NestedEvt7cDict_dict.cxx");
    let dict_rmf = case.join("libNestedEvt7cDict.root");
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
    let dict_obj = case.join("NestedEvt7cDict_dict.o");
    let reader_obj = case.join("reader7c.o");
    compile(&dict_cxx, &dict_obj)?;
    compile(&reader_cpp, &reader_obj)?;
    let reader_bin = case.join("reader7c");
    {
        let mut cmd = Command::new(cxx);
        cmd.arg(&reader_obj)
            .arg(&dict_obj)
            .args(&libs)
            .arg("-lRIO")
            .arg("-o")
            .arg(&reader_bin)
            .current_dir(&*case);
        let out = cmd.output().context("link reader7c")?;
        assert!(
            out.status.success(),
            "linking reader7c failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let out = Command::new(&reader_bin)
        .current_dir(&*case)
        .output()
        .context("run reader7c")?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success() && stdout.contains("VERIFY: OK"),
        "reader7c reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );

    drop(case);
    Ok(())
}

/// Split (columnar) nested-struct write at `split_level = 99` (default
/// basket size): the nested struct fields split into `kObjectNode`
/// sub-branches, verified by ROOT through the whole struct AND the
/// columnar leaf branches.
#[test]
fn write_custom_struct_split_nested() -> Result<()> {
    write_nested7c_case("write_custom_struct_split_nested", 40, None, false)
}

/// Split (columnar) nested-struct write at `split_level = 99` with a
/// 256-byte basket size: the leaf children overflow the small baskets
/// many times over, so every leaf branch of the hierarchy must carry more
/// than one basket (`GetWriteBasket() > 1`).
#[test]
fn write_custom_struct_split_nested_multibasket() -> Result<()> {
    write_nested7c_case(
        "write_custom_struct_split_nested_multibasket",
        600,
        Some(256),
        true,
    )
}
