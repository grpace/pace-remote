//! Changing the roster and passing it on: signing a change, removing a
//! device, syncing with hosts, and a host's new key.

use super::*;

/// Signs a changed roster and keeps it here. `change` edits a copy of what
/// the fleet says now, which takes in every roster held: one signed apart
/// by another admin device is signed in with this change, and passing it
/// on settles it for the fleet.
///
/// `to` is the change in the person's words, for whatever asks them
/// before the root key signs ([`Paths::root_key`]): "remove studio from
/// your fleet".
pub fn resign(
    paths: &Paths,
    to: &str,
    change: impl FnOnce(&mut Roster) -> anyhow::Result<()>,
) -> anyhow::Result<Fleet> {
    let (fleet, by) = signing(paths)?;
    let root = paths.root_key(to)?;
    signed(paths, &fleet, &by, &root, change)
}

/// Like [`resign`], but demands fresh authentication via
/// [`Paths::root_key_sensitive`] (never reuses an Admin Unlock session).
pub fn resign_sensitive(
    paths: &Paths,
    to: &str,
    change: impl FnOnce(&mut Roster) -> anyhow::Result<()>,
) -> anyhow::Result<Fleet> {
    let (fleet, by) = signing(paths)?;
    let root = paths.root_key_sensitive(to)?;
    signed(paths, &fleet, &by, &root, change)
}

/// Signs a changed roster using an already-loaded [`RootKey`], avoiding a
/// duplicate presence prompt during multi-step sensitive operations.
pub fn resign_with_key(
    paths: &Paths,
    root: &RootKey,
    change: impl FnOnce(&mut Roster) -> anyhow::Result<()>,
) -> anyhow::Result<Fleet> {
    let (fleet, by) = signing(paths)?;
    signed(paths, &fleet, &by, root, change)
}

/// [`resign`] for something this device does by itself: signed only if
/// the root key can be had without a question to the person
/// ([`Paths::root_key_unasked`]). `None` when it cannot, and nothing was
/// signed.
pub fn resign_unasked(
    paths: &Paths,
    change: impl FnOnce(&mut Roster) -> anyhow::Result<()>,
) -> anyhow::Result<Option<Fleet>> {
    let Some(root) = paths.root_key_unasked()? else {
        return Ok(None);
    };
    let (fleet, by) = signing(paths)?;
    signed(paths, &fleet, &by, &root, change).map(Some)
}

/// The fleet as it stands and the key this device signs as, or why this
/// device signs nothing: said before the root key asks for anyone.
fn signing(paths: &Paths) -> anyhow::Result<(Fleet, Fingerprint)> {
    let fleet = paths.fleet()?;
    let by = paths.viewer()?.fingerprint();
    // A removed device may still hold the old fleet key. What it signed
    // would reach no computer, so it must not say that it did.
    let mut keys = vec![by];
    keys.extend(paths.host_fingerprint().ok().flatten());
    if matches!(
        fleet.standing(&keys),
        pace_network::fleet::Standing::Removed(_)
    ) {
        bail!(
            "this device was removed from fleet {}, so it can't change it. To come back, run \
             `pace leave`, then `pace join`",
            fleet.id()
        );
    }
    // Made host only, and the fleet key not let go of yet.
    paths.may_open_others()?;
    Ok((fleet, by))
}

fn signed(
    paths: &Paths,
    fleet: &Fleet,
    by: &Fingerprint,
    root: &RootKey,
    change: impl FnOnce(&mut Roster) -> anyhow::Result<()>,
) -> anyhow::Result<Fleet> {
    let mut roster = fleet.roster.clone();
    change(&mut roster)?;
    roster.advance(&fleet.roster, by);
    Ok(paths.fleet.adopt(&root.sign(&roster)?)?)
}

/// Signs one roster from those two admin devices signed apart, when this
/// device holds some and its root key signs without asking its person. A
/// device that would have to ask leaves them: they are in force together
/// already, and its next change signs them in. Returns whether it signed.
pub fn settle_rivals(paths: &Paths) -> anyhow::Result<bool> {
    let fleet = paths.fleet()?;
    if fleet.rivals.is_empty() {
        return Ok(false);
    }
    Ok(resign_unasked(paths, |_| Ok(()))?.is_some())
}

/// A member taken out of the fleet.
pub struct Removed {
    /// Who it was.
    pub member: Member,
    /// The fleet as it is now; the roster still has to reach the hosts
    /// ([`sync_hosts`]).
    pub fleet: Fleet,
}

/// Takes a member out of the fleet.
pub fn remove(paths: &Paths, name: &str) -> anyhow::Result<Removed> {
    let own = paths.viewer()?.fingerprint();
    let mut removed = None;
    let to = format!("remove {name} from your fleet");
    let fleet = resign_sensitive(paths, &to, |roster| {
        let member = roster
            .member(name)
            .with_context(|| format!("no device is called {name}; see `pace status`"))?;
        anyhow::ensure!(
            member.viewer != Some(own),
            "{name} is this device. Remove it from another admin device"
        );
        removed = roster.remove(name);
        Ok(())
    })?;
    crate::pictures::sweep_after(paths);
    Ok(Removed {
        member: removed.expect("removed above"),
        fleet,
    })
}

/// Makes the computer called `name` host only (the fleet's devices open it,
/// and it opens none of them), or lets it open them again. One that was an
/// admin device stops being one. This device and the last admin device are
/// refused. The roster still has to reach the hosts ([`sync_hosts`]).
pub fn set_host_only(paths: &Paths, name: &str, on: bool) -> anyhow::Result<Fleet> {
    let fleet = paths.fleet()?;
    let own = paths.viewer()?.fingerprint();
    let member = fleet
        .roster
        .member(name)
        .with_context(|| format!("no device is called {name}; see `pace status`"))?;
    let name = member.name.clone();
    anyhow::ensure!(
        member.viewer != Some(own),
        "{name} is this device. Make it host only from another admin device"
    );
    anyhow::ensure!(
        !on || !member.admin || fleet.roster.members.iter().filter(|m| m.admin).count() > 1,
        "{name} is the only admin device. Make another device an admin device first"
    );
    // Said before the key asks for the person.
    fleet.roster.clone().set_host_only(&name, on)?;
    let to = if on {
        format!("make {name} host only")
    } else {
        format!("let {name} open your computers")
    };
    let fleet = resign_sensitive(paths, &to, |roster| {
        roster.set_host_only(&name, on)?;
        Ok(())
    })?;
    paths.done_with_root_key();
    Ok(fleet)
}

/// How a sync with one host went.
#[derive(Debug, Clone)]
pub struct Synced {
    /// The host's roster version at the end.
    pub host_version: u64,
    /// The ID of the fleet the host is of at the end, when it said: not
    /// this device's when the root key was replaced and the host did not
    /// follow.
    pub host_fleet: Option<String>,
    /// The version this device took from it, if it had a newer one.
    pub updated: Option<u64>,
    /// What else the host serves (SSH), when it says.
    pub services: Option<pace_protocol::control::HostServices>,
    /// The connection's round trip, as QUIC measured it during the sync.
    pub rtt: Duration,
    /// A new key this host has made, for an admin device to sign in
    /// ([`rekey`]).
    pub key_change: Option<Fingerprint>,
    /// The way the host was reached.
    pub way: pace_network::reach::Way,
}

/// One sync with one host.
pub async fn sync_one(
    fleet: FleetDir,
    viewer: Identity,
    host: Fingerprint,
    target: Target,
) -> anyhow::Result<Synced> {
    let session = tokio::time::timeout(
        Duration::from_secs(6),
        pace_network::connect(target.addr, &viewer, pace_network::ServerTrust::FirstUse),
    )
    .await
    .map_err(|_| anyhow::anyhow!("no answer"))??;
    let peer = session.peer;
    let wrong_key = || anyhow::anyhow!("it showed a key the fleet's list doesn't give it ({peer})");
    // A computer whose new key another admin device signed in answers with
    // a key this roster does not know yet, and holds the roster that does.
    // The exchange takes only what the root key signed, and goes on only
    // with a key the roster then trusts.
    let done = exchange::client(
        &session.conn,
        &fleet,
        viewer.fingerprint(),
        peer,
        Purpose::Sync,
    )
    .await
    .map_err(|e| match e {
        pace_network::NetError::Lost(e) => pace_network::explain(e, viewer.fingerprint()),
        e => e,
    });
    let rtt = session.conn.rtt();
    session.conn.close(0u32.into(), b"done");
    if peer != host {
        // Trusted is not enough: it must be this computer, under its new key.
        let moved = done.is_ok()
            && fleet
                .load()?
                .is_some_and(|f| f.roster.key_became(&host, &peer));
        anyhow::ensure!(moved, wrong_key());
    }
    let done = done?;
    debug_assert!(matches!(done.standing, HostStanding::Member(_)));
    Ok(Synced {
        host_version: done.host_version.unwrap_or(0),
        host_fleet: done.host_fleet,
        updated: done.updated,
        services: done.services,
        rtt,
        key_change: done.key_change,
        way: pace_network::reach::way_to(target.addr, pace_network::tailnet::built_in().is_some()),
    })
}

/// A computer whose new host key this device signed in.
#[derive(Debug, Clone)]
pub struct Rekeyed {
    /// The computer's name in the roster.
    pub name: String,
    /// The host key it had.
    pub old: Fingerprint,
    /// The host key it has now.
    pub new: Fingerprint,
    /// The other hosts that could not be told; they go on trusting the old
    /// key until they hear.
    pub not_told: Vec<String>,
}

/// Signs in the new key of each computer (or just the one named) that has
/// made one, because its system service took its key over. The roster that
/// does it removes the old key, so a copy of it taken before is refused
/// from then on. It reaches that computer first, while it still answers
/// with the old key. Asks for the person, as any change of the fleet does.
pub async fn rekey(
    paths: &Paths,
    only: Option<&str>,
    resolver: Resolver,
) -> anyhow::Result<Vec<Rekeyed>> {
    rekey_checked(paths, only, None, resolver).await
}

/// [`rekey`] of one computer, to the very key its person was shown: if the
/// computer offers another by now, nothing is signed.
pub async fn rekey_to(
    paths: &Paths,
    name: &str,
    new: Fingerprint,
    resolver: Resolver,
) -> anyhow::Result<Vec<Rekeyed>> {
    rekey_checked(paths, Some(name), Some(new), resolver).await
}

async fn rekey_checked(
    paths: &Paths,
    only: Option<&str>,
    shown: Option<Fingerprint>,
    resolver: Resolver,
) -> anyhow::Result<Vec<Rekeyed>> {
    // Each computer at the address this device was told to reach it at
    // (Set Address), as a sync reaches it.
    let mut fleet = paths.fleet()?;
    crate::resolve::with_set_addresses(paths, &mut fleet);
    anyhow::ensure!(
        paths.holds_root_key(),
        "this device holds no fleet key: run this on an admin device"
    );
    if let Some(name) = only {
        anyhow::ensure!(
            fleet.roster.member(name).is_some_and(|m| m.host.is_some()),
            "no computer in the fleet is called {name}; see `pace status`"
        );
    }
    let viewer = paths.viewer()?;
    let mut changed = Vec::new();
    for member in &fleet.roster.members {
        let (Some(host), Some(address)) = (member.host, member.address.clone()) else {
            continue;
        };
        if only.is_some_and(|name| !member.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        let reached = async {
            let target = resolver(address).await?;
            let synced =
                sync_one(paths.fleet.clone(), viewer.clone(), host, target.clone()).await?;
            anyhow::Ok(synced.key_change.map(|new| (new, target)))
        }
        .await;
        match reached {
            Ok(Some((new, _))) if shown.is_some_and(|shown| shown != new) => {
                anyhow::bail!(
                    "{} now offers a different new key from the one shown, so nothing was \
                     approved. Check it again before approving",
                    member.name
                );
            }
            Ok(Some((new, target))) => changed.push((member.name.clone(), host, new, target)),
            Ok(None) => {}
            Err(e) if only.is_some() => return Err(e),
            Err(e) => tracing::info!("{} was not reached: {e:#}", member.name),
        }
    }
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    let root = paths.root_key_sensitive(&match changed.as_slice() {
        [(name, ..)] => format!("approve the new key {name} made"),
        several => format!("approve the new keys {} computers made", several.len()),
    })?;
    let mut done = Vec::new();
    for (name, old, new, target) in changed {
        let current = paths.fleet()?;
        let mut roster = current.roster.clone();
        roster.rekey(&name, new, now_secs())?;
        roster.advance(&current.roster, &viewer.fingerprint());
        let signed = root.sign(&roster)?;
        // To the computer first, on a connection that proves the old key.
        let session = tokio::time::timeout(
            Duration::from_secs(6),
            pace_network::connect(target.addr, &viewer, pace_network::ServerTrust::FirstUse),
        )
        .await
        .map_err(|_| anyhow::anyhow!("{name} didn't answer"))??;
        anyhow::ensure!(
            session.peer == old,
            "{name} showed a key the fleet's list doesn't give it ({})",
            session.peer
        );
        let handed = exchange::hand_roster(&session.conn, &paths.fleet, &signed).await;
        session.conn.close(0u32.into(), b"done");
        let version = handed.with_context(|| format!("{name} didn't take the new list"))?;
        anyhow::ensure!(
            version >= roster.version,
            "{name} didn't take the new list: it holds version {version}"
        );
        paths.fleet.adopt(&signed)?;
        done.push(Rekeyed {
            name,
            old,
            new,
            not_told: Vec::new(),
        });
    }
    paths.done_with_root_key();
    // The rest of the fleet stops trusting the old keys as it hears. The
    // computers just changed are restarting with their new keys.
    let reports = sync_hosts(paths, None, resolver).await?;
    let not_told: Vec<String> = reports
        .into_iter()
        .filter(|r| r.result.is_err() && !done.iter().any(|d| d.name == r.name))
        .map(|r| r.name)
        .collect();
    for rekeyed in &mut done {
        rekeyed.not_told.clone_from(&not_told);
    }
    Ok(done)
}

/// The key this computer's own system service made to replace `host_key`,
/// and the member it replaces it for, when the record only an administrator
/// writes names one and the roster still gives that member the old key.
/// This is what lets the admin device that just installed the service
/// approve it without asking: the record, not what a host says over the
/// network, says whose key it is.
pub fn own_service_key(
    service: &pace_network::machine::SystemService,
    roster: &Roster,
) -> Option<(String, Fingerprint, Fingerprint)> {
    let new: Fingerprint = service.next_key.as_deref()?.parse().ok()?;
    let old: Fingerprint = service.host_key.parse().ok()?;
    if old == new || roster.trusts_host(&new) {
        return None;
    }
    let member = roster.members.iter().find(|m| m.host == Some(old))?;
    Some((member.name.clone(), old, new))
}

/// Whether a computer offering the key `offered` is offering the one its
/// service's record names. Anything else is left for a person to look at.
pub(super) fn offers_own_key(offered: &Fingerprint, recorded: &Fingerprint) -> bool {
    offered == recorded
}

/// The new key of this computer's own system service, when this device is
/// the admin device that can approve it here. For the words the Fleet page
/// uses of a key that is expected.
pub fn own_service_new_key(paths: &Paths) -> Option<(String, Fingerprint)> {
    if !paths.holds_root_key() {
        return None;
    }
    let service = paths.system_service()?;
    let fleet = paths.fleet.load().ok()??;
    let (name, _, new) = own_service_key(&service, &fleet.roster)?;
    Some((name, new))
}

/// Approves the key this computer's own system service just made, in the
/// step that installed it: it waits up to `wait` for the service to answer,
/// and signs the key in only when what it offers is what the service's
/// record names. `Ok(None)` when there is nothing of that kind to approve,
/// or the service offers some other key, which stays for a person to look
/// at on the Fleet page.
pub async fn approve_own_service(
    paths: &Paths,
    resolver: Resolver,
    wait: Duration,
) -> anyhow::Result<Option<Rekeyed>> {
    let Some(service) = paths.system_service() else {
        return Ok(None);
    };
    if !paths.holds_root_key() {
        return Ok(None);
    }
    let mut fleet = paths.fleet()?;
    crate::resolve::with_set_addresses(paths, &mut fleet);
    let Some((name, old, new)) = own_service_key(&service, &fleet.roster) else {
        return Ok(None);
    };
    let Some(address) = fleet.roster.member(&name).and_then(|m| m.address.clone()) else {
        return Ok(None);
    };
    let viewer = paths.viewer()?;
    let deadline = std::time::Instant::now() + wait;
    loop {
        let offered = async {
            let target = resolver(address.clone()).await?;
            let synced = sync_one(paths.fleet.clone(), viewer.clone(), old, target).await?;
            anyhow::Ok(synced.key_change)
        }
        .await;
        match offered {
            Ok(Some(offered)) if offers_own_key(&offered, &new) => {
                let done = rekey_to(paths, &name, new, resolver).await?;
                return Ok(done.into_iter().next());
            }
            Ok(Some(offered)) => {
                tracing::warn!(
                    "{name} offers the key {offered}, not the one its service recorded ({new}): \
                     leaving it for a person to look at"
                );
                return Ok(None);
            }
            Ok(None) | Err(_) if std::time::Instant::now() >= deadline => return Ok(None),
            _ => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

/// Hands a machine the fleet removed (`host` its old host key, at
/// `address`) the root key's statement of its removal, through its host,
/// so it learns at once: otherwise it learns only when it next connects to
/// a member. `Ok(true)` when it was sent, `Ok(false)` when the roster holds
/// no statement for that key.
pub async fn tell_removed(
    paths: &Paths,
    host: Fingerprint,
    address: &str,
    resolver: Resolver,
) -> anyhow::Result<bool> {
    let target = resolver(address.to_owned()).await?;
    match sync_one(paths.fleet.clone(), paths.viewer()?, host, target).await {
        Ok(_) => anyhow::bail!("it answered as a device: its list doesn't remove it"),
        Err(e) => match e.downcast_ref::<pace_network::NetError>() {
            Some(pace_network::NetError::HostRemoved { told, .. }) => Ok(*told),
            _ => Err(e),
        },
    }
}

/// How one host answered a sync.
#[derive(Debug)]
pub struct SyncReport {
    /// The host's name in the roster.
    pub name: String,
    /// Where it was asked.
    pub address: String,
    /// Its host key.
    pub host: Fingerprint,
    /// What it answered, or why it could not be asked.
    pub result: anyhow::Result<Synced>,
}

/// Exchanges rosters with every host in the roster that has an address
/// (but this machine's own host and `skip`), all at once.
pub async fn sync_hosts(
    paths: &Paths,
    skip: Option<Fingerprint>,
    resolver: Resolver,
) -> anyhow::Result<Vec<SyncReport>> {
    if let Err(e) = settle_rivals(paths) {
        tracing::warn!("could not sign the fleet's rosters into one: {e:#}");
    }
    ask_admin_devices(paths).await;
    // Each computer at the address this device was told to reach it at
    // (Set Address): only where to dial. `sync_one` reads the signed
    // roster from the folder itself.
    let mut fleet = paths.fleet()?;
    crate::resolve::with_set_addresses(paths, &mut fleet);
    // This machine's own host reads the same fleet folder and needs no
    // exchange, unless it is a system service, which keeps a roster of
    // its own and is told of a change like any other host.
    let own_host = match paths.system_service() {
        Some(_) => None,
        None => paths.host()?.map(|h| h.fingerprint()),
    };
    let mut jobs = Vec::new();
    for member in &fleet.roster.members {
        let (Some(host), Some(address)) = (member.host, member.address.clone()) else {
            continue;
        };
        if Some(host) == own_host || Some(host) == skip {
            continue; // this machine's own host reads the same roster
        }
        let (dir, viewer, resolver) = (paths.fleet.clone(), paths.viewer()?, resolver.clone());
        let lookup = address.clone();
        let job = async move {
            let target = resolver(lookup).await?;
            sync_one(dir, viewer, host, target).await
        };
        jobs.push((member.name.clone(), address, host, tokio::spawn(job)));
    }
    let mut reports = Vec::new();
    for (name, address, host, job) in jobs {
        reports.push(SyncReport {
            name,
            address,
            host,
            result: job.await?,
        });
    }
    Ok(reports)
}
