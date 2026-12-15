//! A computer's Recent Activity: what devices did there, newest first,
//! from its own log. This computer's is read here; another's on an admin
//! device, which alone may read it, with who else holds each entry.

use crate::{
    Device,
    flow::{ActivityRow, Block, Flow, FlowButton, LampKind, Out, Problem, Screen, Steps, Tone},
    flows::This,
    runtime,
};
use pace_cli::activity::{self, Held, HostLog, Status};
use std::sync::Arc;

/// The newest entries shown.
const SHOWN: usize = 40;

struct Activity {
    computer: String,
    /// `None` while it is read.
    read: Option<Result<Read, Problem>>,
}

struct Read {
    rows: Vec<ActivityRow>,
    /// What is wrong with the log, each as a banner.
    wrong: Vec<(Tone, String, String)>,
}

pub(super) fn start(device: Arc<Device>, computer: String) -> Arc<Flow> {
    Flow::begin(
        device,
        Activity {
            computer,
            read: None,
        },
        |me, out| me.load(out),
    )
}

/// `2026-11-18T14:03:09Z` in Unix seconds; 0 for anything else a computer
/// wrote there.
fn unix(time: &str) -> u64 {
    let digits =
        |from: usize, len: usize| -> Option<i64> { time.get(from..from + len)?.parse().ok() };
    let parsed = (|| {
        let bytes = time.as_bytes();
        if bytes.len() < 20 || bytes[4] != b'-' || bytes[10] != b'T' || !time.ends_with('Z') {
            return None;
        }
        let (y, m, d) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
        let (h, min, s) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
        // Howard Hinnant's days-from-civil.
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        u64::try_from(days * 86_400 + h * 3600 + min * 60 + s).ok()
    })();
    parsed.unwrap_or(0)
}

/// One entry of a log, as it was read.
struct Entry<'a> {
    who: &'a str,
    node: &'a str,
    time: &'a str,
    action: &'a str,
    summary: &'a str,
    status: &'a Status,
    /// A sentence when it is saved in fewer places than usual; none for
    /// this computer's own log, read where it is.
    kept: Option<String>,
    dispute: Option<&'a str>,
}

/// One entry as a row.
fn row(device: &Device, entry: Entry) -> ActivityRow {
    let Entry {
        who,
        node,
        time,
        action,
        summary,
        status,
        kept,
        dispute,
    } = entry;
    let shown = |text: &str| pace_protocol::text::shown(text).into_owned();
    let said = activity::said(action, summary);
    // An entry is something that happened, often the start of something
    // that goes on (a screen opened, a guest let in): its word says what
    // the computer decided, never that it is over. Done is a quiet mark:
    // a lamp is for what needs attention.
    let done = match action {
        "guest_join" => "Let In",
        a if a == pace_network::witness::device_action::VIEW
            || a == pace_network::witness::device_action::SSH_LOGIN
            || a == pace_network::witness::device_action::KEPT_NEW
            || a == pace_network::witness::device_action::KEPT_ATTACH =>
        {
            "Allowed"
        }
        _ => "Done",
    };
    let (lamp, word, why) = match status {
        Status::Done => (None, done, ""),
        Status::Refused(why) => (Some(LampKind::Failed), "Refused", why.as_str()),
        Status::Failed(why) => (Some(LampKind::Warning), "Failed", why.as_str()),
        Status::Started => (Some(LampKind::Idle), "Started", ""),
    };
    // What it ran or read, as it was: a command is not a sentence, and
    // can be 64 KiB long.
    let code = said.detail.as_deref().map(shown).unwrap_or_default();
    let code = match code.char_indices().nth(200) {
        Some((cut, _)) => format!("{}…", &code[..cut]),
        None => code,
    };
    ActivityRow {
        title: format!("{} {}", shown(who), said.doing),
        lamp,
        word: word.to_owned(),
        from: format!("From {}", shown(node)),
        when: unix(time),
        time: shown(time),
        code,
        // The computer that wrote the entry chose these words.
        why: if why.is_empty() {
            String::new()
        } else {
            device.sentence(why)
        },
        kept: kept.unwrap_or_default(),
        dispute: dispute.map(|d| device.sentence(d)).unwrap_or_default(),
    }
}

/// What the list says under an entry about where it is saved. An entry
/// another computer also holds says nothing: that is the normal case, and
/// nothing a person can act on.
fn kept_by(device: &Device, a: &activity::Activity) -> Option<String> {
    let host = pace_protocol::text::shown(&a.host);
    let computers = device.fleet_dir().load().ok().flatten().map_or(0, |f| {
        f.roster.members.iter().filter(|m| m.host.is_some()).count()
    });
    match &a.held {
        Held::Elsewhere { .. } => None,
        Held::Here { .. } => {
            (computers > 1).then(|| format!("Recorded on {host} and {}.", This::of(device).lower()))
        }
        Held::HostOnly => {
            (computers > 1).then(|| "Backed up to other computers when more are online.".into())
        }
    }
}

/// What an entry's result line says of how it ended.
fn status_of(result: &str) -> Status {
    let why = || {
        result
            .split_once(':')
            .map_or(result, |(_, why)| why.trim())
            .to_owned()
    };
    if result.starts_with("refused") {
        Status::Refused(why())
    } else if result.starts_with("failed") {
        Status::Failed(why())
    } else {
        Status::Done
    }
}

fn read(device: &Arc<Device>, computer: &str) -> Result<Read, Problem> {
    let failed = |why: String| Problem::new("Couldn't read the log", device.sentence(&why));
    let here = device.fleet_name().eq_ignore_ascii_case(computer);
    if let (true, Some(desk)) = (here, &device.desk) {
        // This computer's own log, read where it is.
        match desk.host().own_log().map_err(failed)? {
            crate::native::OwnLog::Read { entries, tampered } => {
                return Ok(Read {
                    rows: entries
                        .iter()
                        .take(SHOWN)
                        .map(|e| {
                            row(
                                device,
                                Entry {
                                    who: &e.device,
                                    node: &e.node,
                                    time: &e.time,
                                    action: &e.action,
                                    summary: &e.summary,
                                    status: &status_of(&e.result),
                                    kept: None,
                                    dispute: None,
                                },
                            )
                        })
                        .collect(),
                    wrong: tampered
                        .into_iter()
                        .map(|why| {
                            (
                                Tone::Danger,
                                "This log was changed".to_owned(),
                                device.sentence(&why),
                            )
                        })
                        .collect(),
                });
            }
            crate::native::OwnLog::HeldByService => {
                // Under a system service on Linux/macOS, the log file is
                // owned by the service account. If this device is an admin
                // device, fall through to reading it seamlessly from the
                // running service over its local authenticated channel; if
                // not, explain calmly (never show a false tamper alarm).
                if !device.paths().holds_root_key() {
                    return Ok(Read {
                        rows: Vec::new(),
                        wrong: vec![(
                            Tone::Warning,
                            "Kept by the system service".to_owned(),
                            "This computer's activity log is held by the system service. Open \
                             Recent Activity from an admin device to read it."
                                .to_owned(),
                        )],
                    });
                }
            }
        }
    }
    // The computers show their logs only to the fleet's key.
    let _key = device.key_use();
    let shown = |text: &str| match &device.desk {
        Some(desk) => desk.shown(text),
        None => text.to_owned(),
    };
    let all = runtime()
        .block_on(activity::read(&device.paths(), None, device.resolver()))
        .map_err(|e| failed(format!("{e:#}")))?;
    let mut wrong = Vec::new();
    for (host, log) in &all.hosts {
        if !host.eq_ignore_ascii_case(computer) {
            continue;
        }
        match log {
            HostLog::Read {
                intact, problems, ..
            } if !intact => wrong.extend(problems.iter().map(|p| {
                (
                    Tone::Danger,
                    "This log was changed".to_owned(),
                    device.sentence(&shown(p)),
                )
            })),
            HostLog::Read { .. } => {}
            HostLog::NotRead(why) => wrong.push((
                Tone::Warning,
                format!("{computer} didn't answer"),
                format!(
                    "Only copies kept elsewhere are shown. {}",
                    device.sentence(&shown(why))
                ),
            )),
        }
    }
    Ok(Read {
        rows: all
            .activity
            .iter()
            .filter(|a| a.host.eq_ignore_ascii_case(computer))
            .take(SHOWN)
            .map(|a| {
                row(
                    device,
                    Entry {
                        who: &a.device,
                        node: &shown(&a.node),
                        time: &a.time,
                        action: &a.action,
                        summary: &shown(&a.summary),
                        status: &a.status,
                        kept: kept_by(device, a),
                        dispute: a.dispute.as_deref(),
                    },
                )
            })
            .collect(),
        wrong,
    })
}

impl Activity {
    fn load(&mut self, out: &mut Out<Self>) {
        self.read = None;
        let computer = self.computer.clone();
        out.run(
            move |device| read(device, &computer),
            |me, result, _| me.read = Some(result),
        );
    }
}

impl Steps for Activity {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let name = &device.shown_name(self.computer.clone());
        let mut blocks = Vec::new();
        match &self.read {
            None => blocks.push(Block::working(format!("Reading {name}'s log…"))),
            Some(Err(problem)) => blocks.push(Block::problem(problem)),
            Some(Ok(read)) => {
                for (tone, title, text) in &read.wrong {
                    blocks.push(Block::banner(*tone, title, text));
                }
                if read.rows.is_empty() {
                    blocks.push(Block::small(
                        "Nothing is logged yet. Screens opened, devices disconnected, SSH \
                         sign-ins, kept shells and guests show here.",
                    ));
                }
                blocks.extend(
                    read.rows
                        .iter()
                        .map(|row| Block::Activity { row: row.clone() }),
                );
            }
        }
        // One header on every dialog: the act, then whose.
        Screen {
            title: "Recent Activity".into(),
            subtitle: name.clone(),
            blocks,
            buttons: vec![
                FlowButton::done("Done"),
                FlowButton::quiet("again", "Refresh").enabled(self.read.is_some()),
            ],
            ..Default::default()
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if id == "again" && self.read.is_some() {
            self.load(out);
        }
    }
}
