# Contributing to rcrs

`rcrs` is a Rust implementation of the Plan 9 `rc` shell with structured values, programmable interactive menus/themes, source analysis/LSP, and dual classic compatibility modes.

## Architecture & Module Map

- **Library (`src/lib.rs`)** — reusable, host-independent core:
  - `src/core/`: byte lexer/parser/AST (`syntax.rs`), evaluator (`eval.rs`, `eval/structured.rs`, `eval/directories.rs`), source formatter (`source_format.rs`), environment wire format (`environment.rs`), and process helpers (`process.rs`).
  - `src/data/`: structured value model (`Value`), exact decimals, operations (`operations.rs`), and JSON/TOML/YAML/rcrs adapters.
  - `src/jobs.rs`, `src/unix.rs`: process groups, foreground terminal handoff, self-pipe signal/interrupt coordination, and Unix FD/fork primitives.
  - `src/editor/`, `src/completion/`, `src/themes/`, `src/history.rs`, `src/analysis.rs`, `src/help_catalog.rs`, `src/actions.rs`.
  - Module dependencies inside the library form a strict DAG enforced by `tests/module_graph.rs`.
- **Binary (`src/main.rs`)** — CLI composition root:
  - `src/session/`: interactive session, host command registration, preference controller/schema (`preferences/`), prompt/menu/completion workers, and terminal integration.
  - `src/config.rs`, `src/help.rs`, `src/lsp/`, `src/formatter_cli.rs`, `src/tutorial/`.
- **Specs & Docs**:
  - `docs/spec.md` and `docs/specs/`: normative language, runtime, and feature specs.
  - `explainer/`: Astro/Starlight internals guide and WASM parser lab (`explainer/lab/`).
  - `plugins/rcrs/skills/writing-rcrs/`: skill for authoring `.rc` scripts (separate from Rust interpreter work).

## Core Invariants

1. **Four mode combinations:** Native (`--structured-data`, default) vs. Classic (`--rc-compat` / `RCRS_COMPAT=1`), crossed with `plan9port` (default) vs. `rakitzis` (`--dialect=rakitzis`). Syntax and evaluator changes should be verified across all applicable combinations.
2. **Single-threaded evaluation process:** Subshells, pipelines, command substitutions, and interactive workers continue evaluator code after `fork()`. Do not spawn background threads in the evaluating CLI process (the LSP reader thread runs only in the separate `--lsp` mode).
3. **Contract sync:**
   - Every data operation in `src/data/operations.rs` must have an explicit signature in `src/help_catalog.rs`.
   - Every static preference in `src/session/preferences/schema.rs` must have a matching setting entry in `src/help_catalog/topics.rs`.
   - Keep `examples/rcrc` defaults aligned with runtime defaults (verified by `help_catalog::tests`).
4. **Isolated test fixtures:** Never run or mutate the user's real `~/.config/rcrs/rc` or history. In integration tests that spawn `CARGO_BIN_EXE_rcrs`, use `tests/common::rcrs_command()` so inherited `RCRS_*` / `rcrs#child*` variables from a live `rcrs` shell do not pollute fixtures.

## Common Change Paths

| Change | Primary files | Focused verification |
| --- | --- | --- |
| Structured data operation | `src/data/operations.rs`, `src/core/eval/structured.rs`, `src/help_catalog.rs`, `docs/specs/data-operations.md` | `cargo test --locked --test data_runtime --test structured_cli --test help` |
| Bundled CLI completion | `src/completion/catalog/*.rc`, `src/completion/catalog.rs`, `src/completion/catalog/README.md` | `cargo test --locked --test completion_catalog -- --test-threads=1` |
| Live preference | `src/session/preferences/schema.rs`, `src/session/preferences/mod.rs`, `src/editor/preferences/`, `src/help_catalog/topics.rs` | `cargo test --locked --bin rcrs preferences` and targeted PTY tests in `tests/editor.rs` |
| Syntax, formatting, or submission | `src/core/syntax.rs`, `src/core/source_format.rs`, `src/analysis.rs`, `src/editor/actions.rs` | `cargo test --locked --test core_language --test source_formatter --test analysis --test property_boundaries` |

## Verification Commands

```sh
# Formatting & strict library/binary lints
cargo fmt --check
cargo clippy --locked --lib --bins -- -D warnings

# Full test suite (serial recommended for PTY timing stability)
cargo test --locked -- --test-threads=1

# Pure boundary property tests (quoting, parser/analysis spans, data round-trips, formatter)
cargo test --locked --test property_boundaries

# Upstream Rakitzis compatibility suite
tests/run-rakitzis.sh target/debug/rcrs

# Release archive & installed smoke check
cargo build --locked --release
scripts/release/package.sh target/release/rcrs "$(rustc -vV | sed -n 's/^host: //p')" /tmp/rcrs-out
python3 scripts/release/smoke.py /tmp/rcrs-out/*.tar.gz
```

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:6ffdf896 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for durable project facts — not per-tool memory files, which fragment across accounts; keep per-operator preferences in your harness's own memory

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   bd dolt push
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->

<!-- BEGIN BEADS CODEX SETUP: generated by bd setup codex -->
## Beads Issue Tracker

Use Beads (`bd`) for durable task tracking in repositories that include it. Use the `beads` skill at `.agents/skills/beads/SKILL.md` (project install) or `~/.agents/skills/beads/SKILL.md` (global install) for Beads workflow guidance, then use the `bd` CLI for issue operations.

### Quick Reference

```bash
bd ready                # Find available work
bd show <id>            # View issue details
bd update <id> --claim  # Claim work
bd close <id>           # Complete work
bd prime                # Refresh Beads context
```

### Rules

- Use `bd` for all task tracking; do not create markdown TODO lists.
- Run `bd prime` when Beads context is missing or stale. Codex 0.129.0+ can load Beads context automatically through native hooks; use `/hooks` to inspect or toggle them.
- Keep durable project facts in Beads via `bd remember` rather than in per-tool memory files, which fragment across accounts; per-operator preferences belong in your harness's own memory.

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md for details and anti-patterns.
<!-- END BEADS CODEX SETUP -->
