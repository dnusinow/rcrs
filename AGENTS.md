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
