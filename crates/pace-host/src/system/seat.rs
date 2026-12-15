//! What the computer's own screen is showing, asked of the login manager
//! (`systemd-logind`): which session is on the seat, whose it is, whether
//! it is a login screen, and whether it says it is locked.
//!
//! The login manager keeps this as root, and any account may read it, so
//! the service learns whose screen it would show without taking anyone's
//! word but the system's. Only the lock is a session's own word
//! (`LockedHint`), and it is used only to decide about that session.

use super::policy::{Class, Console, People, Session, seat_is_ours};
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::OwnedObjectPath,
};

const LOGIN: &str = "org.freedesktop.login1";

fn read_on(conn: &Connection) -> Result<Option<Session>, String> {
    let say = |e: zbus::Error| format!("the login manager did not answer: {e}");
    let seat = Proxy::new(
        conn,
        LOGIN,
        "/org/freedesktop/login1/seat/seat0",
        "org.freedesktop.login1.Seat",
    )
    .map_err(say)?;
    let (id, path): (String, OwnedObjectPath) = seat.get_property("ActiveSession").map_err(say)?;
    if id.is_empty() {
        return Ok(None);
    }
    let session = Proxy::new(conn, LOGIN, path, "org.freedesktop.login1.Session").map_err(say)?;
    let class: String = session.get_property("Class").map_err(say)?;
    let (uid, _): (u32, OwnedObjectPath) = session.get_property("User").map_err(say)?;
    // A session without the property (an old login manager) is taken to
    // be unlocked: its own desktop is all that is shown for it.
    let locked: bool = session.get_property("LockedHint").unwrap_or(false);
    // The login manager's word, read as the keeper reads it: a class with
    // no name here is no login screen.
    let class = Class::named(&class, uid, people());
    Ok(Some(Session { uid, class, locked }))
}

/// The account numbers this system gives to people (`UID_MIN` to
/// `UID_MAX` in `/etc/login.defs`), read once.
pub fn people() -> People {
    static PEOPLE: OnceLock<People> = OnceLock::new();
    *PEOPLE.get_or_init(|| {
        let mut people = People::default();
        let text = std::fs::read_to_string("/etc/login.defs").unwrap_or_default();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(name), Some(Ok(value))) = (words.next(), words.next().map(str::parse)) else {
                continue;
            };
            match name {
                "UID_MIN" => people.first = value,
                "UID_MAX" => people.last = value,
                _ => {}
            }
        }
        people
    })
}

/// The console the kernel's keyboard and screen are at this instant
/// (`/sys/class/tty/tty0/active`, "tty2"). `None` on a computer with no
/// virtual consoles.
pub fn kernel_console() -> Option<u32> {
    std::fs::read_to_string("/sys/class/tty/tty0/active")
        .ok()?
        .trim()
        .strip_prefix("tty")?
        .parse()
        .ok()
}

/// The login manager's own library, `sd-login`, opened once.
struct Login {
    seat_active: usize,
    seat_sessions: usize,
    class: usize,
    vt: usize,
    uid: usize,
    state: usize,
}

type OneString = unsafe extern "C" fn(*const libc::c_char, *mut *mut libc::c_char) -> libc::c_int;

fn login() -> Result<&'static Login, String> {
    static LOGIN: OnceLock<Result<Login, String>> = OnceLock::new();
    LOGIN
        .get_or_init(|| {
            // SAFETY: dlopen and dlsym take NUL-terminated names; the
            // library is the system's own and is never closed.
            unsafe {
                let lib = libc::dlopen(c"libsystemd.so.0".as_ptr(), libc::RTLD_NOW);
                if lib.is_null() {
                    return Err("libsystemd.so.0 is not installed".to_owned());
                }
                let find = |name: &std::ffi::CStr| {
                    let symbol = libc::dlsym(lib, name.as_ptr());
                    if symbol.is_null() {
                        Err("libsystemd has no sd-login".to_owned())
                    } else {
                        Ok(symbol as usize)
                    }
                };
                Ok(Login {
                    seat_active: find(c"sd_seat_get_active")?,
                    seat_sessions: find(c"sd_seat_get_sessions")?,
                    class: find(c"sd_session_get_class")?,
                    vt: find(c"sd_session_get_vt")?,
                    uid: find(c"sd_session_get_uid")?,
                    state: find(c"sd_session_get_state")?,
                })
            }
        })
        .as_ref()
        .map_err(String::clone)
}

impl Login {
    /// One of the calls that give back a string for a session.
    fn string(&self, call: usize, session: &std::ffi::CStr) -> Option<String> {
        let mut out: *mut libc::c_char = std::ptr::null_mut();
        // SAFETY: `call` is a symbol of the signature
        // <systemd/sd-login.h> declares for these; the string it returns
        // is this process's to free.
        unsafe {
            let call: OneString = std::mem::transmute(call);
            if call(session.as_ptr(), &mut out) < 0 || out.is_null() {
                return None;
            }
            let text = std::ffi::CStr::from_ptr(out).to_string_lossy().into_owned();
            libc::free(out as *mut libc::c_void);
            Some(text)
        }
    }

    fn vt_of(&self, session: &std::ffi::CStr) -> Option<u32> {
        type GetVt = unsafe extern "C" fn(*const libc::c_char, *mut libc::c_uint) -> libc::c_int;
        let mut vt: libc::c_uint = 0;
        // SAFETY: the symbol has this signature; `vt` is a valid out.
        unsafe {
            let call: GetVt = std::mem::transmute(self.vt);
            (call(session.as_ptr(), &mut vt) >= 0).then_some(vt)
        }
    }

    fn uid_of(&self, session: &std::ffi::CStr) -> Option<u32> {
        type GetUid = unsafe extern "C" fn(*const libc::c_char, *mut libc::uid_t) -> libc::c_int;
        let mut uid: libc::uid_t = 0;
        // SAFETY: the symbol has this signature; `uid` is a valid out.
        unsafe {
            let call: GetUid = std::mem::transmute(self.uid);
            (call(session.as_ptr(), &mut uid) >= 0).then_some(uid)
        }
    }

    /// The session the login manager calls the seat's active one.
    fn active(&self) -> Option<std::ffi::CString> {
        type GetActive = unsafe extern "C" fn(
            *const libc::c_char,
            *mut *mut libc::c_char,
            *mut libc::uid_t,
        ) -> libc::c_int;
        let mut session: *mut libc::c_char = std::ptr::null_mut();
        let mut uid: libc::uid_t = 0;
        // SAFETY: the symbol has this signature; the string it returns is
        // copied and then freed.
        unsafe {
            let call: GetActive = std::mem::transmute(self.seat_active);
            if call(c"seat0".as_ptr(), &mut session, &mut uid) < 0 || session.is_null() {
                return None;
            }
            let id = std::ffi::CStr::from_ptr(session).to_owned();
            libc::free(session as *mut libc::c_void);
            Some(id)
        }
    }

    /// Every session on the seat.
    fn sessions(&self) -> Vec<std::ffi::CString> {
        type GetSessions = unsafe extern "C" fn(
            *const libc::c_char,
            *mut *mut *mut libc::c_char,
            *mut *mut libc::uid_t,
            *mut libc::c_uint,
        ) -> libc::c_int;
        let mut list: *mut *mut libc::c_char = std::ptr::null_mut();
        let mut found = Vec::new();
        // SAFETY: the symbol has this signature; the accounts are not
        // asked for (NULL is allowed), and the list is a NULL-terminated
        // array of strings, each this process's to free, as is the array.
        unsafe {
            let call: GetSessions = std::mem::transmute(self.seat_sessions);
            if call(
                c"seat0".as_ptr(),
                &mut list,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) < 0
                || list.is_null()
            {
                return found;
            }
            let mut at = list;
            while !(*at).is_null() {
                found.push(std::ffi::CStr::from_ptr(*at).to_owned());
                libc::free(*at as *mut libc::c_void);
                at = at.add(1);
            }
            libc::free(list as *mut libc::c_void);
        }
        found
    }
}

/// Which version of a record a reading was made from: the login manager
/// and the device manager (udev, `super::drm`) write each as a new file
/// and put it in the old one's place, so a changed record is another file.
pub(super) type Stamp = Option<(u64, i64, i64, u64)>;

pub(super) fn stamp(path: &std::path::Path) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.size()))
}

/// What a reading stood on: the kernel's console, the seat's record, and
/// the record of the session it found there, if it found one.
#[derive(PartialEq)]
struct Stood {
    console: Option<u32>,
    seat: Stamp,
    session: Option<(std::path::PathBuf, Stamp)>,
}

/// Whose session it is and of what kind; `None` for nobody's.
type Held = Option<(u32, Class)>;

const SEAT_RECORD: &str = "/run/systemd/seats/seat0";

fn session_record(session: &std::ffi::CStr) -> std::path::PathBuf {
    std::path::Path::new("/run/systemd/sessions").join(session.to_string_lossy().as_ref())
}

/// Whose session has the computer's own screen and keyboard at this
/// instant: the account's number and what kind of session it is, or
/// `None` when it is nobody's (no session at all: a text console waiting
/// for a name).
///
/// The session is the one on the console the kernel is at, not the one
/// the login manager last called active: the kernel changes consoles
/// first and the login manager hears of it a moment later, and in that
/// moment the keyboard already belongs to the next session. On a
/// computer with no virtual consoles the login manager's active session
/// is all there is to go by.
///
/// This is asked before every key, so an answer is kept, but never for
/// a length of time: only for as long as the kernel's console and the
/// login manager's own records are, each one, the very ones the answer
/// was read from, which three cheap looks tell. Where the records cannot
/// be looked at like that, everything is read again every time.
pub fn held() -> Result<Held, String> {
    static LAST: Mutex<Option<(Stood, Held)>> = Mutex::new(None);
    let console = kernel_console();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((stood, answer)) = &*last
        && stood.console == console
        && stood.seat.is_some()
        && stood.seat == stamp(std::path::Path::new(SEAT_RECORD))
        && stood
            .session
            .as_ref()
            .is_none_or(|(path, at)| at.is_some() && *at == stamp(path))
    {
        return Ok(*answer);
    }
    *last = None;
    // The records are stamped before they are read: one that changes
    // while it is being read is read again the next time.
    let seat = stamp(std::path::Path::new(SEAT_RECORD));
    let (answer, session) = read_held(console)?;
    *last = Some((
        Stood {
            console,
            seat,
            session,
        },
        answer,
    ));
    Ok(answer)
}

/// Reads [`held`] from the login manager, and says which session's
/// record the answer came from.
fn read_held(console: Option<u32>) -> Result<(Held, Option<(std::path::PathBuf, Stamp)>), String> {
    let login = login()?;
    let class_of = |session: &std::ffi::CStr| {
        let record = session_record(session);
        let at = stamp(&record);
        let uid = login
            .uid_of(session)
            .ok_or("the login manager did not say whose session has the screen")?;
        let class = login
            .string(login.class, session)
            .ok_or("the login manager did not say what kind of session has the screen")?;
        Ok::<_, String>((
            Some((uid, Class::named(&class, uid, people()))),
            Some((record, at)),
        ))
    };
    let active = login.active();
    if let Some(session) = &active {
        let vt = login.vt_of(session);
        if console.is_none() || vt.is_none() || vt == console {
            return class_of(session);
        }
    }
    let Some(console) = console else {
        return Ok((None, None));
    };
    // The login manager's active session is not on the kernel's console
    // (or there is none): the sessions that are, but for one that is
    // ending.
    let mut here = login.sessions().into_iter().filter(|session| {
        login.vt_of(session) == Some(console)
            && login.string(login.state, session).as_deref() != Some("closing")
    });
    match (here.next(), here.next()) {
        (None, _) => Ok((None, None)),
        (Some(session), None) => class_of(&session),
        (Some(_), Some(_)) => {
            Err("more than one session is on the console the kernel is showing".to_owned())
        }
    }
}

/// Whether the computer's own screen may be read and typed at right
/// now, for the account the service was installed for ([`seat_is_ours`]).
pub fn ours(owner: u32) -> Result<(), String> {
    seat_is_ours(held()?, owner).map_err(str::to_owned)
}

struct Watch {
    conn: Option<Connection>,
    console: Console,
    read: Option<Instant>,
}

/// How long an answer stands before the login manager is asked again.
const FRESH: Duration = Duration::from_millis(400);

/// What the computer's own screen is showing now, for the account the
/// service was installed for. Asked again at most a few times a second,
/// however many callers there are.
pub fn console(owner: u32) -> Console {
    static WATCH: OnceLock<Mutex<Watch>> = OnceLock::new();
    let mut watch = WATCH
        .get_or_init(|| {
            Mutex::new(Watch {
                conn: None,
                console: Console::Unknown,
                read: None,
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if watch.read.is_some_and(|at| at.elapsed() < FRESH) {
        return watch.console;
    }
    if watch.conn.is_none() {
        // The login manager answers at once; a bus that does not must not
        // hold every thread that asks.
        watch.conn = zbus::blocking::connection::Builder::system()
            .and_then(|b| b.method_timeout(std::time::Duration::from_secs(3)).build())
            .ok();
    }
    let read = match &watch.conn {
        Some(conn) => read_on(conn),
        None => Err("cannot reach the system bus".to_owned()),
    };
    watch.console = match read {
        Ok(session) => Console::of(true, session, owner),
        Err(why) => {
            // A connection that broke is made again at the next look.
            watch.conn = None;
            tracing::debug!("{why}");
            Console::of(false, None, owner)
        }
    };
    watch.read = Some(Instant::now());
    watch.console
}

/// The keyboard layout the login screen types with: the system's own
/// (`localectl`), as layout, variant, model and options.
pub fn system_layout() -> Option<[String; 4]> {
    let conn = Connection::system().ok()?;
    let locale = Proxy::new(
        &conn,
        "org.freedesktop.locale1",
        "/org/freedesktop/locale1",
        "org.freedesktop.locale1",
    )
    .ok()?;
    let get = |name: &str| locale.get_property::<String>(name).unwrap_or_default();
    let layout = get("X11Layout");
    (!layout.is_empty()).then(|| {
        [
            layout,
            get("X11Variant"),
            get("X11Model"),
            get("X11Options"),
        ]
    })
}
