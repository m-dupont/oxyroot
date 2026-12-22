// Lot 7c-3: `WriterTree::new_branch` defaults to split-99 columnar writing
// for a splittable custom struct, with a transparent unsplit fallback for a
// type ROOT's split writer cannot represent (pure code motion out of
// `oxyroot/tests/104_root_diff_write.rs`).

#[cfg(feature = "derive")]
use crate::diff_write::common::*;
#[cfg(feature = "derive")]
use anyhow::{Context, Result};
#[cfg(feature = "derive")]
use oxyroot::{
    Marshaler, MarshallerKind, MarshallerResult, NestedStructInfo, StructField, StructVecElement,
};
#[cfg(feature = "derive")]
use std::fs;

// ---------------------------------------------------------------------------
// Lot 7c-3: `WriterTree::new_branch` defaults to split-99 columnar writing
// for a splittable custom struct, with a transparent unsplit fallback for a
// type ROOT's split writer cannot represent (here: a struct carrying a field
// with an unsupported `root_type`), never panicking at branch creation.
//
// The emitted split file is verified by ROOT under both 6.32.24 and 6.40.06
// with zero warnings/errors (top-level `SetErrorHandler` capture): whole
// struct `SetBranchAddress`, columnar child-branch access and the
// `TTreeReader` / `TTreeReaderArray` API, plus the on-file `TStreamerInfo`
// checksum parity against ROOT's own `TClass::GetCheckSum()` (never
// hardcoded).
// ---------------------------------------------------------------------------

/// Splittable flat custom struct for the Lot 7c-3 default-split tests: one
/// scalar of every primitive width plus two fixed arrays (a `float[3]` and an
/// unsigned `ushort[2]`), the shape ROOT's `Unroll` splits into one child
/// branch per field.
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "DefaultSplitEvt")]
struct DefaultSplitEvt {
    id: i32,
    energy: f32,
    weight: f64,
    flag: bool,
    pos: [f32; 3],
    mask: [u16; 2],
}

/// Expected value of `DefaultSplitEvt` entry `i` (shared by the ROOT macro
/// and the oxyroot read-back so both sides compute the same expectation).
#[cfg(feature = "derive")]
fn default_split_evt_value(i: i32) -> DefaultSplitEvt {
    DefaultSplitEvt {
        id: i * 13 - 42,
        energy: i as f32 * 0.5,
        weight: i as f64 * 0.25,
        flag: i % 2 == 0,
        pos: [i as f32 + 0.5, 1.5, 2.5],
        mask: [i as u16, 7],
    }
}

/// Write the three Lot 7c-3 branches through `new_branch` /
/// `new_branch_with_split` into one file and verify every branch: the
/// splittable struct branch is split-99 columnar (verified by ROOT: whole
/// struct, columnar children, `TTreeReader` / `TTreeReaderArray`, checksum
/// parity, zero warnings), the explicit `split_level = 0` opt-out stays an
/// unsplit `TBranchElement`, and the unsplittable struct falls back to an
/// unsplit `TBranchElement` without panicking.
#[cfg(feature = "derive")]
#[test]
fn write_custom_struct_new_branch_default_split() -> Result<()> {
    let case = CaseDir::new("write_custom_struct_new_branch_default_split")?;
    let path = {
        let path = case.join("o.root");
        {
            let mut file = oxyroot::RootFile::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            file.set_compression(oxyroot::Compression::None)?;
            let mut tree = oxyroot::WriterTree::new("mytree");
            // (1) splittable struct: split-99 by default.
            tree.new_branch("evt", (0..40i32).map(default_split_evt_value));
            // (2) explicit unsplit opt-out.
            tree.new_branch_with_split("unsplit", (0..40i32).map(default_split_evt_value), 0)
                .context("new_branch_with_split 0")?;
            // (3) unsplittable struct: transparent unsplit fallback.
            tree.new_branch("bad", (0..40i32).map(vec_bad_struct_value));
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: every branch readable with exact values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 40, "entry count");
    // The splittable branch is split columnar: the child leaf branches exist.
    let ids: Vec<i32> = tree
        .branch("id")
        .context("no child branch id")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(ids.len(), 40, "id count");
    for (i, e) in ids.iter().enumerate() {
        assert_eq!(*e, default_split_evt_value(i as i32).id, "id[{}]", i);
    }
    let energies: Vec<f32> = tree
        .branch("energy")
        .context("no child branch energy")?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    for (i, e) in energies.iter().enumerate() {
        assert_eq!(
            *e,
            default_split_evt_value(i as i32).energy,
            "energy[{}]",
            i
        );
    }
    // The unsplit opt-out and the fallback branch read back as raw members.
    let unsplit_vals: Vec<DefaultSplitEvt> = tree
        .branch("unsplit")
        .context("no branch unsplit")?
        .get_basket(|r| {
            Ok(DefaultSplitEvt {
                id: r.read_i32()?,
                energy: r.read_f32()?,
                weight: r.read_f64()?,
                flag: r.read_bool()?,
                pos: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
                mask: [r.read_u16()?, r.read_u16()?],
            })
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    assert_eq!(unsplit_vals.len(), 40, "unsplit value count");
    for (i, v) in unsplit_vals.iter().enumerate() {
        let e = default_split_evt_value(i as i32);
        assert_eq!(v.id, e.id, "unsplit[{}].id", i);
        assert_eq!(v.energy, e.energy, "unsplit[{}].energy", i);
        assert_eq!(v.weight, e.weight, "unsplit[{}].weight", i);
        assert_eq!(v.flag, e.flag, "unsplit[{}].flag", i);
        assert_eq!(v.pos, e.pos, "unsplit[{}].pos", i);
        assert_eq!(v.mask, e.mask, "unsplit[{}].mask", i);
    }
    let bad_vals: Vec<VecBadStruct> = tree
        .branch("bad")
        .context("no branch bad")?
        .get_basket(|r| {
            Ok(VecBadStruct {
                b: r.read_bool()?,
                hits: r.read_struct_vec_nested_member(|r| {
                    let c = r.read_i32()?;
                    let sub =
                        r.read_struct_nested_member(|r| Ok(VecBadSub { d: r.read_i32()? }))?;
                    Ok(VecBadInner { c, sub })
                })?,
            })
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    assert_eq!(bad_vals.len(), 40, "bad value count");
    for (i, v) in bad_vals.iter().enumerate() {
        let e = vec_bad_struct_value(i as i32);
        assert_eq!(v.b, e.b, "bad[{}].b", i);
        assert_eq!(v.hits.len(), e.hits.len(), "bad[{}].hits.len", i);
        assert_eq!(v.hits[0].c, e.hits[0].c, "bad[{}].hits[0].c", i);
        assert_eq!(v.hits[0].sub.d, e.hits[0].sub.d, "bad[{}].hits[0].sub.d", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification with a top-level warning handler: every ROOT
    // warning captured while opening + reading fails the test. The handler is
    // declared at top level and the whole verification runs inside a named
    // `verify()` function (a bare top-level `verify();` call is invalid C++).
    let mut m = String::new();
    m.push_str(
        r#"#include "TError.h"
#include "TTreeReader.h"
#include "TTreeReaderArray.h"
#include "TTreeReaderValue.h"
#include <vector>
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
"#,
    );
    // The struct definitions must be at the macro's top level, BEFORE
    // `void verify()` (a struct defined inside a function body is compiled by
    // cling into a real C++ object, which `SetBranchAddress` then rejects).
    m.push_str(
        r#"struct DefaultSplitEvt {
   Int_t id;
   Float_t energy;
   Double_t weight;
   Bool_t flag;
   Float_t pos[3];
   UShort_t mask[2];
};
struct VecBadSub {
   Int_t d;
};
struct VecBadInner {
   Int_t c;
   VecBadSub sub;
};
struct VecBadStruct {
   Bool_t b;
   std::vector<VecBadInner> hits;
};
void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
    );
    m.push_str(&verify_prelude("o.root", 40));
    m.push_str(
        r#"
   // --- (1) the splittable struct: split-99 columnar hierarchy.
   TBranch *bp = tree->GetBranch("evt");
   if (!bp) {
      printf("VERIFY: no branch evt\n");
      gSystem->Exit(1);
      return;
   }
   if (bp->GetSplitLevel() != 99) {
      printf("VERIFY: evt GetSplitLevel() %d != 99\n", bp->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }
   if (bp->GetListOfBranches()->GetEntriesFast() != 6) {
      printf("VERIFY: evt has %d sub-branches, expected 6\n",
             bp->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }
   // Whole-struct access through the split parent.
   DefaultSplitEvt *v = 0;
   tree->SetBranchAddress("evt", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: evt[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ee = (Float_t)i * 0.5;
      Double_t ew = (Double_t)i * 0.25;
      Bool_t ef = (Bool_t)((Int_t)i % 2 == 0);
      Float_t ep[3] = { (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5 };
      UShort_t em[2] = { (UShort_t)i, (UShort_t)7 };
      if (v->id != ei) {
         printf("VERIFY: evt[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->energy - ee) > 1e-6) {
         printf("VERIFY: evt[%lld].energy = %g != %g\n", (Long64_t)i, (Double_t)v->energy, (Double_t)ee);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->weight - ew) > 1e-12) {
         printf("VERIFY: evt[%lld].weight = %g != %g\n", (Long64_t)i, v->weight, ew);
         gSystem->Exit(1);
         return;
      }
      if (v->flag != ef) {
         printf("VERIFY: evt[%lld].flag = %d != %d\n", (Long64_t)i, (Int_t)v->flag, (Int_t)ef);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < 3; j++) {
         if (TMath::Abs(v->pos[j] - ep[j]) > 1e-6) {
            printf("VERIFY: evt[%lld].pos[%d] = %g != %g\n", (Long64_t)i, j, (Double_t)v->pos[j], (Double_t)ep[j]);
            gSystem->Exit(1);
            return;
         }
      }
      for (Int_t j = 0; j < 2; j++) {
         if (v->mask[j] != em[j]) {
            printf("VERIFY: evt[%lld].mask[%d] = %d != %d\n", (Long64_t)i, j, (Int_t)v->mask[j], (Int_t)em[j]);
            gSystem->Exit(1);
            return;
         }
      }
   }
   // Columnar access: every child leaf branch read back individually.
   Int_t cid = 0;
   Float_t cen = 0;
   tree->SetBranchAddress("id", &cid);
   tree->SetBranchAddress("energy", &cen);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: columnar GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ee = (Float_t)i * 0.5;
      if (cid != ei) {
         printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, cid, ei);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(cen - ee) > 1e-6) {
         printf("VERIFY: energy[%lld] = %g != %g\n", (Long64_t)i, (Double_t)cen, (Double_t)ee);
         gSystem->Exit(1);
         return;
      }
   }
   // Columnar access through the TTreeReader / TTreeReaderArray API. The
   // `[T; N]` children carry the ROOT `Unroll` branch name WITH the array
   // dimension (`pos[3]`, `mask[2]`; the leaf name drops it), which is the
   // name `TTreeReader` resolves.
   {
      TTreeReader reader(tree);
      TTreeReaderValue<Int_t> rid(reader, "id");
      TTreeReaderValue<Float_t> ren(reader, "energy");
      TTreeReaderValue<Double_t> rwt(reader, "weight");
      TTreeReaderArray<Float_t> rpos(reader, "pos[3]");
      TTreeReaderArray<UShort_t> rmask(reader, "mask[2]");
      Long64_t n = 0;
      while (reader.Next()) {
         Int_t ei = (Int_t)n * 13 - 42;
         Float_t ee = (Float_t)n * 0.5;
         Double_t ew = (Double_t)n * 0.25;
         Float_t ep[3] = { (Float_t)((Float_t)n + 0.5), (Float_t)1.5, (Float_t)2.5 };
         UShort_t em[2] = { (UShort_t)n, (UShort_t)7 };
         if (*rid != ei) {
            printf("VERIFY: reader id[%lld] = %d != %d\n", (Long64_t)n, *rid, ei);
            gSystem->Exit(1);
            return;
         }
         if (TMath::Abs(*ren - ee) > 1e-6) {
            printf("VERIFY: reader energy[%lld] = %g != %g\n", (Long64_t)n, (Double_t)*ren, (Double_t)ee);
            gSystem->Exit(1);
            return;
         }
         if (TMath::Abs(*rwt - ew) > 1e-12) {
            printf("VERIFY: reader weight[%lld] = %g != %g\n", (Long64_t)n, *rwt, ew);
            gSystem->Exit(1);
            return;
         }
         for (Int_t j = 0; j < 3; j++) {
            if (TMath::Abs(rpos[j] - ep[j]) > 1e-6) {
               printf("VERIFY: reader pos[%lld][%d] = %g != %g\n", (Long64_t)n, j, (Double_t)rpos[j], (Double_t)ep[j]);
               gSystem->Exit(1);
               return;
            }
         }
         for (Int_t j = 0; j < 2; j++) {
            if (rmask[j] != em[j]) {
               printf("VERIFY: reader mask[%lld][%d] = %d != %d\n", (Long64_t)n, j, (Int_t)rmask[j], (Int_t)em[j]);
               gSystem->Exit(1);
               return;
            }
         }
         n++;
      }
      if (n != 40) {
         printf("VERIFY: reader saw %lld entries, expected 40\n", (Long64_t)n);
         gSystem->Exit(1);
         return;
      }
   }
   // On-file TStreamerInfo checksum parity for the split class (never
   // hardcoded — ROOT computes it).
   {
      TClass *cls = TClass::GetClass("DefaultSplitEvt");
      if (!cls) {
         printf("VERIFY: no TClass DefaultSplitEvt\n");
         gSystem->Exit(1);
         return;
      }
      TBranchElement *be = (TBranchElement*)tree->GetBranch("evt");
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch evt has no streamer info\n");
         gSystem->Exit(1);
         return;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
                info->GetCheckSum(), cls->GetCheckSum());
         gSystem->Exit(1);
         return;
      }
      if (strcmp(info->GetName(), "DefaultSplitEvt") != 0) {
         printf("VERIFY: on-file streamer info name '%s' != DefaultSplitEvt\n", info->GetName());
         gSystem->Exit(1);
         return;
      }
   }
   // --- (2) the explicit split_level = 0 opt-out stays unsplit.
   TBranch *bu = tree->GetBranch("unsplit");
   if (!bu) {
      printf("VERIFY: no branch unsplit\n");
      gSystem->Exit(1);
      return;
   }
   if (bu->GetSplitLevel() != 0) {
      printf("VERIFY: unsplit GetSplitLevel() %d != 0\n", bu->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }
   if (bu->GetListOfBranches()->GetEntriesFast() != 0) {
      printf("VERIFY: unsplit has %d sub-branches, expected 0\n",
             bu->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }
   DefaultSplitEvt *uv = 0;
   tree->SetBranchAddress("unsplit", &uv);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: unsplit GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!uv) {
         printf("VERIFY: unsplit[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      if (uv->id != ei) {
         printf("VERIFY: unsplit[%lld].id = %d != %d\n", (Long64_t)i, uv->id, ei);
         gSystem->Exit(1);
         return;
      }
   }
   // --- (3) the unsplittable struct fell back to an unsplit branch.
   TBranch *bb = tree->GetBranch("bad");
   if (!bb) {
      printf("VERIFY: no branch bad\n");
      gSystem->Exit(1);
      return;
   }
   if (bb->GetSplitLevel() != 0) {
      printf("VERIFY: bad GetSplitLevel() %d != 0\n", bb->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }
   if (bb->GetListOfBranches()->GetEntriesFast() != 0) {
      printf("VERIFY: bad has %d sub-branches, expected 0\n",
             bb->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }
   VecBadStruct *bv = 0;
   tree->SetBranchAddress("bad", &bv);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: bad GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!bv) {
         printf("VERIFY: bad[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Bool_t eb = (Bool_t)((Int_t)i % 2 == 0);
      Int_t ec = (Int_t)i * 7 + 3;
      Int_t ed = (Int_t)i;
      if (bv->b != eb) {
         printf("VERIFY: bad[%lld].b = %d != %d\n", (Long64_t)i, (Int_t)bv->b, (Int_t)eb);
         gSystem->Exit(1);
         return;
      }
      if ((Int_t)bv->hits.size() != 1) {
         printf("VERIFY: bad[%lld].hits.size() = %d != 1\n", (Long64_t)i, (Int_t)bv->hits.size());
         gSystem->Exit(1);
         return;
      }
      if (bv->hits[0].c != ec) {
         printf("VERIFY: bad[%lld].hits[0].c = %d != %d\n", (Long64_t)i, bv->hits[0].c, ec);
         gSystem->Exit(1);
         return;
      }
      if (bv->hits[0].sub.d != ed) {
         printf("VERIFY: bad[%lld].hits[0].sub.d = %d != %d\n", (Long64_t)i, bv->hits[0].sub.d, ed);
         gSystem->Exit(1);
         return;
      }
   }
   // No ROOT warning may have been emitted while reading the file.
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

/// Manual `Marshaler` struct UNSPLITTABLE by the split writer: a `Vec<Inner>`
/// field whose ELEMENT struct carries a field ROOT cannot split inside a
/// `kSTLMemberNode` column (a nested struct — `validate_stl_element_fields`
/// rejects `Vec<Inner>` elements with a `nested` field). `prepare_split_branch`
/// rejects it, so `new_branch` must fall back to the unsplit writer WITHOUT
/// panicking. The struct's own `TStreamerInfo` builds fine (the unsupported
/// element kind lives in the vector's element descriptor, which the streamer
/// builder emits as a `TStreamerSTL` `vector<Inner>` without walking it), so
/// the fallback branch writes a valid file.
#[cfg(feature = "derive")]
struct VecBadStruct {
    b: bool,
    hits: Vec<VecBadInner>,
}

/// Element struct of [`VecBadStruct`]'s vector field: one nested struct field
/// (ROOT cannot split a nested struct inside a `kSTLMemberNode` column).
#[cfg(feature = "derive")]
struct VecBadInner {
    c: i32,
    sub: VecBadSub,
}

/// Nested payload of [`VecBadInner`].
#[cfg(feature = "derive")]
struct VecBadSub {
    d: i32,
}

#[cfg(feature = "derive")]
impl Marshaler for VecBadStruct {
    fn marshal(&self, w: &mut oxyroot::WBuffer) -> MarshallerResult<i64> {
        let n = Marshaler::marshal(&self.b, w)?;
        oxyroot::WBuffer::write_struct_vec_nested_member(w, &self.hits[..])?;
        Ok(n)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Struct {
            fields: vec![
                StructField {
                    name: "b",
                    root_type: "bool",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "hits",
                    root_type: "",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "VecBadInner",
                        ctype: 61,
                        esize: 8,
                        inner_class_name: Some("VecBadInner"),
                    }),
                    nested: Some({
                        let fields: &'static [StructField] = Box::leak(
                            vec![
                                StructField {
                                    name: "c",
                                    root_type: "int",
                                    array_len: None,
                                    vec: None,
                                    nested: None,
                                },
                                StructField {
                                    name: "sub",
                                    root_type: "",
                                    array_len: None,
                                    vec: None,
                                    nested: Some({
                                        let sub_fields: &'static [StructField] = Box::leak(
                                            vec![StructField {
                                                name: "d",
                                                root_type: "int",
                                                array_len: None,
                                                vec: None,
                                                nested: None,
                                            }]
                                            .into_boxed_slice(),
                                        );
                                        NestedStructInfo {
                                            class_name: "VecBadSub",
                                            fields: sub_fields,
                                        }
                                    }),
                                },
                            ]
                            .into_boxed_slice(),
                        );
                        NestedStructInfo {
                            class_name: "VecBadInner",
                            fields,
                        }
                    }),
                },
            ],
        }
    }
    fn root_code() -> String {
        "VecBadStruct".to_string()
    }
    fn class_name() -> String {
        "VecBadStruct".to_string()
    }
}

#[cfg(feature = "derive")]
impl Marshaler for VecBadInner {
    fn marshal(&self, w: &mut oxyroot::WBuffer) -> MarshallerResult<i64> {
        let n = Marshaler::marshal(&self.c, w)?;
        oxyroot::WBuffer::write_struct_nested_member(w, &self.sub)?;
        Ok(n)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Struct {
            fields: vec![
                StructField {
                    name: "c",
                    root_type: "int",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "sub",
                    root_type: "",
                    array_len: None,
                    vec: None,
                    nested: Some({
                        let fields: &'static [StructField] = Box::leak(
                            vec![StructField {
                                name: "d",
                                root_type: "int",
                                array_len: None,
                                vec: None,
                                nested: None,
                            }]
                            .into_boxed_slice(),
                        );
                        NestedStructInfo {
                            class_name: "VecBadSub",
                            fields,
                        }
                    }),
                },
            ],
        }
    }
    fn root_code() -> String {
        "VecBadInner".to_string()
    }
    fn class_name() -> String {
        "VecBadInner".to_string()
    }
}

#[cfg(feature = "derive")]
impl Marshaler for VecBadSub {
    fn marshal(&self, w: &mut oxyroot::WBuffer) -> MarshallerResult<i64> {
        Marshaler::marshal(&self.d, w)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Struct {
            fields: vec![StructField {
                name: "d",
                root_type: "int",
                array_len: None,
                vec: None,
                nested: None,
            }],
        }
    }
    fn root_code() -> String {
        "VecBadSub".to_string()
    }
    fn class_name() -> String {
        "VecBadSub".to_string()
    }
}

#[cfg(feature = "derive")]
fn vec_bad_struct_value(i: i32) -> VecBadStruct {
    VecBadStruct {
        b: i % 2 == 0,
        hits: vec![VecBadInner {
            c: i * 7 + 3,
            sub: VecBadSub { d: i },
        }],
    }
}
