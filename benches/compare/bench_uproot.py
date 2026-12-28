#!/usr/bin/env python3
"""uproot runner for the cross-engine comparison benchmark harness.

Run via:
  uv run --with uproot --with awkward --with numpy --with lz4 --with zstandard \
    python3 benches/compare/bench_uproot.py --fixtures ... --workdir ...
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import statistics
import time
from pathlib import Path

import awkward as ak
import numpy as np
import uproot


def emit(engine: str, case: str, median_ms: float | None, checksum: float = 0.0, status: str = "ok") -> None:
    payload = {
        "engine": engine,
        "case": case,
        "median_ms": round(median_ms, 4) if median_ms is not None else None,
        "checksum": float(checksum),
        "status": status,
    }
    print(json.dumps(payload), flush=True)


def run_timed(warmup: int, runs: int, fn):
    cs = 0.0
    for _ in range(warmup):
        cs = float(fn())
    times = []
    for _ in range(runs):
        t0 = time.perf_counter()
        cs = float(fn())
        times.append((time.perf_counter() - t0) * 1000.0)
    return statistics.median(times), cs


def read_f64(path: Path, threads: int = 1) -> float:
    if threads > 1:
        with concurrent.futures.ThreadPoolExecutor(max_workers=threads) as exe:
            with uproot.open(path, decompression_executor=exe) as f:
                arr = f["bench"]["v_f64"].array(library="np")
    else:
        with uproot.open(path) as f:
            arr = f["bench"]["v_f64"].array(library="np")
    return float(arr.sum())


def read_vec_f64(path: Path) -> float:
    with uproot.open(path) as f:
        arr = f["bench"]["v_vec"].array(library="ak")
    return float(ak.sum(ak.num(arr)))


def read_string(path: Path) -> float:
    with uproot.open(path) as f:
        arr = f["bench"]["v_str"].array(library="ak")
    return float(ak.sum(ak.num(arr)))


def read_slice_tail(path: Path) -> float:
    with uproot.open(path) as f:
        arr = f["bench"]["v_f64"].array(
            entry_start=999_000,
            entry_stop=1_000_000,
            library="np",
        )
    return float(arr.sum())


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--fixtures", type=Path, default=Path("/tmp/oxyroot-compare/fixtures"))
    parser.add_argument("--workdir", type=Path, default=Path("/tmp/oxyroot-compare"))
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()

    p_128 = args.fixtures / "f64_128mb.root"
    p_lz4 = args.fixtures / "f64_32mb_lz4.root"
    p_zstd = args.fixtures / "f64_32mb_zstd.root"
    p_cont = args.fixtures / "containers.root"
    p_slice = args.fixtures / "slice_1m.root"

    # 1T reads
    for case, path in [
        ("read_f64_128mb", p_128),
        ("read_f64_32mb_lz4", p_lz4),
        ("read_f64_32mb_zstd", p_zstd),
    ]:
        ms, cs = run_timed(args.warmup, args.runs, lambda p=path: read_f64(p))
        emit("uproot (1T)", case, ms, cs)

    ms, cs = run_timed(args.warmup, args.runs, lambda: read_vec_f64(p_cont))
    emit("uproot (1T)", "read_vec_f64", ms, cs)

    ms, cs = run_timed(args.warmup, args.runs, lambda: read_string(p_cont))
    emit("uproot (1T)", "read_string", ms, cs)

    ms, cs = run_timed(args.warmup, args.runs, lambda: read_slice_tail(p_slice))
    emit("uproot (1T)", "read_slice_tail", ms, cs)

    # 4T decompression executor (fresh pool per open because uproot shuts it down on exit)
    for case, path in [
        ("read_f64_128mb_4t", p_128),
        ("read_f64_32mb_lz4_4t", p_lz4),
        ("read_f64_32mb_zstd_4t", p_zstd),
    ]:
        ms, cs = run_timed(args.warmup, args.runs, lambda p=path: read_f64(p, threads=4))
        emit("uproot (4T)", case, ms, cs)

    # Writes (500k f64 + i32). Use f.mktree(...) so uproot writes a real
    # TTree (f["bench"] = ... would create an RNTuple in uproot >= 5.x).
    # uproot writes 1 basket per branch and passes ZSTD(5) as libzstd
    # level 5 directly, unlike ROOT/oxyroot's 2 * level across ~32 KiB baskets.
    n_write = 500_000
    idx = np.arange(n_write, dtype=np.int64)
    f64s = idx.astype(np.float64) * 0.5 + 1.25
    i32s = ((idx * 13) % 997).astype(np.int32)

    for case, comp in [
        ("write_scalars_none", None),
        ("write_scalars_lz4", uproot.LZ4(4)),
        ("write_scalars_zstd", uproot.ZSTD(5)),
    ]:
        out_path = args.workdir / f"out_uproot_{case}.root"

        def do_write(op=out_path, c=comp) -> float:
            with uproot.recreate(op, compression=c) as f:
                f.mktree("bench", {"v_f64": f64s, "v_i32": i32s})
            return float(n_write)

        try:
            ms, cs = run_timed(args.warmup, args.runs, do_write)
            emit("uproot mktree", case, ms, cs)
        except Exception as exc:
            emit("uproot mktree", case, None, 0.0, f"N/A: {exc}")
        finally:
            if out_path.exists():
                os.remove(out_path)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
