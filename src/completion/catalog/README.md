# Bundled completion catalog

The bundled definitions include [Flaws](flaws.rc), [GitHub CLI](gh.rc),
[Terraform](terraform.rc), [Docker](docker.rc), [Cargo](cargo.rc),
[Homebrew](brew.rc), [SSH and SCP](ssh.rc), [tmux](tmux.rc),
[rustup](rustup.rc), [rcrs](rcrs.rc),
[Unix utilities](unix.rc), and
[static command entries](static.rc). They run in an isolated rcrs evaluator
with the default dialect. The editor supplies the command as `$comp_command`,
the active word's prefix as `$comp_prefix`, and the preceding arguments as
the flat rc list `$comp_args`.

For options and subcommands, use `comp-group GROUP VALUE ...`. Use
`comp-item VALUE GROUP DESCRIPTION SUFFIX` when a candidate needs a
description or suffix. The suffix can be `space`, `slash`, or `none`.
Candidates are literal values. The editor handles prefix matching, ordering,
deduplication, and quoting on insertion.

Dynamic providers can use `words{comp-run line PROGRAM ARG ...}` or
`words{comp-run nul PROGRAM ARG ...}` for bounded subprocess output. The
process runs in the request's working directory and uses its command search
path. `comp-paths` offers local path completions. `comp-ssh-config` reads
OpenSSH `Host` operands and expands `Include` files. `comp-json-field` extracts
values from bounded JSON command output, while `comp-json-keys` completes the
keys of a top-level JSON object. The command definitions decide which operands
are safe to query and how they appear in candidates.

## Unix utility variants

The [Unix option table](unix-options.tsv) ports Zsh 5.9's option names,
descriptions, repeatability, exclusions, and supported argument actions into
native rcrs data. It covers `cat`, `chmod`, `cp`, `cut`, `df`, `du`, `find`,
`grep`, `head`, `ln`, `ls`, `mkdir`, `mv`, `rm`, `sed`, `sort`, `tail`,
`touch`, `uniq`, and `wc`. Each section is one utility. Rows can apply to
multiple variants when their option metadata matches. Keep the [Zsh license](ZSH-LICENSE)
with the adapted data.

The [rcrs variant selector](unix.rc) receives `$comp_utility` as the definition
name, `$comp_command` as the actual command token, and `$comp_os` as the host OS.
It resolves the executable with `comp-command-path` and uses a bounded version
probe for option contexts. A same-named rc function does not prevent detection
of the executable on the search path. The probe runs the executable directly.
A recognized GNU executable gets GNU rules even on
macOS. Stock macOS and FreeBSD binaries use their system rules. Unrecognized or
missing executables get common flags. GNU-prefixed names and explicit paths
use the same definitions. The bundled completion does not invoke Zsh.

The option engine handles abbreviated prefixes, short-option clusters,
mutually exclusive choices, separate and attached values, and contextual path
filters. Try `ls -D '%F<Tab>` on macOS, `gls --format lo<Tab>` for GNU ls, or
`find . -exec grep --binary-files with<Tab>`. An attached value such as
`'--color=auto'` is one quoted rc word. In a context that requires a particular
value or directory, the catalog can suppress ordinary filename fallback.

For `perl`, try `perl -I <Tab>` for include directories. For `awk`, try
`awk -f <Tab>` for a program file. For `jq`, try `jq --slurpfile items <Tab>`
for JSON input files. The second operand of this option has a different
completion source from the first.

For `man`, complete installed topics with `man pri<Tab>` or narrow them
by section with `man 3 pri<Tab>`. The catalog uses `manpath` or an explicit
`-M` and labels each topic with its available sections. macOS `man` uses
`-S` for section lists, and Linux `man-db` also accepts `-s` and
`--sections`. For `less` and `most`, complete filenames, described options,
and startup commands with `less +<Tab>` or `most +<Tab>`. Options such as
`less -k` complete the file operand.

The port covers the option specifications and selected operand actions. Zsh
completion styles, arbitrary functions embedded in option specs, and its full
sed expression grammar are outside the translated subset. Account names come
from local account files. Nested `find -exec` completion uses the bundled
catalog and native command/path sources.

## Upstream references

| Entries | Reference | Upstream license |
| --- | --- | --- |
| Git | [Git v2.47.0 Bash completion](https://github.com/git/git/blob/v2.47.0/contrib/completion/git-completion.bash), [Git ref queries](https://git-scm.com/docs/git-for-each-ref), [Git path queries](https://git-scm.com/docs/git-ls-files) | [GPL-2.0-only](https://github.com/git/git/blob/v2.47.0/COPYING) |
| SSH and SCP | [Zsh 5.9 OpenSSH completion](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Unix/Command/_ssh), [Fish hostname completion documented in 4.2](https://fishshell.com/docs/4.2/completions.html), [OpenSSH configuration](https://man.openbsd.org/ssh_config) | [Zsh](https://github.com/zsh-users/zsh/blob/zsh-5.9/LICENCE), [Fish](https://github.com/fish-shell/fish-shell/blob/4.2.0/COPYING) |
| tmux | [Zsh 5.9 `_tmux`](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Unix/Command/_tmux), installed Zsh definition | [Zsh](https://github.com/zsh-users/zsh/blob/zsh-5.9/LICENCE) |
| rustup | [rustup 1.29.3](https://github.com/rust-lang/rustup/tree/1.29.3), using the CLI specification generated by `rustup completions zsh` and local list commands | [MIT](https://github.com/rust-lang/rustup/blob/1.29.3/LICENSE-MIT) or [Apache-2.0](https://github.com/rust-lang/rustup/blob/1.29.3/LICENSE-APACHE) |
| rcrs | [CLI parser](../../main.rs), [tutorial options](../../tutorial/options.rs) | rcrs |
| Unix utilities | [Zsh 5.9 Unix command definitions](https://github.com/zsh-users/zsh/tree/zsh-5.9/Completion/Unix/Command), [Zsh variant selection](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Base/Utility/_pick_variant), and the installed macOS manual pages | [Zsh](ZSH-LICENSE) |
| Perl, Awk, and jq | Zsh 5.9 [`_perl`](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Unix/Command/_perl), [`_awk`](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Unix/Command/_awk), and [`_jq`](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Unix/Command/_jq) | [Zsh](ZSH-LICENSE) |
| Manual and pager options | Installed macOS `man(1)`, `less(1)`, and `most(1)` manuals, and the [man-db manual](https://manpages.debian.org/bookworm/man-db/man.1.en.html) | Option names and behavior |
| GitHub CLI | [Command manual](https://cli.github.com/manual/gh), [JSON output fields](https://cli.github.com/manual/gh_help_reference) | GitHub CLI's own distribution; the catalog limits local list queries to 100 records. |
| Terraform | [Command reference](https://developer.hashicorp.com/terraform/cli/commands) | HashiCorp BSL; the catalog only invokes local workspace, state, and output queries. |
| Docker | [CLI reference](https://docs.docker.com/reference/cli/docker/) | Docker CLI documentation; the catalog uses local context, object, and Compose queries. |
| Cargo | [Command reference](https://doc.rust-lang.org/cargo/commands/) | Rust project licensing; metadata queries are local to the current workspace. |
| Homebrew | [Manpage](https://docs.brew.sh/Manpage) | Homebrew project licensing; formula, cask, and service queries are local. |
| Static CLI entries | [kubectl](https://kubernetes.io/docs/reference/kubectl/), [npm CLI](https://docs.npmjs.com/cli/commands/) | Command names and option spellings; these remain static until tested dynamic workflows are added. |

The integration tests exercise local refs, remotes, working tree paths, SSH
aliases, rc quoting, and precedence for user registrations. Fixtures also cover
tmux session names on a selected socket, qualified window and pane targets,
rustup's installed toolchains and removal operands, Flaws instance states,
GitHub CLI records, Terraform workspaces and outputs, Docker objects and
Compose services, Cargo metadata, Homebrew packages and services, and rcrs
dialect, tutorial, and file arguments. Dynamic definitions use bounded local
queries and preserve ordinary fallback when their provider cannot answer.
See the [completion porting notes](../../../docs/specs/completion.md#porting-notes)
for gaps exposed by these workflows.
