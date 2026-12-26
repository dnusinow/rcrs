# `apkg` Trial Protocol

Repeatable manual trial scenarios for the `apkg` collaboration kit, paired with
a dual-column friction log and initial observations from building Tasks 1–6 on
`rcrs 0.3.0`.

## Automated baseline

Run the offline verification harness first (mock `fzf`, editor, clipboard, and
provider CLIs):

```sh
python3 experiments/apkg-trial/check.py --shell ./target/debug/rcrs
```

All 7 suites (`core`, `preview`, `browse`, `endpoints`, `ask`, `producers`,
`skill`) should report `PASS`.

## Repeatable trial scenarios

### 1. Companion design review

- **Goal:** Verify the prose + bundle handoff loop between an in-editor coding
  agent (with the `apkg` skill loaded) and an interactive `rcrs` shell.
- **Steps:**
  1. Ask the agent for a design review of a multi-file change using `apkg`.
  2. Confirm the reply gives 2–5 sentences of prose orientation, writes a
     schema-valid `.apkg.json` file to `$RCRS_APKG_DIR` or
     `/tmp/rcrs-apkg-<uid>` (mode `0700`), keeps any `action` dicts passive,
     and ends with `apkg open <slug>` (or `apkg open latest`).
  3. In `rcrs` (after `. ./examples/apkg/apkg.rc`), run:
     `apkg open latest`, filter to one group (`apkg filter ...`), inspect any
     referenced `script` via `apkg inspect-script`, jump to a finding with
     `apkg jump`, and hand back a subset with
     `apkg handback --note 'Focus on these first' --copy`.
  4. Paste the handback envelope back into the agent session and verify the
     next turn scopes strictly to `selected_items` + `note` without
     re-explaining dropped items.

### 2. Outer Control Room exploration

- **Goal:** Verify live `apkg ask` read-only isolation, envelope unwrapping,
  and multi-provider merging from inside `rcrs`.
- **Steps:**
  1. From `rcrs`, run `apkg ask codex 'Map the error-handling paths'`,
     `apkg ask agy 'Map the error-handling paths'`, and
     `apkg ask claude 'Map the error-handling paths'` (using `--slug` for each).
  2. Confirm each provider returns a validated v1 bundle saved in the handoff
     store, writes no workspace files, and leaves `git status` clean.
  3. Chain and merge two passes (`a={apkg ask codex '...'}`, `b={apkg ask agy '...'}`):
     `apkg merge $a $b |> apkg browse |> apkg handback --note 'Combined pass'`.
  4. Test `--no-tools` (confirm fail-closed behavior on providers without native
     tool-disabling), `--inherit-config` (confirm writes stay blocked), and a
     failing/malformed invocation (confirm `apkg:last` is untouched).

### 3. File management & directory triage

- **Goal:** Verify local no-agent producers and passive-action safety on
  realistic and awkward filenames.
- **Steps:**
  1. In a scratch directory containing spaces, apostrophes, globs (`*.txt`),
     and a leading-dash file (`-notes's file *.txt`), run:
     `apkg-dir --depth 2 . |> apkg browse |> apkg jump`.
  2. Inside a git repository, run:
     `apkg-git status |> apkg filter lam{ :get group '' $1 |> :eq? 'untracked' } |> apkg browse |> apkg jump`
     and `apkg-git log -n 10 |> apkg browse`.
  3. Run `apkg-symbols <file.rc> |> apkg browse |> apkg jump` on a file with
     functions and a syntax error.
  4. Review passive `action` dicts with `apkg preview-actions` and confirm
     neither browsing nor previewing mutates disk.

## Observation & friction log

Record date, OS, `rcrs` build, provider CLI versions, and observations for each
trial run.

| Scenario | Collaboration signal | `rcrs` language & library friction |
| --- | --- | --- |
| 1. Companion design review | *(did prose + bundle beat plain chat? did handback keep the next turn focused?)* | *(pipeline ergonomics, `fzf` UX, `:update items` readability, startup/loading friction)* |
| 2. Outer Control Room exploration | *(did `apkg ask` + `apkg merge` surface useful disagreements? was isolation trustworthy?)* | *(envelope parsing, error reporting, stderr noise, env/flag plumbing)* |
| 3. File management & directory triage | *(were awkward paths safe and clear? did passive `action` dicts help triage?)* | *(NUL/newline splitting, `~` predicates, quoting, editor jump edge cases)* |

## Initial implementation notes (live verification & `rcrs 0.3.0` observations)

These items were uncovered while implementing Tasks 1–6 against mock CLIs and
should be double-checked during live runs of Trial 2.

### Live CLI items to verify online during Trial 2

- **`agy --print`:** Confirm stdin prompt delivery, exact JSON envelope keys
  (`structured_output` / `result` / `response`), and supported `--settings`
  keys in the live `agy` version (`ask.rc` currently passes `--print --sandbox
  --mode plan --disable-slash-commands --output-format json --json-schema`
  without `--settings`).
- **`claude --help` / live flags:** Confirm `--bare`, `--permission-mode plan`,
  `--disallowedTools mcp__*,WebFetch,WebSearch`, `--no-session-persistence`,
  `--tools ''` (for `--no-tools`), `--output-format json`, and `--json-schema`
  match the installed `claude` CLI.
- **`codex` `--inherit-config` approval policy behavior:** Verify how omitting
  `-c approval_policy="never"` and `-c mcp_servers={}` under `--inherit-config`
  behaves with user config while keeping `--sandbox read-only`, and confirm the
  default strict flags (`--ignore-user-config --ignore-rules --disable
  apps|plugins|hooks|multi_agent_v2 --web-search disabled`).

### `rcrs 0.3.0` ergonomics notes observed during build

- **`lam{...}` snapshot capture vs. `{:ref fn}` dynamic-scope mutation:**
  `lam{...}` captures bindings by snapshot; when a callback needs live
  dynamic-scope behavior or mutation across calls, passing a named function
  reference via `{:ref fn}` behaves differently.
- **`env` needed for temp env vars inside `namespace`:** Passing per-command
  environment variables to helpers such as `awk` inside `namespace` blocks
  required `env 'APKG_V='^$_s awk ...` rather than inline `VAR=val cmd` prefix
  syntax.
- **`` ``($nl){...} `` dropping leading empty lines:** Command substitution
  split on `$nl` drops leading empty lines, which affected `fzf --expect`
  because pressing `Enter` emits an empty key line before the selected row.
- **`! . file.rc` vs. `if (. file.rc) { true } else { ... }`:** Branching
  directly with `if (. file.rc) { true } else { ... }` was needed for reliable
  handling of sourced-module failure compared with `! . file.rc`.
- **`~` exit-status predicates needing `:to-boolean` for `:filter`:**
  Predicates passed to `:filter` (and `apkg filter`) must yield booleans rather
  than relying on raw `~` exit status alone, so boolean conversion with
  `:to-boolean` or boolean-returning builtins like `:eq?` is required.
