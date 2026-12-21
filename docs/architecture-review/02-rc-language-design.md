# 02 — rc compatibility and language design

**Baseline:** `cd465a4` · **Scope:** language, dialects, expansion, composition, and public scripting contracts

## Assessment

rcrs has a strong claim to being an rc-derived Unix shell. The native language retains rc's command-oriented grammar, literal argument boundaries and explicit pattern matching, then adds a structured value channel that complements Unix byte streams. The fundamental design choices are sound for a daily driver and scripting language. In particular, treating a list of filenames as an existing set of arguments and preserving structured operands through function calls are compatible goals.

The release needs a clear distinction between native rcrs semantics and the two classic compatibility targets. The greatest pre-stability risks concern the native mode's function and argument semantics, inconsistency in the data operation API, error recovery across the two kinds of pipelines, and transport of functions through the Unix environment. The classic compatibility claim also lacks an explicit upstream differential gate in the release instructions and workflow.

Priorities in this report are P0 (release blocker), P1 (settle before promising a stable public contract), P2 (follow-up), and P3 (optional). The review used current source and existing tests, the local built `target/debug/rcrs` for small command probes, and upstream documentation. No full Cargo test run or upstream reference binary comparison was performed as part of this review. CLI probes below specify the native plan9port default unless stated otherwise.

## Historical comparison

Duff's design principles emphasize a single parse, preserving argument boundaries, and omitting incidental syntax and builtins. The basic rc value is a flat list of strings, with no distinction between a bare word binding and an explicit singleton list. Quoting is lexical, variable substitution does not re-tokenize the resulting strings, and splitting is specifically associated with capturing command output. The shell retains explicit string concatenation, descriptor control, and status from every stage of a pipeline. These are the foundations worth preserving. [Tom Duff, Rc — The Plan 9 Shell, especially Design Principles](https://9p.io/sources/plan9/sys/doc/rc.ms)

The classic targets are already different from each other. Plan 9's status and process model are platform-specific. The plan9port shell carries those conventions onto Unix. Rakitzis' port introduces Unix-oriented status lists, alternative conditional syntax, additional builtins, and a different function and environment encoding. Its manual explains these divergences and specifies that `else` follows a closing brace on the same line. [Plan 9 rc(1)](https://9p.io/magic/man2html/1/rc), [plan9port rc(1)](https://9fans.github.io/plan9port/man/man1/rc.html), [Rakitzis rc(1), published Debian manual](https://manpages.debian.org/unstable/rc/rc.byron.1.en.html)

The project pins plan9port `d24644d` and Rakitzis `418fa95` as reference implementations (tests/README.md:6–11). The browser could retrieve the published Rakitzis manual but not the pinned revision's manual. The compatibility corpus and a live comparison with the pinned binaries should resolve any differences between manual versions.

### Four mode combinations

| Feature | Classic plan9port | Classic Rakitzis | Native rcrs |
| --- | --- | --- | --- |
| Invocation | `--rc-compat`, default dialect | `--rc-compat --dialect=rakitzis` | Default, with either dialect |
| Collection and function model | Flat string lists, separate variable and function bindings | Same flat representation and separate namespaces | Nested lists, dictionaries, typed data, callable bindings and lambdas |
| List arguments to functions | Splice flat words into positional arguments | Same | Preserve a list in one slot; use `$_` to splice string leaves |
| Conditional alternatives | `if not` | `} else {` | Both |
| Join spelling | `$"name` | `$^name` | Recursive join, dialect spelling retained |
| Command substitution | Braced command | Also permits single command word | Braced command only, explicit separator, checked producer status by default |
| Adjacent `\|>` | Byte pipe plus redirection | Byte pipe plus redirection | Structured result pipe |
| Status | One status string with pipeline separator | List of statuses | Retains dialect-specific status; adds independent structured results |
| Unix path expansion | Classic glob rules | Classic glob rules | Native `~` and `~/` expansion in word position |
| Function imports/exports | rc function encoding | Rakitzis function encoding | Exports definitions selected by a syntactic compatibility heuristic |

This table reflects the intended contract and relevant implementation, with known gaps described below. The mode is selected by the CLI; explicit flags override `RCRS_DIALECT` and `RCRS_COMPAT=1`, and the effective selections are placed in the shell's environment for children. Evidence: docs/spec.md:26–53, 55–99; src/main.rs:78–89, 189–200; src/core/eval.rs:192–199; src/core/eval/structured.rs:228–256; src/core/environment.rs:81–86.

## Findings

### RC-01 · P0 · Validate classic compatibility as part of the release

The project specification requires the unmodified Rakitzis trip suite to complete as a release gate (docs/spec.md:136–143). The project has valuable, pinned inputs and two executable reference runners, but the documented release sequence and package workflow run Cargo tests and the package smoke test only (docs/release.md:7–27; .github/workflows/release.yml:43–55). The reference runner compares exit status, stdout, and stderr with normalization for legitimate host-specific values (tests/run-plan9port.py:25–63, 79–103). The original trip runner explicitly requires both process success and the completion marker (tests/run-rakitzis.sh:17–33).

The parser acceptance test (tests/core_language.rs:34–41) proves that the inputs parse under the classic public `check` entry point. It does not establish upstream AST equivalence or runtime parity. The Go port fixtures are observations with defined limitations (tests/README.md:27–48).

**Release gate:** run and record both pinned-reference comparisons on supported macOS and Linux hosts, with the dialect and compatibility mode stated. Integrate the existing scripts into a repeatable release check or document the manual check as a required step. Record exclusions and known divergences with their rationale. The required reference run was not reproduced here, so parity remains unverified for this review.

### RC-02 · P1 · Native function argument and naming semantics are a deliberate compatibility break

The departure from a single flat list representation is substantial:

```rc
x=(one two)
fn f { echo $#* }
f $x
```

Observed output: native `1`; classic plan9port `2`. Native `f $_x` is the explicit multiargument spelling. A forwarding function defined as `fn f { echo $* }` also fails when called with a nested list operand because its external command receives a nested list. This is a coherent distinction between script values and Unix argv, but rc authors need this migration rule up front. Code and test coverage are substantial (src/core/eval/structured.rs:550–571, 636–648, 704–753, 816–830; tests/structured_cli.rs:298–348).

The `$_` operator further changes the meaning of every ordinary variable name beginning with an underscore. For example `_x=present; echo $_x; echo $__x` prints an empty line and then `present` natively, versus the opposite under classic mode. Odd/even leading underscore counts are documented and explicitly tested. Quoted names such as `$'_x'` also work. The operator's mnemonic is approachable, but the escaping rule is costly because an old script can still parse while silently reading a different variable (docs/specs/structured-values.md:95–114; src/core/syntax.rs:1486–1512; tests/structured_cli.rs:386–430).

Native `fn` shares its namespace with value bindings and named callables. This is appropriate for first-class functions and aliases but breaks scripts using a variable and function of the same name (docs/specs/data-operations.md:54–67; src/core/eval/structured.rs:397–429; tests/structured_cli.rs:242–253).

**Contract decision:** explicitly endorse these native semantics, or reconsider their spelling and behavior before users publish scripts. If retaining them, publish a short classic-to-native migration table with list forwarding, literal underscore-prefixed names, function shadowing, and `--rc-compat` invocation. Introduce a native script header or stable execution convention in the scripting guide so users do not unintentionally switch semantics between environments.

### RC-03 · P1 · Conditional syntax depends on input entry point

A native script with `}` and `else` on separate lines has different behavior depending on how it reaches rcrs:

```rc
if (false) { echo yes }
else { echo no }
```

Observed with either native dialect: `-c` prints `no` and succeeds; stdin rejects the second line with a syntax diagnostic. The same example with `if not` on its own line works through both entry points. The parser skips newlines when looking for an alternative (src/core/syntax.rs:1127–1147), while stdin checks and executes complete accumulated input line by line (src/main.rs:402–417). The native conditional coverage uses the same-line spelling (tests/structured_cli.rs:479–508).

This is the parser dilemma documented by Duff, and the Rakitzis manual resolves it by requiring a same-line closing brace. The native spec also shows that form (docs/spec.md:79–84). The current parser additionally accepts cross-line syntax that the stdin reader cannot support consistently. [Duff's discussion of the two-tailed conditional](https://9p.io/sources/plan9/sys/doc/rc.ms), [Rakitzis if-else syntax](https://manpages.debian.org/unstable/rc/rc.byron.1.en.html#If-Else_Statements)

**Contract decision:** require `} else` on the same logical line in both native dialects, with `if not` available for a separately entered alternative. Verify `-c`, file, stdin, interactive input, and `--check` on matching acceptance cases. Verify the classic Rakitzis restriction against the pinned binary too.

### RC-04 · P1 · Exported functions can fail or change meaning in a child

Observed from the native default dialect:

```rc
fn show { if (false) { echo yes } else { echo no } }
show
$0 -c show
```

The first call prints `no`. The child fails with `rcrs: line 1: syntax error near eof`. Native Rakitzis has the corresponding failure when the definition uses a separate `if not` branch. Both constructs are accepted in both native modes by design.

Definitions are encoded for child environment entries (src/core/eval.rs:1934–1960). `named_definitions` filters bodies using `uses_structured` (src/core/eval/structured.rs:213–223, 1056–1127), but that filter accepts both conditional forms and some native-only command names. On startup `Shell::new` parses imported definitions with the classic parser before structured mode is enabled (src/core/eval.rs:132–154; src/main.rs:370–378). The formatter emits `else` or `if not` based on the AST instead of translating across dialects (src/core/format.rs:262–274). Existing export tests cover simpler ordinary functions and deliberately local structured definitions (tests/core_language.rs:53–65; tests/data_runtime.rs:96–109).

The more general problem is that the syntactic filter is not a guarantee of semantic compatibility. For example, a native plan9port function containing `break` is exported. A child forced into classic plan9port tries to run an external command named `break`; a test function that echoes and then breaks a loop printed both iterations with command-not-found diagnostics in that child. Even a body accepted by both parsers can rely on native argument shape or builtin lookup.

**Contract decision:** define which definitions cross the environment boundary. A conservative classic-export contract should precisely exclude incompatible grammar and commands and specify that inherited environment variables retain only their classic word representation. A separate versioned native transport could preserve native functions for child rcrs if this is a user requirement. In either case, ensure that a child in the inherited native mode does not reject a definition the parent chose to export. Cover each native conditional form, forced classic child modes, quoted names, function aliases, and ordinary classic imports.

### RC-05 · P1 · Data operations have several incompatible operand conventions

The native data pipe appends its incoming value as one final argument. This is a strong, easily understood composition rule (docs/specs/data-operations.md:107–138; src/core/eval/structured.rs:898–943). Operations such as `get PATH [DEFAULT] VALUE`, `assoc PATH NEW VALUE`, `map FUNCTION VECTOR` and `reduce FUNCTION INITIAL VECTOR` obey it. The default-value case of `get` has a dedicated regression test (tests/structured_cli.rs:285–295).

The documented `update VALUE PATH FUNCTION`, `select-keys DICT KEYS`, `rename-keys DICT RENAMES`, and `conj VECTOR VALUE ...` put the transformed collection first (docs/specs/data-operations.md:190–203, 251–264; src/data/operations.rs:384–388, 432–449, 537–542). Observed:

```rc
parse json '{"x":1}' |> update x lam{ yield y } |> emit json
parse json '{"x":1}' |> select-keys (x) |> emit json
parse json '[1,2]' |> conj x |> emit json
```

All three fail with type or path errors. Higher-order tests work around this with a wrapper function that reorders arguments (tests/structured_cli.rs:180–191, 265–268).

**Contract decision:** review the operation inventory as one API and place a uniquely transformed collection last, consistently. In particular, choose the order for `update`, `select-keys`, `rename-keys` and an append operation before freezing signatures. For genuinely symmetric or ordered variadic operations such as `concat` and `merge`, document result ordering under final-argument insertion. Preserve one plain invocation rule for every pipe stage and ensure direct calls and pipe calls have matching tests.

### RC-06 · P1 · Resolve the intended automatic byte-pipe bridge

The earlier language design direction was to let structured producers serialize their result to native text when piped into a Unix tool, with an explicit decode when returning to structured operations. That would offer a particularly short Unix composition path. The current language specification and implementation instead require the producer to invoke `emit` explicitly before entering a byte pipe. Both approaches have an intelligible design, but they create materially different everyday scripting APIs.

Observed:

| Command | Native outcome |
| --- | --- |
| `parse json '{"x":1}' \| cat` | Exit 1, unused structured-result error. |
| `parse json '{"x":1}' \|> cat` | Exit 1, explicit argv projection required. |
| `{ parse json '{"x":1}' \|> emit } \| cat` | Works, writes the native data document. |
| `{ parse json '{"x":1}' \|> emit } \| { read rcrs - \|> get x \|> emit json }` | Works, explicitly decodes the native document and prints `1`. |

The byte pipeline forks all stages and connects their descriptors; each child currently checks that its structured result has been consumed before exiting (src/core/eval.rs:1675–1711, 1730–1827). The native data pipe sends the incoming value as an argument rather than a stdin byte stream (src/core/eval/structured.rs:915–928). The explicit serialization rule is documented and tested, including rejecting unconsumed results in byte pipelines (docs/specs/data-operations.md:127–138, 163–171, 285–292).

**Contract decision:** reconcile the original automatic bridge goal with the current explicit rule. Prefer making the ordinary byte pipe the explicit boundary that serializes a structured producer into the existing native data document format, while leaving `|>` governed by final-argument insertion and leaving re-entry to structured values explicit with `read rcrs -`. If adopting this direction, specify framing (one complete document and its newline per producer), interaction with stdout emitted by the same stage, non-serializable values, failure before serialization, descriptor selection, and subprocess/interactive entry points. Preserve the unconsumed-value diagnostic for other script contexts and allow `emit json` or other formats as explicit alternatives. If the explicit-only approach is retained, acknowledge that design change and make the grouped bridge idiom prominent rather than presenting automatic conversion as implemented.

### RC-07 · P1 · Define recoverable failure across the new value channel

Checked command substitution is an important improvement to rc for Unix scripts. A failing producer suppresses consumer invocation, leaves a prior target binding in place, and reports its status through ordinary conditionals. It handles arbitrary filename records with an explicit NUL separator. Tests check these properties, including failure inside `words{...}` (docs/superpowers/specs/2026-12-12-command-substitution-design.md:121–175; tests/structured_cli.rs:530–584). This strengthens the original argument integrity and Unix composition model.

The data pipe has a different recovery model for evaluation errors. Observed:

| Native command | Result |
| --- | --- |
| `false \|> emit \|\| echo recovered` | Recovery command runs. |
| `parse json bad \|> emit \|\| echo recovered` | Diagnostic, shell exits 1, recovery command skipped. |
| `true \|> emit \|\| echo recovered` | Missing-result diagnostic, shell exits 1, recovery command skipped. |
| `x=old; x=words{parse json bad} \|\| echo recovered; echo $x` | Diagnostic, shell exits 1, neither following command runs. |

The implementation distinguishes regular status failure from returned Rust errors. A checked backquote error is converted into a shell failure in `finish_expansion` (src/core/eval.rs:857–883); typed operation errors propagate as evaluator errors (src/core/eval/structured.rs:681–701, 935–943, 975–984). `data test` presents a further special case, converting an operation error to status 2 (src/core/eval/structured.rs:1018–1032). The runtime tests cover early pipe termination and an unconsumed value, but they do not assert ordinary recovery for typed errors (tests/structured_cli.rs:449–465; tests/data_runtime.rs:59–69). The project currently describes operation errors as aborting the enclosing command or assignment (docs/specs/data-operations.md:163–168).

**Contract decision:** distinguish syntax errors and invariant violations from expected runtime failures such as malformed input, missing data paths and external producer failure. Make the latter compose with ordinary rc conditionals if that is the intended semantics. If strict evaluator termination is desirable for some classes of errors, declare those classes and use consistent exit codes and diagnostics. Exercise `-e`, `&&`, `||`, `!`, `if`, scoped assignment restoration, and projection failures under both native dialects. Keep actual structured null and false independent of shell failure.

### RC-08 · P1 · Complete the structured result and callable-scope contracts

Native pipelines preserve data across stages without a text parse/serialize round trip. A final structured value can be forwarded by functions, and `words{...}` can project scalar results into argv. The explicit unconsumed-result error is useful for detecting missing data handling. It also changes how an rc user can use a procedure for side effects (docs/specs/data-operations.md:11–34, 82–105; src/core/eval/structured.rs:323–345, 681–701).

There is still no binding for the structured result of an arbitrary call. The specification deliberately marks this open (docs/specs/data-operations.md:84–105; docs/specs/structured-values.md:139–146). A caller that needs to use a parsed document in several non-pipe operations currently needs a function receiving the value, repeat calls, or an explicit text round trip. That pressure will grow as user-written libraries become public. A value-preserving binding syntax could also clarify what it means to capture a function rather than its stdout. It deserves a deliberate design before operators are frozen, even if the feature itself is deferred.

Lambdas capture visible bindings by value, with per-invocation local assignments; named functions retain dynamic rc function behavior (docs/specs/data-operations.md:69–80). The implementation additionally falls back to current global command callables when the lambda has no captured binding for that name (src/core/eval/structured.rs:420–429, 495–534). Observed `f=lam{ g }; fn g { echo global }; f` prints `global`. This behavior can enable recursion and is explicitly commented in the implementation, but deserves a clear public rule about when globals are captured, looked up or shadowed. Specify the special cases for status, positional variables, and side effects such as directory changes in a captured environment. This review did not establish exhaustive nested-lambda or recursion behavior.

**Contract decision:** document the three independent result mechanisms (stdout, status, structured result), role of `yield` and `return`, how to discard values, native scope and fallback lookup, and when effects occur. Decide the result-binding design and whether it is part of the settled first-release API.

### RC-09 · P2 · Document the Unix environment and external-name boundaries

Classic rc variables and eligible functions can be inherited by children. Native structured values deliberately remain shell-local where the environment encoding cannot represent them (docs/specs/structured-values.md:133–137). Native flat vectors use classic byte-list mirrors (src/core/eval/structured.rs:593–621); empty bindings and NUL-bearing values are omitted when launching children (src/core/eval.rs:1911–1932). The plan9port path uses the byte 1 separator, while Rakitzis escapes both control bytes 1 and 2 (src/core/environment.rs:4–39).

A native singleton explicitly retains its type within the shell but takes a scalar shape on re-import. Observed:

```rc
x=(one)
type $x |> emit
$0 -c 'type $x |> emit'
```

Outputs are `'vector'` and `'string'`. An empty vector is absent from the child environment. This is predictable from the encoding, though surprising to anyone expecting child rcrs to preserve the native value model. Document the loss of shape and environment limits for script authors. Keep byte integrity for direct Unix argv as the higher priority.

New builtins such as `read`, `type`, `get`, `map`, `sort-by`, `count` and `merge` also take precedence over same-named external tools, including commands installed after the script was written. The current documented escape is to call an executable by pathname (docs/specs/data-operations.md:146–150; src/core/eval/structured.rs:863–895, 975–987). This behavior is consistent with rc function/builtin lookup, but the collision surface is larger. Publish the native builtin inventory and consider an explicit external-only invocation rule for portable scripts if finding full paths becomes burdensome.

### RC-10 · P2 · Clarify status representations and assignment

The dialect-specific status model is valuable. A failing stage followed by a successful stage in a byte pipe still causes the overall pipeline to fail. The shell converts process outcomes into a classic string for plan9port and an ordered list for Rakitzis (src/core/eval.rs:814–840). Observed `false | true; echo $status` prints `1|` in plan9port mode and `1 0` in Rakitzis mode. The numeric process exit code and the shell-visible status are different representations. [plan9port rc(1), commands and exit status](https://9fans.github.io/plan9port/man/man1/rc.html), [Rakitzis rc(1), Pipelines and Exit Status](https://manpages.debian.org/unstable/rc/rc.byron.1.en.html)

An ordinary assignment leaves the preceding command's status. Observed `false; x=ok && echo yes || echo no` prints `no` in classic and native plan9port. The visible `status` binding itself is writable, while boolean evaluation consults the separate numeric field, so `true; status=4 && echo yes` prints `yes`. Code: src/core/eval.rs:790–837, 886–894, 1302–1308; src/core/eval/structured.rs:636–678. Assess writable-`status` behavior against the pinned references before changing classic semantics. For native mode, document assignment's status rule and either make the status binding reflect evaluator state authoritatively or explicitly designate which operations change it. Add examples showing a function returning a pipeline status and tests for signal and failure ordering.

## Deliberate choices to preserve

- **Arguments remain data.** Single-apostrophe quoting, doubled apostrophes, literal expansions, and byte-oriented word handling preserve the distinction between an empty argument and no arguments. This is a major strength over shells that implicitly re-split values. Nested lists and dictionary keys are represented explicitly, and Unix argv projection rejects incompatible values before launch (src/core/eval.rs:1367–1447; src/core/eval/structured.rs:47–69; tests/structured_cli.rs:359–382).
- **Keep byte pipes and process substitutions.** Unix tools stay ordinary participants. A grouped data pipeline can emit JSON or another document into a byte pipeline. Grouping is required for mixed pipe kinds so readers know whether a stage is a byte-stream process or a sequential structured call (docs/specs/data-operations.md:107–138, 225–244; src/core/syntax.rs:1059–1095, 1529–1534).
- **Preserve the checked braced capture and explicit separators.** Rc's original braced capture already permits nested commands without quoting games; native rcrs improves it with explicit NUL handling and failure recovery. It still splits only at the requested capture boundary. A successful empty producer provides zero words and requires the caller to decide whether that's valid.
- **Use explicit data conversion.** Native shell words remain strings, including bare numeric spelling. Data readers produce actual typed scalars. The type predicates return values and `data test` bridges booleans into rc status. This avoids making filenames that resemble numbers or booleans change type in ordinary command context (docs/specs/structured-values.md:116–137; docs/specs/data-types.md:7–31). Native data documents additionally type bare literals, and their parser does not execute shell syntax (docs/specs/structured-values.md:162–178).
- **Keep host history explicit.** Compatibility should concern the declared Unix port and chosen dialect. Plan 9 namespaces and applications require their own runtime, and the project already identifies them as out of scope (docs/spec.md:45–48).

## Release work in priority order

1. **P0:** establish and record the pinned compatibility test gates described in RC-01.
2. **P1:** ensure that native function exports are executable in their intended recipient and settle the same-line conditional rule across parser entry points.
3. **P1:** review the data API as a whole for pipe-compatible argument order, the intended automatic serialization boundary, and predictable failure recovery. Freeze function result, list argument, callable scope and underscore-name rules in the public language reference.
4. **P2:** publish the environment and status conversion contracts, including shape loss at child execution, external command collisions, and tests covering the common shell idioms.
5. **P3:** subsequent extensions to scalar literals, lazy data sequences, broader querying, or additional rc dialects can be assessed after the core conventions settle.

The current test suite already contains strong focused tests for literal word boundaries, exact modes, native/compat grammar, checked substitutions, data results, and both dialects. The highest-value new assertions are across entry points and boundaries rather than more isolated language examples. Full upstream parity, release-host execution, and interactive parser behavior remain unknown from this review.
