# `apkg` Agent Package Collaboration Kit

Pure-`rcrs` collaboration kit built around a single `Bundle -> Bundle` pipeline
closure with zero changes to the Rust interpreter.

Every bundle is a plain `rcrs` dictionary conforming to
[bundle.schema.json](bundle.schema.json) (`schema_version: 1`, `title`,
`summary`, `kind`, `items`, plus optional `cwd`, `created_at`, `source`, and
`script`). Every producer and middle stage returns a valid bundle dictionary so
stages compose with `|>`.

## Quickstart

From the `rcrs` repository root:

```rc
. ./examples/apkg/apkg.rc
```

From any other directory:

```rc
RCRS_APKG_ROOT=/abs/path/to/examples/apkg . /abs/path/to/examples/apkg/apkg.rc
```

Or pass the kit directory explicitly as `$1`:

```rc
. /abs/path/to/examples/apkg/apkg.rc /abs/path/to/examples/apkg
```

`apkg.rc` canonicalizes `apkg:root` with `pwd -P` (so later `cd` commands still
locate `preview.rc` and schemas), sources `core.rc`, `browse.rc`,
`endpoints.rc`, `ask.rc`, and `producers.rc`, and defines the top-level `apkg`
dispatcher while preserving `apkg:last` across re-sourcing. It never edits your
`rcrc`, global harness settings, or repository `.gitignore`.

Handoff bundles are stored in `$RCRS_APKG_DIR` if set and non-empty, or
`/tmp/rcrs-apkg-<uid>` (created mode `0700`, verified non-symlink, owned by the
current user, and not group/world-writable).

## Safety Defaults

- **Read-only by default.** Browsing, previewing, editor jumps,
  `preview-actions`, `inspect-script`, and `apkg ask` do not mutate workspace
  files or auto-execute passive item `action` dicts or companion `.rc` scripts.
- **Cancel short-circuits.** Pressing `Esc`/`Ctrl-C` (or passing empty `items`)
  in `apkg browse` returns status `1`, yields no value, leaves `apkg:last`
  untouched, and stops downstream `|>` stages.
- **Adversarial names stay data.** `apkg-git status` uses
  `git status --porcelain=v1 -z` split on `$nul`; `apkg-dir` uses `find -print0`;
  `browse` round-trips selections by 1-based index; editor jumps prefix
  leading-dash paths and pass `--`.

## Pipeline Examples

### 1. Companion Mode (agent saves bundle, you browse in `rcrs`)

```rc
apkg list
apkg load latest |> apkg summary |> apkg browse |> apkg jump
```

Filter, annotate, browse, and hand selected items back to the agent:

```rc
apkg load latest \
  |> apkg filter lam{ :get group '' $1 |> :eq? 'high' } \
  |> apkg browse \
  |> apkg handback --note 'Fix these first' --copy
```

Inspect passive `action` dicts or a companion `.rc` script without running them:

```rc
apkg load latest |> apkg preview-actions
apkg load latest |> apkg inspect-script
```

### 2. Outer Control Room (`apkg ask`)

`apkg ask` runs `codex`, `agy`, `claude`, or `custom` in strict local read-only
isolation by default (disabling MCP servers, hooks, plugins, and web search
where supported); see [experiments/apkg-trial/README.md](../../experiments/apkg-trial/README.md)
for live online verification status of `agy` `--settings` isolation keys,
`claude` CLI flags, and `codex` `--inherit-config` `approval_policy`:

```rc
apkg ask codex 'Review the staged diff for edge cases' |> apkg browse |> apkg jump
```

Chain and merge independent passes from two providers:

```rc
a={apkg ask codex --slug codex-review 'Audit error handling'}
b={apkg ask agy --slug agy-review 'Audit error handling'}
apkg merge $a $b |> apkg browse |> apkg handback --note 'Combined findings'
```

Useful `apkg ask` flags:

- `--model NAME` — pass model override to the provider CLI.
- `--slug SLUG` — control the saved `.apkg.json` filename slug.
- `--stdin` — include stdin bytes as literal prompt context.
- `--inherit-config` — opt back into user MCP/config while keeping writes blocked.
- `--no-tools` — fail closed unless the provider natively enforces tool-disabling.
- `-q` / `--quiet` — suppress the stderr summary.

### 3. Local No-Agent Exploration

```rc
apkg-dir --depth 2 . |> apkg browse |> apkg jump
```

```rc
apkg-git status \
  |> apkg filter lam{ :get group '' $1 |> :eq? 'untracked' } \
  |> apkg browse \
  |> apkg jump
```

```rc
apkg-git log -n 10 |> apkg browse
```

```rc
apkg-symbols examples/apkg/core.rc |> apkg browse |> apkg jump
```

### 4. Custom Labels, Groups, Previews, and Live Actions in `browse`

```rc
apkg load latest |> apkg browse \
  --label lam{ :get label $1 } \
  --group lam{ :get group 'other' $1 } \
  --preview lam{ :get detail '' $1 } \
  --actions {{'ctrl-j': lam{ :assoc items {{ $1 }} $2 |> apkg jump }}}
```

(`ctrl-o` quick-jump is already built into `apkg browse`; custom `--actions`
callbacks receive `(item, bundle)` as `$1` and `$2`, so wrapping `$1` inside
`$2` preserves `cwd`.)

## Desugared Native `:update items` Equivalents

`apkg filter`, `apkg map`, and `apkg sort-by` are thin wrappers over native
`rcrs` `:update items`. They preserve all bundle metadata (`title`, `summary`,
`kind`, `cwd`, `source`, `script`) and are identical to calling `:update items`
directly:

| Sugar (`apkg`) | Desugared native `rcrs` |
| --- | --- |
| `apkg filter lam{ :get group '' $1 \|> :eq? 'high' } $b` | `:update items lam{ :filter lam{ :get group '' $1 \|> :eq? 'high' } $1 } $b` |
| `apkg map lam{ :assoc tagged 'yes' $1 } $b` | `:update items lam{ :map lam{ :assoc tagged 'yes' $1 } $1 } $b` |
| `apkg sort-by lam{ :get id $1 } $b` | `:update items lam{ :sort-by lam{ :get id $1 } $1 } $b` |

Pipeline form:

```rc
# With apkg sugar:
$b |> apkg filter lam{ :get group '' $1 |> :eq? 'high' } \
   |> apkg map lam{ :assoc tagged 'yes' $1 } \
   |> apkg sort-by lam{ :get id $1 }

# Exact desugared native rcrs equivalent:
$b |> :update items lam{ :filter lam{ :get group '' $1 |> :eq? 'high' } $1 } \
   |> :update items lam{ :map lam{ :assoc tagged 'yes' $1 } $1 } \
   |> :update items lam{ :sort-by lam{ :get id $1 } $1 }
```

## Commands

| Command | Purpose |
| --- | --- |
| `apkg list [--all]` | List bundles matching the current workspace (or all bundles). |
| `apkg load [latest\|SLUG\|PATH]` | Load and validate a `.apkg.json` or `.rcrsdata` bundle, updating `apkg:last`. |
| `apkg save [SLUG] [BUNDLE]` | Save a validated bundle to the handoff store and yield it unchanged. |
| `apkg summary [BUNDLE]` | Print bundle summary to stderr and yield the bundle unchanged. |
| `apkg browse [--single] [--label FN] [--group FN] [--preview FN] [--actions DICT] [BUNDLE]` | Pick items in `fzf` with lossless index round-trip. |
| `apkg open [--jump] [latest\|SLUG\|PATH]` | Shorthand for `load \|> summary \|> browse` (plus `jump`). |
| `apkg filter FN [BUNDLE]` | Filter `items` via `FN` while preserving bundle metadata. |
| `apkg map FN [BUNDLE]` | Transform `items` via `FN` while preserving bundle metadata. |
| `apkg sort-by FN [BUNDLE]` | Sort `items` by key function `FN` while preserving bundle metadata. |
| `apkg merge BUNDLE BUNDLE ...` | Merge bundles, stamping `source` and disambiguating colliding IDs. |
| `apkg each FN [BUNDLE]` | Invoke `FN` once per item in the current shell. |
| `apkg jump [--cwd DIR] [BUNDLE]` | Open item paths (and optional `line`) in the resolved editor. |
| `apkg handback [--note TEXT] [--inline\|--path] [--copy] [--no-save] [BUNDLE]` | Save/emit a handback envelope for an agent session. |
| `apkg ask PROVIDER [OPTIONS] PROMPT [BUNDLE]` | Run `codex`, `agy`, `claude`, or `custom` in read-only isolation and validate the returned bundle. |
| `apkg preview-actions [BUNDLE]` | Display passive item `action` dicts without executing them. |
| `apkg inspect-script [BUNDLE]` | Print numbered companion script lines and run `rcrs --check` without executing it. |
| `apkg-dir [--depth N] [DIR]` | Scan a directory (default depth 2, skipping `.git`) into a v1 `files` bundle. |
| `apkg-git [status\|log] [ARGS...]` | Emit a v1 `explore` bundle from `git status --porcelain=v1 -z` or `git log -n 20`. |
| `apkg-symbols FILE` | Run `rcrs --analyze FILE` and emit symbols and diagnostics with 1-based `line`. |

`apkg:resolve-editor` is also available directly to inspect the editor command
selected by `apkg jump`.

## Environment Variables

| Variable | Default / Fallback | Used By |
| --- | --- | --- |
| `RCRS_APKG_ROOT` | `$1`, existing `apkg:root`, `./examples/apkg`, `.` | `apkg.rc`, `core.rc` |
| `RCRS_APKG_DIR` | `/tmp/rcrs-apkg-<uid>` (mode `0700`) | `core.rc`, `browse.rc`, `endpoints.rc`, `ask.rc` |
| `RCRS_APKG_BIN` | `$0` (if executable), then `rcrs` on `PATH` | `core.rc`, `browse.rc`, `producers.rc` |
| `RCRS_APKG_EDITOR` | `code` on `PATH`, macOS VS Code app bundle (`/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code`), `VISUAL`, `EDITOR` | `endpoints.rc` |
| `RCRS_APKG_CLIPBOARD_CMD` | `pbcopy`, `wl-copy`, `xclip` | `endpoints.rc` |
| `RCRS_APKG_CODEX_BIN` | `codex` on `PATH` | `ask.rc` |
| `RCRS_APKG_AGY_BIN` | `agy` on `PATH` | `ask.rc` |
| `RCRS_APKG_CLAUDE_BIN` | `claude` on `PATH` | `ask.rc` |
| `RCRS_APKG_CUSTOM_CMD` | *(required when provider is `custom`)* | `ask.rc` |
| `VISUAL`, `EDITOR` | fallback after `RCRS_APKG_EDITOR`, `code` on `PATH`, and macOS VS Code app bundle | `endpoints.rc` |
