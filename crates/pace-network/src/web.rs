//! Guests in a web browser, at the computer's end: WebTransport (HTTP/3)
//! on the guest port an app's guest uses, with no relay and no server of
//! anyone's between (docs/protocol.md, section 10.10, "A guest in a
//! browser"; docs/security.md, "Guests").
//!
//! The port takes both kinds of caller, told apart by the protocol their
//! first TLS message names ([`hello`], [`tls`]). An app proves a device
//! key in TLS. A browser can't, and can't be asked to check one: what it
//! can do is hold the computer to one certificate by its hash, which the
//! invite's link carries. So the computer keeps a certificate for browsers
//! alone, made in memory, that says nothing of any other key ([`Door`]).
//!
//! What a browser then has is a connection with nothing proved
//! ([`Browser`]), a type of its own that only the guest port hands out.
//! The invite is proved on it next (`crate::guest`), and from there it is
//! a guest like any other.

pub mod h3;
pub mod hello;
pub(crate) mod session;
pub(crate) mod tls;

use crate::{Conn, NetError, QuicThread, RateHandle, knocks::Source, tls_err};
pub use session::Admission;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};

/// Browsers past their handshake that one computer holds at once, proved
/// or not, and that come from one address (counted as `crate::knocks`
/// counts one): a guest needs one, three guests at most are let in, and a
/// page that reconnects may hold a second for a moment.
pub const LIVE_MOST: usize = 16;
pub const LIVE_FROM_ONE: usize = 4;

#[derive(Default)]
struct Live {
    all: usize,
    from: HashMap<Source, usize>,
}

/// A browser's place among those its computer holds, given back when
/// dropped: with its connection's end.
pub(crate) struct Place {
    door: Arc<Door>,
    from: Source,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut live = self.door.live();
        live.all = live.all.saturating_sub(1);
        if let Some(n) = live.from.get_mut(&self.from) {
            *n -= 1;
            if *n == 0 {
                live.from.remove(&self.from);
            }
        }
    }
}

/// A browser that opened a session at the guest port: nothing of it is
/// known but its address. Its invite is still to be proved.
pub struct Browser {
    pub conn: Conn,
    pub rate: RateHandle,
    pub thread: QuicThread,
}

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// How long a certificate for browsers is good for: a day before it was
/// made, for a guest's clock that is behind, to twelve after. Browsers
/// take one pinned by its hash for fourteen days at most.
const GOOD_BEFORE: u64 = DAY;
const GOOD_FOR: u64 = 12 * DAY;

/// A visit has no end of its own, so one may outlive the certificate its
/// link names. At this age the next one is made and told to the browsers
/// that are here, and after [`HANDED_OVER`] it is the one shown. A guest
/// that is away comes back within a quarter of an hour or its invite is
/// over, and an invite nobody used lasts as long, so every link that still
/// opens anything knows the new one by then.
const RENEWED_AT: u64 = 9 * DAY;
const HANDED_OVER: u64 = HOUR;

/// With no invite out, a certificate this old is not worth keeping.
const FRESH: u64 = DAY;

/// A certificate for browsers, and its key, in memory and nowhere else.
struct Certificate {
    shown: Arc<rustls::sign::CertifiedKey>,
    sha256: [u8; 32],
    made: u64,
}

impl Certificate {
    /// Makes one at `now`: a fresh ECDSA P-256 key, the only kind browsers
    /// take here, signed by itself.
    fn make(now: u64) -> Result<Self, NetError> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(tls_err)?;
        let mut params =
            rcgen::CertificateParams::new(vec!["paceremote".to_owned()]).map_err(tls_err)?;
        // Whole days: thirteen of them, or fourteen with both ends cut.
        let day = |secs: u64| {
            let (year, month, day) = crate::civil((secs / DAY) as i64);
            rcgen::date_time_ymd(year as i32, month as u8, day as u8)
        };
        params.not_before = day(now.saturating_sub(GOOD_BEFORE));
        params.not_after = day(now + GOOD_FOR);
        let certificate = params.self_signed(&key).map_err(tls_err)?;
        let sha256 = Sha256::digest(certificate.der()).into();
        let signing = rustls::crypto::ring::sign::any_ecdsa_type(
            &rustls_pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .map_err(tls_err)?;
        Ok(Self {
            shown: Arc::new(rustls::sign::CertifiedKey::new(
                vec![certificate.der().clone()],
                signing,
            )),
            sha256,
            made: now,
        })
    }

    /// Whether a browser would still take it.
    fn good(&self, now: u64) -> bool {
        // The last day may be short, its end being midnight's.
        (self.made..self.made + GOOD_FOR - DAY).contains(&now)
    }
}

#[derive(Default)]
struct Certificates {
    now: Option<Certificate>,
    next: Option<Certificate>,
}

impl Certificates {
    /// Brings them up to date, and gives the one to show.
    fn at(&mut self, now: u64) -> Result<&Certificate, NetError> {
        if let Some(next) = self.next.take_if(|next| {
            now >= next.made + HANDED_OVER || self.now.as_ref().is_none_or(|c| !c.good(now))
        }) {
            self.now = Some(next);
        }
        if self.now.as_ref().is_none_or(|c| !c.good(now)) {
            self.now = Some(Certificate::make(now)?);
            self.next = None;
        }
        let shown = self.now.as_ref().expect("made above");
        if self.next.is_none() && now >= shown.made + RENEWED_AT {
            self.next = Some(Certificate::make(now)?);
        }
        Ok(shown)
    }
}

/// The way in for browsers at the guest port: the certificates they are
/// shown, and the pages they may come from. One for a host's whole life,
/// whichever listeners the port has.
pub struct Door {
    certificates: Mutex<Certificates>,
    admission: Mutex<Admission>,
    /// Whether a browser is answered now: an invite lives, and the owner
    /// takes guests in a browser.
    open: Box<dyn Fn() -> bool + Send + Sync>,
    live: Mutex<Live>,
}

impl Door {
    /// A door that answers browsers while `open` says so.
    pub fn new(admission: Admission, open: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            certificates: Mutex::default(),
            admission: Mutex::new(admission),
            open: Box::new(open),
            live: Mutex::default(),
        }
    }

    fn live(&self) -> std::sync::MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A place for a browser from `ip`, or `None` while the computer holds
    /// as many as it takes, in all or from there.
    pub(crate) fn place(self: &Arc<Self>, ip: IpAddr) -> Option<Place> {
        let from = Source::of(ip);
        let mut live = self.live();
        let here = live.from.get(&from).copied().unwrap_or(0);
        if live.all >= LIVE_MOST || here >= LIVE_FROM_ONE {
            return None;
        }
        live.all += 1;
        live.from.insert(from, here + 1);
        Some(Place {
            door: self.clone(),
            from,
        })
    }

    fn certificates(&self) -> std::sync::MutexGuard<'_, Certificates> {
        self.certificates.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn admission(&self) -> Admission {
        self.admission
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The certificates an invite's link names, by their SHA-256: the one
    /// shown now, and the next where it is about to take its place. `idle`
    /// says no invite is out, so nothing depends on the one there is.
    pub fn for_links(&self, now: u64, idle: bool) -> Vec<[u8; 32]> {
        let mut all = self.certificates();
        if idle && all.now.as_ref().is_some_and(|c| now >= c.made + FRESH) {
            *all = Certificates::default();
        }
        match all.at(now).map(|shown| shown.sha256) {
            Ok(shown) => std::iter::once(shown)
                .chain(all.next.as_ref().map(|next| next.sha256))
                .collect(),
            Err(e) => {
                tracing::warn!("guests can't come in by browser: no certificate for them ({e})");
                Vec::new()
            }
        }
    }

    /// The certificate that takes the place of the one shown now, once
    /// there is one: for the browsers that are here to be told.
    pub fn next(&self, now: u64) -> Option<[u8; 32]> {
        let mut all = self.certificates();
        let _ = all.at(now);
        all.next.as_ref().map(|next| next.sha256)
    }

    /// What a handshake shows a browser now, or `None` while none is
    /// answered.
    pub(crate) fn shown(&self, now: u64) -> Option<(Arc<rustls::sign::CertifiedKey>, [u8; 32])> {
        if !(self.open)() {
            return None;
        }
        let mut all = self.certificates();
        let shown = all.at(now).ok()?;
        Some((shown.shown.clone(), shown.sha256))
    }
}

impl std::fmt::Debug for Door {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Door")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A computer holds a bounded number of browsers, in all and from one
    /// address, and each place comes back with its connection's end.
    #[test]
    fn browsers_held_at_once_are_bounded() {
        let door = Arc::new(Door::new(Admission::default(), || true));
        let one: IpAddr = "192.0.2.7".parse().unwrap();
        let from_one: Vec<_> = (0..LIVE_FROM_ONE)
            .map(|_| door.place(one).unwrap())
            .collect();
        assert!(door.place(one).is_none(), "past the share of one address");
        drop(from_one);
        assert!(door.place(one).is_some(), "given back");
        let many: Vec<_> = (0..LIVE_MOST as u8)
            .map(|n| door.place(IpAddr::from([198, 51, 100, n])).unwrap())
            .collect();
        assert!(
            door.place("203.0.113.1".parse().unwrap()).is_none(),
            "past the whole count"
        );
        drop(many);
        assert_eq!(door.live().all, 0);
    }

    /// A visit may outlive a certificate: the next is named for an hour
    /// before it is shown, and one no browser would take is never shown.
    #[test]
    fn a_certificate_is_replaced_before_it_runs_out_and_not_unannounced() {
        const T0: u64 = 1_795_000_000;
        let door = Door::new(Admission::default(), || true);
        let first = door.for_links(T0, true);
        assert_eq!(first.len(), 1);
        let shown = |now| door.shown(now).unwrap().1;
        assert_eq!(shown(T0 + 8 * DAY), first[0]);
        assert_eq!(door.next(T0 + 8 * DAY), None);
        // Told, and named in links, before it is shown.
        let next = door.next(T0 + RENEWED_AT).unwrap();
        assert_eq!(door.for_links(T0 + RENEWED_AT, false), [first[0], next]);
        assert_eq!(shown(T0 + RENEWED_AT + HANDED_OVER - 1), first[0]);
        assert_eq!(shown(T0 + RENEWED_AT + HANDED_OVER), next);
        assert_eq!(door.next(T0 + RENEWED_AT + HANDED_OVER), None);
        // A computer that slept through it all shows a new one.
        let later = shown(T0 + 60 * DAY);
        assert!(![first[0], next].contains(&later));
        // And with no invite out, one a day old is not kept.
        assert_eq!(door.for_links(T0 + 60 * DAY, true), [later]);
        assert_ne!(door.for_links(T0 + 61 * DAY, true), [later]);
    }
}
