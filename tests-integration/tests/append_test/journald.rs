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

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::Duration;

use logforth::LoggerBuilder;
use logforth::append::Append;
use logforth::append::journald::Journald;
use logforth::context::ContextFields;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::record::Level;
use logforth::record::Message;
use logforth::record::RecordBuilder;
use tempfile::TempDir;
use tests_integration::RecordingErrorSink;

fn short_socket_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("lfj-")
        .tempdir_in("/tmp")
        .unwrap()
}

fn bind_listener(path: &PathBuf) -> UnixDatagram {
    let sock = UnixDatagram::bind(path).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    sock
}

fn recv_record_datagram(sock: &UnixDatagram) -> Vec<u8> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = sock.recv(&mut buf).unwrap();
        if n != 0 {
            buf.truncate(n);
            return buf;
        }
    }
}

/// Decode a `JOURNAL_NATIVE_PROTOCOL` payload into ordered `(field_name, raw_value)` pairs.
fn parse_journal_entry(buf: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut fields = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let rel_delim = buf[pos..]
            .iter()
            .position(|&b| b == b'=' || b == b'\n')
            .expect("journal field must have '=' or '\\n' delimiter");
        let delim = pos + rel_delim;
        let name = std::str::from_utf8(&buf[pos..delim])
            .expect("journal field name must be valid UTF-8")
            .to_owned();

        if buf[delim] == b'=' {
            let rel_end = buf[delim + 1..]
                .iter()
                .position(|&b| b == b'\n')
                .expect("text journal field must end with '\\n'");
            let end = delim + 1 + rel_end;
            fields.push((name, buf[delim + 1..end].to_vec()));
            pos = end + 1;
        } else {
            let len_start = delim + 1;
            let len_end = len_start + 8;
            let len_bytes: [u8; 8] = buf[len_start..len_end]
                .try_into()
                .expect("length-encoded journal field requires 8-byte length");
            let value_len = usize::try_from(u64::from_le_bytes(len_bytes)).unwrap();
            let value_end = len_end + value_len;
            fields.push((name, buf[len_end..value_end].to_vec()));
            assert_eq!(buf[value_end], b'\n');
            pos = value_end + 1;
        }
    }
    fields
}

fn find_field<'a>(fields: &'a [(String, Vec<u8>)], key: &str) -> Option<&'a [u8]> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_slice())
}

#[test]
fn journald_validates_socket_path_probes_listener_and_recovers_after_rebind() {
    assert!(Journald::from_socket_path("").is_err());
    assert!(Journald::from_socket_path("/tmp/lfj-bad\0path.sock").is_err());

    let dir = short_socket_dir();
    let missing_sock = dir.path().join("missing.sock");
    assert!(Journald::from_socket_path(&missing_sock).is_err());

    let sock_path = dir.path().join("journal.sock");
    let listener = bind_listener(&sock_path);

    let appender = Journald::from_socket_path(&sock_path).unwrap();
    assert_eq!(appender.socket_path(), sock_path.as_path());
    assert!(!appender.syslog_identifier().is_empty());

    let appender = appender.with_syslog_identifier("billing-worker");
    assert_eq!(appender.syslog_identifier(), "billing-worker");

    let error_sink = RecordingErrorSink::default();
    let logger = LoggerBuilder::new()
        .error_sink(error_sink.clone())
        .append(appender)
        .build();

    logforth::info!(logger, "initial message");
    let first = parse_journal_entry(&recv_record_datagram(&listener));
    assert_eq!(
        find_field(&first, "SYSLOG_IDENTIFIER"),
        Some(&b"billing-worker"[..])
    );
    assert_eq!(find_field(&first, "MESSAGE"), Some(&b"initial message"[..]));

    // Simulate `systemd-journald` restart: remove the socket, verify ErrorSink receives the
    // send failure, then rebind at the same path and confirm recovery without rebuilding.
    drop(listener);
    std::fs::remove_file(&sock_path).unwrap();

    logforth::warn!(logger, "while down");
    assert_eq!(error_sink.errors().len(), 1);

    let rebound = bind_listener(&sock_path);
    logforth::info!(logger, "after restart");
    let recovered = parse_journal_entry(&recv_record_datagram(&rebound));
    assert_eq!(
        find_field(&recovered, "MESSAGE"),
        Some(&b"after restart"[..])
    );
}

#[test]
fn journald_maps_severity_bands_and_encodes_envelope_and_multiline_messages() {
    let dir = short_socket_dir();
    let sock_path = dir.path().join("levels.sock");
    let listener = bind_listener(&sock_path);

    let appender = Journald::from_socket_path(&sock_path)
        .unwrap()
        .with_syslog_identifier("");

    for (message, expected) in [(None, None), (Some(Message::new("")), Some(b"".as_slice()))] {
        let record = RecordBuilder::now().message(message).build();
        appender.append(&record, &()).unwrap();
        let fields = parse_journal_entry(&recv_record_datagram(&listener));
        assert_eq!(find_field(&fields, "MESSAGE"), expected);
    }

    // Bare record without source location or syslog identifier omits optional fields.
    let bare = RecordBuilder::now()
        .level(Level::Info)
        .message(Message::new("line one\nline two"))
        .build();
    appender.append(&bare, &()).unwrap();
    let bare_fields = parse_journal_entry(&recv_record_datagram(&listener));
    assert_eq!(find_field(&bare_fields, "PRIORITY"), Some(&b"6"[..]));
    assert_eq!(
        find_field(&bare_fields, "MESSAGE"),
        Some(&b"line one\nline two"[..])
    );
    assert_eq!(
        find_field(&bare_fields, "SYSLOG_PID"),
        Some(std::process::id().to_string().as_bytes())
    );
    assert_eq!(find_field(&bare_fields, "SYSLOG_IDENTIFIER"), None);
    assert_eq!(find_field(&bare_fields, "CODE_FILE"), None);
    assert_eq!(find_field(&bare_fields, "CODE_MODULE"), None);
    assert_eq!(find_field(&bare_fields, "CODE_LINE"), None);

    // Full source location fields.
    let code = 42;
    appender
        .append(
            &RecordBuilder::now()
                .level(Level::Error)
                .file_static("src/engine.rs")
                .event_name_static("engine.failed")
                .module_path_static("app::engine")
                .line(Some(128))
                .message(Message::from_args(format_args!("boom\nλ = {code}")))
                .build(),
            &(),
        )
        .unwrap();
    let located_fields = parse_journal_entry(&recv_record_datagram(&listener));
    assert_eq!(
        find_field(&located_fields, "LOGFORTH_EVENT_NAME"),
        Some(&b"engine.failed"[..])
    );
    assert_eq!(
        find_field(&located_fields, "CODE_FILE"),
        Some(&b"src/engine.rs"[..])
    );
    assert_eq!(
        find_field(&located_fields, "CODE_MODULE"),
        Some(&b"app::engine"[..])
    );
    assert_eq!(find_field(&located_fields, "CODE_LINE"), Some(&b"128"[..]));
    assert_eq!(
        find_field(&located_fields, "MESSAGE"),
        Some("boom\nλ = 42".as_bytes())
    );

    for (level, expected_priority) in [
        (Level::Trace, b"7".as_slice()),
        (Level::Debug4, b"7"),
        (Level::Info, b"6"),
        (Level::Info2, b"5"),
        (Level::Info4, b"5"),
        (Level::Warn2, b"4"),
        (Level::Error, b"3"),
        (Level::Error2, b"2"),
        (Level::Error3, b"1"),
        (Level::Fatal2, b"0"),
    ] {
        let rec = RecordBuilder::now()
            .level(level)
            .message(Message::new("lvl"))
            .build();
        appender.append(&rec, &()).unwrap();
        let parsed = parse_journal_entry(&recv_record_datagram(&listener));
        assert_eq!(
            find_field(&parsed, "PRIORITY"),
            Some(expected_priority),
            "mismatch for {level:?}"
        );
    }
}

#[test]
fn journald_sanitizes_field_names_preserves_binary_bytes_and_emits_multi_value_fields() {
    let dir = short_socket_dir();
    let sock_path = dir.path().join("fields.sock");
    let listener = bind_listener(&sock_path);

    let appender = Journald::from_socket_path(&sock_path)
        .unwrap()
        .with_extra_field("service.role", "api")
        .with_extra_fields([
            ("code.file", &b"billing.sql"[..]),
            ("escaped.message", &b"from-extra"[..]),
            ("multiline_extra", &b"first\nsecond"[..]),
            ("_trusted", &b"escaped-extra"[..]),
        ]);

    let ctx = ContextFields::new([("MESSAGE", "from-context"), ("region", "ap-east-1")]);

    let long_ascii_key = "a".repeat(80);
    let long_escaped_key = format!("_{}", "b".repeat(80));
    let binary_payload: &[u8] = b"\x00\n\xff";

    let kvs = [
        (Key::new("message"), Value::static_str("from-record")),
        (Key::new("priority"), Value::u64(42)),
        (Key::new(""), Value::static_str("empty-key")),
        (Key::new("_pid"), Value::u64(99)),
        (Key::new("1st_key"), Value::bool(true)),
        (Key::new("-dash"), Value::static_str("hyphen")),
        (Key::new("Hallöchen"), Value::static_str("gruss")),
        (
            Key::borrowed(&long_ascii_key),
            Value::static_str("capped-ascii"),
        ),
        (
            Key::borrowed(&long_escaped_key),
            Value::static_str("capped-escaped"),
        ),
        (Key::new("raw_blob"), Value::bytes(binary_payload)),
    ];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&kvs[..])
        .message(Message::new("structured"))
        .build();
    appender.append(&record, &ctx).unwrap();

    let fields = parse_journal_entry(&recv_record_datagram(&listener));

    let values = |name: &str| {
        fields
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_slice())
            .collect::<Vec<_>>()
    };
    assert_eq!(values("MESSAGE"), [b"structured"]);
    assert_eq!(values("PRIORITY"), [b"6"]);
    assert_eq!(
        values("ESCAPED_MESSAGE"),
        [b"from-record".as_slice(), b"from-context", b"from-extra"]
    );
    assert_eq!(values("ESCAPED_PRIORITY"), [b"42"]);
    assert_eq!(find_field(&fields, "CODE_FILE"), None);
    assert_eq!(values("ESCAPED_CODE_FILE"), [b"billing.sql"]);
    assert_eq!(find_field(&fields, "REGION"), Some(&b"ap-east-1"[..]));

    // Key sanitization rules.
    assert_eq!(find_field(&fields, "EMPTY"), Some(&b"empty-key"[..]));
    assert_eq!(find_field(&fields, "ESCAPED__PID"), Some(&b"99"[..]));
    assert_eq!(find_field(&fields, "ESCAPED_1ST_KEY"), Some(&b"true"[..]));
    assert_eq!(find_field(&fields, "ESCAPED__DASH"), Some(&b"hyphen"[..]));
    assert_eq!(find_field(&fields, "HALL_CHEN"), Some(&b"gruss"[..]));

    let expected_long_ascii = "A".repeat(64);
    let expected_long_escaped = format!("ESCAPED__{}", "B".repeat(55));
    assert_eq!(expected_long_escaped.len(), 64);
    assert_eq!(
        find_field(&fields, &expected_long_ascii),
        Some(&b"capped-ascii"[..])
    );
    assert_eq!(
        find_field(&fields, &expected_long_escaped),
        Some(&b"capped-escaped"[..])
    );

    // Binary `Value::bytes` payloads are written verbatim without debug escaping.
    assert_eq!(find_field(&fields, "RAW_BLOB"), Some(binary_payload));

    // Extra fields (single-line and multiline).
    assert_eq!(find_field(&fields, "SERVICE_ROLE"), Some(&b"api"[..]));
    assert_eq!(
        find_field(&fields, "MULTILINE_EXTRA"),
        Some(&b"first\nsecond"[..])
    );
    assert_eq!(
        find_field(&fields, "ESCAPED__TRUSTED"),
        Some(&b"escaped-extra"[..])
    );
}

#[cfg(target_os = "linux")]
#[expect(
    unsafe_code,
    reason = "test inspects Linux SO_SNDBUF, SCM_RIGHTS memfd, and F_GET_SEALS via libc"
)]
mod linux_large_payload {
    use std::fs::File;
    use std::io::Read as _;
    use std::io::Seek as _;
    use std::mem;
    use std::os::fd::AsRawFd;
    use std::os::fd::FromRawFd;
    use std::os::fd::RawFd;
    use std::os::unix::net::UnixDatagram;
    use std::ptr;

    use logforth::LoggerBuilder;
    use logforth::append::journald::Journald;

    use super::bind_listener;
    use super::find_field;
    use super::parse_journal_entry;
    use super::short_socket_dir;

    #[repr(C)]
    union AlignedCmsg {
        buf: [u8; 64],
        align: libc::cmsghdr,
    }

    fn default_sndbuf_size() -> usize {
        let probe = UnixDatagram::unbound().unwrap();
        let mut sndbuf: libc::c_int = 0;
        let mut len = mem::size_of::<libc::c_int>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                probe.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&raw mut sndbuf).cast::<libc::c_void>(),
                &raw mut len,
            )
        };
        assert_eq!(rc, 0);
        usize::try_from(sndbuf).unwrap()
    }

    fn recv_memfd_payload(listener: &UnixDatagram) -> (Vec<u8>, libc::c_int) {
        let mut body = [0u8; 16];
        let mut iov = libc::iovec {
            iov_base: body.as_mut_ptr().cast::<libc::c_void>(),
            iov_len: body.len(),
        };
        let mut cmsg_storage = AlignedCmsg { buf: [0u8; 64] };

        let mut msg: libc::msghdr = unsafe { mem::zeroed() };
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = unsafe { cmsg_storage.buf.as_mut_ptr().cast::<libc::c_void>() };
        let cmsg = loop {
            msg.msg_controllen = mem::size_of::<AlignedCmsg>() as _;
            let n = unsafe { libc::recvmsg(listener.as_raw_fd(), &raw mut msg, 0) };
            assert_eq!(n, 0, "memfd datagram body must be empty");

            let cmsg = unsafe { libc::CMSG_FIRSTHDR(&raw const msg) };
            if !cmsg.is_null() {
                break cmsg;
            }
        };
        unsafe {
            assert_eq!((*cmsg).cmsg_level, libc::SOL_SOCKET);
            assert_eq!((*cmsg).cmsg_type, libc::SCM_RIGHTS);
        }

        let fd = unsafe { ptr::read_unaligned(libc::CMSG_DATA(cmsg).cast::<RawFd>()) };
        let mut file = unsafe { File::from_raw_fd(fd) };
        let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
        assert!(seals >= 0);

        file.rewind().unwrap();
        let mut payload = Vec::new();
        file.read_to_end(&mut payload).unwrap();
        (payload, seals)
    }

    #[test]
    fn journald_sends_oversized_entries_via_sealed_memfd_on_linux() {
        let dir = short_socket_dir();
        let sock_path = dir.path().join("memfd.sock");
        let listener = bind_listener(&sock_path);

        let appender = Journald::from_socket_path(&sock_path).unwrap();

        let logger = LoggerBuilder::new().append(appender).build();

        let large_msg = "X".repeat(default_sndbuf_size() + 8192);
        logforth::info!(logger, ["blob_tag" = "huge"], "{large_msg}");

        let (raw_entry, seals) = recv_memfd_payload(&listener);
        let expected_seals =
            libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
        assert_eq!(seals & expected_seals, expected_seals);

        let fields = parse_journal_entry(&raw_entry);
        assert_eq!(find_field(&fields, "MESSAGE"), Some(large_msg.as_bytes()));
        assert_eq!(find_field(&fields, "BLOB_TAG"), Some(&b"huge"[..]));
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
#[test]
fn journald_surfaces_error_for_oversized_entries_on_non_linux_unix() {
    let dir = short_socket_dir();
    let sock_path = dir.path().join("oversized.sock");
    let _listener = bind_listener(&sock_path);

    let appender = Journald::from_socket_path(&sock_path).unwrap();

    let error_sink = RecordingErrorSink::default();
    let logger = LoggerBuilder::new()
        .error_sink(error_sink.clone())
        .append(appender)
        .build();

    let huge_msg = "Y".repeat(512 * 1024);
    logforth::error!(logger, "{huge_msg}");

    assert_eq!(error_sink.errors().len(), 1);
}
