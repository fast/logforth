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

use std::io::BufRead;
use std::io::BufReader;
use std::net::TcpListener;
use std::net::UdpSocket;
use std::time::Duration;

use logforth::Append;
use logforth::Diagnostic;
use logforth::Error;
use logforth::Layout;
use logforth::LoggerBuilder;
use logforth::append::Syslog;
use logforth::append::syslog::SyslogBuilder;
use logforth::append::syslog::SyslogFormat;
use logforth::append::syslog::fasyslog::Facility;
use logforth::append::syslog::fasyslog::format::SyslogContext;
use logforth::diagnostic::StaticDiagnostic;
use logforth::layout::JsonLayout;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::RecordingErrorSink;

const TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));

fn billing_context() -> SyslogContext {
    let mut context = SyslogContext::const_new();
    context
        .facility(Facility::LOCAL0)
        .hostname("node-1")
        .appname("billing")
        .procid("777");
    context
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
    assert_eq!(SyslogFormat::default(), SyslogFormat::RFC3164);
    let appender: Syslog = SyslogBuilder::udp("127.0.0.1:0", addr)
        .unwrap()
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
                    .level(level)
                    .payload(format_args!("lvl-msg"))
                    .build(),
                &(),
            )
            .unwrap();
        let msg = recv_udp(&socket);
        assert!(msg.starts_with(&format!("<{pri}>")), "{level}: {msg}");
        assert!(msg.ends_with(" node-1 billing[777]: lvl-msg"), "{msg}");
    }

    for (context, prefix, suffix) in [
        (
            SyslogContext::const_new(),
            "<14>1 ",
            " - - - - - rfc5424-body",
        ),
        (
            billing_context(),
            "<134>1 ",
            " node-1 billing 777 - - rfc5424-body",
        ),
    ] {
        let appender = SyslogBuilder::udp("127.0.0.1:0", addr)
            .unwrap()
            .format(SyslogFormat::RFC5424)
            .context(context)
            .build();
        appender
            .append(
                &RecordBuilder::new()
                    .level(Level::Info)
                    .payload(format_args!("rfc5424-body"))
                    .build(),
                &(),
            )
            .unwrap();
        let msg = recv_udp(&socket);
        assert!(msg.starts_with(prefix) && msg.ends_with(suffix), "{msg}");
    }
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
    let appender = SyslogBuilder::tcp(listener.local_addr().unwrap())
        .unwrap()
        .format(SyslogFormat::RFC5424)
        .context(billing_context())
        .layout(JsonLayout::new().utc())
        .build();
    let (stream, client_addr) = listener.accept().unwrap();
    // The connected client holds its port open without listening for connections.
    let err = SyslogBuilder::tcp(client_addr).unwrap_err();
    assert!(std::error::Error::source(&err).is_some());

    stream.set_read_timeout(TIMEOUT).unwrap();
    let mut reader = BufReader::new(stream);
    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.diagnostic(StaticDiagnostic::new([("region", "us-west")]))
                .append(appender)
        })
        .build();
    logforth::info!(logger, ["order" = 42u64], "created");
    logger.flush();

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("<134>1 "), "{line}");
    let (_, body) = line.split_once(" node-1 billing 777 - - ").unwrap();
    assert!(body.starts_with('{') && body.ends_with("}\r\n"), "{body}");
    assert!(body.contains(r#""message":"created""#), "{body}");
    assert!(body.contains(r#""order":42"#), "{body}");
    assert!(body.contains(r#""region":"us-west""#), "{body}");

    logforth::warn!(logger, "closing");
    drop(logger);
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("<132>1 "), "{line}");
    assert!(
        line.contains(r#""message":"closing""#) && line.ends_with("}\r\n"),
        "{line}"
    );

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_read_timeout(TIMEOUT).unwrap();
    let addr = socket.local_addr().unwrap();
    let appender = SyslogBuilder::udp("127.0.0.1:0", addr)
        .unwrap()
        .layout(InvalidUtf8)
        .build();
    appender.append(&RecordBuilder::new().build(), &()).unwrap();
    assert!(recv_udp(&socket).ends_with(": bad-\u{FFFD}-utf8"));

    let failing = SyslogBuilder::udp("127.0.0.1:0", addr)
        .unwrap()
        .layout(FailingLayout)
        .build();
    let sink = RecordingErrorSink::default();
    let logger = LoggerBuilder::new()
        .error_sink(sink.clone())
        .dispatch(|d| d.append(failing))
        .build();
    logforth::info!(logger, "layout error");
    assert_eq!(sink.errors(), ["failed to append record: layout failure"]);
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
        let appender = SyslogBuilder::unix(&dgram_path).unwrap().build();
        let logger = LoggerBuilder::new()
            .dispatch(|d| d.append(appender))
            .build();
        logforth::info!(logger, "datagram message");
        let mut buf = [0; 1024];
        let len = socket.recv(&mut buf).unwrap();
        assert!(buf[..len].ends_with(b": datagram message"));

        let stream_path = dir.path().join("stream.sock");
        let listener = UnixListener::bind(&stream_path).unwrap();
        let appender = SyslogBuilder::unix(&stream_path)
            .unwrap()
            .format(SyslogFormat::RFC5424)
            .context(SyslogContext::const_new())
            .build();
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(TIMEOUT).unwrap();
        let logger = LoggerBuilder::new()
            .dispatch(|d| d.append(appender))
            .build();
        logforth::info!(logger, "stream message");
        logger.flush();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        assert!(
            line.starts_with("<14>1 ") && line.ends_with(" - - - - - stream message\r\n"),
            "{line}"
        );
    }
}
