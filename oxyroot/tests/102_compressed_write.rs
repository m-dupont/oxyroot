//! End-to-end test for ROOT-compatible zlib compression on write
//! (`rcompress::compress` wired into `Key` / `RootFile`).
//!
//! Writes the same `TTree` (primitives + vectors, 1000+ entries) twice:
//! once with zlib compression enabled (`set_compression`) and once
//! uncompressed, then asserts
//! - the compressed file is strictly smaller than the uncompressed one,
//! - `oxyroot` reads back every branch value exactly,
//! - a ROOT 6.32.24 macro opens the compressed file, checks the entry count
//!   and every branch value, and exits non-zero on any mismatch, and that
//!   the `root` process exits with status 0.

use anyhow::{Context, Result, anyhow};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const OUT_DIR_BASE: &str = "/tmp/rust/compressed_write";
const N: i32 = 2000;

/// Per-test output directory so that tests running in parallel do not race
/// on `remove_dir_all` / `create_dir_all` of a shared path.
fn out_dir(name: &str) -> PathBuf {
    PathBuf::from(OUT_DIR_BASE).join(name)
}

fn make_vec(i: i32) -> Vec<i32> {
    // highly compressible, deterministic content
    (0..(i % 8) + 1).map(|j| (i * 31 + j * 7) % 1000).collect()
}

fn expected_i32(i: i32) -> i32 {
    (i * 13) % 997
}

fn expected_f64(i: i32) -> f64 {
    (i as f64) * 0.5 + 1.25
}

fn write_tree(path: &Path, compression: Option<oxyroot::Compression>) -> Result<()> {
    let mut f = if let Some(c) = compression {
        oxyroot::RootFile::create_with_compression(path, c)
            .with_context(|| format!("create_with_compression({}, {})", path.display(), c))?
    } else {
        oxyroot::RootFile::create(path).with_context(|| format!("create {}", path.display()))?
    };

    let mut tree = oxyroot::WriterTree::new("mytree");
    tree.new_branch("v_i32", (0..N).map(expected_i32));
    tree.new_branch("v_f64", (0..N).map(expected_f64));
    tree.new_branch("v_vec", (0..N).map(make_vec));

    tree.write(&mut f)?;
    f.close()?;
    Ok(())
}

fn read_back_and_verify(path: &Path, expected_comp: oxyroot::Compression) -> Result<()> {
    let mut f =
        oxyroot::RootFile::open(path).with_context(|| format!("open {}", path.display()))?;
    assert_eq!(
        f.compression(),
        Some(expected_comp),
        "unexpected compression in {}",
        path.display()
    );
    let tree = f.get_tree("mytree")?;
    assert_eq!(
        tree.entries(),
        N.into(),
        "entry count in {}",
        path.display()
    );

    let ints: Vec<i32> = tree
        .branch("v_i32")
        .ok_or_else(|| anyhow!("no branch v_i32 in {}", path.display()))?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    let floats: Vec<f64> = tree
        .branch("v_f64")
        .ok_or_else(|| anyhow!("no branch v_f64 in {}", path.display()))?
        .as_iter::<f64>()?
        .collect::<oxyroot::Result<_>>()?;
    let vecs: Vec<Vec<i32>> = tree
        .branch("v_vec")
        .ok_or_else(|| anyhow!("no branch v_vec in {}", path.display()))?
        .as_iter::<Vec<i32>>()?
        .collect::<oxyroot::Result<_>>()?;

    for (i, entry) in ints.iter().enumerate() {
        assert_eq!(*entry, expected_i32(i as i32), "v_i32[{}]", i);
    }
    for (i, entry) in floats.iter().enumerate() {
        assert!(
            (*entry - expected_f64(i as i32)).abs() < 1e-12,
            "v_f64[{}] = {} != {}",
            i,
            entry,
            expected_f64(i as i32)
        );
    }
    for (i, entry) in vecs.iter().enumerate() {
        assert_eq!(entry, &make_vec(i as i32), "v_vec[{}]", i);
    }
    Ok(())
}

fn write_verify_macro(dir: &Path, file_name: &str) -> Result<PathBuf> {
    let macro_path = dir.join(format!("verify_{}.C", file_name.trim_end_matches(".root")));
    let file_path = dir.join(file_name);
    let file_path_str = file_path.display().to_string();
    let content = format!(
        r#"{{
    TFile *file = TFile::Open("{path}", "READ");
    if (!file || file->IsZombie()) {{
        printf("VERIFY: cannot open %s\n", "{path}");
        gSystem->Exit(1);
        return;
    }}
    TTree *tree = (TTree*)file->Get("mytree");
    if (!tree) {{
        printf("VERIFY: no tree mytree\n");
        gSystem->Exit(1);
        return;
    }}
    if (tree->GetEntries() != {n}) {{
        printf("VERIFY: entry count %lld != %d\n", (Long64_t)tree->GetEntries(), {n});
        gSystem->Exit(1);
        return;
    }}
    Int_t v_i32 = 0;
    Double_t v_f64 = 0;
    vector<int> *v_vec = 0;
    tree->SetBranchAddress("v_i32", &v_i32);
    tree->SetBranchAddress("v_f64", &v_f64);
    tree->SetBranchAddress("v_vec", &v_vec);
    for (Long64_t i = 0; i < tree->GetEntries(); i++) {{
        if (tree->GetEntry(i) <= 0) {{
            printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
        }}
        Int_t ei = (Int_t)((i * 13) % 997);
        if (v_i32 != ei) {{
            printf("VERIFY: v_i32[%lld] = %d != %d\n", (Long64_t)i, v_i32, ei);
            gSystem->Exit(1);
            return;
        }}
        Double_t ef = (Double_t)i * 0.5 + 1.25;
        if (TMath::Abs(v_f64 - ef) > 1e-12) {{
            printf("VERIFY: v_f64[%lld] = %g != %g\n", (Long64_t)i, v_f64, ef);
            gSystem->Exit(1);
            return;
        }}
        if (!v_vec) {{
            printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
        }}
        Int_t nv = (i % 8) + 1;
        if ((Int_t)v_vec->size() != nv) {{
            printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v_vec->size(), nv);
            gSystem->Exit(1);
            return;
        }}
        for (Int_t j = 0; j < nv; j++) {{
            Int_t ev = (Int_t)(((i * 31 + j * 7) % 1000));
            if ((*v_vec)[j] != ev) {{
                printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*v_vec)[j], ev);
                gSystem->Exit(1);
                return;
            }}
        }}
    }}
    printf("VERIFY: OK\n");
    file->Close();
}}
"#,
        path = file_path_str,
        n = N,
    );
    fs::write(&macro_path, content)?;
    Ok(macro_path)
}

fn run_root_macro(macro_path: &Path) -> Result<()> {
    let out = Command::new("root")
        .args(["-l", "-b", "-q"])
        .arg(macro_path)
        .output()
        .context("run root -l -b -q verify.C")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "root macro failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        stdout,
        stderr
    );
    assert!(
        stdout.contains("VERIFY: OK"),
        "root macro did not report OK\nstdout:\n{}\nstderr:\n{}",
        stdout,
        stderr
    );
    Ok(())
}

#[test]
fn compressed_root_file_is_smaller_and_root_readable() -> Result<()> {
    let out = out_dir("zlib");
    // clean previous runs
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out)?;

    let compressed_path = out.join("compressed.root");
    let uncompressed_path = out.join("uncompressed.root");

    // zlib level 1
    write_tree(&compressed_path, Some(oxyroot::Compression::Zlib(1)))?;
    // same tree, no compression
    write_tree(&uncompressed_path, Some(oxyroot::Compression::None))?;

    let compressed_size = fs::metadata(&compressed_path)?.len();
    let uncompressed_size = fs::metadata(&uncompressed_path)?.len();
    assert!(
        compressed_size < uncompressed_size,
        "compressed {} >= uncompressed {}",
        compressed_size,
        uncompressed_size
    );

    // oxyroot must read back exact values
    read_back_and_verify(&compressed_path, oxyroot::Compression::Zlib(1))?;
    read_back_and_verify(&uncompressed_path, oxyroot::Compression::None)?;

    // ROOT 6.32.24 must read back exact values too
    let macro_path = write_verify_macro(&out, "compressed.root")?;
    run_root_macro(&macro_path)?;

    // keep artifacts for manual inspection when requested
    if std::env::var("OXYROOT_KEEP_COMPRESSED_ARTIFACTS").is_ok() {
        eprintln!("keeping artifacts in {}", out.display());
        return Ok(());
    }

    // also verify with a second compression level (Zlib level 6 via set_compression)
    let legacy_path = out.join("legacy.root");
    {
        let mut f = oxyroot::RootFile::create(&legacy_path)?;
        f.set_compression(oxyroot::Compression::Zlib(6))?;
        let mut tree = oxyroot::WriterTree::new("mytree");
        tree.new_branch("v_i32", (0..N).map(expected_i32));
        tree.new_branch("v_f64", (0..N).map(expected_f64));
        tree.new_branch("v_vec", (0..N).map(make_vec));
        tree.write(&mut f)?;
        f.close()?;
    }
    let legacy_size = fs::metadata(&legacy_path)?.len();
    assert!(legacy_size < uncompressed_size);
    read_back_and_verify(&legacy_path, oxyroot::Compression::Zlib(6))?;

    // cleanup temp files
    fs::remove_dir_all(&out)?;
    Ok(())
}

/// End-to-end test for ROOT-compatible LZ4 compression on write
/// (`Compression::Lz4(4)`).
///
/// Same guarantees as the zlib test: the compressed file is strictly smaller
/// than the uncompressed one, `oxyroot` reads back every branch value exactly,
/// and a ROOT 6.32.24 macro verifies the file and exits non-zero on any
/// mismatch.
#[test]
fn lz4_compressed_root_file_is_smaller_and_root_readable() -> Result<()> {
    let out = out_dir("lz4");
    // clean previous runs
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out)?;

    let lz4_path = out.join("lz4.root");
    let uncompressed_path = out.join("uncompressed.root");

    // LZ4 level 4
    write_tree(&lz4_path, Some(oxyroot::Compression::Lz4(4)))?;
    // same tree, no compression
    write_tree(&uncompressed_path, Some(oxyroot::Compression::None))?;

    let lz4_size = fs::metadata(&lz4_path)?.len();
    let uncompressed_size = fs::metadata(&uncompressed_path)?.len();
    assert!(
        lz4_size < uncompressed_size,
        "lz4 {} >= uncompressed {}",
        lz4_size,
        uncompressed_size
    );

    // oxyroot must read back exact values
    read_back_and_verify(&lz4_path, oxyroot::Compression::Lz4(4))?;

    // ROOT 6.32.24 must read back exact values too
    let macro_path = write_verify_macro(&out, "lz4.root")?;
    run_root_macro(&macro_path)?;

    // cleanup temp files
    fs::remove_dir_all(&out)?;
    Ok(())
}

/// End-to-end test for ROOT-compatible ZSTD compression on write
/// (`Compression::Zstd(5)`).
///
/// Same guarantees as the zlib test: the compressed file is strictly smaller
/// than the uncompressed one, `oxyroot` reads back every branch value exactly,
/// and a ROOT 6.32.24 macro verifies the file and exits non-zero on any
/// mismatch.
#[test]
fn zstd_compressed_root_file_is_smaller_and_root_readable() -> Result<()> {
    let out = out_dir("zstd");
    // clean previous runs
    let _ = fs::remove_dir_all(&out);
    fs::create_dir_all(&out)?;

    let zstd_path = out.join("zstd.root");
    let uncompressed_path = out.join("uncompressed.root");

    // ZSTD level 5
    write_tree(&zstd_path, Some(oxyroot::Compression::Zstd(5)))?;
    // same tree, no compression
    write_tree(&uncompressed_path, Some(oxyroot::Compression::None))?;

    let zstd_size = fs::metadata(&zstd_path)?.len();
    let uncompressed_size = fs::metadata(&uncompressed_path)?.len();
    assert!(
        zstd_size < uncompressed_size,
        "zstd {} >= uncompressed {}",
        zstd_size,
        uncompressed_size
    );

    // oxyroot must read back exact values
    read_back_and_verify(&zstd_path, oxyroot::Compression::Zstd(5))?;

    // ROOT 6.32.24 must read back exact values too
    let macro_path = write_verify_macro(&out, "zstd.root")?;
    run_root_macro(&macro_path)?;

    // cleanup temp files
    fs::remove_dir_all(&out)?;
    Ok(())
}
