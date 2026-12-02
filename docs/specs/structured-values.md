# Structured values and data readers

Status: experimental design. The [data operations spec](data-operations.md)
defines how scripts load, inspect, transform, and export these values.

## Design

A structured value occupies one slot in an rc word list. Ordinary parentheses
keep rc's flat list semantics, including when one slot contains a structured
value. Square brackets construct an ordered vector and braces construct a
dictionary. Once inside a data form, brackets and braces can nest freely.
This borrows the collection notation from Clojure and the separation between
returned values and command output from es. [Clojure Reader](https://clojure.org/reference/reader) ·
[Haahr and Rakitzis, Es](https://web.mit.edu/~yandros/doc/es-usenix-winter93.html#Return-Values)

```rc
layout := :[
    {kind cwd, style directory},
    {kind status, when failure},
    {kind function, name prompt_workspace, args ['current project']},
]

theme define my-workbench $layout
```

Here `$layout` expands to one vector containing three dictionaries. In
`(a $layout b)` the vector stays in the middle slot. A data-capable builtin
such as `theme define` can receive it directly. Theme definitions using
[flat record lists](themes.md) continue to work.

The prefixes `:[` and `:{` introduce structured literals. A separate
`:=` binds the value to the name on its left. The literal has the same
spelling when it supplies an anonymous value to a command.

```rc
ports := :[80 443]
server := :{host localhost, port 80}
get :[host] $server
```

The final line passes the anonymous vector `:[host]` as a path. It creates
no variable. The call's result follows the ordinary
[structured result rules](data-operations.md#function-calls-and-structured-results).

## Syntax and parsing

- The rcrs CLI enables structured data by default in either dialect.
  `--rc-compat` selects classic grammar and execution, including for words
  with the prefixes below. A nested rcrs invocation inherits classic mode
  through `RCRS_COMPAT=1`. An explicit `--structured-data` overrides it.
  Apply the same selection to script checking and execution.
- An unquoted `:[` or `:{` at the start of a shell word enters the data
  reader. The colon must be adjacent to the opening delimiter. A matching
  closing delimiter ends the form. Inside it, nested brackets and braces
  need no colon. Quote a word that should stay literal, as in `':[ab]'`.
  A colon elsewhere in a shell word keeps its ordinary meaning.
- In binding position, a bare variable name and a separate `:=` can be
  followed by an ordinary data literal. `ports := :[80 443]` and
  `server := :{host localhost}` use the same literal grammar as their
  anonymous forms. The [binding grammar](data-operations.md#bind-a-structured-value)
  also accepts a simple command after `:=`.
- Vectors contain zero or more whitespace-separated values. Dictionaries
  contain zero or more alternating string keys and values. Keys can be bare or
  quoted. They are always strings, so `{123 abc}` has the string key `123`.
  Reject a missing value, a non-string key, and a duplicate decoded key.
- Use rc single quotes with doubled apostrophes for strings. Bare tokens are
  strings, except that `null`, `true`, `false` and tokens matching JSON's
  whole-token number grammar are typed in value position. Quote `'true'`
  or `'001'` to make string intent explicit. An unquoted `#` starts a line
  comment. Inside a data literal, commas are whitespace. Leading, repeated,
  and trailing commas are valid and never create elements. A comma inside
  a quoted string stays part of the string. Use `[]`, `{}`, and `''` for
  the three empty values. [Clojure Reader](https://clojure.org/reference/reader#_maps)
- The first reader handles literal data and performs no interpolation,
  globbing, or shell evaluation inside a literal. A dollar sign inside a bare
  or quoted string is literal. Build a value from a variable with operations
  such as `assoc` or `vector` in an ordinary call and [bind its result](data-operations.md).
- Shell syntax resumes after the matching delimiter. Globs such as `[ab]*`,
  descriptor syntax such as `>[2=1]`, command blocks, and comments retain their
  shell meanings outside data forms, where commas remain ordinary word
  characters. Incomplete delimiters and quotes trigger
  interactive continuation. Mismatched delimiters and malformed pairs produce
  source-spanned diagnostics. `--check` validates inline syntax without reading
  files or executing expressions.
- The first grammar has vectors and string-keyed dictionaries. Record types,
  set literals, reader macros, and keyword values can be evaluated separately.
  In particular, `#{` keeps its rc comment meaning at the shell level.

## Values and the Unix boundary

Types belong to values, not bindings. A binding can hold values of different
types over time without a declaration. Operations use the type of the value
they receive. See the [type inspection and conversion proposal](data-types.md).

Use an immutable tree containing null, booleans, UTF-8 strings, numbers,
vectors, and dictionaries. The evaluator also supports
[first-class functions](data-operations.md#first-class-functions) as
shell-local values. A vector or dictionary in memory may contain a callable.
Readers produce data values, and writers report a path if a value contains
a callable. Preserve number precision across reads and writes.
Finite numbers use an exact decimal coefficient and exponent, with a numeric
comparison independent of the original spelling. The common model also
includes TOML date/time values with their kind and offset, if any, and
non-finite numbers from TOML and YAML's core schema. Numeric arithmetic can be
designed separately. Dictionaries preserve insertion order for iteration and
emission. Their keys are case-sensitive strings and dictionary equality ignores
key order. Vectors compare by position.

A regular rc word remains a byte string. Validate UTF-8 at conversion into
the data model, preserving Unix byte strings in ordinary rc arguments and
paths. A structured scalar, including a string, can travel in a shell-local
variable, positional parameter, or argument to a data-aware builtin. Empty
rc lists, empty vectors, empty strings, missing lookups, and null have distinct
meanings. A missing lookup is an operation result, with its handling defined
in the [access spec](data-operations.md).

Before crossing into external argv, path operands, here-string text, or an
ordinary byte-only builtin, explicitly project a structured value to words or
serialize it. Report a type error on an implicit conversion, including on
`^`, glob matching, and string flattening. Structured variables are
shell-local and absent from the exported environment. A fork inherits the
tree under normal process isolation. A structured result binding runs
in the current evaluator. A fresh exec sees only explicitly serialized values and
conventional rc exports.

## File readers

`read FORMAT PATH` and `parse FORMAT TEXT` are data-capable builtins in the
[data API](data-operations.md). Invoke them with ordinary command syntax.
Bind a result in the current shell, as in
`cfg := read json settings.json`, or return it from a
function by calling `read` as its final command. An unused result is
displayed interactively or diagnosed in a script, as described in the
[data operations spec](data-operations.md). `read` reads one document and
returns its root value. `parse` parses a string using the same rules. The
format is explicit and independent of the filename. Both yield the same
tree as equivalent literals. A parse error gives the format and source
location where available, and a failed read leaves the target assignment
unchanged.

| Format | Initial mapping |
| --- | --- |
| `rcrs` | Read one value in rcrs data notation. Accept collection literals starting with `:[` or `:{` and scalar values using the data reader’s token and quoting rules. |
| JSON | Follow RFC 8259 for the supported value model. Reject duplicate object keys and invalid Unicode strings. Preserve exact finite numbers. |
| YAML | Read one YAML 1.2 document using the core schema. Map sequences and string-keyed mappings directly. Reject duplicate or non-string keys, custom tags, cyclic aliases and multiple documents. Expand acyclic aliases to ordinary values under a bounded work and output budget. |
| TOML | Target TOML 1.0. Tables become dictionaries and arrays become vectors. Preserve the four date/time kinds and non-finite floats. |

Readers treat their inputs as data. They report limits and unsupported values
rather than partially loading a document. Serialization is specified in the
[access spec](data-operations.md). Comments, original formatting, and YAML
alias identity are outside the round-trip contract.

Format references: [JSON RFC 8259](https://www.rfc-editor.org/rfc/rfc8259) ·
[YAML 1.2.2](https://yaml.org/spec/1.2.2/) · [TOML 1.0](https://toml.io/en/v1.0.0)

## Native data documents

The `rcrs` format uses the inline data reader as a standalone reader. It
consumes exactly one value and permits whitespace and comments around it.
A collection root uses the same prefixed form as inline source, with bare
brackets and braces for nested collections. A scalar root uses the
literal's value rules. For example, a file containing `42` reads as a number,
and a file containing `'42'` reads as a string. The reader rejects trailing
forms and shell code. Reading an emitted array or dictionary and pasting
that document as an inline literal produce the same tree.

The writer emits one readable value. Use `:[...]` or `:{...}` at a collection
root, plain nested delimiters, and rc single-quoted strings with doubled
apostrophes. Emit numbers in the data reader’s numeric grammar and preserve
dictionary insertion order. The writer can choose indentation and separators.
Layout, comments, and discretionary commas are source formatting.

Round-trip strings, booleans, null, finite numbers, vectors, and dictionaries,
including empty values. Report the path of an unrepresentable value, such
as a date/time or non-finite number, until the literal syntax can preserve
its type. See [reading and writing native data](data-operations.md#first-release).

## Implementation and acceptance

1. Implement the tree and JSON reader, then expose lookup and projection through
   the value-call interface. Round-trip a document with nested arrays,
   exact large numbers, empty values and null. Verify malformed imports leave
   existing bindings intact.
2. Add the data reader and editor continuation. Check the complete existing
   parser and execution suites in classic mode. In default mode,
   cover adjacent colon and bracket tokens, quoting, flat shell lists, nesting,
   duplicate keys, incomplete prompts, and original glob and redirect syntax.
   Verify that `ports := :[80 443]` binds the same vector that `:[80 443]`
   passes as an argument, and exercise dictionary bindings and invalid
   literals that leave an earlier binding intact.
   Verify `:[, a,, b,]` and `:[a b]` produce the same vector, `:{a 1,}` produces
   one entry, and `:{a,}` still reports a missing value. Check that
   `:['a,b']` preserves the quoted comma and ordinary rc `echo a,b` still
   receives a single word.
3. Add YAML and TOML with equivalent-document tests plus format-specific cases
   for aliases, duplicate keys, dates, and non-finite numbers. Verify unsupported
   inputs and unrepresentable outputs have diagnostics.
4. Teach `theme define` to accept a vector of dictionaries as well as its legacy
   record list. Compare both spellings of the same layout, including configured
   function argument boundaries and live edits after selection.
5. Add `rcrs` to the readers and writers. Check
   `parse rcrs` of `encode rcrs` for nested collections, scalar roots, quoted
   commas, doubled apostrophes, and large finite numbers. Check that an
   emitted collection parses as an inline literal, that a second root is
   rejected, and that a rejected value produces no partial output.
