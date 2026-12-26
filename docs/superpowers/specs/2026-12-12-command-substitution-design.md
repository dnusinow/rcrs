# Command substitution in native rcrs

**December 12, 2026 · Both native dialects**

> **Note (December 26, 2026):** The native double-backquote (` ``SEP{...} `)
> syntax in this document is superseded by
> [2026-12-26-retire-native-double-backquote-design.md](2026-12-26-retire-native-double-backquote-design.md).
> Native mode uses scoped `ifs=SEP { ... }` blocks with single backquotes
> (while `--rc-compat` retains ` ``SEP{...} `). Checked substitution failures,
> `$bqstatus`, `set -o rc-substitution`, the six predefined separator
> constants, and native NUL validation remain in force.

Keep the rc idiom of collecting words from a command. Make the choice of
separator visible where the output is captured, and let a failed producer
stop the command that would use its output.

```rc
for (remote in `{git remote}) {
    git fetch $remote
}

cd ``$nl{git rev-parse --show-toplevel} || echo 'Could not enter the worktree' >[1=2]

for (file in ``$nul{git ls-files -z}) {
    printf '<%s>\n' $file
}
```

Before this revision, native substitutions accepted only single backquotes.
Dropping NUL bytes could join two Git paths into one argument. A failed
command producing no words could also send a directory change to the
user’s home. See the [main language contract](../../spec.md#language-contract).

## Approaches

- **One value by default** makes a single path convenient. It forces an
  extra decoding step into common rc loops and changes existing scripts
  that depend on `ifs`.
- **A capture builtin and decoders** could expose raw output to data pipes.
  This adds a second way to capture stdout and more operations for the
  reader to learn.
- **Keep word splitting and restore double backquotes.** We chose this
  approach. It reuses the selector syntax already available in classic
  mode, including arbitrary combinations of separator bytes. It also
  leaves the caller and the producer free to use their usual `ifs`.

The revision adds no `capture`, `chomp`, `lines`, `split0`, `only` or
`$ws`. Trailing-newline policy beyond existing separator behavior is
deferred. Byte pipes, data pipes and process substitution keep their
existing execution models.

## Separators

The following are predefined native shell values. Each is one byte
string. Hex values give the exact contents in order.

| Name | Bytes | Purpose |
| --- | --- | --- |
| `$space` | `20` | Space |
| `$tab` | `09` | Horizontal tab |
| `$nl` | `0A` | Line feed |
| `$cr` | `0D` | Carriage return |
| `$nul` | `00` | NUL record separator |
| `$defaultifs` | `20 09 0A 0D` | Native default separator set |

`$ifs` is mutable. Initialize it from an existing `ifs` environment entry
under the usual import rules, otherwise from `$defaultifs`. The default
now includes CR so ordinary splitting handles CRLF output. Literal CR in
a name also splits under this default. Use NUL-delimited output when
processing arbitrary filenames.

```rc
ifs=$nl {
    names=`{list-names}
    fields=``$defaultifs{list-fields}
}
ifs=$defaultifs
```

The group restores the previous `ifs`. The final assignment explicitly
resets it to the native default, even if the caller started with a
custom value. A prefix assignment on a whole command also affects
functions called within it. Use double backquotes to limit the override
to a single capture.

## How stdout becomes words

```rc
words=`{produce}
lines=``$nl{produce}
records=``($nl $cr){produce}
parts=``:{produce}
fields=``($tab $nl){produce}
whole=``''{produce}
files=(``$nul{git ls-files -z})
```

1. Single backquotes use the current `ifs`. Double backquotes take one
   separator expression followed by a braced command. Use the existing
   classic grammar for the selector, including quoted strings, variable
   references and parenthesized lists. Require braces in native mode.
2. Evaluate the selector once in the caller before starting the producer.
   Accept a string or a flat list of strings. An empty list and an empty
   string both select no splitting. Reject invalid types before launch.
   The selector supplies a set of individual bytes. Order and duplicates
   have no effect. Multibyte characters would contribute several separate
   bytes, so use ASCII separators for text.
3. Run the body in a subshell with the caller's ordinary bindings.
   Capture stdout and wait for completion. Stderr follows ordinary
   redirections. Nested substitutions choose their own separators.
4. Apply the status and NUL rules below. Split on any selected byte.
   Ignore leading, consecutive and trailing delimiters. Keep the final
   nonempty field even without a terminator. Empty stdout yields zero
   words. With no splitting, nonempty output yields one word including
   any trailing newlines.
5. Return literal words in order, preserving duplicates and non-UTF-8
   bytes. Wildcards in output stay literal. Ordinary argument expansion
   and [native collection rules](../../specs/structured-values.md) apply.
   Parentheses in the final example guarantee a list even for one file.

The selector overrides only splitting of the outer result. For example,
with default `ifs`, the inner substitution below supplies two arguments
to `printf`. The outer one yields the single word `<one><two>`.

```rc
result=``$nl{printf '<%s>' `{printf 'one two'}}
```

### NUL at the Unix boundary

Process NUL before converting captured output to shell words. If NUL
is selected, split on it like any other separator. Otherwise, any NUL
in successful output fails the expansion with a diagnostic suggesting
the double-backquote `$nul` form. This includes unsplit capture.

The shell must be able to use `$nul` directly, in a list, through a
variable, and as the value of `ifs` while launching an external producer.
Keep NUL-bearing bindings inside the shell. Omit them from child process
environments, including copies such as `sep=$nul` and `ifs=($nul $nl)`.
Reject attempts to pass a NUL-bearing word as a Unix argument or pathname
before launch. Never truncate a string at NUL or join adjacent records.

## Failure and recovery

By default, test the **exit status of the substitution body** before
using its stdout. Use existing command-list, pipeline and signal rules
to determine that status. A body can handle its own failures.

```rc
root=previous
root=``$nl{echo plausible; exit 7} || echo $bqstatus
```

This prints `7` and leaves `root` equal to `previous`. The caller can
handle the failure with `if`, `!`, `&&` or `||`. Apply the normal
`flag e` rules for an unhandled failure. A failed capture by itself
does not terminate an interactive shell.

- The parent observes one wait result for the substitution subshell.
  Record it in `$bqstatus` using the dialect's current exit and signal
  conventions. The subshell aggregates its own pipelines. For example,
  `` x=`{false | true} `` records a single `1` in both dialects. On
  producer failure, discard stdout and give the enclosing command that
  failure status. Preserve the producer's diagnostic.
- Stop at the first failed expansion in evaluation order. Skip remaining
  expansions and invocation of that command. A failed assignment value
  leaves its target intact. A failed loop input prevents all iterations.
  A failed data-pipe stage skips later stages. An ordinary byte pipeline
  still has independently running stages.
- Preserve a checked substitution failure through enclosing word
  expansions, including concatenation, lists, selectors and `words{…}`.
  In the first example below, the outer `echo` is skipped and the
  recovery branch prints `7`. Ordinary projection errors retain their
  own handling.
- Preserve existing redirection order. Simple-command arguments expand
  before attached redirects, so the second example leaves `out` untouched.
  A leading redirect wrapping a command runs first, so the third can
  create or truncate `out` even though `echo` never runs. If a redirect
  target itself fails, skip that redirect and the command. Restore
  temporary bindings and descriptors on every exit. Earlier effects stand.
- Successful empty output stays a successful zero-word expansion. The
  consumer decides what zero arguments mean. Use an explicit count
  check when a helper requires one answer.

```rc
echo words{vector `{exit 7}} || echo $status
echo `{exit 7} >out
>out echo `{exit 7}
```

### Guarding a single destination

```rc
fn workroot {
    root=() {
        root=``$nl{git rev-parse --show-toplevel} || return
        if (! ~ $#root 1) return 1
        cd $root
    }
}
```

This guard covers empty output and multiple nonempty lines. A newline
inside a path can still be lost or split. For worktree roots containing
newlines, Git can return a relative route such as `../../` via
`git rev-parse '--path-format=relative' --show-toplevel` when invoked
inside the worktree.

## Compatibility

Both native dialects get these rules. Classic `--rc-compat` keeps its
existing syntax, substitution status behavior and NUL handling. With
no inherited `ifs`, its default is space, tab and LF. An inherited
`ifs` still takes precedence, including when a native parent exports its
four separators. New predefined values belong to native mode.

The native escape hatch lets a script explicitly request the older
behavior of consuming output even when the producer failed.

```rc
set -o rc-substitution
set +o rc-substitution
```

The first enables legacy failure handling. The second restores checked
substitutions. While enabled, apply the existing dialect's substitution
status rules, including `$bqstatus` and `flag e`. Keep the chosen `ifs`,
explicit selectors and native NUL validation in both settings. The option
is initially off, applies to subsequent evaluations in this shell, and
is inherited by forked subshells. A newly executed rcrs starts with its
own defaults. A sourced file or function that changes the option affects
its caller. Use a subshell to confine the change.

## Additional rules

- Treat the six predefined bindings as read-only, shell-local values.
  Give them precedence over inherited definitions. Reject attempts to
  rebind them, including temporary assignments, loop variables and named
  functions. Preserve ordinary command lookup for programs such as `nl`.
  Existing scripts defining their own `nl` will need migration.
- Use a recoverable status of 2 for invalid separator types or unexpected
  NUL. Preserve the last actual producer outcome in `$bqstatus`. A producer
  failure takes priority over malformed stdout in checked mode.
- Limit the new native `set` interface to the named option above. Unknown
  options or malformed invocations report usage and return 2. Existing
  `flag` controls keep their current meaning.

## Verification and migration

Run the following checks in both native dialects. Compare argument
counts and raw bytes with a recorder, including successful empty output.
Use disposable directories with a real home and a different starting
directory for the state checks.

| Case | Expected observation |
| --- | --- |
| Default splitting of `a b\tc\r\nd` | Four words, no stray CR |
| LF alone on `a b\r\nc\n` | Two words, first ends in CR |
| LF and CR on the same input | Two words, first is `a b` |
| Empty selector on `a b\n\n` | One word with both newlines |
| NUL on `a b\0x\ny\0*\0a b\0` | Four literal arguments in order, including the duplicate |
| NUL on empty, repeated delimiters, or a missing final delimiter | Zero words for empty input, no empty fields, last nonempty field retained |
| NUL in output with another selector | Consumer skipped, diagnostic and status 2 |
| Two selectors in one command, nested capture and scoped `ifs` | Each uses its own delimiters and the caller's binding survives |
| Producer prints an existing directory, then exits 7 | No jump, status 7, recovery runs once |
| Producer fails silently with no stdout | No jump to home |
| Successful empty result | Zero loop iterations, guarded helper fails in place |
| Failed first capture followed by a marker command substitution | Marker never runs |
| Legacy option enabled then disabled | Failed output usable under legacy rules, checked again after disabling |

Also exercise signal termination, `flag e` with and without recovery,
both redirect orders above, and failures in `words{…}`, assignments and
pipe stages. Cover constant collisions, NUL in environment-bound values,
and non-UTF-8 filenames. Confirm a real
`git ls-files -z` round trip. Compare classic behavior against the existing
compatibility fixtures.

During implementation update the language contract, help, tutorial,
editor syntax support, starter `rcrc` and agent examples together. Audit
the prompt programs for intentional use of failed substitutions. Replace
the native double-backquote rejection in
[structured CLI tests](../../../tests/structured_cli.rs) while preserving
the separate checks for classic single-word substitutions and here strings.
Check parser, formatter, function serialization and analysis round trips.
The builder can choose internal representations and error plumbing.
