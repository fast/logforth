// Copyright 2024 FastLabs Developers
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

// Corpus cases cover `go-logfmt/logfmt` (`encode_test.go` and `decode_test.go`), streaming
// multi-chunk `Display` / `Debug` transitions, `Vec<u8>` vs `String` parity, and lossless
// `DecodedValue` round-trips.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroI32;
use std::num::NonZeroU64;

use logforth_logfmt::DecodeErrorKind;
use logforth_logfmt::DecodedValue;
use logforth_logfmt::Decoder;
use logforth_logfmt::EncodeErrorKind;
use logforth_logfmt::Encoder;
use logforth_logfmt::Value;

fn encode_one(key: &str, value: Value<'_>) -> (String, Vec<u8>) {
    let mut s = String::new();
    Encoder::new(&mut s).encode_pair(key, value).unwrap();

    let mut b = Vec::new();
    Encoder::new(&mut b).encode_pair(key, value).unwrap();
    assert_eq!(s.as_bytes(), b.as_slice(), "String/Vec<u8> mismatch");
    (s, b)
}

struct ChunkedDisplay<'a>(&'a [&'a str]);

impl fmt::Display for ChunkedDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0 {
            f.write_str(chunk)?;
        }
        Ok(())
    }
}

struct FailingDisplay;

impl fmt::Display for FailingDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("partial\\prefix ")?;
        Err(fmt::Error)
    }
}

#[test]
fn encoder_matches_go_logfmt_corpus_across_vec_and_string_buffers() {
    let str_cases = [
        ("k", Some("v"), "k=v"),
        ("k", None, "k=null"),
        (r"\", Some("v"), r"\=v"),
        ("k", Some(""), "k="),
        ("k", Some("null"), r#"k="null""#),
        ("k", Some("<nil>"), "k=<nil>"),
        ("k", Some("v v"), r#"k="v v""#),
        ("k", Some(" "), r#"k=" ""#),
        ("k", Some(r#"""#), r#"k="\"""#),
        ("k", Some("="), r#"k="=""#),
        ("k", Some(r"\"), r"k=\"),
        ("k", Some(r"=\"), r#"k="=\\""#),
        ("k", Some(r#"\""#), r#"k="\\\"""#),
        ("k", Some("\u{7f}"), r#"k="\u007f""#),
        ("k", Some("\u{0}\n"), r#"k="\u0000\n""#),
        ("k", Some("\u{fffd}"), r#"k="\ufffd""#),
        ("k", Some("\u{fffd}\u{0}"), r#"k="\ufffd\u0000""#),
        ("k\u{7f}", Some("v"), "k=v"),
        ("k\u{fffd}", Some("v"), "k=v"),
        (" k =\"\n\u{3000}", Some("v"), "k=v"),
    ];

    for (key, value, want) in str_cases {
        let val = match value {
            Some(s) => Value::Str(s),
            None => Value::Null,
        };
        let (got, _) = encode_one(key, val);
        assert_eq!(got, want, "{key:?} = {value:?}");

        if let Some(s) = value {
            let (disp, _) = encode_one(key, Value::display(&s));
            assert_eq!(disp, want, "Display parity for {s:?}");
        }
    }
}

#[test]
fn encoder_formats_scalars_preserves_f32_precision_and_handles_multi_chunk_display() {
    let mut line = String::from("head|");
    {
        let mut enc = Encoder::new(&mut line);
        enc.encode_pair("b", true).unwrap();
        enc.encode_pair("i", -42i16).unwrap();
        enc.encode_pair("u", 99u32).unwrap();
        enc.encode_pair("nz_i", NonZeroI32::new(-7).unwrap())
            .unwrap();
        enc.encode_pair("nz_u", NonZeroU64::new(7).unwrap())
            .unwrap();
        enc.encode_pair("f32_val", 0.1_f32).unwrap();
        enc.encode_pair("f64_val", 1.025_f64).unwrap();
        enc.encode_pair("ch", ' ').unwrap();
        enc.encode_pair("opt_some", Some("ok")).unwrap();
        enc.encode_pair("opt_none", None::<&str>).unwrap();
        enc.encode_pair("dbg", Value::debug(&vec!["a", "b c"]))
            .unwrap();
        enc.encode_flag(" bare\tflag ").unwrap();
        assert_eq!(
            enc.buffer(),
            r#"head|b=true i=-42 u=99 nz_i=-7 nz_u=7 f32_val=0.1 f64_val=1.025 ch=" " opt_some=ok opt_none=null dbg="[\"a\", \"b c\"]" bareflag"#
        );
        enc.end_record();
        enc.encode_pair("next", 1).unwrap();
        enc.reset();
        enc.encode_pair("|tail", 2).unwrap();
    }
    assert_eq!(
        line,
        "head|b=true i=-42 u=99 nz_i=-7 nz_u=7 f32_val=0.1 f64_val=1.025 ch=\" \" opt_some=ok opt_none=null dbg=\"[\\\"a\\\", \\\"b c\\\"]\" bareflag\nnext=1|tail=2"
    );

    // Multi-chunk `Display` edge cases: split `"null"`, <=8 backslashes before space, and >8
    // backslashes before quote/control char across both `String` and `Vec<u8>`.
    let many_bs_prefix = r"\a\b\c\d\e\f\g\h\i\j";
    let chunk_cases: &[(&[&str], &str)] = &[
        (&["nu", "ll"], r#"k="null""#),
        (&["null", "ify"], "k=nullify"),
        (
            &[r"C:\Program", " Files", r"\App"],
            r#"k="C:\\Program Files\\App""#,
        ),
        (
            &[many_bs_prefix, " tail\"\n"],
            r#"k="\\a\\b\\c\\d\\e\\f\\g\\h\\i\\j tail\"\n""#,
        ),
    ];
    for &(chunks, want) in chunk_cases {
        let disp = ChunkedDisplay(chunks);
        let (got_s, got_b) = encode_one("k", Value::display(&disp));
        assert_eq!(got_s, want, "chunks={chunks:?}");
        assert_eq!(got_b, want.as_bytes());
    }
}

#[test]
fn encoder_rolls_back_atomically_on_invalid_keys_and_format_errors() {
    for bad_key in [
        "",
        "   ",
        "===\"\"=",
        "\n\t\0\x7f",
        "\u{3000}\u{00a0}",
        "\u{fffd}",
    ] {
        let mut buf = b"keep".to_vec();
        let mut enc = Encoder::new(&mut buf);
        let err = enc.encode_pair(bad_key, "v").unwrap_err();
        assert_eq!(err.kind(), EncodeErrorKind::InvalidKey);
        assert_eq!(
            enc.encode_flag(bad_key).unwrap_err().kind(),
            EncodeErrorKind::InvalidKey
        );
        assert_eq!(enc.buffer(), b"keep");

        // Ensure `need_sep` remained `false`: the next valid pair has no leading space.
        enc.encode_pair("ok", 1).unwrap();
        assert_eq!(buf, b"keepok=1");
    }

    // Failing `Display` rolls back ` key=` and leading space.
    let mut s = String::new();
    let mut enc = Encoder::new(&mut s);
    enc.encode_pair("first", 1).unwrap();
    let fmt_err = enc
        .encode_pair("second", Value::display(&FailingDisplay))
        .unwrap_err();
    assert_eq!(fmt_err.kind(), EncodeErrorKind::Format);
    assert_eq!(enc.buffer(), "first=1");
    enc.encode_pair("third", 3).unwrap();
    assert_eq!(enc.buffer(), "first=1 third=3");

    // `encode_pairs` rolls back all pairs written in that batch if a later key fails.
    let batch_err = enc
        .encode_pairs([("fourth", "4"), (" = ", "bad"), ("fifth", "5")])
        .unwrap_err();
    assert_eq!(batch_err.kind(), EncodeErrorKind::InvalidKey);
    assert_eq!(enc.buffer(), "first=1 third=3");
    enc.encode_pair("after", "ok").unwrap();
    assert_eq!(s, "first=1 third=3 after=ok");
}

#[test]
fn decoder_matches_go_logfmt_corpus_and_preserves_zero_copy_and_value_kinds() {
    let flat_cases: &[(&str, &[(&str, &str)])] = &[
        ("", &[]),
        ("  \t\r\n ", &[]),
        ("x= ", &[("x", "")]),
        ("y=", &[("y", "")]),
        ("y", &[("y", "")]),
        (r#"y="""#, &[("y", "")]),
        ("y=f", &[("y", "f")]),
        (r#"y="\tf""#, &[("y", "\tf")]),
        (
            r#"a=1 b="bar" ƒ=2h3s r="esc\t" d x=sf   "#,
            &[
                ("a", "1"),
                ("b", "bar"),
                ("ƒ", "2h3s"),
                ("r", "esc\t"),
                ("d", ""),
                ("x", "sf"),
            ],
        ),
        ("\x1e y=g", &[("y", "g")]),
        ("y= d y=g", &[("y", ""), ("d", ""), ("y", "g")]),
        (r#"y="f\n"y=g"#, &[("y", "f\n"), ("y", "g")]),
        (r#"a=null b="null""#, &[("a", "null"), ("b", "null")]),
        (r"path=C:\app\bin", &[("path", r"C:\app\bin")]),
        (
            r#"esc="\"\\\/\'\b\f\n\r\t\u00e9\ud83d\ude00""#,
            &[("esc", "\"\\/'\u{8}\u{c}\n\r\té😀")],
        ),
        (
            r#"lone="\ud800x" bad_pair="\ud800\u0041" low="\udc00""#,
            &[
                ("lone", "\u{fffd}x"),
                ("bad_pair", "\u{fffd}A"),
                ("low", "\u{fffd}"),
            ],
        ),
    ];

    for &(line, want) in flat_cases {
        let got: Vec<(&str, Cow<'_, str>)> = Decoder::new(line)
            .map(|res| res.map(|(k, v)| (k, v.into_cow())))
            .collect::<Result<_, _>>()
            .unwrap_or_else(|err| panic!("{line:?}: {err}"));
        let want: Vec<_> = want.iter().map(|&(k, v)| (k, Cow::Borrowed(v))).collect();
        assert_eq!(got, want, "{line:?}");
    }

    // Verify `Bare` vs `Str("")`, `Null` vs `Str("null")`, zero-copy `Cow::Borrowed`, and
    // `BTreeMap` collection.
    let map: BTreeMap<&str, DecodedValue<'_>> = Decoder::new(
        r#"bare empty_unq= empty_q="" null_unq=null null_q="null" sp="a b" esc="a\nb""#,
    )
    .collect::<Result<_, _>>()
    .unwrap();
    assert_eq!(map["bare"], DecodedValue::Bare);
    assert_eq!(map["empty_unq"], DecodedValue::Str(Cow::Borrowed("")));
    assert_eq!(map["empty_q"], DecodedValue::Str(Cow::Borrowed("")));
    assert_eq!(map["null_unq"], DecodedValue::Null);
    assert_eq!(map["null_q"], DecodedValue::Str(Cow::Borrowed("null")));
    assert!(matches!(map["sp"], DecodedValue::Str(Cow::Borrowed("a b"))));
    assert!(matches!(
        &map["esc"],
        DecodedValue::Str(Cow::Owned(s)) if s == "a\nb"
    ));
}

#[test]
fn decoder_reports_exact_syntax_error_kinds_offsets_and_fuses() {
    let cases = [
        ("=bar", DecodeErrorKind::UnexpectedEquals, 0),
        (r#""k"=bar"#, DecodeErrorKind::UnexpectedQuote, 0),
        (r#"k"ey=bar"#, DecodeErrorKind::UnexpectedQuote, 1),
        (r#"k=b"ar"#, DecodeErrorKind::UnexpectedQuote, 3),
        ("k=b =ar", DecodeErrorKind::UnexpectedEquals, 4),
        ("a==", DecodeErrorKind::UnexpectedEquals, 2),
        ("k=b=ar", DecodeErrorKind::UnexpectedEquals, 3),
        (r#"a="1"#, DecodeErrorKind::UnterminatedQuote, 4),
        (r#"a="1\"#, DecodeErrorKind::UnterminatedQuote, 5),
        (r#"a="\t1"#, DecodeErrorKind::UnterminatedQuote, 6),
        (r#"a="\u12"#, DecodeErrorKind::UnterminatedQuote, 7),
        (r#"a="\u1""#, DecodeErrorKind::InvalidEscape, 3),
        ("a=\"\\u1😀\"", DecodeErrorKind::InvalidEscape, 3),
        (r#"a="\x""#, DecodeErrorKind::InvalidEscape, 3),
        // Unescaped control bytes (< 0x20) inside quotes are rejected consistently both with and
        // without backslashes.
        ("a=\"a\tb\"", DecodeErrorKind::UnescapedControlChar, 4),
        ("a=\"\\n\x01\"", DecodeErrorKind::UnescapedControlChar, 5),
        (
            "a=\"line1\nline2\"",
            DecodeErrorKind::UnescapedControlChar,
            8,
        ),
        ("a\u{fffd}=bar", DecodeErrorKind::InvalidKey, 1),
        ("a\u{fffd}\"b=bar", DecodeErrorKind::InvalidKey, 1),
    ];

    for (line, kind, offset) in cases {
        let err = Decoder::new(line)
            .find_map(Result::err)
            .unwrap_or_else(|| panic!("{line:?}: expected a syntax error"));
        assert_eq!((err.kind(), err.offset()), (kind, offset), "{line:?}");
    }

    let mut dec = Decoder::new("a=1 k=b=ar c=2");
    assert_eq!(dec.remainder(), "a=1 k=b=ar c=2");
    assert_eq!(
        dec.next().unwrap().unwrap(),
        ("a", DecodedValue::Str(Cow::Borrowed("1")))
    );
    assert_eq!(dec.remainder(), " k=b=ar c=2");
    assert_eq!(
        dec.next().unwrap().unwrap_err().kind(),
        DecodeErrorKind::UnexpectedEquals
    );
    assert_eq!(dec.remainder(), "");
    assert!(dec.next().is_none());
    assert!(dec.next().is_none());
}

#[test]
fn codec_round_trips_losslessly_and_supports_go_logfmt_normalization() {
    let mut original = String::new();
    {
        let mut enc = Encoder::new(&mut original);
        enc.encode_pair("plain", "value").unwrap();
        enc.encode_pair("empty", "").unwrap();
        enc.encode_pair("absent", Value::Null).unwrap();
        enc.encode_pair("literal_null", "null").unwrap();
        enc.encode_flag("standalone").unwrap();
        enc.encode_pair("spaces", "two words").unwrap();
        enc.encode_pair("eq", "a=b").unwrap();
        enc.encode_pair("quotes", r#"say "hi""#).unwrap();
        enc.encode_pair("win_path", r"C:\Program Files\App")
            .unwrap();
        enc.encode_pair(
            "controls",
            "tab\tnewline\ncarriage\rnul\u{0}esc\u{1b}del\u{7f}nel\u{85}repl\u{fffd}",
        )
        .unwrap();
        enc.encode_pair("unicode", "请求 成功 😀").unwrap();
    }

    let decoded: Vec<_> = Decoder::new(&original).collect::<Result<_, _>>().unwrap();
    let mut reencoded = String::new();
    {
        let mut enc = Encoder::new(&mut reencoded);
        for (key, value) in &decoded {
            enc.encode_decoded(key, value).unwrap();
        }
    }
    assert_eq!(reencoded, original);

    // `go-logfmt` `TestDecoder_decode_encode`: re-encoding via `as_str()` normalizes unnecessary
    // quotes (`b="bar"` -> `b=bar`) and bare flags (`d` -> `d=`).
    let mut normalized = String::new();
    {
        let mut enc = Encoder::new(&mut normalized);
        for pair in Decoder::new(r#"a=1 b="bar" ƒ=2h3s r="esc\t" d x=sf   "#) {
            let (key, value) = pair.unwrap();
            enc.encode_pair(key, value.as_str()).unwrap();
        }
    }
    assert_eq!(normalized, r#"a=1 b=bar ƒ=2h3s r="esc\t" d= x=sf"#);
}
