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
use std::os::unix::net::UnixDatagram;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

/// Record boundaries for syslog stream transports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
        let mut last_error = None;
        for addr in remote.to_socket_addrs()? {
            let local = if addr.is_ipv4() {
                SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
            } else {
                SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
            };
            match Self::bind_connect(local, addr) {
                Ok(sender) => return Ok(sender),
                Err(err) => last_error = Some(err),
            }
        }
        Err(last_error.unwrap_or_else(no_addresses))
    }

    /// Binds to a local address and connects to a remote receiver.
    ///
    /// # Errors
    ///
    /// Returns the resolution, bind, or connect error.
    pub fn bind_connect(local: impl ToSocketAddrs, remote: impl ToSocketAddrs) -> io::Result<Self> {
        let socket = UdpSocket::bind(local)?;
        socket.connect(remote)?;
        Ok(Self::from_socket(socket))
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

fn encode_frame(buf: &mut Vec<u8>, framing: Framing, message: &[u8]) {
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
}

/// A framed TCP stream sender.
#[derive(Debug)]
pub struct TcpSender {
    stream: Option<TcpStream>,
    addrs: Option<Box<[SocketAddr]>>,
    framing: Framing,
    frame_buf: Vec<u8>,
}

impl TcpSender {
    /// Opens a TCP stream and retains the resolved addresses for reconnection.
    ///
    /// # Errors
    ///
    /// Returns the initial connection error.
    pub fn connect(addr: impl ToSocketAddrs, framing: Framing) -> io::Result<Self> {
        let addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(no_addresses());
        }
        let stream = TcpStream::connect(addrs.as_slice())?;
        Ok(Self {
            addrs: Some(addrs.into_boxed_slice()),
            ..Self::from_stream(stream, framing)
        })
    }

    /// Wraps an open stream for framed delivery without reconnection.
    pub const fn from_stream(stream: TcpStream, framing: Framing) -> Self {
        Self {
            stream: Some(stream),
            addrs: None,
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
                let addrs = self.addrs.as_deref().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "stream disconnected")
                })?;
                slot.insert(TcpStream::connect(addrs)?)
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

type Writer = Box<dyn Write + Send>;
type Handshake = Box<dyn FnMut(TcpStream) -> io::Result<Writer> + Send>;

/// A framed syslog sender for TLS over TCP.
pub struct TcpTlsSender {
    stream: Option<Writer>,
    addrs: Option<Box<[SocketAddr]>>,
    handshake: Option<Handshake>,
    framing: Framing,
    frame_buf: Vec<u8>,
}

impl fmt::Debug for TcpTlsSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TcpTlsSender")
            .field("connected", &self.stream.is_some())
            .field("reconnectable", &self.handshake.is_some())
            .field("framing", &self.framing)
            .finish()
    }
}

impl TcpTlsSender {
    /// Resolves the collector address once, connects a TCP stream, and passes it to
    /// `handshake` to establish TLS using the caller's TLS library. Framing defaults to
    /// RFC 5425 §4.3 octet counting. After a write or flush error, the next send opens
    /// another TCP connection using the retained addresses and calls `handshake` again.
    ///
    /// # Errors
    ///
    /// Returns an address resolution, TCP connection, or TLS handshake error.
    ///
    /// # Examples
    ///
    /// With an application-configured rustls client:
    ///
    /// ```rust,ignore
    /// use std::io;
    /// use std::sync::Arc;
    ///
    /// use logforth_syslog::TcpTlsSender;
    /// use rustls::pki_types::ServerName;
    /// use rustls::{ClientConfig, ClientConnection, StreamOwned};
    ///
    /// fn connect(config: Arc<ClientConfig>) -> io::Result<TcpTlsSender> {
    ///     let name = ServerName::try_from("logs.example.com").map_err(io::Error::other)?;
    ///     TcpTlsSender::connect("logs.example.com:6514", move |mut tcp| {
    ///         tcp.set_nodelay(true)?;
    ///         let mut conn = ClientConnection::new(Arc::clone(&config), name.clone())
    ///             .map_err(io::Error::other)?;
    ///         conn.complete_io(&mut tcp)?;
    ///         Ok(StreamOwned::new(conn, tcp))
    ///     })
    /// }
    /// ```
    ///
    /// With a native-tls connector:
    ///
    /// ```rust,ignore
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
        let addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(no_addresses());
        }
        let tcp = TcpStream::connect(addrs.as_slice())?;
        let tls = handshake(tcp)?;
        Ok(Self {
            addrs: Some(addrs.into_boxed_slice()),
            handshake: Some(Box::new(move |tcp| Ok(Box::new(handshake(tcp)?)))),
            ..Self::from_stream(tls, Framing::OctetCounting)
        })
    }

    /// Wraps an open TLS stream for framed delivery without reconnection.
    pub fn from_stream<S: Write + Send + 'static>(stream: S, framing: Framing) -> Self {
        Self {
            stream: Some(Box::new(stream)),
            addrs: None,
            handshake: None,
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
                let Some((addrs, handshake)) = self.addrs.as_deref().zip(self.handshake.as_mut())
                else {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "stream disconnected",
                    ));
                };
                slot.insert(handshake(TcpStream::connect(addrs)?)?)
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

/// A Unix datagram sender that resolves the receiver path on each send.
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixDatagramSender {
    socket: UnixDatagram,
    path: PathBuf,
}

#[cfg(unix)]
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
#[cfg(unix)]
#[derive(Debug)]
pub struct UnixStreamSender {
    stream: Option<UnixStream>,
    path: Option<PathBuf>,
    framing: Framing,
    frame_buf: Vec<u8>,
}

#[cfg(unix)]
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
    /// Connects to a Unix socket, using LF framing when the receiver requires a stream.
    ///
    /// # Errors
    ///
    /// Returns the socket error if the connection fails.
    #[cfg(unix)]
    pub fn unix(path: impl AsRef<Path>) -> io::Result<Self> {
        match UnixDatagramSender::connect(&path) {
            Ok(sender) => Ok(Self::UnixDatagram(sender)),
            Err(err) if err.raw_os_error() == Some(libc::EPROTOTYPE) => {
                UnixStreamSender::connect(path, Framing::LineFeed).map(Self::UnixStream)
            }
            Err(err) => Err(err),
        }
    }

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

    /// Sets stream framing. Datagram transports retain their native message boundaries.
    pub fn set_framing(&mut self, framing: Framing) {
        match self {
            Self::Udp(_) => (),
            Self::Tcp(s) => s.set_framing(framing),
            Self::TcpTls(s) => s.set_framing(framing),
            #[cfg(unix)]
            Self::UnixDatagram(_) => (),
            #[cfg(unix)]
            Self::UnixStream(s) => s.set_framing(framing),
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

#[cfg(unix)]
impl From<UnixDatagramSender> for Sender {
    fn from(sender: UnixDatagramSender) -> Self {
        Self::UnixDatagram(sender)
    }
}

impl From<TcpSender> for Sender {
    fn from(sender: TcpSender) -> Self {
        Self::Tcp(sender)
    }
}

#[cfg(unix)]
impl From<UnixStreamSender> for Sender {
    fn from(sender: UnixStreamSender) -> Self {
        Self::UnixStream(sender)
    }
}
