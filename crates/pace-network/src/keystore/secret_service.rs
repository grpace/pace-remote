//! The account's keyring on Linux, through the Secret Service
//! (`org.freedesktop.secrets`): GNOME Keyring, KDE's wallet, KeePassXC.
//!
//! A key kept here is an item in the default collection, found again by a
//! random id the note holds. The keyring encrypts it with the account's
//! sign-in password and unlocks when the person signs in, so a copy of the
//! home folder carries the key only for someone who has that password too.
//! It is software: any program of the account's can ask the keyring for
//! the item while it is unlocked.
//!
//! A locked keyring asks for its password on the screen, which is why
//! only keys a person is there for are kept here (`KeyUse::attended`).
//!
//! The session is the specification's `plain` one: the secret crosses the
//! account's own D-Bus socket unencrypted, which nothing but the account
//! and root can read.

use super::{Handle, Sealer, Store};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const DEFAULT_COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";

/// How long a person is given to type the keyring's password.
const UNLOCK_WITHIN: Duration = Duration::from_secs(90);

/// How long a closed password prompt stands: one command opens several
/// keys, and a person who said no is not asked again for each.
const LEAVE_CLOSED: Duration = Duration::from_secs(30);
static CLOSED: Mutex<Option<Instant>> = Mutex::new(None);
const PROMPT_CLOSED: &str = "your keyring is locked, and its password prompt was closed";

pub(super) struct SecretService;

/// A secret as the service passes it: the session, the cipher's
/// parameters (none), the bytes and their type.
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

struct Open {
    conn: Connection,
    session: OwnedObjectPath,
}

fn said(what: &str) -> impl Fn(zbus::Error) -> String + '_ {
    move |e| format!("your keyring {what}: {e}")
}

impl Open {
    fn new() -> Result<Self, String> {
        // Without an address zbus falls back to the signed-in session's
        // bus, which under the stand-in guard is somebody else's keyring.
        if crate::standin::only() && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return Err(format!(
                "{} is set and no session bus is named, so the keyring of whoever is signed \
                 in is left alone",
                crate::standin::VARIABLE
            ));
        }
        let conn = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.method_timeout(Duration::from_secs(25)).build())
            .map_err(|e| format!("there is no desktop session to ask for a keyring ({e})"))?;
        let service = Proxy::new(
            &conn,
            SERVICE,
            SERVICE_PATH,
            "org.freedesktop.Secret.Service",
        )
        .map_err(said("can't be asked"))?;
        let (_, session): (OwnedValue, OwnedObjectPath) = service
            .call("OpenSession", &("plain", Value::from("")))
            .map_err(|e| format!("no keyring answers on this desktop ({e})"))?;
        Ok(Self { conn, session })
    }

    fn proxy<'a>(&self, path: &'a str, interface: &'static str) -> Result<Proxy<'a>, String> {
        Proxy::new(&self.conn, SERVICE, path, interface).map_err(said("can't be asked"))
    }

    /// Unlocks `paths`, asking the person if the keyring wants to, and
    /// waits until `unlocked` says they are open.
    fn unlock(&self, paths: &[OwnedObjectPath], unlocked: impl Fn() -> bool) -> Result<(), String> {
        let closed = || CLOSED.lock().unwrap_or_else(|e| e.into_inner());
        if closed().is_some_and(|at| at.elapsed() < LEAVE_CLOSED) {
            return Err(PROMPT_CLOSED.to_owned());
        }
        let service = self.proxy(SERVICE_PATH, "org.freedesktop.Secret.Service")?;
        let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = service
            .call("Unlock", &(paths,))
            .map_err(said("wouldn't unlock"))?;
        let dismissed = Arc::new(AtomicBool::new(false));
        if prompt.as_str() != "/" {
            let asking = self.proxy(prompt.as_str(), "org.freedesktop.Secret.Prompt")?;
            // Listened for first, so an answer can't pass unheard. The
            // iterator only blocks, so it has a thread: one that ends with
            // the prompt's answer, whenever that comes.
            let mut answers = asking
                .receive_signal("Completed")
                .map_err(said("couldn't ask for its password"))?;
            asking
                .call::<_, _, ()>("Prompt", &("",))
                .map_err(said("couldn't ask for its password"))?;
            let heard = dismissed.clone();
            std::thread::spawn(move || {
                if let Some(answer) = answers.next()
                    && let Ok((true, _)) = answer.body().deserialize::<(bool, OwnedValue)>()
                {
                    heard.store(true, Ordering::SeqCst);
                }
            });
        }
        let until = Instant::now() + UNLOCK_WITHIN;
        while !unlocked() {
            if dismissed.load(Ordering::SeqCst) {
                *closed() = Some(Instant::now());
                return Err(PROMPT_CLOSED.to_owned());
            }
            if Instant::now() > until {
                return Err("your keyring is locked, and nobody unlocked it".to_owned());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    /// The default collection, unlocked.
    fn collection(&self) -> Result<Proxy<'static>, String> {
        let collection = self.proxy(DEFAULT_COLLECTION, "org.freedesktop.Secret.Collection")?;
        let locked = || collection.get_property::<bool>("Locked");
        if locked().map_err(|_| {
            "your keyring has no default collection yet (set one up in your desktop's \
             password manager)"
                .to_owned()
        })? {
            let path = OwnedObjectPath::try_from(DEFAULT_COLLECTION).expect("a valid path");
            self.unlock(&[path], || matches!(locked(), Ok(false)))?;
        }
        Ok(collection)
    }

    /// The items with this id, unlocked.
    fn items(&self, id: &str) -> Result<Vec<OwnedObjectPath>, String> {
        let service = self.proxy(SERVICE_PATH, "org.freedesktop.Secret.Service")?;
        let search = || -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), String> {
            service
                .call("SearchItems", &(attributes(id),))
                .map_err(said("couldn't be searched"))
        };
        let (open, locked) = search()?;
        if !open.is_empty() || locked.is_empty() {
            return Ok(open);
        }
        self.unlock(&locked, || search().is_ok_and(|(open, _)| !open.is_empty()))?;
        Ok(search()?.0)
    }
}

/// Every item of Pace Remote's in the keyring, by its id, with its label.
/// Read without unlocking: an item's attributes are not secret.
pub(super) fn list() -> Result<Vec<(Handle, String)>, String> {
    let open = Open::new()?;
    let service = open.proxy(SERVICE_PATH, "org.freedesktop.Secret.Service")?;
    let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service
        .call(
            "SearchItems",
            &(HashMap::from([("application", "pace-remote")]),),
        )
        .map_err(said("couldn't be searched"))?;
    let mut out = Vec::new();
    for path in unlocked.iter().chain(&locked) {
        let item = open.proxy(path.as_str(), "org.freedesktop.Secret.Item")?;
        let attributes: HashMap<String, String> = item
            .get_property("Attributes")
            .map_err(|e| format!("your keyring couldn't be read: {e}"))?;
        let label: String = item.get_property("Label").unwrap_or_default();
        if let Some(id) = attributes.get("id") {
            out.push((Handle::from([("id".to_owned(), id.clone())]), label));
        }
    }
    Ok(out)
}

fn attributes(id: &str) -> HashMap<&'static str, &str> {
    HashMap::from([("application", "pace-remote"), ("id", id)])
}

fn id_of(handle: &Handle) -> Result<&str, String> {
    handle
        .get("id")
        .map(String::as_str)
        .ok_or_else(|| "the note doesn't say which keyring item".to_owned())
}

impl Sealer for SecretService {
    fn store(&self) -> Store {
        Store::SecretService
    }

    fn seal(&self, secret: &[u8], label: &str) -> Result<Handle, String> {
        let open = Open::new()?;
        let collection = open.collection()?;
        let id = super::random_name();
        let properties: HashMap<&str, Value<'_>> = HashMap::from([
            ("org.freedesktop.Secret.Item.Label", Value::from(label)),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Value::from(attributes(&id)),
            ),
        ]);
        let secret: Secret = (
            open.session.clone(),
            Vec::new(),
            secret.to_vec(),
            "application/pkcs8".to_owned(),
        );
        let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
            .call("CreateItem", &(properties, secret, true))
            .map_err(said("wouldn't keep the key"))?;
        if prompt.as_str() != "/" {
            return Err("your keyring wants to ask something before it keeps a key".to_owned());
        }
        Ok(Handle::from([("id".to_owned(), id)]))
    }

    fn unseal(&self, handle: &Handle, _to: &str) -> Result<Vec<u8>, String> {
        let open = Open::new()?;
        let items = open.items(id_of(handle)?)?;
        let item = items.first().ok_or_else(|| {
            "your keyring has no such item (it was deleted, or this is another account's \
             folder)"
                .to_owned()
        })?;
        let (_, _, value, _): Secret = open
            .proxy(item.as_str(), "org.freedesktop.Secret.Item")?
            .call("GetSecret", &(&open.session,))
            .map_err(said("wouldn't give the key"))?;
        Ok(value)
    }

    fn forget(&self, handle: &Handle) {
        let Ok(open) = Open::new() else {
            return;
        };
        for item in id_of(handle)
            .and_then(|id| open.items(id))
            .unwrap_or_default()
        {
            if let Ok(item) = open.proxy(item.as_str(), "org.freedesktop.Secret.Item") {
                let _ = item.call::<_, _, OwnedObjectPath>("Delete", &());
            }
        }
    }
}
