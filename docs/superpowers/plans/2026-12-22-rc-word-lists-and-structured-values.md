# rc Word Lists and Structured Values Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Restore classic rc argument-list composition in native rcrs while implementing the agreed explicit structured-value syntax, function and namespace model, status semantics and Unix I/O interoperability.

**Architecture:** Keep the existing Rust shell evaluator, byte-oriented word expansion, process/job-control machinery and structured data library. Separate argument slots from collection values, share projection and selection across language features, and carry structured results alongside normal rc status and file-descriptor routing. Change the native contract on an integration branch, migrate its consumers in the same branch, and exercise the two classic compatibility modes independently throughout.

**Tech stack:** Rust edition 2024, Cargo, libc, existing serde/JSON, YAML and TOML adapters, Unix PTY/process tests, VS Code TypeScript, Emacs Lisp and the existing Astro/Wasm explainer. No new runtime dependency is anticipated.

**Spec:** [rc argument lists and structured values](../specs/2026-12-21-rc-word-lists-and-structured-values-design.md). Read the complete spec before implementing. Its [acceptance criteria](../specs/2026-12-21-rc-word-lists-and-structured-values-design.md#8-acceptance-criteria) are the semantic contract.

**Baseline:** Source at `18d66eb` on December 22, 2026. The design and related linter roadmap are pending documentation changes at planning time. This is a proposed execution plan. It authorizes neither implementation nor publication by itself.

## Global constraints

- Both native dialects use the revised language. Preserve the corresponding upstream grammar, word handling, process scope, environment and status behavior in `--rc-compat`.
- Parentheses concatenate rc argument sequences. Double braces construct one explicitly typed collection. `$#*` counts actual positional slots. Word bytes, quote and wildcard eligibility, empty words and invalid UTF-8 must survive ordinary rc composition.
- A native call and `|>` preserve argument types and slots. A word-oriented builtin or external process receives recursively projected words. No retokenization, implicit splitting or globbing of projected data.
- Only a stdout byte-output boundary applies automatic recursive application of returned command lists. Input-only and non-stdout descriptor routing preserve the structured-result behavior specified for their evaluation context. No special treatment of `/dev/null`.
- Keep status, stdout and the optional structured result independent. A successful boolean false or null is data. Native runtime failures return recoverable command status, while syntax/internal failures abort evaluation.
- Named functions and variables have separate namespaces. Named functions use dynamic scope; lambdas capture variables by value. Imported namespace members are live aliases.
- Keep documents passive. Retain reader limits, exact-number behavior and format-specific representability. Never serialize a closure or namespace reference into an executable representation.
- Structured variables remain shell-local by default. Clean startup skips imported function definitions. Preserve ordinary rc word environment encoding and the classic function encoding in classic mode.
- New operations use `rcrs:NAME` or `:NAME` by default. Bare library names need an explicit namespace import. Remove the obsolete native syntax and commands identified in the spec.
- Use the same parser for execution, checking and analysis. Do not execute source to provide analysis, completion, migration classification or lint warnings.
- Exercise Linux and macOS. Preserve the existing supported installation scope and archive layout. A release candidate is a separate milestone after implementation and migration.

## Remaining decisions and planning assumptions

These spellings and policies are proposed for review before the corresponding tasks start. The previous design discussion settled the underlying semantics; these details remain in the spec's open section.

| Decision | Proposed implementation contract | Task |
| --- | --- | --- |
| Named references | `:ref NAME` / `rcrs:ref NAME` obtains the current named function definition and its definition namespace. References retain that definition after replacement or deletion. Lambda bare calls use invocation-time lookup in the lambda's definition namespace and see its active captured-variable frame. | 7, 9 |
| Shell special bindings | Positionals, `status`, substitution status and other evaluator-owned bindings are invocation state. The shell's existing special-variable side effects (such as `path`/PATH synchronization and `ifs` for substitution) continue to work in namespace groups and temporary bindings. Inventory the specific reserved names and decide their qualified-assignment treatment against existing semantics before Task 9. | 2, 9 |
| Pretty output | `:to --pretty rcrs VALUE`; reject pretty mode for other formats unless already explicitly supported. | 8 |
| Migration | Use the existing preference `version` field for v1/v2. Propose `rcrs --migrate-profile PATH` to write a converted copy of the preferences block and untouched remaining source to stdout, without executing or modifying the profile. Keep `rcrs-v1` as an explicit passive input format, allowing `:read rcrs-v1 FILE \|> :to rcrs`. For standalone native document output, propose a `# rcrs-data-format: 2` header, retaining headerless inline value formatting for preference edits. When reading an unmarked file which parses under both grammars with different meanings (including `{{}}`), require the v1 format or v2 header. Explicit `:parse rcrs TEXT` uses the revised grammar. Confirm this format and interface before changing persistent formats. | 4, 13 |
| Lint roadmap | Include the three planned advisory lint rules in the tooling milestone because they directly explain the new execution and result semantics. They can be delivered independently of the runtime changes if the initial release scope is reduced. | 14 |

Ordinary script syntax is intentionally changing before the initial release. Keep development commits on an isolated integration branch until all consumers are migrated and validated. Intermediate commits can use the pre-existing unqualified data operation names until Task 9 introduces imports. Each task migrates the fixtures and bundled consumers affected by that task's interface change. Do not make a public legacy shell dialect or maintain a parallel evaluator to stage this redesign.

## Review focus

- Zero, one and many argument words are distinct. A singleton unpacked sequence containing another collection must not be implicitly unpacked a second time by `for` (Tasks 3, 5).
- Byte strings containing invalid UTF-8, empty words, wildcard bytes and NUL must exercise the actual external argv boundary; rejected projection must launch no command (Tasks 3, 5).
- Nested calls, closures and namespace aliases must retain the intended body/binding across redefinition, failure, temporary scope and child process creation (Tasks 7, 9, 10).
- The parent-evaluated last pipeline stage must not leave changed descriptors, zombie children, blocked upstream jobs or stale terminal foreground ownership on failure or Ctrl-C (Tasks 11–12).
- An old empty dictionary `{{}}` must not become a new empty vector during profile or document migration. Analysis and legacy decoding must not run command text embedded in the data (Tasks 4, 13, 14).

## Delivery order

| Milestone | Tasks | Independently verifiable result |
| --- | --- | --- |
| A. Status and parser foundations | 1–2 | Repeatable baseline; correct status and failure semantics under current language entry points |
| B. Arguments, syntax and data | 3–6 | Classic word composition, explicit collections, unpack, lookup and current-evaluator result binding |
| C. Functions and the native library | 7–10 | Separate callable/variable lookup, revised operations, namespaces and explicit child inheritance |
| D. Unix composition | 11–12 | Correct process scope, descriptor routing, recursive application and mixed pipelines |
| E. Migration and candidate | 13–15 | Updated bundled assets and user guidance, checked editor/agent surfaces, native/classic and installed-artifact evidence |

The critical path is A → B → C → D → E. Tasks 3–4 form the literal-format cutover because the profile parser and structured assets share both grammars. Confirm the migration policy before starting either task, review the two parts independently and integrate them together if needed for a green build and fixture suite. The operation work in Task 8 can be reviewed independently of function scope once B is complete. The classic final-stage process work in Task 11 can start after Task 2. Integrate it before Task 12. Keep single ownership of edits to `eval.rs`, `eval/structured.rs`, `syntax.rs` and the shared test suites during overlapping work.

## File structure and ownership

| Existing or planned file | Responsibility during the revision |
| --- | --- |
| `src/core/syntax.rs`, `src/core/format.rs` | Contextual grammar, source spans/recovery and parse-to-source round trips for definitions and tooling. |
| `src/core/eval.rs`, `src/core/mod.rs` | General evaluator, status, word expansion, process control, normal command dispatch and error boundary. |
| `src/core/eval/structured.rs` | Existing `Argument`, slot expansion, typed binding, callable arena, result channel and typed operations. |
| `src/core/eval/namespaces.rs` (new) | Namespace identity, qualified-name resolution, import aliases, and scope rules for native name lookup. Keep it under the evaluator rather than adding an independent module loader. |
| `src/core/environment.rs`, `src/main.rs` | Existing classic codecs; native versioned child state records and mode-aware import at shell construction. |
| `src/core/process.rs`, `src/jobs.rs` | FD ownership, process group construction, waits, interruption, last-stage-in-caller pipeline lifecycle. |
| `src/data/mod.rs`, `src/data/operations.rs`, `src/data/native.rs`, `src/data/adapters/mod.rs` | Value types, shared projection/path selection, passive native serialization, format dispatch. JSON, YAML and TOML adapters change only where the new local-only value needs rejection. |
| `src/config.rs`, `src/session/preferences.rs`, `src/themes/catalog/*.rcrsdata` | Versioned preferences, lossless source edits, safe migration, and native serialized assets. |
| `src/session.rs`, `src/session/{capture,completion_worker,prompt_program,picker}.rs`, `src/completion/{catalog,provider}.rs`, `src/themes/program.rs` | Typed extension entry points, child/capture isolation and session integration. Audit actual call sites, including Rust-created argument values. |
| `src/analysis.rs`, `src/analysis/flow.rs`, `src/lsp.rs`, `src/lsp/{text,workspace}.rs`, `src/editor/mod.rs` | Static symbols, spans, completion, interactive multiline checks, diagnostics and lint. Update every AST match with its grammar change. |
| `src/help_catalog.rs`, `src/help_catalog/topics.rs`, `src/help.rs`, `src/tutorial/lessons.rs` | Public command signatures, help/completion metadata, runnable tutorial examples. |
| `tests/core_language.rs`, `tests/structured_cli.rs`, `tests/data_runtime.rs`, `tests/data_parser.rs`, `tests/data_formats.rs`, `tests/cli.rs`, `tests/jobs.rs` | Core CLI, state, passive-data, process and compatibility regressions. |
| `tests/native_namespaces.rs` (new) | Focused namespace, import, callable-reference and native inheritance integration tests. |
| `tests/analysis.rs`, `tests/lsp.rs`, `tests/editor.rs`, `tests/{themes,completion_catalog,completion,menu_examples,tutorial,help}.rs` | Normal consumer and interactive surface coverage. |
| `docs/specs/{core,structured-values,data-types,data-operations,language-server,daily-driver}.md`, `docs/spec.md`, `docs/man/rcrs.1`, `README.md`, `explainer/`, `editor/`, `plugins/rcrs/`, `examples/` | User-facing contract, syntax migration, editor syntax, agent instructions and shipped samples. |

## Test and review protocol

For each behavior task, add the named regression to the indicated suite, run it to observe the old behavior, implement the smallest coherent change, and run the focused suite and its classic regression cases. CLI snippets below are literal shell inputs. Assert status, stdout and stderr separately using the helpers in `tests/structured_cli.rs`; run native contract cases with both `--dialect=plan9port` and `--dialect=rakitzis`, clearing `RCRS_COMPAT` (or passing `--structured-data`). Use isolated HOME, temp fixtures and subprocesses for process/environment changes. Use `Shell::run`, `variable_arguments`, and `take_data_result` for in-process state assertions where they exercise the same entry point. Use exact byte assertions for argv and status representations.

The snippets use final syntax except where a task expressly precedes the relevant syntax change. Earlier tests use the library's current bare names and `emit json` until Tasks 8–9 port them.

End each task with scoped tests, format check and one reviewed feature commit. At milestone boundaries run `cargo test --locked -- --test-threads=1`; do not defer a known test failure to release. Record any reproduced upstream discrepancy with the exact reference revision and invocation. All user data migration/trial work first uses copies.

---

## Milestone A — status and parser foundations

### Task 1: Record native and classic baseline and acceptance inventory

**Files:** `tests/README.md`, `tests/run-rakitzis.sh`, `tests/run-plan9port.py`, `tests/upstream/`, existing Cargo suites, `.github/workflows/release.yml`.

**Interfaces:** Existing `rcrs --structured-data`, `--rc-compat`, `--dialect=...`, `--check` and `--clean`. Export a baseline test record for later milestone reviews.

- [ ] Build and run `cargo test --locked -- --test-threads=1` and `cargo build --locked`. Record host, toolchain, baseline SHA and exact failures in the implementation record. Preserve the pending design documents before creating/switching the implementation branch.
- [ ] Obtain or locate the pinned upstream executable builds identified in `tests/README.md` (Rakitzis `418fa95`, plan9port `d24644d`). Run `./tests/run-rakitzis.sh target/debug/rcrs`, `target/debug/rcrs --rc-compat --check tests/upstream/plan9port/test.rc`, and `python3 tests/run-plan9port.py target/debug/rcrs /path/to/pinned/plan9port`. Record baseline failures by fixture and compare against the reference. Do not edit vendored upstream fixtures to accommodate rcrs.
- [ ] Inventory every acceptance row in §8 and classify current tests by retained behavior versus intentionally replaced native expectations. Record downstream consumers with `rg -n 'words\{|\$_|data (test|emit|discard)|\bemit\b|\{\{' src tests examples docs editor plugins explainer`. Exclude generated output and unmodified historical/third-party fixtures from bulk edits. Include configuration data and Rust-constructed typed callback arguments.
- [ ] Establish the task test targets below in the implementation record. Record existing failures separately so a later task cannot mistake a regression for a known baseline. Commit only any necessary reusable test support or the baseline record.

### Task 2: Make status authoritative and recover native command failures (RC-07, RC-10)

**Files:** `src/core/eval.rs` (`status`, `restore_status`, `set_status`, `assign`, `eval_mode`, `eval_inner`, `parse_status`), `src/core/mod.rs` (`Error`), `src/core/eval/structured.rs` (result consumption, `call_value`, `eval_data_pipe`), `src/session.rs`; tests `tests/core_language.rs`, `tests/data_runtime.rs`, `tests/cli.rs`.

**Interfaces:** Retain `Shell::status() -> i32`, `Shell::set_status(i32)`, `Shell::take_data_result() -> Option<Value>`. The evaluator's effective status derives from the same canonical outcome sequence as the visible `status` binding. Successful commands may return no data. Native runtime failure sets a nonzero outcome and clears an unsuccessful structured result; internal/syntax errors remain `Err(Error)`.

- [ ] Add `writable_status_controls_branching`: `status=4 && printf wrong` skips the print; follow it with `status='' && printf ok` in Plan9Port or `status=0 && printf ok` in Rakitzis, subject to executable reference verification of the dialect success spellings. Assert the selected command path, effective outcome and visible status, and compare explicit `return $status`/exit semantics against each reference. Add ordinary assignment preserving preceding status, temporary status restoration, signal and multistage status cases.
- [ ] Add `runtime_failure_can_be_handled`: `parse json bad || printf recovered` prints recovered and succeeds; invalid parse followed by `&& printf wrong` skips it; `-e` stops an unhandled failure, but a handled failure recovers. `parse json bad |> map ...` runs no callback. A syntax error aborts input. Add `structured_false_null_and_unused_results`: `parse json false; parse json null; printf ok` succeeds and prints only ok, while a final typed result from a function remains available.
- [ ] Run `cargo test --locked --test core_language --test data_runtime --test cli` and confirm failures in those cases. Compare classic status/assignment/return/exit behavior against the pinned shells.
- [ ] Consolidate status derivation and updates at the evaluator boundary, preserving dialect encoding (Plan9Port pipe-separated messages, Rakitzis status list). Audit every numeric status write and every branch on success. Replace native expected-operation errors with the recoverable outcome path, issuing one diagnostic to stderr; retain ordinary checked-substitution handling and internal error paths. Stop failed `|>` chains, discard unused intermediate results, forward the selected successful result for `&&`/`||`, clear condition results and preserve final function results. Distinguish interactive final display from script discard. Keep legacy `data test` and `data discard` temporarily until Task 8 migrates their callers.
- [ ] Verify `yield` success versus `return [STATUS]` with no result, external exit codes, `-e`, stale-result prevention and prompt display. Run the focused suites and both reference runners. Commit status and result recovery as its own change.

## Milestone B — arguments, syntax and data

### Task 3: Restore rc argument sequences and introduce contextual collection literals (RC-02)

**Files:** `src/core/syntax.rs` (`WordKind`, lexer and parser), `src/core/eval.rs` (`Field`, `expand`, `arguments`), `src/core/eval/structured.rs` (`Argument`, `typed_arguments`, `assign_slots`, `lookup_slots`, `dictionary`), `src/core/format.rs`, `src/data/mod.rs`, grammar-dependent branches in `src/analysis.rs`, `src/analysis/flow.rs` and `src/editor/mod.rs`; tests `tests/structured_cli.rs`, `tests/core_language.rs`, `tests/data_runtime.rs`.

**Interfaces:** Keep `Argument::Word(OsString)` and `Argument::Value(Value)`; a `Vec<Argument>` represents an argument sequence, with one structured collection per typed slot. Separate AST variants for ordinary `WordKind::List(Vec<Word>)` and proposed `WordKind::Vector(Vec<Word>)`; retain `Dict(Vec<(Word, Word)>)`. Use existing exact scalar grammar from `src/data/mod.rs`. The AST records explicit literal typing and source boundaries; the evaluator never derives syntax from expanded text.

- [ ] Add parser tests `native_collection_delimiters_and_typing`: accept `{{one, {{key1: v11}}, three,}}`, `{{:}}`, `{{}}`, multiline input, quoted commas/colons and embedded ordinary rc substitutions. Reject leading/doubled comma, mixed list/dict entries and missing values; recognize unfinished braces as incomplete. Preserve command-position nested braces and ordinary URL/colon words; reject native extensions in classic grammar where they would otherwise change classic behavior.
- [ ] Add `native_conditional_spelling_by_logical_line`: both native dialects accept `if (false) { printf wrong } else { printf ok }` and the separate-line `if not` form. A physical newline with backslash continuation before `else` counts as the same logical line. A separate logical line with `else` does not attach to the preceding conditional. Exercise `--check`, `-c`, script input and stdin, and preserve each classic grammar. Task 14 adds the interactive submission and analysis checks.
- [ ] Add `ordinary_slots_and_structured_identity`:

  ```rc
  fn show { printf '%s %s\n' $#* $#1 }
  files=('one file' 'two files')
  show $files
  show (-v $files)
  show (a (b c) d)
  show {{one, {{two, three}}}}
  show {{}}
  show {{:}}
  ```

  Expect `2 1\n3 1\n4 1\n1 2\n1 0\n1 0\n`. Add forwarding with mixed slots, singleton grouping, empty sequence versus empty string, quoting/globs, and a fixture with a non-UTF-8 pathname. Assert captured positional slot counts and the byte-exact ordinary values.
- [ ] Add `scalar_context_and_key_validation`: `port=443; emit json {{443, $port, '443', 4^43, true, null}}` gives `[443,"443","443","443",true,null]`. Confirm `{{(443 true), 17}}` gives `["443","true",17]`; expansion of `'a,b'` is one value. `files=(a b); emit json {{paths: {{$files}}}}` yields a two-element array in paths. A multi-word dictionary value or duplicate expanded key fails without replacing existing binding.
- [ ] Run the new cases and parser unit tests. Separate ordinary-list expansion from explicit collection construction while preserving Field wildcard provenance, positional sequences and assignment conventions. Implement base `$#*` slot counting and immediate collection counts here, then selected-position counting in Task 6. Distinguish a one-slot sequence from one structured collection at iteration/unpack boundaries (Task 5). Establish contextual comma and colon parsing only at the collection's own depth, using quoted literals and the embedded command grammar. Apply consistent same-logical-line `else` recognition in native mode. Update formatter, source traversal and every analysis AST match in the same change.
- [ ] Migrate affected native script fixtures, examples, built-in completion/theme sources, and native-source consumers of the previous parenthesized vectors or alternating dictionary syntax. Port to comma-separated double braces, or ordinary argument sequences wherever consumers expect argv. Coordinate the passive-document and profile cutover in Task 4 before the milestone check; commit coherent source grammar and fixture changes together if the shared profile parser requires it.
- [ ] Verify `cargo test --locked --test structured_cli --test core_language --test data_runtime --test analysis --test editor` plus `cargo test --locked --lib core::syntax`. Run the classic parser corpus and trip suite. Commit the argument/literal revision.

### Task 4: Revise passive native documents and versioned preferences

**Files:** `src/data/native.rs`, `src/data/mod.rs`, `src/data/adapters/mod.rs`, `src/data/operations.rs` (reader format dispatch), `src/config.rs`, `src/main.rs` (migration entry point), `src/core/syntax.rs` (`profile_declaration`), `src/themes/catalog/*.rcrsdata`, `src/themes/catalog.rs`, `src/session/preferences.rs`; tests `tests/data_parser.rs`, `tests/data_formats.rs`, config unit tests, `tests/themes.rs`, `tests/cli.rs`.

**Interfaces:** Keep `data::parse(format: &str, bytes: &[u8]) -> Result<Value,String>`, `data::encode(format: &str, value: &Value) -> Result<String,String>`, `encode_pretty`, `NativeEntry` and `native_dictionary_prefix`. Proposed explicit legacy input format `rcrs-v1` is read-only. Preference version `2` uses the new grammar; support reading the old version and preserve its decoded values when converting. Confirm the precise migration interface and unversioned-data policy with the user before this task changes the format.

- [ ] Add `new_native_roundtrip` for nested dictionaries/lists, `{{}}` vs `{{:}}`, quoted numeric/boolean strings, exact large/fractional numbers, punctuation, pretty output and trailing commas. Reject missing/doubled separators, duplicates and limit violations. Assert passive decoding of quoted shell metacharacters as strings and rejection of an embedded executable expression (no marker file is created).
- [ ] Add `legacy_empty_dictionary_is_preserved`: old-format `{{}}` decodes as `Value::Dict(vec![])`, current-format `{{:}}` round-trips the same value, and explicitly current-format `{{}}` is a vector. Preserve prior v1 list/dict shape and key order when converting a full fixture. Under the proposed policy, a legacy unmarked file with ambiguous shape fails under `read rcrs`, the same input succeeds under `read rcrs-v1`, and an explicitly v2-headered empty vector succeeds under `read rcrs`. Explicit `parse rcrs '{{}}'` still produces a vector.
- [ ] Add preference tests covering old `version 1` and new `version: 2`, unknown keys, unsupported versions, removal of a middle or final entry and insertion into an empty dictionary. Preserve comments, CRLF, invalid UTF-8 outside the data block, symlinks, permissions, concurrent updates and existing optimistic conflict handling in `save_preferences_checked`. For `--migrate-profile`, assert that stdout contains the converted preferences and the original non-preference bytes, the original file is byte-for-byte unchanged, an invalid input produces no partial output and embedded commands have no side effects.
- [ ] Run `cargo test --locked --test data_parser --test data_formats` and `cargo test --locked --lib config::tests`. Implement revised passive reader/writer using source offsets and explicit version selection, keeping existing depth/input limits (128 levels, 16 MiB). Use a narrowly scoped legacy parser for conversion. Update `NativeEntry` spans/deletion/insertion to accommodate colon and comma separators. Implement the agreed explicit profile conversion entry point as a source transformation using the existing profile span and data APIs. Preserve existing `publish_profile` and locking for normal live preference writes. Locate the old preference block using its legacy grammar and validate converted bytes without evaluating them.
- [ ] Port catalog data with a value-by-value comparison against the old decoder. Update `config::STARTER`, preference writer fixtures, captured native-data transport consumers and any installed native-data examples together. Reject a legacy artifact with a specific migration message where no explicit conversion is available; do not silently reinterpret an empty dictionary.
- [ ] Verify the focused tests, theme/catalog tests and the complete milestone B grammar/profile fixtures from Task 3. Commit the passive-format and preferences migration, or use the single coupled cutover commit if necessary for the shared syntax.

### Task 5: Implement explicit unpack and recursive word projection

**Files:** `src/core/syntax.rs`, `src/core/format.rs`, `src/core/eval/structured.rs` (`byte_arguments`, `flatten_arguments`, `project_command`, `expand_slots`, `iteration_arguments`, `execute_data`), `src/core/eval.rs` (`expand`, `arguments`, `external`, redirection pathname expansion), `src/data/operations.rs` (`project`); tests `tests/structured_cli.rs`, `tests/data_runtime.rs`, `tests/core_language.rs`, `tests/data_formats.rs`.

**Interfaces:** The existing `operations::project(value: &Value) -> Result<Vec<Vec<u8>>, String>` becomes the single recursive word projection. `byte_arguments(slots: &[Argument]) -> Result<Values, Error>` uses it for word-only callers. Introduce an AST distinction between one-level and recursive unpack, with a value operand versus a producing-command operand; retain explicit sequence origin for iteration.

- [ ] Add `unpack_preserves_nested_slots_and_iteration_depth`: `v={{one, {{two, three}}}}; f $v; f *{$v}; f **{$v}` gives slot counts 1, 2, 3. `for (i in *{ {{ {{x, y}} }} })` iterates once with the nested value intact; direct implicit iteration over that outer collection yields the same result. Empty input yields zero iterations; dictionaries unpack/iterate keys in insertion order, and `*{entries $d}` yields intact pairs. Rebinding input in the body does not change the snapshot.
- [ ] Add `unpack_does_not_execute_a_value_expression`: `argv=(touch marker); f *{$argv}` fails with no marker created. A producing call runs once, preserves its stdout, propagates its nonzero status/missing result without running the outer call, and a scalar fails one-level unpack. A scalar recursive projection succeeds. Check nested data-pipe operands; reject general command sequences and byte pipelines inside unpack.
- [ ] Add `recursive_projection_preserves_bytes_and_keys`: `d={{a: {{b: 2}}, c: {{}}}}; emit json {{**{$d}}}` gives `["a","b","2","c"]`. Include null, boolean, exact number, date/time, nonfinite, empty strings, byte strings and control characters. Word-oriented `printf`, `~`, external argv and dialect-specific joins (`$"v`, `$^v`) receive projected words, while native calls receive intact typed values. An empty collection joins to one empty string. The explicit scalar conversion operations retain their existing behavior; a collection passed to `to-string` errors. A closure leaf or NUL in an external argument fails before a marker process can launch.
- [ ] Run related test targets and parser tests. Extend recursive projection to dictionary key/value traversal and canonical scalar strings; reuse the existing byte/word conversion. Validate NUL at OS argv and pathname boundaries. Preserve word boundaries without globbing projection output. Parse adjacent `*{` and `**{` only in native value positions, distinguish lone variable/literal from a producing call, and preserve once-only evaluation. Implement implicit one-level iteration without double-unpacking explicit sequences.
- [ ] Remove `words{...}` and the native `$_` operator/doubling rule. Migrate consumers to `**{...}`, `*{...}` or ordinary `$v` according to their intent. Check `_hidden=value; printf '%s\n' $_hidden` expands the ordinary variable. Do not introduce a standalone flatten operation. Update formatting, AST walking, completion tokenization and error spans.
- [ ] Run `cargo test --locked --test structured_cli --test data_runtime --test core_language --test data_formats --test analysis`; verify real argv bytes and both dialect joins. Commit unpack, projection and iteration.

### Task 6: Complete counting, structured selection and current-evaluator result binding

**Files:** `src/core/syntax.rs` (variable subscript and assignment grammar), `src/core/format.rs`, `src/core/eval.rs` (`expand`, `eval_inner`, `eval_simple`, `select`), `src/core/eval/structured.rs` (`expand_slots`, `data_assignment`, `require_result`), `src/data/operations.rs` (`path_steps`, `lookup`, `get`); tests `tests/core_language.rs`, `tests/structured_cli.rs`, `tests/data_runtime.rs`.

**Interfaces:** Share a selector function in `operations.rs` with proposed signature `pub(crate) fn select_path(value: &Value, selector: &Value, default: Option<&Value>) -> Result<Value, String>`. A flat structured selector is a path, a vector of paths is multiple independent selections. The evaluator retains rc same-level selection and range handling. Use a dedicated AST RHS form for `v={...}`; the existing `Command::Assign` continues to express assignment and temporary scope.

- [ ] Add `structured_subscripts_share_path_semantics` using the spec's cfg and verify `$cfg({{server, ports, 2}})`, `$cfg(server, ports, 2)`, `$cfg(server)(ports)(2)` and `$cfg($path)` all select typed 443. `$cfg(server active)` returns two same-level selections, `$cfg($paths)` and `get $paths $cfg` give `{{example, 443}}`. Exercise a duplicate path, empty path, quoted comma/hyphen/numeric key, null vs missing, a default for each missing path, missing path without default with no partial result, and chained selection of an intermediate vector.
- [ ] Add `count_uses_slots_and_selected_positions`: `$#*`, `$#1`, `$#*(1)`, `$#v(2)`, empty scalar/collection, null and dictionary counts. Ordinary ranges, out-of-range behavior, multi-selection and adjacent classic argument groups retain upstream behavior. Native whitespace separates successive argument groups.
- [ ] Add `group_result_assignment_is_current_scope_and_atomic`: `x=old; fn p { x=new; printf log; parse json null }; v={p}; printf '%s' $x` emits lognew, stores typed null and succeeds. `v={parse json bad || parse json '42'}` binds number 42; an all-failing group or successful resultless call leaves prior v intact. Assert status immediately after binding, group executes once, stdout is not captured, callable capture and backquote stdout capture remain distinct.
- [ ] Run focused tests. Extend the AST to preserve adjacent subscript groups and distinguish comma paths from space selection; reuse the typed selector for `get` and subscript evaluation. Keep missing values distinct from null. Route result assignments through the recoverable status/result contract from Task 2; consume one successful intact result and commit only after validation. Do not implement a structured subshell capture.
- [ ] Verify `cargo test --locked --test core_language --test structured_cli --test data_runtime --test analysis`; run parser corpus and classic range fixtures. Update all AST walkers, formatting and help metadata affected by the new syntax. Commit selection and result binding; run the full milestone test suite.

## Milestone C — functions and the native library

### Task 7: Separate named functions, variable-held callables and lexical captures

**Files:** `src/core/eval/structured.rs` (`Structured`, `Callable`, `Snapshot`, `collect_functions`, `define_callable`, `remove_callable`, `selected_callable`, `call_value`, `pin_function`), `src/core/eval.rs` (`functions`, `function_definition`, `lookup`, `execute`), `src/core/syntax.rs`, `src/core/format.rs`, `src/analysis/flow.rs`; tests `tests/structured_cli.rs`, `tests/data_runtime.rs`, `tests/core_language.rs`, `tests/native_namespaces.rs`.

**Interfaces:** A native named-definition table maps name to the existing callable ID; `Value::Function(u64)` remains an arena handle. Variable `Argument::Value(Value::Function(id))` invokes by expansion. Retain public `Shell::pin_function`, `run_pinned_function` and `run_function_value` APIs for existing extension hosts. `ref NAME` obtains a callable reference to a named definition; Task 9 gives it the final qualification. `fn NAME=VALUE` installs a named function from a callable body without captured bindings.

- [ ] Add `function_and_variable_names_coexist`: `fn greet { printf 'Hello %s\n' $1 }; greet=Alice; greet Bob; printf '%s\n' $greet` yields Hello Bob then Alice. `fn greet` deletes only the function, and assigning a lambda to a variable does not install a named function.
- [ ] Add `closure_scope_and_reference_lifetime`: `name=Alice; callback=lam{ printf '%s\n' $name }; name=Bob; fn greet=$callback; $callback; greet` prints Alice then Bob; a named dynamic reference `r={ref greet}` stays callable after redefine/delete and sees current dynamic name. Repeated calls start with fresh captured state. A nested lambda captures invocation variables; bare named calls in a lambda see active captured variables and the currently resolved named body. Invalid conversion leaves the original definition.
- [ ] Add Rust-level `pinned_and_namespace_independent_callables_remain_live`: references nested inside collections and captured closures survive collection/redefinition/deletion. Reuse the existing pinned callback and GC tests; check callback context/argument restoration after failure and actual process effects (e.g. cd in an isolated subprocess).
- [ ] Run callable tests. Move native named bindings out of the variable map; use normal command resolution and the existing callable arena. Include named definitions, captured variables, current results, retained references and host pins in GC roots; restore call/temporary frames on all outcomes. Implement named-body conversion and reference lookup under the proposed policy, preserving definition context for namespace work. Format and analyze the new `fn NAME=VALUE` syntax; classic deletion/definition grammar remains intact.
- [ ] Port consumers using `$named_function` as a reference to explicit references or direct ordinary calls. Run `cargo test --locked --test data_runtime --test structured_cli --test core_language --test native_namespaces --test completion --test themes`; include `cargo test --locked --lib core::eval::structured`. Commit function semantics.

### Task 8: Align operation interfaces, status predicates and document output (RC-05, RC-07)

**Files:** `src/data/operations.rs` (`OPERATIONS`, `operate`), `src/core/eval/structured.rs` (`structured_builtin`, `emit_document`, `data_command`), `src/help_catalog.rs`, `src/help_catalog/topics.rs`, `src/tutorial/lessons.rs`, `src/completion/catalog/rcrs.rc`; tests `tests/structured_cli.rs`, `tests/data_runtime.rs`, `tests/help.rs`, `tests/data_formats.rs`.

**Interfaces:** `update PATH FUNCTION VALUE`, `select-keys KEYS DICT`, `rename-keys RENAMES DICT`, `conj ITEM... VECTOR`; ordinary `merge`/`concat` order stays left-to-right. `to FORMAT VALUE` writes one document to stdout; `encode FORMAT VALUE` returns string data. Proposed `to --pretty rcrs VALUE` keeps the existing pretty native encoder.

- [ ] Add `data_last_direct_and_pipe_equivalence`: compare direct and `|>` output for each changed signature. `conj x y {{a}}` yields `{{a, x, y}}`; merge with repeated key uses the documented later-value precedence. Test variadic ordering, invalid arity and callback invocation; inventory all other operations for uniquely transformed data-last operands.
- [ ] Add `explicit_documents_and_status_predicates`: `v={{port: 443}}; to json $v` emits one JSON document and newline; `to rcrs $v` round-trips in new grammar; `encode json $v` returns a string with no stdout. Test pretty, unknown/missing format, output failure and invalid operands. `fn eligible { parse json false }; eligible || printf wrong; if (~ **{eligible} false) printf ok` prints only ok, with both true and false projected text cases and typed callback predicate behavior.
- [ ] Run operation tests. Update signatures and consumers together. Keep serialization on existing encode functions with explicit FORMAT, use the existing pretty encoder, and adopt Task 2's failure convention. Apply the native document version policy from Task 4 to complete documents produced by `to` and `encode`, preserving inline encodings such as preference values. Replace `data test` with `~` plus the appropriate flattened predicate, `data discard` with ordinary unused-result behavior or explicit byte sink, `emit`/`data emit` with `to FORMAT`. Remove the old native entry points, and keep any classic command with the same name ordinary. Ensure all help signatures match runtime.
- [ ] Run `cargo test --locked --test structured_cli --test data_runtime --test data_formats --test help --test tutorial`. Commit operation interface migration.

### Task 9: Add native namespace lookup, imports and first-class namespaces (RC-09)

**Files:** Create `src/core/eval/namespaces.rs`. Modify `src/core/eval.rs`, `src/core/eval/structured.rs`, `src/core/syntax.rs`, `src/core/format.rs`, `src/data/mod.rs`, `src/data/operations.rs`, format adapters, `src/analysis.rs`, `src/analysis/flow.rs`, `src/help_catalog.rs`, `src/session.rs`; tests `tests/native_namespaces.rs`, `tests/data_runtime.rs`, `tests/analysis.rs`.

**Interfaces:** Proposed Rust `NamespaceId(u64)` internal identity and `Value::Namespace(u64)` evaluator-local handle. Native name resolution returns a qualified binding and keeps function and variable lookup separate. Define/read named namespaces through `namespace NAME { ... }` and `namespace NAME`. `import NAME [MEMBER...]` accepts a name or handle. A namespace snapshot exposes name, variables and functions; specific reads use the same path-selection semantics and callable handles as Tasks 6–7. Use evaluator-owned namespace tables rather than a filesystem module loader.

- [ ] Add `builtin_library_requires_import_or_qualification`: `rcrs:to json {{a, b}}` and `:to json {{a, b}}` agree; a fixture executable named `to` runs when no import exists. `import rcrs to` resolves bare to without importing get; `import rcrs` exposes all. Qualified commands and explicit executable paths remain escapes. Check classic builtin/lookup rules and escaped qualified variable spellings.
- [ ] Add `live_aliases_and_definition_context`: source a fixture within `namespace project { ... }`; import its build and root. `project:root=/srv/new-project` changes the live root alias; local `root=/tmp` shadows it; qualified assignment continues to change original. `project:root=/temp project:build` reads the temporary value then restores it. Root fallback reads and local writes work, imported functions retain their definition namespace, conflicting simultaneous imports change no alias, reimport is idempotent, stale removed member reports error. Exercise variable and function members with the same spelling and local shadowing of imported operations.
- [ ] Add `namespace_object_is_live_and_local`: `ns={namespace project}; import $ns build; namespace $ns { root=/srv/changed }`; `$ns(variables, root)` and `:get {{variables, root}} $ns` return /srv/changed. `$ns(functions, build)` invokes the same definition when bound as a callable; snapshots retain their own values, handles see later member changes. Namespace equality by identity, nested/returned/captured handle, multiword variable snapshots, builtin callable members, failed cross-evaluator handle serialization/word projection all covered.
- [ ] Add `shell_control_bindings_survive_namespace_scope` after agreeing the reserved-variable policy: active `$*` and `$status`, `path`/PATH synchronization, `ifs` substitution behavior and restoration of temporary assignments in imported functions, namespace groups, and failure paths. Confirm the proposed lambda bare-command lookup with definitions made inside a namespace and called elsewhere.
- [ ] Run namespace regressions. Implement one qualified lookup/assignment path for the namespace-aware evaluator, imports and introspection. Pin definition namespace in callable references; retain local dynamic variable frames, restore namespace and temporary binding state on failure/control flow, make imports atomic and preserve aliases as live member references. Represent namespace values as opaque shell-local identities. Handle the new variant explicitly in type inspection, equality, presentation, projection, serialization and GC traversal of namespace members.
- [ ] Migrate all remaining bare data operation callers in shipped scripts: prefer `:NAME` for self-contained extensions, or an intentional scoped `import rcrs` for a cohesive rc program. Preserve names of classic builtins, custom functions and external programs. Update `whatis`, help, completion and analysis scope facts to use the same names. Run `cargo test --locked --test native_namespaces --test data_runtime --test structured_cli --test analysis --test completion_catalog --test menu_examples --test themes`. Commit namespace feature.

### Task 10: Versioned native function inheritance and explicit structured export

**Files:** `src/core/environment.rs`, `src/main.rs` (mode-aware shell initialization), `src/core/eval.rs` (environment import/export and external launch), `src/core/eval/structured.rs`, `src/core/eval/namespaces.rs`, `src/core/format.rs`; tests `tests/native_namespaces.rs`, `tests/core_language.rs`, `tests/cli.rs`, `tests/data_runtime.rs`.

**Interfaces:** Keep existing classic `encode_words`, `decode_words`, `encode_name`, `decode_name`, `function_prefix`. Add versioned native-only environment encoding for named definitions, namespace/import context and marked, serializable values, using existing native data/definition representations and validated mode metadata. CLI `export NAME` establishes a structured export marker for the resolved qualified binding; `export -n NAME` removes it. Do not transfer evaluator-local handle IDs.

- [ ] Add `native_children_inherit_definition_grammar_and_context`: define a function with new literal, `:to`, native else, imported namespace member and dynamic variable; `$0 -c ...` runs it with correct namespace and grammar in both native dialects. Redefine/delete definition and compare future child. A lambda stored only in a variable remains local. Test classic prefix encoding separately and mode-incompatible/malformed records, ordinary names containing separators, and `--clean` ignoring callable records (including potential exit hooks).
- [ ] Add `structured_exports_follow_current_binding`: `cfg={{port: 443}}; export cfg; $0 -c ':to json $cfg'; cfg={{port: 8443}}; $0 -c ':to json $cfg'; export -n cfg` yields two documents with correct ports. A nonexported or unmarked structured value is absent in child; marked names survive ordinary rebinding and temporary qualified overwrite, absent values omitted. Failed unsupported export or failed later child launch validates before mutation/launch. Verify ordinary word variables retain classic encoding and external programs consume only valid Unix environment strings.
- [ ] Run focused inheritance tests. Make initialization know mode before decoding native records; keep classic imports independent. Version and validate records before installation, parse definitions with native grammar without invoking them, preserve definition/import context, and skip native function records on clean launch. Define the exact encoding in code comments and exercise round trips. Implement export marks scoped by qualified binding, revalidate current values before child transfer, and exclude closures/namespace values/mixed unsupported sequences. Audit all subprocess launch paths, including session callbacks and external executables.
- [ ] Run `cargo test --locked --test native_namespaces --test core_language --test cli --test data_runtime`, both reference runners and the full milestone suite. Commit native inheritance and export.

## Milestone D — Unix composition

### Task 11: Correct byte-pipeline final-stage process scope

**Files:** `src/core/eval.rs` (`pipeline`, `run_job`, `RestoreFds`, `eval_redirected_child`), `src/core/process.rs`, `src/jobs.rs`, `src/session.rs`; tests `tests/core_language.rs`, `tests/jobs.rs`, `tests/editor.rs`, `tests/cli.rs`.

**Interfaces:** `Shell::pipeline(&mut self, command: &Command) -> Result<(), Error>` keeps the same entry point. The final stage runs in the current evaluator in both native dialects and classic Plan9Port. Classic Rakitzis retains upstream fork-all scope. Native successful final-stage results survive only after aggregation of all stage outcomes. Retain existing job abstractions and scoped FD restoration.

- [ ] Add `last_pipeline_stage_scope_by_mode`: `x=old; true | { x=new }; printf '%s\n' $x` gives new in both native modes and classic Plan9Port, old in classic Rakitzis. An isolated/background pipeline retains enclosing isolation. `v={printf '%s' '{"port":443}' | :read json -}; :to json $v` binds the final data result. `v=old; v={false | :parse json '42'}` leaves v unchanged and reports pipeline failure even though the final stage has data.
- [ ] Add `parent_pipeline_restores_descriptors_and_jobs`, using existing FD and PTY harnesses: overlapping arbitrary descriptors (`|[2]`, fd-to-fd), CLOEXEC preservation, closing/restoring stdout or an initially closed fd, large writer/short reader, final-stage early failure and returned values, Ctrl-C during an internal final-stage loop and while waiting for a foreground external child, suspend/resume and next prompt. Assert bounded completion, no retained children after completion, correct status order and restoration of descriptors/terminal ownership before another command.
- [ ] Run `cargo test --locked --test core_language --test jobs --test editor --test cli` and compare classic scope against actual references. Rework pipeline coordination so producers run concurrently, final native/classic-Plan9Port internal stage uses the caller, and external final stage uses the regular coordinated job launch path. Restore descriptors on all flow/error exits, close writer ends promptly, aggregate ordered statuses, and discard failed final data. Use the existing process group and job ownership mechanisms; account for the interactive evaluator interrupt/unwind issue from the architecture review as it affects this path.
- [ ] Verify real PTY Ctrl-C and job-control cases on macOS and Linux; use timeouts only for test harnesses and cleanup, never for limiting semantic command composition. Run both reference suites. Commit pipeline process-scope correction.

### Task 12: Implement mixed pipelines and recursive structured-to-byte application (RC-06)

**Files:** `src/core/syntax.rs` (`command_inner`, `has_ungrouped_pipe`, stage redirects), `src/core/format.rs`, `src/core/eval.rs` (`pipeline`, `eval_mode`, redirections and ordinary command lookup), `src/core/eval/structured.rs` (`execute_data`, `eval_data_pipe`, result handling), `src/core/mod.rs` (`display_text`); tests `tests/structured_cli.rs`, `tests/data_runtime.rs`, `tests/core_language.rs`, `tests/jobs.rs`.

**Interfaces:** Establish one evaluator byte-output context that indicates whether a stage has a stdout destination and which FD is routed. Proposed `apply_byte_result(&mut self, boundary: ByteOutputBoundary) -> Result<(), Error>` consumes a successful pending structured result, uses `operations::project` and applies the ordinary command path until no result remains. Same application path handles a direct structured expansion. Keep result capture/data-pipe consumption separate from descriptor plumbing.

- [ ] Add `structured_byte_handoff_matches_rc_application`: `v=(seq 10); $v | wc -l` and `v={{seq, 10}}; $v | wc -l` yield 10. `:parse json '["seq",10]' | wc -l` yields 10. `fn first { yield {{second}} }; fn second { yield {{seq, 3}} }; first | wc -l` yields 3. A longer composed sequence verifies no artificial application cap. Each invocation's typed failure stops further applications, and self-returning composition responds to Ctrl-C. An empty projection follows ordinary rc empty-command behavior.
- [ ] Add `projected_lookup_error_is_contextual_and_escaped`: `v={{file1, file2}}; $v | wc -l` fails using normal lookup status and stderr identifies the attempted projected command, short escaped argv preview and explicit data/printf consumer hint. Check a command name containing ESC, invalid bytes and very long arguments; no raw terminal control and bounded preview. `cat $v | wc -l` succeeds with fixture files; literal separators and glob bytes remain argv. A valid command obtained from untrusted data deliberately executes according to this contract, so cover a benign marker and the explicit `:to json` alternative that does not execute it.
- [ ] Add `mixed_pipelines_stream_and_route_results`: test `:read json file |> :to json | wc -l` and `cat file | :read json - |> :get port |> :to json` against explicit brace grouping. Multiple data/byte transitions, left association and tighter `|>` precedence. A function that writes starting then yields a value routes nonfinal stdout to caller or an explicit log; only final data stage feeds outgoing stdout. For an ordinary byte stage, observe stdout before a later delayed structured return. Verify no unbounded stdout buffering or replay.
- [ ] Add `file_descriptor_routing_selects_application_boundary`:

  ```rc
  fn p { printf 'diagnostic\n' >[1=2]; yield {{seq, 3}} }
  v={p >[2] errors.log}
  :to json $v
  p > numbers.txt
  p >[2] /dev/null |[2] wc -l
  ```

  Assert intact v and diagnostic file, three lines in numbers.txt, and no execution of seq at the stderr-only pipe boundary. Cover stdout pipes to nonstandard receiving descriptors, fd duplication order, path projection requiring exactly one word, `/dev/null` ordinary pathname, input-only `:read json - < file` preserving its result, and simultaneous explicit result consumers plus redirections. Test failure in a recursively projected application and redirection descriptor restoration.
- [ ] Run `cargo test --locked --test structured_cli --test data_runtime --test core_language --test jobs`. Remove mixed-pipe grouping restriction, keep explicit groups equivalent, and route nonfinal data stages independently of the outgoing byte stream. Apply recursive projection and ordinary command application at stdout pipe/redirection boundaries, using an iterative loop for returned applications and checking ordinary flow/interrupt state each time. Do not evaluate projected text as source or introduce a recursion limit. Retain ordinary status, stdout, lookup behavior and redirection context for each invocation. Data-pipe/capture precedence and post-failure state follow Tasks 2 and 6.
- [ ] Verify explicit serialization, projected diagnostics, real FD routing, mixed pipeline association and PTY interruption under both native dialects. Run both classic references and full milestone suite. Commit byte/data composition.

## Milestone E — migration, tooling and candidate validation

### Task 13: Complete migration and align public documentation

**Files:** `src/config.rs`, `src/session/preferences.rs`, `src/session/{capture,preferences_browser,theme_browser,picker,prompt_program,completion_worker}.rs`, `src/completion/catalog/*.rc`, `src/themes/catalog/{prompt-programs.rc,*.rcrsdata}`, `examples/{menus,themes}/`, `docs/spec.md`, `docs/specs/{core,structured-values,data-operations,data-types,language-server,daily-driver}.md`, `docs/man/rcrs.1`, `README.md`, `src/help_catalog/`, `src/tutorial/lessons.rs`. Create `docs/native-language-migration.md`.

**Interfaces:** Existing profile initialization/loading, checked preference writes, completion/theme/menu callback interfaces and archive asset layout remain usable. The accepted explicit v1-to-v2 passive conversion and profile source-copy interface from Task 4 are the migration entry points.

- [ ] Add a copied legacy profile fixture with a v1 empty dict, nested data, user-defined function, non-UTF-8 unrelated source, comments and CRLF. Run the migration path on the copy and assert it preserves values/permissions and unrelated source; check unmodified source when conversion cannot parse or validate. Test a v2 profile reload, all v2 preference insert/update/delete paths, unknown version/legacy diagnostics, and absence of automatic source execution during migration.
- [ ] Add or update real installed-extension cases: a completion with a structured response and callable, each menu example and prompt theme with data-last operations, preferences saved and reloaded, a structured capture crossing worker transport, native child callback inheritance, and startup with an isolated migrated profile. Check literal filename bytes, menu selection state and the directory trust policy from the prior security work.
- [ ] Run `cargo test --locked --test completion_catalog --test completion --test prompt_ports --test menu_examples --test themes --test editor --test tutorial --test help --test cli` and config unit tests. Fix remaining old assumptions in Rust callback construction, assets and active entry points; use existing formats and extension APIs where their semantics still apply. Maintain passive completion/theme discovery and per-directory trust checks.
- [ ] Update normative specs to the agreed implemented contract; keep architecture review reports as historical findings. Document every source replacement, with one runnable example of ordinary words, nested collection, unpack, data/byte pipes, new indexing, result binding, `:ref`, scope conversion, import/live aliases, export and explicit serialization. Explain the deliberate implicit command application consequence of stdout boundaries and show safe explicit data transfer. Explain how to convert v1 data/preferences using the chosen interface, how to manually port executable source, and how to validate a copied profile before using it.
- [ ] Re-run the source inventory from Task 1. Distinguish historical examples/migration guidance/third-party source from live syntax. Ensure no live caller relies on obsolete `words{`, flatten-splice `$_`, old data-family/emit, old collection grammar, or implicit bare library operations. Verify help usage matches runtime and documentation, including both conditional spellings. Run the focused suites and `mandoc -T lint docs/man/rcrs.1` where available. Commit migration and documentation.

### Task 14: Complete editor, static analysis, linter and agent guidance

**Files:** `src/analysis.rs`, `src/analysis/flow.rs`, `src/lsp.rs`, `src/lsp/{text,workspace}.rs`, `src/editor/mod.rs`, `editor/emacs/rcrs-mode.el`, `editor/emacs/rcrs-mode-tests.el`, `editor/vscode/src/{analysis,extension}.ts` and language grammar files, `explainer/lab/`, `explainer/src/content/docs/`, `plugins/rcrs/skills/writing-rcrs/`, `docs/specs/language-server.md`; tests `tests/analysis.rs`, `tests/lsp.rs`, `tests/editor.rs`, `tests/help.rs`.

**Interfaces:** Retain `--check`, `--analyze` and existing LSP transport. Use existing parsed source/span and diagnostic representations for advisory lint, with no evaluation. Preserve native/classic mode selection in CLI/editor and child analysis. The browser lab consumes the same grammar or its documented shared-source adapter.

- [ ] Add `native_syntax_analysis_roundtrip`: spans, completion/signature lookup, formatting and syntax recovery for nested literal punctuation, new unpack, chained subscripts, result groups, namespaces/imports, qualified variables, and `fn NAME=VALUE`. Include partially typed delimiters, quotes, Unicode offsets, multiline Enter with backslash continuation, both native conditional spellings and classic-mode source. Parse-only checking must not execute a producing call.
- [ ] Add `structured_value_advisory_lints_are_passive`: a statically known structured reader before a stdout byte pipe/redirection yields the planned implicit-execution warning; a side-effect-free unused structured result or bare known boolean used as condition yields the advisory warning; `:to`, ordinary argv, explicit data consumers, explicit matches and stderr-only routing do not trigger unrelated warnings. Test actual diagnostic spans and severity in `--analyze` and LSP. Analyze a fixture containing marker-writing commands and verify no file, process execution or profile load. Unknown dynamic values produce no confident claim; retain normal parser diagnostics.
- [ ] Run `cargo test --locked --test analysis --test lsp --test editor --test help`. Update static flow/type and namespace lookup facts from the shared AST, add the planned lints with stable identifiers and actionable fixes, and preserve read-only bounded analysis. Update mode grammars/highlighting, completion/help signatures, editor examples, source mappings in explainer pages and the agent writing skill with the final idioms, including explicit encoding of untrusted data.
- [ ] Verify `(cd editor/vscode && npm test)`, `emacs -Q --batch -L editor/emacs -l rcrs-mode-tests.el -f ert-run-tests-batch-and-exit` where Emacs is available, and the in-repo explainer build/Wasm procedure in `explainer/README.md` and the release workflow. Run an actual editor/terminal trial for new multiline native syntax and LSP diagnostics. Record platform/tool availability and any unverified host integration explicitly. Commit tooling and lint.

### Task 15: Full native/classic matrix and installed-release rehearsal

**Files:** `tests/README.md`, `tests/run-rakitzis.sh`, `tests/run-plan9port.py`, `.github/workflows/release.yml`, `scripts/release/package.sh`, `scripts/release/smoke.py`, `scripts/release/check_site.py`, `docs/specs/trial.md`. Update packaging fixtures only where required by the revised language.

**Interfaces:** Existing four dialect/mode combinations, installed CLI, manual, completion and theme/menu assets. Release candidate validation covers the design's acceptance matrix at the actual executable and extracted archive, including startup with migrated configuration.

- [ ] Run `cargo fmt --check`, `cargo test --locked -- --test-threads=1` and `cargo build --locked --release` on macOS and Linux using the project's candidate matrix. Record full results (including PTY signal, actual external argv, descriptor and clean-launch cases), target triples and toolchain. Run the same focused status, function, namespace and byte-I/O native cases in both dialects explicitly.
- [ ] Run `./tests/run-rakitzis.sh target/release/rcrs`, `target/release/rcrs --rc-compat --check tests/upstream/plan9port/test.rc` and `python3 tests/run-plan9port.py target/release/rcrs /path/to/pinned/plan9port`. Compare commands, argv, stdout/stderr, status, environment, scope and signal/FD behavior where applicable. Resolve regressions. Record any fixture exclusion with reference evidence and the stated support contract; do not claim classic parity without executing the pinned references.
- [ ] Package the built release candidate with `scripts/release/package.sh target/release/rcrs <target-triple> <temporary-output-dir>`. Run `python3 scripts/release/smoke.py <archive>` for installation, manual, menus/themes/completions, interrupt behavior, upgrade and removal. Add an installed-language scenario that exercises structured data and a copied migrated profile. Validate the documentation build and `scripts/release/check_site.py` using the workflow's arguments.
- [ ] Conduct a separate daily interactive trial with the candidate executable and isolated/copied profile, including actual completion, prompts, job suspension, structured parsing, one command-list composition and one explicit document pipeline. Keep the user's installed shell/profile outside the test workspace unless the user explicitly requests a switch.
- [ ] Check each §8 acceptance row against named tasks/tests and release evidence. Complete the spec's open decisions in the implementation record and update language-server roadmap status based on what really shipped. Review the complete branch including documentation and migrated assets for classic behavior regressions, status/data loss, clean execution, descriptor ownership and unintended command execution.
- [ ] Commit candidate verification or necessary focused corrections. Deliver the integration branch and evidence for user review before merging or publishing. Remaining non-language architecture findings follow the separate [pre-release architectural review](../../architecture-review/README.md#suggested-revision-sequence).

---

## Spec-to-task coverage

| Design section | Tasks |
| --- | --- |
| §2 ordinary sequences, actual slot counts, structured identity | 3, 5, 6 |
| §3 contextual literals, typed scalars, document grammar | 3, 4 |
| §4 explicit unpack, recursive word boundaries, joins and removal of obsolete forms | 5, 8 |
| §5 counting, path selectors, chaining, multiple selection, iteration | 5, 6, 9 |
| §6 status, error recovery, conditional result forwarding and result binding | 2, 6, 8, 11 |
| §6 functions, references, scopes and names | 7, 9, 10 |
| §6 library argument order, namespaces, introspection and export | 8, 9, 10 |
| §6 Unix byte bridge, recursive application, mixed pipelines, redirection and final-stage scope | 11, 12 |
| §7 native conditional grammar, classic preservation and migration | 2, 3, 4, 10, 13–15 |
| §8 complete acceptance and tooling | Every task's regression tests; final matrix in 15 |

### Exit criteria

The implementation is complete when both native dialects implement the accepted specification, the pinned classic checks have documented results, shipped assets and the copied profile work with the revised syntax, static tooling reflects the implemented language, and the extracted candidate passes supported-platform smoke tests. Keep the architectural-review issue records for the remaining security, reliability, dependency, organization and broader release work. The user's approval of this plan and the remaining interface assumptions precedes implementation.
