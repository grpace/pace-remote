//! The system service's keyboards, pointers and controllers at the
//! console, kept by the keeper.
//!
//! A program that opened `/dev/uinput` or `/dev/uhid` keeps what it opened
//! for as long as it likes: the kernel has no way to take it back when the
//! screen passes to another account. So the keeper never hands the service
//! either device. It opens one for each device the service makes, keeps
//! it, and gives the service one end of a socket instead: what the service
//! would have written to the device (events, a controller's reports) it
//! writes there, and the keeper writes it on, each time only while the
//! screen is the login screen, nobody's, or the owner's
//! ([`super::keeper`]'s rule, asked of the kernel and the login manager
//! for every write). The moment the screen is another account's, the
//! keeper closes the device, which takes it off that account's desktop
//! and lets go of whatever it held; a later device is refused until the
//! screen is the owner's again. The service's own checks
//! ([`super::typing`], `crate::uinput`) still come first; this one holds
//! if the service is ever made to skip them.
//!
//! Setting a uinput device up takes ioctls, which a socket cannot carry,
//! so the service sends each one as a message and the keeper makes it on
//! the device: only the ones that set up a device, describe its rumble,
//! or make and remove it ([`shape`]), with their arguments' sizes fixed by
//! the request itself. Whatever the device says back (rumble, a light,
//! the kernel's questions) comes back the same way.
//!
//! The service sees [`InputFd`], the same whether the device is its own (a
//! host that is not the system service opens it itself) or kept.

use std::{
    collections::VecDeque,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// What a frame on the socket is: the first byte.
const WRITE: u8 = b'W';
const IOCTL: u8 = b'I';
const READ: u8 = b'R';
const ANSWER: u8 = b'A';

/// The most a frame carries after its first byte: a whole uhid event
/// (4380 bytes) and a long burst of input events fit.
pub const MOST: usize = 8192;

/// How often the keeper looks at the screen while nothing is written: a
/// device of the service's is gone from another account's desktop within
/// this.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How long the service waits for the keeper to make an ioctl.
const ANSWER_WAIT: Duration = Duration::from_secs(2);

/// The most devices kept at once: a keyboard, a pointer and a mouse, and
/// four controllers of up to three devices each, with room to spare.
const MOST_DEVICES: usize = 32;

/// Which device a kept handle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Uinput,
    Uhid,
}

// uinput's ioctl numbers, as `_IOC(dir, 'U', nr, size)` builds them.
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((b'U' as u64) << 8) | nr
}
const W: u64 = 1;
const RW: u64 = 3;
const INT: usize = size_of::<libc::c_int>();
const UI_DEV_CREATE: u64 = ioc(0, 1, 0);
const UI_DEV_DESTROY: u64 = ioc(0, 2, 0);
const UI_DEV_SETUP: u64 = ioc(W, 3, size_of::<libc::uinput_setup>());
const UI_ABS_SETUP: u64 = ioc(W, 4, size_of::<libc::uinput_abs_setup>());
const UI_SET_EVBIT: u64 = ioc(W, 100, INT);
const UI_SET_KEYBIT: u64 = ioc(W, 101, INT);
const UI_SET_RELBIT: u64 = ioc(W, 102, INT);
const UI_SET_ABSBIT: u64 = ioc(W, 103, INT);
const UI_SET_MSCBIT: u64 = ioc(W, 104, INT);
const UI_SET_FFBIT: u64 = ioc(W, 107, INT);
const UI_SET_PHYS: u64 = ioc(W, 108, size_of::<*const libc::c_char>());
const UI_SET_PROPBIT: u64 = ioc(W, 110, INT);
const UI_BEGIN_FF_UPLOAD: u64 = ioc(RW, 200, size_of::<libc::uinput_ff_upload>());
const UI_END_FF_UPLOAD: u64 = ioc(W, 201, size_of::<libc::uinput_ff_upload>());
const UI_BEGIN_FF_ERASE: u64 = ioc(RW, 202, size_of::<libc::uinput_ff_erase>());
const UI_END_FF_ERASE: u64 = ioc(W, 203, size_of::<libc::uinput_ff_erase>());

/// The longest place name a device is given (`UI_SET_PHYS`).
const MOST_PHYS: usize = 63;

/// What an ioctl the keeper makes for the service takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Nothing.
    Bare,
    /// A number, by value.
    Value,
    /// A structure of this size, read by the kernel.
    In(usize),
    /// A structure of this size, read and then written by the kernel.
    InOut(usize),
    /// A short text, by address.
    Text,
}

/// The ioctls the keeper makes on a kept uinput device, and what each
/// takes: setting a device up, its rumble, and making and removing it.
/// Anything else is refused. The size of each structure is the one the
/// request number itself carries, so a caller chooses no length.
pub fn shape(request: u64) -> Option<Shape> {
    Some(match request {
        UI_DEV_CREATE | UI_DEV_DESTROY => Shape::Bare,
        UI_SET_EVBIT | UI_SET_KEYBIT | UI_SET_RELBIT | UI_SET_ABSBIT | UI_SET_MSCBIT
        | UI_SET_FFBIT | UI_SET_PROPBIT => Shape::Value,
        UI_DEV_SETUP | UI_ABS_SETUP | UI_END_FF_UPLOAD | UI_END_FF_ERASE => {
            Shape::In(((request >> 16) & 0x3fff) as usize)
        }
        UI_BEGIN_FF_UPLOAD | UI_BEGIN_FF_ERASE => Shape::InOut(((request >> 16) & 0x3fff) as usize),
        UI_SET_PHYS => Shape::Text,
        _ => return None,
    })
}

// uhid's events, by their first four bytes.
const UHID_DESTROY: u32 = 1;
const UHID_GET_REPORT_REPLY: u32 = 10;
const UHID_CREATE2: u32 = 11;
const UHID_INPUT2: u32 = 12;
const UHID_SET_REPORT_REPLY: u32 = 14;

/// Whether the keeper writes `bytes` to a kept device that has (`made`)
/// or has not been made yet. uinput: whole input events, to a device that
/// was made (before that, a write would set it up the old way). uhid: an
/// event that makes a controller (by value, the newer kind), sends its
/// reports, answers the kernel, or removes it; never the old kinds, which
/// carry an address in the writer's memory.
pub fn may_write(kind: Kind, made: bool, bytes: &[u8]) -> bool {
    match kind {
        Kind::Uinput => {
            made && !bytes.is_empty() && bytes.len().is_multiple_of(size_of::<libc::input_event>())
        }
        Kind::Uhid => {
            let Some(head) = bytes.first_chunk::<4>() else {
                return false;
            };
            matches!(
                u32::from_ne_bytes(*head),
                UHID_CREATE2
                    | UHID_INPUT2
                    | UHID_DESTROY
                    | UHID_GET_REPORT_REPLY
                    | UHID_SET_REPORT_REPLY
            )
        }
    }
}

fn socket_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: socketpair() writes two descriptors into the array, each
    // then owned by one `OwnedFd`.
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are new descriptors nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Sends one frame: its kind and then `parts`, as one message.
fn send_frame(fd: RawFd, tag: u8, parts: &[&[u8]]) -> io::Result<()> {
    let mut iov = [libc::iovec {
        iov_base: std::ptr::null_mut(),
        iov_len: 0,
    }; 4];
    iov[0] = libc::iovec {
        iov_base: (&raw const tag).cast_mut().cast(),
        iov_len: 1,
    };
    for (slot, part) in iov[1..].iter_mut().zip(parts) {
        *slot = libc::iovec {
            iov_base: part.as_ptr().cast_mut().cast(),
            iov_len: part.len(),
        };
    }
    // SAFETY: an all-zero msghdr is valid (no address, no control data).
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_mut_ptr();
    msg.msg_iovlen = (1 + parts.len().min(3)) as _;
    // SAFETY: every iovec points at memory that lives across the call and
    // is only read.
    let n = unsafe { libc::sendmsg(fd, &msg, libc::MSG_NOSIGNAL) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Receives one frame into `buf`, not waiting: its length, 0 at the end.
fn recv_frame(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is writable for its whole length.
    let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n as usize)
}

/// Waits up to `wait` for `fd` to be readable; whether it is.
fn wait_readable(fd: RawFd, wait: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one pollfd, on the stack, for the length given.
    unsafe { libc::poll(&mut poll, 1, wait.as_millis().min(i32::MAX as u128) as i32) > 0 }
}

/// The devices being kept, against [`MOST_DEVICES`].
static KEPT: AtomicUsize = AtomicUsize::new(0);

struct Counted;

impl Drop for Counted {
    fn drop(&mut self) {
        KEPT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The keeper's side: keeps `device`, freshly opened for `owner`'s
/// service, and returns the service's end of its socket. The device lives
/// as long as the service keeps its end and the screen stays one it may
/// type at.
pub fn keep(kind: Kind, device: OwnedFd, owner: Option<u32>) -> io::Result<OwnedFd> {
    if KEPT.fetch_add(1, Ordering::SeqCst) >= MOST_DEVICES {
        KEPT.fetch_sub(1, Ordering::SeqCst);
        return Err(io::Error::other(
            "the service already has as many devices as it may",
        ));
    }
    let counted = Counted;
    let (theirs, ours) = socket_pair()?;
    std::thread::Builder::new()
        .name("keeper-device".into())
        .spawn(move || {
            let _counted = counted;
            serve(kind, device, ours, owner);
        })?;
    Ok(theirs)
}

/// Relays between the service and the device until either goes, or the
/// screen is another account's.
fn serve(kind: Kind, device: OwnedFd, socket: OwnedFd, owner: Option<u32>) {
    let mut frame = vec![0u8; MOST + 2];
    // A uhid event read is 4380 bytes; uinput hands as many events as fit.
    let mut said = vec![0u8; MOST];
    let mut made = false;
    loop {
        let mut polls = [
            libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: device.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: two pollfds, on the stack, for the length given.
        let ready = unsafe { libc::poll(polls.as_mut_ptr(), 2, LOOK_EVERY.as_millis() as i32) };
        if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
        // Asked at every wake: before any write, and at least every
        // half second while nothing is written. Dropping the device on
        // the way out removes it.
        if let Err(why) = super::keeper::permitted(owner) {
            tracing::info!("a keyboard or controller of the service's was removed: {why}");
            return;
        }
        if polls[1].revents & libc::POLLIN != 0 {
            loop {
                // SAFETY: `said` is writable for its whole length.
                let n =
                    unsafe { libc::read(device.as_raw_fd(), said.as_mut_ptr().cast(), said.len()) };
                if n <= 0 {
                    break;
                }
                if send_frame(socket.as_raw_fd(), READ, &[&said[..n as usize]]).is_err() {
                    return;
                }
                if kind == Kind::Uhid {
                    // One event a read; the next wake takes the next.
                    break;
                }
            }
        }
        if polls[1].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return;
        }
        if polls[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
            continue;
        }
        let n = match recv_frame(socket.as_raw_fd(), &mut frame) {
            // The service let go of it.
            Ok(0) => return,
            Ok(n) if n > MOST + 1 => return,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => return,
        };
        let (tag, body) = (frame[0], &frame[1..n]);
        match tag {
            WRITE if may_write(kind, made, body) => {
                // SAFETY: `body` is readable for its whole length.
                let wrote =
                    unsafe { libc::write(device.as_raw_fd(), body.as_ptr().cast(), body.len()) };
                if wrote < 0 {
                    // The service learns of it as the device going.
                    tracing::debug!(
                        "a kept device refused a write: {}",
                        io::Error::last_os_error()
                    );
                    return;
                }
            }
            IOCTL if kind == Kind::Uinput => {
                let (ret, errno, out) = make_ioctl(&device, body);
                if ret >= 0 {
                    match body.first_chunk::<8>().map(|r| u64::from_ne_bytes(*r)) {
                        Some(UI_DEV_CREATE) => made = true,
                        Some(UI_DEV_DESTROY) => made = false,
                        _ => {}
                    }
                }
                if send_frame(
                    socket.as_raw_fd(),
                    ANSWER,
                    &[&ret.to_ne_bytes(), &errno.to_ne_bytes(), &out],
                )
                .is_err()
                {
                    return;
                }
            }
            // Anything else ends it: the honest service sends nothing
            // else.
            _ => {
                tracing::warn!("the service sent a kept device what it may not");
                return;
            }
        }
    }
}

/// Makes the ioctl a frame names on `device`: the result, the error, and
/// what the kernel wrote back.
fn make_ioctl(device: &OwnedFd, body: &[u8]) -> (i32, i32, Vec<u8>) {
    let refused = (-1, libc::EPERM, Vec::new());
    let (Some(request), Some(value)) = (
        body.first_chunk::<8>().map(|r| u64::from_ne_bytes(*r)),
        body.get(8..16)
            .and_then(|v| v.first_chunk::<8>())
            .map(|v| u64::from_ne_bytes(*v)),
    ) else {
        return refused;
    };
    let payload = &body[16..];
    let call = |arg: libc::c_ulong| {
        // SAFETY: the request is one of [`shape`]'s, and `arg` is what that
        // request takes: a number, or the address of a buffer of the size
        // the request carries, alive across the call.
        let r = unsafe { libc::ioctl(device.as_raw_fd(), request as libc::Ioctl, arg) };
        let errno = if r < 0 {
            io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO)
        } else {
            0
        };
        (r, errno)
    };
    match shape(request) {
        Some(Shape::Bare) if payload.is_empty() => {
            let (r, e) = call(0);
            (r, e, Vec::new())
        }
        Some(Shape::Value) if payload.is_empty() && value <= i32::MAX as u64 => {
            let (r, e) = call(value as libc::c_ulong);
            (r, e, Vec::new())
        }
        Some(Shape::In(size)) if payload.len() == size => {
            let (r, e) = call(payload.as_ptr() as libc::c_ulong);
            (r, e, Vec::new())
        }
        Some(Shape::InOut(size)) if payload.len() == size => {
            let mut buf = payload.to_vec();
            let (r, e) = call(buf.as_mut_ptr() as libc::c_ulong);
            (r, e, buf)
        }
        Some(Shape::Text) if payload.len() <= MOST_PHYS => {
            let Ok(text) = std::ffi::CString::new(payload) else {
                return refused;
            };
            let (r, e) = call(text.as_ptr() as libc::c_ulong);
            (r, e, Vec::new())
        }
        _ => refused,
    }
}

/// A device kept by the keeper, from the service's side.
pub struct Kept {
    socket: OwnedFd,
    inner: Mutex<Inner>,
}

struct Inner {
    /// What the device said while an ioctl's answer was awaited.
    said: VecDeque<Vec<u8>>,
    /// A frame read, reused.
    frame: Vec<u8>,
}

impl Kept {
    pub fn new(socket: OwnedFd) -> Self {
        Self {
            socket,
            inner: Mutex::new(Inner {
                said: VecDeque::new(),
                frame: vec![0u8; MOST + 2],
            }),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// # Safety
    /// As [`libc::ioctl`]: `arg` is what `request` takes, a number or the
    /// address of a structure of the size the request carries.
    unsafe fn ioctl(&self, request: u64, arg: usize) -> io::Result<()> {
        let shape = shape(request).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let mut value = 0u64;
        // SAFETY (each arm): the caller passes the address of a structure
        // of the size the request carries, or of a C string.
        let payload: &[u8] = match shape {
            Shape::Bare => &[],
            Shape::Value => {
                value = arg as u64;
                &[]
            }
            Shape::In(size) | Shape::InOut(size) => unsafe {
                std::slice::from_raw_parts(arg as *const u8, size)
            },
            Shape::Text => {
                unsafe { std::ffi::CStr::from_ptr(arg as *const libc::c_char) }.to_bytes()
            }
        };
        let mut inner = self.inner();
        send_frame(
            self.socket.as_raw_fd(),
            IOCTL,
            &[&request.to_ne_bytes(), &value.to_ne_bytes(), payload],
        )?;
        let deadline = std::time::Instant::now() + ANSWER_WAIT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() || !wait_readable(self.socket.as_raw_fd(), left) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the keeper did not answer",
                ));
            }
            let Inner { said, frame } = &mut *inner;
            let n = match recv_frame(self.socket.as_raw_fd(), frame) {
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e),
            };
            match frame[0] {
                READ => said.push_back(frame[1..n].to_vec()),
                ANSWER if n >= 9 => {
                    let ret = i32::from_ne_bytes(frame[1..5].try_into().expect("four bytes"));
                    let errno = i32::from_ne_bytes(frame[5..9].try_into().expect("four bytes"));
                    if ret < 0 {
                        return Err(io::Error::from_raw_os_error(errno));
                    }
                    if let Shape::InOut(size) = shape
                        && n - 9 == size
                    {
                        // SAFETY: the caller's structure is writable for
                        // `size` bytes, the size the request carries.
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                frame[9..n].as_ptr(),
                                arg as *mut u8,
                                size,
                            );
                        }
                    }
                    return Ok(());
                }
                _ => return Err(io::Error::from_raw_os_error(libc::EPROTO)),
            }
        }
    }

    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MOST {
            return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
        }
        send_frame(self.socket.as_raw_fd(), WRITE, &[bytes])?;
        Ok(bytes.len())
    }

    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let mut inner = self.inner();
        let Inner { said, frame } = &mut *inner;
        if let Some(front) = said.front_mut() {
            let n = front.len().min(buf.len());
            buf[..n].copy_from_slice(&front[..n]);
            front.drain(..n);
            if front.is_empty() {
                said.pop_front();
            }
            return Ok(n);
        }
        loop {
            let n = recv_frame(self.socket.as_raw_fd(), frame)?;
            if n == 0 {
                return Ok(0);
            }
            if frame[0] != READ {
                // An answer nobody waits for any more.
                continue;
            }
            let body = &frame[1..n];
            let taken = body.len().min(buf.len());
            buf[..taken].copy_from_slice(&body[..taken]);
            if taken < body.len() {
                said.push_back(body[taken..].to_vec());
            }
            return Ok(taken);
        }
    }

    /// Whether the keeper still keeps the device.
    fn alive(&self) -> bool {
        let mut poll = libc::pollfd {
            fd: self.socket.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        // SAFETY: one pollfd, on the stack, for the length given.
        let r = unsafe { libc::poll(&mut poll, 1, 0) };
        r == 0 || poll.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0
    }
}

/// A uinput or uhid device's handle as the code that makes devices sees
/// it: opened by this process, or kept by the keeper.
pub enum InputFd {
    Own(OwnedFd),
    Kept(Box<Kept>),
}

impl InputFd {
    /// # Safety
    /// As [`libc::ioctl`]: `arg` is what `request` takes, a number or the
    /// address of a structure of the size the request carries.
    pub unsafe fn ioctl(&self, request: u64, arg: usize) -> io::Result<()> {
        match self {
            Self::Own(fd) => {
                // SAFETY: the caller's contract is the system call's.
                if unsafe { libc::ioctl(fd.as_raw_fd(), request as libc::Ioctl, arg) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
            // SAFETY: the same contract.
            Self::Kept(kept) => unsafe { kept.ioctl(request, arg) },
        }
    }

    /// Writes `bytes` whole, as one write.
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Own(fd) => {
                // SAFETY: `bytes` is readable for its whole length.
                let n = unsafe { libc::write(fd.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
                if n < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(n as usize)
            }
            Self::Kept(kept) => kept.write(bytes),
        }
    }

    /// Reads what the device said, without waiting: `WouldBlock` when it
    /// said nothing, 0 when it is gone.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Own(fd) => {
                // SAFETY: `buf` is writable for its whole length.
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(n as usize)
            }
            Self::Kept(kept) => kept.read(buf),
        }
    }

    /// Whether the device is still there to write to: a kept one goes
    /// when the keeper takes it away.
    pub fn alive(&self) -> bool {
        match self {
            Self::Own(_) => true,
            Self::Kept(kept) => kept.alive(),
        }
    }
}

impl AsRawFd for InputFd {
    fn as_raw_fd(&self) -> RawFd {
        match self {
            Self::Own(fd) => fd.as_raw_fd(),
            Self::Kept(kept) => kept.socket.as_raw_fd(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keeper makes only the ioctls that set up, describe and make or
    /// remove a device, each with the size its number carries.
    #[test]
    fn only_a_devices_setup_is_made_for_the_service() {
        assert_eq!(shape(UI_DEV_CREATE), Some(Shape::Bare));
        assert_eq!(shape(UI_SET_KEYBIT), Some(Shape::Value));
        assert_eq!(
            shape(UI_DEV_SETUP),
            Some(Shape::In(size_of::<libc::uinput_setup>()))
        );
        assert_eq!(
            shape(UI_BEGIN_FF_UPLOAD),
            Some(Shape::InOut(size_of::<libc::uinput_ff_upload>()))
        );
        assert_eq!(shape(UI_SET_PHYS), Some(Shape::Text));
        // UI_GET_SYSNAME(64), UI_GET_VERSION, and a setup with another
        // size than the kernel's.
        assert_eq!(shape(ioc(2, 44, 64)), None);
        assert_eq!(shape(ioc(2, 45, INT)), None);
        assert_eq!(shape(ioc(W, 3, 8)), None);
        // An evdev ioctl ('E').
        assert_eq!(shape(0x4004_4590), None);
    }

    /// What is written on: whole events to a device that was made; for a
    /// controller, never the old events that carry an address.
    #[test]
    fn only_events_are_written_on() {
        let event = [0u8; size_of::<libc::input_event>()];
        assert!(may_write(Kind::Uinput, true, &event));
        assert!(!may_write(Kind::Uinput, false, &event), "before it is made");
        assert!(!may_write(Kind::Uinput, true, &event[..10]), "part of one");
        assert!(!may_write(Kind::Uinput, true, &[]));
        let uhid = |kind: u32| {
            let mut event = vec![0u8; 4380];
            event[..4].copy_from_slice(&kind.to_ne_bytes());
            event
        };
        assert!(may_write(Kind::Uhid, false, &uhid(UHID_CREATE2)));
        assert!(may_write(Kind::Uhid, true, &uhid(UHID_INPUT2)));
        // UHID_CREATE and UHID_INPUT, the old kinds; an output event.
        assert!(!may_write(Kind::Uhid, false, &uhid(0)));
        assert!(!may_write(Kind::Uhid, true, &uhid(8)));
        assert!(!may_write(Kind::Uhid, true, &uhid(6)));
        assert!(!may_write(Kind::Uhid, true, &[11, 0]));
    }
}
