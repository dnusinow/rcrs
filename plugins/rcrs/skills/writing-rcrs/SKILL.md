---
name: writing-rcrs
description: Write, port, review, or debug rcrs commands, functions, scripts, and rcrc settings, including structured-data pipelines using the native rcrs library.
---

# Write rcrs people can use at the prompt

Start with the command the user would type. Choose the smallest form that
preserves the intended arguments, state changes, and failure behavior.

- **One command.** Keep the Unix tool doing the work. For the last five
  commits touching one literal path, this is enough in rcrs.

  ```rc
  git --literal-pathspecs log -5 '--format=%s' -- 'release notes.md'
  ```

  Change `%s` to `%an %s` to add the author. See [history.rc](examples/history.rc)
  if the path and format need to be parameters.
- **Function.** Use this when the caller must change directory or keep
  state. Show how to load and call it in the current shell. See
  [jump.rc](examples/jump.rc) for scoped scratch variables and checking
  a failed substitution before `cd`. A child script cannot move its parent.
- **Script.** Use a file for a separate process with a clear input and exit
  status. [changed.rc](examples/changed.rc) shares one selection between
  a JSON preview and a single external invocation. Inspect the preview
  and check how the tool treats paths starting with `-`. Run this example
  as a script because `exec` replaces the process.

## Check the details that change behavior

Default to native Plan9Port rcrs. Honor existing interpreter and portability
requirements. Check the shebang and launch flags before adapting classic
rc. A request for a shell helper doesn't imply permission to change startup
files or the login shell.

- [Words and shell state](references/shell.md) covers quoting, lists, control
  flow, substitution, redirection, status, and classic rc differences.
- For structured files or records, use the built-in data library. For example,
  `:read json jobs.json |> :group-by lam{ :get team $1 } |> :to json`
  groups records by their string-valued team field. See
  [data operations and Unix boundaries](references/data.md) for lookup,
  edits, callbacks, and passing the result to another program.

Use the target executable for checks. From an ordinary host shell, run
`rcrs --check file.rc` for parsing and `rcrs --analyze file.rc` for JSON
diagnostics. Look up actual signatures with
`rcrs --clean -c 'help :get |> :to json'`. If the executable is unavailable,
say which checks remain unverified.

Use host-provided rcrs diagnostics, hover, and go-to-definition when
available. Claude Code attaches the server to `.rc` and `.rcrs` files.
In Codex, run the bundled client with Node.js from the target workspace
root. Resolve `<skill-dir>` to the directory containing this SKILL.md.

```sh
node "<skill-dir>/scripts/lsp.mjs" diagnostics file.rc
node "<skill-dir>/scripts/lsp.mjs" hover file.rc 12 5
node "<skill-dir>/scripts/lsp.mjs" definition file.rc 12 5
```

Use diagnostics after editing and hover or definition when inspecting a
specific token. Line and column are 1-based, with columns counted in
UTF-16 code units. The client reads the saved file, including extensionless
`rcrc`, and starts `rcrs --lsp` on demand. Set `RCRS_LSP_EXECUTABLE` to
the target executable if it is outside PATH. If the client or server is
unavailable, use the direct `--check` and `--analyze` commands.

For safe examples, use the trusted absolute rcrs executable with `--clean` in a
scratch directory and an explicitly chosen environment. This skips startup and
encoded environment functions. It still runs submitted code with normal host
permissions. Pass untrusted filenames and tool output as positional arguments or
structured data, keep dynamic executable names and `eval` restricted to trusted
code, and check utility option parsing (including leading dashes). Check the exact
arguments, stdout, stderr, and status. Include a failure or an awkward name.
Observe a function's effects from the **same shell**. Use a harmless recorder
for risky commands. Never source unknown code to check syntax.

Give the copyable command first. For a reusable helper, show one useful
edit and say what you tested. In review, lead with a concrete failing input
and its consequence.
