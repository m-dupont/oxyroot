use super::common::*;
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;
// Step 2.2: cardinality & multi-basket edge cases
// ---------------------------------------------------------------------------

/// One tree per cardinality: 0 entries, 1 entry and 2000 entries with a tiny
/// `basketsize` (256 bytes) so each branch is split over many baskets.
fn cardinality_macro(n_entries: i32, basketsize: i32) -> String {
    let template = r#"{{
   Int_t v_i;
   Double_t v_d;

   TFile *hfile = TFile::Open("o.root","RECREATE","", 0);
   TTree *tree = new TTree("T","cardinality");
   // The basket size must be set through the branch *before* any Fill, so pass
   // it as the `basketSize` argument of TBranch::Branch (TTree.h).
   tree->Branch("v_i",&v_i,"v_i/I", BSIZE);
   tree->Branch("v_d",&v_d,"v_d/D", BSIZE);

   for (int i = 0; i < NENT; ++i) {{
      v_i = IEXPR;
      v_d = DEXPR;
      tree->Fill();
   }}
   tree->Write();
   delete hfile;
}}
"#;
    template
        .replace("NENT", &n_entries.to_string())
        .replace("BSIZE", &basketsize.to_string())
        .replace("IEXPR", "i*13")
        .replace("DEXPR", "(i*7)*0.25")
}

/// Assert entry count and exact per-entry values of a cardinality tree.
fn assert_cardinality_values(dir: &Path, n_entries: i32) -> Result<()> {
    let tree = open_tree(dir, "o.root", "T")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");

    let ints: Vec<i32> = tree
        .branch("v_i")
        .context("no branch v_i")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(ints.len(), n_entries as usize, "v_i entry count");
    for (i, v) in ints.iter().enumerate() {
        assert_eq!(*v, expect_i(i as i32, 0), "v_i[{}]", i);
    }

    let dbls: Vec<f64> = tree
        .branch("v_d")
        .context("no branch v_d")?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(dbls.len(), n_entries as usize, "v_d entry count");
    for (i, v) in dbls.iter().enumerate() {
        assert_eq!(*v, expect_d(i as i32, 0), "v_d[{}]", i);
    }
    Ok(())
}

/// Cardinality helper: generate and read back in `dir`, asserting exact values.
///
/// The caller owns the directory (and its cleanup through [`CaseDir`]) and can
/// inspect the file afterwards.
fn cardinality_in(dir: &Path, n_entries: i32, basketsize: i32) -> Result<()> {
    fs::write(dir.join("gen.C"), cardinality_macro(n_entries, basketsize))?;
    run_macro(dir, "gen.C", "o.root")?;
    assert_cardinality_values(dir, n_entries)
}

#[test]
fn read_zero_entries() -> Result<()> {
    let case = CaseDir::new("read_zero_entries")?;
    cardinality_in(&case, 0, 256)?;
    drop(case);
    Ok(())
}

#[test]
fn read_one_entry() -> Result<()> {
    let case = CaseDir::new("read_one_entry")?;
    cardinality_in(&case, 1, 256)?;
    drop(case);
    Ok(())
}

/// 2000 entries with a 256-byte basket size forces many baskets per branch
/// (the default ROOT basket size is 32 KiB).
#[test]
fn read_multibasket_2000_entries() -> Result<()> {
    let case = CaseDir::new("read_multibasket_2000_entries")?;
    let dir = case.to_path_buf();
    cardinality_in(&dir, 2000, 256)?;

    // Assert the file really was split over multiple baskets, otherwise the
    // test would silently degrade into the trivial single-basket case. ROOT is
    // the authority on basket count (`TBranch::GetBasket` / `GetEntries`), so
    // ask it in a macro and require more than one basket for `v_i`.
    fs::write(
        dir.join("baskets.C"),
        r#"{
   TFile *f = TFile::Open("o.root");
   TTree *t = (TTree*)f->Get("T");
   TBranch *b = t->GetBranch("v_i");
   // TBranch::GetWriteBasket() is the number of the last basket written,
   // i.e. (basket count - 1). TBranch.h:238.
   printf("NBASKETS %d\n", b->GetWriteBasket());
   f->Close();
}
"#,
    )?;
    let out = Command::new("root")
        .args(["-l", "-b", "-q", "baskets.C"])
        .current_dir(&dir)
        .output()
        .context("run root baskets.C")?;
    assert!(
        out.status.success(),
        "baskets.C failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let n = stdout
        .lines()
        .find_map(|l| l.strip_prefix("NBASKETS "))
        .and_then(|v| v.trim().parse::<i32>().ok())
        .with_context(|| format!("could not parse basket count from {:?}", stdout))?;
    assert!(n > 1, "expected multiple v_i baskets, got {}", n);
    drop(case);
    Ok(())
} // ---------------------------------------------------------------------------
