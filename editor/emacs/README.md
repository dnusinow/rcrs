# rcrs-mode

Edit rcrs scripts and configuration in Emacs, send code to a persistent
shell, and use Eglot with the rcrs language server. The package targets
Emacs 29.1 and newer.

## Install

Build and install rcrs from the repository root with `cargo install --path .`.
In Emacs, run `M-x package-install-file` and select
[rcrs-mode.el](rcrs-mode.el). Open an `rcrc` or `.rcrs` file. Emacs also
recognizes the rcrs startup path and `rcrs` shebangs. Use `M-x rcrs-mode`
to enable the mode for a buffer whose filename uses another convention.

In Doom Emacs, you can load the package directly from a checkout by
adding this to your `config.el` and evaluating it.

```elisp
(add-to-list 'load-path (expand-file-name "~/src/rcrs/editor/emacs"))
(require 'rcrs-mode)
```

If Emacs cannot find the executable, use `M-x customize-variable RET
rcrs-program` or set it to the absolute path to your build. The editor
mode itself works without the executable.

```elisp
(setq rcrs-program (expand-file-name "~/src/rcrs/target/debug/rcrs"))
```

## Work with a shell

Start with `M-x rcrs-run-shell`. The inferior shell starts in the project
root, or in the buffer directory outside a project. Return to your source
buffer and send part or all of it. Code is checked asynchronously before
it runs, and a syntax error is marked in the source buffer.

| Key | Action |
| --- | --- |
| `C-c C-r` | Send the active region. |
| `C-M-x` | Send the named function at point. |
| `C-c C-c` | Send the region or the function at point. |
| `C-c C-b` | Send the whole buffer. |
| `C-c C-z` | Switch to the inferior shell. |

Use `C-u M-x rcrs-run-shell` for a named session and
`M-x rcrs-select-shell` to change the destination. Sends use the shell's
current working directory and share its variables and functions. When an
interactive child is waiting for input, type in the shell buffer. Once
the shell returns to its prompt, editor sends can resume.

Set `rcrs-inferior-startup-file` to opt into sourcing a file at shell
startup. The shell uses a pipe and a package-managed prompt. Use a
terminal buffer for full-screen programs and the native rcrs editor. If
code replaces the managed prompt, `M-x rcrs-restart-shell` restores it
with a fresh process after confirmation.

## Connect Eglot

Run `M-x eglot` in a source buffer. Eglot starts `rcrs --lsp` and feeds
diagnostics into Flymake, documentation into ElDoc, and definitions into
Xref. Use `completion-at-point` to try server completions. For automatic
connections, add `(add-hook 'rcrs-mode-hook #'eglot-ensure)` to your
Emacs configuration. [Eglot manual](https://www.gnu.org/software/emacs/manual/html_mono/eglot.html)

Set `rcrs-dialect` to `plan9port` or `rakitzis` and
`rcrs-rc-compat` to `t` for classic syntax. Use the same values throughout
a project. After changing them, reopen or reset the source mode, reconnect
Eglot, and restart the inferior shell. Eglot's workspace configuration
can supply `rcrs.cwd` and `rcrs.path` for literal source resolution. See
the [language server spec](../../docs/specs/language-server.md).

## Run the package tests

From the repository root, build rcrs and run ERT with that executable.

```sh
cargo build
RCRS_TEST_PROGRAM="$PWD/target/debug/rcrs" emacs -Q --batch \
  -L editor/emacs -l rcrs-mode-tests -f ert-run-tests-batch-and-exit
```
