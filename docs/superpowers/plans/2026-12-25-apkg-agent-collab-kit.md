# `apkg` Agent Package Collaboration Kit Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. Before Task 1, create a new branch and isolated worktree via `superpowers:using-git-worktrees` and commit `docs/superpowers/specs/2026-12-25-apkg-agent-collab-kit-design.md` and this plan there.

**Goal:** Build the pure-`rcrs` `apkg` collaboration kit (`examples/apkg/`), its companion coding-agent skill (`plugins/rcrs/skills/apkg/`), and its trial/verification harness (`experiments/apkg-trial/`) around `Bundle -> Bundle` pipeline closure with zero Rust changes.

**Architecture:** Every `apkg` bundle is a plain `rcrs` dictionary conforming to `bundle.schema.json` (`schema_version`, `title`, `summary`, `kind`, `items`, optional `cwd`/`created_at`/`source`/`script`). Modular native `rcrs` files under `examples/apkg/` implement the handoff store, `Bundle -> Bundle` pipeline stages (including `fzf`-backed `apkg browse` with lossless index round-trip and live `--actions` lambdas), editor/handback endpoints, and strict read-only CLI adapters for `codex`, `agy`, and `claude`. An offline Python verification driver (`experiments/apkg-trial/check.py`) tests every `.rc` module with mock `fzf`, editor, clipboard, and agent-CLI stand-ins.

**Tech Stack:** Native Plan9Port `rcrs` (`target/debug/rcrs` or `rcrs` on `PATH`), `fzf` (0.76+), JSON Schema, Python 3 (test harness), Codex / Antigravity (`agy`) / Claude Code CLIs, VS Code (`code` / macOS app bundle fallback) / `$VISUAL` / `$EDITOR`.

**Spec:** `docs/superpowers/specs/2026-12-25-apkg-agent-collab-kit-design.md`

## Global Constraints

- Zero changes to the Rust interpreter, `MenuHost`, line editor, or native builtins.
- Native Plan9Port `rcrs` syntax only (`{{...}}`, `|>`, `:NAME`, `lam{...}`, `*{...}`, `**{...}`, `namespace`, `import`); every `.rc` file must pass `rcrs --check`.
- Handoff store resolution: `$RCRS_APKG_DIR` if set and non-empty; otherwise `/tmp/rcrs-apkg-<uid>` created with mode `0700` and verified owned by the current user (never `$TMPDIR`, never inside tracked git repos).
- Read-only by default: browsing, previewing, editor jumps, `preview-actions`, `inspect-script`, and `apkg ask` must never mutate workspace files or auto-execute passive `action` dicts or companion `.rc` scripts.
- Strict local read-only isolation by default in `apkg ask` (disable MCP servers, hooks, plugins, web search where CLI supports it); `--inherit-config` opts back in while keeping writes blocked; `--no-tools` fails closed on providers that cannot enforce tool-disabling natively.
- No silent edits to the user's `rcrc` startup file, global harness settings, or target repository `.gitignore`.
- Every `apkg` producer and middle stage returns a valid bundle dictionary (`Bundle -> Bundle` closure); bare item vectors are auto-wrapped on entry; `apkg:last` caches only the latest bundle for standalone interactive follow-ups and never overrides explicit arguments.
- Docs and skill references must show the desugared native `:update items` equivalents alongside `apkg filter`, `apkg map`, and `apkg sort-by`.

## Review Focus

1. **Adversarial filenames and item text** (`-starts-with-dash's file *.txt`, embedded tabs/newlines in `label`/`detail`, `$(touch /tmp/pwned)` in `path`/`label`): `fzf` input formatting, preview rendering, and editor jumps must never execute shell metacharacters, break tab-delimited columns, or misparse leading-dash paths as flags. *(Pinned in Tasks 2, 3, and 4.)*
2. **Untrusted or symlinked handoff store under `/tmp`:** If `/tmp/rcrs-apkg-<uid>` is a symlink, owned by another UID, or group/world-writable, `apkg:store-dir` must refuse to read or write it and fail with a clear diagnostic. *(Pinned in Task 1.)*
3. **Malformed output, envelope wrapping, or nonzero exit from `apkg ask`:** When a provider CLI prints stderr warnings, wraps the bundle inside a JSON envelope (e.g., `agy`/`claude` `--output-format json`), returns malformed JSON, omits required fields, or exits nonzero, `apkg ask` must fail cleanly without overwriting `apkg:last` or saving a corrupt `.apkg.json`. *(Pinned in Task 5.)*
4. **Cancel (`Esc`/`Ctrl-C`) or empty `items` in `apkg browse` inside a `|>` pipeline:** Must return nonzero status (`1`), yield no value, leave `apkg:last` untouched, and short-circuit downstream stages (`apkg jump`, `apkg handback`, `apkg each`) without side effects. *(Pinned in Task 3.)*
5. **Cross-directory relative paths and missing `path` fields:** When a bundle loaded via `--all` has `cwd: /other/repo` and is piped into `apkg jump` from another directory, relative paths must resolve against `--cwd`, then bundle `cwd`, then `$PWD`; items without `path` are skipped, warning only if zero openable paths remain. *(Pinned in Task 4.)*

---

### Task 1: Bundle Schemas, Handoff Store, Core Bundle Algebra, and Test Harness Scaffold

**Files:**
- Create: `examples/apkg/bundle.schema.json`
- Create: `examples/apkg/bundle.strict.schema.json`
- Create: `examples/apkg/core.rc`
- Create: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: Native `rcrs` binary (`target/debug/rcrs` or `--shell`), POSIX utilities (`id`, `stat`, `mkdir`, `chmod`, `date`, `ls`).
- Produces:
  - `examples/apkg/bundle.schema.json` (canonical v1 schema; `additionalProperties: true` on items) and `examples/apkg/bundle.strict.schema.json` (strict schema variant for OpenAI/Codex `--output-schema` where `additionalProperties: false` and optional fields are nullable).
  - `namespace apkg` variables & functions in `examples/apkg/core.rc`:
    - `apkg:root` — canonicalized absolute path to `examples/apkg/` resolved at load time from `$RCRS_APKG_ROOT`, else `./examples/apkg` (if `core.rc` exists there), else `.` (if `core.rc` exists there); fails with a clear diagnostic if none matches (note: `rcrs` keeps `$0` as the shell binary inside sourced files, so `$apkg:root` is the single source of truth for locating `preview.rc` and schema files after `cd`).
    - `apkg:last` — session-cached latest bundle dict (initialized to `{{:}}`).
    - `apkg:store-dir` — resolves `$RCRS_APKG_DIR` or `/tmp/rcrs-apkg-<uid>`, ensures mode `0700`, verifies non-symlink + current-UID ownership + no group/other write bits, yields path string.
    - `apkg:ensure-bundle INPUT` — validates a bundle dict (requires `schema_version` = 1, `title`, `summary`, `kind`, vector `items` with `id` and `label` per item) OR auto-wraps a bare vector of dicts into a minimal v1 bundle (`kind: generic`, `cwd: $PWD`, synthesized 1-based string `id` and fallback `label` from `label`/`path`/`id`); fails nonzero on invalid input.
    - `apkg:save [SLUG] [BUNDLE]` — writes `<YYYYMMDD-HHMMSS>-<slug>.apkg.json` (filling `created_at` if missing) to `apkg:store-dir`, yields `BUNDLE` unchanged.
    - `apkg:list [--all]` — scans `*.apkg.json` in `apkg:store-dir`, filters to current workspace (`cwd` matches or is ancestor/descendant) unless `--all`, yields vector of metadata dicts (`slug`, `path`, `created_at`, `kind`, `title`, `count`, `cwd`).
    - `apkg:load [latest|SLUG|PATH]` — loads and validates JSON or `.rcrsdata`, updates `apkg:last`, yields bundle dict.
    - `apkg:summary [BUNDLE]` — prints `title`, `kind`, `summary`, item count, and optional `script` path to stderr; yields `BUNDLE` unchanged.
    - `apkg:filter FN [BUNDLE]`, `apkg:map FN [BUNDLE]`, `apkg:sort-by FN [BUNDLE]` — thin `:update items` sugar stages (`Bundle -> Bundle`), preserving all bundle metadata.
    - `apkg:merge BUNDLE ...` — merges items across 2+ bundles, preserving/stamping each item's `source` from its parent bundle and disambiguating colliding item `id`s; yields combined bundle dict.
    - `apkg:each FN [BUNDLE]` — runs `FN $item` in current evaluator for each item in `BUNDLE` (defaulting to `apkg:last`).
    - `apkg:preview-actions [BUNDLE]` — prints read-only dry-run summary of passive `action` dicts (never executes them).
    - `apkg:inspect-script [BUNDLE]` — prints attached `script` file with line numbers and runs `rcrs --check` on it without executing it.

- [ ] **Step 1: Write failing tests in `experiments/apkg-trial/check.py` for Task 1**

Create `experiments/apkg-trial/check.py` with a `--only` filter flag (supporting `core`, `browse`, `endpoints`, `ask`, `producers`, `skill`, `all`) and `test_core(shell)`:
- Asserts `examples/apkg/bundle.schema.json` and `examples/apkg/bundle.strict.schema.json` parse as valid JSON and define `schema_version`, `title`, `summary`, `kind`, `items` (and strict sets `additionalProperties: false`).
- Runs `rcrs --check examples/apkg/core.rc`.
- Exercises `apkg:save` -> `apkg:list` (workspace match vs `--all` from another dir) -> `apkg:load latest` -> `apkg:summary` (stderr text + unchanged bundle returned).
- Exercises bare-vector auto-wrapping via `apkg:ensure-bundle` and rejection of malformed bundles (missing `summary` or non-vector `items`).
- Exercises `apkg:filter`, `apkg:map`, `apkg:sort-by` (confirming metadata `title`/`summary`/`cwd` survive and results match desugared `:update items`), `apkg:merge` (two bundles from `codex` and `agy` with colliding item `id: "1"` retain distinct IDs and `source` tags), and `apkg:each` (runs lambda in parent shell preserving spaces/dashes/apostrophes).
- Exercises `apkg:preview-actions` (outputs passive action description without running the command) and `apkg:inspect-script` (prints numbered lines + syntax-checks script without running a side-effecting payload).
- **Review Focus #2 test:** Creates a symlink at `$RCRS_APKG_DIR` pointing to a target dir, and separately creates a directory with mode `0777`; asserts `apkg:store-dir` fails nonzero with a diagnostic and does not read or write through the unsafe path.

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only core`
Expected: FAIL (missing schema files and `examples/apkg/core.rc`).

- [ ] **Step 3: Create `examples/apkg/bundle.schema.json` and `examples/apkg/bundle.strict.schema.json`**

Write both JSON Schema files matching Section 1 of the spec:
- `bundle.schema.json`: root `type: object`, required `["schema_version", "title", "summary", "kind", "items"]`, `schema_version` const `1`, `kind` enum `["review", "explore", "files", "options", "generic"]`, optional `cwd`, `created_at`, `source`, `script`; item required `["id", "label"]`, optional `group`, `detail`, `path`, `line` (integer ≥ 1), `end_line` (integer ≥ 1), `action` (object), `tags` (array of strings), `additionalProperties: true` on items.
- `bundle.strict.schema.json`: OpenAI/Codex strict-mode compatible schema (`additionalProperties: false` on root, items, and `action`, all keys in `required`, optional fields typed as `[<type>, "null"]`, `action` having nullable `op`, `from`, `to`, `argv`).

- [ ] **Step 4: Implement `examples/apkg/core.rc`**

Implement `namespace apkg` with every function in the Task 1 Interfaces block:
- `apkg:store-dir`: reject symlink (`test -L`), check owner UID against `id -u` and mode bits (no group/other write) via portable `stat` (macOS `stat -f '%u %Lp'` / Linux `stat -c '%u %a'`), create with `mkdir -p` + `chmod 700` when absent.
- `apkg:filter`, `apkg:map`, `apkg:sort-by`: implemented as 2-line `:update items` wrappers over `:filter`, `:map`, `:sort-by` (calling `apkg:ensure-bundle` first).
- `apkg:inspect-script`: locate `rcrs` via `$0` (or `$RCRS_APKG_BIN` fallback) to run `--check` on the referenced script file without executing it.

- [ ] **Step 5: Run test to verify it passes**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only core`
Expected: `PASS core` (exit 0).

- [ ] **Step 6: Commit**

```bash
git add -- examples/apkg/bundle.schema.json examples/apkg/bundle.strict.schema.json examples/apkg/core.rc experiments/apkg-trial/check.py
git commit -m "Add apkg bundle schemas, handoff store, and core pipeline algebra"
```

---

### Task 2: Safe Snapshot Preview Helper (`examples/apkg/preview.rc`)

**Files:**
- Create: `examples/apkg/preview.rc`
- Modify: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: Bundle/items snapshot file written by `apkg:browse` as a native `.rcrsdata` or JSON document (`{{cwd: ..., items: {{...}}, previews: {{...}}}}`).
- Produces:
  - Standalone executable `rcrs` script `examples/apkg/preview.rc` invoked as `rcrs examples/apkg/preview.rc SNAPSHOT_PATH INDEX` (where `INDEX` is a 1-based positive integer).
  - Never interpolates item fields into shell commands; reads item `INDEX` via `:read`, renders `label`, `group`, `tags`, `detail`, passive `action`, precomputed custom preview text (if present in `previews`), and—when `path` is present—a bounded line excerpt around `line`/`end_line` (resolving relative paths against snapshot `cwd`).

- [ ] **Step 1: Add failing `test_preview` to `experiments/apkg-trial/check.py`**

Add `--only preview` covering:
- `rcrs --check examples/apkg/preview.rc`.
- Rendering a snapshot item with `group`, `tags`, `detail`, `action`, and `path` + `line`/`end_line` resolved relative to snapshot `cwd` (asserting the target lines appear with line numbers).
- Rendering a precomputed custom preview entry from `previews` (and named preview function override when passed as optional 3rd arg).
- **Review Focus #1 test:** Snapshot containing an item whose `path` is `-evil's $(touch marker) *.txt` and whose `label`/`detail` contain tabs, newlines, and `$(touch marker2)`: asserts exact text renders, file contents are read safely, and neither `marker` nor `marker2` is created.
- Invalid or out-of-range index returns nonzero cleanly with a diagnostic on stderr.

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only preview`
Expected: FAIL (missing `examples/apkg/preview.rc`).

- [ ] **Step 3: Implement `examples/apkg/preview.rc`**

Implement `examples/apkg/preview.rc` reading `SNAPSHOT_PATH` via `:read json` (or `:read rcrs`), indexing `items` by validated positive integer `$2`, printing structured metadata sections, and reading bounded file excerpts using safe positional arguments (never `eval` or unquoted path expansion; normalize leading-dash relative paths to `./$path` before passing to `sed`/`nl`/`awk`).

- [ ] **Step 4: Run test to verify it passes**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only preview`
Expected: `PASS preview` (exit 0).

- [ ] **Step 5: Commit**

```bash
git add -- examples/apkg/preview.rc experiments/apkg-trial/check.py
git commit -m "Add safe snapshot-based apkg preview helper"
```

---

### Task 3: Interactive `apkg browse` and `apkg open` (`examples/apkg/browse.rc`)

**Files:**
- Create: `examples/apkg/browse.rc`
- Modify: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: `apkg:root`, `apkg:ensure-bundle`, `apkg:load`, `apkg:summary`, `apkg:last`, `apkg:store-dir` (Task 1); `$apkg:root^'/preview.rc'` (Task 2); optional `apkg:jump` hook (Task 4, resolved dynamically at call time so `ctrl-o` calls `apkg:jump` when loaded).
- Produces:
  - `apkg:browse [OPTIONS] [BUNDLE]` in `examples/apkg/browse.rc`:
    - Options: `--single`, `--label FN`, `--group FN`, `--preview FN`, `--actions DICT` (map of `fzf` key names to `lam{...}` callables).
    - Writes private `0600` temp snapshot (cleaned up on exit/cancel), sends sanitized single-line display rows `<index>\t<group>\t<label>` (stripping/escaping `\t`/`\n` in display text only!) to `fzf` with `--delimiter $tab --with-nth 2.. --accept-nth 1`, `--preview` invoking `preview.rc`, and `--expect` including `ctrl-o` plus keys from `--actions`.
    - When a key from `--actions` (or `ctrl-o`) is pressed, executes the corresponding `rcrs` callable **in the parent evaluator** with the highlighted item (and bundle context) and re-enters the `fzf` loop unless the action explicitly signals exit.
    - When accepted (`Enter`), maps returned 1-based indices back to the **exact original intact `rcrs` item dicts** (preserving all extra fields, newlines, tabs, and special characters), updates `apkg:last`, and yields a **filtered bundle dict** retaining `title`, `summary`, `cwd`, `source`, `script`.
    - When canceled (`Esc`/`Ctrl-C`) or `items` is empty, returns status `1`, leaves `apkg:last` unchanged, and yields no value.
  - `apkg:open [--jump] [latest|SLUG|PATH]` — runs `apkg:load |> apkg:summary |> apkg:browse` (and pipes to `apkg:jump` if `--jump` is passed).

- [ ] **Step 1: Add failing `test_browse` to `experiments/apkg-trial/check.py`**

Add `--only browse` using a mock `fzf` script on `PATH` (recording exact argv + stdin rows and replaying scripted key/index outputs):
- `rcrs --check examples/apkg/browse.rc`.
- Multi-select round-trip: bundle with 3 items (including extra custom key `custom_meta: {nested: 42}` and Review Focus #1 item with spaces, apostrophes, leading dash, embedded tab and newline in `label`/`detail`) -> mock `fzf` selects indices `1` and `3` -> asserts returned value is a valid bundle retaining `title`, `summary`, `cwd`, and exact intact item dicts 1 and 3 (including `custom_meta` and original unescaped `label`/`detail`), and `apkg:last` is updated.
- Custom callable hooks: `--label lam{ ... }`, `--group lam{ ... }`, `--preview lam{ ... }` (lexical closure capturing an outer variable—asserts precomputed text lands in the snapshot passed to `preview.rc`), and `--actions {{'ctrl-x': lam{ ... }}}` (mock `fzf` returns `ctrl-x` then `Enter`; asserts the parent-shell lambda ran with lexical closure access and saw the highlighted item before returning to the picker).
- **Review Focus #4 test:** Mock `fzf` exits `130` (Esc/cancel), AND separately a bundle with empty `items: []`: asserts `apkg:browse |> apkg:each lam{ echo RAN }` exits nonzero, never prints `RAN`, and leaves a previously stored `apkg:last` untouched.
- Temporary snapshot file is removed after both accept and cancel.

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only browse`
Expected: FAIL (missing `examples/apkg/browse.rc`).

- [ ] **Step 3: Implement `examples/apkg/browse.rc`**

Implement `apkg:browse` and `apkg:open` with the lossless 1-based index round-trip, display-row tab/newline sanitization, snapshot creation/cleanup, `--preview` lexical-closure precomputation (for up to 200 items, or named-function pass-through), and the `fzf --expect` loop for live parent-evaluator `--actions` lambdas.

- [ ] **Step 4: Run test to verify it passes**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only browse`
Expected: `PASS browse` (exit 0).

- [ ] **Step 5: Commit**

```bash
git add -- examples/apkg/browse.rc experiments/apkg-trial/check.py
git commit -m "Add Bundle-preserving apkg browse and open with lambda hooks"
```

---

### Task 4: Editor Jump and Handback Endpoints (`examples/apkg/endpoints.rc`)

**Files:**
- Create: `examples/apkg/endpoints.rc`
- Modify: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: `apkg:ensure-bundle`, `apkg:store-dir`, `apkg:last` (Task 1).
- Produces:
  - `apkg:resolve-editor` — resolves `$RCRS_APKG_EDITOR` -> `code` on `PATH` -> `/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code` (when executable) -> `$VISUAL` -> `$EDITOR`; yields `{{bin: ..., style: vscode|generic}}`.
  - `apkg:jump [--cwd DIR] [BUNDLE]` — resolves relative `path` fields against `--cwd`, then bundle `cwd`, then `$PWD`; skips items without `path`; warns and returns nonzero if zero openable paths remain; launches resolved editor passing paths as separate literal arguments (`code -g -- <abs_path>:<line>` or `code -g <abs_path>:<line>` when path is normalized absolute, and `<bin> +<line> -- <abs_path>` / `<bin> -- <abs_path>` for generic editors). Defaults to `apkg:last` when `BUNDLE` omitted.
  - `apkg:handback [--note TEXT] [--inline|--path] [--copy] [--no-save] [BUNDLE]` — builds handback dict `{{schema_version: 1, note: ..., source_bundle: {{title: ..., kind: ..., cwd: ..., source: ...}}, selected_items: ...}}`; saves `<timestamp>-<slug>.handback.json` in `apkg:store-dir` unless `--no-save`; emits compact inline JSON block when encoded size ≤ 4096 bytes and saved file path reference when > 4096 bytes (`--inline` / `--path` override); copies the emitted output via `pbcopy`/`wl-copy`/`xclip` (or `$RCRS_APKG_CLIPBOARD_CMD`) when `--copy` is set. Defaults to `apkg:last` when `BUNDLE` omitted.

- [ ] **Step 1: Add failing `test_endpoints` to `experiments/apkg-trial/check.py`**

Add `--only endpoints` using mock editor and mock clipboard recorders:
- `rcrs --check examples/apkg/endpoints.rc`.
- **Review Focus #1 & #5 test:** Bundle with `cwd: /other/repo` containing items with (a) relative path `-dash's file *.rs` + `line: 42`, (b) absolute path with spaces, (c) missing `path` field; invoked from a different working directory -> asserts mock `code` recorder receives exact literal resolved absolute paths (`-g` + `<abs>:42`, `<abs2>`) without globbing or option injection, and skips the pathless item. Also tests `--cwd` override and all-pathless bundle returning nonzero with warning.
- Standalone `apkg:jump` and `apkg:handback --note 'focus here'` using `apkg:last` when no bundle argument is passed.
- `apkg:handback` inline threshold: small selection (≤ 4096 bytes) saves `.handback.json` AND prints inline JSON; large selection (> 4096 bytes) saves `.handback.json` AND prints path reference; `--inline`, `--path`, `--no-save`, and `--copy` (verified via mock clipboard recorder) each behave as specified.

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only endpoints`
Expected: FAIL (missing `examples/apkg/endpoints.rc`).

- [ ] **Step 3: Implement `examples/apkg/endpoints.rc`**

Implement `apkg:resolve-editor`, `apkg:jump`, and `apkg:handback` following the exact resolution order, safe absolute-path normalization for leading-dash paths, 4096-byte inline threshold, and clipboard detection (`$RCRS_APKG_CLIPBOARD_CMD`, `pbcopy`, `wl-copy`, `xclip`).

- [ ] **Step 4: Run test to verify it passes**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only endpoints`
Expected: `PASS endpoints` (exit 0).

- [ ] **Step 5: Commit**

```bash
git add -- examples/apkg/endpoints.rc experiments/apkg-trial/check.py
git commit -m "Add apkg jump and handback endpoints with safe path resolution"
```

---

### Task 5: Outer Control Room Agent Adapters (`examples/apkg/ask.rc`)

**Files:**
- Create: `examples/apkg/ask.rc`
- Modify: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: `apkg:root`, `$apkg:root^'/bundle.schema.json'`, `$apkg:root^'/bundle.strict.schema.json'`, `apkg:ensure-bundle`, `apkg:save`, `apkg:summary`, `apkg:last` (Task 1).
- Produces:
  - `apkg:ask PROVIDER [OPTIONS] PROMPT [BUNDLE]` in `examples/apkg/ask.rc`:
    - `PROVIDER`: `codex`, `agy`, `claude`, or `custom`.
    - Options: `-q`/`--quiet` (suppress automatic stderr `summary`), `--inherit-config` (opt in to normal user MCP/hooks/plugins/web while keeping writes blocked), `--no-tools` (fail closed if provider cannot enforce tool-disabling natively), `--stdin` (include stdin bytes in prompt context), `--model MODEL`, `--slug SLUG`.
    - When piped an incoming `BUNDLE` via `|>`, encodes it with `:encode json` and includes it in the prompt context so the agent acts as a middle `Bundle -> Bundle` stage.
    - Enforces strict local read-only flags by default per spec Section 3:
      - `codex` (overridable via `$RCRS_APKG_CODEX_BIN`): uses `bundle.strict.schema.json`, `--sandbox read-only --ephemeral --skip-git-repo-check --ignore-user-config --ignore-rules --disable apps --disable plugins --disable hooks --disable multi_agent_v2 --web-search disabled -c 'approval_policy="never"' -c 'mcp_servers={}' --output-schema <strict-schema> -o <outfile> --color never -`. Fails closed on `--no-tools` unless verified enforceable (for Codex CLI, fail closed unless `--disable shell_tool` plus no-read-tools flag is verified, or document/pin exact flag check).
      - `agy` (overridable via `$RCRS_APKG_AGY_BIN`): uses `--print --sandbox --mode plan --disable-slash-commands --output-format json --json-schema <schema>`; extracts the structured bundle from `agy`'s JSON output envelope; fails closed on `--no-tools`.
      - `claude` (overridable via `$RCRS_APKG_CLAUDE_BIN`): uses `--bare --print --permission-mode plan --disallowedTools 'mcp__*,WebFetch,WebSearch' --no-session-persistence --output-format json --json-schema <schema>`; adds `--tools ''` for `--no-tools`; drops `--bare`/`--disallowedTools` for `--inherit-config`.
      - `custom` (`$RCRS_APKG_CUSTOM_CMD`): pipes prompt on stdin, reads bundle JSON from stdout; fails closed on `--no-tools`.
    - Stamps `source: <provider>` and `cwd: $PWD` if absent, validates via `apkg:ensure-bundle`, saves to handoff store via `apkg:save`, updates `apkg:last`, prints `apkg:summary` to stderr unless `-q`, and yields the bundle dict.

- [ ] **Step 1: Verify live `codex` and `agy` JSON output envelope shapes**

Run a quick read-only probe (or inspect CLI `--help` / dry output) if credentials/network permit, and record the exact verified envelope keys (`structured_output` / `result` / raw JSON object) so `ask.rc`'s envelope extractor handles raw bundle JSON as well as `result` / `structured_output` / `response` wrapper envelopes cleanly.

- [ ] **Step 2: Add failing `test_ask` to `experiments/apkg-trial/check.py`**

Add `--only ask` using mock `codex`, `agy`, `claude`, and `custom` binaries recording exact argv and stdin:
- `rcrs --check examples/apkg/ask.rc`.
- Verifies exact default strict-isolation flags for `codex`, `agy`, and `claude`, and verifies `--inherit-config` drops the MCP/config restrictions while keeping read-only/plan mode.
- Verifies `--no-tools`: succeeds with `--tools ''` on `claude`, and **fails closed** (nonzero, diagnostic on stderr, mock CLI never invoked) on `agy` and `custom`.
- Verifies mid-pipeline `Bundle -> Bundle` mode (`apkg:load ... |> apkg:ask codex 'refine'`): asserts incoming bundle JSON appeared in the prompt sent to mock `codex`, returned bundle is saved to handoff store, `summary` printed to stderr (and suppressed with `-q`), `apkg:last` updated, and `|> :get summary` yields exact summary string.
- Verifies envelope extraction for wrapped JSON (`{"result": ...}` / `{"structured_output": ...}`) and nullable fields from `bundle.strict.schema.json`.
- **Review Focus #3 test:** Mock CLI (a) writes noisy warnings to stderr alongside valid JSON (must still succeed), (b) returns invalid JSON, (c) returns JSON missing `summary`/`items`, (d) exits nonzero: cases (b)–(d) must fail nonzero without overwriting a prior `apkg:last` or leaving a new `.apkg.json` file in `apkg:store-dir`.

- [ ] **Step 3: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only ask`
Expected: FAIL (missing `examples/apkg/ask.rc`).

- [ ] **Step 4: Implement `examples/apkg/ask.rc`**

Implement `apkg:ask` and envelope extraction/normalization helpers cleanly in `examples/apkg/ask.rc`.

- [ ] **Step 5: Run test to verify it passes**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only ask`
Expected: `PASS ask` (exit 0).

- [ ] **Step 6: Commit**

```bash
git add -- examples/apkg/ask.rc experiments/apkg-trial/check.py
git commit -m "Add strict read-only apkg ask adapters for codex, agy, claude, and custom"
```

---

### Task 6: Local Starter Producers, Entry-Point Loader, and Kit Documentation

**Files:**
- Create: `examples/apkg/producers.rc`
- Create: `examples/apkg/apkg.rc`
- Create: `examples/apkg/README.md`
- Modify: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: `examples/apkg/core.rc`, `browse.rc`, `endpoints.rc`, `ask.rc` (Tasks 1–5).
- Produces:
  - `examples/apkg/producers.rc`:
    - `apkg-dir [--depth N] [DIR]` — scans directory (default depth 2, skipping `.git`) into a v1 `files` bundle with `path`, `group` (directory or extension), and size/type in `detail`.
    - `apkg-git [status|log] [ARGS...]` — emits a v1 `explore` bundle from `git status --porcelain=v1 -z` (preserving spaces/dashes/apostrophes via `$nul` splitting!) or `git log -n 20`.
    - `apkg-symbols FILE` — runs `rcrs --analyze FILE` and emits a v1 `explore` bundle of symbols and diagnostics with `path` and 1-based `line`.
  - `examples/apkg/apkg.rc`:
    - Sourced via `. ./examples/apkg/apkg.rc` (from repo root) or `RCRS_APKG_ROOT=/path/to/examples/apkg . /path/to/examples/apkg/apkg.rc` (from any directory); resolves and canonicalizes `apkg:root` (checking `$RCRS_APKG_ROOT`, optional `$1`, `./examples/apkg`, and `.`), sources `core.rc`, `browse.rc`, `endpoints.rc`, `ask.rc`, `producers.rc`, and defines the top-level `fn apkg { ... }` subcommand dispatcher (`list`, `load`, `save`, `summary`, `browse`, `open`, `filter`, `map`, `sort-by`, `merge`, `each`, `jump`, `handback`, `ask`, `preview-actions`, `inspect-script`).
  - `examples/apkg/README.md`:
    - Quickstart (`. ./examples/apkg/apkg.rc`), pipeline examples (Companion, Outer Control Room, and no-agent local exploration), explicit side-by-side desugared native `:update items` equivalents for `apkg filter` / `apkg map` / `apkg sort-by`, and environment variable reference.

- [ ] **Step 1: Add failing `test_producers` to `experiments/apkg-trial/check.py`**

Add `--only producers`:
- Runs `rcrs --check` on `examples/apkg/producers.rc` and `examples/apkg/apkg.rc`.
- Sources `examples/apkg/apkg.rc` from a different working directory (with `RCRS_APKG_ROOT` set) and also from the repo root followed by `cd` elsewhere; verifies `$apkg:root` remains valid and `apkg` dispatches cleanly across `load`, `filter`, `map`, `browse`, `jump`, `handback`, `ask`.
- Exercises `apkg-dir` on a temp directory containing `-weird's file.txt` and nested files (asserts valid v1 bundle, skips `.git`).
- Exercises `apkg-git status` and `apkg-git log` on a temp git repo with modified/untracked files including spaces and apostrophes (asserts valid v1 bundle and exact intact `path` values).
- Exercises `apkg-symbols` on a sample `.rc` file containing functions and a diagnostic (asserts valid v1 bundle with `path` and positive integer `line`).
- Verifies end-to-end composed pipeline: `apkg-git status |> apkg filter ... |> apkg browse |> apkg jump` using mock `fzf` and mock editor.

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only producers`
Expected: FAIL (missing `producers.rc` and `apkg.rc`).

- [ ] **Step 3: Implement `examples/apkg/producers.rc`, `examples/apkg/apkg.rc`, and `examples/apkg/README.md`**

Write the three starter producers (using `git status --porcelain=v1 -z` with NUL splitting for filename safety), the `apkg.rc` loader + `fn apkg` dispatcher, and `examples/apkg/README.md` with the required desugared `:update items` examples.

- [ ] **Step 4: Run test to verify it passes**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only producers`
Expected: `PASS producers` (exit 0).

- [ ] **Step 5: Commit**

```bash
git add -- examples/apkg/producers.rc examples/apkg/apkg.rc examples/apkg/README.md experiments/apkg-trial/check.py
git commit -m "Add apkg starter producers, loader dispatcher, and usage docs"
```

---

### Task 7: Companion Agent Skill (`plugins/rcrs/skills/apkg/`) and Trial Protocol

**Files:**
- Create: `plugins/rcrs/skills/apkg/SKILL.md`
- Create: `plugins/rcrs/skills/apkg/references/bundle-contract.md`
- Create: `experiments/apkg-trial/README.md`
- Modify: `plugins/rcrs/README.md`
- Modify: `plugins/rcrs/plugin.json`
- Modify: `plugins/rcrs/.claude-plugin/plugin.json`
- Modify: `experiments/apkg-trial/check.py`

**Interfaces:**
- Consumes: `examples/apkg/bundle.schema.json`, handoff store contract (`/tmp/rcrs-apkg-<uid>` / `$RCRS_APKG_DIR`), `apkg` CLI surface (Tasks 1–6).
- Produces:
  - `plugins/rcrs/skills/apkg/SKILL.md`: YAML frontmatter (`name: apkg`, `description: ...`) + concise agent instructions covering:
    1. When to use (design reviews, codebase tours, multi-file findings, directory/file triage, explicit `apkg` requests).
    2. **Prose + data bundle together:** Always provide a concise prose orientation in chat AND write a schema-valid `.apkg.json` to `$RCRS_APKG_DIR` or `/tmp/rcrs-apkg-<uid>` (mode `0700`).
    3. Optional live read-only `.rc` exploration script (verified with `rcrs --check`, referenced in `script`, never auto-run).
    4. End reply with copyable one-line `apkg open <slug>` (or `apkg open latest`).
    5. Consuming `.handback.json` or inline handback JSON (`selected_items` + `note` as scoped focus).
    6. Passive `action` fields only (never mutate disk without explicit human step).
  - `plugins/rcrs/skills/apkg/references/bundle-contract.md`: compact schema summary, example bundle, handback schema, and desugared `:update items` equivalents.
  - `plugins/rcrs/README.md`, `plugin.json`, `.claude-plugin/plugin.json`: document `apkg` alongside `writing-rcrs`, including Codex (`codex plugin add rcrs@rcrs-local`), Claude Code (`claude plugin install rcrs@rcrs-local`), and Antigravity (`agy plugin install ./plugins/rcrs`).
  - `experiments/apkg-trial/README.md`: the 3 repeatable trial scenarios (Companion design review, Outer Control Room exploration, File management triage) and dual-column friction log (Collaboration signal vs. `rcrs` language/library friction).

- [ ] **Step 1: Add failing `test_skill` to `experiments/apkg-trial/check.py`**

Add `--only skill`:
- Asserts `plugins/rcrs/skills/apkg/SKILL.md` exists with valid YAML frontmatter (`name: apkg`, `description:`), mentions prose + bundle pairing, `/tmp/rcrs-apkg-`, passive actions, handback consumption, and links `references/bundle-contract.md`.
- Asserts `plugins/rcrs/skills/apkg/references/bundle-contract.md` exists and contains the desugared `:update items` example.
- Asserts `plugins/rcrs/plugin.json` and `plugins/rcrs/.claude-plugin/plugin.json` parse as valid JSON, and `plugins/rcrs/README.md` documents Codex, Claude Code, and Antigravity setup for `apkg`.
- Asserts `experiments/apkg-trial/README.md` exists with all 3 trial scenarios and the dual-column observation table.
- Validates any example JSON bundle embedded in `references/bundle-contract.md` by loading it through `apkg:ensure-bundle` in `rcrs`.

- [ ] **Step 2: Run test to verify it fails**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs --only skill`
Expected: FAIL (missing `plugins/rcrs/skills/apkg/SKILL.md` and `experiments/apkg-trial/README.md`).

- [ ] **Step 3: Write the `apkg` skill, reference doc, plugin README/manifest updates, and trial guide**

Create `plugins/rcrs/skills/apkg/SKILL.md`, `plugins/rcrs/skills/apkg/references/bundle-contract.md`, and `experiments/apkg-trial/README.md`; update `plugins/rcrs/README.md`, `plugins/rcrs/plugin.json`, and `plugins/rcrs/.claude-plugin/plugin.json`.

- [ ] **Step 4: Run the full verification suite**

Run: `python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs`
Expected: `PASS core`, `PASS preview`, `PASS browse`, `PASS endpoints`, `PASS ask`, `PASS producers`, `PASS skill` (all passing, exit 0).

- [ ] **Step 5: Commit**

```bash
git add -- plugins/rcrs/skills/apkg/ plugins/rcrs/README.md plugins/rcrs/plugin.json plugins/rcrs/.claude-plugin/plugin.json experiments/apkg-trial/README.md experiments/apkg-trial/check.py
git commit -m "Add apkg companion agent skill, harness docs, and trial protocol"
```
