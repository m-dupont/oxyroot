//! Differential tests against real Geant4 (`G4AnalysisManager` / `g4tools`).
//!
//! Marked `#[ignore = "requires Geant4"]` because Geant4 is not installed in
//! standard Rust/ROOT CI containers. Executed explicitly in the Geant4 CI job
//! (`carlomt/geant4:11.5.0`) via:
//! `cargo test -p oxyroot --all-features --test 107_geant4_io -- --ignored`

use anyhow::{anyhow, Context, Result};
use oxyroot::RootFile;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDirGuard {
    dir: PathBuf,
}

impl TempDirGuard {
    fn new(name: &str) -> Result<Self> {
        let dir = PathBuf::from(format!("/tmp/rust/geant4_{}_{}", name, std::process::id()));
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

fn find_geant4_config() -> PathBuf {
    if let Ok(output) = Command::new("which").arg("geant4-config").output() {
        if output.status.success() {
            let p = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
    }
    PathBuf::from("/opt/geant4/bin/geant4-config")
}

fn query_geant4_config(config_bin: &Path, arg: &str) -> Result<String> {
    let out = Command::new(config_bin)
        .arg(arg)
        .output()
        .with_context(|| format!("failed to invoke `{}` with {arg}", config_bin.display()))?;
    if !out.status.success() {
        return Err(anyhow!(
            "`{} {arg}` failed (status {:?}): {}",
            config_bin.display(),
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run_geant4_program(dir: &Path, name: &str, cpp_source: &str) -> Result<()> {
    let config_bin = find_geant4_config();
    let cflags = query_geant4_config(&config_bin, "--cflags")?;
    let libs = query_geant4_config(&config_bin, "--libs")?;
    let prefix = query_geant4_config(&config_bin, "--prefix")?;

    let src_path = dir.join(format!("{name}.cc"));
    let bin_path = dir.join(name);
    fs::write(&src_path, cpp_source)?;

    let mut compile_cmd = Command::new("g++");
    compile_cmd.arg("-std=c++17");
    for flag in cflags.split_whitespace() {
        compile_cmd.arg(flag);
    }
    compile_cmd.arg(&src_path);
    for flag in libs.split_whitespace() {
        compile_cmd.arg(flag);
    }
    compile_cmd.arg(format!("-Wl,-rpath,{prefix}/lib"));
    compile_cmd.arg(format!("-Wl,-rpath,{prefix}/lib64"));
    compile_cmd.arg("-o").arg(&bin_path);

    let compile_out = compile_cmd
        .output()
        .with_context(|| format!("failed to invoke g++ for {name}"))?;
    if !compile_out.status.success() {
        return Err(anyhow!(
            "g++ compilation failed for {name} (status {:?})\nstdout:\n{}\nstderr:\n{}",
            compile_out.status.code(),
            String::from_utf8_lossy(&compile_out.stdout),
            String::from_utf8_lossy(&compile_out.stderr)
        ));
    }

    let mut ld_paths = format!("{prefix}/lib:{prefix}/lib64");
    if let Ok(existing) = std::env::var("LD_LIBRARY_PATH") {
        if !existing.is_empty() {
            ld_paths.push(':');
            ld_paths.push_str(&existing);
        }
    }

    let run_out = Command::new(&bin_path)
        .current_dir(dir)
        .env("LD_LIBRARY_PATH", ld_paths)
        .output()
        .with_context(|| format!("failed to execute {}", bin_path.display()))?;
    if !run_out.status.success() {
        return Err(anyhow!(
            "Geant4 binary {name} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            run_out.status.code(),
            String::from_utf8_lossy(&run_out.stdout),
            String::from_utf8_lossy(&run_out.stderr)
        ));
    }
    Ok(())
}

#[test]
#[ignore = "requires Geant4"]
fn geant4_column_wise_ntuple_single_and_multi_basket() -> Result<()> {
    let guard = TempDirGuard::new("col_wise")?;
    let cpp = r#"
#include "G4AnalysisManager.hh"
#include <string>
#include <vector>

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);
    man->SetBasketSize(256);

    std::vector<int> vi_small;
    std::vector<double> vd_small;
    std::vector<std::string> vs_small;

    const G4int nt_small = man->CreateNtuple("nt_small", "Small col-wise");
    man->CreateNtupleIColumn(nt_small, "i");
    man->CreateNtupleFColumn(nt_small, "f");
    man->CreateNtupleDColumn(nt_small, "d");
    man->CreateNtupleSColumn(nt_small, "s");
    man->CreateNtupleIColumn(nt_small, "vi", vi_small);
    man->CreateNtupleDColumn(nt_small, "vd", vd_small);
    man->CreateNtupleSColumn(nt_small, "vs", vs_small);
    man->FinishNtuple(nt_small);

    std::vector<int> vi_multi;
    std::vector<double> vd_multi;
    std::vector<std::string> vs_multi;

    const G4int nt_multi = man->CreateNtuple("nt_multi", "Multi-basket col-wise");
    man->CreateNtupleIColumn(nt_multi, "i");
    man->CreateNtupleFColumn(nt_multi, "f");
    man->CreateNtupleDColumn(nt_multi, "d");
    man->CreateNtupleSColumn(nt_multi, "s");
    man->CreateNtupleIColumn(nt_multi, "vi", vi_multi);
    man->CreateNtupleDColumn(nt_multi, "vd", vd_multi);
    man->CreateNtupleSColumn(nt_multi, "vs", vs_multi);
    man->FinishNtuple(nt_multi);

    if (!man->OpenFile("col_wise.root")) return 1;

    for (int k = 0; k < 5; ++k) {
        man->FillNtupleIColumn(nt_small, 0, k * 10);
        man->FillNtupleFColumn(nt_small, 1, static_cast<float>(k) + 0.25f);
        man->FillNtupleDColumn(nt_small, 2, static_cast<double>(k) * 1.5);
        man->FillNtupleSColumn(nt_small, 3, "small_" + std::to_string(k));
        vi_small = {k, k + 1};
        vd_small = {static_cast<double>(k), static_cast<double>(k) + 0.5};
        vs_small = {"a" + std::to_string(k), "b" + std::to_string(k)};
        man->AddNtupleRow(nt_small);
    }

    for (int k = 0; k < 120; ++k) {
        man->FillNtupleIColumn(nt_multi, 0, k);
        man->FillNtupleFColumn(nt_multi, 1, static_cast<float>(k) * 0.5f);
        man->FillNtupleDColumn(nt_multi, 2, static_cast<double>(k) * 2.25);
        man->FillNtupleSColumn(nt_multi, 3, "row_" + std::to_string(k));
        vi_multi.clear();
        vd_multi.clear();
        vs_multi.clear();
        for (int j = 0; j < (k % 4); ++j) {
            vi_multi.push_back(k * 10 + j);
            vd_multi.push_back(static_cast<double>(k) + 0.1 * j);
            vs_multi.push_back("e" + std::to_string(j));
        }
        man->AddNtupleRow(nt_multi);
    }

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
"#;
    run_geant4_program(guard.path(), "gen_col_wise", cpp)?;

    let mut file = RootFile::open(guard.path().join("col_wise.root"))?;

    // Single embedded basket ntuple
    {
        let tree = file.get_tree("nt_small")?;
        assert_eq!(tree.entries(), 5);
        let vi: Vec<i32> = tree.branch("i").unwrap().as_iter()?.collect();
        let vf: Vec<f32> = tree.branch("f").unwrap().as_iter()?.collect();
        let vd: Vec<f64> = tree.branch("d").unwrap().as_iter()?.collect();
        let vs: Vec<String> = tree.branch("s").unwrap().as_iter()?.collect();
        let vvi: Vec<Vec<i32>> = tree.branch("vi").unwrap().as_iter()?.collect();
        let vvd: Vec<Vec<f64>> = tree.branch("vd").unwrap().as_iter()?.collect();
        let vvs: Vec<String> = tree.branch("vs").unwrap().as_iter()?.collect();

        assert_eq!(vi, vec![0, 10, 20, 30, 40]);
        assert_eq!(vf, vec![0.25, 1.25, 2.25, 3.25, 4.25]);
        assert_eq!(vd, vec![0.0, 1.5, 3.0, 4.5, 6.0]);
        assert_eq!(
            vs,
            vec!["small_0", "small_1", "small_2", "small_3", "small_4"]
        );
        assert_eq!(
            vvi,
            vec![vec![0, 1], vec![1, 2], vec![2, 3], vec![3, 4], vec![4, 5]]
        );
        assert_eq!(
            vvd,
            vec![
                vec![0.0, 0.5],
                vec![1.0, 1.5],
                vec![2.0, 2.5],
                vec![3.0, 3.5],
                vec![4.0, 4.5]
            ]
        );
        assert_eq!(vvs, vec!["a0\nb0", "a1\nb1", "a2\nb2", "a3\nb3", "a4\nb4"]);
    }

    // Multi-basket column-wise ntuple: verify exact ordering across all columns
    {
        let tree = file.get_tree("nt_multi")?;
        assert_eq!(tree.entries(), 120);
        let vi: Vec<i32> = tree.branch("i").unwrap().as_iter()?.collect();
        let vf: Vec<f32> = tree.branch("f").unwrap().as_iter()?.collect();
        let vd: Vec<f64> = tree.branch("d").unwrap().as_iter()?.collect();
        let vs: Vec<String> = tree.branch("s").unwrap().as_iter()?.collect();
        let vvi: Vec<Vec<i32>> = tree.branch("vi").unwrap().as_iter()?.collect();
        let vvd: Vec<Vec<f64>> = tree.branch("vd").unwrap().as_iter()?.collect();
        let vvs: Vec<String> = tree.branch("vs").unwrap().as_iter()?.collect();

        assert_eq!(vi.len(), 120);
        for k in 0..120 {
            let expected_len = k % 4;
            assert_eq!(vi[k], k as i32, "i mismatch at row {k}");
            assert_eq!(vf[k], (k as f32) * 0.5, "f mismatch at row {k}");
            assert_eq!(vd[k], (k as f64) * 2.25, "d mismatch at row {k}");
            assert_eq!(vs[k], format!("row_{k}"), "s mismatch at row {k}");

            let exp_vi: Vec<i32> = (0..expected_len).map(|j| (k * 10 + j) as i32).collect();
            let exp_vd: Vec<f64> = (0..expected_len)
                .map(|j| (k as f64) + 0.1 * (j as f64))
                .collect();
            let exp_vs: String = (0..expected_len)
                .map(|j| format!("e{j}"))
                .collect::<Vec<_>>()
                .join("\n");

            assert_eq!(vvi[k], exp_vi, "vi mismatch at row {k}");
            assert_eq!(vvd[k], exp_vd, "vd mismatch at row {k}");
            assert_eq!(vvs[k], exp_vs, "vs mismatch at row {k}");
        }
    }

    Ok(())
}

#[test]
#[ignore = "requires Geant4"]
fn geant4_th1d_uniform_and_variable_bins() -> Result<()> {
    let guard = TempDirGuard::new("th1d")?;
    let cpp = r#"
#include "G4AnalysisManager.hh"
#include <vector>

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);

    const G4int h_unif = man->CreateH1("h_unif", "Uniform spectrum", 4, 0.0, 4.0);
    man->SetH1XAxisTitle(h_unif, "Energy [MeV]");
    man->SetH1YAxisTitle(h_unif, "Counts");

    const G4int h_var = man->CreateH1("h_var", "Variable bins", std::vector<G4double>{0.0, 1.0, 3.0, 7.0});

    if (!man->OpenFile("histos.root")) return 1;

    man->FillH1(h_unif, -1.0, 1.0); // underflow
    man->FillH1(h_unif, 0.5, 1.0);
    man->FillH1(h_unif, 1.5, 2.5);
    man->FillH1(h_unif, 3.5, 1.5);
    man->FillH1(h_unif, 5.0, 2.0); // overflow

    man->FillH1(h_var, 0.5, 2.0);
    man->FillH1(h_var, 2.0, 3.0);
    man->FillH1(h_var, 5.0, 1.5);

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
"#;
    run_geant4_program(guard.path(), "gen_th1d", cpp)?;

    let mut file = RootFile::open(guard.path().join("histos.root"))?;

    let h_unif = file.get_th1d("h_unif")?;
    assert_eq!(h_unif.nbins(), 4);
    assert_eq!(h_unif.edges(), vec![0.0, 1.0, 2.0, 3.0, 4.0]);
    assert_eq!(h_unif.values(), &[1.0, 2.5, 0.0, 1.5]);
    assert_eq!(h_unif.underflow(), 1.0);
    assert_eq!(h_unif.overflow(), 2.0);
    assert!(h_unif.has_sumw2());
    assert_eq!(h_unif.sumw2(), Some(&[1.0, 6.25, 0.0, 2.25][..]));
    assert_eq!(h_unif.entries(), 5.0);
    assert_eq!(h_unif.xaxis().title(), "Energy [MeV]");
    assert_eq!(h_unif.yaxis().title(), "Counts");
    let exp_mean = (0.5 * 1.0 + 1.5 * 2.5 + 3.5 * 1.5) / 5.0;
    let exp_var = (0.5 * 0.5 * 1.0 + 1.5 * 1.5 * 2.5 + 3.5 * 3.5 * 1.5) / 5.0 - exp_mean * exp_mean;
    assert!((h_unif.mean() - exp_mean).abs() < 1e-12);
    assert!((h_unif.std_dev() - exp_var.sqrt()).abs() < 1e-12);

    let h_var = file.get_th1d("h_var")?;
    assert_eq!(h_var.nbins(), 3);
    assert_eq!(h_var.edges(), vec![0.0, 1.0, 3.0, 7.0]);
    assert_eq!(h_var.values(), &[2.0, 3.0, 1.5]);
    assert!(h_var.has_sumw2());
    assert_eq!(h_var.sumw2(), Some(&[4.0, 9.0, 2.25][..]));
    assert_eq!(h_var.entries(), 3.0);

    Ok(())
}

#[test]
#[ignore = "requires Geant4"]
fn geant4_subdirectories_histos_and_ntuples() -> Result<()> {
    let guard = TempDirGuard::new("subdirs")?;
    let cpp = r#"
#include "G4AnalysisManager.hh"

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);
    man->SetHistoDirectoryName("histos");
    man->SetNtupleDirectoryName("ntuples");

    const G4int h_sub = man->CreateH1("h_sub", "Subdir histo", 3, 0.0, 3.0);

    const G4int nt_sub = man->CreateNtuple("nt_sub", "Subdir ntuple");
    man->CreateNtupleIColumn(nt_sub, "i");
    man->CreateNtupleDColumn(nt_sub, "d");
    man->FinishNtuple(nt_sub);

    if (!man->OpenFile("subdirs.root")) return 1;

    man->FillH1(h_sub, 0.5);
    man->FillH1(h_sub, 2.5, 2.0);

    for (int k = 0; k < 6; ++k) {
        man->FillNtupleIColumn(nt_sub, 0, k * 3);
        man->FillNtupleDColumn(nt_sub, 1, static_cast<double>(k) * 0.5);
        man->AddNtupleRow(nt_sub);
    }

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
"#;
    run_geant4_program(guard.path(), "gen_subdirs", cpp)?;

    let mut file = RootFile::open(guard.path().join("subdirs.root"))?;

    {
        let histos_dir = file.dir("histos")?;
        assert!(histos_dir.keys_name().contains(&"h_sub"));
        let ntuples_dir = file.dir("ntuples")?;
        assert!(ntuples_dir.keys_name().contains(&"nt_sub"));
    }

    let h = file.get_th1d("histos/h_sub")?;
    assert_eq!(h.nbins(), 3);
    assert_eq!(h.values(), &[1.0, 0.0, 2.0]);
    assert_eq!(h.entries(), 2.0);

    let tree = file.get_tree("ntuples/nt_sub")?;
    assert_eq!(tree.entries(), 6);
    let vi: Vec<i32> = tree.branch("i").unwrap().as_iter()?.collect();
    let vd: Vec<f64> = tree.branch("d").unwrap().as_iter()?.collect();
    assert_eq!(vi, vec![0, 3, 6, 9, 12, 15]);
    assert_eq!(vd, vec![0.0, 0.5, 1.0, 1.5, 2.0, 2.5]);

    Ok(())
}

#[test]
#[ignore = "requires Geant4"]
fn geant4_row_wise_ntuple_multi_basket() -> Result<()> {
    let guard = TempDirGuard::new("row_wise")?;
    let cpp = r#"
#include "G4AnalysisManager.hh"
#include <string>
#include <vector>

int main() {
    auto* man = G4AnalysisManager::Instance();
    man->SetDefaultFileType("root");
    man->SetCompressionLevel(1);
    man->SetNtupleRowWise(true);
    man->SetBasketSize(256);

    std::vector<int> vi;
    std::vector<double> vd;

    const G4int nt = man->CreateNtuple("rw_nt", "Row-wise ntuple");
    man->CreateNtupleIColumn(nt, "i");
    man->CreateNtupleFColumn(nt, "f");
    man->CreateNtupleDColumn(nt, "d");
    man->CreateNtupleSColumn(nt, "s");
    man->CreateNtupleIColumn(nt, "vi", vi);
    man->CreateNtupleDColumn(nt, "vd", vd);
    man->FinishNtuple(nt);

    if (!man->OpenFile("row_wise.root")) return 1;

    for (int row = 0; row < 80; ++row) {
        man->FillNtupleIColumn(nt, 0, row * 2);
        man->FillNtupleFColumn(nt, 1, static_cast<float>(row) * 0.25f);
        man->FillNtupleDColumn(nt, 2, static_cast<double>(row) * 1.5);

        std::string s;
        if (row == 0) {
            s = "";
        } else if (row == 5) {
            s = std::string(260, 'z');
        } else {
            s = "row_" + std::to_string(row);
        }
        man->FillNtupleSColumn(nt, 3, s);

        vi.clear();
        for (int j = 0; j < (row % 5); ++j) {
            vi.push_back(row * 100 + j);
        }
        vd.clear();
        for (int j = 0; j < ((row + 2) % 4); ++j) {
            vd.push_back(static_cast<double>(row) + 0.1 * j);
        }

        man->AddNtupleRow(nt);
    }

    if (!man->Write()) return 2;
    if (!man->CloseFile()) return 3;
    return 0;
}
"#;
    run_geant4_program(guard.path(), "gen_row_wise", cpp)?;

    let mut file = RootFile::open(guard.path().join("row_wise.root"))?;
    let tree = file.get_tree("rw_nt")?;
    assert_eq!(tree.entries(), 80);

    let i_vals: Vec<i32> = tree.branch("i").unwrap().as_iter()?.collect();
    let f_vals: Vec<f32> = tree.branch("f").unwrap().as_iter()?.collect();
    let d_vals: Vec<f64> = tree.branch("d").unwrap().as_iter()?.collect();
    let s_vals: Vec<String> = tree.branch("s").unwrap().as_iter()?.collect();
    let vi_counts: Vec<i32> = tree.branch("vi_count").unwrap().as_iter()?.collect();
    let vi_vals: Vec<oxyroot::Slice<i32>> = tree.branch("vi").unwrap().as_iter()?.collect();
    let vd_counts: Vec<i32> = tree.branch("vd_count").unwrap().as_iter()?.collect();
    let vd_vals: Vec<oxyroot::Slice<f64>> = tree.branch("vd").unwrap().as_iter()?.collect();

    assert_eq!(i_vals.len(), 80);
    assert_eq!(f_vals.len(), 80);
    assert_eq!(d_vals.len(), 80);
    assert_eq!(s_vals.len(), 80);
    assert_eq!(vi_counts.len(), 80);
    assert_eq!(vi_vals.len(), 80);
    assert_eq!(vd_counts.len(), 80);
    assert_eq!(vd_vals.len(), 80);

    for row in 0..80 {
        assert_eq!(i_vals[row], (row as i32) * 2);
        assert!((f_vals[row] - (row as f32) * 0.25).abs() < 1e-6);
        assert!((d_vals[row] - (row as f64) * 1.5).abs() < 1e-12);

        let expected_s = if row == 0 {
            String::new()
        } else if row == 5 {
            "z".repeat(260)
        } else {
            format!("row_{row}")
        };
        assert_eq!(s_vals[row], expected_s);

        let expected_vi: Vec<i32> = (0..(row % 5)).map(|j| (row * 100 + j) as i32).collect();
        assert_eq!(vi_counts[row] as usize, expected_vi.len());
        assert_eq!(vi_vals[row].inner(), expected_vi.as_slice());

        let expected_vd: Vec<f64> = (0..((row + 2) % 4))
            .map(|j| (row as f64) + 0.1 * (j as f64))
            .collect();
        assert_eq!(vd_counts[row] as usize, expected_vd.len());
        assert_eq!(vd_vals[row].inner().len(), expected_vd.len());
        for (actual, exp) in vd_vals[row].inner().iter().zip(expected_vd.iter()) {
            assert!((actual - exp).abs() < 1e-12);
        }
    }

    #[cfg(feature = "derive")]
    {
        #[derive(oxyroot::ReadFromTree)]
        struct Row {
            i: i32,
            f: f32,
            d: f64,
            s: String,
            vi: oxyroot::Slice<i32>,
            vd: oxyroot::Slice<f64>,
        }

        let rows: Vec<Row> = <Row as oxyroot::ReadFromTree>::from_tree(&tree)?.collect();
        assert_eq!(rows.len(), 80);
        for (idx, r) in rows.iter().enumerate() {
            assert_eq!(r.i, i_vals[idx]);
            assert!((r.f - f_vals[idx]).abs() < 1e-6);
            assert!((r.d - d_vals[idx]).abs() < 1e-12);
            assert_eq!(r.s, s_vals[idx]);
            assert_eq!(r.vi.inner(), vi_vals[idx].inner());
            assert_eq!(r.vd.inner(), vd_vals[idx].inner());
        }
    }

    Ok(())
}
