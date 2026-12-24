---
title: Structured values and data pipes
description: See how typed values survive argument expansion, flow through a data pipe, and leave the shell as bytes.
---

Default rcrs mode gives a command three ways to communicate. It can write bytes to stdout, set an exit status, and produce one structured result. `|` connects stdout to another command's stdin. `|>` appends a structured result to the next stage's argument list. A data stage can still write ordinary output, and its status still governs whether the next stage runs. [Data operations spec](https://github.com/dnusinow/rcrs/blob/main/docs/specs/data-operations.md)

## Follow one value through three commands

Run this at the rcrs prompt. It prints the JSON number `8080`.

```sh
:parse json '{"server":{"port":8080}}' |> :get {{server, port}} |> :to json
```

```text
:parse json <text>
     |
     | Dict { server → Dict { port → Number("8080") } }
     v
:get {{server, port}} <incoming dictionary>
     |
     | Number("8080")
     v
:to json <incoming number>
     |
     | JSON bytes: 8080 + newline
     v
stdout
```

The [parser](../syntax/) builds a `Command::DataPipe` tree with simple command stages. `Shell::eval_data_pipe` collects the stages, expands each stage's written arguments, and appends the incoming result as one argument. It runs in the current evaluator. A nonfinal stage must succeed and yield a result. A result of `null` or `false` is still present, because status and the optional value are tracked independently. The final stage can return another value or handle the value itself, as `:to FORMAT` does. [Data pipeline loop](https://github.com/dnusinow/rcrs/blob/main/src/core/eval/structured.rs)

## Keep the shape until you need bytes

`Value` represents strings and raw byte strings, booleans, null, numbers, vectors, dictionaries, functions, and special scalars for external formats. A finite number keeps its decimal spelling as a string. Equality normalizes the sign, significant digits, and exponent so equivalent decimal spellings can compare equal without binary floating-point rounding. `Argument` lets the evaluator distinguish an ordinary OS word from a structured value. [Value model and numeric equality](https://github.com/dnusinow/rcrs/blob/main/src/data/mod.rs) · [Argument handling](https://github.com/dnusinow/rcrs/blob/main/src/core/eval/structured.rs)

Double braces construct a structured list. In the example below, `args` contains the string `-v` and one nested list. The `*_{...}` expansion recursively projects its words at the call site. The format string prints angle brackets around each resulting argument so you can see that internal spaces stay inside their original words.

```sh
files=('one file' 'two files')
args={{-v, {{$files}}}}
printf '<%s>\n' *_{$args}
```

```text
<-v>
<one file>
<two files>
```

External commands automatically project lists, dictionaries, and typed scalars to rc words. Dictionary keys and values are traversed in insertion order. `*_{…}` makes the same projection explicit, including for a producing data command. Use `*{…}` for one-level unpack or `:to FORMAT` to serialize a value. [Expansion and projection rules](https://github.com/dnusinow/rcrs/blob/main/docs/specs/structured-values.md#expansion-and-the-unix-boundary) · [Projection code](https://github.com/dnusinow/rcrs/blob/main/src/data/operations.rs)

## Mix byte and data pipes

The data pipe binds more tightly than the byte pipe. A continuous data
segment can consume stdin and serialize a selected field to stdout.

```sh
printf '%s' '{"port":443}' | :read json - |> :get port |> :to json
```

Use explicit serialization before sending untrusted values through a stdout
pipe or redirection. A structured value returned at that boundary supplies
the argv of the next command. The shared analyzer can identify recognizable
producers and flag implicit execution. The final byte stage uses the current
evaluator in native mode, so a result group can bind the intact value.

## Source entry points

| When you want to understand… | Follow… |
| --- | --- |
| Formats and the value vocabulary | `data::parse` and `data::encode` dispatch native rcrs, JSON, YAML, and TOML documents. [Value types and adapters](https://github.com/dnusinow/rcrs/blob/main/src/data/mod.rs) |
| Collection commands such as `get`, `merge`, and `map` | `operations::evaluate` and `operations::operate` implement the operation vocabulary. Callback operations call back into the evaluator when they need a shell function. [Operations](https://github.com/dnusinow/rcrs/blob/main/src/data/operations.rs) |
| Named functions and closures | The evaluator stores callable bodies and refers to them through `Value::Function` IDs. A `lam{…}` captures visible bindings by value and gets fresh invocation bindings. [Callable implementation](https://github.com/dnusinow/rcrs/blob/main/src/core/eval/structured.rs) |
| Results handed to the session or an embedding caller | `Shell::take_data_result` consumes the current result. `run_function_value` invokes a named function with typed arguments and obtains its result. [Shell data API](https://github.com/dnusinow/rcrs/blob/main/src/core/eval/structured.rs) |

At the interactive prompt, a standalone result can be displayed by the shell after evaluation. Scripts and nonfinal statements ignore unused results. `yield VALUE` completes a function with a value. `return [STATUS]` completes it with status. Use `:to FORMAT VALUE` to write a document, or `:encode FORMAT VALUE` to return its serialized text as a string. [Result consumption](https://github.com/dnusinow/rcrs/blob/main/docs/specs/data-operations.md#function-calls-and-structured-results) · [Data runtime tests](https://github.com/dnusinow/rcrs/blob/main/tests/data_runtime.rs)
