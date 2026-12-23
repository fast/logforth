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
fn encoder_separates_fields_and_records_in_an_existing_buffer() {
    let mut buf = b"head|".to_vec();
    let mut enc = Encoder::new(&mut buf);
    enc.encode("n", 0.1_f32).unwrap();
    enc.encode_null("tenant").unwrap();
    buf.push(b'\n');
    let mut enc = Encoder::new(&mut buf);
    enc.encode_str("next", "field").unwrap();
    enc.encode("tail", 2).unwrap();
    assert_eq!(&buf, b"head|n=0.1 tenant=null\nnext=field tail=2");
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
    assert_eq!(&buf, b"prefix|first=1 second=1");
}

#[test]
fn string_and_display_fields_produce_the_same_departure_record() {
    let mut direct = Vec::new();
    let mut formatted = Vec::new();
    let mut strings = Encoder::new(&mut direct);
    let mut display = Encoder::new(&mut formatted);
    for (key, value) in [
        ("车 次", r"北\7"),
        ("platform", ""),
        ("alias", "null"),
        ("route", r"北\7=南\3"),
        ("zone", "A\"2"),
        ("stop", "Oak\u{202f}Hill"),
        ("board", "\u{fffd}"),
        ("note", "hold\r\n\t5"),
    ] {
        strings.encode_str(key, value).unwrap();
        display.encode(key, value).unwrap();
    }
    strings.encode_null("delay").unwrap();
    display.encode_null("delay").unwrap();
    assert_eq!(direct, formatted);
    assert_eq!(
        String::from_utf8(direct).unwrap(),
        concat!(
            r#"车次=北\7 platform= alias="null" route="北\\7=南\\3" zone="A\"2" "#,
            "stop=\"Oak\u{202f}Hill\" board=\u{fffd} ",
            r#"note="hold\r\n\t5" delay=null"#,
        )
    );
}

#[test]
fn encoder_strips_controls_from_keys_but_preserves_them_in_values() {
    for control in ('\0'..='\x1f').chain('\x7f'..='\u{9f}') {
        let key = format!("=\"车{control}厢\u{2002}");
        let value = format!("L{control}R");
        let mut buf = Vec::new();
        Encoder::new(&mut buf).encode_str(&key, &value).unwrap();
        let line = String::from_utf8(buf).unwrap();
        if !matches!(control, '\n' | '\r' | '\t') {
            assert_eq!(line, format!(r#"车厢="L\u{:04x}R""#, u32::from(control)));
        }
        let (key, decoded) = Decoder::new(&line).next().unwrap().unwrap();
        assert_eq!((key, decoded.as_ref()), ("车厢", value.as_str()));
    }
}

#[test]
fn decoder_borrows_adjacent_and_delimited_fields_in_order() {
    let station = "北\\7\u{202f}B";
    for sep in '\0'..=' ' {
        let line = format!(
            r#"{sep}站="Oak Hill"站={station}{sep}{sep}via{sep}car= delay=null alias="null"seat=""{sep}"#
        );
        let mut fields = Decoder::new(&line);
        for expected in [
            ("站", "Oak Hill"),
            ("站", station),
            ("via", ""),
            ("car", ""),
            ("delay", "null"),
            ("alias", "null"),
            ("seat", ""),
        ] {
            let (key, Cow::Borrowed(value)) = fields.next().unwrap().unwrap() else {
                panic!("unescaped field allocated in {line:?}");
            };
            assert_eq!((key, value), expected, "{line:?}");
        }
        assert!(fields.next().is_none());
    }
}

#[test]
fn decoder_unescapes_text_without_consuming_units_after_unpaired_surrogates() {
    let line = r#"board="\"\/\\\'\b\f\n\r\t港\u53f0\udB40\uD83d\uDE8B\udc10\ud801\u0042!""#;
    let (_, Cow::Owned(value)) = Decoder::new(line).next().unwrap().unwrap() else {
        panic!("escaped text must be owned");
    };
    assert_eq!(
        value,
        "\"/\\'\x08\x0c\n\r\t港台\u{fffd}🚋\u{fffd}\u{fffd}B!"
    );
}

#[test]
fn decoder_reports_the_first_bad_byte_and_stops() {
    let check = |before: &str, rest: &str, kind| {
        let header = "班次=夜 ";
        let line = format!("{header}{before}{rest}");
        let mut fields = Decoder::new(&line);
        assert_eq!(fields.next().unwrap().unwrap().0, "班次");
        let err = fields.next().unwrap().unwrap_err();
        assert_eq!(
            (err.kind(), err.offset()),
            (kind, header.len() + before.len()),
            "{line:?}"
        );
        assert!(fields.next().is_none());
    };
    for before in ["", "站", "站=南"] {
        check(before, "\" via=1", DecodeErrorKind::UnexpectedQuote);
    }
    for before in ["", "站=", "站=南"] {
        check(before, "=2 via=1", DecodeErrorKind::UnexpectedEquals);
    }
    for escape in [r"\q", r"\u1Z03", r"\uA2", r"\u港5"] {
        check(
            "站=\"南",
            &format!("{escape}\" via=1"),
            DecodeErrorKind::InvalidEscape,
        );
    }
    check("站=\"南", r"\u7G", DecodeErrorKind::InvalidEscape);
    for end in ["", "\\", r"\t", r"\u", r"\u7", r"\u7b", r"\u7b3"] {
        check(
            &format!("站=\"南{end}"),
            "",
            DecodeErrorKind::UnterminatedQuote,
        );
    }
    for control in '\0'..='\x1f' {
        for before in ["站=\"南", "站=\"南\\t"] {
            check(
                before,
                &format!("{control}\" via=1"),
                DecodeErrorKind::UnescapedControlChar,
            );
        }
    }
}
