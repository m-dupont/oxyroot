// Compiled ROOT reader sources for the Lot 7c-2 differential tests.

/// Plain C++ struct definitions of the Lot 7c-2 differential test,
/// emitted as `VecEvt7c2DDict.h` for `rootcling`, matching the Rust
/// structs field-for-field (same order, same types; innermost first).
/// They carry **no** `ClassDef` macro (the `LinkDef` pragmas generate
/// the dictionary from the plain structs, whose `TClass::GetCheckSum()`
/// equals the foreign-class checksum oxyroot writes).
pub(super) const VEC7C2D_DICT_H: &str = r#"#include "TObject.h"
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
pub(super) const VEC7C2D_LINKDEF: &str = r#"#ifdef __CLING__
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
pub(super) const VEC7C2D_READER_CPP: &str = r##"#include "VecEvt7c2DDict.h"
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
pub(super) const VEC7C2D_BASKET_SNIPPET: &str = r#"   {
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
