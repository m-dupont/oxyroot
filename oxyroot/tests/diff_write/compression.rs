// Cardinality edge cases & multi-basket flush across the supported write
// compressions (Step 3.2): zero / one / 50 000 entries of an `i32` branch
// under raw, zlib, LZ4 and ZSTD, each verified by an `oxyroot` read-back
// AND a ROOT 6.32.24 `verify.C` macro.
//
// Pure code motion out of `oxyroot/tests/104_root_diff_write.rs`.

use crate::diff_write::common::*;
use anyhow::{Context, Result};
use std::fs;

// ---------------------------------------------------------------------------
// Step 3.2: cardinality edge cases & multi-basket flush, across compressions
// ---------------------------------------------------------------------------

/// Write `n_entries` entries of an `i32` branch under the given ROOT
/// compression setting, read the whole branch back with `oxyroot` and verify
/// every value exactly.
///
/// 50_000 entries of `i32` (200 KB raw) overflow the writer's fixed
/// `DEFAULT_BASKET_SIZE` of 32 KiB (`oxyroot/src/rtree/branch/tbranch/`), so
/// this exercises repeated `WBasket` flushes. Note the basket size is *not*
/// configurable through the public write API — `WBranch::new` hard-codes it —
/// so multi-basket behaviour is reached through entry volume.
pub(crate) fn compression_roundtrip(
    name: &str,
    n_entries: i32,
    compression: oxyroot::Compression,
) -> Result<()> {
    let case = CaseDir::new(name)?;
    let path = write_tree(&case, compression, |tree| {
        tree.new_branch("v_i", (0..n_entries).map(|i| i * 13));
    })?;

    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "{}: entry count", name);
    let vals: Vec<i32> = tree
        .branch("v_i")
        .context("no branch v_i")?
        .as_iter::<i32>()?
        .collect::<oxyroot::Result<_>>()?;
    assert_eq!(vals.len(), n_entries as usize, "{}: value count", name);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(*v, (i as i32) * 13, "{}: v_i[{}]", name, i);
    }
    drop(tree);
    drop(f);

    // ROOT verification of every entry.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   Int_t v = 0;
   tree->SetBranchAddress("v_i", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t e = (Int_t)i * 13;
      if (v != e) {
         printf("VERIFY: v_i[%lld] = %d != %d\n", (Long64_t)i, v, e);
         gSystem->Exit(1);
         return;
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

// Every supported write compression crossed with the three cardinalities.
#[test]
fn write_zero_entries_raw_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_zero_entries_raw_verified_by_root",
        0,
        oxyroot::Compression::None,
    )
}

#[test]
fn write_one_entry_raw_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_one_entry_raw_verified_by_root",
        1,
        oxyroot::Compression::None,
    )
}

#[test]
fn write_multibasket_raw_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_multibasket_raw_verified_by_root",
        50000,
        oxyroot::Compression::None,
    )
}

#[test]
fn write_zero_entries_zlib_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_zero_entries_zlib_verified_by_root",
        0,
        oxyroot::Compression::Zlib(1),
    )
}

#[test]
fn write_one_entry_zlib_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_one_entry_zlib_verified_by_root",
        1,
        oxyroot::Compression::Zlib(1),
    )
}

#[test]
fn write_multibasket_zlib_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_multibasket_zlib_verified_by_root",
        50000,
        oxyroot::Compression::Zlib(1),
    )
}

#[test]
fn write_zero_entries_lz4_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_zero_entries_lz4_verified_by_root",
        0,
        oxyroot::Compression::Lz4(4),
    )
}

#[test]
fn write_one_entry_lz4_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_one_entry_lz4_verified_by_root",
        1,
        oxyroot::Compression::Lz4(4),
    )
}

#[test]
fn write_multibasket_lz4_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_multibasket_lz4_verified_by_root",
        50000,
        oxyroot::Compression::Lz4(4),
    )
}

#[test]
fn write_zero_entries_zstd_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_zero_entries_zstd_verified_by_root",
        0,
        oxyroot::Compression::Zstd(5),
    )
}

#[test]
fn write_one_entry_zstd_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_one_entry_zstd_verified_by_root",
        1,
        oxyroot::Compression::Zstd(5),
    )
}

#[test]
fn write_multibasket_zstd_verified_by_root() -> Result<()> {
    compression_roundtrip(
        "write_multibasket_zstd_verified_by_root",
        50000,
        oxyroot::Compression::Zstd(5),
    )
}
