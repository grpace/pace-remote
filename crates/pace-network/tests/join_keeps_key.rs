//! A phone that waits with a code and is made an admin device keeps the
//! fleet key in its own store before anything says it joined: one whose
//! store does not keep it (the person declined the system's prompt) joins
//! nothing, on either side, so no roster ever calls a device an admin
//! device that holds no key.

use pace_network::{
    Identity, Listener, ServerTrust, connect,
    fleet::{FleetDir, Role, RootKey, Roster},
    join::{Heard, JoinCode, Offer, wait_saving},
    pairing::Attempts,
};
use std::sync::{Arc, Mutex};

fn admin_fleet(viewer: &Identity) -> (tempfile::TempDir, FleetDir, RootKey) {
    let dir = tempfile::tempdir().unwrap();
    let fleet = FleetDir::new(dir.path());
    let root = RootKey::generate().unwrap();
    let mut roster = Roster::new();
    roster.version = 1;
    roster
        .enroll("admin", Role::Viewer, viewer.fingerprint(), None, 0)
        .unwrap();
    fleet
        .create(&root.public(), &root.sign(&roster).unwrap())
        .unwrap();
    (dir, fleet, root)
}

/// One try: a phone waits, its store keeping what it is handed when
/// `keeps`, and the admin device adds it (as an admin device, the
/// default). What each side ended with, and what the store holds.
/// The folders are kept while the result is.
type Joined = (
    bool,
    Option<RootKey>,
    FleetDir,
    FleetDir,
    RootKey,
    [tempfile::TempDir; 2],
);

async fn one_join(keeps: bool) -> Joined {
    let admin = Identity::generate().unwrap();
    let (admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let phone = Identity::generate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let phone_fleet = FleetDir::new(dir.path());
    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &phone, Arc::new(|_| true)).unwrap();
    let code = JoinCode::new(listener.local_addr()).unwrap();
    let store: Arc<Mutex<Option<RootKey>>> = Arc::default();
    let task = {
        let (code, fleet, store) = (code.clone(), phone_fleet.clone(), store.clone());
        tokio::spawn(async move {
            let attempts = Mutex::new(Attempts::new());
            let offer = Offer {
                label: None,
                name: "phone".into(),
                host_at: None,
                viewer: None,
                vouch: None,
            };
            let session = listener.accept().await.unwrap().unwrap();
            let heard = wait_saving(
                &session.conn,
                &fleet,
                phone.fingerprint(),
                session.peer,
                &offer,
                &code,
                &attempts,
                |key| {
                    let key = RootKey::from_pkcs8(key.pkcs8()).unwrap();
                    async move {
                        if !keeps {
                            return Err("Face ID or the passcode is needed".to_owned());
                        }
                        *store.lock().unwrap() = Some(key);
                        Ok(())
                    }
                },
            )
            .await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), session.conn.closed())
                .await;
            matches!(heard, Ok(Heard::Joined(_, Some(_))))
        })
    };
    let session = connect(code.addr(), &admin, ServerTrust::FirstUse)
        .await
        .unwrap();
    let added = pace_network::join::add(
        &session.conn,
        &admin_fleet,
        &root,
        admin.fingerprint(),
        session.peer,
        &code,
        &Default::default(),
        None,
        0,
    )
    .await;
    session.conn.close(0u32.into(), b"");
    let joined = task.await.unwrap();
    assert_eq!(joined, added.is_ok(), "{added:?}");
    if !keeps {
        let why = added.unwrap_err();
        assert!(
            matches!(
                why,
                pace_network::NetError::JoinRefused(
                    pace_protocol::control::JoinRefusal::KeyNotKept,
                    _
                )
            ),
            "{why}"
        );
    }
    let kept = store.lock().unwrap().take();
    (
        joined,
        kept,
        phone_fleet,
        admin_fleet,
        root,
        [admin_dir, dir],
    )
}

#[tokio::test]
async fn a_key_the_phone_does_not_keep_joins_nothing_anywhere() {
    let (joined, kept, phone, admin, _, _dirs) = one_join(false).await;
    assert!(!joined && kept.is_none());
    // No fleet on the phone, and the admin device's roster never took it.
    assert!(phone.load().unwrap().is_none());
    let roster = admin.load().unwrap().unwrap().roster;
    assert_eq!(roster.version, 1);
    assert!(roster.member("phone").is_none());
}

#[tokio::test]
async fn a_key_the_phone_keeps_is_the_fleets_and_then_it_joins() {
    let (joined, kept, phone, admin, root, _dirs) = one_join(true).await;
    assert!(joined);
    assert!(kept.is_some_and(|k| k.public() == root.public()));
    let held = phone.load().unwrap().unwrap();
    assert_eq!(held.root, root.public());
    let roster = admin.load().unwrap().unwrap().roster;
    assert!(roster.member("phone").is_some_and(|m| m.admin));
}
