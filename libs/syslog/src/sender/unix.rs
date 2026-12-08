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
use std::io::Write;
use std::os::unix::net::UnixDatagram;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::path::PathBuf;

use crate::sender::Framing;
use crate::sender::Sender;
use crate::sender::check_datagram;
use crate::sender::encode_frame;

const DEFAULT_UNIX_SOCKET_PATHS: &[&str] = &["/dev/log", "/var/run/syslog", "/var/run/log"];

/// A Unix datagram sender that can deliver to the same path after the receiver restarts.
#[derive(Debug)]
pub struct UnixDatagramSender {
    socket: UnixDatagram,
    path: PathBuf,
}

impl UnixDatagramSender {
    /// Probes the receiver at the given path and opens a datagram sender.
    ///
    /// # Errors
    ///
    /// Returns a socket creation or connection error.
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        UnixDatagram::unbound()?.connect(path)?;
        let socket = UnixDatagram::unbound()?;
        Ok(Self {
            socket,
            path: path.to_owned(),
        })
    }

    /// Returns the receiver socket path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Sends one datagram to the current receiver at the configured path.
    ///
    /// # Errors
    ///
    /// Returns the socket error or a write-zero error for a short send.
    pub fn send(&self, message: &[u8]) -> io::Result<()> {
        check_datagram(self.socket.send_to(message, &self.path)?, message.len())
    }
}

/// A framed Unix domain stream sender.
#[derive(Debug)]
pub struct UnixStreamSender {
    stream: Option<UnixStream>,
    path: Option<PathBuf>,
    framing: Framing,
    frame_buf: Vec<u8>,
}

impl UnixStreamSender {
    /// Opens a Unix domain stream and retains its path for reconnection.
    ///
    /// # Errors
    ///
    /// Returns the initial connection error.
    pub fn connect(path: impl AsRef<Path>, framing: Framing) -> io::Result<Self> {
        let path = path.as_ref();
        let stream = UnixStream::connect(path)?;
        Ok(Self {
            path: Some(path.to_owned()),
            ..Self::from_stream(stream, framing)
        })
    }

    /// Wraps an open stream for framed delivery without reconnection.
    pub const fn from_stream(stream: UnixStream, framing: Framing) -> Self {
        Self {
            stream: Some(stream),
            path: None,
            framing,
            frame_buf: Vec::new(),
        }
    }

    /// Returns the framing used for subsequent messages.
    pub const fn framing(&self) -> Framing {
        self.framing
    }

    /// Sets the framing for subsequent messages.
    pub fn set_framing(&mut self, framing: Framing) {
        self.framing = framing;
    }

    /// Writes one frame, reconnecting first if the previous stream failed.
    ///
    /// # Errors
    ///
    /// Returns connection or write errors, or a broken-pipe error if reconnection is unavailable.
    /// A failed write drops the stream without replaying the possibly partial frame.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let stream = match &mut self.stream {
            Some(stream) => stream,
            slot @ None => {
                let path = self.path.as_deref().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "stream disconnected")
                })?;
                slot.insert(UnixStream::connect(path)?)
            }
        };
        encode_frame(&mut self.frame_buf, self.framing, message);
        if let Err(err) = stream.write_all(&self.frame_buf) {
            self.stream = None;
            return Err(err);
        }
        Ok(())
    }

    /// Flushes the current stream, if connected.
    ///
    /// # Errors
    ///
    /// Returns the flush error and drops the failed stream.
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(stream) = &mut self.stream
            && let Err(err) = stream.flush()
        {
            self.stream = None;
            return Err(err);
        }
        Ok(())
    }
}

impl Sender {
    /// Tries `/dev/log`, `/var/run/syslog`, then `/var/run/log`, skipping missing paths.
    /// Uses a datagram socket when possible and [`Framing::LineFeed`] for a stream socket.
    ///
    /// On platforms such as macOS, prefer [`crate::posix`] when process-global `syslog(3)`
    /// suffices.
    ///
    /// # Errors
    ///
    /// Returns the first socket error other than [`io::ErrorKind::NotFound`], or
    /// [`io::ErrorKind::NotFound`] if all paths are missing.
    pub fn unix_default() -> io::Result<Self> {
        unix_from_paths(DEFAULT_UNIX_SOCKET_PATHS)
    }

    /// Connects to a Unix socket, using LF framing when the receiver requires a stream.
    ///
    /// # Errors
    ///
    /// Returns the socket error if the connection fails.
    pub fn unix(path: impl AsRef<Path>) -> io::Result<Self> {
        match UnixDatagramSender::connect(&path) {
            Ok(sender) => Ok(Self::UnixDatagram(sender)),
            Err(err) if err.raw_os_error() == Some(libc::EPROTOTYPE) => {
                UnixStreamSender::connect(path, Framing::LineFeed).map(Self::UnixStream)
            }
            Err(err) => Err(err),
        }
    }
}

fn unix_from_paths(paths: &[impl AsRef<Path>]) -> io::Result<Sender> {
    for path in paths {
        match Sender::unix(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            result => return result,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no default unix syslog socket found",
    ))
}

impl From<UnixDatagramSender> for Sender {
    fn from(sender: UnixDatagramSender) -> Self {
        Self::UnixDatagram(sender)
    }
}

impl From<UnixStreamSender> for Sender {
    fn from(sender: UnixStreamSender) -> Self {
        Self::UnixStream(sender)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn discovery_uses_first_existing_socket() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let missing = dir.path().join("missing");
        let datagram = dir.path().join("datagram");
        let stream = dir.path().join("stream");
        let _datagram = UnixDatagram::bind(&datagram).unwrap();
        let _listener = UnixListener::bind(&stream).unwrap();

        assert!(matches!(
            unix_from_paths(&[&missing, &datagram, &stream]).unwrap(),
            Sender::UnixDatagram(_)
        ));
        assert!(matches!(
            unix_from_paths(&[&missing, &stream, &datagram]).unwrap(),
            Sender::UnixStream(_)
        ));
    }

    #[test]
    fn discovery_propagates_socket_error() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let stale = dir.path().join("stale");
        let live = dir.path().join("live");
        drop(UnixDatagram::bind(&stale).unwrap());
        let _receiver = UnixDatagram::bind(&live).unwrap();
        let expected = Sender::unix(&stale).unwrap_err();
        assert_ne!(expected.kind(), io::ErrorKind::NotFound);
        let error = unix_from_paths(&[stale, live]).unwrap_err();
        assert_eq!(error.raw_os_error(), expected.raw_os_error());
    }

    #[test]
    fn discovery_reports_missing_sockets() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let paths = [dir.path().join("first"), dir.path().join("second")];
        assert_eq!(
            unix_from_paths(&paths).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
