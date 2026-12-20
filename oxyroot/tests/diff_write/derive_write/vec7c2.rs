// Derive-macro write tests — vec7c2 lot (pure code motion out of the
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
// Lot 7c-2: split (columnar) writing of a `std::vector<Inner>` member of
// a custom struct — `VecEvt7c2 { int id; std::vector<Hit7c2> hits;
// Mid7c2 mid }` with `Mid7c2 { int mid_id; std::vector<Hit7c2> sub_hits }`
// and `Hit7c2 { int det; float edep; float pos[2]; std::string tag }`,
// written through `WriterTree::new_branch_with_split` at `split_level =
// 99` (and at `1`, where a `Vec<Inner>` stays ONE unsplit leaf).
//
// ROOT 6.40.06 splits a `std::vector<Inner>` member into a
// `kSTLNode` count branch (`fType = 4`, `fStreamerType = 300`,
// `fSplitLevel = parent_level - 1`, `fEntryOffsetLen = 1000`, one leaf
// `<name>_`) plus one `kSTLMemberNode` column per splittable element
// field (`fType = 41`, `fSplitLevel = 0`, name `<stl>.<field>` with the
// `[N]` suffix for a `[T; N]` field, leaf name without `[N]`, leaf title
// `<field>[<stl>_]`, the ELEMENT struct's class/checksum, shared
// `fMaximum` = the largest element count seen). The unit tests in
// `oxyroot/src/rtree/branch/wbranch.rs` assert that hierarchy field by
// field; this section verifies the FILE itself in a compiled ROOT reader
// (the Lot 7b/7c-1 harness pattern): whole-struct `SetBranchAddress`,
// the `kSTLNode` count column and every `kSTLMemberNode` column through
// `TTreeReader`, the `kSTLMemberNode` metadata (`fType = 41`,
// `fSplitLevel = 0`, non-null in-memory `GetBranchCount()`, `GetMaximum()`
// = the max element count) on branches AND leaves, on-file
// `TStreamerInfo` checksum parity for every struct level against ROOT's
// own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
// warnings/errors (`SetErrorHandler`).
// -----------------------------------------------------------------------

/// Expected element count of entry `i`: `i % 5`, so the vector sizes
/// cycle `0, 1, 2, 3, 4` (including the empty vector) and the maximum
/// element count is 4.
fn vec7c2_len(i: i32) -> usize {
    (i % 5) as usize
}

/// Element tag of entry `i`, slot `j`: cycles through every string length
/// class ROOT frames differently (empty, short ASCII, multi-byte UTF-8,
/// longer than 255 bytes via the `0xFF` escape + 4-byte BE length path)
/// plus a plain entry-dependent value.
fn hit7c2_tag(i: i32, j: usize) -> String {
    match (i + j as i32) % 5 {
        0 => String::new(),
        1 => "hi".to_string(),
        2 => "h\u{e9}llo \u{1f680}".to_string(),
        3 => "x".repeat(300),
        _ => format!("h{}-{}", i, j),
    }
}

/// Expected `Hit7c2D` element of entry `i`, slot `j` (shared by the
/// compiled ROOT reader and the oxyroot read-back so both sides compute
/// the same expectation; every float is exactly representable in `f32`).
fn hit7c2d_value(i: i32, j: usize) -> Hit7c2D {
    Hit7c2D {
        det: i * 17 + j as i32 * 3 - 5,
        edep: (i as f32) * 0.5 + (j as f32) * 0.25,
        pos: [0.1, 0.2],
        tag: hit7c2_tag(i, j),
    }
}

/// The element struct of the Lot 7c-2 differential test: one primitive
/// scalar, a `float[2]` and a `std::string` (the string column exercises
/// the `TStreamerSTLstring` framing of a `kSTLMemberNode`). Field
/// indices: `0 = det`, `1 = edep`, `2 = pos`, `3 = tag`.
#[derive(Marshaler, Debug, PartialEq)]
#[oxyroot(class_name = "Hit7c2D")]
struct Hit7c2D {
    det: i32,
    edep: f32,
    pos: [f32; 2],
    tag: String,
}

/// The nested holder of the Lot 7c-2 differential test.
#[derive(Marshaler)]
#[oxyroot(class_name = "Mid7c2D")]
struct Mid7c2D {
    mid_id: i32,
    sub_hits: Vec<Hit7c2D>,
}

/// The top-level struct of the Lot 7c-2 differential test.
#[derive(Marshaler)]
#[oxyroot(class_name = "VecEvt7c2D")]
struct VecEvt7c2D {
    id: i32,
    hits: Vec<Hit7c2D>,
    mid: Mid7c2D,
}

/// Expected `VecEvt7c2D` value of entry `i` (shared by the compiled ROOT
/// reader and the oxyroot read-back so both sides compute the same
/// expectation): the vector length cycles `0..4`, `mid.sub_hits` uses the
/// element slots offset by one so both columns are distinguished.
fn vec_evt7c2d_value(i: i32) -> VecEvt7c2D {
    let n = vec7c2_len(i);
    VecEvt7c2D {
        id: i * 13 - 42,
        hits: (0..n).map(|j| hit7c2d_value(i, j)).collect(),
        mid: Mid7c2D {
            mid_id: i * 19 + 7,
            sub_hits: (0..n).map(|j| hit7c2d_value(i, j + 1)).collect(),
        },
    }
}

/// Largest element count written by any entry of [`vec_evt7c2d_value`]
/// for the first `n` entries: the `fMaximum` of every `kSTLNode` /
/// `kSTLMemberNode` branch.
fn vec7c2_max_len(n: i32) -> i32 {
    (0..n).map(|i| vec7c2_len(i) as i32).max().unwrap_or(0)
}

/// The expected `VecEvt7c2D` values of entries `0..n` (the read-back
/// expectation, built from [`vec_evt7c2d_value`]).
fn vec7c2d_expectations(n: i32) -> Vec<VecEvt7c2D> {
    (0..n).map(vec_evt7c2d_value).collect()
}

/// One value of a `kSTLMemberNode` / `kSTLNode` column entry, decoded
/// from the basket buffer of one entry.
#[derive(Clone, Debug)]
enum ColVal {
    I32(i32),
    F32(f32),
    Str(String),
}

/// Column kind of a `kSTLMemberNode` / `kSTLNode` entry decode.
#[derive(Clone, Copy)]
enum ColKind {
    /// The bare big-endian `i32` of a `kSTLNode` count column or of a
    /// primitive `kSTLMemberNode` column.
    I32,
    /// A 4-byte float `kSTLMemberNode` column value.
    F32,
    /// One element of a `String` `kSTLMemberNode` column entry. Each
    /// entry basket slice carries its own `TStreamerSTLstring` block
    /// (`[masked u32 count][00][0A][n bare TString]`), including when the
    /// vector is empty (6 bytes `40 00 00 02 00 0a`).
    Str,
}

/// Decode ONE entry of a column branch into its values.
///
/// An entry whose basket slice holds ZERO bytes (a primitive
/// `kSTLMemberNode` column of an entry with an empty vector) yields no
/// value instead of an error: oxyroot records the basket offset of every
/// entry, so an empty entry is a valid 0-byte basket slice.
fn decode_col(r: &mut oxyroot::RBuffer, kind: ColKind) -> oxyroot::MarshallerResult<Vec<ColVal>> {
    if r.is_empty() {
        return Ok(Vec::new());
    }
    match kind {
        ColKind::I32 => {
            // A primitive `kSTLMemberNode` column packs ONE i32 per
            // vector element: read every 4-byte block of the window.
            // (The `kSTLNode` count column window is exactly 4 bytes.)
            let mut out = Vec::with_capacity((r.len() / 4) as usize);
            while r.len() >= 4 {
                out.push(ColVal::I32(r.read_i32()?));
            }
            Ok(out)
        }
        ColKind::F32 => {
            // A `[T; N]` column packs N floats per element: read every
            // 4-byte block of the window until it ends.
            let mut out = Vec::with_capacity((r.len() / 4) as usize);
            while r.len() >= 4 {
                out.push(ColVal::F32(r.read_f32()?));
            }
            Ok(out)
        }
        ColKind::Str => {
            // `TStreamerSTLstring` block PER ENTRY (even when the vector
            // is empty): `[masked u32 count][00][0A][n bare TString]`,
            // exactly the framing of `WBuffer::write_stl_member_strings`.
            // There is NO element-count field: the bare TStrings follow
            // the marker until the entry slice ends, so the block is
            // consumed one TString at a time while bytes remain.
            let _count = r.read_u32()?;
            let m1 = r.read_u8()?;
            let m2 = r.read_u8()?;
            assert_eq!((m1, m2), (0x00, 0x0A), "String column entry marker");
            let mut out = Vec::new();
            while !r.is_empty() {
                out.push(ColVal::Str(r.read_string()?.to_string()));
            }
            Ok(out)
        }
    }
}

/// Decode ONE column of the Lot 7c-2 split hierarchy.
///
/// `name` is resolved through the recursive [`oxyroot::ReaderTree::
/// branch`] lookup; `has_stl_string_header` tells [`decode_col`] whether
/// the basket windows keep the `TStreamerSTLstring` count marker (the raw
/// [`oxyroot::Branch::get_baskets`] path does, `Branch::get_basket`
/// strips it). One item per basket entry; `None` entries carry the
/// per-entry decode error.
fn col_vals(tree: &oxyroot::ReaderTree, name: &str, kind: ColKind) -> Result<Vec<Vec<ColVal>>> {
    let b = tree
        .branch(name)
        .with_context(|| format!("no child branch {name}"))?;
    let out = b
        .get_basket(|r| decode_col(r, kind))
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    Ok(out)
}

/// Like [`col_vals`] but flattens the per-entry decodes into one value
/// vector.
fn col_values(tree: &oxyroot::ReaderTree, name: &str, kind: ColKind) -> Result<Vec<ColVal>> {
    Ok(col_vals(tree, name, kind)?.into_iter().flatten().collect())
}

/// `i32` column values (the `kSTLNode` count columns and the primitive
/// `kSTLMemberNode` columns).
fn i32_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<i32>> {
    Ok(col_values(tree, name, ColKind::I32)?
        .into_iter()
        .map(|v| match v {
            ColVal::I32(v) => v,
            other => panic!("column {name} yielded {other:?}"),
        })
        .collect())
}

/// `f32` column values (the primitive / `[T; N]` `kSTLMemberNode`
/// columns).
fn f32_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<f32>> {
    Ok(col_values(tree, name, ColKind::F32)?
        .into_iter()
        .map(|v| match v {
            ColVal::F32(v) => v,
            other => panic!("column {name} yielded {other:?}"),
        })
        .collect())
}

/// `String` column values (a `kSTLMemberNode` `String` column; each entry
/// basket slice carries its own `TStreamerSTLstring` block).
fn str_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<String>> {
    Ok(col_values(tree, name, ColKind::Str)?
        .into_iter()
        .map(|v| match v {
            ColVal::Str(v) => v,
            other => panic!("column {name} yielded {other:?}"),
        })
        .collect())
}

/// Plain C++ struct definitions of the Lot 7c-2 differential test,
/// emitted as `VecEvt7c2DDict.h` for `rootcling`, matching the Rust
/// structs field-for-field (same order, same types; innermost first).
/// They carry **no** `ClassDef` macro (the `LinkDef` pragmas generate
/// the dictionary from the plain structs, whose `TClass::GetCheckSum()`
/// equals the foreign-class checksum oxyroot writes).
const VEC7C2D_DICT_H: &str = r#"#include "TObject.h"
#include <vector>
#include <string>

struct Hit7c2D {
   Int_t det;
   Float_t edep;
   Float_t pos[2];
   std::string tag;
};

struct Mid7c2D {
   Int_t mid_id;
   std::vector<Hit7c2D> sub_hits;
};

struct VecEvt7c2D {
   Int_t id;
   std::vector<Hit7c2D> hits;
   Mid7c2D mid;
};
"#;

/// `rootcling` LinkDef for `VecEvt7c2DDict.h`: every struct level is
/// dictionary-ized so ROOT verifies the checksum of each one.
const VEC7C2D_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class Hit7c2D+;
#pragma link C++ class Mid7c2D+;
#pragma link C++ class VecEvt7c2D+;
#endif
"#;

/// C++ source of the compiled Lot 7c-2 reader binary, written as
/// `reader7c2.C` and compiled together with the generated dictionary. It
/// installs a strict warning handler (any ROOT warning captured while
/// opening + reading the file fails the run, mirroring the
/// `SetErrorHandler` discipline of the cling macros), then checks the
/// entry count, the whole struct through `SetBranchAddress` (every
/// `Vec<Inner>` member compared element by element), the `kSTLNode`
/// count columns and every `kSTLMemberNode` column through
/// `TTreeReader`, the `kSTLMemberNode` metadata (`fType = 41`,
/// `fSplitLevel = 0`, non-null in-memory `GetBranchCount()`,
/// `GetMaximum()` on branches AND leaves = the max element count) and
/// the on-file `TStreamerInfo` checksum parity for every struct level
/// against ROOT's own `TClass::GetCheckSum()` (never hardcoded).
///
/// `{N}` is the expected entry count, `{BRANCH}` the branch name,
/// `{P}` the child-name prefix (`evt_dot.` for a branch named
/// `evt_dot.`, empty for `evt` — ROOT `Unroll` names children
/// `<parent>.<field>` only when the parent name ends with a dot),
/// `{MAX}` the expected maximum element count and `{BASKETS}` the
/// optional multi-basket assertion.
const VEC7C2D_READER_CPP: &str = r##"#include "VecEvt7c2DDict.h"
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
#include <string>
#include <vector>

static TList *g_warnings = 0;
static TTree *g_tree = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
  g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static std::string hit7c2d_tag(Long64_t i, Int_t j) {
   switch (((Int_t)(i + j)) % 5) {
  case 0: return "";
  case 1: return "hi";
  case 2: return "h\xC3\xA9llo \xF0\x9F\x9A\x80";
  case 3: return std::string(300, 'x');
  default: return Form("h%lld-%d", (Long64_t)i, j);
   }
}

static Hit7c2D hit7c2d_value(Long64_t i, Int_t j) {
   Hit7c2D h;
   h.det = (Int_t)i * 17 + j * 3 - 5;
   h.edep = (Float_t)((Float_t)i * 0.5 + (Float_t)j * 0.25);
   h.pos[0] = 0.1f;
   h.pos[1] = 0.2f;
   h.tag = hit7c2d_tag(i, j);
   return h;
}

static Int_t vec7c2d_len(Long64_t i) { return (Int_t)(i % 5); }

static bool check_hit(const Hit7c2D &h, const Hit7c2D &e, const char *what, Long64_t i) {
   if (h.det != e.det) {
  printf("VERIFY: %s[%lld].det = %d != %d\n", what, (Long64_t)i, h.det, e.det);
  return false;
   }
   if (TMath::Abs(h.edep - e.edep) > 1e-6) {
  printf("VERIFY: %s[%lld].edep = %g != %g\n", what, (Long64_t)i, (Double_t)h.edep, (Double_t)e.edep);
  return false;
   }
   if (TMath::Abs(h.pos[0] - e.pos[0]) > 1e-6 || TMath::Abs(h.pos[1] - e.pos[1]) > 1e-6) {
  printf("VERIFY: %s[%lld].pos = [%g, %g] != [%g, %g]\n", what, (Long64_t)i,
         (Double_t)h.pos[0], (Double_t)h.pos[1], (Double_t)e.pos[0], (Double_t)e.pos[1]);
  return false;
   }
   if (h.tag != e.tag) {
  printf("VERIFY: %s[%lld].tag = '%s' != '%s'\n", what, (Long64_t)i, h.tag.c_str(), e.tag.c_str());
  return false;
   }
   return true;
}

/// Check one entry's `hits` vector against the shared expectation.
/// `offset` is the element-slot offset of the vector (`mid.sub_hits` uses
/// slot `j + 1` so both columns are distinguished).
static bool check_hits_vector(const std::vector<Hit7c2D> &v, Long64_t i, Int_t offset) {
   Int_t n = vec7c2d_len(i);
   if ((Int_t)v.size() != n) {
  printf("VERIFY: vector[%lld].size() = %d != %d\n", (Long64_t)i, (Int_t)v.size(), n);
  return false;
   }
   for (Int_t j = 0; j < n; j++) {
  Hit7c2D e = hit7c2d_value(i, j + offset);
  if (!check_hit(v[j], e, "vector", i)) return false;
   }
   return true;
}

static bool check_entries(TTree *tree) {
   // --- whole-struct access: the split parent branch, filled as one object.
   VecEvt7c2D *v = 0;
   tree->SetBranchAddress("{BRANCH}", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
  if (tree->GetEntry(i) <= 0) {
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     return false;
  }
  if (!v) {
     printf("VERIFY: {BRANCH}[%lld] is null\n", (Long64_t)i);
     return false;
  }
  if (v->id != (Int_t)i * 13 - 42) {
     printf("VERIFY: {BRANCH}[%lld].id = %d != %d\n", (Long64_t)i, v->id, (Int_t)i * 13 - 42);
     return false;
  }
  if (!check_hits_vector(v->hits, i, 0)) return false;
  if (v->mid.mid_id != (Int_t)i * 19 + 7) {
     printf("VERIFY: {BRANCH}[%lld].mid.mid_id = %d != %d\n", (Long64_t)i, v->mid.mid_id, (Int_t)i * 19 + 7);
     return false;
  }
  if (!check_hits_vector(v->mid.sub_hits, i, 1)) return false;
   }

{BASKETS}
   return true;
}

static bool check_streamers(TFile *file) {
   // On-file TStreamerInfo checksums must equal ROOT's computed checksums
   // for EVERY struct level (schema-evolution parity; never hardcoded — ROOT
   // computes them). The `kSTLNode` count branches carry the ENCLOSING
   // struct, the `kSTLMemberNode` columns the ELEMENT struct, and the elided
   // `mid.mid_id` leaf the `Mid` struct, so each level is checked through one
   // branch of that level.
   struct Level { const char *name; TBranch *branch; };
   Level levels[] = {
  { "VecEvt7c2D", g_tree->GetBranch("{BRANCH}") },
#if {SPLIT_CHECKS}
  // The `Mid`/`Hit` checksums are only checked through a branch of their
  // own level in the SPLIT hierarchy: the elided `mid.mid_id` leaf and
  // the `kSTLMemberNode` column. At `split_level = 1` the `mid` and
  // `hits` members are single unsplit leaves and the top-level
  // `VecEvt7c2D` check above still validates the on-file streamers.
  { "Mid7c2D", g_tree->GetBranch("{P}mid.mid_id") },
  { "Hit7c2D", g_tree->GetBranch("{P}hits.det") },
#endif
   };
   for (const Level &lv : levels) {
  TClass *cls = TClass::GetClass(lv.name);
  if (!cls) {
     printf("VERIFY: no TClass %s\n", lv.name);
     return false;
  }
  if (!lv.branch) {
     printf("VERIFY: no branch for %s\n", lv.name);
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

/// Assert the ROOT `kSTLMemberNode` metadata of one column branch.
static bool check_member_branch(const char *name, TBranch *b) {
   if (!b) {
  printf("VERIFY: no branch %s\n", name);
  return false;
   }
   TBranchElement *be = (TBranchElement*)b;
   if (be->GetType() != TBranchElement::kSTLMemberNode) {
  printf("VERIFY: %s branch type %d != kSTLMemberNode\n", name, (Int_t)be->GetType());
  return false;
   }
   if (b->GetSplitLevel() != 0) {
  printf("VERIFY: %s GetSplitLevel() %d != 0\n", name, b->GetSplitLevel());
  return false;
   }
   if (!be->GetBranchCount()) {
  printf("VERIFY: %s GetBranchCount() is null\n", name);
  return false;
   }
   if (be->GetMaximum() != {MAX}) {
  printf("VERIFY: %s GetMaximum() %d != {MAX}\n", name, be->GetMaximum());
  return false;
   }
   // The LEAF must report the same maximum (ROOT `TLeafElement::GetMaximum()`
   // delegates to the owning branch, `TLeafElement.h:57`).
   if (!b->GetListOfLeaves() || b->GetListOfLeaves()->GetEntriesFast() != 1) {
  printf("VERIFY: %s has %d leaves, expected 1\n", name,
         b->GetListOfLeaves() ? b->GetListOfLeaves()->GetEntriesFast() : -1);
  return false;
   }
   TLeaf *leaf = (TLeaf*)b->GetListOfLeaves()->At(0);
   if (leaf->GetMaximum() != {MAX}) {
  printf("VERIFY: %s leaf GetMaximum() %d != {MAX}\n", name, leaf->GetMaximum());
  return false;
   }
   return true;
}

static bool check_metadata(TTree *tree) {
   TBranch *bp = tree->GetBranch("{BRANCH}");
   if (!bp) {
  printf("VERIFY: no split parent branch {BRANCH}\n");
  return false;
   }
   if (bp->GetSplitLevel() < 1) {
  printf("VERIFY: {BRANCH} GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
  return false;
   }

   // The `kSTLNode` count branches: `hits` and `mid.sub_hits`.
   TBranch *bstl = tree->GetBranch("{P}hits");
   if (!bstl) {
  printf("VERIFY: no kSTLNode branch hits\n");
  return false;
   }
   TBranchElement *bestl = (TBranchElement*)bstl;
   if (bestl->GetType() != TBranchElement::kSTLNode) {
  printf("VERIFY: hits branch type %d != kSTLNode\n", (Int_t)bestl->GetType());
  return false;
   }
   if (bstl->GetSplitLevel() != 98) {
  printf("VERIFY: hits GetSplitLevel() %d != 98\n", bstl->GetSplitLevel());
  return false;
   }
   // The `kSTLNode` counter branch IS the element-count branch: it has NO
   // branch count of its own (a counter pointing at itself would be circular).
   // ROOT's own writer leaves `fBranchCount` null on the counter branch and
   // never reconstructs it on the read path (verified against a ROOT 6.40.06
   // reference file: `hits` reports `GetBranchCount() == nullptr`, while every
   // `kSTLMemberNode` child reports a non-null counter — checked below in
   // `check_member_branch`). oxyroot writes nil there too, so this must stay
   // null on both sides.
   if (bestl->GetBranchCount()) {
  printf("VERIFY: hits (kSTLNode counter) GetBranchCount() must be null\n");
  return false;
   }
   if (bestl->GetMaximum() != {MAX}) {
  printf("VERIFY: hits GetMaximum() %d != {MAX}\n", bestl->GetMaximum());
  return false;
   }
   if (!bstl->GetListOfLeaves() || bstl->GetListOfLeaves()->GetEntriesFast() != 1) {
  printf("VERIFY: hits has %d leaves, expected 1\n",
         bstl->GetListOfLeaves() ? bstl->GetListOfLeaves()->GetEntriesFast() : -1);
  return false;
   }
   TLeaf *stlleaf = (TLeaf*)bstl->GetListOfLeaves()->At(0);
   if (stlleaf->GetMaximum() != {MAX}) {
  printf("VERIFY: hits leaf GetMaximum() %d != {MAX}\n", stlleaf->GetMaximum());
  return false;
   }

   // The `kSTLMemberNode` columns of `hits` and of `mid.sub_hits`.
   const char *cols[] = {
  "{P}hits.det", "{P}hits.edep", "{P}hits.pos[2]", "{P}hits.tag",
  "{P}mid.sub_hits.det", "{P}mid.sub_hits.edep", "{P}mid.sub_hits.pos[2]", "{P}mid.sub_hits.tag",
   };
   for (const char *c : cols) {
  if (!check_member_branch(c, tree->GetBranch(c))) return false;
   }
   return true;
}

/// Columnar access: the `kSTLNode` count column and every `kSTLMemberNode`
/// column read back through `TTreeReader`.
static bool check_columns(TTree *tree) {
   TTreeReader reader(tree);
   TTreeReaderArray<Int_t> rhits_(reader, "{P}hits_");
   TTreeReaderArray<Int_t> rdet(reader, "{P}hits.det");
   TTreeReaderArray<Float_t> rededep(reader, "{P}hits.edep");
   TTreeReaderArray<Float_t> rposx(reader, "{P}hits.pos");
   TTreeReaderArray<Float_t> rposy(reader, "{P}hits.pos");
   TTreeReaderArray<std::string> rtag(reader, "{P}hits.tag");
   TTreeReaderArray<Int_t> rsub_(reader, "{P}mid.sub_hits_");
   TTreeReaderArray<Int_t> rsubdet(reader, "{P}mid.sub_hits.det");
   TTreeReaderArray<Float_t> rsubedep(reader, "{P}mid.sub_hits.edep");
   TTreeReaderArray<std::string> rsubtag(reader, "{P}mid.sub_hits.tag");
   Long64_t off_h = 0, off_s = 0;
   while (reader.Next()) {
  Long64_t i = reader.GetCurrentEntry();
  Int_t n = vec7c2d_len(i);
  if ((Int_t)rhits_.GetSize() != 1 || rhits_[0] != n) {
     printf("VERIFY: hits_[%lld] count = %d != %d\n", (Long64_t)i,
            (Int_t)rhits_.GetSize(), n);
     return false;
  }
  if ((Int_t)rsub_.GetSize() != 1 || rsub_[0] != n) {
     printf("VERIFY: mid.sub_hits_[%lld] count = %d != %d\n", (Long64_t)i,
            (Int_t)rsub_.GetSize(), n);
     return false;
  }
  if ((Int_t)rdet.GetSize() != n || (Int_t)rededep.GetSize() != n ||
      (Int_t)rtag.GetSize() != n) {
     printf("VERIFY: hits[%lld] column sizes %d/%d/%d != %d\n", (Long64_t)i,
            (Int_t)rdet.GetSize(), (Int_t)rededep.GetSize(), (Int_t)rtag.GetSize(), n);
     return false;
  }
  if ((Int_t)rsubdet.GetSize() != n || (Int_t)rsubedep.GetSize() != n ||
      (Int_t)rsubtag.GetSize() != n) {
     printf("VERIFY: mid.sub_hits[%lld] column sizes %d/%d/%d != %d\n", (Long64_t)i,
            (Int_t)rsubdet.GetSize(), (Int_t)rsubedep.GetSize(), (Int_t)rsubtag.GetSize(), n);
     return false;
  }
  for (Int_t j = 0; j < n; j++) {
     Hit7c2D e = hit7c2d_value(i, j);
     Hit7c2D es = hit7c2d_value(i, j + 1);
     if (rdet[off_h + j] != e.det || TMath::Abs(rededep[off_h + j] - e.edep) > 1e-6 ||
         TMath::Abs(rposx[2 * (off_h + j)] - e.pos[0]) > 1e-6 ||
         TMath::Abs(rposy[2 * (off_h + j) + 1] - e.pos[1]) > 1e-6 ||
         rtag[off_h + j] != e.tag) {
        printf("VERIFY: hits[%lld][%d] column mismatch\n", (Long64_t)i, j);
        return false;
     }
     if (rsubdet[off_s + j] != es.det ||
         TMath::Abs(rsubedep[off_s + j] - es.edep) > 1e-6 ||
         rsubtag[off_s + j] != es.tag) {
        printf("VERIFY: mid.sub_hits[%lld][%d] column mismatch\n", (Long64_t)i, j);
        return false;
     }
  }
  off_h += n;
  off_s += n;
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
#if {SPLIT_CHECKS}
   if (!check_metadata(tree)) return 1;
   if (!check_columns(tree)) return 1;
#endif
   if (!check_streamers(file)) return 1;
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

/// Multi-basket assertion for the Lot 7c-2 test: every LEAF branch of the
/// hierarchy (the `evt` children, the `kSTLNode` count branches and their
/// `kSTLMemberNode` columns) must carry more than one basket
/// (`GetWriteBasket() > 1`); the `mid` `kObjectNode` and the `hits` /
/// `mid.sub_hits` `kSTLNode` containers are only checked for their
/// recursive children.
const VEC7C2D_BASKET_SNIPPET: &str = r#"   {
  TBranch *bp = tree->GetBranch("{BRANCH}");
  TIter bit(bp->GetListOfBranches());
  TBranch *cb;
  while ((cb = (TBranch*)bit.Next())) {
     TBranchElement *ce = (TBranchElement*)cb;
     Bool_t is_node = (ce->GetType() == TBranchElement::kObjectNode ||
                       ce->GetType() == TBranchElement::kSTLNode);
     if (!is_node && cb->GetWriteBasket() <= 1) {
        printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
        return 1;
     }
     TIter bit2(cb->GetListOfBranches());
     TBranch *gc;
     while ((gc = (TBranch*)bit2.Next())) {
        if (gc->GetWriteBasket() <= 1) {
           printf("VERIFY: grandchild %s has %d baskets, expected > 1\n", gc->GetName(), gc->GetWriteBasket());
           return 1;
        }
     }
  }
   }
"#;

/// Write a `VecEvt7c2D` split branch at the given split level and basket
/// size, verify the whole hierarchy through the oxyroot read-back, and
/// verify the file in a **compiled** ROOT reader (the Lot 7b harness
/// pattern): whole-struct `SetBranchAddress`, the `kSTLNode` count column
/// and every `kSTLMemberNode` column through `TTreeReader`, the
/// `kSTLMemberNode` metadata (`fType = 41`, `fSplitLevel = 0`,
/// `GetBranchCount()`, `GetMaximum()` on branches AND leaves), on-file
/// `TStreamerInfo` checksum parity for every struct level against ROOT's
/// own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
/// warnings.
///
/// Shared body of [`write_custom_struct_split_vec_nested`] (default
/// basket size, `split_level = 99`) and
/// [`write_custom_struct_split_vec_nested_multibasket`] (256-byte
/// baskets forcing several baskets on every column).
fn write_vec7c2_case(
    name: &str,
    branch_name: &str,
    split_level: i32,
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
            tree.new_branch_with_split(
                branch_name,
                (0..n_entries).map(vec_evt7c2d_value),
                split_level,
            )
            .context("new_branch_with_split")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: every entry's `hits` / `mid.sub_hits` vector
    // rebuilt from its columns (the `kSTLNode` count column, the
    // concatenated primitive / `[T; N]` columns and the
    // `TStreamerSTLstring` framed string column), and compared to the
    // same expectation the ROOT reader computes. This only applies to the
    // SPLIT hierarchy (`split_level >= 2`): at `split_level = 1` the
    // `Vec<Inner>` members stay single unsplit leaves, which the oxyroot
    // reader does not decode (whole-struct reads are a ROOT-side
    // verification there).
    if split_level >= 2 {
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        // ROOT `Unroll` naming (probe-confirmed): a parent name without a
        // trailing dot yields bare child names (`"evt"` -> `"id"`,
        // `"hits"`), a parent name ending with a dot yields `<parent>.<field>`
        // (`"evt_dot."` -> `"evt_dot.id"`, `"evt_dot.mid.sub_hits"`).
        let child = |field: &str| -> String {
            if branch_name.ends_with('.') {
                format!("{}{}", branch_name, field)
            } else {
                field.to_string()
            }
        };

        // The `kSTLNode` count columns and the fixed-width leaf columns are
        // decoded through the recursive branch lookup. The count column is the
        // `kSTLNode` branch's own basket payload (the bare big-endian element
        // count); its branch NAME is the field name (`hits`,
        // `mid.sub_hits`) while its LEAF name carries ROOT's `_` suffix
        // (`hits_`, `mid.sub_hits_`).
        //
        // The `kSTLMemberNode` columns CANNOT go through `Branch::get_basket`:
        // oxyroot attaches the member columns as sub-branches of the
        // `kSTLNode` (ROOT `TBranchElement::Unroll` does the same), and
        // `get_basket` of a branch with sub-branches and <= 1 leaf zips the
        // CHILDREN's baskets (the `ZiperBranches` path) instead of decoding
        // the branch's own payload. They are decoded per basket through
        // [`oxyroot::Branch::get_baskets`] instead, one basket window per
        // entry.
        let ids = i32_col(&tree, &child("id"))?;
        let mid_ids = i32_col(&tree, &child("mid.mid_id"))?;
        let counts = i32_col(&tree, &child("hits"))?;
        let sub_counts = i32_col(&tree, &child("mid.sub_hits"))?;
        // The `kSTLMemberNode` columns of `hits` (field index in `Hit7c2D`:
        // `0 = det`, `1 = edep`, `2 = pos`, `3 = tag`).
        let dets = i32_col(&tree, &child("hits.det"))?;
        let edeps = f32_col(&tree, &child("hits.edep"))?;
        let poss = f32_col(&tree, &child("hits.pos[2]"))?;
        let tags = str_col(&tree, &child("hits.tag"))?;
        // The same columns for `mid.sub_hits` (element slots offset by one).
        let sub_dets = i32_col(&tree, &child("mid.sub_hits.det"))?;
        let sub_edeps = f32_col(&tree, &child("mid.sub_hits.edep"))?;
        let sub_tags = str_col(&tree, &child("mid.sub_hits.tag"))?;

        assert_eq!(counts.len(), n_entries as usize, "hits count");
        assert_eq!(sub_counts.len(), n_entries as usize, "sub count");
        assert_eq!(ids.len(), n_entries as usize, "id count");
        assert_eq!(mid_ids.len(), n_entries as usize, "mid id count");

        // Rebuild every entry's vector from its columns.
        let expected = vec7c2d_expectations(n_entries);
        let mut off_h = 0usize;
        let mut off_s = 0usize;
        for (idx, e) in expected.iter().enumerate() {
            let i = idx as i32;
            let n = vec7c2_len(i);
            assert_eq!(counts[idx], n as i32, "hits count[{}]", i);
            assert_eq!(sub_counts[idx], n as i32, "sub count[{}]", i);
            assert_eq!(ids[idx], e.id, "id[{}]", i);
            assert_eq!(mid_ids[idx], e.mid.mid_id, "mid.mid_id[{}]", i);

            let mut hits = Vec::with_capacity(n);
            let mut subs = Vec::with_capacity(n);
            for j in 0..n {
                hits.push(Hit7c2D {
                    det: dets[off_h + j],
                    edep: edeps[off_h + j],
                    pos: [poss[2 * (off_h + j)], poss[2 * (off_h + j) + 1]],
                    tag: tags[off_h + j].clone(),
                });
                subs.push(Hit7c2D {
                    det: sub_dets[off_s + j],
                    edep: sub_edeps[off_s + j],
                    pos: [0.1, 0.2],
                    tag: sub_tags[off_s + j].clone(),
                });
            }
            off_h += n;
            off_s += n;
            assert_eq!(hits, e.hits, "hits[{}]", i);
            assert_eq!(subs, e.mid.sub_hits, "mid.sub_hits[{}]", i);
        }
        assert_eq!(off_h, dets.len(), "every `det` value belongs to an entry");
        assert_eq!(off_s, sub_dets.len(), "every sub `det` value is used");
        assert_eq!(off_h, tags.len(), "every tag value is used");
        assert_eq!(off_s, sub_tags.len(), "every sub tag value is used");
        drop(tree);
        drop(f);
    }

    // (b) ROOT verification through a compiled dictionary + reader binary.
    let dict_h = case.join("VecEvt7c2DDict.h");
    let linkdef = case.join("LinkDef.h");
    fs::write(&dict_h, VEC7C2D_DICT_H).context("write VecEvt7c2DDict.h")?;
    fs::write(&linkdef, VEC7C2D_LINKDEF).context("write LinkDef.h")?;

    // ROOT `Unroll` naming (probe-confirmed): a parent name WITHOUT a
    // trailing dot yields bare child names (`"evt"` -> `"id"`,
    // `"hits"`), a parent name ending with a dot yields
    // `<parent>.<field>` (`"evt_dot."` -> `"evt_dot.id"`). `{P}` is the
    // child-name prefix injected into the reader template.
    let prefix = if branch_name.ends_with('.') {
        branch_name.to_string()
    } else {
        String::new()
    };
    let mut reader_src = VEC7C2D_READER_CPP
        .replace("{N}", &n_entries.to_string())
        .replace("{BRANCH}", branch_name)
        .replace("{P}", &prefix)
        // At `split_level = 1` the `Vec<Inner>` members stay single
        // unsplit leaves: there is no `kSTLNode`/`kSTLMemberNode`
        // hierarchy, so the split-specific metadata and columnar checks
        // are compiled out (the whole-struct and streamer checks remain
        // valid).
        .replace("{SPLIT_CHECKS}", if split_level >= 2 { "1" } else { "0" })
        .replace("{MAX}", &vec7c2_max_len(n_entries).to_string());
    // The basket snippet references the split branch through the
    // `{BRANCH}` placeholder; it must be substituted BEFORE the snippet
    // is spliced into the reader source (the template's own `{BRANCH}`
    // was already replaced above, and a later pass would not see the
    // spliced text).
    let baskets = if expect_baskets {
        VEC7C2D_BASKET_SNIPPET
            .replace("{BRANCH}", branch_name)
            .replace("{P}", &prefix)
    } else {
        String::new()
    };
    reader_src = reader_src.replace("{BASKETS}", &baskets);
    let reader_cpp = case.join("reader7c2.C");
    fs::write(&reader_cpp, reader_src).context("write reader7c2.C")?;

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

    let dict_cxx = case.join("VecEvt7c2DDict_dict.cxx");
    let dict_rmf = case.join("libVecEvt7c2DDict.root");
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
    let dict_obj = case.join("VecEvt7c2DDict_dict.o");
    let reader_obj = case.join("reader7c2.o");
    compile(&dict_cxx, &dict_obj)?;
    compile(&reader_cpp, &reader_obj)?;
    let reader_bin = case.join("reader7c2");
    {
        let mut cmd = Command::new(cxx);
        cmd.arg(&reader_obj)
            .arg(&dict_obj)
            .args(&libs)
            .arg("-lRIO")
            .arg("-o")
            .arg(&reader_bin)
            .current_dir(&*case);
        let out = cmd.output().context("link reader7c2")?;
        assert!(
            out.status.success(),
            "linking reader7c2 failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let out = Command::new(&reader_bin)
        .current_dir(&*case)
        .output()
        .context("run reader7c2")?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let ok = out.status.success() && stdout.contains("VERIFY: OK");
    // The per-test directory is always removed (AC3: leave
    // `/tmp/rust/root_diff_write/` empty); the reader's stdout/stderr are
    // captured above so a mismatch is fully reported without leaking the
    // case directory.
    drop(case);
    assert!(
        ok,
        "reader7c2 reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );

    Ok(())
}

/// Split `Vec<Inner>` write at `split_level = 99` (default basket size):
/// the `hits` and `mid.sub_hits` vectors split into `kSTLNode` +
/// `kSTLMemberNode` hierarchies, verified by ROOT through the whole
/// struct AND every columnar leaf branch.
#[test]
fn write_custom_struct_split_vec_nested() -> Result<()> {
    write_vec7c2_case(
        "write_custom_struct_split_vec_nested",
        "evt",
        99,
        40,
        None,
        false,
    )
}

/// Split `Vec<Inner>` write at `split_level = 99` with a 256-byte basket
/// size: the columns overflow the small baskets many times over, so every
/// leaf branch of the hierarchy must carry more than one basket
/// (`GetWriteBasket() > 1`).
#[test]
fn write_custom_struct_split_vec_nested_multibasket() -> Result<()> {
    write_vec7c2_case(
        "write_custom_struct_split_vec_nested_multibasket",
        "evt_dot.",
        99,
        600,
        Some(256),
        true,
    )
}

/// Same write at `split_level = 1`: a `Vec<Inner>` member stays ONE
/// unsplit leaf (`fType = 0`, `fStreamerType = 300`), verified by ROOT
/// through the whole struct (the columnar `TTreeReader` checks are
/// skipped: there is no `kSTLNode` hierarchy at level 1).
#[test]
fn write_custom_struct_split_vec_level_one() -> Result<()> {
    write_vec7c2_case(
        "write_custom_struct_split_vec_level_one",
        "evt",
        1,
        40,
        None,
        false,
    )
}
