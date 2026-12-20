// Derive-macro write tests — vecprims lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use crate::diff_write::common::{run_verify_macro, verify_footer, verify_prelude};
use anyhow::{Context, Result};
use oxyroot::Marshaler;
use std::fs;

// -----------------------------------------------------------------------
// Lot 5b3: custom structs with 1D `Vec<T>` members — one unsplit
// (`splitlevel = 0`) `TBranchElement` branch whose variable-length
// `std::vector<T>` members are written through the ROOT 6.40.06
// `TStreamerSTL` framing (`WBuffer::write_stl_vec_*`), verified
// entry-by-entry by ROOT under both 6.32.24 and 6.40.06 with zero
// warnings/errors.
//
// The on-file `TStreamerInfo` checksum must equal the checksum ROOT
// computes for the same C++ class (`TClass::GetCheckSum`), proving the
// generated `TStreamerSTL` element metadata (fType = 300,
// fTypeName = "vector<T>" with the canonical ROOT element spelling,
// fCtype per element type) and the branch framing agree with ROOT's own
// schema. The expected C++ types mirror the ROOT reference probe
// (`std::vector` over `signed char`, `unsigned char`, `short`,
// `unsigned short`, `int`, `unsigned int`, `long`, `unsigned long`,
// `float`, `double`, `bool`): on the linux x86_64 platform ROOT maps
// Rust's `i64`/`u64` members to `long`/`unsigned long` (ctype 4/14),
// NOT to `Long64_t`/`ULong64_t` (ctype 16/17, only used for explicit
// `long long` members).
// -----------------------------------------------------------------------

/// Struct with one `std::vector<T>` member per supported element type
/// (Lot 5b3 acceptance criterion 1: every primitive + String), written
/// as one unsplit `TBranchElement` branch. Field types mirror the ROOT
/// probe layout so the on-file `TStreamerSTL` metadata (element
/// spelling, ctype, size) is byte-comparable with ROOT's own.
#[derive(Marshaler)]
#[oxyroot(class_name = "VecPrims")]
struct VecPrims {
    id: i32,
    v_i8: Vec<i8>,
    v_u8: Vec<u8>,
    v_i16: Vec<i16>,
    v_u16: Vec<u16>,
    v_i32: Vec<i32>,
    v_u32: Vec<u32>,
    v_i64: Vec<i64>,
    v_u64: Vec<u64>,
    v_f32: Vec<f32>,
    v_f64: Vec<f64>,
    v_bool: Vec<bool>,
}

/// Expected value of every `VecPrims` field for entry `i`.
///
/// The element count cycles 0..4 so every entry exercises a different
/// (including the empty) vector length, and each element type gets a
/// distinct, exactly-comparable value pattern. The float elements are
/// exactly representable in binary (`0.25 * k`), so the ROOT macro can
/// compare them with an exact equality.
fn vecprims_value(i: i32) -> VecPrims {
    let n = (i % 5) as usize;
    VecPrims {
        id: i * 13 - 7,
        v_i8: (0..n).map(|j| (i as i64 * 7 + j as i64) as i8).collect(),
        v_u8: (0..n).map(|j| (i as i64 * 7 + j as i64) as u8).collect(),
        v_i16: (0..n).map(|j| (i * 13 + j as i32) as i16).collect(),
        v_u16: (0..n).map(|j| (i * 13 + j as i32) as u16).collect(),
        v_i32: (0..n).map(|j| i * 31 + j as i32).collect(),
        v_u32: (0..n).map(|j| (i as u64 * 31 + j as u64) as u32).collect(),
        v_i64: (0..n).map(|j| i as i64 * 1000003 + j as i64).collect(),
        v_u64: (0..n).map(|j| (i as u64) * 1000003 + j as u64).collect(),
        v_f32: (0..n).map(|j| (i as f32 + j as f32) * 0.25).collect(),
        v_f64: (0..n).map(|j| (i as f64 + j as f64) * 0.25).collect(),
        v_bool: (0..n).map(|j| (i + j as i32) % 2 == 0).collect(),
    }
}

/// C++ struct definition emitted inside the verify macro, matching
/// [`VecPrims`] field-for-field (same order, same types). cling
/// pre-includes `<vector>`, so `std::vector` is available.
const VECPRIMS_CPP: &str = r#"struct VecPrims {
   Int_t id;
   std::vector<signed char> v_i8;
   std::vector<unsigned char> v_u8;
   std::vector<short> v_i16;
   std::vector<unsigned short> v_u16;
   std::vector<int> v_i32;
   std::vector<unsigned int> v_u32;
   std::vector<long> v_i64;
   std::vector<unsigned long> v_u64;
   std::vector<float> v_f32;
   std::vector<double> v_f64;
   std::vector<bool> v_bool;
};
"#;
/// C++ snippet verifying every `VecPrims` field of every entry against
/// the expected values computed in C++ from the entry index (the mirror
/// of [`vecprims_value`]). Fails the macro with `gSystem->Exit(1)` on the
/// first mismatch, a failed `GetEntry` or a null branch address.
fn verify_vecprims_entries_snippet() -> String {
    r#"
   VecPrims *v = 0;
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
  Int_t n = (Int_t)i % 5;
  if (v->id != (Int_t)i * 13 - 7) {
     printf("VERIFY: data[%lld].id = %d != %d\n", (Long64_t)i, v->id, (Int_t)i * 13 - 7);
     gSystem->Exit(1);
     return;
  }
  if ((Int_t)v->v_i8.size() != n || (Int_t)v->v_u8.size() != n ||
      (Int_t)v->v_i16.size() != n || (Int_t)v->v_u16.size() != n ||
      (Int_t)v->v_i32.size() != n || (Int_t)v->v_u32.size() != n ||
      (Int_t)v->v_i64.size() != n || (Int_t)v->v_u64.size() != n ||
      (Int_t)v->v_f32.size() != n || (Int_t)v->v_f64.size() != n ||
      (Int_t)v->v_bool.size() != n) {
     printf("VERIFY: data[%lld] vector sizes do not match expected %d\n", (Long64_t)i, n);
     gSystem->Exit(1);
     return;
  }
  for (Int_t j = 0; j < n; j++) {
     if (v->v_i8[j] != (signed char)((Long64_t)i * 7 + j)) {
        printf("VERIFY: data[%lld].v_i8[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_u8[j] != (unsigned char)((Long64_t)i * 7 + j)) {
        printf("VERIFY: data[%lld].v_u8[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_i16[j] != (short)(i * 13 + j)) {
        printf("VERIFY: data[%lld].v_i16[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_u16[j] != (unsigned short)(i * 13 + j)) {
        printf("VERIFY: data[%lld].v_u16[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_i32[j] != i * 31 + j) {
        printf("VERIFY: data[%lld].v_i32[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_u32[j] != (unsigned int)((unsigned long long)i * 31 + j)) {
        printf("VERIFY: data[%lld].v_u32[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_i64[j] != (Long64_t)i * 1000003 + j) {
        printf("VERIFY: data[%lld].v_i64[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_u64[j] != (ULong64_t)i * 1000003 + j) {
        printf("VERIFY: data[%lld].v_u64[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_f32[j] != ((Float_t)i + (Float_t)j) * 0.25) {
        printf("VERIFY: data[%lld].v_f32[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if (v->v_f64[j] != ((Double_t)i + (Double_t)j) * 0.25) {
        printf("VERIFY: data[%lld].v_f64[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
     if ((Bool_t)v->v_bool[j] != (Bool_t)((i + j) % 2 == 0)) {
        printf("VERIFY: data[%lld].v_bool[%d] mismatch\n", (Long64_t)i, j);
        gSystem->Exit(1);
        return;
     }
  }
   }
"#
    .to_string()
}
/// C++ snippet asserting the on-file `TStreamerInfo` record of the
/// `data` branch exists and carries the same checksum ROOT computes for
/// the emulated class (`TClass::GetCheckSum()`), proving the generated
/// `TStreamerSTL` element metadata agrees with ROOT's own schema for the
/// class name. Fails the macro with `gSystem->Exit(1)` on any mismatch.
fn verify_checksum_parity_snippet(class_name: &str) -> String {
    format!(
        r#"
   {{
  TClass *cls = TClass::GetClass("{CLASS}");
  if (!cls) {{
     printf("VERIFY: no TClass {CLASS}\n");
     gSystem->Exit(1);
     return;
  }}
  TBranch *b = tree->GetBranch("data");
  TBranchElement *be = (TBranchElement*)b;
  TVirtualStreamerInfo *info = be->GetInfo();
  if (!info) {{
     printf("VERIFY: branch data has no streamer info\n");
     gSystem->Exit(1);
     return;
  }}
  if (info->GetCheckSum() != cls->GetCheckSum()) {{
     printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
            info->GetCheckSum(), cls->GetCheckSum());
     gSystem->Exit(1);
     return;
  }}
  if (strcmp(info->GetName(), "{CLASS}") != 0) {{
     printf("VERIFY: on-file streamer info name '%s' != {CLASS}\n", info->GetName());
     gSystem->Exit(1);
     return;
  }}
   }}
"#,
        CLASS = class_name,
    )
}

/// C++ snippet asserting the `data` branch was written across more than
/// one basket (only appended when the test forces a small basket size).
/// Fails the macro with `gSystem->Exit(1)` otherwise.
fn verify_multi_basket_snippet(struct_name: &str) -> String {
    format!(
        r#"
   {{
  TBranch *b = tree->GetBranch("data");
  {STRUCT} *vv = 0;
  tree->SetBranchAddress("data", &vv);
  for (Long64_t i = 0; i < tree->GetEntries(); i++) tree->GetEntry(i);
  Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
  if (nb <= 1) {{
     printf("VERIFY: data has %d baskets, expected > 1\n", nb);
     gSystem->Exit(1);
     return;
  }}
   }}
"#,
        STRUCT = struct_name,
    )
}
/// Write a `VecPrims` struct branch (one unsplit `TBranchElement` with
/// eleven variable-length `std::vector<T>` members), verify every entry
/// in `oxyroot` and in a ROOT macro, and assert the on-file
/// `TStreamerInfo` checksum equals the checksum ROOT computes for
/// `VecPrims`.
///
/// Shared body of [`write_custom_struct_with_vec_primitives`] and
/// [`write_custom_struct_with_vec_multibasket`]; `basket_size` is `None`
/// for the tree default (single basket) or `Some(256)` to force many
/// baskets across the variable-length entries.
fn write_vecprims_case(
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
            tree.new_branch_with_split("data", (0..n_entries).map(vecprims_value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact entry count and exact per-entry
    // values. The struct is written as raw members (no per-entry
    // header), so the branch is read back through `get_basket` with a
    // manual decode: the `id` member is a bare big-endian scalar and each
    // `v_*` member is decoded with its `read_stl_vec_*` mirror (the exact
    // counterpart of what `Marshaler::marshal` wrote).
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<VecPrims> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| VecPrims {
            id: r.read_i32().unwrap(),
            v_i8: r.read_stl_vec_i8().unwrap(),
            v_u8: r.read_stl_vec_u8().unwrap(),
            v_i16: r.read_stl_vec_i16().unwrap(),
            v_u16: r.read_stl_vec_u16().unwrap(),
            v_i32: r.read_stl_vec_i32().unwrap(),
            v_u32: r.read_stl_vec_u32().unwrap(),
            v_i64: r.read_stl_vec_i64().unwrap(),
            v_u64: r.read_stl_vec_u64().unwrap(),
            v_f32: r.read_stl_vec_f32().unwrap(),
            v_f64: r.read_stl_vec_f64().unwrap(),
            v_bool: r.read_stl_vec_bool().unwrap(),
        })
        .collect();
    assert_eq!(vals.len(), n_entries as usize, "value count");
    for (i, got) in vals.iter().enumerate() {
        let e = vecprims_value(i as i32);
        assert_eq!(got.id, e.id, "data[{}].id", i);
        assert_eq!(got.v_i8, e.v_i8, "data[{}].v_i8", i);
        assert_eq!(got.v_u8, e.v_u8, "data[{}].v_u8", i);
        assert_eq!(got.v_i16, e.v_i16, "data[{}].v_i16", i);
        assert_eq!(got.v_u16, e.v_u16, "data[{}].v_u16", i);
        assert_eq!(got.v_i32, e.v_i32, "data[{}].v_i32", i);
        assert_eq!(got.v_u32, e.v_u32, "data[{}].v_u32", i);
        assert_eq!(got.v_i64, e.v_i64, "data[{}].v_i64", i);
        assert_eq!(got.v_u64, e.v_u64, "data[{}].v_u64", i);
        assert_eq!(got.v_f32, e.v_f32, "data[{}].v_f32", i);
        assert_eq!(got.v_f64, e.v_f64, "data[{}].v_f64", i);
        assert_eq!(got.v_bool, e.v_bool, "data[{}].v_bool", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification of every field of every entry, plus the
    // on-file streamer-info checksum parity.
    //
    // As in `write_mydata_case`, the struct definition must be the first
    // statement inside the bare `{` block opened by `verify_prelude`
    // (cling segfaults on a top-level struct definition followed by a
    // bare block).
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.insert_str(2, VECPRIMS_CPP);
    m.push_str(&verify_vecprims_entries_snippet());
    m.push_str(&verify_checksum_parity_snippet("VecPrims"));
    if expect_baskets {
        m.push_str(&verify_multi_basket_snippet("VecPrims"));
    }
    m.push_str(verify_footer());
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// Custom struct with one `std::vector<T>` member per supported primitive
/// element type (`i8` through `u64`, `f32`, `f64`, `bool`), written as one
/// unsplit `TBranchElement` branch (single basket, tree-default basket
/// size): element counts cycle 0..4 (including empty vectors), every entry
/// is read back exactly by ROOT, and the on-file `TStreamerInfo` checksum
/// must equal `TClass::GetCheckSum()`.
#[test]
fn write_custom_struct_with_vec_primitives() -> Result<()> {
    write_vecprims_case("write_custom_struct_with_vec_primitives", 40, None, false)
}
/// Struct with a `std::vector<std::string>` member (Lot 5b3: variable
/// -length string elements), written as one unsplit `TBranchElement`
/// branch.
#[derive(Marshaler)]
#[oxyroot(class_name = "VecStrings")]
struct VecStrings {
    id: i32,
    v_str: Vec<String>,
}

/// The string elements cycled through by the string-vector tests,
/// covering every length class ROOT frames differently: empty string
/// (single length byte 0), short ASCII (single length byte), multi-byte
/// UTF-8, and >254 bytes (the `0xFF` escape + 4-byte BE length path).
fn vecstrings_element(i: i32, j: usize) -> String {
    match (i + j as i32) % 5 {
        0 => String::new(),
        1 => "hi".to_string(),
        2 => "h\u{e9}llo \u{1f680}".to_string(),
        3 => "x".repeat(300),
        _ => format!("s{}-{}", i, j),
    }
}

/// Expected value of `VecStrings` entry `i`: the vector length cycles
/// 0..4 (including the empty vector), with one string per length class.
fn vecstrings_value(i: i32) -> VecStrings {
    let n = (i % 5) as usize;
    VecStrings {
        id: i * 13 - 7,
        v_str: (0..n).map(|j| vecstrings_element(i, j)).collect(),
    }
}

/// C++ struct definition emitted inside the verify macro, matching
/// [`VecStrings`] field-for-field. cling pre-includes `<string>`, so
/// `std::string` is available without an explicit include.
const VECSTRINGS_CPP: &str = r#"struct VecStrings {
   Int_t id;
   std::vector<std::string> v_str;
};
"#;

/// Write a `VecStrings` struct branch (one unsplit `TBranchElement` with
/// a variable-length `std::vector<std::string>` member), verify every
/// entry in `oxyroot` and in a ROOT macro, and assert the on-file
/// `TStreamerInfo` checksum equals the checksum ROOT computes for
/// `VecStrings`.
///
/// Shared body of [`write_custom_struct_with_vec_string`] and
/// [`write_custom_struct_with_vec_string_multibasket`]; `basket_size` is
/// `None` for the tree default (single basket) or `Some(256)` to force
/// many baskets across the variable-length entries.
fn write_vecstrings_case(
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
            tree.new_branch_with_split("data", (0..n_entries).map(vecstrings_value), 0)
                .context("split 0 branch")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact entry count and exact per-entry
    // values. The `v_str` member is decoded with `read_stl_vec_string`
    // (the exact counterpart of what `Marshaler::marshal` wrote).
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<VecStrings> = tree
        .branch("data")
        .context("no branch data")?
        .get_basket(|r| VecStrings {
            id: r.read_i32().unwrap(),
            v_str: r.read_stl_vec_string().unwrap(),
        })
        .collect();
    assert_eq!(vals.len(), n_entries as usize, "value count");
    for (i, got) in vals.iter().enumerate() {
        let e = vecstrings_value(i as i32);
        assert_eq!(got.id, e.id, "data[{}].id", i);
        assert_eq!(got.v_str, e.v_str, "data[{}].v_str", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification of every field of every entry, plus the
    // on-file streamer-info checksum parity.
    //
    // As in `write_mydata_case`, the struct definition must be the first
    // statement inside the bare `{` block opened by `verify_prelude`
    // (cling segfaults on a top-level struct definition followed by a
    // bare block).
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.insert_str(2, VECSTRINGS_CPP);
    m.push_str(
        r#"
   VecStrings *v = 0;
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
  Int_t n = (Int_t)i % 5;
  if (v->id != (Int_t)i * 13 - 7) {
     printf("VERIFY: data[%lld].id = %d != %d\n", (Long64_t)i, v->id, (Int_t)i * 13 - 7);
     gSystem->Exit(1);
     return;
  }
  if ((Int_t)v->v_str.size() != n) {
     printf("VERIFY: data[%lld].v_str size %d != %d\n", (Long64_t)i, (Int_t)v->v_str.size(), n);
     gSystem->Exit(1);
     return;
  }
  for (Int_t j = 0; j < n; j++) {
     std::string el;
     switch ((Int_t)((Int_t)i + j) % 5) {
        case 0: el = ""; break;
        case 1: el = "hi"; break;
        case 2: el = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
        case 3: el = std::string(300, 'x'); break;
        default: {
           char buf[64];
           snprintf(buf, sizeof(buf), "s%d-%d", (Int_t)i, j);
           el = buf;
        }
     }
     if (v->v_str[j] != el) {
        printf("VERIFY: data[%lld].v_str[%d] = '%s' (len %d) != '%s' (len %d)\n",
               (Long64_t)i, j, v->v_str[j].c_str(), (Int_t)v->v_str[j].size(),
               el.c_str(), (Int_t)el.size());
        gSystem->Exit(1);
        return;
     }
  }
   }
"#,
    );
    m.push_str(&verify_checksum_parity_snippet("VecStrings"));
    if expect_baskets {
        m.push_str(&verify_multi_basket_snippet("VecStrings"));
    }
    m.push_str(verify_footer());
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// Custom struct with a `std::vector<std::string>` member written as one
/// unsplit `TBranchElement` branch (single basket, tree-default basket
/// size): empty / ASCII / multi-byte UTF-8 / >254-byte string elements
/// across 40 entries, read back exactly by ROOT with the on-file checksum
/// parity asserted.
#[test]
fn write_custom_struct_with_vec_string() -> Result<()> {
    write_vecstrings_case("write_custom_struct_with_vec_string", 40, None, false)
}

/// Same struct with a small (256-byte) basket size forcing the variable-
/// length string-vector entries across many baskets, exercising the
/// multi-basket `TBranchElement` / entry-offset path with variable-size
/// string elements. ROOT must confirm `> 1` basket.
#[test]
fn write_custom_struct_with_vec_string_multibasket() -> Result<()> {
    write_vecstrings_case(
        "write_custom_struct_with_vec_string_multibasket",
        600,
        Some(256),
        true,
    )
} // -----------------------------------------------------------------------
// Lot 5b3 (criterion 3): multi-basket custom struct with variable-length
// vector members — 600 entries of [`VecPrims`] (each 11 `std::vector`
// members whose element count cycles 0..4) on a 256-byte basket, forcing
// many baskets. Every entry is verified exactly by ROOT and the basket
// count must exceed 1.
// -----------------------------------------------------------------------

/// Multi-basket custom struct write with vector members: 600 entries of
/// [`VecPrims`] on a 256-byte basket, exercising the multi-basket
/// `TBranchElement` / entry-offset path with variable-size vector
/// members. ROOT must confirm `> 1` basket.
#[test]
fn write_custom_struct_with_vec_multibasket() -> Result<()> {
    write_vecprims_case(
        "write_custom_struct_with_vec_multibasket",
        600,
        Some(256),
        true,
    )
}
