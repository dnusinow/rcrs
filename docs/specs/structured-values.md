# Structured values and data readers

Status: proposed revision. This is the target design for rcrs. The current
implementation uses the earlier experimental collection and binding syntax.
The [data operations spec](data-operations.md) covers functions, readers, and
operations on these values.

## Collections and assignment

Use ordinary rc assignment with `=`. Parentheses construct a list, including
when nested. Adjacent double braces construct a dictionary in value position.

```rc
files=('one file' 'two files')
args=(-v $files)
ports=(80 443)
cfg={{host localhost ports $ports}}
copy=$cfg
```

`args` contains two elements. Its second element is the complete `files`
list. `copy` holds the same value as `cfg`. The literal `(a (b c) d)` has
three elements, as does `(a $row d)` when `row=(b c)`. Parenthesized
singletons retain their list type, so `x=hello` and `x=(hello)` have different
shapes. `()` is an empty list, `{{}}` is an empty dictionary, and `''` is
one empty string.

A dictionary has alternating string keys and values. Keys use ordinary rc
word quoting and must evaluate to one string. Values can be strings, lists,
dictionaries, or other values the evaluator already holds. A missing value,
a non-string key, or a duplicate key is an error. Reject duplicate keys after
expansion and quote decoding. The literal `{{host localhost 'default port' 80}}`
has two keys, and `{{host $hostname}}` uses the value of the variable.

Recognize double braces in the parser when it expects a value, including
the right side of an assignment, a list element, and a command argument.
At the start of a command, `{{echo hello}}` retains its meaning as two nested
command groups. The brace pairs must be adjacent. A closing pair belongs
to the dictionary being parsed. Preserve ordinary single braces for commands
and substitutions. Ordinary shell word syntax applies inside collection
expressions, so commas remain part of bare words. The standalone data
reader has its own comma rule.

The default rcrs language uses this grammar in either dialect. With
`--rc-compat`, use the selected dialect's flat lists, variable expansion and
command-group grammar. Preserve inherited `RCRS_COMPAT=1` and the explicit
`--structured-data` override. Apply the same selection to `--check` and
execution. Missing closing delimiters and quotes request continuation.
Malformed expressions report source spans. A failed assignment leaves
an earlier binding intact.

## Expansion and the Unix boundary

Ordinary expansion preserves a value's shape when storing it or passing
it to a data-aware builtin or rc function. A one-based subscript selecting
one element returns that element, including a nested list. A range or
multiple subscripts return a list of the selected elements in order.
Counts on lists count immediate elements. An ordinary `for (row in $rows)`
iterates over the immediate elements of `rows`, binding each row whole.
Globs and stdout substitutions still produce sequences of shell words.
For example, `files=(*.rc)` collects the matching filenames, and
`args=(-v $files)` then includes that list as a single element. Classic
caret concatenation still operates on strings and flat lists of strings.

The flattening operators both visit list leaves from left to right. Each
empty list contributes zero words and each empty string contributes one.
Encountering a dictionary, function or other non-string leaf is a type
error. Use an explicit operation to choose dictionary keys, values, or pairs
and to convert typed scalars to text.

- `$_name` recursively flattens and splices the words at the expansion site.
  In a list expression, these become sibling elements. In a call, each
  becomes a separate argument. A standalone assignment such as
  `flat=$_args` stores the resulting flat list.
- `$"name` uses the same traversal and joins the words with single spaces
  to produce one string. An empty traversal produces an empty string.
  The Rakitzis spelling `$^name` has the same recursive behavior in rcrs mode.
- At an external command or other byte-argv boundary, a flat list can
  supply its immediate string elements, so `ls $files` works as usual.
  A nested list, dictionary, function, or typed scalar at that boundary
  produces a diagnostic before launch. Use `$_` for string trees,
  conversion for typed scalars, or `emit` for a document.

```rc
args=(-v $files)
ls $_args
flatargs=(-v $_files)
ls $flatargs
label=$"args
```

Both `ls` calls receive three arguments. The two filenames keep their
spaces. `label` is one string. Flattened words keep their byte boundaries
and are passed literally, including wildcard characters. One-level splicing
of a list of rows is a separate operation to consider.

### Leading underscores

In unquoted variable names immediately after `$`, double every literal
leading underscore. An additional underscore marks flatten-and-splice.
An even run reads the variable normally; an odd run flattens it. In both
cases, each pair contributes one leading underscore to the name.

| Variable | Ordinary read | Flatten and splice |
| --- | --- | --- |
| `files` | `$files` | `$_files` |
| `_hiddenvar` | `$__hiddenvar` | `$___hiddenvar` |
| `__hiddenvar` | `$____hiddenvar` | `$_____hiddenvar` |

Quoting the name gives an equivalent spelling, such as `$'_hiddenvar'`
or `$_'_hiddenvar'`. Assignment names and quoted names retain their
literal spelling. The rule applies only to underscores directly after
`$`, so `$"_hiddenvar` joins the value of `_hiddenvar`. Apply a subscript
before flattening or joining. A bare `$_` reports a missing operand, while
`$__` reads the variable `_`.
Both compatibility dialects retain their classic spellings in `--rc-compat`.

## Value types

Types belong to values. A binding can hold values of different types over
time. Ordinary shell words are byte strings, so `80` and `'80'` have the
same value when written in a shell expression. Typed scalars enter through
document readers and explicit conversions. Later work can revisit which
scalar types the shell exposes and how typed literals should be written.
See [type inspection and conversion](data-types.md).

The current data model retains null, booleans, UTF-8 strings, exact finite
numbers, lists, dictionaries, TOML date/time values, and supported
non-finite numbers from TOML and YAML. First-class functions can appear in
shell-local collections. Preserve numeric precision and date/time kind and
offset through data operations. Lists compare by position. Dictionaries
have case-sensitive keys, preserve insertion order, and compare independently
of key order.

Preserve Unix byte strings in ordinary rc words, including inside shell
collections. Validate UTF-8 when a text format or operation requires it.
An empty string, an empty list, unset, a missing lookup, and null are
distinct. Values that cannot use conventional rc environment encoding stay
shell-local. A fork inherits them under ordinary process isolation.

## Document readers and writers

`read FORMAT PATH` and `parse FORMAT TEXT` are ordinary data-capable command
calls that return the root value. Preserve their format-specific types.
Keep the [structured command result](data-operations.md#function-calls-and-structured-results)
independent from stdout and exit status. How to bind a command's returned
value to a name is open. A [data pipe](data-operations.md#data-pipe) can
already express a direct handoff between operations in the design.

| Format | Mapping |
| --- | --- |
| `rcrs` | Read one native data value using the rules below. |
| JSON | Follow RFC 8259. Reject duplicate object keys and invalid Unicode strings. Preserve exact finite numbers. |
| YAML | Read one YAML 1.2 core-schema document. Reject duplicate or non-string keys, custom tags, cyclic aliases and multiple documents. Bound the expansion of acyclic aliases. |
| TOML | Target TOML 1.0. Map tables to dictionaries and arrays to lists. Preserve the four date/time kinds and non-finite floats. |

Readers treat input as data. They report unsupported values and source
locations where available. Round trips preserve values, with comments,
original formatting and alias identity outside the contract. Keep using
format libraries for JSON, YAML, and TOML.
[JSON RFC 8259](https://www.rfc-editor.org/rfc/rfc8259) ·
[YAML 1.2.2](https://yaml.org/spec/1.2.2/) · [TOML 1.0](https://toml.io/en/v1.0.0)

### Native data documents

Use `()` for lists and `{{}}` for dictionaries, with one value at the root.
The native document reader works independently of shell evaluation.
Use rc single quotes and doubled apostrophes for strings. Bare `true`,
`false`, `null`, and whole-token JSON numbers are typed in value position.
Keys are strings. Whitespace and unquoted commas, including trailing
commas, separate elements. A quoted comma belongs to the string.
An unquoted `#` starts a comment. Variable references, globs, and command
syntax in a document are never evaluated.

The writer quotes strings so `'80'` and `80` round-trip as different
values. Native document parsing and shell expression evaluation share
collection delimiters and quoting. The document reader additionally
recognizes bare typed scalars, so round-trip typed data through
`parse rcrs` or `read rcrs`. Keep the format's existing representability
limits for date/time, non-finite numbers, and functions. Diagnose an
unrepresentable nested value with its path and write no partial document.

## Acceptance

- Check nesting from literals and variable expansion, empty collections,
  singleton identity, one-based subscripts, row iteration, and ordinary
  assignment including a copy of a dictionary.
- Verify dictionary syntax in assignments, nested lists, and command
  arguments. Cover quoted keys, duplicate decoded keys, missing values,
  continuation, and adjacent nested command groups in both dialects.
- Inspect external argv for recursive splicing and joining, filename spaces,
  empty strings, empty lists and literal metacharacters. Verify structured
  operands stay intact in functions and data-aware builtins. Test malformed
  names, each leading-underscore parity, quoted names, and classic expansion.
- Compare JSON, YAML, TOML, and native typed document round trips. Cover
  quoted numeric strings, exact large numbers, dates, non-finite values,
  duplicate keys, YAML aliases, and quoted or trailing commas. Check that a
  native document with a second root fails.
- Compare a theme declared with nested records to the equivalent flat
  record layout, including positional arguments to prompt functions.
