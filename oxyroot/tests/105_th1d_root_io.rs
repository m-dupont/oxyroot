//! Bidirectional differential tests for `TH1D` I/O against CERN ROOT.
//!
//! Each test creates a unique temporary directory under
//! `/tmp/rust/th1d_root_io/<pid>-<test_name>` and removes it before returning.

use anyhow::{Context, Result};
use oxyroot::{RootFile, TH1D, WriterTree};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SUITE_DIR: &str = "/tmp/rust/th1d_root_io";

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Result<Self> {
        let dir = PathBuf::from(SUITE_DIR).join(format!("{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_root_macro(dir: &Path, macro_name: &str, body: &str) -> Result<(String, String)> {
    let macro_path = dir.join(macro_name);
    fs::write(&macro_path, body).with_context(|| format!("write {}", macro_path.display()))?;

    let out = Command::new("root")
        .args(["-l", "-b", "-q", macro_name])
        .current_dir(dir)
        .output()
        .with_context(|| format!("run root -l -b -q {}", macro_name))?;

    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();

    assert!(
        out.status.success(),
        "root macro {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        macro_name,
        out.status.code(),
        stdout,
        stderr
    );
    assert!(
        !stderr.contains("Error in <") && !stderr.contains("Warning in <TStreamer"),
        "root macro {} emitted diagnostics on stderr:\n{}",
        macro_name,
        stderr
    );

    Ok((stdout, stderr))
}

fn assert_approx(actual: f64, expected: f64, tol: f64, ctx: &str) {
    assert!(
        (actual - expected).abs() <= tol,
        "{ctx}: expected {expected}, got {actual} (diff {})",
        (actual - expected).abs()
    );
}

#[test]
fn root_to_oxyroot_uniform() -> Result<()> {
    let guard = TempDirGuard::new("r2o_uniform")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   TH1D h("h_unif", "Uniform Title;X axis [GeV];Events", 5, -2.5, 2.5);
   h.Fill(-3.0); // underflow
   h.Fill(-2.0);
   h.Fill(-1.0);
   h.Fill(-1.0);
   h.Fill(0.1);
   h.Fill(1.2);
   h.Fill(2.4);
   h.Fill(5.0);  // overflow
   h.Write();
   f.Close();
   printf("STAT entries=%.17g mean=%.17g stddev=%.17g integral=%.17g\n",
          h.GetEntries(), h.GetMean(), h.GetStdDev(), h.Integral());
   gSystem->Exit(0);
}
"#;
    let (stdout, _) = run_root_macro(guard.path(), "gen.C", macro_body)?;
    let stat_line = stdout
        .lines()
        .find(|l| l.starts_with("STAT "))
        .context("missing STAT line")?;

    let mut f = RootFile::open(guard.path().join("in.root"))?;
    let h = f.get_th1d("h_unif")?;
    assert_eq!(h.name(), "h_unif");
    assert_eq!(h.title(), "Uniform Title");
    assert_eq!(h.xaxis().title(), "X axis [GeV]");
    assert_eq!(h.yaxis().title(), "Events");
    assert_eq!(h.nbins(), 5);
    assert_eq!(h.underflow(), 1.0);
    assert_eq!(h.values(), &[1.0, 2.0, 1.0, 1.0, 1.0]);
    assert_eq!(h.overflow(), 1.0);
    assert_eq!(h.entries(), 8.0);
    assert_eq!(h.edges(), vec![-2.5, -1.5, -0.5, 0.5, 1.5, 2.5]);

    let parts: Vec<&str> = stat_line.split_whitespace().collect();
    let root_mean: f64 = parts[2].strip_prefix("mean=").unwrap().parse()?;
    let root_stddev: f64 = parts[3].strip_prefix("stddev=").unwrap().parse()?;
    let root_integral: f64 = parts[4].strip_prefix("integral=").unwrap().parse()?;
    assert_approx(h.mean(), root_mean, 1e-12, "mean");
    assert_approx(h.std_dev(), root_stddev, 1e-12, "std_dev");
    assert_approx(h.integral(), root_integral, 1e-12, "integral");
    Ok(())
}

#[test]
fn root_to_oxyroot_variable_bins() -> Result<()> {
    let guard = TempDirGuard::new("r2o_variable")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   Double_t edges[5] = {0.0, 0.5, 2.0, 5.0, 10.0};
   TH1D h("h_var", "Variable Bins", 4, edges);
   h.Fill(0.2);
   h.Fill(1.0);
   h.Fill(1.5);
   h.Fill(3.0);
   h.Fill(8.0);
   h.Write();
   f.Close();
   printf("INTW=%.17g\n", h.Integral("width"));
   gSystem->Exit(0);
}
"#;
    let (stdout, _) = run_root_macro(guard.path(), "gen.C", macro_body)?;
    let intw: f64 = stdout
        .lines()
        .find_map(|l| l.strip_prefix("INTW="))
        .context("missing INTW")?
        .parse()?;

    let mut f = RootFile::open(guard.path().join("in.root"))?;
    let h: TH1D = f.get("h_var")?;
    assert!(h.xaxis().is_variable());
    assert_eq!(h.edges(), vec![0.0, 0.5, 2.0, 5.0, 10.0]);
    assert_eq!(h.values(), &[1.0, 2.0, 1.0, 1.0]);
    assert_approx(h.xaxis().bin_width(1), 1.5, 1e-12, "bin_width");
    assert_approx(h.integral_with_width(), intw, 1e-12, "integral_with_width");
    Ok(())
}

#[test]
fn root_to_oxyroot_weighted_sumw2() -> Result<()> {
    let guard = TempDirGuard::new("r2o_sumw2")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   TH1D h("h_w", "Weighted", 3, 0.0, 3.0);
   h.Sumw2();
   h.Fill(0.5, 2.0);
   h.Fill(0.5, 3.5);
   h.Fill(1.5, 0.25);
   h.Fill(2.5, 4.0);
   h.Write();
   f.Close();
   printf("ERR %.17g %.17g %.17g\n", h.GetBinError(1), h.GetBinError(2), h.GetBinError(3));
   gSystem->Exit(0);
}
"#;
    let (stdout, _) = run_root_macro(guard.path(), "gen.C", macro_body)?;
    let err_line = stdout
        .lines()
        .find(|l| l.starts_with("ERR "))
        .context("missing ERR line")?;
    let errs: Vec<f64> = err_line
        .split_whitespace()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();

    let mut f = RootFile::open(guard.path().join("in.root"))?;
    let h = f.get_th1d("h_w")?;
    assert!(h.has_sumw2());
    assert_eq!(h.values(), &[5.5, 0.25, 4.0]);
    for (i, &e) in errs.iter().enumerate() {
        assert_approx(h.bin_error(i), e, 1e-12, "bin_error");
    }
    assert_approx(h.tsumw(), 9.75, 1e-12, "tsumw");
    assert_approx(h.tsumw2(), 4.0 + 12.25 + 0.0625 + 16.0, 1e-12, "tsumw2");
    Ok(())
}

#[test]
fn root_to_oxyroot_labeled() -> Result<()> {
    let guard = TempDirGuard::new("r2o_labeled")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   TH1D h("h_lab", "Labeled", 3, 0.0, 3.0);
   h.GetXaxis()->SetBinLabel(1, "muon");
   h.GetXaxis()->SetBinLabel(2, "electron");
   h.GetXaxis()->SetBinLabel(3, "pion");
   h.Fill("muon", 2.0);
   h.Fill("pion", 5.0);
   h.Write();
   f.Close();
}
"#;
    run_root_macro(guard.path(), "gen.C", macro_body)?;

    let mut f = RootFile::open(guard.path().join("in.root"))?;
    let h = f.get_th1d("h_lab")?;
    assert_eq!(h.values(), &[2.0, 0.0, 5.0]);
    assert_eq!(
        h.xaxis().labels(),
        Some(
            &[
                "muon".to_string(),
                "electron".to_string(),
                "pion".to_string()
            ][..]
        )
    );
    assert_eq!(h.xaxis().bin_label(0), Some("muon"));
    assert_eq!(h.xaxis().bin_label(1), Some("electron"));
    assert_eq!(h.xaxis().bin_label(2), Some("pion"));
    Ok(())
}

#[test]
fn root_to_oxyroot_fitted_with_tf1() -> Result<()> {
    let guard = TempDirGuard::new("r2o_fitted")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   TH1D h("h_fit", "Fitted Gaussian", 20, -4.0, 4.0);
   h.FillRandom("gaus", 2000);
   h.Fit("gaus", "Q");
   h.Write();
   f.Close();
   printf("STAT entries=%.17g mean=%.17g integral=%.17g b10=%.17g\n",
          h.GetEntries(), h.GetMean(), h.Integral(), h.GetBinContent(10));
   gSystem->Exit(0);
}
"#;
    let (stdout, _) = run_root_macro(guard.path(), "gen.C", macro_body)?;
    let line = stdout
        .lines()
        .find(|l| l.starts_with("STAT "))
        .context("missing STAT line")?;
    let parts: Vec<&str> = line.split_whitespace().collect();
    let root_entries: f64 = parts[1].strip_prefix("entries=").unwrap().parse()?;
    let root_mean: f64 = parts[2].strip_prefix("mean=").unwrap().parse()?;
    let root_integral: f64 = parts[3].strip_prefix("integral=").unwrap().parse()?;
    let root_b10: f64 = parts[4].strip_prefix("b10=").unwrap().parse()?;

    let mut f = RootFile::open(guard.path().join("in.root"))?;
    let h = f.get_th1d("h_fit")?;
    assert_eq!(h.nbins(), 20);
    assert_approx(h.entries(), root_entries, 1e-12, "entries");
    assert_approx(h.mean(), root_mean, 1e-12, "mean");
    assert_approx(h.integral(), root_integral, 1e-12, "integral");
    assert_approx(h.bin_content(9), root_b10, 1e-12, "bin 9");
    Ok(())
}

#[test]
fn root_to_oxyroot_mixed_hist_and_tree() -> Result<()> {
    let guard = TempDirGuard::new("r2o_mixed")?;
    let macro_body = r#"{
   TFile f("in.root", "RECREATE");
   TH1D h("h_mix", "Mix", 2, 0.0, 2.0);
   h.Fill(0.5);
   h.Write();
   TTree t("t_mix", "Tree");
   Int_t x = 42;
   t.Branch("x", &x, "x/I");
   t.Fill();
   t.Write();
   f.Close();
}
"#;
    run_root_macro(guard.path(), "gen.C", macro_body)?;

    let mut f = RootFile::open(guard.path().join("in.root"))?;
    let h = f.get_th1d("h_mix")?;
    assert_eq!(h.values(), &[1.0, 0.0]);
    let t = f.get_tree("t_mix")?;
    let xs: Vec<i32> = t
        .branch("x")
        .unwrap()
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(xs, vec![42]);

    let err = f.get_th1d("t_mix").unwrap_err();
    assert!(
        matches!(
            err,
            oxyroot::Error::KeyClassMismatch {
                ref key_class,
                ref obj_class,
                ..
            } if key_class == "TTree" && obj_class == "TH1D"
        ),
        "expected KeyClassMismatch, got {err:?}"
    );
    Ok(())
}

#[test]
fn oxyroot_to_root_uniform() -> Result<()> {
    let guard = TempDirGuard::new("o2r_uniform")?;
    let path = guard.path().join("out.root");

    let mut h = TH1D::new("h_out", "Oxyroot Uniform", 4, -2.0, 2.0);
    h.xaxis_mut().set_title("x [mm]");
    h.yaxis_mut().set_title("N");
    h.fill(-3.0);
    h.fill(-1.5);
    h.fill(-0.5);
    h.fill(0.5);
    h.fill(0.5);
    h.fill(1.5);
    h.fill(4.0);

    {
        let mut f = RootFile::create(&path)?;
        h.write(&mut f)?;
        f.close()?;
    }

    let verify = format!(
        r#"{{
   TFile *f = TFile::Open("out.root", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);
   auto *h = dynamic_cast<TH1D*>(f->Get("h_out"));
   if (!h) gSystem->Exit(2);
   if (h->GetNbinsX() != 4) gSystem->Exit(3);
   if (strcmp(h->GetTitle(), "Oxyroot Uniform") != 0) gSystem->Exit(4);
   if (strcmp(h->GetXaxis()->GetTitle(), "x [mm]") != 0) gSystem->Exit(5);
   if (strcmp(h->GetYaxis()->GetTitle(), "N") != 0) gSystem->Exit(6);
   double exp[6] = {{1.0, 1.0, 1.0, 2.0, 1.0, 1.0}};
   for (int i = 0; i <= 5; ++i) {{
      if (TMath::Abs(h->GetBinContent(i) - exp[i]) > 1e-12) gSystem->Exit(10 + i);
   }}
   if (TMath::Abs(h->GetEntries() - 7.0) > 1e-12) gSystem->Exit(20);
   if (TMath::Abs(h->GetMean() - ({mean:.17e})) > 1e-12) gSystem->Exit(21);
   if (TMath::Abs(h->GetStdDev() - ({stddev:.17e})) > 1e-12) gSystem->Exit(22);
   if (TMath::Abs(h->Integral() - 5.0) > 1e-12) gSystem->Exit(23);
   f->Close();
}}
"#,
        mean = h.mean(),
        stddev = h.std_dev()
    );
    run_root_macro(guard.path(), "verify.C", &verify)?;
    Ok(())
}

#[test]
fn oxyroot_to_root_variable_bins() -> Result<()> {
    let guard = TempDirGuard::new("o2r_variable")?;
    let path = guard.path().join("out.root");

    let mut h = TH1D::new_variable("h_var", "Variable", &[0.0, 1.0, 3.0, 6.0]);
    h.fill(0.5);
    h.fill(2.0);
    h.fill(2.5);
    h.fill(4.5);

    {
        let mut f = RootFile::create(&path)?;
        f.put("h_var", &h)?;
        f.close()?;
    }

    let verify = r#"{
   TFile *f = TFile::Open("out.root", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);
   auto *h = dynamic_cast<TH1D*>(f->Get("h_var"));
   if (!h) gSystem->Exit(2);
   if (h->GetNbinsX() != 3) gSystem->Exit(3);
   double edges[4] = {0.0, 1.0, 3.0, 6.0};
   for (int i = 1; i <= 3; ++i) {
      if (TMath::Abs(h->GetXaxis()->GetBinLowEdge(i) - edges[i-1]) > 1e-12) gSystem->Exit(10 + i);
      if (TMath::Abs(h->GetXaxis()->GetBinUpEdge(i) - edges[i]) > 1e-12) gSystem->Exit(20 + i);
   }
   if (TMath::Abs(h->GetBinContent(1) - 1.0) > 1e-12) gSystem->Exit(30);
   if (TMath::Abs(h->GetBinContent(2) - 2.0) > 1e-12) gSystem->Exit(31);
   if (TMath::Abs(h->GetBinContent(3) - 1.0) > 1e-12) gSystem->Exit(32);
   if (TMath::Abs(h->Integral("width") - 8.0) > 1e-12) gSystem->Exit(33);
   f->Close();
}
"#;
    run_root_macro(guard.path(), "verify.C", verify)?;
    Ok(())
}

#[test]
fn oxyroot_to_root_weighted_sumw2() -> Result<()> {
    let guard = TempDirGuard::new("o2r_sumw2")?;
    let path = guard.path().join("out.root");

    let mut h = TH1D::new("h_w", "Weighted", 3, 0.0, 3.0);
    h.fill_weight(0.5, 2.0);
    h.fill_weight(0.5, 3.0);
    h.fill_weight(1.5, 0.5);
    h.fill_weight(2.5, 4.0);

    {
        let mut f = RootFile::create(&path)?;
        h.write(&mut f)?;
        f.close()?;
    }

    let verify = format!(
        r#"{{
   TFile *f = TFile::Open("out.root", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);
   auto *h = dynamic_cast<TH1D*>(f->Get("h_w"));
   if (!h) gSystem->Exit(2);
   if (h->GetSumw2N() != 5) gSystem->Exit(3);
   if (TMath::Abs(h->GetBinContent(1) - 5.0) > 1e-12) gSystem->Exit(4);
   if (TMath::Abs(h->GetBinError(1) - ({e0:.17e})) > 1e-12) gSystem->Exit(5);
   if (TMath::Abs(h->GetBinError(2) - ({e1:.17e})) > 1e-12) gSystem->Exit(6);
   if (TMath::Abs(h->GetBinError(3) - ({e2:.17e})) > 1e-12) gSystem->Exit(7);
   f->Close();
}}
"#,
        e0 = h.bin_error(0),
        e1 = h.bin_error(1),
        e2 = h.bin_error(2),
    );
    run_root_macro(guard.path(), "verify.C", &verify)?;
    Ok(())
}

#[test]
fn oxyroot_to_root_labeled() -> Result<()> {
    let guard = TempDirGuard::new("o2r_labeled")?;
    let path = guard.path().join("out.root");

    let mut h = TH1D::new("h_lab", "Labeled", 3, 0.0, 3.0);
    h.xaxis_mut().set_labels(["catA", "catB", "catC"]);
    h.set_bin_content(0, 10.0);
    h.set_bin_content(2, 20.0);

    {
        let mut f = RootFile::create(&path)?;
        h.write(&mut f)?;
        f.close()?;
    }

    let verify = r#"{
   TFile *f = TFile::Open("out.root", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);
   auto *h = dynamic_cast<TH1D*>(f->Get("h_lab"));
   if (!h) gSystem->Exit(2);
   if (strcmp(h->GetXaxis()->GetBinLabel(1), "catA") != 0) gSystem->Exit(3);
   if (strcmp(h->GetXaxis()->GetBinLabel(2), "catB") != 0) gSystem->Exit(4);
   if (strcmp(h->GetXaxis()->GetBinLabel(3), "catC") != 0) gSystem->Exit(5);
   if (TMath::Abs(h->GetBinContent(1) - 10.0) > 1e-12) gSystem->Exit(6);
   if (TMath::Abs(h->GetBinContent(3) - 20.0) > 1e-12) gSystem->Exit(7);
   f->Close();
}
"#;
    run_root_macro(guard.path(), "verify.C", verify)?;
    Ok(())
}

#[test]
fn oxyroot_to_root_compression_matrix() -> Result<()> {
    let guard = TempDirGuard::new("o2r_comp")?;
    for comp in [
        oxyroot::Compression::None,
        oxyroot::Compression::Zlib(1),
        oxyroot::Compression::Lz4(4),
        oxyroot::Compression::Zstd(5),
        oxyroot::Compression::Lzma(7),
    ] {
        let code = comp.to_root_code()?;
        let fname = format!("comp_{code}.root");
        let path = guard.path().join(&fname);
        let mut h = TH1D::new("hc", "Compressed", 8, 0.0, 8.0);
        for i in 0..8 {
            h.fill_weight(i as f64 + 0.5, (i + 1) as f64 * 1.25);
        }

        {
            let mut f = RootFile::create_with_compression(&path, comp)?;
            h.write(&mut f)?;
            f.close()?;
        }

        {
            let mut f = RootFile::open(&path)?;
            assert_eq!(f.compression(), Some(comp), "oxyroot header comp={comp}");
            let got = f.get_th1d("hc")?;
            assert_eq!(got.values(), h.values(), "oxyroot readback comp={comp}");
        }

        let verify = format!(
            r#"{{
   TFile *f = TFile::Open("{fname}", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);
   auto *h = dynamic_cast<TH1D*>(f->Get("hc"));
   if (!h) gSystem->Exit(2);
   for (int i = 1; i <= 8; ++i) {{
      double exp = i * 1.25;
      if (TMath::Abs(h->GetBinContent(i) - exp) > 1e-12) gSystem->Exit(10 + i);
   }}
   f->Close();
}}
"#
        );
        run_root_macro(guard.path(), &format!("verify_{code}.C"), &verify)?;
    }

    // Also verify writing a TH1D and a WriterTree into the same RootFile.
    let mixed_path = guard.path().join("mixed.root");
    {
        let mut f = RootFile::create(&mixed_path)?;
        let mut h = TH1D::new("hmix", "Mixed", 2, 0.0, 2.0);
        h.fill(0.5);
        h.write(&mut f)?;

        let mut tree = WriterTree::new("tmix");
        tree.new_branch("v", 0..3i32);
        tree.write(&mut f)?;
        f.close()?;
    }
    let verify_mixed = r#"{
   TFile *f = TFile::Open("mixed.root", "READ");
   if (!f || f->IsZombie()) gSystem->Exit(1);
   auto *h = dynamic_cast<TH1D*>(f->Get("hmix"));
   auto *t = dynamic_cast<TTree*>(f->Get("tmix"));
   if (!h || !t) gSystem->Exit(2);
   if (TMath::Abs(h->GetBinContent(1) - 1.0) > 1e-12) gSystem->Exit(3);
   if (t->GetEntries() != 3) gSystem->Exit(4);
   f->Close();
}
"#;
    run_root_macro(guard.path(), "verify_mixed.C", verify_mixed)?;
    Ok(())
}
