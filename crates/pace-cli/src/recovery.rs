//! The recovery code in use: making it the fleet's, replacing the root
//! key with it on an admin device, and getting the fleet
//! back on a device that never did (`pace_network::recovery` has the rules
//! every device applies). `pace` and the app both call these.
//!
//! The code is never written anywhere by these functions: the caller
//! shows it once, or reads it from the person, and drops it.

use crate::{Paths, Resolver, Target, now_secs};
use anyhow::{Context, bail};
use pace_network::{
    Fingerprint,
    fleet::{Fleet, Member, RemovalStatement, Role, RootKey, Roster, claimed_root},
    recovery::{RecoveryCode, RecoveryKey},
};

use std::time::Duration;

/// Whether the fleet can be got back if every admin device is
/// lost: what `pace status` and the app's notice say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WayBack {
    /// The fleet has a recovery code.
    pub code: bool,
    /// How many members the roster marks as admin devices.
    pub managers: usize,
}

impl WayBack {
    /// The ways back `fleet`'s roster holds.
    pub fn of(fleet: &Fleet) -> Self {
        Self {
            code: fleet.roster.recovery().is_some(),
            managers: fleet.roster.members.iter().filter(|m| m.admin).count(),
        }
    }

    /// One admin device and no recovery code: losing
    /// that device means building the fleet again.
    pub fn none(&self) -> bool {
        !self.code && self.managers <= 1
    }
}

/// Makes `code` the fleet's recovery code, on an admin device with none: the first statement of the chain, signed by the code's
/// key and by the root key, in the next roster. It still has to reach the
/// fleet's other devices ([`crate::sync_hosts`]), which pin it as it
/// arrives.
pub fn set_code(paths: &Paths, code: &RecoveryCode) -> anyhow::Result<Fleet> {
    let fleet = paths.fleet()?;
    if fleet.roster.recovery().is_some() {
        bail!(
            "this fleet has a recovery code already, and only that code makes the next one \
             (each use of it, `pace recover`): if an admin device could, so could whoever \
             stole one"
        );
    }
    let root = paths.root_key_sensitive(SETTING_A_CODE)?;
    let key = code.key();
    let first = key
        .succeed(1, &root.public(), &key.public(), now_secs())
        .set_by(&root)?;
    let out = crate::resign_with_key(paths, &root, |roster| {
        roster.succession = vec![first];
        Ok(())
    });
    paths.done_with_root_key();
    out
}

/// What making a fleet's first recovery code is, as the person is told
/// it before the root key signs.
pub const SETTING_A_CODE: &str = "give your fleet a recovery code";

/// What replacing the root key did.
pub struct Rotated {
    /// The fleet under its new root key, as this device holds it now.
    pub fleet: Fleet,
    /// The ID the fleet had under the key replaced.
    pub was: String,
    /// Members that was an admin device under the old key, this device
    /// aside: each needs the new one handed to it (`pace admin add`).
    pub former_managers: Vec<String>,
    /// Members taken out with the key.
    pub removed: Vec<Member>,
}

/// The fleet's recovery key, from the code a person gave: refused unless
/// it is the one this fleet pins.
fn key_for(fleet: &Fleet, code: &RecoveryCode) -> anyhow::Result<RecoveryKey> {
    let key = code.key();
    match fleet.roster.recovery() {
        Some(pinned) if pinned == key.public() => Ok(key),
        Some(_) => bail!(
            "the fleet's list this device holds (fleet {}, version {}) names another recovery \
             code than this one. If this is the fleet's code, this device's list is from before \
             it was made or from another fleet: `pace status --sync` to get a newer one, or name \
             a computer of the fleet (`pace recover <computer>`), which is asked for its list \
             before anything is judged",
            fleet.id(),
            fleet.roster.version
        ),
        None => bail!(
            "the fleet's list this device holds (fleet {}, version {}) names no recovery code at \
             all, so it is older than any code this fleet has, or the fleet has none. `pace \
             sync` to get a newer list, or name a computer of the fleet (`pace recover \
             <computer>`)",
            fleet.id(),
            fleet.roster.version
        ),
    }
}

/// The roster a new root key signs: `base` with `remove` taken out, this
/// device (`own`) the only one marked as an admin device, the next
/// succession added (naming `next`, the code that replaces the one used),
/// one version on. Returns it signed, with the members removed and the
/// names of the other admin devices.
#[allow(clippy::too_many_arguments)]
fn succeed(
    base: &Roster,
    old_root: Option<&RootKey>,
    key: &RecoveryKey,
    next: &RecoveryCode,
    new_root: &RootKey,
    own: Fingerprint,
    remove: &[String],
    enroll: impl FnOnce(&mut Roster) -> anyhow::Result<()>,
) -> anyhow::Result<(String, Vec<Member>, Vec<String>)> {
    let mut roster = base.clone();
    let mut removed = Vec::new();
    for name in remove {
        let member = roster
            .member(name)
            .with_context(|| format!("no device is called {name}"))?;
        anyhow::ensure!(
            !member.keys().contains(&own),
            "{name} is this device: it can't remove itself"
        );
        removed.extend(roster.remove(name));
    }
    enroll(&mut roster)?;
    roster.advance(base, &own);
    let mut former = Vec::new();
    for member in &mut roster.members {
        let this = member.keys().contains(&own);
        if member.admin && !this {
            former.push(member.name.clone());
        }
        member.admin = this;
    }
    // A machine taken out with the key holds the old root key only, so
    // its removal is stated under that key where this device has it: the
    // one statement it can check.
    if let Some(old) = old_root {
        for (keys, replaced) in std::mem::take(&mut roster.removing) {
            roster.removals.push(old.sign_removal(&RemovalStatement {
                fleet: old.public().fleet_id(),
                keys,
                version: roster.version,
                replaced,
                clock: roster.clock.clone(),
            })?);
        }
    }
    // A code works once: the one just typed may have been kept on the
    // very device that was stolen, so the step names the next one.
    roster.succession.push(key.succeed(
        roster.succession.len() as u64 + 1,
        &new_root.public(),
        &next.key().public(),
        now_secs(),
    ));
    Ok((new_root.sign(&roster)?, removed, former))
}

/// Replaces the fleet's root key, on an admin device,
/// with the recovery code: a new key is made here, the code's key signs
/// the succession that names it, and the new key signs the next roster,
/// without the members in `remove`. From then on nothing the old key
/// signed, or signs, counts on any device that has this roster. `next`
/// is the fleet's recovery code from then on: `code` names nothing after.
///
/// The roster still has to reach the fleet ([`crate::sync_hosts`]).
pub fn rotate(
    paths: &Paths,
    code: &RecoveryCode,
    next: &RecoveryCode,
    remove: &[String],
) -> anyhow::Result<Rotated> {
    let fleet = paths.fleet()?;
    let old = paths.root_key_sensitive("replace your fleet's key, with its recovery code")?;
    let key = key_for(&fleet, code)?;
    let own = paths.viewer()?.fingerprint();
    let new_root = RootKey::generate()?;
    let (signed, removed, former_managers) = succeed(
        &fleet.roster,
        Some(&old),
        &key,
        next,
        &new_root,
        own,
        remove,
        |_| Ok(()),
    )?;
    let was = fleet.id();
    let fleet = paths.fleet.adopt(&signed)?;
    paths.save_root_key(&new_root)?;
    Ok(Rotated {
        fleet,
        was,
        former_managers,
        removed,
    })
}

/// Whether `code` is a recovery code the fleet's chain ever named: the
/// one it names now, or one used since. A computer that was off when the
/// code was used still holds to the one used, and is shown that one.
fn named(fleet: &Fleet, code: &RecoveryCode) -> bool {
    let key = code.key().public().to_base64();
    fleet
        .roster
        .succession
        .iter()
        .any(|s| s.claimed().is_ok_and(|s| s.recovery == key))
}

/// Whether `code` is the recovery code the roster this device holds
/// names. False for a roster from before the code was made, which says
/// nothing about it either way: the fleet has to be asked
/// ([`ask_the_fleet`]).
pub fn ours(fleet: &Fleet, code: &RecoveryCode) -> bool {
    fleet.roster.recovery() == Some(code.key().public())
}

/// Asks the computers in the roster this device holds for a roster that
/// names `code`, proving the code to each: what a device of the fleet
/// does when its own roster is older than the code. Returns the first
/// roster that answers to the code, and what each computer said, in
/// words, for the person to read.
///
/// Nothing here judges the code: a computer that cannot be reached, and
/// one whose roster was made with another code, are different answers,
/// and only the fleet can give either.
pub async fn ask_the_fleet(
    paths: &Paths,
    code: &RecoveryCode,
    resolver: Resolver,
) -> (Option<Found>, Vec<(String, String)>) {
    let Ok(fleet) = paths.fleet() else {
        return (None, Vec::new());
    };
    let mut said = Vec::new();
    for member in &fleet.roster.members {
        let (Some(_), Some(address)) = (member.host, member.address.clone()) else {
            continue;
        };
        let target = match resolver(address).await {
            Ok(target) => target,
            Err(e) => {
                said.push((member.shown().to_owned(), format!("not reached: {e:#}")));
                continue;
            }
        };
        match find(paths, code, &target).await {
            Ok(found) => {
                said.push((
                    member.shown().to_owned(),
                    format!(
                        "holds list version {}, made with this recovery code",
                        found.roster.version
                    ),
                ));
                return (Some(found), said);
            }
            Err(e) => said.push((member.shown().to_owned(), format!("{e:#}"))),
        }
    }
    (None, said)
}

/// The person's own devices on the tailnet in use here (the Tailscale app
/// or the node built into Pace Remote), by name, this one left out:
/// where a device in no fleet looks for its computers with a recovery
/// code. Empty under `PACE_STANDIN_ONLY`: a stand-in never asks the real
/// tailnet (the app gives its stand-in tailnet's names instead).
pub async fn own_tailnet_peers() -> Vec<String> {
    if pace_network::standin::only() {
        return Vec::new();
    }
    let Some(api) = pace_network::tailscale::here() else {
        return Vec::new();
    };
    let (Ok(status), Ok(devices)) = (api.status().await, api.devices().await) else {
        return Vec::new();
    };
    devices
        .into_iter()
        .filter(|d| {
            d.stable_id != status.me.stable_id
                && d.online != Some(false)
                && pace_network::tailscale::same_person(&status.me, d)
        })
        .map(|d| d.name.split('.').next().unwrap_or(&d.name).to_owned())
        .collect()
}

/// Finds the fleet with the code on a device in no fleet, where the person
/// named no computer: asks at once each of `peers` (the person's own
/// devices on the tailnet, by name, as [`own_tailnet_peers`] gives them)
/// and each Pace Remote computer announced on this local network, and
/// takes the newest roster the code vouches for. Nothing found is
/// trusted: the code is proved to each, bound to that one connection, and
/// only a roster whose chain ends at the code's key is taken ([`find`]).
/// Errors with [`NotFound::NoneFound`] when none answered so.
pub async fn search(
    paths: &Paths,
    code: &RecoveryCode,
    resolver: Resolver,
    peers: Vec<String>,
) -> anyhow::Result<(Found, Vec<Fingerprint>)> {
    // The local network's announcements, after a moment to hear them; a
    // stand-in proves its code to none of the real network's computers.
    let nearby = if pace_network::standin::only() {
        Vec::new()
    } else {
        if pace_network::lan::look() && pace_network::lan::seen().is_empty() {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        pace_network::lan::seen()
    };
    let tried = peers.len() + nearby.len();
    let mut asking = tokio::task::JoinSet::new();
    for peer in peers {
        let (paths, code, resolver) = (paths.clone(), code.clone(), resolver.clone());
        asking.spawn(async move {
            let target = resolver(peer).await.ok()?;
            tokio::time::timeout(Duration::from_secs(10), find(&paths, &code, &target))
                .await
                .ok()?
                .ok()
        });
    }
    for addr in nearby {
        let (paths, code) = (paths.clone(), code.clone());
        let target = Target {
            name: addr.to_string(),
            addr,
        };
        asking.spawn(async move {
            tokio::time::timeout(Duration::from_secs(10), find(&paths, &code, &target))
                .await
                .ok()?
                .ok()
        });
    }
    let mut best: Option<Found> = None;
    let mut seen = Vec::new();
    while let Some(done) = asking.join_next().await {
        let Ok(Some(found)) = done else { continue };
        seen.extend(found.host);
        if best
            .as_ref()
            .is_none_or(|b| found.roster.version > b.roster.version)
        {
            best = Some(found);
        }
    }
    let best = best.ok_or(NotFound::NoneFound { tried })?;
    Ok((best, seen))
}

/// What a recovery code's saved copy lists so the fleet's computers can be
/// named without knowing how they are reached: each computer, as a person
/// reads its name, and how a device finds it (its tailnet name or
/// address). Empty for a fleet with no computer yet.
pub fn computers_to_name(roster: &Roster) -> Vec<(String, String)> {
    roster
        .members
        .iter()
        .filter(|m| m.host.is_some())
        .filter_map(|m| {
            let address = m.address.as_deref()?;
            let suffix = format!(":{}", pace_protocol::DEFAULT_PORT);
            let address = address.strip_suffix(&suffix).unwrap_or(address);
            Some((m.shown().to_owned(), address.to_owned()))
        })
        .collect()
}

/// Whether `member` stays in the fleet when the code is used and the person
/// says nothing of it: this device; a computer that only shares its screen
/// (it can open nothing, and putting it back means a trip to it); and a
/// computer that answered just now, from where it always is (`seen`).
/// Any other device that can open the computers is asked about instead:
/// using the code is what a person does after losing one, and a lost
/// device left in keeps opening them.
pub fn stays_unasked(member: &Member, here: bool, seen: &[Fingerprint]) -> bool {
    here || member.viewer.is_none() || member.host.is_some_and(|h| seen.contains(&h))
}

/// What a computer of the fleet holds, as the recovery code vouches for
/// it: read before anything is signed, so the person sees who is in the
/// fleet they are about to take over.
#[derive(Clone)]
pub struct Found {
    /// The roster, exactly as signed.
    pub signed: String,
    /// Rosters signed apart from it that the computer also held.
    pub rivals: Vec<String>,
    /// The roster, read.
    pub roster: Roster,
    /// The computer that answered, by its host key; `None` when the roster
    /// is this device's own.
    pub host: Option<Fingerprint>,
}

async fn connect(
    paths: &Paths,
    target: &Target,
) -> anyhow::Result<(pace_network::Session, Fingerprint)> {
    // Under this device's own key, whatever the fleet has made of it: a
    // computer hears the recovery purpose from any key, one it removed
    // included, and the code is the whole check. (A key made for the
    // asking would only serve a device that already knows it has been
    // removed; the computer reads the purpose before it judges the key.)
    let viewer = paths.viewer()?;
    let session = tokio::time::timeout(
        Duration::from_secs(6),
        pace_network::connect(target.addr, &viewer, pace_network::ServerTrust::FirstUse),
    )
    .await
    .map_err(|_| anyhow::anyhow!("no answer"))??;
    Ok((session, viewer.fingerprint()))
}

/// Asks the computer at `target` for the fleet's roster, proving the
/// recovery code to it. The computer must be one of the person's own, as
/// Tailscale says, and the roster it gives must end at this code's key.
pub async fn find(paths: &Paths, code: &RecoveryCode, target: &Target) -> anyhow::Result<Found> {
    let (session, own) = connect(paths, target).await?;
    // A phone has no Tailscale to ask: there the roster's chain to this
    // very code's key, checked below, is the whole check, as it is the
    // check that matters everywhere.
    // Nor is there one to ask about a computer on the local network.
    let can_ask = paths.tailscale || pace_network::tailnet::built_in().is_some();
    if can_ask && pace_network::reach::is_tailnet(session.conn.remote_address().ip()) {
        match pace_network::tailscale::is_own_device(session.conn.remote_address()).await {
            Ok(true) => {}
            Ok(false) => bail!("Tailscale says that computer isn't one of your own devices"),
            Err(e) => bail!("can't check that computer with Tailscale: {e}"),
        }
    }
    let found =
        pace_network::exchange::recover(&session.conn, &code.key(), own, session.peer, None)
            .await
            .map_err(|e| match e {
                pace_network::NetError::Lost(e) => pace_network::explain(e, own),
                e => e,
            });
    session.conn.close(0u32.into(), b"done");
    let found = match found {
        // This device's key was removed from that fleet, and the code was
        // not taken: with the fleet's code a removed device is let in, so
        // the code is another fleet's. The removal itself is learned
        // here, with its proof, as a sync would learn it, so that this
        // device says what it is from now on.
        Err(pace_network::NetError::Refused(why))
            if why == pace_network::exchange::REMOVED_REASON =>
        {
            let learned = match paths.viewer() {
                Ok(viewer) => {
                    crate::sync_one(paths.fleet.clone(), viewer, session.peer, target.clone()).await
                }
                Err(e) => Err(e),
            };
            let proved = matches!(
                learned
                    .as_ref()
                    .map_err(|e| e.downcast_ref::<pace_network::NetError>()),
                Err(Some(pace_network::NetError::Removed { .. }))
            );
            bail!(
                "this device was removed from that computer's fleet{}, and the computer didn't \
                 take this recovery code. A removed device that holds the fleet's code is let in, \
                 so this isn't that fleet's code",
                if proved {
                    " (it showed the fleet key's statement, which checks)"
                } else {
                    ""
                }
            );
        }
        found => found?,
    };
    let roster = claimed_root(&found.signed)?.verify(&found.signed)?;
    anyhow::ensure!(
        roster.trusts_host(&session.peer),
        "that computer doesn't share in the fleet it holds"
    );
    Ok(Found {
        signed: found.signed,
        rivals: found.rivals,
        roster,
        host: Some(session.peer),
    })
}

/// How the fleet has left this device behind, when it has: asked of the
/// computer at `computer`, or of every computer in this device's roster,
/// with the recovery code. `None` when what they hold is this device's
/// own fleet with this device in it, or when nobody answered.
///
/// A device that holds a root key was an admin device once. Two things
/// leave it holding a key and managing nothing, without its knowing: the
/// key replaced with the code on another device, and a removal the same
/// key signed somewhere else (a stolen copy of it, removing the owner's
/// devices first). Such a device has nothing to hand the computers; with
/// the code it takes the fleet back from them, like any other device.
pub async fn moved_on(
    paths: &Paths,
    code: &RecoveryCode,
    computer: Option<&Target>,
    resolver: Resolver,
) -> Option<String> {
    let held = paths.fleet.load().ok().flatten()?;
    let found = match computer {
        Some(target) => find(paths, code, target).await.ok()?,
        None => ask_the_fleet(paths, code, resolver).await.0?,
    };
    let own = paths.viewer().ok()?.fingerprint();
    let theirs = claimed_root(&found.signed).ok()?;
    if theirs != held.root {
        return Some(format!(
            "the fleet key was replaced with the recovery code on another device: its computers \
             hold fleet {} now (list version {})",
            theirs.fleet_id(),
            found.roster.version
        ));
    }
    found.roster.is_removed(&own).then(|| {
        format!(
            "the fleet's computers hold a newer list (version {}), signed with its fleet key \
             somewhere else, that removes this device",
            found.roster.version
        )
    })
}

/// Takes the fleet over on this device with the recovery code: the device
/// joins the fleet [`find`] read (or is in it already, without the root
/// key), a new root key is made here, and the code's key names it. This
/// device becomes a member called `name` and the only admin device; the
/// members in `remove` are taken out. A member already called `name` with
/// another key must be among them: the device that was lost, usually.
/// `next` is the fleet's recovery code from then on.
#[allow(clippy::too_many_arguments)]
pub fn take_over(
    paths: &Paths,
    code: &RecoveryCode,
    next: &RecoveryCode,
    found: &Found,
    name: &str,
    label: Option<&str>,
    remove: &[String],
) -> anyhow::Result<Rotated> {
    anyhow::ensure!(
        found.roster.recovery() == Some(code.key().public()),
        "the fleet's list that computer holds (fleet {}, version {}) names another recovery code \
         than this one: this isn't that fleet's code, or the fleet's list is from before the code \
         was made",
        found.roster.fleet,
        found.roster.version
    );
    let root = claimed_root(&found.signed)?;
    let fleet = match paths.fleet.load()? {
        None => paths.fleet.create(&root, &found.signed)?,
        Some(held) => match paths.fleet.adopt(&found.signed) {
            Ok(newer) => newer,
            Err(pace_network::fleet::FleetError::NotNewer { .. }) if held.root == root => held,
            Err(e) => bail!(
                "this device is in fleet {}, and the fleet's list that computer holds doesn't \
                 follow from it ({e}). Leave it first (`pace leave`) to take the other over",
                held.id()
            ),
        },
    };
    // What another admin device signed apart from that roster is part of
    // what the fleet says, removals above all: the new root key signs it
    // in. One this device already holds, or that fails, changes nothing.
    let mut fleet = fleet;
    for rival in &found.rivals {
        if let Ok(with_it) = paths.fleet.adopt(rival) {
            fleet = with_it;
        }
    }
    let key = key_for(&fleet, code)?;
    let viewer = paths.viewer()?.fingerprint();
    let host = paths.host_fingerprint()?;
    let new_root = RootKey::generate()?;
    let (signed, removed, former_managers) = succeed(
        &fleet.roster,
        None,
        &key,
        next,
        &new_root,
        viewer,
        remove,
        |roster| {
            if roster.admits_viewer(&viewer) {
                return Ok(());
            }
            // The code stands above the admin device that made this
            // computer host only.
            if let Some(me) = roster
                .member_holding(&viewer)
                .filter(|_| roster.holds_back(&viewer))
                .map(|m| m.name.clone())
            {
                roster.set_host_only(&me, false)?;
                return Ok(());
            }
            if let Some(taken) = roster.member(name) {
                bail!(
                    "a device is called {} already. If it is the device that was lost, take it \
                     out with `--remove {}`; otherwise give this one another name (`--name`)",
                    taken.name,
                    taken.name
                );
            }
            roster.enroll(name, Role::Viewer, viewer, None, now_secs())?;
            if let Some(host) = host {
                roster.enroll(name, Role::Host, host, None, now_secs())?;
            }
            roster.set_label(name, label)?;
            Ok(())
        },
    )?;
    let was = fleet.id();
    let fleet = paths.fleet.adopt(&signed)?;
    paths.save_root_key(&new_root)?;
    Ok(Rotated {
        fleet,
        was,
        former_managers,
        removed,
    })
}

/// How handing one host the roster went, with the recovery code.
#[derive(Debug)]
pub struct Handed {
    /// The host's name in the roster.
    pub name: String,
    /// Where it was asked.
    pub address: String,
    /// Whether it is of this device's fleet now, or why it was not asked.
    pub result: anyhow::Result<bool>,
}

/// After the recovery code brought a computer onto this device's roster:
/// an ordinary sync, which it now takes, for what travels beside the
/// roster and the recovery exchange does not carry to a computer (the
/// fleet's wake cards). Without it a computer that had refused the first
/// sync (one the fleet had removed, one that did not list this device)
/// followed the new key without them until some later sync.
async fn bring_the_rest(paths: &Paths, host: Fingerprint, target: &Target) {
    let Ok(viewer) = paths.viewer() else {
        return;
    };
    if let Err(e) = crate::sync_one(paths.fleet.clone(), viewer, host, target.clone()).await {
        tracing::debug!("the sync after the recovery code did not go through: {e:#}");
    }
}

/// Hands this device's roster to every host in it that has an address,
/// proving the recovery code to each: the way in for a device the hosts'
/// own rosters do not list yet, which is what a device that just took the
/// fleet over is. A host that was off follows when any device that was in
/// the fleet before reaches it, or when this runs again.
pub async fn hand_over(
    paths: &Paths,
    code: &RecoveryCode,
    resolver: Resolver,
) -> anyhow::Result<Vec<Handed>> {
    let fleet = paths.fleet()?;
    anyhow::ensure!(
        named(&fleet, code),
        "fleet {}'s chain never named this recovery code",
        fleet.id()
    );
    let own_host = paths.host_fingerprint()?;
    let mut jobs = Vec::new();
    for member in &fleet.roster.members {
        let (Some(host), Some(address)) = (member.host, member.address.clone()) else {
            continue;
        };
        if Some(host) == own_host {
            continue;
        }
        let (paths, code, resolver) = (paths.clone(), code.clone(), resolver.clone());
        let (lookup, signed, id) = (address.clone(), fleet.signed.clone(), fleet.id());
        let job = async move {
            let target = resolver(lookup).await?;
            // An ordinary sync first, which carries the hosts' wake cards along with the roster, and is what a
            // host that lists this device takes. A host that refuses it —
            // one the fleet removed, which answers nothing else, or one
            // holding a roster this device's key cannot sign for — is
            // then shown the recovery code, which outranks all of it.
            let viewer = paths.viewer()?;
            if let Ok(synced) =
                crate::sync_one(paths.fleet.clone(), viewer, host, target.clone()).await
            {
                return Ok(synced.host_fleet.as_deref() == Some(&id));
            }
            let (session, own) = connect(&paths, &target).await?;
            anyhow::ensure!(
                session.peer == host,
                "it showed a key the fleet's list doesn't give it ({})",
                session.peer
            );
            let done = pace_network::exchange::recover(
                &session.conn,
                &code.key(),
                own,
                session.peer,
                Some(&signed),
            )
            .await;
            session.conn.close(0u32.into(), b"done");
            let follows = done?.host_fleet.as_deref() == Some(&id);
            if follows {
                bring_the_rest(&paths, host, &target).await;
            }
            Ok(follows)
        };
        jobs.push((member.name.clone(), address, tokio::spawn(job)));
    }
    let mut handed = Vec::new();
    for (name, address, job) in jobs {
        handed.push(Handed {
            name,
            address,
            result: job.await?,
        });
    }
    Ok(handed)
}

/// What the person decides from, read with the recovery code before
/// anything is signed: who is in the fleet, and what the old key signed
/// about the computers. The command and both apps show it and ask the
/// same question of it: who is taken out.
#[derive(Clone)]
pub struct Prepared {
    /// Taking the fleet over on a device that is not an admin device, rather
    /// than replacing the key on one that does.
    pub taking_over: bool,
    /// The fleet as it stands, as the code vouches for it.
    pub found: Found,
    /// What each computer said when the fleet was asked for a roster that
    /// names the code, in words: empty when none had to be asked.
    pub asked: Vec<(String, String)>,
    /// The fleet removed this device's key, and a removed key is never let
    /// in again: it takes the fleet over with new keys, its old ones set
    /// aside first ([`crate::leave`]).
    pub removed_here: bool,
    /// The computers that answered just now, by host key: where they
    /// always are, so seen lately ([`stays_unasked`]).
    pub seen: Vec<Fingerprint>,
}

/// Why the fleet could not be read with the code: each case says what the
/// person can do, whether they are at a terminal or in an app.
#[derive(Debug, thiserror::Error)]
pub enum NotFound {
    /// A device in no fleet: it has to be told where to ask.
    #[error("name a computer of the fleet to get it from, by its tailnet name or address")]
    NoComputer,
    /// A device in no fleet looked for the fleet's computers on its
    /// tailnet and local network, and none gave a list the code vouches
    /// for: `tried` computers answered the looking, or none did.
    #[error(
        "couldn't find your fleet's computers: {}. Check that one is on and sharing, or name one \
         by its tailnet name or address",
        match tried {
            0 => "none answered on your tailnet or this network".to_owned(),
            1 => "the one on your tailnet and this network gave no list made with this recovery \
                  code"
                .to_owned(),
            n => format!(
                "none of the {n} on your tailnet and this network gave a list made with this \
                 recovery code"
            ),
        }
    )]
    NoneFound {
        /// How many computers were found to ask.
        tried: usize,
    },
    /// The device's roster is older than the code and lists no computer
    /// to ask for a newer one.
    #[error(
        "this device holds list version {version} of fleet {fleet}, which was signed before this \
         recovery code was made, and no computer of the fleet has an address in it to ask for a \
         newer one. Name one, by its tailnet name or address"
    )]
    NothingToAsk {
        /// The fleet's ID.
        fleet: String,
        /// The version of the roster this device holds.
        version: u64,
    },
    /// Every computer was asked, and none gave a roster naming the code:
    /// what each said is in `asked`.
    #[error(
        "no computer of fleet {fleet} gave a list that names this recovery code. What each said \
         is above. A computer that didn't answer is off or unreachable: try again, or name one by \
         its tailnet name or address. A computer that answered that its list was made with \
         another code, or that didn't take the code (from a device the fleet removed as from any \
         other), says this isn't that fleet's code"
    )]
    NoneAnswered {
        /// The fleet's ID.
        fleet: String,
        /// Each computer asked, by name, and what it said.
        asked: Vec<(String, String)>,
    },
}

/// Using the recovery code, whatever the situation: reads the fleet with
/// it, and decides which of the two this is. On an admin device the fleet
/// still follows, the root key is replaced here, cutting off every other
/// copy of it (a stolen device's above all). Anywhere else (a new device,
/// one that never managed the fleet, one the fleet removed, or one holding
/// a key the fleet has left behind) this device takes the fleet over.
/// `computer` is where to ask, for a device in no fleet. Errors with
/// [`NotFound`] when the fleet cannot be read.
pub async fn prepare(
    paths: &Paths,
    code: &RecoveryCode,
    computer: Option<(&str, &Target)>,
    resolver: Resolver,
    peers: Vec<String>,
) -> anyhow::Result<Prepared> {
    if paths.holds_root_key() && !removed_here(paths) {
        // A newer list first: another admin device may have made the code
        // since this one last heard, or replaced the key, or a take-over
        // left this device out: this sync learns each (and a replaced key
        // goes from here).
        let seen: Vec<Fingerprint> = crate::sync_hosts(paths, None, resolver.clone())
            .await
            .map(|reports| {
                reports
                    .into_iter()
                    .filter(|r| r.result.is_ok())
                    .map(|r| r.host)
                    .collect()
            })
            .unwrap_or_default();
        if paths.holds_root_key()
            && !removed_here(paths)
            && paths.fleet().is_ok_and(|fleet| ours(&fleet, code))
            && moved_on(paths, code, computer.map(|(_, t)| t), resolver.clone())
                .await
                .is_none()
        {
            return prepare_rotate(paths, code, seen).await;
        }
    }
    prepare_recover(paths, code, computer, resolver, peers).await
}

/// The fleet this device holds removes one of its keys.
fn removed_here(paths: &Paths) -> bool {
    let mut keys: Vec<Fingerprint> = paths
        .viewer()
        .map(|v| v.fingerprint())
        .into_iter()
        .collect();
    keys.extend(paths.host_fingerprint().ok().flatten());
    matches!(
        paths.fleet.standing(&keys),
        Ok(Some(pace_network::fleet::Standing::Removed(_)))
    )
}

/// Replacing the key on an admin device: reads what the person decides
/// from. A code that is not this fleet's is refused here, before anything
/// else.
async fn prepare_rotate(
    paths: &Paths,
    code: &RecoveryCode,
    seen: Vec<Fingerprint>,
) -> anyhow::Result<Prepared> {
    let fleet = paths.fleet()?;
    anyhow::ensure!(
        paths.holds_root_key(),
        "this device isn't an admin device of fleet {}: only a device holding the fleet key \
         replaces it. To take the fleet over with the code on this device, get it back instead",
        fleet.id()
    );
    match fleet.roster.recovery() {
        None => bail!(
            "fleet {} has no recovery code yet: make one first (`pace recover --new-code`)",
            fleet.id()
        ),
        Some(_) if !ours(&fleet, code) => bail!(
            "that isn't fleet {}'s recovery code: the fleet's list names another one. Check each \
             group against where you kept it",
            fleet.id()
        ),
        Some(_) => {}
    }
    Ok(Prepared {
        taking_over: false,
        found: Found {
            signed: fleet.signed.clone(),
            rivals: fleet.rivals.clone(),
            roster: fleet.roster.clone(),
            host: None,
        },
        asked: Vec::new(),
        removed_here: false,
        seen,
    })
}

/// What went wrong with a recovery code, in words for a person: a code
/// typed wrong, one a computer did not accept, or whatever else happened.
pub fn said_of_code(e: &anyhow::Error) -> String {
    const CHECK: &str = "Check each group against where you kept it";
    let refused = |said: &str| {
        said.contains(pace_network::exchange::RECOVER_REASON)
            || said.contains("was not made with this recovery code")
    };
    if let Some(typed) = e.downcast_ref::<pace_network::recovery::CodeError>() {
        return format!("{typed}. {CHECK}");
    }
    if let Some(NotFound::NoneAnswered { fleet, asked }) = e.downcast_ref::<NotFound>() {
        let turned: Vec<&str> = asked
            .iter()
            .filter(|(_, said)| refused(said))
            .map(|(name, _)| name.as_str())
            .collect();
        if !turned.is_empty() {
            return format!(
                "This isn't fleet {fleet}'s recovery code: {} didn't accept it. {CHECK}",
                turned.join(" and ")
            );
        }
        let mut words = format!(
            "No computer of fleet {fleet} answered, so the code couldn't be checked. Try again \
             when one is on, or name one by its tailnet name or address."
        );
        for (name, said) in asked {
            words.push_str(&format!("\n{name}: {said}"));
        }
        return words;
    }
    let chain = format!("{e:#}");
    if refused(&chain) {
        return format!(
            "The computer didn't accept this recovery code: it isn't this fleet's code, or a \
             group of it is wrong. {CHECK}"
        );
    }
    chain
}

/// Taking the fleet over on a device that is not an admin device: from the
/// computer at `computer` when one is named, else from this device's own
/// roster when it names the code, else by asking the fleet's computers
/// for a newer one before anything is said about the code (a roster from
/// before the code knows nothing of it, and telling the owner a right
/// code is wrong, at that moment, is the worst mistake to make). Errors
/// with [`NotFound`] when the fleet cannot be read.
async fn prepare_recover(
    paths: &Paths,
    code: &RecoveryCode,
    computer: Option<(&str, &Target)>,
    resolver: Resolver,
    peers: Vec<String>,
) -> anyhow::Result<Prepared> {
    let held = paths.fleet.load()?;
    let mut asked = Vec::new();
    let (found, seen) = match (&held, computer) {
        (_, Some((name, target))) => (
            find(paths, code, target)
                .await
                .with_context(|| format!("Couldn't get the fleet from {name}"))?,
            None,
        ),
        // Its own list names this code, and may still be behind: a
        // take-over that left this device out moved the fleet on under
        // another key. The computers are asked, and the newer list stands.
        (Some(fleet), None) if ours(fleet, code) => {
            let (found, said) = ask_the_fleet(paths, code, resolver.clone()).await;
            asked = said;
            match found {
                Some(found) if found.roster.version >= fleet.roster.version => (found, None),
                _ => (
                    Found {
                        signed: fleet.signed.clone(),
                        rivals: fleet.rivals.clone(),
                        roster: fleet.roster.clone(),
                        // This device's own, read under the key being replaced.
                        host: None,
                    },
                    None,
                ),
            }
        }
        (Some(fleet), None) => {
            let (found, said) = ask_the_fleet(paths, code, resolver.clone()).await;
            asked = said;
            match found {
                Some(found) => (found, None),
                None if asked.is_empty() => {
                    return Err(NotFound::NothingToAsk {
                        fleet: fleet.id(),
                        version: fleet.roster.version,
                    }
                    .into());
                }
                None => {
                    return Err(NotFound::NoneAnswered {
                        fleet: fleet.id(),
                        asked,
                    }
                    .into());
                }
            }
        }
        (None, None) => {
            let (found, seen) = search(paths, code, resolver.clone(), peers).await?;
            (found, Some(seen))
        }
    };
    let removed_here = paths
        .viewer()
        .is_ok_and(|v| found.roster.is_removed(&v.fingerprint()));
    let seen = seen.unwrap_or_else(|| found.host.into_iter().collect());
    Ok(Prepared {
        taking_over: true,
        found,
        asked,
        removed_here,
        seen,
    })
}

/// Whether a computer follows the fleet's key after it was replaced.
pub enum Follows {
    /// Reached, and it took the roster.
    Yes,
    /// Reached, and it refused the roster: it holds another recovery
    /// key's chain, so someone with the old root key reached it first.
    /// It has to join again.
    Refused,
    /// Not reached, and why: it follows when a device of the fleet next
    /// reaches it.
    NotReached(String),
}

/// After a replaced key: each computer and whether it follows.
pub struct Following {
    /// Each computer of the fleet, by name, and whether it follows.
    pub computers: Vec<(String, Follows)>,
}

/// Passes this device's roster to every computer and says which follow
/// its root key now. With `code` (the one just used, which the computers
/// still hold to), a computer that does not know this device is handed
/// the roster with the recovery code.
pub async fn followed(
    paths: &Paths,
    code: Option<&RecoveryCode>,
    resolver: Resolver,
) -> anyhow::Result<Following> {
    let fleet = paths.fleet()?;
    let classify = |result: anyhow::Result<bool>| match result {
        Ok(true) => Follows::Yes,
        Ok(false) => Follows::Refused,
        Err(e) => Follows::NotReached(format!("{e:#}")),
    };
    let computers = match code {
        Some(code) => {
            let handed: Vec<(String, Follows)> = hand_over(paths, code, resolver.clone())
                .await?
                .into_iter()
                .map(|h| (h.name, classify(h.result)))
                .collect();
            // Once more, now that the computers are on the new key, so the
            // wake cards reach those that took the roster in that same
            // sync.
            let _ = crate::sync_hosts(paths, None, resolver).await;
            handed
        }
        None => crate::sync_hosts(paths, None, resolver)
            .await?
            .into_iter()
            .map(|r| {
                let result = r
                    .result
                    .map(|synced| synced.host_fleet.as_deref() == Some(&fleet.id()));
                (r.name, classify(result))
            })
            .collect(),
    };
    Ok(Following { computers })
}

/// How replacing the key went, in an app's words: a title, what changed,
/// and each computer. The command says the same with its own commands in.
pub struct Outcome {
    /// What happened, in a few words.
    pub title: String,
    /// The fleet's ID before and after: it is the root key's, so it
    /// changes with it.
    pub was: String,
    /// The fleet's ID after.
    pub now: String,
    /// What changed, a sentence a line.
    pub lines: Vec<String>,
    /// Each computer of the fleet, by name, and whether it follows.
    pub computers: Vec<(String, Follows)>,
}

/// What `rotated` and `following` say, for the person who did it.
pub fn outcome(rotated: &Rotated, following: Following, taking_over: bool) -> Outcome {
    // As a person reads each name.
    let shown = |name: &str| {
        rotated
            .fleet
            .roster
            .member(name)
            .map_or_else(|| name.to_owned(), |m| m.shown().to_owned())
    };
    let mut lines =
        vec!["This device holds the new fleet key, and is your only admin device.".to_owned()];
    for member in &rotated.removed {
        lines.push(format!("{} was removed from the fleet.", member.shown()));
    }
    for name in &rotated.former_managers {
        lines.push(format!(
            "{} was an admin device under the old key and no longer is. If it's still yours, \
             make it one again from Device Access in its menu (`pace admin add`).",
            shown(name)
        ));
    }
    Outcome {
        was: rotated.was.clone(),
        now: rotated.fleet.id(),
        title: if taking_over {
            "Your fleet is back".to_owned()
        } else {
            "Your fleet has a new key".to_owned()
        },
        lines,
        computers: following
            .computers
            .into_iter()
            .map(|(name, follows)| (shown(&name), follows))
            .collect(),
    }
}

/// One computer's line in an [`Outcome`], in an app's words.
pub fn follows_words(follows: &Follows) -> String {
    match follows {
        Follows::Yes => "Follows the new key.".to_owned(),
        Follows::Refused => "Reached, and it refused: it holds another recovery code's chain, \
                             so someone with the old key reached it first. It has to join the \
                             fleet again."
            .to_owned(),
        Follows::NotReached(why) => format!(
            "Not reached ({why}). Until it is, whoever holds the old key can still change who \
             it lets in. It follows by itself when it is on and reaches another computer of \
             the fleet; if none of them follows yet, use the recovery code here again."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(dir: &std::path::Path, name: &str) -> Paths {
        Paths::new(Some(dir.join(name))).unwrap()
    }

    /// Using the code is what a person does after losing a device, so
    /// nothing that can open the computers stays unless they say so: not
    /// a phone, not an admin device, not a laptop that also shares. This
    /// device stays, and so does a computer that only shares its screen,
    /// which opens nothing.
    #[test]
    fn only_this_device_and_computers_that_open_nothing_stay_unasked() {
        let key = |b: u8| Fingerprint::from_bytes([b; 32]);
        let mut roster = Roster::new();
        roster
            .enroll("phone", Role::Viewer, key(1), None, 0)
            .unwrap();
        roster
            .enroll("admin", Role::Viewer, key(2), None, 0)
            .unwrap();
        roster.members[1].admin = true;
        roster
            .enroll("laptop", Role::Viewer, key(3), None, 0)
            .unwrap();
        roster
            .enroll("laptop", Role::Host, key(4), Some("laptop:47600".into()), 0)
            .unwrap();
        roster
            .enroll(
                "moms-pc",
                Role::Host,
                key(5),
                Some("moms-pc:47600".into()),
                0,
            )
            .unwrap();
        roster
            .enroll("here", Role::Viewer, key(6), None, 0)
            .unwrap();
        let stays: Vec<(&str, bool)> = roster
            .members
            .iter()
            .map(|m| (m.name.as_str(), stays_unasked(m, m.name == "here", &[])))
            .collect();
        assert_eq!(
            stays,
            [
                ("phone", false),
                ("admin", false),
                ("laptop", false),
                ("moms-pc", true),
                ("here", true),
            ]
        );
        // A computer that also opens the others stays when it answered just
        // now, from where it always is; a device that opens them never
        // stays for having been seen.
        let laptop = roster.member("laptop").unwrap();
        assert!(stays_unasked(laptop, false, &[key(4)]));
        let phone = roster.member("phone").unwrap();
        assert!(!stays_unasked(phone, false, &[key(1)]));
    }

    /// The whole of a theft, without the network: who can replace the
    /// root key, and what each device then accepts.
    #[test]
    fn the_code_decides_who_holds_the_fleet_whatever_the_order() {
        let dir = tempfile::tempdir().unwrap();
        let (laptop, desk, stolen) = (
            machine(dir.path(), "laptop"),
            machine(dir.path(), "desk"),
            machine(dir.path(), "stolen"),
        );
        // A fleet of three, two of them managing it, with a recovery code.
        crate::init(&laptop, Some("laptop".into())).unwrap();
        let code = RecoveryCode::generate().unwrap();
        for (paths, name) in [(&desk, "desk"), (&stolen, "stolen")] {
            let key = paths.viewer().unwrap().fingerprint();
            crate::resign(&laptop, "add a device", |r| {
                Ok(r.enroll(name, Role::Viewer, key, None, 0)?)
            })
            .unwrap();
        }
        let before_code = laptop.fleet().unwrap();
        let with_code = set_code(&laptop, &code).unwrap();
        let old_root = laptop.root_key("test").unwrap();
        for paths in [&desk, &stolen] {
            paths
                .fleet
                .create(&before_code.root, &before_code.signed)
                .unwrap();
            paths.fleet.adopt(&with_code.signed).unwrap();
        }
        // The stolen device is an admin device too: it holds the root key.
        stolen.fleet.save_root_key(&old_root).unwrap();
        // A second code cannot be made over the first.
        assert!(set_code(&laptop, &RecoveryCode::generate().unwrap()).is_err());

        // The thief moves first, on the device it can reach: a roster of
        // its own, at a version nothing honest will ever pass.
        let mut theirs = with_code.roster.clone();
        theirs.remove("laptop");
        theirs.version = u64::MAX - 1;
        let forged = stolen.root_key("test").unwrap().sign(&theirs).unwrap();
        desk.fleet.adopt(&forged).unwrap();
        // It cannot rotate: not without the code, not with one it made.
        assert!(
            rotate(
                &stolen,
                &RecoveryCode::generate().unwrap(),
                &RecoveryCode::generate().unwrap(),
                &[]
            )
            .is_err()
        );

        // The owner rotates, with the code, and takes the stolen device
        // out. The device the thief reached first follows the owner
        // anyway, whatever version the thief's roster claimed.
        let next = RecoveryCode::generate().unwrap();
        let rotated = rotate(&laptop, &code, &next, &["stolen".to_owned()]).unwrap();
        assert_ne!(rotated.fleet.id(), rotated.was);
        assert_eq!(rotated.removed.len(), 1);
        let followed = desk.fleet.adopt(&rotated.fleet.signed).unwrap();
        assert_eq!(followed.root, rotated.fleet.root);
        assert!(followed.roster.member("laptop").is_some());
        assert!(followed.roster.member("stolen").is_none());

        // Nothing the old key signs is taken anymore: not the roster the
        // thief already made, not a new one, not one that drops the code.
        theirs.version = u64::MAX;
        for forged in [
            forged,
            old_root.sign(&theirs).unwrap(),
            old_root.sign(&before_code.roster).unwrap(),
        ] {
            assert!(desk.fleet.adopt(&forged).is_err());
            assert!(laptop.fleet.adopt(&forged).is_err());
        }
        assert_eq!(desk.fleet.load().unwrap().unwrap().root, rotated.fleet.root);
        // The stolen device no longer manages anything, and says so.
        stolen.fleet.adopt(&rotated.fleet.signed).unwrap();
        assert!(stolen.fleet.root_key("test").unwrap().is_none());
        assert!(stolen.fleet.holds_replaced_key());
        assert!(laptop.fleet.root_key("test").unwrap().is_some());

        // A code works once: the one used names nothing after, so a copy
        // of it (kept on the stolen device, say) cannot take the fleet
        // back, and the next code is the only one that can.
        let found = Found {
            signed: rotated.fleet.signed.clone(),
            rivals: Vec::new(),
            roster: rotated.fleet.roster.clone(),
            host: None,
        };
        let thief = machine(dir.path(), "thief");
        let another = RecoveryCode::generate().unwrap();
        assert!(take_over(&thief, &code, &another, &found, "thief", None, &[]).is_err());
        assert!(rotate(&laptop, &code, &another, &[]).is_err());
        assert!(take_over(&thief, &next, &another, &found, "thief", None, &[]).is_ok());

        // A device stopped between taking the roster and the key it
        // names picks the step up when it next reads its fleet.
        let late = machine(dir.path(), "late");
        late.fleet
            .create(&with_code.root, &with_code.signed)
            .unwrap();
        std::fs::write(late.fleet.path().join("roster.json"), &rotated.fleet.signed).unwrap();
        assert_eq!(late.fleet.load().unwrap().unwrap().root, rotated.fleet.root);
    }

    /// Every admin device is gone: a new one takes it
    /// over with the code, and only with the code.
    #[test]
    fn a_new_device_takes_the_fleet_over_with_the_code() {
        let dir = tempfile::tempdir().unwrap();
        let (lost, desk, new) = (
            machine(dir.path(), "lost"),
            machine(dir.path(), "desk"),
            machine(dir.path(), "new"),
        );
        crate::init(&lost, Some("laptop".into())).unwrap();
        let code = RecoveryCode::generate().unwrap();
        let fleet = set_code(&lost, &code).unwrap();
        desk.fleet.create(&fleet.root, &fleet.signed).unwrap();
        let found = Found {
            signed: fleet.signed.clone(),
            rivals: fleet.rivals.clone(),
            roster: fleet.roster.clone(),
            host: None,
        };

        // The wrong code signs nothing; the lost device's name is not
        // taken without saying so.
        let wrong = RecoveryCode::generate().unwrap();
        let next = RecoveryCode::generate().unwrap();
        assert!(take_over(&new, &wrong, &next, &found, "new", None, &[]).is_err());
        assert!(new.fleet.load().unwrap().is_none());
        assert!(take_over(&new, &code, &next, &found, "laptop", None, &[]).is_err());
        let taken = take_over(
            &new,
            &code,
            &next,
            &found,
            "laptop",
            None,
            &["laptop".to_owned()],
        )
        .unwrap();
        assert!(new.fleet.root_key("test").unwrap().is_some());
        let me = taken.fleet.roster.member("laptop").unwrap();
        assert!(me.admin);
        assert_eq!(me.viewer, Some(new.viewer().unwrap().fingerprint()));
        // The lost device's key is refused from now on.
        let lost_key = lost.viewer().unwrap().fingerprint();
        assert!(taken.fleet.roster.is_removed(&lost_key));
        // A computer of the fleet follows, and the lost device's root
        // key signs nothing it takes.
        desk.fleet.adopt(&taken.fleet.signed).unwrap();
        let old = lost.root_key("test").unwrap();
        let mut theirs = fleet.roster.clone();
        theirs.version = 99;
        assert!(desk.fleet.adopt(&old.sign(&theirs).unwrap()).is_err());
    }
}
