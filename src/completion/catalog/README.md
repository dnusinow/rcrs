# Bundled completion catalog

The bundled definitions are [Git](git.rc), [SSH and SCP](ssh.rc), and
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
OpenSSH `Host` operands and expands `Include` files. The SSH script decides
which operands are literal aliases and how they appear in candidates.

## Upstream references

| Entries | Reference | Upstream license |
| --- | --- | --- |
| Git | [Git v2.47.0 Bash completion](https://github.com/git/git/blob/v2.47.0/contrib/completion/git-completion.bash), [Git ref queries](https://git-scm.com/docs/git-for-each-ref), [Git path queries](https://git-scm.com/docs/git-ls-files) | [GPL-2.0-only](https://github.com/git/git/blob/v2.47.0/COPYING) |
| SSH and SCP | [Zsh 5.9 OpenSSH completion](https://github.com/zsh-users/zsh/blob/zsh-5.9/Completion/Unix/Command/_ssh), [Fish hostname completion documented in 4.2](https://fishshell.com/docs/4.2/completions.html), [OpenSSH configuration](https://man.openbsd.org/ssh_config) | [Zsh](https://github.com/zsh-users/zsh/blob/zsh-5.9/LICENCE), [Fish](https://github.com/fish-shell/fish-shell/blob/4.2.0/COPYING) |
| Static CLI entries | [GitHub CLI](https://cli.github.com/manual/gh_help_reference), [Cargo](https://doc.rust-lang.org/cargo/commands/), [Homebrew](https://docs.brew.sh/Manpage), [Docker CLI](https://docs.docker.com/reference/cli/docker/), [kubectl](https://kubernetes.io/docs/reference/kubectl/), [npm CLI](https://docs.npmjs.com/cli/commands/) | Command names and option spellings |

The integration tests exercise local refs, remotes, working tree paths, SSH
aliases, rc quoting, and precedence for user registrations.
