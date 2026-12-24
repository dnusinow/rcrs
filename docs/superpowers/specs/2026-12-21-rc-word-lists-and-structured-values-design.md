# rc argument lists and structured values

**December 21, 2026 · Agreed design direction, specification under review**  
**Target:** Both native rcrs dialects. The current implementation is at `18d66eb`.

**Implementation plan:** [Staged implementation and validation](../plans/2026-12-22-rc-word-lists-and-structured-values.md).

This design resolves the argument model raised in [RC-02 of the architectural review](../../architecture-review/02-rc-language-design.md). It replaces the value-model, collection-literal, and expansion portions of the current [structured values spec](../../specs/structured-values.md) when implemented. Remaining interface details are listed in the [open design questions](#open-design-questions).

Examples using unqualified native data operation names assume `import rcrs`
unless explicitly demonstrating qualified access.

## 1. Intent and approaches

An ordinary rc script should compose arguments the way an rc programmer expects. Word lists, globs, command substitution, range selection, function arguments, and forwarding must fit one consistent model. Structured data should have an equally predictable way to retain its shape across function calls and data pipelines.

Three approaches were considered:

| Approach | Tradeoff |
| --- | --- |
| Keep the present typed parenthesized-list model | Nested data is convenient, but ordinary rc argument composition needs recursive splicing and function calls differ from external command calls. |
| Return to classic rc values and delegate structured operations to external tools | The shell's language is small. Native menus, prompts, preferences, and callbacks would need another way to exchange structured data. |
| Restore rc argument sequences and provide explicit structured collections | Preserves rc word-list composition while allowing typed values, nested records, and direct value-pipe handoffs. Requires migration of native data syntax and existing programmable interfaces. |

The third approach is the agreed direction. Keep Unix byte-oriented argument and pipeline behavior. Use explicit structured syntax where data needs identity, nesting, or type information. The following sections specify the agreed argument, pipeline, status, function and namespace contracts.

## 2. Two kinds of sequences

### Ordinary rc argument sequences

`(...)` groups an ordinary rc argument sequence. Parentheses concatenate their elements' argument sequences recursively. A word contributes one argument, an empty word contributes one empty argument, and an empty list contributes no arguments. An expansion contributes its arguments without re-tokenizing bytes. Keep classic glob eligibility and quote provenance, scope, subscripts, carets, and command substitution semantics for ordinary words.

```rc
files=('one file' 'two files')
args=(-v $files)

fn f { echo $#* }

f $files         # 2
f $args          # 3
f (a (b c) d)    # 4
```

`x=hello` and `x=(hello)` are equivalent ordinary one-word bindings. `x=()` is an empty argument sequence. Quoted and expanded Unix path bytes stay literal, including whitespace, wildcard characters, and invalid UTF-8 bytes.

### Structured values

Use adjacent double braces in a value or argument position to construct one structured collection. A structured list (an ordered vector in the data model) and a dictionary are each a single argument value. They may contain scalars, nested collections of either kind, and the existing supported shell-local value types.

```rc
v={{one, two}}
row={{name: Alice, age: 30}}
nested={{one, {{key1: v11}}, three}}
config={{name: demo, ports: {{80, 443}}, metadata: {{active: true}}}}

f $v             # 1
f $row           # 1
f $nested        # 1
```

**Drafting decision.** An argument sequence may contain structured atoms alongside ordinary words, especially when forwarding positional arguments. Parentheses concatenate argument sequences; structured atoms remain whole. A sequence with only ordinary words has the classic rc representation and can be exported through the classic environment encoding. A sequence that contains a structured atom is shell-local. This keeps forwarding through `$*` transparent for native functions. Grouping a single structured atom in an assignment does not introduce another collection: `args=($v)` binds the same value as `args=$v`. The special positional sequence `$*` retains its slot count independently of this assignment convention.

```rc
fn forward { f $* }
forward -v $config       # 2 positional arguments
args=(-v $config)
f $args                 # 2 positional arguments
```

An argument sequence headed by an ordinary word in command position supplies the command name and arguments. Mixed sequences follow the same dispatch rule, passing their remaining structured atoms intact to a native function or data operation. At the Unix byte-argv boundary, recursively project and validate the arguments. A standalone expanded non-callable structured value produces the intact value at the prompt or for `|>`, including a collection, number, boolean, or null. When it stands alone in command position immediately before an ordinary byte pipe, recursively project it to classical rc words and dispatch the resulting command, as described in section 6. Additional arguments after a non-callable value produce a diagnostic. Ordinary strings and byte strings participate as words; `get` can explicitly produce a structured string result. A callable in command position is invoked directly; named-function lookup and callable variables are described in section 6. Use explicit unpacking to dispatch a structured value as a command sequence outside the automatic byte-pipe context.

```rc
argv=(printf '%s\n' hello)
$argv                   # executes printf
row={{name: Alice}}
argv=(f $row)
$argv                   # invokes f with one dictionary argument
v={{one, two}}
$v                      # produces the structured list
$v |> count             # produces the number 2
```

## 3. Structured literals

### Delimiters

| Literal | Value |
| --- | --- |
| `{{one, two, three}}` | Structured list containing three strings |
| `{{one, {{two, three}}, four}}` | Structured list containing a nested list |
| `{{one, {{key1: v11}}, three}}` | Structured list containing a dictionary |
| `{{name: Alice, age: 30}}` | Dictionary with two entries |
| `{{}}` | Empty structured list |
| `{{:}}` | Empty dictionary |

Commas separate list elements and dictionary entries. A trailing comma is permitted. Whitespace and newlines are permitted around separators and delimiters. A colon following a key at the current nesting level selects dictionary syntax. The first entry determines the nonempty collection's kind; mixed dictionary entries and list elements within the same literal are a syntax error. Nested literals choose their kind independently. The empty spelling `{{:}}` explicitly chooses the dictionary kind. Leading and doubled separators are errors.

```rc
config={{
    host: localhost,
    ports: {{80, 443}},
    metadata: {{
        enabled: true,
        tags: {{production, api}},
    }},
}}
```

Both delimiters are adjacent, as in the current data syntax. At the start of a command, adjacent ordinary braces continue to parse as nested command groups. Collection syntax applies in value and argument positions. `--rc-compat` retains both classic dialect grammars.

At each structured literal’s own delimiter depth, unquoted `:` and `,` are syntactic punctuation. An embedded rc command or substitution retains its ordinary shell grammar. Quote a literal word containing them, including URL values and keys containing punctuation. Ordinary rc quoting with single apostrophes and doubled apostrophes remains in effect. Outside a structured literal the existing rc word rules apply.

```rc
location={{url: 'https://example.org:443', 'a,b': 'one,two'}}
plain_url=https://example.org:443
```

The punctuation and collection kind are determined from source syntax. Expanded values never become punctuation, introduce extra dictionary entries, or get parsed as commands. Keys are case-sensitive UTF-8 strings; an expanded key must produce exactly one string. Duplicate keys, including duplicates created after key expansion, are rejected. Dictionary ordering and equality retain the existing insertion-order and key-based equality rules.

### Typed scalar literals

The structured literal's data context makes the spelling of an unquoted simple scalar significant. This uses the existing exact numeric representation and JSON-style finite number grammar.

```rc
v={{443, '443', true, false, null, 'null', localhost, ''}}
to json $v
# [443,"443",true,false,null,"null","localhost",""]
```

Recognize the lowercase tokens `true`, `false`, and `null`; finite decimal integers, fractions, and exponents; and strings. Other bare tokens are strings. Quoted tokens are always strings. Dictionary keys are strings regardless of their written spelling (`{{1: value}}` has key `'1'`).

Ordinary rc words outside the data literal remain byte strings, including `443` and `true`. Expansion, concatenation, and substitution preserve the resulting type and byte boundaries. Only a complete unquoted scalar written directly as a structured list element or dictionary value is interpreted as a number, boolean, or null. Parenthesized rc argument sequences, command bodies, quoted words, and substitutions retain the ordinary word rules. Globs retain normal expansion semantics and yield literal word atoms. Nested structured literals introduce their own data context. A string that happens to look like a number after expansion retains its string type. This separates typing from string construction and avoids implicit reinterpretation of command output or filenames.

```rc
port=443
v={{443, $port, '443', 4^43}}
to json $v
# [443,"443","443","443"]
to json {{(443 true), 17}}
# ["443","true",17]
```

Retain the existing data types available through readers and explicit conversions, including date/time, supported non-finite numbers, and byte strings. Their serialization retains the current format-specific representability and precision rules. New spellings for those types are outside this syntax decision.

### Expansion inside literals

An ordinary rc argument sequence expands into sibling elements of a structured list. A structured value contributes one element, preserving its identity. Commas separate written expressions; an expression may expand into zero or several ordinary words. A dictionary entry requires exactly one value. Use a nested structured list to supply a word sequence as the entire value of a dictionary entry.

```rc
files=('one file' 'two files')
v={{$files}}
# {{'one file', 'two files'}}

nested={{a, $v, b}}
# {{a, {{'one file', 'two files'}}, b}}

config={{paths: {{$files}}}}
# {{paths: {{'one file', 'two files'}}}}
```

For example, `{{paths: $files}}` is an error when `files` contains two words. `{{paths: {{$files}}}}` preserves zero, one, or many paths as a structured list. A failed literal expansion or validation leaves an existing destination binding intact.

## 4. Unpack and flatten

### One-level unpack

`*{...}` in an argument or value position, including the command word, explicitly produces an argument sequence from one structured collection. The asterisk and opening brace must be adjacent. The operand is a value-producing expression or call. A lone variable expansion (including a subscript) or collection literal is a value expression, evaluated for its value without command dispatch; it must produce exactly one structured collection. In particular, `*{$argv}` with `argv=(echo unexpected)` fails type validation without executing the stored words. A bare command name or a command with arguments uses normal command lookup and may produce a value, such as `vals $d`. A data-pipe chain may also supply the result. General command sequences and byte pipelines are outside this operand grammar. This drafting rule preserves the explicit distinction between reading a value and calling a command. Use the current shell's structured result channel, without capturing stdout or performing word splitting. Run the producing expression once; propagate a failure or missing result through the enclosing command's normal failure path and produce no partial argument expansion. Final failure recovery conventions are addressed separately in RC-07.

The expansion of a list emits each immediate element in order. Strings preserve their bytes, typed scalar elements preserve their types, and nested collections remain single argument atoms. Following Python's mapping convention, unpacking a dictionary emits its keys in insertion order. Use `vals` or `entries` to unpack its values or key/value pairs. An empty collection contributes no arguments. A scalar as the operand is an error.

```rc
v={{one, {{two, three}}}}

f $v                        # 1
f *{$v}                     # 2; second argument is {{two, three}}
f *{$v(2)}                  # 2; arguments are two and three
empty={{}}
f *{$empty}                 # 0
```

Whitespace may separate the operand from the braces. `*` without the adjacent unpack delimiter retains its ordinary glob behavior. Compatibility modes retain the classic grammar.

Conversions between ordinary word lists and structured string lists use the same expansion rules:

```rc
files=('one file' 'two files')
v={{$files}}
files=*{$v}
```

Unpacking preserves types. At a word-oriented command boundary, the resulting arguments are recursively projected into ordinary rc words as described below. Use `*_{VALUE}` to explicitly produce recursively flattened words for native function calls or bindings, `to-string` for a targeted scalar conversion in a data operation, or document serialization to preserve structured data across a byte boundary.

### Recursive flattening into words

Recursive word projection is the primitive used by `*_{...}` and the
automatic Unix word boundaries. It traverses the complete input in
depth-first order:

- For a list, traverse every element in order.
- For a dictionary, traverse entries in insertion order. Emit each key as a string, then recursively traverse its value. This preserves the dictionary's names as well as its scalar data.
- For a scalar, emit its rc word representation as one element. An empty list or dictionary contributes no elements. A dictionary entry whose value is empty still contributes its key.

Preserve strings and byte strings unchanged, including empty strings, whitespace, metacharacters and invalid UTF-8. Convert other serializable scalar values using the existing scalar string representations, including exact number text, true/false, `null`, supported date/time and non-finite number text. A scalar input produces a singleton list of words. Shell-local callable values and namespace references have no word representation and cause a projection error. Preserve the Unix NUL restriction at the external argument boundary.

```rc
v={{one, {{two, three}}, {{key1: v11, key2: {{active: true}}}}}}
flat={{*_{$v}}}
# {{one, two, three, key1, v11, key2, active, 'true'}}

f *_{$v}                    # 8 positional arguments, all ordinary words

# A dictionary can itself be flattened.
d={{a: {{b: 2}}, c: {{}}}}
flat={{*_{$d}}}
# {{a, b, '2', c}}
```

Flattening deliberately discards collection boundaries and projects scalar types to word strings. A flattened sequence is not a reversible encoding of the original data. Use document serialization to preserve shape and type.

### Projection to ordinary rc arguments

Use `*_{...}` to recursively project a structured value into an ordinary rc
argument sequence. `*{$v}` preserves the types of immediate members, whereas
`*_{$v}` produces ordinary rc words. The asterisk, underscore, and opening
brace must be adjacent in native mode. Outside this delimiter, the existing
word and glob syntax applies. Classic modes retain their existing grammar.

Use the same operand grammar and once-only evaluation as `*{...}`. A lone
value expression is read without command dispatch, and a producing command or
data-pipe chain is evaluated to obtain its result. The recursive form accepts
a single scalar or collection and projects it directly to words. An ordinary
multi-word argument sequence can already be expanded directly with `$v`.
Preserve each flattened word's
argument boundaries, with no globbing or word splitting of extracted values.

```rc
config={{host: 'example host', port: 443, flags: {{true, null}}}}

config_words=*_{$config}
# equivalent ordinary rc binding:
# config_words=(host 'example host' port 443 flags true null)

# The same idiom works with a value returned by a call.
port=*_{get port $config}
# port=443 as one ordinary string

fn inspect { echo $#* }
inspect $config_words       # 7
```

A flat structured list already containing only strings can use `*{$v}` directly. Remove the `words{...}` projection form. Existing sources using it migrate to `*_{...}`. Remove the native `$_` recursive flatten-and-splice operator and its doubling rule for leading underscores. Restore ordinary variable names, so `$_hidden` expands `_hidden`. The underscore in `*_{...}` is part of the unpack delimiter.

Do not add a separate `flatten` builtin. A native function can construct a
flat structured list from projected words when that result is useful in a
data pipeline:

```rc
flat={{*_{$v}}}
fn flatten { yield {{*_{$1}}} }
```

### Automatic conversion at word-oriented command boundaries

Resolve the command name using normal dispatch. Native functions and structured operations receive the original argument slots and types. For an external program or a builtin that accepts classical byte arguments, recursively project each argument through the same rules as `*_{...}`, in argument order, to obtain the complete word sequence. A scalar contributes one word using its scalar string representation; a collection contributes its recursively flattened words. An empty collection contributes zero words, and an empty string contributes one empty word. Preserve each word's exact byte boundaries, including whitespace and wildcard characters. Evaluate and validate the complete sequence before invoking the command, including errors for unsupported callable values and NUL bytes at the Unix argv boundary.

```rc
v={{443, {{true, null}}}}
f $v                 # one structured argument
f *{$v}              # two arguments: number and nested list
printf '%s\n' $v     # three byte arguments after the format: 443 true null
printf '%s\n' *{$v}  # same external arguments
```

Dictionary arguments sent directly to a word-oriented command yield recursively flattened keys and values in insertion order. Explicit `*{$d}` contributes just the dictionary's keys, consistent with the unpack operator. `to FORMAT VALUE` and `encode FORMAT VALUE` remain structured operations and receive the intact value for document encoding.

### Joining and explicit type conversions

Classic rc's join expansion (`$"` or the selected dialect's classic spelling) joins an ordinary argument sequence exactly as before. For a structured value, use recursive flattening and join the resulting words with single ASCII spaces to produce one ordinary string. An empty collection yields the empty string. Preserve word bytes, including whitespace within words; joining intentionally loses the original argument and collection boundaries.

```rc
v={{one, {{two, three}}}}
s=$"v                 # ordinary one-word binding 'one two three'
```

Retain the existing explicit scalar conversions `to-number`, `to-integer`, `to-boolean`, `to-string`, and `to-datetime`. Keep `to-string` a scalar conversion. The automatic conversions described here apply only at the word-oriented command boundary and explicit join expansion (in addition to the defined unpack, iteration, and byte-pipe rules). Native assignments, structured arguments and data-pipe results preserve their types. Ordinary word text is never implicitly parsed into a number, boolean, null, or date/time because of its spelling; use an explicit conversion or a structured literal or reader when those types are intended.

## 5. Counting, indexing, and iteration

Counting a named ordinary sequence gives its number of arguments. Counting a structured vector gives the number of its immediate elements. Counting a dictionary gives its number of keys (the number of key/value entries, consistent with Python). Neither count visits descendants. An unset or missing positional binding has count zero. A scalar value contributes one when counted as a binding, including the empty string and null. A dictionary entry with null is still an entry.

`$#*` always counts actual positional argument slots. When the function receives one structured argument, `$#1` counts that argument's immediate elements or dictionary entries. `$*` expansion forwards all slots intact, and `$1`, `$2`, and so on address those same slots.

```rc
fn inspect { echo $#*; echo $#1 }

v={{one, {{two, three}}}}
inspect $v
# 1
# 2

f *{$v}       # 2
f *_{$v}      # 3

d={{host: localhost, ports: {{80, 443}}}}
echo $#d      # 2
```

Keep one-based indexing. Ordinary argument sequences retain rc subscript and range behavior. A scalar subscript into a structured vector selects one complete element; a range or multiple subscripts produce a structured vector, including empty or singleton results. Positional selection on `$*` always selects actual argument slots, including when there is only one structured argument. For the `$#name(...)` form, apply selection and count the selected positions, following the classic rc convention. Thus `$#v(2)` counts one selected vector element; use `count $v(2)` or bind the selected nested list before counting its contents. Likewise `$#*(1)` counts one selected positional slot.

Extend the same parenthesized subscript expansion to dictionaries. A single
key selects its associated intact value. Quoted or expanded key expressions
can select arbitrary string keys. A dictionary key containing a number or
hyphen is a key, with no positional-range meaning. Apply the usual data lookup
failure rules for a missing key, preserving the distinction between absence
and a stored null.

```rc
v={{one, {{two, three}}}}
item=$v(2)                           # {{two, three}}
cfg={{host: localhost, port: 443}}
port=$cfg(port)                      # typed number 443
key=host
host=$cfg($key)                      # localhost
```

### Structured lookup paths and chained subscripts

Keep classic rc's same-level multiple-selection behavior. Multiple
space-separated subscripts in one parenthesized group select independent
members of the same collection, including structured collections. On a
dictionary, `$cfg(host port)` produces a structured list of the selected
values in the requested order. Ordinary rc index ranges retain their
existing selection behavior.

Use a structured list as a first-class nested lookup path, with the same
path semantics as `rcrs:get`. The path can be written as a literal or built
programmatically. Provide comma-separated subscripts as shorthand for an
implicit structured path literal in native mode. Parse comma-separated path
components using structured literal rules, including quoting of literal keys
with commas. Expansions supply selector values, preserving their types and
never introducing path delimiters into source syntax.

Support a structured list of paths to select multiple independent nested
values. A flat list of scalar selectors describes one path; a list whose
elements are path lists describes a multiple selection. Each path starts
at the original input value. Return a structured list of selected values
in selector order, retaining duplicate selections and each result's type.
Keep these two selector shapes distinct; use one-component path lists to
combine same-level and deeper selections. An empty path selects the complete
input, consistent with `rcrs:get`.

Also allow multiple adjacent subscript groups on a single variable expansion
in native mode. Evaluate chained subscripts from left to right, taking the
intact result of each lookup or selection as the input to the next. Chaining
single-member lookups is equivalent to a path containing each selector in
order. If an earlier group selects multiple elements, a subsequent subscript
operates on the resulting sequence.

```rc
cfg={{server: {{hostname: example, ports: {{80, 443}}}}, active: true}}

path={{server, ports, 2}}
port=$cfg($path)                    # 443
port=$cfg({{server, ports, 2}})      # the same explicit path
port=$cfg(server, ports, 2)          # shorthand path
port=$cfg(server)(ports)(2)          # chained successive lookups
values=$cfg(server active)          # two same-level values in a structured list

paths={{ {{server, hostname}}, {{server, ports, 2}} }}
values=$cfg($paths)                 # {{example, 443}}
values={:get $paths $cfg}            # same selection through a data operation
```

These path forms also work with namespace introspection, for example
`$ns(functions, build)`. Use the same positive one-based indices and string
key semantics as `rcrs:get`; a missing required member fails the selection
without a partial result. Let `rcrs:get` accept both single paths and lists
of paths; its explicit default applies to missing members without changing
the order of the result. Keep `rcrs:get` available for data-pipe consumers,
explicit defaults, and computed paths. In classic compatibility modes, adjacent
parenthesized argument groups retain their original behavior. In native mode,
whitespace before a subsequent parenthesized group separates it as an ordinary
argument group from the preceding subscript.

### Iteration

Use implicit one-level iteration for a structured collection in the `for ... in` clause. A structured list yields its immediate elements in order, preserving each element's type and any nested value intact. A dictionary yields its keys in insertion order, consistent with Python. Iterate an empty collection zero times. Ordinary rc argument sequences continue to yield their argument slots, with each word kept intact. Evaluate the iteration input once before running the loop body, so reassignment during the loop does not change the sequence of iterations.

```rc
v={{one, {{two, three}}}}
for (item in $v) show $item           # one, then {{two, three}}
for (item in *{$v}) show $item        # same two iterations
for (item in *_{$v}) show $item       # one, two, three

d={{name: Alice, age: 30}}
for (key in $d) show $key             # name, age
for (key in *{$d}) show $key           # same two iterations
for (value in *{vals $d}) show $value # Alice, then the number 30
for (entry in *{entries $d}) {
    key=$entry(1)
    value=$entry(2)
    show $key $value
}
```

A loop is an iteration context. Ordinary calls such as `f $v` still pass a collection as one argument, whereas `f *{$v}` passes its elements or dictionary keys. Keep each two-element list returned by `entries` intact as one loop variable. The iterator input can be a single collection or an ordinary argument sequence, including a sequence produced by explicit unpacking. Preserve this distinction at the loop boundary, even for a single-element unpacked sequence containing another collection, so explicit unpacking and implicit iteration never traverse two levels. For a mixed ordinary argument sequence, iterate its existing slots. This drafting rule preserves rc list composition without needing tuple syntax or separate iterator objects.

## 6. Relation to data pipes and the value library

Retain the existing data pipe convention. `producer |> consumer ARG ...` appends the complete result of the producer as a single final argument to the consumer. Ordinary rc argument sequences and structured vector literals can both be used with data operations, with an explicit structured list where an operation expects one list value.

```rc
settings={{server: {{host: localhost, port: 443}}}}
$settings |> get {{server, port}} |> to json
```

Keep the existing format readers/writers, native callbacks, `yield`, and higher-order operations as the foundation for the separate structured-data subsystem. The new collection syntax supersedes parentheses used solely to construct structured path operands or typed vectors.

### Data operation argument order (RC-05)

Use the incoming-value-last rule consistently. A uniquely transformed
collection is the last argument in both direct calls and data-pipe calls.
Adjust the operations identified in RC-05:

| Existing signature | Revised signature |
| --- | --- |
| `update VALUE PATH FUNCTION` | `update PATH FUNCTION VALUE` |
| `select-keys DICT KEYS` | `select-keys KEYS DICT` |
| `rename-keys DICT RENAMES` | `rename-keys RENAMES DICT` |
| `conj VECTOR VALUE ...` | `conj VALUE ... VECTOR` |

Review the remaining operation inventory for this rule. Ordered variadic
operations such as `merge` and `concat` retain their existing left-to-right
ordering, with the incoming data-pipe value occupying the final operand.
Document the resulting merge precedence and append ordering. Migrate direct
callers, examples, help signatures, and bundled scripts with the same change.

### Runtime failures and structured results (RC-07)

Expected runtime failures from structured operations participate in ordinary
rc status handling. A failed document read or parse, missing path, invalid
operand, missing required result, or failed value-to-word projection reports
its diagnostic and returns a nonzero command status that can be handled by
`if`, `||`, and the existing `-e` rules. Preserve specific external command
statuses; use status 1 for generic native runtime failures unless a more
specific status is documented. Stop subsequent data-pipe stages after a
failed stage, discard any failed result, and commit result assignments only
after success. Shell syntax errors and internal evaluator failures retain
their own error path and abort evaluation of the script or interactive input.

Keep stdout, command exit status, and the optional structured result distinct.
A successfully produced `false` or `null` is valid data. A successful ordinary
command may produce no structured value; a consumer requiring a value then
reports a missing-result failure.

Ignore unused structured results in scripts and intermediate statements,
without changing stdout, command status, or side effects. Forward a function's
final structured result to its caller, and display a final unconsumed result
at the interactive prompt. Ordinary byte-output destinations, including
`>/dev/null`, follow the same flatten-and-dispatch rule as pipes, described
below. To direct a value as data into a byte sink, use an explicitly named
consumer, such as `to rcrs $v >/dev/null` or `printf '%s\n' $v >/dev/null`.
The output path has no special semantics. An explicit structured pipeline
or result binding can still consume the value independently of stdout.
Remove the separate `data discard` operation. The planned linter can flag
suspicious unused pure data results.

A function called for its side effects can participate directly in ordinary
rc status-based control flow:

```rc
work || exit 1
```

In a status-only call, the unused structured result is ignored. `||` tests
the function's shell status and executes its right-hand command when the
function fails. A successfully returned structured boolean `false` does
not itself indicate a failed invocation. All rc conditional constructs
continue to consult shell status. Structured values have no implicit
truthiness conversion in `if`, `while`, `&&`, `||`, or `!`.

Use classic rc pattern matching (`~`) to explicitly test a returned boolean.
Apply the existing word projection rules to typed operands in this word-based
operation. Thus a boolean projects to the literal word `true` or `false`;
`~` produces the ordinary rc status for a match or mismatch. Matching remains
textual, including for an ordinary word containing the same spelling.
Preserve classic pattern and quoting behavior.

```rc
fn eligible { parse json false }
v={eligible}                        # success, binds boolean false
if (~ $v true) { printf 'eligible\n' }
if (~ *_{eligible} true) { printf 'eligible\n' }
```

`yield VALUE` produces an intact structured result and completes a function
successfully. `return [STATUS]` ends a function with its specified shell
status or preserves the preceding status when omitted, with no structured
result. An ordinary final command forwards its status and any successful
structured result. Remove `data test` in
favor of `~`, with the returned boolean still usable as data in `|>` and
callbacks such as `filter`. There is no separate boolean-to-status command.
Retire the `data` command family, since `to FORMAT` replaces `data emit` and
ordinary result handling replaces `data discard`.

### Conditional result forwarding and assignment status

Preserve the result and status of the last selected command in a short-circuit
command expression. If `A || B` short-circuits after a successful `A`, the
result of `A` remains available to an enclosing structured consumer. If
`A` fails, evaluate `B` and use its outcome. In `A && B`, evaluate `B` only
after `A` succeeds; the result of a successful `A` is unused when `B` runs.
Discard the value of a condition in `if` or `while` after testing its status;
the selected body of a conditional can forward its result. Negation `!`
inverts shell status and consumes the tested command's value.

```rc
cfg={read json primary.json || read json defaults.json}
```

This binds the successfully returned document from the selected read. If
both reads fail, the enclosing assignment reports failure and leaves the
prior binding in place. Ordinary assignment of a literal or variable
retains rc's preceding-status behavior. A result binding `v={producer}`
adopts the producer's status, so success can be tested immediately with
`&&` or `||`. Use the existing checked command-substitution rules for
stdout capture and the same failure-aware assignment rule for explicit
structured unpacking of a producing command.

### The status binding and dialect representations (RC-10)

Make shell-visible `$status` authoritative for control-flow decisions and
implicit function return and shell exit. Assignment to the special status
variable changes the effective status according to the selected dialect's
semantics, eliminating the divergence between a writable variable and a
separate evaluator status. Keep temporary scope restoration consistent for
both the binding and its derived outcome.

```rc
true
status=4 && printf 'success\n'      # the conditional does not succeed
```

Preserve each dialect's rc status representation, including pipeline stage
order and signal statuses. Plan9Port uses a pipe-separated status string
with an empty component for success; Rakitzis uses a list of stage statuses.
Both dialects treat a byte pipeline as successful when all stages succeed.
Preserve the dialect-specific conversion to the process's numeric exit code.
`return $status` and an implicit return or exit must preserve the selected
dialect's status semantics, including multi-stage statuses. Verify exact
assignment, return, exit, signal, and pipeline behavior against the pinned
classic reference implementations; apply their corresponding contracts in
the native dialects.

The native data text reader and writer use the revised collection grammar, quoting and scalar types. A data document is a passive value serialization; variable expansion, shell substitutions, unpacking and executable syntax belong only to shell source. Preserve the existing limits for unsupported values and never silently stringify or change a value's shape when explicitly encoding a document.

### Binding a structured result

Allow an ordinary braced command group directly on the right-hand side of an
assignment. Evaluate the group in the current evaluator and assign its intact
structured result, including a scalar, collection, or callable. This extends
the accepted right-hand-side grammar of `=` using the existing command-group
syntax. A single opening brace immediately after `=` starts the result group;
adjacent double opening braces retain structured-literal syntax.

```rc
cfg={{host: localhost}}              # construct a dictionary
cfg={read json settings.json}       # bind the returned dictionary
port={read json settings.json |> get port}
servers={read json settings.json |> get servers}
words=`{seq 3}                      # ordinary stdout capture
```

The group uses ordinary command execution, including its stdout and side
effects, and the assignment consumes its final structured result. Evaluate
the group once and preserve the result's shape and type. A valid structured
null is a result. A missing result or failed producer must propagate through
the enclosing assignment's failure path without committing a replacement
binding; the group's own side effects follow ordinary command semantics.
Final status rules are addressed separately in RC-07.

Ordinary command grouping elsewhere and temporary assignment retain their
existing meanings. To pass a result to a function, bind it and expand the
variable or use a data pipe. The unpack form `*{producer}` continues to
capture and unpack a collection. The ordinary backquote form retains its
stdout capture and subshell semantics. A separate structured subshell capture
syntax is unnecessary. Classic compatibility modes retain their existing
assignment grammar.

### Named functions and callable values (RC-02, RC-04, RC-08)

Restore the classic rc distinction between the named-function namespace and
the variable namespace. `fn NAME { ... }` installs a named function and
`fn NAME` removes that function. Variable assignments, including temporary
assignments of the same name, affect only variable bindings. Ordinary command
lookup searches named functions, builtins, and external programs in the
established rc order. `$name` expands a variable by the usual rules.

```rc
fn greet { printf 'Hello %s\n' $1 }
greet=Alice
greet Bob                           # invokes greet, prints Hello Bob
printf '%s\n' $greet                # prints Alice
```

First-class functions remain structured values. `lam{ ... }` constructs a
callable that can be bound, passed, returned, or stored in a collection. Call
a callable stored in a variable using its expansion in command position,
just as an ordinary rc variable containing a command sequence is invoked by
expansion. A bare command name uses the named-function namespace and ordinary
command lookup.

```rc
callback=lam{ printf 'Hello %s\n' $1 }
$callback Bob
```

**Drafting choice for named-function references.** Provide `ref NAME`, a
structured operation that returns the specified named function as a callable
value. A missing named definition produces an error. An existing reference
retains the function definition it obtained, even if the named definition is
later changed or removed. The named function's variable scope remains subject
to the function and lambda scope rules.

```rc
callback={ref greet}
$callback Bob
```

This lets higher-order operations take actual callable values and makes
referencing a function independent of the value of a same-named variable.
Variable-held callable values, including captured lambdas, remain local to
the evaluator. Named definitions are inherited as described below.

**Naming an existing callable.** Use `fn NAME=VALUE` to construct a new
named function from an existing callable's body. The assignment marker
distinguishes this form from rc's existing bodyless `fn` deletion of names.
Evaluate the right-hand side once and require exactly one callable.
Create a dynamically scoped named definition with no captured environment.
The original callable, including its captured bindings, remains intact.
The conversion also accepts a reference to an existing named function.
Invalid operands or failed evaluation report an error before replacing an
existing named definition.

```rc
name=Alice
callback=lam{ printf '%s\n' $name }
name=Bob
fn greet=$callback

$callback                           # Alice, captured binding
greet                               # Bob, dynamic binding
$0 -c greet                         # Bob, inherited named function
```

The derived named function uses the variable bindings available when called,
including in a child rcrs process. Variables that were available only in the
original capture must be supplied by the new invocation context. The derived
definition follows the ordinary named-function inheritance contract. Document
the scope conversion and this example in the user reference, help catalog,
man page and callable tutorial when implementing the feature.

### Function scope

Preserve classic rc's dynamic scope for named functions. A named function
reads the variable bindings active at the point of invocation and uses the
existing rc rules for assignment and temporary bindings. Calling through a
first-class reference to a named function preserves that same scope model.
Each call receives its own positional arguments, with the caller's restored
when the call completes.

Lambdas capture visible variable bindings by value when constructed. Each
invocation starts with a fresh local copy of those captured bindings and
its own positional arguments. Variable assignments during a call change
that local frame; a later invocation starts from the original capture.
A nested lambda captures the bindings visible in its enclosing invocation.
Like other direct structured calls, a lambda executes in the current
evaluator, so process effects such as writing stdout or changing directories
follow normal command semantics.

```rc
name=Alice
fn greet { printf '%s\n' $name }
callback=lam{ printf '%s\n' $name }
name=Bob
greet                               # Bob
$callback                           # Alice
```

**Drafting choice for command lookup.** With separate namespaces, capture
variable bindings in lambdas and look up bare named commands in the current
named-function namespace at invocation time. A named function called by a
lambda sees the lambda's active variable frame. To retain a particular
function definition across later redefinitions, obtain a first-class
reference and capture that reference in a variable. The behavior of runtime
status variables will be finalized with the status contract (RC-07 and
RC-10).

### Command namespaces and imports (RC-09)

Use colon-qualified command names. Native data-library operations have
canonical names in the `rcrs` namespace, such as `rcrs:read`, `rcrs:get`,
and `rcrs:to`. The leading-colon alias names the native `rcrs` namespace by
default; `:to` is the short spelling of `rcrs:to`. The library's bare names
are available through explicit imports. Keep ordinary classic rc command
names and lookup syntax.

```rc
rcrs:read json settings.json |> rcrs:get port |> rcrs:to json
:read json settings.json |> :get port |> :to json

import rcrs                         # import all library members
import rcrs get to                  # import selected members
```

Support other command namespaces, including named functions defined using
ordinary qualified rc names. The existing source command loads definitions;
`import` exposes all or selected members of a namespace as unqualified
names. For example, a sourced `project.rc` might define `project:build`
and `project:clean`:

```rc
. project.rc
import project build
build
project:clean
```

The accepted namespace forms require no new identifier delimiter beyond a
colon in a command name. Keep native data operation names out of the bare
command namespace by default. Qualification with `rcrs:` or its `:` alias
selects the native library, so the bare name remains available for a user
function or an external command. An explicit import opts into unqualified
library names. The qualified native spelling stays available when an
unqualified name refers to a different command. Use a qualified command name
to select a namespace member, classic `builtin` to bypass a named function,
and an executable pathname to select an external program directly. No
additional command-selection builtin is required. Classic compatibility
modes retain their existing qualified-word behavior and lookup contract.

### Namespace-local variables and definitions

Provide `namespace NAME { ... }` to execute a command group in a named
namespace in the current evaluator. Create or reopen the named namespace
and restore the caller's namespace on exit. Unqualified variable assignments
and function definitions in the group belong to the selected namespace.
This also applies to definitions loaded by the existing source command
inside the group. Sourcing a file outside a namespace continues to execute it
in the caller's namespace. No automatic module discovery is needed.

```rc
namespace project {
    root=/srv/project

    fn build { printf '%s\n' $root }
}

import project build
build                               # /srv/project
```

The imported function retains its definition namespace. It can use
`project:root` through the local spelling `$root` without importing `root`
into the caller. A named function defined directly with a qualified name,
such as `fn project:build { ... }`, also belongs to that namespace. To load
an existing rc source file into a namespace, use ordinary grouping:

```rc
namespace project {
    . project.rc
}
import project build
```

Maintain distinct function and variable bindings within each namespace.
Qualified names provide explicit access to namespace members. For variables,
use the existing rc qualified-variable spelling, for example
`$'project:root'`, and qualified assignment `project:root=...`. Named functions
retain dynamic variable scope for the names they resolve in their active
namespace. Positional parameters and runtime status retain ordinary call
semantics. Namespace evaluation takes place in the current shell and has the
ordinary process effects of executing its commands.

### Namespace lookup and import bindings

Resolve unqualified
names within the active namespace first and then fall back to the root
command or variable context, including ordinary shell state. Assign ordinary
unqualified names within the active namespace. Keep imports local to that
namespace, so `namespace project { import rcrs; ... }` exposes bare data
operations there without importing them into the root namespace. Explicit
qualified command names select their namespace. Importing selected function
members leaves their namespace variables accessible through the function's
definition context. Temporary assignments use the existing rc scope rules
for their resolved namespace bindings. For example,
`project:root=/tmp project:build` temporarily overrides the namespace's root variable and
restores it when the call completes. Shell-managed positional parameters and
status remain the active invocation's runtime bindings.

Imports establish live lookup aliases to qualified members. Redefining a
member in its defining namespace is visible through an existing import.
Explicitly importing two different members under the same local name in the
same variable or function namespace is an error. Diagnose conflicting imports
before changing the existing imports. Re-importing the same member is
idempotent. Importing a library command can intentionally shadow an external
executable. Local variable assignments and function definitions create local
bindings and can shadow imported aliases without modifying the source
namespace. Use qualified assignments or a namespace group to modify the
source. An imported member that is removed from its source namespace reports
a missing-member failure when used.

```rc
namespace project { root=/srv/project }
import project root
project:root=/srv/new-project
printf '%s\n' $root                   # /srv/new-project, live alias
root=/tmp                             # local binding in the caller
project:root=/srv/another-project      # updates the original binding
printf '%s\n' $root $'project:root'    # /tmp, then /srv/another-project
```

This preserves explicit cross-namespace assignment even when the imported
name has been shadowed by a local variable.

The namespace mechanism provides name isolation; it does not isolate the
process effects of shell commands. Preserve the existing behavior of the
shell's special runtime bindings across namespace transitions.

### First-class namespace values

Represent a namespace as a first-class structured value that references a
live named namespace in the current evaluator. Reopening an existing namespace
preserves its identity and changes to its members are visible through
previously obtained references. A namespace reference compares by identity,
can be assigned, passed to functions, returned, captured by lambdas, placed in
a collection, and forwarded through a data pipe. Type inspection reports
`namespace` for such a value. This follows the live-object model of
[Clojure namespaces](https://clojure.org/reference/namespaces).

Use `namespace NAME` without a group to obtain a reference to an existing
namespace. A missing namespace reports a failure. Both `import` and the
namespace group accept a namespace reference directly as well as a name.

```rc
ns={namespace project}
import $ns build

namespace $ns {
    root=/srv/new-project
}
```

Use the existing data-library `get` operation to inspect a namespace. The
namespace exposes its name and separate `variables` and `functions`
mappings. Accessing those mappings yields structured snapshots of the current
members; accessing a specific member reads its current binding or obtains its
callable reference. The namespace reference itself remains live. This keeps
lookup of variables distinct from lookup of functions, including when the
two share a name.

```rc
ns={namespace project}
name={:get name $ns}
root={:get {{variables, root}} $ns}
build={:get {{functions, build}} $ns}
$build
```

Namespace members can be changed using ordinary assignments or function
definitions within `namespace $ns { ... }`. Data operations on an extracted
mapping operate on its data value. A reference obtained from `functions`
retains the callable's definition and namespace according to the same rule
as a named-function reference. Native library namespaces expose their
operations as callable members as well. Normalize ordinary multi-word
variable sequences into structured lists of their argument slots when exposing
them through a namespace's mapping, so each member is one structured value.

Namespace references remain shell-local. They cannot be encoded as documents,
projected to Unix argument words, or exported as structured values to a newly
executed child. Use the namespace's name and the normal lookup or inheritance
mechanism to access a corresponding named namespace in another process.

### Inheriting named functions (RC-04)

Preserve rc-style inheritance of named functions for native child rcrs
processes, including definitions that use the revised native syntax and
structured data operations. Export the function definitions, with mode,
dialect and version information sufficient to parse and restore their native
semantics. Use an encoding distinguishable from the classic environment
function records so incompatible native-only bodies do not get interpreted
as classic functions. Imports occur using the recipient's selected grammar;
diagnose incompatible definitions. Preserve the existing environment
encoding and inheritance rules in the classic compatibility modes.

Variable-held callable values and captured lambda environments remain
shell-local. An inherited named function uses dynamic scope in the child
and sees the child's bindings, including ordinary rc variables carried
through the environment. Preserve the function's definition namespace and
the imports it relies on in the native child namespace context. The existing
clean-startup behavior must ignore
encoded function imports for both native and classic records. Function
import restores definitions; normal command invocation determines when
their bodies execute. Include native and classic child launch paths,
conditional spellings, structured function bodies, redefinition and removal,
and clean startup in the regression coverage.

### Variable inheritance and explicit export (RC-09)

Ordinary rc word sequences use the selected dialect's classic environment
encoding. Keep structured variables shell-local by default, including when
starting another rcrs process. A fork inherits the current evaluator's data
through ordinary subprocess isolation. For an ordinary environment variable,
explicitly project a structured value to rc words or encode it into a
string and bind that representation. Preserve the classic environment
rules for empty bindings and unrepresentable bytes.

Provide an ordinary `export NAME` builtin to explicitly export a structured
binding to child native rcrs processes while preserving its type and collection
boundaries. Mark the named variable for native environment inheritance using
a distinguishable, versioned encoding. The marking belongs to the qualified
variable name and persists through reassignment. Each newly launched child
receives the currently bound value; an existing child's environment is
independent. `export -n NAME` removes the structured-export marking while
preserving the local binding. Ordinary rc word bindings retain their
automatic classic environment export behavior.

```rc
cfg={{port: 443}}
export cfg
$0 -c ':to json $cfg'                 # {"port":443}
cfg={{port: 8443}}
$0 -c ':to json $cfg'                 # {"port":8443}
export -n cfg                       # local cfg remains available
```

Export markings are namespaced, and an explicit qualified name targets that
namespace's binding. Ordinary temporary bindings supply their currently
visible value when a child is launched. Absent values are omitted from child
environments. Validate the value at explicit export and when transferring
the current value to a child; report an unsupported exported value as an
ordinary command failure.
Captured closures, namespace references, and other evaluator-local values
retain their shell-local behavior. General external commands consume Unix
environment strings; use explicit word or document projection for those
consumers.

### Handoff to Unix byte pipes (RC-06)

When a structured value supplies the result of a stage immediately before an ordinary byte pipe, project it through the same recursive flattening used by `*_{...}`. Dispatch the resulting word sequence using classic rc command semantics. Apply this rule equally to a standalone value in command position and a result returned by a function or structured operation after successful execution. The invoked command's stdout enters the pipe. Document formats, including the native rcrs format, require an explicit encoding operation.

If the resulting command application itself returns a structured value,
apply the same evaluation rule again at the byte-output boundary. Continue
until a command completes without a structured result, an operation fails,
or ordinary shell control flow terminates evaluation. There is no additional
limit on the number of composed applications. Each invocation uses ordinary
command lookup, status, stdout, and interrupt handling.

```rc
fn first { yield {{second}} }
fn second { yield {{seq, 3}} }
first | wc -l                       # 3
```

```rc
v=(seq 10)
$v | wc -l                # 10
v={{seq, 10}}
$v | wc -l                # 10, same dispatch and argv as the ordinary list
$v |> count               # 2, structured result without invoking seq
parse json '["seq",10]' | wc -l  # 10, same dispatch from a returned value
```

The first flattened word is the command name; subsequent words are its arguments. A list of filenames can instead be supplied as arguments to an explicitly named command:

```rc
v={{file1, file2}}
$v | wc -l                  # attempts to invoke file1 with argument file2
cat $v | wc -l              # counts newline characters in the two files
printf '%s\n' $v | wc -l    # 2 for these nonempty, newline-free filenames
```

Projection preserves argument boundaries, with no re-tokenization, glob expansion, or interpretation of the projected words as shell source. Apply ordinary command lookup, argument validation, and empty-command behavior. A command that takes a structured argument and writes ordinary stdout continues to use the conventional byte pipe.

**Diagnostics.** If command lookup or invocation fails after projecting structured data, report that the byte-pipe stage flattened a structured value and attempted command execution, identify the attempted command, and include a short escaped preview of the projected words. Preserve the ordinary failure status and underlying reason. Bound the preview and escape terminal control characters; report diagnostics on stderr. An ordinary nonzero exit status from a successfully invoked command follows the existing shell status rules. For example:

```text
rcrs: | flattened a structured value and tried to execute 'file1': command not found
  projected arguments: ('file1' 'file2')
  To send data instead, use to json $v | wc -l, or printf '%s\n' $v | wc -l for plain words.
```

Tailor the hint to the originating expression where possible. For `read json settings.json | wc -l`, suggest `read json settings.json |> to json | wc -l` for a document or `printf '%s\n' *_{read json settings.json} | wc -l` for line-oriented words. These use the existing language primitives. The `printf` idiom writes a newline for each word in a nonempty list, including words containing whitespace; embedded newlines add further lines.

**Execution implication.** A structured result at this boundary supplies executable command arguments even when its contents originate in an external file. If its first projected word names a valid command, the command runs normally. A failed-lookup diagnostic cannot prevent successful invocation of an unintended command. Scripts that intend to transfer data from readers must explicitly consume the value using `to FORMAT`, `|>` with an appropriate consumer, or pass the result as arguments to a named command. Document this consequence prominently for users and agent tooling. The [planned linter](../../specs/language-server.md#advisory-diagnostics) will warn about this implicit execution where it can establish that a structured value enters a byte pipe. Decoding alone and data-pipe forwarding preserve values.

**Explicit encoding.** Replace `emit [FORMAT] VALUE` with `to FORMAT VALUE`. For example, `to json $v | jq .name` explicitly writes JSON to stdout, and `to rcrs $v > settings.rcrsdata` explicitly writes a native data document. Require a format when writing a document. Keep `encode FORMAT VALUE`, which produces a string value for use in structured expressions. Preserve explicit access to pretty native serialization; settle its option syntax during the operation-interface review.

### Mixed pipelines

Allow byte pipes and data pipes in the same ungrouped pipeline. Consecutive
`|>` stages form one data pipeline, which can itself be a stage of a Unix
byte pipeline. Give `|>` higher precedence than `|` and retain left-to-right
association within each kind of chain. Explicit groups remain available,
with ordinary rc grouping semantics.

```rc
read json settings.json |> to json | jq .port
cat settings.json | read json - |> get port |> to json
```

These have the same meaning as explicitly grouping the continuous data-pipe
segments:

```rc
{ read json settings.json |> to json } | jq .port
cat settings.json | { read json - |> get port |> to json }
```

Each data-pipe handoff preserves the intact value. Each byte-pipe connection
connects the ordinary file descriptors of its stages. A group of connected
data stages runs in the same evaluator within its byte-pipeline stage;
ordinary byte-pipeline subprocess and job-control behavior applies to the
pipeline as a whole. A standalone data pipeline continues to execute in the
current evaluator.

### Combined stdout and structured results

Keep the structured result and ordinary stdout distinct. In a data pipeline,
each nonfinal `|>` stage passes its structured result to the following stage.
Its ordinary stdout follows the caller's stdout and any explicit redirection
on that stage. When a continuous data-pipe segment feeds an ordinary byte
pipe, only its final stage supplies the outgoing byte stream, including any
structured result projected and dispatched at that boundary. Do not collect
the preceding data stages' ordinary stdout into that byte stream.

```rc
fn report {
    printf 'starting\n'
    yield {{seq, 3}}
}

report > report.log |> :to json | jq .
```

The caller's redirection routes the producer's stdout to `report.log`. The
structured result still reaches `:to`, whose document bytes enter the Unix
pipeline. Without the explicit log redirection, `starting` goes to the caller's
ordinary stdout. Structured result binding similarly leaves the producer's
stdout on its ordinary destination.

An ordinary byte-pipeline stage streams stdout as it is produced, including
when the stage later returns a structured value. After a successful structured
result, apply the agreed word projection and command dispatch at that byte
boundary. Any resulting command's stdout follows the stage's ordinary
descriptor routing. A caller that wants to separate its prior stdout from
the outgoing data should select the structured result with `|>` or a result
binding and the desired redirections. Keep byte streams live; do not buffer
arbitrary stdout to determine retrospectively whether a structured result
was returned.

**Final-stage process scope.** Current rcrs forks every byte-pipeline stage
in both dialects. The original Plan9Port rc runs the final stage in the
parent evaluator, as shown in [`Xpipe`](https://github.com/9fans/plan9port/blob/master/src/cmd/rc/havefork.c),
whereas Rakitzis forks the final stage too (see [`dopipe`](https://github.com/rakitzis/rc/blob/master/walk.c)).
This is an additional classic compatibility discrepancy to validate and fix.
For example, the current rcrs implementation leaves `x=old` after
`x=old; true | { x=new }`, even in Plan9Port compatibility mode.

Use Plan9Port-style final-stage scope in both native dialects: evaluate
the last byte-pipeline stage in the pipeline's current evaluator, with
preceding stages running concurrently in subprocesses. Shell functions,
groups, and structured operations in the final stage can therefore return
their intact value to an enclosing result binding or interactive display,
as in `cfg={curl URL | :read json -}`, and their shell-state effects persist
in the surrounding evaluator. Ordinary external programs still use the
normal external process launch path. An explicitly isolated or background
pipeline retains its enclosing execution context's isolation. Aggregate all
stage statuses before accepting a final result as successful.

In classic compatibility mode preserve each upstream variant's behavior,
including Plan9Port's parent final stage and Rakitzis's forked final stage.
Implement the native and classic execution paths with correct descriptor
restoration, process groups, interrupts, and foreground job control.

### Ordinary I/O redirection

Apply the same recursive word projection and rc command dispatch to a
structured value directed into an ordinary stdout redirection as to one
entering a byte pipe. After dispatch, the command's stdout follows normal
rc redirection rules. For example:

```rc
v={{seq, 3}}
$v > numbers.txt                    # executes seq 3, writes three lines
parse json '["seq",3]' > numbers.txt # same behavior for a returned value
v={{file1, file2}}
$v >/dev/null                       # attempts to invoke file1
printf '%s\n' $v >/dev/null         # writes the flattened words to the sink
to rcrs $v > files.rcrsdata          # explicit document encoding
```

Report the same contextual diagnostic when projected command execution fails.
Treat `/dev/null` as an ordinary redirection pathname. For redirection
pathnames supplied by structured values, recursively project into rc words
and apply the ordinary single-word pathname requirement. For example, a
collection that flattens to multiple pathnames produces an ordinary
redirection error.

**Input redirection.** An input-only redirect supplies bytes to the invoked
command without triggering recursive projection or dispatch of its structured
result. An explicit structured result binding or data-pipe consumer takes
precedence over implicit command dispatch, so a reader can consume redirected
stdin while returning its intact data.

```rc
cfg={read json - < settings.json}   # binds the intact dictionary
read json - < settings.json |> get port
```

Ordinary rc command lists still dispatch normally with input redirection.
To explicitly use a structured list as a command with redirected input,
unpack or flatten it in command position. Redirection pathname operands
continue to follow the ordinary word and single-path requirement.

**Other file descriptors.** Preserve classic rc's descriptor redirections
and descriptor-selecting pipes, as described in [section 20, Advanced I/O Redirection](https://p9f.org/sys/doc/rc.html).
A redirection or outgoing pipe that targets a descriptor other than stdout
(descriptor 1) does not by itself trigger projection or application of a
structured result. It routes only the bytes written to the selected descriptor.
For example, `producer >[2] diagnostics.log` preserves the producer's intact
structured result, and `producer |[2] filter` sends its stderr bytes to the
filter's stdin. A simultaneous stdout redirection or stdout pipe still uses
the normal structured-to-byte evaluation rule. A pipe originating from
stdout uses that rule regardless of the receiving descriptor. Preserve
ordinary rc descriptor duplication, closure, and left-to-right routing.

## 7. Compatibility and migration

### Conditional syntax (RC-03)

In both native dialects, accept `} else {` on the same logical input line
and preserve the classic `if not` alternative on a separate line. Enforce
the same conditional grammar across `-c`, script files, stdin, interactive
input, and parse-only tooling, including ordinary backslash-newline
continuations. Keep the selected upstream dialect's rules in classic mode.

### Migration

This proposal changes a pre-release native language contract. Before making it the default implementation, migrate and verify all built-in themes and completion scripts, menu examples, live preferences declarations, help and tutorial examples, editor/agent tooling and language tests. These code paths frequently rely on the previous alternating dictionary records and nested parentheses. Treat an installed rc profile and its preference block as user data. Provide a deliberate transition for prior profiles, native data documents, and scripts with clear diagnostics. Avoid silent reinterpretation of old `{{}}` or old structured literals. Decide the exact migration mechanism before changing default evaluation.

| Current native source | Revised source |
| --- | --- |
| `files=(one two); f $_files` | `files=(one two); f $files` |
| `v=(one (two three))` as a structured value | `v={{one, {{two, three}}}}` |
| `cfg={{host localhost ports (80 443)}}` | `cfg={{host: localhost, ports: {{80, 443}}}}` (typed numbers) |
| `emit json (hello)` | `to json {{hello}}` |
| `emit $v` | `to rcrs $v` |
| `data emit json $v` | `to json $v` |
| `data test PREDICATE ARG ...` | `~ *_{PREDICATE ARG ...} true` |
| `data discard COMMAND ARG ...` | `COMMAND ARG ...` in a script; redirect an explicit data consumer for a byte sink |
| `callback=$greet` to obtain named function `greet` | `callback={ref greet}` (proposed reference operation) |
| `callback Bob` where `callback` is a callable variable | `$callback Bob` |
| `$_v` for recursive flatten/splice | `*_{$v}` for ordinary words from arbitrary data; `$v` for ordinary rc arguments |
| `words{get key $cfg}` | `*_{get key $cfg}` |
| `$__hidden` for `_hidden` | `$_hidden` |
| `read json settings.json \|> get (server port)` | `read json settings.json \|> get {{server, port}}` |

The pinned classic rc reference suites remain regression gates. Classic `--rc-compat` modes retain their existing syntax and behavior for ordinary scripts. New typed syntax is a native-language extension; retain mode selection across CLI execution, `--check`, LSP, incremental parsing, and the browser parser lab.

## 8. Acceptance criteria

Cover both native dialects and verify the classic modes against the existing reference fixtures. The following behaviors are intentionally specified independently of implementation representation.

| Area | Essential acceptance cases |
| --- | --- |
| rc word sequences | `f $files` receives two arguments for `files=(one two)`. `args=(-v $files)` has three elements. Nested parentheses flatten, singleton and scalar word bindings behave alike, empty and empty-string bindings remain distinct. Forward through nested functions, including quoted paths, non-UTF-8 bytes and globs. |
| Structured identity | Passing `{{one, two}}`, an empty list, an empty dictionary, or a mixed nested collection to a function gives one positional slot. `$#*`, `$#1`, vector indexing and dictionary count behave consistently. |
| Structured subscripts | One-based list selection preserves member types; dictionary subscripts select string keys, with quoted and expanded keys, multiple selections, null and missing-key cases. Verify equivalent explicit and computed structured paths, comma-separated paths and chained subscripts, lists of independent nested paths in both subscripts and `rcrs:get`, independent space-separated selection on both ordinary and structured collections, namespace introspection, positional `$*` selection, classic range behavior and counts. |
| Literals | Parse complete and incomplete comma/colon delimiters, optional trailing commas, both empty collections, nested lists of dictionaries and dictionaries of lists, quoted punctuation, duplicate keys, mixed forms, invalid or missing value expressions. Reject legacy ambiguous syntax according to the migration policy. |
| Types | Numeral, boolean, null, quoted string, expanded string, concatenated string, byte strings, exact finite number precision, and documented reader-specific types. No implicit retokenization or interpretation of expanded or parsed data as shell source. |
| Unpack | Flat vector produces its immediate argument count; nested vector preserves nested members; dictionary produces keys in order; empty collections produce zero; scalars and failed or missing producers report errors; each operand runs once. Check actual external argv and type errors before launching commands. |
| Flatten and word projection | Recursively traverse mixed lists and dictionaries including dictionary roots; retain key strings in insertion order and convert scalar leaves to classic words. Cover empty collections, null, booleans, exact numbers, empty strings and byte strings. `*_{$v}` and `*_{producer}` yield ordinary rc words, with once-only evaluation and preserved argument boundaries. Callable leaves fail without partial projection. `*{$v}` retains typed leaves. Migrate `words{...}` calls, and verify that `{{*_{$v}}}` can construct a flat typed list of word strings without a builtin operation. |
| Automatic word conversion and join | External programs and classic word-oriented builtins receive recursively flattened byte arguments from scalar and collection operands. Native functions and structured operations receive intact argument slots. Verify empty collections, typed scalars, nested dictionaries, byte integrity, invalid argv errors before launch, dictionary key-only unpacking, and one-string joins in both dialects. Ordinary strings remain strings during native operations unless explicitly converted. |
| Boolean conditions | Successful calls returning boolean false retain success status. Ordinary `~` with projected boolean words produces match or mismatch status for use in rc conditionals. Verify both boolean operands, equivalent ordinary words, classic pattern semantics, result binding, direct unpacking of a flattened predicate result, and typed predicate values flowing through data pipes and callbacks. Migrate `data test` callers. |
| Recovery and conditional results | Native runtime failures report recoverable command statuses. Verify `||` and `&&`, `if`, `-e`, skipping failed data-pipe stages, no replacement binding on failed capture, forwarding the selected successful result through short-circuit expressions, `yield` and `return`, and syntax or internal-error termination. |
| Status semantics | Preserve the selected dialect's scalar and pipeline status representation, overall pipeline truth, signal and numeric exit mappings, explicit `return` and `exit`, ordinary assignment status, result-binding status, and an authoritative writable `$status`. Compare classic behavior with the pinned references. |
| Iteration | Implicit list iteration and explicit unpacking yield the same immediate elements, including singleton lists of nested collections. Ordinary rc sequences preserve their slots. Dictionary iteration yields keys in insertion order; values and entries remain intact via explicit operations. Empty collections produce zero iterations and input is evaluated once. |
| Structured result binding | `v={producer}` and `v={producer \|> operation}` bind one intact typed result from the current evaluator, including null and callables. Distinguish literal `v={{...}}`, ordinary stdout substitution, command groups, and temporary assignment. Exercise failure or missing results, stdout, single execution, and ordinary group side effects. |
| Function and variable namespaces | A named function and variable of the same name coexist; assignment and function removal affect their respective namespaces. Calling a named function, expanding a callable variable, and obtaining a reference to a named function preserve positional arguments and resolve independently of same-named bindings. |
| Function scope | Named functions and references use active dynamic bindings; lambdas capture values at construction and get fresh invocation-local variables. Verify nested closures, repeated invocations, positional restoration, temporary assignments, ordinary process effects, and the agreed named-command lookup rule. |
| Lambda-to-named-function conversion | `fn NAME=$callback` installs a new dynamic definition from the callable's body, leaving the original lambda's captured bindings intact. Test the differing results after reassignment, references to named functions, lookup of variables absent from the dynamic scope, invalid operands preserving existing definitions, child-shell inheritance, and classic `fn` deletion syntax. |
| Function inheritance | Native child rcrs inherits named definitions using the correct native grammar, including structured operations and both native conditional spellings. Classic compatibility modes preserve their existing environment encoding. Verify definition redefinition/removal, variable-held closures remaining local, incompatible imports, and clean startup ignoring function records. |
| Namespaced commands and variables | `rcrs:NAME` and `:NAME` resolve the same native data operations. Unqualified data-library names are introduced by explicit imports scoped to the importing namespace. Verify namespace-local variables and temporary assignments, qualified definitions, sourced namespace groups, imported functions retaining their definition context, live member redefinitions, local shadowing, atomic conflict handling, native child inheritance, and classic compatibility. |
| First-class namespaces | `namespace NAME` returns a live handle to the named namespace; verify identity, assignment, nested values, callable and variable introspection, updated members through existing references, dynamic namespace selection and imports, builtin members, and local-only projection and serialization failures. |
| Variable inheritance | Ordinary rc words retain their classic environment representation. Structured bindings remain local by default; verify explicit structured export to native children, type and shape preservation, reassigning marked names without re-export, removal with `export -n`, qualified export names, temporary bindings, unsupported values, and explicit conversion to ordinary environment words. |
| Conditional syntax | Both native dialects accept a same-logical-line `} else {` and a separate `if not` consistently across all source input and analysis entry points. Run the upstream classic conditional cases for each dialect. |
| Data operation argument order | Each uniquely transformed collection is the final operand. Test direct and data-pipe forms of `update`, `select-keys`, `rename-keys`, `conj`, and all other collection operations. Verify variadic operand order and merge precedence with incoming data last. |
| Unused results | Scripts and intermediate statements ignore unused structured results; final function results remain available to the caller. Retain interactive display for unconsumed values. Use explicit data consumers to write or discard data through a byte sink. |
| I/O redirection | Structured results sent into ordinary stdout redirections use the same dispatch rule and diagnostics as byte pipes. Input-only and non-stdout redirection do not trigger projection of structured results. Verify ordinary filename argument projection, redirection errors for multiple words, equivalent redirects to regular files and `/dev/null`, explicit document encoding, readers with redirected input, stderr-only redirects and pipes, and stdout pipes targeting nonstandard receiving descriptors. |
| Unix byte-pipe bridge | Direct structured expansions and structured results returned by commands evaluate equivalent rc commands after recursive projection. `seq 10` produces ten lines; structured returns can compose further command applications, stopping on failure or when no value remains. A nonexistent first word reports the contextual diagnostic, projected preview, and explicit-data hint with the ordinary lookup failure status. Verify argument boundaries, repeated applications and interruption, preview escaping and truncation, ordinary stdout, explicit `to FORMAT VALUE` serialization, empty values, and projection errors. |
| Mixed pipelines | Ungrouped mixed `|` and `|>` chains are equivalent to explicit grouping of contiguous data-pipe segments. Both native modes execute the final byte stage in the caller, preserving its shell-local effects and successful structured result. Verify both byte-to-data and data-to-byte directions, final result binding, multiple transitions, redirection, all-stage status aggregation and job control. Verify Plan9Port and Rakitzis final-stage scope against their corresponding classic references. |
| Combined stdout and result | Nonfinal data-pipe stages route ordinary stdout to the caller or their explicit redirections while their values pass through `|>`. Only the final stage feeds an outgoing byte pipe. Verify that explicitly serialized output is isolated from earlier producer stdout and that ordinary byte stages retain live streaming, including when a structured result follows. |
| Tooling and compatibility | Parser spans and recovery, parse-only safety, interactive multiline editing, syntax highlighting, analysis/LSP, native document format round trips, active profile migration, bundled menu/theme integration, and executable classical reference comparisons. |

## Open design questions

The main language contracts above are agreed. The remaining interface details are:

1. **Named-function references and lambda lookup.** Confirm the proposed `ref NAME` operation, including references retaining their obtained definitions, and confirm invocation-time lookup of bare named commands within lambdas.
2. **Special shell bindings in namespaces.** Positional parameters and `$status` follow the active invocation. Verify the precise scope and assignment rules for shell-control bindings such as `$path` and `$ifs`, including temporary assignments inside namespaces.
3. **Pretty serialization.** Confirm the option spelling for the existing pretty native document writer under the new `to FORMAT VALUE` interface.

Implementation planning should also settle the migration mechanism for existing native scripts, profiles and data documents, and verify the specified classic behavior against both pinned reference implementations. The acceptance criteria above provide targets for those checks.
