//! Compile-fail tests for `#[derive(Marshaler)]` (acceptance criterion 2).
//!
//! Each fixture below must be rejected **at compile time** with a clear
//! `syn::Error` diagnostic; the fixtures live in `tests/ui/` and are checked
//! with the hand-rolled `compile_fail` runner below (the `trybuild` crate is
//! deliberately not added as a dependency).
//!
//! The runner compiles each fixture as a standalone crate against the
//! already-built `oxyroot` (`.rmeta` / `.rlib`) and `oxyroot_derive` (proc-macro
//! shared library) artifacts of the current workspace build and requires a
//! non-zero exit status with the expected diagnostic text in the output.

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

/// Collect all files under `dir` whose name matches `pred`, sorted from
/// newest modification time to oldest.
fn all_matching_newest_first(dir: &Path, pred: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut matches: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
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
                matches.push((mt, path));
            }
        }
    }
    matches.sort_by(|(t_a, _), (t_b, _)| t_b.cmp(t_a));
    matches.into_iter().map(|(_, p)| p).collect()
}

/// Locate the active Cargo build profile directory (e.g. `target/debug`).
///
/// Inspects `current_exe()` first so custom `CARGO_TARGET_DIR` layouts,
/// Cargo's `deps/` layout, this workspace's `build/<pkg>/<hash>/out/` layout,
/// and non-debug profiles resolve automatically, falling back to
/// `CARGO_TARGET_DIR` or `../target/debug`.
fn profile_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            if parent.file_name().is_some_and(|name| name == "deps") {
                if let Some(profile) = parent.parent() {
                    return profile.to_path_buf();
                }
            }
        }
        for ancestor in exe.ancestors() {
            if ancestor.file_name().is_some_and(|name| name == "build") {
                if let Some(profile) = ancestor.parent() {
                    return profile.to_path_buf();
                }
            }
        }
    }

    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"));
    target.join("debug")
}

/// Return the `rustc` binary matching the current Cargo/toolchain invocation.
fn rustc_bin() -> PathBuf {
    std::env::var_os("RUSTC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rustc"))
}

/// Verify that `artifact` can be loaded by the active `rustc` as `--extern <crate_name>=...`.
///
/// Guards against toolchain mismatches in shared `target/` directories (e.g.
/// switching between stable and nightly) as well as incomplete artifacts.
fn is_compatible_extern(search_paths: &[PathBuf], crate_name: &str, artifact: &Path) -> bool {
    let out_dir = std::env::temp_dir().join(format!(
        "oxyroot_derive_probe_{}_{}",
        std::process::id(),
        crate_name
    ));
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).unwrap();

    let probe_rs = out_dir.join("probe.rs");
    std::fs::write(&probe_rs, format!("extern crate {crate_name};\n")).unwrap();

    let mut cmd = Command::new(rustc_bin());
    cmd.args([
        "--edition",
        "2021",
        "--crate-type",
        "lib",
        "--emit",
        "metadata",
    ]);
    for dir in search_paths {
        cmd.arg("-L").arg(dir);
    }
    let ok = cmd
        .args([
            "--extern",
            &format!("{crate_name}={}", artifact.display()),
            "-o",
            out_dir.join("probe.rmeta").to_str().unwrap(),
            probe_rs.to_str().unwrap(),
        ])
        .output()
        .is_ok_and(|out| out.status.success());

    let _ = std::fs::remove_dir_all(&out_dir);
    ok
}

/// Locate the freshly built `oxyroot` metadata (`.rmeta` paired with a
/// `.rlib`, or `.rlib` fallback) and `oxyroot_derive` proc-macro shared library.
///
/// Starting from `liboxyroot-*.rlib` skips `cargo clippy` / `cargo check`
/// metadata-only (and 0-byte) `.rmeta` files. On nightly Rust, full metadata
/// lives in the sibling `.rmeta` rather than the `.rlib` stub, so a non-empty
/// sibling `.rmeta` is preferred when present, and each candidate is probed with
/// `rustc` to ensure toolchain compatibility.
fn locate_artifacts(profile_dir: &Path, search_paths: &[PathBuf]) -> (PathBuf, PathBuf) {
    let oxyroot_rlibs = all_matching_newest_first(profile_dir, |n| {
        n.starts_with("liboxyroot-") && n.ends_with(".rlib")
    });

    let oxyroot_meta = oxyroot_rlibs
        .into_iter()
        .map(|rlib| {
            let sibling_rmeta = rlib.with_extension("rmeta");
            if sibling_rmeta
                .metadata()
                .map(|m| m.len() > 0)
                .unwrap_or(false)
            {
                sibling_rmeta
            } else {
                rlib
            }
        })
        .find(|candidate| is_compatible_extern(search_paths, "oxyroot", candidate))
        .expect("compatible oxyroot .rmeta or .rlib not found under target profile directory");

    // oxyroot_derive: the proc-macro shared library ({prefix}oxyroot_derive-*{suffix}).
    let derive_prefix = format!("{}oxyroot_derive-", std::env::consts::DLL_PREFIX);
    let derive_suffix = std::env::consts::DLL_SUFFIX;
    let derive_libs = all_matching_newest_first(profile_dir, |n| {
        n.starts_with(&derive_prefix) && n.ends_with(derive_suffix)
    });

    let derive_lib = derive_libs
        .into_iter()
        .find(|candidate| is_compatible_extern(search_paths, "oxyroot_derive", candidate))
        .expect("compatible oxyroot_derive proc-macro shared library not found under target profile directory");

    (oxyroot_meta, derive_lib)
}

/// Collect artifact search directories under the profile directory (`deps/`
/// and `build/<pkg>/<hash>/out`) so a standalone `rustc` invocation can
/// resolve oxyroot's transitive dependencies (`log`, `riofs`, ...).
fn artifact_search_paths(profile_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let deps = profile_dir.join("deps");
    if deps.is_dir() {
        dirs.push(deps);
    }

    let build = profile_dir.join("build");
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

/// Compile one fixture (metadata only) and return (success, combined output).
fn compile_fixture(
    search_paths: &[PathBuf],
    oxyroot_meta: &Path,
    derive_lib: &Path,
    fixture: &str,
) -> (bool, String) {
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
    let mut cmd = Command::new(rustc_bin());
    cmd.args([
        "--edition",
        "2021",
        "--crate-type",
        "lib",
        "--emit",
        "metadata",
    ]);
    for dir in search_paths {
        cmd.arg("-L").arg(dir);
    }
    let out = cmd
        .args([
            "--extern",
            &format!("oxyroot={}", oxyroot_meta.display()),
            "--extern",
            &format!("oxyroot_derive={}", derive_lib.display()),
            "-o",
            out_dir.join("fixture.rmeta").to_str().unwrap(),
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
    let profile_dir = profile_dir();
    let search_paths = artifact_search_paths(&profile_dir);
    let (oxyroot_meta, derive_lib) = locate_artifacts(&profile_dir, &search_paths);
    for (fixture, expected) in CASES {
        let (success, output) = compile_fixture(&search_paths, &oxyroot_meta, &derive_lib, fixture);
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
