//! A scripted peer for each role of the protocol (`docs/protocol.md`), so
//! an implementation of a host or a viewer can be checked from outside.
//!
//! `pace-conform host` plays a viewer against a running host, and
//! `pace-conform viewer` plays a host for a real viewer to open. Each walks
//! the handshake, the fleet exchange, the session's channels, the loss
//! recovery, sound, monitors, controllers, the clipboard, files, guests and
//! the fleet's changes, prints one line a step, and exits non-zero if any
//! failed. A step the peer's setup leaves nothing to check says `skip`, and
//! why. What would change the computer checked (its clipboard, its
//! Downloads, its fleet) runs only when asked (`--changes`).
//!
//! It builds its messages from the document's JSON and reads the video
//! header by its offsets, so what it checks is the wire and not this
//! repository's types.

mod host;
mod on_host;
mod on_viewer;
mod viewer;

use anyhow::{Context, Result, anyhow, ensure};
use clap::{Parser, Subcommand};
use pace_network::{Identity, NetError};
use pace_protocol::{control::Control, video::HEADER_LEN};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::timeout;

/// How long a step waits for an answer.
pub(crate) const WAIT: Duration = Duration::from_secs(5);

#[derive(Parser)]
#[command(
    version,
    about = "Checks a Pace Remote host or viewer against the protocol"
)]
struct Cli {
    #[command(subcommand)]
    command: Role,
}

#[derive(Subcommand)]
enum Role {
    /// Play a viewer against a running host.
    Host {
        /// The host's address and stream port.
        #[arg(long)]
        at: SocketAddr,
        /// A device key the host's roster admits as a viewer (a PEM file).
        #[arg(long)]
        key: PathBuf,
        /// Also run the steps that change the computer checked: put text
        /// on its clipboard, save small files in its Downloads, change what
        /// its picture shows, blank its monitors a moment, make an invite.
        /// Only on a computer you mean to test.
        #[arg(long)]
        changes: bool,
        /// With --changes: a shell command, run here, that copies
        /// `$CONFORM_TEXT` to the host's clipboard, to check what the host
        /// offers. Without it that step says `skip`.
        #[arg(long, value_name = "COMMAND", requires = "changes")]
        copy_on_host: Option<String>,
        /// With --changes: an admin device's fleet folder. Signs a member
        /// in and removes it again, to check how the host takes the
        /// fleet's changes. Without it that step says `skip`.
        #[arg(long, value_name = "DIR", requires = "changes")]
        admin_fleet: Option<PathBuf>,
        /// Open the session on a screen the host adds for it, beside its
        /// monitors, turn it on its side and back, and stop at once if it
        /// shows one of its own instead: for a computer whose real screens
        /// must not be sent anywhere.
        #[arg(long, conflicts_with = "changes")]
        added_screen: bool,
        /// Offer HEVC before H.264, so a host's HEVC recovery frames are
        /// checked (section 7.5); its H.264 ones are checked without.
        #[arg(long)]
        hevc: bool,
        /// With --added-screen: also blank the host's own monitors, and
        /// check they stay blank through the turn (section 5.6). Only on a
        /// computer whose monitors nobody is using.
        #[arg(long, requires = "added_screen")]
        privacy: bool,
        /// Keep what the host sent, a file each, in DIR: seeds for the
        /// fuzz targets (docs/fuzzing.md).
        #[arg(long, value_name = "DIR")]
        keep: Option<PathBuf>,
    },
    /// Play a host for a real viewer to open.
    Viewer {
        /// The address to listen on.
        #[arg(long)]
        listen: SocketAddr,
        /// The key the viewer expects of this host (a PEM file).
        #[arg(long)]
        key: PathBuf,
        /// How long to wait for the viewer, in seconds.
        #[arg(long, default_value_t = 60)]
        wait: u64,
        /// Play a computer the viewer opens as its guest: prints an invite
        /// link to open with `pace open --guest LINK --as NAME`.
        #[arg(long)]
        guest: bool,
        /// A shell command, run here, that prints the viewer's clipboard,
        /// to check that what the host offered got there.
        #[arg(long, value_name = "COMMAND")]
        read_clipboard: Option<String>,
        /// The viewer was started to send two files (`--send-files A B`, a
        /// test switch of `pace-viewer connect`): take the first and refuse
        /// the second.
        #[arg(long)]
        expect_files: bool,
        /// Keep what the viewer sent, a file each, in DIR: seeds for the
        /// fuzz targets (docs/fuzzing.md).
        #[arg(long, value_name = "DIR")]
        keep: Option<PathBuf>,
    },
}

/// What was checked, a line each.
#[derive(Default)]
pub(crate) struct Report {
    passed: u32,
    failed: u32,
}

impl Report {
    pub(crate) fn skip(&self, name: &str, why: &str) {
        println!("skip  {name}: {why}");
    }

    pub(crate) fn step<T>(&mut self, name: &str, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => {
                println!("pass  {name}");
                self.passed += 1;
                Some(value)
            }
            Err(e) => {
                println!("FAIL  {name}: {e:#}");
                self.failed += 1;
                None
            }
        }
    }

    pub(crate) fn finish(&self) -> Result<()> {
        println!("{} passed, {} failed", self.passed, self.failed);
        ensure!(self.failed == 0, "the peer does not conform");
        Ok(())
    }
}

/// The fields of a video datagram's header (section 7.1) this peer reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fragment {
    pub keyframe: bool,
    /// For a recovery frame, the first frame it skips (section 7.5).
    pub recovers_from: Option<u32>,
    pub stream: u16,
    pub frame: u32,
    pub index: u16,
    pub count: u16,
}

pub(crate) fn fragment(packet: &[u8]) -> Option<Fragment> {
    if packet.len() < HEADER_LEN || packet[0] != 1 {
        return None;
    }
    Some(Fragment {
        keyframe: packet[1] & 1 != 0,
        recovers_from: (packet[1] & 32 != 0)
            .then(|| u32::from_le_bytes([packet[32], packet[33], packet[34], packet[35]])),
        stream: u16::from_le_bytes([packet[2], packet[3]]),
        frame: u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]),
        index: u16::from_le_bytes([packet[8], packet[9]]),
        count: u16::from_le_bytes([packet[10], packet[11]]),
    })
}

pub(crate) fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}

fn identity(path: &Path) -> Result<Identity> {
    // Read, never moved: the file stays as it was given, for the next run.
    if path.is_file() {
        let pem = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        return Identity::from_pem(&pem).with_context(|| format!("cannot read {}", path.display()));
    }
    // A device's own key, kept in a store: the path names its note.
    Identity::load_for(path, pace_network::KeyUse::Device)
        .with_context(|| format!("cannot read {}", path.display()))?
        .ok_or_else(|| anyhow!("no key at {}", path.display()))
}

/// A message from its JSON, as the document prints it.
pub(crate) fn message(json: String) -> Result<Control> {
    Control::decode_body(json.as_bytes()).with_context(|| format!("bad script message: {json}"))
}

/// Where `--keep` puts what the peer sent, if it was given.
static KEEP: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Most files kept of one kind: a session sends thousands of video
/// fragments, and a few dozen of each kind make the seeds.
const KEEP_EACH: u32 = 64;

fn keep(kind: &str, bytes: &[u8]) {
    use std::{collections::HashMap, sync::Mutex};
    static COUNTS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
    let Some(dir) = KEEP.get() else {
        return;
    };
    let n = {
        let mut counts = COUNTS.lock().unwrap();
        let n = counts
            .get_or_insert_default()
            .entry(kind.to_owned())
            .or_default();
        *n += 1;
        *n
    };
    if n > KEEP_EACH {
        return;
    }
    let dir = dir.join(kind);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{n:03}")), bytes);
}

/// A datagram the peer sent, kept under its kind's number with `--keep`.
pub(crate) fn kept_datagram(packet: &[u8]) {
    if let Some(kind) = packet.first() {
        keep(&format!("datagram-{kind}"), packet);
    }
}

/// Bytes of the viewer's input stream, kept in one file as they came.
pub(crate) fn kept_input(bytes: &[u8]) {
    use std::io::Write;
    let Some(dir) = KEEP.get() else {
        return;
    };
    let _ = std::fs::create_dir_all(dir.join("input"));
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("input").join("stream"))
    {
        let _ = file.write_all(bytes);
    }
}

/// A sharing message the peer sent, kept framed as it came with `--keep`.
pub(crate) fn kept_share(body: &[u8]) {
    let mut framed = (body.len() as u32).to_le_bytes().to_vec();
    framed.extend_from_slice(body);
    keep("share", &framed);
}

/// `pace_network::recv_control`, keeping each message with `--keep`,
/// framed as it came.
pub(crate) async fn recv_control(
    stream: &mut quinn::RecvStream,
) -> Result<Option<Control>, NetError> {
    let message = pace_network::recv_control(stream).await?;
    if let Some(message) = &message {
        keep("control", &message.encode());
    }
    Ok(message)
}

pub(crate) async fn next_control(
    stream: &mut quinn::RecvStream,
    wait: Duration,
) -> Result<Control> {
    timeout(wait, recv_control(stream))
        .await
        .context("nothing arrived in time")??
        .ok_or_else(|| anyhow!("the stream ended"))
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Role::Host {
            at,
            key,
            changes,
            copy_on_host,
            admin_fleet,
            added_screen,
            hevc,
            privacy,
            keep,
        } => {
            if let Some(dir) = keep {
                let _ = KEEP.set(dir);
            }
            let options = host::Options {
                changes,
                copy_on_host,
                admin_fleet,
                added_screen,
                hevc,
                privacy,
            };
            host::check(at, &identity(&key)?, &options).await
        }
        Role::Viewer {
            listen,
            key,
            wait,
            guest,
            read_clipboard,
            expect_files,
            keep,
        } => {
            if let Some(dir) = keep {
                let _ = KEEP.set(dir);
            }
            let wait = Duration::from_secs(wait);
            let identity = identity(&key)?;
            if guest {
                on_viewer::check_guest(listen, &identity, wait).await
            } else {
                viewer::check(
                    listen,
                    &identity,
                    wait,
                    read_clipboard.as_deref(),
                    expect_files,
                )
                .await
            }
        }
    }
}

/// A command line for this system's shell, for the options that name one
/// (`--copy-on-host`, `--read-clipboard`).
pub(crate) fn shell(line: &str) -> std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new("cmd");
        // cmd.exe parses its own command line: Rust's quoting would change it.
        command.arg("/C").raw_arg(line);
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(line);
        command
    }
}
