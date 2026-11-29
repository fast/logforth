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

// Corpus cases are ported from https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/encode_test.go
// and https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/decode_test.go.

use std::borrow::Cow;

use logforth_logfmt::Decoder;
use logforth_logfmt::SyntaxErrorKind;
use logforth_logfmt::write_display_value;
use logforth_logfmt::write_key;
use logforth_logfmt::write_null;
use logforth_logfmt::write_value;

fn decode(line: &str) -> Vec<(&str, Cow<'_, str>)> {
    Decoder::new(line)
        .collect::<Result<_, _>>()
        .unwrap_or_else(|err| panic!("{line:?}: {err}"))
}

fn encode_pair(key: &str, value: Option<&str>) -> String {
    let mut buf = Vec::new();
    write_key(&mut buf, key).unwrap();
    match value {
        Some(value) => write_value(&mut buf, value),
        None => write_null(&mut buf),
    }
    String::from_utf8(buf).unwrap()
}

#[test]
fn logfmt_decoder_matches_go_logfmt_corpus() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("", &[]),
        ("  \t ", &[]),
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
        // `null` is not special when decoding: callers interpret it.
        (r#"a=null b="null""#, &[("a", "null"), ("b", "null")]),
        (r"path=C:\app\bin", &[("path", r"C:\app\bin")]),
        (r#"raw="a	b""#, &[("raw", "a\tb")]),
        (
            r#"esc="\"\\\/\'\b\f\n\r\t\u00e9\ud83d\ude00""#,
            &[("esc", "\"\\/'\u{8}\u{c}\n\r\té😀")],
        ),
        // Unpaired surrogates decode to U+FFFD without consuming the following escape.
        (
            r#"lone="\ud800x" bad_pair="\ud800\u0041" low="\udc00""#,
            &[
                ("lone", "\u{FFFD}x"),
                ("bad_pair", "\u{FFFD}A"),
                ("low", "\u{FFFD}"),
            ],
        ),
    ];

    for (line, want) in cases {
        let got = decode(line);
        let want: Vec<_> = want.iter().map(|&(k, v)| (k, Cow::from(v))).collect();
        assert_eq!(got, want, "{line:?}");
    }
}

#[test]
fn logfmt_decoder_borrows_values_without_escapes() {
    let pairs = decode(r#"plain=v quoted="a b" escaped="a\nb""#);
    assert!(matches!(pairs[0].1, Cow::Borrowed("v")));
    assert!(matches!(pairs[1].1, Cow::Borrowed("a b")));
    assert!(matches!(&pairs[2].1, Cow::Owned(v) if v == "a\nb"));
}

#[test]
fn logfmt_decoder_reports_go_logfmt_syntax_errors() {
    let cases = [
        ("=bar", SyntaxErrorKind::UnexpectedEquals, 0),
        (r#""k"=bar"#, SyntaxErrorKind::UnexpectedQuote, 0),
        (r#"k"ey=bar"#, SyntaxErrorKind::UnexpectedQuote, 1),
        (r#"k=b"ar"#, SyntaxErrorKind::UnexpectedQuote, 3),
        ("k=b =ar", SyntaxErrorKind::UnexpectedEquals, 4),
        ("a==", SyntaxErrorKind::UnexpectedEquals, 2),
        ("k=b=ar", SyntaxErrorKind::UnexpectedEquals, 3),
        (r#"a="1"#, SyntaxErrorKind::UnterminatedQuotedValue, 4),
        (r#"a="1\"#, SyntaxErrorKind::UnterminatedQuotedValue, 5),
        (r#"a="\t1"#, SyntaxErrorKind::UnterminatedQuotedValue, 6),
        (r#"a="\u1""#, SyntaxErrorKind::InvalidQuotedValue, 7),
        (r#"a="\x""#, SyntaxErrorKind::InvalidQuotedValue, 6),
        ("a=\"\\n\x01\"", SyntaxErrorKind::InvalidQuotedValue, 7),
        ("a\u{FFFD}=bar", SyntaxErrorKind::InvalidKey, 4),
    ];

    for (line, kind, offset) in cases {
        let err = Decoder::new(line)
            .find_map(Result::err)
            .unwrap_or_else(|| panic!("{line:?}: expected a syntax error"));
        assert_eq!((err.kind(), err.offset()), (kind, offset), "{line:?}");
    }

    // Pairs before the error are yielded, and decoding stops after it.
    let mut pairs = Decoder::new("a=1 k=b=ar c=2");
    assert_eq!(pairs.next().unwrap().unwrap(), ("a", Cow::from("1")));
    assert!(pairs.next().unwrap().is_err());
    assert!(pairs.next().is_none());
}

#[test]
fn logfmt_encoder_matches_go_logfmt_corpus() {
    let cases = [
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
        ("k\u{7f}", Some("v"), "k=v"),
        (" k =\"\n", Some("v"), "k=v"),
    ];

    for (key, value, want) in cases {
        assert_eq!(encode_pair(key, value), want, "{key:?} = {value:?}");

        // The single-pass `Display` path must produce the same bytes as the `&str` path.
        if let Some(value) = value {
            let mut buf = b"prefix ".to_vec();
            write_display_value(&mut buf, value);
            let mut expected = b"prefix ".to_vec();
            write_value(&mut expected, value);
            assert_eq!(buf, expected, "{value:?}");
        }
    }

    for key in ["", " ", "\u{7f}", "=\"\t"] {
        let mut buf = b"prefix".to_vec();
        assert!(write_key(&mut buf, key).is_err(), "{key:?}");
        assert_eq!(buf, b"prefix", "{key:?}");
    }
}

#[test]
fn logfmt_round_trips_encoded_values() {
    let values = [
        "plain",
        "",
        "null",
        "two words",
        "a=b",
        r#"say "hi""#,
        r"C:\Program Files\App",
        "tab\tnewline\ncarriage\rnul\u{0}esc\u{1b}del\u{7f}nel\u{85}",
        "请求 成功 😀",
        "can't",
    ];

    let mut buf = Vec::new();
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            buf.push(b' ');
        }
        write_key(&mut buf, &format!("k{i}")).unwrap();
        write_value(&mut buf, value);
    }
    let line = String::from_utf8(buf).unwrap();

    let decoded = decode(&line);
    assert_eq!(decoded.len(), values.len(), "{line}");
    for (i, ((key, got), want)) in decoded.iter().zip(values).enumerate() {
        assert_eq!(*key, format!("k{i}"));
        assert_eq!(got, want, "{line}");
    }

    // Decoding then re-encoding normalizes quoting (`decode_test.go:TestDecoder_decode_encode`).
    let mut reencoded = Vec::new();
    for (i, (key, value)) in decode(r#"a=1 b="bar" ƒ=2h3s r="esc\t" d x=sf   "#)
        .iter()
        .enumerate()
    {
        if i > 0 {
            reencoded.push(b' ');
        }
        write_key(&mut reencoded, key).unwrap();
        write_value(&mut reencoded, value);
    }
    assert_eq!(
        String::from_utf8(reencoded).unwrap(),
        r#"a=1 b=bar ƒ=2h3s r="esc\t" d= x=sf"#,
    );
}
