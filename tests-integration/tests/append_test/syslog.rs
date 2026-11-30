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

use logforth_append_syslog::Facility;
use logforth_append_syslog::Framing;
use logforth_append_syslog::SocketSyslog;
use logforth_append_syslog::SocketSyslogBuilder;
use logforth_append_syslog::SyslogContext;
use logforth_append_syslog::SyslogFormat;
use logforth_append_syslog::jiff::tz::TimeZone;
use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::Layout;
use logforth_core::LoggerBuilder;
use logforth_core::diagnostic::StaticDiagnostic;
use logforth_core::record::Level;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use logforth_layout_json::JsonLayout;
use tests_integration::RecordingErrorSink;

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
fn syslog_udp_formats_rfc3164_and_rfc5424_and_maps_all_24_levels() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_read_timeout(TIMEOUT).unwrap();
    let addr = socket.local_addr().unwrap();
    assert_eq!(SyslogFormat::default(), SyslogFormat::Rfc3164);
    let appender: SocketSyslog = SocketSyslogBuilder::udp(addr)
        .unwrap()
        .timezone(TimeZone::UTC)
        .context(billing_context())
        .build();

    for level in Level::ALL {
        let code = match level {
            Level::Trace
            | Level::Trace2
            | Level::Trace3
            | Level::Trace4
            | Level::Debug
            | Level::Debug2
            | Level::Debug3
            | Level::Debug4 => 7,
            Level::Info => 6,
            Level::Info2 | Level::Info3 | Level::Info4 => 5,
            Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => 4,
            Level::Error => 3,
            Level::Error2 => 2,
            Level::Error3 | Level::Error4 => 1,
            Level::Fatal | Level::Fatal2 | Level::Fatal3 | Level::Fatal4 => 0,
        };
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

    for (context, prefix, suffix) in [
        (SyslogContext::empty(), "<14>1 ", " - - - - - rfc5424-body"),
        (
            billing_context(),
            "<134>1 ",
            " node-1 billing 777 - - rfc5424-body",
        ),
    ] {
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.connect(addr).unwrap();
        let appender = SocketSyslogBuilder::udp_socket(client)
            .format(SyslogFormat::Rfc5424)
            .context(context)
            .build();
        appender
            .append(
                &RecordBuilder::new()
                    .time(UNIX_EPOCH + Duration::from_micros(123456))
                    .level(Level::Info)
                    .payload(format_args!("rfc5424-body"))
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

    struct Nested<'a>(&'a logforth_core::Logger);

    impl fmt::Display for Nested<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            logforth_core::info!(self.0, "inner");
            f.write_str("outer")
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let appender = SocketSyslogBuilder::tcp(listener.local_addr().unwrap())
        .unwrap()
        .context(billing_context())
        .build();
    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(appender))
        .build();
    let (done, completed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        logforth_core::info!(logger, "{}", Nested(&logger));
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
        assert_eq!(message.split_once("billing[777]: ").unwrap().1, body);
    }
    assert!(lines.next().is_none());
}

#[test]
fn syslog_tcp_streams_custom_layouts_flushes_on_drop_and_routes_errors() {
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
        .format(SyslogFormat::Rfc5424)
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
        .dispatch(|d| {
            d.diagnostic(StaticDiagnostic::new([("region", "us-west")]))
                .append(appender)
        })
        .build();
    logforth_core::info!(logger, ["order" = 42u64], "created");
    logger.flush();

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("<134>1 "), "{line}");
    let (_, body) = line.split_once(" node-1 billing 777 - - ").unwrap();
    assert!(body.starts_with('{') && body.ends_with("}\n"), "{body}");
    assert!(body.contains(r#""message":"created""#), "{body}");
    assert!(body.contains(r#""order":42"#), "{body}");
    assert!(body.contains(r#""region":"us-west""#), "{body}");

    logforth_core::warn!(logger, "closing");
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
            SyslogFormat::Rfc3164,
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
    let sink = RecordingErrorSink::default();
    let logger = LoggerBuilder::new()
        .error_sink(sink.clone())
        .dispatch(|d| d.append(failing))
        .build();
    logforth_core::info!(logger, "layout error");
    assert_eq!(sink.errors(), ["failed to append record: layout failure"]);
}

#[test]
fn tls_flushes_octet_counted_records_and_reconnects_after_failure() {
    struct BufferedConnection {
        tcp: std::net::TcpStream,
        fail_next_flush: bool,
        pending: Vec<u8>,
    }

    impl io::Write for BufferedConnection {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.pending.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.fail_next_flush && !self.pending.is_empty() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.tcp.write_all(&self.pending)?;
            self.pending.clear();
            self.fail_next_flush = true;
            self.tcp.flush()
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let appender = SocketSyslogBuilder::tcp_tls(listener.local_addr().unwrap(), move |tcp| {
        Ok(BufferedConnection {
            tcp,
            fail_next_flush: false,
            pending: Vec::new(),
        })
    })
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
    let (mut first, _) = listener.accept().unwrap();
    first.set_read_timeout(TIMEOUT).unwrap();
    appender.append(&record, &()).unwrap();
    let mut frame = vec![0; expected.len()];
    first.read_exact(&mut frame).unwrap();
    assert_eq!(frame, expected.as_bytes());
    assert!(appender.append(&record, &()).is_err());
    assert_eq!(first.read(&mut [0]).unwrap(), 0);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();
    appender.append(&record, &()).unwrap();
    let (mut second, _) = listener.accept().unwrap();
    second.set_read_timeout(TIMEOUT).unwrap();
    second.read_exact(&mut frame).unwrap();
    assert_eq!(frame, expected.as_bytes());
    appender.flush().unwrap();
}

#[cfg(unix)]
mod unix {
    use std::os::unix::net::UnixDatagram;
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn syslog_unix_datagram_stream_and_auto_detect_deliver_messages() {
        let dir = tempfile::Builder::new()
            .prefix("lfs-")
            .tempdir_in("/tmp")
            .unwrap();
        let dgram_path = dir.path().join("dgram.sock");
        let socket = UnixDatagram::bind(&dgram_path).unwrap();
        socket.set_read_timeout(TIMEOUT).unwrap();
        let appender = SocketSyslogBuilder::unix(&dgram_path).unwrap().build();
        let logger = LoggerBuilder::new()
            .dispatch(|d| d.append(appender))
            .build();
        logforth_core::info!(logger, "datagram message");
        let mut buf = [0; 1024];
        let len = socket.recv(&mut buf).unwrap();
        let local = SyslogContext::from_system().without_hostname();
        let app: String = local
            .app_name()
            .unwrap()
            .chars()
            .filter(|c| !matches!(c, ':' | '[' | ']'))
            .take(32)
            .collect();
        let header = std::str::from_utf8(&buf[..len])
            .unwrap()
            .strip_prefix("<14>")
            .unwrap();
        // The RFC 3164 timestamp occupies 15 bytes.
        assert_eq!(
            &header[15..],
            format!(" {app}[{}]: datagram message", std::process::id())
        );

        let stream_path = dir.path().join("stream.sock");
        let listener = UnixListener::bind(&stream_path).unwrap();
        let appender = SocketSyslogBuilder::unix(&stream_path)
            .unwrap()
            .format(SyslogFormat::Rfc5424)
            .build();
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(TIMEOUT).unwrap();
        let logger = LoggerBuilder::new()
            .dispatch(|d| d.append(appender))
            .build();
        logforth_core::info!(logger, "stream message");
        logger.flush();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        let context = SyslogContext::from_system();
        let suffix = format!(
            " {} {} {} - - stream message\n",
            context.hostname().unwrap_or("-"),
            context.app_name().unwrap_or("-"),
            context.proc_id().unwrap_or("-")
        );
        assert!(
            line.starts_with("<14>1 ") && line.ends_with(&suffix),
            "{line}"
        );
    }

    #[test]
    fn posix_syslog_dispatches_default_and_configured_appenders() {
        use logforth_append_syslog::PosixSyslog;
        use logforth_append_syslog::PosixSyslogOptions;
        use logforth_append_syslog::posix_closelog;
        use logforth_append_syslog::posix_openlog;

        let sink = RecordingErrorSink::default();
        let logger = LoggerBuilder::new()
            .error_sink(sink.clone())
            .dispatch(|d| d.append(PosixSyslog::new()))
            .dispatch(|d| {
                d.append(
                    PosixSyslog::builder()
                        .facility(Facility::Local0)
                        .layout(JsonLayout::new())
                        .build(),
                )
            })
            .build();
        posix_openlog(
            Some(c"logforth-it"),
            PosixSyslogOptions::PID,
            Facility::Daemon,
        );
        logforth_core::info!(logger, "worker ready");
        logger.flush();
        posix_closelog();
        assert!(sink.errors().is_empty());
    }
}
