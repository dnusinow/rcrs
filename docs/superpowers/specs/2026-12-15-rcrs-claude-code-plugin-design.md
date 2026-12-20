# rcrs plugin for Claude Code, with language server

## Intent

The rcrs agent plugin (see the 2026-12-11 design) works only in Codex. Add
Claude Code support, and let Claude Code use `rcrs --lsp` so the agent gets
diagnostics after each edit, hover and go-to-definition without being told
to run a command. The language server predates the plugin (added Dec 5). The
Dec 11 design's "no server" meant the plugin would not ship or run one. Codex
plugins can only carry skills, so the skill used `--check` and `--analyze`.

## Goals

- One plugin serves both Codex and Claude Code, with one copy of the skill.
- In Claude Code, the language server attaches to `.rc` and `.rcrs` files.
- Install locally from this checkout, as the Codex path already does.

## Non-goals

- No change to the Codex manifests or install steps.
- No bundled `rcrs` binary; `rcrs` comes from `PATH`.
- No coverage of `rcrc` (no extension to match).
- No new MCP server, hooks or startup-file changes.

## Anti-goals

- The skill must not stop working in hosts without a language server.
  `--check` and `--analyze` stay.

## Constraints

- Extensions: `.rc` and `.rcrs`. Classic Plan 9 `.rc` scripts and Windows
  resource files are rare enough here to accept the overlap (decided by the
  user).
- Claude Code reads `.claude-plugin/` manifests; the Codex
  `plugin.json` at the plugin root is a separate file and does not conflict.

## Approaches

1. **One plugin, both manifests (chosen).** No duplication; the skill stays in
   one place.
2. A separate Claude-only plugin. Duplicates the skill and drifts.
3. An MCP server wrapping `rcrs --lsp`. A custom process for something
   Claude Code starts natively.

## Design

- `.claude-plugin/marketplace.json` at the repo root: name `rcrs-local`, the
  same single `rcrs` entry pointing at `./plugins/rcrs`.
- `plugins/rcrs/.claude-plugin/plugin.json`: name, version, description,
  author, license and keywords copied from the Codex manifest.
- `lspServers` in `plugins/rcrs/.claude-plugin/plugin.json` (the format the
  official LSP plugins use; no separate `.lsp.json`): command `rcrs`, args
  `--lsp`, mapping `.rc` and `.rcrs` to language `rcrs`.
- `SKILL.md`: one line saying a language server's diagnostics after an edit
  complement `--check` and `--analyze`.
- `plugins/rcrs/README.md`: a Claude Code install section.

## Left to the builder

The exact `lspServers` field names (confirmed against the official
plugins and `claude plugin validate`). Verify with `claude plugin validate` and a
live session; if the server does not attach, report that instead of calling
the plugin installed.
