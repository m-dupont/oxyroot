// Derive-macro write tests — outer lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use crate::diff_write::common::{run_verify_macro, verify_footer, verify_prelude};
use std::fs;

use anyhow::{Context, Result};
use oxyroot::Marshaler;

// -----------------------------------------------------------------------
// Lot 6a: nested custom struct fields — a 3-level chain
// `Outer -> Inner -> Leaf` written as ONE unsplit (`splitlevel = 0`)
// `TBranchElement` branch, each nested level written through the ROOT
// `WriteClassBuffer` per-entry framing
// (`WBuffer::write_struct_nested_member`: `[masked u32 count][i16 class
// version = 1][nested member sequence]`), verified entry-by-entry by ROOT
// under both 6.32.24 and 6.40.06 with zero warnings/errors.
//
// `Inner` carries a `std::string` and a `std::vector<int>` member so the
// nested level's own members are exercised too (proving
// `write_struct_nested_member` is uniformly recursive), and BOTH nesting
// levels (`Inner` inside `Outer` AND `Leaf` inside `Inner`) are verified
// field-by-field.
//
// The on-file `TStreamerInfo` checksums must equal the checksums ROOT
// computes for the same C++ classes (`TClass::GetCheckSum`) for EVERY
// level, and the on-file `TStreamerObjectAny` elements must carry
// `fType = 62` (`kAny`) with the exact `fSize` oxyroot records —
// no hardcoded checksums: the parity is computed by ROOT itself.
// -----------------------------------------------------------------------

/// Innermost leaf struct of the 3-level nesting chain.
#[derive(Marshaler)]
#[oxyroot(class_name = "Leaf")]
struct Leaf {
    tag: i32,
    d: f64,
}

/// Middle struct: a nested `Leaf` plus a `std::string` and a
/// `std::vector<int>` member (the nested level's own members keep the
/// regular in-struct framing inside the nested frame).
#[derive(Marshaler)]
#[oxyroot(class_name = "Inner")]
struct Inner {
    id: i32,
    leaf: Leaf,
    lbl: String,
    vals: Vec<i32>,
}

/// Outer struct: a duplicated `Inner` (the same nested class name must
/// collapse to ONE on-file record) plus a primitive.
#[derive(Marshaler)]
#[oxyroot(class_name = "Outer")]
struct Outer {
    first: Inner,
    second: Inner,
    n: i32,
}

/// Expected value of `Outer` entry `i` (shared by the ROOT macros and the
/// oxyroot read-back so both sides compute the same expectation).
fn outer_value(i: i32) -> Outer {
    Outer {
        first: Inner {
            id: i * 13 - 1,
            leaf: Leaf {
                tag: i * 7 + 3,
                d: (i as f64) * 0.25 + 0.5,
            },
            lbl: match i % 4 {
                0 => String::new(),
                1 => "hi".to_string(),
                2 => "h\u{e9}llo".to_string(),
                _ => format!("entry-{}", i),
            },
            vals: (0..(i % 3)).map(|j| i * 31 + j).collect(),
        },
        second: Inner {
            id: i * 17 + 5,
            leaf: Leaf {
                tag: i32::MIN + i,
                d: f64::MAX,
            },
            lbl: String::new(),
            vals: Vec::new(),
        },
        n: i * 3 - 1,
    }
}

/// C++ struct definitions emitted inside the verify macro (first level
/// first: `Leaf`, then `Inner`, then `Outer`), matching the Rust structs
/// field-for-field (same order, same types). cling pre-includes
/// `<string>` and `<vector>`.
const NESTED_CPP: &str = r#"struct Leaf {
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
   Inner first;
   Inner second;
   Int_t n;
};
"#;

/// Write an `Outer` struct branch (one unsplit `TBranchElement` with a
/// 3-level nesting chain), verify every field of every entry in
/// `oxyroot` and in a ROOT macro, and assert the on-file `TStreamerInfo`
/// checksums and the `TStreamerObjectAny` element metadata (fType 62,
/// exact fSize) for EVERY nesting level.
///
/// Shared body of [`write_nested_struct_3_levels`] and
/// [`write_nested_struct_multibasket`]; `basket_size` is `None` for the
/// tree default (single basket) or `Some(256)` to force many baskets
/// across the variable-length entries.
fn write_outer_case(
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
            tree.new_branch_with_split("data", (0..n_entries).map(outer_value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact entry count and exact per-entry
    // values. The struct is written as raw members (no per-entry
    // header), so the branch is read back through `get_basket` with a
    // manual decode mirroring the derive's marshal order: each nested
    // level is read with `read_struct_nested_member` (the mirror of
    // `write_struct_nested_member`, which verifies the masked byte count
    // and the class version), and the nested levels' own members with
    // the regular in-struct readers.
    //
    // `decode_middle` is a free function (not a closure) so the fn item
    // is `Copy` and can be passed by value to both nested members.
    fn decode_middle(r: &mut oxyroot::RBuffer) -> oxyroot::MarshallerResult<Inner> {
        let id = r.read_i32()?;
        let leaf = r.read_struct_nested_member(|r| {
            Ok(Leaf {
                tag: r.read_i32()?,
                d: r.read_f64()?,
            })
        })?;
        let lbl = r.read_stl_string_member()?;
        let vals = r.read_stl_vec_i32()?;
        Ok(Inner {
            id,
            leaf,
            lbl,
            vals,
        })
    }
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Outer> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| {
            let first = r.read_struct_nested_member(decode_middle)?;
            let second = r.read_struct_nested_member(decode_middle)?;
            let n = r.read_i32()?;
            Ok(Outer { first, second, n })
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    assert_eq!(vals.len(), n_entries as usize, "value count");
    for (i, v) in vals.iter().enumerate() {
        let e = outer_value(i as i32);
        assert_eq!(v.n, e.n, "data[{}].n", i);
        for (which, (got, exp)) in [
            ("first", (&v.first, &e.first)),
            ("second", (&v.second, &e.second)),
        ] {
            assert_eq!(got.id, exp.id, "data[{}].{}.id", i, which);
            assert_eq!(got.leaf.tag, exp.leaf.tag, "data[{}].{}.leaf.tag", i, which);
            assert_eq!(got.leaf.d, exp.leaf.d, "data[{}].{}.leaf.d", i, which);
            assert_eq!(got.lbl, exp.lbl, "data[{}].{}.lbl", i, which);
            assert_eq!(got.vals, exp.vals, "data[{}].{}.vals", i, which);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification with a top-level warning handler: every ROOT
    // warning captured while opening + reading fails the test (a checksum
    // mismatch in `BuildCheck` is reported as a warning), the on-file
    // `TStreamerInfo` checksums must equal the ROOT-computed values for
    // EVERY class of the chain, and the `TStreamerObjectAny` elements
    // must carry `fType = 62` with the exact recorded `fSize`.
    //
    // The warning handler must be declared at top level (cling does not
    // allow function definitions inside the macro body), and cling
    // segfaults when a top-level error handler is combined with a bare
    // `{ ... }` macro block, so all the verification logic lives in a
    // named `verify()` wrapper function that `root -l -b -q verify.C`
    // invokes automatically by filename — no explicit top-level call is
    // emitted (the pattern already used by the `write_vec_stl_*` tests).
    //
    // The struct definitions MUST be at the macro's top level, BEFORE
    // `void verify()`: a struct defined inside a function body is
    // compiled by cling into a real C++ object, which `SetBranchAddress`
    // then rejects ("is being passed a compiled object", ROOT cannot
    // emulate the I/O), while a top-level struct is interpreted by cling
    // and the branch reads back through the emulated TClass. (Isolated
    // with a minimal cling repro: same file, structs inside vs outside
    // the function.)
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
    m.push_str(NESTED_CPP);
    m.push_str(
        r#"void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
    );
    m.push_str(&verify_prelude("o.root", n_entries as i64));
    m.push_str(
        r#"
   Outer *v = 0;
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
  Int_t e1i = (Int_t)i * 13 - 1;
  Int_t e1t = (Int_t)i * 7 + 3;
  Double_t e1d = (Double_t)i * 0.25 + 0.5;
  std::string e1l;
  switch ((Int_t)i % 4) {
     case 0: e1l = ""; break;
     case 1: e1l = "hi"; break;
     case 2: e1l = "h\xC3\xA9llo"; break;
     default: {
        char buf[64];
        snprintf(buf, sizeof(buf), "entry-%d", (Int_t)i);
        e1l = buf;
     }
  }
  if (v->first.id != e1i) {
     printf("VERIFY: data[%lld].first.id = %d != %d\n", (Long64_t)i, v->first.id, e1i);
     gSystem->Exit(1);
     return;
  }
  if (v->first.leaf.tag != e1t) {
     printf("VERIFY: data[%lld].first.leaf.tag = %d != %d\n", (Long64_t)i, v->first.leaf.tag, e1t);
     gSystem->Exit(1);
     return;
  }
  if (TMath::Abs(v->first.leaf.d - e1d) > 1e-12) {
     printf("VERIFY: data[%lld].first.leaf.d = %g != %g\n", (Long64_t)i, v->first.leaf.d, e1d);
     gSystem->Exit(1);
     return;
  }
  if (v->first.lbl != e1l) {
     printf("VERIFY: data[%lld].first.lbl = '%s' != '%s'\n", (Long64_t)i, v->first.lbl.c_str(), e1l.c_str());
     gSystem->Exit(1);
     return;
  }
  Int_t n1 = (Int_t)i % 3;
  if ((Int_t)v->first.vals.size() != n1) {
     printf("VERIFY: data[%lld].first.vals size %d != %d\n", (Long64_t)i, (Int_t)v->first.vals.size(), n1);
     gSystem->Exit(1);
     return;
  }
  for (Int_t j = 0; j < n1; j++) {
     if (v->first.vals[j] != (Int_t)i * 31 + j) {
        printf("VERIFY: data[%lld].first.vals[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
  }
  Int_t e2i = (Int_t)i * 17 + 5;
  Int_t e2t = INT_MIN + (Int_t)i; // i32::MIN + i (wraps for large i)
  if (v->second.id != e2i) {
     printf("VERIFY: data[%lld].second.id = %d != %d\n", (Long64_t)i, v->second.id, e2i);
     gSystem->Exit(1);
     return;
  }
  if (v->second.leaf.tag != e2t) {
     printf("VERIFY: data[%lld].second.leaf.tag = %d != %d\n", (Long64_t)i, v->second.leaf.tag, e2t);
     gSystem->Exit(1);
     return;
  }
  if (!(v->second.leaf.d == (Double_t)1.7976931348623157e308)) {
     printf("VERIFY: data[%lld].second.leaf.d is not DBL_MAX\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  if (!v->second.lbl.empty() || !v->second.vals.empty()) {
     printf("VERIFY: data[%lld].second lbl/vals not empty\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  if (v->n != (Int_t)i * 3 - 1) {
     printf("VERIFY: data[%lld].n = %d != %d\n", (Long64_t)i, v->n, (Int_t)i * 3 - 1);
     gSystem->Exit(1);
     return;
  }
   }
   // On-file TStreamerInfo checksum parity for EVERY class of the chain, and
   // TStreamerObjectAny element metadata (fType = 62, exact fSize). No
   // hardcoded checksums: ROOT computes the expected values itself through
   // TClass::GetCheckSum on the emulated classes it just built from the
   // on-file records.
   {
  const char *classes[] = { "Outer", "Inner", "Leaf" };
  TList *sils = file->GetStreamerInfoList();
  if (!sils || sils->GetEntries() == 0) {
     printf("VERIFY: file carries no streamer info list\n");
     gSystem->Exit(1);
     return;
  }
  for (Int_t c = 0; c < 3; c++) {
     TClass *cls = TClass::GetClass(classes[c]);
     if (!cls) {
        printf("VERIFY: no TClass %s\n", classes[c]);
        gSystem->Exit(1);
        return;
     }
     Bool_t found = kFALSE;
     for (Int_t k = 0; k < sils->GetEntries(); k++) {
        TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
        if (strcmp(si->GetName(), classes[c]) != 0) continue;
        if (si->GetClassVersion() != 1) {
           printf("VERIFY: on-file %s fClassVersion %d != 1\n",
                  classes[c], si->GetClassVersion());
           gSystem->Exit(1);
           return;
        }
        if (si->GetCheckSum() != cls->GetCheckSum()) {
           printf("VERIFY: on-file %s fCheckSum %u != TClass checksum %u\n",
                  classes[c], si->GetCheckSum(), cls->GetCheckSum());
           gSystem->Exit(1);
           return;
        }
        found = kTRUE;
        break;
     }
     if (!found) {
        printf("VERIFY: on-file streamer info list has no record for %s\n", classes[c]);
        gSystem->Exit(1);
        return;
     }
  }
  // The duplicated `Inner` field of `Outer` must collapse to exactly ONE
  // on-file record for `Inner`.
  Int_t inner_count = 0;
  for (Int_t k = 0; k < sils->GetEntries(); k++) {
     TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
     if (strcmp(si->GetName(), "Inner") == 0) inner_count++;
  }
  if (inner_count != 1) {
     printf("VERIFY: %d on-file Inner records, expected exactly 1\n", inner_count);
     gSystem->Exit(1);
     return;
  }
  // TStreamerObjectAny elements: fType = 62 (kAny), fTypeName = the
  // nested class name, fSize = the nested type's C++ sizeof
  // (Leaf = 4 + 8 = 12; Inner = 4 + 12 + 32 + 24 = 72; the values ROOT
  // computes for the emulated classes themselves through
  // TClass::GetActualSize()).
  for (Int_t k = 0; k < sils->GetEntries(); k++) {
     TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
     if (strcmp(si->GetName(), "Outer") != 0) continue;
     for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
        TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
        if (strcmp(el->GetName(), "first") == 0 || strcmp(el->GetName(), "second") == 0) {
           if (el->GetType() != 62) {
              printf("VERIFY: Outer.%s fType %d != 62 (kAny)\n", el->GetName(), el->GetType());
              gSystem->Exit(1);
              return;
           }
           const char *expect_cls = "Inner";
           if (strcmp(el->GetTypeName(), expect_cls) != 0) {
              printf("VERIFY: Outer.%s fTypeName '%s' != %s\n",
                     el->GetName(), el->GetTypeName(), expect_cls);
              gSystem->Exit(1);
              return;
           }
           UInt_t expect_size = TClass::GetClass(expect_cls)->Size();
           if (el->GetSize() != (Int_t)expect_size) {
              printf("VERIFY: Outer.%s fSize %d != sizeof(%s) %u\n",
                     el->GetName(), el->GetSize(), expect_cls, (UInt_t)expect_size);
              gSystem->Exit(1);
              return;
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
           gSystem->Exit(1);
           return;
        }
        if (strcmp(el->GetTypeName(), "Leaf") != 0) {
           printf("VERIFY: Inner.leaf fTypeName '%s' != Leaf\n", el->GetTypeName());
           gSystem->Exit(1);
           return;
        }
        if (el->GetSize() != (Int_t)TClass::GetClass("Leaf")->Size()) {
           printf("VERIFY: Inner.leaf fSize %d != sizeof(Leaf)\n", el->GetSize());
           gSystem->Exit(1);
           return;
        }
     }
  }
   }
"#,
);
    if expect_baskets {
        m.push_str(
            r#"
   {
  TBranch *b = tree->GetBranch("data");
  Outer *vv = 0;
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
    // No ROOT warning at all may have been emitted while opening +
    // reading (a checksum mismatch, a class-version mismatch or any
    // other streamer problem is reported as a warning by ROOT), then the
    // bare block opened by `verify_prelude` and the wrapper function are
    // closed (the `verify()` wrapper pattern of the `write_vec_stl_*`
    // tests: `verify_footer` closes the bare block, the extra `}` closes
    // `void verify() {`).
    m.push_str(
        r#"
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
  TObjString *os = (TObjString*)warnings.At(w);
  printf("VERIFY: warning captured: %s\n", os->GetString().Data());
  gSystem->Exit(1);
  return;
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

/// 3-level nested struct chain written as one unsplit `TBranchElement`
/// branch (single basket, tree-default basket size): every field of
/// every entry of BOTH nesting levels verified by ROOT with zero
/// warnings, the on-file checksum parity asserted for all three classes
/// and the `TStreamerObjectAny` element metadata (fType 62, exact fSize)
/// checked on file.
#[test]
fn write_nested_struct_3_levels() -> Result<()> {
    write_outer_case("write_nested_struct_3_levels", 40, None, false)
}

/// Same 3-level chain with a small (256-byte) basket size forcing the
/// variable-length entries across many baskets, exercising the
/// multi-basket `TBranchElement` / entry-offset path with nested
/// variable-size members. ROOT must confirm `> 1` basket.
#[test]
fn write_nested_struct_multibasket() -> Result<()> {
    write_outer_case("write_nested_struct_multibasket", 600, Some(256), true)
}
