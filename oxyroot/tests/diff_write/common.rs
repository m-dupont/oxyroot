// Shared harness of the differential write suite: per-test temporary
// directory bookkeeping (`CaseDir`), the `root -l -b -q` macro runner, the
// shared `verify.C` boilerplate and the C++ snippet helpers.
//
// The suite-level docs (write matrix, temp-directory discipline, supported
// compression settings) live in the crate docs of
// `oxyroot/tests/104_root_diff_write.rs`, the entrypoint that declares this
// module.
//
// `macro_use` pulls the `scalar_test!` / `verify_basket_snippet!` macros
// defined in the entrypoint crate root into this module's scope.
#![macro_use]

use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

pub(crate) const SUITE_DIR: &str = "/tmp/rust/root_diff_write";

/// Per-test output directory so parallel tests never share a path.
///
/// The directory name embeds the process id as well as the test name: two
/// concurrent `cargo test` invocations of the same suite would otherwise share
/// `/tmp/rust/<suite>/<test_name>`, and one process's cleanup would remove a
/// directory the other's `root` child is running in (killing it with "Could not
/// get current working directory") or about to `spawn` in.
fn out_dir(name: &str) -> PathBuf {
    PathBuf::from(SUITE_DIR).join(format!("{}-{}", std::process::id(), name))
}

/// Create a clean per-test directory (removing a leftover from a previous run).
fn fresh_dir(name: &str) -> Result<PathBuf> {
    let dir = out_dir(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    Ok(dir)
}

/// Remove the per-test directory.
fn cleanup(name: &str) {
    let _ = fs::remove_dir_all(out_dir(name));
}

/// Names of the tests currently executing in this process.
///
/// `cargo test` runs the tests of a file in parallel threads, so
/// [`no_stray_files_left`] cannot treat a non-empty suite directory as an error
/// on its own: a sibling test may legitimately still be working in its own
/// directory. Registering the running test names lets that check distinguish
/// "a test is still working here" from "a test leaked this".
pub(crate) static ACTIVE_TESTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn register_test(name: &str) {
    ACTIVE_TESTS.lock().unwrap().push(name.to_string());
}

fn unregister_test(name: &str) {
    ACTIVE_TESTS.lock().unwrap().retain(|n| n != name);
}

/// RAII wrapper around a per-test directory.
///
/// It registers the test as running (so [`no_stray_files_left`] can tell a
/// directory still owned by a sibling from a genuine leak) and removes the
/// directory on *every* exit path — early `?` returns, panics and `--ignored`
/// TDD-Red runs included — so no test can ever leave a stray file behind.
pub(crate) struct CaseDir {
    name: String,
    dir: PathBuf,
}

impl CaseDir {
    pub(crate) fn new(name: &str) -> Result<Self> {
        // Register *before* creating the directory: [`no_stray_files_left`]
        // ignores directories owned by a running test, so registering first
        // removes any window in which a fresh directory looks like a stray.
        register_test(name);
        let dir = fresh_dir(name)?;
        Ok(CaseDir {
            name: name.to_string(),
            dir,
        })
    }
}

impl std::ops::Deref for CaseDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.dir
    }
}

impl Drop for CaseDir {
    fn drop(&mut self) {
        cleanup(&self.name);
        unregister_test(&self.name);
    }
}

/// Write a tree named `mytree` into `dir/o.root` with the given ROOT
/// compression setting, using the supplied branch-adding closure.
///
/// The `RootFile` is scoped so its `BufWriter` is flushed (and the file
/// finalised) before the caller reads it back — the same pattern the existing
/// `100__write_auto_read_primitives.rs` tests use.
pub(crate) fn write_tree<F>(
    dir: &Path,
    compression: oxyroot::Compression,
    add_branches: F,
) -> Result<PathBuf>
where
    F: FnOnce(&mut oxyroot::WriterTree<'_>),
{
    let path = dir.join("o.root");
    {
        let mut file = oxyroot::RootFile::create(&path)
            .with_context(|| format!("create {}", path.display()))?;
        file.set_compression(compression)
            .with_context(|| format!("set_compression({})", compression))?;
        let mut tree = oxyroot::WriterTree::new("mytree");
        add_branches(&mut tree);
        tree.write(&mut file).context("write tree")?;
        file.close().context("close file")?;
    }
    Ok(path)
}

/// Run a ROOT 6.32.24 `verify.C` macro and require a clean exit.
///
/// The macro itself calls `gSystem->Exit(1)` on the first mismatch, so a
/// non-zero status is the failure signal. ROOT diagnostics are surfaced on
/// failure rather than filtered.
pub(crate) fn run_verify_macro(dir: &Path, macro_name: &str) -> Result<()> {
    let out = Command::new("root")
        .args(["-l", "-b", "-q", macro_name])
        .current_dir(dir)
        .output()
        .with_context(|| format!("run root -l -b -q {}", macro_name))?;
    assert!(
        out.status.success(),
        "root verify macro {} reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
        macro_name,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// Build the boilerplate shared by every `verify.C`: open the file, reject a
/// zombie file and a missing tree, and check the entry count.
pub(crate) fn verify_prelude(file: &str, n_entries: i64) -> String {
    format!(
        r#"{{
   TFile *file = TFile::Open("{file}", "READ");
   if (!file || file->IsZombie()) {{
      printf("VERIFY: cannot open {file}\n");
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
      printf("VERIFY: entry count %lld != {n}\n", (Long64_t)tree->GetEntries());
      gSystem->Exit(1);
      return;
   }}
"#,
        file = file,
        n = n_entries,
    )
}

/// Close the file and report success (the macro body suffix).
pub(crate) fn verify_footer() -> &'static str {
    r#"   printf("VERIFY: OK\n");
   file->Close();
}
"#
}

/// C++ snippet asserting that the `bool` branch `v_b` was written the ROOT
/// 6.32.24 way: its branch title ends with the `"/O"` leaftype tag and its
/// single leaf is a `TLeafO` (`TBranch.cxx:366` maps the `'O'` tag to
/// `TLeafO`, read back as `Bool_t`). Fails the macro with `gSystem->Exit(1)`
/// on any mismatch.
pub(crate) const VERIFY_BOOL_LEAF_SNIPPET: &str = r#"
   {
      TBranch *b = tree->GetBranch("v_b");
      if (!b) {
         printf("VERIFY: no branch v_b\n");
         gSystem->Exit(1);
         return;
      }
      TObjArray *ll = b->GetListOfLeaves();
      if (!ll || ll->GetEntries() != 1) {
         printf("VERIFY: v_b must have exactly 1 leaf\n");
         gSystem->Exit(1);
         return;
      }
      TLeaf *leaf = (TLeaf*)ll->UncheckedAt(0);
      const char *title = b->GetTitle();
      size_t tl = strlen(title);
      if (tl < 2 || strcmp(title + tl - 2, "/O") != 0) {
         printf("VERIFY: v_b title '%s' must end with /O\n", title);
         gSystem->Exit(1);
         return;
      }
      if (strcmp(leaf->ClassName(), "TLeafO") != 0) {
         printf("VERIFY: v_b leaf class '%s' != TLeafO\n", leaf->ClassName());
         gSystem->Exit(1);
         return;
      }
   }
"#;

/// C++ snippet asserting that the collection-proxy `TStreamerInfo` records
/// **on file** (`f->GetStreamerInfoList()`, i.e. the records as read from the
/// file's cycle — not the live `TClass::GetStreamerInfos()` cache) carry the
/// expected `fClassVersion` and exact `fCheckSum` values. ROOT rejects a
/// collection-proxy record with an unexpected `fClassVersion` in
/// `TFile::ReadStreamerInfo` ("illegal uid=-2", `io/io/src/TFile.cxx`), so the
/// class version must be asserted explicitly on top of the checksum: a record
/// could otherwise slip through with the right checksum and a wrong class
/// version.
///
/// Fails the macro with `gSystem->Exit(1)` on any mismatch.
pub(crate) fn verify_stl_streamer_info_snippet(
    classes: &[&str],
    class_versions: &[i32],
    checksums: &[u32],
) -> String {
    let mut s = String::from(
        r##"
   // On-file streamer-info records for the generated collection proxies:
   // fClassVersion must be exactly the ROOT collection-proxy class version
   // (6, verified in the ROOT 6.32.24 and 6.40.06 REPLs through
   // TClass::GetClass("vector<...>")->GetClassVersion()) and fCheckSum must
   // equal the ROOT-computed checksum (9976712 / 269382332). The on-file list
   // (f->GetStreamerInfoList()) is checked directly, not only through the
   // TClass::GetStreamerInfos() cache.
   {
      const char *classes[] = {
"##,
    );
    for c in classes {
        s.push('"');
        s.push_str(c);
        s.push_str("\", ");
    }
    s.push_str(
        r##"};
      Int_t versions[] = {
"##,
    );
    for v in class_versions {
        s.push_str(&v.to_string());
        s.push_str(", ");
    }
    s.push_str(
        r##"};
      UInt_t checksums[] = {
"##,
    );
    for c in checksums {
        s.push_str(&c.to_string());
        s.push_str(", ");
    }
    s.push_str(
        r##"};
      TList *sils = file->GetStreamerInfoList();
      if (!sils || sils->GetEntries() == 0) {
         printf("VERIFY: file carries no streamer info list\n");
         gSystem->Exit(1);
         return;
      }
      for (Int_t c = 0; c < 2; c++) {
         Bool_t found = kFALSE;
         for (Int_t k = 0; k < sils->GetEntries(); k++) {
            TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
            if (strcmp(si->GetName(), classes[c]) != 0) continue;
            if (si->GetClassVersion() != versions[c]) {
               printf("VERIFY: on-file %s fClassVersion %d != %d\n",
                      classes[c], si->GetClassVersion(), versions[c]);
               gSystem->Exit(1);
               return;
            }
            if (si->GetCheckSum() != checksums[c]) {
               printf("VERIFY: on-file %s fCheckSum %u != %u\n",
                      classes[c], si->GetCheckSum(), checksums[c]);
               gSystem->Exit(1);
               return;
            }
            found = kTRUE;
            break;
         }
         if (!found) {
            printf("VERIFY: on-file streamer info list has no record for %s\n", classes[c]);
            gSystem->Exit(1);
            return;
         }
      }
   }
"##,
    );
    s
}
