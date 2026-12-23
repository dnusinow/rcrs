# Structured values and data readers

The [data operations spec](data-operations.md) covers functions, readers, and
operations on these values.

## Collections and assignment

Use ordinary rc assignment with `=`. Parentheses concatenate ordinary rc
argument sequences. Adjacent double braces construct one structured list or
dictionary in value position.

```rc
files=('one file' 'two files')
args=(-v $files)
ports={{80, 443}}
cfg={{host: localhost, ports: $ports}}
copy=$cfg
```

`args` contains three word arguments. `copy` holds the same dictionary as
`cfg`. The literal `{{a, {{b, c}}, d}}` is one list with three immediate
elements. `()` is an empty argument sequence, `{{}}` an empty list,
`{{:}}` an empty dictionary, and `''` one empty word.

A dictionary has comma-separated entries with a colon separating the key
from the value. Keys use ordinary rc word quoting and must evaluate to one
UTF-8 string. Values can be any supported value. Reject duplicate keys after
expansion and quote decoding. The literal `{{host: localhost, 'default port': 80}}`
has two keys.

Recognize double braces when the parser expects a value, including the right
side of an assignment, a collection element, and a command argument. At the
start of a command, `{{echo hello}}` retains its meaning as two nested command
groups. The brace pairs must be adjacent. Preserve ordinary single braces for
commands and substitutions.

The default rcrs language uses this grammar in either dialect. With
`--rc-compat`, use the selected dialect's ordinary rc grammar. Apply the same
selection to `--check` and execution. Missing closing delimiters and quotes
request continuation. A failed assignment leaves an earlier binding intact.

## Expansion and the Unix boundary

Ordinary expansion preserves collection values as single argument slots when
storing them or passing them to data-aware builtins and native functions.
Ordinary word sequences expand their existing slots. A loop over one structured
list iterates its immediate elements, and a dictionary iterates its keys in
insertion order. A loop over an explicit argument sequence iterates its existing
slots, including a singleton sequence containing a nested collection.

- `*{$name}` unpacks one structured list into its immediate elements, or a
  dictionary into its keys. An empty collection contributes no arguments.
- `*_{$name}` recursively projects one structured value into ordinary words.
  Lists contribute their elements, dictionaries contribute each key followed by
  the words projected from its value, and scalars contribute one word. Shell-local
  callables cannot be projected.
- Both operators can obtain the value from one producing call or a data-pipe chain.
  A lone variable expansion reads its value without dispatching it as a command.
- `$"name` joins the recursively projected words with single spaces to produce
  one string. The Rakitzis spelling `$^name` behaves the same way.
- External programs and byte-oriented builtins automatically use recursive
  projection. Projected words retain their exact boundaries and byte content.
  Empty strings contribute one word and wildcard bytes are literal. External
  argv and redirection pathnames cannot contain NUL.

```rc
args={{-v, {{$files}}}}
ls $args
flatargs=*_{$args}
ls $flatargs
label=$"args
```

Both `ls` calls receive three arguments. The two filenames keep their spaces.
`label` is one ordinary string. Underscores remain ordinary variable-name
characters, so `$_hidden` reads the variable `_hidden`.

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
value to a name is open. Use the [data pipe](data-operations.md#data-pipe)
`|>` for a direct handoff between operations.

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
