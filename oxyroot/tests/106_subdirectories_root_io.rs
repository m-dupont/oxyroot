//! Differential tests for `TDirectoryFile` subdirectories (`ROOT 6.40.06` <-> `oxyroot`).
//!
//! Exercises nested subdirectory reading and writing across `TH1D` histograms,
//! `TTree`s, empty directories, explicit cycles (`;1`), and compression.

use anyhow::{Context, Result, anyhow};
use oxyroot::{Compression, RootFile, TH1D, WriterTree};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDirGuard {
    dir: PathBuf,
}

impl TempDirGuard {
    fn new(name: &str) -> Result<Self> {
        let dir = PathBuf::from(format!("/tmp/rust/subdirs_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn run_root_macro(dir: &Path, macro_name: &str, body: &str) -> Result<()> {
    let macro_path = dir.join(macro_name);
    fs::write(&macro_path, body)?;
    let out = Command::new("root")
        .current_dir(dir)
        .args(["-l", "-b", "-q", macro_name])
        .output()
        .with_context(|| format!("failed to invoke `root` for {}", macro_path.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(anyhow!(
            "root macro {macro_name} failed (status {:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
            out.status.code()
        ));
    }
    Ok(())
}

#[test]
fn root_to_oxyroot_subdirectories_hist_tree_and_empty() -> Result<()> {
    let guard = TempDirGuard::new("r2o")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   TDirectory *da = f.mkdir("a");
   TDirectory *db = da->mkdir("b");
   f.mkdir("empty_dir");

   db->cd();
   TH1D h1("h1", "Nested hist;x;y", 4, 0.0, 4.0);
   h1.Fill(0.5);
   h1.Fill(2.5, 3.0);
   h1.Write();
   h1.Fill(3.5, 2.0);
   h1.Write();

   da->cd();
   TTree t1("t1", "Nested tree");
   Int_t v = 0;
   t1.Branch("v", &v, "v/I");
   for (Int_t i = 0; i < 5; ++i) {
      v = i * 10;
      t1.Fill();
   }
   t1.Write();
   f.Close();
}
"#;
    run_root_macro(guard.path(), "gen.C", macro_body)?;

    let mut f = RootFile::open(guard.path().join("in.root"))?;

    // Empty subdirectory
    assert_eq!(f.dir("empty_dir")?.keys().len(), 0);

    // Directory handle navigation
    {
        let mut da = f.dir("a")?;
        let db = da.dir("b")?;
        let names = db.keys_name();
        assert!(names.contains(&"h1"));
    }

    // Latest cycle vs explicit ;1
    let h_latest = f.get_th1d("a/b/h1")?;
    assert_eq!(h_latest.values(), &[1.0, 0.0, 3.0, 2.0]);
    let h_cycle1 = f.get_th1d("a/b/h1;1")?;
    assert_eq!(h_cycle1.values(), &[1.0, 0.0, 3.0, 0.0]);

    // TTree inside subdirectory
    let tree = f.get_tree("a/t1")?;
    let vals: Vec<i32> = tree
        .branch("v")
        .unwrap()
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals, vec![0, 10, 20, 30, 40]);

    Ok(())
}

#[test]
fn oxyroot_to_root_subdirectories_hist_tree_and_compression() -> Result<()> {
    let guard = TempDirGuard::new("o2r")?;
    let out_path = guard.path().join("out.root");

    {
        let mut f = RootFile::create_with_compression(&out_path, Compression::Zstd(5))?;

        f.mkdir("empty_dir")?;

        let mut h1 = TH1D::new("h1", "Path hist;x;y", 3, 0.0, 3.0);
        h1.fill(0.5);
        h1.fill_weight(2.5, 2.5);
        f.put("a/b/h1", &h1)?;

        let mut h2 = TH1D::new("h2", "Dir hist", 2, 0.0, 2.0);
        h2.fill(1.5);
        {
            let mut db = f.dir("a/b")?;
            db.put("h2", &h2)?;
        }

        let mut t1 = WriterTree::new("t1");
        t1.new_branch("idx", 0..4_i32);
        {
            let mut da = f.dir("a")?;
            t1.write_in(&mut da)?;
        }

        let mut t2 = WriterTree::new("tmp_name");
        t2.new_branch("val", vec![1.5_f64, 2.5, 3.5]);
        t2.write_at(&mut f, "c/d/t2")?;

        f.finish()?;
    }

    // Verify oxyroot readback
    {
        let mut f = RootFile::open(&out_path)?;
        assert_eq!(f.compression(), Some(Compression::Zstd(5)));
        assert_eq!(f.dir("empty_dir")?.keys().len(), 0);
        assert_eq!(f.get_th1d("a/b/h1")?.values(), &[1.0, 0.0, 2.5]);
        assert_eq!(f.get_th1d("a/b/h2")?.values(), &[0.0, 1.0]);

        let t1 = f.get_tree("a/t1")?;
        assert_eq!(
            t1.branch("idx")
                .unwrap()
                .as_iter::<i32>()?
                .collect::<oxyroot::Result<Vec<_>>>()?,
            vec![0, 1, 2, 3]
        );
        let t2 = f.get_tree("c/d/t2")?;
        assert_eq!(
            t2.branch("val")
                .unwrap()
                .as_iter::<f64>()?
                .collect::<oxyroot::Result<Vec<_>>>()?,
            vec![1.5, 2.5, 3.5]
        );
    }

    // Verify ROOT 6.40.06 reads every subdirectory, TH1D, and TTree identically
    let verify_body = r#"{
   TFile *f = TFile::Open("out.root", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);

   auto *empty = f->GetDirectory("empty_dir");
   if (!empty || empty->GetNkeys() != 0) gSystem->Exit(2);

   auto *h1 = dynamic_cast<TH1D*>(f->Get("a/b/h1"));
   if (!h1) gSystem->Exit(3);
   if (TMath::Abs(h1->GetBinContent(1) - 1.0) > 1e-12) gSystem->Exit(4);
   if (TMath::Abs(h1->GetBinContent(3) - 2.5) > 1e-12) gSystem->Exit(5);

   auto *h2 = dynamic_cast<TH1D*>(f->Get("a/b/h2"));
   if (!h2) gSystem->Exit(6);
   if (TMath::Abs(h2->GetBinContent(2) - 1.0) > 1e-12) gSystem->Exit(7);

   auto *t1 = dynamic_cast<TTree*>(f->Get("a/t1"));
   if (!t1 || t1->GetEntries() != 4) gSystem->Exit(8);
   Int_t idx = -1;
   t1->SetBranchAddress("idx", &idx);
   for (Long64_t i = 0; i < 4; ++i) {
      t1->GetEntry(i);
      if (idx != i) gSystem->Exit(9);
   }

   auto *t2 = dynamic_cast<TTree*>(f->Get("c/d/t2"));
   if (!t2 || t2->GetEntries() != 3) gSystem->Exit(10);
   Double_t val = 0.0;
   t2->SetBranchAddress("val", &val);
   Double_t exp_vals[3] = {1.5, 2.5, 3.5};
   for (Long64_t i = 0; i < 3; ++i) {
      t2->GetEntry(i);
      if (TMath::Abs(val - exp_vals[i]) > 1e-12) gSystem->Exit(11);
   }

   f->Close();
}
"#;
    run_root_macro(guard.path(), "verify.C", verify_body)?;
    Ok(())
}
