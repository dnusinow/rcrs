# Learn rcrs in the shell

Run `tutorial` from an rcrs prompt or `rcrs --tutorial` from another shell.
Choose one of two seven-lesson paths.

- **New to the command line** starts with commands, files, and arguments.
  It then introduces lists, pipes, structured data, and functions.
- **New to rcrs** starts with rc quoting and nested arguments. It covers
  scoped command substitution, dictionaries, data pipes, typed functions,
  and discovering the shell's tools and shortcuts.

Use `:hint` and `:solution` when you want help. Type a practice command, or
use `:try` to run the shipped solution. Each attempt runs in a fresh
directory with sample files. It uses your normal shell permissions.
Use `:begin` to paste several commands as one attempt and `:run` to submit
them. Switch paths with `:menu`, navigate with `:next` and `:back`, or use
`:find data pipe` to search the local help catalog. Progress lasts until
you leave with `:quit`.

Both tracks teach native rcrs with the Plan9Port dialect. A direct
`tutorial beginner` or `rcrs --tutorial experienced` starts a specific
path. The standalone command can also read input from stdin.

## Optional AI coach

The lessons run offline by default. Choose a provider when launching
the tutorial, and use `:ask QUESTION`, `:code REQUEST`, or `:adapt GOAL`
from a lesson.

| Provider | Example |
| --- | --- |
| Codex CLI | `tutorial --coach codex` uses the installed CLI and its sign-in. |
| Claude Code | `tutorial --coach claude` uses its print-only bare mode and requires API or provider credentials. |
| llama.cpp server | `tutorial --coach llama --model MODEL` uses `http://127.0.0.1:8080/v1/chat/completions`. Set `--url URL` for a different endpoint. |
| OpenAI-compatible service | `tutorial --coach chat --url HTTPS_URL --model MODEL`. Set `RCRS_TUTORIAL_API_KEY` in the launch environment if needed. |
| Custom adapter | `tutorial --coach-command /path/to/coach arg` starts that executable with the given arguments. It reads a prompt on stdin and writes a UTF-8 answer on stdout. |

To keep a coach in your rcrs configuration, set one of the following.

```rc
rcrs_tutorial_coach=(codex)
rcrs_tutorial_coach=(claude)
rcrs_tutorial_coach=(llama MODEL)
rcrs_tutorial_coach=(chat 'https://example.org/v1/chat/completions' MODEL)
rcrs_tutorial_coach=(command /path/to/coach)
```

Each coach request contains only the selected lesson context, relevant
catalog snippets, and the question or goal you type. A provider responds with text. For
`:adapt`, it can propose a drill with a goal, hint, sample solution, and
expected output. Review it, then type `:use` to open it or `:lesson` to
return to the course. Use `:solution` to inspect its example and submit
the code you choose to run.

The HTTP adapters use `curl`. Set `RCRS_TUTORIAL_COACH` in the launch
environment to pick a preset when starting with `rcrs --tutorial`.
The chat presets also accept `RCRS_TUTORIAL_MODEL` and
`RCRS_TUTORIAL_URL`. Use `tutorial --no-coach` to work offline with a coach
configured.
