#!/usr/bin/env python3
"""Track Criterion 0.5 benchmark estimates over time.

This tool reads the JSON artifacts produced by Criterion 0.5 under
``target/criterion/``, appends versioned host-specific snapshots to
``benches/history/<host>.jsonl`` and renders Markdown baseline or comparison
reports.

It deliberately depends on the Python standard library only, so it can run on
any machine that has a Python 3.10+ interpreter without any setup step.

Subcommands
-----------
``record``
    Collect every benchmark estimate for one baseline and append a single
    self-contained JSONL entry to the history file of the current host.
``list``
    Print a compact Markdown table of every snapshot recorded so far.
``report``
    Print a Markdown baseline table (single run) or a comparison table with
    delta percentages, speedup factors and regression markers (two runs).

Criterion 0.5 layout assumed::

    <criterion_dir>/<group>/<bench>[/<param>]/<baseline>/estimates.json
    <criterion_dir>/<group>/<bench>[/<param>]/<baseline>/benchmark.json

where ``<baseline>`` is typically ``new`` or ``main``.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import platform
import socket
import subprocess
import sys
from pathlib import Path
from typing import Any

__all__ = [
    "collect_criterion_results",
    "collect_metadata",
    "format_duration",
    "format_throughput",
    "history_path",
    "load_entries",
    "main",
    "render_comparison_table",
    "render_single_run_table",
    "resolve_selector",
]

#: Directory names that never hold a benchmark estimate. Criterion writes HTML
#: and SVG charts into ``report/`` directories (also at the top level of the
#: criterion dir) and ``change/`` holds pending regression data.
SKIP_DIR_SEGMENTS = frozenset({"report", "change"})

DEFAULT_BASELINE = "new"
DEFAULT_CRITERION_DIR = "target/criterion"
DEFAULT_HISTORY_DIR = "benches/history"
DEFAULT_THRESHOLD = 5.0

#: Fallback used by the metadata collectors when a probe is unavailable.
UNKNOWN = "unknown"


def _run_capture(command: list[str]) -> str | None:
    """Run ``command`` and return its stripped stdout, or ``None`` on failure.

    Any problem (missing binary, non-zero exit, unreadable pipe) is reported as
    ``None`` so callers can fall back to :data:`UNKNOWN`. Failures are
    explicitly caught rather than swallowed by a bare ``except``.
    """
    try:
        completed = subprocess.run(
            command,
            check=False,
            capture_output=True,
            text=True,
            timeout=30,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if completed.returncode != 0:
        return None
    return completed.stdout.strip()


def git_commit() -> str:
    """Return the short (12 hex chars) HEAD commit, or ``"unknown"``."""
    return _run_capture(["git", "rev-parse", "--short=12", "HEAD"]) or UNKNOWN


def git_branch() -> str:
    """Return the current branch name, or ``"unknown"``."""
    return _run_capture(["git", "rev-parse", "--abbrev-ref", "HEAD"]) or UNKNOWN


def is_dirty() -> bool:
    """Return ``True`` when the git worktree has uncommitted changes.

    An unavailable git repository is reported as *not dirty* rather than as an
    error, matching the ``"unknown"`` fallbacks used for the other probes.
    """
    output = _run_capture(["git", "status", "--porcelain"])
    if output is None:
        return False
    return bool(output.strip())


def cpu_model() -> str:
    """Return a human readable CPU model string, or ``"unknown"``."""
    cpuinfo = Path("/proc/cpuinfo")
    if cpuinfo.is_file():
        try:
            content = cpuinfo.read_text(encoding="utf-8", errors="replace")
        except OSError:
            content = ""
        for line in content.splitlines():
            if line.startswith("model name"):
                _, _, value = line.partition(":")
                value = value.strip()
                if value:
                    return value
    if sys.platform == "darwin":
        output = _run_capture(["sysctl", "-n", "machdep.cpu.brand_string"])
        if output:
            return output
    return platform.processor() or UNKNOWN


def rustc_version() -> str:
    """Return the output of ``rustc --version``, or ``"unknown"``."""
    return _run_capture(["rustc", "--version"]) or UNKNOWN


def default_host() -> str:
    """Return the short hostname used to name history files."""
    return socket.gethostname().split(".")[0] or UNKNOWN


def _is_skippable(relative: Path) -> bool:
    """Return ``True`` when a path must be ignored while scanning.

    Criterion drops HTML/SVG charts into ``report/`` directories (both per
    benchmark and at the top level of the criterion dir) and keeps pending
    regression data in ``change/``. Those directories must never contribute a
    benchmark, at *any* depth, so every path segment is checked.
    """
    return any(part in SKIP_DIR_SEGMENTS for part in relative.parts)


def _throughput_of(benchmark: dict[str, Any]) -> tuple[int | None, int | None]:
    """Extract ``(elements, bytes)`` from a ``benchmark.json`` mapping."""
    throughput = benchmark.get("throughput")
    if not isinstance(throughput, dict):
        return None, None
    elements = throughput.get("Elements")
    byte_count = throughput.get("Bytes")
    if not isinstance(elements, int) or isinstance(elements, bool):
        elements = None
    if not isinstance(byte_count, int) or isinstance(byte_count, bool):
        byte_count = None
    return elements, byte_count


def _read_estimates(estimates_path: Path) -> dict[str, Any]:
    """Read one ``estimates.json`` and return the fields we care about."""
    try:
        estimates = json.loads(estimates_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise SystemExit(
            f"error: cannot read Criterion estimates {estimates_path}: {error}"
        ) from error

    median = estimates.get("median") or {}
    mean = estimates.get("mean") or {}
    confidence = median.get("confidence_interval") or {}
    try:
        return {
            "median_ns": float(median["point_estimate"]),
            "ci_low_ns": float(confidence["lower_bound"]),
            "ci_high_ns": float(confidence["upper_bound"]),
            "mean_ns": float(mean["point_estimate"]),
        }
    except (TypeError, ValueError, KeyError) as error:
        raise SystemExit(
            f"error: unexpected estimates.json layout in {estimates_path}: {error}"
        ) from error


def collect_criterion_results(criterion_dir: Path, baseline: str) -> dict[str, dict]:
    """Collect every Criterion estimate for ``baseline``.

    Recursively walks ``criterion_dir`` looking for ``estimates.json`` files
    whose parent directory is named ``baseline``, skipping any path that
    contains a ``report`` or ``change`` segment. Benchmark metadata
    (``full_id`` and throughput) is read from the sibling ``benchmark.json``,
    falling back to ``<bench>/new/benchmark.json`` when the selected baseline
    has none.

    Returns a dict keyed by ``full_id`` sorted alphabetically. Raises
    ``SystemExit`` with a clear message when nothing is found.
    """
    criterion_dir = Path(criterion_dir)
    if not criterion_dir.is_dir():
        raise SystemExit(
            f"error: criterion directory not found: {criterion_dir}\n"
            f"hint: run `cargo bench` first, or pass --criterion-dir"
        )

    results: dict[str, dict] = {}
    for estimates_path in sorted(criterion_dir.rglob("estimates.json")):
        relative = estimates_path.relative_to(criterion_dir)
        if _is_skippable(relative):
            continue
        if estimates_path.parent.name != baseline:
            continue

        benchmark_path = estimates_path.parent / "benchmark.json"
        if not benchmark_path.is_file():
            benchmark_path = (
                estimates_path.parent.parent / DEFAULT_BASELINE / "benchmark.json"
            )

        benchmark: dict[str, Any] = {}
        if benchmark_path.is_file():
            try:
                loaded = json.loads(benchmark_path.read_text(encoding="utf-8"))
            except (OSError, ValueError) as error:
                raise SystemExit(
                    f"error: cannot read Criterion metadata {benchmark_path}: {error}"
                ) from error
            if isinstance(loaded, dict):
                benchmark = loaded

        full_id = benchmark.get("full_id")
        if not isinstance(full_id, str) or not full_id:
            # Derive a stable identifier from the on-disk layout: strip the
            # trailing baseline segment from the path under criterion_dir.
            full_id = str(relative.parent)
        if _is_skippable(Path(full_id)):
            continue

        elements, byte_count = _throughput_of(benchmark)
        entry: dict[str, Any] = {"full_id": full_id}
        entry.update(_read_estimates(estimates_path))
        if elements is not None:
            entry["elements"] = elements
        if byte_count is not None:
            entry["bytes"] = byte_count
        results[full_id] = entry

    if not results:
        raise SystemExit(
            f"error: no benchmark estimates found for baseline {baseline!r} "
            f"in {criterion_dir}\n"
            f"hint: expected <criterion_dir>/<group>/<bench>/{baseline}/estimates.json"
        )

    return dict(sorted(results.items()))


def collect_metadata(
    label: str | None, host: str | None, baseline: str
) -> dict[str, Any]:
    """Build the self-contained metadata block recorded with every snapshot."""
    resolved_host = host or default_host()
    return {
        "timestamp": datetime.datetime.now(datetime.timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        ),
        "commit": git_commit(),
        "branch": git_branch(),
        "dirty": is_dirty(),
        "host": resolved_host,
        "cpu": cpu_model(),
        "cpu_cores": os.cpu_count() or 0,
        "rustc": rustc_version(),
        "label": label,
        "baseline": baseline,
    }


def load_entries(history_file: Path) -> list[dict[str, Any]]:
    """Read a JSONL history file into a list of snapshot entries.

    Blank lines are ignored; malformed lines raise ``SystemExit`` with the
    offending line number so a corrupt history file is easy to locate.
    """
    history_file = Path(history_file)
    if not history_file.is_file():
        raise SystemExit(
            f"error: history file not found: {history_file}\n"
            f"hint: run `python3 scripts/bench_track.py record` first"
        )

    entries: list[dict[str, Any]] = []
    try:
        raw = history_file.read_text(encoding="utf-8")
    except OSError as error:
        raise SystemExit(f"error: cannot read {history_file}: {error}") from error

    for number, line in enumerate(raw.splitlines(), start=1):
        if not line.strip():
            continue
        try:
            entry = json.loads(line)
        except ValueError as error:
            raise SystemExit(
                f"error: {history_file}:{number} is not valid JSON: {error}"
            ) from error
        if not isinstance(entry, dict):
            raise SystemExit(f"error: {history_file}:{number} is not a JSON object")
        entries.append(entry)
    return entries


def _results_of(entry: dict[str, Any]) -> dict[str, dict]:
    """Return the ``results`` mapping of a snapshot entry."""
    results = entry.get("results")
    if not isinstance(results, dict):
        return {}
    return results


def _entry_label(entry: dict[str, Any], index: int) -> str:
    """Return a display label for an entry (index used when unlabeled)."""
    label = entry.get("label")
    return str(label) if label else f"#{index}"


def history_path(history_dir: Path, host: str | None) -> Path:
    """Return the JSONL file holding the snapshots of ``host``."""
    return Path(history_dir) / f"{host or default_host()}.jsonl"


def resolve_selector(entries: list[dict[str, Any]], selector: str) -> dict[str, Any]:
    """Resolve ``selector`` to one snapshot entry.

    ``selector`` may be:

    * an integer index, negative indices counting from the end (``-1`` is the
      most recent snapshot);
    * an exact ``label`` (the most recent entry wins on duplicates);
    * a ``commit`` prefix (the most recent entry wins on duplicates).

    Raises ``SystemExit`` with a clear message when the selector is invalid or
    matches nothing.
    """
    if not entries:
        raise SystemExit("error: history is empty, nothing to select")

    text = selector.strip()

    # Integer index (a leading '+' is accepted, matching Python's int()).
    try:
        index = int(text, 10)
    except ValueError:
        index = None
    if index is not None:
        if not -len(entries) <= index <= len(entries) - 1:
            plural = "y" if len(entries) == 1 else "ies"
            raise SystemExit(
                f"error: selector {selector!r} is out of range: "
                f"history holds {len(entries)} entr{plural}"
            )
        return entries[index]

    # Exact label match (most recent wins).
    label_matches = [e for e in entries if str(e.get("label") or "") == text]
    if label_matches:
        return label_matches[-1]

    # Commit prefix match (most recent wins).
    commit_matches = [
        e for e in entries if str(e.get("commit") or "").startswith(text)
    ]
    if commit_matches:
        return commit_matches[-1]

    raise SystemExit(
        f"error: cannot resolve selector {selector!r}: no entry matches an index, "
        f"a label or a commit prefix in this history"
    )


# ---------------------------------------------------------------------------
# Formatting helpers
# ---------------------------------------------------------------------------


def format_duration(nanoseconds: float) -> str:
    """Format a nanosecond duration with adaptive units (ns/µs/ms/s)."""
    if nanoseconds < 1_000:
        return f"{nanoseconds:.2f} ns"
    if nanoseconds < 1_000_000:
        return f"{nanoseconds / 1_000:.2f} µs"
    if nanoseconds < 1_000_000_000:
        return f"{nanoseconds / 1_000_000:.2f} ms"
    return f"{nanoseconds / 1_000_000_000:.2f} s"


def format_throughput(count: int | None, nanoseconds: float) -> str:
    """Format an element throughput as ``Melem/s``, or ``""`` when unknown."""
    if not count or nanoseconds <= 0:
        return ""
    per_second = count / (nanoseconds / 1_000_000_000)
    return f"{per_second / 1_000_000:.2f} Melem/s"


def format_throughput_bytes(byte_count: int | None, nanoseconds: float) -> str:
    """Format a byte throughput as ``MB/s``, or ``""`` when unknown."""
    if not byte_count or nanoseconds <= 0:
        return ""
    per_second = byte_count / (nanoseconds / 1_000_000_000)
    return f"{per_second / 1_000_000:.2f} MB/s"


def format_result_throughput(result: dict[str, Any]) -> str:
    """Return the throughput string for one parsed benchmark result."""
    median_ns = float(result.get("median_ns", 0.0))
    elements = format_throughput(result.get("elements"), median_ns)
    if elements:
        return elements
    return format_throughput_bytes(result.get("bytes"), median_ns)


def _markdown_escape(value: Any) -> str:
    """Escape a value for safe embedding in a Markdown table cell."""
    return str(value).replace("|", "\\|")


def _status_marker(delta_percent: float, threshold: float) -> str:
    """Return the improvement/regression marker for a time delta.

    A *negative* delta means the head run got faster. Markers are ``🚀`` for
    faster by at least ``threshold`` percent, ``⚠️`` for slower by at least
    ``threshold`` percent, and ``≈`` inside the threshold band.
    """
    if delta_percent <= -threshold:
        return "🚀"
    if delta_percent >= threshold:
        return "⚠️"
    return "≈"


def render_single_run_table(results: dict[str, dict]) -> str:
    """Render a Markdown baseline table for a single recorded run."""
    header = ["Benchmark", "Median", "CI 95%", "Throughput"]
    lines = [
        "| " + " | ".join(header) + " |",
        "| " + " | ".join("---" for _ in header) + " |",
    ]
    for full_id, result in sorted(results.items()):
        median_ns = float(result.get("median_ns", 0.0))
        ci_low_ns = float(result.get("ci_low_ns", 0.0))
        ci_high_ns = float(result.get("ci_high_ns", 0.0))
        lines.append(
            "| "
            + " | ".join(
                [
                    _markdown_escape(full_id),
                    format_duration(median_ns),
                    f"{format_duration(ci_low_ns)} – {format_duration(ci_high_ns)}",
                    _markdown_escape(format_result_throughput(result)) or "—",
                ]
            )
            + " |"
        )
    return "\n".join(lines)


def render_comparison_table(
    base_results: dict[str, dict],
    head_results: dict[str, dict],
    threshold: float = DEFAULT_THRESHOLD,
) -> str:
    """Render a Markdown comparison table between two runs.

    ``Delta`` is the relative change of the median execution time (negative is
    faster), ``Speedup`` is ``base / head`` and ``Status`` carries the
    improvement/regression marker. Benchmarks present in only one of the two
    runs are reported as ``NEW`` or ``REMOVED``.
    """
    header = ["Benchmark", "Base", "Head", "Delta", "Speedup", "Status"]
    lines = [
        "| " + " | ".join(header) + " |",
        "| " + " | ".join("---" for _ in header) + " |",
    ]

    for full_id in sorted(set(base_results) | set(head_results)):
        base = base_results.get(full_id)
        head = head_results.get(full_id)

        if base is None:
            head_ns = float(head.get("median_ns", 0.0)) if head else 0.0
            cells = [
                _markdown_escape(full_id),
                "—",
                format_duration(head_ns),
                "—",
                "—",
                "NEW",
            ]
        elif head is None:
            cells = [
                _markdown_escape(full_id),
                format_duration(float(base.get("median_ns", 0.0))),
                "—",
                "—",
                "—",
                "REMOVED",
            ]
        else:
            base_ns = float(base.get("median_ns", 0.0))
            head_ns = float(head.get("median_ns", 0.0))
            if base_ns > 0:
                delta_percent = (head_ns - base_ns) / base_ns * 100.0
                speedup = f"{base_ns / head_ns:.2f}x" if head_ns > 0 else "—"
                cells = [
                    _markdown_escape(full_id),
                    format_duration(base_ns),
                    format_duration(head_ns),
                    f"{delta_percent:+.1f}%",
                    speedup,
                    _status_marker(delta_percent, threshold),
                ]
            else:
                cells = [
                    _markdown_escape(full_id),
                    format_duration(base_ns),
                    format_duration(head_ns),
                    "—",
                    "—",
                    _status_marker(0.0, threshold),
                ]
        lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines)


def render_history_table(entries: list[dict[str, Any]]) -> str:
    """Render the Markdown table listing every recorded snapshot."""
    header = ["#", "Timestamp", "Commit", "Dirty", "Label", "Benchmarks"]
    lines = [
        "| " + " | ".join(header) + " |",
        "| " + " | ".join("---" for _ in header) + " |",
    ]
    for index, entry in enumerate(entries):
        results = _results_of(entry)
        lines.append(
            "| "
            + " | ".join(
                [
                    str(index),
                    _markdown_escape(entry.get("timestamp", "")),
                    _markdown_escape(entry.get("commit", "")),
                    "yes" if entry.get("dirty") else "no",
                    _markdown_escape(_entry_label(entry, index)),
                    str(len(results)),
                ]
            )
            + " |"
        )
    return "\n".join(lines)


def _select_history_file(args: argparse.Namespace) -> Path:
    """Return the history file selected by ``--file`` or ``--history-dir``/``--host``."""
    if getattr(args, "file", None):
        return Path(args.file)
    return history_path(Path(args.history_dir), getattr(args, "host", None))


def _emit(text: str, output: str | None) -> None:
    """Print ``text`` and optionally write the same text to a Markdown file."""
    print(text)
    if output is None:
        return
    target = Path(output)
    try:
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text + "\n", encoding="utf-8")
    except OSError as error:
        raise SystemExit(f"error: cannot write {target}: {error}") from error


# ---------------------------------------------------------------------------
# Subcommand: record
# ---------------------------------------------------------------------------


def cmd_record(args: argparse.Namespace) -> int:
    """Collect the current estimates and append (or preview) a history entry."""
    criterion_dir = Path(args.criterion_dir)
    results = collect_criterion_results(criterion_dir, args.baseline)
    metadata = collect_metadata(args.label, args.host, args.baseline)
    entry: dict[str, Any] = {**metadata, "results": results}
    line = json.dumps(entry, sort_keys=False)

    target = history_path(Path(args.history_dir), args.host)

    if args.dry_run:
        print(f"[dry-run] would append to {target}")
        print(
            f"[dry-run] {len(results)} benchmark(s) from {criterion_dir} "
            f"(baseline={args.baseline})"
        )
        for full_id, result in results.items():
            median_ns = float(result.get("median_ns", 0.0))
            throughput = format_result_throughput(result)
            suffix = f" ({throughput})" if throughput else ""
            print(f"[dry-run]   {full_id}: {format_duration(median_ns)}{suffix}")
        print(line)
        return 0

    try:
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("a", encoding="utf-8") as handle:
            handle.write(line + "\n")
    except OSError as error:
        raise SystemExit(f"error: cannot write {target}: {error}") from error

    count = len(results)
    print(f"recorded {count} benchmark(s) (baseline={args.baseline}) into {target}")
    return 0


# ---------------------------------------------------------------------------
# Subcommand: list
# ---------------------------------------------------------------------------


def cmd_list(args: argparse.Namespace) -> int:
    """Print a Markdown table of every snapshot in the selected history."""
    entries = load_entries(_select_history_file(args))
    if not entries:
        print("no benchmark snapshots recorded yet.")
        return 0
    _emit(render_history_table(entries), getattr(args, "output", None))
    return 0


# ---------------------------------------------------------------------------
# Subcommand: report
# ---------------------------------------------------------------------------


def _report_text(
    table: str,
    title: str,
    base_entry: dict[str, Any],
    head_entry: dict[str, Any] | None,
    threshold: float,
) -> str:
    """Build the Markdown preamble printed above the report table."""
    lines = [title, ""]
    lines.append(
        f"- base: `{base_entry.get('commit', UNKNOWN)}` "
        f"(timestamp {base_entry.get('timestamp', UNKNOWN)})"
    )
    if head_entry is not None:
        lines.append(
            f"- head: `{head_entry.get('commit', UNKNOWN)}` "
            f"(timestamp {head_entry.get('timestamp', UNKNOWN)})"
        )
        lines.append(f"- threshold: {threshold}%")
    lines.append(f"- baseline: {base_entry.get('baseline', DEFAULT_BASELINE)}")
    lines.append("")
    lines.append(table)
    return "\n".join(lines)


def cmd_report(args: argparse.Namespace) -> int:
    """Print a Markdown baseline or comparison report."""
    entries = load_entries(_select_history_file(args))
    if not entries:
        raise SystemExit("error: history is empty, nothing to report")

    if args.base is None and args.head is None:
        # No explicit selection: compare the two most recent snapshots, or
        # fall back to a single-run baseline when the history holds one entry.
        if len(entries) >= 2:
            base_entry = resolve_selector(entries, "-2")
            head_entry = resolve_selector(entries, "-1")
        else:
            base_entry = resolve_selector(entries, "-1")
            head_entry = None
    elif args.base is not None and args.head is None:
        # Only --base given: render its single-run baseline table.
        base_entry = resolve_selector(entries, args.base)
        head_entry = None
    elif args.base is None and args.head is not None:
        base_entry = resolve_selector(entries, args.head)
        head_entry = None
    else:
        base_entry = resolve_selector(entries, args.base)
        head_entry = resolve_selector(entries, args.head)

    base_results = _results_of(base_entry)
    if not base_results:
        raise SystemExit("error: the selected base entry holds no benchmark results")

    if head_entry is None or head_entry is base_entry:
        text = _report_text(
            render_single_run_table(base_results),
            "# Benchmark baseline",
            base_entry,
            None,
            args.threshold,
        )
    else:
        head_results = _results_of(head_entry)
        if not head_results:
            raise SystemExit(
                "error: the selected head entry holds no benchmark results"
            )
        text = _report_text(
            render_comparison_table(base_results, head_results, args.threshold),
            "# Benchmark comparison",
            base_entry,
            head_entry,
            args.threshold,
        )

    _emit(text, args.output)
    return 0


def build_parser() -> argparse.ArgumentParser:
    """Build the argument parser for the ``bench_track`` CLI."""
    parser = argparse.ArgumentParser(
        prog="bench_track.py",
        description=(
            "Track Criterion 0.5 benchmark estimates over time and render "
            "Markdown baseline/comparison reports (Python standard library only)."
        ),
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    # -- record ------------------------------------------------------------
    record = subparsers.add_parser(
        "record",
        help="append a benchmark snapshot to the host history file",
        description=(
            "Collect every Criterion estimate for one baseline and append a "
            "single self-contained JSONL entry to the host history file."
        ),
    )
    record.add_argument("--label", default=None, help="optional label for this run")
    record.add_argument(
        "--baseline",
        default=DEFAULT_BASELINE,
        help=f"Criterion baseline to collect (default: {DEFAULT_BASELINE})",
    )
    record.add_argument(
        "--criterion-dir",
        default=DEFAULT_CRITERION_DIR,
        help=f"Criterion output directory (default: {DEFAULT_CRITERION_DIR})",
    )
    record.add_argument(
        "--history-dir",
        default=DEFAULT_HISTORY_DIR,
        help=f"directory holding <host>.jsonl files (default: {DEFAULT_HISTORY_DIR})",
    )
    record.add_argument(
        "--host",
        default=None,
        help="host name for the history file (default: the short hostname)",
    )
    record.add_argument(
        "--dry-run",
        action="store_true",
        help="print the entry summary without writing anything",
    )
    record.set_defaults(handler=cmd_record)

    # -- list --------------------------------------------------------------
    listing = subparsers.add_parser(
        "list",
        help="list the snapshots recorded for a host",
        description="Print a Markdown table of every snapshot in the history file.",
    )
    listing.add_argument(
        "--history-dir",
        default=DEFAULT_HISTORY_DIR,
        help=f"directory holding <host>.jsonl files (default: {DEFAULT_HISTORY_DIR})",
    )
    listing.add_argument(
        "--host",
        default=None,
        help="host name for the history file (default: the short hostname)",
    )
    listing.add_argument("--file", default=None, help="read an explicit JSONL file")
    listing.set_defaults(handler=cmd_list)

    # -- report ------------------------------------------------------------
    report = subparsers.add_parser(
        "report",
        help="render a Markdown baseline or comparison report",
        description=(
            "Render a single-run baseline table, or a comparison table with "
            "delta, speedup and regression markers when two runs are selected."
        ),
    )
    report.add_argument(
        "--history-dir",
        default=DEFAULT_HISTORY_DIR,
        help=f"directory holding <host>.jsonl files (default: {DEFAULT_HISTORY_DIR})",
    )
    report.add_argument(
        "--host",
        default=None,
        help="host name for the history file (default: the short hostname)",
    )
    report.add_argument("--file", default=None, help="read an explicit JSONL file")
    report.add_argument(
        "--base",
        default=None,
        help="base selector: index (negative allowed), label or commit prefix",
    )
    report.add_argument(
        "--head",
        default=None,
        help="head selector: index (negative allowed), label or commit prefix",
    )
    report.add_argument(
        "--threshold",
        type=float,
        default=DEFAULT_THRESHOLD,
        help=(
            "percent threshold for the improvement/regression markers "
            f"(default: {DEFAULT_THRESHOLD})"
        ),
    )
    report.add_argument(
        "--output", default=None, help="also write the Markdown report to this file"
    )
    report.set_defaults(handler=cmd_report)

    return parser


def main(argv: list[str] | None = None) -> int:
    """CLI entry point. Returns the process exit code."""
    parser = build_parser()
    args = parser.parse_args(argv)
    return int(args.handler(args))


if __name__ == "__main__":
    sys.exit(main())
