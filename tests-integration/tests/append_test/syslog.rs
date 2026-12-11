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
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::net::TcpListener;
use std::net::UdpSocket;
use std::sync::mpsc;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use logforth::Logger;
use logforth::LoggerBuilder;
use logforth::append::Append;
use logforth::append::syslog::Facility;
use logforth::append::syslog::Framing;
use logforth::append::syslog::SocketSyslog;
use logforth::append::syslog::SocketSyslogBuilder;
use logforth::append::syslog::SyslogContext;
use logforth::append::syslog::SyslogFormat;
use logforth::append::syslog::jiff::tz::TimeZone;
use logforth::diagnostic::Diagnostic;
use logforth::diagnostic::StaticDiagnostic;
use logforth::error::Error;
use logforth::layout::Layout;
use logforth::layout::json::JsonLayout;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;

const TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));

fn billing_context() -> SyslogContext {
    SyslogContext::empty()
        .with_facility(Facility::Local0)
        .with_hostname("node-1")
        .with_app_name("billing")
        .with_proc_id("777")
}

fn recv_udp(socket: &UdpSocket) -> String {
    let mut buf = [0; 1024];
    let len = socket.recv(&mut buf).unwrap();
    std::str::from_utf8(&buf[..len]).unwrap().to_owned()
}

#[test]
fn syslog_udp_formats_rfc3164_and_rfc5424_across_severity_bands() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_read_timeout(TIMEOUT).unwrap();
    let addr = socket.local_addr().unwrap();
    let appender: SocketSyslog = SocketSyslogBuilder::udp(addr)
        .unwrap()
        .format(SyslogFormat::Rfc3164(TimeZone::UTC))
        .context(billing_context())
        .build();

    for (level, code) in [
        (Level::Trace, 7),
        (Level::Debug4, 7),
        (Level::Info, 6),
        (Level::Info2, 5),
        (Level::Info4, 5),
        (Level::Warn2, 4),
        (Level::Error, 3),
        (Level::Error2, 2),
        (Level::Error3, 1),
        (Level::Fatal2, 0),
    ] {
        let pri = (16 << 3) | code;
        appender
            .append(
                &RecordBuilder::new()
                    .time(UNIX_EPOCH)
                    .level(level)
                    .payload(format_args!("lvl-msg"))
                    .build(),
                &(),
            )
            .unwrap();
        let msg = recv_udp(&socket);
        assert_eq!(
            msg,
            format!("<{pri}>Jan  1 00:00:00 node-1 billing[777]: lvl-msg"),
            "{level}"
        );
    }

    for (context, event_name, payload, prefix, suffix) in [
        (
            SyslogContext::empty(),
            None,
            "rfc5424-body",
            "<14>1 ",
            " - - - - - rfc5424-body",
        ),
        (
            billing_context(),
            None,
            "rfc5424-body",
            "<134>1 ",
            " node-1 billing 777 - - rfc5424-body",
        ),
        (
            billing_context(),
            Some("order.created"),
            "rfc5424-body",
            "<134>1 ",
            " node-1 billing 777 order.created - rfc5424-body",
        ),
        (
            billing_context(),
            Some("order.created"),
            "",
            "<134>1 ",
            " node-1 billing 777 order.created -",
        ),
    ] {
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.connect(addr).unwrap();
        let appender = SocketSyslogBuilder::udp_socket(client)
            .context(context)
            .build();
        appender
            .append(
                &RecordBuilder::new()
                    .time(UNIX_EPOCH + Duration::from_micros(123456))
                    .level(Level::Info)
                    .event_name(event_name)
                    .payload(format_args!("{payload}"))
                    .build(),
                &(),
            )
            .unwrap();
        let msg = recv_udp(&socket);
        assert_eq!(msg, format!("{prefix}1970-01-01T00:00:00.123456Z{suffix}"));
    }
}

#[test]
fn syslog_delivers_nested_records_from_display() {
    use std::fmt;

    struct Nested<'a>(&'a Logger);

    impl fmt::Display for Nested<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            logforth::info!(self.0, "inner");
            f.write_str("outer")
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let appender = SocketSyslogBuilder::tcp(listener.local_addr().unwrap())
        .unwrap()
        .context(billing_context())
        .build();
    let logger = LoggerBuilder::new().append(appender).build();
    let (done, completed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        logforth::info!(logger, "{}", Nested(&logger));
        drop(logger);
        done.send(()).unwrap();
    });
    completed.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.join().unwrap();
    let (reader, _) = listener.accept().unwrap();
    reader.set_read_timeout(TIMEOUT).unwrap();
    let mut lines = BufReader::new(reader).lines();
    for body in ["inner", "outer"] {
        let message = lines.next().unwrap().unwrap();
        assert_eq!(message.split_once("billing 777 - - ").unwrap().1, body);
    }
    assert!(lines.next().is_none());
}

#[test]
fn syslog_tcp_streams_custom_layouts_flushes_on_drop_and_propagates_layout_errors() {
    #[derive(Debug)]
    struct InvalidUtf8;

    impl Layout for InvalidUtf8 {
        fn format(&self, _: &Record, _: &dyn Diagnostic, buf: &mut Vec<u8>) -> Result<(), Error> {
            buf.extend_from_slice(b"bad-\xff-utf8");
            Ok(())
        }
    }

    #[derive(Debug)]
    struct FailingLayout;

    impl Layout for FailingLayout {
        fn format(&self, _: &Record, _: &dyn Diagnostic, _: &mut Vec<u8>) -> Result<(), Error> {
            Err(Error::new("layout failure"))
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let appender = SocketSyslogBuilder::tcp(listener.local_addr().unwrap())
        .unwrap()
        .context(billing_context())
        .layout(JsonLayout::new().utc())
        .build();
    let (stream, client_addr) = listener.accept().unwrap();
    // The connected client holds its port open without listening for connections.
    let err = SocketSyslogBuilder::tcp(client_addr).unwrap_err();
    assert!(std::error::Error::source(&err).is_some());

    stream.set_read_timeout(TIMEOUT).unwrap();
    let mut reader = BufReader::new(stream);
    let logger = LoggerBuilder::new()
        .diagnostic(StaticDiagnostic::new([("region", "us-west")]))
        .append(appender)
        .build();
    logforth::info!(logger, ["order" = 42u64], "created");

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("<134>1 "), "{line}");
    let (_, body) = line.split_once(" node-1 billing 777 - - ").unwrap();
    assert!(body.starts_with('{') && body.ends_with("}\n"), "{body}");
    assert!(body.contains(r#""message":"created""#), "{body}");
    assert!(body.contains(r#""order":42"#), "{body}");
    assert!(body.contains(r#""region":"us-west""#), "{body}");

    logforth::warn!(logger, "closing");
    drop(logger);
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("<132>1 "), "{line}");
    assert!(
        line.contains(r#""message":"closing""#) && line.ends_with("}\n"),
        "{line}"
    );

    let addr = listener.local_addr().unwrap();
    for (format, suffix) in [
        (
            SyslogFormat::rfc3164(),
            "billing[777]: bad-\u{fffd}-utf8\n".as_bytes(),
        ),
        (SyslogFormat::Rfc5424, b"billing 777 - - bad-\xff-utf8\n"),
    ] {
        let appender = SocketSyslogBuilder::tcp(addr)
            .unwrap()
            .context(billing_context())
            .framing(Framing::LineFeed)
            .format(format)
            .layout(InvalidUtf8)
            .build();
        appender.append(&RecordBuilder::new().build(), &()).unwrap();
        drop(appender);
        let (mut receiver, _) = listener.accept().unwrap();
        receiver.set_read_timeout(TIMEOUT).unwrap();
        let mut frame = Vec::new();
        receiver.read_to_end(&mut frame).unwrap();
        assert!(frame.ends_with(suffix), "{frame:?}");
    }

    let failing = SocketSyslogBuilder::tcp(addr)
        .unwrap()
        .layout(FailingLayout)
        .build();
    assert_eq!(
        failing
            .append(&RecordBuilder::new().build(), &())
            .unwrap_err()
            .message(),
        "layout failure"
    );
}

#[test]
fn tls_delivers_octet_counted_rfc5424_records_and_wraps_handshake_errors() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let appender = SocketSyslogBuilder::tcp_tls(addr, |tcp| Ok(io::BufWriter::new(tcp)))
        .unwrap()
        .context(billing_context())
        .build();
    let record = RecordBuilder::new()
        .time(UNIX_EPOCH)
        .level(Level::Info)
        .payload(format_args!("audit\ncomplete"))
        .build();
    let msg = "<134>1 1970-01-01T00:00:00.000000Z node-1 billing 777 - - audit\ncomplete";
    let expected = format!("{} {msg}", msg.len());
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(TIMEOUT).unwrap();
    appender.append(&record, &()).unwrap();
    let mut frame = vec![0; expected.len()];
    stream.read_exact(&mut frame).unwrap();
    assert_eq!(frame, expected.as_bytes());

    let err = SocketSyslogBuilder::tcp_tls(addr, |_| {
        Err::<std::net::TcpStream, _>(io::Error::from(io::ErrorKind::PermissionDenied))
    })
    .unwrap_err();
    let source = std::error::Error::source(&err)
        .unwrap()
        .downcast_ref::<io::Error>()
        .unwrap();
    assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
}

#[cfg(unix)]
mod unix {
    use std::os::unix::net::UnixDatagram;
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn unix_socket_omits_rfc3164_hostname_and_retains_rfc5424_hostname() {
        let dir = tempfile::Builder::new()
            .prefix("lfs-")
            .tempdir_in("/tmp")
            .unwrap();
        let dgram_path = dir.path().join("dgram.sock");
        let socket = UnixDatagram::bind(&dgram_path).unwrap();
        socket.set_read_timeout(TIMEOUT).unwrap();
        let appender = SocketSyslogBuilder::unix(&dgram_path).unwrap().build();
        let logger = LoggerBuilder::new().append(appender).build();
        logforth::info!(logger, "datagram message");
        let mut buf = [0; 1024];
        let len = socket.recv(&mut buf).unwrap();
        let message = std::str::from_utf8(&buf[..len]).unwrap();
        let (header, body) = message.split_once(": ").unwrap();
        assert_eq!(body, "datagram message");
        // Month, day, time and tag, with no hostname before the tag.
        assert_eq!(header.split_ascii_whitespace().count(), 4, "{header}");

        let stream_path = dir.path().join("stream.sock");
        let listener = UnixListener::bind(&stream_path).unwrap();
        let appender = SocketSyslogBuilder::unix(&stream_path)
            .unwrap()
            .format(SyslogFormat::Rfc5424)
            .build();
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(TIMEOUT).unwrap();
        let logger = LoggerBuilder::new().append(appender).build();
        logforth::info!(logger, "stream message");
        let mut bytes = Vec::new();
        BufReader::new(stream)
            .read_until(b'\0', &mut bytes)
            .unwrap();
        let message = std::str::from_utf8(&bytes).unwrap();
        let context = SyslogContext::from_system();
        let suffix = format!(
            " {} {} {} - - stream message\0",
            context.hostname().unwrap_or("-"),
            context.app_name().unwrap_or("-"),
            context.proc_id().unwrap_or("-")
        );
        assert!(
            message.starts_with("<14>1 ") && message.ends_with(&suffix),
            "{message}"
        );
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn posix_syslog_dispatches_default_and_configured_appenders() {
        use logforth::append::syslog::PosixSyslog;
        use logforth::append::syslog::PosixSyslogBuilder;
        use logforth::append::syslog::PosixSyslogOptions;
        use logforth::append::syslog::posix_closelog;
        use logforth::append::syslog::posix_openlog;

        const CHILD: &str = "LOGFORTH_POSIX_APPENDER_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "syslog::unix::posix_syslog_dispatches_default_and_configured_appenders",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stderr}");
            assert!(
                stderr.lines().any(|line| line.ends_with("worker ready")),
                "{stderr}"
            );
            assert!(stderr.contains(r#""message":"worker ready""#), "{stderr}");
            return;
        }

        let logger = LoggerBuilder::new()
            .append(PosixSyslog::new())
            .append(
                PosixSyslogBuilder::new()
                    .facility(Facility::Local0)
                    .layout(JsonLayout::new())
                    .build(),
            )
            .build();
        posix_openlog(
            Some(c"logforth-it"),
            PosixSyslogOptions::PERROR,
            Facility::Daemon,
        );
        logforth::info!(logger, "worker ready");
        posix_closelog();
    }
}
