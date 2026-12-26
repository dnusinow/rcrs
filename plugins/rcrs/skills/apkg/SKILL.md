---
name: apkg
description: Use when delivering design reviews, codebase tours, multi-file findings, directory or file triage, or explicit apkg requests so the user gets concise prose plus a schema-valid .apkg.json bundle for rcrs. Also use when consuming an apkg handback envelope (selected_items and note).
---

# Pair prose with an `apkg` bundle for `rcrs`

Give the user both a short narrative they can read in chat and a structured
bundle they can slice, inspect, and jump from inside native `rcrs`.

## When to use

- Design reviews and audit findings across multiple files or concerns.
- Codebase tours, architecture walkthroughs, and symbol maps.
- Directory or file triage (renames, cleanups, duplicates, stale artifacts).
- Any explicit `apkg` request, or a follow-up that includes a handback envelope.

Skip `apkg` for one-line answers, single-file edits, or trivial status checks.

## Prose + data bundle together

Always emit **both** parts in the same turn:

1. **Concise prose in chat.** Write 2–5 sentences explaining what matters, how
   the findings relate, and where to look first. Never return silent JSON and
   never dump a 600-word list of paths.
2. **A schema-valid `.apkg.json` bundle.** Write it to `$RCRS_APKG_DIR` if set
   and non-empty; otherwise write it to `/tmp/rcrs-apkg-<uid>` (never
   `$TMPDIR`, never inside a tracked git repository). Ensure the directory is
   not a symlink, is owned by the current UID, is not group/world-writable, and
   has mode `0700` — if any check fails, stop and report the error instead of
   reading or writing inside it.

Name the file `<YYYYMMDD-HHMMSS>-<slug>.apkg.json` (UTC timestamp, lowercase
slug, appending `-2`, `-3`, ... on collision). Include `schema_version: 1`,
`title`, `summary`, `kind`, and `items` (each item with `id` and `label`), plus
`cwd`, `created_at`, `source`, and `script` when applicable. See the
[bundle contract](references/bundle-contract.md) for the exact v1 schema,
example bundle, handback shape, and desugared native `rcrs` pipeline forms.

## Keep `action` fields passive

Represent suggested edits, moves, deletes, or follow-up commands as passive
`action` dicts on items (for example `{"op": "move", "from": "...", "to": "..."}`).
Do not execute them automatically and never mutate workspace files without an
explicit human step. The user inspects proposed actions with
`apkg preview-actions`.

## Optional live read-only `.rc` exploration script

When a companion `rcrs` script helps the user re-query or inspect the repo live:

- Follow `writing-rcrs` hygiene: native Plan9Port `rcrs`, literal positional
  arguments, safe handling of leading-dash filenames, and read-only commands
  only.
- Verify syntax with `rcrs --check <file.rc>` before referencing it (and say
  explicitly if `rcrs` is unavailable to run the check).
- Put the script path in the bundle's `script` field.
- Never auto-run it. The user inspects it first with `apkg inspect-script`.

## End with a copyable command

Close your chat reply with a single copyable one-line command:

```rc
apkg open <slug>
```

Use `apkg open latest` when the bundle is the newest one for the current
workspace.

## Consume handback envelopes as scoped focus

When the user sends back either a `.handback.json` file path (for example
`apkg handback (6144 bytes): /tmp/rcrs-apkg-501/...handback.json`) or inline
handback JSON:

- Read `selected_items` and `note` (plus `source_bundle` for workspace context).
- Treat `selected_items` and `note` as the scoped focus for the next step.
- Do not re-explain, re-propose, or expand items the user dropped unless they
  ask.
