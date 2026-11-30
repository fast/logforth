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

use std::path::Path;

use logforth_core::Error;
use logforth_syslog::Framing;
use logforth_syslog::Sender;
use logforth_syslog::UnixDatagramSender;
use logforth_syslog::UnixStreamSender;

use crate::SocketSyslogBuilder;
use crate::socket::make_sender_error;

pub(super) fn is_unix_sender(sender: &Sender) -> bool {
    matches!(sender, Sender::UnixDatagram(_) | Sender::UnixStream(_))
}

impl SocketSyslogBuilder {
    /// Connects to a local syslog socket, trying datagram delivery first.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn unix(path: impl AsRef<Path>) -> Result<Self, Error> {
        Sender::unix(path).map(Self::new).map_err(make_sender_error)
    }

    /// Connects to a local Unix datagram socket.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn unix_datagram(path: impl AsRef<Path>) -> Result<Self, Error> {
        UnixDatagramSender::connect(path)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Connects to a local Unix stream socket with line-feed framing.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn unix_stream(path: impl AsRef<Path>) -> Result<Self, Error> {
        UnixStreamSender::connect(path, Framing::LineFeed)
            .map(Self::new)
            .map_err(make_sender_error)
    }
}
