# Logforth Logfmt

`logforth-logfmt` is a standalone, dependency-free [`logfmt`](https://brandur.org/logfmt) (`key=value`) encoder and decoder following the conventions of [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt). It does not depend on `logforth-core` and can be used by any Rust project that reads or writes `logfmt` lines.

## Quick start

```shell
cargo add logforth-logfmt
```

```rust
use logforth_logfmt::Decoder;
use logforth_logfmt::write_key;
use logforth_logfmt::write_value;

let mut buf = Vec::new();
write_key(&mut buf, "msg").unwrap();
write_value(&mut buf, "hello world");
assert_eq!(buf, br#"msg="hello world""#);

for pair in Decoder::new(r#"level=info msg="hello world" retry"#) {
    let (key, value) = pair.unwrap();
    println!("{key} => {value:?}");
}
```

## Encoding

- `write_key` strips whitespace, control characters, `'='`, and `'"'` from keys and returns an error if nothing remains.
- `write_value` and `write_display_value` quote values containing whitespace, control characters, `'='`, or `'"'` with `\"`, `\\`, `\n`, `\r`, `\t`, and `\u00XX` escapes, and quote the literal string `"null"` so it stays distinct from `write_null`.
- All writers append to a caller-supplied `Vec<u8>`; only `write_display_value` allocates, and only when a formatted value needs escaping. Callers write the separator between pairs.

## Decoding

`Decoder` iterates over the `(key, value)` pairs of a single line. Values borrow from the input unless a quoted value contains escape sequences. As in `go-logfmt`, `key`, `key=`, and `key=""` all decode to an empty value, and syntax errors report the byte offset where decoding failed.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-logfmt)

## License

Licensed under the Apache License, Version 2.0.
