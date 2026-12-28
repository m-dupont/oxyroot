set dotenv-load

publish:
    git push gitlab master --tags
    git push github master --tags
    cargo publish --allow-dirty -p oxyroot
    cargo publish --allow-dirty -p oxyroot_derive
    cargo publish --allow-dirty -p oxyroot-dump
    cargo publish --allow-dirty -p oxyroot-ls

# Run official clean benchmark on the remote host configured in .env
bench-remote label="":
    python3 scripts/bench_remote.py {{ if label != "" { "--label " + label } else { "" } }}

# Run official remote benchmark, print comparison vs last snapshot, and commit history JSONL
bench-record label="":
    python3 scripts/bench_remote.py --commit {{ if label != "" { "--label " + label } else { "" } }}

# Run WIP benchmark on the remote host via rsync (does not record history by default)
bench-wip filter="":
    python3 scripts/bench_remote.py --wip {{ if filter != "" { "--filter " + filter } else { "" } }}

# Alternating A/B comparison on the remote host in the same SSH session window
bench-ab base="master" filter="" rounds="2":
    python3 scripts/bench_remote.py --compare {{base}} --rounds {{rounds}} {{ if filter != "" { "--filter " + filter } else { "" } }}

# Fast local benchmark iteration (no JSONL written)
bench-quick filter="":
    cargo bench -p oxyroot --all-features -- --warm-up-time 0.2 --measurement-time 0.5 --sample-size 10 {{filter}}

# Full local Criterion run (no JSONL written)
bench-local filter="":
    cargo bench -p oxyroot --all-features -- {{filter}}

# List recorded benchmark snapshots (uses OXYROOT_BENCH_HOST from .env if set)
bench-list:
    python3 scripts/bench_track.py list {{ if env("OXYROOT_BENCH_HOST", "") != "" { "--host " + env("OXYROOT_BENCH_HOST", "") } else { "" } }}

# Compare two recorded benchmark snapshots (default: previous vs latest)
bench-report base="-2" head="-1":
    python3 scripts/bench_track.py report {{ if env("OXYROOT_BENCH_HOST", "") != "" { "--host " + env("OXYROOT_BENCH_HOST", "") } else { "" } }} --base {{base}} --head {{head}}

# Compare oxyroot vs ROOT vs uproot vs groot on the remote host configured in .env
bench-compare warmup="1" runs="7":
    python3 benches/compare/run.py --remote --warmup {{warmup}} --runs {{runs}}

# Run cross-engine comparison, print table + delta vs last snapshot, and commit history JSONL
bench-compare-record label="" warmup="1" runs="7":
    python3 benches/compare/run.py --remote --commit --warmup {{warmup}} --runs {{runs}} {{ if label != "" { "--label " + label } else { "" } }}
