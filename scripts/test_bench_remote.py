#!/usr/bin/env python3
"""Unit tests for scripts/bench_remote.py (100% offline, host-agnostic)."""

from __future__ import annotations

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

_SCRIPT_DIR = Path(__file__).resolve().parent
if str(_SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPT_DIR))

import bench_remote  # noqa: E402


class BenchRemoteTests(unittest.TestCase):
    def test_load_dotenv_and_precedence(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            env_file = Path(tmp) / ".env"
            env_file.write_text(
                "\n".join(
                    [
                        "# comment",
                        "OXYROOT_BENCH_SSH=user@from-file.example.com",
                        'OXYROOT_BENCH_HOST="from-file"',
                        "export OXYROOT_BENCH_CORES='0-3'",
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            parsed = bench_remote.load_dotenv(env_file)
            self.assertEqual(parsed["OXYROOT_BENCH_SSH"], "user@from-file.example.com")
            self.assertEqual(parsed["OXYROOT_BENCH_HOST"], "from-file")
            self.assertEqual(parsed["OXYROOT_BENCH_CORES"], "0-3")

            with mock.patch.dict(os.environ, {"OXYROOT_BENCH_HOST": "from-env"}, clear=False):
                parser = bench_remote.build_parser(parsed)
                args = parser.parse_args([])
                self.assertEqual(args.ssh_target, "user@from-file.example.com")
                self.assertEqual(args.host, "from-env")
                self.assertEqual(args.cores, "0-3")

                args_cli = parser.parse_args(["--host", "from-cli"])
                self.assertEqual(args_cli.host, "from-cli")

    def test_derive_host_from_ssh(self) -> None:
        self.assertEqual(
            bench_remote.derive_host_from_ssh("user@bench-host.example.com"),
            "bench-host",
        )
        self.assertEqual(bench_remote.derive_host_from_ssh("mybox"), "mybox")

    def test_missing_ssh_target_fails_with_hint(self) -> None:
        with (
            mock.patch.dict(os.environ, {}, clear=True),
            mock.patch.object(bench_remote, "load_dotenv", return_value={}),
        ):
            with self.assertRaises(SystemExit) as ctx:
                bench_remote.main([])
            self.assertIn(".env.example", str(ctx.exception))

    def test_build_remote_script_clean_mode_with_pinning(self) -> None:
        script = bench_remote.build_remote_bench_script(
            remote_dir=".cache/oxyroot-bench",
            repo_url="git@example.com:org/oxyroot.git",
            bench_ref="refs/heads/_bench",
            commit_sha="dfc53d1abcdef",
            cores="0-3",
            benches=["read", "write"],
            bench_filter=None,
            host="bench-host",
            label="opt7",
            wip=False,
        )
        self.assertIn("flock 9", script)
        self.assertIn('. "$HOME/.cargo/env"', script)
        self.assertIn("/proc/loadavg", script)
        self.assertIn("git fetch origin _bench", script)
        self.assertIn("git checkout --detach dfc53d1abcdef", script)
        self.assertIn("git reset --hard dfc53d1abcdef", script)
        self.assertIn('export CARGO_TARGET_DIR="$TARGET_DIR"', script)
        self.assertIn('rm -rf "$TARGET_DIR/criterion"', script)
        self.assertIn(
            "taskset -c 0-3 cargo bench -p oxyroot --all-features --bench read",
            script,
        )
        self.assertIn(
            "taskset -c 0-3 cargo bench -p oxyroot --all-features --bench write",
            script,
        )
        self.assertIn('--criterion-dir "$TARGET_DIR/criterion"', script)
        self.assertIn("--host bench-host", script)
        self.assertIn("--label opt7", script)

    def test_build_remote_script_wip_without_pinning(self) -> None:
        script = bench_remote.build_remote_bench_script(
            remote_dir=".cache/oxyroot-bench",
            repo_url="git@example.com:org/oxyroot.git",
            bench_ref="refs/heads/_bench",
            commit_sha="dfc53d1",
            cores=None,
            benches=["read"],
            bench_filter="read_primitives/from_bytes_i32",
            host="bench-host",
            label=None,
            wip=True,
        )
        self.assertNotIn("git fetch", script)
        self.assertNotIn("taskset", script)
        self.assertIn(
            "cargo bench -p oxyroot --all-features --bench read -- read_primitives/from_bytes_i32",
            script,
        )
        self.assertNotIn("--bench write", script)

    def test_extract_jsonl_entry_and_normalize(self) -> None:
        sample = {
            "timestamp": "2026-12-26T09:00:00Z",
            "commit": "dfc53d100000",
            "branch": "HEAD",
            "dirty": False,
            "host": "bench-host",
            "results": {},
        }
        stdout = "\n".join(
            [
                "compiling oxyroot...",
                bench_remote.JSONL_BEGIN,
                json.dumps(sample),
                bench_remote.JSONL_END,
            ]
        )
        extracted = bench_remote.extract_jsonl_entry(stdout)
        normalized = bench_remote.normalize_entry(
            extracted,
            local_sha="dfc53d100000",
            local_branch="master",
            local_dirty=False,
            wip=True,
            host="bench-host",
        )
        self.assertEqual(normalized["branch"], "master")
        self.assertTrue(normalized["dirty"])
        self.assertEqual(normalized["host"], "bench-host")

    def test_extract_jsonl_entry_missing_markers_fails(self) -> None:
        with self.assertRaises(SystemExit):
            bench_remote.extract_jsonl_entry("no markers here")

    def test_should_record_defaults(self) -> None:
        parser = bench_remote.build_parser()
        self.assertTrue(bench_remote.should_record(parser.parse_args([])))
        self.assertFalse(bench_remote.should_record(parser.parse_args(["--wip"])))
        self.assertTrue(
            bench_remote.should_record(parser.parse_args(["--wip", "--record"]))
        )
        self.assertFalse(
            bench_remote.should_record(parser.parse_args(["--filter", "read_primitives"]))
        )
        self.assertFalse(
            bench_remote.should_record(parser.parse_args(["--compare", "master"]))
        )
        self.assertFalse(
            bench_remote.should_record(parser.parse_args(["--no-record"]))
        )

    def test_aggregate_entries_takes_median(self) -> None:
        e1 = {"commit": "a", "results": {"b": {"full_id": "b", "median_ns": 100.0, "ci_low_ns": 95.0, "ci_high_ns": 105.0, "mean_ns": 101.0}}}
        e2 = {"commit": "a", "results": {"b": {"full_id": "b", "median_ns": 300.0, "ci_low_ns": 290.0, "ci_high_ns": 310.0, "mean_ns": 301.0}}}
        e3 = {"commit": "a", "results": {"b": {"full_id": "b", "median_ns": 110.0, "ci_low_ns": 100.0, "ci_high_ns": 120.0, "mean_ns": 111.0}}}
        self.assertEqual(bench_remote.aggregate_entries([e1])["results"]["b"]["median_ns"], 100.0)
        self.assertEqual(bench_remote.aggregate_entries([e1, e2])["results"]["b"]["median_ns"], 200.0)
        self.assertEqual(bench_remote.aggregate_entries([e1, e2, e3])["results"]["b"]["median_ns"], 110.0)

    def test_compare_dry_run_and_alternating_rounds(self) -> None:
        base_args = [
            "--ssh-target",
            "user@bench.example.com",
            "--repo-url",
            "git@example.com:org/oxyroot.git",
            "--compare",
            "master",
            "--rounds",
            "2",
        ]
        with (
            mock.patch.object(bench_remote, "load_dotenv", return_value={}),
            mock.patch.dict(os.environ, {}, clear=True),
            mock.patch.object(
                bench_remote, "_local_git_state", return_value=("head123", "feat", False)
            ),
            mock.patch.object(
                bench_remote, "_run_capture", side_effect=["origin", "base123"]
            ),
        ):
            rc = bench_remote.main([*base_args, "--dry-run"])
        self.assertEqual(rc, 0)

        calls: list[str] = []

        def make_stdout(median_ns: float, commit: str) -> str:
            entry = {
                "timestamp": "2026-12-26T10:00:00Z",
                "commit": commit,
                "branch": "HEAD",
                "dirty": False,
                "host": "bench",
                "baseline": "new",
                "results": {
                    "read_primitives/open_f64": {
                        "full_id": "read_primitives/open_f64",
                        "median_ns": median_ns,
                        "ci_low_ns": median_ns - 10.0,
                        "ci_high_ns": median_ns + 10.0,
                        "mean_ns": median_ns,
                        "elements": 200000,
                    }
                },
            }
            return f"{bench_remote.JSONL_BEGIN}\n{json.dumps(entry)}\n{bench_remote.JSONL_END}\n"

        medians = iter([1000.0, 800.0, 1020.0, 820.0])

        def fake_run(cmd, **kwargs):
            res = mock.MagicMock()
            res.returncode = 0
            res.stderr = ""
            if cmd[0] == "ssh":
                script = kwargs.get("input") or ""
                if "_bench_base" in script:
                    calls.append("base")
                    res.stdout = make_stdout(next(medians), "base123")
                else:
                    calls.append("head")
                    res.stdout = make_stdout(next(medians), "head123")
            else:
                res.stdout = ""
            return res

        with (
            mock.patch.object(bench_remote, "load_dotenv", return_value={}),
            mock.patch.dict(os.environ, {}, clear=True),
            mock.patch.object(
                bench_remote, "_local_git_state", return_value=("head123", "feat", False)
            ),
            mock.patch.object(
                bench_remote, "_run_capture", side_effect=["origin", "base123"]
            ),
            mock.patch.object(bench_remote.subprocess, "run", side_effect=fake_run),
        ):
            rc = bench_remote.main(base_args)
        self.assertEqual(rc, 0)
        self.assertEqual(calls, ["base", "head", "base", "head"])

    def test_clean_mode_rejects_dirty_worktree(self) -> None:
        with mock.patch.object(
            bench_remote, "_local_git_state", return_value=("abc123", "master", True)
        ):
            with self.assertRaises(SystemExit) as ctx:
                bench_remote.main(["--ssh-target", "user@bench.example.com"])
            self.assertIn("--wip", str(ctx.exception))

    def test_wip_does_not_write_history_by_default(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            hist_dir = Path(tmp)
            fake_entry = {
                "timestamp": "2026-12-26T09:00:00Z",
                "commit": "abc123",
                "branch": "HEAD",
                "dirty": True,
                "host": "bench",
                "baseline": "new",
                "results": {
                    "read_primitives/from_bytes_i32": {
                        "full_id": "read_primitives/from_bytes_i32",
                        "median_ns": 400000.0,
                        "ci_low_ns": 399000.0,
                        "ci_high_ns": 401000.0,
                        "mean_ns": 400500.0,
                        "elements": 200000,
                    }
                },
            }
            ssh_stdout = f"{bench_remote.JSONL_BEGIN}\n{json.dumps(fake_entry)}\n{bench_remote.JSONL_END}\n"

            def fake_run(cmd, **kwargs):
                res = mock.MagicMock()
                res.returncode = 0
                res.stderr = ""
                res.stdout = ssh_stdout if cmd[0] == "ssh" and "TMP_HIST" in (kwargs.get("input") or "") else ""
                return res

            base_args = [
                "--ssh-target",
                "user@bench.example.com",
                "--repo-url",
                "git@example.com:org/oxyroot.git",
                "--wip",
                "--history-dir",
                str(hist_dir),
            ]
            with (
                mock.patch.object(bench_remote, "load_dotenv", return_value={}),
                mock.patch.dict(os.environ, {}, clear=True),
                mock.patch.object(
                    bench_remote, "_local_git_state", return_value=("abc123", "feat/test", True)
                ),
                mock.patch.object(bench_remote.subprocess, "run", side_effect=fake_run),
            ):
                rc = bench_remote.main(base_args)
            self.assertEqual(rc, 0)
            self.assertFalse((hist_dir / "bench.jsonl").exists())

            with (
                mock.patch.object(bench_remote, "load_dotenv", return_value={}),
                mock.patch.dict(os.environ, {}, clear=True),
                mock.patch.object(
                    bench_remote, "_local_git_state", return_value=("abc123", "feat/test", True)
                ),
                mock.patch.object(bench_remote.subprocess, "run", side_effect=fake_run),
            ):
                rc = bench_remote.main([*base_args, "--record"])
            self.assertEqual(rc, 0)
            self.assertTrue((hist_dir / "bench.jsonl").is_file())
            saved = json.loads((hist_dir / "bench.jsonl").read_text(encoding="utf-8"))
            self.assertEqual(saved["branch"], "feat/test")
            self.assertTrue(saved["dirty"])


if __name__ == "__main__":
    unittest.main()
