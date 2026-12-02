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
