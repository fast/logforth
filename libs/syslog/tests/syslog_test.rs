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

use std::io;
use std::net::UdpSocket;
use std::sync::mpsc;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use logforth_syslog::Facility;
use logforth_syslog::FormatErrorKind;
use logforth_syslog::Framing;
use logforth_syslog::ParseError;
use logforth_syslog::SdElement;
use logforth_syslog::SdParam;
use logforth_syslog::Severity;
use logforth_syslog::SyslogHeader;
use logforth_syslog::TcpTlsSender;
use logforth_syslog::UdpSender;
use logforth_syslog::UtcOffset;
use logforth_syslog::format_rfc3164;
use logforth_syslog::format_rfc5424;

const TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));

#[test]
fn standard_codes_names_and_priorities_round_trip() {
    let facilities = "kern user mail daemon auth syslog lpr news uucp cron authpriv ftp ntp audit alert clock local0 local1 local2 local3 local4 local5 local6 local7";
    let severities = "emerg alert crit err warning notice info debug";
    for (code, name) in (0u8..).zip(facilities.split_whitespace()) {
        let facility = Facility::from_code(code).unwrap();
        assert_eq!(facility.code(), code);
        assert_eq!(facility.to_string(), name);
        assert_eq!(name.to_uppercase().parse::<Facility>().unwrap(), facility);
        let header = SyslogHeader::empty().with_facility(facility);
        for (rank, name) in (0u8..).zip(severities.split_whitespace()) {
            let severity = Severity::from_code(rank).unwrap();
            assert_eq!(severity.code(), rank);
            assert_eq!(severity.to_string(), name);
            assert_eq!(name.to_uppercase().parse::<Severity>().unwrap(), severity);
            let pri = code * 8 + rank;
            assert_eq!(facility.priority(severity), pri);
            let mut buf = Vec::new();
            format_rfc5424(&mut buf, &header, severity, UNIX_EPOCH, None, &[], b"").unwrap();
            assert!(buf.starts_with(format!("<{pri}>1 ").as_bytes()));
        }
    }
    assert_eq!(Facility::from_code(24), None);
    assert_eq!(Severity::from_code(8), None);
    for (alias, expected) in [
        ("Kernel", Facility::Kern),
        ("Security", Facility::Auth),
        ("AUTH-PRIV", Facility::AuthPriv),
        ("LogAudit", Facility::LogAudit),
        ("LogAlert", Facility::LogAlert),
        ("Cron2", Facility::Clock),
    ] {
        assert_eq!(alias.parse::<Facility>().unwrap(), expected);
    }
    for (alias, expected) in [
        ("Emergency", Severity::Emergency),
        ("PANIC", Severity::Emergency),
        ("Critical", Severity::Critical),
        ("Error", Severity::Error),
        ("Warn", Severity::Warning),
        ("Informational", Severity::Informational),
    ] {
        assert_eq!(alias.parse::<Severity>().unwrap(), expected);
    }
    let _: ParseError = "unknown".parse::<Facility>().unwrap_err();
    let _: ParseError = "unknown".parse::<Severity>().unwrap_err();
}

#[test]
fn rfc3164_local_time_and_optional_header_fields() {
    let empty = SyslogHeader::empty();
    let app = empty.clone().with_app_name("app");
    let daemon = app.clone().with_proc_id("777");
    let long_tag = format!(":a[b]{}", "x".repeat(40));
    for (header, suffix) in [
        (daemon.clone().with_hostname("host"), "host app[777]: msg"),
        (daemon, "app[777]: msg"),
        (app, "app: msg"),
        (empty.clone().with_proc_id("777"), "[777]: msg"),
        (empty.clone(), "msg"),
        (
            empty.with_app_name(long_tag),
            "abxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx: msg",
        ),
    ] {
        for (seconds, offset, timestamp) in [
            (1_704_412_862, UtcOffset::UTC, "Jan  5 00:01:02"),
            (
                1_733_014_862,
                UtcOffset::from_seconds(-2 * 3600).unwrap(),
                "Nov 30 23:01:02",
            ),
        ] {
            let mut buf = Vec::new();
            format_rfc3164(
                &mut buf,
                &header,
                Severity::Notice,
                UNIX_EPOCH + Duration::from_secs(seconds),
                offset,
                b"msg",
            )
            .unwrap();
            assert_eq!(buf, format!("<13>{timestamp} {suffix}").as_bytes());
        }
    }
}

#[test]
fn rfc5424_filters_header_fields_and_escapes_structured_data() {
    let field = format!(" \né{}\x7f", "x".repeat(256));
    let header = SyslogHeader::empty()
        .with_hostname(&field)
        .with_app_name(&field)
        .with_proc_id(&field);
    let params = [SdParam::new("path", r#"a"\]b"#).unwrap()];
    let sd = [
        SdElement::new("origin", &[]).unwrap(),
        SdElement::new("meta", &[]).unwrap(),
        SdElement::new("timeQuality", &[]).unwrap(),
        SdElement::new("alarm", &[]).unwrap(),
        SdElement::new("ssign", &[]).unwrap(),
        SdElement::new("ssign-cert", &[]).unwrap(),
        SdElement::new("snmp", &[]).unwrap(),
        SdElement::new("PCNNode", &[]).unwrap(),
        SdElement::new("PCNTerm", &[]).unwrap(),
        SdElement::new("req@32473.1.2", &params).unwrap(),
    ];
    let mut buf = Vec::new();
    format_rfc5424(
        &mut buf,
        &header,
        Severity::Notice,
        UNIX_EPOCH + Duration::from_nanos(123_456_789),
        Some(&field),
        &sd,
        b"ok",
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(buf).unwrap(),
        format!(
            r#"<13>1 1970-01-01T00:00:00.123456Z {} {} {} {} [origin][meta][timeQuality][alarm][ssign][ssign-cert][snmp][PCNNode][PCNTerm][req@32473.1.2 path="a\"\\\]b"] ok"#,
            "x".repeat(255),
            "x".repeat(48),
            "x".repeat(128),
            "x".repeat(32)
        )
    );
}

#[test]
fn invalid_structured_data_and_timestamps_preserve_previous_output() {
    for id in ["event@1", "event@4294967294", "event@32473.0.4294967295"] {
        SdElement::new(id, &[]).unwrap();
    }
    for id in [
        "noat",
        "req@",
        "@123",
        "req@32473.",
        "a=b@123",
        "event@0",
        "event@4294967295",
        "event@4294967296",
        "event@32473.4294967296",
        "event@+123",
    ] {
        assert_eq!(
            SdElement::new(id, &[]).unwrap_err().kind(),
            FormatErrorKind::InvalidSdId
        );
    }
    for name in ["", "a b", "a=b", "a]", "a\"", "é", &"x".repeat(33)] {
        assert_eq!(
            SdParam::new(name, "").unwrap_err().kind(),
            FormatErrorKind::InvalidSdParamName
        );
    }
    let sd = SdElement::new("origin", &[]).unwrap();
    let mut buf = b"previous record".to_vec();
    let err = format_rfc5424(
        &mut buf,
        &SyslogHeader::empty(),
        Severity::Notice,
        UNIX_EPOCH,
        None,
        &[sd, sd],
        b"lost",
    )
    .unwrap_err();
    assert_eq!(err.kind(), FormatErrorKind::DuplicateSdId);
    assert_eq!(buf, b"previous record");

    let header = SyslogHeader::empty();
    for offset in [
        Duration::from_secs(62_167_219_201),
        Duration::new(62_167_219_200, 1_000),
    ] {
        let Some(time) = UNIX_EPOCH.checked_sub(offset) else {
            continue;
        };
        let err = format_rfc3164(
            &mut buf,
            &header,
            Severity::Notice,
            time,
            UtcOffset::UTC,
            b"lost",
        )
        .unwrap_err();
        assert_eq!(err.kind(), FormatErrorKind::TimestampOutOfRange);
        assert_eq!(buf, b"previous record");
        let err = format_rfc5424(
            &mut buf,
            &header,
            Severity::Notice,
            time,
            None,
            &[],
            b"lost",
        )
        .unwrap_err();
        assert_eq!(err.kind(), FormatErrorKind::TimestampOutOfRange);
        assert_eq!(buf, b"previous record");
    }
}

#[test]
fn utc_offset_bounds() {
    for seconds in [-86_399, 86_399] {
        assert_eq!(UtcOffset::from_seconds(seconds).unwrap().seconds(), seconds);
    }
    assert_eq!(UtcOffset::from_seconds(-86_400), None);
    assert_eq!(UtcOffset::from_seconds(86_400), None);
}

#[test]
fn civil_timestamp_boundaries() {
    let header = SyslogHeader::empty();
    let year_zero = UNIX_EPOCH.checked_sub(Duration::from_secs(62_167_219_200));
    let year_10000 = UNIX_EPOCH.checked_add(Duration::from_secs(253_402_300_800));
    let last = year_10000.and_then(|t| t.checked_sub(Duration::from_micros(1)));
    for (time, timestamp, local) in [
        (
            UNIX_EPOCH.checked_sub(Duration::from_micros(1)),
            "1969-12-31T23:59:59.999999Z",
            "Dec 31 23:59:59",
        ),
        (year_zero, "0000-01-01T00:00:00.000000Z", "Jan  1 00:00:00"),
        (
            UNIX_EPOCH.checked_add(Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00.000000Z",
            "Feb 29 00:00:00",
        ),
        (
            UNIX_EPOCH.checked_add(Duration::from_secs(1_709_164_800)),
            "2024-02-29T00:00:00.000000Z",
            "Feb 29 00:00:00",
        ),
        (last, "9999-12-31T23:59:59.999999Z", "Dec 31 23:59:59"),
    ] {
        let Some(time) = time else { continue };
        let mut buf = Vec::new();
        format_rfc5424(&mut buf, &header, Severity::Notice, time, None, &[], b"").unwrap();
        assert_eq!(buf, format!("<13>1 {timestamp} - - - - -").as_bytes());
        buf.clear();
        format_rfc3164(
            &mut buf,
            &header,
            Severity::Notice,
            time,
            UtcOffset::UTC,
            b"",
        )
        .unwrap();
        assert_eq!(buf, format!("<13>{local}").as_bytes());
    }

    let mut buf = b"previous record".to_vec();
    if let Some(year_10000) = year_10000 {
        let err = format_rfc5424(
            &mut buf,
            &header,
            Severity::Notice,
            year_10000,
            None,
            &[],
            b"",
        )
        .unwrap_err();
        assert_eq!(err.kind(), FormatErrorKind::TimestampOutOfRange);
        assert_eq!(buf, b"previous record");
    }
    for (time, seconds) in [(year_zero, -1), (last, 1)] {
        let Some(time) = time else { continue };
        let offset = UtcOffset::from_seconds(seconds).unwrap();
        let err =
            format_rfc3164(&mut buf, &header, Severity::Notice, time, offset, b"").unwrap_err();
        assert_eq!(err.kind(), FormatErrorKind::TimestampOutOfRange);
        assert_eq!(buf, b"previous record");
    }
}

#[test]
fn rfc5424_marks_only_unmarked_utf8_and_omits_absent_message() {
    for (message, suffix) in [
        (b"".as_slice(), b"".as_slice()),
        (b"ok", b" ok"),
        ("é".as_bytes(), " \u{feff}é".as_bytes()),
        (b"\xef\xbb\xbf", b" \xef\xbb\xbf"),
        (b"\xef\xbb\xbfok", b" \xef\xbb\xbfok"),
        ("\u{feff}é".as_bytes(), " \u{feff}é".as_bytes()),
        (b"\xff", b" \xff"),
    ] {
        let mut buf = Vec::new();
        format_rfc5424(
            &mut buf,
            &SyslogHeader::empty(),
            Severity::Notice,
            UNIX_EPOCH,
            None,
            &[],
            message,
        )
        .unwrap();
        assert_eq!(
            buf.strip_prefix(b"<13>1 1970-01-01T00:00:00.000000Z - - - - -"),
            Some(suffix)
        );
    }

    let mut buf = b"previous record".to_vec();
    let err = format_rfc5424(
        &mut buf,
        &SyslogHeader::empty(),
        Severity::Notice,
        UNIX_EPOCH,
        None,
        &[],
        b"\xef\xbb\xbf\xff",
    )
    .unwrap_err();
    assert_eq!(err.kind(), FormatErrorKind::InvalidMessage);
    assert_eq!(buf, b"previous record");
}

#[test]
fn udp_connect_uses_the_receivers_address_family() {
    for addr in ["127.0.0.1:0", "[::1]:0"] {
        let socket = match UdpSocket::bind(addr) {
            Err(err)
                if addr == "[::1]:0"
                    && matches!(
                        err.kind(),
                        io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
                    ) =>
            {
                continue;
            }
            result => result.unwrap(),
        };
        socket.set_read_timeout(TIMEOUT).unwrap();
        UdpSender::connect(socket.local_addr().unwrap())
            .unwrap()
            .send(b"event")
            .unwrap();
        let mut buf = [0; 32];
        let n = socket.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"event");
    }
}

struct CollectorWriter(mpsc::Sender<Vec<u8>>);

impl io::Write for CollectorWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .send(bytes.to_vec())
            .map_err(|_| io::ErrorKind::ConnectionReset)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0
            .send(Vec::new())
            .map_err(|_| io::ErrorKind::ConnectionReset.into())
    }
}

#[test]
fn stream_framing_preserves_only_non_delimiters() {
    for (framing, expected) in [
        (Framing::LineFeed, b"a  b\0c\n".as_slice()),
        (Framing::CarriageReturnLineFeed, b"a  b\0c\r\n"),
        (Framing::Nul, b"a\r\nb c\0"),
        (Framing::OctetCounting, b"6 a\r\nb\0c"),
    ] {
        let (tx, rx) = mpsc::channel();
        let mut sender = TcpTlsSender::from_stream(CollectorWriter(tx), framing);
        sender.send(b"a\r\nb\0c").unwrap();
        drop(sender);
        assert_eq!(rx.into_iter().flatten().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn lazy_tcp_senders_dial_only_for_the_first_valid_frame() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::net::TcpStream;

    use logforth_syslog::Sender;
    use logforth_syslog::TcpSender;

    for tls in [false, true] {
        let (tx, rx) = mpsc::channel::<std::net::SocketAddr>();
        let dial = move || TcpStream::connect(rx.try_recv().expect("unexpected dial"));
        let mut sender = if tls {
            Sender::from(TcpTlsSender::from_dialer(Framing::OctetCounting, dial))
        } else {
            Sender::from(TcpSender::from_dialer(Framing::OctetCounting, dial))
        };
        assert_eq!(
            sender.send(b"").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        tx.send(listener.local_addr().unwrap()).unwrap();
        sender.send(b"first").unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(TIMEOUT).unwrap();
        assert_eq!(
            sender.send(b"").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        sender.send(b"ok").unwrap();
        drop(sender);

        let mut frames = Vec::new();
        peer.read_to_end(&mut frames).unwrap();
        assert_eq!(frames, b"5 first2 ok");
    }
}

#[test]
fn tcp_tls_reconnects_on_next_send_after_write_or_flush_failure() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::net::TcpStream;

    struct Connection {
        tcp: TcpStream,
        fail_write: bool,
        fail_flush: bool,
    }

    impl io::Write for Connection {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail_write {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            self.tcp.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            self.tcp.flush()
        }
    }

    for (fail_write, explicit_flush) in [(true, false), (false, false), (false, true)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut first = true;
        let mut sender = TcpTlsSender::connect(listener.local_addr().unwrap(), move |tcp| {
            let first_connection = std::mem::take(&mut first);
            Ok(Connection {
                tcp,
                fail_write: first_connection && fail_write,
                fail_flush: first_connection && !fail_write,
            })
        })
        .unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(TIMEOUT).unwrap();
        let error = if explicit_flush {
            sender.flush()
        } else {
            sender.send(b"failed")
        }
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
        if !fail_write && !explicit_flush {
            let mut frame = [0; 8];
            peer.read_exact(&mut frame).unwrap();
            assert_eq!(&frame, b"6 failed");
        }
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        sender.flush().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        listener.set_nonblocking(false).unwrap();

        sender.send(b"next").unwrap();
        drop(sender);
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(TIMEOUT).unwrap();
        let mut frame = Vec::new();
        peer.read_to_end(&mut frame).unwrap();
        assert_eq!(frame, b"4 next");
    }
}

#[test]
fn tcp_reconnects_on_next_send_after_write_failure() {
    use std::io::Read;
    use std::net::TcpListener;

    use logforth_syslog::TcpSender;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut sender = TcpSender::connect(listener.local_addr().unwrap(), Framing::LineFeed).unwrap();
    let (peer, _) = listener.accept().unwrap();
    // Close with unread data to reset the first connection.
    sender.send(b"first").unwrap();
    peer.set_read_timeout(TIMEOUT).unwrap();
    assert_eq!(peer.peek(&mut [0]).unwrap(), 1);
    drop(peer);
    let started = std::time::Instant::now();
    while sender.send(b"discarded").is_ok() {
        std::thread::yield_now();
        assert!(started.elapsed() < Duration::from_secs(5));
    }
    sender.flush().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();
    sender = sender.with_framing(Framing::OctetCounting);
    assert_eq!(sender.framing(), Framing::OctetCounting);
    sender.send(b"next").unwrap();
    drop(sender);
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(TIMEOUT).unwrap();
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"4 next");
}

#[test]
fn tcp_custom_dialer_reconnects_to_a_new_address() {
    use std::io::Read;
    use std::net::Shutdown;
    use std::net::TcpListener;
    use std::net::TcpStream;

    use logforth_syslog::TcpSender;

    let first = TcpListener::bind("127.0.0.1:0").unwrap();
    let second = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut addrs = [first.local_addr().unwrap(), second.local_addr().unwrap()].into_iter();
    let (tx, rx) = mpsc::channel();
    let mut sender = TcpSender::connect_with(Framing::Nul, move || {
        let stream = TcpStream::connect(addrs.next().unwrap())?;
        tx.send(stream.try_clone()?).unwrap();
        Ok(stream)
    })
    .unwrap();
    let initial = rx.try_recv().unwrap();
    sender.send(b"first").unwrap();
    let (mut peer, _) = first.accept().unwrap();
    peer.set_read_timeout(TIMEOUT).unwrap();
    let mut frame = [0; 6];
    peer.read_exact(&mut frame).unwrap();
    assert_eq!(&frame, b"first\0");

    initial.shutdown(Shutdown::Write).unwrap();
    sender.send(b"lost").unwrap_err();
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    sender.send(b"again").unwrap();
    let (mut peer, _) = second.accept().unwrap();
    peer.set_read_timeout(TIMEOUT).unwrap();
    peer.read_exact(&mut frame).unwrap();
    assert_eq!(&frame, b"again\0");
}

#[test]
fn tls_custom_dialer_preserves_framing_on_reconnect() {
    let (first_tx, first_rx) = mpsc::channel();
    let (next_tx, next_rx) = mpsc::channel();
    let mut writers = [first_tx, next_tx].into_iter();
    let mut sender = TcpTlsSender::connect_with(Framing::CarriageReturnLineFeed, move || {
        Ok(CollectorWriter(writers.next().unwrap()))
    })
    .unwrap();
    sender.send(b"first").unwrap();
    assert_eq!(first_rx.try_recv().unwrap(), b"first\r\n");
    drop(first_rx);
    assert_eq!(
        sender.flush().unwrap_err().kind(),
        io::ErrorKind::ConnectionReset
    );
    sender.send(b"again").unwrap();
    assert_eq!(next_rx.try_recv().unwrap(), b"again\r\n");
}

#[test]
fn supplied_tls_stream_stays_disconnected_after_failure() {
    let (tx, rx) = mpsc::channel();
    drop(rx);
    let mut sender = TcpTlsSender::from_stream(CollectorWriter(tx), Framing::LineFeed);
    assert_eq!(
        sender.send(b"failed").unwrap_err().kind(),
        io::ErrorKind::ConnectionReset
    );
    assert_eq!(
        sender.send(b"next").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
}

#[cfg(unix)]
mod unix {
    use super::*;

    #[test]
    fn lazy_unix_sender_dials_only_for_the_first_valid_frame() {
        use std::io::Read;
        use std::os::unix::net::UnixStream;

        use logforth_syslog::UnixStreamSender;

        let (tx, rx) = mpsc::channel();
        let mut sender = UnixStreamSender::from_dialer(Framing::OctetCounting, move || {
            Ok(rx.try_recv().expect("unexpected dial"))
        });
        assert_eq!(
            sender.send(b"").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        let (stream, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(TIMEOUT).unwrap();
        tx.send(stream).unwrap();
        sender.send(b"first").unwrap();
        assert_eq!(
            sender.send(b"").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        sender.send(b"ok").unwrap();
        drop(sender);

        let mut frames = Vec::new();
        peer.read_to_end(&mut frames).unwrap();
        assert_eq!(frames, b"5 first2 ok");
    }

    #[test]
    fn supplied_unix_datagram_delivers_to_its_connected_peer() {
        use std::os::unix::net::UnixDatagram;

        use logforth_syslog::UnixDatagramSender;

        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("collector");
        let receiver = UnixDatagram::bind(&path).unwrap();
        receiver.set_read_timeout(TIMEOUT).unwrap();
        let socket = UnixDatagram::unbound().unwrap();
        socket.connect(&path).unwrap();
        let sender = UnixDatagramSender::from_socket(socket);
        assert!(sender.path().is_none());
        sender.send(b"event").unwrap();
        let mut buf = [0; 32];
        let n = receiver.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"event");
    }

    #[test]
    fn unix_custom_dialer_reconnects_to_a_new_path() {
        use std::io::Read;
        use std::os::unix::net::UnixListener;
        use std::os::unix::net::UnixStream;

        use logforth_syslog::UnixStreamSender;

        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let paths = [dir.path().join("first"), dir.path().join("second")];
        let first = UnixListener::bind(&paths[0]).unwrap();
        let second = UnixListener::bind(&paths[1]).unwrap();
        let mut paths = paths.into_iter();
        let (tx, rx) = mpsc::channel();
        let mut sender = UnixStreamSender::connect_with(Framing::Nul, move || {
            let stream = UnixStream::connect(paths.next().unwrap())?;
            tx.send(stream.try_clone()?).unwrap();
            Ok(stream)
        })
        .unwrap();

        let initial = rx.try_recv().unwrap();
        let (peer, _) = first.accept().unwrap();
        initial.shutdown(std::net::Shutdown::Write).unwrap();
        drop(peer);
        assert_eq!(
            sender.send(b"lost").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        second.set_nonblocking(true).unwrap();
        assert_eq!(
            second.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        second.set_nonblocking(false).unwrap();
        sender.send(b"again").unwrap();
        drop(rx);
        drop(sender);
        let (mut peer, _) = second.accept().unwrap();
        let mut frame = Vec::new();
        peer.read_to_end(&mut frame).unwrap();
        assert_eq!(frame, b"again\0");
    }

    #[test]
    fn supplied_unix_stream_stays_disconnected_after_failure() {
        use std::os::unix::net::UnixStream;

        use logforth_syslog::UnixStreamSender;

        let (stream, peer) = UnixStream::pair().unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        drop(peer);
        let mut sender = UnixStreamSender::from_stream(stream, Framing::LineFeed);
        assert_eq!(
            sender.send(b"failed").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(
            sender.send(b"next").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn unix_delivery_detects_socket_type_and_recovers_after_rebind() {
        use std::io::Read;
        use std::os::unix::net::UnixDatagram;
        use std::os::unix::net::UnixListener;

        use logforth_syslog::Sender;
        use logforth_syslog::UnixDatagramSender;

        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path().join("collector");
        let receiver = UnixDatagram::bind(&path).unwrap();
        receiver.set_read_timeout(TIMEOUT).unwrap();
        let sender = UnixDatagramSender::connect(&path).unwrap();
        assert_eq!(sender.path(), Some(path.as_path()));
        let mut datagram_sender = Sender::unix(&path).unwrap().with_framing(Framing::LineFeed);
        assert_eq!(datagram_sender.framing(), None);
        datagram_sender.send(b"first").unwrap();
        let mut buf = [0; 32];
        let n = receiver.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"first");
        std::fs::remove_file(&path).unwrap();
        let replacement = UnixDatagram::bind(&path).unwrap();
        drop(receiver);
        replacement.set_read_timeout(TIMEOUT).unwrap();
        sender.send(b"after restart").unwrap();
        let n = replacement.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"after restart");

        let path = dir.path().join("stream");
        let listener = UnixListener::bind(&path).unwrap();
        let mut stream_sender = Sender::unix(&path).unwrap();
        assert_eq!(stream_sender.framing(), Some(Framing::Nul));
        stream_sender.send(b"stream").unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(TIMEOUT).unwrap();
        drop(stream_sender);
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"stream\0");
    }

    #[test]
    fn concurrent_posix_writes_handle_short_and_long_messages() {
        use logforth_syslog::posix;
        use logforth_syslog::posix::LogOptions;

        let mut options = LogOptions::PID;
        options |= LogOptions::NDELAY;
        assert_eq!(options.bits(), libc::LOG_PID | libc::LOG_NDELAY);
        assert!(options.contains(LogOptions::PID | LogOptions::NDELAY));
        assert!(!options.contains(LogOptions::CONS));
        // Capture libc's stderr copy in a child so other tests keep their own stderr.
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        {
            const CHILD: &str = "LOGFORTH_SYSLOG_POSIX_TEST_CHILD";
            if std::env::var_os(CHILD).is_none() {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "unix::concurrent_posix_writes_handle_short_and_long_messages",
                        "--nocapture",
                    ])
                    .env(CHILD, "1")
                    .output()
                    .unwrap();
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(output.status.success(), "{stderr}");
                assert!(stderr.contains("byte msg"), "{stderr}");
                for size in [511, 512] {
                    assert!(
                        stderr.contains(&format!("size={size}{} end", "x".repeat(size - 12))),
                        "{stderr}"
                    );
                }
                return;
            }
            options |= LogOptions::PERROR;
        }
        posix::openlog(Some(c"syslog-test"), options, Facility::Daemon);
        posix::syslog(None, Severity::Notice, b"byte\0msg".as_slice());
        std::thread::scope(|scope| {
            for size in [511, 512] {
                scope.spawn(move || {
                    let body = format!("size={size}{}\0end", "x".repeat(size - 12));
                    posix::syslog(Some(Facility::Local0), Severity::Notice, &body);
                });
            }
        });
        posix::closelog();
    }
}
