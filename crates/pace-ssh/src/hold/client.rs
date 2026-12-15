//! The host's side of the shell holder ([`crate::hold`]): finding the one
//! that runs, starting one when a shell is asked for, and asking it.

use crate::{
    hold::os::{self as hold_os, Launch},
    hold::{
        Ask, Frame, Held, Hello, Io, PROTOCOL, Reply, Shells, Size, Start, recv, recv_words,
        send_bytes, send_words,
    },
    kept::code,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

/// How long a holder has to answer after it is started.
const STARTS_WITHIN: Duration = Duration::from_secs(8);

static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// Tells this program how to start a shell holder: its own program, and
/// what goes before `shells --at PLACE`. A program that never says holds
/// its kept shells itself, and they end with it.
pub fn hold_with(launch: Launch) {
    let _ = LAUNCH.set(launch);
}

/// Where this program's kept shells are.
#[derive(Clone)]
enum Kept {
    /// With a holder process, at the holder's place.
    Apart,
    /// In this program: no holder could be started.
    Here(Arc<Shells>),
}

/// The holder for one fleet folder, as this program reaches it.
pub(crate) struct Holder {
    place: PathBuf,
    /// A note beside the fleet folder, for `doctor`, while this program
    /// holds the shells itself.
    note: PathBuf,
    kept: tokio::sync::Mutex<Option<Kept>>,
}

/// One connection to a holder, after its greeting.
pub(crate) struct Conn {
    stream: Box<dyn Io>,
}

/// The file that says a host holds its kept shells itself, and why.
pub fn note_path(scope: &Path) -> PathBuf {
    let scope = std::path::absolute(scope).unwrap_or_else(|_| scope.to_path_buf());
    scope
        .parent()
        .unwrap_or(&scope)
        .join("kept-shells-in-host.txt")
}

impl Holder {
    /// The holder for the fleet folder `scope`: one for each, for as long
    /// as this program runs.
    pub(crate) fn for_scope(scope: &Path) -> Arc<Self> {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Holder>>>> = OnceLock::new();
        let place = crate::hold::place(scope);
        let mut all = ALL
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        all.entry(place.clone())
            .or_insert_with(|| {
                Arc::new(Self {
                    place,
                    note: note_path(scope),
                    kept: tokio::sync::Mutex::new(None),
                })
            })
            .clone()
    }

    /// Connects to a holder process and greets it. `None` when nobody
    /// answers there. One that speaks another version is retired: its
    /// shells end, each told why, and it is gone when this returns.
    async fn reach(&self) -> Result<Option<Conn>, String> {
        let Some(mut stream) = hold_os::connect(&self.place)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        send_words(&mut stream, &Ask::Hello { protocol: PROTOCOL })
            .await
            .map_err(|e| e.to_string())?;
        let hello = match recv_words::<_, Reply>(&mut stream).await {
            Ok(Reply::Hello(hello)) => hello,
            Ok(_) => return Err("the shell holder didn't say what it is".to_owned()),
            // It was exiting as this connected.
            Err(_) => return Ok(None),
        };
        if hello.protocol == PROTOCOL {
            return Ok(Some(Conn { stream }));
        }
        tracing::warn!(
            "the shell holder (version {}) and this host hold kept shells differently: its \
             shells end, and a new holder starts",
            hello.version
        );
        let _ = send_words(
            &mut stream,
            &Ask::Retire {
                why: "this computer's Pace Remote was updated to a version that holds kept \
                      shells differently"
                    .to_owned(),
            },
        )
        .await;
        let _ = recv_words::<_, Reply>(&mut stream).await;
        drop(stream);
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if matches!(hold_os::connect(&self.place).await, Ok(None)) {
                break;
            }
        }
        Ok(None)
    }

    /// A connection to wherever the shells are. With `start`, a holder is
    /// started when none runs; without, `None` then: nothing is kept.
    pub(crate) async fn open(&self, start: bool) -> Result<Option<Conn>, String> {
        let mut kept = self.kept.lock().await;
        if let Some(Kept::Here(shells)) = &*kept {
            return Ok(Some(Self::here(shells)));
        }
        if let Some(conn) = self.reach().await? {
            *kept = Some(Kept::Apart);
            return Ok(Some(conn));
        }
        if !start {
            return Ok(None);
        }
        let why = match self.launch().await {
            Ok(conn) => {
                *kept = Some(Kept::Apart);
                let _ = std::fs::remove_file(&self.note);
                return Ok(Some(conn));
            }
            Err(why) => why,
        };
        // No holder: the shells are held here, as they always were, and
        // end when this program does.
        tracing::warn!("kept shells are held in the host itself and end when it restarts: {why}");
        let _ = std::fs::write(&self.note, format!("{why}\n"));
        let shells = Shells::new();
        let sweeping = shells.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(5));
            loop {
                every.tick().await;
                sweeping.sweep();
            }
        });
        let conn = Self::here(&shells);
        *kept = Some(Kept::Here(shells));
        Ok(Some(conn))
    }

    /// Starts a holder and waits for it to answer.
    async fn launch(&self) -> Result<Conn, String> {
        let launch = LAUNCH
            .get()
            .ok_or("this program wasn't told how to start a shell holder")?;
        let how = hold_os::launch(launch, &self.place)
            .map_err(|e| format!("the shell holder couldn't be started: {e}"))?;
        let since = tokio::time::Instant::now();
        while since.elapsed() < STARTS_WITHIN {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Some(conn) = self.reach().await? {
                tracing::info!(
                    "kept shells are held apart from the host, by a process of their own \
                     ({how:?}), and outlive its restarts"
                );
                return Ok(conn);
            }
        }
        Err(format!(
            "the shell holder was started but didn't answer within {} seconds",
            STARTS_WITHIN.as_secs()
        ))
    }

    /// A connection to the shells this program holds itself: the same
    /// words as to a holder, over a pipe in memory.
    fn here(shells: &Arc<Shells>) -> Conn {
        let (ours, theirs) = tokio::io::duplex(256 * 1024);
        tokio::spawn(crate::hold::shells::serve(theirs, shells.clone(), false));
        Conn {
            stream: Box::new(ours),
        }
    }

    /// One question and its answer. `None` when nothing is kept and
    /// `start` did not ask for a holder.
    pub(crate) async fn ask(&self, ask: Ask, start: bool) -> Result<Option<Reply>, String> {
        let Some(mut conn) = self.open(start).await? else {
            return Ok(None);
        };
        conn.ask(&ask).await.map(Some)
    }

    /// The shells held now; none when no holder runs.
    pub(crate) async fn list(&self) -> Result<Vec<Held>, String> {
        match self.ask(Ask::List, false).await? {
            Some(Reply::Listing { shells }) => Ok(shells),
            Some(other) => Err(format!("the shell holder answered a list with {other:?}")),
            None => Ok(Vec::new()),
        }
    }

    /// Starts a shell, starting a holder for it when none runs.
    pub(crate) async fn start(&self, start: Start) -> Result<(), (u32, String)> {
        match self.ask(Ask::Start(Box::new(start)), true).await {
            Ok(Some(Reply::Done)) => Ok(()),
            Ok(Some(Reply::Failed { code, why })) => Err((code, why)),
            Ok(_) => Err((code::FAILED, "the shell holder didn't answer".to_owned())),
            Err(why) => Err((code::FAILED, why)),
        }
    }

    /// Attaches to the shell `name`: its screen, and the connection that
    /// carries it from here on. `None` when there is no such shell.
    pub(crate) async fn attach(
        &self,
        name: &str,
        size: Size,
        device: &str,
    ) -> Result<Option<Attachment>, String> {
        let Some(mut conn) = self.open(false).await? else {
            return Ok(None);
        };
        let ask = Ask::Attach {
            name: name.to_owned(),
            size,
            device: device.to_owned(),
        };
        match conn.ask(&ask).await? {
            Reply::Attached { .. } => {}
            Reply::Failed { .. } => return Ok(None),
            other => {
                return Err(format!(
                    "the shell holder answered an attach with {other:?}"
                ));
            }
        }
        let replay = match recv::<_, Reply>(&mut conn.stream).await {
            Ok(Some(Frame::Bytes(replay))) => replay,
            _ => return Err("the shell holder didn't send the shell's screen".to_owned()),
        };
        Ok(Some(Attachment {
            stream: conn.stream,
            replay,
        }))
    }

    /// Ends the shell `name`; whether there was one.
    pub(crate) async fn end(&self, name: &str, why: &str) -> Result<bool, String> {
        let ask = Ask::End {
            name: name.to_owned(),
            why: why.to_owned(),
        };
        match self.ask(ask, false).await? {
            Some(Reply::Found { found }) => Ok(found),
            _ => Ok(false),
        }
    }

    /// Calls the shell `name` by `new` from now on. An error is a
    /// [`crate::kept::code`] and the words.
    pub(crate) async fn rename(&self, name: &str, new: &str) -> Result<(), (u32, String)> {
        let ask = Ask::Rename {
            name: name.to_owned(),
            new: new.to_owned(),
        };
        match self.ask(ask, false).await {
            Ok(Some(Reply::Done)) => Ok(()),
            Ok(Some(Reply::Failed { code, why })) => Err((code, why)),
            Ok(_) => Err((
                crate::kept::code::GONE,
                format!("no kept shell called {name} is running"),
            )),
            Err(why) => Err((crate::kept::code::FAILED, why)),
        }
    }

    /// Ends every shell held (of one fleet, when named).
    pub(crate) async fn end_all(&self, fleet: Option<&str>, why: &str) {
        let ask = Ask::EndAll {
            fleet: fleet.map(str::to_owned),
            why: why.to_owned(),
        };
        if let Err(e) = self.ask(ask, false).await {
            tracing::warn!("could not end the kept shells: {e}");
        }
    }

    /// Why the shell `name` is gone, if whoever held it remembers.
    pub(crate) async fn gone(&self, name: &str) -> Option<String> {
        let ask = Ask::Gone {
            name: name.to_owned(),
        };
        match self.ask(ask, false).await {
            Ok(Some(Reply::Why { why })) => why,
            _ => None,
        }
    }

    /// Whether this program holds the shells itself, so that they end
    /// with it.
    pub(crate) async fn in_host(&self) -> bool {
        matches!(&*self.kept.lock().await, Some(Kept::Here(_)))
    }

    pub(crate) async fn hours(&self, hours: u64) {
        let _ = self.ask(Ask::Hours { hours }, false).await;
    }
}

impl Conn {
    async fn ask(&mut self, ask: &Ask) -> Result<Reply, String> {
        send_words(&mut self.stream, ask)
            .await
            .map_err(|e| format!("the shell holder went away: {e}"))?;
        recv_words(&mut self.stream)
            .await
            .map_err(|e| format!("the shell holder went away: {e}"))
    }
}

/// A connection attached to a shell.
pub(crate) struct Attachment {
    pub(crate) stream: Box<dyn Io>,
    /// What to send a terminal so it shows what the shell's shows.
    pub(crate) replay: Vec<u8>,
}

/// What an attached connection hears from the shell.
pub(crate) enum Heard {
    Data(Vec<u8>),
    Note(crate::kept::Note),
    Ended(u32, Option<String>),
}

impl Attachment {
    /// Splits into what the shell says, read in a task of its own, and
    /// the way to type and resize.
    pub(crate) fn split(self) -> (tokio::sync::mpsc::Receiver<Heard>, Typing) {
        let (mut from, to) = tokio::io::split(self.stream);
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let reader = tokio::spawn(async move {
            loop {
                let heard = match recv::<_, Reply>(&mut from).await {
                    Ok(Some(Frame::Bytes(data))) => Heard::Data(data),
                    Ok(Some(Frame::Words(Reply::Note(note)))) => Heard::Note(note),
                    Ok(Some(Frame::Words(Reply::Ended { status, why }))) => {
                        let _ = tx.send(Heard::Ended(status, why)).await;
                        return;
                    }
                    Ok(Some(Frame::Words(_))) => continue,
                    // Let go for falling behind, or the holder ended:
                    // closed without an ending.
                    Ok(None) | Err(_) => return,
                };
                if tx.send(heard).await.is_err() {
                    return;
                }
            }
        });
        (rx, Typing { to, reader })
    }
}

/// The way from an attached connection to its shell.
pub(crate) struct Typing {
    to: tokio::io::WriteHalf<Box<dyn Io>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Typing {
    pub(crate) async fn typed(&mut self, data: &[u8]) -> bool {
        send_bytes(&mut self.to, data).await.is_ok()
    }

    pub(crate) async fn resized(&mut self, size: Size) -> bool {
        send_words(&mut self.to, &Ask::Resize { size })
            .await
            .is_ok()
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// What holds a computer's kept shells, for `doctor` and `status`.
#[derive(Debug, Clone)]
pub enum Standing {
    /// A holder process, and how many shells it holds.
    Apart {
        /// What the holder said of itself.
        holder: Hello,
        /// How many shells it holds.
        shells: usize,
    },
    /// No holder runs: nothing is kept now. One starts with the next
    /// kept shell.
    Nothing,
    /// The host holds them itself, since no holder could be started.
    InHost {
        /// Why no holder could be started.
        why: String,
    },
    /// Something answers at the holder's place that is not this
    /// account's holder, or cannot be asked.
    Wrong {
        /// What was found there, or why it cannot be asked.
        why: String,
    },
}

/// What holds the kept shells of the fleet folder `scope`, asked from
/// any program this account runs.
pub async fn standing(scope: &Path) -> Standing {
    let place = crate::hold::place(scope);
    let mut stream = match hold_os::connect(&place).await {
        Ok(Some(stream)) => stream,
        Ok(None) => {
            return match std::fs::read_to_string(note_path(scope)) {
                Ok(why) => Standing::InHost {
                    why: why.trim().to_owned(),
                },
                Err(_) => Standing::Nothing,
            };
        }
        Err(e) => return Standing::Wrong { why: e.to_string() },
    };
    let asked = async {
        send_words(&mut stream, &Ask::Hello { protocol: PROTOCOL }).await?;
        let Reply::Hello(holder) = recv_words::<_, Reply>(&mut stream).await? else {
            return Err(std::io::Error::other("it didn't say what it is"));
        };
        if holder.protocol != PROTOCOL {
            return Ok((holder, 0));
        }
        send_words(&mut stream, &Ask::List).await?;
        let shells = match recv_words::<_, Reply>(&mut stream).await? {
            Reply::Listing { shells } => shells.len(),
            _ => 0,
        };
        Ok((holder, shells))
    };
    match asked.await {
        Ok((holder, shells)) => Standing::Apart { holder, shells },
        Err(e) => Standing::Wrong { why: e.to_string() },
    }
}

/// Ends every kept shell of the fleet folder `scope` and has their holder
/// exit, from any program this account runs: leaving the fleet, turning
/// sharing off, uninstalling. True when a holder was there.
pub async fn retire(scope: &Path, why: &str) -> bool {
    retire_at(&crate::hold::place(scope), why).await
}

/// [`retire`], for every holder this account has, whatever fleet folder
/// each was started for: what an uninstall runs, so no shell and no
/// holder is left behind. How many were there.
pub async fn retire_all(why: &str) -> usize {
    let mut retired = 0;
    for place in crate::hold::places() {
        if retire_at(&place, why).await {
            retired += 1;
        }
    }
    retired
}

async fn retire_at(place: &Path, why: &str) -> bool {
    let Ok(Some(mut stream)) = hold_os::connect(place).await else {
        return false;
    };
    let said = send_words(
        &mut stream,
        &Ask::Retire {
            why: why.to_owned(),
        },
    )
    .await;
    let _ = recv_words::<_, Reply>(&mut stream).await;
    drop(stream);
    // Gone when nobody answers there anymore.
    for _ in 0..50 {
        if matches!(hold_os::connect(place).await, Ok(None)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    said.is_ok()
}

/// `pace-host shells --at PLACE`: holds this account's kept shells until
/// a host retires it, it is asked to stop, or it has held nothing and
/// answered nobody for a little while.
pub async fn run(place: &Path) -> anyhow::Result<()> {
    /// How long a holder with no shell and no caller stays.
    const LINGER: Duration = Duration::from_secs(20);
    let mut listener = hold_os::Listener::bind(place).await?;
    let shells = Shells::new();
    tracing::info!(
        "holding this account's kept shells at {} (process {})",
        place.display(),
        std::process::id()
    );
    let stopped = stop_signal();
    tokio::pin!(stopped);
    let mut every = tokio::time::interval(Duration::from_secs(5));
    let why = loop {
        tokio::select! {
            caller = listener.accept() => match caller {
                Ok(stream) => {
                    tokio::spawn(crate::hold::shells::serve(stream, shells.clone(), true));
                }
                Err(e) => {
                    tracing::warn!("the shell holder's channel failed: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            _ = every.tick() => {
                shells.sweep();
                if shells.idle_for(LINGER) {
                    break None;
                }
            }
            _ = shells.until_retired() => break None,
            _ = &mut stopped => break Some("the process that holds this computer's kept shells was stopped"),
        }
    };
    drop(listener);
    if let Some(why) = why {
        shells.end_all(None, why);
    }
    // Let each shell's ending reach whoever is attached, and its
    // programs take their hang-up.
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(())
}

/// Resolves when the holder is asked to stop.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut terminate), Ok(mut interrupt)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return std::future::pending().await;
        };
        // A hang-up is not a stop: the terminal a host was started from
        // may close, and the shells stay.
        let _hangup = signal(SignalKind::hangup());
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    }
    #[cfg(not(unix))]
    std::future::pending::<()>().await
}
