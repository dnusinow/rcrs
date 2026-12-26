# Migrate scripts and profiles to the native language

Use this guide for rcrs source written before the native grammar revision.
Classic rc scripts continue to select their dialect with `--rc-compat`.

| Existing source | Native replacement |
| --- | --- |
| A parenthesized list used as one structured object | Use `{{a, b}}` for one collection. Keep `(a b)` for ordinary argument slots. |
| `{{host localhost ports (80 443)}}` | `{{host: localhost, ports: {{80, 443}}}}` |
| Empty dictionary `{{}}` | `{{:}}`. The spelling `{{}}` now means an empty structured list. |
| `words{CALL}` or flatten-splice `$_name` | `**{CALL}` or `**{$name}` for recursive word projection. Use `*{$name}` to unpack one level. `$_name` now reads the variable `_name`. |
| A parenthesized data path such as `get (server port) $cfg` | `:get {{server, port}} $cfg` or `$cfg(server)(port)` for a literal chained subscript. |
| A data call written after an assignment operator | `cfg={:read json settings.json}` binds a successful result in the current evaluator. |
| `data read`, `data parse`, or a bare native library operation | Use `:read`, `:parse`, and `:NAME`. An explicit `import rcrs NAME` creates a bare live alias. |
| `emit json $cfg` or `emit rcrs $cfg` | `:to json $cfg` or `:to rcrs $cfg`. Use `:encode FORMAT VALUE` for a returned string. |
| A call to a closure variable by bare name | Invoke it as `$callback ARG`. Use `:ref NAME` to obtain a named reference or `fn NAME=VALUE` to install a dynamically scoped named definition. |
| Value-first collection calls | Use `:get PATH VALUE`, `:update PATH CALLABLE VALUE`, `:select-keys KEYS DICT`, and `:conj ITEM VECTOR`. The incoming `|>` value is the last argument. |
| Double-backquote capture ``` ``SEP{cmd} ``` | Wrap a single-backquote capture in a scoped block: ``ifs=SEP { x=`{cmd} }`` (e.g., `ifs=$nl { ... }`, `ifs=$nul { ... }`, `ifs='' { ... }`). Classic `--rc-compat` retains ``` ``SEP{cmd} ```. |

Native `else` can follow a braced conditional on the same logical line.
A separate `if not` can follow an `if` in either native dialect.

## Transfer data through Unix pipes

A structured result at a stdout byte pipe or stdout redirection supplies
command arguments. The first recursively projected word selects a command.
Use explicit serialization for values originating in files, stdin, or other
external input.

```rc
files=('one file' 'two files')
cfg={{server: {{ports: {{80, 443}}}}, files: {{$files}}}}
ports=$cfg(server)(ports)
printf '%s\n' *{$ports}
printf '%s\n' **{:get files $cfg}

printf '%s' '{"port":443}' | :read json - |> :get port |> :to json
port={printf '%s' '{"port":443}' | :read json -}
:to json $port | cat
```

Expected output

```text
80
443
one file
two files
443
{"port":443}
```

`|>` binds more tightly than `|`. When a data segment feeds a stdout pipe,
its last stage writes to the pipe. Earlier stages keep the caller's stdout
unless redirected. In both native dialects, the final byte-pipeline stage
runs in the current evaluator.

## Functions, aliases, and export

```rc
label=before
callback=lam{ printf '%s\n' $label }
label=after
fn announce=$callback
saved={:ref announce}
$callback
$saved

namespace app {
    cfg={{port: 443}}
    fn settings { yield $cfg }
}
import app cfg settings
app:cfg={{port: 8443}}
settings |> :to json
export cfg
$0 -c ':to json $''app:cfg'''
export -n cfg
```

Expected output

```text
before
after
{"port":8443}
{"port":8443}
```

The lambda captures `before`. The converted named definition reads `after`
when called. Qualified assignments update what an imported alias sees.
Use `export NAME` to pass a serializable structured variable to new native
children. A fork inherits evaluator-local values. New native shell processes
inherit named definitions, and `--clean` skips their callable imports.

## Convert a copied profile

Run these commands from a POSIX shell with paths to the original and the
trial copy. Use an isolated absolute `XDG_CONFIG_HOME` for the trial.

```sh
trial=$(mktemp -d)
mkdir -p "$trial/rcrs"
umask 077
rcrs --migrate-profile "$HOME/.config/rcrs/rc" > "$trial/rcrs/rc"
# Update executable source in the trial copy using the table above.
rcrs --check "$trial/rcrs/rc"
XDG_CONFIG_HOME="$trial" rcrs -i
```

The migration command reads the preferences declaration as passive data,
writes it in version 2 form, and preserves surrounding executable source.
Inspect the copied profile before starting the trial. For versionless
preferences that parse differently under both grammars, add the appropriate
version marker to a copy before running the migration.

Convert standalone legacy documents with
`:read rcrs-v1 old.rcrsdata |> :to rcrs > new.rcrsdata`. The writer emits
the `# rcrs-data-format: 2` header. `:to --pretty rcrs` writes the same
value with indentation.
