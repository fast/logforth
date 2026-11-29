# Logforth Logfmt

`logforth-logfmt` is a standalone, `#![no_std]` (`alloc`-only), dependency-free [`logfmt`](https://brandur.org/logfmt) (`key=value`) encoder and decoder for Rust. It does not depend on `logforth-core` and can be used independently by any application, library, or log parser.

## Quick start

```shell
cargo add logforth-logfmt
```

```rust
use logforth_logfmt::DecodedValue;
use logforth_logfmt::Decoder;
use logforth_logfmt::Encoder;
use logforth_logfmt::Value;

let mut line = String::new();
let mut enc = Encoder::new(&mut line);
enc.encode_pair("level", "INFO").unwrap();
enc.encode_pair("port", 8080).unwrap();
enc.encode_pair("message", "server listening").unwrap();
enc.encode_pair("tenant", None::<&str>).unwrap();
enc.encode_flag("ready").unwrap();
assert_eq!(
    line,
    r#"level=INFO port=8080 message="server listening" tenant=null ready"#
);

let pairs: Vec<_> = Decoder::new(&line).collect::<Result<_, _>>().unwrap();
assert_eq!(pairs[0].0, "level");
assert_eq!(pairs[0].1.as_str(), "INFO");
assert!(pairs[3].1.is_null());
assert!(pairs[4].1.is_bare());

// Re-encode losslessly back into a byte or string buffer.
let mut roundtrip = Vec::new();
let mut reenc = Encoder::new(&mut roundtrip);
for (key, value) in &pairs {
    reenc.encode_decoded(key, value).unwrap();
}
assert_eq!(roundtrip, line.as_bytes());
```

## Background and references

`logfmt` does not have an IETF RFC; its specification is defined by a small lineage of operational conventions and reference implementations:

- **Heroku and Brandur Leach (2013)**: Documented and named in Brandur Leach's [*logfmt*](https://brandur.org/logfmt), capturing Heroku's router and operational logging style where dense single-line `key=value` records remain readable in terminal streams while avoiding ad-hoc regular expressions.
- **`kr/logfmt`**: Blake Mizerany and Keith Rarick's [`github.com/kr/logfmt`](https://github.com/kr/logfmt) established the foundational Go scanner and EBNF-style pair grammar (`key=value`, `key="quoted"`, `key=`, and bare `key`).
- **`go-logfmt/logfmt`**: [`github.com/go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt) refined `kr/logfmt` into a symmetric encoder and strict syntax-validating decoder used across Go-kit, Prometheus, Alertmanager, Cortex, Thanos, and Grafana Loki.
- **Observability consumers and sibling dialects**: [Grafana Loki's LogQL `| logfmt` parser](https://grafana.com/docs/loki/latest/query/log_queries/#logfmt) adopts `go-logfmt` lexical rules and extracts values as strings, whereas Go's standard library [`log/slog.TextHandler`](https://pkg.go.dev/log/slog#TextHandler) is `logfmt`-inspired rather than strictly compatible (for example, `slog.TextHandler` double-quotes keys containing spaces, which `go-logfmt` and strict Loki parsers reject as a syntax error).

`logforth-logfmt` targets wire compatibility with `go-logfmt/logfmt` while using Rust's type system to preserve lossless round-trips between `Encoder` and `Decoder`.

## Format specification

### Wire grammar

A `logfmt` line consists of space- or control-delimited pairs matching the following EBNF grammar:

```ebnf
line          = [ delimiter ], [ pair, { delimiter, pair } ], [ delimiter ] ;
delimiter     = ( %x00-20 )+ ;
pair          = key, "=", value
              | key, "="
              | key ;
key           = key_char+ ;                         (* UTF-8 scalar sequence excluding U+FFFD *)
key_char      = %x21 | %x23-3C | %x3E-FF ;          (* bytes > 0x20 except '"' (0x22) and '=' (0x3D) *)
value         = unquoted_val | quoted_val ;
unquoted_val  = key_char+ ;                         (* bytes > 0x20 except '"' and '=' *)
quoted_val    = '"', { quoted_char | escape }, '"' ;
quoted_char   = %x20-21 | %x23-5B | %x5D-10FFFF ;   (* UTF-8 scalar >= 0x20 except '"' and '\' *)
escape        = '\', ( '"' | '\' | '/' | "'" | 'b' | 'f' | 'n' | 'r' | 't'
                     | 'u', 4HEXDIG ) ;
```

In multi-line streams, records are delimited by `\n` (or `\r\n`). Because `Decoder` treats all ASCII bytes `<= 0x20` between pairs as delimiters, split multi-line inputs with `input.lines().map(Decoder::new)` when per-line record boundaries matter, and call `Encoder::end_record` when writing newline-delimited records into one buffer. Matching `kr/logfmt` and `go-logfmt`, `Decoder` also accepts a new key immediately following a closing `"` without intervening whitespace (such as `y="f\n"y=g`), whereas `Encoder` always separates adjacent pairs with a single space.

### Keys

- **No quoted keys**: `logfmt` keys are never quoted; encountering `"` inside or at the start of a key (`"k"=v` or `k"ey=v`) yields `DecodeErrorKind::UnexpectedQuote`, and a leading `=` with an empty key (`=v`) yields `DecodeErrorKind::UnexpectedEquals`.
- **Sanitization when encoding**: `Encoder` strips Unicode whitespace (`char::is_whitespace`), Unicode control characters (`char::is_control`, covering `U+0000..=U+001F` and `U+007F..=U+009F`), `'='`, `'"'`, and `U+FFFD` from keys, extending `go-logfmt`'s ASCII `<= 0x20` / `0x7F` / `U+FFFD` filter to Unicode whitespace and C1 controls (such as `U+0085` `NEL` and `U+3000` `IDEOGRAPHIC SPACE`) so emitted keys cannot break lines or visually spoof spaces. If nothing remains after stripping, `Encoder` returns `EncodeErrorKind::InvalidKey` without modifying the buffer.
- **Validation when decoding**: `Decoder` splits tokens on ASCII bytes `<= 0x20` and rejects keys containing `U+FFFD` with `DecodeErrorKind::InvalidKey` at the byte offset of the replacement character.

### Values, quoting, and escaping

- **Scalars**: Booleans (`true`, `false`), signed and unsigned integers (`i8`..=`i128`, `u8`..=`u128`, `isize`, `usize`, `NonZero*`), and IEEE 754 floats (`f32`, `f64`, preserving `f32`'s own shortest decimal representation) are formatted directly into the output buffer without quote scanning.
- **Strings and formatted values**: `Value::Str`, `Value::Char`, `Value::Arguments`, `Value::Display`, and `Value::Debug` are emitted unquoted unless the formatted text equals `"null"` or contains Unicode whitespace, Unicode control characters, `'='`, `'"'`, or `U+FFFD`. Unquoted backslashes (such as `path=C:\app\bin`) are written verbatim and only escaped when another character triggers quoting (`quoted="C:\\Program Files\\App"`).
- **Zero-allocation streaming `Display` / `Debug`**: `Encoder` formats `Arguments`, `Display`, and `Debug` values in a single pass directly into the caller's `Vec<u8>` or `String`, inserting quotes and doubling any prior backslashes in place if a later chunk introduces a special character, and rolling back the entire entry atomically if formatting returns `fmt::Error`.
- **Escape sequences**:
  - `Encoder` emits `\"`, `\\`, `\n`, `\r`, `\t`, `\ufffd` for `U+FFFD`, and lowercase `\u00XX` for all other Unicode control characters.
  - `Decoder` borrows unescaped values directly from the input slice (`Cow::Borrowed`) and allocates (`Cow::Owned`) only when a quoted value contains `\`. It accepts JSON RFC 8259 escapes (`\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`, and `\uXXXX` including UTF-16 surrogate pairs, replacing unpaired surrogates with `U+FFFD`) plus `\'` (accepted by `go-logfmt`).
  - Unescaped ASCII control bytes (`< 0x20`) inside `"..."` are rejected consistently with `DecodeErrorKind::UnescapedControlChar` whether or not backslashes appear elsewhere in the string (avoiding `go-logfmt`'s fast-path inconsistency where unescaped control bytes are accepted without `\` yet rejected when `\` is present).

### Null, empty strings, and bare flags across dialects

Different `logfmt` consumers interpret bare keys (`retry`), empty values (`k=`, `k=""`), and `null` tokens (`k=null`, `k="null"`) at different levels of fidelity. `DecodedValue` preserves the lexical distinction without extra allocation while offering `DecodedValue::as_str` and `DecodedValue::into_cow` for flat string consumers:

| Wire token | `Encoder` input                | `Decoder` `DecodedValue`    | `DecodedValue::as_str()` (`go-logfmt` / Loki) | `kr/logfmt` / Heroku convention |
| :--------- | :----------------------------- | :-------------------------- | :-------------------------------------------- | :------------------------------ |
| `k`        | `enc.encode_flag("k")`         | `DecodedValue::Bare`        | `""`                                          | Boolean `true` presence flag    |
| `k=`       | `enc.encode_pair("k", "")`     | `DecodedValue::Str("")`     | `""`                                          | Empty string `""`               |
| `k=""`     | Normalized to `k=`             | `DecodedValue::Str("")`     | `""`                                          | Empty string `""`               |
| `k=null`   | `Value::Null` / `None::<T>`    | `DecodedValue::Null`        | `"null"`                                      | Untyped string `"null"`         |
| `k="null"` | `enc.encode_pair("k", "null")` | `DecodedValue::Str("null")` | `"null"`                                      | Literal string `"null"`         |

Passing decoded pairs to `Encoder::encode_decoded` round-trips `Bare` (`k`), `Null` (`k=null`), `Str("")` (`k=`), and `Str("null")` (`k="null"`) without ambiguity; passing `value.as_str()` to `Encoder::encode_pair` normalizes `Bare` to `k=` in the style of `go-logfmt`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-logfmt)
- [`logforth-layout-logfmt`](https://docs.rs/logforth-layout-logfmt) (`LogfmtLayout` integration for `logforth-core`)

## License

Licensed under the Apache License, Version 2.0.
