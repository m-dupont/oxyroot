// Derive-macro write tests — mixed lot (pure code motion out of the
// inline `mod derive_write` of `oxyroot/tests/104_root_diff_write.rs`).
//
// The shared harness is imported from `crate::diff_write::common`.

use crate::diff_write::common::CaseDir;
use crate::diff_write::common::{run_verify_macro, verify_footer, verify_prelude};
use anyhow::{Context, Result};
use oxyroot::{WriteToTree, WriterTree};
use std::fs;

const N: i32 = 40;

/// Mixed-field struct driven through the `WriteToTree` derive macro. Only
/// numeric fields are used: the derive delegates each field to that field
/// type's `WriteToTree`/`Marshaler` impl, and `String`/`bool` fields inside
/// a derived struct are not part of the verified write matrix here.
#[derive(Debug, PartialEq, WriteToTree)]
struct Mixed {
    a: i32,
    b: i16,
    c: f64,
    d: Vec<i32>,
}

fn mixed(i: i32) -> Mixed {
    Mixed {
        a: i * 13,
        b: (i % 1000) as i16,
        c: (i * 7) as f64 * 0.25,
        d: (0..(i % 4) + 1).map(|j| i * 3 + j).collect(),
    }
}

#[test]
fn write_derive_struct_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_derive_struct_verified_by_root")?;
    let path = {
        let path = case.join("o.root");
        {
            let mut file = oxyroot::RootFile::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            file.set_compression(oxyroot::Compression::None)?;
            let mut tree = WriterTree::new("mytree");
            Mixed::to_branch_tree((0..N).map(mixed), &mut tree, None)
                .context("Mixed::to_branch_tree")?;
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: exact branch names and exact values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), N as i64, "entry count");

    // The derive creates one branch per field, named after the field.
    let names: Vec<String> = tree.branches().map(|b| b.name().to_string()).collect();
    assert_eq!(
        names,
        vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "d".to_string()
        ],
        "derive must create one branch per field, named after the field"
    );

    let a: Vec<i32> = tree
        .branch("a")
        .context("no branch a")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let b: Vec<i16> = tree
        .branch("b")
        .context("no branch b")?
        .as_iter::<i16>()?
        .collect::<oxyroot::Result<_>>()?;
    let c: Vec<f64> = tree
        .branch("c")
        .context("no branch c")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let d: Vec<Vec<i32>> = tree
        .branch("d")
        .context("no branch d")?
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<_>>()?;

    for i in 0..N {
        let m = mixed(i);
        assert_eq!(a[i as usize], m.a, "a[{}]", i);
        assert_eq!(b[i as usize], m.b, "b[{}]", i);
        assert_eq!(c[i as usize], m.c, "c[{}]", i);
        assert_eq!(d[i as usize], m.d, "d[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every field of every entry.
    let mut m = verify_prelude("o.root", N as i64);
    m.push_str(
        r#"   Int_t a = 0;
   Short_t b = 0;
   Double_t c = 0;
   std::vector<int> *d = 0;
   tree->SetBranchAddress("a", &a);
   tree->SetBranchAddress("b", &b);
   tree->SetBranchAddress("c", &c);
   tree->SetBranchAddress("d", &d);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
  if (tree->GetEntry(i) <= 0) {
     printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  if (a != (Int_t)i * 13) {
     printf("VERIFY: a[%lld] = %d != %d\n", (Long64_t)i, a, (Int_t)i * 13);
     gSystem->Exit(1);
     return;
  }
  if (b != (Short_t)((Int_t)i % 1000)) {
     printf("VERIFY: b[%lld] = %d != %d\n", (Long64_t)i, b, (Short_t)((Int_t)i % 1000));
     gSystem->Exit(1);
     return;
  }
  if (TMath::Abs(c - ((Double_t)i * 7) * 0.25) > 1e-12) {
     printf("VERIFY: c[%lld] = %g != %g\n", (Long64_t)i, c, ((Double_t)i * 7) * 0.25);
     gSystem->Exit(1);
     return;
  }
  if (!d) {
     printf("VERIFY: d[%lld] is null\n", (Long64_t)i);
     gSystem->Exit(1);
     return;
  }
  Int_t nd = (Int_t)(i % 4) + 1;
  if ((Int_t)d->size() != nd) {
     printf("VERIFY: d[%lld] size %d != %d\n", (Long64_t)i, (Int_t)d->size(), nd);
     gSystem->Exit(1);
     return;
  }
  for (Int_t j = 0; j < nd; j++) {
     Int_t e = (Int_t)i * 3 + j;
     if ((*d)[j] != e) {
        printf("VERIFY: d[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*d)[j], e);
        gSystem->Exit(1);
        return;
     }
  }
   }
"#,
    );
    m.push_str(verify_footer());
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}
