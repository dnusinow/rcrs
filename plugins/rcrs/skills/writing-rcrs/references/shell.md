# Words and shell state

These examples use native rcrs with the Plan9Port dialect. Code inside
`rc` blocks belongs at the rcrs prompt or in an rcrs file.

## What reaches the program?

```rc
files=('owner''s notes' 'two words' '*' '')
printf '<%s>\n' $files
```

The four arguments after the format are `owner's notes`, `two words`,
a literal star, and the empty string. Quoting a value at its definition
preserves the word. Expanding a string variable does not split it again.

| Intent | rcrs |
| --- | --- |
| Quote literal text | `'can''t'` doubles the inner apostrophe. Double quotes don't group words as in Bash. |
| Join fragments | `out=$stem^'.log'`. Quote literal pieces containing syntax such as `'--format='^$fmt`. |
| First argument, all arguments, argument count | `$1`, `$*`, `$#*`. A list uses one-based subscripts such as `$files(1)`. |
| Pass a flat list to an external tool | `tool $files` supplies one argument per element. Use `--` before operands if that tool supports it. |
| Build a flat list of options and files | `args=(-v -- $files)`. Ordinary rc sequences concatenate their slots. |
| Flatten a tree of strings | `**{$args}` projects the words of a structured value. `$"args` joins them into **one** space-separated word and loses the original boundaries. |
| Distinguish no words from one empty word | `()` versus `''`. Test the argument count before commands such as `cd` that have a no-argument default. |

Avoid assembling shell source with `eval`. Keep the executable and each
argument separate. A literal-looking operand can still have meaning to a
tool. For example, Git interprets pathspec wildcards even after `--`.
Use `git --literal-pathspecs … -- $file` for a literal Git path.

## Functions and control flow

```rc
fn show_files {
    if (~ $#* 0) {
        echo 'expected at least one file' >[1=2]
        return 1
    }
    file=() {
        for (file in $*) {
            printf '<%s>\n' $file
        }
    }
}
show_files 'one file' 'another'
```

`if (command)` tests success. Use `~ subject pattern ...` for a match,
`!` for negation, and `&&` or `||` for conditional execution. Quote a
literal pattern to disable its wildcards. Use `} else {` in native mode.
`return` leaves the function with the last status. `return 1` signals
failure. Reserve `exit` for ending a process.

A named function's ordinary assignments and loop variables can survive
the call. `file=() { … }` gives this loop a temporary binding.
The previous binding is restored when the group ends. A sourced file
runs in the current shell. Load a trusted helper with `. ./jump.rc`,
then type `workroot`. Running `rcrs jump.rc` only defines the function
in a child. In native rcrs the final byte-pipeline stage runs in the current
evaluator. Earlier stages and backquote substitutions run in children.
A `cd` in the final stage can therefore change the caller's directory.

Named functions read the bindings active at the call site. A
`lam{ ... }` captures bindings when constructed. Call a lambda variable
as `$callback arg`, or obtain a named function as a value with
`callback={:ref name}`. Use `namespace app { ... }` to group related
definitions, then call `app:name` or use `import app name` for a live alias.
Native child rcrs processes inherit named functions. Use `export NAME`
to pass a serializable structured variable to a new native child.

## Capturing output

A backquote captures stdout and splits on `$ifs`. Native rcrs defaults
to space, tab, newline and carriage return. Wrap a capture in a scoped
`ifs` block to choose separators temporarily without changing the
caller's `$ifs`. Use `ifs=$nl { ... }` for lines, `ifs=($nl $cr) { ... }`
for CRLF lines, `ifs=$nul { ... }` with producers such as `git ls-files -z`
for filenames, and `ifs='' { ... }` to keep nonempty stdout as one word.
Keep the braces around assignments: bare ``ifs=$nl x=`{...}``
without a block overwrites `$ifs` permanently. Double backquotes
(` ``SEP{...} `) belong to `--rc-compat`. Captured words keep wildcard
characters literal.

```rc
ifs='' {
    text=`{printf 'one line\nanother\n'}
}
printf '<%s>\n' $text
```

An empty `$ifs` preserves trailing newlines. A failed producer skips
the enclosing command and leaves its outcome in `$bqstatus`. Handle
failure with `||` or an `if` condition. Successful empty output produces
zero words. [jump.rc](../examples/jump.rc) checks for exactly one result
before calling `cd`. It asks Git for a relative route such as `../../`
so Git needn't print directory names containing newlines.

## Streams, failures and compatibility

- `< input` reads a file, `> output` replaces one, and `>> log` appends.
  `>[2] errors` redirects stderr. `>[1=2]` sends stdout to stderr.
- Test the command directly when possible. In native Plan9Port mode,
  `false | true` fails with `$status` equal to `1|`. A later command changes
  `$status`. Check the pipeline before printing a success message.
- `--dialect rakitzis` and `--rc-compat` are separate choices. Native mode
  still supports structured values with either dialect. Classic rc has flat
  lists and no data pipe. In classic mode `|>out` can mean a byte pipe
  followed by a redirect. Use `| >out cat` for that intent in native mode.
- Classic Plan9Port uses `if not` and `$"name`. Classic Rakitzis uses
  `else` and `$^name`. Check with the same flags you will execute, for
  example `rcrs --rc-compat --dialect rakitzis --check file.rc`.

For local details, run `help syntax command-substitution |> :to json` or
`help syntax redirection |> :to json` in native rcrs.
