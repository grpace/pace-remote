//! Handing the fleet's root key to another device, and stopping being an
//! admin device.

use super::*;

/// An offer of the fleet's root key to one viewing device already in the
/// fleet, open while this admin device waits for it ([`offer_root_key`]).
pub struct KeyOffer {
    pub(super) listener: pace_network::Listener,
    pub(super) name: String,
    pub(super) key: Fingerprint,
    expires: std::time::Instant,
    pub(super) paths: Paths,
    pub(super) resolver: Option<Resolver>,
    _held: std::fs::File,
}

/// The device that took the fleet's root key from an offer.
#[derive(Debug)]
pub struct HandedKey {
    /// Its name in the roster.
    pub name: String,
    /// The fleet, with the roster that calls it an admin device.
    pub fleet: Fleet,
    /// Why the key may not have reached it, when it may not have: the
    /// roster calls it an admin device all the same.
    pub unfinished: Option<String>,
}

/// Makes the member `name`, a viewing device already in the fleet, an
/// admin device: listens as a machine waiting to join does (on this device's tailnet
/// address, or `listen`) for `lifetime`, and signs a roster that says where
/// ([`pace_network::fleet::Member::key_offer`]), passed to every computer that
/// answers (with `resolver`). The member finds it the next time it takes
/// the roster ([`settle_root_key`]) and calls; [`KeyOffer::wait`] hands it
/// the key, and only to that member's viewing key.
///
/// A computer that only shares and a removed key are refused. The roster says the member is an admin device only once
/// it has come for the key.
pub async fn offer_root_key(
    paths: &Paths,
    name: &str,
    listen: Option<SocketAddr>,
    lifetime: Duration,
    resolver: Option<Resolver>,
) -> anyhow::Result<KeyOffer> {
    anyhow::ensure!(
        paths.holds_root_key(),
        "this device isn't an admin device of its fleet: only a device holding the fleet key can \
         make another one an admin device"
    );
    if let Some(resolver) = &resolver {
        catch_up(paths, resolver.clone()).await;
    }
    let fleet = paths.fleet()?;
    let own = paths.viewer()?.fingerprint();
    let member = fleet
        .roster
        .member(name)
        .with_context(|| format!("no device is called {name}; see `pace status`"))?
        .clone();
    let Some(key) = member.viewer else {
        bail!(
            "{0} is host only, so it can't be an admin device. Let it open your computers first \
             (`pace role {0} standard`, or Device Access in the app)",
            member.name
        );
    };
    anyhow::ensure!(
        key != own,
        "{} is this device, which holds the fleet key already",
        member.name
    );
    pace_network::handover::may_offer(&fleet.roster, &key, &key)
        .map_err(|e| anyhow::anyhow!("{} can't be an admin device: {e}", member.name))?;
    let viewer = paths.viewer()?;
    let listening = listen_on(
        paths,
        &viewer,
        &paths.viewer_key,
        listen,
        "offer the fleet key on this device's tailnet address",
    )
    .await?;
    let at = listening.listener.local_addr();
    resign_sensitive(paths, &making_admin(&member.name), |roster| {
        pace_network::handover::offering(roster, &member.name, Some(at));
        Ok(())
    })?;
    // Done with the key for now: on a phone, the next use asks again.
    paths.done_with_root_key();
    if let Some(resolver) = &resolver {
        let _ = tokio::time::timeout(
            Duration::from_secs(8),
            sync_hosts(paths, None, resolver.clone()),
        )
        .await;
    }
    Ok(KeyOffer {
        listener: listening.listener,
        name: member.name,
        key,
        expires: std::time::Instant::now() + lifetime,
        paths: paths.clone(),
        resolver,
        _held: listening.held,
    })
}

impl KeyOffer {
    /// Where the offer listens.
    pub fn addr(&self) -> SocketAddr {
        self.listener.local_addr()
    }

    /// Time left before the offer ends.
    pub fn time_left(&self) -> Duration {
        self.expires
            .saturating_duration_since(std::time::Instant::now())
    }

    /// Waits for the member to come for the key, until the offer ends or
    /// `stop` does. A caller that is not the member is turned away (heard
    /// by `refused`). The root key is read only when the member has come
    /// (on a phone, Face ID asks then). `None` when stopped or ended with
    /// nobody coming; the offer is then taken out of the roster where that
    /// asks nobody (a key in a file).
    pub async fn wait(
        self,
        stop: impl std::future::Future<Output = ()>,
        mut refused: impl FnMut(&str),
    ) -> anyhow::Result<Option<HandedKey>> {
        let expires = tokio::time::Instant::from_std(self.expires);
        tokio::pin!(stop);
        loop {
            let session = tokio::select! {
                incoming = self.listener.accept() => match incoming {
                    Some(Ok(session)) => session,
                    Some(Err(e)) => {
                        refused(&format!("a connection failed: {e}"));
                        continue;
                    }
                    None => bail!("the offer's listener stopped"),
                },
                () = tokio::time::sleep_until(expires) => break,
                () = &mut stop => break,
            };
            if session.peer != self.key {
                session
                    .conn
                    .close(5u32.into(), b"the fleet key is offered to another device");
                refused(&format!(
                    "a device that isn't {} came ({})",
                    self.name, session.peer
                ));
                continue;
            }
            let root = self
                .paths
                .root_key_sensitive(&making_admin(&self.name))
                .and_then(|root| Ok((root, self.paths.viewer()?.fingerprint())));
            let fared = match root {
                Ok((root, own)) => {
                    let fared = pace_network::handover::offer(
                        &session.conn,
                        &self.paths.fleet,
                        &root,
                        own,
                        self.key,
                        session.peer,
                    )
                    .await;
                    self.paths.done_with_root_key();
                    fared
                }
                Err(e) => {
                    session
                        .conn
                        .close(5u32.into(), b"the admin device didn't use the fleet key");
                    self.listener.close();
                    return Err(e.context("the fleet key wasn't used"));
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(2), session.conn.closed()).await;
            session.conn.close(0u32.into(), b"done");
            let (fleet, unfinished) = match fared {
                Ok(pace_network::handover::Offered::Taken(fleet)) => (*fleet, None),
                Ok(pace_network::handover::Offered::Unfinished(fleet, why)) => (*fleet, Some(why)),
                Ok(pace_network::handover::Offered::Refused(why)) => {
                    refused(&why);
                    continue;
                }
                Err(e) => {
                    refused(&e.to_string());
                    continue;
                }
            };
            self.listener.close();
            if let Some(resolver) = &self.resolver {
                let _ = sync_hosts(&self.paths, None, resolver.clone()).await;
            }
            return Ok(Some(HandedKey {
                name: self.name.clone(),
                fleet,
                unfinished,
            }));
        }
        self.listener.close();
        // An offer nobody came for is taken out of the roster, where that
        // asks nobody; on a phone, and on a computer whose root key asks
        // for its person, it stays, a hint that leads nowhere, until the
        // roster is next signed.
        let still = self
            .paths
            .fleet()
            .ok()
            .and_then(|f| f.roster.member(&self.name).and_then(|m| m.key_offer));
        if still == Some(self.addr()) {
            let taken_out = resign_unasked(&self.paths, |roster| {
                pace_network::handover::offering(roster, &self.name, None);
                Ok(())
            })?;
            if taken_out.is_some()
                && let Some(resolver) = &self.resolver
            {
                let _ = sync_hosts(&self.paths, None, resolver.clone()).await;
            }
        }
        Ok(None)
    }
}

/// What handing `name` the fleet's root key is, as the person is told it
/// before the key signs: the offer and the handing over are one change.
pub fn making_admin(name: &str) -> String {
    format!("make {name} an admin device")
}

/// Takes a newer roster from the fleet's computers before this device
/// signs a change, for at most eight seconds: with several admin devices,
/// another may have changed the fleet since this one last looked, and a
/// change signed on an older copy would carry the same version as theirs
/// and drop what they did. Nothing for a device in no fleet.
pub async fn catch_up(paths: &Paths, resolver: Resolver) {
    if paths.fleet.load().ok().flatten().is_some() {
        let _ =
            tokio::time::timeout(Duration::from_secs(8), sync_hosts(paths, None, resolver)).await;
    }
}

/// The offer of the fleet's root key standing for this device, if one
/// is and the device holds no key yet: where the admin device listens,
/// and the roster's version that says so. Read without opening any key.
pub fn key_offered_here(paths: &Paths) -> Option<(SocketAddr, u64)> {
    let fleet = paths.fleet.load().ok()??;
    let own = Identity::fingerprint_at(&paths.viewer_key)?;
    let me = fleet
        .roster
        .members
        .iter()
        .find(|m| m.viewer == Some(own))?;
    let at = me.key_offer?;
    (!paths.holds_root_key()).then_some((at, fleet.roster.version))
}

/// What [`settle_root_key`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySettled {
    /// This device took the fleet's root key from the admin device named:
    /// it is an admin device now.
    Taken {
        /// The admin device that handed it over, by name.
        by: String,
    },
    /// The roster no longer calls this device an admin device, and another
    /// one is: the copy of the root key kept here was deleted.
    Dropped,
}

/// Brings the root key held here in line with the roster this device
/// holds: takes it when an admin device is offering it to this device
/// ([`offer_root_key`]), and deletes a copy the roster no longer gives this
/// device, when another device is an admin device (never the last one's).
/// Nothing when the two agree, or this device is in no fleet.
pub async fn settle_root_key(paths: &Paths) -> anyhow::Result<Option<KeySettled>> {
    let Some(fleet) = paths.fleet.load()? else {
        return Ok(None);
    };
    let viewer = paths.viewer()?;
    let own = viewer.fingerprint();
    // A computer made host only is listed by the same key, held back.
    let Some(me) = fleet.roster.member_holding(&own) else {
        return Ok(None);
    };
    let holds = paths.holds_root_key();
    if let (Some(at), false) = (me.key_offer, holds) {
        // The key is fetched only by a program that can keep it behind
        // its person, and after they have said how: any other leaves the
        // offer standing for one that can ask (the app, a command at a
        // terminal), and says so.
        paths.prepare_to_take_root_key()?;
        let session = tokio::time::timeout(
            Duration::from_secs(4),
            pace_network::connect(at, &viewer, pace_network::ServerTrust::FirstUse),
        )
        .await
        .map_err(|_| anyhow::anyhow!("no answer from {at}, where the fleet key was offered"))??;
        let by = fleet
            .roster
            .members
            .iter()
            .find(|m| m.viewer == Some(session.peer))
            .map_or_else(|| "an admin device".to_owned(), |m| m.name.clone());
        // An admin device that is a phone asks its person (Face ID) before
        // it reads the key: a minute for that, then this ends.
        let taken = tokio::time::timeout(
            Duration::from_secs(60),
            pace_network::handover::take(&session.conn, &paths.fleet, own, session.peer),
        )
        .await
        .unwrap_or_else(|_| {
            Err(pace_network::NetError::Fleet(format!(
                "{by} didn't hand the key over within a minute"
            )))
        });
        session.conn.close(0u32.into(), b"done");
        let key = taken.with_context(|| format!("couldn't take the fleet key from {by}"))?;
        paths.take_root_key(&key)?;
        paths.done_with_root_key();
        return Ok(Some(KeySettled::Taken { by }));
    }
    let another = fleet
        .roster
        .members
        .iter()
        .any(|m| m.admin && m.viewer.is_some() && m.viewer != Some(own));
    if !me.admin && me.key_offer.is_none() && holds && another {
        paths.delete_root_key()?;
        return Ok(Some(KeySettled::Dropped));
    }
    Ok(None)
}

/// Makes the member `name` stop being an admin device: the roster says so,
/// and when `name` is this device, the root key kept here is deleted. Any
/// other device lets go of its copy the next time it takes the roster
/// ([`settle_root_key`]); one in the wrong hands keeps it, which only the
/// recovery code takes away (`pace recover`). The last admin device is
/// refused: with none left, only the recovery code could change the fleet.
pub fn stop_admin(paths: &Paths, name: &str) -> anyhow::Result<Fleet> {
    let fleet = paths.fleet()?;
    let own = paths.viewer()?.fingerprint();
    let member = fleet
        .roster
        .member(name)
        .with_context(|| format!("no device is called {name}; see `pace status`"))?
        .clone();
    let others = fleet
        .roster
        .members
        .iter()
        .filter(|m| m.admin && !m.name.eq_ignore_ascii_case(&member.name))
        .count();
    anyhow::ensure!(
        member.admin || member.key_offer.is_some(),
        "{} isn't an admin device",
        member.name
    );
    anyhow::ensure!(
        others > 0,
        "{} is the only admin device: with none, nothing could change the fleet but its \
         recovery code. Make another device an admin device first",
        member.name
    );
    let to = format!("stop {} being an admin device", member.name);
    let fleet = resign_sensitive(paths, &to, |roster| {
        if let Some(m) = roster
            .members
            .iter_mut()
            .find(|m| m.name.eq_ignore_ascii_case(&member.name))
        {
            m.admin = false;
            m.key_offer = None;
        }
        Ok(())
    })?;
    paths.done_with_root_key();
    if member.viewer == Some(own) {
        paths.delete_root_key()?;
    }
    Ok(fleet)
}
