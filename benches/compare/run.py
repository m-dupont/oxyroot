#!/usr/bin/env python3
"""Host-agnostic orchestrator for oxyroot vs ROOT vs uproot vs groot benchmarks.

Supports:
  --local   Build all available engines under /tmp/oxyroot-compare, generate
            shared ROOT fixtures, run all cases, verify checksum parity, and
            print a Markdown comparison table.
  --remote  Rsync the repo to OXYROOT_BENCH_SSH (from env/.env), forward the
            resolved --taskset (from OXYROOT_BENCH_CORES) so each benchmark
            runner is pinned remotely, source OXYROOT_BENCH_THISROOT, and
            invoke `--local` remotely.
"""

from __future__ import annotations

import argparse
import datetime
import json
import math
import os
import re
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

JSONL_BEGIN = "__OXYROOT_COMPARE_JSONL_BEGIN__"
JSONL_END = "__OXYROOT_COMPARE_JSONL_END__"
DEFAULT_THRESHOLD = 5.0

CASE_ORDER = [
    ("read_f64_128mb", "16M f64, none (1T)", 128.0),
    ("read_f64_128mb_4t", "16M f64, none (4T)", 128.0),
    ("read_f64_32mb_lz4", "4M f64, LZ4(4) (1T)", 32.0),
    ("read_f64_32mb_lz4_4t", "4M f64, LZ4(4) (4T)", 32.0),
    ("read_f64_32mb_zstd", "4M f64, Zstd(5) (1T)", 32.0),
    ("read_f64_32mb_zstd_4t", "4M f64, Zstd(5) (4T)", 32.0),
    ("read_vec_f64", "200k Vec<f64> (4 elem)", None),
    ("read_string", "200k String", None),
    ("read_slice_tail", "1k tail of 1M f64", None),
    ("write_scalars_none", "Write 500k f64+i32, none", 6.0),
    ("write_scalars_lz4", "Write 500k f64+i32, LZ4(4)", 6.0),
    ("write_scalars_zstd", "Write 500k f64+i32, Zstd(5)", 6.0),
]

RSYNC_EXCLUDES = [
    ".git",
    "/target",
    "/oxyroot/target",
    "/benches/compare/bench_oxyroot/target",
    "__pycache__",
    ".env",
    "docs/book",
]


def load_dotenv(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    if not path.is_file():
        return values
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        values[k.strip()] = v.strip().strip('"').strip("'")
    return values


def resolve_taskset(cli_value: str | None, env_value: str | None) -> str | None:
    """Return effective CPU spec, or None when pinning is disabled."""
    if cli_value is not None:
        return cli_value.strip() or None
    if env_value is not None:
        return env_value.strip() or None
    return None


_TASKSET_SPEC_RE = re.compile(r"^[0-9]+([,-][0-9]+)*$")


def _validate_taskset_spec(cpus: str) -> None:
    if not _TASKSET_SPEC_RE.match(cpus):
        raise ValueError(f"Invalid --taskset CPU spec: {cpus!r}")


def wrap_with_taskset(cmd: list[str], cpus: str | None, *, has_taskset: bool) -> list[str]:
    """Prepend ``taskset -c <cpus>`` to *cmd* when pinning is requested and available.

    Pure helper: no I/O. Returns *cmd* unchanged when *cpus* is ``None`` or
    empty, or when ``taskset`` is unavailable. Raises ``ValueError`` on a
    malformed CPU spec so no shell injection can slip through.
    """
    if not cpus:
        return list(cmd)
    _validate_taskset_spec(cpus)
    if has_taskset:
        return ["taskset", "-c", cpus, *cmd]
    return list(cmd)


def derive_host_from_ssh(ssh_target: str) -> str:
    host_part = ssh_target.rsplit("@", 1)[-1].strip()
    short = host_part.split(".", 1)[0].strip()
    return short or "remote"


def _git_capture(repo_root: Path, *git_args: str) -> str:
    return subprocess.check_output(
        ["git", *git_args], cwd=repo_root, text=True
    ).strip()


def _local_git_state(repo_root: Path) -> tuple[str, str, bool]:
    sha = _git_capture(repo_root, "rev-parse", "--short=12", "HEAD")
    branch = _git_capture(repo_root, "rev-parse", "--abbrev-ref", "HEAD")
    dirty = bool(_git_capture(repo_root, "status", "--porcelain"))
    return sha, branch, dirty


def records_to_results(records: list[dict]) -> dict[str, dict[str, dict]]:
    results: dict[str, dict[str, dict]] = {}
    for rec in records:
        case = rec.get("case")
        engine = rec.get("engine")
        if not case or not engine:
            continue
        results.setdefault(case, {})[engine] = {
            "median_ms": rec.get("median_ms"),
            "checksum": rec.get("checksum"),
            "status": rec.get("status"),
        }
    return results


def load_compare_history(path: Path) -> list[dict]:
    if not path.is_file():
        return []
    entries: list[dict] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line:
            entries.append(json.loads(line))
    return entries


def append_compare_history(path: Path, entry: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as f:
        f.write(json.dumps(entry, sort_keys=True) + "\n")


def _fmt_ms(ms: float) -> str:
    return f"{ms * 1000.0:.1f} us" if ms < 1.0 else f"{ms:.2f} ms"


def render_delta_report(
    previous_entry: dict | None,
    head_entry: dict,
    threshold: float = DEFAULT_THRESHOLD,
) -> str:
    if previous_entry is None:
        return "\n_(No previous cross-engine snapshot to compare against yet.)_"

    base_res = previous_entry.get("results") or {}
    head_res = head_entry.get("results") or {}
    base_label = previous_entry.get("label") or previous_entry.get("commit", "?")
    head_label = head_entry.get("label") or head_entry.get("commit", "?")

    lines = [
        "",
        "## Delta vs previous recorded snapshot",
        "",
        f"- base: `{previous_entry.get('commit', '?')}` ({base_label}, {previous_entry.get('timestamp', '?')})",
        f"- head: `{head_entry.get('commit', '?')}` ({head_label}, {head_entry.get('timestamp', '?')})",
        f"- threshold: {threshold:.1f}%",
        "",
        "| Case | Engine | Base | Head | Delta | Speedup | Status |",
        "| --- | --- | ---: | ---: | ---: | ---: | --- |",
    ]
    rows = 0
    for case, _, _ in CASE_ORDER:
        h_engines = head_res.get(case) or {}
        b_engines = base_res.get(case) or {}
        for engine, h_rec in sorted(h_engines.items()):
            b_rec = b_engines.get(engine)
            if not b_rec:
                continue
            if h_rec.get("status") != "ok" or b_rec.get("status") != "ok":
                continue
            b_ms = b_rec.get("median_ms")
            h_ms = h_rec.get("median_ms")
            if not b_ms or not h_ms or b_ms <= 0 or h_ms <= 0:
                continue
            delta_pct = (h_ms - b_ms) / b_ms * 100.0
            speedup = b_ms / h_ms
            if delta_pct <= -threshold:
                status = "🚀"
            elif delta_pct >= threshold:
                status = "⚠️"
            else:
                status = "≈"
            lines.append(
                f"| `{case}` | {engine} | {_fmt_ms(b_ms)} | {_fmt_ms(h_ms)} | "
                f"{delta_pct:+.1f}% | {speedup:.2f}x | {status} |"
            )
            rows += 1
    if rows == 0:
        return "\n_(No overlapping benchmark cases with previous snapshot.)_"
    return "\n".join(lines)


def extract_compare_json(stdout: str) -> tuple[str, list[dict]]:
    if JSONL_BEGIN not in stdout or JSONL_END not in stdout:
        return stdout, []
    before, rest = stdout.split(JSONL_BEGIN, 1)
    payload, after = rest.split(JSONL_END, 1)
    cleaned = before.rstrip() + ("\n" + after.lstrip() if after.strip() else "\n")
    return cleaned, json.loads(payload.strip())


def run_json_cmd(cmd: list[str], env: dict[str, str] | None = None, cwd: Path | None = None) -> list[dict]:
    print(f"==> Running: {' '.join(cmd)}", file=sys.stderr, flush=True)
    records: list[dict] = []
    with subprocess.Popen(
        cmd,
        env=env,
        cwd=cwd,
        text=True,
        stdout=subprocess.PIPE,
        stderr=sys.stderr,
    ) as proc:
        assert proc.stdout is not None
        for line in proc.stdout:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                rec = json.loads(line)
                records.append(rec)
                print(
                    f"    [{rec.get('engine')}] {rec.get('case')}: {rec.get('median_ms')} ms ({rec.get('status')})",
                    file=sys.stderr,
                    flush=True,
                )
            except json.JSONDecodeError:
                pass
        rc = proc.wait()
    if rc != 0:
        print(f"WARNING: command exited with code {rc}", file=sys.stderr, flush=True)
    return records


def run_local(args: argparse.Namespace) -> int:
    repo_root = Path(__file__).resolve().parents[2]
    compare_dir = repo_root / "benches" / "compare"
    workdir = args.workdir
    fixtures = workdir / "fixtures"
    bin_dir = workdir / "bin"
    fixtures.mkdir(parents=True, exist_ok=True)
    bin_dir.mkdir(parents=True, exist_ok=True)

    env = os.environ.copy()
    env["PATH"] = f"{Path.home() / '.local/bin'}:{Path.home() / '.cargo/bin'}:/usr/local/go/bin:{Path.home() / 'go/bin'}:{env.get('PATH', '')}"

    has_taskset = shutil.which("taskset", path=env["PATH"]) is not None
    if args.taskset:
        _validate_taskset_spec(args.taskset)
        if not has_taskset:
            print(
                f"WARNING: --taskset {args.taskset} requested but taskset is not available; "
                "running without CPU pinning.",
                file=sys.stderr,
                flush=True,
            )

    if not shutil.which("root-config", path=env["PATH"]):
        print("ERROR: root-config not found in PATH (source thisroot.sh or set OXYROOT_BENCH_THISROOT).", file=sys.stderr)
        return 1

    cflags = shlex.split(subprocess.check_output(["root-config", "--cflags"], env=env, text=True).strip())
    libs = shlex.split(subprocess.check_output(["root-config", "--libs"], env=env, text=True).strip())

    # 1. Build & run fixture generator
    gen_bin = bin_dir / "gen_fixtures"
    print("==> Compiling gen_fixtures.cpp ...", file=sys.stderr, flush=True)
    subprocess.run(
        ["g++", "-O3", *cflags, str(compare_dir / "gen_fixtures.cpp"), *libs, "-o", str(gen_bin)],
        env=env,
        check=True,
    )
    print("==> Generating shared ROOT fixtures ...", file=sys.stderr, flush=True)
    subprocess.run([str(gen_bin), str(fixtures)], env=env, check=True, stdout=sys.stderr)

    # 2. Build ROOT bench binary
    root_bin = bin_dir / "bench_root"
    print("==> Compiling bench_root.cpp ...", file=sys.stderr, flush=True)
    subprocess.run(
        ["g++", "-O3", *cflags, str(compare_dir / "bench_root.cpp"), *libs, "-o", str(root_bin)],
        env=env,
        check=True,
    )

    # 3. Build oxyroot bench binary
    oxy_target = workdir / "oxyroot-target"
    print("==> Compiling bench_oxyroot (release) ...", file=sys.stderr, flush=True)
    oxy_env = env.copy()
    oxy_env["CARGO_TARGET_DIR"] = str(oxy_target)
    subprocess.run(
        ["cargo", "build", "--release", "--manifest-path", str(compare_dir / "bench_oxyroot" / "Cargo.toml")],
        env=oxy_env,
        check=True,
        stdout=sys.stderr,
    )
    oxy_bin = oxy_target / "release" / "bench_oxyroot"

    # 4. Build groot bench binary (optional if Go is available)
    groot_bin: Path | None = None
    if shutil.which("go", path=env["PATH"]):
        groot_dir = compare_dir / "bench_groot"
        print("==> Compiling bench_groot ...", file=sys.stderr, flush=True)
        groot_build_dir = workdir / "groot-build"
        if groot_build_dir.exists():
            shutil.rmtree(groot_build_dir)
        shutil.copytree(groot_dir, groot_build_dir)
        tidy = subprocess.run(["go", "mod", "tidy"], cwd=groot_build_dir, env=env, stdout=sys.stderr, stderr=sys.stderr)
        if tidy.returncode == 0:
            candidate = bin_dir / "bench_groot"
            bld = subprocess.run(["go", "build", "-o", str(candidate), "."], cwd=groot_build_dir, env=env, stdout=sys.stderr, stderr=sys.stderr)
            if bld.returncode == 0:
                groot_bin = candidate
            else:
                print("WARNING: go build failed for bench_groot; skipping groot.", file=sys.stderr)
        else:
            print("WARNING: go mod tidy failed for bench_groot; skipping groot.", file=sys.stderr)

    # 5. Run all engines
    all_records: list[dict] = []
    common = ["--fixtures", str(fixtures), "--workdir", str(workdir), "--warmup", str(args.warmup), "--runs", str(args.runs)]

    oxy_run_env = env.copy()
    oxy_run_env.setdefault("RAYON_NUM_THREADS", "4")
    all_records.extend(run_json_cmd(wrap_with_taskset([str(oxy_bin), *common], args.taskset, has_taskset=has_taskset), env=oxy_run_env))
    all_records.extend(run_json_cmd(wrap_with_taskset([str(root_bin), "--mode", "1t", *common], args.taskset, has_taskset=has_taskset), env=env))
    all_records.extend(run_json_cmd(wrap_with_taskset([str(root_bin), "--mode", "4t", *common], args.taskset, has_taskset=has_taskset), env=env))

    if shutil.which("uv", path=env["PATH"]):
        all_records.extend(
            run_json_cmd(
                wrap_with_taskset(
                    [
                        "uv", "run", "--quiet",
                        "--with", "uproot",
                        "--with", "awkward",
                        "--with", "numpy",
                        "--with", "lz4",
                        "--with", "zstandard",
                        "python3", str(compare_dir / "bench_uproot.py"),
                        *common,
                    ],
                    args.taskset,
                    has_taskset=has_taskset,
                ),
                env=env,
            )
        )
    else:
        print("WARNING: uv not found; skipping uproot.", file=sys.stderr)

    if groot_bin is not None:
        all_records.extend(run_json_cmd(wrap_with_taskset([str(groot_bin), *common], args.taskset, has_taskset=has_taskset), env=env))

    # 6. Checksum parity verification on read cases
    parity_errors: list[str] = []
    by_case: dict[str, list[dict]] = {}
    for rec in all_records:
        if rec.get("status") == "ok":
            by_case.setdefault(rec["case"], []).append(rec)

    for case, _, _ in CASE_ORDER:
        recs = by_case.get(case, [])
        if len(recs) < 2:
            continue
        ref = recs[0]["checksum"]
        for r in recs[1:]:
            tol = max(1e-6, abs(ref) * 1e-9)
            if not math.isclose(r["checksum"], ref, abs_tol=tol):
                parity_errors.append(
                    f"CHECKSUM MISMATCH in {case}: {recs[0]['engine']}={ref} vs {r['engine']}={r['checksum']}"
                )

    # 7. Print Markdown table
    print("\n# Cross-engine benchmark comparison\n")
    print(f"- warmup: {args.warmup}, runs: {args.runs} (median)")
    print(f"- taskset: {'-c ' + args.taskset if args.taskset else 'none'}")
    print(
        "- settings: shared ROOT 6.40 fixtures, pre-allocated write inputs, "
        "reused 4T pools, 32 KiB and 256 KiB baskets (uproot also shown with 1-basket), "
        "Zstd(5) == libzstd level 10\n"
    )
    print("| Case | Description | Engine | Median | Throughput | Checksum | Status |")
    print("| --- | --- | --- | ---: | ---: | ---: | --- |")

    for case, desc, mb in CASE_ORDER:
        recs = [r for r in all_records if r["case"] == case]
        recs.sort(key=lambda r: (r["status"] != "ok", r["median_ms"] if r["median_ms"] is not None else float("inf")))
        for r in recs:
            if r["status"] == "ok" and r["median_ms"] is not None:
                ms = r["median_ms"]
                ms_str = f"{ms * 1000.0:.1f} us" if ms < 1.0 else f"{ms:.2f} ms"
                if mb is not None and ms > 0:
                    thr = f"{mb / (ms / 1000.0):.0f} MB/s"
                else:
                    thr = "—"
                cs_str = f"{r['checksum']:.0f}"
                status_str = "ok"
            else:
                ms_str = "—"
                thr = "—"
                cs_str = "—"
                status_str = str(r.get("status", "N/A"))
            print(f"| `{case}` | {desc} | {r['engine']} | {ms_str} | {thr} | {cs_str} | {status_str} |")

    if parity_errors:
        print("\n## Checksum parity errors\n", file=sys.stderr)
        for err in parity_errors:
            print(f"- {err}", file=sys.stderr)
        return 2

    print("\nChecksum parity: OK across all engines and cases.")
    if args.emit_json:
        print(JSONL_BEGIN)
        print(json.dumps(all_records))
        print(JSONL_END)
    return 0


def run_remote(args: argparse.Namespace) -> int:
    repo_root = Path(__file__).resolve().parents[2]
    dotenv = load_dotenv(repo_root / ".env")

    def cfg(key: str, default: str = "") -> str:
        return os.environ.get(key) or dotenv.get(key) or default

    ssh_dest = cfg("OXYROOT_BENCH_SSH")
    if not ssh_dest:
        print("ERROR: OXYROOT_BENCH_SSH is not set (configure .env or env var).", file=sys.stderr)
        return 1

    host = cfg("OXYROOT_BENCH_HOST") or derive_host_from_ssh(ssh_dest)
    local_sha, local_branch, local_dirty = _local_git_state(repo_root)
    if args.commit and local_dirty:
        print(
            "ERROR: local git worktree has uncommitted changes; commit them before using --commit.",
            file=sys.stderr,
        )
        return 1

    remote_dir = cfg("OXYROOT_BENCH_DIR", ".cache/oxyroot-bench")
    thisroot = cfg("OXYROOT_BENCH_THISROOT")

    rsync_cmd = ["rsync", "-az", "--delete"]
    for ex in RSYNC_EXCLUDES:
        rsync_cmd.extend(["--exclude", ex])
    rsync_cmd.extend([f"{repo_root}/", f"{ssh_dest}:{remote_dir}/"])

    print(f"==> Syncing worktree to {ssh_dest}:{remote_dir} ...", file=sys.stderr, flush=True)
    subprocess.run(rsync_cmd, check=True)

    setup_parts = [f"cd {shlex.quote(remote_dir)}"]
    if thisroot:
        setup_parts.append(f"source {shlex.quote(thisroot)} >/dev/null 2>&1")
    py_argv = [
        "python3", "benches/compare/run.py", "--local", "--emit-json",
        "--warmup", str(int(args.warmup)),
        "--runs", str(int(args.runs)),
        "--taskset", args.taskset or "",
    ]
    py_cmd = " ".join(shlex.quote(a) for a in py_argv)
    setup_parts.append(py_cmd)
    remote_script = " && ".join(setup_parts)

    print(
        f"==> Running cross-engine comparison on {ssh_dest}"
        + (f" (taskset -c {args.taskset})" if args.taskset else " (no taskset)")
        + " ...",
        file=sys.stderr,
        flush=True,
    )
    proc = subprocess.run(
        ["ssh", ssh_dest, "bash", "-lc", shlex.quote(remote_script)],
        text=True,
        stdout=subprocess.PIPE,
        stderr=sys.stderr,
        check=False,
    )
    table_output, records = extract_compare_json(proc.stdout or "")
    if table_output:
        sys.stdout.write(table_output)
        sys.stdout.flush()
    if proc.returncode != 0:
        return proc.returncode

    history_file = repo_root / "benches" / "history" / f"compare-{host}.jsonl"
    previous_entries = load_compare_history(history_file)
    previous_entry = previous_entries[-1] if previous_entries else None

    entry = {
        "timestamp": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "host": host,
        "commit": local_sha,
        "branch": local_branch,
        "dirty": local_dirty,
        "label": args.label,
        "warmup": args.warmup,
        "runs": args.runs,
        "results": records_to_results(records),
    }

    print(render_delta_report(previous_entry, entry, threshold=args.threshold))

    if args.record or args.commit:
        append_compare_history(history_file, entry)
        print(f"==> Recorded snapshot into {history_file.relative_to(repo_root)}", file=sys.stderr)

    if args.commit:
        tag = args.label or local_sha[:7]
        commit_msg = f"chore(bench): record compare {tag} baseline"
        rel_history = str(history_file.relative_to(repo_root))
        subprocess.run(["git", "add", "--", rel_history], cwd=repo_root, check=True)
        subprocess.run(["git", "commit", "-m", commit_msg], cwd=repo_root, check=True)
        committed_sha = _git_capture(repo_root, "rev-parse", "--short=7", "HEAD")
        print(f"==> Committed {rel_history} ({committed_sha}: {commit_msg})", file=sys.stderr)

    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--local", action="store_true")
    mode.add_argument("--remote", action="store_true")
    parser.add_argument("--workdir", type=Path, default=Path("/tmp/oxyroot-compare"))
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--runs", type=int, default=7)
    parser.add_argument("--label", default=None, help="optional label for the recorded snapshot")
    parser.add_argument("--record", action="store_true", help="append snapshot to benches/history/compare-<host>.jsonl")
    parser.add_argument("--commit", action="store_true", help="record and commit benches/history/compare-<host>.jsonl")
    parser.add_argument("--threshold", type=float, default=DEFAULT_THRESHOLD, help="percent threshold for delta markers")
    parser.add_argument(
        "--taskset",
        type=str,
        default=None,
        help="CPU list passed to `taskset -c` for benchmark runners "
        "(env/.env: OXYROOT_BENCH_CORES; pass --taskset '' to disable pinning)",
    )
    parser.add_argument("--emit-json", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()

    dotenv = load_dotenv(Path(__file__).resolve().parents[2] / ".env")
    env_cores = os.environ.get("OXYROOT_BENCH_CORES") or dotenv.get("OXYROOT_BENCH_CORES")
    args.taskset = resolve_taskset(args.taskset, env_cores)

    if args.local:
        return run_local(args)
    return run_remote(args)


if __name__ == "__main__":
    raise SystemExit(main())
