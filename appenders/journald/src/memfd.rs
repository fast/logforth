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
use std::mem;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;

#[repr(C)]
struct Rights {
    header: libc::cmsghdr,
    fd: RawFd,
}

// Only the final control message can omit trailing alignment padding.
// SAFETY: A single descriptor and its header fit in a c_uint.
const RIGHTS_LEN: usize = unsafe { libc::CMSG_LEN(size_of::<RawFd>() as _) as usize };
const _: () = assert!(mem::offset_of!(Rights, fd) + size_of::<RawFd>() == RIGHTS_LEN);

pub fn send_large_payload(
    socket: &UnixDatagram,
    socket_path: &Path,
    payload: &[u8],
) -> io::Result<()> {
    // Call the kernel directly to support glibc versions before 2.27.
    let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
    // SAFETY: The syscall takes a NUL-terminated name and unsigned flags, and returns an int fd.
    let fd = retry(|| unsafe {
        libc::syscall(libc::SYS_memfd_create, c"logforth-journald".as_ptr(), flags) as RawFd
    })?;
    // SAFETY: A successful memfd_create transfers ownership of a fresh descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    file.write_all_at(payload, 0)?;

    let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
    // SAFETY: F_ADD_SEALS takes an integer mask and file owns the descriptor.
    retry(|| unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) })?;

    // SAFETY: These C structures contain only integers and raw pointers. A zeroed
    // iovec count leaves the datagram body empty, as required by journald.
    let (mut address, mut rights, mut message): (libc::sockaddr_un, Rights, libc::msghdr) =
        unsafe { mem::zeroed() };
    address.sun_family = libc::AF_UNIX as _;
    let path = socket_path.as_os_str().as_bytes();
    if path.len() >= address.sun_path.len() {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    for (slot, &byte) in address.sun_path.iter_mut().zip(path) {
        *slot = byte as _;
    }

    rights.header.cmsg_level = libc::SOL_SOCKET;
    rights.header.cmsg_type = libc::SCM_RIGHTS;
    rights.header.cmsg_len = RIGHTS_LEN as _;
    rights.fd = file.as_raw_fd();

    message.msg_name = (&raw mut address).cast();
    message.msg_namelen = (mem::offset_of!(libc::sockaddr_un, sun_path) + path.len() + 1) as _;
    message.msg_control = (&raw mut rights).cast();
    message.msg_controllen = RIGHTS_LEN as _;

    // SAFETY: The validated path fits with its terminator. Both buffers and the
    // file remain live across retries. An empty datagram returns zero on success.
    retry(|| unsafe {
        libc::sendmsg(socket.as_raw_fd(), &raw const message, libc::MSG_NOSIGNAL) as _
    })?;
    Ok(())
}

fn retry(mut call: impl FnMut() -> libc::c_int) -> io::Result<libc::c_int> {
    loop {
        let result = call();
        if result != -1 {
            return Ok(result);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
