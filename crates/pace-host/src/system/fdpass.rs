//! Messages over a Unix socket that carry open files with them
//! (`SCM_RIGHTS`), and who is at the other end, which the kernel says and
//! the other end cannot.
//!
//! A message is some bytes and up to `MAX_FDS` descriptors, sent with
//! one `sendmsg` and read with one `recvmsg`. On a `SOCK_SEQPACKET`
//! socket (the keeper's) that is one message; on a stream it is used only
//! for a first message of a known size.

#[cfg(target_os = "linux")]
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::{io, os::fd::AsRawFd, os::unix::net::UnixStream};

#[cfg(target_os = "linux")]
/// The most descriptors one message carries: a framebuffer per screen
/// and a pointer per screen, with room to spare.
pub const MAX_FDS: usize = 32;

#[cfg(target_os = "linux")]
/// Sends `bytes` with `fds` attached.
pub fn send(socket: RawFd, bytes: &[u8], fds: &[RawFd]) -> io::Result<()> {
    if fds.len() > MAX_FDS {
        return Err(io::Error::other("too many files for one message"));
    }
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr() as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // Room for the header and MAX_FDS descriptors, aligned as the kernel
    // wants a control buffer.
    let mut control = [0u64; 24];
    // SAFETY: an all-zero msghdr is valid; the pointers set below outlive
    // the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !fds.is_empty() {
        let bytes = std::mem::size_of_val(fds);
        // SAFETY: CMSG_SPACE and CMSG_LEN are arithmetic on their
        // argument.
        let (space, len) =
            unsafe { (libc::CMSG_SPACE(bytes as u32), libc::CMSG_LEN(bytes as u32)) };
        debug_assert!(space as usize <= std::mem::size_of_val(&control));
        msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = space as _;
        // SAFETY: the control buffer is large enough for one header and
        // `fds`, checked above; CMSG_FIRSTHDR points into it.
        unsafe {
            let header = libc::CMSG_FIRSTHDR(&msg);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = len as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr() as *const u8,
                libc::CMSG_DATA(header),
                bytes,
            );
        }
    }
    loop {
        // SAFETY: `msg` points at buffers that live until the call
        // returns.
        let sent = unsafe { libc::sendmsg(socket, &msg, libc::MSG_NOSIGNAL) };
        if sent >= 0 {
            return if sent as usize == bytes.len() {
                Ok(())
            } else {
                Err(io::Error::other("a message was cut short"))
            };
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

#[cfg(target_os = "linux")]
/// Reads one message into `buf`: how many bytes, and the descriptors that
/// came with it. Zero bytes and no descriptors is the end.
pub fn recv(socket: RawFd, buf: &mut [u8]) -> io::Result<(usize, Vec<OwnedFd>)> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr() as *mut libc::c_void,
        iov_len: buf.len(),
    };
    let mut control = [0u64; 24];
    // SAFETY: an all-zero msghdr is valid; the pointers set below outlive
    // the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = std::mem::size_of_val(&control) as _;
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_CMSG_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = 0;
    let got = loop {
        // SAFETY: `msg` points at buffers that live until the call
        // returns.
        let got = unsafe { libc::recvmsg(socket, &mut msg, flags) };
        if got >= 0 {
            break got as usize;
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    };
    let mut fds = Vec::new();
    // SAFETY: the kernel filled the control buffer up to msg_controllen;
    // the CMSG macros walk only that. Every descriptor found is a new one
    // this process owns.
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&msg);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(header);
                let bytes = (*header).cmsg_len as usize - (data as usize - header as usize);
                for i in 0..bytes / size_of::<RawFd>() {
                    let mut fd: RawFd = -1;
                    std::ptr::copy_nonoverlapping(
                        data.add(i * size_of::<RawFd>()),
                        &mut fd as *mut RawFd as *mut u8,
                        size_of::<RawFd>(),
                    );
                    if fd >= 0 {
                        fds.push(OwnedFd::from_raw_fd(fd));
                    }
                }
            }
            header = libc::CMSG_NXTHDR(&msg, header);
        }
    }
    if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
        return Err(io::Error::other(
            "a message or the files with it did not fit",
        ));
    }
    #[cfg(not(target_os = "linux"))]
    for fd in &fds {
        // SAFETY: fcntl on a descriptor this process owns.
        unsafe {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    Ok((got, fds))
}

/// The user at the other end of a connected Unix socket, as the kernel
/// recorded it when the connection was made. For a socket this process
/// connected, that is whoever was listening.
pub fn peer_uid(socket: &impl AsRawFd) -> io::Result<u32> {
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `cred` and `len` are valid for the call, and `len` is
        // the size of `cred`.
        let r = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut libc::ucred as *mut libc::c_void,
                &mut len,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (mut uid, mut gid) = (u32::MAX, u32::MAX);
        // SAFETY: both out-pointers are valid for the call.
        let r = unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
}

/// Connects to a helper's socket and checks that `uid` is at the other
/// end, so a socket some other account put there is refused before a
/// byte is sent.
pub fn connect_to(path: &std::path::Path, uid: u32) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    let peer = peer_uid(&stream)?;
    if peer != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is held by user {peer}, not by user {uid}",
                path.display()
            ),
        ));
    }
    Ok(stream)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Seek, Write};

    #[test]
    fn a_message_arrives_with_its_files_and_the_peer_is_named() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut file = tempfile();
        file.write_all(b"pixels").unwrap();
        send(a.as_raw_fd(), b"hello", &[file.as_raw_fd()]).unwrap();
        let mut buf = [0u8; 16];
        let (n, fds) = recv(b.as_raw_fd(), &mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello");
        assert_eq!(fds.len(), 1);
        let mut got = std::fs::File::from(fds.into_iter().next().unwrap());
        got.rewind().unwrap();
        let mut text = String::new();
        got.read_to_string(&mut text).unwrap();
        assert_eq!(text, "pixels");
        assert_eq!(peer_uid(&a).unwrap(), crate::system::my_uid());
    }

    fn tempfile() -> std::fs::File {
        let path = std::env::temp_dir().join(format!("pace-fdpass-{}", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let _ = std::fs::remove_file(&path);
        file
    }
}
