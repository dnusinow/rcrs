# Retire Double-Backquote Command Substitution in Native `rcrs`

**December 26, 2026 · Both native dialects (`plan9port` and `rakitzis`)**

Supersedes the double-backquote syntax portion of
[2026-12-12-command-substitution-design.md](2026-12-12-command-substitution-design.md).
Checked substitution failures, `$bqstatus`, `set -o rc-substitution`, the six
predefined separator constants, and native NUL validation remain unchanged.

## Intent and the Why

In real-world native `rcrs` scripts (such as `examples/apkg/` and
`examples/menus/`), Rakitzis-style double-backquote substitution (` ``SEP{cmd} `)
creates dense, hard-to-read punctuation clusters—especially for unsplit capture
(`_abs=``''{...}`) and punctuation separators (` ``:{...} `). Even experienced
`rcrs` readers have to pause to parse `=``''{`.

Classic `rc` already has a completely clear, orthogonal mechanism that composes
with normal variable scoping:

```rc
ifs='' {
    _abs=`{cd $_scand && pwd -P}
}

ifs=$nl {
    lines=`{git log --oneline}
}

ifs=$nul {
    files=(`{git ls-files -z})
}
```

Historically, the main reason Rakitzis added ` ``SEP{...} ` was to prevent an
outer `ifs` binding from bleeding into another shell function invoked inside the
backquote body. In native `rcrs`, shell functions communicate via `yield` and
`{fn ...}` (without touching stdout or `$ifs`), so backquote captures almost
exclusively wrap external Unix tools (`git`, `pwd`, `find`, `awk`, `fzf`) that
ignore `$ifs`. Retiring ` ``SEP{...} ` from native mode shrinks the grammar,
eliminates special-case disambiguation against `{{...}}` structured collections,
and relies on one scoping construct readers already know.

## Goals, Non-Goals, and Anti-Goals

### Goals

- Remove ` ``SEP{...} ` (`Op::SplitSubstitute`) from native `rcrs` mode in both
  dialects (`plan9port` and `rakitzis`), emitting a clear parse diagnostic that
  points callers to scoped `ifs=... { ... }` blocks.
- Preserve every semantic guarantee introduced by the December 12 command
  substitution design:
  - Checked substitution failures by default (`$bqstatus`, `set -o rc-substitution`).
  - All six read-only predefined separator constants (`$space`, `$tab`, `$nl`,
    `$cr`, `$nul`, `$defaultifs`).
  - Native NUL rejection when `$ifs` does not contain NUL, and NUL splitting
    when `$ifs` contains `$nul` (including omitting NUL-bearing bindings from
    child environments).
  - Unsplit single-word capture when `$ifs` is empty (`ifs=''` or `ifs=()`).
- Keep ` ``SEP{...} ` working unchanged in classic `--rc-compat` mode (so the
  unmodified Rakitzis trip suite and classic compatibility fixtures continue to
  pass).
- Migrate bundled examples, help topics, tutorial lessons, documentation,
  skills, and native tests to scoped `ifs=... { ... }` blocks.

### Non-Goals

- No new capture syntax (` `ifs=...{...} `, ` `raw{...} `, ` `lines{...} `) or
  new stdlib capture/chomp builtins (`:slurp`, `:lines`, `:chomp`) in this
  change. Those remain open for a separate future design if needed.
- No changes to `--rc-compat` syntax or classic `rc` semantics.
- No changes to single-backquote `` `{cmd} `` execution, `$bqstatus`,
  `set -o rc-substitution`, or `ifs` scoping semantics.

### Anti-Goals

- **Opaque syntax errors:** Rejecting ` `` ` in native mode with a generic
  `"expected word"` error would frustrate users migrating existing native
  scripts; the diagnostic must explicitly suggest `ifs=... { ... }`.
- **Silent scope leaks in migrated examples:** Migrating `x=``$nl{cmd}` to
  `ifs=$nl x=` + `` `{cmd} `` (without `{ ... }`) permanently mutates `$ifs` in
  `rc`; every migrated example must use a scoped block `ifs=$nl { x=` +
  `` `{cmd} `` `}`.

## Approaches

Three alternatives were considered before choosing removal:

1. **Remove ` ``SEP{...} ` from native mode; use scoped `ifs=... { ... }`
   blocks (Chosen).** *Trade-off:* Adds a small `{ ... }` wrapper around custom
   captures (and dynamically scopes `ifs` for any inner shell function inside the
   block). *Why chosen:* Simplifies the language rather than adding syntax, is
   immediately readable without memorizing a shorthand, and removes the
   `split_separators` parser interaction with `{{...}}` collections.
2. **Replace ` `` ` with explicit single-backquote modifiers (` `ifs=''{...} `
   or ` `raw{...} ` / ` `lines{...} ` / ` `nul{...} `).** *Trade-off:* Shorter
   inline in `for` loops, but introduces new grammar forms and keywords to learn
   and maintain in the parser, formatter, and editor grammars.
3. **Replace backquote overrides with byte-pipe structured readers (`{cmd |
   :slurp --chomp}`, `{cmd | :lines}`).** *Trade-off:* Composes with `|>` and
   handles trailing-newline stripping, but is heavier in ordinary `rc` word
   positions and orthogonal to simplifying backquote syntax (can still be added
   later independently).

## Design

### 1. Lexer, Parser, and Formatter (`src/core/syntax.rs`, `src/core/format.rs`, `src/core/source_format/`)

- Keep `Op::SplitSubstitute` in the lexer and `WordKind::Substitute(Option<Box<Word>>, Box<Command>)`
  in the AST for `--rc-compat` mode.
- In `src/core/syntax.rs`, reject `Op::SplitSubstitute` whenever
  `self.structured_data` is `true` (native mode, both dialects) with a dedicated
  syntax error pointing directly to the replacement idiom, e.g.:
  `"double backquotes are only supported in --rc-compat; bind ifs in a scoped block such as ifs=$nl { ... }"`
- *Call (builder-verified):* Remove the native-mode `split_separators`
  bookkeeping used solely to disambiguate ` ``SEP{...} ` bodies from `{{...}}`
  structured collections (`src/core/syntax.rs:208-310, 2316-2320`), since
  `Op::SplitSubstitute` and `{{...}}` collections never coexist once double
  backquotes are classic-only.
- Keep `WordKind::Substitute(Some(sep), body)` formatting/verification intact
  for `--rc-compat` mode.

### 2. Evaluator and Diagnostics (`src/core/eval.rs`)

- In `WordKind::Substitute(separator, body)` (`src/core/eval.rs:1843-1895`):
  - Remove the now-unreachable `Some(word) if self.structured_data()` separator
    branch (or guard defensively if AST nodes are constructed programmatically).
  - Keep `None => self.lookup(b"ifs").unwrap_or_default().concat()` and all
    existing native empty-separator, checked-status, `$bqstatus`, and NUL
    splitting/rejection rules.
  - Update the native NUL diagnostic (`src/core/eval.rs:1872`) from:
    `"NUL in substitution output: select the NUL separator with ``$nul{...}"`
    to:
    `"NUL in substitution output: bind ifs=$nul in a scoped block such as ifs=$nul { ... }"`
- Confirm that `ifs=$nul { ... }` continues to omit NUL-bearing `ifs` from child
  process environments while splitting the captured stdout on NUL bytes.

### 3. Nested Capture Semantics Note

When a single command needs two different separators simultaneously (rare in
native `rcrs`), callers bind one capture inside its own scoped block first:

```rc
ifs=$nl {
    inner=`{first-tool}
}
ifs=$nul {
    outer=`{second-tool $inner}
}
```

If a shell function invoked inside `ifs=$nl { ... }` needs default splitting for
its own internal backquote, it binds `ifs=$defaultifs { ... }` locally (or,
idiomatically in native `rcrs`, returns structured values via `yield` instead of
printing to stdout).

### 4. Help, Tutorial, Docs, Examples, and Skills

Update all bundled references to use scoped `ifs=... { ... }` blocks and avoid
showing ` ``SEP{...} ` in native examples:

- **Built-in help & tutorial:**
  - `src/help_catalog/topics.rs` (`command-substitution` topic): remove double
    backquote guidance; document `ifs=$nl { ... }`, `ifs=$nul { ... }`, and
    `ifs='' { ... }` alongside `$space`, `$tab`, `$nl`, `$cr`, `$nul`,
    `$defaultifs`.
  - `src/tutorial/lessons.rs`: update the command-substitution lesson
    walkthrough, hint, and solution to use `ifs='' { ... }` (or `ifs=$nl { ... }`).
- **Specs & migration docs:**
  - `docs/spec.md` (Substitution and patterns), `docs/native-language-migration.md`,
    `docs/specs/data-operations.md` (add a migration row for legacy native
    ` ``SEP{...} ` -> `ifs=SEP { ... }`), and add a brief superseding note to
    `docs/superpowers/specs/2026-12-12-command-substitution-design.md`.
- **Bundled scripts & agent skill:**
  - `examples/rcrc` (commented zoxide/separator examples)
  - `examples/menus/{finder,ribbon,palette,grid}.rc`
  - `plugins/rcrs/skills/writing-rcrs/{examples/jump.rc,references/shell.md}`
  - Note: Any separate feature branch using ` ``SEP{...} ` (such as the `apkg`
    kit in PR #3) migrates in a follow-up commit once this lands.
- **Editor syntax:** Keep ` `` ` tokenized in `editor/vscode/syntaxes/rcrs.tmLanguage.json`
  and `src/analysis.rs` so `--rc-compat` files continue highlighting properly.

### 5. Verification

- **Native rejection tests (`tests/structured_cli.rs`):**
  - Verify ` ``$nl{echo hi} `, ` ``''{echo hi} `, and ` ``$nul{printf 'a\0b'} `
    fail parsing in native mode (both `plan9port` and `rakitzis` dialects) with
    a diagnostic mentioning `--rc-compat` and `ifs=`.
  - Verify `rcrs --check` and `rcrs --analyze` report the same diagnostic.
- **Native scoped-`ifs` equivalence tests (`tests/structured_cli.rs`):**
  - Update existing native backquote tests to use `ifs=$nl { ... }`,
    `ifs=($nl $cr) { ... }`, `ifs=$nul { ... }`, and `ifs='' { ... }`.
  - Assert `$ifs` is restored after the block on both success and checked
    substitution failure (`|| return` / `flag e`).
  - Assert NUL in stdout with non-NUL `$ifs` fails with exit status `2` and the
    updated `ifs=$nul { ... }` diagnostic.
  - Assert `ifs=$nul { files=(` + `` `{git ls-files -z} `` + `) }` splits NUL
    records cleanly without leaking NUL into the child environment.
- **Classic compatibility & docs tests:**
  - Verify `--rc-compat` (both `plan9port` and `rakitzis`, including
    `tests/upstream/rakitzis/trip.rc`) still accepts ` ``SEP{...} `.
  - Run `tests/documentation_examples.rs`, `experiments/rcrs-agent/check.py`,
    and `rcrs --check` on every `.rc` file under `examples/` and `plugins/`.

## What Is Left to the Builder

- Exact wording of the native parse diagnostic and NUL error message (preserving
  references to `--rc-compat` and `ifs=... { ... }`).
- Whether `src/core/syntax.rs` keeps `Op::SplitSubstitute` gated in the parser
  (giving the helpful migration error) rather than dropping it in the lexer.
  *(Parser-level gating is recommended so ` `` ` produces the specific migration
  message instead of a confusing `"expected command substitution body"` error.)*
- Exact formatting of the migrated `examples/menus/*.rc` and tutorial lesson
  exercises.
