//! What the shell holder holds ([`crate::hold`]): each kept shell's
//! pseudo-terminal, its process and the mirror of its screen, and the
//! answers to what a host asks about them. No decision about who may use
//! a shell is made here.

use crate::{
    hold::{
        Ask, Frame, Held, Hello, Io, PROTOCOL, Reply, Size, Start, recv, send_bytes, send_words,
    },
    kept::{Listed, Note, code},
};
use bytes::Bytes;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Lines of scrollback a kept shell keeps for a device that attaches: as
/// many as the drawer's terminal keeps.
const SCROLLBACK: usize = 10_000;
/// How many ended shells are remembered, to say why one is gone.
const GONE_REMEMBERED: usize = 64;
/// Output waiting for one attached device, in chunks of up to 16 KiB. A
/// device that falls this far behind is let go; it attaches again and
/// gets the screen as it is.
const QUEUE: usize = 256;
/// The longest line kept as what a shell is running.
const JOB_MAX: usize = 200;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn pty_size(size: Size) -> PtySize {
    PtySize {
        rows: size.rows.max(1),
        cols: size.cols.max(1),
        pixel_width: size.px_w,
        pixel_height: size.px_h,
    }
}

fn same_size(a: PtySize, b: PtySize) -> bool {
    a.rows == b.rows && a.cols == b.cols
}

/// Every shell one holder holds.
pub(crate) struct Shells {
    inner: Mutex<Inner>,
    since: u64,
    /// Set when a host asked the holder to retire.
    retired: AtomicBool,
    changed: tokio::sync::Notify,
}

struct Inner {
    shells: BTreeMap<String, Arc<Kept>>,
    /// Ended shells, newest last, and why each ended.
    gone: VecDeque<(String, String)>,
    /// Hours an unattached shell lives, as the host last said.
    hours: u64,
    /// Hosts connected now.
    callers: usize,
    /// Since when no shell has been held. A host that only asks what is
    /// held, as it does every few seconds, does not keep an empty holder
    /// alive.
    empty: Instant,
}

impl Shells {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                shells: BTreeMap::new(),
                gone: VecDeque::new(),
                hours: crate::kept::DEFAULT_HOURS,
                callers: 0,
                empty: Instant::now(),
            }),
            since: now_secs(),
            retired: AtomicBool::new(false),
            changed: tokio::sync::Notify::new(),
        })
    }

    fn all(&self) -> Vec<Arc<Kept>> {
        lock(&self.inner).shells.values().cloned().collect()
    }

    /// Ends the shells no device has been attached to for the host's
    /// hours. The holder does this itself: the host may be away for as
    /// long.
    pub(crate) fn sweep(&self) {
        let hours = lock(&self.inner).hours;
        let idle = Duration::from_secs(hours.saturating_mul(3600));
        for kept in self.all() {
            let since = lock(&kept.state).detached.map(|(at, _)| at);
            if since.is_some_and(|at| at.elapsed() >= idle) {
                kept.end(
                    self,
                    &format!(
                        "no device was attached to it for {}",
                        pace_protocol::text::count(hours, "hour")
                    ),
                );
            }
        }
    }

    /// Whether the holder has held nothing for `quiet`, and is answering
    /// nobody now.
    pub(crate) fn idle_for(&self, quiet: Duration) -> bool {
        let inner = lock(&self.inner);
        inner.shells.is_empty() && inner.callers == 0 && inner.empty.elapsed() >= quiet
    }

    pub(crate) fn retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }

    /// Resolves when a host has asked the holder to retire.
    pub(crate) async fn until_retired(&self) {
        loop {
            let changed = self.changed.notified();
            if self.retired() {
                return;
            }
            changed.await;
        }
    }

    /// Ends every shell (of one fleet, when named).
    pub(crate) fn end_all(&self, fleet: Option<&str>, why: &str) {
        for kept in self.all() {
            if fleet.is_none_or(|f| f == kept.fleet) {
                kept.end(self, why);
            }
        }
    }

    /// Takes an ended shell out of the list, remembering why it ended.
    fn forget(&self, name: &str, why: &str) {
        let mut inner = lock(&self.inner);
        inner.shells.remove(name);
        if !inner.gone.iter().any(|(n, _)| n == name) {
            if inner.gone.len() >= GONE_REMEMBERED {
                inner.gone.pop_front();
            }
            inner.gone.push_back((name.to_owned(), why.to_owned()));
        }
        if inner.shells.is_empty() {
            inner.empty = Instant::now();
        }
    }

    /// Calls the shell `name` by `new` from now on, telling every device
    /// attached so it asks for it by that name when it attaches again.
    fn rename(&self, name: &str, new: &str) -> Result<(), (u32, String)> {
        let kept = {
            let mut inner = lock(&self.inner);
            if name == new {
                return Ok(());
            }
            if inner.shells.contains_key(new) {
                return Err((
                    code::TAKEN,
                    format!("a kept shell called {new} is already running"),
                ));
            }
            let Some(kept) = inner.shells.remove(name) else {
                return Err((
                    code::GONE,
                    format!("no kept shell called {name} is running"),
                ));
            };
            *lock(&kept.name) = new.to_owned();
            inner.shells.insert(new.to_owned(), kept.clone());
            inner.gone.retain(|(n, _)| n != new);
            kept
        };
        let mut state = lock(&kept.state);
        let note = Note::Renamed {
            name: new.to_owned(),
        };
        state
            .clients
            .retain(|c| c.tx.try_send(Out::Note(note.clone())).is_ok());
        if state.clients.is_empty() && state.detached.is_none() {
            state.detached = Some((Instant::now(), now_secs()));
        }
        Ok(())
    }

    fn start(self: &Arc<Self>, start: &Start) -> Result<(), (u32, String)> {
        // Counted and added under one lock, so two requests at once
        // cannot both take the last place or the same name.
        let mut inner = lock(&self.inner);
        if inner.shells.contains_key(&start.name) {
            return Ok(());
        }
        if inner.shells.len() >= start.max {
            return Err((
                code::FULL,
                format!(
                    "kept shells on {} are at its limit of {}. End one you no longer need in Kept \
                     Shells",
                    start.host, start.max
                ),
            ));
        }
        let kept = Kept::start(self, start)
            .map_err(|e| (code::FAILED, format!("can't start the shell: {e}")))?;
        inner.shells.insert(start.name.clone(), kept);
        inner.gone.retain(|(n, _)| n != &start.name);
        Ok(())
    }
}

// ---------------------------------------------------------------------
// One kept shell.

enum Out {
    Data(Bytes),
    Note(Note),
    /// The shell ended: its exit status, and why when it was ended.
    End(u32, Option<String>),
}

struct Attached {
    id: u64,
    tx: tokio::sync::mpsc::Sender<Out>,
    size: PtySize,
    /// The device's name, for what another is told when its size is used.
    device: String,
    /// Whose size this device was last told is in use (`None`: its own).
    told: Option<String>,
}

struct State {
    mirror: crate::hold::mirror::Mirror,
    clients: Vec<Attached>,
    size: PtySize,
    next_id: u64,
    /// Since when no device has been attached (and in Unix seconds).
    detached: Option<(Instant, u64)>,
    /// Why it is being ended, once something ends it.
    ending: Option<String>,
    exited: bool,
    /// Where the line being typed at the shell's prompt began.
    typing: Option<crate::hold::mirror::Mark>,
    /// A line was entered at the prompt, and its echo is still to come:
    /// how many more bytes of output to wait for its end.
    entered: Option<usize>,
    /// The last line entered at the shell's prompt: what it was asked to
    /// run, in the person's own words.
    job: Option<String>,
}

struct Kept {
    /// A shell can be renamed while it runs.
    name: Mutex<String>,
    fleet: String,
    owner: String,
    owner_name: String,
    opened: u64,
    state: Mutex<State>,
    input: Mutex<std::sync::mpsc::Sender<Bytes>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
    /// The shell's process, to tell it from a program it runs.
    pid: Option<u32>,
}

impl Kept {
    /// Starts the user's shell in a new terminal.
    fn start(shells: &Arc<Shells>, start: &Start) -> anyhow::Result<Arc<Self>> {
        let size = pty_size(start.size);
        let pair = native_pty_system().openpty(size)?;
        let mut cmd = CommandBuilder::new_default_prog();
        // The environment the host gave, whole: the holder's own (a
        // service manager's, perhaps) is not the person's.
        cmd.env_clear();
        for (k, v) in &start.env {
            cmd.env(k, v);
        }
        cmd.env("TERM", &start.term);
        // Lets a prompt or a script tell it runs in a kept shell.
        cmd.env("PACE_REMOTE_KEPT_SHELL", &start.name);
        cmd.cwd(crate::names::to_os(&start.cwd));
        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let master = pair.master;
        let mut reader = master.try_clone_reader()?;
        let mut writer = master.take_writer()?;
        let killer = child.clone_killer();
        let pid = child.process_id();
        let (in_tx, in_rx) = std::sync::mpsc::channel::<Bytes>();
        let kept = Arc::new(Self {
            name: Mutex::new(start.name.clone()),
            fleet: start.fleet.clone(),
            owner: start.owner.clone(),
            owner_name: start.owner_name.clone(),
            opened: now_secs(),
            state: Mutex::new(State {
                mirror: crate::hold::mirror::Mirror::new(size.rows, size.cols, SCROLLBACK),
                clients: Vec::new(),
                size,
                next_id: 0,
                detached: Some((Instant::now(), now_secs())),
                ending: None,
                exited: false,
                typing: None,
                entered: None,
                job: None,
            }),
            input: Mutex::new(in_tx),
            master: Mutex::new(master),
            killer: Mutex::new(killer),
            pid,
        });

        // The terminal's reads, writes and the wait all block: a thread
        // each, as for any shell.
        std::thread::spawn(move || {
            for data in in_rx {
                if writer
                    .write_all(&data)
                    .and_then(|_| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let reading = kept.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if !reading.output(&buf[..n]) {
                            break;
                        }
                    }
                }
            }
        });
        let (waiting, shells) = (kept.clone(), shells.clone());
        std::thread::spawn(move || {
            let status = match child.wait() {
                Ok(status) => status.exit_code(),
                Err(_) => 255,
            };
            // Its last output, which the reader may still be passing on.
            std::thread::sleep(Duration::from_millis(300));
            waiting.finish(&shells, status);
        });
        Ok(kept)
    }

    /// Passes output to the screen and every attached device. False once
    /// the shell has ended.
    fn output(&self, data: &[u8]) -> bool {
        let mut state = lock(&self.state);
        if state.exited {
            return false;
        }
        // A line was entered at the prompt: what was typed is whole on the
        // screen when its echo reaches the end of the line. Only a new
        // line ends it: a line editor wrapping a long line writes a
        // carriage return of its own partway. (A Windows pseudo console
        // may send either.)
        let ends_line = |b: &u8| {
            if cfg!(windows) {
                matches!(b, b'\r' | b'\n')
            } else {
                *b == b'\n'
            }
        };
        let mut fed = 0;
        if let Some(left) = state.entered {
            match data.iter().position(ends_line) {
                Some(at) => {
                    state.mirror.feed(&data[..at]);
                    fed = at;
                    Self::keep_job(&mut state);
                }
                None if data.len() >= left => Self::keep_job(&mut state),
                None => state.entered = Some(left - data.len()),
            }
        }
        state.mirror.feed(&data[fed..]);
        // A shell that marks its prompts says what it runs itself.
        if let Some(line) = state.mirror.take_entered() {
            state.typing = None;
            state.entered = None;
            Self::keep_line(&mut state, &line);
        }
        if state.clients.is_empty() {
            return true;
        }
        let chunk = Bytes::copy_from_slice(data);
        let before = state.clients.len();
        // A device too far behind is let go: it attaches again and gets
        // the screen as it is, rather than holding the shell up.
        state
            .clients
            .retain(|c| c.tx.try_send(Out::Data(chunk.clone())).is_ok());
        if state.clients.len() < before && state.clients.is_empty() {
            state.detached = Some((Instant::now(), now_secs()));
        }
        true
    }

    /// Reads the line just entered off the screen.
    fn keep_job(state: &mut State) {
        state.entered = None;
        let Some(mark) = state.typing.take() else {
            return;
        };
        if let Some(line) = state.mirror.typed_since(mark) {
            Self::keep_line(state, &line);
        }
    }

    /// Keeps `line` as what the shell was asked to run.
    fn keep_line(state: &mut State, line: &str) {
        let line: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            return;
        }
        let mut end = line.len().min(JOB_MAX);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        state.job = Some(if end < line.len() {
            format!("{}…", &line[..end])
        } else {
            line
        });
    }

    /// Tells each attached device whose size the shell has now, when that
    /// changed for it: `taker` is the device it was just taken from.
    fn tell_sizes(state: &mut State, taker: u64) {
        let name = state
            .clients
            .iter()
            .find(|c| c.id == taker)
            .map(|c| c.device.clone());
        let size = state.size;
        for c in &mut state.clients {
            let by = if same_size(c.size, size) {
                None
            } else {
                name.clone()
            };
            if c.told != by {
                c.told = by.clone();
                let _ = c.tx.try_send(Out::Note(Note::Size {
                    by,
                    cols: size.cols,
                    rows: size.rows,
                }));
            }
        }
    }

    /// Resizes the terminal and its screen, holding the state's lock.
    fn apply_size(&self, state: &mut State, size: PtySize) {
        if same_size(state.size, size) {
            return;
        }
        state.size = size;
        state.mirror.resize(size.rows, size.cols);
        // A line being typed moves when the screen is laid out again.
        state.typing = None;
        let _ = lock(&self.master).resize(size);
    }

    /// Attaches a device at `size`: the screen to send it first, its id,
    /// and the queue its output arrives on. The shell takes its size.
    #[allow(clippy::type_complexity)]
    fn attach(
        &self,
        size: PtySize,
        device: &str,
    ) -> Option<(Vec<u8>, u64, tokio::sync::mpsc::Receiver<Out>, bool)> {
        let mut state = lock(&self.state);
        if state.exited || state.ending.is_some() {
            return None;
        }
        let resized = !same_size(state.size, size);
        self.apply_size(&mut state, size);
        let replay = state.mirror.replay();
        let (tx, rx) = tokio::sync::mpsc::channel(QUEUE);
        state.next_id += 1;
        let id = state.next_id;
        state.clients.push(Attached {
            id,
            tx,
            size,
            device: device.to_owned(),
            told: None,
        });
        Self::tell_sizes(&mut state, id);
        state.detached = None;
        // A full-screen program redraws for a size change; at the same
        // size, tell it to anyway, so what the screen keeps beyond its
        // cells (a scrolling region, say) is set again.
        let nudge = !resized && state.mirror.alternate();
        Some((replay, id, rx, nudge))
    }

    /// Makes the program in the foreground redraw: a size change one row
    /// shorter, then back.
    async fn nudge(&self) {
        let size = lock(&self.state).size;
        if size.rows < 2 {
            return;
        }
        let shorter = PtySize {
            rows: size.rows - 1,
            ..size
        };
        let _ = lock(&self.master).resize(shorter);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let state = lock(&self.state);
        let _ = lock(&self.master).resize(state.size);
    }

    fn detach(&self, id: u64) {
        let mut state = lock(&self.state);
        state.clients.retain(|c| c.id != id);
        if state.clients.is_empty() && state.detached.is_none() {
            state.detached = Some((Instant::now(), now_secs()));
        }
        // The one device left gets its own size back.
        if let [only] = state.clients.as_slice() {
            let (only, size) = (only.id, only.size);
            self.apply_size(&mut state, size);
            Self::tell_sizes(&mut state, only);
        }
    }

    /// A device resized its terminal: the shell takes its size.
    fn resized(&self, id: u64, size: PtySize) {
        let mut state = lock(&self.state);
        if let Some(c) = state.clients.iter_mut().find(|c| c.id == id) {
            c.size = size;
        }
        self.apply_size(&mut state, size);
        Self::tell_sizes(&mut state, id);
    }

    /// A device typed: the shell takes its size if another's was in use.
    fn typed(&self, id: u64, data: Bytes) {
        {
            let mut state = lock(&self.state);
            let size = state.clients.iter().find(|c| c.id == id).map(|c| c.size);
            if let Some(size) = size {
                self.apply_size(&mut state, size);
                Self::tell_sizes(&mut state, id);
            }
            self.note_typing(&mut state, &data);
        }
        let _ = lock(&self.input).send(data);
    }

    /// Follows what is typed far enough to know the line a person enters
    /// at the shell's prompt: where on the screen it began, and that it
    /// was entered. The line itself is read off the screen ([`keep_job`]),
    /// so it is what the person saw, after history and completion, and
    /// nothing a program reads without showing (a password) is kept.
    ///
    /// [`keep_job`]: Self::keep_job
    fn note_typing(&self, state: &mut State, data: &[u8]) {
        // The shell marks its own prompts: nothing to work out from keys.
        if state.mirror.marked() {
            return;
        }
        // A full-screen program is not the prompt, and an interrupt or an
        // end of input abandons the line.
        if state.mirror.alternate() || data.iter().any(|b| matches!(b, 0x03 | 0x04 | 0x1a)) {
            state.typing = None;
            state.entered = None;
            return;
        }
        // What a terminal says by itself is not typing: the cursor's
        // place when asked (a Windows pseudo console asks as it starts),
        // focus coming and going, the pointer.
        if is_report(data) {
            return;
        }
        if state.typing.is_none() {
            state.typing = Some(state.mirror.mark());
        }
        if data.iter().any(|b| matches!(b, b'\r' | b'\n')) {
            if self.at_prompt() == Some(true) {
                state.entered = Some(16 * 1024);
            } else {
                // Typed to a program the shell runs: not a job's line.
                state.typing = None;
            }
        }
    }

    /// Ends the shell, telling attached devices `why`.
    fn end(&self, shells: &Shells, why: &str) {
        {
            let mut state = lock(&self.state);
            if state.exited || state.ending.is_some() {
                return;
            }
            state.ending = Some(why.to_owned());
        }
        let name = lock(&self.name).clone();
        tracing::info!("ending kept shell {name}: {why}");
        shells.forget(&name, why);
        self.stop();
    }

    /// Stops the shell and what it runs.
    fn stop(&self) {
        // Everything running in the terminal, not the shell alone: a
        // program in the foreground is in a process group of its own, and
        // takes a hang-up as the closing of its terminal.
        #[cfg(unix)]
        {
            let foreground = lock(&self.master).process_group_leader();
            for group in [foreground, self.pid.map(|p| p as i32)]
                .into_iter()
                .flatten()
            {
                if group > 1 {
                    // SAFETY: kill only sends a signal; the negative
                    // number names a process group this shell leads or
                    // runs in the foreground of its own terminal.
                    unsafe {
                        libc::kill(-group, libc::SIGHUP);
                    }
                }
            }
        }
        let _ = lock(&self.killer).kill();
    }

    /// The shell exited: tells each attached device, with its status.
    fn finish(&self, shells: &Shells, status: u32) {
        let why = {
            let mut state = lock(&self.state);
            state.exited = true;
            let why = state.ending.clone();
            for c in state.clients.drain(..) {
                let _ = c.tx.try_send(Out::End(status, why.clone()));
            }
            why
        };
        if why.is_none() {
            let said = match status {
                0 => "its shell exited".to_owned(),
                n => format!("its shell exited with status {n}"),
            };
            let name = lock(&self.name).clone();
            shells.forget(&name, &said);
        }
    }

    fn held(&self, hours: u64) -> Held {
        let running = self.running();
        let state = lock(&self.state);
        let detached = state.detached.map(|(_, secs)| secs);
        Held {
            listed: Listed {
                name: lock(&self.name).clone(),
                opened_by: self.owner_name.clone(),
                opened: self.opened,
                attached: state.clients.len(),
                detached,
                ends: detached.map(|d| d.saturating_add(hours.saturating_mul(3600))),
                // The line the person entered, while what it started
                // still runs; at the prompt it is history.
                job: running.as_ref().and(state.job.clone()),
                running,
                cwd: self.cwd(state.mirror.folder()),
                cols: state.size.cols,
                rows: state.size.rows,
            },
            fleet: self.fleet.clone(),
            owner: self.owner.clone(),
        }
    }

    /// The shell's current folder: what the system says of its process.
    /// On Windows a shell's own word comes first where it gives one
    /// (`reported`, OSC 7 or 9;9): PowerShell moves without changing its
    /// process's folder.
    fn cwd(&self, reported: Option<&str>) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            let _ = reported;
            let dir = std::fs::read_link(format!("/proc/{}/cwd", self.pid?)).ok()?;
            Some(crate::names::from_os(dir.as_os_str()))
        }
        #[cfg(target_os = "macos")]
        {
            let _ = reported;
            crate::hold::os::folder_of(self.pid?)
        }
        #[cfg(windows)]
        {
            reported
                .map(str::to_owned)
                .or_else(|| crate::hold::os::folder_of(self.pid?))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = reported;
            None
        }
    }

    /// Whether the shell itself has the terminal (it is at its prompt),
    /// where the system says.
    fn at_prompt(&self) -> Option<bool> {
        #[cfg(unix)]
        {
            let leader = lock(&self.master).process_group_leader()?;
            Some(Some(leader as u32) == self.pid)
        }
        #[cfg(windows)]
        {
            Some(crate::hold::os::newest_child(self.pid?).is_none())
        }
    }

    /// The program in the terminal's foreground, by its command line where
    /// the system gives one; `None` while the shell itself is (at its
    /// prompt).
    fn running(&self) -> Option<String> {
        #[cfg(unix)]
        {
            let leader = lock(&self.master).process_group_leader()?;
            if Some(leader as u32) == self.pid {
                return None;
            }
            crate::hold::os::command_line(leader as u32)
        }
        #[cfg(windows)]
        {
            crate::hold::os::newest_child(self.pid?)
        }
    }
}

/// Whether `data` is a report a terminal sends without a key being
/// pressed: an answer to a question the program asked (where the cursor
/// is, what the terminal is), a focus event, a pointer event, a reply to
/// an operating system command. They arrive whole, one to a write.
fn is_report(data: &[u8]) -> bool {
    let Some(rest) = data.strip_prefix(b"\x1b") else {
        return false;
    };
    match rest {
        // Focus in and out.
        b"[I" | b"[O" => true,
        // Replies to operating system commands and device control
        // strings (colors, the terminal's name).
        [b']' | b'P', ..] => true,
        // The pointer.
        [b'[', b'<' | b'M', ..] => true,
        [b'[', body @ .., last] => match last {
            // The cursor's place, or a status: digits and semicolons.
            b'R' | b'n' => body
                .iter()
                .all(|b| b.is_ascii_digit() || matches!(b, b';' | b'?')),
            // What the terminal is.
            b'c' => matches!(body.first(), Some(b'?' | b'>')),
            _ => false,
        },
        _ => false,
    }
}

// ---------------------------------------------------------------------
// Answering a host.

/// Counts a connected host for as long as it lives.
struct Caller<'a>(&'a Shells);

impl<'a> Caller<'a> {
    fn new(shells: &'a Shells) -> Self {
        lock(&shells.inner).callers += 1;
        Self(shells)
    }
}

impl Drop for Caller<'_> {
    fn drop(&mut self) {
        lock(&self.0.inner).callers -= 1;
    }
}

/// Answers one connection from a host until it closes. `process` says
/// this is a holder's own process, which a host may ask to retire.
pub(crate) async fn serve<S: Io + 'static>(mut stream: S, shells: Arc<Shells>, process: bool) {
    let _caller = Caller::new(&shells);
    loop {
        let ask = match recv::<_, Ask>(&mut stream).await {
            Ok(Some(Frame::Words(ask))) => ask,
            _ => return,
        };
        let reply = match ask {
            Ask::Hello { .. } => Reply::Hello(Hello {
                protocol: PROTOCOL,
                version: env!("CARGO_PKG_VERSION").to_owned(),
                pid: std::process::id(),
                since: shells.since,
            }),
            Ask::Retire { why } => {
                shells.end_all(None, &why);
                if process {
                    shells.retired.store(true, Ordering::SeqCst);
                    shells.changed.notify_waiters();
                }
                Reply::Done
            }
            Ask::List => {
                let hours = lock(&shells.inner).hours;
                Reply::Listing {
                    shells: shells.all().iter().map(|k| k.held(hours)).collect(),
                }
            }
            Ask::Start(start) => match shells.start(&start) {
                Ok(()) => Reply::Done,
                Err((code, why)) => Reply::Failed { code, why },
            },
            Ask::Rename { name, new } => match shells.rename(&name, &new) {
                Ok(()) => Reply::Done,
                Err((code, why)) => Reply::Failed { code, why },
            },
            Ask::Attach { name, size, device } => {
                let kept = lock(&shells.inner).shells.get(&name).cloned();
                let attached = kept
                    .as_ref()
                    .and_then(|k| k.attach(pty_size(size), &device).map(|a| (k.clone(), a)));
                let Some((kept, (replay, id, rx, nudge))) = attached else {
                    let _ = send_words(
                        &mut stream,
                        &Reply::Failed {
                            code: code::GONE,
                            why: String::new(),
                        },
                    )
                    .await;
                    continue;
                };
                attached_to(stream, &kept, id, replay, rx, nudge).await;
                kept.detach(id);
                return;
            }
            // Only an attached connection is resized.
            Ask::Resize { .. } => Reply::Done,
            Ask::End { name, why } => {
                let kept = lock(&shells.inner).shells.get(&name).cloned();
                let found = kept.is_some();
                if let Some(kept) = kept {
                    kept.end(&shells, &why);
                }
                Reply::Found { found }
            }
            Ask::EndAll { fleet, why } => {
                shells.end_all(fleet.as_deref(), &why);
                Reply::Done
            }
            Ask::Gone { name } => Reply::Why {
                why: lock(&shells.inner)
                    .gone
                    .iter()
                    .rev()
                    .find(|(n, _)| n == &name)
                    .map(|(_, why)| why.clone()),
            },
            Ask::Hours { hours } => {
                lock(&shells.inner).hours = hours.max(1);
                Reply::Done
            }
        };
        if send_words(&mut stream, &reply).await.is_err() {
            return;
        }
    }
}

/// Carries one attached connection: the keys and sizes it sends to the
/// shell, the shell's output to it, until it leaves or the shell ends.
async fn attached_to<S: Io + 'static>(
    stream: S,
    kept: &Arc<Kept>,
    id: u64,
    replay: Vec<u8>,
    mut rx: tokio::sync::mpsc::Receiver<Out>,
    nudge: bool,
) {
    let (mut from, mut to) = tokio::io::split(stream);
    if send_words(&mut to, &Reply::Attached { nudge })
        .await
        .is_err()
        || send_bytes(&mut to, &replay).await.is_err()
    {
        return;
    }
    if nudge {
        kept.nudge().await;
    }
    // What the host sends is read in a task of its own: a message half
    // read must not be dropped because the shell printed meanwhile.
    let typing = kept.clone();
    let mut reader = tokio::spawn(async move {
        loop {
            match recv::<_, Ask>(&mut from).await {
                Ok(Some(Frame::Bytes(data))) => typing.typed(id, Bytes::from(data)),
                Ok(Some(Frame::Words(Ask::Resize { size }))) => {
                    typing.resized(id, pty_size(size));
                }
                Ok(Some(Frame::Words(_))) => {}
                // The host let go (the device left, or the host itself
                // ended): the shell carries on.
                Ok(None) | Err(_) => return,
            }
        }
    });
    loop {
        tokio::select! {
            _ = &mut reader => break,
            out = rx.recv() => match out {
                Some(Out::Data(data)) => {
                    if send_bytes(&mut to, &data).await.is_err() {
                        break;
                    }
                }
                Some(Out::Note(note)) => {
                    if send_words(&mut to, &Reply::Note(note)).await.is_err() {
                        break;
                    }
                }
                Some(Out::End(status, why)) => {
                    let _ = send_words(&mut to, &Reply::Ended { status, why }).await;
                    break;
                }
                // Let go for falling behind: closed without an ending, so
                // the device attaches again.
                None => break,
            },
        }
    }
    reader.abort();
}
