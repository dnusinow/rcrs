# Accessing and transforming structured data

The [structured values spec](structured-values.md) defines the value model,
literals, and format readers. This API follows
Clojure's approach of using a small vocabulary across collections, with rc's
one-based indexing convention and exit-status tests. [Clojure data structures](https://clojure.org/reference/data_structures)

The [type inspection and conversion spec](data-types.md) adds predicates
and scalar conversions.

## Function calls and structured results

Call functions as in rc. Define them with `fn name { ... }`, invoke them
with `name ARG ...`, and access arguments through `$1`, `$2`, and `$*`.
In the default rcrs mode, a function can take structured arguments
and return one value, including a function. A written list or dictionary is
one positional argument. `*{...}` unpacks a collection into several positional arguments. `**{...}` recursively projects its words.
A successful call can produce a value independently of stdout and exit
status. A function forwards the result of
its final command, including the result of a final group or the selected
branch of a final conditional. Use `yield VALUE` for an explicit early
result or to return a constructed value. It requires one value and completes
the current function successfully. `return [STATUS]` ends the current
function with a shell status, using the current status when omitted.

Structured results, stdout, and command status are independent. A standalone
value at the interactive prompt is shown by the shell's value renderer outside
the command's stdout. Scripts and intermediate statements may ignore unused
structured results. The ordinary stdout, status, and side effects still apply.
Use `:to FORMAT VALUE` for a document or `printf '%s\n' VALUE` for projected
words when deliberately writing to a byte sink such as `>/dev/null`.

## First-class functions

```rc
fn greet {
    printf 'Hello, %s!\n' $1
}

formatter=lam{
    printf '[%s]\n' $1
}

greet Sam
$formatter Sam
alias={:ref greet}
$alias Sam
```

Named functions and variables have separate namespaces. `fn NAME { ... }`
defines a dynamically scoped function. `fn NAME` removes only the named
function. The variables available to a named function are those active
when it is called. `:ref NAME` obtains a first-class reference to the current
named definition, which remains callable after that name is redefined or
removed.

`lam{ ... }` constructs an anonymous function without running its body.
Recognize unquoted `lam` in a value position when the opening brace is
adjacent. With a space, `f=lam { ... }` continues to be a scoped assignment.
In `--rc-compat`, both spacings use classic rc rules. Bind a callable with
ordinary `=`, pass it as one argument, or return it with `yield`. Call a
variable-held callable through its expansion, for example `$formatter Sam`.
A bare command name follows ordinary named-function, builtin, and executable
lookup.

Lambdas capture the variable bindings visible at construction by value.
Each invocation has fresh local bindings and gets its own
`$1`, `$2`, and `$*`. Nested lambdas can capture those local bindings.
Bare named commands resolve at invocation time, and a named function called
by a lambda sees the lambda's active variable bindings.
Lambda bodies run in the current evaluator when called directly, so process effects such
as stdout or a directory change follow the ordinary call context.

Use `fn NAME=VALUE` to install a fresh named definition from exactly one
callable, with dynamic variable scope.

```rc
name=Alice
callback=lam{ printf '%s\n' $name }
name=Bob
fn greet=$callback
$callback   # Alice
greet       # Bob
$0 -c greet # Bob
```

The original lambda retains its captured bindings. An invalid conversion
leaves the previous named definition in place.

A callable is an evaluator value. It can cross a function boundary and
be carried in a vector or dictionary. Explicit serialization or Unix argv
projection fails on a callable, including one nested in a collection.
Captured bindings stay within the shell. New native rcrs children inherit
named definitions and their namespace/import context. The `--clean` option
skips callable imports while still importing ordinary and explicitly exported
variables.

## Assignment and command results

Ordinary `=` binds a collection expression, a callable literal, or the
value of a variable. For example, `cfg={{host: localhost}}` and `copy=$cfg`
bind dictionaries. This revision retires the experimental `:=` operator
and the colon-prefixed collection literals.

Preserve rc's temporary assignment syntax. For example,
`cfg=read json settings.json` temporarily sets `cfg` to the string `read`
and runs the command `json settings.json`. Use `cfg={:read json settings.json}`
to bind a successful structured result in the current evaluator. A failure leaves the previous binding intact.
Use the [data pipe](#data-pipe) for direct handoffs.

Backquote substitution captures stdout in a subshell. A structured result
from the body needs an explicit consumer inside that body. Wrap the capture
in `ifs='' { ... }` to keep the complete serialized text as one word,
including its final newline (or use `foostring={:encode rcrs $foo}` for a
direct structured string without a subshell).

```rc
ifs='' {
    foostring=`{:to rcrs $foo}
}
```

Use the [substitution rules](../superpowers/specs/2026-12-12-command-substitution-design.md)
and [double-backquote retirement spec](../superpowers/specs/2026-12-26-retire-native-double-backquote-design.md)
for scoped `ifs`, NUL-delimited filenames, and failure recovery.

## Data pipe

Read `|>` as **data pipe**. In default rcrs mode, an unquoted `|>` connects
the structured result of one command to the final argument of the next
command. Use simple commands as stages. The shell runs them left to right
in the current evaluator and passes each value in a single argument slot.
The receiving function gets its written arguments first, then the incoming
value. If the stage has no written arguments, the incoming value is `$1`.

The two characters must be adjacent. Use `producer | >out cat` for a byte
pipe followed by an output redirect. In `--rc-compat`, the adjacent classic
spelling `producer |>out cat` also means a byte pipe and a redirect.

```rc
:read json settings.json |> decode-settings
:read json settings.json |> :get {{server, port}} |> :to json
decoder={:ref decode-settings}
predicate={:ref enabled}
load-documents |> :map $decoder
load-servers |> :filter $predicate
```

Use mixed pipes directly. `|>` binds more tightly than `|`, and each kind
associates from the left.

```rc
:read json settings.json |> :to rcrs | cat
cat settings.json | :read json - |> :get {{server, port}} |> :to json
```

When a data segment feeds a stdout byte pipe, its last stage supplies the
outgoing stream. Earlier stages keep the caller's stdout unless explicitly
redirected. A structured result at a stdout pipe or stdout redirection is
recursively projected into command words and applied until no result
remains. Use `:to FORMAT` to send a document from untrusted input. An explicit
result binding or data-pipe consumer takes precedence over application.
Input and stderr-only redirects preserve the value channel.

Each nonfinal stage must succeed and produce one structured result before
the following stage runs. Null and false are valid results. Stop the chain
on failure or a missing result. Earlier side effects still take place.
The last stage can write its output to stdout, as `:to FORMAT` does. When it returns
a value, the ordinary rules for interactive display and unconsumed results
apply.

`*{COMMAND ARG ...}` runs a producing call in the current shell and unpacks
the immediate elements of its list result or the keys of its dictionary result.
`**{COMMAND ARG ...}` recursively projects the result to ordinary rc words.
Both operators accept a lone collection literal or variable expansion as a
value operand and accept a data-pipe chain as a producing operand.
Use `{{...}}` for structured lists and dictionaries.

The native data library uses `rcrs:NAME` or `:NAME`. The command
`import rcrs NAME` creates a live alias in the current namespace.
An unqualified definition can shadow the alias.

```rc
fn load-config {
    :read json $1
}

load-config settings.json          # interactive shell displays the result
load-config settings.json |> :get {{server, host}} |> :to json
defaults={{server: {{host: localhost}}}}
load-config settings.json |> :merge $defaults |> :to json
```

`:read` takes a filename, with `'-'` reading standard input when the caller
supplies it explicitly. `:parse` takes text. Both return values through the
evaluator. A data operation error aborts the enclosing command or assignment
with a nonzero status and an operation-specific diagnostic. Ordinary
pipelines and redirections carry bytes. Use `:to rcrs $cfg | cat` to serialize
a collection into a byte pipe with an explicit format.
A flat list of words in command position supplies the command and its arguments,
including in byte pipes. Use `**{$name}` to flatten a structured command list explicitly
when it represents command words. A callable in command position runs as usual.

## First release

The collection called a list in the language is the ordered collection
called a vector in the existing builtin API. Keep the `vector` and
`vector?` builtin names and the `vector` type label in this revision.

A selector can be a single string key, a positive integer index, or a vector
of selectors for a nested path. Vector indices start at one. An empty path
selects the root. For example, `:get name $item` and `:get {{name}} $item`
select the same dictionary field.
Interpret each selector against the current container. A decimal digit
string such as `2` selects index 2 of a list and the string key `2` of a
dictionary. Lists also accept exact positive integer values as indices.
Dots and slashes inside strings are ordinary characters. A missing key or an
out-of-range index is absent. An invalid index or a path through a scalar
is a type or range error. A key whose value is null is present.

| Operation | Contract |
| --- | --- |
| `:read FORMAT PATH`, `:parse FORMAT TEXT` | Return the root value of a document from a file or string. |
| `:get PATH [DEFAULT] VALUE` | Return the selected value. If absent, return the supplied default or report a missing-path error. Errors on malformed paths still propagate. |
| `:has? SELECTOR VALUE` | Check presence of a dictionary key or nested path, including a present null. For a vector value and a non-vector selector, test element membership by value. Use a path such as `{{2}}` to test a vector position. |
| `:type VALUE` | Return a string naming the value's type. |
| `:count COLLECTION` | Return vector length or dictionary entry count as an integer. |
| `:keys DICT`, `:vals DICT`, `:entries DICT` | Return ordered vectors. Each entry is a two-element vector of key and value. |
| `:vector VALUE ...` | Construct a vector from resolved operands, including variable values. |
| `:assoc PATH NEW VALUE` | Return a copy with the final dictionary key inserted or replaced, or the final vector position replaced. Intermediate containers must exist. An empty path replaces the root. |
| `:dissoc KEY DICT` | Return a dictionary without the key. A missing key produces the original logical value. |
| `:conj [ITEM ...] VECTOR` | Append items in written order to the final vector operand and return a new vector. |
| `:merge DICT ...` | Merge left to right. Later values overwrite an existing key in place. New keys append in input order. This is a shallow merge. |
| `:encode FORMAT VALUE` | Return one UTF-8 string containing the serialized document. |

`**{...}` recursively projects lists and dictionaries and converts scalar
values to their rc word representations. Dictionaries contribute each key followed
by its projected value. Empty collections contribute no words, and empty strings
contribute one word. Projected arguments retain literal bytes without globbing or
splitting. Callable values fail projection. Explicit document serialization
preserves structure and types.

Boolean predicates return structured booleans independently of their successful
command status. Use rc's `~` pattern match to test their projected words in
conditionals, or keep the result typed when passing it to another data stage or
callback. Pass a single key directly or use a structured list for a nested path.

```rc
if (~ **{':has?' {{server, tls}} $cfg} true)
    echo 'tls is configured'

:assoc {{server, host}} 'example.test' $cfg |> :dissoc debug |> :to json > settings.new.json
```

`:to FORMAT VALUE` writes one encoded document to stdout, ending in a newline.
The explicit `rcrs` format writes a versioned [native data document](structured-values.md#native-data-documents).
Encoding preserves tree values across a same-format round trip. `:encode FORMAT
VALUE` returns the serialized document as a string without writing stdout.
`:to --pretty rcrs VALUE` writes a native document with two-space indentation and
one list element or dictionary entry per line. A successful `to` produces no
structured result. Encoding and output errors return recoverable command status.

```rc
:read json settings.json |> :to rcrs > settings.rcrsdata
:read rcrs settings.rcrsdata |> :to json
:read rcrs settings.rcrsdata |> :to --pretty rcrs
```

JSON rejects date/time and non-finite values. TOML requires a dictionary
root and rejects null. YAML emission uses its core value model and rejects
TOML date/time values whose type it cannot preserve. Cross-format conversion
reports an unrepresentable value with its path. Writers preserve dictionary
order and emit no partial document on conversion error.

## Additional collection operations

These operations are eager and use the same call syntax and value semantics
as lookup and editing.

| Operation | Contract |
| --- | --- |
| `:first VECTOR`, `:rest VECTOR` | Return the first item or the tail. An empty vector yields null for `first` and an empty vector for `rest`. |
| `:take COUNT VECTOR`, `:drop COUNT VECTOR` | Take or drop a nonnegative count from the front, clamped to the length. |
| `:slice FROM TO VECTOR` | Use one-based bounds with an exclusive end. The end may equal length plus one. |
| `:concat VECTOR ...`, `:reverse VECTOR` | Join vectors in operand order or reverse a single vector. Incoming data-pipe operands occupy the final position. |
| `:select-keys KEYS DICT`, `:rename-keys RENAMES DICT` | Preserve input order, skip absent requested keys, and reject collisions on rename. |
| `:eq? A B`, `:null? VALUE`, `:empty? VALUE` | Test structural equality, null, or an empty string or collection. Function equality compares identity. |
| `vector?`, `dict?`, `string?`, `number?`, `boolean?`, `function?` | Test the type of one value. |
| `:map FUNCTION VECTOR`, `:filter FUNCTION VECTOR` | Call once per item in order. Collect returned values or retain original items for which the callback returns true. Filter requires a boolean. |
| `:reduce FUNCTION INITIAL VECTOR` | Pass the accumulator and next item to the callback, in that order. Return the final accumulator. |
| `:update PATH FUNCTION VALUE` | Look up an existing value, pass it to the callback, and replace it with the result. |
| `:sort-by FUNCTION VECTOR` | Compute one key per item, in input order. Sort stably on homogeneous string or finite number keys. |
| `:group-by FUNCTION VECTOR` | Require a string key per item and return a dictionary of vectors in first-seen order. |

The collection operations take a callable value. Bind a named reference
using `callback={:ref name}` and pass `$callback`. You can also pass a bound
lambda as `$variable` or an inline `lam{ ... }`.
All three use the same invocation and result rules. Each callback must
succeed and return one value. An error stops the operation. Earlier callback
side effects still take place.
Lazy sequences can follow separately.

## Acceptance

- Call `read`, `parse`, and `get` through the ordinary dispatcher. Verify
  forwarding through a function, final group, and selected conditional
  branch, with stdout and shell side effects following ordinary call rules.
- Bind and pass nested lists, dictionaries, and functions using ordinary
  assignments and value arguments. Check scoped assignments keep their
  classic interpretation when followed by a command.
- Exercise data pipe chains with multiple stages, explicit arguments in the
  receiving command, null and false results, and a final stdout-only stage.
  Check stdout routing, left-to-right effects, grouping with byte pipes,
  classic mode parsing, and early stops on failure or missing results.
- Check that backquotes retain subshell isolation and dialect-specific
  stdout splitting, including an explicit separator. An ordinary structured
  result inside a backquote does not itself write bytes.
- Check that a standalone result renders interactively and ordinary unused
  results are ignored in scripts and intermediate statements. Verify explicit
  serialization with `:to FORMAT`, and check that flat word lists in command
  position still run the intended command in a byte pipeline.
- Read one JSON fixture and access it by string keys and one-based vector
  positions. Cover punctuation in keys, missing keys, explicit null, default
  values, invalid paths, and shell-visible predicate exit codes.
- Use an argv fixture to prove projection preserves empty words and words with
  spaces or wildcard characters. Assert that passing a dictionary directly to
  an external command fails before launch.
- Update a deeply nested value and compare both old and new trees. Verify
  key iteration order, duplicate key rejection at read time, overwrite
  ordering in merge, and order-independent dictionary equality when exposed.
- Encode and read each supported format. For `rcrs`, exercise
  `:to rcrs` to a file and `:parse rcrs` on the result of `:encode rcrs`.
  Compare the resulting values and dictionary iteration order. Verify
  diagnostics include the path of a value that the output format cannot
  represent.
- Bind, copy, and invoke both named and anonymous functions. Verify that a
  lambda body runs only when called, a copied function survives rebinding
  its original name, and captured variables outlive their defining call.
  Check recursion by global command name, positional arguments, and
  rejection at the serialization and argv boundaries.
- For higher-order operations, test evaluation order, missing or multiple
  callback results, non-boolean predicates, and early propagation of failures.
