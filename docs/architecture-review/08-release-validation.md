# 08. Platform support, validation, and release engineering

Review baseline: `cd465a4` (`main`), 2026-12-21. This assessment considers the architecture of the distributed product and the evidence needed to recommend it as a daily shell.

## Assessment

The project has an unusually complete plan for shipping a first release. Keep the native executable, shared archive layout, built-in documentation, and optional scripts. The main remaining issue is confidence in the supported contracts, particularly Unix process behavior and language compatibility across platforms. A successful native test build is one part of that evidence.

## Existing strengths

- Four native OS/architecture build jobs, an older glibc base, a macOS deployment target, and three additional Linux distribution smoke tests are already configured (`.github/workflows/release.yml:13-95`). This is a sensible initial platform boundary for Unix-first software. The install guide explicitly conditions its targets on successful validation (`docs/install.md:7-23`).
- An archive includes the manual, menu and theme scripts, installer, and license notices (`scripts/release/package.sh:38-47`). Homebrew consumes those same archives and their hashes (`scripts/release/formula.py:30-65`). This limits differences across distribution channels.
- The archive smoke test exercises a real installation in a temporary path containing spaces, calls the manual, loads a programmable menu in a PTY, interrupts a foreground process, and checks preservation of user state during a reinstall and removal (`scripts/release/smoke.py:20-101`, `104-185`). This directly addresses the installed experience.
- Retaining direct Unix-level tests and real PTY integration tests is critical. `tests/jobs.rs:23-74` covers wait and partial launch behavior. The PTY tests that follow exercise terminal ownership and restoration. `docs/specs/job-control.md:5-16` states concrete behavioral invariants.
- Pinned upstream fixtures (`tests/README.md:6-11`) and reusable differential scripts make the rc lineage falsifiable. The main project specification and the core acceptance criteria already distinguish unavailable Plan 9 services from compatibility failures (`docs/specs/core.md:28-36`).

## Findings and recommendations

### V-1 (P0 evidence gate). Validate the actual release candidate on each advertised platform

The workflows and documentation establish a plan. They do not establish that every published target works at this revision. Local tests below cover only Apple Silicon on the review host and cannot exercise Linux process-group and descriptor behavior, glibc requirements, Intel binaries, or older macOS. The release workflow gates the tag on all package jobs and a smoke matrix (`.github/workflows/release.yml:157-195`). Retain that design and execute a manual candidate build first as the existing guide already requests (`docs/release.md:52-55`).

Record the commit, toolchain, OS and kernel, architecture, executed tests, built archive digest, and any limitation. Try installed binaries in real macOS and Linux terminal sessions, especially interrupted commands, full-screen programs, suspend/resume, multiline paste, and terminal profile setup. PTY byte assertions cover many invariants but real terminal behavior and desktop integration still matter (`docs/specs/daily-driver.md:39-43`, `69-75`). If a target cannot be exercised, narrow the initial support statement to the validated set.

### V-2 (P0 evidence gate; P1 CI automation). Connect upstream compatibility evidence to the release gate

The shipping workflow runs `cargo test` and archive smoke checks (`.github/workflows/release.yml:46-55`), but contains no invocation of either `tests/run-rakitzis.sh` or `tests/run-plan9port.py`. The repository promises dual classic dialects, and the core specification requires the original trip suite and pinned reference matrix on both macOS and Linux (`docs/specs/core.md:28-36`). The parser corpus is already represented in normal tests (`tests/core_language.rs:34-41`).

Make the unchanged Rakitzis suite a normal compatibility CI job and make a pinned-reference plan9port comparison a release-candidate gate. Target both OS families. Record explicit exceptions for platform dependencies, the relevant reference revision, and any normalization. The existing `run-plan9port.py` normalizes temp directories and diagnostic prefixes and compares exit code, stdout and stderr (`tests/run-plan9port.py:25-63`, `91-103`). Extend the oracle incrementally to compare declared filesystem postconditions and argv/status when those are the contract. Do not use upstream behavior as the oracle for deliberate native-mode extensions.

### V-3 (P1). Define the support and evolution contract

The package version is `0.1.0`, with no `rust-version` declared (`Cargo.toml:1-6`). Both release jobs update to whatever stable Rust is available at run time (`.github/workflows/release.yml:34-37`, `104-108`). This is good for detecting toolchain compatibility but makes past release builds harder to reproduce. The checkout has no tracked changelog, supported-platform policy, contributing or vulnerability-reporting entry point. The daily-driver roadmap is still marked proposed (`docs/specs/daily-driver.md:1-5`), even though much of its first-release functionality ships.

Specify the tested MSRV or acknowledge that source builds require the tested toolchain. Record the compiler/target revision used for each release, keep a current-stable test lane, and consider pinning the build toolchain for tag builds. State stability expectations for native syntax, classic dialects, config/history formats, extension callbacks, `--analyze` and LSP results separately; publish migration notes when those contracts change. Keep initial release notes factual and distinguish supported from experimental integrations. A conventional security-reporting contact and contribution/validation instructions lower the cost of external involvement.

### V-4 (P2). Improve failure evidence and test stability without losing integration coverage

The release docs explain serial test execution because features contain real deadlines (`docs/release.md:24-27`; `.github/workflows/release.yml:46-48`). The tests are valuable because real child processes, signals and terminal transfer are involved. As the suite grows, isolate deterministic state-machine tests from process/PTY integration tests. Prefer readiness handshakes over elapsed-time assumptions; the archive test offers a good example by waiting for a marker and verifying the foreground group before sending Ctrl-C (`scripts/release/smoke.py:68-85`). Collect failed PTY transcripts and retain platform-specific diagnostics. Add bounded stress coverage for short-lived job launch, cancellation and reaping. Use a known slow-machine budget in CI and measure prompt/first-completion latency instead of weakening production deadlines to make tests pass.

### V-5 (P2). Test real upgrades and artifact provenance

The smoke test installs the same archive twice (`scripts/release/smoke.py:161-178`); it proves reinstall and state preservation at one version. The installer uses per-prefix locking and executable replacement by rename, but manuals and scripts update individually before the binary (`scripts/release/install.sh:35-47`, `70-88`). After the first release, run upgrades from the preceding version and test interruption/retry, removed scripts and config/history migration. Use the documented owned prefix and avoid changing existing user configurations in tests.

The workflow assembles hashes and validates the generated formula, then creates the release on matching tags (`.github/workflows/release.yml:157-195`). Record provenance of artifacts from the release commit and consider signed release attestations as the audience expands. Validate the actual Homebrew install and manual discovery on macOS and Linux when the tap becomes available, as the release guide specifies (`docs/release.md:62-77`).

## Locally executed baseline checks

Host: Apple Silicon (`aarch64-apple-darwin`), Darwin 27.3.0, Rust 1.100.1, Cargo 1.100.1.

| Check | Result |
| --- | --- |
| `cargo test --locked -- --test-threads=1` | Passed, 342 tests, 0 failed, 0 ignored across 21 nonempty test binaries. |
| `tests/run-rakitzis.sh target/debug/rcrs` | Passed; exit 0 and `trip complete`. Expected diagnostics printed. |
| `mandoc -T lint docs/man/rcrs.1` | Passed, exit 0. |
| `cargo build --locked --release` | Passed on Apple Silicon. |
| `scripts/release/package.sh` and `python3 scripts/release/smoke.py` | Passed on a fresh archive from that build; manual, menus, PTY, reinstall and removal verified. |
| Plan9port parser corpus | Covered by the successful Cargo suite. |
| Plan9port executable comparison | Not run; pinned reference build was not present for this review. |

A clean suite confirms existing assertions only. It does not resolve the independently identified security and language-contract findings. Candidate CI, native Linux/Intel/older macOS, deployed website, real Ghostty, and downloaded Homebrew tap were outside this local validation.
