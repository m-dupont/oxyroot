// Suite hygiene: no stray files may be left under the suite directory
// (pure code motion out of `oxyroot/tests/104_root_diff_write.rs`).

use crate::diff_write::common::{ACTIVE_TESTS, SUITE_DIR};
use anyhow::Result;
use std::fs;
use std::path::Path;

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
