# Logforth Logfmt

`logforth-logfmt` provides [`Encoder`](https://docs.rs/logforth-logfmt/0.2.0/logforth_logfmt/struct.Encoder.html) and [`Decoder`](https://docs.rs/logforth-logfmt/0.2.0/logforth_logfmt/struct.Decoder.html), a standalone, `#![no_std]` with `alloc`, dependency-free [`logfmt`](https://brandur.org/logfmt) `key=value` encoder and decoder for Rust.

This crate does not depend on `logforth-core` and can be used independently by any application, library, or log parser. Applications using Logforth pipelines should enable [`logforth-layout-logfmt`](https://crates.io/crates/logforth-layout-logfmt) (or the `layout-logfmt` feature on [`logforth`](https://crates.io/crates/logforth)).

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

`Encoder` writes UTF-8 bytes into a caller-supplied `Vec<u8>`; callers needing an owned `String` can call `String::from_utf8(buf)` without copying. Runnable producer and streaming-collector scenarios live in [`examples/`](examples).

## Format specification and behavior

A `logfmt` line consists of pairs separated by ASCII whitespace or control delimiters, except after a quoted value where `Decoder` accepts an adjacent pair without intervening whitespace:

```ebnf
line          = [ delimiter ], { quoted_pair, [ delimiter ] | unquoted_pair, delimiter }, [ pair ], [ delimiter ] ;
delimiter     = ( %x00-20 )+ ;
pair          = quoted_pair | unquoted_pair ;
quoted_pair   = key, "=", quoted_val ;
unquoted_pair = key, "=", unquoted_val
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

In multi-line streams, records are delimited by `\n` or `\r\n`. Because `Decoder` treats all ASCII bytes `<= 0x20` between pairs as delimiters, including trailing `\n` or `\r\n` from `BufRead::read_line`, split multi-line inputs line-by-line when per-line record boundaries matter. When writing newline-delimited records into one buffer, create a fresh `Encoder::new(&mut buf)` per record and append `b'\n'` between records. `Decoder` also accepts a new key immediately after a closing `"` without intervening whitespace, such as `msg="cache hit"id=42`, whereas `Encoder` always separates adjacent pairs with a single space.

- **Keys**: `logfmt` keys are never quoted; encountering `"` inside or at the start of a key yields `DecodeErrorKind::UnexpectedQuote`, and a leading `=` with an empty key yields `DecodeErrorKind::UnexpectedEquals`. `Encoder` strips Unicode whitespace via `char::is_whitespace`, Unicode control characters via `char::is_control` (`U+0000..=U+001F` and `U+007F..=U+009F`), `'='`, and `'"'` from keys, returning `EncodeErrorKind::InvalidKey` without modifying the buffer if nothing remains.
- **Encoding methods**: `Encoder::encode_str(key, value)` writes `&str` directly, `Encoder::encode(key, value)` formats any `core::fmt::Display` value and rolls back the entire entry on `fmt::Error`, and `Encoder::encode_null(key)` writes unquoted `key=null` to distinguish absent values from the literal string `key="null"`.
- **Quoting and escaping**: Unquoted backslashes, such as `path=C:\app\bin`, are written verbatim and escaped only when another character triggers quoting, such as `quoted="C:\\Program Files\\App"`. Inside quotes, `Encoder` emits `\"`, `\\`, `\n`, `\r`, `\t`, and lowercase `\u00XX` for other Unicode controls; `Decoder` borrows unescaped slices as `Cow::Borrowed` and unescapes JSON RFC 8259 escapes, including UTF-16 surrogate pairs, plus `\'`, rejecting unescaped ASCII control bytes below `0x20` with `DecodeErrorKind::UnescapedControlChar`.

Matching `go-logfmt`'s `Decoder` and Grafana Loki's `| logfmt --keep-empty` stage, `Decoder` yields flat `(key, Cow<str>)` pairs without distinguishing bare keys or unquoted `null` from strings; re-encoding decoded pairs via `Encoder::encode_str` therefore normalizes bare `k` to `k=` and unquoted `k=null` to `k="null"`:

| Wire token | `Encoder` call                | `Decoder` output | Notes                                                           |
| :--------- | :---------------------------- | :--------------- | :-------------------------------------------------------------- |
| `k=v`      | `enc.encode_str("k", "v")`    | `("k", "v")`     | Unquoted slice borrowed from input                              |
| `k="v v"`  | `enc.encode_str("k", "v v")`  | `("k", "v v")`   | Borrowed when unescaped; `Cow::Owned` when `\` escapes are used |
| `k=`       | `enc.encode_str("k", "")`     | `("k", "")`      | Empty unquoted value                                            |
| `k=""`     | Normalized to `k=`            | `("k", "")`      | Empty quoted value                                              |
| `k`        | *(accepted on input)*         | `("k", "")`      | Standalone bare key (`kr/logfmt` / Heroku style)                |
| `k=null`   | `enc.encode_null("k")`        | `("k", "null")`  | Unquoted `null` for absent values                               |
| `k="null"` | `enc.encode_str("k", "null")` | `("k", "null")`  | Quoted literal `"null"` string                                  |

## Background and references

`logfmt` does not have an IETF RFC; its specification is defined by operational conventions and reference implementations:

- **Heroku and Brandur Leach (2013)**: Documented and named in Brandur Leach's [*logfmt*](https://brandur.org/logfmt), capturing Heroku's router and operational logging style where dense single-line `key=value` records remain readable in terminal streams while avoiding ad-hoc regular expressions.
- **`kr/logfmt`**: Blake Mizerany and Keith Rarick's [`github.com/kr/logfmt`](https://github.com/kr/logfmt) established the foundational Go scanner and EBNF-style pair grammar (`key=value`, `key="quoted"`, `key=`, and bare `key`).
- **`go-logfmt/logfmt`**: [`github.com/go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt) refined `kr/logfmt` into a streaming `Encoder` and strict syntax-validating `Decoder` used across Go-kit, Prometheus, Alertmanager, Cortex, Thanos, and Grafana Loki.
- **Observability consumers and sibling dialects**: [Grafana Loki's LogQL `| logfmt` parser](https://grafana.com/docs/loki/latest/query/log_queries/#logfmt) adopts `go-logfmt` lexical rules and extracts all values as flat strings, whereas Go's standard library [`log/slog.TextHandler`](https://pkg.go.dev/log/slog#TextHandler) is `logfmt`-inspired rather than strictly compatible; for example, `slog.TextHandler` double-quotes keys containing spaces, which `go-logfmt` and strict Loki parsers reject as a syntax error.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-logfmt/0.2.0/logforth_logfmt/)
- [`logforth-layout-logfmt`](https://docs.rs/logforth-layout-logfmt/0.8.0/logforth_layout_logfmt/) (`LogfmtLayout` integration for `logforth-core`)

## License

Licensed under the Apache License, Version 2.0.
