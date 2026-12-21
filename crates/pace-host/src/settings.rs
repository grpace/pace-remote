//! The host's settings: what `pace share now` serves and how it streams,
//! kept in `host-settings.json` in the host's data directory so a host the
//! service starts can be changed without a command line.
//!
//! Each setting comes from a flag given to `run` (which wins for that run),
//! else the file, else its default. A running host reads the file again
//! when it changes: SSH and the clipboard switch at once,
//! stream settings apply from the next session.
//!
//! The file decides whether SSH is let in, so it must be
//! changeable only by the user the host runs as: it is written private, and
//! refused when other users could write it.
//!
//! A new setting is one entry in [`KEYS`], one flag in `run` that fills
//! [`Values`], and one place that reads it.

use crate::encode::{ChromaChoice, CodecChoice, EncoderChoice, PresetChoice};
use anyhow::{Context, bail};
use clap::ValueEnum;
use serde_json::{Map, Value};
use std::{
    net::SocketAddrV4,
    path::{Path, PathBuf},
};

pub const FILE: &str = "host-settings.json";
/// Which flags the running host was started with, for `fleet
/// share` to say where a value came from.
const RUNNING: &str = "settings-running.json";

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Number {
        min: u64,
        max: u64,
    },
    /// A number, or `auto` for one the host works out.
    NumberOrAuto {
        min: u64,
        max: u64,
    },
    Choice(fn() -> Vec<String>),
    /// A public IPv4 address and port, or `off`.
    PublicPlace,
}

/// When a running host applies a change.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Applies {
    Now,
    NextSession,
}

pub struct Key {
    pub name: &'static str,
    kind: Kind,
    default: fn() -> Value,
    pub help: &'static str,
    pub applies: Applies,
}

fn choices<T: ValueEnum>() -> Vec<String> {
    T::value_variants()
        .iter()
        .filter_map(|v| Some(v.to_possible_value()?.get_name().to_owned()))
        .collect()
}

fn name_of<T: ValueEnum>(value: T) -> Value {
    Value::String(
        value
            .to_possible_value()
            .map(|v| v.get_name().to_owned())
            .unwrap_or_default(),
    )
}

pub const KEYS: &[Key] = &[
    Key {
        name: "ssh",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "SSH and SFTP for the devices in this fleet",
        applies: Applies::Now,
    },
    Key {
        name: "ssh-port",
        kind: Kind::Number { min: 1, max: 65535 },
        default: || Value::from(pace_ssh::DEFAULT_PORT),
        help: "TCP port for SSH",
        applies: Applies::Now,
    },
    Key {
        name: "port",
        kind: Kind::Number { min: 1, max: 65535 },
        default: || Value::from(pace_protocol::DEFAULT_PORT),
        help: "UDP port this computer's screen is served on",
        applies: Applies::Now,
    },
    Key {
        name: "guest-port",
        kind: Kind::Number { min: 1, max: 65535 },
        default: || Value::from(pace_protocol::guest::DEFAULT_PORT),
        help: "UDP port guests are heard on, open only while an invite lives",
        applies: Applies::Now,
    },
    Key {
        name: "guest-public",
        kind: Kind::PublicPlace,
        default: || Value::String("off".to_owned()),
        help: "public address and port you forwarded to the guest port by hand, for invites to \
               someone elsewhere",
        applies: Applies::Now,
    },
    Key {
        name: "guest-web",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "let a guest watch in a web browser, with nothing installed",
        applies: Applies::Now,
    },
    Key {
        name: "local-network",
        kind: Kind::Bool,
        default: || Value::Bool(false),
        help: "also listen on the local network, where your devices find this computer",
        applies: Applies::Now,
    },
    Key {
        name: "open-to-internet",
        kind: Kind::Bool,
        default: || Value::Bool(false),
        help: "listen on every address, for a port you forward: only the fleet's keys get in",
        applies: Applies::Now,
    },
    Key {
        name: "codec",
        kind: Kind::Choice(choices::<CodecChoice>),
        default: || name_of(CodecChoice::default()),
        help: "video codec",
        applies: Applies::NextSession,
    },
    Key {
        name: "chroma",
        kind: Kind::Choice(choices::<ChromaChoice>),
        default: || name_of(ChromaChoice::default()),
        help: "chroma sampling to prefer",
        applies: Applies::NextSession,
    },
    Key {
        name: "encoder",
        kind: Kind::Choice(choices::<EncoderChoice>),
        default: || name_of(EncoderChoice::default()),
        help: "video encoder",
        applies: Applies::NextSession,
    },
    Key {
        name: "encoder-preset",
        kind: Kind::Choice(choices::<PresetChoice>),
        default: || name_of(PresetChoice::default()),
        help: "how long the GPU encoder may work on a frame: p1 is fastest (NVENC's auto), p3 spends more GPU time for fewer bits",
        applies: Applies::NextSession,
    },
    Key {
        name: "fps",
        kind: Kind::Number { min: 1, max: 240 },
        default: || Value::from(120),
        help: "highest frame rate a viewer may ask for (above 60, a 1080p picture)",
        applies: Applies::NextSession,
    },
    Key {
        name: "bitrate",
        kind: Kind::NumberOrAuto {
            min: 100,
            max: 1_000_000,
        },
        default: || Value::from("auto"),
        help: "highest video bitrate, kilobits per second (auto: by the picture's size and frame rate)",
        applies: Applies::NextSession,
    },
    Key {
        name: "min-bitrate",
        kind: Kind::Number {
            min: 100,
            max: 1_000_000,
        },
        default: || Value::from(300),
        help: "lowest video bitrate on a slow network, kilobits per second",
        applies: Applies::NextSession,
    },
    Key {
        name: "adaptive",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "follow the network: lower the bitrate, then frame rate, when it is slow",
        applies: Applies::NextSession,
    },
    Key {
        name: "agent-marks",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "while an AI agent uses this computer, outline what it looks at and mark where it \
               points (its chip with Stop shows either way)",
        applies: Applies::Now,
    },
    Key {
        name: "clipboard",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "share the clipboard with viewers, both ways",
        applies: Applies::Now,
    },
    Key {
        name: "file-drop",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "accept files dropped on a viewer's window",
        applies: Applies::NextSession,
    },
    Key {
        name: "file-drop-limit",
        kind: Kind::Number {
            min: 1,
            max: 1 << 20,
        },
        default: || Value::from(crate::files::DEFAULT_LIMIT_MIB),
        help: "largest file a viewer may drop, in MiB (4096 is 4 GiB)",
        applies: Applies::NextSession,
    },
    Key {
        name: "audio",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "send this computer's sound to viewers",
        applies: Applies::NextSession,
    },
    Key {
        name: "microphone",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "let a viewer turn on its microphone here (Linux, macOS)",
        applies: Applies::NextSession,
    },
    Key {
        name: "gamepads",
        kind: Kind::Bool,
        default: || Value::Bool(true),
        help: "let viewers' game controllers play games here",
        applies: Applies::NextSession,
    },
    Key {
        name: "gamepads-as-themselves",
        kind: Kind::Bool,
        // On Windows a virtual DualShock 4 is invisible to games that read
        // only XInput, and gets no rumble back: Xbox unless asked.
        default: || Value::Bool(cfg!(not(windows))),
        help: "present a PlayStation or Nintendo controller as itself rather than as an Xbox one",
        applies: Applies::NextSession,
    },
    Key {
        name: "audio-bitrate",
        kind: Kind::Number { min: 16, max: 512 },
        default: || Value::from(pace_protocol::audio::DEFAULT_BITRATE_KBPS),
        help: "sound bitrate, kilobits per second",
        applies: Applies::NextSession,
    },
    Key {
        name: "fec",
        kind: Kind::Number { min: 0, max: 100 },
        default: || Value::from(pace_protocol::video::DEFAULT_FEC_PERCENT),
        help: "parity per video frame, percent of its packets",
        applies: Applies::NextSession,
    },
];

fn key(name: &str) -> anyhow::Result<&'static Key> {
    KEYS.iter().find(|k| k.name == name).with_context(|| {
        format!(
            "there is no setting called {name}. The settings are: {}",
            KEYS.iter().map(|k| k.name).collect::<Vec<_>>().join(", ")
        )
    })
}

/// Checks a value for a setting and gives it its stored form: `on`, `off`,
/// `yes`, `no`, `true`, `false` for switches; a number in range; one of
/// the choices.
pub fn parse(name: &str, text: &str) -> anyhow::Result<Value> {
    let key = key(name)?;
    let text = text.trim();
    match key.kind {
        Kind::Bool => match text.to_ascii_lowercase().as_str() {
            "on" | "yes" | "true" | "1" => Ok(Value::Bool(true)),
            "off" | "no" | "false" | "0" => Ok(Value::Bool(false)),
            _ => bail!("{name} is on or off, not {text:?}"),
        },
        Kind::Number { min, max } => match text.parse::<u64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(Value::from(n)),
            _ => bail!("{name} is a whole number from {min} to {max}, not {text:?}"),
        },
        Kind::NumberOrAuto { .. } if text.eq_ignore_ascii_case("auto") => Ok(Value::from("auto")),
        Kind::NumberOrAuto { min, max } => match text.parse::<u64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(Value::from(n)),
            _ => bail!("{name} is auto, or a whole number from {min} to {max}, not {text:?}"),
        },
        Kind::Choice(list) => {
            let list = list();
            match list.iter().find(|c| c.eq_ignore_ascii_case(text)) {
                Some(c) => Ok(Value::String(c.clone())),
                None => bail!("{name} is one of {}, not {text:?}", list.join(", ")),
            }
        }
        Kind::PublicPlace if text.is_empty() || text.eq_ignore_ascii_case("off") => {
            Ok(Value::String("off".to_owned()))
        }
        Kind::PublicPlace => match text.parse::<SocketAddrV4>() {
            Ok(at) if at.port() != 0 && pace_network::portmap::judge_outside(*at.ip()).is_ok() => {
                Ok(Value::String(at.to_string()))
            }
            _ => bail!(
                "{name} is your public IPv4 address and the port you forwarded, like \
                 203.0.113.7:47603, not {text:?}"
            ),
        },
    }
}

/// How a stored value reads.
fn show(value: &Value) -> String {
    match value {
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Setting values by name: what the file holds, or the flags given.
pub type Values = Map<String, Value>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Flag,
    File,
    Default,
}

/// Every setting with its value in force and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    values: Vec<(&'static str, Value, Source)>,
}

impl Resolved {
    pub fn new(file: &Values, flags: &Values) -> Self {
        let values = KEYS
            .iter()
            .map(|k| {
                let valid = |v: &Value| parse(k.name, &show(v)).ok();
                if let Some(v) = flags.get(k.name).and_then(valid) {
                    (k.name, v, Source::Flag)
                } else if let Some(v) = file.get(k.name).and_then(valid) {
                    (k.name, v, Source::File)
                } else {
                    (k.name, (k.default)(), Source::Default)
                }
            })
            .collect();
        Self { values }
    }

    fn value(&self, name: &str) -> &Value {
        &self
            .values
            .iter()
            .find(|(n, _, _)| *n == name)
            .expect("every key is resolved")
            .1
    }

    pub fn source(&self, name: &str) -> Source {
        self.values
            .iter()
            .find(|(n, _, _)| *n == name)
            .expect("every key is resolved")
            .2
    }

    pub fn bool(&self, name: &str) -> bool {
        self.value(name).as_bool().unwrap_or(false)
    }

    pub fn number(&self, name: &str) -> u64 {
        self.value(name).as_u64().unwrap_or(0)
    }

    /// The number chosen, or `None` on `auto`.
    pub fn number_or_auto(&self, name: &str) -> Option<u64> {
        self.value(name).as_u64()
    }

    /// A public address and port, where one is set.
    pub fn place(&self, name: &str) -> Option<SocketAddrV4> {
        self.value(name).as_str()?.parse().ok()
    }

    pub fn choice<T: ValueEnum + Default>(&self, name: &str) -> T {
        self.value(name)
            .as_str()
            .and_then(|s| T::from_str(s, true).ok())
            .unwrap_or_default()
    }
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Refuses a settings file another user could have written: it turns SSH
/// on.
#[cfg(unix)]
fn check_private(path: &Path, meta: &std::fs::Metadata) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me {
        bail!(
            "{} belongs to another user, so it isn't read: it decides who may log in here. Remove \
             it, and set the settings again with `pace share set`",
            path.display()
        );
    }
    if meta.mode() & 0o022 != 0 {
        bail!(
            "{} can be changed by other users (mode {:o}), so it isn't read: it decides who may \
             log in here. Run `chmod 600 {}`",
            path.display(),
            meta.mode() & 0o777,
            path.display()
        );
    }
    Ok(())
}

/// The same on Windows, from the file's owner and access list: only the
/// system, administrators, this account and (in a service's folder) the
/// account it was installed for may be able to change it.
#[cfg(windows)]
fn check_private(path: &Path, _meta: &std::fs::Metadata) -> anyhow::Result<()> {
    pace_network::machine::check_who_changes(path).map_err(|why| {
        anyhow::anyhow!(
            "{} isn't read, because {why}: it decides who may log in here. Delete it, and set the \
             settings again with `pace share set`",
            path.display()
        )
    })
}

/// The most of the file that is read: far more than every setting takes.
const MOST: u64 = 256 * 1024;

/// The file's text, when it is one only this user could have written
/// (`None` when there is no file). It is opened once, and the file that
/// was opened is the one checked and read, so it cannot be another one by
/// the time it is read.
pub fn read_checked(data_dir: &Path) -> anyhow::Result<Option<String>> {
    use std::io::Read;
    let path = path(data_dir);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Not blocking: a pipe at this name is no settings file.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let meta = file
        .metadata()
        .with_context(|| format!("cannot read {}", path.display()))?;
    check_private(&path, &meta)?;
    if !meta.is_file() {
        bail!("{} is not a file, so it isn't read", path.display());
    }
    let mut text = String::new();
    file.take(MOST)
        .read_to_string(&mut text)
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(Some(text))
}

/// What the file holds. No file is no settings.
pub fn load(data_dir: &Path) -> anyhow::Result<Values> {
    let path = path(data_dir);
    let Some(text) = read_checked(data_dir)? else {
        return Ok(Values::new());
    };
    let values: Values = serde_json::from_str(&text)
        .with_context(|| format!("{} isn't a settings file", path.display()))?;
    for (name, value) in &values {
        if let Err(e) = parse(name, &show(value)) {
            tracing::warn!("{}: ignored: {e:#}", path.display());
        }
    }
    Ok(values)
}

/// When the file last changed, to notice a new version.
pub fn stamp(data_dir: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path(data_dir)).ok()?.modified().ok()
}

fn write(path: &Path, values: &Values) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(values)? + "\n";
    // Written beside it, then moved over it, so a running host never reads
    // half a file.
    let tmp = path.with_extension("json.new");
    let _ = std::fs::remove_file(&tmp);
    pace_network::write_private(&tmp, text.as_bytes())
        .with_context(|| format!("can't write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("can't write {}", path.display()))
}

/// The flags the running host was given, written when it starts.
pub fn record_running(data_dir: &Path, flags: &Values) {
    let record = serde_json::json!({ "pid": std::process::id(), "flags": flags });
    let dir = pace_network::machine::service_dir(data_dir);
    let _ = pace_network::machine::make_service_dir(&dir);
    let path = dir.join(RUNNING);
    let _ = std::fs::remove_file(&path);
    let _ = pace_network::write_private(&path, record.to_string().as_bytes());
}

pub fn clear_running(data_dir: &Path) {
    let _ = std::fs::remove_file(pace_network::machine::service_dir(data_dir).join(RUNNING));
}

/// The settings in force on the host running now (its flags win), or, with
/// none running, the ones the next run would start with.
pub fn in_force(data_dir: &Path) -> Resolved {
    let file = load(data_dir).unwrap_or_default();
    let flags = running_flags(data_dir).map(|(_, f)| f).unwrap_or_default();
    Resolved::new(&file, &flags)
}

/// The flags of a host running now, if one recorded them.
pub(crate) fn running_flags(data_dir: &Path) -> Option<(u32, Values)> {
    let record: Value = serde_json::from_slice(
        &std::fs::read(pace_network::machine::service_dir(data_dir).join(RUNNING)).ok()?,
    )
    .ok()?;
    let pid = record.get("pid")?.as_u64()? as u32;
    if !crate::service::host_alive(pid) {
        return None;
    }
    Some((pid, record.get("flags")?.as_object()?.clone()))
}

#[derive(Debug, clap::Subcommand)]
pub enum SettingsCommand {
    /// Change a setting, such as `set ssh on`. A running host applies it
    /// within a few seconds, or from its next session: what it prints
    /// says which.
    Set {
        /// The setting, as `pace share` lists it.
        name: String,
        /// `on` or `off`, a number, or one of the setting's choices.
        value: String,
    },
    /// Put a setting back to its default.
    Unset {
        /// The setting, as `pace share` lists it.
        name: String,
    },
    /// Run as a computer starts sharing: with no tailnet in use, turn
    /// Local Network on, unless someone already chose. Of no use by hand.
    #[command(hide = true)]
    WithoutTailnet,
}

/// What [`without_tailnet`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct WithoutTailnet {
    /// It turned Local Network on just now.
    pub turned_on: bool,
    /// Windows Firewall still has to be told (an administrator's step).
    pub needs_firewall: bool,
}

/// A computer with no tailnet in use is reached by nobody until another way
/// is on, so sharing one turns Local Network on. A value someone set stays,
/// off included, and so does a computer already open to the internet. A
/// stand-in machine is only ever put on a real network on a port of its own.
pub fn without_tailnet(data_dir: &Path, tailnet_home: &Path, json: bool) -> anyhow::Result<()> {
    let mut values = load(data_dir)?;
    let settings = Resolved::new(&values, &Values::new());
    let stand_in_default =
        pace_network::standin::only() && settings.source("port") == Source::Default;
    let undecided = !values.contains_key("local-network")
        && !settings.bool("open-to-internet")
        && !stand_in_default;
    let turned_on = undecided
        && !tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(pace_network::tailnet::in_use(tailnet_home));
    if turned_on {
        values.insert("local-network".to_owned(), Value::Bool(true));
        std::fs::create_dir_all(data_dir)
            .with_context(|| format!("can't create {}", data_dir.display()))?;
        write(&path(data_dir), &values)?;
    }
    #[cfg(windows)]
    let settings = Resolved::new(&values, &Values::new());
    #[cfg(windows)]
    let needs_firewall = crate::windows::firewall::switch_needs_rule(&settings);
    #[cfg(not(windows))]
    let needs_firewall = false;
    if json {
        println!(
            "{}",
            serde_json::to_string(&WithoutTailnet {
                turned_on,
                needs_firewall
            })?
        );
        return Ok(());
    }
    if turned_on {
        println!(
            "No Tailscale is in use here, so Local Network is on: your fleet's devices on the \
             same network find this computer and open it, and only a device your fleet lists \
             gets in. `pace share set local-network off` turns it off."
        );
    }
    #[cfg(windows)]
    if needs_firewall {
        crate::windows::firewall::after_switch(&settings);
    }
    Ok(())
}

/// `pace share`: prints the settings in force, or changes one.
pub fn command(
    data_dir: &Path,
    custom_data_dir: bool,
    command: Option<SettingsCommand>,
    json: bool,
) -> anyhow::Result<()> {
    let path = path(data_dir);
    match command {
        Some(SettingsCommand::Set { name, value }) => {
            let value = parse(&name, &value)?;
            let mut values = load(data_dir)?;
            let before = values.insert(name.clone(), value.clone());
            std::fs::create_dir_all(data_dir)
                .with_context(|| format!("can't create {}", data_dir.display()))?;
            write(&path, &values)?;
            println!(
                "{name}: {}{}. {}",
                show(&value),
                before
                    .map(|b| format!(" (was {})", show(&b)))
                    .unwrap_or_default(),
                applies_note(&name)
            );
            if let Some((pid, flags)) = running_flags(data_dir)
                && flags.contains_key(&name)
            {
                println!(
                    "The running host (process {pid}) was started with a flag for {name}, \
                     which wins until it is started without it."
                );
            }
            #[cfg(windows)]
            if matches!(name.as_str(), "local-network" | "open-to-internet") {
                crate::windows::firewall::after_switch(&Resolved::new(&values, &Values::new()));
            }
            Ok(())
        }
        Some(SettingsCommand::Unset { name }) => {
            key(&name)?;
            let mut values = load(data_dir)?;
            if values.remove(&name).is_some() {
                write(&path, &values)?;
            }
            println!("{name}: back to its default. {}", applies_note(&name));
            #[cfg(windows)]
            if matches!(name.as_str(), "local-network" | "open-to-internet") {
                crate::windows::firewall::after_switch(&Resolved::new(&values, &Values::new()));
            }
            Ok(())
        }
        // Handled by the caller, which knows the fleet's folder.
        Some(SettingsCommand::WithoutTailnet) => Ok(()),
        None => {
            let file = load(data_dir)?;
            let running = running_flags(data_dir);
            let flags = running.as_ref().map(|(_, f)| f.clone()).unwrap_or_default();
            let resolved = Resolved::new(&file, &flags);
            if json {
                let settings: Vec<Value> = resolved
                    .values
                    .iter()
                    .map(|(name, value, source)| {
                        let key = key(name).expect("a known key");
                        serde_json::json!({
                            "name": name,
                            "value": value,
                            "source": source,
                            "help": key.help,
                            "applies": match key.applies {
                                Applies::Now => "now",
                                Applies::NextSession => "next session",
                            },
                        })
                    })
                    .collect();
                let running_pid = running.as_ref().map(|(pid, _)| *pid).or_else(|| {
                    #[cfg(unix)]
                    if !custom_data_dir
                        && !pace_network::standin::only()
                        && let Some(status) = crate::system::install::status()
                        && status.running
                    {
                        return Some(status.said.map_or(1, |s| s.pid.max(1)));
                    }
                    let _ = custom_data_dir;
                    None
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "file": path,
                        "running": running_pid,
                        "settings": settings,
                        // Each way the running host listens now.
                        "reached": reached_now(data_dir, custom_data_dir)
                            .iter()
                            .map(|r| serde_json::json!({
                                "way": r.way,
                                "label": r.label(),
                                "address": r.address,
                            }))
                            .collect::<Vec<_>>(),
                    }))?
                );
                return Ok(());
            }
            let width = KEYS.iter().map(|k| k.name.len()).max().unwrap_or(0);
            for (name, value, source) in &resolved.values {
                let key = key(name).expect("a known key");
                let from = match source {
                    Source::Flag => "flag",
                    Source::File => "file",
                    Source::Default => "default",
                };
                println!("{name:<width$} {:<8} {from:<8} {}", show(value), key.help);
            }
            println!();
            println!("File: {}", path.display());
            match running {
                Some((pid, _)) => println!(
                    "A host is running (process {pid}); flags it was given win over the file."
                ),
                None => println!("No host is running from this data directory."),
            }
            Ok(())
        }
    }
}

fn applies_note(name: &str) -> &'static str {
    match key(name).map(|k| k.applies) {
        Ok(Applies::Now) => "A running host applies it within a few seconds.",
        _ => "A running host uses it from the next session.",
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_settings_file_others_can_write_is_refused() {
        let dir = std::env::temp_dir().join(format!("pace-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = path(&dir);
        std::fs::write(&file, r#"{"ssh": true, "clipboard": true}"#).unwrap();

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(load(&dir).is_err(), "world-writable");
        // What the system service's helper forwards is read the same way.
        assert!(read_checked(&dir).is_err(), "world-writable, forwarded");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o620)).unwrap();
        assert!(load(&dir).is_err(), "group-writable");
        assert!(read_checked(&dir).is_err(), "group-writable, forwarded");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let values = load(&dir).unwrap();
        assert_eq!(values.get("ssh"), Some(&Value::Bool(true)));

        // And what `set` writes is private.
        write(&file, &values).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Keeps docs/getting-started.md's sample of `pace share` in step
/// with the settings. Run with the rest, and by `scripts/ci.sh`'s Docs
/// step. The sample is a Linux or Mac computer's: on Windows one default
/// differs (`gamepads-as-themselves`, which needs ViGEmBus 1.17).
#[cfg(all(test, not(windows)))]
mod docs {
    use super::*;

    #[test]
    fn docs_getting_started_shows_every_setting() {
        let guide = include_str!("../../../docs/getting-started.md");
        let sample = guide
            .split_once("$ pace share\n")
            .and_then(|(_, rest)| rest.split_once("\n\nFile: "))
            .map(|(table, _)| table)
            .expect(
                "docs/getting-started.md has no sample of `$ pace share` (its table, \
                 then a blank line and `File: `)",
            );
        let shown: Vec<(&str, &str)> = sample
            .lines()
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                Some((words.next()?, words.next()?))
            })
            .collect();
        let wrong: Vec<String> = KEYS
            .iter()
            .filter_map(|key| {
                let default = show(&(key.default)());
                match shown.iter().find(|(name, _)| *name == key.name) {
                    Some((_, value)) if *value == default => None,
                    Some((_, value)) => Some(format!(
                        "{} shows {value}, but its default is {default}",
                        key.name
                    )),
                    None => Some(format!("{} (default {default}) is missing", key.name)),
                }
            })
            .chain(
                shown
                    .iter()
                    .filter(|(name, _)| KEYS.iter().all(|k| k.name != *name))
                    .map(|(name, _)| format!("{name} is not a setting")),
            )
            .collect();
        assert!(
            wrong.is_empty(),
            "docs/getting-started.md's sample of `pace share` (under Host Settings) \
             differs from what it prints. Paste the output of `pace-host --data-dir <empty \
             directory> settings` there:\n  {}",
            wrong.join("\n  ")
        );
    }
}

/// Each way this computer's host listens now, whoever runs it: the host of
/// this folder, or a system service, whose own folder its owner can't read.
fn reached_now(data_dir: &Path, custom_data_dir: bool) -> Vec<crate::reached::Reached> {
    let here = crate::reached::read(data_dir);
    #[cfg(unix)]
    if here.is_empty()
        && !custom_data_dir
        && !pace_network::standin::only()
        && crate::system::installed().is_some()
    {
        return crate::system::reached_by_service();
    }
    let _ = custom_data_dir;
    here
}
