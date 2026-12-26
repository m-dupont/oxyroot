#!/usr/bin/env python3
"""Host-agnostic orchestrator for oxyroot vs ROOT vs uproot vs groot benchmarks.

Supports:
  --local   Build all available engines under /tmp/oxyroot-compare, generate
            shared ROOT fixtures, run all cases, verify checksum parity, and
            print a Markdown comparison table.
  --remote  Rsync the repo to OXYROOT_BENCH_SSH (from env/.env), pin with
            taskset -c OXYROOT_BENCH_CORES, source OXYROOT_BENCH_THISROOT, and
            invoke `--local` remotely.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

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
    all_records.extend(run_json_cmd([str(oxy_bin), *common], env=oxy_run_env))
    all_records.extend(run_json_cmd([str(root_bin), "--mode", "1t", *common], env=env))
    all_records.extend(run_json_cmd([str(root_bin), "--mode", "4t", *common], env=env))

    if shutil.which("uv", path=env["PATH"]):
        all_records.extend(
            run_json_cmd(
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
                env=env,
            )
        )
    else:
        print("WARNING: uv not found; skipping uproot.", file=sys.stderr)

    if groot_bin is not None:
        all_records.extend(run_json_cmd([str(groot_bin), *common], env=env))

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
    print(f"- warmup: {args.warmup}, runs: {args.runs} (median)\n")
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

    remote_dir = cfg("OXYROOT_BENCH_DIR", ".cache/oxyroot-bench")
    cores = cfg("OXYROOT_BENCH_CORES")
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
    py_cmd = (
        f"python3 benches/compare/run.py --local "
        f"--warmup {int(args.warmup)} --runs {int(args.runs)}"
    )
    if cores:
        py_cmd = f"taskset -c {shlex.quote(cores)} {py_cmd}"
    setup_parts.append(py_cmd)
    remote_script = " && ".join(setup_parts)

    print(f"==> Running cross-engine comparison on {ssh_dest}" + (f" (taskset -c {cores})" if cores else "") + " ...", file=sys.stderr, flush=True)
    proc = subprocess.run(["ssh", ssh_dest, "bash", "-lc", shlex.quote(remote_script)], check=False)
    return proc.returncode


def main() -> int:
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--local", action="store_true")
    mode.add_argument("--remote", action="store_true")
    parser.add_argument("--workdir", type=Path, default=Path("/tmp/oxyroot-compare"))
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()

    if args.local:
        return run_local(args)
    return run_remote(args)


if __name__ == "__main__":
    raise SystemExit(main())
