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

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use logforth_logfmt::DecodeErrorKind;
use logforth_logfmt::Decoder;
use logforth_logfmt::EncodeErrorKind;
use logforth_logfmt::Encoder;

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
fn encoder_matches_go_logfmt_corpus_for_strings_and_display() {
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
        ("k", Some("\u{fffd}"), "k=�"),
        ("k", Some("\u{fffd}\u{0}"), r#"k="�\u0000""#),
        ("k\u{7f}", Some("v"), "k=v"),
        ("k\u{fffd}", Some("v"), "k�=v"),
        (" k =\"\n\u{3000}", Some("v"), "k=v"),
    ];

    for (key, value, want) in str_cases {
        let mut buf = Vec::new();
        let mut enc = Encoder::new(&mut buf);
        match value {
            Some(s) => enc.encode_str(key, s).unwrap(),
            None => enc.encode_null(key).unwrap(),
        }
        assert_eq!(buf, want.as_bytes(), "{key:?} = {value:?}");

        if let Some(s) = value {
            buf.clear();
            Encoder::new(&mut buf).encode(key, s).unwrap();
            assert_eq!(buf, want.as_bytes(), "Display parity for {s:?}");
        }
    }
}

#[test]
fn encoder_separates_fields_and_records_in_an_existing_buffer() {
    let mut buf = b"head|".to_vec();
    let mut enc = Encoder::new(&mut buf);
    enc.encode("n", 0.1_f32).unwrap();
    enc.encode_null("tenant").unwrap();
    enc.end_record();
    enc.encode_str("next", "field").unwrap();
    enc.reset();
    enc.encode("tail", 2).unwrap();
    assert_eq!(enc.buffer(), b"head|n=0.1 tenant=null\nnext=fieldtail=2");
}

#[test]
fn encoder_quotes_the_complete_display_value() {
    let cases: &[(&[&str], &str)] = &[
        (&["nu", "ll"], r#"k="null""#),
        (&["null", "ify"], "k=nullify"),
        (
            &[r"C:\Program", " Files", r"\App"],
            r#"k="C:\\Program Files\\App""#,
        ),
    ];
    for &(chunks, want) in cases {
        let mut buf = Vec::new();
        Encoder::new(&mut buf)
            .encode("k", ChunkedDisplay(chunks))
            .unwrap();
        assert_eq!(buf, want.as_bytes());
    }
}

#[test]
fn encoder_rolls_back_atomically_on_invalid_keys_and_format_errors() {
    let mut buf = b"prefix|".to_vec();
    let mut enc = Encoder::new(&mut buf);
    for key in ["first", "second"] {
        for bad_key in ["", " \t", "===\"\"=", "\n\t\0\x7f", "\u{3000}\u{00a0}"] {
            assert_eq!(
                enc.encode_str(bad_key, "v").unwrap_err().kind(),
                EncodeErrorKind::InvalidKey
            );
            assert_eq!(
                enc.encode(bad_key, FailingDisplay).unwrap_err().kind(),
                EncodeErrorKind::InvalidKey
            );
            assert_eq!(
                enc.encode_null(bad_key).unwrap_err().kind(),
                EncodeErrorKind::InvalidKey
            );
        }
        assert_eq!(
            enc.encode("bad", FailingDisplay).unwrap_err().kind(),
            EncodeErrorKind::Format
        );
        enc.encode(key, 1).unwrap();
    }
    assert_eq!(enc.buffer(), b"prefix|first=1 second=1");
}

#[test]
fn decoder_matches_go_logfmt_corpus_and_preserves_zero_copy() {
    let flat_cases: &[(&str, &[(&str, &str)])] = &[
        ("", &[]),
        ("  \t\r\n ", &[]),
        ("x= ", &[("x", "")]),
        ("y=", &[("y", "")]),
        ("y", &[("y", "")]),
        (r#"y="""#, &[("y", "")]),
        ("�=�", &[("�", "�")]),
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
            .collect::<Result<_, _>>()
            .unwrap_or_else(|err| panic!("{line:?}: {err}"));
        let want: Vec<_> = want.iter().map(|&(k, v)| (k, Cow::Borrowed(v))).collect();
        assert_eq!(got, want, "{line:?}");
    }

    let map: BTreeMap<&str, Cow<'_, str>> = Decoder::new(
        r#"bare empty_unq= empty_q="" null_unq=null null_q="null" sp="a b" esc="a\nb""#,
    )
    .collect::<Result<_, _>>()
    .unwrap();
    for key in ["bare", "empty_unq", "empty_q"] {
        assert!(matches!(map[key], Cow::Borrowed("")));
    }
    for key in ["null_unq", "null_q"] {
        assert!(matches!(map[key], Cow::Borrowed("null")));
    }
    assert!(matches!(map["sp"], Cow::Borrowed("a b")));
    assert!(matches!(&map["esc"], Cow::Owned(s) if s == "a\nb"));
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
        ("a\u{fffd}\"b=bar", DecodeErrorKind::UnexpectedQuote, 4),
    ];

    for (line, kind, offset) in cases {
        let err = Decoder::new(line)
            .find_map(Result::err)
            .unwrap_or_else(|| panic!("{line:?}: expected a syntax error"));
        assert_eq!((err.kind(), err.offset()), (kind, offset), "{line:?}");
    }

    let mut dec = Decoder::new("a=1 k=b=ar c=2");
    assert_eq!(dec.remainder(), "a=1 k=b=ar c=2");
    assert_eq!(dec.next().unwrap().unwrap(), ("a", Cow::Borrowed("1")));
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
fn codec_normalizes_go_logfmt_records() {
    let mut buf = Vec::new();
    let mut enc = Encoder::new(&mut buf);
    for pair in Decoder::new(r#"a=1 b="bar" ƒ=2h3s r="esc\t" d x=sf n=null   "#) {
        let (key, value) = pair.unwrap();
        enc.encode_str(key, &value).unwrap();
    }
    assert_eq!(
        buf,
        r#"a=1 b=bar ƒ=2h3s r="esc\t" d= x=sf n="null""#.as_bytes()
    );
}
