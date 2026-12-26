# Use `rcrs` and `apkg` with an agent

This plugin bundles two skills:

- [writing-rcrs](skills/writing-rcrs/SKILL.md) helps an agent give you a
  command you can type, a function you can keep, or a script another program
  can run. It asks the agent to show what crosses each command boundary, what
  changes in your shell, and how failures reach you.
- [apkg](skills/apkg/SKILL.md) helps an agent pair concise prose in chat with a
  schema-valid `.apkg.json` bundle you can filter, browse, jump from, and hand
  back inside `rcrs`. See the
  [bundle contract](skills/apkg/references/bundle-contract.md) for the v1
  schema, handoff store path rules, handback format, and desugared
  `:update items` equivalents.

## Install locally in Codex

From the root of the rcrs checkout, use a Codex CLI with `plugin add`.
These commands register this checkout and install the plugin for your
Codex profile.

```sh
codex plugin marketplace add .
codex plugin add rcrs@rcrs-local
codex plugin list --marketplace rcrs-local
```

Look for `rcrs@rcrs-local` installed and enabled. Start a new chat and ask for
the `rcrs:writing-rcrs` or `rcrs:apkg` skill by name. Try requests like these.

> Use writing-rcrs to give me a function that makes a directory and moves
> me into it. What happens if the directory already exists? Show me how
> to try it without editing my startup file.

> Use apkg to review the auth error paths in this repo and hand me a bundle
> I can open in rcrs.

The plugin contains instructions, references and examples. It leaves your
shell configuration alone. To run checks, put `rcrs` on `PATH` or give
the agent the path to a native build such as `target/debug/rcrs` after
`cargo build --locked`. The examples use the default Plan9Port dialect.

With Node.js available, Codex can use the bundled client to get diagnostics,
hover, and go-to-definition from `rcrs --lsp` on demand. Codex runs it against
saved files from the workspace root. The skill also provides direct CLI
checks when the client or language server is unavailable.

To refresh an existing Codex install after updating the checkout, run
`codex plugin add rcrs@rcrs-local` again and start a new chat.

If the plugin is missing, check `codex plugin marketplace list` for the
checkout that contains `.agents/plugins/marketplace.json`. If your CLI lacks
`plugin add`, you can still ask the agent to read
`plugins/rcrs/skills/writing-rcrs/SKILL.md` or
`plugins/rcrs/skills/apkg/SKILL.md` in this checkout.
If an rcrs command behaves differently, ask
the agent to check the actual executable with `rcrs -c 'help :get |> :to json'`
and report the mode and any missing operations.

## Install locally in Claude Code

From the root of the rcrs checkout, add the marketplace and install the
plugin. `rcrs` must be on `PATH`, because the plugin also starts
`rcrs --lsp` as a language server for `.rc` and `.rcrs` files. That gives
the agent diagnostics, hover, and go-to-definition without being asked.

```sh
claude plugin marketplace add .
claude plugin install rcrs@rcrs-local
```

Start a new session, then ask for the `rcrs:writing-rcrs` or `rcrs:apkg` skill
by name. The language server does not cover a file named `rcrc`, which has no
extension to match.

## Install locally in Antigravity

From the root of the rcrs checkout, validate and install the plugin:

```sh
agy plugin validate plugins/rcrs
agy plugin install ./plugins/rcrs
```

To enable it only for one repository instead of globally, add a repo-scoped
`.agents/plugins.json` registering the `plugins` directory:

```json
{
  "entries": [
    {
      "path": "plugins",
      "include_only": ["rcrs"]
    }
  ]
}
```

Start a new session and ask for the `writing-rcrs` or `apkg` skill by name.

## Try the examples

### `writing-rcrs` examples

Run these in native rcrs from the checkout root with Git available.
The first command shows a file's recent history. The next two load and
call a function in the current shell. `workroot` asks Git for a relative
route such as `../../`, which avoids capturing directory names.

```rc
rcrs plugins/rcrs/skills/writing-rcrs/examples/history.rc README.md '%an %s'
. ./plugins/rcrs/skills/writing-rcrs/examples/jump.rc
workroot
```

Preview a selection without running a tool. The result is `["two words"]`.

```rc
echo '[{"path":"two words","changed":true},{"path":"skip","changed":false}]' | rcrs plugins/rcrs/skills/writing-rcrs/examples/changed.rc --preview
```

Run [changed.rc](skills/writing-rcrs/examples/changed.rc) in its own
process. Replacing `--preview` with a trusted executable passes the paths
as its only arguments. Choose a tool that takes literal operands or a
wrapper that handles options safely. The paths must fit in one Unix
argument list and cannot contain NUL. An empty selection skips the tool.

See [words and shell state](skills/writing-rcrs/references/shell.md) and
[values and Unix commands](skills/writing-rcrs/references/data.md) for
the details. In the source checkout, `experiments/rcrs-agent/README.md`
has the repeatable tasks and a worksheet for reviewing the answers.

### `apkg` collaboration bundles

From the checkout root in native `rcrs`, load the kit and open the latest
bundle written by an agent:

```rc
. ./examples/apkg/apkg.rc
apkg list
apkg open latest
```

Or compose the pipeline explicitly:

```rc
apkg load latest |> apkg summary |> apkg browse |> apkg jump
```

See `examples/apkg/README.md` for `apkg ask`, `apkg handback`, local producers
(`apkg-dir`, `apkg-git`, `apkg-symbols`), and the desugared `:update items`
equivalents. In the source checkout, `experiments/apkg-trial/README.md` has the
repeatable trial scenarios and friction log.
