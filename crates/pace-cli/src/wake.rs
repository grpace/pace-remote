//! Waking a sleeping machine of the fleet (`pace wake`, and Wake in the
//! app): through the fleet's hosts that are awake on its network, and
//! from this device when it is on that network too.
//!
//! What waking a machine needs is what it said about itself while awake,
//! its wake card (`pace_network::wake`), which this device keeps from every
//! fleet exchange. A sleeping machine cannot be asked anything.

use crate::{Paths, Resolver, SyncReport, Target, sync_hosts, sync_one};
use anyhow::Context;
use pace_network::{Fingerprint, Identity, exchange, fleet::FleetDir};
use pace_protocol::{
    control::Purpose,
    wake::{WakeCard, WakeFacts, WakeOn, WakeSent},
};
use std::time::{Duration, Instant};

/// How long to wait for a woken machine to answer, by default. Most
/// computers are back on the tailnet well within a minute.
pub const DEFAULT_WAIT: Duration = pace_network::wake::WAKE_WAIT;

/// Why a machine cannot be woken, for a person.
#[derive(Debug, thiserror::Error)]
pub enum WakeError {
    /// No member of the fleet has that name.
    #[error("no device is called {0}; see `pace status`")]
    NoSuchMember(String),
    #[error(
        "{0} is a viewing device, not a computer that shares its screen: only those can be woken from here"
    )]
    /// The member named only views: it is not a computer.
    NotAComputer(String),
    #[error(
        "{0} hasn't said how to wake it yet. It says so once it runs a version of Pace Remote \
         that can, and is checked while awake from here or from another computer of the fleet \
         (the app checks by itself; `pace status --sync` does too)"
    )]
    /// The computer has not said how it can be woken.
    NotSaid(String),
    #[error(
        "{name} can't be woken: as of {date} it said {why}. Turn Wake-on-LAN on there; its This Computer page says how"
    )]
    /// The computer said it cannot be woken.
    CantWake {
        /// The computer's name.
        name: String,
        /// When it said so.
        date: String,
        /// Why, in its words.
        why: String,
    },
    #[error(
        "nobody on {0}'s network is awake to send the wake packet, and this device isn't on \
         that network. Wake it by hand, or keep a computer of the fleet awake on its network"
    )]
    /// No computer of the fleet on its network is awake to send the packet.
    NobodyAwake(String),
    /// Every computer that tried to send the packet failed.
    #[error("nobody could send the wake packet for {name}: {why}")]
    AllFailed {
        /// The computer's name.
        name: String,
        /// What the last of them said.
        why: String,
    },
}

/// What was asked, as soon as it was.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The machine being woken.
    pub name: String,
    /// The hosts that sent the packet.
    pub helpers: Vec<String>,
    /// Whether no awake host was known on its network, so every awake
    /// host was asked to try.
    pub everyone: bool,
    /// Whether this device sent it too, being on that network.
    pub here: bool,
    /// Hosts that were asked and could not send it, and why.
    pub failed: Vec<(String, String)>,
}

impl Asked {
    /// "Asked desk and server to wake studio", and what else to know.
    pub fn sentence(&self) -> String {
        let name = &self.name;
        let mut out = match (self.helpers.as_slice(), self.here) {
            ([], true) => format!("Sent the wake packet for {name} from this device"),
            (helpers, here) => {
                let mut s = format!("Asked {} to wake {name}", and_list(helpers));
                if self.everyone {
                    s.push_str(
                        " (no computer that's awake is known on its network, so every awake \
                         one tried)",
                    );
                }
                if here {
                    s.push_str(", and sent the packet from this device too");
                }
                s
            }
        };
        out.push('.');
        if !self.failed.is_empty() {
            let failed: Vec<String> = self
                .failed
                .iter()
                .map(|(n, why)| format!("{n} ({why})"))
                .collect();
            out.push_str(&format!(" Couldn't ask {}.", failed.join(", ")));
        }
        out
    }
}

/// How waking ended.
#[derive(Debug, Clone)]
pub enum Woke {
    /// It answered before anything was sent: it was awake.
    AlreadyAwake,
    /// It answered this long after the packet went.
    Answered(Duration),
    /// It did not answer within the wait.
    NoAnswer(Duration),
}

/// "desk", "desk and server", "desk, nas and server".
pub fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// "14 s", "2 min 5 s".
pub fn seconds(d: Duration) -> String {
    let s = d.as_secs().max(1);
    if s < 60 {
        format!("{s} s")
    } else if s.is_multiple_of(60) {
        format!("{} min", s / 60)
    } else {
        format!("{} min {} s", s / 60, s % 60)
    }
}

/// Why no adapter in `facts` can be woken, in words, or `None` when one
/// can.
pub fn cannot_wake(facts: &WakeFacts) -> Option<String> {
    if facts.wakeable().next().is_some() {
        return None;
    }
    if facts.adapters.is_empty() {
        return Some("it has no network adapter that can wake it".to_owned());
    }
    let each: Vec<String> = facts
        .adapters
        .iter()
        .map(|a| {
            format!(
                "{} {}",
                a.name,
                match a.wake {
                    WakeOn::Off => "has Wake-on-LAN off",
                    WakeOn::Unsupported => "can't wake it",
                    _ => "can't be read",
                }
            )
        })
        .collect();
    Some(each.join(", "))
}

/// Asks the host at `target` (key `host`) to send the wake packet for
/// `card`.
async fn ask(
    dir: FleetDir,
    viewer: Identity,
    host: Fingerprint,
    target: Target,
    card: WakeCard,
) -> anyhow::Result<(Vec<WakeSent>, bool)> {
    let session = tokio::time::timeout(
        Duration::from_secs(6),
        pace_network::connect(target.addr, &viewer, pace_network::ServerTrust::FirstUse),
    )
    .await
    .map_err(|_| anyhow::anyhow!("no answer"))??;
    anyhow::ensure!(
        session.peer == host,
        "it showed a key the fleet's list doesn't give it ({})",
        session.peer
    );
    let answer = async {
        exchange::client(
            &session.conn,
            &dir,
            viewer.fingerprint(),
            host,
            Purpose::Wake,
        )
        .await?;
        pace_network::wake::request(&session.conn, card).await
    };
    let answer = tokio::time::timeout(Duration::from_secs(15), answer).await;
    session.conn.close(0u32.into(), b"done");
    Ok(answer.map_err(|_| anyhow::anyhow!("no answer to the wake request"))??)
}

/// Wakes `name`: finds who is awake, asks the hosts on its network (or,
/// when none is known there, every awake host) to send the packet, sends
/// it from here too when this device is on that network, tells `asked`,
/// then waits up to `wait` for the machine to answer.
pub async fn wake(
    paths: &Paths,
    name: &str,
    resolver: Resolver,
    wait: Duration,
    asked: impl FnOnce(&Asked),
) -> anyhow::Result<Woke> {
    let fleet = paths.fleet()?;
    paths.may_open_others()?;
    let member = fleet
        .roster
        .member(name)
        .ok_or_else(|| WakeError::NoSuchMember(name.to_owned()))?
        .clone();
    let name = member.name.clone();
    let (Some(host), Some(address)) = (member.host, member.address.clone()) else {
        return Err(WakeError::NotAComputer(name).into());
    };
    if pace_network::wake::known_for(&paths.fleet, &host).is_none() {
        return Err(WakeError::NotSaid(name).into());
    }
    // A session opened meanwhile waits for it, here or in another
    // program, until this wake is over.
    struct Noted<'a>(&'a FleetDir, Fingerprint);
    impl Drop for Noted<'_> {
        fn drop(&mut self) {
            pace_network::wake::note_waking(self.0, &self.1, false);
        }
    }
    pace_network::wake::note_waking(&paths.fleet, &host, true);
    let _noted = Noted(&paths.fleet, host);

    // Who is awake now. Each answer also brings that host's newest cards.
    let reports: Vec<SyncReport> = sync_hosts(paths, None, resolver.clone()).await?;
    if reports.iter().any(|r| r.host == host && r.result.is_ok()) {
        return Ok(Woke::AlreadyAwake);
    }
    let known = pace_network::wake::known(&paths.fleet);
    let card = known
        .iter()
        .find(|k| k.host == host)
        .cloned()
        .ok_or_else(|| WakeError::NotSaid(name.clone()))?;
    if let Some(why) = cannot_wake(&card.facts) {
        return Err(WakeError::CantWake {
            name,
            date: crate::date(card.facts.made),
            why,
        }
        .into());
    }

    // The awake hosts (every host takes wake requests), and which of them
    // share a network with one of its wakeable adapters, judged from their
    // cards.
    let awake: Vec<_> = reports
        .iter()
        .filter(|r| r.result.is_ok())
        .map(|r| (r.name.clone(), r.host, r.address.clone()))
        .collect();
    let shares = |h: &Fingerprint| {
        known.iter().find(|k| k.host == *h).is_some_and(|k| {
            k.facts.adapters.iter().any(|mine| {
                card.facts
                    .wakeable()
                    .any(|theirs| mine.shares_network(theirs))
            })
        })
    };
    let near: Vec<_> = awake
        .iter()
        .filter(|(_, h, _)| shares(h))
        .cloned()
        .collect();
    let everyone = near.is_empty();
    let helpers = if everyone { awake } else { near };

    // This device, when it is on that network.
    let locals = tokio::task::spawn_blocking(pace_network::wake::local::read)
        .await
        .unwrap_or_default();
    let here = locals.iter().any(|l| {
        l.address.is_some()
            && card
                .facts
                .wakeable()
                .any(|theirs| l.adapter.shares_network(theirs))
    });
    if helpers.is_empty() && !here {
        return Err(WakeError::NobodyAwake(name).into());
    }
    if here {
        let (sent, _) = pace_network::wake::send_packets(&card.facts, &locals).await;
        tracing::info!(
            "sent {} for {name} from this device",
            pace_protocol::text::count(sent.len(), "wake packet")
        );
    }
    let mut jobs = Vec::new();
    for (helper, key, address) in helpers {
        let (dir, viewer, resolver, card) = (
            paths.fleet.clone(),
            paths.viewer()?,
            resolver.clone(),
            card.card.clone(),
        );
        jobs.push((
            helper,
            tokio::spawn(async move {
                let target = resolver(address).await?;
                ask(dir, viewer, key, target, card).await
            }),
        ));
    }
    let mut news = Asked {
        name: name.clone(),
        helpers: Vec::new(),
        everyone,
        here,
        failed: Vec::new(),
    };
    for (helper, job) in jobs {
        match job.await.context("the request stopped")? {
            Ok((sent, _)) if !sent.is_empty() => news.helpers.push(helper),
            Ok(_) => news
                .failed
                .push((helper, "it had no adapter to send from".to_owned())),
            Err(e) => news.failed.push((helper, format!("{e:#}"))),
        }
    }
    if news.helpers.is_empty() && !here {
        let why = news
            .failed
            .iter()
            .map(|(n, why)| format!("{n}: {why}"))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(WakeError::AllFailed { name, why }.into());
    }
    asked(&news);

    // Wait for it to answer on the tailnet.
    let sent_at = Instant::now();
    let target = resolver(address.clone()).await;
    while sent_at.elapsed() < wait {
        let tried = Instant::now();
        if let Ok(target) = &target
            && sync_one(paths.fleet.clone(), paths.viewer()?, host, target.clone())
                .await
                .is_ok()
        {
            return Ok(Woke::Answered(sent_at.elapsed()));
        }
        // Tailscale may not resolve its name until it is back.
        if target.is_err()
            && let Ok(t) = resolver(address.clone()).await
            && sync_one(paths.fleet.clone(), paths.viewer()?, host, t)
                .await
                .is_ok()
        {
            return Ok(Woke::Answered(sent_at.elapsed()));
        }
        let pause = Duration::from_secs(2).saturating_sub(tried.elapsed());
        tokio::time::sleep(pause).await;
    }
    Ok(Woke::NoAnswer(wait))
}

/// What a computer sent the packet that didn't answer within `waited`
/// may be doing, for a person.
pub fn no_answer_words(waited: Duration) -> String {
    format!(
        "It didn't answer within {}. It may still be starting. If not, Wake-on-LAN may be off in \
         its firmware, or it's on battery or Wi-Fi, where most computers don't wake by network.",
        seconds(waited)
    )
}

/// Whether the computer whose key is `host` can be asked to wake from
/// here: this device holds its card, the card says an adapter wakes it,
/// and someone could send the packet (`has_sender`).
pub fn can_wake(dir: &FleetDir, host: &Fingerprint) -> bool {
    card_wakes(dir, host) && has_sender(dir, host)
}

/// Whether this device's card for `host` says an adapter wakes it.
fn card_wakes(dir: &FleetDir, host: &Fingerprint) -> bool {
    pace_network::wake::known_for(dir, host).is_some_and(|k| cannot_wake(&k.facts).is_none())
}

/// A phone sends no wake packet of its own: it reads no adapters to send
/// from (`pace_network::wake::local`). A computer does, on the sleeping
/// one's network.
const SENDS_ITSELF: bool = cfg!(not(any(target_os = "ios", target_os = "android")));

/// Whether anyone could send the wake packet for `host`, as far as this
/// device knows before asking: another computer of the fleet (every one
/// takes wake requests, and one awake on its network sends it), or this
/// device itself. A phone in a fleet of one computer has nobody: Wake
/// there could only end in "nobody on its network is awake".
fn has_sender(dir: &FleetDir, host: &Fingerprint) -> bool {
    SENDS_ITSELF
        || dir.load().ok().flatten().is_some_and(|f| {
            f.roster
                .members
                .iter()
                .any(|m| m.host.is_some_and(|h| h != *host))
        })
}

/// Why `name` (key `host`) can't be woken from here though its card says
/// it can be: nobody could send the packet. `None` when someone could, or
/// its card doesn't say it wakes.
pub fn no_sender_words(dir: &FleetDir, host: &Fingerprint, name: &str) -> Option<String> {
    (card_wakes(dir, host) && !has_sender(dir, host)).then(|| {
        format!(
            "If it's asleep, this device can't wake it: a phone can't send the wake packet, and \
             your fleet has no other computer to send it on {name}'s network."
        )
    })
}

/// Which computers of the fleet can be asked to wake from here: those
/// whose card this device holds and says one of their adapters can wake
/// them, and that someone could send the packet for, by member name.
pub fn wakeable(paths: &Paths) -> Vec<String> {
    pace_network::wake::known(&paths.fleet)
        .into_iter()
        .filter(|k| cannot_wake(&k.facts).is_none() && has_sender(&paths.fleet, &k.host))
        .map(|k| k.name)
        .collect()
}
