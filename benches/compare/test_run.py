#!/usr/bin/env python3
"""Unit tests for benches/compare/run.py (100% offline, host-agnostic)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

_COMPARE_DIR = Path(__file__).resolve().parent
if str(_COMPARE_DIR) not in sys.path:
    sys.path.insert(0, str(_COMPARE_DIR))

import run  # noqa: E402


class WrapWithTasksetTests(unittest.TestCase):
    def test_prepends_taskset_for_range(self) -> None:
        self.assertEqual(
            run.wrap_with_taskset(["bench", "--fixtures", "f"], "4-7", has_taskset=True),
            ["taskset", "-c", "4-7", "bench", "--fixtures", "f"],
        )

    def test_prepends_taskset_for_mixed_list(self) -> None:
        self.assertEqual(
            run.wrap_with_taskset(["bench"], "0,2,4-7", has_taskset=True),
            ["taskset", "-c", "0,2,4-7", "bench"],
        )

    def test_none_returns_cmd_unchanged(self) -> None:
        cmd = ["bench", "arg"]
        self.assertEqual(run.wrap_with_taskset(cmd, None, has_taskset=True), cmd)

    def test_empty_returns_cmd_unchanged(self) -> None:
        cmd = ["bench", "arg"]
        self.assertEqual(run.wrap_with_taskset(cmd, "", has_taskset=True), cmd)

    def test_missing_taskset_returns_cmd_unchanged(self) -> None:
        cmd = ["bench", "arg"]
        self.assertEqual(run.wrap_with_taskset(cmd, "4-7", has_taskset=False), cmd)

    def test_rejects_shell_injection(self) -> None:
        with self.assertRaises(ValueError):
            run.wrap_with_taskset(["bench"], "4-7; rm -rf /", has_taskset=True)

    def test_rejects_non_numeric(self) -> None:
        with self.assertRaises(ValueError):
            run.wrap_with_taskset(["bench"], "abc", has_taskset=True)


class ResolveTasksetTests(unittest.TestCase):
    def test_cli_overrides_env(self) -> None:
        self.assertEqual(run.resolve_taskset("4-7", "0-3"), "4-7")

    def test_cli_empty_disables_env_default(self) -> None:
        self.assertIsNone(run.resolve_taskset("", "0-3"))

    def test_falls_back_to_env_default(self) -> None:
        self.assertEqual(run.resolve_taskset(None, "0-3"), "0-3")

    def test_both_none(self) -> None:
        self.assertIsNone(run.resolve_taskset(None, None))

    def test_env_empty_is_disabled(self) -> None:
        self.assertIsNone(run.resolve_taskset(None, ""))


if __name__ == "__main__":
    unittest.main()
