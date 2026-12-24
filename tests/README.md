# Upstream rc tests

The vendored files are byte-for-byte copies. Each directory retains the
upstream distribution notice.

| Upstream revision | Files | Purpose |
| --- | --- | --- |
| [Rakitzis rc `418fa95`](https://github.com/rakitzis/rc/tree/418fa950edc3584d7be01c8cb982c39c933bee93) | `trip.rc`, `tripping.c`, `config.def.h`, `COPYING` | End-to-end language and runtime assertions. The C fixture writes control bytes and sets stdin nonblocking. It is test support only. |
| [plan9port `d24644d`](https://github.com/9fans/plan9port/tree/d24644de9760ccebcbefad65b99ce32cde18646f/src/cmd/rc) | `test.rc`, `checkparse`, repository `LICENSE` | Parser inputs and the original differential driver. The driver compares recursive-descent and yacc parser debug traces with `-D` and `-DY` using a locally built `o.rc`. |

| [enzv/rc `ece1a2b`](https://github.com/enzv/rc/tree/ece1a2ba7408bc3f42cf22d8a00324e36ac88d81) | 95 `testdata/*.rc` files, `parse_test.go`, `harness_test.go`, `ref_test.go`, `LICENSE` | Language fixtures with upstream assertions, argument and filesystem setup, and plan9port parity cases. |

## Running the upstream tests

Build the reference shell from the pinned Rakitzis checkout with `make rc`.
From this project, run the suite against that executable:

```sh
./tests/run-rakitzis.sh /absolute/path/to/rakitzis/rc
```

The driver requires a C compiler and runs the original script in a temporary
working directory with a fresh HOME and a minimal environment. Expected diagnostics appear on stderr.
A successful run exits zero and prints `trip complete`. The temporary working
directory keeps test files out of the checkout.

The plan9port corpus contains placeholder commands such as `a`, `b`, and
`x`. Use it as parser input. For a reference comparison, build the pinned
plan9port rc and run the original `checkparse` from its build directory with
the reference binary available as `./o.rc`. Pass an explicit path to
`test.rc` to avoid the upstream driver's local script discovery. The file is
a parser comparison corpus without a checked-in expected-output snapshot.

The Go harness is included as a reference for inputs, expected outputs, and
fixture setup. It calls APIs from enzv/rc and must be run in that upstream
checkout. Treat its expectations as Go-port observations and use the
plan9port parity cases to establish which apply to the default dialect.

Cargo exercises the interpreter and interactive modules. Use
`rcrs --rc-compat --check tests/upstream/plan9port/test.rc` to check the Plan 9 parser
corpus. Pass the built rcrs binary to the Rakitzis runner to compare execution.
The runner selects the Rakitzis dialect through the environment.

Compare the imported Plan 9 execution cases against a pinned plan9port build
with `python3 tests/run-plan9port.py target/debug/rcrs /path/to/plan9port`.
Use `--fixture NAME.rc` to isolate a difference. The runner omits the two
upstream OS-specific `rfork` cases and uses separate temporary directories for
the reference and candidate.

## Search coverage

Rakitzis also has history utility tests and Bestline editor tests. Those
exercise its interactive implementation, outside the language corpus imported
here. 9front is a related dialect and an additional reference for future
language comparisons. The GitHub mirror could not be cloned during this
scaffold. The published [relic-parse 0.1.0 crate](https://crates.io/crates/relic-parse/0.1.0)
ships a byte-identical copy of the plan9port corpus and Rust-specific checks,
including a parser/printer round trip.

## Native language candidate

The [native language acceptance matrix](../docs/superpowers/specs/2026-12-21-rc-word-lists-and-structured-values-design.md#8-acceptance-criteria)
is exercised at the parser, evaluator, subprocess, and installed-shell
entry points.

| Acceptance area | Regression coverage |
| --- | --- |
| Word slots, collection identity and typing, subscripts, unpack, projection, joining, and iteration | `tests/structured_cli.rs`, `tests/data_parser.rs`, `tests/data_formats.rs`, and `tests/core_language.rs` cover literals, typed paths, exact bytes at external argv, and both dialects. |
| Boolean conditions, recovery, status, result binding, and unused results | `tests/core_language.rs`, `tests/structured_cli.rs`, and `tests/data_runtime.rs` check status independently of stdout and values. |
| Callable lookup and scope, named conversion, namespaces, and variable/function inheritance | `tests/native_namespaces.rs`, `tests/data_runtime.rs`, `tests/structured_cli.rs`, and `tests/cli.rs` cover capture, live aliases, clean startup, and explicit export. |
| Conditional syntax, data-last operations, and byte/data composition | `tests/structured_cli.rs` exercises recursive application, lookup diagnostics, mixed precedence, and stdout and descriptor routing. `tests/core_language.rs`, `tests/jobs.rs`, and `tests/editor.rs` check stage scope, status, signal delivery, and PTY stop/resume. |
| Tooling, migration, and installed behavior | `tests/analysis.rs`, `tests/lsp.rs`, `tests/editor.rs`, the editor suites, Wasm lab, `tests/cli.rs`, and `scripts/release/smoke.py` cover passive analysis, migrated source and preferences, menus, completion, and a real terminal. |

Run `cargo fmt --check`, `cargo test --locked -- --test-threads=1`, and
`cargo build --locked --release` for the candidate target. Run both pinned
classic gates against the release executable. Then build and test the archive.

```sh
target/release/rcrs --rc-compat --check tests/upstream/plan9port/test.rc
python3 tests/run-plan9port.py target/release/rcrs "$PLAN9"
tests/run-rakitzis.sh target/release/rcrs
archive=$(scripts/release/package.sh target/release/rcrs "$target" "$output")
python3 scripts/release/smoke.py "$archive"
```

The archive trial uses temporary config, state, and installation paths.
It starts a copied, migrated profile and exercises native pipelines in both
dialects. The PTY trial also covers multiline input, filename completion,
suspend/resume, and Ctrl-C with actual terminal ownership.

### December 24 native language rehearsal

| Target | Rust toolchain | Serial Rust tests | Release archive |
| --- | --- | --- | --- |
| `aarch64-apple-darwin` | Rust 1.100.1 | 441 passed | Installation and isolated migrated-profile trial passed. |
| `aarch64-unknown-linux-gnu` | Rust 1.99.1 | 438 passed | Installation and isolated migrated-profile trial passed. |

Both targets passed formatting, release builds, the Plan9Port parser check,
91 pinned Plan9Port execution comparisons, and the pinned and candidate
Rakitzis trip runs. The Plan9Port runner's existing two OS-specific
`rfork` exclusions apply. The local cache and test hosts covered arm64.
The x86_64 release jobs remain a CI verification step.

The macOS editor checks passed nine VS Code tests and six Emacs tests with
the rcrs binary connected. The Wasm lab smoke checks passed, and the
explainer link and asset checker verified ten pages at the published
project path.
