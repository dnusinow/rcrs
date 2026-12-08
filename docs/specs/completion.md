# Completion

The [editor](line-editing.md) asks for candidates at the cursor. The [core parser](core.md) supplies tolerant context for incomplete input, including the active command, words, quote state and byte replacement span. Completion never evaluates the command being edited.

## Behavior and provider interface

- A request includes the raw editable buffer, cursor byte offset, replacement span, dialect, working directory, command and argument context. A candidate has a raw insertion value, optional display text, description and group, and a suffix policy for a separator, directory slash or no suffix. Insertion replaces only the requested span and applies rc quoting for its context. Display labels and candidate values remain distinct.
- Resolve registered command and subcommand providers before falling back to built-in command or path completion. Built-ins complete executables and functions in command position, paths in redirect arguments and regular word positions, and variable names in variable context. Static providers can describe flags, aliases, options that take values, and subcommands. Keep registration precedence, filtering, ordering and deduplication deterministic.
- `complete matching smart` adds fallbacks when no candidate matches the typed prefix exactly: a case-insensitive prefix, then the text anywhere in the candidate. A looser match never contributes a shared prefix. Tab inserts a sole match or shared prefix when appropriate. Ambiguous matches open a grouped menu with descriptions and keyboard navigation. Cancel leaves the buffer at its state when the menu opened. Invalidate pending requests when the cursor context changes. An external provider receives a structured request and returns framed data with bounded size and runtime. On failure, discard its response and allow fallback.
- Port command-specific data first. Support explicit, trusted adapters that invoke Bash or Zsh in their own processes. For Bash, map the request to the supported `COMP_*` state and capture candidates from registered completion functions. For Zsh, prototype capture of `compadd` results in a completion widget and map supported groups and descriptions. Translate only the context and result fields demonstrated by tests. Track supported script versions and features per adapter. Candidate values are inserted as rc data without evaluation.

## Bundled library

Ship definitions with rcrs and load them on demand in an empty interactive
config. User registrations take precedence. Maintain one rcrs definition per
command, using the best available Bash, Zsh, or Fish source for each part.
A definition includes flags, descriptions, option values, subcommands, and
the contexts that need dynamic data. Track the source revision, license, and
tested workflows for each port. [Fish completion definitions](https://fishshell.com/docs/current/cmds/complete.html) · [Zsh completion system](https://zsh.sourceforge.io/Doc/Release/Completion-System.html)

Write the [bundled definitions](../../src/completion/catalog/README.md) in
rcrs. Keep flags, descriptions, and decisions about which candidates to
offer in the scripts. The host supplies parsed request fields, bounded
subprocess output, and local file access. Use the existing opt-in Bash and Zsh adapters
when a tested upstream function provides useful coverage. Consider a Fish
adapter only for workflows the native definitions and existing adapters
leave uncovered. The bundled library's core workflows work without another
shell installed. Completion uses local data by default, keeps the editor
responsive, and drops late results when the user resumes editing. In an
open menu, Ctrl-F filters the candidates by name, group, or description.
Enter inserts the selected candidate and Escape closes the menu.

| Wave | Commands and coverage |
| --- | --- |
| First | `git` subcommands, flags, branch names, remotes, and repository paths. `ssh` and `scp` flags, explicit host aliases from local SSH configuration, and local paths. |
| Local tools | `tmux` session, window, and pane targets. `rustup` profiles, installed toolchains, targets, and components. `rcrs` CLI options, dialects, tutorial arguments, and paths. |
| Unix utilities | Platform-aware Zsh option data, contextual operands, and bundled command delegation for 20 file, text, and disk utilities. See the [variant rules](../../src/completion/catalog/README.md#unix-utility-variants). |
| Dynamic CLI operands | `gh`, `terraform`, `docker`, `cargo`, `brew`, and Flaws now query bounded local JSON or line output for repositories, refs, workspaces, objects, packages, services, and instances. The Python stack adds local package, environment, kernel, marker, and version queries. AWS and `kubectl` remain intentionally deferred. |

Use pinned upstream fixtures for representative cases. Test a fresh config,
user overrides, missing optional commands, provider timeout and cancellation,
and quoting of candidates containing spaces, apostrophes, and metacharacters.
Track completed workflows rather than counting files in the library.

## Porting notes

| Workflow | Current coverage | Opportunity |
| --- | --- | --- |
| tmux target selectors | The catalog queries the selected server for session names and fully qualified window and pane targets after `-t`. | Zsh's `compset` and `compadd` can retain a typed selector segment, complete the next segment relative to it, and append `:` or `.` to continue. Candidate-specific replacement spans and configurable suffixes would make this reusable for tmux, SSH jump lists, and other compound values. |
| tmux socket names and paths | An explicit `-L` or `-S` is carried into local target queries. `-S` uses ordinary path fallback. | Add context-specific path filters and configurable roots for a socket-only source like Zsh's `_path_files` and socket directory lookup. |
| rustup option values and argument state | The catalog recognizes selected value-taking options, a quoted `'--profile=…'` word, and separate option/value arguments. An unquoted `=` is rc syntax. | The Unix option table now records arity, repeatability, and exclusions. Extend its argument scanner to nested subcommand trees before using it for rustup and similar CLIs. |
| Delegation inside a command argument | The Unix catalog completes bundled commands inside `find -exec`, including their option values. `rustup run TOOLCHAIN COMMAND` and `rcrs -c` still use ordinary fallback. | Expose delegated completion to registered providers. Add a replacement mapping for embedded source strings and share delegation with rustup and tmux. |
| Unix utility variants | The catalog checks the selected executable's version when completing flags. Unknown implementations start with common flags. | Cache probe results by executable identity if repeated completion becomes slow. BusyBox applets and releases whose option sets differ within the same implementation would benefit from capability-specific detection. |
| Unix operand sources | `find` offers file types, directory-only roots and local account names. The Unix engine can also supply filesystem types, common symbolic modes and date specifiers. | Add system-backed account discovery and richer operand grammars, including the sed command language and full symbolic mode expressions. |
| JSON-backed dynamic operands | `comp-json-field` projects scalar fields from command JSON and `comp-json-keys` handles top-level object keys. The first users are GitHub CLI, Terraform, Cargo, and Homebrew; Docker and Flaws use bounded line/JSON queries as appropriate. | A typed provider result would make projections, error handling, cache lifetimes, and stale-data behavior explicit. Query caching should be opt-in and scoped to the working directory, command path, and relevant options. |
| Literal option prefixes in rc | Porting exposed that values such as Terraform's `-chdir=` and wildcard-bearing prefixes must be quoted so the rc parser does not treat them as syntax. | Add a literal-token helper or clearer diagnostics for completion definitions, reducing incidental parser knowledge in catalog authors. |
| Python CLI families | The port uses generated or documented command trees for `uv`, `pip`, Ruff, Poetry, and pre-commit, with smaller native definitions for Python, IPython, Jupyter, pytest, pipx, Conda/Mamba, and pyenv. | A reusable adapter for Click/Typer/Argparse/Clap-generated completion metadata would reduce hand-maintained option drift while preserving native rcrs insertion and fallback behavior. |
| Python project context | Package managers expose different local sources: installed distributions, virtual environments, kernelspecs, pytest markers, and interpreter versions. | Add a shared cache and project-context key so repeated queries during one editing session do not repeatedly start Python processes or reload plugin-heavy tools. |
| Contexts that accept only specific values | The Unix port can suppress filename fallback in typed option contexts. A missing tmux server or rustup still uses the existing file fallback. | Expose suppression to user-defined providers, as Fish does with `--no-files`, while preserving fallback when a provider yields no usable response. |

## Implementation and acceptance

1. Implement parser context and an insertion test matrix. Cover an unfinished quote, text after the cursor, a pipeline's second command, redirect targets, variables, and filenames containing spaces, apostrophes, newlines or wildcard characters. Parsing the inserted source must recover the intended literal value. Define behavior for candidates with invalid UTF-8 before enabling path completion for them.
2. Add native fallback, a static command definition and an interactive menu. In a pseudo-terminal verify common prefixes, cycling, disambiguation, cancellation, and selecting a directory followed by another completion request.
3. Add the external-provider protocol and test a timeout, malformed response, a stale response, and a candidate resembling shell syntax. Prototype each foreign-shell adapter with one pinned, representative definition. Compare its candidates with the native shell for options, subcommands and quoted paths, and measure startup latency before committing to broader support.
