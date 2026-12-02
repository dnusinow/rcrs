# Accessing and transforming structured data

Status: experimental design. The [structured values spec](structured-values.md)
defines the value model, literals and format readers. This API follows
Clojure's approach of using a small vocabulary across collections, with rc's
one-based indexing convention and exit-status tests. [Clojure data structures](https://clojure.org/reference/data_structures)

The [type inspection and conversion proposal](data-types.md) adds predicates
and scalar conversions.

## Function calls and structured results

Call functions as in rc. Define them with `fn name { ... }`, invoke them
with `name ARG ...`, and access arguments through `$1`, `$2`, and `$*`.
In the default rcrs mode, a function can take structured arguments
and return one value, including a function. A successful call can produce a value
independently of stdout and exit status. A function forwards the result of
its final command, including the result of a final group or the selected
branch of a final conditional. Use `yield VALUE` for an explicit early
result or to return a constructed value. It requires one value and completes
the current function successfully. Existing status-oriented `return`
retains its dialect behavior.

A structured result stays structured until a consumer explicitly projects,
serializes, or discards it. A standalone value at the interactive prompt is
shown by the shell's value renderer outside the command's stdout. In scripts,
a value with no consumer is an error. A value from an earlier statement in
a function or command list also requires a consumer. The diagnostic points
to the producing command and suggests binding, emission, or
`data discard COMMAND ARG ...`. This last form runs the ordinary call,
preserves its stdout and status, and explicitly drops its value.
Ordinary commands that produce only stdout and status keep their behavior.

## First-class functions

```rc
fn greet {
    printf 'Hello, %s!\n' $1
}

formatter := :fn {
    printf '[%s]\n' $1
}

greet Sam
formatter Sam
$formatter Sam
alias=$greet
$alias Sam
```

`fn NAME { ... }` keeps rc's definition syntax, positional parameters, and
ordinary call behavior. With structured data enabled, it places a callable
in the same global namespace as other bindings. For an unshadowed global
binding, `$greet` yields the function object from `fn greet { ... }`.
Redefining a global name replaces its value. An alias that already holds the
original function keeps it. `fn NAME` removes a callable binding. In classic mode, use the selected rc dialect's existing namespace rules.

`:fn { ... }` constructs an anonymous function without running its body.
Recognize the unquoted `:fn` word followed by a brace-delimited body in a
value position. It can be bound with `:=`, passed directly as an argument,
copied by ordinary variable assignment, or returned with `yield`. A callable
occupies one shell argument slot. In command position it can be invoked
by its name or by expansion. A non-callable binding does not intercept
ordinary builtin or path lookup. Quoting a literal `:fn` leaves it a word.

For this draft, lambdas capture the variable bindings visible at construction
by value. Each invocation has fresh local bindings and gets its own
`$1`, `$2`, and `$*`. Nested lambdas can capture those local bindings.
Named `fn` functions retain their ordinary rc scope behavior. Lambda bodies
run in the current evaluator when called directly, so process effects such
as stdout or a directory change follow the ordinary call context.

A callable is an evaluator value. It can cross a function boundary and
be carried in a vector or dictionary. Explicit serialization or Unix argv
projection fails on a callable, including one nested in a collection.
Captured bindings stay within the shell rather than becoming environment
entries.

## Bind a structured value

`:=` binds a structured value to a name. Recognize it after a bare variable
name and whitespace at the start of a command, in the default rcrs mode.
Require whitespace on both sides of `:=`. An unquoted `:[`, `:{`, or `:fn`
followed by a body at the start of the right side introduces a literal.
Otherwise, parse a simple command or a [data pipe chain](#data-pipe).

| Form | Source |
| --- | --- |
| `NAME := :[VALUE ...]` | A vector literal. |
| `NAME := :{KEY VALUE ...}` | A dictionary literal. |
| `NAME := :fn { ... }` | A function literal. |
| `NAME := COMMAND ARG ...` | The result of a simple command in the current shell. |
| `NAME := COMMAND :\| COMMAND ...` | The final result of a data pipe chain. |

Read one literal through its matching closing delimiter. Extra words
after that literal are an error. The same literal, such as `:[a b c]`,
can supply an anonymous value as a command argument. See the
[collection grammar](structured-values.md#syntax-and-parsing).

In the command form, run the simple command once in the current evaluator
using ordinary rc lookup and argument expansion. Stdout, stderr, and function side effects follow
ordinary rc rules, including explicit redirections on the command.

The binding ends at a normal command boundary, such as a newline,
semicolon, closing brace, `&&`, or `||`. A binding used as a stage of an
ordinary byte pipeline or as a background command is an error. A successful binding
stores one value in one slot using ordinary variable scoping.
It participates in `&&` and `||` through its exit status. A malformed
literal, failed command, or missing result leaves the previous binding
unchanged. Other side effects of an invoked command still take place.

Backquote substitution continues to capture stdout in a subshell, using
the selected dialect's byte-splitting and status rules. A structured result
from the body needs an explicit consumer inside that body. Use
`` foostring=`{emit $foo} `` to capture serialized output with ordinary `ifs`
splitting. Use ``` foostring=``''{emit $foo} ``` to keep the entire document,
including its final newline, in one word.

## Data pipe

Status: proposed.

Read `:|` as **data pipe**. In default rcrs mode, an unquoted `:|` connects
the structured result of one command to the final argument of the next
command. Use simple commands as stages. The shell runs them left to right
in the current evaluator and passes each value in a single argument slot.
The receiving function gets its written arguments first, then the incoming
value. If the stage has no written arguments, the incoming value is `$1`.

```rc
read json settings.json :| decode-settings
cfg := read json settings.json :| decode-settings
port := read json settings.json :| get :[server port]
read json settings.json :| get :[server port] :| emit json
load-documents :| map $decode-settings
load-servers :| filter $enabled
```

Stage stdout and stderr follow ordinary shell rules, including explicit
redirections. `|` still connects byte streams, and classic rc mode retains
its existing parsing. Use a brace group to place a data pipe chain inside
an ordinary byte pipeline, for example `{ read json settings.json :| emit } | cat`.
Require grouping when mixing the two pipe operators in one command.

Each nonfinal stage must succeed and produce one structured result before
the following stage runs. Null and false are valid results. Stop the chain
on failure or a missing result and leave any `:=` destination unchanged.
Earlier side effects still take place. The last stage may write stdout
without yielding a value, as `emit` does. With `:=`, it must return a
structured result. Otherwise, the ordinary rules for interactive display
and unconsumed results apply.

`words{COMMAND ARG ...}` runs a value-producing call in the current shell
and explicitly projects the result to ordinary rc words. Use `:[...]` and `:{...}` for
structured literal arguments. Data builtins may convert an ordinary UTF-8
word to a data string where they accept a value. Formats and filenames are
conventional string arguments.

`read`, `parse`, `get`, and the other functions below are data-capable
builtins registered when the extension is enabled. They use the normal rc
function and builtin lookup order. A function can override one of these
names just like any other builtin. Existing commands on `$path` with the
same name can be called by pathname.

```rc
fn load-config {
    read json $1
}

load-config settings.json          # interactive shell displays the result
cfg := load-config settings.json
host := get :[server host] $cfg
defaults := parse json '{"server":{"host":"localhost"}}'
merged := merge $defaults $cfg
args=words{get :[server curl_args] $cfg :[]}
printf '%s\n' words{get :[server host] $cfg}
curl $args
```

`read` takes a filename, with `'-'` reading standard input when the caller
supplies it explicitly. `parse` takes text. Both return values through the
evaluator. A data operation error aborts the enclosing command or assignment
with a nonzero status and an operation-specific diagnostic. Ordinary
pipelines and redirections carry bytes. When a simple stage feeds stdout into
a byte pipe and expands to one non-callable structured value, serialize it
to stdout using the native `rcrs` format, with a final newline. For example,
`$cfg | cat` emits the same bytes as `builtin emit rcrs $cfg | cat`.
Structured literals work the same way. A callable in command position runs
as usual. A command's structured return value still needs an explicit
consumer. Use `emit FORMAT VALUE` to choose another output format.
External programs continue to communicate through argv, byte streams,
and numeric exit status.

## First release

A selector can be a single string key, a positive integer index, or a vector
of selectors for a nested path. Vector indices start at one. An empty path
selects the root. For example, `get name $item` and `get :[name] $item`
select the same dictionary field.
Dots and slashes inside strings are ordinary characters. A missing key or an
out-of-range index is absent. An invalid index or a path through a scalar
is a type or range error. A key whose value is null is present.

| Operation | Contract |
| --- | --- |
| `read FORMAT PATH`, `parse FORMAT TEXT` | Return the root value of a document from a file or string. |
| `get PATH [DEFAULT] VALUE` | Return the selected value. If absent, return the supplied default or report a missing-path error. Errors on malformed paths still propagate. |
| `has? SELECTOR VALUE` | Check presence of a dictionary key or nested path, including a present null. For a vector value and a non-vector selector, test element membership by value. Use a path such as `:[2]` to test a vector position. |
| `type VALUE` | Return a string naming the value's type. |
| `count COLLECTION` | Return vector length or dictionary entry count as an integer. |
| `keys DICT`, `vals DICT`, `entries DICT` | Return ordered vectors. Each entry is a two-element vector of key and value. |
| `vector VALUE ...` | Construct a vector from resolved operands, including variable values. |
| `assoc PATH NEW VALUE` | Return a copy with the final dictionary key inserted or replaced, or the final vector position replaced. Intermediate containers must exist. An empty path replaces the root. |
| `dissoc KEY DICT` | Return a dictionary without the key. A missing key produces the original logical value. |
| `conj VECTOR VALUE ...` | Append elements and return a new vector. |
| `merge DICT ...` | Merge left to right. Later values overwrite an existing key in place. New keys append in input order. This is a shallow merge. |
| `encode FORMAT VALUE` | Return one UTF-8 string containing the serialized document. |

`words{...}` projects a string, boolean, finite number, or date/time to one
ordinary word. A vector projects each scalar in order, with an empty vector
yielding no words. Preserve a string containing spaces or an empty string as
one argument. A nested vector, dictionary, null or non-finite number causes
a projection error. Treat projected words as literal arguments and skip
globbing. Scripts can explicitly serialize any supported structure before
passing it to external tools.

`data test OP OPERAND ...` runs a boolean operation and maps true to status
0, false to 1, and an operation error to 2. This works in ordinary rc
conditionals. Pass a single key directly or use a `:[...]` literal for a
nested path.

```rc
if (data test 'has?' :[server tls] $cfg)
    echo 'tls is configured'

changed := assoc :[server host] 'example.test' $cfg
changed := dissoc debug $changed
emit json $changed > settings.new.json
```

`emit [FORMAT] VALUE` writes one encoded document to stdout, ending in a
newline. The default `rcrs` format writes
[native data documents](structured-values.md#native-data-documents) for
inspection, fixtures, or editing. Encoding preserves tree values across a
same-format round trip. The same native reader backs `read rcrs` and
`parse rcrs`. `data emit FORMAT VALUE` is also supported.

```rc
cfg := read json settings.json
emit $cfg > settings.rcrsdata
restored := read rcrs settings.rcrsdata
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
| `first VECTOR`, `rest VECTOR` | Return the first item or the tail. An empty vector yields null for `first` and an empty vector for `rest`. |
| `take COUNT VECTOR`, `drop COUNT VECTOR` | Take or drop a nonnegative count from the front, clamped to the length. |
| `slice FROM TO VECTOR` | Use one-based bounds with an exclusive end. The end may equal length plus one. |
| `concat VECTOR ...`, `reverse VECTOR` | Join vectors or reverse their order. |
| `select-keys DICT KEYS`, `rename-keys DICT RENAMES` | Preserve input order, skip absent requested keys, and reject collisions on rename. |
| `eq? A B`, `null? VALUE`, `empty? VALUE` | Test structural equality, null, or an empty string or collection. Function equality compares identity. |
| `vector?`, `dict?`, `string?`, `number?`, `boolean?`, `function?` | Test the type of one value. |
| `map FUNCTION VECTOR`, `filter FUNCTION VECTOR` | Call once per item in order. Collect returned values or retain original items for which the callback returns true. Filter requires a boolean. |
| `reduce FUNCTION INITIAL VECTOR` | Pass the accumulator and next item to the callback, in that order. Return the final accumulator. |
| `update VALUE PATH FUNCTION` | Look up an existing value, pass it to the callback, and replace it with the result. |
| `sort-by FUNCTION VECTOR` | Compute one key per item, in input order. Sort stably on homogeneous string or finite number keys. |
| `group-by FUNCTION VECTOR` | Require a string key per item and return a dictionary of vectors in first-seen order. |

The collection operations take a callable value. Pass a named function as
`$name`, a bound lambda as `$variable`, or an inline `:fn { ... }`.
All three use the same invocation and result rules. Each callback must
succeed and return one value. An error stops the operation and preserves an
existing destination binding. Earlier callback side effects still take place.
Lazy sequences can follow separately.

## Acceptance

- Call `read`, `parse`, and `get` through the ordinary dispatcher. Use
  consecutive bindings to pass one result into another call. Verify
  forwarding through a function, final group, and selected conditional
  branch. Check that a binding preserves shell state changes and leaves
  stdout on its normal path.
- Cover literal vector and dictionary bindings, the same forms passed as
  anonymous arguments, and disambiguation between a prefixed literal
  and a simple command beginning with the ordinary `[` command. Cover failure, a missing result, command boundaries,
  and quoted `:=` words. Reject pipelines and background commands in a binding. Verify
  ordinary rc assignments and arguments with structured data disabled.
- Exercise data pipe chains with multiple stages, explicit arguments in the
  receiving command, null and false results, and a final stdout-only stage.
  Check stdout routing, left-to-right effects, grouping with byte pipes,
  classic mode parsing, and binding preservation on failure or missing results.
- Check that backquotes retain subshell isolation and dialect-specific
  stdout splitting, including an explicit separator. An unconsumed
  structured result inside a backquote produces an error.
- Check that a standalone result renders interactively and reports an
  unconsumed value in a script. Cover an intermediate function result,
  intentional discard, and errors for unconsumed results in byte pipelines.
  Verify that only a bare value in a stdout-producing stage gets implicit
  native serialization and that a callable still runs in that position.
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
  `emit` to a file and `parse rcrs` on the result of `encode rcrs`.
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
