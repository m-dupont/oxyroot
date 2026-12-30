---
trigger: model_decision
description: Apply when creating git commits, staging changes, or writing commit messages.
---

# Commit

1. **Inspect before staging**
   - Run `git status`, `git diff`, and `git diff --cached` (never rely on memory).
   - For any change touching Rust files, run `cargo fmt --all -- --check` before staging (run `cargo fmt --all` first if it reports diffs) so CI lint never fails on formatting.
   - Never stage changes you did not make or do not understand, unrelated edits, generated files, or sensitive data (e.g. `.env`).

2. **Separate logical changes**
   - Group related changes into separate commits when safe and practical.
   - Update `AGENTS.md` last and commit it separately.

3. **Message format (Conventional Commits)**
   - `<type>(<scope>): <imperative summary>` (`feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`, `chore`, `style`).
   - Add `<scope>` only when it clarifies the affected component; keep the summary concise (≤ 50 chars) and imperative.
   - Describe *what* changed and *why*; avoid vague summaries (`update`, `fix stuff`, `WIP`) and details not visible in the staged diff.
   - Wrap an optional body at ~72 chars; use `!` + `BREAKING CHANGE:` only for genuine breaking changes.

4. **Commit & report**
   - Review the staged diff before each commit; never bypass failing hooks or checks without justification.
   - Report the commits created (with messages) and explicitly list any uncommitted changes or unresolved issues.
