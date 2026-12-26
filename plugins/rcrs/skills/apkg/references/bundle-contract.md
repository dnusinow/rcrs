# `apkg` Bundle and Handback Contract (v1)

This reference matches [bundle.schema.json](../../../../../examples/apkg/bundle.schema.json)
and the runtime checks in `examples/apkg/core.rc` and
`examples/apkg/endpoints.rc`.

## Handoff store path contract

- Resolution order:
  1. `$RCRS_APKG_DIR` if set and non-empty.
  2. Otherwise `/tmp/rcrs-apkg-<uid>` (numeric UID from `id -u`).
- Never use `$TMPDIR` and never store bundles inside a tracked git repository.
- Safety checks before reading or writing:
  - Must not be a symlink.
  - Must be owned by the current UID.
  - Must not be group-writable or world-writable.
  - Enforced mode `0700` (new directories created `0700`; existing user-owned
    non-group/world-writable directories tightened to `0700`).
- Filenames (UTC timestamps):
  - Bundle: `<YYYYMMDD-HHMMSS>-<slug>.apkg.json` (collisions add `-2`, `-3`, ...).
  - Handback: `<YYYYMMDD-HHMMSS>-<slug>.handback.json` (collisions add `-2`, `-3`, ...).

## Bundle schema v1 (`bundle.schema.json`)

Every bundle is a JSON object (`rcrs` dictionary). Both root and item objects
allow extra fields (`additionalProperties: true`).

| Root field | Type | Required | Notes |
| --- | --- | --- | --- |
| `schema_version` | integer | yes | Must be `1`. |
| `title` | string | yes | Short display title. |
| `summary` | string | yes | Concise orientation shown by `apkg summary`. |
| `kind` | string | yes | One of `review`, `explore`, `files`, `options`, `generic`. |
| `items` | array | yes | Array of item objects. |
| `cwd` | string | no | Base directory for resolving relative item `path` values. |
| `created_at` | string | no | ISO-8601 UTC timestamp (filled on `apkg save` if omitted). |
| `source` | string | no | Producer name (for example `codex`, `agy`, `claude`, `local`). |
| `script` | string | no | Optional read-only `.rc` script path (never auto-executed). |

| Item field | Type | Required | Notes |
| --- | --- | --- | --- |
| `id` | string | yes | Unique identifier within the bundle (disambiguated on `merge`). |
| `label` | string | yes | Single-line summary shown in `apkg browse`. |
| `group` | string | no | Optional category/severity label. |
| `detail` | string | no | Longer explanation shown in the preview pane. |
| `path` | string | no | Relative (to `cwd`) or absolute file path for `apkg jump`. |
| `line` | integer | no | 1-based start line (`>= 1`). |
| `end_line` | integer | no | 1-based end line (`>= 1`). |
| `action` | object | no | Passive proposed action dict (inspected via `apkg preview-actions`, never auto-run). |
| `tags` | string[] | no | Optional tag list. |

`examples/apkg/bundle.strict.schema.json` is the strict variant used for
providers such as `codex` `--output-schema`: all root, item, and `action` keys
are required, optional fields allow `null`, and `additionalProperties` is
`false`. `apkg ask` strips `null` optionals before saving.

### Example v1 bundle (illustrative example)

```json
{
  "schema_version": 1,
  "title": "Store Validation Review",
  "summary": "Two findings around handoff directory checks and one cleanup suggestion.",
  "kind": "review",
  "cwd": "/tmp/example-repo",
  "created_at": "2026-12-26T14:00:00Z",
  "source": "claude",
  "script": "examples/apkg/inspect-store.rc",
  "items": [
    {
      "id": "1",
      "label": "Reject trailing-slash symlink paths",
      "group": "high",
      "detail": "Strip trailing slashes before test -L so symlinks to directories cannot slip through.",
      "path": "examples/apkg/core.rc",
      "line": 220,
      "end_line": 245,
      "tags": ["security", "store"]
    },
    {
      "id": "2",
      "label": "Archive stale scratch note",
      "group": "low",
      "detail": "Proposed move only; review with apkg preview-actions before touching disk.",
      "path": "notes/old-scratch.md",
      "action": {
        "op": "move",
        "from": "notes/old-scratch.md",
        "to": "notes/archive/old-scratch.md"
      },
      "tags": ["cleanup"]
    }
  ]
}
```

## Handback schema v1

`apkg handback` emits a v1 envelope containing the user's selected items and
note:

- `schema_version`: integer `1`.
- `note`: string (empty string if `--note` was omitted).
- `source_bundle`: `{ "title", "kind", "cwd", "source" }` (`cwd` and `source`
  are `null` when absent from the source bundle).
- `selected_items`: array of selected item dicts.

Output mode defaults to auto-inline: payloads `<= 4096` bytes are printed inline
as JSON; larger payloads print `apkg handback (<N> bytes): <path>` pointing to
the saved `.handback.json` file. Pass `--inline` or `--path` to override.

### Example v1 handback

```json
{
  "schema_version": 1,
  "note": "Fix the symlink check first; leave the scratch note for later.",
  "source_bundle": {
    "title": "Store Validation Review",
    "kind": "review",
    "cwd": "/tmp/example-repo",
    "source": "claude"
  },
  "selected_items": [
    {
      "id": "1",
      "label": "Reject trailing-slash symlink paths",
      "group": "high",
      "detail": "Strip trailing slashes before test -L so symlinks to directories cannot slip through.",
      "path": "examples/apkg/core.rc",
      "line": 220,
      "end_line": 245,
      "tags": ["security", "store"]
    }
  ]
}
```

## Desugared native `:update items` equivalents

`apkg filter`, `apkg map`, and `apkg sort-by` are thin helpers over native
`rcrs` `:update items`. They preserve all bundle metadata (`title`, `summary`,
`kind`, `cwd`, `source`, `script`) and produce the exact same result:

| `apkg` sugar | Desugared native `rcrs` |
| --- | --- |
| `apkg filter lam{ :get group '' $1 \|> :eq? 'high' } $b` | `:update items lam{ :filter lam{ :get group '' $1 \|> :eq? 'high' } $1 } $b` |
| `apkg map lam{ :assoc tagged 'yes' $1 } $b` | `:update items lam{ :map lam{ :assoc tagged 'yes' $1 } $1 } $b` |
| `apkg sort-by lam{ :get id $1 } $b` | `:update items lam{ :sort-by lam{ :get id $1 } $1 } $b` |

Pipeline form:

```rc
# With apkg helpers:
$b |> apkg filter lam{ :get group '' $1 |> :eq? 'high' } \
   |> apkg map lam{ :assoc tagged 'yes' $1 } \
   |> apkg sort-by lam{ :get id $1 }

# Exact desugared native rcrs equivalent:
$b |> :update items lam{ :filter lam{ :get group '' $1 |> :eq? 'high' } $1 } \
   |> :update items lam{ :map lam{ :assoc tagged 'yes' $1 } $1 } \
   |> :update items lam{ :sort-by lam{ :get id $1 } $1 }
```
