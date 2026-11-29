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

//! Large journal entries are sent over the socket with an empty payload and a single sealed
//! `memfd` file descriptor containing the literal journal entry data. See
//! [JOURNAL_NATIVE_PROTOCOL].
//!
//! [JOURNAL_NATIVE_PROTOCOL]: https://systemd.io/JOURNAL_NATIVE_PROTOCOL/

use std::fs::File;
use std::io;
use std::io::Write as _;
use std::mem;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::ptr;

pub fn send_large_payload(
    socket: &UnixDatagram,
    socket_path: &Path,
    payload: &[u8],
) -> io::Result<usize> {
    let mut mem = create_sealable()?;
    mem.write_all(payload)?;
    // Fully seal the memfd to signal journald that its backing data won't resize anymore
    // and is safe to mmap.
    seal_fully(mem.as_raw_fd())?;
    send_one_fd_to(socket, mem.as_raw_fd(), socket_path)
}

fn create(flags: libc::c_uint) -> io::Result<File> {
    let fd = memfd_create_syscall(flags);
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd as RawFd) })
    }
}

/// Invoke `SYS_memfd_create` directly so binaries built against older `glibc` (< 2.27) still work
/// on kernels supporting `memfd_create`.
///
/// See: <https://github.com/tokio-rs/tracing/issues/1879>
fn memfd_create_syscall(flags: libc::c_uint) -> libc::c_int {
    unsafe {
        libc::syscall(
            libc::SYS_memfd_create,
            c"logforth-journald".as_ptr() as *const libc::c_char,
            flags,
        ) as libc::c_int
    }
}

fn create_sealable() -> io::Result<File> {
    create(libc::MFD_ALLOW_SEALING | libc::MFD_CLOEXEC)
}

fn seal_fully(fd: RawFd) -> io::Result<()> {
    let all_seals =
        libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
    let result = unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, all_seals) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

const CMSG_BUFSIZE: usize = 64;

#[repr(C)]
union AlignedBuffer<T: Copy + Clone> {
    buffer: T,
    align: libc::cmsghdr,
}

fn send_one_fd_to(socket: &UnixDatagram, fd: RawFd, path: &Path) -> io::Result<usize> {
    let cmsg_space = unsafe { libc::CMSG_SPACE(mem::size_of::<RawFd>() as u32) } as usize;
    if cmsg_space > CMSG_BUFSIZE {
        return Err(io::Error::other(
            "cmsghdr buffer too small to hold a single fd",
        ));
    }

    let path_bytes = path.as_os_str().as_bytes();
    if path_bytes.is_empty() || path_bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "socket path must not be empty or contain NUL bytes",
        ));
    }

    let mut addr: libc::sockaddr_un = unsafe { mem::zeroed() };
    // Leave at least one trailing NUL byte in `sun_path`.
    if path_bytes.len() >= addr.sun_path.len() {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }

    addr.sun_family = libc::AF_UNIX as _;
    unsafe {
        ptr::copy_nonoverlapping(
            path_bytes.as_ptr(),
            addr.sun_path.as_mut_ptr().cast::<u8>(),
            path_bytes.len(),
        );
    }

    let mut msg: libc::msghdr = unsafe { mem::zeroed() };
    msg.msg_name = (&raw mut addr).cast::<libc::c_void>();
    msg.msg_namelen = mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    msg.msg_iov = ptr::null_mut();
    msg.msg_iovlen = 0;

    let mut cmsg_buffer = AlignedBuffer {
        buffer: [0u8; CMSG_BUFSIZE],
    };
    msg.msg_control = unsafe { cmsg_buffer.buffer.as_mut_ptr().cast::<libc::c_void>() };
    msg.msg_controllen = cmsg_space as _;

    let cmsg = unsafe { libc::CMSG_FIRSTHDR(&raw const msg) };
    if cmsg.is_null() {
        return Err(io::Error::other("control message buffer exhausted"));
    }

    unsafe {
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(mem::size_of::<RawFd>() as u32) as _;
        ptr::write_unaligned(libc::CMSG_DATA(cmsg).cast::<RawFd>(), fd);
    }

    loop {
        let result = unsafe { libc::sendmsg(socket.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if result >= 0 {
            return Ok(result as usize);
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINTR) {
            return Err(err);
        }
    }
}
