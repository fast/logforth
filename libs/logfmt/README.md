# Logforth Logfmt

`logforth-logfmt` is a standalone, `#![no_std]` (`alloc`-only), dependency-free [`logfmt`](https://brandur.org/logfmt) (`key=value`) encoder and decoder for Rust. It does not depend on `logforth-core` and can be used independently by any application, library, or log parser.

## Quick start

```shell
cargo add logforth-logfmt
```

```rust
use std::borrow::Cow;

use logforth_logfmt::Decoder;
use logforth_logfmt::Encoder;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut buf = Vec::new();
    let mut enc = Encoder::new(&mut buf);
    enc.encode_str("level", "INFO")?;
    enc.encode("port", 8080)?;
    enc.encode_str("message", "server listening")?;
    enc.encode_null("tenant")?;

    let line = String::from_utf8(buf)?;
    assert_eq!(
        line,
        r#"level=INFO port=8080 message="server listening" tenant=null"#
    );

    let pairs: Vec<_> = Decoder::new(&line).collect::<Result<_, _>>()?;
    assert_eq!(
        pairs,
        [
            ("level", Cow::Borrowed("INFO")),
            ("port", Cow::Borrowed("8080")),
            ("message", Cow::Borrowed("server listening")),
            ("tenant", Cow::Borrowed("null")),
        ]
    );
    Ok(())
}
```

`Encoder` writes UTF-8 bytes into a caller-supplied `Vec<u8>` (matching `go-logfmt`'s byte-oriented `Encoder` and avoiding copies for I/O sinks); callers needing an owned `String` can call `String::from_utf8(buf)` without copying. Runnable producer and streaming-collector scenarios live in [`examples/`](examples).

## Background and references

`logfmt` does not have an IETF RFC; its specification is defined by operational conventions and reference implementations:

- **Heroku and Brandur Leach (2013)**: Documented and named in Brandur Leach's [*logfmt*](https://brandur.org/logfmt), capturing Heroku's router and operational logging style where dense single-line `key=value` records remain readable in terminal streams while avoiding ad-hoc regular expressions.
- **`kr/logfmt`**: Blake Mizerany and Keith Rarick's [`github.com/kr/logfmt`](https://github.com/kr/logfmt) established the foundational Go scanner and EBNF-style pair grammar (`key=value`, `key="quoted"`, `key=`, and bare `key`).
- **`go-logfmt/logfmt`**: [`github.com/go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt) refined `kr/logfmt` into a streaming `Encoder` and strict syntax-validating `Decoder` used across Go-kit, Prometheus, Alertmanager, Cortex, Thanos, and Grafana Loki.
- **Observability consumers and sibling dialects**: [Grafana Loki's LogQL `| logfmt` parser](https://grafana.com/docs/loki/latest/query/log_queries/#logfmt) adopts `go-logfmt` lexical rules and extracts all values as flat strings, whereas Go's standard library [`log/slog.TextHandler`](https://pkg.go.dev/log/slog#TextHandler) is `logfmt`-inspired rather than strictly compatible (for example, `slog.TextHandler` double-quotes keys containing spaces, which `go-logfmt` and strict Loki parsers reject as a syntax error).

## Format specification

### Wire grammar

A `logfmt` line consists of space- or control-delimited pairs matching the following EBNF grammar:

```ebnf
line          = [ delimiter ], [ pair, { delimiter, pair } ], [ delimiter ] ;
delimiter     = ( %x00-20 )+ ;
pair          = key, "=", value
              | key, "="
              | key ;
key           = key_char+ ;
key_char      = %x21 | %x23-3C | %x3E-10FFFF ;      (* UTF-8 scalar > 0x20 except '"' and '=' *)
value         = unquoted_val | quoted_val ;
unquoted_val  = key_char+ ;                         (* UTF-8 scalar > 0x20 except '"' and '=' *)
quoted_val    = '"', { quoted_char | escape }, '"' ;
quoted_char   = %x20-21 | %x23-5B | %x5D-10FFFF ;   (* UTF-8 scalar >= 0x20 except '"' and '\' *)
escape        = '\', ( '"' | '\' | '/' | "'" | 'b' | 'f' | 'n' | 'r' | 't'
                     | 'u', 4HEXDIG ) ;
```

In multi-line streams, records are delimited by `\n` (or `\r\n`). Because `Decoder` treats all ASCII bytes `<= 0x20` between pairs as delimiters (including trailing `\n` or `\r\n` from `BufRead::read_line`), split multi-line inputs line-by-line when per-line record boundaries matter, and create a fresh `Encoder::new(&mut buf)` per record (appending `b'\n'` to `buf` between records) when writing newline-delimited records into one buffer. Matching `kr/logfmt` and `go-logfmt`, `Decoder` also accepts a new key immediately following a closing `"` without intervening whitespace (such as `y="f\n"y=g`), whereas `Encoder` always separates adjacent pairs with a single space.

### Keys

- **No quoted keys**: `logfmt` keys are never quoted; encountering `"` inside or at the start of a key (`"k"=v` or `k"ey=v`) yields `DecodeErrorKind::UnexpectedQuote`, and a leading `=` with an empty key (`=v`) yields `DecodeErrorKind::UnexpectedEquals`.
- **Sanitization when encoding**: `Encoder` strips Unicode whitespace (`char::is_whitespace`), Unicode control characters (`char::is_control`, covering `U+0000..=U+001F` and `U+007F..=U+009F`), `'='`, and `'"'` from keys, extending `go-logfmt`'s ASCII `<= 0x20` / `0x7F` filter to Unicode whitespace and C1 controls (such as `U+0085` `NEL` and `U+3000` `IDEOGRAPHIC SPACE`) so emitted keys cannot break lines or visually spoof spaces. If nothing remains after stripping, `Encoder` returns `EncodeErrorKind::InvalidKey` without modifying the buffer.
- **UTF-8 and `U+FFFD`**: `go-logfmt` rejects or escapes `U+FFFD` (`utf8.RuneError`) because Go `string` and `[]byte` values may contain arbitrary ill-formed UTF-8 bytes. Because Rust `&str` inputs are guaranteed valid UTF-8 at the type level, `logforth-logfmt` treats valid `U+FFFD` characters (such as `String::from_utf8_lossy` output) like any other printable Unicode scalar in both keys and values.

### Values, quoting, and escaping

- **`Encoder` methods**:
  - `Encoder::encode_str(key, value)` encodes a `&str` directly without temporary allocations, quoting and escaping when `value == "null"` or `value` contains Unicode whitespace, Unicode control characters, `'='`, or `'"'`.
  - `Encoder::encode(key, value)` formats any `core::fmt::Display` value (numbers, booleans, `format_args!`, `IpAddr`, custom types) into the buffer and applies the same quoting and escaping rules, rolling back the entire entry if `Display::fmt` returns `fmt::Error`.
  - `Encoder::encode_null(key)` writes unquoted `key=null` so human readers can distinguish absent values from the literal string `key="null"`.
- **Backslashes and escapes**:
  - Unquoted backslashes (such as `path=C:\app\bin`) are written verbatim and only escaped when another character triggers quoting (`quoted="C:\\Program Files\\App"`).
  - Inside quotes, `Encoder` emits `\"`, `\\`, `\n`, `\r`, `\t`, and lowercase `\u00XX` for all other Unicode control characters.
  - `Decoder` borrows unescaped values directly from the input slice (`Cow::Borrowed`) and allocates (`Cow::Owned`) only when a quoted value contains `\`. It unescapes JSON RFC 8259 sequences (`\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`, and `\uXXXX` including UTF-16 surrogate pairs, replacing unpaired surrogates with `U+FFFD`) plus `\'` (accepted by `go-logfmt`).
  - Unescaped ASCII control bytes (`< 0x20`) inside `"..."` are rejected consistently with `DecodeErrorKind::UnescapedControlChar` whether or not backslashes appear elsewhere in the string (avoiding `go-logfmt`'s fast-path inconsistency where unescaped control bytes are accepted without `\` yet rejected when `\` is present).

### Empty values, bare keys, and `null`

Matching `go-logfmt`'s `Decoder` (and Grafana Loki's `| logfmt --keep-empty` stage), `Decoder` yields flat `(key, Cow<str>)` pairs without distinguishing wire-level bare keys or unquoted `null` from strings (re-encoding decoded pairs via `Encoder::encode_str` therefore normalizes bare `k` to `k=` and unquoted `k=null` to `k="null"`):

| Wire token | `Encoder` call                    | `Decoder` output       | Notes                                                            |
| :--------- | :-------------------------------- | :--------------------- | :--------------------------------------------------------------- |
| `k=v`      | `enc.encode_str("k", "v")`        | `("k", "v")`           | Unquoted slice borrowed from input                               |
| `k="v v"`  | `enc.encode_str("k", "v v")`      | `("k", "v v")`         | Borrowed when unescaped; `Cow::Owned` when `\` escapes are used  |
| `k=`       | `enc.encode_str("k", "")`         | `("k", "")`            | Empty unquoted value                                             |
| `k=""`     | Normalized to `k=`                | `("k", "")`            | Empty quoted value                                               |
| `k`        | *(accepted on input)*             | `("k", "")`            | Standalone bare key (`kr/logfmt` / Heroku style)                 |
| `k=null`   | `enc.encode_null("k")`            | `("k", "null")`        | Unquoted `null` for absent values                                |
| `k="null"` | `enc.encode_str("k", "null")`     | `("k", "null")`        | Quoted literal `"null"` string                                   |

## Documentation

- [Rust API documentation](https://docs.rs/logforth-logfmt/0.1.0/logforth_logfmt/)
- [`logforth-layout-logfmt`](https://docs.rs/logforth-layout-logfmt/0.5.0/logforth_layout_logfmt/) (`LogfmtLayout` integration for `logforth-core`)

## License

Licensed under the Apache License, Version 2.0.
