//! Reading a host's audit log from an admin device.
//!
//! The log says which devices opened a host and when, so not every device of the fleet may read it: only a holder of the fleet's root key, which the roster cannot tell
//! apart from any other viewing device. The request is signed with the
//! root key over this connection's TLS exporter value (no replay on
//! another connection), the host's key (no redirect to another host) and
//! the request itself (no widening it).
//!
//! The request travels on the stream after a fleet exchange whose purpose
//! is `Audit` ([`crate::exchange::Next::Audit`]). The host answers with at
//! most [`MAX_AUDIT_READ`] entries, their texts cut short.

use crate::{
    Fingerprint, NetError,
    fleet::{FleetDir, RootKey, RootPublic},
    recv_control, send_control,
};
use pace_protocol::control::{AuditLine, Control, MAX_AUDIT_READ};
use quinn::{Connection, SendStream};
use std::time::Duration;

/// Prefixed to a read request's bytes before signing, so its signature can
/// never pass for a roster, a grant or any other signed request.
const READ_CONTEXT: &[u8] = b"paceremote audit read v1\0";
const EXPORTER_LABEL: &[u8] = b"EXPORTER-paceremote-audit-read";

fn exporter(conn: &Connection) -> Result<[u8; 32], NetError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, EXPORTER_LABEL, b"")
        .map_err(|_| NetError::Tls("can't derive the connection's exporter value".into()))?;
    Ok(out)
}

/// What is signed: the exporter value, the host's key, `before` (all ones
/// for none) and `limit`, little-endian, and the key of the host whose
/// log is asked for (`of`; all zeros for the answering host's own).
fn read_body(
    exporter: &[u8; 32],
    host: &Fingerprint,
    before: Option<u64>,
    limit: u32,
    of: Option<&Fingerprint>,
) -> Vec<u8> {
    let mut body = exporter.to_vec();
    body.extend_from_slice(host.as_bytes());
    body.extend_from_slice(&before.unwrap_or(u64::MAX).to_le_bytes());
    body.extend_from_slice(&limit.to_le_bytes());
    body.extend_from_slice(of.map_or(&[0u8; 32], |k| k.as_bytes()));
    body
}

/// Whether `proof` is the root key's signature over this read request.
fn check_read(
    root: &RootPublic,
    exporter: &[u8; 32],
    host: &Fingerprint,
    before: Option<u64>,
    limit: u32,
    of: Option<&Fingerprint>,
    proof: &[u8],
) -> bool {
    root.verify_bytes(
        READ_CONTEXT,
        &read_body(exporter, host, before, limit, of),
        proof,
    )
}

/// What a host sent back.
pub struct Entries {
    /// Oldest first.
    pub entries: Vec<AuditLine>,
    /// How many entries the log holds.
    pub total: u64,
    /// Whether its hash chain is intact.
    pub intact: bool,
    /// What is wrong with it, in words.
    pub problems: Vec<String>,
    /// In a witness's copy: base64 of the public key of the host whose
    /// log it is, as the witness wrote it down from the connection that
    /// handed the lines over. The reader checks its fingerprint against
    /// the roster, then every line's signature against it.
    pub signer: Option<String>,
    /// In a host's own log: base64 of each key it signed lines with before
    /// its current one, which it counts because its roster says that key
    /// became this one. The reader counts them only where its own roster
    /// says so too.
    pub earlier: Vec<String>,
}

/// The admin's side: asks for up to `limit` entries before `before`, of
/// the host's own log, or of the copy it keeps of the log of the host
/// whose key is `of` ([`crate::witness`]). Any number of reads may follow
/// one another on a connection.
pub async fn read(
    conn: &Connection,
    root: &RootKey,
    host: Fingerprint,
    before: Option<u64>,
    limit: u32,
    of: Option<Fingerprint>,
) -> Result<Entries, NetError> {
    let limit = limit.min(MAX_AUDIT_READ);
    let proof = root
        .sign_bytes(
            READ_CONTEXT,
            &read_body(&exporter(conn)?, &host, before, limit, of.as_ref()),
        )
        .map_err(|e| NetError::Fleet(e.to_string()))?;
    let (mut send, mut recv) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::AuditRead {
            before,
            limit,
            proof,
            of: of.map(|k| k.to_string()),
        },
    )
    .await?;
    let _ = send.finish();
    match recv_control(&mut recv).await? {
        Some(Control::AuditEntries {
            entries,
            total,
            intact,
            problems,
            signer,
            earlier,
        }) => Ok(Entries {
            entries,
            total,
            intact,
            problems,
            signer,
            earlier: earlier
                .into_iter()
                .take(pace_protocol::control::MAX_AUDIT_EARLIER)
                .collect(),
        }),
        Some(Control::Bye { reason }) => Err(NetError::Refused(reason)),
        Some(other) => Err(NetError::Control(format!(
            "unexpected answer to an audit read: {other:?}"
        ))),
        None => Err(NetError::Control(
            "the computer closed the stream without answering the audit read".into(),
        )),
    }
}

/// A read request the host checked: it came from a holder of the fleet's
/// root key. Answer it with [`Request::reply`].
pub struct Request {
    pub before: Option<u64>,
    /// At most [`MAX_AUDIT_READ`].
    pub limit: u32,
    /// Whose log: `None` for this host's own, or another host's, as this
    /// one keeps it.
    pub of: Option<Fingerprint>,
    send: SendStream,
}

impl Request {
    /// Answers the request with `entries`.
    pub async fn reply(mut self, entries: Entries) -> Result<(), NetError> {
        send_control(
            &mut self.send,
            &Control::AuditEntries {
                entries: entries.entries,
                total: entries.total,
                intact: entries.intact,
                problems: entries.problems,
                signer: entries.signer,
                earlier: entries.earlier,
            },
        )
        .await?;
        let _ = self.send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.send.stopped()).await;
        Ok(())
    }
}

/// The host's side: reads the next request on the connection and checks
/// it against this host's fleet. A refused request is answered with the
/// reason and returned as an error; `Ok(None)` when the reader is done
/// and closed the connection.
pub async fn receive(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
) -> Result<Option<Request>, NetError> {
    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return Ok(None);
    };
    let (before, limit, proof, of) = match recv_control(&mut recv).await? {
        Some(Control::AuditRead {
            before,
            limit,
            proof,
            of,
        }) => (before, limit, proof, of),
        other => {
            return Err(NetError::Control(format!(
                "expected an audit read, got {other:?}"
            )));
        }
    };
    let refuse = async |send: &mut SendStream, why: &str| {
        let _ = send_control(
            send,
            &Control::Bye {
                reason: why.to_owned(),
            },
        )
        .await;
        let _ = send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(1), send.stopped()).await;
        NetError::Refused(why.to_owned())
    };
    let fleet = match dir.load() {
        Ok(Some(fleet)) => fleet,
        Ok(None) => return Err(refuse(&mut send, "this computer isn't in a fleet").await),
        Err(_) => return Err(refuse(&mut send, "the computer cannot read its fleet roster").await),
    };
    // Each read is decided against the roster as it is now, not as it
    // was when the connection was let in: a reader that stays connected
    // reads nothing more once this computer, or its own device, is taken
    // out of the fleet.
    if let Some(why) = crate::exchange::removed_here(&fleet, &own) {
        return Err(refuse(&mut send, &why).await);
    }
    let reader = crate::peer_public(conn).map(|key| key.fingerprint());
    if !reader.is_some_and(|key| fleet.roster.admits_viewer(&key)) {
        return Err(refuse(&mut send, "this device was removed from the fleet").await);
    }
    let of = match of.map(|k| k.parse::<Fingerprint>()) {
        None => None,
        Some(Ok(key)) => Some(key),
        Some(Err(_)) => return Err(refuse(&mut send, "that isn't a host's key").await),
    };
    let signed = check_read(
        &fleet.root,
        &exporter(conn)?,
        &own,
        before,
        limit,
        of.as_ref(),
        &proof,
    );
    if !signed {
        return Err(refuse(
            &mut send,
            "only an admin device (one holding its fleet key) can read this computer's audit log",
        )
        .await);
    }
    Ok(Some(Request {
        before,
        limit: limit.min(MAX_AUDIT_READ),
        of,
        send,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_root_key_over_this_connection_and_host_reads_the_audit_log() {
        let (root, other) = (RootKey::generate().unwrap(), RootKey::generate().unwrap());
        let (conn, host) = ([1u8; 32], Fingerprint::from_bytes([2; 32]));
        let sign = |key: &RootKey, conn: &[u8; 32], host: &Fingerprint, before, limit| {
            key.sign_bytes(READ_CONTEXT, &read_body(conn, host, before, limit, None))
                .unwrap()
        };
        let good = sign(&root, &conn, &host, Some(40), 100);
        assert!(check_read(
            &root.public(),
            &conn,
            &host,
            Some(40),
            100,
            None,
            &good
        ));
        // A read of the host's own log is not a read of what it keeps of
        // another's.
        assert!(!check_read(
            &root.public(),
            &conn,
            &host,
            Some(40),
            100,
            Some(&Fingerprint::from_bytes([7; 32])),
            &good
        ));
        // Another fleet's root key; a replay on another connection; a read
        // of another host; the request widened (more entries, others);
        // a signature made for another purpose over the same bytes;
        // nothing.
        let order = root
            .sign_bytes(
                b"paceremote another request v1\0",
                &read_body(&conn, &host, Some(40), 100, None),
            )
            .unwrap();
        let cases = [
            (
                sign(&other, &conn, &host, Some(40), 100),
                conn,
                host,
                Some(40),
                100,
            ),
            (good.clone(), [3; 32], host, Some(40), 100),
            (
                good.clone(),
                conn,
                Fingerprint::from_bytes([4; 32]),
                Some(40),
                100,
            ),
            (good.clone(), conn, host, Some(40), 200),
            (good.clone(), conn, host, None, 100),
            (order, conn, host, Some(40), 100),
            (vec![], conn, host, Some(40), 100),
        ];
        for (proof, conn, host, before, limit) in cases {
            assert!(!check_read(
                &root.public(),
                &conn,
                &host,
                before,
                limit,
                None,
                &proof
            ));
        }
    }
}
