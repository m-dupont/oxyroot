"""Unit tests for :mod:`bench_track`.

Every test is hermetic: Criterion trees and history files live in temporary
directories created with :class:`tempfile.TemporaryDirectory`, and the
metadata collectors are patched so the suite never shells out to ``git`` or
``rustc``. Nothing is ever written inside the repository.

Run with::

    python3 -m unittest discover -s scripts -p 'test_*.py' -v

or, from the repository root::

    python3 -m unittest scripts/test_bench_track.py -v
"""

from __future__ import annotations

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

# Allow ``python3 -m unittest scripts/test_bench_track.py`` from the repo root,
# where the module under test is not on the default import path.
sys.path.insert(0, str(Path(__file__).resolve().parent))

import bench_track


def _estimates(median_ns: float, *, ci_offset: float = 1000.0) -> dict:
    """Build a realistic Criterion 0.5 ``estimates.json`` payload."""
    return {
        "mean": {
            "confidence_interval": {
                "confidence_level": 0.95,
                "lower_bound": median_ns - ci_offset,
                "upper_bound": median_ns + ci_offset,
            },
            "point_estimate": median_ns,
            "standard_error": ci_offset / 2,
        },
        "median": {
            "confidence_interval": {
                "confidence_level": 0.95,
                "lower_bound": median_ns - ci_offset,
                "upper_bound": median_ns + ci_offset,
            },
            "point_estimate": median_ns,
            "standard_error": ci_offset / 2,
        },
        "median_abs_dev": {"point_estimate": 1.0},
        "slope": {"point_estimate": median_ns},
        "std_dev": {"point_estimate": ci_offset},
    }


def _benchmark(full_id: str, throughput: dict | None) -> dict:
    """Build a realistic Criterion 0.5 ``benchmark.json`` payload."""
    group, _, function = full_id.partition("/")
    return {
        "group_id": group,
        "function_id": function,
        "value_str": None,
        "throughput": throughput,
        "full_id": full_id,
        "directory_name": full_id,
        "title": full_id,
    }


def _write_bench(
    root: Path,
    full_id: str,
    baseline: str,
    median_ns: float,
    throughput: dict | None = None,
) -> None:
    """Write one ``<baseline>/estimates.json`` (+ metadata) for ``full_id``."""
    directory = root / full_id / baseline
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "estimates.json").write_text(
        json.dumps(_estimates(median_ns)), encoding="utf-8"
    )
    (directory / "benchmark.json").write_text(
        json.dumps(_benchmark(full_id, throughput)), encoding="utf-8"
    )


def _write_noise(root: Path, relative: str, text: str = "x") -> None:
    """Write a dummy file under ``root/relative`` (report/change noise)."""
    target = root / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(text, encoding="utf-8")


def _entry(
    *,
    commit: str,
    label: str | None = None,
    results: dict[str, dict] | None = None,
    baseline: str = "new",
    dirty: bool = False,
) -> dict:
    """Build a history snapshot entry."""
    return {
        "timestamp": "2026-01-01T00:00:00Z",
        "commit": commit,
        "branch": "master",
        "dirty": dirty,
        "host": "testhost",
        "cpu": "Test CPU",
        "cpu_cores": 8,
        "rustc": "rustc 1.100.0",
        "label": label,
        "baseline": baseline,
        "results": results if results is not None else {},
    }


def _result(
    median_ms: float,
    elements: int | None = None,
    byte_count: int | None = None,
) -> dict:
    """Build one parsed benchmark result (times stored in nanoseconds)."""
    result = {
        "full_id": "ignored",
        "median_ns": median_ms * 1_000_000,
        "ci_low_ns": median_ms * 1_000_000 * 0.95,
        "ci_high_ns": median_ms * 1_000_000 * 1.05,
        "mean_ns": median_ms * 1_000_000,
    }
    if elements is not None:
        result["elements"] = elements
    if byte_count is not None:
        result["bytes"] = byte_count
    return result


PATCHED_METADATA = {
    "timestamp": "2026-01-01T00:00:00Z",
    "commit": "0123456789ab",
    "branch": "master",
    "dirty": False,
    "host": "testhost",
    "cpu": "Test CPU",
    "cpu_cores": 8,
    "rustc": "rustc 1.100.0",
    "label": None,
    "baseline": "new",
}


def _patched_collect_metadata(label=None, host=None, baseline="new"):
    """Return a ``collect_metadata`` stub that never shells out."""
    metadata = dict(PATCHED_METADATA)
    metadata["label"] = label
    metadata["baseline"] = baseline
    if host is not None:
        metadata["host"] = host
    return metadata


class CollectCriterionResultsTest(unittest.TestCase):
    """``collect_criterion_results`` parses a realistic Criterion 0.5 tree."""

    def test_collect_criterion_results_parses_elements_and_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)

            # Nested group/func plus a parameterised func/param level, each
            # carrying both the `new` and `main` baselines.
            _write_bench(
                root, "group_a/func_one", "new", 5_000_000.0, {"Elements": 200_000}
            )
            _write_bench(
                root, "group_a/func_one", "main", 4_000_000.0, {"Elements": 200_000}
            )
            _write_bench(
                root, "group_b/func_two/4", "new", 2_500_000.0, {"Elements": 800_000}
            )
            _write_bench(
                root, "group_b/func_two/4", "main", 3_000_000.0, {"Elements": 800_000}
            )
            # A Bytes-throughput benchmark.
            _write_bench(
                root, "group_c/bytewise", "new", 1_000_000.0, {"Bytes": 4_096}
            )

            # report/ and change/ noise: an estimates.json planted inside them
            # must never be picked up, at any depth.
            _write_noise(root, "report/index.html", "<html></html>")
            _write_noise(root, "group_a/report/index.html", "<html></html>")
            _write_noise(root, "group_a/func_one/report/median.svg", "<svg/>")
            _write_noise(root, "group_a/change/estimates.json", "{}")
            _write_noise(root, "group_c/change/deeper/estimates.json", "{}")

            results = bench_track.collect_criterion_results(root, "new")

        # Alphabetical ordering by full_id.
        self.assertEqual(
            list(results),
            ["group_a/func_one", "group_b/func_two/4", "group_c/bytewise"],
        )

        one = results["group_a/func_one"]
        self.assertEqual(one["full_id"], "group_a/func_one")
        self.assertEqual(one["median_ns"], 5_000_000.0)
        self.assertEqual(one["ci_low_ns"], 4_999_000.0)
        self.assertEqual(one["ci_high_ns"], 5_001_000.0)
        self.assertEqual(one["mean_ns"], 5_000_000.0)
        self.assertEqual(one["elements"], 200_000)
        self.assertNotIn("bytes", one)

        # The nested parameterised benchmark keeps the full path in its id.
        two = results["group_b/func_two/4"]
        self.assertEqual(two["median_ns"], 2_500_000.0)
        self.assertEqual(two["elements"], 800_000)

        # Bytes throughput is captured as well.
        bytewise = results["group_c/bytewise"]
        self.assertEqual(bytewise["bytes"], 4_096)
        self.assertNotIn("elements", bytewise)

        # The `main` baseline was not collected.
        self.assertEqual(len(results), 3)

    def test_collect_honours_baseline_selection(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            _write_bench(root, "g/f", "new", 9_000_000.0, {"Elements": 10})
            _write_bench(root, "g/f", "main", 1_000_000.0, {"Elements": 10})

            self.assertEqual(
                bench_track.collect_criterion_results(root, "main")["g/f"]["median_ns"],
                1_000_000.0,
            )
            self.assertEqual(
                bench_track.collect_criterion_results(root, "new")["g/f"]["median_ns"],
                9_000_000.0,
            )

    def test_collect_falls_back_to_new_benchmark_json(self) -> None:
        """A baseline without benchmark.json still resolves its full_id."""
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            _write_bench(root, "g/f", "new", 2_000_000.0, {"Elements": 7})
            _write_bench(root, "g/f", "main", 8_000_000.0, {"Elements": 7})
            # Drop `main`'s sibling metadata so the lookup must fall back to
            # `<bench>/new/benchmark.json`.
            (root / "g/f/main/benchmark.json").unlink()

            results = bench_track.collect_criterion_results(root, "main")

        self.assertEqual(list(results), ["g/f"])
        self.assertEqual(results["g/f"]["full_id"], "g/f")
        self.assertEqual(results["g/f"]["elements"], 7)
        self.assertEqual(results["g/f"]["median_ns"], 8_000_000.0)

    def test_collect_raises_when_nothing_found(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            _write_bench(root, "g/f", "new", 1_000_000.0, {"Elements": 1})
            with self.assertRaises(SystemExit) as caught:
                bench_track.collect_criterion_results(root, "does_not_exist")
        self.assertIn("no benchmark estimates", str(caught.exception))

    def test_collect_raises_on_missing_directory(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            with self.assertRaises(SystemExit) as caught:
                bench_track.collect_criterion_results(Path(raw) / "nope", "new")
        self.assertIn("not found", str(caught.exception))
class RecordCommandTest(unittest.TestCase):
    """``record`` appends JSONL snapshots and honours ``--dry-run``."""

    def _criterion_tree(self, root: Path) -> Path:
        criterion = root / "criterion"
        _write_bench(criterion, "g/one", "new", 10_000_000.0, {"Elements": 100})
        _write_bench(criterion, "g/two", "new", 20_000_000.0, {"Elements": 200})
        return criterion

    def test_record_appends_jsonl_and_dry_run_does_not_write(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            criterion = self._criterion_tree(root)
            history_dir = root / "history"
            history_file = history_dir / "testhost.jsonl"

            # --dry-run must not create anything at all.
            with mock.patch.object(
                bench_track,
                "collect_metadata",
                side_effect=_patched_collect_metadata,
            ):
                buffer = io.StringIO()
                with contextlib.redirect_stdout(buffer):
                    code = bench_track.main(
                        [
                            "record",
                            "--criterion-dir",
                            str(criterion),
                            "--history-dir",
                            str(history_dir),
                            "--host",
                            "testhost",
                            "--dry-run",
                        ]
                    )
            self.assertEqual(code, 0)
            self.assertIn("[dry-run]", buffer.getvalue())
            self.assertFalse(history_file.exists())
            self.assertFalse(history_dir.exists(), "--dry-run created the dir")

            # Two real records must append, not overwrite.
            for label in ("first", "second"):
                with mock.patch.object(
                    bench_track,
                    "collect_metadata",
                    side_effect=_patched_collect_metadata,
                ):
                    with contextlib.redirect_stdout(io.StringIO()):
                        code = bench_track.main(
                            [
                                "record",
                                "--label",
                                label,
                                "--criterion-dir",
                                str(criterion),
                                "--history-dir",
                                str(history_dir),
                                "--host",
                                "testhost",
                            ]
                        )
                self.assertEqual(code, 0)

            lines = history_file.read_text(encoding="utf-8").splitlines()

        self.assertEqual(len(lines), 2, "both records must be preserved")
        first, second = (json.loads(line) for line in lines)

        # Every documented metadata key is present and self-contained.
        for entry in (first, second):
            self.assertEqual(
                set(entry),
                {
                    "timestamp",
                    "commit",
                    "branch",
                    "dirty",
                    "host",
                    "cpu",
                    "cpu_cores",
                    "rustc",
                    "label",
                    "baseline",
                    "results",
                },
            )
            self.assertEqual(entry["host"], "testhost")
            self.assertEqual(entry["baseline"], "new")
            self.assertIsInstance(entry["dirty"], bool)
            self.assertIsInstance(entry["cpu_cores"], int)
            self.assertEqual(
                list(entry["results"]),
                ["g/one", "g/two"],
                "results must be sorted alphabetically",
            )

        self.assertEqual(first["label"], "first")
        self.assertEqual(second["label"], "second")

    def test_record_creates_missing_history_dir(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            criterion = self._criterion_tree(root)
            history_dir = root / "nested" / "history"
            history_file = history_dir / "testhost.jsonl"

            with mock.patch.object(
                bench_track,
                "collect_metadata",
                side_effect=_patched_collect_metadata,
            ):
                with contextlib.redirect_stdout(io.StringIO()):
                    code = bench_track.main(
                        [
                            "record",
                            "--criterion-dir",
                            str(criterion),
                            "--history-dir",
                            str(history_dir),
                            "--host",
                            "testhost",
                        ]
                    )
            self.assertEqual(code, 0)
            self.assertTrue(history_file.is_file())

    def test_metadata_probe_falls_back_to_unknown(self) -> None:
        """A missing git/rustc yields the documented "unknown" fallbacks."""
        with mock.patch.object(bench_track, "_run_capture", return_value=None):
            metadata = bench_track.collect_metadata(None, "h", "new")
        self.assertEqual(metadata["commit"], "unknown")
        self.assertEqual(metadata["branch"], "unknown")
        self.assertEqual(metadata["rustc"], "unknown")
        self.assertFalse(metadata["dirty"])


class TestSelectorResolution(unittest.TestCase):
    """Selector resolution: indexes, labels and commit prefixes.

    Named after the acceptance criterion so it can be selected directly with
    ``-k test_selector_resolution``.
    """

    def setUp(self) -> None:
        self.entries = [
            _entry(commit="aaaaaaaatest1", label="v1", results={"a": _result(10.0)}),
            _entry(commit="bbbbbbbbeast2", label="v2", results={"a": _result(8.0)}),
            _entry(commit="ccccccccbest3", label="v3", results={"a": _result(6.0)}),
        ]

    def test_positive_index(self) -> None:
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "0")["commit"],
            "aaaaaaaatest1",
        )
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "2")["commit"],
            "ccccccccbest3",
        )

    def test_negative_index(self) -> None:
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "-1")["commit"],
            "ccccccccbest3",
        )
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "-2")["commit"],
            "bbbbbbbbeast2",
        )
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "-3")["commit"],
            "aaaaaaaatest1",
        )

    def test_label_lookup(self) -> None:
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "v2")["commit"],
            "bbbbbbbbeast2",
        )

    def test_label_lookup_takes_most_recent_on_duplicates(self) -> None:
        entries = self.entries + [
            _entry(commit="dddddddddup4", label="v1", results={"a": _result(1.0)}),
        ]
        self.assertEqual(
            bench_track.resolve_selector(entries, "v1")["commit"], "dddddddddup4"
        )

    def test_commit_prefix_lookup(self) -> None:
        self.assertEqual(
            bench_track.resolve_selector(self.entries, "bbbb")["commit"],
            "bbbbbbbbeast2",
        )

    def test_commit_prefix_takes_most_recent_on_duplicates(self) -> None:
        entries = self.entries + [
            _entry(commit="aaaaaaafresh", label=None, results={"a": _result(1.0)}),
        ]
        self.assertEqual(
            bench_track.resolve_selector(entries, "aaaa")["commit"], "aaaaaaafresh"
        )

    def test_unknown_selector_raises(self) -> None:
        with self.assertRaises(SystemExit) as caught:
            bench_track.resolve_selector(self.entries, "no-such-thing")
        self.assertIn("cannot resolve selector", str(caught.exception))

    def test_out_of_range_index_raises(self) -> None:
        with self.assertRaises(SystemExit) as caught:
            bench_track.resolve_selector(self.entries, "7")
        self.assertIn("out of range", str(caught.exception))

    def test_empty_history_raises(self) -> None:
        with self.assertRaises(SystemExit) as caught:
            bench_track.resolve_selector([], "-1")
        self.assertIn("empty", str(caught.exception))

    def test_selector_resolution(self) -> None:
        """Consolidated check of every selector form the CLI accepts."""
        entries = self.entries

        # Positive and negative integer indices.
        self.assertIs(
            bench_track.resolve_selector(entries, "0"), entries[0]
        )
        self.assertIs(
            bench_track.resolve_selector(entries, "-1"), entries[2]
        )
        self.assertIs(
            bench_track.resolve_selector(entries, "-3"), entries[0]
        )

        # Exact label match.
        self.assertEqual(
            bench_track.resolve_selector(entries, "v2")["commit"],
            "bbbbbbbbeast2",
        )

        # Commit prefix match.
        self.assertEqual(
            bench_track.resolve_selector(entries, "cccc")["commit"],
            "ccccccccbest3",
        )

        # Unknown selector: a clear error, not a crash.
        with self.assertRaises(SystemExit) as caught:
            bench_track.resolve_selector(entries, "zzzz")
        self.assertIn("cannot resolve selector", str(caught.exception))


class FormattingTest(unittest.TestCase):
    """Adaptive duration and throughput formatting."""

    def test_duration_units(self) -> None:
        self.assertEqual(bench_track.format_duration(500), "500.00 ns")
        self.assertEqual(bench_track.format_duration(1_500), "1.50 µs")
        self.assertEqual(bench_track.format_duration(10_000_000), "10.00 ms")
        self.assertEqual(bench_track.format_duration(2_000_000_000), "2.00 s")

    def test_throughput_units(self) -> None:
        # 200_000 elements in 10 ms -> 20 Melem/s
        self.assertEqual(
            bench_track.format_throughput(200_000, 10_000_000), "20.00 Melem/s"
        )
        # 4_096 bytes in 1 ms -> 4.10 MB/s
        self.assertEqual(
            bench_track.format_throughput_bytes(4_096, 1_000_000), "4.10 MB/s"
        )
        self.assertEqual(bench_track.format_throughput(None, 1_000_000), "")
        self.assertEqual(bench_track.format_throughput_bytes(None, 1_000_000), "")


class TestReportSingleRunAndComparison(unittest.TestCase):
    """Single-run baseline tables and two-run comparison tables.

    Named after the acceptance criterion so it can be selected directly with
    ``-k test_report_single_run_and_comparison``.
    """

    def _write_history(self, root: Path, entries: list[dict]) -> Path:
        history = root / "history"
        history.mkdir(parents=True, exist_ok=True)
        history_file = history / "testhost.jsonl"
        history_file.write_text(
            "".join(json.dumps(e) + "\n" for e in entries), encoding="utf-8"
        )
        return history_file

    def _run(self, argv: list[str]) -> str:
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer):
            code = bench_track.main(argv)
        self.assertEqual(code, 0)
        return buffer.getvalue()

    def test_report_single_run_baseline_table(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            history_file = self._write_history(
                Path(raw),
                [
                    _entry(
                        commit="aaaa1111",
                        label="only",
                        results={
                            "g/one": _result(10.0, elements=200_000),
                        },
                    )
                ],
            )
            output = Path(raw) / "out" / "baseline.md"
            text = self._run(
                ["report", "--file", str(history_file), "--output", str(output)]
            )
            # Asserted inside the TemporaryDirectory scope: it cleans up on exit.
            self.assertTrue(output.is_file())
            self.assertEqual(output.read_text(encoding="utf-8").strip(), text.strip())

        self.assertIn("# Benchmark baseline", text)
        self.assertIn("| Benchmark | Median | CI 95% | Throughput |", text)
        self.assertIn("g/one", text)
        self.assertIn("10.00 ms", text)
        self.assertIn("20.00 Melem/s", text)

    def test_report_comparison_math_and_markers(self) -> None:
        # The plan's reference examples, expressed as base -> head pairs:
        # 10 ms -> 5 ms (faster), 10 ms -> 12 ms (slower), 10 ms -> 10.1 ms (flat).
        table = bench_track.render_comparison_table(
            {"g/f": _result(10.0), "g/s": _result(10.0), "g/q": _result(10.0)},
            {"g/f": _result(5.0), "g/s": _result(12.0), "g/q": _result(10.1)},
        )

        self.assertIn("| Benchmark | Base | Head | Delta | Speedup | Status |", table)
        # 10 ms -> 5 ms : faster by 50%
        self.assertIn("-50.0%", table)
        self.assertIn("2.00x", table)
        self.assertIn("🚀", table)
        # 10 ms -> 12 ms : slower by 20%
        self.assertIn("+20.0%", table)
        self.assertIn("0.83x", table)
        self.assertIn("⚠️", table)
        # 10 ms -> 10.1 ms : inside the default 5% band
        self.assertIn("≈", table)
        self.assertIn("+1.0%", table)

    def test_report_comparison_end_to_end(self) -> None:
        base_results = {"g/a": _result(10.0), "g/b": _result(10.0)}
        head_results = {"g/a": _result(5.0), "g/b": _result(12.0)}

        with tempfile.TemporaryDirectory() as raw:
            history_file = self._write_history(
                Path(raw),
                [
                    _entry(commit="aaaa1111", label="base", results=base_results),
                    _entry(commit="bbbb2222", label="head", results=head_results),
                ],
            )
            output = Path(raw) / "cmp.md"
            text = self._run(
                [
                    "report",
                    "--file",
                    str(history_file),
                    "--base",
                    "base",
                    "--head",
                    "head",
                    "--output",
                    str(output),
                ]
            )
            # Asserted inside the TemporaryDirectory scope: it cleans up on exit.
            self.assertTrue(output.is_file())

        self.assertIn("# Benchmark comparison", text)
        self.assertIn("-50.0%", text)
        self.assertIn("+20.0%", text)
        self.assertIn("🚀", text)
        self.assertIn("⚠️", text)

    def test_report_defaults_to_last_two_entries(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            history_file = self._write_history(
                Path(raw),
                [
                    _entry(
                        commit="aaaa1111",
                        label="old",
                        results={"g/a": _result(10.0)},
                    ),
                    _entry(
                        commit="bbbb2222",
                        label="new",
                        results={"g/a": _result(5.0)},
                    ),
                ],
            )
            text = self._run(["report", "--file", str(history_file)])

        self.assertIn("# Benchmark comparison", text)
        self.assertIn("-50.0%", text)

    def test_report_new_and_removed_markers(self) -> None:
        table = bench_track.render_comparison_table(
            {"g/stays": _result(10.0), "g/gone": _result(10.0)},
            {"g/stays": _result(10.0), "g/appeared": _result(3.0)},
        )
        self.assertIn("NEW", table)
        self.assertIn("REMOVED", table)

    def test_report_unknown_selector_raises(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            history_file = self._write_history(
                Path(raw),
                [_entry(commit="aaaa1111", results={"g/a": _result(10.0)})],
            )
            with self.assertRaises(SystemExit) as caught:
                self._run(
                    ["report", "--file", str(history_file), "--base", "nope"]
                )
        self.assertIn("cannot resolve selector", str(caught.exception))

    def test_report_same_base_and_head_is_single_run(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            history_file = self._write_history(
                Path(raw),
                [
                    _entry(
                        commit="aaaa1111",
                        label="only",
                        results={"g/a": _result(10.0)},
                    )
                ],
            )
            text = self._run(
                [
                    "report",
                    "--file",
                    str(history_file),
                    "--base",
                    "only",
                    "--head",
                    "only",
                ]
            )
        self.assertIn("# Benchmark baseline", text)

    def test_report_missing_history_raises(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            with self.assertRaises(SystemExit) as caught:
                self._run(["report", "--file", str(Path(raw) / "missing.jsonl")])
        self.assertIn("not found", str(caught.exception))

    def test_report_single_run_and_comparison(self) -> None:
        """Consolidated check: baseline table, then the two-run comparison."""
        base_results = {"g/a": _result(10.0, elements=200_000)}
        head_results = {"g/a": _result(5.0, elements=200_000)}

        with tempfile.TemporaryDirectory() as raw:
            # Single run -> clean baseline table.
            history_file = self._write_history(
                Path(raw), [_entry(commit="aaaa1111", label="only", results=base_results)]
            )
            single = self._run(["report", "--file", str(history_file)])
            self.assertIn("# Benchmark baseline", single)
            self.assertIn("| Benchmark | Median | CI 95% | Throughput |", single)
            self.assertIn("10.00 ms", single)
            self.assertIn("20.00 Melem/s", single)

            # Two runs -> comparison table with delta, speedup and markers.
            history_file.write_text(
                json.dumps(_entry(commit="aaaa1111", label="base", results=base_results))
                + "\n"
                + json.dumps(
                    _entry(commit="bbbb2222", label="head", results=head_results)
                )
                + "\n",
                encoding="utf-8",
            )
            comparison = self._run(["report", "--file", str(history_file)])
            self.assertIn("# Benchmark comparison", comparison)
            self.assertIn("| Benchmark | Base | Head | Delta | Speedup | Status |", comparison)
            # 10 ms -> 5 ms: faster by 50%.
            self.assertIn("-50.0%", comparison)
            self.assertIn("2.00x", comparison)
            self.assertIn("🚀", comparison)

        # The slower / flat cases are exercised on the renderer directly.
        mixed = bench_track.render_comparison_table(
            {"slow": _result(10.0), "flat": _result(10.0)},
            {"slow": _result(12.0), "flat": _result(10.1)},
        )
        self.assertIn("+20.0%", mixed)
        self.assertIn("0.83x", mixed)
        self.assertIn("⚠️", mixed)
        self.assertIn("≈", mixed)


class ListCommandTest(unittest.TestCase):
    """``list`` renders one Markdown row per recorded snapshot."""

    def test_list_renders_snapshot_table(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            history_file = Path(raw) / "testhost.jsonl"
            history_file.write_text(
                "".join(
                    json.dumps(e) + "\n"
                    for e in (
                        _entry(
                            commit="aaaa1111",
                            label="first",
                            results={"g/a": _result(10.0)},
                            dirty=True,
                        ),
                        _entry(
                            commit="bbbb2222",
                            results={"g/a": _result(9.0), "g/b": _result(8.0)},
                        ),
                    )
                ),
                encoding="utf-8",
            )
            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                code = bench_track.main(["list", "--file", str(history_file)])
            self.assertEqual(code, 0)
            text = buffer.getvalue()

        self.assertIn("| # | Timestamp | Commit | Dirty | Label | Benchmarks |", text)
        self.assertIn("aaaa1111", text)
        self.assertIn("bbbb2222", text)
        self.assertIn("yes", text)
        # Second entry is unlabeled -> falls back to its index.
        self.assertIn("#1", text)
        # Benchmark counts.
        self.assertIn("| 1 |", text)
        self.assertIn("| 2 |", text)

    def test_list_on_empty_history(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            history_file = Path(raw) / "testhost.jsonl"
            history_file.write_text("", encoding="utf-8")
            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                code = bench_track.main(["list", "--file", str(history_file)])
        self.assertEqual(code, 0)
        self.assertIn("no benchmark snapshots", buffer.getvalue())


if __name__ == "__main__":
    unittest.main()
