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
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;
use std::net::TcpStream;
use std::net::ToSocketAddrs;
use std::net::UdpSocket;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use self::unix::UnixDatagramSender;
#[cfg(unix)]
pub use self::unix::UnixStreamSender;

/// Record boundaries for syslog stream transports (RFC 6587 / RFC 5425).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Framing {
    /// Replaces CR and LF bytes with spaces and appends LF.
    #[default]
    LineFeed,
    /// Replaces CR and LF bytes with spaces and appends CRLF.
    CarriageReturnLineFeed,
    /// Replaces NUL bytes with spaces and appends NUL.
    Nul,
    /// Prefixes the unchanged message with its decimal byte count and a space.
    OctetCounting,
}

/// A connected UDP syslog sender.
#[derive(Debug)]
pub struct UdpSender {
    socket: UdpSocket,
}

impl UdpSender {
    /// Connects to the first candidate that succeeds using a matching wildcard bind address.
    ///
    /// # Errors
    ///
    /// Returns a resolution error, the last socket error, or invalid input for an empty address
    /// list.
    pub fn connect(remote: impl ToSocketAddrs) -> io::Result<Self> {
        let candidates = remote.to_socket_addrs()?.map(|addr| {
            let local = if addr.is_ipv4() {
                SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
            } else {
                SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
            };
            (local, addr)
        });
        Self::connect_first(candidates)
    }

    /// Tries each local address in order until a socket binds and connects to a remote address.
    ///
    /// # Errors
    ///
    /// Returns a resolution error, the last socket error, or invalid input for an empty address
    /// list.
    pub fn bind_connect(local: impl ToSocketAddrs, remote: impl ToSocketAddrs) -> io::Result<Self> {
        let locals = local.to_socket_addrs()?;
        let remotes: Vec<_> = remote.to_socket_addrs()?.collect();
        if remotes.is_empty() {
            return Err(no_addresses());
        }
        Self::connect_first(locals.map(|addr| (addr, remotes.as_slice())))
    }

    /// Connects an IPv4 broadcast socket to the given destination port.
    ///
    /// # Errors
    ///
    /// Returns the socket setup error.
    pub fn broadcast(port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_broadcast(true)?;
        socket.connect((Ipv4Addr::BROADCAST, port))?;
        Ok(Self::from_socket(socket))
    }

    /// Wraps a caller-supplied connected socket.
    pub const fn from_socket(socket: UdpSocket) -> Self {
        Self { socket }
    }

    /// Sends one message as a single datagram.
    ///
    /// # Errors
    ///
    /// Returns the socket error or a write-zero error for a short send.
    pub fn send(&self, message: &[u8]) -> io::Result<()> {
        check_datagram(self.socket.send(message)?, message.len())
    }

    fn connect_first<A: ToSocketAddrs>(
        candidates: impl Iterator<Item = (SocketAddr, A)>,
    ) -> io::Result<Self> {
        let mut last_error = None;
        for (local, remote) in candidates {
            let result = UdpSocket::bind(local).and_then(|socket| {
                socket.connect(remote)?;
                Ok(Self::from_socket(socket))
            });
            match result {
                Ok(sender) => return Ok(sender),
                Err(err) => last_error = Some(err),
            }
        }
        Err(last_error.unwrap_or_else(no_addresses))
    }
}

fn no_addresses() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "no socket addresses resolved")
}

fn check_datagram(written: usize, len: usize) -> io::Result<()> {
    if written == len {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "incomplete datagram",
        ))
    }
}

fn encode_frame(buf: &mut Vec<u8>, framing: Framing, message: &[u8]) -> io::Result<()> {
    if framing == Framing::OctetCounting && message.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "octet-counting framing requires a non-empty message",
        ));
    }
    buf.clear();
    match framing {
        Framing::OctetCounting => {
            let mut len = message.len();
            loop {
                buf.push(b'0' + (len % 10) as u8);
                len /= 10;
                if len == 0 {
                    break;
                }
            }
            buf.reverse();
            buf.push(b' ');
            buf.extend_from_slice(message);
        }
        Framing::Nul => {
            buf.extend(message.iter().map(|&b| if b == 0 { b' ' } else { b }));
            buf.push(0);
        }
        Framing::LineFeed | Framing::CarriageReturnLineFeed => {
            buf.extend(
                message
                    .iter()
                    .map(|&b| if matches!(b, b'\r' | b'\n') { b' ' } else { b }),
            );
            if framing == Framing::CarriageReturnLineFeed {
                buf.push(b'\r');
            }
            buf.push(b'\n');
        }
    }
    Ok(())
}

struct FramedStream<S> {
    stream: Option<S>,
    dial: Option<Box<dyn FnMut() -> io::Result<S> + Send>>,
    framing: Framing,
    frame_buf: Vec<u8>,
}

impl<S: Write> FramedStream<S> {
    fn connect_with<F>(framing: Framing, mut dial: F) -> io::Result<Self>
    where
        F: FnMut() -> io::Result<S> + Send + 'static,
    {
        let stream = dial()?;
        Ok(Self {
            dial: Some(Box::new(dial)),
            ..Self::from_stream(stream, framing)
        })
    }

    fn from_dialer<F>(framing: Framing, dial: F) -> Self
    where
        F: FnMut() -> io::Result<S> + Send + 'static,
    {
        Self {
            stream: None,
            dial: Some(Box::new(dial)),
            framing,
            frame_buf: Vec::new(),
        }
    }

    const fn from_stream(stream: S, framing: Framing) -> Self {
        Self {
            stream: Some(stream),
            dial: None,
            framing,
            frame_buf: Vec::new(),
        }
    }

    const fn framing(&self) -> Framing {
        self.framing
    }

    fn with_framing(mut self, framing: Framing) -> Self {
        self.framing = framing;
        self
    }

    fn send(&mut self, message: &[u8], flush_after_write: bool) -> io::Result<()> {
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
        if flush_after_write {
            return self.flush();
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(stream) = &mut self.stream
            && let Err(err) = stream.flush()
        {
            self.stream = None;
            return Err(err);
        }
        Ok(())
    }

    fn fmt_debug(&self, name: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(name)
            .field("connected", &self.stream.is_some())
            .field("reconnectable", &self.dial.is_some())
            .field("framing", &self.framing)
            .finish()
    }
}

/// A framed TCP stream sender.
pub struct TcpSender {
    inner: FramedStream<TcpStream>,
}

impl fmt::Debug for TcpSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt_debug("TcpSender", f)
    }
}

impl TcpSender {
    /// Opens a TCP stream and retains the resolved addresses for reconnection.
    ///
    /// # Errors
    ///
    /// Returns an address resolution or connection error.
    pub fn connect(addr: impl ToSocketAddrs, framing: Framing) -> io::Result<Self> {
        let addrs: Box<[SocketAddr]> = addr.to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(no_addresses());
        }
        Self::connect_with(framing, move || TcpStream::connect(&*addrs))
    }

    /// Calls `dial` to open a TCP stream now and on the next send after a write or flush error.
    ///
    /// The dialer can set timeouts or socket options, or resolve the address on each connection.
    ///
    /// # Errors
    ///
    /// Returns the initial dial error.
    pub fn connect_with<F>(framing: Framing, dial: F) -> io::Result<Self>
    where
        F: FnMut() -> io::Result<TcpStream> + Send + 'static,
    {
        Ok(Self {
            inner: FramedStream::connect_with(framing, dial)?,
        })
    }

    /// Creates a TCP sender that calls `dial` on the first send and on reconnects after errors.
    ///
    /// Unlike [`Self::connect_with`], this does not open a connection during construction.
    pub fn from_dialer<F>(framing: Framing, dial: F) -> Self
    where
        F: FnMut() -> io::Result<TcpStream> + Send + 'static,
    {
        Self {
            inner: FramedStream::from_dialer(framing, dial),
        }
    }

    /// Wraps an open stream for framed delivery without reconnection.
    pub const fn from_stream(stream: TcpStream, framing: Framing) -> Self {
        Self {
            inner: FramedStream::from_stream(stream, framing),
        }
    }

    /// Returns the framing used for subsequent messages.
    pub const fn framing(&self) -> Framing {
        self.inner.framing()
    }

    /// Configures the framing used for subsequent messages.
    pub fn with_framing(self, framing: Framing) -> Self {
        Self {
            inner: self.inner.with_framing(framing),
        }
    }

    /// Writes one frame, reconnecting first if the previous stream failed.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidInput`] for an empty octet-counting message.
    /// Returns connection or write errors, or a broken-pipe error if reconnection is unavailable.
    /// A failed write drops the stream without replaying the possibly partial frame.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.inner.send(message, false)
    }

    /// Flushes the current stream, if connected.
    ///
    /// # Errors
    ///
    /// Returns the flush error and drops the failed stream.
    pub fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

type Writer = Box<dyn Write + Send>;

/// A framed syslog sender for TLS over TCP.
///
/// [RFC 5425 §4.4](https://datatracker.ietf.org/doc/html/rfc5425#section-4.4) requires sending
/// a TLS `close_notify` alert before closing the session. This sender stores a type-erased
/// [`Write`] stream and drops it on shutdown or after a write or flush failure; if the stream
/// does not send `close_notify` on drop (for example, `rustls::StreamOwned`), wrap it in a type
/// whose [`Drop`] implementation queues and flushes the alert (best effort because [`Drop`]
/// cannot return errors).
pub struct TcpTlsSender {
    inner: FramedStream<Writer>,
}

impl fmt::Debug for TcpTlsSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt_debug("TcpTlsSender", f)
    }
}

impl TcpTlsSender {
    /// Resolves the collector address once, connects a TCP stream, and passes it to `handshake` to
    /// establish TLS.
    ///
    /// Framing defaults to RFC 5425 §4.3 octet counting. After a write or flush error, the next
    /// send opens another TCP connection using the retained addresses and calls `handshake` again.
    ///
    /// # Errors
    ///
    /// Returns an address resolution, TCP connection, or TLS handshake error.
    ///
    /// # Examples
    ///
    /// With a `rustls` client wrapped to send `close_notify` on drop:
    ///
    /// ```ignore
    /// use std::io;
    /// use std::io::Write;
    /// use std::net::TcpStream;
    /// use std::sync::Arc;
    /// use std::time::Duration;
    ///
    /// use logforth_syslog::TcpTlsSender;
    /// use rustls::ClientConfig;
    /// use rustls::ClientConnection;
    /// use rustls::StreamOwned;
    /// use rustls::pki_types::ServerName;
    ///
    /// struct TlsWriter(StreamOwned<ClientConnection, TcpStream>);
    ///
    /// impl Write for TlsWriter {
    ///     fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
    ///         self.0.write(buf)
    ///     }
    ///
    ///     fn flush(&mut self) -> io::Result<()> {
    ///         self.0.flush()
    ///     }
    /// }
    ///
    /// impl Drop for TlsWriter {
    ///     fn drop(&mut self) {
    ///         self.0.conn.send_close_notify();
    ///         let _ = self.0.flush();
    ///     }
    /// }
    ///
    /// fn connect(config: Arc<ClientConfig>) -> io::Result<TcpTlsSender> {
    ///     let name = ServerName::try_from("logs.example.com").map_err(io::Error::other)?;
    ///     TcpTlsSender::connect("logs.example.com:6514", move |mut tcp| {
    ///         tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
    ///         let mut conn = ClientConnection::new(Arc::clone(&config), name.clone())
    ///             .map_err(io::Error::other)?;
    ///         conn.complete_io(&mut tcp)?;
    ///         Ok(TlsWriter(StreamOwned::new(conn, tcp)))
    ///     })
    /// }
    /// ```
    ///
    /// With a `native-tls` connector (wrap the returned `TlsStream` and call `shutdown()` in
    /// `Drop` for explicit TLS shutdown):
    ///
    /// ```ignore
    /// use std::io;
    ///
    /// use logforth_syslog::TcpTlsSender;
    /// use native_tls::TlsConnector;
    ///
    /// fn connect(connector: TlsConnector) -> io::Result<TcpTlsSender> {
    ///     TcpTlsSender::connect("logs.example.com:6514", move |tcp| {
    ///         connector.connect("logs.example.com", tcp).map_err(io::Error::other)
    ///     })
    /// }
    /// ```
    pub fn connect<S, F>(addr: impl ToSocketAddrs, mut handshake: F) -> io::Result<Self>
    where
        S: Write + Send + 'static,
        F: FnMut(TcpStream) -> io::Result<S> + Send + 'static,
    {
        let addrs: Box<[SocketAddr]> = addr.to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(no_addresses());
        }
        Self::connect_with(Framing::OctetCounting, move || {
            handshake(TcpStream::connect(&*addrs)?)
        })
    }

    /// Calls `dial` to establish TLS now and on the next send after a write or flush error.
    ///
    /// The dialer can set timeouts or socket options, or resolve the address on each connection.
    ///
    /// # Errors
    ///
    /// Returns the initial dial error.
    pub fn connect_with<S, F>(framing: Framing, mut dial: F) -> io::Result<Self>
    where
        S: Write + Send + 'static,
        F: FnMut() -> io::Result<S> + Send + 'static,
    {
        Ok(Self {
            inner: FramedStream::connect_with(framing, move || Ok(Box::new(dial()?) as Writer))?,
        })
    }

    /// Creates a TLS sender that calls `dial` on the first send and on reconnects after errors.
    ///
    /// Unlike [`Self::connect_with`], this does not open a connection during construction.
    pub fn from_dialer<S, F>(framing: Framing, mut dial: F) -> Self
    where
        S: Write + Send + 'static,
        F: FnMut() -> io::Result<S> + Send + 'static,
    {
        Self {
            inner: FramedStream::from_dialer(framing, move || Ok(Box::new(dial()?) as Writer)),
        }
    }

    /// Wraps an open TLS stream for framed delivery without reconnection.
    pub fn from_stream<S: Write + Send + 'static>(stream: S, framing: Framing) -> Self {
        Self {
            inner: FramedStream::from_stream(Box::new(stream), framing),
        }
    }

    /// Returns the framing used for subsequent messages.
    pub const fn framing(&self) -> Framing {
        self.inner.framing()
    }

    /// Configures the framing used for subsequent messages.
    pub fn with_framing(self, framing: Framing) -> Self {
        Self {
            inner: self.inner.with_framing(framing),
        }
    }

    /// Writes and flushes one frame, reconnecting first if the previous stream failed.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidInput`] for an empty octet-counting message.
    /// Returns a connection, handshake, write, or flush error, or a broken-pipe error if
    /// reconnection is unavailable. A failed write or flush drops the stream without replaying
    /// the message.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.inner.send(message, true)
    }

    /// Flushes the current stream, if connected.
    ///
    /// # Errors
    ///
    /// Returns the flush error and drops the failed stream.
    pub fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A syslog wire transport.
#[derive(Debug)]
#[non_exhaustive]
pub enum Sender {
    /// Connected UDP socket.
    Udp(UdpSender),
    /// Framed TCP socket.
    Tcp(TcpSender),
    /// Framed TLS session over TCP.
    TcpTls(TcpTlsSender),
    /// Unix domain datagram socket.
    #[cfg(unix)]
    UnixDatagram(UnixDatagramSender),
    /// Framed Unix domain stream socket.
    #[cfg(unix)]
    UnixStream(UnixStreamSender),
}

impl Sender {
    /// Sends a formatted syslog message.
    ///
    /// # Errors
    ///
    /// Returns the underlying transport error.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        match self {
            Self::Udp(s) => s.send(message),
            Self::Tcp(s) => s.send(message),
            Self::TcpTls(s) => s.send(message),
            #[cfg(unix)]
            Self::UnixStream(s) => s.send(message),
            #[cfg(unix)]
            Self::UnixDatagram(s) => s.send(message),
        }
    }

    /// Flushes the stream transport, if present.
    ///
    /// # Errors
    ///
    /// Returns the underlying stream flush error.
    pub fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Udp(_) => Ok(()),
            Self::Tcp(s) => s.flush(),
            Self::TcpTls(s) => s.flush(),
            #[cfg(unix)]
            Self::UnixDatagram(_) => Ok(()),
            #[cfg(unix)]
            Self::UnixStream(s) => s.flush(),
        }
    }

    /// Returns the stream framing, or `None` for datagram transports.
    pub const fn framing(&self) -> Option<Framing> {
        match self {
            Self::Udp(_) => None,
            Self::Tcp(s) => Some(s.framing()),
            Self::TcpTls(s) => Some(s.framing()),
            #[cfg(unix)]
            Self::UnixDatagram(_) => None,
            #[cfg(unix)]
            Self::UnixStream(s) => Some(s.framing()),
        }
    }

    /// Configures stream framing. Datagram transports retain their native message boundaries.
    pub fn with_framing(self, framing: Framing) -> Self {
        match self {
            Self::Udp(s) => Self::Udp(s),
            Self::Tcp(s) => Self::Tcp(s.with_framing(framing)),
            Self::TcpTls(s) => Self::TcpTls(s.with_framing(framing)),
            #[cfg(unix)]
            Self::UnixDatagram(s) => Self::UnixDatagram(s),
            #[cfg(unix)]
            Self::UnixStream(s) => Self::UnixStream(s.with_framing(framing)),
        }
    }
}

impl From<UdpSender> for Sender {
    fn from(sender: UdpSender) -> Self {
        Self::Udp(sender)
    }
}

impl From<TcpTlsSender> for Sender {
    fn from(sender: TcpTlsSender) -> Self {
        Self::TcpTls(sender)
    }
}

impl From<TcpSender> for Sender {
    fn from(sender: TcpSender) -> Self {
        Self::Tcp(sender)
    }
}
