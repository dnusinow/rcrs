# Values and Unix commands

A call can write bytes, set a success or failure status, and return a
structured value. Decide which result the next step needs.

- **Unix filter** — `producer | filter-command` connects stdout to stdin.
- **Value** — `:read json - |> :get files` passes the value as the **last** argument.
- **JSON bytes** — finish with `|> :to json`. A data pipe binds more tightly than a byte pipe.
- **Arguments** — `**{:get files $cfg}` recursively projects a scalar or collection.
- **Condition** — `if (~ **{':has?' files $cfg} true) …` tests a boolean via status.

## Choose a library operation

Native rcrs includes the data library in the `rcrs` namespace. Use
`:NAME` or `rcrs:NAME` directly. A script that wants a bare alias can
declare it with `import rcrs NAME`. Look up the installed signature with
`help :reduce |> :get usage |> :to json`.

| Task | Operations and argument order |
| --- | --- |
| Read a document | `:read FORMAT PATH` or `:parse FORMAT TEXT` for JSON, YAML, TOML, or native rcrs documents (lowercase format names). |
| Look up or edit a field | `:get PATH [DEFAULT] VALUE`, `:assoc PATH NEW VALUE`, `:update PATH CALLBACK VALUE`. Edits return a new value. Bind it to retain the change. |
| Reshape a record | `:select-keys KEYS DICT`, `:rename-keys RENAMES DICT`, or `:merge DEFAULTS DICT` for a shallow merge with the final dictionary winning. |
| Transform a list | `:map` collects callback results. `:filter` keeps items whose callback returns boolean true. `:sort-by` takes a string or numeric key callback with a consistent key type. `:group-by` takes a string key callback. |
| Accumulate | `:reduce CALLBACK INITIAL LIST` calls the callback with the accumulator in `$1` and the item in `$2`. An empty list returns the initial value. |

For example, normalize a numeric field and sort the resulting records.
Input such as `[{"rank":"10"},{"rank":"2"}]` produces `[{"rank":2},{"rank":10}]`.

```rc
number={:ref :to-integer}
normalize=lam{ :update rank $number $1 }
:read json - |> :map $normalize |> :sort-by lam{ :get rank $1 } |> :to json
```

## Follow a small example

```rc
cfg={{files: {{'read me', 'literal*'}}}}
printf '<%s>\n' **{:get files $cfg}
:get files $cfg |> :count |> :to json
```

Use `$cfg(files)` for a literal field or `$cfg(files)(1)` for its first
item. `{{}}` is an empty structured list and `{{:}}` an empty dictionary.
Use `*{$items}` to pass one argument per immediate list element (or
dictionary key), keeping nested values intact for a receiving function.
Use `**{$items}` when the receiver needs recursively projected words.

The first command after the assignment passes two literal arguments.
The next writes the JSON number `2`. A dictionary separates each key and value with a colon. A list is one value when passed to an rcrs function. A flat
string list expands to individual arguments at an external command.

```rc
cat settings.json | :read json - |> :get {{server, ports}} |> :to json
```

Use `:read json settings.json` directly when a file is the source.
`:read FORMAT -` consumes stdin. `:parse FORMAT TEXT` takes a text argument.
Use `:to rcrs VALUE` for a versioned native document or `:to json VALUE` for JSON consumers.
`:encode json VALUE` returns a string instead of printing it.

## Compose functions

```rc
fn active { :get enabled $1 }
fn display_name { :get name $1 }
active_ref={:ref active}
name_ref={:ref display_name}
:read json - |> :filter $active_ref |> :map $name_ref |> :to json
```

For input `[{"enabled":true,"name":"North Coast"}]` this prints
`["North Coast"]`. The inline equivalent of the filter is
`:filter lam{ :get enabled $1 }`, which requires a boolean from each call.
The map stage uses `:map lam{ :get name $1 }` to collect the names.
Named functions forward the value of their final command. Use `yield VALUE`
for an explicit early result and `return STATUS` for shell status.

A stage with written arguments receives the incoming value after them.
In [changed.rc](../examples/changed.rc), `deliver $1` receives the caller's
tool name as its first argument and a single list of paths as its second.
`selected` checks every path before returning the record's `changed` flag.
It first requires a string because `**{…}` can also convert numbers.
The wildcard match against `$nul` rejects paths containing a NUL byte,
which Unix arguments cannot contain. The check runs even for skipped rows,
so preview and execution reject the same bad records. `filter` checks the boolean.

Run this example as a script. `exec` replaces its process with the tool.
An empty selection skips the call. The tool gets exactly the paths, with
no extra `--`. If it parses options, use a trusted wrapper that supplies
its end-of-options marker before the paths. A single argument like `-n`
can still be an option.

## Common mistakes

- **Unconsumed structured value.** The prompt displays a final value. Scripts
  and intermediate statements can ignore results. To produce stdout, use an
  explicit consumer such as `:to json` or `printf '%s\n'`. Even `help :get`
  needs an output consumer when its documentation is needed from `rcrs -c`.
- **Implicit application.** At a stdout pipe or redirect, a structured
  result supplies command words. Serialize untrusted input with `|> :to json`
  or pass it to an explicitly named command.
- **Binding a value.** Use `cfg={:read json file}` in the current evaluator.
  Backquotes capture bytes. A temporary assignment follows ordinary rc
  grammar and evaluates its following command.
- **Null list in concatenation.** A function named `record-path` can be
  called by name, but `$record-path` reads `$record` plus a suffix. Use
  `$'record-path'` or name the callback `record_path`.
- **Wrong selection.** `:get {{items, 1, name}} $cfg` starts at the first item.
  Dots in a string are literal. `:get key fallback $cfg` supplies a default
  for an absent key. A present JSON null remains null.
- **Numbers become strings.** Ordinary shell words such as `80` are strings.
  Decode JSON or use `:to-number` for a numeric value. Use `**{…}` for
  scalar arguments. Select fields or serialize a dictionary before passing
  it to a byte-oriented program.
- **Lost errors.** A failed data stage stops the chain. A successful stage
  can return `false` or `null`. `~ **{PREDICATE VALUE} true` explicitly tests
  the projected boolean with ordinary rc match status.

For signatures, use `help :get |> :get usage |> :to json`. For examples,
use `help syntax data-pipe |> :get examples |> :to json`.
