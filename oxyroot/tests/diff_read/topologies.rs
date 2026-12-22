use super::common::*;
use anyhow::{Context, Result};
use std::fs;

/// Split struct (`splitlevel = 99`) with mixed primitives. Interpreted cling is
/// enough: no user-defined collection is involved.
#[test]
fn read_split_struct_splitlevel_99() -> Result<()> {
    let case = CaseDir::new("read_split_struct_splitlevel_99")?;
    fs::write(
        case.join("gen.C"),
        r#"{
   struct sp_t { Int_t a; Double_t b; Float_t f; Short_t s; };
   sp_t sp;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","split struct");
   tree->Branch("sp",&sp,32000,99);

   for (int i = 0; i < 20; ++i) {
      sp.a = i*13;
      sp.b = (i*7)*0.25;
      sp.f = (float)((i*3)*0.5);
      sp.s = (Short_t)(i*2);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
    )?;
    run_macro(&case, "gen.C", "o.root")?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // splitlevel 99 explodes the struct into one branch per member.
    let a: Vec<i32> = tree
        .branch("a")
        .context("no split branch a")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let b: Vec<f64> = tree
        .branch("b")
        .context("no split branch b")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let f: Vec<f32> = tree
        .branch("f")
        .context("no split branch f")?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    let s: Vec<i16> = tree
        .branch("s")
        .context("no split branch s")?
        .as_iter::<i16>()?
        .collect::<oxyroot::Result<_>>()?;

    for i in 0..20 {
        assert_eq!(a[i], (i * 13) as i32, "a[{}]", i);
        assert_eq!(b[i], (i * 7) as f64 * 0.25, "b[{}]", i);
        assert_eq!(f[i], (i * 3) as f32 * 0.5, "f[{}]", i);
        assert_eq!(s[i], (i * 2) as i16, "s[{}]", i);
    }
    drop(case);
    Ok(())
}

/// Unsplit struct (`splitlevel = 0`): a single `TBranch` holding the whole
/// struct, read back through `get_basket` with an explicit parser.
#[test]
fn read_unsplit_struct_splitlevel_0() -> Result<()> {
    let case = CaseDir::new("read_unsplit_struct_splitlevel_0")?;
    fs::write(
        case.join("gen.C"),
        r#"{
   struct sp_t { Int_t a; Double_t b; Float_t f; };
   sp_t sp;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","unsplit struct");
   tree->Branch("sp",&sp,32000,0);

   for (int i = 0; i < 20; ++i) {
      sp.a = i*13;
      sp.b = (i*7)*0.25;
      sp.f = (float)((i*3)*0.5);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
    )?;
    run_macro(&case, "gen.C", "o.root")?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    let sp = tree.branch("sp").context("no branch sp")?;
    assert_eq!(sp.item_type_name(), "sp_t", "unexpected branch type");

    // Unsplit: read the raw struct bytes through an explicit parser.
    #[derive(Debug, PartialEq)]
    struct Sp {
        a: i32,
        b: f64,
        f: f32,
    }
    let parse = |r: &mut oxyroot::RBuffer| Sp {
        a: r.read_i32().unwrap(),
        b: r.read_f64().unwrap(),
        f: r.read_f32().unwrap(),
    };
    let rows: Vec<Sp> = sp.get_basket(parse).collect();
    assert_eq!(rows.len(), 20, "row count");
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(
            *row,
            Sp {
                a: i as i32 * 13,
                b: (i as i32 * 7) as f64 * 0.25,
                f: (i as i32 * 3) as f32 * 0.5
            },
            "row[{}]",
            i
        );
    }
    drop(case);
    Ok(())
}
/// Nested struct (`Outer { Inner in; int z; }`, `splitlevel = 99`): ROOT
/// produces dotted branch names. ACLiC so the nested `Inner` type has a real
/// `TStreamerInfo`.
#[test]
fn read_nested_struct_dotted_branches() -> Result<()> {
    let case = CaseDir::new("read_nested_struct_dotted_branches")?;
    run_alic_macro(
        &case,
        "gen",
        r#"#include "TFile.h"
#include "TTree.h"
#include "MyLinkDef.h"

struct Inner { Int_t x; Double_t y; };
struct Outer { Inner in; Int_t z; };

void gen() {
   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","nested struct");
   Outer o;
   tree->Branch("o",&o,32000,99);

   for (int i = 0; i < 20; ++i) {
      o.in.x = i*13;
      o.in.y = (i*7)*0.25;
      o.z = i*2;
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
        r#"#ifdef __ACLIC__
#pragma link off all classes;
#pragma link off all functions;
#pragma link off all globals;
#pragma link C++ struct Inner;
#pragma link C++ struct Outer;
#endif
"#,
        "o.root",
    )?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // With splitlevel 99 ROOT keeps the nested struct as a sub-`TBranchElement`
    // named `in` under the top-level branch `o`, and splits its own members.
    let outer = tree.branch("o").context("no branch o")?;
    assert_eq!(outer.item_type_name(), "Outer", "unexpected top-level type");

    let inner = outer.branch("in").context("no nested branch o.in")?;
    // oxyroot reports the nested struct's leaf type after its member name
    // (ROOT's `TBranchElement` for a struct member carries the member's own
    // name as leaf type when the struct is split).
    assert_eq!(inner.item_type_name(), "in", "unexpected nested type");

    // The nested struct is itself split, and its member branches carry dotted
    // names rooted at the parent branch (`o.in.x`, `o.in.y`).
    let x: Vec<i32> = inner
        .branch("in.x")
        .context("no branch o.in.x")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let y: Vec<f64> = inner
        .branch("in.y")
        .context("no branch o.in.y")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let z: Vec<i32> = outer
        .branch("z")
        .context("no branch o.z")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;

    for i in 0..20 {
        assert_eq!(x[i], (i * 13) as i32, "o.in.x[{}]", i);
        assert_eq!(y[i], (i * 7) as f64 * 0.25, "o.in.y[{}]", i);
        assert_eq!(z[i], (i * 2) as i32, "o.z[{}]", i);
    }
    drop(case);
    Ok(())
}

/// Inherited struct (`struct Derived : public Base`, `splitlevel = 99`): the
/// base-class members become their own branches (`fType = 1` in ROOT terms).
/// ACLiC so `Derived` has a real `TStreamerInfo` with its base.
#[test]
fn read_inherited_struct() -> Result<()> {
    let case = CaseDir::new("read_inherited_struct")?;
    run_alic_macro(
        &case,
        "gen",
        r#"#include "TFile.h"
#include "TTree.h"
#include "MyLinkDef.h"

struct Base { Int_t a; };
struct Derived : public Base { Double_t b; };

void gen() {
   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","inherited struct");
   Derived d;
   tree->Branch("d",&d,32000,99);

   for (int i = 0; i < 20; ++i) {
      d.a = i*13;
      d.b = (i*7)*0.25;
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
        r#"#ifdef __ACLIC__
#pragma link off all classes;
#pragma link off all functions;
#pragma link off all globals;
#pragma link C++ class Derived;
#endif
"#,
        "o.root",
    )?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    let a: Vec<i32> = tree
        .branch("a")
        .context("no inherited branch a")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let b: Vec<f64> = tree
        .branch("b")
        .context("no branch b")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;

    for i in 0..20 {
        assert_eq!(a[i], (i * 13) as i32, "a[{}]", i);
        assert_eq!(b[i], (i * 7) as f64 * 0.25, "b[{}]", i);
    }
    drop(case);
    Ok(())
}
/// Split `std::vector<MyStruct>` (`splitlevel = 99`). Requires ACLiC: ROOT
/// refuses to build such a branch without a compiled collection proxy
/// ("does not have a compiled CollectionProxy") and would write corrupted data.
///
/// ROOT splits the vector into a counter branch plus one branch per struct
/// member; oxyroot exposes those members as `int32_t[]` / `double[]` leaves,
/// which map to `oxyroot::Slice<T>`.
#[test]
fn read_split_vector_of_struct() -> Result<()> {
    let case = CaseDir::new("read_split_vector_of_struct")?;
    run_alic_macro(
        &case,
        "gen",
        r#"#include "TFile.h"
#include "TTree.h"
#include <iostream>
#include <fstream>
#include <vector>
#include "MyLinkDef.h"

struct MyStruct {
   Int_t a;
   Double_t b;
   std::istream &ReadFile(std::istream &is) { is.read((char*)this, sizeof(MyStruct)); return is; }
   std::ostream &WriteFile(std::ostream &os) const { os.write((const char*)this, sizeof(MyStruct)); return os; }
};

void gen() {
   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","vector of struct");
   std::vector<MyStruct> *v = 0;
   tree->Branch("v","vector<MyStruct>",&v,32000,99);

   for (int i = 0; i < 20; ++i) {
      v->clear();
      int n = (i % 4) + 1;
      for (int j = 0; j < n; ++j) {
         MyStruct m;
         m.a = i*13 + j;
         m.b = (i*7 + j)*0.25;
         v->push_back(m);
      }
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
        r#"#ifdef __ACLIC__
#pragma link off all classes;
#pragma link off all functions;
#pragma link off all globals;
#pragma link C++ struct MyStruct;
#pragma link C++ class vector<MyStruct>;
#endif
"#,
        "o.root",
    )?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    let v = tree.branch("v").context("no branch v")?;
    assert_eq!(
        v.item_type_name(),
        "vector<MyStruct>",
        "unexpected branch type"
    );

    // Split members are exposed as jagged arrays (`T[]`), i.e. `Slice<T>`.
    let a: Vec<oxyroot::Slice<i32>> = v
        .branch("v.a")
        .context("no branch v.a")?
        .as_iter::<oxyroot::Slice<i32>>()?
        .collect::<oxyroot::Result<_>>()?;
    let b: Vec<oxyroot::Slice<f64>> = v
        .branch("v.b")
        .context("no branch v.b")?
        .as_iter::<oxyroot::Slice<f64>>()?
        .collect::<oxyroot::Result<_>>()?;

    assert_eq!(a.len(), 20, "v.a entry count");
    assert_eq!(b.len(), 20, "v.b entry count");
    for i in 0..20 {
        let n = (i % 4) + 1;
        assert_eq!(a[i].inner().len(), n, "v.a[{}] len", i);
        assert_eq!(b[i].inner().len(), n, "v.b[{}] len", i);
        for j in 0..n {
            assert_eq!(a[i].inner()[j], (i * 13 + j) as i32, "v.a[{}][{}]", i, j);
            assert_eq!(
                b[i].inner()[j],
                (i * 7 + j) as f64 * 0.25,
                "v.b[{}][{}]",
                i,
                j
            );
        }
    }
    drop(case);
    Ok(())
}
/// Fixed 1D array (`Float_t arr[4]`) inside a split struct.
#[test]
fn read_fixed_array_1d() -> Result<()> {
    let case = CaseDir::new("read_fixed_array_1d")?;
    fs::write(
        case.join("gen.C"),
        r#"{
   struct sp_t { Float_t arr[4]; };
   sp_t sp;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","fixed 1D array");
   tree->Branch("sp",&sp,32000,99);

   for (int i = 0; i < 20; ++i) {
      for (int j = 0; j < 4; ++j) sp.arr[j] = (float)((i*7 + j)*0.25);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
    )?;
    run_macro(&case, "gen.C", "o.root")?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // With splitlevel 99 the array member keeps ROOT's `name[dim]` branch name.
    let sp = tree.branch("sp").context("no branch sp")?;
    let arr = sp.branch("arr[4]").context("no branch sp.arr[4]")?;
    assert_eq!(arr.item_type_name(), "float[4]", "unexpected array type");

    let rows: Vec<[f32; 4]> = arr.as_iter::<[f32; 4]>()?.collect::<oxyroot::Result<_>>()?;
    assert_eq!(rows.len(), 20, "row count");
    for (i, row) in rows.iter().enumerate() {
        for (j, got) in row.iter().enumerate() {
            assert_eq!(
                *got,
                (i as i32 * 7 + j as i32) as f32 * 0.25,
                "arr[{}][{}]",
                i,
                j
            );
        }
    }
    drop(case);
    Ok(())
}

/// 2D fixed array (`Float_t mat[2][3]`) inside a split struct.
///
/// Multi-dimensional fixed arrays are supported: every numeric bracket group
/// of the leaf title is parsed in outer-to-inner order (`leaf_dim`), the
/// branch type name carries the full shape (`float[2][3]`), and
/// `MarshallerKind::Array` flattens nested `[T; M]` kinds with the outer
/// extent first, so `[[f32; 3]; 2]` matches ROOT's row-major `float[2][3]`
/// layout exactly.
#[test]
fn read_fixed_array_2d() -> Result<()> {
    let case = CaseDir::new("read_fixed_array_2d")?;
    fs::write(
        case.join("gen.C"),
        r#"{
   struct sp_t { Float_t mat[2][3]; };
   sp_t sp;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","2D fixed array");
   tree->Branch("sp",&sp,32000,99);

   for (int i = 0; i < 20; ++i) {
      for (int a = 0; a < 2; ++a)
         for (int b = 0; b < 3; ++b)
            sp.mat[a][b] = (float)((i*7 + a*3 + b)*0.25);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
    )?;
    run_macro(&case, "gen.C", "o.root")?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // ROOT names a split 2D array member `mat[2][3]` (TTree::Print shows
    // `Br 0 :mat[2][3] : Float_t`), i.e. the full shape is in the branch name.
    let sp = tree.branch("sp").context("no branch sp")?;
    let mat = sp.branch("mat[2][3]").context("no branch sp.mat[2][3]")?;
    // oxyroot reports the full 2D shape in outer-to-inner order.
    assert_eq!(
        mat.item_type_name(),
        "float[2][3]",
        "unexpected 2D array type"
    );

    // Strict assertion on the exact 2D layout, row-major as in C++.
    let rows: Vec<[[f32; 3]; 2]> = mat
        .as_iter::<[[f32; 3]; 2]>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(rows.len(), 20, "row count");
    for (i, row) in rows.iter().enumerate() {
        for (a, inner) in row.iter().enumerate() {
            for (b, got) in inner.iter().enumerate() {
                assert_eq!(
                    *got,
                    (i as i32 * 7 + a as i32 * 3 + b as i32) as f32 * 0.25,
                    "mat[{}][{}][{}]",
                    i,
                    a,
                    b
                );
            }
        }
    }
    drop(case);
    Ok(())
}
/// Variable-length array (`Int_t n; Float_t arr[n];`).
///
/// Two independent blockers keep this a TDD-Red fixture rather than a passing
/// test, and both are recorded so the test is ready to un-ignore once fixed:
///
/// 1. **Generator side:** the cling `[n]` array-dimension syntax is a ROOT
///    interpreter extension that this ROOT 6.32.24 build rejects even in an
///    interpreted macro (`error: invalid use of non-static data member 'n'`),
///    and it cannot compile under ACLiC at all (C++ has no member-length
///    arrays). Producing such a file needs a pre-generated fixture.
/// 2. **oxyroot side:** oxyroot does not resolve element counts from ROOT's
///    counter leaf — `leaf_dim` only parses a fully-numeric bracket sequence, so
///    it returns `None` for a variable-length title (`arr[n]`, `mat[2][n]`)
///    (`oxyroot/src/rtree/leaf/`), `LeafCount` is an empty marker struct, and
///    `IrregularSized` chunks inside *zipped* (split) branches hit `todo!()`
///    (`oxyroot/src/rtree/branch/mod.rs`).
///
/// The assertions below stay strict and describe the intended behaviour.
#[ignore = "Known oxyroot gap: variable-length arrays are not readable - oxyroot does not resolve element counts from a ROOT counter leaf (leaf_dim returns None, LeafCount is an empty marker, IrregularSized chunks in zipped branches hit todo!()); additionally the cling [n] array syntax is rejected by this ROOT build so a pre-generated fixture is required"]
#[test]
fn read_variable_length_array() -> Result<()> {
    let case = CaseDir::new("read_variable_length_array")?;
    fs::write(
        case.join("gen.C"),
        r#"{
   struct sp_t { Int_t n; Float_t arr[n]; };
   sp_t sp;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","variable length array");
   tree->Branch("sp",&sp,32000,99);

   for (int i = 0; i < 20; ++i) {
      sp.n = (i % 4) + 1;
      for (int j = 0; j < sp.n; ++j) sp.arr[j] = (float)((i*7 + j)*0.25);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
    )?;
    run_macro(&case, "gen.C", "o.root")?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // The counter branch is readable and carries the exact element count.
    let n: Vec<i32> = tree
        .branch("n")
        .context("no branch n")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    for (i, got) in n.iter().enumerate() {
        assert_eq!(*got, ((i as i32) % 4) + 1, "n[{}]", i);
    }

    // The array itself must come back with the matching per-entry length.
    let arr = tree.branch("arr").context("no branch arr")?;
    let rows: Vec<oxyroot::Slice<f32>> = arr
        .as_iter::<oxyroot::Slice<f32>>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(rows.len(), 20, "row count");
    for (i, row) in rows.iter().enumerate() {
        let expected = (i % 4) + 1;
        assert_eq!(row.inner().len(), expected, "arr[{}] len", i);
        for (j, got) in row.inner().iter().enumerate() {
            assert_eq!(
                *got,
                (i as i32 * 7 + j as i32) as f32 * 0.25,
                "arr[{}][{}]",
                i,
                j
            );
        }
    }
    drop(case);
    Ok(())
}

/// Split `TClonesArray` of a `TObject`-derived class with `ClassDef`.
///
/// Known oxyroot gap: `TBranchElement::fClone*` fields are parsed
/// (`oxyroot/src/rtree/branch/tbranch_element/`) but never used to read a
/// collection, and a non-null `fBranchCount` object is a hard error, so a split
/// `TClonesArray` branch cannot be decoded. Assertions stay strict; the test is
/// `#[ignore]`d as a TDD-Red fixture. Requires ACLiC for the `Hit` dictionary.
#[ignore = "Known oxyroot gap: TClonesArray is not readable - TBranchElement fClone fields are parsed but never used for reading, and a non-null fBranchCount object is a hard error"]
#[test]
fn read_tclones_array_split() -> Result<()> {
    let case = CaseDir::new("read_tclones_array_split")?;
    run_alic_macro(
        &case,
        "gen",
        r#"#include "TFile.h"
#include "TTree.h"
#include "TClonesArray.h"
#include "TObject.h"
#include "MyLinkDef.h"

class Hit : public TObject {
public:
   Hit() {}
   Int_t fId;
   Double_t fVal;
   ClassDef(Hit, 1)
};

void gen() {
   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","TClonesArray");
   TClonesArray *ca = new TClonesArray("Hit", 10);
   tree->Branch("ca","TClonesArray",&ca,32000,99);

   for (int i = 0; i < 20; ++i) {
      ca->Delete();
      int n = (i % 4) + 1;
      for (int j = 0; j < n; ++j) {
         auto *h = new((*ca)[j]) Hit();
         h->fId = i*13 + j;
         h->fVal = (i*7 + j)*0.25;
      }
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
        r#"#ifdef __ACLIC__
#pragma link off all classes;
#pragma link off all functions;
#pragma link off all globals;
#pragma link C++ class Hit;
#endif
"#,
        "o.root",
    )?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // Every Hit of every entry, with exact member values.
    let ca = tree.branch("ca").context("no branch ca")?;
    assert_eq!(
        ca.item_type_name(),
        "TClonesArray",
        "unexpected branch type"
    );

    let ids: Vec<oxyroot::Slice<i32>> = ca
        .branch("fId")
        .context("no branch ca.fId")?
        .as_iter::<oxyroot::Slice<i32>>()?
        .collect::<oxyroot::Result<_>>()?;
    let vals: Vec<oxyroot::Slice<f64>> = ca
        .branch("fVal")
        .context("no branch ca.fVal")?
        .as_iter::<oxyroot::Slice<f64>>()?
        .collect::<oxyroot::Result<_>>()?;

    assert_eq!(ids.len(), 20, "ca entry count");
    assert_eq!(vals.len(), 20, "ca entry count");
    for (i, (id_row, val_row)) in ids.iter().zip(vals.iter()).enumerate() {
        let n = (i % 4) + 1;
        assert_eq!(id_row.inner().len(), n, "ca[{}] count", i);
        assert_eq!(val_row.inner().len(), n, "ca[{}] count", i);
        for (j, (id, val)) in id_row
            .inner()
            .iter()
            .zip(val_row.inner().iter())
            .enumerate()
        {
            assert_eq!(*id, i as i32 * 13 + j as i32, "ca[{}].fId[{}]", i, j);
            assert_eq!(
                *val,
                (i as i32 * 7 + j as i32) as f64 * 0.25,
                "ca[{}].fVal[{}]",
                i,
                j
            );
        }
    }
    drop(case);
    Ok(())
}
/// Multi-level inheritance (`struct GrandChild : public Derived : public Base`,
/// `splitlevel = 99`): ROOT unrolls the whole hierarchy into one
/// `TBranchElement` per member, and the branches contributed by the base
/// classes are base-class nodes — `fType = 1` (`kBaseClassNode`, set by
/// `TBranchElement::Unroll` for inherited members, ROOT 6.32.24
/// `tree/tree/src/TBranchElement.cxx:439`), while the direct members of
/// `GrandChild` carry `fType = 0` (`kLeafNode`).
///
/// This exercises the `btype`-bearing `TBranchElement` topology end-to-end:
/// every branch of the tree must be a `TBranchElement` whose streamer element
/// resolves by `fID` (the `streamer()` lookup), and every member value of
/// every entry — including the members coming from *both* base classes — must
/// be read back exactly.
#[test]
fn read_multi_level_inherited_struct() -> Result<()> {
    let case = CaseDir::new("read_multi_level_inherited_struct")?;
    run_alic_macro(
        &case,
        "gen",
        r#"#include "TFile.h"
#include "TTree.h"
#include "MyLinkDef.h"

struct Base { Int_t a; };
struct Derived : public Base { Double_t b; };
struct GrandChild : public Derived { Float_t c; Short_t d; };

void gen() {
   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","multi-level inheritance");
   GrandChild g;
   tree->Branch("g",&g,32000,99);

   for (int i = 0; i < 20; ++i) {
      g.a = i*13;
      g.b = (i*7)*0.25;
      g.c = (float)((i*3)*0.5);
      g.d = (Short_t)(i*2);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
        r#"#ifdef __ACLIC__
#pragma link off all classes;
#pragma link off all functions;
#pragma link off all globals;
#pragma link C++ class GrandChild;
#endif
"#,
        "o.root",
    )?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // splitlevel 99 flattens the hierarchy: one top-level `TBranchElement`
    // per member, each classified by ROOT's authoritative `btype`
    // (`fType`) — base-class nodes for `a` (Base) and `b` (Derived), leaf
    // nodes for `c` and `d` (GrandChild's own members).
    for member in ["a", "b", "c", "d"] {
        let branch = tree
            .branch(member)
            .with_context(|| format!("no branch {member}"))?;
        assert_eq!(
            branch.class(),
            "TBranchElement",
            "{member} must be a TBranchElement"
        );
    }

    let a: Vec<i32> = tree
        .branch("a")
        .context("no branch a")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let b: Vec<f64> = tree
        .branch("b")
        .context("no branch b")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let c: Vec<f32> = tree
        .branch("c")
        .context("no branch c")?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    let d: Vec<i16> = tree
        .branch("d")
        .context("no branch d")?
        .as_iter::<i16>()?
        .collect::<oxyroot::Result<_>>()?;

    assert_eq!(a.len(), 20, "a entry count");
    assert_eq!(b.len(), 20, "b entry count");
    assert_eq!(c.len(), 20, "c entry count");
    assert_eq!(d.len(), 20, "d entry count");

    for i in 0..20 {
        assert_eq!(a[i], (i * 13) as i32, "a[{}]", i);
        assert_eq!(b[i], (i * 7) as f64 * 0.25, "b[{}]", i);
        assert_eq!(c[i], (i * 3) as f32 * 0.5, "c[{}]", i);
        assert_eq!(d[i], (i * 2) as i16, "d[{}]", i);
    }
    drop(case);
    Ok(())
}

/// Split struct whose members are resolved through `TStreamerInfo` by
/// `fID` (`TBranchElement::GetStreamerElement` semantics, ROOT 6.32.24
/// `tree/tree/src/TBranchElement.cxx:1055` / `:1795` and `fID = i`
/// assignment at `:2384`).
///
/// ACLiC gives `sp_t` a real `TStreamerInfo`, and `splitlevel = 99` makes
/// ROOT emit one `TBranchElement` per member with `fID` set to the member's
/// serial number in the streamer info. This test asserts, end-to-end:
///
/// 1. every split member branch is a `TBranchElement` whose streamer element
///    is resolved by `fID` (the `streamer()` lookup that used to panic on a
///    missing streamer info, and that a plain name lookup could not
///    disambiguate for same-named members);
/// 2. the exact per-entry values of every member are read back correctly.
#[test]
fn read_split_struct_fid_streamer_lookup() -> Result<()> {
    let case = CaseDir::new("read_split_struct_fid_streamer_lookup")?;
    run_alic_macro(
        &case,
        "gen",
        r#"#include "TFile.h"
#include "TTree.h"
#include "MyLinkDef.h"

struct sp_t { Int_t a; Double_t b; Float_t f; Short_t s; };

void gen() {
   sp_t sp;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","fid streamer lookup");
   tree->Branch("sp",&sp,32000,99);

   for (int i = 0; i < 20; ++i) {
      sp.a = i*13;
      sp.b = (i*7)*0.25;
      sp.f = (float)((i*3)*0.5);
      sp.s = (Short_t)(i*2);
      tree->Fill();
   }
   tree->Write();
   delete hfile;
}
"#,
        r#"#ifdef __ACLIC__
#pragma link off all classes;
#pragma link off all functions;
#pragma link off all globals;
#pragma link C++ struct sp_t;
#endif
"#,
        "o.root",
    )?;

    let tree = open_tree(&case, "o.root", "T")?;
    assert_eq!(tree.entries(), 20, "entry count");

    // The top-level branch resolves through its `TStreamerInfo` (the
    // `streamer()` lookup that used to panic on a missing streamer info).
    let sp = tree.branch("sp").context("no branch sp")?;
    assert_eq!(sp.item_type_name(), "sp_t", "unexpected top-level type");

    // Every split member branch is a `TBranchElement` whose streamer element
    // is resolved by `fID` (ROOT 6.32.24 `TBranchElement.cxx`
    // `GetInfoImp()->GetElement(fID)`); reading the exact values end-to-end
    // proves the fID-based resolution works against a real ROOT file.
    for member in ["a", "b", "f", "s"] {
        let branch = tree
            .branch(member)
            .with_context(|| format!("no split branch {member}"))?;
        assert_eq!(
            branch.class(),
            "TBranchElement",
            "{member} must be a TBranchElement"
        );
    }

    let a: Vec<i32> = tree
        .branch("a")
        .context("no split branch a")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let b: Vec<f64> = tree
        .branch("b")
        .context("no split branch b")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let f: Vec<f32> = tree
        .branch("f")
        .context("no split branch f")?
        .as_iter::<f32>()?
        .collect::<oxyroot::Result<_>>()?;
    let s: Vec<i16> = tree
        .branch("s")
        .context("no split branch s")?
        .as_iter::<i16>()?
        .collect::<oxyroot::Result<_>>()?;

    for i in 0..20 {
        assert_eq!(a[i], (i * 13) as i32, "a[{}]", i);
        assert_eq!(b[i], (i * 7) as f64 * 0.25, "b[{}]", i);
        assert_eq!(f[i], (i * 3) as f32 * 0.5, "f[{}]", i);
        assert_eq!(s[i], (i * 2) as i16, "s[{}]", i);
    }
    drop(case);
    Ok(())
}
