//! Differential write suite: `.root` files written by `oxyroot` and verified by
//! **both** an `oxyroot` read-back and a generated ROOT 6.32.24 C++ macro.
//!
//! Every `verify.C` macro opens the file with `TFile::Open`, refuses a zombie
//! file, checks the entry count, loops over every entry calling
//! `tree->GetEntry(i)` (failing on `<= 0`) and compares every branch value.
//! Any mismatch calls `gSystem->Exit(1)`, so the Rust side catches it through
//! `output.status.success()`.
//!
//! # Temp directories
//!
//! Each test works in its own unique `/tmp/rust/root_diff_write/<pid>-<test_name>`
//! directory and removes it on completion, so parallel `cargo test` runs never
//! race and no stray files are left behind.
//!
//! # Supported write matrix
//!
//! `oxyroot`'s writer supports the scalar types `i8 i16 i32 i64 u8 u16 u32 u64
//! f32 f64 bool`, `String`, fixed arrays `[T; N]`, `Vec<T>` for numeric `T`
//! and `Vec<String>` / `Vec<bool>` (their `TStreamerSTL` metadata is generated
//! with the ROOT 6.32.24 ctype values: `fCtype = 61` (`kObject`) for
//! `vector<string>` and `fCtype = 18` (`kBool`) for `vector<bool>`).
//!
//! The write compression settings exercised below are `0` (raw), `101`
//! (zlib), `404` (LZ4), `505` (ZSTD) and `207` (LZMA).

use anyhow::{Context, Result};
#[cfg(feature = "derive")]
use oxyroot::{
    Marshaler, MarshallerKind, MarshallerResult, NestedStructInfo, StructField, StructVecElement,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const SUITE_DIR: &str = "/tmp/rust/root_diff_write";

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
static ACTIVE_TESTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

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
struct CaseDir {
    name: String,
    dir: PathBuf,
}

impl CaseDir {
    fn new(name: &str) -> Result<Self> {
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
fn write_tree<F>(dir: &Path, compression: oxyroot::Compression, add_branches: F) -> Result<PathBuf>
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
fn run_verify_macro(dir: &Path, macro_name: &str) -> Result<()> {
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
fn verify_prelude(file: &str, n_entries: i64) -> String {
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
fn verify_footer() -> &'static str {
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
const VERIFY_BOOL_LEAF_SNIPPET: &str = r#"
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
fn verify_stl_streamer_info_snippet(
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

// ---------------------------------------------------------------------------
// Step 3.1: full supported scalar / string / vector matrix
// ---------------------------------------------------------------------------

/// Write one scalar branch of 100 entries, verify every value in `oxyroot` and
/// in a ROOT 6.32.24 `verify.C`.
///
/// `$gen` is the Rust generator `(i32) -> $rust_ty`; `$gen_cpp` is the
/// equivalent C++ expression in `i` so both sides compute the same expectation;
/// `$cmp` is the C++ equality test between `v` (read) and `e` (expected).
macro_rules! scalar_test {
    ($name:ident, $branch:expr, $rust_ty:ty, $cpp_ty:expr, $gen:expr, $gen_cpp:expr, $cmp:expr) => {
        #[test]
        fn $name() -> Result<()> {
            let case = CaseDir::new(stringify!($name))?;
            let path = write_tree(&case, oxyroot::Compression::None, |tree| {
                tree.new_branch($branch, (0..100i32).map($gen));
            })?;

            let mut f =
                oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
            let tree = f.get_tree("mytree")?;
            assert_eq!(tree.entries(), 100, "entry count");
            let vals: Vec<$rust_ty> = tree
                .branch($branch)
                .with_context(|| format!("no branch {}", $branch))?
                .as_iter::<$rust_ty>()?
                .collect();
            assert_eq!(vals.len(), 100);
            for (i, v) in vals.iter().enumerate() {
                assert_eq!(*v, ($gen)(i as i32), "{}[{}]", $branch, i);
            }
            drop(tree);
            drop(f);

            let mut m = verify_prelude("o.root", 100);
            m.push_str(&format!(
                "   {CPP} v = 0;\n   tree->SetBranchAddress(\"{B}\", &v);\n   \
                 for (Long64_t i = 0; i < tree->GetEntries(); i++) {{\n      \
                 if (tree->GetEntry(i) <= 0) {{\n         \
                 printf(\"VERIFY: GetEntry(%lld) failed\\n\", (Long64_t)i);\n         \
                 gSystem->Exit(1);\n         return;\n      }}\n      \
                 {CPP} e = ({CPP})({GENCPP});\n      \
                 if (!({CMP})) {{\n         \
                 printf(\"VERIFY: {B}[%lld] = %lld != %lld\\n\", (Long64_t)i, (Long64_t)v, (Long64_t)e);\n         \
                 gSystem->Exit(1);\n         return;\n      }}\n   }}\n",
                CPP = $cpp_ty,
                B = $branch,
                GENCPP = $gen_cpp,
                CMP = $cmp,
            ));
            m.push_str(verify_footer());
            fs::write(case.join("verify.C"), m)?;
            run_verify_macro(&case, "verify.C")?;

            drop(case);
            Ok(())
        }
    };
}
// Every scalar type in the supported write matrix, one test each.
scalar_test!(
    write_i8_verified_by_root,
    "v_i8",
    i8,
    "Char_t",
    |i| (i % 100) as i8,
    "i % 100",
    "v == e"
);
scalar_test!(
    write_u8_verified_by_root,
    "v_u8",
    u8,
    "UChar_t",
    |i| (i % 200) as u8,
    "i % 200",
    "v == e"
);
scalar_test!(
    write_i16_verified_by_root,
    "v_i16",
    i16,
    "Short_t",
    |i| (i % 1000) as i16,
    "i % 1000",
    "v == e"
);
scalar_test!(
    write_u16_verified_by_root,
    "v_u16",
    u16,
    "UShort_t",
    |i| (i % 1000) as u16,
    "i % 1000",
    "v == e"
);
scalar_test!(
    write_i32_verified_by_root,
    "v_i32",
    i32,
    "Int_t",
    |i| i * 13,
    "i * 13",
    "v == e"
);
scalar_test!(
    write_u32_verified_by_root,
    "v_u32",
    u32,
    "UInt_t",
    |i| (i as u32) * 7,
    "(UInt_t)i * 7",
    "v == e"
);
scalar_test!(
    write_i64_verified_by_root,
    "v_i64",
    i64,
    "Long64_t",
    |i| i64::from(i) * 1000003,
    "(Long64_t)i * 1000003",
    "v == e"
);
scalar_test!(
    write_u64_verified_by_root,
    "v_u64",
    u64,
    "ULong64_t",
    |i| (i as u64) * 1000003,
    "(ULong64_t)i * 1000003",
    "v == e"
);
// `f32`/`f64` need a tolerance in the C++ comparison.
scalar_test!(
    write_f32_verified_by_root,
    "v_f32",
    f32,
    "Float_t",
    |i| (i as f32) * 0.25,
    "(Float_t)i * 0.25",
    "TMath::Abs(v - e) < 1e-6"
);
scalar_test!(
    write_f64_verified_by_root,
    "v_f64",
    f64,
    "Double_t",
    |i| (i as f64) * 0.25,
    "(Double_t)i * 0.25",
    "TMath::Abs(v - e) < 1e-12"
);
/// `bool` is written as a `TLeafO` (branch title `v_b/O`); ROOT reads it back
/// as `Bool_t`.
///
/// Hand-written (rather than generated by `scalar_test!`) so the ROOT macro
/// additionally asserts the `"/O"` leaftype title and the `TLeafO` leaf class
/// via [`VERIFY_BOOL_LEAF_SNIPPET`]; every assertion the macro version made
/// (100 entries, exact per-entry values, oxyroot read-back) is preserved.
#[test]
fn write_bool_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_bool_verified_by_root")?;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_b", (0..100i32).map(|i| i % 2 == 0));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 100, "entry count");
    let vals: Vec<bool> = tree
        .branch("v_b")
        .with_context(|| "no branch v_b".to_string())?
        .as_iter::<bool>()?
        .collect();
    assert_eq!(vals.len(), 100);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(*v, (i as i32) % 2 == 0, "v_b[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification: `v_b` title ends with "/O", its leaf is a
    // `TLeafO`, and every entry value matches `i % 2 == 0` exactly.
    let mut m = verify_prelude("o.root", 100);
    m.push_str(VERIFY_BOOL_LEAF_SNIPPET);
    m.push_str(
        r#"   Bool_t v = 0;
   tree->SetBranchAddress("v_b", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Bool_t e = (Bool_t)(i % 2 == 0);
      if (!(v == e)) {
         printf("VERIFY: v_b[%lld] = %lld != %lld\n", (Long64_t)i, (Long64_t)v, (Long64_t)e);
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
// ---------------------------------------------------------------------------
// String branches (empty / ASCII / multi-byte UTF-8)
// ---------------------------------------------------------------------------

/// The three `String` values cycled through by the string test.
const STRINGS: [&str; 3] = ["", "ascii only", "\u{e9}\u{4e2d}\u{1f600} utf8"];

/// Write a `String` branch and verify it in `oxyroot` and in ROOT.
///
/// ROOT reads a `TBranch` of `char*`/`TString` leaves through a
/// `std::string` branch address; the multi-byte UTF-8 case is compared byte for
/// byte so the encoding is checked exactly rather than by character count.
#[test]
fn write_string_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_string_verified_by_root")?;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch(
            "v_s",
            (0..30i32).map(|i| STRINGS[(i % 3) as usize].to_string()),
        );
    })?;

    // (a) oxyroot read-back.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 30, "entry count");
    let vals: Vec<String> = tree
        .branch("v_s")
        .context("no branch v_s")?
        .as_iter::<String>()?
        .collect();
    assert_eq!(vals.len(), 30);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, STRINGS[i % 3], "v_s[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification, comparing the exact bytes of each string.
    //
    // oxyroot writes `String` as a `TLeafC` (`char*` leaf), so ROOT needs a
    // `char*` branch address rather than a `std::string`.
    let mut m = verify_prelude("o.root", 30);
    m.push_str(
        r#"   char v[1024];
   v[0] = 0;
   tree->SetBranchAddress("v_s", &v);
   const char *expected[3] = { "", "ascii only", "\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80\x20\x75\x74\x66\x38" };
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (strcmp(v, expected[i % 3]) != 0) {
         printf("VERIFY: v_s[%lld] = '%s' != '%s'\n", (Long64_t)i, v, expected[i % 3]);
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
// ---------------------------------------------------------------------------
// Vec<T> branches (numeric element types only)
// ---------------------------------------------------------------------------

/// Number of entries in the vector tests.
const VEC_N: i32 = 50;

/// Expected element count of entry `i` in the vector tests: 1..=5, so every
/// entry has a different (and non-empty except for `i % 5 == 4`) size.
fn vec_len(i: i32) -> usize {
    (i % 5 + 1) as usize
}

/// Write a `Vec<i32>` branch and verify size + every element in `oxyroot` and
/// in a ROOT 6.32.24 macro.
#[test]
fn write_vec_i32_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_i32_verified_by_root")?;
    let make_vec = |i: i32| {
        (0..vec_len(i))
            .map(|j| i * 13 + j as i32)
            .collect::<Vec<i32>>()
    };

    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..VEC_N).map(make_vec));
    })?;

    // (a) oxyroot read-back.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), VEC_N as i64, "entry count");
    let vals: Vec<Vec<i32>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<i32>>()?
        .collect();
    assert_eq!(vals.len(), VEC_N as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            assert_eq!(*got, i as i32 * 13 + j as i32, "v_vec[{}][{}]", i, j);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification.
    let mut m = verify_prelude("o.root", VEC_N as i64);
    m.push_str(
        r#"   std::vector<int> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Int_t e = (Int_t)i * 13 + j;
         if ((*v)[j] != e) {
            printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*v)[j], e);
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

/// Write a `Vec<f64>` branch and verify it in `oxyroot` and in ROOT.
#[test]
fn write_vec_f64_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_f64_verified_by_root")?;
    let make_vec = |i: i32| {
        (0..vec_len(i))
            .map(|j| (i * 7 + j as i32) as f64 * 0.25)
            .collect::<Vec<f64>>()
    };

    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..VEC_N).map(make_vec));
    })?;

    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), VEC_N as i64, "entry count");
    let vals: Vec<Vec<f64>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<f64>>()?
        .collect();
    assert_eq!(vals.len(), VEC_N as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            // exactly representable, so an exact comparison is safe
            assert_eq!(
                *got,
                (i as i32 * 7 + j as i32) as f64 * 0.25,
                "v_vec[{}][{}]",
                i,
                j
            );
        }
    }
    drop(tree);
    drop(f);

    let mut m = verify_prelude("o.root", VEC_N as i64);
    m.push_str(
        r#"   std::vector<double> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Double_t e = ((Double_t)i * 7 + j) * 0.25;
         if (TMath::Abs((*v)[j] - e) > 1e-12) {
            printf("VERIFY: v_vec[%lld][%d] = %g != %g\n", (Long64_t)i, j, (*v)[j], e);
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

/// Write a `Vec<u8>` branch and verify it in `oxyroot` and in ROOT.
#[test]
fn write_vec_u8_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_u8_verified_by_root")?;
    let make_vec = |i: i32| {
        (0..vec_len(i))
            .map(|j| (i * 3 + j as i32) as u8)
            .collect::<Vec<u8>>()
    };

    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..VEC_N).map(make_vec));
    })?;

    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), VEC_N as i64, "entry count");
    let vals: Vec<Vec<u8>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<u8>>()?
        .collect();
    assert_eq!(vals.len(), VEC_N as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            assert_eq!(*got, (i * 3 + j) as u8, "v_vec[{}][{}]", i, j);
        }
    }
    drop(tree);
    drop(f);

    let mut m = verify_prelude("o.root", VEC_N as i64);
    m.push_str(
        r#"   std::vector<unsigned char> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Int_t e = i * 3 + j;
         if ((*v)[j] != e) {
            printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*v)[j], e);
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
// ---------------------------------------------------------------------------
// Step 3.2: cardinality edge cases & multi-basket flush, across compressions
// ---------------------------------------------------------------------------

/// Write `n_entries` entries of an `i32` branch under the given ROOT
/// compression setting, read the whole branch back with `oxyroot` and verify
/// every value exactly.
///
/// 50_000 entries of `i32` (200 KB raw) overflow the writer's fixed
/// `DEFAULT_BASKET_SIZE` of 32 KiB (`oxyroot/src/rtree/branch/tbranch.rs`), so
/// this exercises repeated `WBasket` flushes. Note the basket size is *not*
/// configurable through the public write API — `WBranch::new` hard-codes it —
/// so multi-basket behaviour is reached through entry volume.
fn compression_roundtrip(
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
        .collect();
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

// ---------------------------------------------------------------------------
// Step 3.4: configurable basket size & multi-basket differential tests
//
// These exercise the `WriterTree::with_basket_size` / `set_basket_size` /
// `new_branch_with_basket_size` API: a 256-byte tree default forcing more
// than `DEFAULT_MAX_BASKETS` (10) baskets on a fixed-size `i32` branch, a
// per-branch 512-byte override on an `f64` branch, a variable-size `Vec<i32>`
// branch on the 256-byte default (entry-offset path), and an exact-boundary
// case where the final entry triggers a mid-write flush (63 `i32` entries at
// 256 bytes: entry #63 brings the buffer to 252 bytes and `252 + 4 >= 256`
// flushes basket #1, leaving an empty trailing basket that must NOT be
// written — ROOT's `GetWriteBasket()` must stay at 1).
// ---------------------------------------------------------------------------

/// Basket size used by the tree-default multi-basket test: small enough that
/// the `i32` branch overflows it many times over, producing more than
/// `DEFAULT_MAX_BASKETS` (10) baskets, and large enough to stay above ROOT
/// 6.32.24's minimum basket size of 100 bytes (`TBranch.cxx`).
///
/// Note `WBranch::write` flushes when `sz_new + n >= basket_size`, i.e. one
/// item-size *before* the configured size is reached (4 bytes early for an
/// `i32`), so a 256-byte basket holds 63 `i32` entries and 700 entries yield
/// 11 full baskets (`GetWriteBasket() == 11 > 10`).
const CUSTOM_BASKET_SIZE: i32 = 256;

/// Number of `i32` entries in the tree-default multi-basket test: with 63
/// `i32` per 256-byte basket (see [`CUSTOM_BASKET_SIZE`]), 700 entries force
/// 11 baskets — one more than `DEFAULT_MAX_BASKETS`.
const CUSTOM_MULTI_BASKET_N: i32 = 700;

/// Per-branch basket-size override used by the same test.
const CUSTOM_BRANCH_BASKET_SIZE: i32 = 512;

/// Write a tree with a non-default basket size.
///
/// Same as [`write_tree`] but builds the `WriterTree` through the
/// builder-style `with_basket_size` (which consumes and returns `Self`, so
/// the `FnOnce(&mut WriterTree)` closure of `write_tree` cannot express it).
fn write_tree_with_basket_size<F>(dir: &Path, basket_size: i32, add_branches: F) -> Result<PathBuf>
where
    F: FnOnce(&mut oxyroot::WriterTree<'_>),
{
    let path = dir.join("o.root");
    {
        let mut file = oxyroot::RootFile::create(&path)
            .with_context(|| format!("create {}", path.display()))?;
        file.set_compression(oxyroot::Compression::None)
            .with_context(|| "set_compression(None)")?;
        let mut tree = oxyroot::WriterTree::new("mytree").with_basket_size(basket_size);
        add_branches(&mut tree);
        tree.write(&mut file).context("write tree")?;
        file.close().context("close file")?;
    }
    Ok(path)
}

/// C++ snippet asserting the configured basket size and basket count of a
/// branch, via ROOT 6.32.24's `TBranch::GetBasketSize()` and
/// `TBranch::GetWriteBasket()` (`TBranch.h`: `GetBasketSize` returns the
/// clamped `fBasketSize`; `GetWriteBasket` returns the index of the last
/// basket, so `N` baskets written to disk have `GetWriteBasket() == N` when
/// the trailing in-memory basket is empty/skipped, or `N - 1` when the last
/// basket is the current write basket). Fails the macro with `gSystem->Exit(1)`
/// on any mismatch.
///
/// `$branch` is the branch name, `$size` the expected `GetBasketSize()`,
/// `$min_write_basket` / `$max_write_basket` the inclusive accepted range of
/// `GetWriteBasket()`.
macro_rules! verify_basket_snippet {
    ($branch:expr, $size:expr, $min:expr, $max:expr) => {
        format!(
            r#"   {{
      TBranch *b = tree->GetBranch("{B}");
      if (!b) {{
         printf("VERIFY: no branch {B}\n");
         gSystem->Exit(1);
         return;
      }}
      if (b->GetBasketSize() != {S}) {{
         printf("VERIFY: {B} GetBasketSize() %d != {S}\n", b->GetBasketSize());
         gSystem->Exit(1);
         return;
      }}
      if (b->GetWriteBasket() < {MIN} || b->GetWriteBasket() > {MAX}) {{
         printf("VERIFY: {B} GetWriteBasket() %d not in [{MIN}, {MAX}]\n", b->GetWriteBasket());
         gSystem->Exit(1);
         return;
      }}
   }}
"#,
            B = $branch,
            S = $size,
            MIN = $min,
            MAX = $max,
        )
    };
}

/// Custom-basket-size multi-basket write, verified by both `oxyroot`
/// read-back and ROOT 6.32.24.
///
/// Three branches share one tree with the 256-byte tree default:
/// - `v_i32`: 700 `i32` entries on the tree default (256 bytes), forcing more
///   than 10 baskets (past `DEFAULT_MAX_BASKETS`); ROOT must confirm
///   `GetBasketSize() == 256` and `GetWriteBasket() > 10`.
/// - `v_f64_custom`: 700 `f64` entries with a per-branch 512-byte override
///   (`new_branch_with_basket_size`); ROOT must confirm
///   `GetBasketSize() == 512` and `GetWriteBasket() > 1`.
/// - `v_vec`: 700 variable-size `Vec<i32>` entries on the tree default
///   (256 bytes), exercising the variable-size `TBranchElement` /
///   `entry_offset_len` multi-basket path; ROOT must confirm
///   `GetBasketSize() == 256` and `GetWriteBasket() > 1`.
///
/// All three branches carry the same number of entries (`WriterTree::write`
/// interleaves the iterators and finishes when all are exhausted).
#[test]
fn write_custom_basket_size_multi_basket_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_custom_basket_size_multi_basket_verified_by_root")?;
    let path = write_tree_with_basket_size(&case, CUSTOM_BASKET_SIZE, |tree| {
        tree.new_branch("v_i32", (0..CUSTOM_MULTI_BASKET_N).map(|i| i * 13));
        tree.new_branch_with_basket_size(
            "v_f64_custom",
            (0..CUSTOM_MULTI_BASKET_N).map(|i| (i as f64) * 0.25),
            CUSTOM_BRANCH_BASKET_SIZE,
        );
        tree.new_branch(
            "v_vec",
            (0..CUSTOM_MULTI_BASKET_N).map(|i| {
                (0..vec_len(i))
                    .map(|j| i * 13 + j as i32)
                    .collect::<Vec<i32>>()
            }),
        );
    })?;

    // (a) oxyroot read-back: exact entry counts and exact per-entry values on
    // all three branches.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), CUSTOM_MULTI_BASKET_N as i64, "entry count");

    let v_i32: Vec<i32> = tree
        .branch("v_i32")
        .context("no branch v_i32")?
        .as_iter::<i32>()?
        .collect();
    assert_eq!(v_i32.len(), CUSTOM_MULTI_BASKET_N as usize, "v_i32 count");
    for (i, v) in v_i32.iter().enumerate() {
        assert_eq!(*v, i as i32 * 13, "v_i32[{}]", i);
    }

    let v_f64: Vec<f64> = tree
        .branch("v_f64_custom")
        .context("no branch v_f64_custom")?
        .as_iter::<f64>()?
        .collect();
    assert_eq!(
        v_f64.len(),
        CUSTOM_MULTI_BASKET_N as usize,
        "v_f64_custom count"
    );
    for (i, v) in v_f64.iter().enumerate() {
        assert_eq!(*v, (i as f64) * 0.25, "v_f64_custom[{}]", i);
    }

    let v_vec: Vec<Vec<i32>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<i32>>()?
        .collect();
    assert_eq!(v_vec.len(), CUSTOM_MULTI_BASKET_N as usize, "v_vec count");
    for (i, v) in v_vec.iter().enumerate() {
        assert_eq!(v.len(), vec_len(i as i32), "v_vec[{}] size", i);
        for (j, got) in v.iter().enumerate() {
            assert_eq!(*got, i as i32 * 13 + j as i32, "v_vec[{}][{}]", i, j);
        }
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification: entry count and every value, plus the configured
    // basket sizes and basket counts.
    let mut m = verify_prelude("o.root", CUSTOM_MULTI_BASKET_N as i64);
    m.push_str(&verify_basket_snippet!(
        "v_i32",
        CUSTOM_BASKET_SIZE,
        11,
        i32::MAX
    ));
    m.push_str(&verify_basket_snippet!(
        "v_f64_custom",
        CUSTOM_BRANCH_BASKET_SIZE,
        2,
        i32::MAX
    ));
    m.push_str(&verify_basket_snippet!(
        "v_vec",
        CUSTOM_BASKET_SIZE,
        2,
        i32::MAX
    ));
    m.push_str(
        r#"   Int_t vi = 0;
   Double_t vf = 0;
   std::vector<int> *vv = 0;
   tree->SetBranchAddress("v_i32", &vi);
   tree->SetBranchAddress("v_f64_custom", &vf);
   tree->SetBranchAddress("v_vec", &vv);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (vi != (Int_t)i * 13) {
         printf("VERIFY: v_i32[%lld] = %d != %d\n", (Long64_t)i, vi, (Int_t)i * 13);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(vf - (Double_t)i * 0.25) > 1e-12) {
         printf("VERIFY: v_f64_custom[%lld] = %g != %g\n", (Long64_t)i, vf, (Double_t)i * 0.25);
         gSystem->Exit(1);
         return;
      }
      if (!vv) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t nl = (Int_t)(i % 5) + 1;
      if ((Int_t)vv->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)vv->size(), nl);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < nl; j++) {
         Int_t e = (Int_t)i * 13 + j;
         if ((*vv)[j] != e) {
            printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (*vv)[j], e);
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

/// Exact-boundary flush test: the final entry triggers a mid-write flush.
///
/// With `basket_size = 256` and exactly 63 `i32` entries (4 bytes each),
/// entry #63 brings the buffer to 252 bytes, so `252 + 4 >= 256` flushes
/// basket #1 *on the final entry* and allocates a fresh empty basket. The
/// iterator is then exhausted, and `WriterTree::close` must not write that
/// empty trailing basket: ROOT must read back exactly 63 entries with
/// `GetWriteBasket() == 1` (one full basket, no spurious trailing basket).
#[test]
fn write_exact_boundary_final_entry_flush_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_exact_boundary_final_entry_flush_verified_by_root")?;
    let path = write_tree_with_basket_size(&case, CUSTOM_BASKET_SIZE, |tree| {
        tree.new_branch("v_i", (0..63i32).map(|i| i * 13));
    })?;

    // (a) oxyroot read-back: exact entry count and every value.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 63, "entry count");
    let vals: Vec<i32> = tree
        .branch("v_i")
        .context("no branch v_i")?
        .as_iter::<i32>()?
        .collect();
    assert_eq!(vals.len(), 63, "value count");
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(*v, i as i32 * 13, "v_i[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification: 63 entries, every value, configured basket size,
    // and exactly one basket (no spurious empty trailing basket).
    let mut m = verify_prelude("o.root", 63);
    m.push_str(&verify_basket_snippet!("v_i", CUSTOM_BASKET_SIZE, 1, 1));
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

// ---------------------------------------------------------------------------
// Step 3.3: derive macro write test
//
// Gated behind `#[cfg(feature = "derive")]` so that
// `cargo clippy --workspace --all-targets --no-default-features -- -D warnings`
// stays warning-free without any `#[allow(...)]`: with the feature off the
// macro does not exist, so neither the struct nor the test may compile.
// ---------------------------------------------------------------------------

#[cfg(feature = "derive")]
mod derive_write {
    use super::{Result, run_verify_macro, verify_footer, verify_prelude};
    use anyhow::Context;
    use oxyroot::{Marshaler, WriteToTree, WriterTree};
    use std::fs;
    use std::path::Path;
    use std::process::Command;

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
        let case = super::CaseDir::new("write_derive_struct_verified_by_root")?;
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
            .collect();
        let b: Vec<i16> = tree
            .branch("b")
            .context("no branch b")?
            .as_iter::<i16>()?
            .collect();
        let c: Vec<f64> = tree
            .branch("c")
            .context("no branch c")?
            .as_iter::<f64>()?
            .collect();
        let d: Vec<Vec<i32>> = tree
            .branch("d")
            .context("no branch d")?
            .as_iter::<Vec<i32>>()?
            .collect();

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

    // -----------------------------------------------------------------------
    // Lot 5b1: custom struct write (`#[derive(Marshaler)]`) — one unsplit
    // (`splitlevel = 0`) `TBranchElement` branch of a flat struct, verified
    // entry-by-entry by ROOT.
    //
    // The ROOT verification macros define the struct **inline** (so cling knows
    // the C++ type) and bind the branch through a **pointer** branch address
    // (`MyData *v = 0; tree->SetBranchAddress("data", &v);`). With no compiled
    // dictionary loaded, ROOT reads the class through the `TStreamerInfo`
    // record written on file by oxyroot (the emulated-class path), which is
    // exactly the schema-evolution scenario the on-file streamer info must
    // support. This works under both ROOT 6.32.24 and 6.40.06 with zero ROOT
    // warnings/errors.
    // -----------------------------------------------------------------------

    /// Reference struct for the custom-struct write tests: the exact shape
    /// verified byte-for-byte against a ROOT-written reference file
    /// (`TStreamerInfo` checksum 1374275442, `fClassVersion` 1). Field order,
    /// types and the `arr` fixed array mirror the ROOT reference.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "MyData")]
    struct MyData {
        b: bool,
        i: i32,
        f: f32,
        d: f64,
        arr: [f32; 4],
    }

    /// Expected value of `MyData` entry `i` (shared by the ROOT macros and the
    /// oxyroot read-back so both sides compute the same expectation).
    fn mydata_value(i: i32) -> MyData {
        MyData {
            b: i % 2 == 0,
            i: i * 13 - 42,
            f: (i as f32) * 0.5 - 1.0,
            d: (i as f64) * 0.25 - 2.25,
            arr: [i as f32 + 0.5, 1.5, 2.5, 3.5],
        }
    }

    /// C++ struct definition emitted at the top of every custom-struct verify
    /// macro, matching [`MyData`] field-for-field (same order, same types, same
    /// `arr[4]`).cling parses this so the branch address type is known.
    const MYDATA_CPP: &str = r#"struct MyData {
   Bool_t b;
   Int_t i;
   Float_t f;
   Double_t d;
   Float_t arr[4];
};
"#;

    /// C++ snippet binding the `data` branch through a pointer address and
    /// looping over every entry, comparing each field of [`MyData`] against the
    /// expected value computed in C++ from the entry index. Fails the macro
    /// with `gSystem->Exit(1)` on the first mismatch or a failed `GetEntry`.
    fn verify_mydata_entries_snippet() -> String {
        r#"
   MyData *v = 0;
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
      Bool_t eb = (Bool_t)((Int_t)i % 2 == 0);
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ef = (Float_t)i * 0.5 - 1.0;
      Double_t ed = (Double_t)i * 0.25 - 2.25;
      Float_t ea[4] = { (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5, (Float_t)3.5 };
      if (v->b != eb) {
         printf("VERIFY: data[%lld].b = %d != %d\n", (Long64_t)i, (Int_t)v->b, (Int_t)eb);
         gSystem->Exit(1);
         return;
      }
      if (v->i != ei) {
         printf("VERIFY: data[%lld].i = %d != %d\n", (Long64_t)i, v->i, ei);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->f - ef) > 1e-6) {
         printf("VERIFY: data[%lld].f = %g != %g\n", (Long64_t)i, (Double_t)v->f, (Double_t)ef);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->d - ed) > 1e-12) {
         printf("VERIFY: data[%lld].d = %g != %g\n", (Long64_t)i, v->d, ed);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < 4; j++) {
         if (TMath::Abs(v->arr[j] - ea[j]) > 1e-6) {
            printf("VERIFY: data[%lld].arr[%d] = %g != %g\n", (Long64_t)i, j, (Double_t)v->arr[j], (Double_t)ea[j]);
            gSystem->Exit(1);
            return;
         }
      }
   }
"#
        .to_string()
    }

    /// Write a `MyData` struct branch (one unsplit `TBranchElement`), verify
    /// every entry in `oxyroot` and in a ROOT macro.
    ///
    /// Shared body of [`write_custom_struct_primitives`] and
    /// [`write_custom_struct_fixed_arrays`]; `basket_size` is `None` for the
    /// tree default (single basket) or `Some(256)` to force many baskets.
    fn write_mydata_case(
        name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split("data", (0..n_entries).map(mydata_value), 0)
                    .context("split 0 branch")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: exact entry count and exact per-entry values.
        //
        // The struct is written as raw members (no per-entry header), so the
        // branch is read back through `get_basket` with a manual decode of the
        // 33-byte layout (bool, i32, f32, f64, f32[4]) — the derive macro does
        // not generate an `Unmarshaler`, and the on-disk framing is exactly the
        // member sequence `Marshaler::marshal` wrote.
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let vals: Vec<MyData> = tree
            .branch("data")
            .context("no branch data")?
            .get_basket(|r| MyData {
                b: r.read_bool().unwrap(),
                i: r.read_i32().unwrap(),
                f: r.read_f32().unwrap(),
                d: r.read_f64().unwrap(),
                arr: [
                    r.read_f32().unwrap(),
                    r.read_f32().unwrap(),
                    r.read_f32().unwrap(),
                    r.read_f32().unwrap(),
                ],
            })
            .collect();
        assert_eq!(vals.len(), n_entries as usize, "value count");
        for (i, v) in vals.iter().enumerate() {
            let e = mydata_value(i as i32);
            assert_eq!(v.b, e.b, "data[{}].b", i);
            assert_eq!(v.i, e.i, "data[{}].i", i);
            assert_eq!(v.f, e.f, "data[{}].f", i);
            assert_eq!(v.d, e.d, "data[{}].d", i);
            assert_eq!(v.arr, e.arr, "data[{}].arr", i);
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification of every field of every entry.
        //
        // The struct definition must be emitted **inside** the bare `{` block
        // that `verify_prelude` opens (as its first statement), not at top
        // level before it: cling segfaults on the top-level-struct-then-bare-
        // block combination (isolated in a minimal repro), while the struct as
        // the first statement inside the block runs cleanly under ROOT
        // 6.32.24 and 6.40.06.
        let mut m = verify_prelude("o.root", n_entries as i64);
        m.insert_str(2, MYDATA_CPP);
        m.push_str(&verify_mydata_entries_snippet());
        if expect_baskets {
            // The branch must have been written across more than one basket.
            m.push_str(
                r#"
   {
      TBranch *b = tree->GetBranch("data");
      MyData *vv = 0;
      tree->SetBranchAddress("data", &vv);
      for (Long64_t i = 0; i < tree->GetEntries(); i++) tree->GetEntry(i);
      Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
      if (nb <= 1) {
         printf("VERIFY: data has %d baskets, expected > 1\n", nb);
         gSystem->Exit(1);
         return;
      }
   }
"#,
            );
        }
        m.push_str(verify_footer());
        fs::write(case.join("verify.C"), m)?;
        run_verify_macro(&case, "verify.C")?;

        drop(case);
        Ok(())
    }

    /// Custom struct of primitives (`bool`, `i32`, `f32`, `f64`) plus a fixed
    /// `f32[4]` array, written as one unsplit `TBranchElement` branch and read
    /// back exactly by ROOT (single basket, tree-default basket size).
    #[test]
    fn write_custom_struct_primitives() -> Result<()> {
        write_mydata_case("write_custom_struct_primitives", 40, None, false)
    }

    /// Same struct, but with a small (256-byte) basket size forcing the 40
    /// entries across many baskets, exercising the multi-basket
    /// `TBranchElement` / entry-offset path. ROOT must confirm `> 1` basket.
    #[test]
    fn write_custom_struct_fixed_arrays() -> Result<()> {
        write_mydata_case("write_custom_struct_fixed_arrays", 2000, Some(256), true)
    }

    /// Custom struct written under a renamed ROOT class (`class_name`) and
    /// renamed data members (`rename`): the on-file `TStreamerInfo` checksum
    /// must equal the checksum ROOT computes for the renamed C++ class
    /// (`TClass::GetCheckSum`), proving the generated streamer info and the
    /// branch metadata agree with ROOT's own schema for that class name.
    #[test]
    fn write_custom_struct_class_name_and_rename() -> Result<()> {
        /// Struct with a custom ROOT class name and renamed fields.
        #[derive(Marshaler)]
        #[oxyroot(class_name = "RenamedData")]
        struct RenamedData {
            #[oxyroot(rename = "flag")]
            b: bool,
            #[oxyroot(rename = "value")]
            i: i32,
        }

        fn value(i: i32) -> RenamedData {
            RenamedData {
                b: i % 2 == 0,
                i: i * 7 + 3,
            }
        }

        let case = super::CaseDir::new("write_custom_struct_class_name_and_rename")?;
        let path = {
            let path = case.join("o.root");
            {
                let mut file = oxyroot::RootFile::create(&path)
                    .with_context(|| format!("create {}", path.display()))?;
                file.set_compression(oxyroot::Compression::None)?;
                let mut tree = oxyroot::WriterTree::new("mytree");
                tree.new_branch_with_split("data", (0..40i32).map(value), 0)
                    .context("split 0 branch")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back (raw-member decode; see write_mydata_case).
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), 40, "entry count");
        let vals: Vec<RenamedData> = tree
            .branch("data")
            .context("no branch data")?
            .get_basket(|r| RenamedData {
                b: r.read_bool().unwrap(),
                i: r.read_i32().unwrap(),
            })
            .collect();
        assert_eq!(vals.len(), 40);
        for (i, v) in vals.iter().enumerate() {
            let e = value(i as i32);
            assert_eq!(v.b, e.b, "data[{}].b", i);
            assert_eq!(v.i, e.i, "data[{}].i", i);
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification: define the renamed C++ class inline, read the
        // entries back exactly, and assert the on-file `TStreamerInfo`
        // checksum equals the checksum ROOT computes for `RenamedData`.
        //
        // As in `write_mydata_case`, the struct must be the first statement
        // inside the bare `{` block opened by `verify_prelude` (cling
        // segfaults on a top-level struct definition followed by a bare
        // block).
        let mut m = verify_prelude("o.root", 40);
        m.insert_str(
            2,
            r#"struct RenamedData {
   Bool_t flag;
   Int_t value;
};
"#,
        );
        m.push_str(
            r#"
   RenamedData *v = 0;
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
      Bool_t eb = (Bool_t)((Int_t)i % 2 == 0);
      Int_t ei = (Int_t)i * 7 + 3;
      if (v->flag != eb) {
         printf("VERIFY: data[%lld].flag = %d != %d\n", (Long64_t)i, (Int_t)v->flag, (Int_t)eb);
         gSystem->Exit(1);
         return;
      }
      if (v->value != ei) {
         printf("VERIFY: data[%lld].value = %d != %d\n", (Long64_t)i, v->value, ei);
         gSystem->Exit(1);
         return;
      }
   }
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the renamed class (schema-evolution parity).
   {
      TClass *cls = TClass::GetClass("RenamedData");
      if (!cls) {
         printf("VERIFY: no TClass RenamedData\n");
         gSystem->Exit(1);
         return;
      }
      TBranch *b = tree->GetBranch("data");
      TBranchElement *be = (TBranchElement*)b;
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch data has no streamer info\n");
         gSystem->Exit(1);
         return;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
                info->GetCheckSum(), cls->GetCheckSum());
         gSystem->Exit(1);
         return;
      }
      if (strcmp(info->GetName(), "RenamedData") != 0) {
         printf("VERIFY: on-file streamer info name '%s' != RenamedData\n", info->GetName());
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

    /// Multi-basket custom-struct write: 2000 entries of [`MyData`] (33 bytes
    /// each) on a 256-byte basket, forcing hundreds of baskets. Every entry is
    /// verified exactly by ROOT and the basket count must exceed 1.
    #[test]
    fn write_custom_struct_multibasket() -> Result<()> {
        write_mydata_case("write_custom_struct_multibasket", 2000, Some(256), true)
    }

    // -----------------------------------------------------------------------
    // Lot 5b2: custom struct with a `String` (`std::string`) member — one
    // unsplit (`splitlevel = 0`) `TBranchElement` branch whose variable-length
    // string members are written through the ROOT 6.40.06 `TStreamerSTLstring`
    // framing (`WBuffer::write_stl_string_member`), verified entry-by-entry by
    // ROOT under both 6.32.24 and 6.40.06 with zero warnings/errors.
    //
    // The on-file `TStreamerInfo` checksum must equal the checksum ROOT
    // computes for the same C++ class (`TClass::GetCheckSum`), proving the
    // generated `TStreamerSTLstring` element metadata (fType = 300 (kSTL),
    // fTypeName = "string", fSize = 32, inner fSTLtype = fCtype = 365) and the
    // branch framing agree with ROOT's own schema.
    // -----------------------------------------------------------------------

    /// Struct with a `std::string` member for the Lot 5b2 tests. Mirrors the
    /// ROOT reference `SData` struct (`int32_t id; std::string label; double
    /// weight;`, `TStreamerInfo` checksum 3422124623) field-for-field.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "SData")]
    struct SData {
        id: i32,
        label: String,
        weight: f64,
    }

    /// The `label` values cycled through by the string tests, covering every
    /// length class ROOT frames differently: empty (block `00 0A 00`), short
    /// ASCII (single length byte), multi-byte UTF-8, and >255 bytes (the
    /// `0xFF` escape + 4-byte BE length path).
    fn sdata_label(i: i32) -> String {
        match i % 5 {
            0 => String::new(),
            1 => "hi".to_string(),
            2 => "h\u{e9}llo \u{1f680}".to_string(),
            3 => "x".repeat(300),
            _ => format!("entry-{}", i),
        }
    }

    /// Expected value of `SData` entry `i` (shared by the ROOT macros and the
    /// oxyroot read-back so both sides compute the same expectation).
    fn sdata_value(i: i32) -> SData {
        SData {
            id: i * 13 - 7,
            label: sdata_label(i),
            weight: (i as f64) * 0.25,
        }
    }

    /// C++ struct definition emitted inside the verify macro, matching
    /// [`SData`] field-for-field (same order, same types). cling pre-includes
    /// `<string>`, so `std::string` is available without an explicit include.
    const SDATA_CPP: &str = r#"struct SData {
   Int_t id;
   std::string label;
   Double_t weight;
};
"#;

    /// Write an `SData` struct branch (one unsplit `TBranchElement` with a
    /// variable-length `std::string` member), verify every entry in `oxyroot`
    /// and in a ROOT macro, and assert the on-file `TStreamerInfo` checksum
    /// equals the checksum ROOT computes for `SData`.
    ///
    /// Shared body of [`write_custom_struct_with_string`] and
    /// [`write_custom_struct_with_string_multibasket`]; `basket_size` is
    /// `None` for the tree default (single basket) or `Some(256)` to force
    /// many baskets across the variable-length entries.
    fn write_sdata_case(
        name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split("data", (0..n_entries).map(sdata_value), 0)
                    .context("split 0 branch")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: exact entry count and exact per-entry values.
        //
        // The struct is written as raw members (no per-entry header), so the
        // branch is read back through `get_basket` with a manual decode: the
        // `id` and `weight` members are bare big-endian scalars and the
        // `label` member is decoded with `read_stl_string_member` (the mirror
        // of `write_stl_string_member`).
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let vals: Vec<SData> = tree
            .branch("data")
            .context("no branch data")?
            .get_basket(|r| SData {
                id: r.read_i32().unwrap(),
                label: r.read_stl_string_member().unwrap(),
                weight: r.read_f64().unwrap(),
            })
            .collect();
        assert_eq!(vals.len(), n_entries as usize, "value count");
        for (i, v) in vals.iter().enumerate() {
            let e = sdata_value(i as i32);
            assert_eq!(v.id, e.id, "data[{}].id", i);
            assert_eq!(v.label, e.label, "data[{}].label", i);
            assert_eq!(v.weight, e.weight, "data[{}].weight", i);
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification of every field of every entry, plus the
        // on-file streamer-info checksum parity.
        //
        // As in `write_mydata_case`, the struct definition must be the first
        // statement inside the bare `{` block opened by `verify_prelude`
        // (cling segfaults on a top-level struct definition followed by a bare
        // block).
        let mut m = verify_prelude("o.root", n_entries as i64);
        m.insert_str(2, SDATA_CPP);
        m.push_str(
            r#"
   SData *v = 0;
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
      Int_t ei = (Int_t)i * 13 - 7;
      Double_t ew = (Double_t)i * 0.25;
      std::string el;
      switch ((Int_t)i % 5) {
         case 0: el = ""; break;
         case 1: el = "hi"; break;
         case 2: el = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
         case 3: el = std::string(300, 'x'); break;
         default: {
            char buf[64];
            snprintf(buf, sizeof(buf), "entry-%d", (Int_t)i);
            el = buf;
         }
      }
      if (v->id != ei) {
         printf("VERIFY: data[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
         gSystem->Exit(1);
         return;
      }
      if (v->label != el) {
         printf("VERIFY: data[%lld].label = '%s' (len %d) != '%s' (len %d)\n",
                (Long64_t)i, v->label.c_str(), (Int_t)v->label.size(),
                el.c_str(), (Int_t)el.size());
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->weight - ew) > 1e-12) {
         printf("VERIFY: data[%lld].weight = %g != %g\n", (Long64_t)i, v->weight, ew);
         gSystem->Exit(1);
         return;
      }
   }
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the class (schema-evolution parity for the TStreamerSTLstring element).
   {
      TClass *cls = TClass::GetClass("SData");
      if (!cls) {
         printf("VERIFY: no TClass SData\n");
         gSystem->Exit(1);
         return;
      }
      TBranch *b = tree->GetBranch("data");
      TBranchElement *be = (TBranchElement*)b;
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch data has no streamer info\n");
         gSystem->Exit(1);
         return;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
                info->GetCheckSum(), cls->GetCheckSum());
         gSystem->Exit(1);
         return;
      }
      if (strcmp(info->GetName(), "SData") != 0) {
         printf("VERIFY: on-file streamer info name '%s' != SData\n", info->GetName());
         gSystem->Exit(1);
         return;
      }
   }
"#,
        );
        if expect_baskets {
            // The branch must have been written across more than one basket.
            m.push_str(
                r#"
   {
      TBranch *b = tree->GetBranch("data");
      SData *vv = 0;
      tree->SetBranchAddress("data", &vv);
      for (Long64_t i = 0; i < tree->GetEntries(); i++) tree->GetEntry(i);
      Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
      if (nb <= 1) {
         printf("VERIFY: data has %d baskets, expected > 1\n", nb);
         gSystem->Exit(1);
         return;
      }
   }
"#,
            );
        }
        m.push_str(verify_footer());
        fs::write(case.join("verify.C"), m)?;
        run_verify_macro(&case, "verify.C")?;

        drop(case);
        Ok(())
    }

    /// Custom struct with a `String` member written as one unsplit
    /// `TBranchElement` branch (single basket, tree-default basket size):
    /// empty / ASCII / multi-byte UTF-8 / >255-byte strings across 40 entries,
    /// read back exactly by ROOT with the on-file checksum parity asserted.
    #[test]
    fn write_custom_struct_with_string() -> Result<()> {
        write_sdata_case("write_custom_struct_with_string", 40, None, false)
    }

    /// Same struct with a small (256-byte) basket size forcing the 600
    /// variable-length entries across many baskets, exercising the multi-basket
    /// `TBranchElement` / entry-offset path with variable-size string members.
    /// ROOT must confirm `> 1` basket.
    #[test]
    fn write_custom_struct_with_string_multibasket() -> Result<()> {
        write_sdata_case(
            "write_custom_struct_with_string_multibasket",
            600,
            Some(256),
            true,
        )
    }

    // -----------------------------------------------------------------------
    // Lot 7a: split (columnar) writing of a flat custom struct — one parent
    // `TBranchElement` (`fSplitLevel >= 1`) holding one child `TBranchElement`
    // + `TLeafElement` per field, each child with its own baskets
    // (`WriterTree::new_branch_with_split`). The emitted hierarchy matches
    // ROOT's own split writing (verified against the ROOT 6.40.06 probe of a
    // split `FlatEvt` struct), and ROOT reads it back both through the whole
    // struct and through the individual columnar leaf branches, under both
    // 6.32.24 and 6.40.06 with zero warnings/errors.
    // -----------------------------------------------------------------------

    /// Flat custom struct for the Lot 7a split tests: one scalar of every
    /// primitive width plus two fixed arrays (a `float[3]` and an unsigned
    /// `ushort[2]`), the shape ROOT's `Unroll` splits into one child branch
    /// per field.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "FlatEvt")]
    struct FlatEvt {
        id: i32,
        energy: f32,
        weight: f64,
        flag: bool,
        pos: [f32; 3],
        mask: [u16; 2],
    }

    /// Expected value of `FlatEvt` entry `i` (shared by the ROOT macros and
    /// the oxyroot read-back so both sides compute the same expectation).
    fn flatevt_value(i: i32) -> FlatEvt {
        FlatEvt {
            id: i * 13 - 42,
            energy: i as f32 * 0.5,
            weight: i as f64 * 0.25,
            flag: i % 2 == 0,
            pos: [i as f32 + 0.5, 1.5, 2.5],
            mask: [i as u16, 7],
        }
    }

    /// Write a `FlatEvt` split branch named `branch_name` with `split_level`
    /// and the given basket size (None = tree default), verify every entry
    /// through the oxyroot columnar children, and verify the file in ROOT:
    /// whole-struct `SetBranchAddress`, individual columnar leaf-branch
    /// access, on-file `TStreamerInfo` checksum parity against ROOT's own
    /// `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
    /// warnings.
    ///
    /// Shared body of [`write_custom_struct_split_flat`] (bare `"evt"`
    /// naming) and [`write_custom_struct_split_flat_multibasket`]
    /// (trailing-dot `"evt_dot."` naming + 256-byte baskets).
    fn write_fltevt_split_case(
        name: &str,
        branch_name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split(branch_name, (0..n_entries).map(flatevt_value), 1)
                    .context("new_branch_with_split")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // ROOT `Unroll` naming (probe-confirmed): a parent branch name
        // without a trailing dot yields bare child names (`"evt"` -> `"id"`,
        // `"pos[3]"`); a parent name ending with a dot yields `<parent>.<field>`
        // (`"evt_dot."` -> `"evt_dot.id"`).
        let child = |field: &str| {
            if branch_name.ends_with('.') {
                format!("{}{}", branch_name, field)
            } else {
                field.to_string()
            }
        };
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let ids: Vec<i32> = tree
            .branch(&child("id"))
            .with_context(|| format!("no child branch {}", child("id")))?
            .as_iter::<i32>()?
            .collect();
        let energies: Vec<f32> = tree
            .branch(&child("energy"))
            .with_context(|| format!("no child branch {}", child("energy")))?
            .as_iter::<f32>()?
            .collect();
        let weights: Vec<f64> = tree
            .branch(&child("weight"))
            .with_context(|| format!("no child branch {}", child("weight")))?
            .as_iter::<f64>()?
            .collect();
        let flags: Vec<bool> = tree
            .branch(&child("flag"))
            .with_context(|| format!("no child branch {}", child("flag")))?
            .as_iter::<bool>()?
            .collect();
        let poss: Vec<[f32; 3]> = tree
            .branch(&child("pos[3]"))
            .with_context(|| format!("no child branch {}", child("pos[3]")))?
            .as_iter::<[f32; 3]>()?
            .collect();
        let masks: Vec<[u16; 2]> = tree
            .branch(&child("mask[2]"))
            .with_context(|| format!("no child branch {}", child("mask[2]")))?
            .as_iter::<[u16; 2]>()?
            .collect();
        assert_eq!(ids.len(), n_entries as usize, "id count");
        for (i, e) in ids.iter().enumerate() {
            let v = flatevt_value(i as i32);
            assert_eq!(*e, v.id, "id[{}]", i);
            assert_eq!(energies[i], v.energy, "energy[{}]", i);
            assert_eq!(weights[i], v.weight, "weight[{}]", i);
            assert_eq!(flags[i], v.flag, "flag[{}]", i);
            assert_eq!(poss[i], v.pos, "pos[{}]", i);
            assert_eq!(masks[i], v.mask, "mask[{}]", i);
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification with a top-level warning handler: every ROOT
        // warning captured while opening + reading fails the test (a checksum
        // mismatch in `BuildCheck` is reported as a warning). The handler is
        // declared at top level (cling does not allow function definitions
        // inside the macro body) and the whole verification runs inside a
        // named `verify()` function, which `root -l -b -q verify.C` invokes
        // automatically by filename — a bare top-level `verify();` call must
        // NOT be emitted (cling segfaults on a top-level error handler
        // combined with a bare `{ ... }` macro block, and a bare top-level
        // call is invalid C++ rejected by ROOT 6.28/6.30).
        let mut m = String::new();
        m.push_str(
            r#"#include "TError.h"
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
"#,
        );
        // The struct definition must be at the macro's top level, BEFORE
        // `void verify()`: a struct defined inside a function body is
        // compiled by cling into a real C++ object, which `SetBranchAddress`
        // then rejects, while a top-level struct is interpreted by cling and
        // the branch reads back through the emulated TClass.
        m.push_str(
            r#"struct FlatEvt {
   Int_t id;
   Float_t energy;
   Double_t weight;
   Bool_t flag;
   Float_t pos[3];
   UShort_t mask[2];
};
void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
        );
        m.push_str(&verify_prelude("o.root", n_entries as i64));
        let block = format!(
            r#"
   // --- whole-struct access: the split parent branch, filled as one object.
   FlatEvt *v = 0;
   tree->SetBranchAddress("{BRANCH}", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {{
      if (tree->GetEntry(i) <= 0) {{
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }}
      if (!v) {{
         printf("VERIFY: {BRANCH}[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }}
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ee = (Float_t)i * 0.5;
      Double_t ew = (Double_t)i * 0.25;
      Bool_t ef = (Bool_t)((Int_t)i % 2 == 0);
      Float_t ep[3] = {{ (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5 }};
      UShort_t em[2] = {{ (UShort_t)i, (UShort_t)7 }};
      if (v->id != ei) {{
         printf("VERIFY: {BRANCH}[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
         gSystem->Exit(1);
         return;
      }}
      if (TMath::Abs(v->energy - ee) > 1e-6) {{
         printf("VERIFY: {BRANCH}[%lld].energy = %g != %g\n", (Long64_t)i, (Double_t)v->energy, (Double_t)ee);
         gSystem->Exit(1);
         return;
      }}
      if (TMath::Abs(v->weight - ew) > 1e-12) {{
         printf("VERIFY: {BRANCH}[%lld].weight = %g != %g\n", (Long64_t)i, v->weight, ew);
         gSystem->Exit(1);
         return;
      }}
      if (v->flag != ef) {{
         printf("VERIFY: {BRANCH}[%lld].flag = %d != %d\n", (Long64_t)i, (Int_t)v->flag, (Int_t)ef);
         gSystem->Exit(1);
         return;
      }}
      for (Int_t j = 0; j < 3; j++) {{
         if (TMath::Abs(v->pos[j] - ep[j]) > 1e-6) {{
            printf("VERIFY: {BRANCH}[%lld].pos[%d] = %g != %g\n", (Long64_t)i, j, (Double_t)v->pos[j], (Double_t)ep[j]);
            gSystem->Exit(1);
            return;
         }}
      }}
      for (Int_t j = 0; j < 2; j++) {{
         if (v->mask[j] != em[j]) {{
            printf("VERIFY: {BRANCH}[%lld].mask[%d] = %d != %d\n", (Long64_t)i, j, (Int_t)v->mask[j], (Int_t)em[j]);
            gSystem->Exit(1);
            return;
         }}
      }}
   }}

   // --- columnar access: every child branch read back individually.
   TBranch *bp = tree->GetBranch("{BRANCH}");
   if (!bp) {{
      printf("VERIFY: no split parent branch {BRANCH}\n");
      gSystem->Exit(1);
      return;
   }}
   if (bp->GetSplitLevel() < 1) {{
      printf("VERIFY: {BRANCH} GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }}
   if (bp->GetListOfBranches()->GetEntriesFast() != 6) {{
      printf("VERIFY: {BRANCH} has %d sub-branches, expected 6\n",
             bp->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }}
   Int_t cid = 0;
   Float_t cen = 0;
   Double_t cwt = 0;
   Bool_t cfl = 0;
   Float_t cpos[3];
   UShort_t cmask[2];
   // `__CHILD__` is substituted below with the probe-confirmed ROOT `Unroll`
   // child branch name prefix: bare names for a parent without a trailing
   // dot, `<parent>.` for a parent ending with a dot.
   tree->SetBranchAddress("__CHILD__id", &cid);
   tree->SetBranchAddress("__CHILD__energy", &cen);
   tree->SetBranchAddress("__CHILD__weight", &cwt);
   tree->SetBranchAddress("__CHILD__flag", &cfl);
   tree->SetBranchAddress("__CHILD__pos[3]", &cpos);
   tree->SetBranchAddress("__CHILD__mask[2]", &cmask);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {{
      if (tree->GetEntry(i) <= 0) {{
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }}
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ee = (Float_t)i * 0.5;
      Double_t ew = (Double_t)i * 0.25;
      Bool_t ef = (Bool_t)((Int_t)i % 2 == 0);
      Float_t ep[3] = {{ (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5 }};
      UShort_t em[2] = {{ (UShort_t)i, (UShort_t)7 }};
      if (cid != ei) {{
         printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, cid, ei);
         gSystem->Exit(1);
         return;
      }}
      if (TMath::Abs(cen - ee) > 1e-6) {{
         printf("VERIFY: energy[%lld] = %g != %g\n", (Long64_t)i, (Double_t)cen, (Double_t)ee);
         gSystem->Exit(1);
         return;
      }}
      if (TMath::Abs(cwt - ew) > 1e-12) {{
         printf("VERIFY: weight[%lld] = %g != %g\n", (Long64_t)i, cwt, ew);
         gSystem->Exit(1);
         return;
      }}
      if (cfl != ef) {{
         printf("VERIFY: flag[%lld] = %d != %d\n", (Long64_t)i, (Int_t)cfl, (Int_t)ef);
         gSystem->Exit(1);
         return;
      }}
      for (Int_t j = 0; j < 3; j++) {{
         if (TMath::Abs(cpos[j] - ep[j]) > 1e-6) {{
            printf("VERIFY: pos[%lld][%d] = %g != %g\n", (Long64_t)i, j, (Double_t)cpos[j], (Double_t)ep[j]);
            gSystem->Exit(1);
            return;
         }}
      }}
      for (Int_t j = 0; j < 2; j++) {{
         if (cmask[j] != em[j]) {{
            printf("VERIFY: mask[%lld][%d] = %d != %d\n", (Long64_t)i, j, (Int_t)cmask[j], (Int_t)em[j]);
            gSystem->Exit(1);
            return;
         }}
      }}
   }}
"#,
            BRANCH = branch_name,
        );
        // ROOT `Unroll` child branch names (probe-confirmed): a parent branch
        // name without a trailing dot yields bare child names (`"evt"` ->
        // `"id"`), a parent name ending with a dot yields `<parent>.<field>`
        // (`"evt_dot."` -> `"evt_dot.id"`).
        let child_prefix = if branch_name.ends_with('.') {
            branch_name.to_string()
        } else {
            String::new()
        };
        m.push_str(&block.replace("__CHILD__", &child_prefix));
        let checksum_snippet = r#"
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the class (schema-evolution parity; never hardcoded — ROOT computes it).
   {
      TClass *cls = TClass::GetClass("FlatEvt");
      if (!cls) {
         printf("VERIFY: no TClass FlatEvt\n");
         gSystem->Exit(1);
         return;
      }
      TBranch *bp = tree->GetBranch("__BRANCH__");
      TBranchElement *be = (TBranchElement*)bp;
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch __BRANCH__ has no streamer info\n");
         gSystem->Exit(1);
         return;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
                info->GetCheckSum(), cls->GetCheckSum());
         gSystem->Exit(1);
         return;
      }
      if (strcmp(info->GetName(), "FlatEvt") != 0) {
         printf("VERIFY: on-file streamer info name '%s' != FlatEvt\n", info->GetName());
         gSystem->Exit(1);
         return;
      }
   }
   // No ROOT warning may have been emitted while reading the file: any
   // captured warning fails the test (a checksum mismatch in BuildCheck is
   // reported as a warning).
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      gSystem->Exit(1);
      return;
   }
   g_warnings = 0;
"#;
        m.push_str(&checksum_snippet.replace("__BRANCH__", branch_name));
        if expect_baskets {
            // Every child branch must have been written across more than one
            // basket: the on-disk basket count is `TBranch::GetWriteBasket()`
            // (the index of the last basket written to disk), not the
            // in-memory `GetListOfBaskets()` array (which is empty on a
            // freshly opened file until baskets are loaded).
            m.push_str(
                &r#"
   {
      TBranch *bp = tree->GetBranch("__BRANCH__");
      TIter bit(bp->GetListOfBranches());
      TBranch *cb;
      while ((cb = (TBranch*)bit.Next())) {
         if (cb->GetWriteBasket() <= 1) {
            printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
            gSystem->Exit(1);
            return;
         }
      }
   }
"#
                .replace("__BRANCH__", branch_name),
            );
        }
        m.push_str(verify_footer());
        m.push_str("}\n");
        fs::write(case.join("verify.C"), m)?;
        run_verify_macro(&case, "verify.C")?;

        drop(case);
        Ok(())
    }

    /// Split (columnar) flat struct write with the bare `"evt"` branch name
    /// (ROOT `Unroll` bare-name convention): one parent `TBranchElement`
    /// (`fSplitLevel = 1`) + one child `TBranchElement` per field, verified
    /// by ROOT both through the whole struct and the columnar leaf branches.
    #[test]
    fn write_custom_struct_split_flat() -> Result<()> {
        write_fltevt_split_case("write_custom_struct_split_flat", "evt", 40, None, false)
    }

    /// Split flat struct write with the trailing-dot `"evt_dot."` branch name
    /// (probe-confirmed `<parent>.<field>` child naming: `evt_dot.id`, ...)
    /// and a 256-byte basket size forcing the 2000 entries across many
    /// baskets on every child branch.
    #[test]
    fn write_custom_struct_split_flat_multibasket() -> Result<()> {
        write_fltevt_split_case(
            "write_custom_struct_split_flat_multibasket",
            "evt_dot.",
            2000,
            Some(256),
            true,
        )
    }

    // -----------------------------------------------------------------------
    // Lot 7b: split (columnar) writing of a flat custom struct whose fields
    // are `String` and 1D `Vec<T>` members — one parent `TBranchElement`
    // (`fSplitLevel >= 1`) holding one child `TBranchElement` per field, with
    // the ROOT 6.40.06 `TStreamerSTL` / `TStreamerSTLstring` framing
    // (`WBuffer::write_stl_string_member` / `write_stl_vec_*`). The emitted
    // child hierarchy (fType = 0, fStreamerType = 300 (kSTL),
    // fEntryOffsetLen = 1000, child leaf fLenType = 0 / fType = 300) matches
    // the ROOT 6.40.06 probe of a split struct with `std::string` and
    // `std::vector<T>` members.
    //
    // The string values cover every `TBufferFile::WriteStdString` length
    // class: empty (`00 0A 00`), short ASCII, multi-byte UTF-8, >255 bytes
    // (the `FF` escape + 4-byte BE length path) and a plain entry-dependent
    // value; the vectors cover empty / 1 / multi-element `Vec<i32>`,
    // `Vec<f64>`, `Vec<bool>` and `Vec<String>`.
    //
    // ROOT verification runs through a **compiled** `rootcling` dictionary +
    // linked reader binary (the Lot 6b harness pattern): ROOT's
    // `SetBranchAddress` on a split `TBranchElement` child does NOT support a
    // `std::vector<T>*` address (the child carries no collection proxy, so
    // the vector silently stays empty even for a file ROOT itself wrote —
    // verified against the ROOT 6.40.06 reference), while the `TTreeReader`
    // / `TTreeReaderArray<T>` API reads the same columnar child branch
    // element-by-element. The whole-struct check (`SetBranchAddress("evt",
    // &v)`) and the columnar `TTreeReaderArray` checks both run in the
    // compiled reader, under both 6.32.24 and 6.40.06 with zero
    // warnings/errors.
    // -----------------------------------------------------------------------

    /// Flat custom struct for the Lot 7b split tests: one `String` member and
    /// one 1D `Vec<T>` member per element class ROOT frames differently
    /// (`TStreamerSTLstring`, `TStreamerSTL` ctype 3 / 8 / 18 / 61), plus one
    /// plain scalar, the shape ROOT's `Unroll` splits into one child branch
    /// per field (ROOT does NOT split `vector<string>` further).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "SplitStlEvt")]
    struct SplitStlEvt {
        id: i32,
        label: String,
        counts: Vec<i32>,
        weights: Vec<f64>,
        flags: Vec<bool>,
        tags: Vec<String>,
    }

    /// Expected `label` of entry `i`: cycles through every string length class
    /// ROOT frames differently (empty, short ASCII, multi-byte UTF-8, >255
    /// bytes via the `0xFF` escape + 4-byte BE length path) plus a plain
    /// entry-dependent value.
    fn split_stl_label(i: i32) -> String {
        match i % 5 {
            0 => String::new(),
            1 => "hi".to_string(),
            2 => "h\u{e9}llo \u{1f680}".to_string(),
            3 => "x".repeat(300),
            _ => format!("entry-{}", i),
        }
    }

    /// Expected `SplitStlEvt` value of entry `i` (shared by the compiled ROOT
    /// reader and the oxyroot read-back so both sides compute the same
    /// expectation).
    fn split_stl_value(i: i32) -> SplitStlEvt {
        SplitStlEvt {
            id: i * 13 - 42,
            label: split_stl_label(i),
            counts: (0..i % 3).map(|j| i * 31 + j).collect(),
            weights: (0..(i % 3) + 1)
                .map(|j| i as f64 * 0.5 + j as f64)
                .collect(),
            flags: (0..(i % 3) + 1).map(|j| (i + j) % 2 == 0).collect(),
            tags: (0..i % 2).map(|j| format!("tag-{}-{}", i, j)).collect(),
        }
    }

    /// Plain C++ struct definition of the Lot 7b struct, emitted as
    /// `SplitStlEvtDict.h` for `rootcling`, matching the Rust struct
    /// field-for-field (same order, same types). It carries **no** `ClassDef`
    /// macro (the `LinkDef` pragmas generate the dictionary from the plain
    /// struct, whose `TClass::GetCheckSum()` equals the foreign-class
    /// checksum oxyroot writes).
    const SPLIT_STL_DICT_H: &str = r#"#include "TObject.h"
#include <vector>
#include <string>

struct SplitStlEvt {
   Int_t id;
   std::string label;
   std::vector<int> counts;
   std::vector<double> weights;
   std::vector<bool> flags;
   std::vector<std::string> tags;
};
"#;

    /// `rootcling` LinkDef for `SplitStlEvtDict.h`.
    const SPLIT_STL_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class SplitStlEvt+;
#endif
"#;

    /// C++ source of the compiled Lot 7b reader binary, written as
    /// `reader7b.C` and compiled together with the generated dictionary. It
    /// installs a strict warning handler (any ROOT warning captured while
    /// opening + reading the file fails the run, mirroring the
    /// `SetErrorHandler` discipline of the cling macros), then checks the
    /// entry count, the whole struct through `SetBranchAddress("evt", &v)`
    /// AND every columnar child branch through `TTreeReader`/`TTreeReaderArray`
    /// (the mirror of [`split_stl_value`]), the split parent metadata
    /// (`GetSplitLevel() >= 1`, 6 sub-branches) and the on-file
    /// `TStreamerInfo` checksum parity against ROOT's own
    /// `TClass::GetCheckSum()` (never hardcoded).
    ///
    /// `{N}` is replaced by the expected entry count and `{BASKETS}` by the
    /// optional multi-basket assertion (every child branch must carry more
    /// than one basket).
    const SPLIT_STL_READER_CPP: &str = r##"#include "SplitStlEvtDict.h"
#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TBranchElement.h"
#include "TClass.h"
#include "TList.h"
#include "TObjString.h"
#include "TSystem.h"
#include "TError.h"
#include "TMath.h"
#include "TVirtualStreamerInfo.h"
#include "TTreeReader.h"
#include "TTreeReaderValue.h"
#include <vector>
#include "TTreeReaderArray.h"
#include <cstdio>
#include <cstring>

static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static std::string expected_label(Long64_t i) {
   switch (((Int_t)i) % 5) {
      case 0: return "";
      case 1: return "hi";
      case 2: return "h\xC3\xA9llo \xF0\x9F\x9A\x80";
      case 3: return std::string(300, 'x');
      default: return Form("entry-%lld", (Long64_t)i);
   }
}

static bool check_entries(TTree *tree) {
   // --- whole-struct access: the split parent branch, filled as one object.
   SplitStlEvt *v = 0;
   tree->SetBranchAddress("evt", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         return false;
      }
      if (!v) {
         printf("VERIFY: evt[%lld] is null\n", (Long64_t)i);
         return false;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      if (v->id != ei) {
         printf("VERIFY: evt[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
         return false;
      }
      std::string el = expected_label(i);
      if (v->label != el) {
         printf("VERIFY: evt[%lld].label = '%s' != '%s'\n", (Long64_t)i, v->label.c_str(), el.c_str());
         return false;
      }
      Int_t nc = ((Int_t)i) % 3;
      if ((Int_t)v->counts.size() != nc) {
         printf("VERIFY: evt[%lld].counts size %d != %d\n", (Long64_t)i, (Int_t)v->counts.size(), nc);
         return false;
      }
      for (Int_t j = 0; j < nc; j++) {
         Int_t e = (Int_t)i * 31 + j;
         if (v->counts[j] != e) {
            printf("VERIFY: evt[%lld].counts[%d] = %d != %d\n", (Long64_t)i, j, v->counts[j], e);
            return false;
         }
      }
      Int_t nw = ((Int_t)i) % 3 + 1;
      if ((Int_t)v->weights.size() != nw) {
         printf("VERIFY: evt[%lld].weights size %d != %d\n", (Long64_t)i, (Int_t)v->weights.size(), nw);
         return false;
      }
      for (Int_t j = 0; j < nw; j++) {
         Double_t e = (Double_t)i * 0.5 + (Double_t)j;
         if (TMath::Abs(v->weights[j] - e) > 1e-12) {
            printf("VERIFY: evt[%lld].weights[%d] = %g != %g\n", (Long64_t)i, j, v->weights[j], e);
            return false;
         }
      }
      Int_t nf = ((Int_t)i) % 3 + 1;
      if ((Int_t)v->flags.size() != nf) {
         printf("VERIFY: evt[%lld].flags size %d != %d\n", (Long64_t)i, (Int_t)v->flags.size(), nf);
         return false;
      }
      for (Int_t j = 0; j < nf; j++) {
         Bool_t e = (Bool_t)((((Int_t)i) + j) % 2 == 0);
         if (v->flags[j] != e) {
            printf("VERIFY: evt[%lld].flags[%d] = %d != %d\n", (Long64_t)i, j, (Int_t)v->flags[j], (Int_t)e);
            return false;
         }
      }
      Int_t nt = ((Int_t)i) % 2;
      if ((Int_t)v->tags.size() != nt) {
         printf("VERIFY: evt[%lld].tags size %d != %d\n", (Long64_t)i, (Int_t)v->tags.size(), nt);
         return false;
      }
      for (Int_t j = 0; j < nt; j++) {
         std::string e = Form("tag-%lld-%d", (Long64_t)i, j);
         if (v->tags[j] != e) {
            printf("VERIFY: evt[%lld].tags[%d] = '%s' != '%s'\n", (Long64_t)i, j, v->tags[j].c_str(), e.c_str());
            return false;
         }
      }
   }

   // --- columnar access: every child branch read back individually.
   //
   // ROOT's idiomatic columnar access for split branches is the
   // `TTreeReader` / `TTreeReaderArray<T>` API (verified against ROOT
   // 6.40.06 and 6.32.24): a `SetBranchAddress("counts", &std::vector<int>*)`
   // on a split `TBranchElement` child is NOT supported by ROOT (the child
   // carries no collection proxy, so the address silently stays empty even
   // for a file ROOT itself wrote), while `TTreeReaderArray<T>` reads the
   // same columnar child branch element-by-element. The split parent
   // metadata is checked here as well (split level >= 1, one child branch per
   // struct field).
   TBranch *bp = tree->GetBranch("evt");
   if (!bp) {
      printf("VERIFY: no split parent branch evt\n");
      return false;
   }
   if (bp->GetSplitLevel() < 1) {
      printf("VERIFY: evt GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
      return false;
   }
   if (bp->GetListOfBranches()->GetEntriesFast() != 6) {
      printf("VERIFY: evt has %d sub-branches, expected 6\n",
             bp->GetListOfBranches()->GetEntriesFast());
      return false;
   }
   TTreeReader reader(tree);
   TTreeReaderValue<Int_t> rid(reader, "id");
   TTreeReaderValue<std::string> rlabel(reader, "label");
   TTreeReaderArray<int> rcounts(reader, "counts");
   TTreeReaderArray<double> rweights(reader, "weights");
   TTreeReaderArray<bool> rflags(reader, "flags");
   TTreeReaderArray<std::string> rtags(reader, "tags");
   while (reader.Next()) {
      Long64_t i = reader.GetCurrentEntry();
      Int_t ei = (Int_t)i * 13 - 42;
      std::string el = expected_label(i);
      if (*rid != ei) {
         printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, *rid, ei);
         return false;
      }
      if (*rlabel != el) {
         printf("VERIFY: label[%lld] = '%s' != '%s'\n", (Long64_t)i, rlabel->c_str(), el.c_str());
         return false;
      }
      Int_t nc = ((Int_t)i) % 3;
      if ((Int_t)rcounts.GetSize() != nc) {
         printf("VERIFY: counts[%lld] size %d != %d\n", (Long64_t)i,
                (Int_t)rcounts.GetSize(), nc);
         return false;
      }
      for (Int_t j = 0; j < nc; j++) {
         Int_t e = (Int_t)i * 31 + j;
         if (rcounts[j] != e) {
            printf("VERIFY: counts[%lld][%d] = %d != %d\n", (Long64_t)i, j, rcounts[j], e);
            return false;
         }
      }
      Int_t nw = ((Int_t)i) % 3 + 1;
      if ((Int_t)rweights.GetSize() != nw) {
         printf("VERIFY: weights[%lld] size %d != %d\n", (Long64_t)i,
                (Int_t)rweights.GetSize(), nw);
         return false;
      }
      for (Int_t j = 0; j < nw; j++) {
         Double_t e = (Double_t)i * 0.5 + (Double_t)j;
         if (TMath::Abs(rweights[j] - e) > 1e-12) {
            printf("VERIFY: weights[%lld][%d] = %g != %g\n", (Long64_t)i, j, rweights[j], e);
            return false;
         }
      }
      Int_t nf = ((Int_t)i) % 3 + 1;
      if ((Int_t)rflags.GetSize() != nf) {
         printf("VERIFY: flags[%lld] size %d != %d\n", (Long64_t)i,
                (Int_t)rflags.GetSize(), nf);
         return false;
      }
      for (Int_t j = 0; j < nf; j++) {
         Bool_t e = (Bool_t)((((Int_t)i) + j) % 2 == 0);
         if (rflags[j] != e) {
            printf("VERIFY: flags[%lld][%d] = %d != %d\n", (Long64_t)i, j,
                   (Int_t)rflags[j], (Int_t)e);
            return false;
         }
      }
      Int_t nt = ((Int_t)i) % 2;
      if ((Int_t)rtags.GetSize() != nt) {
         printf("VERIFY: tags[%lld] size %d != %d\n", (Long64_t)i,
                (Int_t)rtags.GetSize(), nt);
         return false;
      }
      for (Int_t j = 0; j < nt; j++) {
         std::string e = Form("tag-%lld-%d", (Long64_t)i, j);
         if (rtags[j] != e) {
            printf("VERIFY: tags[%lld][%d] = '%s' != '%s'\n", (Long64_t)i, j,
                   rtags[j].c_str(), e.c_str());
            return false;
         }
      }
   }
   return true;
}

static bool check_streamers(TFile *file, TBranch *bp) {
   // On-file TStreamerInfo checksum must equal ROOT's computed checksum for
   // the class (schema-evolution parity; never hardcoded — ROOT computes it).
   TClass *cls = TClass::GetClass("SplitStlEvt");
   if (!cls) {
      printf("VERIFY: no TClass SplitStlEvt\n");
      return false;
   }
   TBranchElement *be = (TBranchElement*)bp;
   TVirtualStreamerInfo *info = be->GetInfo();
   if (!info) {
      printf("VERIFY: branch evt has no streamer info\n");
      return false;
   }
   if (info->GetCheckSum() != cls->GetCheckSum()) {
      printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
             info->GetCheckSum(), cls->GetCheckSum());
      return false;
   }
   if (strcmp(info->GetName(), "SplitStlEvt") != 0) {
      printf("VERIFY: on-file streamer info name '%s' != SplitStlEvt\n", info->GetName());
      return false;
   }
   return true;
}

int main() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);

   TFile *file = TFile::Open("o.root", "READ");
   if (!file || file->IsZombie()) {
      printf("VERIFY: cannot open o.root\n");
      return 1;
   }
   TTree *tree = (TTree*)file->Get("mytree");
   if (!tree) {
      printf("VERIFY: no tree mytree\n");
      return 1;
   }
   if (tree->GetEntries() != {N}) {
      printf("VERIFY: entry count %lld != {N}\n", (Long64_t)tree->GetEntries());
      return 1;
   }
   if (!check_entries(tree)) return 1;
   TBranch *bp = tree->GetBranch("evt");
   if (!check_streamers(file, bp)) return 1;
{BASKETS}
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      return 1;
   }
   g_warnings = 0;
   printf("VERIFY: OK\n");
   file->Close();
   return 0;
}
"##;

    /// Multi-basket assertion appended to the reader source when the test
    /// forces a small basket size: every child branch of the split parent
    /// must carry more than one basket.
    const SPLIT_STL_BASKET_SNIPPET: &str = r#"   {
      TBranch *bp = tree->GetBranch("evt");
      TIter bit(bp->GetListOfBranches());
      TBranch *cb;
      while ((cb = (TBranch*)bit.Next())) {
         if (cb->GetWriteBasket() <= 1) {
            printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
            return 1;
         }
      }
   }
"#;

    /// Write a `SplitStlEvt` split branch with the given basket size (None =
    /// tree default), verify every entry through the oxyroot columnar
    /// children, and verify the file in a **compiled** ROOT reader (a real
    /// `rootcling` dictionary + a linked binary, see the section header):
    /// whole-struct `SetBranchAddress`, individual columnar child access
    /// through `TTreeReader`/`TTreeReaderArray`, on-file `TStreamerInfo`
    /// checksum parity against ROOT's own `TClass::GetCheckSum()` (never
    /// hardcoded) and zero captured ROOT warnings.
    ///
    /// Shared body of [`write_custom_struct_split_string_and_vec`] (default
    /// basket size) and
    /// [`write_custom_struct_split_string_and_vec_multibasket`] (256-byte
    /// baskets forcing several baskets on every variable-length child).
    fn write_split_stl_case(
        name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split("evt", (0..n_entries).map(split_stl_value), 1)
                    .context("new_branch_with_split")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: every columnar child branch read back
        // individually through the split parent `evt`.
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let ids: Vec<i32> = tree
            .branch("evt")
            .and_then(|evt| evt.branch("id"))
            .context("no child branch id")?
            .as_iter::<i32>()?
            .collect();
        let labels: Vec<String> = tree
            .branch("evt")
            .and_then(|evt| evt.branch("label"))
            .context("no child branch label")?
            .as_iter::<String>()?
            .collect();
        let counts: Vec<Vec<i32>> = tree
            .branch("evt")
            .and_then(|evt| evt.branch("counts"))
            .context("no child branch counts")?
            .as_iter::<Vec<i32>>()?
            .collect();
        let weights: Vec<Vec<f64>> = tree
            .branch("evt")
            .and_then(|evt| evt.branch("weights"))
            .context("no child branch weights")?
            .as_iter::<Vec<f64>>()?
            .collect();
        let flags: Vec<Vec<bool>> = tree
            .branch("evt")
            .and_then(|evt| evt.branch("flags"))
            .context("no child branch flags")?
            .as_iter::<Vec<bool>>()?
            .collect();
        let tags: Vec<Vec<String>> = tree
            .branch("evt")
            .and_then(|evt| evt.branch("tags"))
            .context("no child branch tags")?
            .as_iter::<Vec<String>>()?
            .collect();
        assert_eq!(ids.len(), n_entries as usize, "id count");
        for (i, e) in ids.iter().enumerate() {
            let v = split_stl_value(i as i32);
            assert_eq!(*e, v.id, "id[{}]", i);
            assert_eq!(labels[i], v.label, "label[{}]", i);
            assert_eq!(counts[i], v.counts, "counts[{}]", i);
            assert_eq!(weights[i], v.weights, "weights[{}]", i);
            assert_eq!(flags[i], v.flags, "flags[{}]", i);
            assert_eq!(tags[i], v.tags, "tags[{}]", i);
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification through a compiled dictionary + reader binary
        // (the Lot 6b harness pattern; see the section header for why the
        // columnar `std::vector<T>` children are read through
        // `TTreeReader`/`TTreeReaderArray` rather than `SetBranchAddress`).
        // Every generated file lives inside `case`, which is removed on
        // completion, so `/tmp/rust/root_diff_write/` stays empty.
        let dict_h = case.join("SplitStlEvtDict.h");
        let linkdef = case.join("LinkDef.h");
        fs::write(&dict_h, SPLIT_STL_DICT_H).context("write SplitStlEvtDict.h")?;
        fs::write(&linkdef, SPLIT_STL_LINKDEF).context("write LinkDef.h")?;

        let mut reader_src = SPLIT_STL_READER_CPP.replace("{N}", &n_entries.to_string());
        let baskets = if expect_baskets {
            SPLIT_STL_BASKET_SNIPPET.to_string()
        } else {
            String::new()
        };
        reader_src = reader_src.replace("{BASKETS}", &baskets);
        let reader_cpp = case.join("reader7b.C");
        fs::write(&reader_cpp, reader_src).context("write reader7b.C")?;

        let root_config = |arg: &str| -> Result<Vec<String>> {
            let out = Command::new("root-config")
                .arg(arg)
                .current_dir(&*case)
                .output()
                .with_context(|| format!("run root-config {}", arg))?;
            assert!(
                out.status.success(),
                "root-config {} failed (status {:?})\nstderr:\n{}",
                arg,
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .map(String::from)
                .collect())
        };
        let cxx = root_config("--cxx")?;
        let cxx = cxx.first().with_context(|| "root-config --cxx is empty")?;
        let cflags = root_config("--cflags")?;
        let libs = root_config("--libs")?;

        let dict_cxx = case.join("SplitStlEvtDict_dict.cxx");
        let dict_rmf = case.join("libSplitStlEvtDict.root");
        let rootcling = Command::new("rootcling")
            .args([
                "-f",
                dict_cxx
                    .to_str()
                    .context("dict_cxx path is not valid UTF-8")?,
                "-rmf",
                dict_rmf
                    .to_str()
                    .context("dict_rmf path is not valid UTF-8")?,
                dict_h.to_str().context("dict_h path is not valid UTF-8")?,
                linkdef
                    .to_str()
                    .context("linkdef path is not valid UTF-8")?,
            ])
            .current_dir(&*case)
            .output()
            .context("run rootcling")?;
        assert!(
            rootcling.status.success(),
            "rootcling failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            rootcling.status.code(),
            String::from_utf8_lossy(&rootcling.stdout),
            String::from_utf8_lossy(&rootcling.stderr)
        );

        let compile = |src: &Path, obj: &Path| -> Result<()> {
            let mut cmd = Command::new(cxx);
            cmd.arg("-fPIC")
                .args(&cflags)
                .arg("-c")
                .arg(src)
                .arg("-o")
                .arg(obj)
                .current_dir(&*case);
            let out = cmd
                .output()
                .with_context(|| format!("compile {}", src.display()))?;
            assert!(
                out.status.success(),
                "compiling {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                src.display(),
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(())
        };
        let dict_obj = case.join("SplitStlEvtDict_dict.o");
        let reader_obj = case.join("reader7b.o");
        compile(&dict_cxx, &dict_obj)?;
        compile(&reader_cpp, &reader_obj)?;
        let reader_bin = case.join("reader7b");
        {
            let mut cmd = Command::new(cxx);
            cmd.arg(&reader_obj)
                .arg(&dict_obj)
                .args(&libs)
                .arg("-lRIO")
                .arg("-o")
                .arg(&reader_bin)
                .current_dir(&*case);
            let out = cmd.output().context("link reader7b")?;
            assert!(
                out.status.success(),
                "linking reader7b failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let out = Command::new(&reader_bin)
            .current_dir(&*case)
            .output()
            .context("run reader7b")?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(
            out.status.success() && stdout.contains("VERIFY: OK"),
            "reader7b reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            stdout,
            String::from_utf8_lossy(&out.stderr)
        );

        drop(case);
        Ok(())
    }

    /// Split (columnar) flat struct write with `String` and `Vec<T>` fields at
    /// the default basket size: verified by ROOT both through the whole struct
    /// and through the columnar leaf branches.
    #[test]
    fn write_custom_struct_split_string_and_vec() -> Result<()> {
        write_split_stl_case("write_custom_struct_split_string_and_vec", 40, None, false)
    }

    /// Split (columnar) flat struct write with `String` and `Vec<T>` fields
    /// and a 256-byte basket size: the variable-length children overflow the
    /// small baskets many times over, so every child branch must carry more
    /// than one basket (`GetWriteBasket() > 1`).
    #[test]
    fn write_custom_struct_split_string_and_vec_multibasket() -> Result<()> {
        write_split_stl_case(
            "write_custom_struct_split_string_and_vec_multibasket",
            600,
            Some(256),
            true,
        )
    }

    // -----------------------------------------------------------------------
    // Lot 7c-1: split (columnar) writing of nested custom structs —
    // `NestedEvt { int id; Hit primary; Mid mid; Hit pair[2] }` with
    // `Mid { int mid_id; Hit inner }` and `Hit { int det; float edep; string
    // tag }`, written through `WriterTree::new_branch_with_split` at
    // `split_level = 99` (the nested struct fields split into `kObjectNode`
    // sub-branches, ROOT 6.40.06 probe-parity hierarchy) and at a 256-byte
    // basket size forcing multiple baskets on every leaf child.
    //
    // The emitted hierarchy matches the ROOT 6.40.06 probe exactly
    // (unit-tested in `oxyroot/src/rtree/branch/wbranch.rs`); this section
    // verifies the FILE itself in a compiled ROOT reader (the Lot 7b harness
    // pattern): whole-struct `SetBranchAddress("evt", &v)` with every nested
    // field compared entry-by-entry, the `[Hit; 2]` columnar leaf read back
    // through the whole-struct frame, the `kObjectNode` leaf columns
    // (`primary.det`, `primary.edep`, `primary.tag`, `mid.mid_id`,
    // `mid.inner.det`, ...) read back through `TTreeReader`, on-file
    // `TStreamerInfo` checksum parity for EVERY struct level against ROOT's
    // own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
    // warnings/errors (`SetErrorHandler`).
    //
    /// Innermost struct of the Lot 7c-1 split nested test: one primitive,
    /// one float and one `std::string` member (the string makes the leaf
    /// child variable-length, the `TTreeReader` columnar checks exercise
    /// the `eol = 1000` framing).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Hit7c")]
    struct Hit7c {
        det: i32,
        edep: f32,
        tag: String,
    }

    /// Middle struct: a primitive plus a nested `Hit7c` member (the nested
    /// member is itself split into a leaf column inside the `mid`
    /// `kObjectNode`).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Mid7c")]
    struct Mid7c {
        mid_id: i32,
        inner: Hit7c,
    }

    /// Top struct of the Lot 7c-1 split nested test: a primitive, two nested
    /// structs (`Hit7c` and the deeper `Mid7c`) and a `[Hit7c; 2]` fixed
    /// array (ROOT never splits it: `TStreamerElement::CannotSplit`).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "NestedEvt7c")]
    struct NestedEvt7c {
        id: i32,
        primary: Hit7c,
        mid: Mid7c,
        pair: [Hit7c; 2],
    }

    /// Expected `Hit7c` of entry `i`, slot `s`: the tag cycles through every
    /// `TBufferFile::WriteStdString` length class (empty, short ASCII,
    /// multi-byte UTF-8, >255 bytes via the `0xFF` escape + 4-byte BE length
    /// path) plus a plain entry-dependent value.
    fn hit7c_tag(i: i32, s: i32) -> String {
        match (i + s) % 5 {
            0 => String::new(),
            1 => "hi".to_string(),
            2 => "h\u{e9}llo \u{1f680}".to_string(),
            3 => "x".repeat(300),
            _ => format!("hit-{}-{}", i, s),
        }
    }

    /// Expected `Hit7c` of entry `i`, slot `s` (shared by the compiled ROOT
    /// reader and the oxyroot read-back so both sides compute the same
    /// expectation).
    fn hit7c_value(i: i32, s: i32) -> Hit7c {
        Hit7c {
            det: i * 17 + s * 3 - 5,
            edep: i as f32 * 0.5 + s as f32 * 0.25,
            tag: hit7c_tag(i, s),
        }
    }

    /// Expected `NestedEvt7c` value of entry `i` (shared by the compiled ROOT
    /// reader and the oxyroot read-back so both sides compute the same
    /// expectation).
    fn nested7c_value(i: i32) -> NestedEvt7c {
        NestedEvt7c {
            id: i * 13 - 42,
            primary: hit7c_value(i, 0),
            mid: Mid7c {
                mid_id: i * 19 + 7,
                inner: hit7c_value(i, 1),
            },
            pair: [hit7c_value(i, 2), hit7c_value(i, 3)],
        }
    }

    /// Plain C++ struct definitions of the Lot 7c-1 structs, emitted as
    /// `NestedEvt7cDict.h` for `rootcling`, matching the Rust structs
    /// field-for-field (same order, same types; innermost first). They carry
    /// **no** `ClassDef` macro (the `LinkDef` pragmas generate the dictionary
    /// from the plain structs, whose `TClass::GetCheckSum()` equals the
    /// foreign-class checksum oxyroot writes).
    const NESTED7C_DICT_H: &str = r#"#include "TObject.h"
#include <string>

struct Hit7c {
   Int_t det;
   Float_t edep;
   std::string tag;
};

struct Mid7c {
   Int_t mid_id;
   Hit7c inner;
};

struct NestedEvt7c {
   Int_t id;
   Hit7c primary;
   Mid7c mid;
   Hit7c pair[2];
};
"#;

    /// `rootcling` LinkDef for `NestedEvt7cDict.h`: every struct level is
    /// dictionary-ized so ROOT verifies the checksum of each one.
    const NESTED7C_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class Hit7c+;
#pragma link C++ class Mid7c+;
#pragma link C++ class NestedEvt7c+;
#endif
"#;

    /// C++ source of the compiled Lot 7c-1 reader binary, written as
    /// `reader7c.C` and compiled together with the generated dictionary. It
    /// installs a strict warning handler (any ROOT warning captured while
    /// opening + reading the file fails the run, mirroring the
    /// `SetErrorHandler` discipline of the cling macros), then checks the
    /// entry count, the whole struct through `SetBranchAddress("evt", &v)`
    /// (every nested field compared entry-by-entry), the `kObjectNode` leaf
    /// columns through `TTreeReader` (the mirror of [`nested7c_value`]), the
    /// `kObjectNode` metadata (one `primary` / `mid` `kObjectNode` with
    /// `fType = 2` and leaf sub-branches) and the on-file `TStreamerInfo`
    /// checksum parity for EVERY struct level against ROOT's own
    /// `TClass::GetCheckSum()` (never hardcoded).
    const NESTED7C_READER_CPP: &str = r##"#include "NestedEvt7cDict.h"
#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TBranchElement.h"
#include "TClass.h"
#include "TList.h"
#include "TObjString.h"
#include "TSystem.h"
#include "TError.h"
#include "TMath.h"
#include "TVirtualStreamerInfo.h"
#include "TTreeReader.h"
#include "TTreeReaderValue.h"
#include <vector>
#include <cstdio>
#include <cstring>

static TList *g_warnings = 0;
static TTree *g_tree = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static std::string hit7c_tag(Long64_t i, Int_t s) {
   switch (((Int_t)(i + s)) % 5) {
      case 0: return "";
      case 1: return "hi";
      case 2: return "h\xC3\xA9llo \xF0\x9F\x9A\x80";
      case 3: return std::string(300, 'x');
      default: return Form("hit-%lld-%d", (Long64_t)i, s);
   }
}

static Hit7c hit7c_value(Long64_t i, Int_t s) {
   Hit7c h;
   h.det = (Int_t)i * 17 + s * 3 - 5;
   h.edep = (Float_t)((Float_t)i * 0.5 + (Float_t)s * 0.25);
   h.tag = hit7c_tag(i, s);
   return h;
}

static bool check_hit(const Hit7c &h, const Hit7c &e, const char *what, Long64_t i) {
   if (h.det != e.det) {
      printf("VERIFY: %s[%lld].det = %d != %d\n", what, (Long64_t)i, h.det, e.det);
      return false;
   }
   if (TMath::Abs(h.edep - e.edep) > 1e-6) {
      printf("VERIFY: %s[%lld].edep = %g != %g\n", what, (Long64_t)i, (Double_t)h.edep, (Double_t)e.edep);
      return false;
   }
   if (h.tag != e.tag) {
      printf("VERIFY: %s[%lld].tag = '%s' != '%s'\n", what, (Long64_t)i, h.tag.c_str(), e.tag.c_str());
      return false;
   }
   return true;
}

static bool check_entries(TTree *tree) {
   // --- whole-struct access: the split parent branch, filled as one object.
   NestedEvt7c *v = 0;
   tree->SetBranchAddress("evt", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         return false;
      }
      if (!v) {
         printf("VERIFY: evt[%lld] is null\n", (Long64_t)i);
         return false;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      if (v->id != ei) {
         printf("VERIFY: evt[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
         return false;
      }
      if (!check_hit(v->primary, hit7c_value(i, 0), "evt.primary", i)) return false;
      if (v->mid.mid_id != (Int_t)i * 19 + 7) {
         printf("VERIFY: evt[%lld].mid.mid_id = %d != %d\n", (Long64_t)i, v->mid.mid_id, (Int_t)i * 19 + 7);
         return false;
      }
      if (!check_hit(v->mid.inner, hit7c_value(i, 1), "evt.mid.inner", i)) return false;
      if (!check_hit(v->pair[0], hit7c_value(i, 2), "evt.pair[0]", i)) return false;
      if (!check_hit(v->pair[1], hit7c_value(i, 3), "evt.pair[1]", i)) return false;
   }

   // --- kObjectNode metadata: `primary` and `mid` are object nodes with
   // leaf sub-branches (ROOT 6.40.06 probe-parity hierarchy).
   TBranch *bp = tree->GetBranch("evt");
   if (!bp) {
      printf("VERIFY: no split parent branch evt\n");
      return false;
   }
   if (bp->GetSplitLevel() < 1) {
      printf("VERIFY: evt GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
      return false;
   }
   if (bp->GetListOfBranches()->GetEntriesFast() != 4) {
      printf("VERIFY: evt has %d sub-branches, expected 4\n",
             bp->GetListOfBranches()->GetEntriesFast());
      return false;
   }
   TBranch *bnode = tree->GetBranch("primary");
   if (!bnode) {
      printf("VERIFY: no kObjectNode branch primary\n");
      return false;
   }
   TBranchElement *be = (TBranchElement*)bnode;
   if (be->GetType() != TBranchElement::kObjectNode) {
      printf("VERIFY: primary branch type %d != kObjectNode\n",
             (Int_t)be->GetType());
      return false;
   }
   if (bnode->GetListOfBranches()->GetEntriesFast() != 3) {
      printf("VERIFY: primary has %d sub-branches, expected 3\n",
             bnode->GetListOfBranches()->GetEntriesFast());
      return false;
   }
   TBranch *bnode2 = tree->GetBranch("mid");
   if (!bnode2) {
      printf("VERIFY: no kObjectNode branch mid\n");
      return false;
   }
   // ELIDED model: the nested `inner` struct of the `mid` kObjectNode is
   // ELIDED into three Hit leaf columns (`mid.inner.det/edep/tag`, ROOT
   // `TBranchElement::Unroll` splitlevel 0 inside an object node: a nested
   // struct of a kObjectNode child is never split further and its fields
   // unroll directly into the node's children), so `mid` carries FOUR leaf
   // sub-branches, not two.
   if (bnode2->GetListOfBranches()->GetEntriesFast() != 4) {
      printf("VERIFY: mid has %d sub-branches, expected 4 (elided inner)\n",
             bnode2->GetListOfBranches()->GetEntriesFast());
      return false;
   }
   for (const char *col : {"mid.inner.det", "mid.inner.edep", "mid.inner.tag"}) {
      TBranch *bc = tree->GetBranch(col);
      if (!bc) {
         printf("VERIFY: no elided leaf branch %s\n", col);
         return false;
      }
      if (bc->GetListOfBranches()->GetEntriesFast() != 0) {
         printf("VERIFY: %s has %d sub-branches, expected 0\n",
                col, bc->GetListOfBranches()->GetEntriesFast());
         return false;
      }
   }

   // --- columnar access: the kObjectNode leaf columns read back through
   // TTreeReader (the ROOT 6.40.06 / 6.32.24-supported API for split child
   // branches, the same pattern as the Lot 7b tests), including the ELIDED
   // `mid.inner.*` Hit leaf columns.
   TTreeReader reader(tree);
   TTreeReaderValue<Int_t> rid(reader, "id");
   TTreeReaderValue<Int_t> pdet(reader, "primary.det");
   TTreeReaderValue<Float_t> pedep(reader, "primary.edep");
   TTreeReaderValue<std::string> ptag(reader, "primary.tag");
   TTreeReaderValue<Int_t> midid(reader, "mid.mid_id");
   TTreeReaderValue<Int_t> midet(reader, "mid.inner.det");
   TTreeReaderValue<Float_t> midedep(reader, "mid.inner.edep");
   TTreeReaderValue<std::string> midtag(reader, "mid.inner.tag");
   while (reader.Next()) {
      Long64_t i = reader.GetCurrentEntry();
      Hit7c ep0 = hit7c_value(i, 0);
      Hit7c ep1 = hit7c_value(i, 1);
      if (*rid != (Int_t)i * 13 - 42) {
         printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, *rid, (Int_t)i * 13 - 42);
         return false;
      }
      if (*pdet != ep0.det || TMath::Abs(*pedep - ep0.edep) > 1e-6 || *ptag != ep0.tag) {
         printf("VERIFY: primary[%lld] column mismatch\n", (Long64_t)i);
         return false;
      }
      if (*midid != (Int_t)i * 19 + 7) {
         printf("VERIFY: mid.mid_id[%lld] = %d != %d\n", (Long64_t)i, *midid, (Int_t)i * 19 + 7);
         return false;
      }
      if (*midet != ep1.det || TMath::Abs(*midedep - ep1.edep) > 1e-6 || *midtag != ep1.tag) {
         printf("VERIFY: mid.inner[%lld] column mismatch\n", (Long64_t)i);
         return false;
      }
   }
   return true;
}

static bool check_streamers(TFile *file) {
   // On-file TStreamerInfo checksums must equal ROOT's computed checksums
   // for EVERY struct level (schema-evolution parity; never hardcoded — ROOT
   // computes them). The `kObjectNode` branches (`primary`, `mid`) carry the
   // PARENT class (ROOT elides the nested class), so each level is checked
   // through a LEAF branch of that level instead: `evt` (NestedEvt7c),
   // `primary.det` (Hit7c), `mid.mid_id` (Mid7c).
   struct Level { const char *name; TBranch *branch; };
   Level levels[] = {
      { "NestedEvt7c", g_tree->GetBranch("evt") },
      { "Hit7c", g_tree->GetBranch("primary.det") },
      { "Mid7c", g_tree->GetBranch("mid.mid_id") },
   };
   for (const Level &lv : levels) {
      TClass *cls = TClass::GetClass(lv.name);
      if (!cls) {
         printf("VERIFY: no TClass %s\n", lv.name);
         return false;
      }
      TBranchElement *be = (TBranchElement*)lv.branch;
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch %s has no streamer info\n", lv.name);
         return false;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u (%s)\n",
                info->GetCheckSum(), cls->GetCheckSum(), lv.name);
         return false;
      }
      if (strcmp(info->GetName(), lv.name) != 0) {
         printf("VERIFY: on-file streamer info name '%s' != %s\n", info->GetName(), lv.name);
         return false;
      }
   }
   return true;
}

int main() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);

   TFile *file = TFile::Open("o.root", "READ");
   if (!file || file->IsZombie()) {
      printf("VERIFY: cannot open o.root\n");
      return 1;
   }
   TTree *tree = (TTree*)file->Get("mytree");
   if (!tree) {
      printf("VERIFY: no tree mytree\n");
      return 1;
   }
   if (tree->GetEntries() != {N}) {
      printf("VERIFY: entry count %lld != {N}\n", (Long64_t)tree->GetEntries());
      return 1;
   }
   g_tree = tree;
   if (!check_entries(tree)) return 1;
   if (!check_streamers(file)) return 1;
{BASKETS}
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      return 1;
   }
   g_warnings = 0;
   printf("VERIFY: OK\n");
   file->Close();
   return 0;
}
"##;

    /// Multi-basket assertion for the Lot 7c-1 test: every LEAF branch of the
    /// hierarchy (the `evt` children and the `kObjectNode` children) must
    /// carry more than one basket (`GetWriteBasket() > 1`); a `kObjectNode`
    /// (`fType = 2`, ELIDED model) carries no basket of its own and is only
    /// checked for its recursive children.
    const NESTED7C_BASKET_SNIPPET: &str = r#"   {
      TBranch *bp = tree->GetBranch("evt");
      TIter bit(bp->GetListOfBranches());
      TBranch *cb;
      while ((cb = (TBranch*)bit.Next())) {
         TBranchElement *ce = (TBranchElement*)cb;
         Bool_t is_node = (ce->GetType() == TBranchElement::kObjectNode);
         if (!is_node && cb->GetWriteBasket() <= 1) {
            printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
            return 1;
         }
         TIter bit2(cb->GetListOfBranches());
         TBranch *gc;
         while ((gc = (TBranch*)bit2.Next())) {
            TBranchElement *ge = (TBranchElement*)gc;
            Bool_t gc_node = (ge->GetType() == TBranchElement::kObjectNode);
            if (!gc_node && gc->GetWriteBasket() <= 1) {
               printf("VERIFY: grandchild %s has %d baskets, expected > 1\n", gc->GetName(), gc->GetWriteBasket());
               return 1;
            }
         }
      }
   }
"#;

    /// Write a `NestedEvt7c` split branch at `split_level = 99` with the given
    /// basket size (None = tree default), verify every entry through the
    /// oxyroot read-back (whole-struct frames + kObjectNode columns), and
    /// verify the file in a **compiled** ROOT reader (a real `rootcling`
    /// dictionary + a linked binary, see the Lot 7b harness pattern):
    /// whole-struct `SetBranchAddress`, `kObjectNode` leaf columns through
    /// `TTreeReader`, on-file `TStreamerInfo` checksum parity for EVERY struct
    /// level against ROOT's own `TClass::GetCheckSum()` (never hardcoded) and
    /// zero captured ROOT warnings.
    ///
    /// Shared body of [`write_custom_struct_split_nested`] (default basket
    /// size) and [`write_custom_struct_split_nested_multibasket`] (256-byte
    /// baskets forcing several baskets on every leaf child).
    fn write_nested7c_case(
        name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split("evt", (0..n_entries).map(nested7c_value), 99)
                    .context("new_branch_with_split")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: the kObjectNode leaf columns and the
        // unsplit `[Hit7c; 2]` whole-struct frames read back individually.
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let evt = tree.branch("evt").context("no branch evt")?;

        let ids: Vec<i32> = evt
            .branch("id")
            .context("no child branch id")?
            .as_iter::<i32>()?
            .collect();
        assert_eq!(ids.len(), n_entries as usize, "id count");

        // kObjectNode leaf columns.
        let pdets: Vec<i32> = evt
            .branch("primary.det")
            .context("no child branch primary.det")?
            .as_iter::<i32>()?
            .collect();
        let pedeps: Vec<f32> = evt
            .branch("primary.edep")
            .context("no child branch primary.edep")?
            .as_iter::<f32>()?
            .collect();
        let ptags: Vec<String> = evt
            .branch("primary.tag")
            .context("no child branch primary.tag")?
            .as_iter::<String>()?
            .collect();
        let midids: Vec<i32> = evt
            .branch("mid.mid_id")
            .context("no child branch mid.mid_id")?
            .as_iter::<i32>()?
            .collect();
        // ELIDED `mid.inner`: three Hit leaf columns (`mid.inner.det`,
        // `mid.inner.edep`, `mid.inner.tag`) inside the `mid` kObjectNode
        // (ROOT `Unroll` splitlevel 0 inside an object node: a nested struct
        // of a kObjectNode child is never split further and its fields unroll
        // directly into the node's children).
        let midets: Vec<i32> = evt
            .branch("mid.inner.det")
            .context("no child branch mid.inner.det")?
            .as_iter::<i32>()?
            .collect();
        let midedeps: Vec<f32> = evt
            .branch("mid.inner.edep")
            .context("no child branch mid.inner.edep")?
            .as_iter::<f32>()?
            .collect();
        let midtags: Vec<String> = evt
            .branch("mid.inner.tag")
            .context("no child branch mid.inner.tag")?
            .as_iter::<String>()?
            .collect();

        for (i, e) in ids.iter().enumerate() {
            let v = nested7c_value(i as i32);
            assert_eq!(*e, v.id, "id[{}]", i);
            assert_eq!(pdets[i], v.primary.det, "primary.det[{}]", i);
            assert!(
                (pedeps[i] - v.primary.edep).abs() < 1e-6,
                "primary.edep[{}]: {} != {}",
                i,
                pedeps[i],
                v.primary.edep
            );
            assert_eq!(ptags[i], v.primary.tag, "primary.tag[{}]", i);
            assert_eq!(midids[i], v.mid.mid_id, "mid.mid_id[{}]", i);
            assert_eq!(midets[i], v.mid.inner.det, "mid.inner.det[{}]", i);
            assert!(
                (midedeps[i] - v.mid.inner.edep).abs() < 1e-6,
                "mid.inner.edep[{}]: {} != {}",
                i,
                midedeps[i],
                v.mid.inner.edep
            );
            assert_eq!(midtags[i], v.mid.inner.tag, "mid.inner.tag[{}]", i);
        }

        // `[Hit7c; 2]` unsplit leaf: N consecutive per-element class-buffer
        // frames per entry.
        let decode_hit = |r: &mut oxyroot::RBuffer| -> oxyroot::MarshallerResult<Hit7c> {
            let det = r.read_i32()?;
            let edep = r.read_f32()?;
            let tag = r.read_stl_string_member()?;
            Ok(Hit7c { det, edep, tag })
        };
        let pair = evt.branch("pair[2]").context("no child branch pair[2]")?;
        let pairs: Vec<[Hit7c; 2]> = pair
            .get_basket(|r| {
                let a = r.read_struct_nested_member(decode_hit)?;
                let b = r.read_struct_nested_member(decode_hit)?;
                Ok([a, b])
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()
            .context("pair[2] basket")?;
        assert_eq!(pairs.len(), n_entries as usize, "pair count");
        for (i, got) in pairs.iter().enumerate() {
            let v = nested7c_value(i as i32);
            for (s, h) in got.iter().enumerate() {
                let e = &v.pair[s];
                assert_eq!(h.det, e.det, "pair[{}][{}].det", i, s);
                assert!(
                    (h.edep - e.edep).abs() < 1e-6,
                    "pair[{}][{}].edep: {} != {}",
                    i,
                    s,
                    h.edep,
                    e.edep
                );
                assert_eq!(h.tag, e.tag, "pair[{}][{}].tag", i, s);
            }
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification through a compiled dictionary + reader binary
        // (the Lot 7b harness pattern; see the section header).
        // Every generated file lives inside `case`, which is removed on
        // completion, so `/tmp/rust/root_diff_write/` stays empty.
        let dict_h = case.join("NestedEvt7cDict.h");
        let linkdef = case.join("LinkDef.h");
        fs::write(&dict_h, NESTED7C_DICT_H).context("write NestedEvt7cDict.h")?;
        fs::write(&linkdef, NESTED7C_LINKDEF).context("write LinkDef.h")?;

        let mut reader_src = NESTED7C_READER_CPP.replace("{N}", &n_entries.to_string());
        let baskets = if expect_baskets {
            NESTED7C_BASKET_SNIPPET.to_string()
        } else {
            String::new()
        };
        reader_src = reader_src.replace("{BASKETS}", &baskets);
        let reader_cpp = case.join("reader7c.C");
        fs::write(&reader_cpp, reader_src).context("write reader7c.C")?;

        let root_config = |arg: &str| -> Result<Vec<String>> {
            let out = Command::new("root-config")
                .arg(arg)
                .current_dir(&*case)
                .output()
                .with_context(|| format!("run root-config {}", arg))?;
            assert!(
                out.status.success(),
                "root-config {} failed (status {:?})\nstderr:\n{}",
                arg,
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .map(String::from)
                .collect())
        };
        let cxx = root_config("--cxx")?;
        let cxx = cxx.first().with_context(|| "root-config --cxx is empty")?;
        let cflags = root_config("--cflags")?;
        let libs = root_config("--libs")?;

        let dict_cxx = case.join("NestedEvt7cDict_dict.cxx");
        let dict_rmf = case.join("libNestedEvt7cDict.root");
        let rootcling = Command::new("rootcling")
            .args([
                "-f",
                dict_cxx
                    .to_str()
                    .context("dict_cxx path is not valid UTF-8")?,
                "-rmf",
                dict_rmf
                    .to_str()
                    .context("dict_rmf path is not valid UTF-8")?,
                dict_h.to_str().context("dict_h path is not valid UTF-8")?,
                linkdef
                    .to_str()
                    .context("linkdef path is not valid UTF-8")?,
            ])
            .current_dir(&*case)
            .output()
            .context("run rootcling")?;
        assert!(
            rootcling.status.success(),
            "rootcling failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            rootcling.status.code(),
            String::from_utf8_lossy(&rootcling.stdout),
            String::from_utf8_lossy(&rootcling.stderr)
        );

        let compile = |src: &Path, obj: &Path| -> Result<()> {
            let mut cmd = Command::new(cxx);
            cmd.arg("-fPIC")
                .args(&cflags)
                .arg("-c")
                .arg(src)
                .arg("-o")
                .arg(obj)
                .current_dir(&*case);
            let out = cmd
                .output()
                .with_context(|| format!("compile {}", src.display()))?;
            assert!(
                out.status.success(),
                "compiling {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                src.display(),
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(())
        };
        let dict_obj = case.join("NestedEvt7cDict_dict.o");
        let reader_obj = case.join("reader7c.o");
        compile(&dict_cxx, &dict_obj)?;
        compile(&reader_cpp, &reader_obj)?;
        let reader_bin = case.join("reader7c");
        {
            let mut cmd = Command::new(cxx);
            cmd.arg(&reader_obj)
                .arg(&dict_obj)
                .args(&libs)
                .arg("-lRIO")
                .arg("-o")
                .arg(&reader_bin)
                .current_dir(&*case);
            let out = cmd.output().context("link reader7c")?;
            assert!(
                out.status.success(),
                "linking reader7c failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let out = Command::new(&reader_bin)
            .current_dir(&*case)
            .output()
            .context("run reader7c")?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(
            out.status.success() && stdout.contains("VERIFY: OK"),
            "reader7c reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            stdout,
            String::from_utf8_lossy(&out.stderr)
        );

        drop(case);
        Ok(())
    }

    /// Split (columnar) nested-struct write at `split_level = 99` (default
    /// basket size): the nested struct fields split into `kObjectNode`
    /// sub-branches, verified by ROOT through the whole struct AND the
    /// columnar leaf branches.
    #[test]
    fn write_custom_struct_split_nested() -> Result<()> {
        write_nested7c_case("write_custom_struct_split_nested", 40, None, false)
    }

    /// Split (columnar) nested-struct write at `split_level = 99` with a
    /// 256-byte basket size: the leaf children overflow the small baskets
    /// many times over, so every leaf branch of the hierarchy must carry more
    /// than one basket (`GetWriteBasket() > 1`).
    #[test]
    fn write_custom_struct_split_nested_multibasket() -> Result<()> {
        write_nested7c_case(
            "write_custom_struct_split_nested_multibasket",
            600,
            Some(256),
            true,
        )
    }

    // -----------------------------------------------------------------------
    // Lot 7c-2: split (columnar) writing of a `std::vector<Inner>` member of
    // a custom struct — `VecEvt7c2 { int id; std::vector<Hit7c2> hits;
    // Mid7c2 mid }` with `Mid7c2 { int mid_id; std::vector<Hit7c2> sub_hits }`
    // and `Hit7c2 { int det; float edep; float pos[2]; std::string tag }`,
    // written through `WriterTree::new_branch_with_split` at `split_level =
    // 99` (and at `1`, where a `Vec<Inner>` stays ONE unsplit leaf).
    //
    // ROOT 6.40.06 splits a `std::vector<Inner>` member into a
    // `kSTLNode` count branch (`fType = 4`, `fStreamerType = 300`,
    // `fSplitLevel = parent_level - 1`, `fEntryOffsetLen = 1000`, one leaf
    // `<name>_`) plus one `kSTLMemberNode` column per splittable element
    // field (`fType = 41`, `fSplitLevel = 0`, name `<stl>.<field>` with the
    // `[N]` suffix for a `[T; N]` field, leaf name without `[N]`, leaf title
    // `<field>[<stl>_]`, the ELEMENT struct's class/checksum, shared
    // `fMaximum` = the largest element count seen). The unit tests in
    // `oxyroot/src/rtree/branch/wbranch.rs` assert that hierarchy field by
    // field; this section verifies the FILE itself in a compiled ROOT reader
    // (the Lot 7b/7c-1 harness pattern): whole-struct `SetBranchAddress`,
    // the `kSTLNode` count column and every `kSTLMemberNode` column through
    // `TTreeReader`, the `kSTLMemberNode` metadata (`fType = 41`,
    // `fSplitLevel = 0`, non-null in-memory `GetBranchCount()`, `GetMaximum()`
    // = the max element count) on branches AND leaves, on-file
    // `TStreamerInfo` checksum parity for every struct level against ROOT's
    // own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
    // warnings/errors (`SetErrorHandler`).
    // -----------------------------------------------------------------------

    /// Expected element count of entry `i`: `i % 5`, so the vector sizes
    /// cycle `0, 1, 2, 3, 4` (including the empty vector) and the maximum
    /// element count is 4.
    fn vec7c2_len(i: i32) -> usize {
        (i % 5) as usize
    }

    /// Element tag of entry `i`, slot `j`: cycles through every string length
    /// class ROOT frames differently (empty, short ASCII, multi-byte UTF-8,
    /// longer than 255 bytes via the `0xFF` escape + 4-byte BE length path)
    /// plus a plain entry-dependent value.
    fn hit7c2_tag(i: i32, j: usize) -> String {
        match (i + j as i32) % 5 {
            0 => String::new(),
            1 => "hi".to_string(),
            2 => "h\u{e9}llo \u{1f680}".to_string(),
            3 => "x".repeat(300),
            _ => format!("h{}-{}", i, j),
        }
    }

    /// Expected `Hit7c2D` element of entry `i`, slot `j` (shared by the
    /// compiled ROOT reader and the oxyroot read-back so both sides compute
    /// the same expectation; every float is exactly representable in `f32`).
    fn hit7c2d_value(i: i32, j: usize) -> Hit7c2D {
        Hit7c2D {
            det: i * 17 + j as i32 * 3 - 5,
            edep: (i as f32) * 0.5 + (j as f32) * 0.25,
            pos: [0.1, 0.2],
            tag: hit7c2_tag(i, j),
        }
    }

    /// The element struct of the Lot 7c-2 differential test: one primitive
    /// scalar, a `float[2]` and a `std::string` (the string column exercises
    /// the `TStreamerSTLstring` framing of a `kSTLMemberNode`). Field
    /// indices: `0 = det`, `1 = edep`, `2 = pos`, `3 = tag`.
    #[derive(Marshaler, Debug, PartialEq)]
    #[oxyroot(class_name = "Hit7c2D")]
    struct Hit7c2D {
        det: i32,
        edep: f32,
        pos: [f32; 2],
        tag: String,
    }

    /// The nested holder of the Lot 7c-2 differential test.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Mid7c2D")]
    struct Mid7c2D {
        mid_id: i32,
        sub_hits: Vec<Hit7c2D>,
    }

    /// The top-level struct of the Lot 7c-2 differential test.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "VecEvt7c2D")]
    struct VecEvt7c2D {
        id: i32,
        hits: Vec<Hit7c2D>,
        mid: Mid7c2D,
    }

    /// Expected `VecEvt7c2D` value of entry `i` (shared by the compiled ROOT
    /// reader and the oxyroot read-back so both sides compute the same
    /// expectation): the vector length cycles `0..4`, `mid.sub_hits` uses the
    /// element slots offset by one so both columns are distinguished.
    fn vec_evt7c2d_value(i: i32) -> VecEvt7c2D {
        let n = vec7c2_len(i);
        VecEvt7c2D {
            id: i * 13 - 42,
            hits: (0..n).map(|j| hit7c2d_value(i, j)).collect(),
            mid: Mid7c2D {
                mid_id: i * 19 + 7,
                sub_hits: (0..n).map(|j| hit7c2d_value(i, j + 1)).collect(),
            },
        }
    }

    /// Largest element count written by any entry of [`vec_evt7c2d_value`]
    /// for the first `n` entries: the `fMaximum` of every `kSTLNode` /
    /// `kSTLMemberNode` branch.
    fn vec7c2_max_len(n: i32) -> i32 {
        (0..n).map(|i| vec7c2_len(i) as i32).max().unwrap_or(0)
    }

    /// The expected `VecEvt7c2D` values of entries `0..n` (the read-back
    /// expectation, built from [`vec_evt7c2d_value`]).
    fn vec7c2d_expectations(n: i32) -> Vec<VecEvt7c2D> {
        (0..n).map(vec_evt7c2d_value).collect()
    }

    /// One value of a `kSTLMemberNode` / `kSTLNode` column entry, decoded
    /// from the basket buffer of one entry.
    #[derive(Clone, Debug)]
    enum ColVal {
        I32(i32),
        F32(f32),
        Str(String),
    }

    /// Column kind of a `kSTLMemberNode` / `kSTLNode` entry decode.
    #[derive(Clone, Copy)]
    enum ColKind {
        /// The bare big-endian `i32` of a `kSTLNode` count column or of a
        /// primitive `kSTLMemberNode` column.
        I32,
        /// A 4-byte float `kSTLMemberNode` column value.
        F32,
        /// One element of a `String` `kSTLMemberNode` column entry. Each
        /// entry basket slice carries its own `TStreamerSTLstring` block
        /// (`[masked u32 count][00][0A][n bare TString]`), including when the
        /// vector is empty (6 bytes `40 00 00 02 00 0a`).
        Str,
    }

    /// Decode ONE entry of a column branch into its values.
    ///
    /// An entry whose basket slice holds ZERO bytes (a primitive
    /// `kSTLMemberNode` column of an entry with an empty vector) yields no
    /// value instead of an error: oxyroot records the basket offset of every
    /// entry, so an empty entry is a valid 0-byte basket slice.
    fn decode_col(
        r: &mut oxyroot::RBuffer,
        kind: ColKind,
    ) -> oxyroot::MarshallerResult<Vec<ColVal>> {
        if r.is_empty() {
            return Ok(Vec::new());
        }
        match kind {
            ColKind::I32 => {
                // A primitive `kSTLMemberNode` column packs ONE i32 per
                // vector element: read every 4-byte block of the window.
                // (The `kSTLNode` count column window is exactly 4 bytes.)
                let mut out = Vec::with_capacity((r.len() / 4) as usize);
                while r.len() >= 4 {
                    out.push(ColVal::I32(r.read_i32()?));
                }
                Ok(out)
            }
            ColKind::F32 => {
                // A `[T; N]` column packs N floats per element: read every
                // 4-byte block of the window until it ends.
                let mut out = Vec::with_capacity((r.len() / 4) as usize);
                while r.len() >= 4 {
                    out.push(ColVal::F32(r.read_f32()?));
                }
                Ok(out)
            }
            ColKind::Str => {
                // `TStreamerSTLstring` block PER ENTRY (even when the vector
                // is empty): `[masked u32 count][00][0A][n bare TString]`,
                // exactly the framing of `WBuffer::write_stl_member_strings`.
                // There is NO element-count field: the bare TStrings follow
                // the marker until the entry slice ends, so the block is
                // consumed one TString at a time while bytes remain.
                let _count = r.read_u32()?;
                let m1 = r.read_u8()?;
                let m2 = r.read_u8()?;
                assert_eq!((m1, m2), (0x00, 0x0A), "String column entry marker");
                let mut out = Vec::new();
                while !r.is_empty() {
                    out.push(ColVal::Str(r.read_string()?.to_string()));
                }
                Ok(out)
            }
        }
    }

    /// Decode ONE column of the Lot 7c-2 split hierarchy.
    ///
    /// `name` is resolved through the recursive [`oxyroot::ReaderTree::
    /// branch`] lookup; `has_stl_string_header` tells [`decode_col`] whether
    /// the basket windows keep the `TStreamerSTLstring` count marker (the raw
    /// [`oxyroot::Branch::get_baskets`] path does, `Branch::get_basket`
    /// strips it). One item per basket entry; `None` entries carry the
    /// per-entry decode error.
    fn col_vals(tree: &oxyroot::ReaderTree, name: &str, kind: ColKind) -> Result<Vec<Vec<ColVal>>> {
        let b = tree
            .branch(name)
            .with_context(|| format!("no child branch {name}"))?;
        let out = b
            .get_basket(|r| decode_col(r, kind))
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
        Ok(out)
    }

    /// Like [`col_vals`] but flattens the per-entry decodes into one value
    /// vector.
    fn col_values(tree: &oxyroot::ReaderTree, name: &str, kind: ColKind) -> Result<Vec<ColVal>> {
        Ok(col_vals(tree, name, kind)?.into_iter().flatten().collect())
    }

    /// `i32` column values (the `kSTLNode` count columns and the primitive
    /// `kSTLMemberNode` columns).
    fn i32_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<i32>> {
        Ok(col_values(tree, name, ColKind::I32)?
            .into_iter()
            .map(|v| match v {
                ColVal::I32(v) => v,
                other => panic!("column {name} yielded {other:?}"),
            })
            .collect())
    }

    /// `f32` column values (the primitive / `[T; N]` `kSTLMemberNode`
    /// columns).
    fn f32_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<f32>> {
        Ok(col_values(tree, name, ColKind::F32)?
            .into_iter()
            .map(|v| match v {
                ColVal::F32(v) => v,
                other => panic!("column {name} yielded {other:?}"),
            })
            .collect())
    }

    /// `String` column values (a `kSTLMemberNode` `String` column; each entry
    /// basket slice carries its own `TStreamerSTLstring` block).
    fn str_col(tree: &oxyroot::ReaderTree, name: &str) -> Result<Vec<String>> {
        Ok(col_values(tree, name, ColKind::Str)?
            .into_iter()
            .map(|v| match v {
                ColVal::Str(v) => v,
                other => panic!("column {name} yielded {other:?}"),
            })
            .collect())
    }

    /// Plain C++ struct definitions of the Lot 7c-2 differential test,
    /// emitted as `VecEvt7c2DDict.h` for `rootcling`, matching the Rust
    /// structs field-for-field (same order, same types; innermost first).
    /// They carry **no** `ClassDef` macro (the `LinkDef` pragmas generate
    /// the dictionary from the plain structs, whose `TClass::GetCheckSum()`
    /// equals the foreign-class checksum oxyroot writes).
    const VEC7C2D_DICT_H: &str = r#"#include "TObject.h"
#include <vector>
#include <string>

struct Hit7c2D {
   Int_t det;
   Float_t edep;
   Float_t pos[2];
   std::string tag;
};

struct Mid7c2D {
   Int_t mid_id;
   std::vector<Hit7c2D> sub_hits;
};

struct VecEvt7c2D {
   Int_t id;
   std::vector<Hit7c2D> hits;
   Mid7c2D mid;
};
"#;

    /// `rootcling` LinkDef for `VecEvt7c2DDict.h`: every struct level is
    /// dictionary-ized so ROOT verifies the checksum of each one.
    const VEC7C2D_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class Hit7c2D+;
#pragma link C++ class Mid7c2D+;
#pragma link C++ class VecEvt7c2D+;
#endif
"#;

    /// C++ source of the compiled Lot 7c-2 reader binary, written as
    /// `reader7c2.C` and compiled together with the generated dictionary. It
    /// installs a strict warning handler (any ROOT warning captured while
    /// opening + reading the file fails the run, mirroring the
    /// `SetErrorHandler` discipline of the cling macros), then checks the
    /// entry count, the whole struct through `SetBranchAddress` (every
    /// `Vec<Inner>` member compared element by element), the `kSTLNode`
    /// count columns and every `kSTLMemberNode` column through
    /// `TTreeReader`, the `kSTLMemberNode` metadata (`fType = 41`,
    /// `fSplitLevel = 0`, non-null in-memory `GetBranchCount()`,
    /// `GetMaximum()` on branches AND leaves = the max element count) and
    /// the on-file `TStreamerInfo` checksum parity for every struct level
    /// against ROOT's own `TClass::GetCheckSum()` (never hardcoded).
    ///
    /// `{N}` is the expected entry count, `{BRANCH}` the branch name,
    /// `{P}` the child-name prefix (`evt_dot.` for a branch named
    /// `evt_dot.`, empty for `evt` — ROOT `Unroll` names children
    /// `<parent>.<field>` only when the parent name ends with a dot),
    /// `{MAX}` the expected maximum element count and `{BASKETS}` the
    /// optional multi-basket assertion.
    const VEC7C2D_READER_CPP: &str = r##"#include "VecEvt7c2DDict.h"
#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TBranchElement.h"
#include "TClass.h"
#include "TList.h"
#include "TObjString.h"
#include "TSystem.h"
#include "TError.h"
#include "TMath.h"
#include "TVirtualStreamerInfo.h"
#include "TTreeReader.h"
#include "TTreeReaderValue.h"
#include <vector>
#include "TTreeReaderArray.h"
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

static TList *g_warnings = 0;
static TTree *g_tree = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static std::string hit7c2d_tag(Long64_t i, Int_t j) {
   switch (((Int_t)(i + j)) % 5) {
      case 0: return "";
      case 1: return "hi";
      case 2: return "h\xC3\xA9llo \xF0\x9F\x9A\x80";
      case 3: return std::string(300, 'x');
      default: return Form("h%lld-%d", (Long64_t)i, j);
   }
}

static Hit7c2D hit7c2d_value(Long64_t i, Int_t j) {
   Hit7c2D h;
   h.det = (Int_t)i * 17 + j * 3 - 5;
   h.edep = (Float_t)((Float_t)i * 0.5 + (Float_t)j * 0.25);
   h.pos[0] = 0.1f;
   h.pos[1] = 0.2f;
   h.tag = hit7c2d_tag(i, j);
   return h;
}

static Int_t vec7c2d_len(Long64_t i) { return (Int_t)(i % 5); }

static bool check_hit(const Hit7c2D &h, const Hit7c2D &e, const char *what, Long64_t i) {
   if (h.det != e.det) {
      printf("VERIFY: %s[%lld].det = %d != %d\n", what, (Long64_t)i, h.det, e.det);
      return false;
   }
   if (TMath::Abs(h.edep - e.edep) > 1e-6) {
      printf("VERIFY: %s[%lld].edep = %g != %g\n", what, (Long64_t)i, (Double_t)h.edep, (Double_t)e.edep);
      return false;
   }
   if (TMath::Abs(h.pos[0] - e.pos[0]) > 1e-6 || TMath::Abs(h.pos[1] - e.pos[1]) > 1e-6) {
      printf("VERIFY: %s[%lld].pos = [%g, %g] != [%g, %g]\n", what, (Long64_t)i,
             (Double_t)h.pos[0], (Double_t)h.pos[1], (Double_t)e.pos[0], (Double_t)e.pos[1]);
      return false;
   }
   if (h.tag != e.tag) {
      printf("VERIFY: %s[%lld].tag = '%s' != '%s'\n", what, (Long64_t)i, h.tag.c_str(), e.tag.c_str());
      return false;
   }
   return true;
}

/// Check one entry's `hits` vector against the shared expectation.
/// `offset` is the element-slot offset of the vector (`mid.sub_hits` uses
/// slot `j + 1` so both columns are distinguished).
static bool check_hits_vector(const std::vector<Hit7c2D> &v, Long64_t i, Int_t offset) {
   Int_t n = vec7c2d_len(i);
   if ((Int_t)v.size() != n) {
      printf("VERIFY: vector[%lld].size() = %d != %d\n", (Long64_t)i, (Int_t)v.size(), n);
      return false;
   }
   for (Int_t j = 0; j < n; j++) {
      Hit7c2D e = hit7c2d_value(i, j + offset);
      if (!check_hit(v[j], e, "vector", i)) return false;
   }
   return true;
}

static bool check_entries(TTree *tree) {
   // --- whole-struct access: the split parent branch, filled as one object.
   VecEvt7c2D *v = 0;
   tree->SetBranchAddress("{BRANCH}", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         return false;
      }
      if (!v) {
         printf("VERIFY: {BRANCH}[%lld] is null\n", (Long64_t)i);
         return false;
      }
      if (v->id != (Int_t)i * 13 - 42) {
         printf("VERIFY: {BRANCH}[%lld].id = %d != %d\n", (Long64_t)i, v->id, (Int_t)i * 13 - 42);
         return false;
      }
      if (!check_hits_vector(v->hits, i, 0)) return false;
      if (v->mid.mid_id != (Int_t)i * 19 + 7) {
         printf("VERIFY: {BRANCH}[%lld].mid.mid_id = %d != %d\n", (Long64_t)i, v->mid.mid_id, (Int_t)i * 19 + 7);
         return false;
      }
      if (!check_hits_vector(v->mid.sub_hits, i, 1)) return false;
   }

{BASKETS}
   return true;
}

static bool check_streamers(TFile *file) {
   // On-file TStreamerInfo checksums must equal ROOT's computed checksums
   // for EVERY struct level (schema-evolution parity; never hardcoded — ROOT
   // computes them). The `kSTLNode` count branches carry the ENCLOSING
   // struct, the `kSTLMemberNode` columns the ELEMENT struct, and the elided
   // `mid.mid_id` leaf the `Mid` struct, so each level is checked through one
   // branch of that level.
   struct Level { const char *name; TBranch *branch; };
   Level levels[] = {
      { "VecEvt7c2D", g_tree->GetBranch("{BRANCH}") },
#if {SPLIT_CHECKS}
      // The `Mid`/`Hit` checksums are only checked through a branch of their
      // own level in the SPLIT hierarchy: the elided `mid.mid_id` leaf and
      // the `kSTLMemberNode` column. At `split_level = 1` the `mid` and
      // `hits` members are single unsplit leaves and the top-level
      // `VecEvt7c2D` check above still validates the on-file streamers.
      { "Mid7c2D", g_tree->GetBranch("{P}mid.mid_id") },
      { "Hit7c2D", g_tree->GetBranch("{P}hits.det") },
#endif
   };
   for (const Level &lv : levels) {
      TClass *cls = TClass::GetClass(lv.name);
      if (!cls) {
         printf("VERIFY: no TClass %s\n", lv.name);
         return false;
      }
      if (!lv.branch) {
         printf("VERIFY: no branch for %s\n", lv.name);
         return false;
      }
      TBranchElement *be = (TBranchElement*)lv.branch;
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch %s has no streamer info\n", lv.name);
         return false;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u (%s)\n",
                info->GetCheckSum(), cls->GetCheckSum(), lv.name);
         return false;
      }
      if (strcmp(info->GetName(), lv.name) != 0) {
         printf("VERIFY: on-file streamer info name '%s' != %s\n", info->GetName(), lv.name);
         return false;
      }
   }
   return true;
}

/// Assert the ROOT `kSTLMemberNode` metadata of one column branch.
static bool check_member_branch(const char *name, TBranch *b) {
   if (!b) {
      printf("VERIFY: no branch %s\n", name);
      return false;
   }
   TBranchElement *be = (TBranchElement*)b;
   if (be->GetType() != TBranchElement::kSTLMemberNode) {
      printf("VERIFY: %s branch type %d != kSTLMemberNode\n", name, (Int_t)be->GetType());
      return false;
   }
   if (b->GetSplitLevel() != 0) {
      printf("VERIFY: %s GetSplitLevel() %d != 0\n", name, b->GetSplitLevel());
      return false;
   }
   if (!be->GetBranchCount()) {
      printf("VERIFY: %s GetBranchCount() is null\n", name);
      return false;
   }
   if (be->GetMaximum() != {MAX}) {
      printf("VERIFY: %s GetMaximum() %d != {MAX}\n", name, be->GetMaximum());
      return false;
   }
   // The LEAF must report the same maximum (ROOT `TLeafElement::GetMaximum()`
   // delegates to the owning branch, `TLeafElement.h:57`).
   if (!b->GetListOfLeaves() || b->GetListOfLeaves()->GetEntriesFast() != 1) {
      printf("VERIFY: %s has %d leaves, expected 1\n", name,
             b->GetListOfLeaves() ? b->GetListOfLeaves()->GetEntriesFast() : -1);
      return false;
   }
   TLeaf *leaf = (TLeaf*)b->GetListOfLeaves()->At(0);
   if (leaf->GetMaximum() != {MAX}) {
      printf("VERIFY: %s leaf GetMaximum() %d != {MAX}\n", name, leaf->GetMaximum());
      return false;
   }
   return true;
}

static bool check_metadata(TTree *tree) {
   TBranch *bp = tree->GetBranch("{BRANCH}");
   if (!bp) {
      printf("VERIFY: no split parent branch {BRANCH}\n");
      return false;
   }
   if (bp->GetSplitLevel() < 1) {
      printf("VERIFY: {BRANCH} GetSplitLevel() %d < 1\n", bp->GetSplitLevel());
      return false;
   }

   // The `kSTLNode` count branches: `hits` and `mid.sub_hits`.
   TBranch *bstl = tree->GetBranch("{P}hits");
   if (!bstl) {
      printf("VERIFY: no kSTLNode branch hits\n");
      return false;
   }
   TBranchElement *bestl = (TBranchElement*)bstl;
   if (bestl->GetType() != TBranchElement::kSTLNode) {
      printf("VERIFY: hits branch type %d != kSTLNode\n", (Int_t)bestl->GetType());
      return false;
   }
   if (bstl->GetSplitLevel() != 98) {
      printf("VERIFY: hits GetSplitLevel() %d != 98\n", bstl->GetSplitLevel());
      return false;
   }
   // The `kSTLNode` counter branch IS the element-count branch: it has NO
   // branch count of its own (a counter pointing at itself would be circular).
   // ROOT's own writer leaves `fBranchCount` null on the counter branch and
   // never reconstructs it on the read path (verified against a ROOT 6.40.06
   // reference file: `hits` reports `GetBranchCount() == nullptr`, while every
   // `kSTLMemberNode` child reports a non-null counter — checked below in
   // `check_member_branch`). oxyroot writes nil there too, so this must stay
   // null on both sides.
   if (bestl->GetBranchCount()) {
      printf("VERIFY: hits (kSTLNode counter) GetBranchCount() must be null\n");
      return false;
   }
   if (bestl->GetMaximum() != {MAX}) {
      printf("VERIFY: hits GetMaximum() %d != {MAX}\n", bestl->GetMaximum());
      return false;
   }
   if (!bstl->GetListOfLeaves() || bstl->GetListOfLeaves()->GetEntriesFast() != 1) {
      printf("VERIFY: hits has %d leaves, expected 1\n",
             bstl->GetListOfLeaves() ? bstl->GetListOfLeaves()->GetEntriesFast() : -1);
      return false;
   }
   TLeaf *stlleaf = (TLeaf*)bstl->GetListOfLeaves()->At(0);
   if (stlleaf->GetMaximum() != {MAX}) {
      printf("VERIFY: hits leaf GetMaximum() %d != {MAX}\n", stlleaf->GetMaximum());
      return false;
   }

   // The `kSTLMemberNode` columns of `hits` and of `mid.sub_hits`.
   const char *cols[] = {
      "{P}hits.det", "{P}hits.edep", "{P}hits.pos[2]", "{P}hits.tag",
      "{P}mid.sub_hits.det", "{P}mid.sub_hits.edep", "{P}mid.sub_hits.pos[2]", "{P}mid.sub_hits.tag",
   };
   for (const char *c : cols) {
      if (!check_member_branch(c, tree->GetBranch(c))) return false;
   }
   return true;
}

/// Columnar access: the `kSTLNode` count column and every `kSTLMemberNode`
/// column read back through `TTreeReader`.
static bool check_columns(TTree *tree) {
   TTreeReader reader(tree);
   TTreeReaderArray<Int_t> rhits_(reader, "{P}hits_");
   TTreeReaderArray<Int_t> rdet(reader, "{P}hits.det");
   TTreeReaderArray<Float_t> rededep(reader, "{P}hits.edep");
   TTreeReaderArray<Float_t> rposx(reader, "{P}hits.pos");
   TTreeReaderArray<Float_t> rposy(reader, "{P}hits.pos");
   TTreeReaderArray<std::string> rtag(reader, "{P}hits.tag");
   TTreeReaderArray<Int_t> rsub_(reader, "{P}mid.sub_hits_");
   TTreeReaderArray<Int_t> rsubdet(reader, "{P}mid.sub_hits.det");
   TTreeReaderArray<Float_t> rsubedep(reader, "{P}mid.sub_hits.edep");
   TTreeReaderArray<std::string> rsubtag(reader, "{P}mid.sub_hits.tag");
   Long64_t off_h = 0, off_s = 0;
   while (reader.Next()) {
      Long64_t i = reader.GetCurrentEntry();
      Int_t n = vec7c2d_len(i);
      if ((Int_t)rhits_.GetSize() != 1 || rhits_[0] != n) {
         printf("VERIFY: hits_[%lld] count = %d != %d\n", (Long64_t)i,
                (Int_t)rhits_.GetSize(), n);
         return false;
      }
      if ((Int_t)rsub_.GetSize() != 1 || rsub_[0] != n) {
         printf("VERIFY: mid.sub_hits_[%lld] count = %d != %d\n", (Long64_t)i,
                (Int_t)rsub_.GetSize(), n);
         return false;
      }
      if ((Int_t)rdet.GetSize() != n || (Int_t)rededep.GetSize() != n ||
          (Int_t)rtag.GetSize() != n) {
         printf("VERIFY: hits[%lld] column sizes %d/%d/%d != %d\n", (Long64_t)i,
                (Int_t)rdet.GetSize(), (Int_t)rededep.GetSize(), (Int_t)rtag.GetSize(), n);
         return false;
      }
      if ((Int_t)rsubdet.GetSize() != n || (Int_t)rsubedep.GetSize() != n ||
          (Int_t)rsubtag.GetSize() != n) {
         printf("VERIFY: mid.sub_hits[%lld] column sizes %d/%d/%d != %d\n", (Long64_t)i,
                (Int_t)rsubdet.GetSize(), (Int_t)rsubedep.GetSize(), (Int_t)rsubtag.GetSize(), n);
         return false;
      }
      for (Int_t j = 0; j < n; j++) {
         Hit7c2D e = hit7c2d_value(i, j);
         Hit7c2D es = hit7c2d_value(i, j + 1);
         if (rdet[off_h + j] != e.det || TMath::Abs(rededep[off_h + j] - e.edep) > 1e-6 ||
             TMath::Abs(rposx[2 * (off_h + j)] - e.pos[0]) > 1e-6 ||
             TMath::Abs(rposy[2 * (off_h + j) + 1] - e.pos[1]) > 1e-6 ||
             rtag[off_h + j] != e.tag) {
            printf("VERIFY: hits[%lld][%d] column mismatch\n", (Long64_t)i, j);
            return false;
         }
         if (rsubdet[off_s + j] != es.det ||
             TMath::Abs(rsubedep[off_s + j] - es.edep) > 1e-6 ||
             rsubtag[off_s + j] != es.tag) {
            printf("VERIFY: mid.sub_hits[%lld][%d] column mismatch\n", (Long64_t)i, j);
            return false;
         }
      }
      off_h += n;
      off_s += n;
   }
   return true;
}

int main() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);

   TFile *file = TFile::Open("o.root", "READ");
   if (!file || file->IsZombie()) {
      printf("VERIFY: cannot open o.root\n");
      return 1;
   }
   TTree *tree = (TTree*)file->Get("mytree");
   if (!tree) {
      printf("VERIFY: no tree mytree\n");
      return 1;
   }
   if (tree->GetEntries() != {N}) {
      printf("VERIFY: entry count %lld != {N}\n", (Long64_t)tree->GetEntries());
      return 1;
   }
   g_tree = tree;
   if (!check_entries(tree)) return 1;
#if {SPLIT_CHECKS}
   if (!check_metadata(tree)) return 1;
   if (!check_columns(tree)) return 1;
#endif
   if (!check_streamers(file)) return 1;
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      return 1;
   }
   g_warnings = 0;
   printf("VERIFY: OK\n");
   file->Close();
   return 0;
}
"##;

    /// Multi-basket assertion for the Lot 7c-2 test: every LEAF branch of the
    /// hierarchy (the `evt` children, the `kSTLNode` count branches and their
    /// `kSTLMemberNode` columns) must carry more than one basket
    /// (`GetWriteBasket() > 1`); the `mid` `kObjectNode` and the `hits` /
    /// `mid.sub_hits` `kSTLNode` containers are only checked for their
    /// recursive children.
    const VEC7C2D_BASKET_SNIPPET: &str = r#"   {
      TBranch *bp = tree->GetBranch("{BRANCH}");
      TIter bit(bp->GetListOfBranches());
      TBranch *cb;
      while ((cb = (TBranch*)bit.Next())) {
         TBranchElement *ce = (TBranchElement*)cb;
         Bool_t is_node = (ce->GetType() == TBranchElement::kObjectNode ||
                           ce->GetType() == TBranchElement::kSTLNode);
         if (!is_node && cb->GetWriteBasket() <= 1) {
            printf("VERIFY: child %s has %d baskets, expected > 1\n", cb->GetName(), cb->GetWriteBasket());
            return 1;
         }
         TIter bit2(cb->GetListOfBranches());
         TBranch *gc;
         while ((gc = (TBranch*)bit2.Next())) {
            if (gc->GetWriteBasket() <= 1) {
               printf("VERIFY: grandchild %s has %d baskets, expected > 1\n", gc->GetName(), gc->GetWriteBasket());
               return 1;
            }
         }
      }
   }
"#;

    /// Write a `VecEvt7c2D` split branch at the given split level and basket
    /// size, verify the whole hierarchy through the oxyroot read-back, and
    /// verify the file in a **compiled** ROOT reader (the Lot 7b harness
    /// pattern): whole-struct `SetBranchAddress`, the `kSTLNode` count column
    /// and every `kSTLMemberNode` column through `TTreeReader`, the
    /// `kSTLMemberNode` metadata (`fType = 41`, `fSplitLevel = 0`,
    /// `GetBranchCount()`, `GetMaximum()` on branches AND leaves), on-file
    /// `TStreamerInfo` checksum parity for every struct level against ROOT's
    /// own `TClass::GetCheckSum()` (never hardcoded) and zero captured ROOT
    /// warnings.
    ///
    /// Shared body of [`write_custom_struct_split_vec_nested`] (default
    /// basket size, `split_level = 99`) and
    /// [`write_custom_struct_split_vec_nested_multibasket`] (256-byte
    /// baskets forcing several baskets on every column).
    fn write_vec7c2_case(
        name: &str,
        branch_name: &str,
        split_level: i32,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split(
                    branch_name,
                    (0..n_entries).map(vec_evt7c2d_value),
                    split_level,
                )
                .context("new_branch_with_split")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: every entry's `hits` / `mid.sub_hits` vector
        // rebuilt from its columns (the `kSTLNode` count column, the
        // concatenated primitive / `[T; N]` columns and the
        // `TStreamerSTLstring` framed string column), and compared to the
        // same expectation the ROOT reader computes. This only applies to the
        // SPLIT hierarchy (`split_level >= 2`): at `split_level = 1` the
        // `Vec<Inner>` members stay single unsplit leaves, which the oxyroot
        // reader does not decode (whole-struct reads are a ROOT-side
        // verification there).
        if split_level >= 2 {
            let mut f = oxyroot::RootFile::open(&path)
                .with_context(|| format!("open {}", path.display()))?;
            let tree = f.get_tree("mytree")?;
            assert_eq!(tree.entries(), n_entries as i64, "entry count");
            // ROOT `Unroll` naming (probe-confirmed): a parent name without a
            // trailing dot yields bare child names (`"evt"` -> `"id"`,
            // `"hits"`), a parent name ending with a dot yields `<parent>.<field>`
            // (`"evt_dot."` -> `"evt_dot.id"`, `"evt_dot.mid.sub_hits"`).
            let child = |field: &str| -> String {
                if branch_name.ends_with('.') {
                    format!("{}{}", branch_name, field)
                } else {
                    field.to_string()
                }
            };

            // The `kSTLNode` count columns and the fixed-width leaf columns are
            // decoded through the recursive branch lookup. The count column is the
            // `kSTLNode` branch's own basket payload (the bare big-endian element
            // count); its branch NAME is the field name (`hits`,
            // `mid.sub_hits`) while its LEAF name carries ROOT's `_` suffix
            // (`hits_`, `mid.sub_hits_`).
            //
            // The `kSTLMemberNode` columns CANNOT go through `Branch::get_basket`:
            // oxyroot attaches the member columns as sub-branches of the
            // `kSTLNode` (ROOT `TBranchElement::Unroll` does the same), and
            // `get_basket` of a branch with sub-branches and <= 1 leaf zips the
            // CHILDREN's baskets (the `ZiperBranches` path) instead of decoding
            // the branch's own payload. They are decoded per basket through
            // [`oxyroot::Branch::get_baskets`] instead, one basket window per
            // entry.
            let ids = i32_col(&tree, &child("id"))?;
            let mid_ids = i32_col(&tree, &child("mid.mid_id"))?;
            let counts = i32_col(&tree, &child("hits"))?;
            let sub_counts = i32_col(&tree, &child("mid.sub_hits"))?;
            // The `kSTLMemberNode` columns of `hits` (field index in `Hit7c2D`:
            // `0 = det`, `1 = edep`, `2 = pos`, `3 = tag`).
            let dets = i32_col(&tree, &child("hits.det"))?;
            let edeps = f32_col(&tree, &child("hits.edep"))?;
            let poss = f32_col(&tree, &child("hits.pos[2]"))?;
            let tags = str_col(&tree, &child("hits.tag"))?;
            // The same columns for `mid.sub_hits` (element slots offset by one).
            let sub_dets = i32_col(&tree, &child("mid.sub_hits.det"))?;
            let sub_edeps = f32_col(&tree, &child("mid.sub_hits.edep"))?;
            let sub_tags = str_col(&tree, &child("mid.sub_hits.tag"))?;

            assert_eq!(counts.len(), n_entries as usize, "hits count");
            assert_eq!(sub_counts.len(), n_entries as usize, "sub count");
            assert_eq!(ids.len(), n_entries as usize, "id count");
            assert_eq!(mid_ids.len(), n_entries as usize, "mid id count");

            // Rebuild every entry's vector from its columns.
            let expected = vec7c2d_expectations(n_entries);
            let mut off_h = 0usize;
            let mut off_s = 0usize;
            for (idx, e) in expected.iter().enumerate() {
                let i = idx as i32;
                let n = vec7c2_len(i);
                assert_eq!(counts[idx], n as i32, "hits count[{}]", i);
                assert_eq!(sub_counts[idx], n as i32, "sub count[{}]", i);
                assert_eq!(ids[idx], e.id, "id[{}]", i);
                assert_eq!(mid_ids[idx], e.mid.mid_id, "mid.mid_id[{}]", i);

                let mut hits = Vec::with_capacity(n);
                let mut subs = Vec::with_capacity(n);
                for j in 0..n {
                    hits.push(Hit7c2D {
                        det: dets[off_h + j],
                        edep: edeps[off_h + j],
                        pos: [poss[2 * (off_h + j)], poss[2 * (off_h + j) + 1]],
                        tag: tags[off_h + j].clone(),
                    });
                    subs.push(Hit7c2D {
                        det: sub_dets[off_s + j],
                        edep: sub_edeps[off_s + j],
                        pos: [0.1, 0.2],
                        tag: sub_tags[off_s + j].clone(),
                    });
                }
                off_h += n;
                off_s += n;
                assert_eq!(hits, e.hits, "hits[{}]", i);
                assert_eq!(subs, e.mid.sub_hits, "mid.sub_hits[{}]", i);
            }
            assert_eq!(off_h, dets.len(), "every `det` value belongs to an entry");
            assert_eq!(off_s, sub_dets.len(), "every sub `det` value is used");
            assert_eq!(off_h, tags.len(), "every tag value is used");
            assert_eq!(off_s, sub_tags.len(), "every sub tag value is used");
            drop(tree);
            drop(f);
        }

        // (b) ROOT verification through a compiled dictionary + reader binary.
        let dict_h = case.join("VecEvt7c2DDict.h");
        let linkdef = case.join("LinkDef.h");
        fs::write(&dict_h, VEC7C2D_DICT_H).context("write VecEvt7c2DDict.h")?;
        fs::write(&linkdef, VEC7C2D_LINKDEF).context("write LinkDef.h")?;

        // ROOT `Unroll` naming (probe-confirmed): a parent name WITHOUT a
        // trailing dot yields bare child names (`"evt"` -> `"id"`,
        // `"hits"`), a parent name ending with a dot yields
        // `<parent>.<field>` (`"evt_dot."` -> `"evt_dot.id"`). `{P}` is the
        // child-name prefix injected into the reader template.
        let prefix = if branch_name.ends_with('.') {
            branch_name.to_string()
        } else {
            String::new()
        };
        let mut reader_src = VEC7C2D_READER_CPP
            .replace("{N}", &n_entries.to_string())
            .replace("{BRANCH}", branch_name)
            .replace("{P}", &prefix)
            // At `split_level = 1` the `Vec<Inner>` members stay single
            // unsplit leaves: there is no `kSTLNode`/`kSTLMemberNode`
            // hierarchy, so the split-specific metadata and columnar checks
            // are compiled out (the whole-struct and streamer checks remain
            // valid).
            .replace("{SPLIT_CHECKS}", if split_level >= 2 { "1" } else { "0" })
            .replace("{MAX}", &vec7c2_max_len(n_entries).to_string());
        // The basket snippet references the split branch through the
        // `{BRANCH}` placeholder; it must be substituted BEFORE the snippet
        // is spliced into the reader source (the template's own `{BRANCH}`
        // was already replaced above, and a later pass would not see the
        // spliced text).
        let baskets = if expect_baskets {
            VEC7C2D_BASKET_SNIPPET
                .replace("{BRANCH}", branch_name)
                .replace("{P}", &prefix)
        } else {
            String::new()
        };
        reader_src = reader_src.replace("{BASKETS}", &baskets);
        let reader_cpp = case.join("reader7c2.C");
        fs::write(&reader_cpp, reader_src).context("write reader7c2.C")?;

        let root_config = |arg: &str| -> Result<Vec<String>> {
            let out = Command::new("root-config")
                .arg(arg)
                .current_dir(&*case)
                .output()
                .with_context(|| format!("run root-config {}", arg))?;
            assert!(
                out.status.success(),
                "root-config {} failed (status {:?})\nstderr:\n{}",
                arg,
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .map(String::from)
                .collect())
        };
        let cxx = root_config("--cxx")?;
        let cxx = cxx.first().with_context(|| "root-config --cxx is empty")?;
        let cflags = root_config("--cflags")?;
        let libs = root_config("--libs")?;

        let dict_cxx = case.join("VecEvt7c2DDict_dict.cxx");
        let dict_rmf = case.join("libVecEvt7c2DDict.root");
        let rootcling = Command::new("rootcling")
            .args([
                "-f",
                dict_cxx
                    .to_str()
                    .context("dict_cxx path is not valid UTF-8")?,
                "-rmf",
                dict_rmf
                    .to_str()
                    .context("dict_rmf path is not valid UTF-8")?,
                dict_h.to_str().context("dict_h path is not valid UTF-8")?,
                linkdef
                    .to_str()
                    .context("linkdef path is not valid UTF-8")?,
            ])
            .current_dir(&*case)
            .output()
            .context("run rootcling")?;
        assert!(
            rootcling.status.success(),
            "rootcling failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            rootcling.status.code(),
            String::from_utf8_lossy(&rootcling.stdout),
            String::from_utf8_lossy(&rootcling.stderr)
        );

        let compile = |src: &Path, obj: &Path| -> Result<()> {
            let mut cmd = Command::new(cxx);
            cmd.arg("-fPIC")
                .args(&cflags)
                .arg("-c")
                .arg(src)
                .arg("-o")
                .arg(obj)
                .current_dir(&*case);
            let out = cmd
                .output()
                .with_context(|| format!("compile {}", src.display()))?;
            assert!(
                out.status.success(),
                "compiling {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                src.display(),
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(())
        };
        let dict_obj = case.join("VecEvt7c2DDict_dict.o");
        let reader_obj = case.join("reader7c2.o");
        compile(&dict_cxx, &dict_obj)?;
        compile(&reader_cpp, &reader_obj)?;
        let reader_bin = case.join("reader7c2");
        {
            let mut cmd = Command::new(cxx);
            cmd.arg(&reader_obj)
                .arg(&dict_obj)
                .args(&libs)
                .arg("-lRIO")
                .arg("-o")
                .arg(&reader_bin)
                .current_dir(&*case);
            let out = cmd.output().context("link reader7c2")?;
            assert!(
                out.status.success(),
                "linking reader7c2 failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let out = Command::new(&reader_bin)
            .current_dir(&*case)
            .output()
            .context("run reader7c2")?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let ok = out.status.success() && stdout.contains("VERIFY: OK");
        // The per-test directory is always removed (AC3: leave
        // `/tmp/rust/root_diff_write/` empty); the reader's stdout/stderr are
        // captured above so a mismatch is fully reported without leaking the
        // case directory.
        drop(case);
        assert!(
            ok,
            "reader7c2 reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            stdout,
            String::from_utf8_lossy(&out.stderr)
        );

        Ok(())
    }

    /// Split `Vec<Inner>` write at `split_level = 99` (default basket size):
    /// the `hits` and `mid.sub_hits` vectors split into `kSTLNode` +
    /// `kSTLMemberNode` hierarchies, verified by ROOT through the whole
    /// struct AND every columnar leaf branch.
    #[test]
    fn write_custom_struct_split_vec_nested() -> Result<()> {
        write_vec7c2_case(
            "write_custom_struct_split_vec_nested",
            "evt",
            99,
            40,
            None,
            false,
        )
    }

    /// Split `Vec<Inner>` write at `split_level = 99` with a 256-byte basket
    /// size: the columns overflow the small baskets many times over, so every
    /// leaf branch of the hierarchy must carry more than one basket
    /// (`GetWriteBasket() > 1`).
    #[test]
    fn write_custom_struct_split_vec_nested_multibasket() -> Result<()> {
        write_vec7c2_case(
            "write_custom_struct_split_vec_nested_multibasket",
            "evt_dot.",
            99,
            600,
            Some(256),
            true,
        )
    }

    /// Same write at `split_level = 1`: a `Vec<Inner>` member stays ONE
    /// unsplit leaf (`fType = 0`, `fStreamerType = 300`), verified by ROOT
    /// through the whole struct (the columnar `TTreeReader` checks are
    /// skipped: there is no `kSTLNode` hierarchy at level 1).
    #[test]
    fn write_custom_struct_split_vec_level_one() -> Result<()> {
        write_vec7c2_case(
            "write_custom_struct_split_vec_level_one",
            "evt",
            1,
            40,
            None,
            false,
        )
    }

    // -----------------------------------------------------------------------
    // Lot 6a: nested custom struct fields — a 3-level chain
    // `Outer -> Inner -> Leaf` written as ONE unsplit (`splitlevel = 0`)
    // `TBranchElement` branch, each nested level written through the ROOT
    // `WriteClassBuffer` per-entry framing
    // (`WBuffer::write_struct_nested_member`: `[masked u32 count][i16 class
    // version = 1][nested member sequence]`), verified entry-by-entry by ROOT
    // under both 6.32.24 and 6.40.06 with zero warnings/errors.
    //
    // `Inner` carries a `std::string` and a `std::vector<int>` member so the
    // nested level's own members are exercised too (proving
    // `write_struct_nested_member` is uniformly recursive), and BOTH nesting
    // levels (`Inner` inside `Outer` AND `Leaf` inside `Inner`) are verified
    // field-by-field.
    //
    // The on-file `TStreamerInfo` checksums must equal the checksums ROOT
    // computes for the same C++ classes (`TClass::GetCheckSum`) for EVERY
    // level, and the on-file `TStreamerObjectAny` elements must carry
    // `fType = 62` (`kAny`) with the exact `fSize` oxyroot records —
    // no hardcoded checksums: the parity is computed by ROOT itself.
    // -----------------------------------------------------------------------

    /// Innermost leaf struct of the 3-level nesting chain.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Leaf")]
    struct Leaf {
        tag: i32,
        d: f64,
    }

    /// Middle struct: a nested `Leaf` plus a `std::string` and a
    /// `std::vector<int>` member (the nested level's own members keep the
    /// regular in-struct framing inside the nested frame).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Inner")]
    struct Inner {
        id: i32,
        leaf: Leaf,
        lbl: String,
        vals: Vec<i32>,
    }

    /// Outer struct: a duplicated `Inner` (the same nested class name must
    /// collapse to ONE on-file record) plus a primitive.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Outer")]
    struct Outer {
        first: Inner,
        second: Inner,
        n: i32,
    }

    /// Expected value of `Outer` entry `i` (shared by the ROOT macros and the
    /// oxyroot read-back so both sides compute the same expectation).
    fn outer_value(i: i32) -> Outer {
        Outer {
            first: Inner {
                id: i * 13 - 1,
                leaf: Leaf {
                    tag: i * 7 + 3,
                    d: (i as f64) * 0.25 + 0.5,
                },
                lbl: match i % 4 {
                    0 => String::new(),
                    1 => "hi".to_string(),
                    2 => "h\u{e9}llo".to_string(),
                    _ => format!("entry-{}", i),
                },
                vals: (0..(i % 3)).map(|j| i * 31 + j).collect(),
            },
            second: Inner {
                id: i * 17 + 5,
                leaf: Leaf {
                    tag: i32::MIN + i,
                    d: f64::MAX,
                },
                lbl: String::new(),
                vals: Vec::new(),
            },
            n: i * 3 - 1,
        }
    }

    /// C++ struct definitions emitted inside the verify macro (first level
    /// first: `Leaf`, then `Inner`, then `Outer`), matching the Rust structs
    /// field-for-field (same order, same types). cling pre-includes
    /// `<string>` and `<vector>`.
    const NESTED_CPP: &str = r#"struct Leaf {
   Int_t tag;
   Double_t d;
};
struct Inner {
   Int_t id;
   Leaf leaf;
   std::string lbl;
   std::vector<int> vals;
};
struct Outer {
   Inner first;
   Inner second;
   Int_t n;
};
"#;

    /// Write an `Outer` struct branch (one unsplit `TBranchElement` with a
    /// 3-level nesting chain), verify every field of every entry in
    /// `oxyroot` and in a ROOT macro, and assert the on-file `TStreamerInfo`
    /// checksums and the `TStreamerObjectAny` element metadata (fType 62,
    /// exact fSize) for EVERY nesting level.
    ///
    /// Shared body of [`write_nested_struct_3_levels`] and
    /// [`write_nested_struct_multibasket`]; `basket_size` is `None` for the
    /// tree default (single basket) or `Some(256)` to force many baskets
    /// across the variable-length entries.
    fn write_outer_case(
        name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split("data", (0..n_entries).map(outer_value), 0)
                    .context("split 0 branch")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: exact entry count and exact per-entry
        // values. The struct is written as raw members (no per-entry
        // header), so the branch is read back through `get_basket` with a
        // manual decode mirroring the derive's marshal order: each nested
        // level is read with `read_struct_nested_member` (the mirror of
        // `write_struct_nested_member`, which verifies the masked byte count
        // and the class version), and the nested levels' own members with
        // the regular in-struct readers.
        //
        // `decode_middle` is a free function (not a closure) so the fn item
        // is `Copy` and can be passed by value to both nested members.
        fn decode_middle(r: &mut oxyroot::RBuffer) -> oxyroot::MarshallerResult<Inner> {
            let id = r.read_i32()?;
            let leaf = r.read_struct_nested_member(|r| {
                Ok(Leaf {
                    tag: r.read_i32()?,
                    d: r.read_f64()?,
                })
            })?;
            let lbl = r.read_stl_string_member()?;
            let vals = r.read_stl_vec_i32()?;
            Ok(Inner {
                id,
                leaf,
                lbl,
                vals,
            })
        }
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let vals: Vec<Outer> = tree
            .branch("data")
            .context("no branch data")?
            .get_basket(|r| {
                let first = r.read_struct_nested_member(decode_middle)?;
                let second = r.read_struct_nested_member(decode_middle)?;
                let n = r.read_i32()?;
                Ok(Outer { first, second, n })
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
        assert_eq!(vals.len(), n_entries as usize, "value count");
        for (i, v) in vals.iter().enumerate() {
            let e = outer_value(i as i32);
            assert_eq!(v.n, e.n, "data[{}].n", i);
            for (which, (got, exp)) in [
                ("first", (&v.first, &e.first)),
                ("second", (&v.second, &e.second)),
            ] {
                assert_eq!(got.id, exp.id, "data[{}].{}.id", i, which);
                assert_eq!(got.leaf.tag, exp.leaf.tag, "data[{}].{}.leaf.tag", i, which);
                assert_eq!(got.leaf.d, exp.leaf.d, "data[{}].{}.leaf.d", i, which);
                assert_eq!(got.lbl, exp.lbl, "data[{}].{}.lbl", i, which);
                assert_eq!(got.vals, exp.vals, "data[{}].{}.vals", i, which);
            }
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification with a top-level warning handler: every ROOT
        // warning captured while opening + reading fails the test (a checksum
        // mismatch in `BuildCheck` is reported as a warning), the on-file
        // `TStreamerInfo` checksums must equal the ROOT-computed values for
        // EVERY class of the chain, and the `TStreamerObjectAny` elements
        // must carry `fType = 62` with the exact recorded `fSize`.
        //
        // The warning handler must be declared at top level (cling does not
        // allow function definitions inside the macro body), and cling
        // segfaults when a top-level error handler is combined with a bare
        // `{ ... }` macro block, so all the verification logic lives in a
        // named `verify()` wrapper function that `root -l -b -q verify.C`
        // invokes automatically by filename — no explicit top-level call is
        // emitted (the pattern already used by the `write_vec_stl_*` tests).
        //
        // The struct definitions MUST be at the macro's top level, BEFORE
        // `void verify()`: a struct defined inside a function body is
        // compiled by cling into a real C++ object, which `SetBranchAddress`
        // then rejects ("is being passed a compiled object", ROOT cannot
        // emulate the I/O), while a top-level struct is interpreted by cling
        // and the branch reads back through the emulated TClass. (Isolated
        // with a minimal cling repro: same file, structs inside vs outside
        // the function.)
        let mut m = String::new();
        m.push_str(
            r#"#include "TError.h"
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
"#,
        );
        m.push_str(NESTED_CPP);
        m.push_str(
            r#"void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
        );
        m.push_str(&verify_prelude("o.root", n_entries as i64));
        m.push_str(
            r#"
   Outer *v = 0;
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
      Int_t e1i = (Int_t)i * 13 - 1;
      Int_t e1t = (Int_t)i * 7 + 3;
      Double_t e1d = (Double_t)i * 0.25 + 0.5;
      std::string e1l;
      switch ((Int_t)i % 4) {
         case 0: e1l = ""; break;
         case 1: e1l = "hi"; break;
         case 2: e1l = "h\xC3\xA9llo"; break;
         default: {
            char buf[64];
            snprintf(buf, sizeof(buf), "entry-%d", (Int_t)i);
            e1l = buf;
         }
      }
      if (v->first.id != e1i) {
         printf("VERIFY: data[%lld].first.id = %d != %d\n", (Long64_t)i, v->first.id, e1i);
         gSystem->Exit(1);
         return;
      }
      if (v->first.leaf.tag != e1t) {
         printf("VERIFY: data[%lld].first.leaf.tag = %d != %d\n", (Long64_t)i, v->first.leaf.tag, e1t);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->first.leaf.d - e1d) > 1e-12) {
         printf("VERIFY: data[%lld].first.leaf.d = %g != %g\n", (Long64_t)i, v->first.leaf.d, e1d);
         gSystem->Exit(1);
         return;
      }
      if (v->first.lbl != e1l) {
         printf("VERIFY: data[%lld].first.lbl = '%s' != '%s'\n", (Long64_t)i, v->first.lbl.c_str(), e1l.c_str());
         gSystem->Exit(1);
         return;
      }
      Int_t n1 = (Int_t)i % 3;
      if ((Int_t)v->first.vals.size() != n1) {
         printf("VERIFY: data[%lld].first.vals size %d != %d\n", (Long64_t)i, (Int_t)v->first.vals.size(), n1);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < n1; j++) {
         if (v->first.vals[j] != (Int_t)i * 31 + j) {
            printf("VERIFY: data[%lld].first.vals[%d] mismatch\n", (Long64_t)i, j);
            gSystem->Exit(1);
            return;
         }
      }
      Int_t e2i = (Int_t)i * 17 + 5;
      Int_t e2t = INT_MIN + (Int_t)i; // i32::MIN + i (wraps for large i)
      if (v->second.id != e2i) {
         printf("VERIFY: data[%lld].second.id = %d != %d\n", (Long64_t)i, v->second.id, e2i);
         gSystem->Exit(1);
         return;
      }
      if (v->second.leaf.tag != e2t) {
         printf("VERIFY: data[%lld].second.leaf.tag = %d != %d\n", (Long64_t)i, v->second.leaf.tag, e2t);
         gSystem->Exit(1);
         return;
      }
      if (!(v->second.leaf.d == (Double_t)1.7976931348623157e308)) {
         printf("VERIFY: data[%lld].second.leaf.d is not DBL_MAX\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v->second.lbl.empty() || !v->second.vals.empty()) {
         printf("VERIFY: data[%lld].second lbl/vals not empty\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (v->n != (Int_t)i * 3 - 1) {
         printf("VERIFY: data[%lld].n = %d != %d\n", (Long64_t)i, v->n, (Int_t)i * 3 - 1);
         gSystem->Exit(1);
         return;
      }
   }
   // On-file TStreamerInfo checksum parity for EVERY class of the chain, and
   // TStreamerObjectAny element metadata (fType = 62, exact fSize). No
   // hardcoded checksums: ROOT computes the expected values itself through
   // TClass::GetCheckSum on the emulated classes it just built from the
   // on-file records.
   {
      const char *classes[] = { "Outer", "Inner", "Leaf" };
      TList *sils = file->GetStreamerInfoList();
      if (!sils || sils->GetEntries() == 0) {
         printf("VERIFY: file carries no streamer info list\n");
         gSystem->Exit(1);
         return;
      }
      for (Int_t c = 0; c < 3; c++) {
         TClass *cls = TClass::GetClass(classes[c]);
         if (!cls) {
            printf("VERIFY: no TClass %s\n", classes[c]);
            gSystem->Exit(1);
            return;
         }
         Bool_t found = kFALSE;
         for (Int_t k = 0; k < sils->GetEntries(); k++) {
            TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
            if (strcmp(si->GetName(), classes[c]) != 0) continue;
            if (si->GetClassVersion() != 1) {
               printf("VERIFY: on-file %s fClassVersion %d != 1\n",
                      classes[c], si->GetClassVersion());
               gSystem->Exit(1);
               return;
            }
            if (si->GetCheckSum() != cls->GetCheckSum()) {
               printf("VERIFY: on-file %s fCheckSum %u != TClass checksum %u\n",
                      classes[c], si->GetCheckSum(), cls->GetCheckSum());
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
      // The duplicated `Inner` field of `Outer` must collapse to exactly ONE
      // on-file record for `Inner`.
      Int_t inner_count = 0;
      for (Int_t k = 0; k < sils->GetEntries(); k++) {
         TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
         if (strcmp(si->GetName(), "Inner") == 0) inner_count++;
      }
      if (inner_count != 1) {
         printf("VERIFY: %d on-file Inner records, expected exactly 1\n", inner_count);
         gSystem->Exit(1);
         return;
      }
      // TStreamerObjectAny elements: fType = 62 (kAny), fTypeName = the
      // nested class name, fSize = the nested type's C++ sizeof
      // (Leaf = 4 + 8 = 12; Inner = 4 + 12 + 32 + 24 = 72; the values ROOT
      // computes for the emulated classes themselves through
      // TClass::GetActualSize()).
      for (Int_t k = 0; k < sils->GetEntries(); k++) {
         TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
         if (strcmp(si->GetName(), "Outer") != 0) continue;
         for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
            TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
            if (strcmp(el->GetName(), "first") == 0 || strcmp(el->GetName(), "second") == 0) {
               if (el->GetType() != 62) {
                  printf("VERIFY: Outer.%s fType %d != 62 (kAny)\n", el->GetName(), el->GetType());
                  gSystem->Exit(1);
                  return;
               }
               const char *expect_cls = "Inner";
               if (strcmp(el->GetTypeName(), expect_cls) != 0) {
                  printf("VERIFY: Outer.%s fTypeName '%s' != %s\n",
                         el->GetName(), el->GetTypeName(), expect_cls);
                  gSystem->Exit(1);
                  return;
               }
               UInt_t expect_size = TClass::GetClass(expect_cls)->Size();
               if (el->GetSize() != (Int_t)expect_size) {
                  printf("VERIFY: Outer.%s fSize %d != sizeof(%s) %u\n",
                         el->GetName(), el->GetSize(), expect_cls, (UInt_t)expect_size);
                  gSystem->Exit(1);
                  return;
               }
            }
         }
      }
      // Inner's own `leaf` element must also be a TStreamerObjectAny with
      // fType 62 and fSize = sizeof(Leaf).
      for (Int_t k = 0; k < sils->GetEntries(); k++) {
         TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
         if (strcmp(si->GetName(), "Inner") != 0) continue;
         for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
            TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
            if (strcmp(el->GetName(), "leaf") != 0) continue;
            if (el->GetType() != 62) {
               printf("VERIFY: Inner.leaf fType %d != 62 (kAny)\n", el->GetType());
               gSystem->Exit(1);
               return;
            }
            if (strcmp(el->GetTypeName(), "Leaf") != 0) {
               printf("VERIFY: Inner.leaf fTypeName '%s' != Leaf\n", el->GetTypeName());
               gSystem->Exit(1);
               return;
            }
            if (el->GetSize() != (Int_t)TClass::GetClass("Leaf")->Size()) {
               printf("VERIFY: Inner.leaf fSize %d != sizeof(Leaf)\n", el->GetSize());
               gSystem->Exit(1);
               return;
            }
         }
      }
   }
"#,
        );
        if expect_baskets {
            m.push_str(
                r#"
   {
      TBranch *b = tree->GetBranch("data");
      Outer *vv = 0;
      tree->SetBranchAddress("data", &vv);
      for (Long64_t i = 0; i < tree->GetEntries(); i++) tree->GetEntry(i);
      Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
      if (nb <= 1) {
         printf("VERIFY: data has %d baskets, expected > 1\n", nb);
         gSystem->Exit(1);
         return;
      }
   }
"#,
            );
        }
        // No ROOT warning at all may have been emitted while opening +
        // reading (a checksum mismatch, a class-version mismatch or any
        // other streamer problem is reported as a warning by ROOT), then the
        // bare block opened by `verify_prelude` and the wrapper function are
        // closed (the `verify()` wrapper pattern of the `write_vec_stl_*`
        // tests: `verify_footer` closes the bare block, the extra `}` closes
        // `void verify() {`).
        m.push_str(
            r#"
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      gSystem->Exit(1);
      return;
   }
   g_warnings = 0;
"#,
        );
        m.push_str(verify_footer());
        m.push_str("}\n");
        fs::write(case.join("verify.C"), m)?;
        run_verify_macro(&case, "verify.C")?;

        drop(case);
        Ok(())
    }

    /// 3-level nested struct chain written as one unsplit `TBranchElement`
    /// branch (single basket, tree-default basket size): every field of
    /// every entry of BOTH nesting levels verified by ROOT with zero
    /// warnings, the on-file checksum parity asserted for all three classes
    /// and the `TStreamerObjectAny` element metadata (fType 62, exact fSize)
    /// checked on file.
    #[test]
    fn write_nested_struct_3_levels() -> Result<()> {
        write_outer_case("write_nested_struct_3_levels", 40, None, false)
    }

    /// Same 3-level chain with a small (256-byte) basket size forcing the
    /// variable-length entries across many baskets, exercising the
    /// multi-basket `TBranchElement` / entry-offset path with nested
    /// variable-size members. ROOT must confirm `> 1` basket.
    #[test]
    fn write_nested_struct_multibasket() -> Result<()> {
        write_outer_case("write_nested_struct_multibasket", 600, Some(256), true)
    }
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
        let case = super::CaseDir::new(name)?;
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
        let case = super::CaseDir::new(name)?;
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

    // -----------------------------------------------------------------------
    // Lot 6b (criterion 3): custom structs with `[Inner; N]` fixed arrays and
    // `Vec<Inner>` vectors of custom structs — one unsplit (`splitlevel = 0`)
    // `TBranchElement` branch whose nested-collection members are written
    // through the ROOT `WriteClassBuffer` per-entry framing
    // (`WBuffer::write_struct_nested_array_member` /
    // `WBuffer::write_struct_vec_nested_member`), verified entry-by-entry by
    // ROOT under both 6.32.24 and 6.40.06 with zero warnings/errors.
    //
    // The on-file `TStreamerInfo` records must carry the exact ROOT metadata:
    // `fixed` a `TStreamerObjectAny` with `fType = 82` (`kOffsetL + kAny`),
    // `fArrayLength = 2`, `fSize = 2 * sizeof(Inner)`; `items` a
    // `TStreamerSTL` with `fTypeName = "vector<Inner>"`, `fCtype = 61`
    // (`kObject`) and the ROOT title `" (Inner)"`; and the checksum parity
    // (`si->GetCheckSum() == cls->GetCheckSum()`) must hold for EVERY class
    // of the chain.
    //
    // ROOT verification runs through a **compiled** dictionary + reader
    // binary, not an interpreted cling macro: cling's interpreter
    // heap-corrupts on interpreted structs holding collection-of-struct
    // members (`[Inner; 2]` and `std::vector<Inner>`) — the crash
    // reproduces identically on a ROOT-written reference file with the same
    // shapes — while a real dictionary built by `rootcling` reads the same
    // files cleanly under both ROOT versions. The dictionary is generated
    // from plain C++ structs **without** `ClassDef` (no vtable, so the
    // dictionary's `TClass::GetCheckSum()` equals the foreign-class checksum
    // oxyroot writes, which the reader asserts). The compiler and flags come
    // from `root-config` (`--cxx`, `--cflags`, `--libs`) for portability;
    // the dictionary and the reader MUST be built against the same ROOT
    // version as the running test (mixing versions gives
    // `TGenericClassInfo` symbol mismatches at link/run). Every generated
    // `.h`/`.cxx`/`.pcm`/object/binary lives inside the test's `CaseDir`,
    // which is removed on completion, so `/tmp/rust/root_diff_write/` stays
    // empty.
    // -----------------------------------------------------------------------

    /// Plain C++ struct definitions of the Lot 6b chain, emitted as
    /// `Outer6bDict.h` for `rootcling` (first level first: `Leaf`, then
    /// `Inner`, then `Outer`), matching the Rust structs field-for-field
    /// (same order, same types). They carry **no** `ClassDef` macro: a
    /// `ClassDef`-derived class gets a vtable and its own interpreter
    /// dictionary, whose checksum would not match the foreign-class
    /// checksum oxyroot writes; the `LinkDef` pragmas below generate the
    /// dictionary from these plain structs instead.
    const OUTER6B_DICT_H: &str = r#"#include "TObject.h"
#include <vector>
#include <string>

struct Leaf {
   Int_t tag;
   Double_t d;
};
struct Inner {
   Int_t id;
   Leaf leaf;
   std::string lbl;
   std::vector<int> vals;
};
struct Outer {
   Int_t id;
   Inner fixed[2];
   std::vector<Inner> items;
};
"#;

    /// `rootcling` LinkDef for `Outer6bDict.h`: link the three plain structs
    /// and the `vector<Inner>` collection proxy (the `+` suffix tells
    /// cling to also generate the collection proxy dictionary). The
    /// `#ifdef __CLING__` guard keeps the file a no-op for the plain C++
    /// compiler.
    const OUTER6B_LINKDEF: &str = r#"#ifdef __CLING__
#pragma link off all globals;
#pragma link off all classes;
#pragma link off all functions;
#pragma link C++ class Leaf+;
#pragma link C++ class Inner+;
#pragma link C++ class Outer+;
#pragma link C++ class vector<Inner>+;
#endif
"#;

    /// C++ source of the compiled Lot 6b reader binary, written as
    /// `reader6b.C` and compiled together with the generated dictionary.
    /// It installs a strict warning handler (any ROOT warning captured
    /// while opening + reading the file fails the run, mirroring the
    /// `SetErrorHandler` discipline of the cling macros), then checks the
    /// entry count, every field of every entry (the mirror of
    /// [`outer6b_value`]) and the on-file `TStreamerInfo` records:
    /// checksum parity for EVERY class (`si->GetCheckSum() ==
    /// cls->GetCheckSum()`), exactly ONE record for the duplicated nested
    /// class, and the collection element metadata decoded from the ROOT
    /// probe (`Outer.fixed`: fType 82, fTypeName "Inner", fArrayLength 2,
    /// fSize 2 * sizeof(Inner); `Outer.items`: fTypeName "vector<Inner>",
    /// fCtype 61, title " (Inner)"; `Inner.leaf`: fType 62,
    /// fSize = sizeof(Leaf)).
    ///
    /// `{N}` is replaced by the expected entry count and `{BASKETS}` by the
    /// optional multi-basket assertion (the basket size / basket count of
    /// the `data` branch), so the same template serves the single-basket
    /// and multi-basket variants.
    const OUTER6B_READER_CPP: &str = r##"#include "Outer6bDict.h"
#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TClass.h"
#include "TList.h"
#include "TObjString.h"
#include "TSystem.h"
#include "TError.h"
#include "TMath.h"
#include "TStreamerInfo.h"
#include "TStreamerElement.h"
#include <cstdio>
#include <cstring>
#include <climits>
#include <cfloat>

static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}

static bool check_entries(TTree *tree) {
   Outer *v = 0;
   tree->SetBranchAddress("data", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         return false;
      }
      if (!v) {
         printf("VERIFY: data[%lld] is null\n", (Long64_t)i);
         return false;
      }
      if (v->id != (Int_t)i * 13 - 7) {
         printf("VERIFY: data[%lld].id = %d != %d\n", (Long64_t)i, v->id, (Int_t)i * 13 - 7);
         return false;
      }
      // fixed[0] = inner6b_value(i, 0)
      if (v->fixed[0].id != (Int_t)i * 31) {
         printf("VERIFY: data[%lld].fixed[0].id = %d != %d\n", (Long64_t)i, v->fixed[0].id, (Int_t)i * 31);
         return false;
      }
      if (v->fixed[0].leaf.tag != (Int_t)i * 7 + 3) {
         printf("VERIFY: data[%lld].fixed[0].leaf.tag = %d != %d\n", (Long64_t)i, v->fixed[0].leaf.tag, (Int_t)i * 7 + 3);
         return false;
      }
      if (TMath::Abs(v->fixed[0].leaf.d - ((Double_t)i * 0.25 + 0.5)) > 1e-12) {
         printf("VERIFY: data[%lld].fixed[0].leaf.d = %g != %g\n", (Long64_t)i, v->fixed[0].leaf.d, (Double_t)i * 0.25 + 0.5);
         return false;
      }
      {
         std::string e0l;
         switch ((Int_t)i % 4) {
            case 0: e0l = ""; break;
            case 1: e0l = "hi"; break;
            case 2: e0l = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
            default: e0l = std::string(300, 'x'); break;
         }
         if (v->fixed[0].lbl != e0l) {
            printf("VERIFY: data[%lld].fixed[0].lbl = '%s' != '%s'\n", (Long64_t)i, v->fixed[0].lbl.c_str(), e0l.c_str());
            return false;
         }
      }
      {
         Int_t n0 = 0 % 3;
         if ((Int_t)v->fixed[0].vals.size() != n0) {
            printf("VERIFY: data[%lld].fixed[0].vals size %d != %d\n", (Long64_t)i, (Int_t)v->fixed[0].vals.size(), n0);
            return false;
         }
      }
      // fixed[1] = extreme Inner
      if (v->fixed[1].id != (Int_t)i * 17 + 5) {
         printf("VERIFY: data[%lld].fixed[1].id = %d != %d\n", (Long64_t)i, v->fixed[1].id, (Int_t)i * 17 + 5);
         return false;
      }
      if (v->fixed[1].leaf.tag != INT_MIN + (Int_t)i) {
         printf("VERIFY: data[%lld].fixed[1].leaf.tag = %d != INT_MIN+%d\n", (Long64_t)i, v->fixed[1].leaf.tag, (Int_t)i);
         return false;
      }
      if (!(v->fixed[1].leaf.d == (Double_t)1.7976931348623157e308)) {
         printf("VERIFY: data[%lld].fixed[1].leaf.d is not DBL_MAX\n", (Long64_t)i);
         return false;
      }
      if (!v->fixed[1].lbl.empty() || !v->fixed[1].vals.empty()) {
         printf("VERIFY: data[%lld].fixed[1] lbl/vals not empty\n", (Long64_t)i);
         return false;
      }
      // items: count cycles 0..3, element j (1-based) = inner6b_value(i, j)
      Int_t nit = (Int_t)i % 4;
      if ((Int_t)v->items.size() != nit) {
         printf("VERIFY: data[%lld].items size %d != %d\n", (Long64_t)i, (Int_t)v->items.size(), nit);
         return false;
      }
      for (Int_t j = 0; j < nit; j++) {
         const Inner &it = v->items[j];
         Int_t jj = j + 1;
         if (it.id != (Int_t)i * 31 + jj) {
            printf("VERIFY: data[%lld].items[%d].id = %d != %d\n", (Long64_t)i, j, it.id, (Int_t)i * 31 + jj);
            return false;
         }
         if (it.leaf.tag != (Int_t)i * 7 + jj + 3) {
            printf("VERIFY: data[%lld].items[%d].leaf.tag = %d != %d\n", (Long64_t)i, j, it.leaf.tag, (Int_t)i * 7 + jj + 3);
            return false;
         }
         if (TMath::Abs(it.leaf.d - ((Double_t)i + (Double_t)jj) * 0.25 - 0.5) > 1e-12) {
            printf("VERIFY: data[%lld].items[%d].leaf.d = %g\n", (Long64_t)i, j, it.leaf.d);
            return false;
         }
         std::string el;
         switch ((i + jj) % 4) {
            case 0: el = ""; break;
            case 1: el = "hi"; break;
            case 2: el = "h\xC3\xA9llo \xF0\x9F\x9A\x80"; break;
            default: el = std::string(300, 'x'); break;
         }
         if (it.lbl != el) {
            printf("VERIFY: data[%lld].items[%d].lbl = '%s' != '%s'\n", (Long64_t)i, j, it.lbl.c_str(), el.c_str());
            return false;
         }
         Int_t nv = (jj % 3);
         if ((Int_t)it.vals.size() != nv) {
            printf("VERIFY: data[%lld].items[%d].vals size %d != %d\n", (Long64_t)i, j, (Int_t)it.vals.size(), nv);
            return false;
         }
         for (Int_t k = 0; k < nv; k++) {
            if (it.vals[k] != (Int_t)i * 100 + k) {
               printf("VERIFY: data[%lld].items[%d].vals[%d] mismatch\n", (Long64_t)i, j, k);
               return false;
            }
         }
      }
   }
   return true;
}

static bool check_streamers(TFile *file) {
   const char *classes[] = { "Outer", "Inner", "Leaf" };
   TList *sils = file->GetStreamerInfoList();
   if (!sils || sils->GetEntries() == 0) {
      printf("VERIFY: file carries no streamer info list\n");
      return false;
   }
   for (Int_t c = 0; c < 3; c++) {
      TClass *cls = TClass::GetClass(classes[c]);
      if (!cls) {
         printf("VERIFY: no TClass %s\n", classes[c]);
         return false;
      }
      Bool_t found = kFALSE;
      for (Int_t k = 0; k < sils->GetEntries(); k++) {
         TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
         if (strcmp(si->GetName(), classes[c]) != 0) continue;
         if (si->GetClassVersion() != 1) {
            printf("VERIFY: on-file %s fClassVersion %d != 1\n",
                   classes[c], si->GetClassVersion());
            return false;
         }
         if (si->GetCheckSum() != cls->GetCheckSum()) {
            printf("VERIFY: on-file %s fCheckSum %u != TClass checksum %u\n",
                   classes[c], si->GetCheckSum(), cls->GetCheckSum());
            return false;
         }
         found = kTRUE;
         break;
      }
      if (!found) {
         printf("VERIFY: on-file streamer info list has no record for %s\n", classes[c]);
         return false;
      }
   }
   // The duplicated `Inner` references (fixed[0], fixed[1], items) must
   // collapse to exactly ONE on-file record for `Inner`.
   Int_t inner_count = 0;
   for (Int_t k = 0; k < sils->GetEntries(); k++) {
      TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
      if (strcmp(si->GetName(), "Inner") == 0) inner_count++;
   }
   if (inner_count != 1) {
      printf("VERIFY: %d on-file Inner records, expected exactly 1\n", inner_count);
      return false;
   }
   // Collection element metadata of `Outer`.
   for (Int_t k = 0; k < sils->GetEntries(); k++) {
      TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
      if (strcmp(si->GetName(), "Outer") != 0) continue;
      for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
         TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
         if (strcmp(el->GetName(), "fixed") == 0) {
            if (el->GetType() != 82) {
               printf("VERIFY: Outer.fixed fType %d != 82 (kOffsetL + kAny)\n", el->GetType());
               return false;
            }
            if (strcmp(el->GetTypeName(), "Inner") != 0) {
               printf("VERIFY: Outer.fixed fTypeName '%s' != Inner\n", el->GetTypeName());
               return false;
            }
            if (el->GetArrayDim() != 1 || el->GetArrayLength() != 2 || el->GetMaxIndex(0) != 2) {
               printf("VERIFY: Outer.fixed arrdim %d / arrlen %d / maxidx %d != 1 / 2 / 2\n",
                      el->GetArrayDim(), el->GetArrayLength(), el->GetMaxIndex(0));
               return false;
            }
            UInt_t expect_size = 2 * TClass::GetClass("Inner")->Size();
            if (el->GetSize() != (Int_t)expect_size) {
               printf("VERIFY: Outer.fixed fSize %d != 2 * sizeof(Inner) %u\n",
                      el->GetSize(), (UInt_t)expect_size);
               return false;
            }
         }
         if (strcmp(el->GetName(), "items") == 0) {
            if (el->GetType() != 300) {
               printf("VERIFY: Outer.items fType %d != 300 (kSTL)\n", el->GetType());
               return false;
            }
            if (strcmp(el->GetTypeName(), "vector<Inner>") != 0) {
               printf("VERIFY: Outer.items fTypeName '%s' != vector<Inner>\n", el->GetTypeName());
               return false;
            }
            TStreamerSTL *stl = 0;
            if (el->IsA() == TStreamerSTL::Class()) stl = (TStreamerSTL*)el;
            if (!stl) {
               printf("VERIFY: Outer.items element is not a TStreamerSTL\n");
               return false;
            }
            if (stl->GetCtype() != 61) {
               printf("VERIFY: Outer.items fCtype %d != 61 (kObject)\n", stl->GetCtype());
               return false;
            }
            if (strcmp(stl->GetTitle(), " (Inner)") != 0) {
               printf("VERIFY: Outer.items title '%s' != ' (Inner)'\n", stl->GetTitle());
               return false;
            }
         }
      }
   }
   // Inner's own `leaf` element must also be a TStreamerObjectAny with
   // fType 62 and fSize = sizeof(Leaf).
   for (Int_t k = 0; k < sils->GetEntries(); k++) {
      TVirtualStreamerInfo *si = (TVirtualStreamerInfo*)sils->At(k);
      if (strcmp(si->GetName(), "Inner") != 0) continue;
      for (Int_t e = 0; e < si->GetElements()->GetEntries(); e++) {
         TStreamerElement *el = (TStreamerElement*)si->GetElements()->UncheckedAt(e);
         if (strcmp(el->GetName(), "leaf") != 0) continue;
         if (el->GetType() != 62) {
            printf("VERIFY: Inner.leaf fType %d != 62 (kAny)\n", el->GetType());
            return false;
         }
         if (strcmp(el->GetTypeName(), "Leaf") != 0) {
            printf("VERIFY: Inner.leaf fTypeName '%s' != Leaf\n", el->GetTypeName());
            return false;
         }
         if (el->GetSize() != (Int_t)TClass::GetClass("Leaf")->Size()) {
            printf("VERIFY: Inner.leaf fSize %d != sizeof(Leaf)\n", el->GetSize());
            return false;
         }
      }
   }
   return true;
}

int main() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);

   TFile *file = TFile::Open("o.root", "READ");
   if (!file || file->IsZombie()) {
      printf("VERIFY: cannot open o.root\n");
      return 1;
   }
   TTree *tree = (TTree*)file->Get("mytree");
   if (!tree) {
      printf("VERIFY: no tree mytree\n");
      return 1;
   }
   if (tree->GetEntries() != {N}) {
      printf("VERIFY: entry count %lld != {N}\n", (Long64_t)tree->GetEntries());
      return 1;
   }
   if (!check_entries(tree)) return 1;
   if (!check_streamers(file)) return 1;
{BASKETS}
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      return 1;
   }
   g_warnings = 0;
   printf("VERIFY: OK\n");
   file->Close();
   return 0;
}
"##;

    /// Multi-basket assertion appended to the reader source when the test
    /// forces a small basket size: the `data` branch must carry the
    /// configured basket size and more than one basket.
    const OUTER6B_BASKET_SNIPPET: &str = r#"   {
      TBranch *b = tree->GetBranch("data");
      if (!b) {
         printf("VERIFY: no branch data\n");
         return 1;
      }
      if (b->GetBasketSize() != {BS}) {
         printf("VERIFY: data GetBasketSize() %d != {BS}\n", b->GetBasketSize());
         return 1;
      }
      Int_t nb = b->GetListOfBaskets()->GetEntriesFast();
      if (nb <= 1) {
         printf("VERIFY: data has %d baskets, expected > 1\n", nb);
         return 1;
      }
   }
"#;

    /// Leaf struct of the Lot 6b chain (same layout as the Lot 6a `Leaf`).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Leaf")]
    struct Leaf6b {
        tag: i32,
        d: f64,
    }

    /// Middle struct: a nested `Leaf` plus a `String` and a `Vec<i32>`
    /// member (the nested level's own members keep the regular in-struct
    /// framing, proving the collection framing is uniformly recursive).
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Inner")]
    struct Inner6b {
        id: i32,
        #[oxyroot(rename = "leaf")]
        lf: Leaf6b,
        lbl: String,
        vals: Vec<i32>,
    }

    /// Outer struct: a `[Inner; 2]` fixed array and a `Vec<Inner>` member.
    #[derive(Marshaler)]
    #[oxyroot(class_name = "Outer")]
    struct Outer6b {
        id: i32,
        #[oxyroot(rename = "fixed")]
        fx: [Inner6b; 2],
        #[oxyroot(rename = "items")]
        it: Vec<Inner6b>,
    }

    /// Expected value of `Outer6b` entry `i` (shared by the ROOT macros and
    /// the oxyroot read-back so both sides compute the same expectation):
    /// the `items` count cycles 0..3 (including the empty vector), every
    /// `Inner` exercises a different string length class, and the extreme
    /// values (`i32::MIN`, `f64::MAX`) appear in the second array slot.
    fn outer6b_value(i: i32) -> Outer6b {
        Outer6b {
            id: i * 13 - 7,
            fx: [
                inner6b_value(i, 0),
                Inner6b {
                    id: i * 17 + 5,
                    lf: Leaf6b {
                        tag: i32::MIN + i,
                        d: f64::MAX,
                    },
                    lbl: String::new(),
                    vals: Vec::new(),
                },
            ],
            it: (0..(i % 4) as usize)
                .map(|j| inner6b_value(i, j + 1))
                .collect(),
        }
    }

    /// Expected value of the `Inner6b` element `(i, j)`.
    fn inner6b_value(i: i32, j: usize) -> Inner6b {
        Inner6b {
            id: i * 31 + j as i32,
            lf: Leaf6b {
                tag: i * 7 + j as i32 + 3,
                d: (i as f64 + j as f64) * 0.25 + 0.5,
            },
            lbl: match (i + j as i32) % 4 {
                0 => String::new(),
                1 => "hi".to_string(),
                2 => "h\u{e9}llo \u{1f680}".to_string(),
                _ => "x".repeat(300),
            },
            vals: (0..(j % 3)).map(|k| i * 100 + k as i32).collect(),
        }
    }

    /// Write an `Outer6b` struct branch (one unsplit `TBranchElement` with a
    /// `[Inner; 2]` array and a `Vec<Inner>` member), verify every field of
    /// every entry in `oxyroot` and in a **compiled** ROOT reader (a real
    /// `rootcling` dictionary + a linked binary, see the section header),
    /// and assert the on-file `TStreamerInfo` checksums and the collection
    /// element metadata for EVERY class of the chain.
    ///
    /// Shared body of [`write_custom_struct_with_nested_array`],
    /// [`write_custom_struct_with_vec_nested`] and
    /// [`write_custom_struct_with_nested_collections_multibasket`];
    /// `basket_size` is `None` for the tree default (single basket) or
    /// `Some(256)` to force many baskets across the variable-length entries.
    fn write_outer6b_case(
        name: &str,
        n_entries: i32,
        basket_size: Option<i32>,
        expect_baskets: bool,
    ) -> Result<()> {
        let case = super::CaseDir::new(name)?;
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
                tree.new_branch_with_split("data", (0..n_entries).map(outer6b_value), 0)
                    .context("split 0 branch")?;
                tree.write(&mut file).context("write tree")?;
                file.close().context("close file")?;
            }
            path
        };

        // (a) oxyroot read-back: exact entry count and exact per-entry
        // values. The struct is written as raw members (no per-entry
        // header), so the branch is read back through `get_basket` with a
        // manual decode mirroring the derive's marshal order: `id` a bare
        // scalar, `fixed` the 2 consecutive per-element frames
        // (`read_struct_nested_array_member`) and `items` the object-wise
        // vector block (`read_struct_vec_nested_member`).
        //
        // `decode_inner` is a free function (not a closure) so the fn item
        // is `Copy` and can be passed by value to both collection members.
        fn decode_inner(r: &mut oxyroot::RBuffer) -> oxyroot::MarshallerResult<Inner6b> {
            let id = r.read_i32()?;
            let lf = r.read_struct_nested_member(|r| {
                Ok(Leaf6b {
                    tag: r.read_i32()?,
                    d: r.read_f64()?,
                })
            })?;
            let lbl = r.read_stl_string_member()?;
            let vals = r.read_stl_vec_i32()?;
            Ok(Inner6b { id, lf, lbl, vals })
        }
        let mut f =
            oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
        let tree = f.get_tree("mytree")?;
        assert_eq!(tree.entries(), n_entries as i64, "entry count");
        let vals: Vec<Outer6b> = tree
            .branch("data")
            .context("no branch data")?
            .get_basket(|r| {
                let id = r.read_i32()?;
                let mut fx = r.read_struct_nested_array_member(2, decode_inner)?;
                let it = r.read_struct_vec_nested_member(decode_inner)?;
                let fx0 = fx.remove(0);
                let fx1 = fx.remove(0);
                Ok(Outer6b {
                    id,
                    fx: [fx0, fx1],
                    it,
                })
            })
            .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
        assert_eq!(vals.len(), n_entries as usize, "value count");
        for (i, v) in vals.iter().enumerate() {
            let e = outer6b_value(i as i32);
            assert_eq!(v.id, e.id, "data[{}].id", i);
            for k in 0..2 {
                assert_eq!(v.fx[k].id, e.fx[k].id, "data[{}].fixed[{}].id", i, k);
                assert_eq!(
                    v.fx[k].lf.tag, e.fx[k].lf.tag,
                    "data[{}].fixed[{}].leaf.tag",
                    i, k
                );
                assert_eq!(
                    v.fx[k].lf.d, e.fx[k].lf.d,
                    "data[{}].fixed[{}].leaf.d",
                    i, k
                );
                assert_eq!(v.fx[k].lbl, e.fx[k].lbl, "data[{}].fixed[{}].lbl", i, k);
                assert_eq!(v.fx[k].vals, e.fx[k].vals, "data[{}].fixed[{}].vals", i, k);
            }
            assert_eq!(v.it.len(), e.it.len(), "data[{}].items size", i);
            for (j, (got, exp)) in v.it.iter().zip(e.it.iter()).enumerate() {
                assert_eq!(got.id, exp.id, "data[{}].items[{}].id", i, j);
                assert_eq!(got.lf.tag, exp.lf.tag, "data[{}].items[{}].leaf.tag", i, j);
                assert_eq!(got.lf.d, exp.lf.d, "data[{}].items[{}].leaf.d", i, j);
                assert_eq!(got.lbl, exp.lbl, "data[{}].items[{}].lbl", i, j);
                assert_eq!(got.vals, exp.vals, "data[{}].items[{}].vals", i, j);
            }
        }
        drop(tree);
        drop(f);

        // (b) ROOT verification through a compiled dictionary + reader
        // binary (see the section header for why cling is not used here).
        //
        // Every generated file (the dictionary header, the LinkDef, the
        // generated `.cxx`/`.pcm`/objects, the reader source and its
        // binary) lives inside `case`, which is removed on completion, so
        // `/tmp/rust/root_diff_write/` stays empty. The compiler and flags
        // come from `root-config` so the test does not hardcode a C++
        // compiler; `rootcling` and `root-config` are resolved on `PATH`
        // exactly like the `root` binary the other tests of this suite use
        // (the suite requires a sourced ROOT environment either way).
        let dict_h = case.join("Outer6bDict.h");
        let linkdef = case.join("LinkDef.h");
        fs::write(&dict_h, OUTER6B_DICT_H).context("write Outer6bDict.h")?;
        fs::write(&linkdef, OUTER6B_LINKDEF).context("write LinkDef.h")?;

        let mut reader_src = OUTER6B_READER_CPP.replace("{N}", &n_entries.to_string());
        let baskets = if expect_baskets {
            let bs = basket_size.unwrap_or({
                // `WriterTree::new` defaults to the 32 KiB basket size.
                32 * 1024
            });
            OUTER6B_BASKET_SNIPPET.replace("{BS}", &bs.to_string())
        } else {
            String::new()
        };
        reader_src = reader_src.replace("{BASKETS}", &baskets);
        let reader_cpp = case.join("reader6b.C");
        fs::write(&reader_cpp, reader_src).context("write reader6b.C")?;

        // `root-config` flags: the compiler (`--cxx`), the compile flags
        // (`--cflags`, which include the ROOT include directory) and the
        // link flags (`--libs`, which include the ROOT library directory
        // and an rpath). Splitting on whitespace is safe here: none of the
        // emitted flags contain spaces (verified against ROOT 6.32.24 and
        // 6.40.06 `root-config` output).
        let root_config = |arg: &str| -> Result<Vec<String>> {
            let out = Command::new("root-config")
                .arg(arg)
                .current_dir(&*case)
                .output()
                .with_context(|| format!("run root-config {}", arg))?;
            assert!(
                out.status.success(),
                "root-config {} failed (status {:?})\nstderr:\n{}",
                arg,
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .map(String::from)
                .collect())
        };
        let cxx = root_config("--cxx")?;
        let cxx = cxx.first().with_context(|| "root-config --cxx is empty")?;
        let cflags = root_config("--cflags")?;
        let libs = root_config("--libs")?;

        // Generate the dictionary from the plain structs + LinkDef.
        // `rootcling` may print benign diagnostics on some environments
        // (e.g. ROOT 6.32.24's "cannot extract standard library include
        // paths" while probing for g++-11) while still exiting 0 and
        // producing a correct dictionary, so only the exit status is
        // checked; the stderr is surfaced on failure.
        let dict_cxx = case.join("Outer6bDict_dict.cxx");
        let dict_rmf = case.join("libOuter6bDict.root");
        let rootcling = Command::new("rootcling")
            .args([
                "-f",
                dict_cxx
                    .to_str()
                    .context("dict_cxx path is not valid UTF-8")?,
                "-rmf",
                dict_rmf
                    .to_str()
                    .context("dict_rmf path is not valid UTF-8")?,
                dict_h.to_str().context("dict_h path is not valid UTF-8")?,
                linkdef
                    .to_str()
                    .context("linkdef path is not valid UTF-8")?,
            ])
            .current_dir(&*case)
            .output()
            .context("run rootcling")?;
        assert!(
            rootcling.status.success(),
            "rootcling failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
            rootcling.status.code(),
            String::from_utf8_lossy(&rootcling.stdout),
            String::from_utf8_lossy(&rootcling.stderr)
        );

        // Compile the dictionary and the reader, then link them together.
        // The dictionary and the reader MUST be compiled against the same
        // ROOT version (the running test's `root-config`), otherwise the
        // `TGenericClassInfo` symbols mismatch at link/run time.
        let compile = |src: &Path, obj: &Path| -> Result<()> {
            let mut cmd = Command::new(cxx);
            cmd.arg("-fPIC")
                .args(&cflags)
                .arg("-c")
                .arg(src)
                .arg("-o")
                .arg(obj)
                .current_dir(&*case);
            let out = cmd
                .output()
                .with_context(|| format!("compile {}", src.display()))?;
            assert!(
                out.status.success(),
                "compiling {} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                src.display(),
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(())
        };
        let dict_obj = case.join("Outer6bDict_dict.o");
        let reader_obj = case.join("reader6b.o");
        compile(&dict_cxx, &dict_obj)?;
        compile(&reader_cpp, &reader_obj)?;
        let reader_bin = case.join("reader6b");
        {
            let mut cmd = Command::new(cxx);
            cmd.arg(&reader_obj)
                .arg(&dict_obj)
                .args(&libs)
                .arg("-lRIO")
                .arg("-o")
                .arg(&reader_bin)
                .current_dir(&*case);
            let out = cmd.output().context("link reader6b")?;
            assert!(
                out.status.success(),
                "linking reader6b failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        // Run the reader inside `case` (it opens `o.root` relative to its
        // working directory) and require the clean `VERIFY: OK` exit.
        let out = Command::new(&reader_bin)
            .current_dir(&*case)
            .output()
            .context("run reader6b")?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(
            out.status.success() && stdout.contains("VERIFY: OK"),
            "reader6b reported a mismatch (status {:?})\nstdout:\n{}\nstderr:\n{}",
            out.status.code(),
            stdout,
            String::from_utf8_lossy(&out.stderr)
        );

        drop(case);
        Ok(())
    }

    /// Custom struct with a `[Inner; 2]` fixed array member written as one
    /// unsplit `TBranchElement` branch (single basket, tree-default basket
    /// size): 40 entries covering every string length class and the extreme
    /// values, read back exactly by ROOT with the on-file checksum parity
    /// asserted for all three classes.
    #[test]
    fn write_custom_struct_with_nested_array() -> Result<()> {
        write_outer6b_case("write_custom_struct_with_nested_array", 40, None, false)
    }

    /// Same struct with the `Vec<Inner>` member exercised across the empty /
    /// 1 / 2 / 3-element length classes (single basket, tree-default basket
    /// size).
    #[test]
    fn write_custom_struct_with_vec_nested() -> Result<()> {
        write_outer6b_case("write_custom_struct_with_vec_nested", 40, None, false)
    }

    /// Same struct with a small (256-byte) basket size forcing the
    /// variable-length `[Inner; 2]` + `Vec<Inner>` entries across many
    /// baskets, exercising the multi-basket `TBranchElement` / entry-offset
    /// path with nested collections. ROOT must confirm `> 1` basket.
    #[test]
    fn write_custom_struct_with_nested_collections_multibasket() -> Result<()> {
        write_outer6b_case(
            "write_custom_struct_with_nested_collections_multibasket",
            600,
            Some(256),
            true,
        )
    }
}

// ---------------------------------------------------------------------------
// TDD-Red fixture for the remaining confirmed writer gap
//
// It keeps its full strict assertion and is `#[ignore]`d with the exact
// observed failure, so it is ready to un-ignore once the writer supports it.
// Nothing here is weakened.
// ---------------------------------------------------------------------------

/// `Vec<String>` write, verified by both `oxyroot` read-back and ROOT 6.32.24.
///
/// Covers empty vectors, empty strings, plain ASCII and multi-byte UTF-8
/// strings. The `TStreamerSTL` metadata written for the branch uses the ROOT
/// 6.32.24 ctype values (`fSTLtype = 1` / `kSTLvector`, `fCtype = 61` /
/// `kObject`, as observed in ROOT-written `vector<string>` files).
#[test]
fn write_vec_string_tdd_red() -> Result<()> {
    let case = CaseDir::new("write_vec_string_tdd_red")?;

    /// Expected value of entry `i`: cycles through an empty vector, a vector
    /// of ASCII strings, a vector with an empty string, and a vector of
    /// multi-byte UTF-8 strings (including the empty string).
    fn expected(i: i32) -> Vec<String> {
        match i % 4 {
            0 => Vec::new(),
            1 => (0..vec_len(i)).map(|j| format!("s{}-{}", i, j)).collect(),
            2 => vec![String::new(), String::new()],
            _ => vec![
                String::new(),
                "\u{e9}\u{4e2d}\u{1f600}".to_string(),
                format!("utf8-{}-end", i),
            ],
        }
    }

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<String>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<String>>()?
        .collect();
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every string, compared
    // byte for byte so the UTF-8 encoding is checked exactly.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   std::vector<std::string> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   const char *expected[4][3] = {
      { "", "", "" },
      { "ASCII", "", "" },
      { "", "", "" },
      { "\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80", "", "" }
   };
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = (Int_t)(i % 5) + 1;
      else if (kind == 2) nl = 2;
      else nl = 3;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         for (Int_t j = 0; j < nl; j++) {
            std::string e = Form("s%d-%d", (Int_t)i, j);
            if ((*v)[j] != e) {
               printf("VERIFY: v_vec[%lld][%d] = '%s' != '%s'\n", (Long64_t)i, j, (*v)[j].c_str(), e.c_str());
               gSystem->Exit(1);
               return;
            }
         }
      } else if (kind == 2) {
         for (Int_t j = 0; j < nl; j++) {
            if ((*v)[j] != std::string("")) {
               printf("VERIFY: v_vec[%lld][%d] = '%s' != ''\n", (Long64_t)i, j, (*v)[j].c_str());
               gSystem->Exit(1);
               return;
            }
         }
      } else if (kind == 3) {
         if ((*v)[0] != std::string("")) {
            printf("VERIFY: v_vec[%lld][0] = '%s' != ''\n", (Long64_t)i, (*v)[0].c_str());
            gSystem->Exit(1);
            return;
         }
         if ((*v)[1] != std::string(expected[3][0])) {
            printf("VERIFY: v_vec[%lld][1] = '%s' != '%s'\n", (Long64_t)i, (*v)[1].c_str(), expected[3][0]);
            gSystem->Exit(1);
            return;
         }
         std::string e2 = Form("utf8-%d-end", (Int_t)i);
         if ((*v)[2] != e2) {
            printf("VERIFY: v_vec[%lld][2] = '%s' != '%s'\n", (Long64_t)i, (*v)[2].c_str(), e2.c_str());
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

/// `Vec<bool>` write, verified by both `oxyroot` read-back and ROOT 6.32.24.
///
/// Covers empty vectors, single-element `[true]` / `[false]` vectors and mixed
/// multi-element patterns. The `TStreamerSTL` metadata written for the branch
/// uses the ROOT 6.32.24 ctype values (`fSTLtype = 1` / `kSTLvector`,
/// `fCtype = 18` / `kBool`).
#[test]
fn write_vec_bool_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_bool_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty vector, `[true]`,
    /// `[false]`, and a mixed multi-element pattern.
    fn expected(i: i32) -> Vec<bool> {
        match i % 4 {
            0 => Vec::new(),
            1 => vec![true],
            2 => vec![false],
            _ => (0..vec_len(i)).map(|j| (i + j as i32) % 2 == 0).collect(),
        }
    }

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<bool>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<bool>>()?
        .collect();
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every bool.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   std::vector<bool> *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else if (kind == 2) nl = 1;
      else nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((*v)[0] != true) {
            printf("VERIFY: v_vec[%lld][0] = false != true\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         if ((*v)[0] != false) {
            printf("VERIFY: v_vec[%lld][0] = true != false\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 3) {
         for (Int_t j = 0; j < nl; j++) {
            Bool_t e = ((Int_t)i + j) % 2 == 0;
            if ((*v)[j] != e) {
               printf("VERIFY: v_vec[%lld][%d] = %d != %d\n", (Long64_t)i, j, (Int_t)(*v)[j], (Int_t)e);
               gSystem->Exit(1);
               return;
            }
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

// ---------------------------------------------------------------------------
// Nested Vec<Vec<T>> branches (ROOT 6.32.24 `vector<vector<T>>`)
// ---------------------------------------------------------------------------

/// Write a `Vec<Vec<i32>>` branch and verify entry count + every nested value
/// in `oxyroot` and in a ROOT 6.32.24 macro (`std::vector<std::vector<int>>*`).
///
/// Covers empty outer vectors, outer vectors containing an empty inner
/// vector, jagged multi-element inner vectors, negative values and the
/// `i32::MIN` / `i32::MAX` extremes.
#[test]
fn write_vec_vec_i32_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_vec_i32_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty outer vector, an
    /// outer vector with one empty inner vector, jagged inner vectors with
    /// negative values, and the i32 extremes.
    fn expected(i: i32) -> Vec<Vec<i32>> {
        match i % 4 {
            0 => Vec::new(),
            1 => vec![Vec::new()],
            2 => (0..vec_len(i))
                .map(|j| (0..=j as i32).map(|k| -(i * 13 + k)).collect::<Vec<i32>>())
                .collect(),
            _ => {
                let mut v = vec![vec![i32::MIN, i32::MAX], vec![0]];
                for j in 0..vec_len(i) {
                    v.push(vec![i * 7 + j as i32, -(i * 3 + j as i32)]);
                }
                v
            }
        }
    }

    let n_entries = 24i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<Vec<i32>>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<Vec<i32>>>()?
        .collect();
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every nested value.
    //
    // cling has no compiled CollectionProxy for `vector<vector<int>>`, so an
    // interpreted macro must generate the dictionary first (the same call the
    // ROOT-written reference fixture tests/stl_containers/stl_containers.C
    // uses before its `Branch` call), otherwise `SetBranchAddress` refuses the
    // branch address.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   gInterpreter->GenerateDictionary("vector<vector<int> >", "vector");
   std::vector<std::vector<int> > *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else if (kind == 2) nl = (Int_t)(i % 5) + 1;
      else nl = (Int_t)(i % 5) + 3;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((Int_t)(*v)[0].size() != 0) {
            printf("VERIFY: v_vec[%lld][0] size %d != 0\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         for (Int_t j = 0; j < nl; j++) {
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != j + 1) {
               printf("VERIFY: v_vec[%lld][%d] size %d != %d\n", (Long64_t)i, j, nj, j + 1);
               gSystem->Exit(1);
               return;
            }
            for (Int_t k = 0; k < nj; k++) {
               Int_t e = -((Int_t)i * 13 + k);
               if ((*v)[j][k] != e) {
                  printf("VERIFY: v_vec[%lld][%d][%d] = %d != %d\n", (Long64_t)i, j, k, (*v)[j][k], e);
                  gSystem->Exit(1);
                  return;
               }
            }
         }
      } else if (kind == 3) {
         if ((Int_t)(*v)[0].size() != 2 || (*v)[0][0] != INT_MIN || (*v)[0][1] != INT_MAX) {
            printf("VERIFY: v_vec[%lld][0] must be [INT_MIN, INT_MAX]\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
         if ((Int_t)(*v)[1].size() != 1 || (*v)[1][0] != 0) {
            printf("VERIFY: v_vec[%lld][1] must be [0]\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
         for (Int_t j = 2; j < nl; j++) {
            Int_t jj = j - 2;
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != 2) {
               printf("VERIFY: v_vec[%lld][%d] size %d != 2\n", (Long64_t)i, j, nj);
               gSystem->Exit(1);
               return;
            }
            Int_t e0 = (Int_t)i * 7 + jj;
            Int_t e1 = -((Int_t)i * 3 + jj);
            if ((*v)[j][0] != e0 || (*v)[j][1] != e1) {
               printf("VERIFY: v_vec[%lld][%d] = (%d, %d) != (%d, %d)\n", (Long64_t)i, j, (*v)[j][0], (*v)[j][1], e0, e1);
               gSystem->Exit(1);
               return;
            }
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

/// Write a `Vec<Vec<f64>>` branch and verify entry count + every nested value
/// in `oxyroot` and in a ROOT 6.32.24 macro
/// (`std::vector<std::vector<double>>*`).
///
/// Covers empty outer vectors, outer vectors containing an empty inner
/// vector, jagged inner lengths and exactly-representable floating-point
/// values (so both sides can compare exactly).
#[test]
fn write_vec_vec_f64_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_vec_f64_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty outer vector, an
    /// outer vector with one empty inner vector, and jagged inner vectors of
    /// exactly-representable doubles (quarters).
    fn expected(i: i32) -> Vec<Vec<f64>> {
        match i % 3 {
            0 => Vec::new(),
            1 => vec![Vec::new()],
            _ => (0..vec_len(i))
                .map(|j| {
                    (0..=j as i32)
                        .map(|k| ((i * 7 + k) as f64) * 0.25)
                        .collect::<Vec<f64>>()
                })
                .collect(),
        }
    }

    let n_entries = 24i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<Vec<f64>>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<Vec<f64>>>()?
        .collect();
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every nested value.
    //
    // cling has no compiled CollectionProxy for `vector<vector<double>>`, so
    // an interpreted macro must generate the dictionary first (the same call
    // the ROOT-written reference fixture tests/stl_containers/stl_containers.C
    // uses before its `Branch` call).
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   gInterpreter->GenerateDictionary("vector<vector<double> >", "vector");
   std::vector<std::vector<double> > *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t kind = (Int_t)(i % 3);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else nl = (Int_t)(i % 5) + 1;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((Int_t)(*v)[0].size() != 0) {
            printf("VERIFY: v_vec[%lld][0] size %d != 0\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         for (Int_t j = 0; j < nl; j++) {
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != j + 1) {
               printf("VERIFY: v_vec[%lld][%d] size %d != %d\n", (Long64_t)i, j, nj, j + 1);
               gSystem->Exit(1);
               return;
            }
            for (Int_t k = 0; k < nj; k++) {
               Double_t e = ((Double_t)i * 7 + k) * 0.25;
               if (TMath::Abs((*v)[j][k] - e) > 1e-12) {
                  printf("VERIFY: v_vec[%lld][%d][%d] = %g != %g\n", (Long64_t)i, j, k, (*v)[j][k], e);
                  gSystem->Exit(1);
                  return;
               }
            }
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

/// Write a `Vec<Vec<String>>` branch and verify entry count + every nested
/// string in `oxyroot` and in a ROOT 6.32.24 macro
/// (`std::vector<std::vector<std::string>>*`).
///
/// Covers empty outer vectors, outer vectors containing an empty inner
/// vector, empty strings, plain ASCII and multi-byte UTF-8 strings (compared
/// byte for byte on the ROOT side).
#[test]
fn write_vec_vec_string_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_vec_vec_string_verified_by_root")?;

    /// Expected value of entry `i`: cycles through an empty outer vector, an
    /// outer vector with one empty inner vector, inner vectors of empty
    /// strings, and inner vectors of ASCII / multi-byte UTF-8 strings.
    fn expected(i: i32) -> Vec<Vec<String>> {
        match i % 4 {
            0 => Vec::new(),
            1 => vec![Vec::new()],
            2 => vec![vec![String::new(), String::new()]],
            _ => {
                let mut v = vec![vec![String::new()]];
                for j in 0..vec_len(i) {
                    v.push(vec![
                        format!("s{}-{}", i, j),
                        "\u{e9}\u{4e2d}\u{1f600}".to_string(),
                    ]);
                }
                v
            }
        }
    }

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch("v_vec", (0..n_entries).map(expected));
    })?;

    // (a) oxyroot read-back: exact entry count and exact per-entry values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vals: Vec<Vec<Vec<String>>> = tree
        .branch("v_vec")
        .context("no branch v_vec")?
        .as_iter::<Vec<Vec<String>>>()?
        .collect();
    assert_eq!(vals.len(), n_entries as usize);
    for (i, v) in vals.iter().enumerate() {
        assert_eq!(v, &expected(i as i32), "v_vec[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification of every entry and every nested string,
    // compared byte for byte so the UTF-8 encoding is checked exactly.
    //
    // cling has no compiled CollectionProxy for `vector<vector<string>>`, so
    // an interpreted macro must generate the dictionary first (the same call
    // the ROOT-written reference fixture tests/stl_containers/stl_containers.C
    // uses before its `Branch` call), otherwise `SetBranchAddress` refuses the
    // branch address.
    let mut m = verify_prelude("o.root", n_entries as i64);
    m.push_str(
        r#"   gInterpreter->GenerateDictionary("vector<vector<string> >", "vector;string");
   std::vector<std::vector<std::string> > *v = 0;
   tree->SetBranchAddress("v_vec", &v);
   const char *utf8 = "\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80";
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: v_vec[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t kind = (Int_t)(i % 4);
      Int_t nl = 0;
      if (kind == 0) nl = 0;
      else if (kind == 1) nl = 1;
      else if (kind == 2) nl = 1;
      else nl = (Int_t)(i % 5) + 2;
      if ((Int_t)v->size() != nl) {
         printf("VERIFY: v_vec[%lld] size %d != %d\n", (Long64_t)i, (Int_t)v->size(), nl);
         gSystem->Exit(1);
         return;
      }
      if (kind == 1) {
         if ((Int_t)(*v)[0].size() != 0) {
            printf("VERIFY: v_vec[%lld][0] size %d != 0\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
      } else if (kind == 2) {
         if ((Int_t)(*v)[0].size() != 2) {
            printf("VERIFY: v_vec[%lld][0] size %d != 2\n", (Long64_t)i, (Int_t)(*v)[0].size());
            gSystem->Exit(1);
            return;
         }
         for (Int_t k = 0; k < 2; k++) {
            if ((*v)[0][k] != std::string("")) {
               printf("VERIFY: v_vec[%lld][0][%d] = '%s' != ''\n", (Long64_t)i, k, (*v)[0][k].c_str());
               gSystem->Exit(1);
               return;
            }
         }
      } else if (kind == 3) {
         if ((Int_t)(*v)[0].size() != 1 || (*v)[0][0] != std::string("")) {
            printf("VERIFY: v_vec[%lld][0] must be ['']\n", (Long64_t)i);
            gSystem->Exit(1);
            return;
         }
         for (Int_t j = 1; j < nl; j++) {
            Int_t jj = j - 1;
            Int_t nj = (Int_t)(*v)[j].size();
            if (nj != 2) {
               printf("VERIFY: v_vec[%lld][%d] size %d != 2\n", (Long64_t)i, j, nj);
               gSystem->Exit(1);
               return;
            }
            std::string e0 = Form("s%d-%d", (Int_t)i, jj);
            if ((*v)[j][0] != e0) {
               printf("VERIFY: v_vec[%lld][%d][0] = '%s' != '%s'\n", (Long64_t)i, j, (*v)[j][0].c_str(), e0.c_str());
               gSystem->Exit(1);
               return;
            }
            if ((*v)[j][1] != std::string(utf8)) {
               printf("VERIFY: v_vec[%lld][%d][1] = '%s' != '%s'\n", (Long64_t)i, j, (*v)[j][1].c_str(), utf8);
               gSystem->Exit(1);
               return;
            }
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

// ---------------------------------------------------------------------------
// Generated TStreamerInfo checksum verification (Lot 4, AC4)
// ---------------------------------------------------------------------------

/// Write a tree with a `Vec<i32>` and a `Vec<String>` branch (both generate
/// their `TStreamerInfo` on the fly — one `TStreamerSTL` element each), then
/// open the file in ROOT 6.32.24 and 6.40.06 and assert that the written
/// StreamerInfo records load cleanly: no checksum-mismatch warning, no
/// BuildCheck error, and the on-file records (`f->GetStreamerInfoList()`)
/// carry the exact expected `fClassVersion` (6 — the ROOT collection-proxy
/// class version, without which `TFile::ReadStreamerInfo` rejects the record
/// with `illegal uid=-2`) and `fCheckSum` (`vector<int>` = 9976712,
/// `vector<string>` = 269382332, both verified with `TClass::GetCheckSum()`
/// in the ROOT 6.32.24 and 6.40.06 REPLs) for both collection classes.
///
/// The macro runs through `root -l -b -q` (the `root -e` interpreter path
/// segfaults in this environment, so it is never used), and every failure
/// calls `gSystem->Exit(1)`, which the Rust side catches through
/// `output.status.success()` in [`run_verify_macro`].
#[test]
fn write_streamer_info_checksum_verified_by_root() -> Result<()> {
    let case = CaseDir::new("write_streamer_info_checksum_verified_by_root")?;

    let n_entries = 20i32;
    let path = write_tree(&case, oxyroot::Compression::None, |tree| {
        tree.new_branch(
            "v_i32",
            (0..n_entries).map(|i| {
                (0..vec_len(i))
                    .map(|j| i * 13 + j as i32)
                    .collect::<Vec<i32>>()
            }),
        );
        tree.new_branch(
            "v_str",
            (0..n_entries).map(|i| {
                (0..vec_len(i))
                    .map(|j| format!("s{}-{}", i, j))
                    .collect::<Vec<String>>()
            }),
        );
    })?;

    // (a) oxyroot read-back: exact entry count and per-entry values for both
    // generated-streamer branches.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), n_entries as i64, "entry count");
    let vi: Vec<Vec<i32>> = tree
        .branch("v_i32")
        .context("no branch v_i32")?
        .as_iter::<Vec<i32>>()?
        .collect();
    let vs: Vec<Vec<String>> = tree
        .branch("v_str")
        .context("no branch v_str")?
        .as_iter::<Vec<String>>()?
        .collect();
    assert_eq!(vi.len(), n_entries as usize);
    assert_eq!(vs.len(), n_entries as usize);
    for i in 0..n_entries {
        let expected_i: Vec<i32> = (0..vec_len(i)).map(|j| i * 13 + j as i32).collect();
        let expected_s: Vec<String> = (0..vec_len(i)).map(|j| format!("s{}-{}", i, j)).collect();
        assert_eq!(vi[i as usize], expected_i, "v_i32[{}]", i);
        assert_eq!(vs[i as usize], expected_s, "v_str[{}]", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT 6.32.24 verification:
    //  * capture every ROOT warning while opening + reading (a checksum
    //    mismatch in BuildCheck is reported as a warning),
    //  * assert the on-file StreamerInfo checksums equal the ROOT-computed
    //    values for the collection classes (no checksum warnings at all),
    //  * read every entry of both branches.
    //
    // The warning handler must be declared at top level: cling does not
    // allow function definitions inside the macro body. Cling additionally
    // segfaults when a top-level error handler is combined with a bare
    // `{ ... }` macro block, so all the verification logic lives in a named
    // wrapper function that is called explicitly at the end (the pattern
    // verified end-to-end with ROOT 6.32.24).
    let mut m = String::new();
    m.push_str(
        r#"#include "TError.h"
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
    );
    m.push_str(&verify_prelude("o.root", n_entries as i64));
    m.push_str(
        r#"
   // Read every entry of both generated-streamer branches: this is what
   // makes ROOT load the on-file StreamerInfo records (TClass::GetClass on
   // the collection proxies has no streamer infos before the first read).
   std::vector<int> *vi = 0;
   std::vector<std::string> *vs = 0;
   tree->SetBranchAddress("v_i32", &vi);
   tree->SetBranchAddress("v_str", &vs);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
   }
"#,
    );
    // The on-file record names are the Rust value-class names (`Vec<i32>`
    // marshals as `vector<int32_t>`, exactly like the names the writer emits
    // for the branch class), not ROOT's `vector<int>` spelling; the checksum
    // is the ROOT-computed one for the canonicalized proxy name.
    m.push_str(&verify_stl_streamer_info_snippet(
        &["vector<int32_t>", "vector<string>"],
        &[6, 6],
        &[9976712, 269382332],
    ));
    m.push_str(
        r#"
   // No checksum-mismatch warning may have been emitted: any warning whose
   // message mentions a checksum is a failure (ROOT prints
   // "has a different checksum than the previously loaded StreamerInfo").
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      if (strstr(os->GetString().Data(), "checksum") || strstr(os->GetString().Data(), "Checksum")) {
         gSystem->Exit(1);
         return;
      }
   }
   g_warnings = 0;
"#,
    );
    m.push_str(verify_footer());

    m.push_str("}\n");
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// LZMA (`Compression::Lzma(7)`) compression on write.
///
/// `rcompress::compress` produces ROOT LZMA blocks (9-byte `'X','Z',0`
/// header + `.xz` stream, mirroring `R__zipLZMA` in `core/lzma/src/ZipLZMA.c`)
/// for algorithm 2, and `RootFile::set_compression` accepts `Compression::Lzma(1..=9)`.
/// The read side (`103_root_diff_read.rs`) exercises ROOT-written 207 files; this
/// test exercises oxyroot-written ones.
#[test]
fn write_lzma_compression_tdd_red() -> Result<()> {
    // Strict assertion: this must either write a valid 207 file (with ROOT
    // verifying all 2000 entries) or fail loudly.
    compression_roundtrip(
        "write_lzma_compression_tdd_red",
        2000,
        oxyroot::Compression::Lzma(7),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Suite hygiene: no stray files may be left under the suite directory.
// ---------------------------------------------------------------------------

/// Every test above removes its own directory, so once all tests of this
/// process have finished, nothing this process created may remain under the
/// suite directory — that is the AC5 "no stray state" proof.
///
/// Two caveats, both handled here:
///
/// * `cargo test` runs the tests of a file in parallel threads, so a sibling
///   test may legitimately still be working in its own directory. The check
///   therefore waits until no registered test is running any more.
/// * `cargo test` may run two invocations of the same suite concurrently (e.g.
///   a workspace run plus a direct `--test` run), each in its own process. Such
///   a foreign test's directory is not a stray *of this process*, so it is
///   retried for a bounded grace period instead of failing immediately.
#[test]
fn no_stray_files_left() -> Result<()> {
    const SETTLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);
    const POLL_PERIOD: std::time::Duration = std::time::Duration::from_millis(100);

    let suite = std::path::Path::new(SUITE_DIR);
    let prefix = format!("{}-", std::process::id());
    let start = std::time::Instant::now();

    // Only directories belonging to *this* process (its pid is part of every
    // per-test directory name) are judged here: a sibling `cargo test`
    // invocation working in `<other-pid>-<test>` directories is not a stray of
    // this process, and waiting for it would never terminate.
    loop {
        let active = ACTIVE_TESTS.lock().unwrap().clone();
        let strays = if suite.exists() {
            fs::read_dir(suite)?
                .filter_map(|entry| entry.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with(&prefix))
                })
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };

        // A directory owned by a test still running in this process is expected.
        let leaked: Vec<String> = strays
            .iter()
            .filter(|p| {
                let name = Path::new(p).file_name().and_then(|s| s.to_str());
                let test = name
                    .map(|n| n[prefix.len()..].to_string())
                    .unwrap_or_default();
                !active.contains(&test)
            })
            .cloned()
            .collect();

        if active.is_empty() && leaked.is_empty() {
            break;
        }

        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "leftover entries under {} after {:?} (tests must clean up their own directory): {:?}; still-running tests: {:?}",
            SUITE_DIR,
            SETTLE_TIMEOUT,
            leaked,
            active
        );
        std::thread::sleep(POLL_PERIOD);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Lot 7c-3: `WriterTree::new_branch` defaults to split-99 columnar writing
// for a splittable custom struct, with a transparent unsplit fallback for a
// type ROOT's split writer cannot represent (here: a struct carrying a field
// with an unsupported `root_type`), never panicking at branch creation.
//
// The emitted split file is verified by ROOT under both 6.32.24 and 6.40.06
// with zero warnings/errors (top-level `SetErrorHandler` capture): whole
// struct `SetBranchAddress`, columnar child-branch access and the
// `TTreeReader` / `TTreeReaderArray` API, plus the on-file `TStreamerInfo`
// checksum parity against ROOT's own `TClass::GetCheckSum()` (never
// hardcoded).
// ---------------------------------------------------------------------------

/// Splittable flat custom struct for the Lot 7c-3 default-split tests: one
/// scalar of every primitive width plus two fixed arrays (a `float[3]` and an
/// unsigned `ushort[2]`), the shape ROOT's `Unroll` splits into one child
/// branch per field.
#[cfg(feature = "derive")]
#[derive(Marshaler)]
#[oxyroot(class_name = "DefaultSplitEvt")]
struct DefaultSplitEvt {
    id: i32,
    energy: f32,
    weight: f64,
    flag: bool,
    pos: [f32; 3],
    mask: [u16; 2],
}

/// Expected value of `DefaultSplitEvt` entry `i` (shared by the ROOT macro
/// and the oxyroot read-back so both sides compute the same expectation).
#[cfg(feature = "derive")]
fn default_split_evt_value(i: i32) -> DefaultSplitEvt {
    DefaultSplitEvt {
        id: i * 13 - 42,
        energy: i as f32 * 0.5,
        weight: i as f64 * 0.25,
        flag: i % 2 == 0,
        pos: [i as f32 + 0.5, 1.5, 2.5],
        mask: [i as u16, 7],
    }
}

/// Write the three Lot 7c-3 branches through `new_branch` /
/// `new_branch_with_split` into one file and verify every branch: the
/// splittable struct branch is split-99 columnar (verified by ROOT: whole
/// struct, columnar children, `TTreeReader` / `TTreeReaderArray`, checksum
/// parity, zero warnings), the explicit `split_level = 0` opt-out stays an
/// unsplit `TBranchElement`, and the unsplittable struct falls back to an
/// unsplit `TBranchElement` without panicking.
#[cfg(feature = "derive")]
#[test]
fn write_custom_struct_new_branch_default_split() -> Result<()> {
    let case = CaseDir::new("write_custom_struct_new_branch_default_split")?;
    let path = {
        let path = case.join("o.root");
        {
            let mut file = oxyroot::RootFile::create(&path)
                .with_context(|| format!("create {}", path.display()))?;
            file.set_compression(oxyroot::Compression::None)?;
            let mut tree = oxyroot::WriterTree::new("mytree");
            // (1) splittable struct: split-99 by default.
            tree.new_branch("evt", (0..40i32).map(default_split_evt_value));
            // (2) explicit unsplit opt-out.
            tree.new_branch_with_split("unsplit", (0..40i32).map(default_split_evt_value), 0)
                .context("new_branch_with_split 0")?;
            // (3) unsplittable struct: transparent unsplit fallback.
            tree.new_branch("bad", (0..40i32).map(vec_bad_struct_value));
            tree.write(&mut file).context("write tree")?;
            file.close().context("close file")?;
        }
        path
    };

    // (a) oxyroot read-back: every branch readable with exact values.
    let mut f =
        oxyroot::RootFile::open(&path).with_context(|| format!("open {}", path.display()))?;
    let tree = f.get_tree("mytree")?;
    assert_eq!(tree.entries(), 40, "entry count");
    // The splittable branch is split columnar: the child leaf branches exist.
    let ids: Vec<i32> = tree
        .branch("id")
        .context("no child branch id")?
        .as_iter::<i32>()?
        .collect();
    assert_eq!(ids.len(), 40, "id count");
    for (i, e) in ids.iter().enumerate() {
        assert_eq!(*e, default_split_evt_value(i as i32).id, "id[{}]", i);
    }
    let energies: Vec<f32> = tree
        .branch("energy")
        .context("no child branch energy")?
        .as_iter::<f32>()?
        .collect();
    for (i, e) in energies.iter().enumerate() {
        assert_eq!(
            *e,
            default_split_evt_value(i as i32).energy,
            "energy[{}]",
            i
        );
    }
    // The unsplit opt-out and the fallback branch read back as raw members.
    let unsplit_vals: Vec<DefaultSplitEvt> = tree
        .branch("unsplit")
        .context("no branch unsplit")?
        .get_basket(|r| {
            Ok(DefaultSplitEvt {
                id: r.read_i32()?,
                energy: r.read_f32()?,
                weight: r.read_f64()?,
                flag: r.read_bool()?,
                pos: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
                mask: [r.read_u16()?, r.read_u16()?],
            })
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    assert_eq!(unsplit_vals.len(), 40, "unsplit value count");
    for (i, v) in unsplit_vals.iter().enumerate() {
        let e = default_split_evt_value(i as i32);
        assert_eq!(v.id, e.id, "unsplit[{}].id", i);
        assert_eq!(v.energy, e.energy, "unsplit[{}].energy", i);
        assert_eq!(v.weight, e.weight, "unsplit[{}].weight", i);
        assert_eq!(v.flag, e.flag, "unsplit[{}].flag", i);
        assert_eq!(v.pos, e.pos, "unsplit[{}].pos", i);
        assert_eq!(v.mask, e.mask, "unsplit[{}].mask", i);
    }
    let bad_vals: Vec<VecBadStruct> = tree
        .branch("bad")
        .context("no branch bad")?
        .get_basket(|r| {
            Ok(VecBadStruct {
                b: r.read_bool()?,
                hits: r.read_struct_vec_nested_member(|r| {
                    let c = r.read_i32()?;
                    let sub =
                        r.read_struct_nested_member(|r| Ok(VecBadSub { d: r.read_i32()? }))?;
                    Ok(VecBadInner { c, sub })
                })?,
            })
        })
        .collect::<oxyroot::MarshallerResult<Vec<_>>>()?;
    assert_eq!(bad_vals.len(), 40, "bad value count");
    for (i, v) in bad_vals.iter().enumerate() {
        let e = vec_bad_struct_value(i as i32);
        assert_eq!(v.b, e.b, "bad[{}].b", i);
        assert_eq!(v.hits.len(), e.hits.len(), "bad[{}].hits.len", i);
        assert_eq!(v.hits[0].c, e.hits[0].c, "bad[{}].hits[0].c", i);
        assert_eq!(v.hits[0].sub.d, e.hits[0].sub.d, "bad[{}].hits[0].sub.d", i);
    }
    drop(tree);
    drop(f);

    // (b) ROOT verification with a top-level warning handler: every ROOT
    // warning captured while opening + reading fails the test. The handler is
    // declared at top level and the whole verification runs inside a named
    // `verify()` function (a bare top-level `verify();` call is invalid C++).
    let mut m = String::new();
    m.push_str(
        r#"#include "TError.h"
#include "TTreeReader.h"
#include "TTreeReaderArray.h"
#include "TTreeReaderValue.h"
#include <vector>
static TList *g_warnings = 0;
static void capture_warning(int level, Bool_t, const char *location, const char *msg) {
   if (level == kWarning && g_warnings) {
      g_warnings->Add(new TObjString(Form("%s: %s", location, msg)));
   }
}
"#,
    );
    // The struct definitions must be at the macro's top level, BEFORE
    // `void verify()` (a struct defined inside a function body is compiled by
    // cling into a real C++ object, which `SetBranchAddress` then rejects).
    m.push_str(
        r#"struct DefaultSplitEvt {
   Int_t id;
   Float_t energy;
   Double_t weight;
   Bool_t flag;
   Float_t pos[3];
   UShort_t mask[2];
};
struct VecBadSub {
   Int_t d;
};
struct VecBadInner {
   Int_t c;
   VecBadSub sub;
};
struct VecBadStruct {
   Bool_t b;
   std::vector<VecBadInner> hits;
};
void verify() {
   TList warnings;
   g_warnings = &warnings;
   SetErrorHandler(capture_warning);
"#,
    );
    m.push_str(&verify_prelude("o.root", 40));
    m.push_str(
        r#"
   // --- (1) the splittable struct: split-99 columnar hierarchy.
   TBranch *bp = tree->GetBranch("evt");
   if (!bp) {
      printf("VERIFY: no branch evt\n");
      gSystem->Exit(1);
      return;
   }
   if (bp->GetSplitLevel() != 99) {
      printf("VERIFY: evt GetSplitLevel() %d != 99\n", bp->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }
   if (bp->GetListOfBranches()->GetEntriesFast() != 6) {
      printf("VERIFY: evt has %d sub-branches, expected 6\n",
             bp->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }
   // Whole-struct access through the split parent.
   DefaultSplitEvt *v = 0;
   tree->SetBranchAddress("evt", &v);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!v) {
         printf("VERIFY: evt[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ee = (Float_t)i * 0.5;
      Double_t ew = (Double_t)i * 0.25;
      Bool_t ef = (Bool_t)((Int_t)i % 2 == 0);
      Float_t ep[3] = { (Float_t)((Float_t)i + 0.5), (Float_t)1.5, (Float_t)2.5 };
      UShort_t em[2] = { (UShort_t)i, (UShort_t)7 };
      if (v->id != ei) {
         printf("VERIFY: evt[%lld].id = %d != %d\n", (Long64_t)i, v->id, ei);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->energy - ee) > 1e-6) {
         printf("VERIFY: evt[%lld].energy = %g != %g\n", (Long64_t)i, (Double_t)v->energy, (Double_t)ee);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(v->weight - ew) > 1e-12) {
         printf("VERIFY: evt[%lld].weight = %g != %g\n", (Long64_t)i, v->weight, ew);
         gSystem->Exit(1);
         return;
      }
      if (v->flag != ef) {
         printf("VERIFY: evt[%lld].flag = %d != %d\n", (Long64_t)i, (Int_t)v->flag, (Int_t)ef);
         gSystem->Exit(1);
         return;
      }
      for (Int_t j = 0; j < 3; j++) {
         if (TMath::Abs(v->pos[j] - ep[j]) > 1e-6) {
            printf("VERIFY: evt[%lld].pos[%d] = %g != %g\n", (Long64_t)i, j, (Double_t)v->pos[j], (Double_t)ep[j]);
            gSystem->Exit(1);
            return;
         }
      }
      for (Int_t j = 0; j < 2; j++) {
         if (v->mask[j] != em[j]) {
            printf("VERIFY: evt[%lld].mask[%d] = %d != %d\n", (Long64_t)i, j, (Int_t)v->mask[j], (Int_t)em[j]);
            gSystem->Exit(1);
            return;
         }
      }
   }
   // Columnar access: every child leaf branch read back individually.
   Int_t cid = 0;
   Float_t cen = 0;
   tree->SetBranchAddress("id", &cid);
   tree->SetBranchAddress("energy", &cen);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: columnar GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      Float_t ee = (Float_t)i * 0.5;
      if (cid != ei) {
         printf("VERIFY: id[%lld] = %d != %d\n", (Long64_t)i, cid, ei);
         gSystem->Exit(1);
         return;
      }
      if (TMath::Abs(cen - ee) > 1e-6) {
         printf("VERIFY: energy[%lld] = %g != %g\n", (Long64_t)i, (Double_t)cen, (Double_t)ee);
         gSystem->Exit(1);
         return;
      }
   }
   // Columnar access through the TTreeReader / TTreeReaderArray API. The
   // `[T; N]` children carry the ROOT `Unroll` branch name WITH the array
   // dimension (`pos[3]`, `mask[2]`; the leaf name drops it), which is the
   // name `TTreeReader` resolves.
   {
      TTreeReader reader(tree);
      TTreeReaderValue<Int_t> rid(reader, "id");
      TTreeReaderValue<Float_t> ren(reader, "energy");
      TTreeReaderValue<Double_t> rwt(reader, "weight");
      TTreeReaderArray<Float_t> rpos(reader, "pos[3]");
      TTreeReaderArray<UShort_t> rmask(reader, "mask[2]");
      Long64_t n = 0;
      while (reader.Next()) {
         Int_t ei = (Int_t)n * 13 - 42;
         Float_t ee = (Float_t)n * 0.5;
         Double_t ew = (Double_t)n * 0.25;
         Float_t ep[3] = { (Float_t)((Float_t)n + 0.5), (Float_t)1.5, (Float_t)2.5 };
         UShort_t em[2] = { (UShort_t)n, (UShort_t)7 };
         if (*rid != ei) {
            printf("VERIFY: reader id[%lld] = %d != %d\n", (Long64_t)n, *rid, ei);
            gSystem->Exit(1);
            return;
         }
         if (TMath::Abs(*ren - ee) > 1e-6) {
            printf("VERIFY: reader energy[%lld] = %g != %g\n", (Long64_t)n, (Double_t)*ren, (Double_t)ee);
            gSystem->Exit(1);
            return;
         }
         if (TMath::Abs(*rwt - ew) > 1e-12) {
            printf("VERIFY: reader weight[%lld] = %g != %g\n", (Long64_t)n, *rwt, ew);
            gSystem->Exit(1);
            return;
         }
         for (Int_t j = 0; j < 3; j++) {
            if (TMath::Abs(rpos[j] - ep[j]) > 1e-6) {
               printf("VERIFY: reader pos[%lld][%d] = %g != %g\n", (Long64_t)n, j, (Double_t)rpos[j], (Double_t)ep[j]);
               gSystem->Exit(1);
               return;
            }
         }
         for (Int_t j = 0; j < 2; j++) {
            if (rmask[j] != em[j]) {
               printf("VERIFY: reader mask[%lld][%d] = %d != %d\n", (Long64_t)n, j, (Int_t)rmask[j], (Int_t)em[j]);
               gSystem->Exit(1);
               return;
            }
         }
         n++;
      }
      if (n != 40) {
         printf("VERIFY: reader saw %lld entries, expected 40\n", (Long64_t)n);
         gSystem->Exit(1);
         return;
      }
   }
   // On-file TStreamerInfo checksum parity for the split class (never
   // hardcoded — ROOT computes it).
   {
      TClass *cls = TClass::GetClass("DefaultSplitEvt");
      if (!cls) {
         printf("VERIFY: no TClass DefaultSplitEvt\n");
         gSystem->Exit(1);
         return;
      }
      TBranchElement *be = (TBranchElement*)tree->GetBranch("evt");
      TVirtualStreamerInfo *info = be->GetInfo();
      if (!info) {
         printf("VERIFY: branch evt has no streamer info\n");
         gSystem->Exit(1);
         return;
      }
      if (info->GetCheckSum() != cls->GetCheckSum()) {
         printf("VERIFY: on-file checksum %u != TClass checksum %u\n",
                info->GetCheckSum(), cls->GetCheckSum());
         gSystem->Exit(1);
         return;
      }
      if (strcmp(info->GetName(), "DefaultSplitEvt") != 0) {
         printf("VERIFY: on-file streamer info name '%s' != DefaultSplitEvt\n", info->GetName());
         gSystem->Exit(1);
         return;
      }
   }
   // --- (2) the explicit split_level = 0 opt-out stays unsplit.
   TBranch *bu = tree->GetBranch("unsplit");
   if (!bu) {
      printf("VERIFY: no branch unsplit\n");
      gSystem->Exit(1);
      return;
   }
   if (bu->GetSplitLevel() != 0) {
      printf("VERIFY: unsplit GetSplitLevel() %d != 0\n", bu->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }
   if (bu->GetListOfBranches()->GetEntriesFast() != 0) {
      printf("VERIFY: unsplit has %d sub-branches, expected 0\n",
             bu->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }
   DefaultSplitEvt *uv = 0;
   tree->SetBranchAddress("unsplit", &uv);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: unsplit GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!uv) {
         printf("VERIFY: unsplit[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Int_t ei = (Int_t)i * 13 - 42;
      if (uv->id != ei) {
         printf("VERIFY: unsplit[%lld].id = %d != %d\n", (Long64_t)i, uv->id, ei);
         gSystem->Exit(1);
         return;
      }
   }
   // --- (3) the unsplittable struct fell back to an unsplit branch.
   TBranch *bb = tree->GetBranch("bad");
   if (!bb) {
      printf("VERIFY: no branch bad\n");
      gSystem->Exit(1);
      return;
   }
   if (bb->GetSplitLevel() != 0) {
      printf("VERIFY: bad GetSplitLevel() %d != 0\n", bb->GetSplitLevel());
      gSystem->Exit(1);
      return;
   }
   if (bb->GetListOfBranches()->GetEntriesFast() != 0) {
      printf("VERIFY: bad has %d sub-branches, expected 0\n",
             bb->GetListOfBranches()->GetEntriesFast());
      gSystem->Exit(1);
      return;
   }
   VecBadStruct *bv = 0;
   tree->SetBranchAddress("bad", &bv);
   for (Long64_t i = 0; i < tree->GetEntries(); i++) {
      if (tree->GetEntry(i) <= 0) {
         printf("VERIFY: bad GetEntry(%lld) failed\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      if (!bv) {
         printf("VERIFY: bad[%lld] is null\n", (Long64_t)i);
         gSystem->Exit(1);
         return;
      }
      Bool_t eb = (Bool_t)((Int_t)i % 2 == 0);
      Int_t ec = (Int_t)i * 7 + 3;
      Int_t ed = (Int_t)i;
      if (bv->b != eb) {
         printf("VERIFY: bad[%lld].b = %d != %d\n", (Long64_t)i, (Int_t)bv->b, (Int_t)eb);
         gSystem->Exit(1);
         return;
      }
      if ((Int_t)bv->hits.size() != 1) {
         printf("VERIFY: bad[%lld].hits.size() = %d != 1\n", (Long64_t)i, (Int_t)bv->hits.size());
         gSystem->Exit(1);
         return;
      }
      if (bv->hits[0].c != ec) {
         printf("VERIFY: bad[%lld].hits[0].c = %d != %d\n", (Long64_t)i, bv->hits[0].c, ec);
         gSystem->Exit(1);
         return;
      }
      if (bv->hits[0].sub.d != ed) {
         printf("VERIFY: bad[%lld].hits[0].sub.d = %d != %d\n", (Long64_t)i, bv->hits[0].sub.d, ed);
         gSystem->Exit(1);
         return;
      }
   }
   // No ROOT warning may have been emitted while reading the file.
   for (Int_t w = 0; w < warnings.GetEntries(); w++) {
      TObjString *os = (TObjString*)warnings.At(w);
      printf("VERIFY: warning captured: %s\n", os->GetString().Data());
      gSystem->Exit(1);
      return;
   }
   g_warnings = 0;
"#,
    );
    m.push_str(verify_footer());
    m.push_str("}\n");
    fs::write(case.join("verify.C"), m)?;
    run_verify_macro(&case, "verify.C")?;

    drop(case);
    Ok(())
}

/// Manual `Marshaler` struct UNSPLITTABLE by the split writer: a `Vec<Inner>`
/// field whose ELEMENT struct carries a field ROOT cannot split inside a
/// `kSTLMemberNode` column (a nested struct — `validate_stl_element_fields`
/// rejects `Vec<Inner>` elements with a `nested` field). `prepare_split_branch`
/// rejects it, so `new_branch` must fall back to the unsplit writer WITHOUT
/// panicking. The struct's own `TStreamerInfo` builds fine (the unsupported
/// element kind lives in the vector's element descriptor, which the streamer
/// builder emits as a `TStreamerSTL` `vector<Inner>` without walking it), so
/// the fallback branch writes a valid file.
struct VecBadStruct {
    b: bool,
    hits: Vec<VecBadInner>,
}

/// Element struct of [`VecBadStruct`]'s vector field: one nested struct field
/// (ROOT cannot split a nested struct inside a `kSTLMemberNode` column).
struct VecBadInner {
    c: i32,
    sub: VecBadSub,
}

/// Nested payload of [`VecBadInner`].
struct VecBadSub {
    d: i32,
}

impl Marshaler for VecBadStruct {
    fn marshal(&self, w: &mut oxyroot::WBuffer) -> MarshallerResult<i64> {
        let n = Marshaler::marshal(&self.b, w)?;
        oxyroot::WBuffer::write_struct_vec_nested_member(w, &self.hits[..])?;
        Ok(n)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Struct {
            fields: vec![
                StructField {
                    name: "b",
                    root_type: "bool",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "hits",
                    root_type: "",
                    array_len: None,
                    vec: Some(StructVecElement {
                        root_type: "VecBadInner",
                        ctype: 61,
                        esize: 8,
                        inner_class_name: Some("VecBadInner"),
                    }),
                    nested: Some({
                        let fields: &'static [StructField] = Box::leak(
                            vec![
                                StructField {
                                    name: "c",
                                    root_type: "int",
                                    array_len: None,
                                    vec: None,
                                    nested: None,
                                },
                                StructField {
                                    name: "sub",
                                    root_type: "",
                                    array_len: None,
                                    vec: None,
                                    nested: Some({
                                        let sub_fields: &'static [StructField] = Box::leak(
                                            vec![StructField {
                                                name: "d",
                                                root_type: "int",
                                                array_len: None,
                                                vec: None,
                                                nested: None,
                                            }]
                                            .into_boxed_slice(),
                                        );
                                        NestedStructInfo {
                                            class_name: "VecBadSub",
                                            fields: sub_fields,
                                        }
                                    }),
                                },
                            ]
                            .into_boxed_slice(),
                        );
                        NestedStructInfo {
                            class_name: "VecBadInner",
                            fields,
                        }
                    }),
                },
            ],
        }
    }
    fn root_code() -> String {
        "VecBadStruct".to_string()
    }
    fn class_name() -> String {
        "VecBadStruct".to_string()
    }
}

impl Marshaler for VecBadInner {
    fn marshal(&self, w: &mut oxyroot::WBuffer) -> MarshallerResult<i64> {
        let n = Marshaler::marshal(&self.c, w)?;
        oxyroot::WBuffer::write_struct_nested_member(w, &self.sub)?;
        Ok(n)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Struct {
            fields: vec![
                StructField {
                    name: "c",
                    root_type: "int",
                    array_len: None,
                    vec: None,
                    nested: None,
                },
                StructField {
                    name: "sub",
                    root_type: "",
                    array_len: None,
                    vec: None,
                    nested: Some({
                        let fields: &'static [StructField] = Box::leak(
                            vec![StructField {
                                name: "d",
                                root_type: "int",
                                array_len: None,
                                vec: None,
                                nested: None,
                            }]
                            .into_boxed_slice(),
                        );
                        NestedStructInfo {
                            class_name: "VecBadSub",
                            fields,
                        }
                    }),
                },
            ],
        }
    }
    fn root_code() -> String {
        "VecBadInner".to_string()
    }
    fn class_name() -> String {
        "VecBadInner".to_string()
    }
}

impl Marshaler for VecBadSub {
    fn marshal(&self, w: &mut oxyroot::WBuffer) -> MarshallerResult<i64> {
        Marshaler::marshal(&self.d, w)
    }
    fn kind() -> MarshallerKind {
        MarshallerKind::Struct {
            fields: vec![StructField {
                name: "d",
                root_type: "int",
                array_len: None,
                vec: None,
                nested: None,
            }],
        }
    }
    fn root_code() -> String {
        "VecBadSub".to_string()
    }
    fn class_name() -> String {
        "VecBadSub".to_string()
    }
}

fn vec_bad_struct_value(i: i32) -> VecBadStruct {
    VecBadStruct {
        b: i % 2 == 0,
        hits: vec![VecBadInner {
            c: i * 7 + 3,
            sub: VecBadSub { d: i },
        }],
    }
}
