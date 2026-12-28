#!/usr/bin/env python3
"""Run oxyroot Criterion benchmarks remotely over SSH.

Host-specific settings are read with precedence: CLI flags > environment
variables > `.env` (see `.env.example`).

Reuses ``scripts/bench_track.py`` (same directory) for report rendering and
keeps ``benches/history/<host>.jsonl`` managed purely from the local machine
(no commits or conflicts inside the remote clone).

Two sync modes:
- Default (clean): requires a clean local worktree, pushes HEAD to
  ``refs/heads/_bench`` on the configured git remote (never touches ``master``),
  checks out that exact SHA inside an isolated clone on the remote host under
  ``flock``, runs ``cargo bench -p oxyroot --all-features`` (optionally pinned
  with ``taskset -c``), records the JSONL snapshot into
  ``benches/history/<host>.jsonl`` (unless ``--no-record`` or ``--filter`` is
  passed without ``--record``), and prints a comparison report.
- ``--wip``: rsyncs the local worktree (excluding ``.git/`` and ``/target``)
  to the isolated remote clone, runs the benchmarks, and prints a comparison
  report against the latest entry of ``benches/history/<host>.jsonl``
  **without** modifying it (unless ``--record`` is explicitly passed).
"""

from __future__ import annotations

import argparse
import json
import os
import shlex
import statistics
import subprocess
import sys
from pathlib import Path
from typing import Any

# Ensure sibling bench_track.py is importable regardless of cwd.
_SCRIPT_DIR = Path(__file__).resolve().parent
if str(_SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPT_DIR))

import bench_track  # noqa: E402

DEFAULT_ENV_FILE = ".env"
DEFAULT_REMOTE_DIR = ".cache/oxyroot-bench"
DEFAULT_GIT_REMOTE = "origin"
DEFAULT_BENCH_REF = "refs/heads/_bench"
DEFAULT_BENCH_BASE_REF = "refs/heads/_bench_base"
DEFAULT_BENCHES = ("read", "write")
DEFAULT_HISTORY_DIR = "benches/history"

JSONL_BEGIN = "__OXYROOT_BENCH_JSONL_BEGIN__"
JSONL_END = "__OXYROOT_BENCH_JSONL_END__"


def load_dotenv(path: Path) -> dict[str, str]:
    """Parse a simple ``KEY=VALUE`` ``.env`` file (stdlib only).

    Blank lines and ``#`` comments are ignored. An optional leading ``export ``
    prefix and matching single/double quotes around values are stripped.
    """
    if not path.is_file():
        return {}
    values: dict[str, str] = {}
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export ") :].lstrip()
        if "=" not in line:
            continue
        key, _, value = line.partition("=")
        key = key.strip()
        value = value.strip()
        if not key:
            continue
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ('"', "'"):
            value = value[1:-1]
        values[key] = value
    return values


def _env_or_dotenv(
    name: str,
    dotenv: dict[str, str],
    default: str | None = None,
) -> str | None:
    """Resolve config value with precedence: os.environ > .env > default."""
    env_val = os.environ.get(name)
    if env_val is not None and env_val != "":
        return env_val
    file_val = dotenv.get(name)
    if file_val is not None and file_val != "":
        return file_val
    return default


def derive_host_from_ssh(ssh_target: str) -> str:
    """Extract short hostname from ``[user@]host[.domain]``."""
    host_part = ssh_target.rsplit("@", 1)[-1].strip()
    short = host_part.split(".", 1)[0].strip()
    return short or "remote"


def _run_capture(command: list[str], cwd: Path | None = None) -> str:
    completed = subprocess.run(
        command,
        cwd=cwd,
        check=False,
        capture_output=True,
        text=True,
    )
    if completed.returncode != 0:
        detail = completed.stderr.strip() or completed.stdout.strip()
        raise SystemExit(f"error: command failed ({' '.join(command)}): {detail}")
    return completed.stdout.strip()


def _detect_git_remote(preferred: str) -> str:
    remotes = _run_capture(["git", "remote"]).splitlines()
    if preferred in remotes:
        return preferred
    if "origin" in remotes:
        return "origin"
    raise SystemExit(
        f"error: git remote '{preferred}' (or fallback 'origin') not found; "
        f"available: {', '.join(remotes) or 'none'}"
    )


def _local_git_state() -> tuple[str, str, bool]:
    sha = _run_capture(["git", "rev-parse", "--short=12", "HEAD"])
    branch = _run_capture(["git", "rev-parse", "--abbrev-ref", "HEAD"])
    dirty_out = _run_capture(["git", "status", "--porcelain"])
    return sha, branch, bool(dirty_out.strip())


def _parse_benches(raw: str) -> list[str]:
    benches = [b.strip() for b in raw.split(",") if b.strip()]
    if not benches:
        raise SystemExit("error: --benches must contain at least one bench name")
    return benches


def _remote_dir_expr(remote_dir: str) -> str:
    """Return a shell-safe expression for the remote repo directory."""
    if remote_dir.startswith("~/"):
        return f'"$HOME/"{shlex.quote(remote_dir[2:])}'
    if remote_dir.startswith("/"):
        return shlex.quote(remote_dir)
    return f'"$HOME/"{shlex.quote(remote_dir)}'


def build_remote_bench_script(
    *,
    remote_dir: str,
    repo_url: str,
    bench_ref: str,
    commit_sha: str,
    cores: str | None,
    benches: list[str],
    bench_filter: str | None,
    host: str,
    label: str | None,
    wip: bool,
) -> str:
    """Build the bash script executed on the remote host under ``flock``."""
    dir_expr = _remote_dir_expr(remote_dir)
    lock_expr = f"{dir_expr}.lock"
    target_expr = f"{dir_expr}-target"
    q_repo = shlex.quote(repo_url)
    branch_short = bench_ref.removeprefix("refs/heads/")
    q_branch = shlex.quote(branch_short)
    q_sha = shlex.quote(commit_sha)
    q_host = shlex.quote(host)

    lines = [
        "set -euo pipefail",
        '[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"',
        f'if [ -r /proc/loadavg ]; then echo "==> {host} loadavg: $(cat /proc/loadavg)" >&2; fi',
        f"REMOTE_DIR={dir_expr}",
        f"LOCK_FILE={lock_expr}",
        f"TARGET_DIR={target_expr}",
        'export CARGO_TARGET_DIR="$TARGET_DIR"',
        'mkdir -p "$(dirname "$REMOTE_DIR")" "$TARGET_DIR"',
        'exec 9>"$LOCK_FILE"',
        "flock 9",
        'if [ ! -d "$REMOTE_DIR/.git" ]; then',
        f'  git clone {q_repo} "$REMOTE_DIR"',
        "fi",
        'cd "$REMOTE_DIR"',
    ]

    if not wip:
        lines.extend(
            [
                f"git fetch origin {q_branch}",
                f"git checkout --force --detach {q_sha}",
                "git clean -fd",
            ]
        )

    # Clear previous Criterion output while keeping $TARGET_DIR/release for incremental builds.
    lines.append('rm -rf "$TARGET_DIR/criterion"')

    prefix = f"taskset -c {shlex.quote(cores)} " if cores else ""
    for bench in benches:
        cmd = f"{prefix}cargo bench -p oxyroot --all-features --bench {shlex.quote(bench)}"
        if bench_filter:
            cmd += f" -- {shlex.quote(bench_filter)}"
        lines.append(cmd)

    record_cmd = (
        f'python3 scripts/bench_track.py record --host {q_host} '
        f'--criterion-dir "$TARGET_DIR/criterion" --history-dir "$TMP_HIST"'
    )
    if label:
        record_cmd += f" --label {shlex.quote(label)}"

    lines.extend(
        [
            'TMP_HIST="$(mktemp -d)"',
            'trap \'rm -rf "$TMP_HIST"\' EXIT',
            record_cmd,
            f"echo {shlex.quote(JSONL_BEGIN)}",
            f'cat "$TMP_HIST/{host}.jsonl"',
            f"echo {shlex.quote(JSONL_END)}",
        ]
    )
    return "\n".join(lines) + "\n"


def build_remote_ensure_clone_script(*, remote_dir: str, repo_url: str) -> str:
    """Build a short bash script ensuring the remote clone exists before rsync."""
    dir_expr = _remote_dir_expr(remote_dir)
    q_repo = shlex.quote(repo_url)
    return "\n".join(
        [
            "set -euo pipefail",
            f"REMOTE_DIR={dir_expr}",
            'mkdir -p "$(dirname "$REMOTE_DIR")"',
            'if [ ! -d "$REMOTE_DIR/.git" ]; then',
            f'  git clone {q_repo} "$REMOTE_DIR"',
            "fi",
            "",
        ]
    )


def build_rsync_command(*, ssh_target: str, remote_dir: str) -> list[str]:
    """Build the rsync command syncing local worktree to the remote host."""
    dest_dir = remote_dir.rstrip("/") + "/"
    return [
        "rsync",
        "-az",
        "--delete",
        "--exclude",
        ".git/",
        "--exclude",
        "/target",
        "--exclude",
        ".env",
        "--exclude",
        ".vscode/",
        "--exclude",
        ".DS_Store",
        "--exclude",
        "__pycache__/",
        "./",
        f"{ssh_target}:{dest_dir}",
    ]


def extract_jsonl_entry(output: str) -> dict[str, Any]:
    """Extract and parse the single JSONL snapshot between sentinel markers."""
    lines = output.splitlines()
    try:
        start = lines.index(JSONL_BEGIN)
        end = lines.index(JSONL_END, start + 1)
    except ValueError as exc:
        raise SystemExit(
            f"error: could not find benchmark JSONL markers in remote output:\n{output[-1000:]}"
        ) from exc

    payload_lines = [line for line in lines[start + 1 : end] if line.strip()]
    if len(payload_lines) != 1:
        raise SystemExit(
            f"error: expected 1 JSONL entry from remote host, got {len(payload_lines)}"
        )

    try:
        entry = json.loads(payload_lines[0])
    except ValueError as exc:
        raise SystemExit(f"error: invalid JSONL returned from remote host: {exc}") from exc
    if not isinstance(entry, dict):
        raise SystemExit("error: expected a JSON object entry from remote host")
    return entry


def normalize_entry(
    entry: dict[str, Any],
    *,
    local_sha: str,
    local_branch: str,
    local_dirty: bool,
    wip: bool,
    host: str,
) -> dict[str, Any]:
    """Restore local git metadata on the snapshot recorded remotely."""
    normalized = dict(entry)
    normalized["host"] = host
    normalized["commit"] = local_sha
    normalized["branch"] = local_branch
    normalized["dirty"] = bool(local_dirty or wip)
    return normalized


def aggregate_entries(entries: list[dict[str, Any]]) -> dict[str, Any]:
    """Aggregate multiple snapshots by taking the median of each metric."""
    if not entries:
        raise SystemExit("error: cannot aggregate an empty list of benchmark entries")
    if len(entries) == 1:
        return dict(entries[0])

    base = dict(entries[-1])
    keys: set[str] = set()
    for entry in entries:
        keys.update((entry.get("results") or {}).keys())

    merged: dict[str, dict[str, Any]] = {}
    for key in sorted(keys):
        samples = [
            entry["results"][key]
            for entry in entries
            if isinstance(entry.get("results"), dict) and key in entry["results"]
        ]
        if not samples:
            continue
        first = dict(samples[-1])
        for field in ("median_ns", "ci_low_ns", "ci_high_ns", "mean_ns"):
            vals = [float(s[field]) for s in samples if field in s]
            if vals:
                first[field] = float(statistics.median(vals))
        merged[key] = first

    base["results"] = merged
    return base


def should_record(args: argparse.Namespace) -> bool:
    """Decide whether the returned snapshot should be appended to history."""
    if args.no_record:
        return False
    if args.record:
        return True
    # Default: record only clean, unfiltered, non-compare runs.
    if args.wip or args.filter or args.compare:
        return False
    return True


def append_entry(history_file: Path, entry: dict[str, Any]) -> None:
    history_file.parent.mkdir(parents=True, exist_ok=True)
    with history_file.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry, ensure_ascii=False) + "\n")


def render_report(
    *,
    history_entries: list[dict[str, Any]],
    head_entry: dict[str, Any],
    base_selector: str | None,
    threshold: float,
    host: str,
) -> str:
    """Render a Markdown baseline or comparison report via ``bench_track``."""
    head_results = head_entry.get("results") or {}
    if not head_results:
        return "error: head entry holds no benchmark results"

    if not history_entries:
        return bench_track._report_text(  # noqa: SLF001
            bench_track.render_single_run_table(head_results),
            f"# Benchmark baseline ({host})",
            head_entry,
            None,
            threshold,
        )

    selector = base_selector or "-1"
    base_entry = bench_track.resolve_selector(history_entries, selector)
    base_results = base_entry.get("results") or {}
    return bench_track._report_text(  # noqa: SLF001
        bench_track.render_comparison_table(base_results, head_results, threshold),
        f"# Benchmark comparison ({host})",
        base_entry,
        head_entry,
        threshold,
    )


def _find_env_file_arg(argv: list[str]) -> Path:
    for idx, arg in enumerate(argv):
        if arg == "--env-file" and idx + 1 < len(argv):
            return Path(argv[idx + 1])
        if arg.startswith("--env-file="):
            return Path(arg.split("=", 1)[1])
    return Path(DEFAULT_ENV_FILE)


def build_parser(dotenv: dict[str, str] | None = None) -> argparse.ArgumentParser:
    cfg = dotenv or {}
    parser = argparse.ArgumentParser(
        prog="bench_remote.py",
        description=(
            "Run oxyroot Criterion benchmarks remotely over SSH. "
            "Configure defaults in `.env` (see `.env.example`)."
        ),
    )
    parser.add_argument(
        "--env-file",
        default=DEFAULT_ENV_FILE,
        help=f"path to .env configuration file (default: {DEFAULT_ENV_FILE})",
    )
    parser.add_argument(
        "--ssh-target",
        default=_env_or_dotenv("OXYROOT_BENCH_SSH", cfg),
        help="SSH destination (env/dotenv: OXYROOT_BENCH_SSH)",
    )
    parser.add_argument(
        "--remote-dir",
        default=_env_or_dotenv("OXYROOT_BENCH_DIR", cfg, DEFAULT_REMOTE_DIR),
        help=f"isolated remote clone directory (env/dotenv: OXYROOT_BENCH_DIR, default: {DEFAULT_REMOTE_DIR})",
    )
    parser.add_argument(
        "--git-remote",
        default=_env_or_dotenv("OXYROOT_BENCH_GIT_REMOTE", cfg, DEFAULT_GIT_REMOTE),
        help=f"local git remote to push {DEFAULT_BENCH_REF} (env/dotenv: OXYROOT_BENCH_GIT_REMOTE, default: {DEFAULT_GIT_REMOTE})",
    )
    parser.add_argument(
        "--repo-url",
        default=_env_or_dotenv("OXYROOT_BENCH_REPO_URL", cfg),
        help="clone URL used on the remote host (env/dotenv: OXYROOT_BENCH_REPO_URL, default: inferred from git remote)",
    )
    parser.add_argument(
        "--bench-ref",
        default=DEFAULT_BENCH_REF,
        help=f"dedicated remote git ref for clean bench runs (default: {DEFAULT_BENCH_REF})",
    )
    parser.add_argument(
        "--cores",
        default=_env_or_dotenv("OXYROOT_BENCH_CORES", cfg),
        help="optional CPU list passed to taskset -c (env/dotenv: OXYROOT_BENCH_CORES)",
    )
    parser.add_argument(
        "--host",
        default=_env_or_dotenv("OXYROOT_BENCH_HOST", cfg),
        help="host label recorded in history JSONL (env/dotenv: OXYROOT_BENCH_HOST, default: inferred from SSH target)",
    )
    parser.add_argument(
        "--history-dir",
        default=DEFAULT_HISTORY_DIR,
        help=f"local directory holding <host>.jsonl (default: {DEFAULT_HISTORY_DIR})",
    )
    parser.add_argument(
        "--benches",
        default=",".join(DEFAULT_BENCHES),
        help="comma-separated Criterion bench targets (default: read,write)",
    )
    parser.add_argument(
        "--filter",
        default=None,
        help="optional Criterion filter pattern forwarded after '--'",
    )
    parser.add_argument("--label", default=None, help="optional label for the run")
    parser.add_argument(
        "--wip",
        action="store_true",
        help="rsync local uncommitted tree instead of pushing (does not record by default)",
    )
    record_group = parser.add_mutually_exclusive_group()
    record_group.add_argument(
        "--record",
        action="store_true",
        help="force appending the snapshot to benches/history/<host>.jsonl",
    )
    record_group.add_argument(
        "--no-record",
        action="store_true",
        help="never append the snapshot to benches/history/<host>.jsonl",
    )
    parser.add_argument(
        "--commit",
        action="store_true",
        help="stage and commit benches/history/<host>.jsonl after recording",
    )
    parser.add_argument(
        "--base",
        default=None,
        help="base selector from history JSONL for comparison report (default: -1)",
    )
    parser.add_argument(
        "--compare",
        default=None,
        metavar="BASE_REF",
        help="run A/B comparison on the remote host against BASE_REF in the same SSH window",
    )
    parser.add_argument(
        "--rounds",
        type=int,
        default=1,
        help="number of alternating A/B rounds when using --compare (default: 1)",
    )
    parser.add_argument(
        "--threshold",
        type=float,
        default=bench_track.DEFAULT_THRESHOLD,
        help=f"percent threshold for markers (default: {bench_track.DEFAULT_THRESHOLD})",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="print the commands that would be executed without running them",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    dotenv = load_dotenv(_find_env_file_arg(raw_argv))
    parser = build_parser(dotenv)
    args = parser.parse_args(raw_argv)

    if not args.ssh_target:
        raise SystemExit(
            "error: remote SSH target is not configured.\n"
            "hint: copy `.env.example` to `.env` and set OXYROOT_BENCH_SSH, "
            "or pass --ssh-target user@host."
        )

    host = args.host or derive_host_from_ssh(args.ssh_target)
    benches = _parse_benches(args.benches)
    if args.rounds < 1:
        raise SystemExit("error: --rounds must be >= 1")
    local_sha, local_branch, local_dirty = _local_git_state()

    if not args.wip and local_dirty and not args.dry_run:
        raise SystemExit(
            "error: local git worktree has uncommitted changes.\n"
            "hint: commit your changes for a clean benchmark run, or pass --wip "
            f"to rsync the current tree without modifying {host}.jsonl."
        )

    git_remote = None if (args.wip and not args.compare) else _detect_git_remote(args.git_remote)
    repo_url = args.repo_url
    if not repo_url:
        remote_for_url = git_remote or _detect_git_remote(args.git_remote)
        repo_url = _run_capture(["git", "remote", "get-url", remote_for_url])

    cores_label = f"taskset -c {args.cores}" if args.cores else "no CPU pinning"

    # A/B compare mode runs base and head back-to-back on the remote host.
    if args.compare:
        if args.commit:
            raise SystemExit("error: --commit cannot be combined with --compare.")
        assert git_remote is not None
        base_sha = _run_capture(["git", "rev-parse", "--short=12", args.compare])
        base_script = build_remote_bench_script(
            remote_dir=args.remote_dir,
            repo_url=repo_url,
            bench_ref=DEFAULT_BENCH_BASE_REF,
            commit_sha=base_sha,
            cores=args.cores,
            benches=benches,
            bench_filter=args.filter,
            host=host,
            label=f"ab-base-{args.compare}",
            wip=False,
        )
        head_script = build_remote_bench_script(
            remote_dir=args.remote_dir,
            repo_url=repo_url,
            bench_ref=args.bench_ref,
            commit_sha=local_sha,
            cores=args.cores,
            benches=benches,
            bench_filter=args.filter,
            host=host,
            label=args.label or "ab-head",
            wip=args.wip,
        )
        if args.dry_run:
            print(
                f"# mode: compare A/B ({args.compare}@{base_sha} vs HEAD@{local_sha}, "
                f"host={host}, wip={args.wip}, rounds={args.rounds}, {cores_label})"
            )
            print(f"git push -f {git_remote} {args.compare}:{DEFAULT_BENCH_BASE_REF}")
            if not args.wip:
                print(f"git push -f {git_remote} HEAD:{args.bench_ref}")
            for r in range(1, args.rounds + 1):
                print(f"# round {r}/{args.rounds}: base ({args.compare}@{base_sha})")
                print(f"ssh {args.ssh_target} bash -s  # base script")
                print(f"# round {r}/{args.rounds}: head ({'wip rsync' if args.wip else local_sha})")
                if args.wip:
                    print(
                        " ".join(
                            shlex.quote(c)
                            for c in build_rsync_command(
                                ssh_target=args.ssh_target, remote_dir=args.remote_dir
                            )
                        )
                    )
                print(f"ssh {args.ssh_target} bash -s  # head script")
            print("# base remote script:")
            print(base_script, end="")
            print("# head remote script:")
            print(head_script, end="")
            return 0

        print(
            f"==> Pushing {args.compare} ({base_sha}) to {git_remote} {DEFAULT_BENCH_BASE_REF} ...",
            file=sys.stderr,
        )
        subprocess.run(
            ["git", "push", "-f", git_remote, f"{args.compare}:{DEFAULT_BENCH_BASE_REF}"],
            check=True,
        )
        if not args.wip:
            print(
                f"==> Pushing HEAD ({local_sha}) to {git_remote} {args.bench_ref} ...",
                file=sys.stderr,
            )
            subprocess.run(
                ["git", "push", "-f", git_remote, f"HEAD:{args.bench_ref}"],
                check=True,
            )

        base_entries: list[dict[str, Any]] = []
        head_entries: list[dict[str, Any]] = []
        for round_idx in range(1, args.rounds + 1):
            print(
                f"==> [round {round_idx}/{args.rounds}] Running base ({args.compare}@{base_sha}) ...",
                file=sys.stderr,
            )
            proc = subprocess.run(
                ["ssh", args.ssh_target, "bash", "-s"],
                input=base_script,
                text=True,
                capture_output=True,
            )
            if proc.stderr:
                sys.stderr.write(proc.stderr)
            if proc.returncode != 0:
                if proc.stdout:
                    sys.stdout.write(proc.stdout)
                raise SystemExit(proc.returncode)
            raw_base = extract_jsonl_entry(proc.stdout)
            base_entries.append(
                normalize_entry(
                    raw_base,
                    local_sha=base_sha,
                    local_branch=args.compare,
                    local_dirty=False,
                    wip=False,
                    host=host,
                )
            )

            print(
                f"==> [round {round_idx}/{args.rounds}] Running head ({'wip' if args.wip else local_sha}) ...",
                file=sys.stderr,
            )
            if args.wip:
                rsync_cmd = build_rsync_command(
                    ssh_target=args.ssh_target, remote_dir=args.remote_dir
                )
                subprocess.run(rsync_cmd, check=True)
            proc = subprocess.run(
                ["ssh", args.ssh_target, "bash", "-s"],
                input=head_script,
                text=True,
                capture_output=True,
            )
            if proc.stderr:
                sys.stderr.write(proc.stderr)
            if proc.returncode != 0:
                if proc.stdout:
                    sys.stdout.write(proc.stdout)
                raise SystemExit(proc.returncode)
            raw_head = extract_jsonl_entry(proc.stdout)
            head_entries.append(
                normalize_entry(
                    raw_head,
                    local_sha=local_sha,
                    local_branch=local_branch,
                    local_dirty=local_dirty,
                    wip=args.wip,
                    host=host,
                )
            )

        agg_base = aggregate_entries(base_entries)
        agg_head = aggregate_entries(head_entries)
        print()
        print(
            bench_track._report_text(  # noqa: SLF001
                bench_track.render_comparison_table(
                    agg_base.get("results") or {},
                    agg_head.get("results") or {},
                    args.threshold,
                ),
                f"# Benchmark A/B comparison on {host} ({args.rounds} round(s), median)",
                agg_base,
                agg_head,
                args.threshold,
            )
        )
        return 0

    remote_script = build_remote_bench_script(
        remote_dir=args.remote_dir,
        repo_url=repo_url,
        bench_ref=args.bench_ref,
        commit_sha=local_sha,
        cores=args.cores,
        benches=benches,
        bench_filter=args.filter,
        host=host,
        label=args.label,
        wip=args.wip,
    )
    record_enabled = should_record(args)
    if args.commit and not record_enabled:
        raise SystemExit(
            "error: --commit requires recording a snapshot "
            "(cannot combine with --no-record, --wip, or --filter without --record)."
        )

    if args.dry_run:
        print(f"# mode: {'wip (rsync)' if args.wip else f'clean (git {git_remote})'}")
        print(f"# host: {host} ({args.ssh_target}, {cores_label})")
        print(f"# local HEAD: {local_sha} ({local_branch}, dirty={local_dirty})")
        print(f"# record to history: {record_enabled}")
        print(f"# commit history: {args.commit}")
        if args.wip:
            print("# step 1: ensure remote clone exists")
            print(f"ssh {args.ssh_target} bash -s  # clone if missing")
            print("# step 2: rsync local worktree")
            print(
                " ".join(
                    shlex.quote(c)
                    for c in build_rsync_command(
                        ssh_target=args.ssh_target, remote_dir=args.remote_dir
                    )
                )
            )
        else:
            print("# step 1: push HEAD to dedicated bench branch")
            print(f"git push -f {git_remote} HEAD:{args.bench_ref}")
        print(f"# remote script on {args.ssh_target}:")
        print(remote_script, end="")
        return 0

    if args.wip:
        ensure_script = build_remote_ensure_clone_script(
            remote_dir=args.remote_dir, repo_url=repo_url
        )
        print(f"==> Ensuring remote clone on {args.ssh_target} ...", file=sys.stderr)
        subprocess.run(
            ["ssh", args.ssh_target, "bash", "-s"],
            input=ensure_script,
            text=True,
            check=True,
        )
        rsync_cmd = build_rsync_command(
            ssh_target=args.ssh_target, remote_dir=args.remote_dir
        )
        print(
            f"==> Syncing local worktree to {args.ssh_target}:{args.remote_dir} ...",
            file=sys.stderr,
        )
        subprocess.run(rsync_cmd, check=True)
    else:
        assert git_remote is not None
        print(
            f"==> Pushing {local_sha} to {git_remote} {args.bench_ref} ...",
            file=sys.stderr,
        )
        subprocess.run(
            ["git", "push", "-f", git_remote, f"HEAD:{args.bench_ref}"],
            check=True,
        )

    print(
        f"==> Running benches ({','.join(benches)}) on {args.ssh_target} ({cores_label}) ...",
        file=sys.stderr,
    )
    proc = subprocess.run(
        ["ssh", args.ssh_target, "bash", "-s"],
        input=remote_script,
        text=True,
        capture_output=True,
    )
    if proc.stderr:
        sys.stderr.write(proc.stderr)
    if proc.returncode != 0:
        if proc.stdout:
            sys.stdout.write(proc.stdout)
        raise SystemExit(proc.returncode)

    raw_entry = extract_jsonl_entry(proc.stdout)
    entry = normalize_entry(
        raw_entry,
        local_sha=local_sha,
        local_branch=local_branch,
        local_dirty=local_dirty,
        wip=args.wip,
        host=host,
    )

    history_file = bench_track.history_path(Path(args.history_dir), host)
    previous_entries = (
        bench_track.load_entries(history_file) if history_file.is_file() else []
    )

    if record_enabled:
        append_entry(history_file, entry)
        print(f"==> Recorded snapshot into {history_file}", file=sys.stderr)
    else:
        print(
            f"==> Snapshot NOT recorded into {history_file} "
            f"(pass --record to force saving)",
            file=sys.stderr,
        )

    print()
    print(
        render_report(
            history_entries=previous_entries,
            head_entry=entry,
            base_selector=args.base,
            threshold=args.threshold,
            host=host,
        )
    )

    if args.commit:
        tag = args.label or local_sha[:7]
        commit_msg = f"chore(bench): record {tag} baseline"
        subprocess.run(["git", "add", "--", str(history_file)], check=True)
        subprocess.run(["git", "commit", "-m", commit_msg], check=True)
        committed_sha = _run_capture(["git", "rev-parse", "--short=7", "HEAD"])
        print(
            f"==> Committed {history_file} ({committed_sha}: {commit_msg})",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
