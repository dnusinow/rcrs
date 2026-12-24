# Type inspection and conversion

This spec covers predicates and conversions for the
[structured value model](structured-values.md) and the
[data operations API](data-operations.md). Schema validation is deferred.

Types belong to values. A name can be rebound to a value of any type. Ordinary
rc words enter data operations as strings, preserving their original bytes.
For example, `:type 443` returns `string`, while `:parse json 443 |> :type`
returns `number`. Text parsing and serialization require UTF-8.
Use the native library spelling `:NAME` or import a bare name with
`import rcrs NAME`.

## Inspection

`:type VALUE` returns one of `null`, `boolean`, `string`, `number`, `vector`,
`dictionary`, `datetime`, or `function`. The existing `null?`, `boolean?`,
`string?`, `number?`, `vector?`, `dict?`, and `function?` test those types.

| New operation | Returns true for |
| --- | --- |
| `:datetime? VALUE` | Any date/time value, including a local date or local time. |
| `:finite? VALUE` | A finite number. |
| `:integer? VALUE` | A finite number with an exact integral value. |

`443`, `443.0`, and `4.43e2` are all integral. `443.01` is fractional.
`number?` includes non-finite numbers. `finite?` and `integer?` return false
for them. Predicates return false for values of unrelated types and report an
error for invalid arguments or arity. The `vector` type label denotes a
list written with double braces in shell expressions. Test a boolean result
with `~ *_{PREDICATE VALUE} true` for rc match status.

## Scalar conversion

Each operation takes one value and returns one value. String conversions
consume the entire input. Whitespace and case remain significant. Errors name
the operation and the expected type or text form. A failed conversion produces no value.

| Operation | Accepted input and result |
| --- | --- |
| `:to-number VALUE` | A number passes through. A string must match the finite JSON number grammar and becomes an exact number. |
| `:to-integer VALUE` | Accepts the same inputs as `to-number` and requires a finite integral result. Returns that exact number with its spelling preserved. |
| `:to-boolean VALUE` | A boolean passes through. The exact strings `true` and `false` become their corresponding booleans. |
| `:to-string VALUE` | A string passes through. Uses the stored spelling for finite numbers and date/time values, `true` or `false` for booleans, `null` for null, and `nan`, `inf`, or `-inf` for non-finite numbers. |
| `:to-datetime VALUE` | A date/time value passes through. A string must match one TOML date/time literal. Preserves the kind and any supplied offset. |

`to-integer` rejects fractional values and does no rounding. `to-number`
rejects text such as `0443`, `+443`, ` 443`, `443/tcp`, and `NaN`.
`to-boolean` rejects `TRUE`, `yes`, `1`, and the empty string.
`to-datetime` accepts TOML offset date-time, local date-time, local date, and
local time. It validates the date and time and adds no timezone to local values.
Scalar conversions reject collections and functions. Use `encode` to serialize
a collection to a structured string, `:to FORMAT` to write a document to stdout,
or `*_{...}` to project a result into rc arguments.

```rc
:to-integer '443' |> :to json
:to-boolean 'false' |> :to json
:to-datetime '2026-12-01T09:30:00-05:00' |> :type
```

## Types in input documents

`read` and `parse` use the source format's type rules. In JSON, `443`
decodes as an exact number and `"443"` decodes as a string. Decimal and
exponent notation also decode as exact numbers. To change the representation
before decoding, rewrite the JSON with a tool such as `jq`. To convert an
individual value after decoding, call an explicit scalar conversion.

## Future querying

Scripts can use explicit paths and loops for known data shapes, or hand
recursive queries and rewrites to external tools. XPath-style queries
that return matches for a shell loop are a possible future extension.

## Acceptance

- Inspect every runtime type. Check integral values with zero, negative
  numbers, exact large integers, exponent notation, fractional numbers, and
  non-finite values. Test ordinary words, missing operands, and projected boolean match
  status handling in both rc dialects.
- Check conversions with valid inputs, rejected text and types, and malformed
  dates or offsets. Verify that numeric conversion preserves precision and
  that `to-string` returns one structured string.
- Verify that JSON numbers decode exactly and quoted numeric text stays a
  string, for both `read` and `parse`.
