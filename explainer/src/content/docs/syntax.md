---
title: Lexer and parser
description: Follow rc source bytes through tokenization, precedence, contextual words, and syntax checking.
---

The parser turns rc source bytes into a tree of commands and words. Commands describe what runs. Words describe how to get arguments, so a word for `$name` still contains a variable reference at this point. Expansion happens later, when the [evaluator](../runtime/) has access to the shell's current state. [Token and tree definitions](https://github.com/dnusinow/rcrs/blob/main/src/core/syntax.rs)

```text
source bytes
     |
     v
lex_with_data       tokens + byte ranges
     |
     v
Parser::list        newline, semicolon, background
     |
     v
Parser::command     logical operators and pipelines
     |
     v
Parser::prefix      groups, control flow, assignments
     |
     v
word / atom         literals, expansions, collections
```

## Follow a pipeline through the tree

Try this at an rcrs prompt. The pipeline prints `HELLO`, then the right-hand command prints `done` if the pipeline succeeds.

```rc
printf 'hello\n' | tr a-z A-Z && printf 'done\n'
```

The lexer reads single quotes so the first format string remains one token. It records source byte ranges and gives the pipe its default descriptor pair, stdout `1` to stdin `0`. `Parser::command_inner` parses the left prefix, then compares the next operator's precedence against the minimum for that recursive call. Pipes have precedence 3. `&&` and `||` share precedence 1. The right side of an operator is parsed with a minimum of one higher, so equal-precedence operators associate to the left. [Lexer and precedence loop](https://github.com/dnusinow/rcrs/blob/main/src/core/syntax.rs)

```text
List
└─ And
   ├─ Pipe (stdout 1 → stdin 0)
   │  ├─ Simple   printf 'hello\n'
   │  └─ Simple   tr a-z A-Z
   └─ Simple     printf 'done\n'
```

See the tokens and the tree side by side in the [browser lab](../lab/). Paste a pipeline and select **Inspect syntax**.

## Where adjacency changes meaning

The parser uses token ranges to see whether spellings touch. A word can combine adjacent atoms, as in `pre^$name` with an explicit caret or `pre'name'` with implicit concatenation. A quote can preserve a space without introducing another argument. The grammar also uses context. The right side of `cfg={{host localhost}}` expects a value, so it can recognize the adjacent braces as a dictionary. At the beginning of `{{echo hello}}`, the same brace tokens open two command groups. [Word construction and contextual predicates](https://github.com/dnusinow/rcrs/blob/main/src/core/syntax.rs)

Dialect and structured mode are separate inputs. With structured data enabled, adjacent `|>` becomes a data-pipe token. With `--rc-compat`, the same spelling produces a byte pipe followed by a redirect. Spaces in `| >out` make the byte pipe and redirect explicit in either mode. [Structured syntax and compatibility](https://github.com/dnusinow/rcrs/blob/main/docs/specs/structured-values.md) · [Data-pipe spellings](https://github.com/dnusinow/rcrs/blob/main/docs/specs/data-operations.md#data-pipe)

## Three consumers, one grammar

| Consumer | Entry point | What it needs |
| --- | --- | --- |
| CLI `--check` and the interactive session | `syntax::check_with_data` | A syntax result. An incomplete error can request another prompt line. |
| Shell evaluator | `syntax::parse_with_data` | The full internal command tree or an error. |
| Editor tooling | `parse_for_analysis` and `tokens_for_analysis` | A partial tree, tokens, and diagnostics even when the buffer has errors. |

Tooling can resume lexing after certain errors at a newline and use parser recovery around invalid commands. That lets it inspect later definitions in a file with an unfinished edit. Heredocs illustrate why incomplete is a separate error case. When it sees a newline after a heredoc redirect, the lexer continues scanning for the delimiter, then attaches those body bytes to the redirect token. If it runs out of input, another line may complete the same command. [Recovery and heredoc handling](https://github.com/dnusinow/rcrs/blob/main/src/core/syntax.rs) · [Analysis API](https://github.com/dnusinow/rcrs/blob/main/src/analysis.rs)

## The formatter works from the tree

`format::function_body` writes a stored function body back as rc source for inspection and environment export. It walks the command and word variants, quotes bytes that would otherwise change meaning, doubles literal single quotes inside quoted words, and appends queued heredoc bodies. If you add a word or command variant, follow it from token construction to parsing, evaluation, and function rendering. [Function formatter](https://github.com/dnusinow/rcrs/blob/main/src/core/format.rs) · [Environment encoding](https://github.com/dnusinow/rcrs/blob/main/src/core/environment.rs) · [Core language tests](https://github.com/dnusinow/rcrs/blob/main/tests/core_language.rs)
