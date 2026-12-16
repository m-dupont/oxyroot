//! Compile-fail tests for `#[derive(Marshaler)]` (acceptance criterion 2).
//!
//! Each fixture below must be rejected **at compile time** with a clear
//! `syn::Error` diagnostic; the fixtures live in `tests/ui/` and are checked
//! with the hand-rolled `compile_fail` runner below (the `trybuild` crate is
//! deliberately not added as a dependency).
//!
//! The runner compiles each fixture as a standalone crate against the
//! already-built `oxyroot` (rlib) and `oxyroot_derive` (proc-macro `.so`)
//! artifacts of the current workspace build and requires a non-zero exit
//! status with the expected diagnostic text in the output.

use std::path::{Path, PathBuf};
use std::process::Command;

/// One fixture: file name and the diagnostic substring the macro must emit.
const CASES: &[(&str, &str)] = &[
    ("marshaler_reject_string", "use `String` instead"),
    ("marshaler_reject_vec", "supports only 1D `Vec<T>` members"),
    (
        "marshaler_reject_vec_nested",
        "supports only 1D `Vec<T>` members",
    ),
    (
        "marshaler_reject_vec_custom_struct",
        "the trait bound `Inner: Marshaler` is not satisfied",
    ),
    (
        "marshaler_reject_nested",
        "the trait bound `Inner: Marshaler` is not satisfied",
    ),
    (
        "marshaler_reject_array_elem_nested",
        "the trait bound `Inner: Marshaler` is not satisfied",
    ),
    ("marshaler_reject_enum", "enums are not supported"),
    ("marshaler_reject_tuple", "tuple structs are not supported"),
    ("marshaler_reject_unit", "unit structs are not supported"),
    (
        "marshaler_reject_generic",
        "generic structs are not supported",
    ),
    (
        "marshaler_reject_2d_array",
        "cannot parse array element type",
    ),
    ("marshaler_reject_reference", "references are not allowed"),
    ("marshaler_reject_unknown_key", "Unknown field"),
    (
        "marshaler_reject_array_elem",
        "array element type `String` is not supported",
    ),
];

/// Recursively find the most recently modified file under `dir` whose name
/// matches `pred`.
fn newest_matching(dir: &Path, pred: impl Fn(&str) -> bool) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !pred(&name) {
                    continue;
                }
                let Ok(mt) = entry.metadata().and_then(|m| m.modified()) else {
                    continue;
                };
                if best.as_ref().is_none_or(|(t, _)| mt > *t) {
                    best = Some((mt, path));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Locate the freshly built oxyroot rlib / oxyroot_derive proc-macro `.so`.
///
/// Workspace artifacts live under `target/debug/build/<pkg>/<hash>/out/` in
/// this project (custom target layout), so the artifacts are found by a
/// recursive search for the newest matching file.
fn locate_artifacts() -> (PathBuf, PathBuf) {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = manifest.join("../target");
    let deps = target.join("debug").join("deps");

    // oxyroot: a rlib named liboxyroot-*.rlib (never the oxyroot_derive one).
    let oxyroot_rlib = newest_matching(&target, |n| {
        n.starts_with("liboxyroot-") && n.ends_with(".rlib")
    })
    .or_else(|| {
        newest_matching(&deps, |n| {
            n.starts_with("liboxyroot-") && n.ends_with(".rlib")
        })
    })
    .expect("oxyroot rlib not found under target/");

    // oxyroot_derive: the proc-macro shared object liboxyroot_derive-*.so
    // (proc-macro crates link as .so on Linux, not as .rlib).
    let derive_so = newest_matching(&target, |n| {
        n.starts_with("liboxyroot_derive-") && n.ends_with(".so")
    })
    .or_else(|| {
        newest_matching(&deps, |n| {
            n.starts_with("liboxyroot_derive-") && n.ends_with(".so")
        })
    })
    .expect("oxyroot_derive proc-macro .so not found under target/");

    (oxyroot_rlib, derive_so)
}

/// Collect every artifact directory under `target/debug/build` so a
/// standalone `rustc` invocation can resolve oxyroot's transitive
/// dependencies (`log`, `riofs`, ...) through `-L` search paths.
fn artifact_search_paths(target: &Path) -> Vec<PathBuf> {
    let build = target.join("debug").join("build");
    let mut dirs = Vec::new();
    let Ok(entries) = std::fs::read_dir(&build) else {
        return dirs;
    };
    for pkg in entries.flatten() {
        if !pkg.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(hashes) = std::fs::read_dir(pkg.path()) else {
            continue;
        };
        for hash in hashes.flatten() {
            let out = hash.path().join("out");
            if out.is_dir() {
                dirs.push(out);
            }
        }
    }
    dirs
}

/// Compile one fixture and return (success, combined output).
fn compile_fixture(oxyroot_rlib: &Path, derive_so: &Path, fixture: &str) -> (bool, String) {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture_path = manifest.join("tests/ui").join(format!("{fixture}.rs"));
    assert!(
        fixture_path.exists(),
        "missing fixture {}",
        fixture_path.display()
    );

    let out_dir = std::env::temp_dir().join(format!(
        "oxyroot_derive_compile_fail_{}_{}",
        std::process::id(),
        fixture
    ));
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).unwrap();

    // oxyroot must be passed both as an explicit `--extern` (the crate under
    // test is used directly) and via `-L` search paths for its transitive
    // dependencies (log, riofs, ...).
    let rustc = std::env::var_os("RUSTC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rustc"));
    let mut cmd = Command::new(rustc);
    cmd.args(["--edition", "2021", "--crate-type", "lib", "--emit", "link"]);
    for dir in artifact_search_paths(&manifest.join("../target")) {
        cmd.arg("-L").arg(dir);
    }
    let out = cmd
        .args([
            "--extern",
            &format!("oxyroot={}", oxyroot_rlib.display()),
            "--extern",
            &format!("oxyroot_derive={}", derive_so.display()),
            "-o",
            out_dir.join("fixture.rlib").to_str().unwrap(),
            fixture_path.to_str().unwrap(),
        ])
        .output()
        .expect("run rustc");

    let _ = std::fs::remove_dir_all(&out_dir);
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn marshaler_derive_rejects_unsupported_shapes() {
    let (oxyroot_rlib, derive_so) = locate_artifacts();
    for (fixture, expected) in CASES {
        let (success, output) = compile_fixture(&oxyroot_rlib, &derive_so, fixture);
        assert!(
            !success,
            "fixture {fixture}.rs must NOT compile, but it did"
        );
        assert!(
            output.contains(expected),
            "fixture {fixture}.rs must report a diagnostic containing \
             `{expected}`; got:\n{output}"
        );
    }
}
