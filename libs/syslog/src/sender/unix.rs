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

use std::fmt;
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

/// A Unix datagram sender that delivers by path or through a connected socket.
#[derive(Debug)]
pub struct UnixDatagramSender {
    socket: UnixDatagram,
    path: Option<PathBuf>,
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
            path: Some(path.to_owned()),
        })
    }

    /// Wraps a caller-connected datagram socket without resolving a path on send.
    pub const fn from_socket(socket: UnixDatagram) -> Self {
        Self { socket, path: None }
    }

    /// Returns the receiver path supplied to [`Self::connect`], or `None` for a supplied socket.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Sends one datagram to the current receiver at the configured path or to the connected peer.
    ///
    /// # Errors
    ///
    /// Returns the socket error or a write-zero error for a short send.
    pub fn send(&self, message: &[u8]) -> io::Result<()> {
        let sent = if let Some(path) = &self.path {
            self.socket.send_to(message, path)?
        } else {
            self.socket.send(message)?
        };
        check_datagram(sent, message.len())
    }
}

/// A framed Unix domain stream sender.
pub struct UnixStreamSender {
    stream: Option<UnixStream>,
    dial: Option<Box<dyn FnMut() -> io::Result<UnixStream> + Send>>,
    framing: Framing,
    frame_buf: Vec<u8>,
}

impl fmt::Debug for UnixStreamSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnixStreamSender")
            .field("connected", &self.stream.is_some())
            .field("reconnectable", &self.dial.is_some())
            .field("framing", &self.framing)
            .finish()
    }
}

impl UnixStreamSender {
    /// Opens a Unix domain stream and retains its path for reconnection.
    ///
    /// # Errors
    ///
    /// Returns the initial connection error.
    pub fn connect(path: impl AsRef<Path>, framing: Framing) -> io::Result<Self> {
        let path = path.as_ref().to_owned();
        Self::connect_with(framing, move || UnixStream::connect(&path))
    }

    /// Calls `dial` to open a Unix stream now and on the next send after a write or flush error.
    ///
    /// # Errors
    ///
    /// Returns the initial dial error.
    pub fn connect_with<F>(framing: Framing, mut dial: F) -> io::Result<Self>
    where
        F: FnMut() -> io::Result<UnixStream> + Send + 'static,
    {
        let stream = dial()?;
        Ok(Self {
            dial: Some(Box::new(dial)),
            ..Self::from_stream(stream, framing)
        })
    }

    /// Creates a Unix stream sender that calls `dial` on the first send and on reconnects after
    /// errors.
    ///
    /// Unlike [`Self::connect_with`], this does not open a connection during construction.
    pub fn from_dialer<F>(framing: Framing, dial: F) -> Self
    where
        F: FnMut() -> io::Result<UnixStream> + Send + 'static,
    {
        Self {
            stream: None,
            dial: Some(Box::new(dial)),
            framing,
            frame_buf: Vec::new(),
        }
    }

    /// Wraps an open stream for framed delivery without reconnection.
    pub const fn from_stream(stream: UnixStream, framing: Framing) -> Self {
        Self {
            stream: Some(stream),
            dial: None,
            framing,
            frame_buf: Vec::new(),
        }
    }

    /// Returns the framing used for subsequent messages.
    pub const fn framing(&self) -> Framing {
        self.framing
    }

    /// Configures the framing used for subsequent messages.
    pub fn with_framing(mut self, framing: Framing) -> Self {
        self.framing = framing;
        self
    }

    /// Writes one frame, reconnecting first if the previous stream failed.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidInput`] for an empty octet-counting message.
    /// Returns connection or write errors, or a broken-pipe error if reconnection is unavailable.
    /// A failed write drops the stream without replaying the possibly partial frame.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        encode_frame(&mut self.frame_buf, self.framing, message)?;
        let stream = match &mut self.stream {
            Some(stream) => stream,
            slot @ None => {
                let dial = self.dial.as_mut().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "stream disconnected")
                })?;
                slot.insert(dial()?)
            }
        };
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
    /// Connects to a Unix socket, using NUL framing when the receiver requires a stream.
    ///
    /// Common local paths include `/dev/log` (Linux) and `/var/run/log` (BSD).
    ///
    /// # Errors
    ///
    /// Returns the socket error if the connection fails.
    pub fn unix(path: impl AsRef<Path>) -> io::Result<Self> {
        match UnixDatagramSender::connect(&path) {
            Ok(sender) => Ok(Self::UnixDatagram(sender)),
            Err(err) if err.raw_os_error() == Some(libc::EPROTOTYPE) => {
                UnixStreamSender::connect(path, Framing::Nul).map(Self::UnixStream)
            }
            Err(err) => Err(err),
        }
    }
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
