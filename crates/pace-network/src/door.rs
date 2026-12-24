//! An admin device handing its fleet's list to the fleet's own devices.
//!
//! A device learns a new roster from a computer of the fleet. A device
//! added before the fleet has any computer knows of none, so it would never
//! hear of the first. The admin device that added it says, in the roster,
//! where it answers (`Member::door`), and while one of its programs runs it
//! gives its rosters there to any key the roster lists as a viewer's, a
//! host-only computer's included.
//!
//! It gives rosters and takes nothing. What it gives is believed only as
//! any roster is: signed by the root key the caller holds, and not one the
//! caller already has something newer than. So the caller need not know
//! the key that answers, and whoever is at that address can at worst say
//! nothing.

use crate::{
    Fingerprint, Identity, Listener, NetError, ServerTrust,
    exchange::{finish, recv, refuse},
    fleet::{FleetDir, FleetError},
    recv_control, send_control,
};
use pace_protocol::{
    VERSION,
    control::{Control, Purpose},
};
use quinn::Connection;
use std::{net::SocketAddr, time::Duration};

/// The port an admin device answers on, unless told another.
pub const PORT: u16 = crate::join::DEFAULT_PORT + 2;

/// How long one caller is given.
const CALLER_TIME: Duration = Duration::from_secs(5);

/// What a key the roster does not admit is told.
pub const REFUSED: &str = "this device's key isn't one this fleet's list admits";

/// Answers callers on `listener`, one at a time, for as long as it is
/// polled. Each is given at most `CALLER_TIME`, so none can hold it.
pub async fn serve(listener: &Listener, dir: &FleetDir) {
    while let Some(incoming) = listener.accept().await {
        let Ok(session) = incoming else { continue };
        let answered =
            tokio::time::timeout(CALLER_TIME, answer(&session.conn, dir, session.peer)).await;
        match answered {
            Ok(Ok(())) => {
                let _ = tokio::time::timeout(Duration::from_secs(1), session.conn.closed()).await;
            }
            Ok(Err(e)) => tracing::debug!(peer = %session.peer, "a roster request failed: {e}"),
            Err(_) => tracing::debug!(peer = %session.peer, "a roster request took too long"),
        }
        session.conn.close(0u32.into(), b"done");
    }
}

async fn answer(conn: &Connection, dir: &FleetDir, peer: Fingerprint) -> Result<(), NetError> {
    let (mut send, mut recv_stream) = conn.accept_bi().await?;
    let hello = recv(&mut recv_stream).await?;
    let asks = matches!(
        hello,
        Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Sync,
            invite: None,
            ..
        }
    );
    // Decided on the roster as it is now, for this very key.
    let fleet = dir
        .load()
        .map_err(|e| NetError::Fleet(e.to_string()))?
        .filter(|fleet| fleet.roster.admits_viewer(&peer) || fleet.roster.holds_back(&peer));
    let (true, Some(fleet)) = (asks, fleet) else {
        refuse(&mut send, REFUSED).await;
        return Ok(());
    };
    send_control(
        &mut send,
        &Control::FleetWelcome {
            fleet: Some(fleet.state()),
            roster: Some(fleet.signed.clone()),
            rivals: fleet.rivals.clone(),
            services: None,
            wake: Vec::new(),
            key_change: None,
        },
    )
    .await?;
    finish(&mut send).await;
    Ok(())
}

/// Asks the admin device at `at` for its rosters and takes those that
/// count. Returns how many were new to this device.
pub async fn fetch(at: SocketAddr, own: &Identity, dir: &FleetDir) -> Result<usize, NetError> {
    let fleet = dir
        .load()
        .map_err(|e| NetError::Fleet(e.to_string()))?
        .ok_or_else(|| NetError::Fleet("this device isn't in a fleet".into()))?;
    let session = crate::connect(at, own, ServerTrust::FirstUse).await?;
    let (mut send, mut recv_stream) = session.conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Sync,
            fleet: Some(fleet.state()),
            invite: None,
        },
    )
    .await?;
    let _ = send.finish();
    let documents: Vec<String> = match recv_control(&mut recv_stream).await? {
        Some(Control::FleetWelcome { roster, rivals, .. }) => {
            roster.into_iter().chain(rivals).collect()
        }
        Some(Control::Bye { reason }) => return Err(NetError::Refused(reason)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer from an admin device: {other:?}"
            )));
        }
    };
    session.conn.close(0u32.into(), b"done");
    let mut taken = 0;
    for document in documents {
        match dir.adopt(&document) {
            Ok(_) => taken += 1,
            Err(FleetError::NotNewer { .. }) => {}
            Err(e) => tracing::warn!("an admin device offered a roster this device refuses: {e}"),
        }
    }
    Ok(taken)
}
