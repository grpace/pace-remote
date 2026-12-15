//! The person, asked before the fleet's root key signs.
//!
//! Three things can stand between the root key and a program running as
//! its owner ([`Presence`]):
//!
//! - **The system asks, for this program alone**: the key is kept by a
//!   store that gives it only to the signed program that put it there,
//!   and only with the person ([`super::Store::tied`]): a Mac's Keychain
//!   item in Pace Remote's own access group. The store's own dialog
//!   appears, and since no other program can raise it for this key, what
//!   it says the key is wanted for is this program's word.
//! - **A passphrase**: the key is encrypted with a passphrase the person
//!   chose ([`wrap`]), which this module asks for through whoever the
//!   program set up to ask ([`set_asker`]): the app's dialog, the
//!   command's terminal. It is never read from an argument, an
//!   environment variable or standard input, so a program that runs
//!   `pace` gets the question on its own terminal and has no answer.
//! - **Nothing**: on a device where nobody could be asked, the key signs
//!   unasked, and the device says so.
//!
//! A system that asks for the person on behalf of *any* program running
//! as them is not one of the three. A Secure Enclave key found by a blob
//! in the owner's folder, and a Windows Hello key found by its name,
//! open for whichever program holds the note, under whatever words that
//! program puts in the dialog, and what they open is the whole key. No
//! key is kept that way.
//!
//! One answer covers one change. Every question says what the key is
//! wanted for ([`Ask::Open`]), the opened key is remembered in this
//! program for that change only, for as long as it takes and no longer
//! than [`COVERS`], and forgotten when the change is done ([`done`]): a
//! second change started meanwhile asks for itself. Creating a fleet is
//! one change that a person walks through in several steps, with a
//! recovery code to put away in the middle: the key made for it is held
//! for that walk ([`hold`]), for at most [`WALK`], until [`let_go`].
//!
//! What a passphrase does not stop: a program running as the same account
//! that watches the keyboard, reads this program's memory, replaces the
//! `pace` program or draws a dialog that looks like this one can take the
//! passphrase when it is next typed. It stops everything short of that,
//! which is what an agent that reads files and runs commands can do.
//! docs/security.md, "The Person, Before the Root Key Signs".

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

/// What asks for the person before a root key signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// The system, for this program alone: the store gives the key only
    /// to the signed program that kept it, with Touch ID or the Mac's
    /// password ([`super::Store::asks`]).
    System(super::Store),
    /// The passphrase the person chose for it.
    Passphrase,
    /// Nothing: it signs for any program running as its owner.
    Unasked,
}

impl Presence {
    /// Whether a program running as the key's owner, with nothing but
    /// what the owner's files hold, gets no signature: the key waits for
    /// something only the person has or only this program may ask for.
    pub fn holds(self) -> bool {
        matches!(self, Self::System(_) | Self::Passphrase)
    }
}

/// A question for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Choose the passphrase a root key about to be kept will ask for.
    /// An empty answer keeps the key without one. `offered` when the key
    /// is one an admin device is offering this device (Make Admin), not
    /// one the person is making or taking here themselves: the question
    /// then comes unasked for, and says why. `weak` when the one chosen
    /// just before was not taken, and why.
    Choose { offered: bool, weak: Option<Weak> },
    /// Type the passphrase, to open the key. `wrong` when the one typed
    /// just before did not open it. `to` is the change the key is opened
    /// for, to be shown with the question: it reads after "to", as in
    /// "remove studio from your fleet".
    Open {
        wrong: bool,
        to: String,
        impact: KeyImpact,
    },
}

/// The fewest characters a passphrase for the root key has.
pub const SHORTEST: usize = 10;

/// The fewest different characters among them.
pub const DIFFERENT: usize = 5;

/// Why a passphrase is not taken for the root key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weak {
    /// Fewer than [`SHORTEST`] characters.
    Short,
    /// Fewer than [`DIFFERENT`] different characters: one key held down,
    /// or a short pattern repeated.
    Repeats,
}

impl Weak {
    /// The rule it broke, as a sentence.
    pub fn says(self) -> &'static str {
        match self {
            Self::Short => "A passphrase for the fleet key has at least 10 characters.",
            Self::Repeats => "A passphrase for the fleet key has at least 5 different characters.",
        }
    }
}

/// Why `passphrase` is not taken for a root key, if it is not.
///
/// The encrypted key is not out of reach of a program running as its
/// owner: the store that keeps it (a TPM, Windows data protection, a
/// keyring) opens for the account, and where there is none it is in the
/// note. Such a program can guess at the passphrase for as long as it
/// likes, each guess at Argon2id's cost (`wrap`). A floor on the length
/// is what keeps a PIN or a short word from falling in an afternoon. It
/// is a floor and no more: nothing here measures how guessable a long
/// passphrase is.
pub fn weak(passphrase: &str) -> Option<Weak> {
    let mut seen: Vec<char> = Vec::new();
    let mut count = 0;
    for c in passphrase.chars() {
        count += 1;
        if seen.len() < DIFFERENT && !seen.contains(&c) {
            seen.push(c);
        }
    }
    if count < SHORTEST {
        Some(Weak::Short)
    } else if seen.len() < DIFFERENT {
        Some(Weak::Repeats)
    } else {
        None
    }
}

/// Whoever puts a question to the person: the app's dialog, the command's
/// terminal.
pub trait Asker: Send + Sync {
    /// The person's answer; `None` when they declined, or could not be
    /// reached after all.
    fn ask(&self, ask: Ask) -> Option<String>;
}

/// Who can be asked, in this program.
#[derive(Clone)]
pub enum Asking {
    /// Nobody is to be asked: keys are kept as they were before stores.
    Off,
    /// A person should be asked, and this program has no way to.
    Nobody,
    Somebody(Arc<dyn Asker>),
}

static ASKER: RwLock<Option<Arc<dyn Asker>>> = RwLock::new(None);

/// Says who asks the person in this program. A program that never calls
/// this (a host, the viewer) can ask nobody.
pub fn set_asker(asker: Arc<dyn Asker>) {
    *ASKER.write().unwrap_or_else(|e| e.into_inner()) = Some(asker);
}

pub(super) fn asker() -> Option<Arc<dyn Asker>> {
    ASKER.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// How long one answer covers at most: the time a change takes, with room
/// for one that reads the key twice.
pub const COVERS: Duration = Duration::from_secs(60);

/// Zeroized secret key bytes held in memory during an open/unlock session.
pub struct SecretBytes(Vec<u8>);

impl SecretBytes {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.0.fill(0);
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

/// A root key the person opened, for the change in progress.
struct Open {
    point: [u8; 65],
    pkcs8: Arc<SecretBytes>,
    at: Instant,
    /// The change they were told it was for.
    to: String,
}

/// Whether a root-key operation can reuse an active Admin Unlock session
/// (`Routine`) or is high-impact / destructive and MUST always ask fresh
/// (`Sensitive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyImpact {
    /// Adding a member, renaming, editing groups, reading activity.
    #[default]
    Routine,
    /// Removing a device, promoting or demoting an admin device, approving a host's
    /// new key, making/rotating a recovery key, or changing key protection.
    Sensitive,
}

/// How long an Admin Unlock session stays open for routine fleet edits
/// (adding a device, renaming, editing groups, viewing activity). High-impact
/// destructive actions always ask fresh regardless of this setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnlockWindow {
    /// Ask for the passphrase on every single fleet change (CLI default).
    #[default]
    AskEveryTime,
    /// Keep unlocked for 15 minutes (GUI default).
    Minutes15,
    /// Keep unlocked for 1 hour.
    Hour1,
    /// Keep unlocked until the app quits or Lock is pressed.
    UntilQuit,
}

impl UnlockWindow {
    fn duration(self) -> Option<Duration> {
        match self {
            Self::AskEveryTime => Some(Duration::ZERO),
            Self::Minutes15 => Some(Duration::from_secs(15 * 60)),
            Self::Hour1 => Some(Duration::from_secs(60 * 60)),
            Self::UntilQuit => None,
        }
    }
}

/// A root key kept unlocked in memory for the configured [`UnlockWindow`].
struct SessionKey {
    point: [u8; 65],
    pkcs8: Arc<SecretBytes>,
    at: Instant,
}

/// What the person has answered and this program still holds, by the
/// note of the root key it is for (a device has one; tests have many).
#[derive(Default)]
struct Answers {
    /// Keys opened for the change in progress.
    open: HashMap<PathBuf, Open>,
    /// Passphrases chosen for keys that have not arrived yet (`None`:
    /// the person chose to keep the key without one), and when.
    chosen: HashMap<PathBuf, (Instant, Option<String>)>,
    /// The key of a fleet being created, for the rest of that walk. By its
    /// public half, since a Windows service's install moves its note.
    held: Option<Held>,
    /// Configured Admin Unlock window (`AskEveryTime` by default for CLI).
    window: UnlockWindow,
    /// Active Admin Unlock session for routine fleet edits.
    session: Option<SessionKey>,
}

/// Sets how long an Admin Unlock session stays open for routine fleet edits.
/// Switching to `AskEveryTime` immediately locks any active session.
pub fn set_unlock_window(window: UnlockWindow) {
    answers(|a| {
        a.window = window;
        if window == UnlockWindow::AskEveryTime {
            a.session = None;
        }
    });
}

/// The currently configured Admin Unlock window.
pub fn unlock_window() -> UnlockWindow {
    answers(|a| a.window)
}

/// Returns whether an Admin Unlock session is currently active (and evicts an
/// expired session).
pub fn is_unlocked() -> bool {
    answers(|a| {
        let valid = match (&a.session, a.window.duration()) {
            (None, _) => false,
            (Some(_), Some(d)) if d.is_zero() => false,
            (Some(s), Some(d)) => s.at.elapsed() < d,
            (Some(_), None) => true,
        };
        if !valid {
            a.session = None;
        }
        valid
    })
}

/// How much time remains in the current timed Admin Unlock session, or `None`
/// if locked or set to `UntilQuit`.
pub fn unlock_remaining() -> Option<Duration> {
    answers(|a| {
        let s = a.session.as_ref()?;
        let limit = a.window.duration()?;
        limit.checked_sub(s.at.elapsed())
    })
}

/// Immediately locks and zeroizes any active Admin Unlock session, in-progress
/// change key, or creation walk key.
pub fn lock_now() {
    answers(|a| {
        a.session = None;
        a.open.clear();
        a.chosen.clear();
        a.held = None;
    });
}

/// A root key held across the steps of creating its fleet.
struct Held {
    point: [u8; 65],
    pkcs8: Arc<SecretBytes>,
    at: Instant,
}

static ANSWERS: Mutex<Option<Answers>> = Mutex::new(None);

fn answers<T>(with: impl FnOnce(&mut Answers) -> T) -> T {
    let mut held = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    with(held.get_or_insert_with(Answers::default))
}

/// The key the person opened for the change in progress, if it is the
/// one `note` names and the change is `to`: what they answered for one
/// change opens nothing for another. `None` for `to` is something this
/// device does by itself while a change of theirs has the key open
/// (noting its own address in the roster), which rides on any.
pub(super) fn opened(
    note: &Path,
    point: &[u8; 65],
    to: Option<&str>,
    impact: KeyImpact,
) -> Option<Arc<SecretBytes>> {
    let fresh_required = impact == KeyImpact::Sensitive;
    answers(|a| {
        // A key held for the single walk of creating a brand-new fleet covers
        // its setup steps (recovery code, approving its own service's key)
        // regardless of impact; Admin Unlock sessions still enforce Sensitive.
        match &a.held {
            Some(h) if h.at.elapsed() >= WALK => a.held = None,
            Some(h) if &h.point == point => return Some(h.pkcs8.clone()),
            _ => {}
        }
        if !fresh_required {
            let valid_session = match (&a.session, a.window.duration()) {
                (Some(s), Some(d)) if !d.is_zero() && s.at.elapsed() < d && &s.point == point => {
                    Some(s.pkcs8.clone())
                }
                (Some(s), None) if &s.point == point => Some(s.pkcs8.clone()),
                (Some(s), Some(d)) if s.at.elapsed() >= d || d.is_zero() => {
                    a.session = None;
                    None
                }
                _ => None,
            };
            if let Some(key) = valid_session {
                return Some(key);
            }
        }
        match a.open.get(note) {
            Some(o) if o.at.elapsed() < COVERS && &o.point == point => {
                to.is_none_or(|to| to == o.to).then(|| o.pkcs8.clone())
            }
            _ => {
                a.open.remove(note);
                None
            }
        }
    })
}

pub(super) fn remember(note: &Path, point: &[u8; 65], pkcs8: &[u8], to: &str, impact: KeyImpact) {
    let secret = Arc::new(SecretBytes::new(pkcs8.to_vec()));
    answers(|a| {
        a.open.insert(
            note.to_path_buf(),
            Open {
                point: *point,
                pkcs8: secret.clone(),
                at: Instant::now(),
                to: to.to_owned(),
            },
        );
        if a.window != UnlockWindow::AskEveryTime && impact == KeyImpact::Routine {
            a.session = Some(SessionKey {
                point: *point,
                pkcs8: secret,
                at: Instant::now(),
            });
        }
    });
}

/// One change is over: the next one asks the person again. A key held for
/// the walk of creating its fleet stays until [`let_go`].
pub fn done() {
    answers(|a| {
        a.open.clear();
        a.chosen.clear();
    });
}

/// The longest a new fleet's key stays held: time to put a recovery code
/// away, and no more.
pub const WALK: Duration = Duration::from_secs(10 * 60);

/// Holds a root key this program just made for a new fleet, so that the
/// steps of creating that fleet (signing this computer in, the recovery
/// code, approving its own service's key) ask the person no second time.
pub(super) fn hold(point: &[u8; 65], pkcs8: &[u8]) {
    answers(|a| {
        a.held = Some(Held {
            point: *point,
            pkcs8: Arc::new(SecretBytes::new(pkcs8.to_vec())),
            at: Instant::now(),
        })
    });
}

/// The walk is over: the key is asked for again from here on.
pub fn let_go() {
    answers(|a| a.held = None);
}

/// [`done`], for the key at one note only.
pub(super) fn done_at(note: &Path) {
    answers(|a| {
        a.open.remove(note);
        a.chosen.remove(note);
    });
}

/// How long an answer given ahead of a key waits for it: the time a
/// device takes to fetch a key it was offered, which may wait on the
/// offering device asking its own person.
const WAITS: Duration = Duration::from_secs(120);

/// Keeps the person's choice for the root key about to arrive at `note`.
pub(super) fn choose_ahead(note: &Path, passphrase: Option<String>) {
    answers(|a| {
        a.chosen
            .insert(note.to_path_buf(), (Instant::now(), passphrase))
    });
}

/// The choice made ahead for the key arriving at `note`, once.
pub(super) fn chosen_ahead(note: &Path) -> Option<Option<String>> {
    answers(|a| match a.chosen.remove(note) {
        Some((when, passphrase)) if when.elapsed() < WAITS => Some(passphrase),
        _ => None,
    })
}

/// How a key was encrypted with a passphrase: what is needed, with the
/// passphrase, to open it again. None of it is secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Wrap {
    /// Argon2id's salt, base64.
    salt: String,
    /// Its memory, in KiB, and its passes.
    memory: u32,
    passes: u32,
    /// AES-256-GCM's nonce, base64.
    nonce: String,
}

/// Argon2id with 64 MiB and three passes: a fifth of a second on a
/// laptop, and that much memory for every guess at the passphrase.
const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;

fn derive(
    passphrase: &str,
    salt: &[u8],
    memory: u32,
    passes: u32,
) -> Result<aead::LessSafeKey, String> {
    // What a note says is not trusted to be sane: a note asking for all
    // the machine's memory is refused, not obeyed.
    if !(8 * 1024..=1024 * 1024).contains(&memory) || !(1..=16).contains(&passes) {
        return Err("the note's passphrase settings are out of range".to_owned());
    }
    let params = argon2::Params::new(memory, passes, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| e.to_string())?;
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, &key).expect("a 32-byte key"),
    ))
}

/// Encrypts `secret` with `passphrase`. `point`, the key's public half,
/// is bound in: the result opens only as that key.
pub(super) fn wrap(
    passphrase: &str,
    secret: &[u8],
    point: &[u8; 65],
) -> Result<(Wrap, Vec<u8>), String> {
    let rng = SystemRandom::new();
    let (mut salt, mut nonce) = ([0u8; 16], [0u8; 12]);
    rng.fill(&mut salt)
        .and_then(|()| rng.fill(&mut nonce))
        .map_err(|_| "the system gave no random bytes".to_owned())?;
    let key = derive(passphrase, &salt, MEMORY_KIB, PASSES)?;
    let mut sealed = secret.to_vec();
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(point),
        &mut sealed,
    )
    .map_err(|_| "encrypting the key failed".to_owned())?;
    let wrap = Wrap {
        salt: B64.encode(salt),
        memory: MEMORY_KIB,
        passes: PASSES,
        nonce: B64.encode(nonce),
    };
    Ok((wrap, sealed))
}

/// Why a wrapped key did not open.
pub(super) enum Unwrapped {
    /// Not the passphrase it was encrypted with.
    Wrong,
    /// The note cannot be used at all.
    Broken(String),
}

pub(super) fn unwrap(
    wrap: &Wrap,
    passphrase: &str,
    sealed: &[u8],
    point: &[u8; 65],
) -> Result<Vec<u8>, Unwrapped> {
    let part = |text: &str| {
        B64.decode(text)
            .map_err(|e| Unwrapped::Broken(e.to_string()))
    };
    let nonce: [u8; 12] = part(&wrap.nonce)?
        .try_into()
        .map_err(|_| Unwrapped::Broken("the note's nonce isn't 12 bytes".to_owned()))?;
    let key = derive(passphrase, &part(&wrap.salt)?, wrap.memory, wrap.passes)
        .map_err(Unwrapped::Broken)?;
    let mut sealed = sealed.to_vec();
    let plain = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(point),
            &mut sealed,
        )
        .map_err(|_| Unwrapped::Wrong)?;
    Ok(plain.to_vec())
}

#[cfg(test)]
mod unlock_tests {
    use super::*;

    #[test]
    fn admin_unlock_reuses_routine_but_always_asks_fresh_for_sensitive() {
        let note = Path::new("/tmp/test-root.note");
        let point = [7u8; 65];
        let secret = vec![42u8; 32];

        // Default AskEveryTime: done() clears and does not persist across actions.
        lock_now();
        set_unlock_window(UnlockWindow::AskEveryTime);
        remember(
            note,
            &point,
            &secret,
            "rename laptop to desk",
            KeyImpact::Routine,
        );
        assert!(!is_unlocked());
        done();
        assert!(
            opened(
                note,
                &point,
                Some("add phone to your fleet"),
                KeyImpact::Routine
            )
            .is_none()
        );

        // Minutes15: routine action stays unlocked across done(), sensitive ALWAYS requires fresh
        // regardless of the English wording of `to`.
        set_unlock_window(UnlockWindow::Minutes15);
        remember(
            note,
            &point,
            &secret,
            "rename laptop to desk",
            KeyImpact::Routine,
        );
        assert!(is_unlocked());
        assert!(unlock_remaining().is_some());
        done();
        assert!(is_unlocked());
        assert!(
            opened(
                note,
                &point,
                Some("add phone to your fleet"),
                KeyImpact::Routine
            )
            .is_some()
        );
        for sensitive_reason in [
            "remove studio from your fleet",
            "make tablet an admin device",
            "approve the new key studio made",
            "change how this device keeps your fleet's key",
            "make a new recovery code",
            "replace your fleet's key, with its recovery code",
            "stop laptop from being an admin",
        ] {
            assert!(
                opened(note, &point, Some(sensitive_reason), KeyImpact::Sensitive).is_none(),
                "sensitive action must bypass session cache: {sensitive_reason}"
            );
        }

        // Sensitive auth must NOT start a session on its own either.
        lock_now();
        remember(
            note,
            &point,
            &secret,
            "remove studio from your fleet",
            KeyImpact::Sensitive,
        );
        assert!(!is_unlocked());
        done();
        assert!(
            opened(
                note,
                &point,
                Some("add phone to your fleet"),
                KeyImpact::Routine
            )
            .is_none()
        );

        // lock_now() clears immediately.
        remember(
            note,
            &point,
            &secret,
            "rename laptop to desk",
            KeyImpact::Routine,
        );
        assert!(is_unlocked());
        lock_now();
        assert!(!is_unlocked());
        assert!(
            opened(
                note,
                &point,
                Some("add phone to your fleet"),
                KeyImpact::Routine
            )
            .is_none()
        );
        set_unlock_window(UnlockWindow::AskEveryTime);
    }
}
