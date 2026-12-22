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

use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;

use rustix::fs;
use rustix::fs::MemfdFlags;
use rustix::fs::SealFlags;
use rustix::io::retry_on_intr;
use rustix::net;
use rustix::net::SendAncillaryBuffer;
use rustix::net::SendAncillaryMessage;
use rustix::net::SendFlags;
use rustix::net::SocketAddrUnix;

pub fn send_large_payload(
    socket: &UnixDatagram,
    socket_path: &Path,
    payload: &[u8],
) -> io::Result<()> {
    let address = SocketAddrUnix::new(socket_path)?;
    let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
    let entry = File::from(retry_on_intr(|| {
        fs::memfd_create(c"logforth-journald", flags)
    })?);
    entry.write_all_at(payload, 0)?;
    let seals = SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL;
    retry_on_intr(|| fs::fcntl_add_seals(&entry, seals))?;

    // journald accepts exactly one sealed descriptor with an empty datagram body.
    let descriptors = [entry.as_fd()];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&descriptors)) {
        return Err(io::Error::other(
            "failed to attach journal entry descriptor",
        ));
    }

    retry_on_intr(|| net::sendmsg_addr(socket, &address, &[], &mut control, SendFlags::NOSIGNAL))?;
    Ok(())
}
