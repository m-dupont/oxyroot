// Derive-macro write tests — outer6b lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use std::fs;

use anyhow::{Context, Result};
use oxyroot::Marshaler;
use std::path::Path;
use std::process::Command;

// -----------------------------------------------------------------------
// Lot 6b (criterion 3): custom structs with `[Inner; N]` fixed arrays and
// `Vec<Inner>` vectors of custom structs — one unsplit (`splitlevel = 0`)
// `TBranchElement` branch whose nested-collection members are written
// through the ROOT `WriteClassBuffer` per-entry framing
// (`WBuffer::write_struct_nested_array_member` /
// `WBuffer::write_struct_vec_nested_member`), verified entry-by-entry by
// ROOT under both 6.32.24 and 6.40.06 with zero warnings/errors.
//
// The on-file `TStreamerInfo` records must carry the exact ROOT metadata:
// `fixed` a `TStreamerObjectAny` with `fType = 82` (`kOffsetL + kAny`),
// `fArrayLength = 2`, `fSize = 2 * sizeof(Inner)`; `items` a
// `TStreamerSTL` with `fTypeName = "vector<Inner>"`, `fCtype = 61`
// (`kObject`) and the ROOT title `" (Inner)"`; and the checksum parity
// (`si->GetCheckSum() == cls->GetCheckSum()`) must hold for EVERY class
// of the chain.
//
// ROOT verification runs through a **compiled** dictionary + reader
// binary, not an interpreted cling macro: cling's interpreter
// heap-corrupts on interpreted structs holding collection-of-struct
// members (`[Inner; 2]` and `std::vector<Inner>`) — the crash
// reproduces identically on a ROOT-written reference file with the same
// shapes — while a real dictionary built by `rootcling` reads the same
// files cleanly under both ROOT versions. The dictionary is generated
// from plain C++ structs **without** `ClassDef` (no vtable, so the
// dictionary's `TClass::GetCheckSum()` equals the foreign-class checksum
// oxyroot writes, which the reader asserts). The compiler and flags come
// from `root-config` (`--cxx`, `--cflags`, `--libs`) for portability;
// the dictionary and the reader MUST be built against the same ROOT
// version as the running test (mixing versions gives
// `TGenericClassInfo` symbol mismatches at link/run). Every generated
// `.h`/`.cxx`/`.pcm`/object/binary lives inside the test's `CaseDir`,
// which is removed on completion, so `/tmp/rust/root_diff_write/` stays
// empty.
// -----------------------------------------------------------------------

/// Plain C++ struct definitions of the Lot 6b chain, emitted as
/// `Outer6bDict.h` for `rootcling` (first level first: `Leaf`, then
/// `Inner`, then `Outer`), matching the Rust structs field-for-field
/// (same order, same types). They carry **no** `ClassDef` macro: a
/// `ClassDef`-derived class gets a vtable and its own interpreter
/// dictionary, whose checksum would not match the foreign-class
/// checksum oxyroot writes; the `LinkDef` pragmas below generate the
/// dictionary from these plain structs instead.
const OUTER6B_DICT_H: &str = r#"#include "TObject.h"
#include <vector>
#include <string>

struct Leaf {
   Int_t tag;
   Double_t d;
};
struct Inner {
   Int_t id;
   Leaf leaf;
   std::string lbl;
   std::vector<int> vals;
};
struct Outer {
   Int_t id;
   Inner fixed[2];
   std::vector<Inner> items;
};
"#;

/// `rootcling` LinkDef for `Outer6bDict.h`: link the three plain structs
/// and the `vector<Inner>` collection proxy (the `+` suffix tells
/// cling to also generate the collection proxy dictionary). The
/// `#ifdef __CLING__` guard keeps the file a no-op for the plain C++
/// compiler.
const OUTER6B_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class Leaf+;
#pragma link C++ class Inner+;
#pragma link C++ class Outer+;
#pragma link C++ class vector<Inner>+;
#endif
"#;

/// C++ source of the compiled Lot 6b reader binary, written as
/// `reader6b.C` and compiled together with the generated dictionary.
/// It installs a strict warning handler (any ROOT warning captured
/// while opening + reading the file fails the run, mirroring the
/// `SetErrorHandler` discipline of the cling macros), then checks the
/// entry count, every field of every entry (the mirror of
/// [`outer6b_value`]) and the on-file `TStreamerInfo` records:
/// checksum parity for EVERY class (`si->GetCheckSum() ==
/// cls->GetCheckSum()`), exactly ONE record for the duplicated nested
/// class, and the collection element metadata decoded from the ROOT
/// probe (`Outer.fixed`: fType 82, fTypeName "Inner", fArrayLength 2,
/// fSize 2 * sizeof(Inner); `Outer.items`: fTypeName "vector<Inner>",
/// fCtype 61, title " (Inner)"; `Inner.leaf`: fType 62,
/// fSize = sizeof(Leaf)).
///
/// `{N}` is replaced by the expected entry count and `{BASKETS}` by the
/// optional multi-basket assertion (the basket size / basket count of
/// the `data` branch), so the same template serves the single-basket
/// and multi-basket variants.
const OUTER6B_READER_CPP: &str = r##"#include "Outer6bDict.h"
#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TClass.h"
#include "TList.h"
#include "TObjString.h"
#include "TSystem.h"
#include "TError.h"
#include "TMath.h"
#include "TStreamerInfo.h"
#include "TStreamerElement.h"
#include <cstdio>
#include <cstring>
#include <climits>
#include <cfloat>

static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
  g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static bool check_entries(TTree *tree) {
   Outer *v = 0;
   tree->SetBranchAddress("data", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
  if (tree->GetEntry(i) <= 0) {
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     return false;
  }
  if (!v) {
     printf("VERIFY: data[%lld] is null\n", (Long64_t)i);
     return false;
  }
  if (v->id != (Int_t)i * 13 - 7) {
     printf("VERIFY: data[%lld].id = %d != %d\n", (Long64_t)i, v->id, (Int_t)i * 13 - 7);
     return false;
  }
  // fixed[0] = inner6b_value(i, 0)
  if (v->fixed[0].id != (Int_t)i * 31) {
     printf("VERIFY: data[%lld].fixed[0].id = %d != %d\n", (Long64_t)i, v->fixed[0].id, (Int_t)i * 31);
     return false;
  }
  if (v->fixed[0].leaf.tag != (Int_t)i * 7 + 3) {
     printf("VERIFY: data[%lld].fixed[0].leaf.tag = %d != %d\n", (Long64_t)i, v->fixed[0].leaf.tag, (Int_t)i * 7 + 3);
     return false;
  }
  if (TMath::Abs(v->fixed[0].leaf.d - ((Double_t)i * 0.25 + 0.5)) > 1e-12) {
     printf("VERIFY: data[%lld].fixed[0].leaf.d = %g != %g\n", (Long64_t)i, v->fixed[0].leaf.d, (Double_t)i * 0.25 + 0.5);
     return false;
  }
  {
     std::string e0l;
     switch ((Int_t)i % 4) {
        case 0: e0l = ""; break;
        case 1: e0l = "hi"; break;
        case 2: e0l = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
        default: e0l = std::string(300, 'x'); break;
     }
     if (v->fixed[0].lbl != e0l) {
        printf("VERIFY: data[%lld].fixed[0].lbl = '%s' != '%s'\n", (Long64_t)i, v->fixed[0].lbl.c_str(), e0l.c_str());
        return false;
     }
  }
  {
     Int_t n0 = 0 % 3;
     if ((Int_t)v->fixed[0].vals.size() != n0) {
        printf("VERIFY: data[%lld].fixed[0].vals size %d != %d\n", (Long64_t)i, (Int_t)v->fixed[0].vals.size(), n0);
        return false;
     }
  }
  // fixed[1] = extreme Inner
  if (v->fixed[1].id != (Int_t)i * 17 + 5) {
     printf("VERIFY: data[%lld].fixed[1].id = %d != %d\n", (Long64_t)i, v->fixed[1].id, (Int_t)i * 17 + 5);
     return false;
  }
  if (v->fixed[1].leaf.tag != INT_MIN + (Int_t)i) {
     printf("VERIFY: data[%lld].fixed[1].leaf.tag = %d != INT_MIN+%d\n", (Long64_t)i, v->fixed[1].leaf.tag, (Int_t)i);
     return false;
  }
  if (!(v->fixed[1].leaf.d == (Double_t)1.7976931348623157e308)) {
     printf("VERIFY: data[%lld].fixed[1].leaf.d is not DBL_MAX\n", (Long64_t)i);
     return false;
  }
  if (!v->fixed[1].lbl.empty() || !v->fixed[1].vals.empty()) {
     printf("VERIFY: data[%lld].fixed[1] lbl/vals not empty\n", (Long64_t)i);
     return false;
  }
  // items: count cycles 0..3, element j (1-based) = inner6b_value(i, j)
  Int_t nit = (Int_t)i % 4;
  if ((Int_t)v->items.size() != nit) {
     printf("VERIFY: data[%lld].items size %d != %d\n", (Long64_t)i, (Int_t)v->items.size(), nit);
     return false;
  }
  for (Int_t j = 0; j < nit; j++) {
     const Inner &it = v->items[j];
     Int_t jj = j + 1;
     if (it.id != (Int_t)i * 31 + jj) {
        printf("VERIFY: data[%lld].items[%d].id = %d != %d\n", (Long64_t)i, j, it.id, (Int_t)i * 31 + jj);
        return false;
     }
     if (it.leaf.tag != (Int_t)i * 7 + jj + 3) {
        printf("VERIFY: data[%lld].items[%d].leaf.tag = %d != %d\n", (Long64_t)i, j, it.leaf.tag, (Int_t)i * 7 + jj + 3);
        return false;
     }
     if (TMath::Abs(it.leaf.d - ((Double_t)i + (Double_t)jj) * 0.25 - 0.5) > 1e-12) {
        printf("VERIFY: data[%lld].items[%d].leaf.d = %g\n", (Long64_t)i, j, it.leaf.d);
        return false;
     }
     std::string el;
     switch ((i + jj) % 4) {
        case 0: el = ""; break;
        case 1: el = "hi"; break;
        case 2: el = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
        default: el = std::string(300, 'x'); break;
     }
     if (it.lbl != el) {
        printf("VERIFY: data[%lld].items[%d].lbl = '%s' != '%s'\n", (Long64_t)i, j, it.lbl.c_str(), el.c_str());
        return false;
     }
     Int_t nv = (jj % 3);
     if ((Int_t)it.vals.size() != nv) {
        printf("VERIFY: data[%lld].items[%d].vals size %d != %d\n", (Long64_t)i, j, (Int_t)it.vals.size(), nv);
        return false;
     }
     for (Int_t k = 0; k < nv; k++) {
        if (it.vals[k] != (Int_t)i * 100 + k) {
           printf("VERIFY: data[%lld].items[%d].vals[%d] mismatch\n", (Long64_t)i, j, k);
           return false;
        }
     }
  }
   }
   return true;
}

static bool check_streamers(TFile *file) {
   const char *classes[] = { "Outer", "Inner", "Leaf" };
   TList *sils = file->GetStreamerInfoList();
   if (!sils || sils->GetEntries() == 0) {
  printf("VERIFY: file carries no streamer info list\n");
  return false;
   }
   for (Int_t c = 0; c < 3; c++) {
  TClass *cls = TClass::GetClass(classes[c]);
  if (!cls) {
     printf("VERIFY: no TClass %s\n", classes[c]);
     return false;
  }
  Bool_t found = kFALSE;
  for (Int_t k = 0; k < sils->GetEntries(); k++) {
     TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
     if (strcmp(si->GetName(), classes[c]) != 0) continue;
     if (si->GetClassVersion() != 1) {
        printf("VERIFY: on-file %s fClassVersion %d != 1\n",
               classes[c], si->GetClassVersion());
        return false;
     }
     if (si->GetCheckSum() != cls->GetCheckSum()) {
        printf("VERIFY: on-file %s fCheckSum %u != TClass checksum %u\n",
               classes[c], si->GetCheckSum(), cls->GetCheckSum());
        return false;
     }
     found = kTRUE;
     break;
  }
  if (!found) {
     printf("VERIFY: on-file streamer info list has no record for %s\n", classes[c]);
     return false;
  }
   }
   // The duplicated `Inner` references (fixed[0], fixed[1], items) must
   // collapse to exactly ONE on-file record for `Inner`.
   Int_t inner_count = 0;
   for (Int_t k = 0; k < sils->GetEntries(); k++) {
  TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
  if (strcmp(si->GetName(), "Inner") == 0) inner_count++;
   }
   if (inner_count != 1) {
  printf("VERIFY: %d on-file Inner records, expected exactly 1\n", inner_count);
  return false;
   }
   // Collection element metadata of `Outer`.
   for (Int_t k = 0; k < sils->GetEntries(); k++) {
  TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
  if (strcmp(si->GetName(), "Outer") != 0) continue;
  for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
     TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
     if (strcmp(el->GetName(), "fixed") == 0) {
        if (el->GetType() != 82) {
           printf("VERIFY: Outer.fixed fType %d != 82 (kOffsetL + kAny)\n", el->GetType());
           return false;
        }
        if (strcmp(el->GetTypeName(), "Inner") != 0) {
           printf("VERIFY: Outer.fixed fTypeName '%s' != Inner\n", el->GetTypeName());
           return false;
        }
        if (el->GetArrayDim() != 1 || el->GetArrayLength() != 2 || el->GetMaxIndex(0) != 2) {
           printf("VERIFY: Outer.fixed arrdim %d / arrlen %d / maxidx %d != 1 / 2 / 2\n",
                  el->GetArrayDim(), el->GetArrayLength(), el->GetMaxIndex(0));
           return false;
        }
        UInt_t expect_size = 2 * TClass::GetClass("Inner")->Size();
        if (el->GetSize() != (Int_t)expect_size) {
           printf("VERIFY: Outer.fixed fSize %d != 2 * sizeof(Inner) %u\n",
                  el->GetSize(), (UInt_t)expect_size);
           return false;
        }
     }
     if (strcmp(el->GetName(), "items") == 0) {
        if (el->GetType() != 300) {
           printf("VERIFY: Outer.items fType %d != 300 (kSTL)\n", el->GetType());
           return false;
        }
        if (strcmp(el->GetTypeName(), "vector<Inner>") != 0) {
           printf("VERIFY: Outer.items fTypeName '%s' != vector<Inner>\n", el->GetTypeName());
           return false;
        }
        TStreamerSTL *stl = 0;
        if (el->IsA() == TStreamerSTL::Class()) stl = (TStreamerSTL*)el;
        if (!stl) {
           printf("VERIFY: Outer.items element is not a TStreamerSTL\n");
           return false;
        }
        if (stl->GetCtype() != 61) {
           printf("VERIFY: Outer.items fCtype %d != 61 (kObject)\n", stl->GetCtype());
           return false;
        }
        if (strcmp(stl->GetTitle(), " (Inner)") != 0) {
           printf("VERIFY: Outer.items title '%s' != ' (Inner)'\n", stl->GetTitle());
           return false;
        }
     }
  }
   }
   // Inner's own `leaf` element must also be a TStreamerObjectAny with
   // fType 62 and fSize = sizeof(Leaf).
   for (Int_t k = 0; k < sils->GetEntries(); k++) {
  TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
  if (strcmp(si->GetName(), "Inner") != 0) continue;
  for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
     TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
     if (strcmp(el->GetName(), "leaf") != 0) continue;
     if (el->GetType() != 62) {
        printf("VERIFY: Inner.leaf fType %d != 62 (kAny)\n", el->GetType());
        return false;
     }
     if (strcmp(el->GetTypeName(), "Leaf") != 0) {
        printf("VERIFY: Inner.leaf fTypeName '%s' != Leaf\n", el->GetTypeName());
        return false;
     }
     if (el->GetSize() != (Int_t)TClass::GetClass("Leaf")->Size()) {
        printf("VERIFY: Inner.leaf fSize %d != sizeof(Leaf)\n", el->GetSize());
        return false;
     }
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

/// Multi-basket assertion appended to the reader source when the test
/// forces a small basket size: the `data` branch must carry the
/// configured basket size and more than one basket.
const OUTER6B_BASKET_SNIPPET: &str = r#"   {
  TBranch *b = tree->GetBranch("data");
  if (!b) {
     printf("VERIFY: no branch data\n");
     return 1;
  }
  if (b->GetBasketSize() != {BS}) {
     printf("VERIFY: data GetBasketSize() %d != {BS}\n", b->GetBasketSize());
     return 1;
  }
  Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
  if (nb <= 1) {
     printf("VERIFY: data has %d baskets, expected > 1\n", nb);
     return 1;
  }
   }
"#;

/// Leaf struct of the Lot 6b chain (same layout as the Lot 6a `Leaf`).
#[derive(Marshaler)]
#[oxyroot(class_name = "Leaf")]
struct Leaf6b {
    tag: i32,
    d: f64,
}

/// Middle struct: a nested `Leaf` plus a `String` and a `Vec<i32>`
/// member (the nested level's own members keep the regular in-struct
/// framing, proving the collection framing is uniformly recursive).
#[derive(Marshaler)]
#[oxyroot(class_name = "Inner")]
struct Inner6b {
    id: i32,
    #[oxyroot(rename = "leaf")]
    lf: Leaf6b,
    lbl: String,
    vals: Vec<i32>,
}

/// Outer struct: a `[Inner; 2]` fixed array and a `Vec<Inner>` member.
#[derive(Marshaler)]
#[oxyroot(class_name = "Outer")]
struct Outer6b {
    id: i32,
    #[oxyroot(rename = "fixed")]
    fx: [Inner6b; 2],
    #[oxyroot(rename = "items")]
    it: Vec<Inner6b>,
}

/// Expected value of `Outer6b` entry `i` (shared by the ROOT macros and
/// the oxyroot read-back so both sides compute the same expectation):
/// the `items` count cycles 0..3 (including the empty vector), every
/// `Inner` exercises a different string length class, and the extreme
/// values (`i32::MIN`, `f64::MAX`) appear in the second array slot.
fn outer6b_value(i: i32) -> Outer6b {
    Outer6b {
        id: i * 13 - 7,
        fx: [
            inner6b_value(i, 0),
            Inner6b {
                id: i * 17 + 5,
                lf: Leaf6b {
                    tag: i32::MIN + i,
                    d: f64::MAX,
                },
                lbl: String::new(),
                vals: Vec::new(),
            },
        ],
        it: (0..(i % 4) as usize)
            .map(|j| inner6b_value(i, j + 1))
            .collect(),
    }
}

/// Expected value of the `Inner6b` element `(i, j)`.
fn inner6b_value(i: i32, j: usize) -> Inner6b {
    Inner6b {
        id: i * 31 + j as i32,
        lf: Leaf6b {
            tag: i * 7 + j as i32 + 3,
            d: (i as f64 + j as f64) * 0.25 + 0.5,
        },
        lbl: match (i + j as i32) % 4 {
            0 => String::new(),
            1 => "hi".to_string(),
            2 => "h\u{e9}llo \u{1f680}".to_string(),
            _ => "x".repeat(300),
        },
        vals: (0..(j % 3)).map(|k| i * 100 + k as i32).collect(),
    }
}

/// Write an `Outer6b` struct branch (one unsplit `TBranchElement` with a
/// `[Inner; 2]` array and a `Vec<Inner>` member), verify every field of
/// every entry in `oxyroot` and in a **compiled** ROOT reader (a real
/// `rootcling` dictionary + a linked binary, see the section header),
/// and assert the on-file `TStreamerInfo` checksums and the collection
/// element metadata for EVERY class of the chain.
///
/// Shared body of [`write_custom_struct_with_nested_array`],
/// [`write_custom_struct_with_vec_nested`] and
/// [`write_custom_struct_with_nested_collections_multibasket`];
/// `basket_size` is `None` for the tree default (single basket) or
/// `Some(256)` to force many baskets across the variable-length entries.
fn write_outer6b_case(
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
            tree.new_branch_with_split("data", (0..n_entries).map(outer6b_value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact entry count and exact per-entry
    // values. The struct is written as raw members (no per-entry
    // header), so the branch is read back through `get_basket` with a
    // manual decode mirroring the derive's marshal order: `id` a bare
    // scalar, `fixed` the 2 consecutive per-element frames
    // (`read_struct_nested_array_member`) and `items` the object-wise
    // vector block (`read_struct_vec_nested_member`).
    //
    // `decode_inner` is a free function (not a closure) so the fn item
    // is `Copy` and can be passed by value to both collection members.
    fn decode_inner(r: &mut oxyroot::RBuffer) -> oxyroot::MarshallerResult<Inner6b> {
        let id = r.read_i32()?;
        let lf = r.read_struct_nested_member(|r| {
            Ok(Leaf6b {
                tag: r.read_i32()?,
                d: r.read_f64()?,
            })
        })?;
        let lbl = r.read_stl_string_member()?;
        let vals = r.read_stl_vec_i32()?;
        Ok(Inner6b { id, lf, lbl, vals })
    }
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Outer6b> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| {
            let id = r.read_i32()?;
            let mut fx = r.read_struct_nested_array_member(2, decode_inner)?;
            let it = r.read_struct_vec_nested_member(decode_inner)?;
            let fx0 = fx.remove(0);
            let fx1 = fx.remove(0);
            Ok(Outer6b {
                id,
                fx: [fx0, fx1],
                it,
            })
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    assert_eq!(vals.len(), n_entries as usize, "value count");
    for (i, v) in vals.iter().enumerate() {
        let e = outer6b_value(i as i32);
        assert_eq!(v.id, e.id, "data[{}].id", i);
        for k in 0..2 {
            assert_eq!(v.fx[k].id, e.fx[k].id, "data[{}].fixed[{}].id", i, k);
            assert_eq!(
                v.fx[k].lf.tag, e.fx[k].lf.tag,
                "data[{}].fixed[{}].leaf.tag",
                i, k
            );
            assert_eq!(
                v.fx[k].lf.d, e.fx[k].lf.d,
                "data[{}].fixed[{}].leaf.d",
                i, k
            );
            assert_eq!(v.fx[k].lbl, e.fx[k].lbl, "data[{}].fixed[{}].lbl", i, k);
            assert_eq!(v.fx[k].vals, e.fx[k].vals, "data[{}].fixed[{}].vals", i, k);
        }
        assert_eq!(v.it.len(), e.it.len(), "data[{}].items size", i);
        for (j, (got, exp)) in v.it.iter().zip(e.it.iter()).enumerate() {
            assert_eq!(got.id, exp.id, "data[{}].items[{}].id", i, j);
            assert_eq!(got.lf.tag, exp.lf.tag, "data[{}].items[{}].leaf.tag", i, j);
            assert_eq!(got.lf.d, exp.lf.d, "data[{}].items[{}].leaf.d", i, j);
            assert_eq!(got.lbl, exp.lbl, "data[{}].items[{}].lbl", i, j);
            assert_eq!(got.vals, exp.vals, "data[{}].items[{}].vals", i, j);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification through a compiled dictionary + reader
    // binary (see the section header for why cling is not used here).
    //
    // Every generated file (the dictionary header, the LinkDef, the
    // generated `.cxx`/`.pcm`/objects, the reader source and its
    // binary) lives inside `case`, which is removed on completion, so
    // `/tmp/rust/root_diff_write/` stays empty. The compiler and flags
    // come from `root-config` so the test does not hardcode a C++
    // compiler; `rootcling` and `root-config` are resolved on `PATH`
    // exactly like the `root` binary the other tests of this suite use
    // (the suite requires a sourced ROOT environment either way).
    let dict_h = case.join("Outer6bDict.h");
    let linkdef = case.join("LinkDef.h");
    fs::write(&dict_h, OUTER6B_DICT_H).context("write Outer6bDict.h")?;
    fs::write(&linkdef, OUTER6B_LINKDEF).context("write LinkDef.h")?;

    let mut reader_src = OUTER6B_READER_CPP.replace("{N}", &n_entries.to_string());
    let baskets = if expect_baskets {
        let bs = basket_size.unwrap_or({
            // `WriterTree::new` defaults to the 32 KiB basket size.
            32 * 1024
        });
        OUTER6B_BASKET_SNIPPET.replace("{BS}", &bs.to_string())
    } else {
        String::new()
    };
    reader_src = reader_src.replace("{BASKETS}", &baskets);
    let reader_cpp = case.join("reader6b.C");
    fs::write(&reader_cpp, reader_src).context("write reader6b.C")?;

    // `root-config` flags: the compiler (`--cxx`), the compile flags
    // (`--cflags`, which include the ROOT include directory) and the
    // link flags (`--libs`, which include the ROOT library directory
    // and an rpath). Splitting on whitespace is safe here: none of the
    // emitted flags contain spaces (verified against ROOT 6.32.24 and
    // 6.40.06 `root-config` output).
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

    // Generate the dictionary from the plain structs + LinkDef.
    // `rootcling` may print benign diagnostics on some environments
    // (e.g. ROOT 6.32.24's "cannot extract standard library include
    // paths" while probing for g++-11) while still exiting 0 and
    // producing a correct dictionary, so only the exit status is
    // checked; the stderr is surfaced on failure.
    let dict_cxx = case.join("Outer6bDict_dict.cxx");
    let dict_rmf = case.join("libOuter6bDict.root");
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

    // Compile the dictionary and the reader, then link them together.
    // The dictionary and the reader MUST be compiled against the same
    // ROOT version (the running test's `root-config`), otherwise the
    // `TGenericClassInfo` symbols mismatch at link/run time.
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
    let dict_obj = case.join("Outer6bDict_dict.o");
    let reader_obj = case.join("reader6b.o");
    compile(&dict_cxx, &dict_obj)?;
    compile(&reader_cpp, &reader_obj)?;
    let reader_bin = case.join("reader6b");
    {
        let mut cmd = Command::new(cxx);
        cmd.arg(&reader_obj)
            .arg(&dict_obj)
            .args(&libs)
            .arg("-lRIO")
            .arg("-o")
            .arg(&reader_bin)
            .current_dir(&*case);
        let out = cmd.output().context("link reader6b")?;
        assert!(
            out.status.success(),
            "linking reader6b failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Run the reader inside `case` (it opens `o.root` relative to its
    // working directory) and require the clean `VERIFY: OK` exit.
    let out = Command::new(&reader_bin)
        .current_dir(&*case)
        .output()
        .context("run reader6b")?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success() && stdout.contains("VERIFY: OK"),
        "reader6b reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );

    drop(case);
    Ok(())
}

/// Custom struct with a `[Inner; 2]` fixed array member written as one
/// unsplit `TBranchElement` branch (single basket, tree-default basket
/// size): 40 entries covering every string length class and the extreme
/// values, read back exactly by ROOT with the on-file checksum parity
/// asserted for all three classes.
#[test]
fn write_custom_struct_with_nested_array() -> Result<()> {
    write_outer6b_case("write_custom_struct_with_nested_array", 40, None, false)
}

/// Same struct with the `Vec<Inner>` member exercised across the empty /
/// 1 / 2 / 3-element length classes (single basket, tree-default basket
/// size).
#[test]
fn write_custom_struct_with_vec_nested() -> Result<()> {
    write_outer6b_case("write_custom_struct_with_vec_nested", 40, None, false)
}

/// Same struct with a small (256-byte) basket size forcing the
/// variable-length `[Inner; 2]` + `Vec<Inner>` entries across many
/// baskets, exercising the multi-basket `TBranchElement` / entry-offset
/// path with nested collections. ROOT must confirm `> 1` basket.
#[test]
fn write_custom_struct_with_nested_collections_multibasket() -> Result<()> {
    write_outer6b_case(
        "write_custom_struct_with_nested_collections_multibasket",
        600,
        Some(256),
        true,
    )
}
