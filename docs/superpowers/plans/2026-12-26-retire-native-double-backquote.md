# Retire Double-Backquote Command Substitution in Native `rcrs` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. Before Task 1, create a new branch and isolated worktree via `superpowers:using-git-worktrees` from `main` and commit `docs/superpowers/specs/2026-12-26-retire-native-double-backquote-design.md` and this plan there.

**Goal:** Retire Rakitzis-style double-backquote command substitution (` ``SEP{...} `) from native `rcrs` mode (both dialects), guiding users to scoped `ifs=SEP { ... }` blocks while preserving full `--rc-compat` and `--migrate-profile` compatibility.

**Architecture:** Gate `Op::SplitSubstitute` in `src/core/syntax.rs` so native mode (`self.structured_data && !self.legacy_collections`) emits a migration-oriented syntax error pointing to `ifs=... { ... }` while classic `--rc-compat` and `SourceMode::LegacyProfile` (`--migrate-profile`) continue parsing it unchanged. Delete the now-obsolete `split_separators` collection-disambiguation bookkeeping in `src/core/syntax.rs`, update the `eval.rs` NUL diagnostic and unreachable native separator branch, and migrate bundled help, tutorial lessons, examples, skills, docs, and native tests to scoped `ifs=... { ... }` blocks.

**Tech Stack:** Rust (`cargo test`, `cargo build`), Plan9Port & Rakitzis `rc` dialects, Python 3 (`experiments/rcrs-agent/check.py`).

**Spec:** `docs/superpowers/specs/2026-12-26-retire-native-double-backquote-design.md`

## Global Constraints

- Native mode in both dialects (`plan9port` and `rakitzis`) rejects ` ``SEP{...} ` in the parser with a diagnostic explicitly referencing `--rc-compat` and scoped `ifs=... { ... }` blocks.
- Classic `--rc-compat` (both dialects, including `tests/upstream/rakitzis/trip.rc`) and `SourceMode::LegacyProfile` (`rcrs --migrate-profile`) continue accepting ` ``SEP{...} `.
- All semantic guarantees from the Dec 12 command substitution design remain intact: checked substitution failures (`$bqstatus`, `set -o rc-substitution`), the 6 read-only predefined separator constants (`$space`, `$tab`, `$nl`, `$cr`, `$nul`, `$defaultifs`), native NUL rejection/splitting without leaking NUL into child environments, and empty-`ifs` unsplit capture.
- Every migrated native example and script must use a **scoped block** (`ifs=$nl { x=` + `` `{...} `` `}`), never bare `ifs=$nl x=` + `` `{...} `` which mutates `$ifs` permanently in `rc`.
- No new capture syntax (` `ifs=...{...} `, ` `raw{...} `) or new capture builtins (`:slurp`, `:lines`, `:chomp`) are added.
- Keep ` `` ` tokenized in `editor/vscode/syntaxes/rcrs.tmLanguage.json` and `src/analysis.rs` so `--rc-compat` files continue highlighting properly.

## Review Focus

1. **Legacy profile migration (`rcrs --migrate-profile`) on v1 profiles containing ` ``$nl{...} `:** Rejecting `Op::SplitSubstitute` on `self.structured_data` alone without `!self.legacy_collections` would break migrating pre-v2 user profiles. *(Pinned in Task 1.)*
2. **Restoring `$ifs` after a checked substitution failure inside `ifs=$nl { ... }`:** A failing producer (`exit 7`) or NUL error inside a scoped `ifs` block must unwind cleanly and restore the caller's `$ifs` without leaking the temporary separator. *(Pinned in Task 1.)*
3. **Permanent `$ifs` mutation in migrated scripts (`examples/menus/*.rc`, `plugins/rcrs/skills/writing-rcrs/examples/jump.rc`):** Dropping the braces around `ifs=$nl` in any migrated function silently corrupts the interactive shell's `$ifs` after running a menu or `workroot`. *(Pinned in Task 2.)*
4. **Formatter & analyzer diagnostics on native ` ``SEP{...} `:** `rcrs --check`, `rcrs --analyze`, and `rcrs --format` on native source with ` `` ` must surface the migration diagnostic (never panic or fall back to `"expected word"`). *(Pinned in Task 1.)*
5. **Documentation code blocks checked by `tests/documentation_examples.rs`:** Any leftover ` ``SEP{...} ` snippet in `docs/` fenced `rc` blocks will break `documentation_examples` or teach removed syntax. *(Pinned in Task 3.)*

---

### Task 1: Reject `Op::SplitSubstitute` in Native Parser, Remove `split_separators`, and Update `eval.rs` & Core Tests

**Files:**
- Modify: `src/core/syntax.rs`
- Modify: `src/core/eval.rs`
- Modify: `tests/structured_cli.rs`

**Interfaces:**
- Consumes: Existing `Parser::structured_data`, `Parser::legacy_collections`, `Op::SplitSubstitute`, `WordKind::Substitute`, `Error::substitution_failure` in `src/core/`.
- Produces:
  - Native parser rejection of `Op::SplitSubstitute` when `self.structured_data && !self.legacy_collections` with diagnostic `"double backquotes are only supported in --rc-compat; bind ifs in a scoped block such as ifs=$nl { ... }"`.
  - Simplified `CollectionDepth` in `src/core/syntax.rs` (no `split_separators` field or `discover_ordinary_group` split-separator flag).
  - Updated `WordKind::Substitute` in `src/core/eval.rs` with updated native NUL diagnostic `"NUL in substitution output: bind ifs=$nul in a scoped block such as ifs=$nul { ... }"`.

- [ ] **Step 1: Add failing tests in `tests/structured_cli.rs` for Task 1**

Add tests (and update existing native double-backquote tests) in `tests/structured_cli.rs`:
- New test `native_double_backquotes_are_rejected_with_migration_diagnostic`: for both `plan9port` and `rakitzis`, verify `` ``$nl{echo hi} ``, `` ``''{echo hi} ``, and `` ``$nul{printf 'a\000b'} `` fail under `-c`, `--check`, and `--analyze` with diagnostics containing `--rc-compat` and `ifs=`; verify `--rc-compat` (both dialects) still accepts `` ``$nl{printf 'a b\nc'} ``; verify `rcrs --migrate-profile` still migrates a legacy v1 profile whose surrounding executable code contains `` ``$nl{echo ok} `` (**Review Focus #1 & #4**).
- Update `explicit_backquotes_preserve_nul_records_and_scoped_separators`, `checked_backquotes_skip_consumers_and_recover`, `substitution_compatibility_keeps_classic_defaults_and_preserves_native_ifs`, `checked_backquotes_honor_errexit_and_nested_recovery`, the collection test (`tests/structured_cli.rs:854-860`), and `structured_subscripts_share_path_semantics` (`tests/structured_cli.rs:1151`) to use scoped `ifs=... { ... }` blocks, asserting:
  - `$ifs` is restored after a scoped block on both success and checked failure (**Review Focus #2**);
  - `ifs='' { ... }` preserves single-word output including trailing newlines;
  - NUL diagnostic contains `ifs=$nul` and does not mention ` ``$nul `.

- [ ] **Step 2: Run targeted tests to verify they fail (RED)**

Run: `cargo test --test structured_cli native_double_backquotes_are_rejected_with_migration_diagnostic`
Expected: FAIL (native mode still accepts ` ``SEP{...} `).

- [ ] **Step 3: Update `src/core/syntax.rs` and `src/core/eval.rs`**

- In `src/core/syntax.rs`:
  - In `WordKind::Substitute` parsing (`TokenKind::Op(op @ (Op::Substitute | Op::SplitSubstitute))`), when `op == Op::SplitSubstitute && self.structured_data && !self.legacy_collections`, return `Err(SyntaxError::new(token.span, "double backquotes are only supported in --rc-compat; bind ifs in a scoped block such as ifs=$nl { ... }"))`.
  - Remove `split_separators` from `CollectionDepth` and the `closes_split_separator` parameter/branch from `discover_ordinary_group` (since `CollectionDepth` is only active when `structured_data && !legacy_collections`).
  - Update the unit test at `src/core/syntax.rs:2543` to remove the ` ``,{...} ` fragment from the native syntax fixture (keep `$cfg(` + `` `{printf '%s' a,b} `` + `)` or plain native forms).
- In `src/core/eval.rs`:
  - In `WordKind::Substitute(separator, body)`: update the native NUL error string to `"NUL in substitution output: bind ifs=$nul in a scoped block such as ifs=$nul { ... }"`; remove the dead `Some(word) if self.structured_data()` separator branch (leaving `Some(word)` for `--rc-compat` and `None` for `ifs`).

- [ ] **Step 4: Run tests to verify they pass (GREEN)**

Run: `cargo test --lib core::syntax && cargo test --test structured_cli`
Expected: PASS (0 failures).

- [ ] **Step 5: Commit**

```bash
git add -- src/core/syntax.rs src/core/eval.rs tests/structured_cli.rs
git commit -m "Retire double-backquote command substitution in native mode"
```

---

### Task 2: Migrate Help Catalog, Tutorial Lesson, Bundled Examples, and `writing-rcrs` Skill

**Files:**
- Modify: `src/help_catalog/topics.rs`
- Modify: `src/tutorial/lessons.rs`
- Modify: `examples/rcrc`
- Modify: `examples/menus/finder.rc`
- Modify: `examples/menus/ribbon.rc`
- Modify: `examples/menus/palette.rc`
- Modify: `examples/menus/grid.rc`
- Modify: `plugins/rcrs/skills/writing-rcrs/examples/jump.rc`
- Modify: `plugins/rcrs/skills/writing-rcrs/references/shell.md`

**Interfaces:**
- Consumes: Native parser rejecting ` ``SEP{...} ` and supporting scoped `ifs=... { ... }` blocks (Task 1).
- Produces: Zero ` `` ` occurrences across native help topics, tutorial lessons, `examples/rcrc`, `examples/menus/*.rc`, and `plugins/rcrs/skills/writing-rcrs/`, with every migrated function preserving the caller's `$ifs` (**Review Focus #3**).

- [ ] **Step 1: Verify failing checks against existing bundled scripts and tutorial/help tests (RED)**

Run:
```sh
cargo build --locked
for f in examples/menus/finder.rc examples/menus/ribbon.rc examples/menus/palette.rc examples/menus/grid.rc plugins/rcrs/skills/writing-rcrs/examples/jump.rc; do ./target/debug/rcrs --check "$f" || echo "FAILED: $f"; done
cargo test tutorial
```
Expected: All 5 `.rc` files fail `--check` with the new double-backquote diagnostic, and the tutorial substitution lesson test fails.

- [ ] **Step 2: Update help catalog, tutorial lesson, bundled scripts, and skill**

- `src/help_catalog/topics.rs` (`command-substitution` topic): rewrite description and examples to use `ifs=$nul { files=(` + `` `{find . -type f -print0} `` + `) }` and `ifs=$nl { stamp=` + `` `{date +%F} `` + `}`.
- `src/tutorial/lessons.rs` ("Control command substitution" lesson): update `walkthrough`, `example`, `hint`, and `solution` to use `ifs='' { label=` + `` `{printf '%s' 'red blue'} `` + `}; printf '<%s>\n' $label` (keep `expected: "<red blue>"`).
- `examples/rcrc`: update commented zoxide and separator examples to scoped `ifs=$nl { ... }` / `ifs='' { ... }` blocks.
- `examples/menus/{finder,ribbon,palette,grid}.rc`: replace every ` ``$nl{...} ` and ` ``''{...} ` with scoped `ifs=$nl { ... }` / `ifs='' { ... }` blocks (preserving return status propagation `|| return 1` / `|| { yield {{action: stay}} }` and never mutating caller `$ifs`).
- `plugins/rcrs/skills/writing-rcrs/examples/jump.rc`: rewrite `workroot` using `ifs=$nl { root=` + `` `{git rev-parse '--path-format=relative' --show-toplevel} `` + `|| return }`.
- `plugins/rcrs/skills/writing-rcrs/references/shell.md`: rewrite "Capturing output" section to teach scoped `ifs=$nl { ... }`, `ifs=($nl $cr) { ... }`, `ifs=$nul { ... }`, and `ifs='' { ... }` (noting ` ``SEP{...} ` is `--rc-compat` only, and warning against unbraced `ifs=$nl x=` + `` `{...} ``).

- [ ] **Step 3: Run full verification for Task 2 (GREEN)**

Run:
```sh
cargo build --locked
for f in examples/menus/*.rc plugins/rcrs/skills/writing-rcrs/examples/*.rc; do ./target/debug/rcrs --check "$f"; done
python3 experiments/rcrs-agent/check.py --shell ./target/debug/rcrs
cargo test tutorial
cargo test help_catalog
```
Also verify **Review Focus #3** (caller `$ifs` is unchanged after invoking `workroot` from `jump.rc` and menu helpers in `examples/menus/*.rc`).
Expected: All commands exit 0, zero failures, caller `$ifs` preserved.

- [ ] **Step 4: Commit**

```bash
git add -- src/help_catalog/topics.rs src/tutorial/lessons.rs examples/rcrc examples/menus/ plugins/rcrs/skills/writing-rcrs/
git commit -m "Migrate help, tutorial, examples, and writing-rcrs skill to scoped ifs blocks"
```

---

### Task 3: Update Language Specs, Migration Docs, and Run Full Suite + Classic Compatibility Gate

**Files:**
- Modify: `docs/spec.md`
- Modify: `docs/native-language-migration.md`
- Modify: `docs/specs/data-operations.md`
- Modify: `docs/superpowers/specs/2026-12-12-command-substitution-design.md`

**Interfaces:**
- Consumes: Completed native parser/evaluator/help/examples (Tasks 1–2).
- Produces: Consistent documentation across `docs/` with zero stale native ` ``SEP{...} ` examples (**Review Focus #5**), passing `tests/documentation_examples.rs`, full `cargo test`, and classic Rakitzis compatibility checks.

- [ ] **Step 1: Verify `tests/documentation_examples.rs` and scan `docs/` for stale native ` `` ` examples (RED)**

Run: `cargo test --test documentation_examples`
And check `rg -n '``[^`]' docs/spec.md docs/native-language-migration.md docs/specs/data-operations.md`.
Expected: `documentation_examples` fails on `foostring=``''{to rcrs $foo}` in `docs/specs/data-operations.md` (and/or grep locates stale native double-backquote docs).

- [ ] **Step 2: Update documentation files**

- `docs/spec.md` ("Substitution and patterns"): update native substitution paragraph to state that native mode uses single backquotes `` `{...} `` with scoped `ifs=SEP { ... }` blocks (and predefined `$space`, `$tab`, `$nl`, `$cr`, `$nul`, `$defaultifs`), while double backquotes ` ``SEP{...} `, Rakitzis single-word substitutions, and `<<<` here strings belong to `--rc-compat`.
- `docs/native-language-migration.md`: add a migration table row mapping legacy ` ``SEP{cmd} ` to `ifs=SEP { x=` + `` `{cmd} `` + `}` (noting `--rc-compat` keeps ` ``SEP{cmd} `).
- `docs/specs/data-operations.md`: replace `foostring=``''{to rcrs $foo}` (`line 117`) with `ifs='' { foostring=` + `` `{:to rcrs $foo} `` + `}` (and note `:encode rcrs $foo` as the direct structured alternative).
- `docs/superpowers/specs/2026-12-12-command-substitution-design.md`: add a concise top note stating that the double-backquote syntax section was superseded by `2026-12-26-retire-native-double-backquote-design.md` while checked failures, `$bqstatus`, `set -o rc-substitution`, the 6 predefined constants, and NUL rules remain in force.

- [ ] **Step 3: Run full test suite and classic compatibility gate (GREEN)**

Run:
```sh
cargo test --test documentation_examples
cargo test
```
Verify no remaining native ` ``SEP{...} ` examples exist in `src/`, `examples/`, `plugins/`, `docs/spec.md`, `docs/native-language-migration.md`, or `docs/specs/`.
Expected: Full `cargo test` passes with 0 failures (including `documentation_examples`, `structured_cli`, tutorial, formatter, LSP, and upstream compatibility tests).

- [ ] **Step 4: Commit**

```bash
git add -- docs/spec.md docs/native-language-migration.md docs/specs/data-operations.md docs/superpowers/specs/2026-12-12-command-substitution-design.md
git commit -m "Update language specs and docs for retiring native double backquotes"
```
