//! Real QUIC handshakes over loopback: who gets in, who is turned away, and
//! what each side is told when that happens.

use pace_network::{Conn, Fingerprint, Identity, Listener, NetError, ServerTrust, connect};
use pace_protocol::control::{Control, JoinRefusal};
use std::{collections::HashSet, net::SocketAddr, sync::Arc};

fn listener(host: &Identity, allowed: &[Fingerprint]) -> Listener {
    let allowed: HashSet<Fingerprint> = allowed.iter().copied().collect();
    Listener::bind(
        "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        host,
        Arc::new(move |fp| allowed.contains(fp)),
    )
    .unwrap()
}

#[tokio::test]
async fn an_authorized_viewer_exchanges_control_and_datagrams() {
    let host = Identity::generate().unwrap();
    let viewer = Identity::generate().unwrap();
    let listener = listener(&host, &[viewer.fingerprint()]);
    let addr = listener.local_addr();
    let viewer_fp = viewer.fingerprint();

    let server = tokio::spawn(async move {
        let session = listener.accept().await.unwrap().unwrap();
        assert_eq!(session.peer, viewer_fp);
        let (mut send, mut recv) = session.conn.accept_bi().await.unwrap();
        let hello = pace_network::recv_control(&mut recv)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(hello, Control::Ping { t_us: 7 }));
        pace_network::send_control(
            &mut send,
            &Control::Pong {
                t_us: 7,
                peer_us: 9,
            },
        )
        .await
        .unwrap();
        session
            .conn
            .send_datagram(bytes::Bytes::from_static(b"frame"))
            .unwrap();
        // Hold the connection until the viewer is done reading.
        session.conn.closed().await;
    });

    let session = connect(addr, &viewer, ServerTrust::Pinned(host.fingerprint()))
        .await
        .unwrap();
    assert_eq!(session.peer, host.fingerprint());
    let (mut send, mut recv) = session.conn.open_bi().await.unwrap();
    pace_network::send_control(&mut send, &Control::Ping { t_us: 7 })
        .await
        .unwrap();
    let pong = pace_network::recv_control(&mut recv)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        pong,
        Control::Pong {
            t_us: 7,
            peer_us: 9
        }
    );
    assert_eq!(&session.conn.read_datagram().await.unwrap()[..], b"frame");
    session.conn.close(0u32.into(), b"done");
    server.await.unwrap();
}

#[tokio::test]
async fn an_unknown_viewer_is_refused_and_both_sides_learn_why() {
    let host = Identity::generate().unwrap();
    let stranger = Identity::generate().unwrap();
    let listener = listener(&host, &[]);
    let addr = listener.local_addr();
    let stranger_fp = stranger.fingerprint();

    let server = tokio::spawn(async move {
        match listener.accept().await.unwrap() {
            Err(NetError::KeyRefused(fp)) => assert_eq!(fp, stranger_fp),
            Err(other) => panic!("wrong error: {other}"),
            Ok(_) => panic!("a stranger got in"),
        }
    });

    // The viewer's own handshake can finish before the host's verdict
    // arrives, so the refusal shows up on first use at the latest.
    let outcome = async {
        let session = connect(addr, &stranger, ServerTrust::FirstUse).await?;
        let (mut send, mut recv) = session
            .conn
            .open_bi()
            .await
            .map_err(|e| pace_network::explain(e, stranger_fp))?;
        let _ = pace_network::send_control(&mut send, &Control::RequestKeyframe).await;
        match pace_network::recv_control(&mut recv).await {
            Err(NetError::Lost(e)) => Err(pace_network::explain(e, stranger_fp)),
            other => other.map(|_| ()),
        }
    }
    .await;
    match outcome {
        Err(NetError::KeyRefused(fp)) => assert_eq!(fp, stranger_fp),
        Err(NetError::Lost(e)) => {
            assert!(matches!(
                pace_network::explain(e, stranger_fp),
                NetError::KeyRefused(_)
            ))
        }
        other => panic!(
            "expected a refusal, got {:?}",
            other.map_err(|e| e.to_string())
        ),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn a_viewer_refuses_a_host_whose_key_changed() {
    let host = Identity::generate().unwrap();
    let impostor_key = Identity::generate().unwrap();
    let viewer = Identity::generate().unwrap();
    let listener = listener(&host, &[viewer.fingerprint()]);
    let addr = listener.local_addr();
    let server = tokio::spawn(async move {
        // The viewer walks away mid-handshake; that is one failed accept.
        assert!(listener.accept().await.unwrap().is_err());
    });

    let expected = impostor_key.fingerprint();
    match connect(addr, &viewer, ServerTrust::Pinned(expected)).await {
        Err(NetError::HostKeyChanged { expected: e, .. }) => assert_eq!(e, expected),
        Err(other) => panic!("wrong error: {other}"),
        Ok(_) => panic!("connected to a host with the wrong key"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn connecting_to_nothing_reports_unreachable() {
    let viewer = Identity::generate().unwrap();
    // A bound socket nobody answers on.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = silent.local_addr().unwrap();
    match connect(addr, &viewer, ServerTrust::FirstUse).await {
        Err(NetError::Unreachable(a)) => assert_eq!(a, addr),
        Err(other) => panic!("wrong error: {other}"),
        Ok(_) => panic!("connected to a silent socket"),
    }
}

/// An admin's fleet directory, with its root key and a first roster.
fn admin_fleet(
    viewer: &Identity,
) -> (
    tempfile::TempDir,
    pace_network::fleet::FleetDir,
    pace_network::fleet::RootKey,
) {
    use pace_network::fleet::{FleetDir, Role, RootKey, Roster};
    let dir = tempfile::tempdir().unwrap();
    let fleet_dir = FleetDir::new(dir.path());
    let root = RootKey::generate().unwrap();
    let mut roster = Roster::new();
    roster.version = 1;
    roster
        .enroll("admin", Role::Viewer, viewer.fingerprint(), None, 0)
        .unwrap();
    fleet_dir
        .create(&root.public(), &root.sign(&roster).unwrap())
        .unwrap();
    (dir, fleet_dir, root)
}

/// A machine waiting to join: listens on loopback with `key`, and hears
/// callers one after another with one code and one count of wrong tries.
/// `shares` names where its host is found, with `viewer` the key it views
/// with; without it, `key` is its viewing key. Returns the waiting machine's
/// fleet directory, the code, and the task, which ends with how each caller
/// fared (`true` for the one that joined) and the root key it was handed.
#[allow(clippy::type_complexity)]
fn waiting(
    key: Identity,
    shares: Option<(&'static str, Identity)>,
    callers: usize,
) -> (
    tempfile::TempDir,
    pace_network::fleet::FleetDir,
    pace_network::join::JoinCode,
    tokio::task::JoinHandle<(Vec<bool>, Option<pace_network::fleet::RootKey>)>,
) {
    use pace_network::{
        fleet::FleetDir,
        join::{Heard, JoinCode, Offer, wait},
        pairing::Attempts,
    };
    let dir = tempfile::tempdir().unwrap();
    let fleet = FleetDir::new(dir.path());
    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &key, Arc::new(|_| true)).unwrap();
    let code = JoinCode::new(listener.local_addr()).unwrap();
    let task = {
        let (code, fleet) = (code.clone(), fleet.clone());
        tokio::spawn(async move {
            let attempts = std::sync::Mutex::new(Attempts::new());
            let (host_at, viewer) = match &shares {
                Some((at, viewer)) => (Some((*at).to_owned()), Some(viewer)),
                None => (None, None),
            };
            let offer = Offer {
                label: None,
                name: "desk".into(),
                host_at,
                viewer,
                vouch: None,
            };
            let (mut outcomes, mut root) = (Vec::new(), None);
            for _ in 0..callers {
                let session = listener.accept().await.unwrap().unwrap();
                let heard = wait(
                    &session.conn,
                    &fleet,
                    key.fingerprint(),
                    session.peer,
                    &offer,
                    &code,
                    &attempts,
                )
                .await;
                outcomes.push(match heard {
                    Ok(Heard::Joined(_, key)) => {
                        root = key.map(|k| *k);
                        true
                    }
                    _ => false,
                });
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(2), session.conn.closed())
                        .await;
            }
            (outcomes, root)
        })
    };
    (dir, fleet, code, task)
}

/// The admin device's side of one try at `code`.
/// Why the other side of a join turned the code away, when it said.
fn refusal(e: &NetError) -> Option<JoinRefusal> {
    match e {
        NetError::JoinRefused(why, _) => Some(*why),
        _ => None,
    }
}

async fn add(
    admin: &Identity,
    dir: &pace_network::fleet::FleetDir,
    root: &pace_network::fleet::RootKey,
    code: &pace_network::join::JoinCode,
    choices: pace_network::join::Choices,
) -> Result<pace_network::join::Added, NetError> {
    let session = connect(code.addr(), admin, ServerTrust::FirstUse)
        .await
        .unwrap();
    let added = pace_network::join::add(
        &session.conn,
        dir,
        root,
        admin.fingerprint(),
        session.peer,
        code,
        &choices,
        None,
        0,
    )
    .await;
    session.conn.close(0u32.into(), b"");
    added
}

/// Three wrong codes, whoever types them, and the machine stops judging:
/// the right one after them is refused too, and nothing was signed.
#[tokio::test]
async fn a_wrong_code_is_refused_and_three_end_the_wait() {
    use pace_network::pairing::ATTEMPTS;
    let admin = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let (_dir, joiner_fleet, code, task) =
        waiting(Identity::generate().unwrap(), None, ATTEMPTS as usize + 1);
    let wrong = code.with_secret(code_secret_other(&code));
    for (i, try_code) in [&wrong, &wrong, &wrong, &code].into_iter().enumerate() {
        let err = add(&admin, &admin_fleet, &root, try_code, Default::default())
            .await
            .expect_err("no attempt may join");
        let said = refusal(&err);
        if i < 3 {
            assert_eq!(said, Some(JoinRefusal::WrongCode), "{err}");
        } else {
            assert_eq!(said, Some(JoinRefusal::CodeSpent), "{err}");
        }
    }
    let (outcomes, handed) = task.await.unwrap();
    assert_eq!(outcomes, [false; 4]);
    assert!(handed.is_none());
    assert!(joiner_fleet.load().unwrap().is_none());
    assert_eq!(admin_fleet.load().unwrap().unwrap().roster.version, 1);
}

/// Another secret for the same address: a wrong code that parses.
fn code_secret_other(code: &pace_network::join::JoinCode) -> u32 {
    (0..).find(|s| code.with_secret(*s) != *code).unwrap()
}

/// A machine waiting to join hears several callers at once, and the wrong
/// codes are still counted for the code: of six callers that send a wrong
/// one at the same moment, three are judged, and the others are told the
/// tries are spent without their guess being looked at.
#[tokio::test]
async fn wrong_codes_from_several_callers_at_once_are_three_in_all() {
    use pace_network::{
        fleet::{FleetDir, RootKey},
        join::{JoinCode, Offer, wait},
        pairing::Attempts,
    };
    let joiner = Identity::generate().unwrap();
    let admin = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let joiner_dir = tempfile::tempdir().unwrap();
    let joiner_fleet = FleetDir::new(joiner_dir.path());
    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &joiner, Arc::new(|_| true)).unwrap();
    let code = JoinCode::new(listener.local_addr()).unwrap();
    let wrong = code.with_secret(code_secret_other(&code));
    let own = joiner.fingerprint();
    let attempts = Arc::new(std::sync::Mutex::new(Attempts::new()));
    let server = {
        let (joiner_fleet, attempts, code) = (joiner_fleet.clone(), attempts.clone(), code.clone());
        tokio::spawn(async move {
            while let Some(Ok(session)) = listener.accept().await {
                let (joiner_fleet, attempts, code) =
                    (joiner_fleet.clone(), attempts.clone(), code.clone());
                tokio::spawn(async move {
                    let offer = Offer {
                        label: None,
                        name: "phone".into(),
                        host_at: None,
                        viewer: None,
                        vouch: None,
                    };
                    let _ = wait(
                        &session.conn,
                        &joiner_fleet,
                        own,
                        session.peer,
                        &offer,
                        &code,
                        &attempts,
                    )
                    .await;
                    session.conn.closed().await;
                });
            }
        })
    };
    let mut callers = Vec::new();
    for _ in 0..6 {
        let (dir, root, wrong) = (
            admin_fleet.clone(),
            RootKey::from_pkcs8(root.pkcs8()).unwrap(),
            wrong.clone(),
        );
        // Each finishes its handshake first, and then they all try at once.
        let caller = Identity::generate().unwrap();
        let session = connect(code.addr(), &caller, ServerTrust::FirstUse)
            .await
            .unwrap();
        callers.push(tokio::spawn(async move {
            let tried = pace_network::join::add(
                &session.conn,
                &dir,
                &root,
                caller.fingerprint(),
                session.peer,
                &wrong,
                &Default::default(),
                None,
                0,
            )
            .await;
            session.conn.close(0u32.into(), b"");
            refusal(&tried.expect_err("a wrong code joined"))
        }));
    }
    let mut said = Vec::new();
    for caller in callers {
        said.push(caller.await.unwrap());
    }
    let judged = said
        .iter()
        .filter(|e| **e == Some(JoinRefusal::WrongCode))
        .count();
    let spent = said
        .iter()
        .filter(|e| **e == Some(JoinRefusal::CodeSpent))
        .count();
    assert_eq!((judged, spent), (3, 3), "{said:?}");
    assert!(joiner_fleet.load().unwrap().is_none());
    server.abort();
}

/// A computer that shares its screen: the one code signs in the host key
/// it proved in TLS and the viewing key it proved holding, each in its own
/// role, and never makes it an admin device.
#[tokio::test]
async fn the_code_signs_in_a_computer_by_the_keys_it_proved() {
    let host = Identity::generate().unwrap();
    let host_viewer = Identity::generate().unwrap();
    let (host_fp, viewer_fp) = (host.fingerprint(), host_viewer.fingerprint());
    let admin = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let (_dir, joiner_fleet, code, task) = waiting(host, Some(("desk:47600", host_viewer)), 1);
    let added = add(&admin, &admin_fleet, &root, &code, Default::default())
        .await
        .unwrap();
    let (outcomes, handed) = task.await.unwrap();
    assert_eq!(outcomes, [true]);
    assert!(
        handed.is_none(),
        "a computer that shares is not handed the key"
    );
    assert!(!added.admin);
    assert_eq!(
        (added.name.as_str(), added.host, added.viewer),
        ("desk", Some(host_fp), Some(viewer_fp))
    );
    let fleet = added.fleet;
    assert_eq!(fleet.roster.version, 2);
    let desk = fleet.roster.member("desk").unwrap();
    assert_eq!((desk.host, desk.viewer), (Some(host_fp), Some(viewer_fp)));
    assert_eq!(desk.address.as_deref(), Some("desk:47600"));
    assert!(!desk.admin);
    assert!(!fleet.roster.admits_viewer(&host_fp));
    assert!(!fleet.roster.trusts_host(&viewer_fp));
    let joined = joiner_fleet.load().unwrap().unwrap();
    assert_eq!(joined.id(), fleet.id());
    assert!(joined.roster.trusts_host(&host_fp));
    assert!(joined.roster.admits_viewer(&admin.fingerprint()));
}

/// A device that only views: the code signs in its TLS key, makes it an
/// admin device and hands it the fleet's root key over the same
/// connection, unless the person said not to. And a code typed for one
/// waiting machine that reaches another (its address, another's secret)
/// signs in nobody.
#[tokio::test]
async fn the_code_binds_the_device_that_showed_it() {
    use pace_network::join::Choices;
    let admin = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);

    // A phone: an admin device by default, holding the key it was handed.
    let phone = Identity::generate().unwrap();
    let phone_fp = phone.fingerprint();
    let (_dir, phone_fleet, code, task) = waiting(phone, None, 1);
    let added = add(&admin, &admin_fleet, &root, &code, Default::default())
        .await
        .unwrap();
    let (outcomes, handed) = task.await.unwrap();
    assert_eq!(outcomes, [true]);
    assert!(added.admin);
    assert_eq!((added.host, added.viewer), (None, Some(phone_fp)));
    let handed = handed.expect("an admin device is handed the root key");
    assert!(handed.public() == root.public());
    let joined = phone_fleet.load().unwrap().unwrap();
    let member = joined.roster.member_with(&phone_fp).unwrap();
    assert!(member.admin && member.viewer == Some(phone_fp));

    // A laptop the person keeps from managing: a viewing device only.
    let laptop = Identity::generate().unwrap();
    let laptop_fp = laptop.fingerprint();
    let (_dir2, _laptop_fleet, code, task) = waiting(laptop, None, 1);
    let added = add(
        &admin,
        &admin_fleet,
        &root,
        &code,
        Choices {
            name: Some("notebook".into()),
            no_admin: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (_, handed) = task.await.unwrap();
    assert!(handed.is_none() && !added.admin);
    assert_eq!(added.name, "notebook");
    assert!(added.fleet.roster.admits_viewer(&laptop_fp));

    // Two machines waiting at once: one's address with the other's
    // secret is the wrong code there, and nothing is signed.
    let (_dir3, a_fleet, a_code, a_task) = waiting(Identity::generate().unwrap(), None, 1);
    let (_dir4, _b_fleet, b_code, b_task) = waiting(Identity::generate().unwrap(), None, 0);
    let crossed = a_code.with_secret(b_code.secret());
    assert_ne!(crossed, a_code, "the two secrets happen to be the same");
    let before = admin_fleet.load().unwrap().unwrap().roster.version;
    let err = add(&admin, &admin_fleet, &root, &crossed, Default::default())
        .await
        .expect_err("another machine's secret joined");
    assert_eq!(refusal(&err), Some(JoinRefusal::WrongCode), "{err}");
    assert_eq!(a_task.await.unwrap().0, [false]);
    b_task.abort();
    assert!(a_fleet.load().unwrap().is_none());
    assert_eq!(admin_fleet.load().unwrap().unwrap().roster.version, before);
}

/// Replacing a member by name takes the member out, and the device that
/// takes its name gets nothing it had. A phone that was an admin device,
/// replaced by a device the person adds as a viewing device only: the new
/// one is not an admin device, is handed no key and joins, and the old
/// phone's key is refused. (It was once signed in as an admin device by
/// the name alone, then waited for a key that was never sent, and the
/// pairing ended with "the peer closed the fleet exchange early".) A
/// computer replaced by a device that only views loses its host key too.
#[tokio::test]
async fn a_replacement_takes_the_name_and_nothing_else() {
    use pace_network::join::Choices;
    let admin = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);

    let phone = Identity::generate().unwrap();
    let phone_fp = phone.fingerprint();
    let (_dir, _phone_fleet, code, task) = waiting(phone, None, 1);
    let choices = Choices {
        name: Some("phone".into()),
        ..Default::default()
    };
    let added = add(&admin, &admin_fleet, &root, &code, choices)
        .await
        .unwrap();
    assert!(added.admin && task.await.unwrap().1.is_some());

    // The same name without Replace: refused, and nothing changes.
    let new = Identity::generate().unwrap();
    let new_fp = new.fingerprint();
    let (_dir2, new_fleet, code, task) = waiting(new, None, 2);
    let viewing_only = |replace| Choices {
        name: Some("phone".into()),
        replace,
        no_admin: true,
        ..Default::default()
    };
    let err = add(&admin, &admin_fleet, &root, &code, viewing_only(false))
        .await
        .expect_err("took a member's name without being told to");
    assert!(matches!(err, NetError::NameTaken(_)), "{err}");
    assert!(
        admin_fleet
            .load()
            .unwrap()
            .unwrap()
            .roster
            .admits_viewer(&phone_fp)
    );

    // With Replace, as a viewing device only.
    let added = add(&admin, &admin_fleet, &root, &code, viewing_only(true))
        .await
        .unwrap();
    let (outcomes, handed) = task.await.unwrap();
    assert_eq!(outcomes, [false, true]);
    assert!(handed.is_none(), "handed the fleet key against the choice");
    assert!(!added.admin && added.replaced.is_some());
    for roster in [
        &added.fleet.roster,
        &new_fleet.load().unwrap().unwrap().roster,
    ] {
        let member = roster.member("phone").unwrap();
        assert_eq!(member.viewer, Some(new_fp));
        assert!(!member.admin, "the name alone made it an admin device");
        assert!(roster.is_removed(&phone_fp) && !roster.admits_viewer(&phone_fp));
    }

    // A computer that also views, replaced by a device that only views:
    // every key it had is refused, its host key too.
    let desk = Identity::generate().unwrap();
    let desk_viewer = Identity::generate().unwrap();
    let (desk_fp, desk_viewer_fp) = (desk.fingerprint(), desk_viewer.fingerprint());
    let (_dir3, _desk_fleet, code, task) = waiting(desk, Some(("desk:47600", desk_viewer)), 1);
    add(&admin, &admin_fleet, &root, &code, Default::default())
        .await
        .unwrap();
    task.await.unwrap();
    let name = admin_fleet
        .load()
        .unwrap()
        .unwrap()
        .roster
        .member_with(&desk_fp)
        .unwrap()
        .name
        .clone();
    let tablet = Identity::generate().unwrap();
    let tablet_fp = tablet.fingerprint();
    let (_dir4, _tablet_fleet, code, task) = waiting(tablet, None, 1);
    let choices = Choices {
        name: Some(name.clone()),
        replace: true,
        ..Default::default()
    };
    let added = add(&admin, &admin_fleet, &root, &code, choices)
        .await
        .unwrap();
    assert!(added.admin && task.await.unwrap().1.is_some());
    let clash = added.replaced.unwrap();
    assert!(clash.host && clash.viewer);
    let roster = &added.fleet.roster;
    let member = roster.member(&name).unwrap();
    assert_eq!((member.host, member.viewer), (None, Some(tablet_fp)));
    assert!(member.address.is_none());
    assert!(!roster.trusts_host(&desk_fp) && roster.is_removed(&desk_fp));
    assert!(!roster.admits_viewer(&desk_viewer_fp) && roster.is_removed(&desk_viewer_fp));
}

/// A device the fleet removed is let through the handshake only to be told
/// so, with the signed roster that removes it, which it checks and takes; a
/// key the fleet never had gets no handshake and learns nothing of the
/// fleet; and a "you were removed" this device's root key did not sign
/// changes nothing here. What the removed device is given is the root
/// key's statement of its own removal, never the roster.
#[tokio::test]
async fn a_removed_device_is_told_with_proof_and_nobody_else_is() {
    use pace_network::{
        exchange,
        fleet::{FleetDir, Role, Standing},
    };
    use pace_protocol::control::Purpose;
    let host = Identity::generate().unwrap();
    let laptop = Identity::generate().unwrap();
    let stranger = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = {
        let admin = Identity::generate().unwrap();
        admin_fleet(&admin)
    };
    let mut roster = admin_fleet.load().unwrap().unwrap().roster;
    roster.version += 1;
    roster
        .enroll("desk", Role::Host, host.fingerprint(), None, 0)
        .unwrap();
    roster
        .enroll("laptop", Role::Viewer, laptop.fingerprint(), None, 0)
        .unwrap();
    let before = root.sign(&roster).unwrap();
    roster.version += 1;
    roster.remove("laptop").unwrap();
    let after = root.sign(&roster).unwrap();

    // The host holds the roster that removes the laptop; the laptop the
    // one before.
    let host_dir = tempfile::tempdir().unwrap();
    let host_fleet = FleetDir::new(host_dir.path());
    host_fleet.create(&root.public(), &after).unwrap();
    let laptop_dir = tempfile::tempdir().unwrap();
    let laptop_fleet = FleetDir::new(laptop_dir.path());
    laptop_fleet.create(&root.public(), &before).unwrap();

    // The host's handshake policy, as `pace-host run` has it.
    let policy_fleet = host_fleet.clone();
    let listener = Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &host,
        Arc::new(move |fp| {
            let f = policy_fleet.load().unwrap().unwrap();
            f.roster.admits_viewer(fp) || f.roster.is_removed(fp)
        }),
    )
    .unwrap();
    let addr = listener.local_addr();
    let (stranger_fp, served_fleet) = (stranger.fingerprint(), host_fleet.clone());
    let host_fp = host.fingerprint();
    let server = tokio::spawn(async move {
        // The stranger: refused in the handshake, before any message.
        match listener.accept().await.unwrap() {
            Err(NetError::KeyRefused(fp)) => assert_eq!(fp, stranger_fp),
            Err(other) => panic!("wrong error: {other}"),
            Ok(_) => panic!("a stranger got through the handshake"),
        }
        // The removed laptop: told, with proof.
        let session = listener.accept().await.unwrap().unwrap();
        assert!(
            served_fleet
                .load()
                .unwrap()
                .unwrap()
                .roster
                .is_removed(&session.peer)
        );
        exchange::refuse_removed(&session.conn, &served_fleet, host_fp, session.peer).await;
    });

    let stranger_dir = tempfile::tempdir().unwrap();
    let stranger_fleet = FleetDir::new(stranger_dir.path());
    let outcome = async {
        let session = connect(addr, &stranger, ServerTrust::FirstUse).await?;
        exchange::client(
            &session.conn,
            &stranger_fleet,
            stranger_fp,
            session.peer,
            Purpose::Sync,
            None,
        )
        .await
    }
    .await;
    assert!(
        matches!(
            outcome,
            Err(NetError::KeyRefused(_) | NetError::Lost(_) | NetError::Control(_))
        ),
        "{outcome:?}"
    );
    assert!(stranger_fleet.load().unwrap().is_none());

    let session = connect(addr, &laptop, ServerTrust::FirstUse).await.unwrap();
    let result = exchange::client(
        &session.conn,
        &laptop_fleet,
        laptop.fingerprint(),
        session.peer,
        Purpose::Sync,
        None,
    )
    .await;
    match result {
        Err(NetError::Removed { version, .. }) => assert_eq!(version, 3),
        other => panic!("expected the removal, got {other:?}"),
    }
    server.await.unwrap();
    // It took the root key's statement and nothing of the roster that
    // removed it (still version 2 here), and knows its own standing by
    // name.
    assert_eq!(laptop_fleet.load().unwrap().unwrap().roster.version, 2);
    match laptop_fleet.standing(&[laptop.fingerprint()]).unwrap() {
        Some(Standing::Removed(removal)) => {
            assert_eq!(removal.name.as_deref(), Some("laptop"));
            assert!(!removal.replaced && removal.learned.is_some());
        }
        other => panic!("not removed: {other:?}"),
    }

    // A host that says so with a roster another key signed: refused, and
    // nothing here changes.
    let forger = pace_network::fleet::RootKey::generate().unwrap();
    let mut forged = roster.clone();
    forged.version = 9;
    forged
        .enroll("laptop", Role::Viewer, host.fingerprint(), None, 0)
        .unwrap();
    let forged = forger.sign(&forged).unwrap();
    let liar = Identity::generate().unwrap();
    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &liar, Arc::new(|_| true)).unwrap();
    let addr = listener.local_addr();
    let server = tokio::spawn(async move {
        let session = listener.accept().await.unwrap().unwrap();
        let (mut send, mut recv) = session.conn.accept_bi().await.unwrap();
        let _ = pace_network::recv_control(&mut recv).await;
        pace_network::send_control(&mut send, &Control::Removed { signed: forged })
            .await
            .unwrap();
        let _ = send.finish();
        session.conn.closed().await;
    });
    let other_dir = tempfile::tempdir().unwrap();
    let other_fleet = FleetDir::new(other_dir.path());
    other_fleet.create(&root.public(), &before).unwrap();
    let session = connect(addr, &laptop, ServerTrust::FirstUse).await.unwrap();
    let result = exchange::client(
        &session.conn,
        &other_fleet,
        laptop.fingerprint(),
        session.peer,
        Purpose::Sync,
        None,
    )
    .await;
    session.conn.close(0u32.into(), b"");
    assert!(matches!(result, Err(NetError::Refused(_))), "{result:?}");
    assert_eq!(other_fleet.load().unwrap().unwrap().roster.version, 2);
    assert_eq!(
        other_fleet.standing(&[laptop.fingerprint()]).unwrap(),
        Some(Standing::Member("laptop".into()))
    );
    server.await.unwrap();
}

/// The two callers a host lets through that are no viewing device: a key
/// no roster lists, which gets the roster only by proving the fleet's
/// recovery code on this connection, and another host of the fleet, which
/// may compare rosters and hand over its audit entries, and nothing else.
#[tokio::test]
async fn a_stranger_needs_the_recovery_code_and_a_host_only_witnesses() {
    use pace_network::{
        exchange,
        fleet::{FleetDir, Role},
        recovery::RecoveryCode,
        witness,
    };
    use pace_protocol::control::Purpose;
    let (host, other_host, admin) = (
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
    );
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let code = RecoveryCode::from_secret([3; 18]);
    let key = code.key();
    let mut roster = admin_fleet.load().unwrap().unwrap().roster;
    roster.version += 1;
    for (name, identity) in [("desk", &host), ("server", &other_host)] {
        roster
            .enroll(name, Role::Host, identity.fingerprint(), None, 0)
            .unwrap();
    }
    roster.succession = vec![
        key.succeed(1, &root.public(), &key.public(), 0)
            .set_by(&root)
            .unwrap(),
    ];
    let signed = root.sign(&roster).unwrap();
    let host_dir = tempfile::tempdir().unwrap();
    let host_fleet = FleetDir::new(host_dir.path());
    host_fleet.create(&root.public(), &signed).unwrap();
    let hosts_folder = host_fleet.clone();
    let other_dir = tempfile::tempdir().unwrap();
    let other_fleet = FleetDir::new(other_dir.path());
    other_fleet.create(&root.public(), &signed).unwrap();
    let (host_fp, other_fp) = (host.fingerprint(), other_host.fingerprint());

    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &host, Arc::new(|_| true)).unwrap();
    let addr = listener.local_addr();
    let store = Arc::new(witness::Store::new(host_dir.path()));
    let kept = store.clone();
    let server = tokio::spawn(async move {
        for _ in 0..9 {
            let session = listener.accept().await.unwrap().unwrap();
            let (conn, peer) = (&session.conn, session.peer);
            if peer == other_fp {
                if let Ok(exchange::Next::Witness) =
                    exchange::host_for_host(conn, &host_fleet, host_fp, peer).await
                {
                    // The key it proved in the handshake: a witness keeps
                    // only lines signed by the host it keeps them for.
                    let signer = pace_network::peer_public(conn).unwrap();
                    assert_eq!(signer.fingerprint(), peer);
                    witness::serve(conn, &kept, &signer, || Ok(())).await;
                }
            } else {
                // Only the recovery code is heard.
                let _ = exchange::host_unlisted(conn, &host_fleet, host_fp, peer).await;
            }
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        }
    });

    // A stranger with no code, or the wrong one, is told nothing of the
    // fleet: the same words either way.
    let stranger = Identity::generate().unwrap();
    let ask = |key: pace_network::recovery::RecoveryKey| {
        let stranger = &stranger;
        async move {
            let session = connect(addr, stranger, ServerTrust::Pinned(host_fp))
                .await
                .unwrap();
            let own = stranger.fingerprint();
            let found = exchange::recover(&session.conn, &key, own, host_fp, None).await;
            session.conn.close(0u32.into(), b"");
            found
        }
    };
    let wrong = ask(RecoveryCode::from_secret([4; 18]).key()).await;
    let error = wrong.unwrap_err().to_string();
    assert!(
        error.contains("did not prove the fleet's recovery code"),
        "{error}"
    );
    assert!(!error.contains(&root.public().fleet_id()));
    // An ordinary sync from a key the roster does not list: refused.
    let session = connect(addr, &stranger, ServerTrust::Pinned(host_fp))
        .await
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let refused = exchange::client(
        &session.conn,
        &FleetDir::new(scratch.path()),
        stranger.fingerprint(),
        host_fp,
        Purpose::Sync,
        None,
    )
    .await;
    assert!(matches!(refused, Err(NetError::Refused(_))), "{refused:?}");
    session.conn.close(0u32.into(), b"");
    // Nor may a key the roster does not list (an agent's) take a viewing
    // session over.
    let session = connect(addr, &stranger, ServerTrust::Pinned(host_fp))
        .await
        .unwrap();
    let refused = exchange::client(
        &session.conn,
        &FleetDir::new(scratch.path()),
        stranger.fingerprint(),
        host_fp,
        Purpose::TakeOver,
        None,
    )
    .await;
    assert!(matches!(refused, Err(NetError::Refused(_))), "{refused:?}");
    session.conn.close(0u32.into(), b"");
    // With the code: the roster, checked against the code before it is
    // believed.
    let found = ask(code.key()).await.unwrap();
    assert_eq!(found.signed, signed);
    // The root key signs a roster apart from that one, without the code
    // and at a version far above it, as an admin device that had not
    // heard of the code would, or whoever holds a copy of the key and
    // not the code. The host holds both, and the newest is no longer the
    // one the code vouches for: the holder of the code is given that one
    // all the same, with the other beside it. Nothing the root key signs
    // comes between the code and the fleet.
    let mut apart = roster.clone();
    apart.succession.clear();
    apart.version += 100;
    apart.clock = [("apart".to_owned(), apart.version)].into();
    let apart = root.sign(&apart).unwrap();
    let both = hosts_folder.adopt(&apart).unwrap();
    assert_eq!(
        (&both.signed, &both.rivals),
        (&apart, &vec![signed.clone()])
    );
    let found = ask(code.key()).await.unwrap();
    assert_eq!(found.signed, signed);
    assert_eq!(found.rivals, vec![apart]);

    // Another host of the fleet: refused a view, taken as a witness's
    // source, and what it hands over is kept under its own key.
    let as_host = |purpose: Purpose| {
        let (other_host, other_fleet) = (&other_host, &other_fleet);
        async move {
            let session = connect(addr, other_host, ServerTrust::Pinned(host_fp))
                .await
                .unwrap();
            let done =
                exchange::client(&session.conn, other_fleet, other_fp, host_fp, purpose, None)
                    .await;
            (session, done)
        }
    };
    let (session, viewing) = as_host(Purpose::View).await;
    let why = viewing.unwrap_err().to_string();
    assert!(why.contains("a host's key"), "{why}");
    session.conn.close(0u32.into(), b"");
    // Nor may another host's key take a viewing session over.
    let (session, taking) = as_host(Purpose::TakeOver).await;
    let why = taking.unwrap_err().to_string();
    assert!(why.contains("a host's key"), "{why}");
    session.conn.close(0u32.into(), b"");
    let (session, witnessing) = as_host(Purpose::Witness).await;
    witnessing.unwrap();
    assert_eq!(
        witness::send(&session.conn, Vec::new()).await.unwrap().seq,
        0
    );
    let entry = witness::Entry {
        seq: 1,
        prev: witness::GENESIS.into(),
        summary: "uname -a".into(),
        ..Default::default()
    };
    let hash = witness::hash_of(&entry);
    let signed_line = |identity: &Identity, hash: &str| {
        serde_json::to_string(&witness::Line {
            entry: entry.clone(),
            hash: hash.to_owned(),
            signature: Some(witness::sign_line(identity, 1, hash).unwrap()),
        })
        .unwrap()
    };
    // A line the sending host did not sign is refused: one host cannot
    // write another host's record, whatever it hands over.
    let forged = signed_line(&host, &hash);
    let refused = witness::send(&session.conn, vec![forged]).await;
    assert!(matches!(refused, Err(NetError::Refused(_))), "{refused:?}");
    session.conn.close(0u32.into(), b"");
    // Its own line, signed with its own key: kept, and handed back as the
    // proof that the witness holds it.
    let (session, witnessing) = as_host(Purpose::Witness).await;
    witnessing.unwrap();
    let line = signed_line(&other_host, &hash);
    let holds = witness::send(&session.conn, vec![line.clone()])
        .await
        .unwrap();
    assert_eq!(holds.seq, 1);
    assert_eq!(holds.line.as_deref(), Some(line.as_str()));
    assert_eq!(holds.proved(&other_host.public()), Some(1));
    session.conn.close(0u32.into(), b"");
    server.await.unwrap();
    let held = store.read(&other_fp, None, 10).unwrap();
    assert_eq!(held.entries[0].summary, "uname -a");
}

/// A clipboard offer is a few bytes, and what it starts is bounded: one
/// fetch at a time for a session, a time limit on it, an answer held to
/// what was offered, and memory that grows with what has arrived. The
/// peer here does what a computer being viewed (or a viewer, to a host)
/// could do: offers a hundred times, answers each fetch with a size and a
/// kilobyte, and then says nothing.
#[tokio::test]
async fn a_peer_that_offers_and_stalls_holds_one_fetch_for_a_bounded_time() {
    use pace_network::share::{self, Fetching};
    use pace_protocol::share::{ClipItem, ClipKind, MAX_CLIPBOARD, Share};
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::{Duration, Instant},
    };

    let host = Identity::generate().unwrap();
    let viewer = Identity::generate().unwrap();
    let listener = listener(&host, &[viewer.fingerprint()]);
    let addr = listener.local_addr();
    // How the peer answers a fetch, by the serial asked for.
    #[derive(Clone, Copy)]
    enum Answer {
        /// A size and a kilobyte of it, then nothing.
        Stall(u64),
        /// The same kind twice.
        Twice,
        /// More than the offer said there was.
        TooMuch,
    }
    let how = |serial: u64| match serial {
        1..=100 => Answer::Stall(MAX_CLIPBOARD),
        101 => Answer::Stall(2048),
        102 => Answer::Twice,
        _ => Answer::TooMuch,
    };
    let (asked, let_go) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let peer = {
        let (asked, let_go) = (asked.clone(), let_go.clone());
        tokio::spawn(async move {
            let session = listener.accept().await.unwrap().unwrap();
            while let Ok((mut send, mut recv)) = session.conn.accept_bi().await {
                let (asked, let_go) = (asked.clone(), let_go.clone());
                tokio::spawn(async move {
                    let Ok(Some(Share::ClipboardFetch { serial, .. })) =
                        share::recv(&mut recv).await
                    else {
                        return;
                    };
                    asked.fetch_add(1, Ordering::SeqCst);
                    let data = |kind, size| Share::ClipboardData { kind, size };
                    match how(serial) {
                        Answer::Stall(size) => {
                            let _ = share::send(&mut send, &data(ClipKind::Png, size)).await;
                            let _ = send.write_all(&[7u8; 1024]).await;
                            // Held open until the other side lets go.
                            let _ = send.stopped().await;
                            let_go.fetch_add(1, Ordering::SeqCst);
                        }
                        Answer::Twice => {
                            for _ in 0..2 {
                                let _ = share::send(&mut send, &data(ClipKind::Text, 3)).await;
                                let _ = send.write_all(b"abc").await;
                            }
                            let _ = send.finish();
                        }
                        Answer::TooMuch => {
                            let _ = share::send(&mut send, &data(ClipKind::Text, 4)).await;
                            let _ = send.write_all(b"abcd").await;
                            let _ = send.finish();
                        }
                    }
                });
            }
        })
    };
    let session = connect(addr, &viewer, ServerTrust::Pinned(host.fingerprint()))
        .await
        .unwrap();
    let conn = &session.conn;
    let png = |size| {
        vec![ClipItem {
            kind: ClipKind::Png,
            size,
        }]
    };
    let waited = |count: &Arc<AtomicUsize>, want: usize| {
        let count = count.clone();
        async move {
            for _ in 0..500 {
                if count.load(Ordering::SeqCst) >= want {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }
    };

    // A hundred offers, each of the largest content there can be: each
    // fetch is started, and ended by the offer after it.
    let mut fetching = Fetching::within(Duration::from_millis(500));
    for serial in 1..=100 {
        fetching.take(conn, serial, png(MAX_CLIPBOARD), |_| {
            panic!("content that never arrived was taken")
        });
        assert!(
            waited(&asked, serial as usize).await,
            "fetch {serial} never started"
        );
    }
    assert!(waited(&let_go, 99).await, "an older fetch was still held");
    assert_eq!(let_go.load(Ordering::SeqCst), 99);
    // The last of them is ended by the next offer, and that one, which
    // also stalls, by its time limit: half a second here, ten seconds and
    // the content's time at one megabit a second in a session.
    let started = Instant::now();
    fetching.take(conn, 101, png(2048), |_| {
        panic!("content that never arrived was taken")
    });
    assert!(
        waited(&let_go, 101).await,
        "the fetch outlived its time limit"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(share::fetch_time(&png(2048)), Duration::from_secs(10));
    assert_eq!(
        share::fetch_time(&png(MAX_CLIPBOARD)),
        Duration::from_secs(10 + 256)
    );

    // Memory grows with what has arrived: of 32 MiB announced, a kilobyte
    // came, and a kilobyte is what is held.
    let (mut send, mut answer) = share::open(conn).await.unwrap();
    let fetch = Share::ClipboardFetch {
        serial: 1,
        kinds: vec![ClipKind::Png],
    };
    share::send(&mut send, &fetch).await.unwrap();
    let Some(Share::ClipboardData { size, .. }) = share::recv(&mut answer).await.unwrap() else {
        panic!("no answer to a fetch");
    };
    assert_eq!(size, MAX_CLIPBOARD);
    let mut held = Vec::new();
    let reading = share::recv_bytes_into(&mut answer, size, &mut held);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), reading)
            .await
            .is_err()
    );
    assert_eq!(held.len(), 1024);
    assert!(
        held.capacity() < 64 << 10,
        "{} bytes of room",
        held.capacity()
    );
    drop((send, answer));

    // The answer is held to the offer: a kind once, and no more of it
    // than was offered.
    let text = vec![ClipItem {
        kind: ClipKind::Text,
        size: 3,
    }];
    let twice = share::fetch(conn, 102, &text)
        .await
        .unwrap_err()
        .to_string();
    assert!(twice.contains("twice"), "{twice}");
    let more = share::fetch(conn, 103, &text)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        more.contains("more clipboard content than it offered"),
        "{more}"
    );
    // An offer that names a kind twice asks for it once.
    let doubled = [text[0], text[0], text[0]];
    assert_eq!(share::fetch_time(&doubled), share::fetch_time(&text));

    session.conn.close(0u32.into(), b"");
    peer.abort();
}

/// A device that keeps its connection open reads a host's audit log only
/// for as long as the roster lists them both: each read is decided
/// against the roster as it is then, not as it was when the connection
/// was let in.
#[tokio::test]
async fn an_open_audit_read_ends_when_either_end_is_removed() {
    use pace_network::{
        audit,
        fleet::{FleetDir, Role},
    };
    let host = Identity::generate().unwrap();
    let laptop = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&laptop);
    let mut roster = admin_fleet.load().unwrap().unwrap().roster;
    roster.version += 1;
    roster
        .enroll("desk", Role::Host, host.fingerprint(), None, 0)
        .unwrap();
    let both = root.sign(&roster).unwrap();
    // Two ways for the same connection to stop being one the roster
    // allows: the host taken out, and the reader.
    let mut without = roster.clone();
    without.version += 1;
    without.remove("desk").unwrap();
    let host_removed = root.sign(&without).unwrap();
    let mut without = roster.clone();
    without.version += 1;
    without.remove("admin").unwrap();
    let reader_removed = root.sign(&without).unwrap();

    for (next, told) in [
        (host_removed, "the computer was removed"),
        (reader_removed, "this device was removed"),
    ] {
        let host_dir = tempfile::tempdir().unwrap();
        let host_fleet = FleetDir::new(host_dir.path());
        host_fleet.create(&root.public(), &both).unwrap();
        let listener = listener(&host, &[laptop.fingerprint()]);
        let addr = listener.local_addr();
        let (host_fp, served) = (host.fingerprint(), host_fleet.clone());
        let server = tokio::spawn(async move {
            let session = listener.accept().await.unwrap().unwrap();
            let mut answered = 0;
            while let Ok(Some(request)) = audit::receive(&session.conn, &served, host_fp).await {
                let nothing = audit::Entries {
                    entries: Vec::new(),
                    total: 0,
                    intact: true,
                    problems: Vec::new(),
                    signer: None,
                    earlier: Vec::new(),
                };
                request.reply(nothing).await.unwrap();
                answered += 1;
            }
            session.conn.close(0u32.into(), b"");
            answered
        });
        let session = connect(addr, &laptop, ServerTrust::Pinned(host.fingerprint()))
            .await
            .unwrap();
        let read = || audit::read(&session.conn, &root, host.fingerprint(), None, 10, None);
        assert!(read().await.is_ok());
        // The roster changes while the connection stays open.
        host_fleet.adopt(&next).unwrap();
        let refused = match read().await {
            Ok(_) => panic!("a read was answered after the roster forbade it"),
            Err(e) => e.to_string(),
        };
        assert!(refused.contains(told), "{refused}");
        assert_eq!(server.await.unwrap(), 1);
    }
}

/// A device the fleet removed can still take the fleet back with the
/// recovery code, and one without the code gets what a removed device
/// gets. The first thing a thief with a stolen root key does is remove
/// the owner's devices, and the code is the owner's way back from one of
/// them; a host turned a removed key away before it read what the key
/// had come for.
#[tokio::test]
async fn a_removed_device_recovers_with_the_code_and_only_with_it() {
    use pace_network::{
        exchange,
        fleet::{FleetDir, Role},
        recovery::RecoveryCode,
    };
    let (host, tablet, admin) = (
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
    );
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let code = RecoveryCode::from_secret([3; 18]);
    let key = code.key();
    let mut roster = admin_fleet.load().unwrap().unwrap().roster;
    roster.version += 1;
    roster
        .enroll("desk", Role::Host, host.fingerprint(), None, 0)
        .unwrap();
    roster
        .enroll("tablet", Role::Viewer, tablet.fingerprint(), None, 0)
        .unwrap();
    roster.succession = vec![
        key.succeed(1, &root.public(), &key.public(), 0)
            .set_by(&root)
            .unwrap(),
    ];
    // The root key removes the tablet, as whoever stole it would.
    roster.version += 1;
    roster.remove("tablet").unwrap();
    let signed = root.sign(&roster).unwrap();
    let host_dir = tempfile::tempdir().unwrap();
    let host_fleet = FleetDir::new(host_dir.path());
    host_fleet.create(&root.public(), &signed).unwrap();
    let (host_fp, tablet_fp) = (host.fingerprint(), tablet.fingerprint());

    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &host, Arc::new(|_| true)).unwrap();
    let addr = listener.local_addr();
    let served = host_fleet.clone();
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let session = listener.accept().await.unwrap().unwrap();
            // As the host does for a key its roster removed.
            assert!(
                served
                    .load()
                    .unwrap()
                    .unwrap()
                    .roster
                    .is_removed(&session.peer)
            );
            exchange::refuse_removed(&session.conn, &served, host_fp, session.peer).await;
        }
    });
    let ask = |key: Option<pace_network::recovery::RecoveryKey>| {
        let tablet = &tablet;
        async move {
            let session = connect(addr, tablet, ServerTrust::Pinned(host_fp))
                .await
                .unwrap();
            let found = match key {
                Some(key) => exchange::recover(&session.conn, &key, tablet_fp, host_fp, None)
                    .await
                    .map(|found| found.signed),
                // Any other purpose: an ordinary sync.
                None => {
                    let scratch = tempfile::tempdir().unwrap();
                    exchange::client(
                        &session.conn,
                        &FleetDir::new(scratch.path()),
                        tablet_fp,
                        host_fp,
                        pace_protocol::control::Purpose::Sync,
                        None,
                    )
                    .await
                    .map(|_| String::new())
                }
            };
            session.conn.close(0u32.into(), b"");
            found
        }
    };
    // With the code: the roster, which says the tablet was removed.
    let found = ask(Some(code.key())).await.unwrap();
    let held = root.public().verify(&found).unwrap();
    assert!(held.is_removed(&tablet_fp));
    // With another code: told it was removed, as for any other purpose,
    // and given nothing of the fleet.
    let wrong = ask(Some(RecoveryCode::from_secret([4; 18]).key())).await;
    let wrong = wrong.unwrap_err().to_string();
    assert!(wrong.contains("was removed from the fleet"), "{wrong}");
    // With no code at all: the same.
    let plain = ask(None).await.unwrap_err().to_string();
    assert!(plain.contains("removed"), "{plain}");
    server.await.unwrap();
}

/// A host that learns in a fleet exchange that the fleet removed it
/// serves nothing more on that connection: the exchange that delivers
/// the removal must not go on and return a viewing session.
#[tokio::test]
async fn a_host_that_learns_it_was_removed_serves_nothing_on_that_connection() {
    use pace_network::{
        exchange::{self, Next},
        fleet::{FleetDir, Role},
    };
    use pace_protocol::control::Purpose;
    let host = Identity::generate().unwrap();
    let laptop = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&laptop);
    let mut roster = admin_fleet.load().unwrap().unwrap().roster;
    roster.version += 1;
    roster
        .enroll("desk", Role::Host, host.fingerprint(), None, 0)
        .unwrap();
    let with_desk = root.sign(&roster).unwrap();
    roster.version += 1;
    roster.remove("desk").unwrap();
    let without_desk = root.sign(&roster).unwrap();

    // The host holds the roster that lists it; the laptop, which that
    // roster admits, brings the one that takes the host out.
    let host_dir = tempfile::tempdir().unwrap();
    let host_fleet = FleetDir::new(host_dir.path());
    host_fleet.create(&root.public(), &with_desk).unwrap();
    admin_fleet.adopt(&with_desk).unwrap();
    admin_fleet.adopt(&without_desk).unwrap();

    let listener = listener(&host, &[laptop.fingerprint()]);
    let addr = listener.local_addr();
    let (host_fp, served) = (host.fingerprint(), host_fleet.clone());
    let server = tokio::spawn(async move {
        let mut outcomes = Vec::new();
        for _ in 0..3 {
            let session = listener.accept().await.unwrap().unwrap();
            let next = exchange::host(
                &session.conn,
                &served,
                host_fp,
                session.peer,
                pace_protocol::control::HostServices {
                    ssh: None,
                    version: "0.1.0".into(),
                    viewers: Vec::new(),
                    guests: Vec::new(),
                    asking: Vec::new(),
                },
                None,
            )
            .await;
            outcomes.push(next);
            session.conn.close(0u32.into(), b"");
        }
        outcomes
    });

    // To view: the host takes the roster, finds itself removed, and the
    // connection goes no further. Taking a screen over, asked once it
    // knows, is refused the same way.
    for purpose in [Purpose::View, Purpose::TakeOver, Purpose::Sync] {
        let session = connect(addr, &laptop, ServerTrust::Pinned(host.fingerprint()))
            .await
            .unwrap();
        let _ = exchange::client(
            &session.conn,
            &admin_fleet,
            laptop.fingerprint(),
            session.peer,
            purpose,
            None,
        )
        .await;
        session.conn.closed().await;
    }
    let outcomes = server.await.unwrap();
    for outcome in &outcomes[..2] {
        match outcome {
            Err(NetError::Refused(why)) => assert!(why.contains("was removed"), "{why}"),
            other => panic!("a removed host went on to serve: {other:?}"),
        }
    }
    // Comparing rosters asks for nothing more, and is answered.
    assert!(matches!(outcomes[2], Ok(Next::Close)), "{:?}", outcomes[2]);
    let held = host_fleet.load().unwrap().unwrap();
    assert!(exchange::removed_here(&held, &host.fingerprint()).is_some());
}

/// A caller that sends one packet and never answers holds up nobody.
///
/// A QUIC handshake awaited where the host waits for its next session,
/// which is the same `select!` that serves its settings, its stop request
/// and everything else, would let one Initial from a caller that then
/// goes quiet hold the whole listener until QUIC gives up on it, about
/// three quarters of a minute, and one packet every so often keep a host
/// unreachable. Reaching the port would be the whole of what it takes.
///
/// The stalled Initial here is a real one, taken from a client's first
/// packet and sent again from a socket that answers nothing.
#[tokio::test]
async fn a_stalled_handshake_holds_up_nobody() {
    use tokio::net::UdpSocket;
    let host = Identity::generate().unwrap();
    let viewer = Identity::generate().unwrap();
    let listener = listener(&host, &[viewer.fingerprint()]);
    let addr = listener.local_addr();
    let (host_fp, viewer_fp) = (host.fingerprint(), viewer.fingerprint());

    // One client's first packet, caught at a socket that is not a host.
    let decoy = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let decoy_addr = decoy.local_addr().unwrap();
    let catching = tokio::spawn(async move {
        let mut initial = vec![0u8; 2048];
        let (read, _) = decoy.recv_from(&mut initial).await.unwrap();
        initial.truncate(read);
        initial
    });
    let elsewhere = Identity::generate().unwrap();
    let dropped = tokio::spawn(async move {
        let _ = connect(decoy_addr, &elsewhere, ServerTrust::FirstUse).await;
    });
    let initial = tokio::time::timeout(std::time::Duration::from_secs(5), catching)
        .await
        .expect("a client sends its first packet")
        .unwrap();
    dropped.abort();

    // Sent again from a socket that will never answer the host.
    let stalled = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    stalled.send_to(&initial, addr).await.unwrap();

    // The host serves the next caller while that one hangs.
    let caller = tokio::spawn(async move {
        connect(addr, &viewer, ServerTrust::Pinned(host_fp))
            .await
            .map(|session| session.peer)
    });
    let accepted = tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept())
        .await
        .expect("the stalled handshake did not hold up the listener")
        .expect("the listener is open")
        .expect("the handshake succeeded");
    assert_eq!(accepted.peer, viewer_fp);
    assert_eq!(caller.await.unwrap().unwrap(), host_fp);
    // And the host is still listening, with the stalled one dropped or
    // on its way out.
    assert!(!stalled.local_addr().unwrap().ip().is_unspecified());
}

/// The root key handed to a viewing device already in the fleet reaches
/// the very key it was offered to, from a key the roster names as an
/// admin device's, and no other: not another member that calls, not a
/// device taking it from a member that is no admin device.
#[tokio::test]
async fn a_handed_over_root_key_reaches_only_the_key_it_was_offered_to() {
    use pace_network::{
        fleet::{FleetDir, Role, RootKey, Roster},
        handover::{self, Offered},
    };
    let (admin, phone, tablet) = (
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
    );
    let root = RootKey::generate().unwrap();
    let mut roster = Roster::new();
    roster.version = 1;
    for (name, key) in [("laptop", &admin), ("phone", &phone), ("tablet", &tablet)] {
        roster
            .enroll(name, Role::Viewer, key.fingerprint(), None, 0)
            .unwrap();
    }
    roster.members[0].admin = true;
    let signed = root.sign(&roster).unwrap();
    // Each device's own copy of the fleet.
    let folder = |signed: &str| {
        let dir = tempfile::tempdir().unwrap();
        let fleet = FleetDir::new(dir.path());
        fleet.create(&root.public(), signed).unwrap();
        (dir, fleet)
    };
    let (_a, admin_dir) = folder(&signed);
    let (_p, phone_dir) = folder(&signed);
    let (_t, tablet_dir) = folder(&signed);

    // The laptop offers the key to the phone, and hears two callers.
    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &admin, Arc::new(|_| true)).unwrap();
    let addr = listener.local_addr();
    let (dir, key, offered) = (
        admin_dir.clone(),
        root.pkcs8().to_vec(),
        phone.fingerprint(),
    );
    let serving = tokio::spawn(async move {
        let root = RootKey::from_pkcs8(&key).unwrap();
        let mut out = Vec::new();
        for _ in 0..2 {
            let session = listener.accept().await.unwrap().unwrap();
            let fared = handover::offer(&session.conn, &dir, &root, offered, offered, session.peer)
                .await
                .unwrap();
            session.conn.closed().await;
            out.push(fared);
        }
        out
    });
    async fn call(addr: SocketAddr, me: &Identity, dir: &FleetDir) -> Result<RootKey, NetError> {
        let session = connect(addr, me, ServerTrust::FirstUse).await.unwrap();
        let taken = handover::take(&session.conn, dir, me.fingerprint(), session.peer).await;
        session.conn.close(0u32.into(), b"");
        taken
    }
    // The tablet is in the fleet too, but the key is not offered to it.
    let error = call(addr, &tablet, &tablet_dir)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("offered to another device"), "{error}");
    assert!(tablet_dir.root_key("test").unwrap().is_none());
    // The phone takes it, with the roster that makes it an admin device.
    let Ok(key) = call(addr, &phone, &phone_dir).await else {
        panic!("the phone did not take the key");
    };
    assert!(key.public() == root.public());
    let fared = serving.await.unwrap();
    assert!(matches!(fared[0], Offered::Refused(_)), "{:?}", fared[0]);
    assert!(matches!(fared[1], Offered::Taken(_)), "{:?}", fared[1]);
    let held = phone_dir.load().unwrap().unwrap();
    assert!(held.roster.member("phone").unwrap().admin);
    assert!(
        !admin_dir
            .load()
            .unwrap()
            .unwrap()
            .roster
            .member("tablet")
            .unwrap()
            .admin
    );

    // A device takes the key only from an admin device: here the tablet,
    // which is none, answers with the key all the same.
    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &tablet, Arc::new(|_| true)).unwrap();
    let addr = listener.local_addr();
    let (_x, rogue_dir) = folder(&signed);
    let (_q, fresh) = folder(&signed);
    let root = RootKey::from_pkcs8(root.pkcs8()).unwrap();
    let rogue = tokio::spawn(async move {
        let session = listener.accept().await.unwrap().unwrap();
        // Whatever it would say, the caller refuses before its hello.
        let _ = handover::offer(
            &session.conn,
            &rogue_dir,
            &root,
            phone.fingerprint(),
            phone.fingerprint(),
            session.peer,
        )
        .await;
    });
    let session = connect(addr, &admin, ServerTrust::FirstUse).await.unwrap();
    let error = handover::take(&session.conn, &fresh, admin.fingerprint(), session.peer)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("not an admin device"), "{error}");
    session.conn.close(0u32.into(), b"");
    rogue.abort();
}

/// A guest at a computer's guest port, over real connections: the device
/// holding the link is let in when a person says so and comes back
/// without asking; a wrong link, a second device, and a device after the
/// invite ended are each told why; and the guest's proof binds the
/// computer too.
#[tokio::test]
async fn a_guest_is_let_in_by_its_invite_and_by_nothing_else() {
    use pace_network::guest::{self, Invites, NotProven, Refusal};
    use pace_protocol::guest::GuestLink;
    use std::sync::atomic::{AtomicU64, Ordering};

    let host = Identity::generate().unwrap();
    let (sam, other) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    // The guest port lets any key finish the handshake.
    let door = Listener::bind(
        "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        &host,
        Arc::new(|_| true),
    )
    .unwrap();
    let addr = door.local_addr();
    let invites = Arc::new(Invites::default());
    let clock = Arc::new(AtomicU64::new(1_795_000_000));
    let made = invites
        .make(
            clock.load(Ordering::Relaxed),
            true,
            pace_protocol::control::GuestScreens::All,
            vec![addr],
            host.fingerprint(),
        )
        .unwrap();
    let link = GuestLink::parse(&made.link).unwrap();
    let host_fp = host.fingerprint();

    // The host: every caller's proofs, then the decision, then the word.
    let (serving, time) = (invites.clone(), clock.clone());
    let server = tokio::spawn(async move {
        while let Some(Ok(session)) = door.accept().await {
            let (invites, time) = (serving.clone(), time.clone());
            tokio::spawn(async move {
                let now = || time.load(Ordering::Relaxed);
                let conn = Conn::from(session.conn.clone());
                let calling = guest::Calling::App {
                    own: host_fp,
                    peer: session.peer,
                };
                let proved = guest::host_proofs(&conn, &invites, calling, now()).await;
                let mut proven = match proved {
                    Ok((proven, peer)) => {
                        assert_eq!(peer, session.peer);
                        proven
                    }
                    Err(NotProven::Other(e)) => panic!("{e}"),
                    Err(_) => {
                        session.conn.closed().await;
                        return;
                    }
                };
                let decided =
                    guest::host_decide(&conn, &invites, &mut proven, session.peer, "x", now).await;
                match decided {
                    Ok(admitted) => guest::host_welcome(&mut proven, "studio", &admitted)
                        .await
                        .unwrap(),
                    Err(refusal) => guest::host_refuse(&mut proven, refusal).await,
                }
                session.conn.closed().await;
            });
        }
    });

    let knock = |who: Identity, link: GuestLink, name: &'static str| async move {
        let session = connect(addr, &who, ServerTrust::FirstUse).await.unwrap();
        let mut waited = false;
        let welcome = guest::knock(
            &session.conn,
            &link,
            who.fingerprint(),
            session.peer,
            name,
            || waited = true,
        )
        .await;
        session.conn.close(0u32.into(), b"done");
        (welcome, waited)
    };
    let refused = |outcome: Result<guest::Welcome, NetError>| match outcome {
        Err(NetError::Refused(reason)) => reason,
        other => panic!("not refused: {other:?}"),
    };

    // A link with one wrong bit of secret: refused, and nobody is asked.
    let mut bent = link.clone();
    bent.secret[0] ^= 1;
    let (outcome, waited) = knock(other.clone(), bent, "Sam").await;
    assert_eq!(refused(outcome), Refusal::Wrong.words());
    assert!(!waited);
    assert!(
        invites.list(clock.load(Ordering::Relaxed))[0]
            .asking
            .is_empty()
    );

    // Sam asks, a person lets Sam in.
    let answering = invites.clone();
    let time = clock.clone();
    let person = tokio::spawn(async move {
        let mut changed = answering.watch();
        loop {
            let now = time.load(Ordering::Relaxed);
            if let Some(asker) = answering.list(now)[0].asking.first() {
                assert_eq!(asker.name, "Sam (iPhone)");
                answering.answer(link.invite, asker.id, true, now).unwrap();
                return;
            }
            changed.changed().await.unwrap();
        }
    });
    let link = GuestLink::parse(&made.link).unwrap();
    let (outcome, waited) = knock(sam.clone(), link.clone(), "Sam (iPhone)").await;
    person.await.unwrap();
    let welcome = outcome.unwrap();
    assert!(waited, "a person was asked");
    assert_eq!(welcome.name, "studio");
    assert_eq!(welcome.seat, guest::FIRST_SEAT);

    // Sam's device comes back: no asking. Another device with the same
    // link is refused.
    let (outcome, waited) = knock(sam.clone(), link.clone(), "Sam (iPhone)").await;
    assert!(outcome.is_ok() && !waited);
    let (outcome, _) = knock(other.clone(), link.clone(), "Sam (iPhone)").await;
    assert_eq!(refused(outcome), Refusal::OtherDevice.words());

    // The invite ends: its own device is refused like anyone.
    clock.store(link.ends, Ordering::Relaxed);
    let (outcome, _) = knock(sam.clone(), link.clone(), "Sam (iPhone)").await;
    assert_eq!(refused(outcome), Refusal::Over.words());

    // A guest whose "computer" does not hold the invite learns so: the
    // answering side cannot prove the secret back.
    let fake = Identity::generate().unwrap();
    let fake_door = Listener::bind(
        "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        &fake,
        Arc::new(|_| true),
    )
    .unwrap();
    let fake_addr = fake_door.local_addr();
    let fake_fp = fake.fingerprint();
    let impostor = tokio::spawn(async move {
        let session = fake_door.accept().await.unwrap().unwrap();
        // It knows the invite's number, and guesses at the secret.
        let guessed = Invites::default();
        guessed
            .make_as(
                0,
                false,
                pace_protocol::control::GuestScreens::All,
                vec![fake_addr],
                link.invite,
                [9; 10],
                fake_fp,
            )
            .unwrap();
        let calling = guest::Calling::App {
            own: fake_fp,
            peer: session.peer,
        };
        let conn = Conn::from(session.conn.clone());
        let _ = guest::host_proofs(&conn, &guessed, calling, 1).await;
        session.conn.closed().await;
    });
    let session = connect(fake_addr, &sam, ServerTrust::FirstUse)
        .await
        .unwrap();
    let link = GuestLink::parse(&made.link).unwrap();
    let outcome = guest::knock(
        &session.conn,
        &link,
        sam.fingerprint(),
        session.peer,
        "Sam",
        || {},
    )
    .await;
    // The impostor judged the guest's proof wrong, and the guest was
    // handed no proof it could take.
    assert!(outcome.is_err(), "{outcome:?}");
    session.conn.close(0u32.into(), b"done");
    impostor.await.unwrap();
    server.abort();
}

/// An admin device's door gives its roster to a key the roster admits, and
/// to nobody else: not a stranger, and not a key since removed. What it
/// gives is taken only as any roster is, so a door run by whoever holds
/// the address cannot make a device believe a roster the root key did not
/// sign.
#[tokio::test]
async fn an_admin_devices_door_answers_only_the_fleets_own_devices() {
    use pace_network::{
        door,
        fleet::{FleetDir, Role, RootKey},
    };
    let admin = Identity::generate().unwrap();
    let (_admin_dir, admin_fleet, root) = admin_fleet(&admin);
    let (phone, stranger, removed) = (
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
        Identity::generate().unwrap(),
    );
    let held = admin_fleet.load().unwrap().unwrap();
    let mut next = held.roster.clone();
    next.enroll("phone", Role::Viewer, phone.fingerprint(), None, 0)
        .unwrap();
    next.enroll("old", Role::Viewer, removed.fingerprint(), None, 0)
        .unwrap();
    next.advance(&held.roster, &admin.fingerprint());
    let first = root.sign(&next).unwrap();
    admin_fleet.adopt(&first).unwrap();

    // The device was added at that roster; the admin device goes on.
    let phone_dir = tempfile::tempdir().unwrap();
    let phone_fleet = FleetDir::new(phone_dir.path());
    phone_fleet.create(&root.public(), &first).unwrap();
    let old_dir = tempfile::tempdir().unwrap();
    let old_fleet = FleetDir::new(old_dir.path());
    old_fleet.create(&root.public(), &first).unwrap();
    let held = admin_fleet.load().unwrap().unwrap();
    let mut later = held.roster.clone();
    later.remove("old");
    later
        .enroll(
            "desk",
            Role::Host,
            Identity::generate().unwrap().fingerprint(),
            None,
            0,
        )
        .unwrap();
    later.advance(&held.roster, &admin.fingerprint());
    admin_fleet.adopt(&root.sign(&later).unwrap()).unwrap();

    let listener =
        Listener::bind("127.0.0.1:0".parse().unwrap(), &admin, Arc::new(|_| true)).unwrap();
    let at = listener.local_addr();
    let serving = admin_fleet.clone();
    let server = tokio::spawn(async move { door::serve(&listener, &serving).await });

    assert_eq!(door::fetch(at, &phone, &phone_fleet).await.unwrap(), 1);
    let now = phone_fleet.load().unwrap().unwrap();
    assert!(now.roster.member("desk").is_some());
    assert!(now.roster.is_removed(&removed.fingerprint()));
    // Asked again, it has nothing new.
    assert_eq!(door::fetch(at, &phone, &phone_fleet).await.unwrap(), 0);

    // A key the roster removed learns nothing of the fleet since.
    assert!(matches!(
        door::fetch(at, &removed, &old_fleet).await,
        Err(NetError::Refused(_))
    ));
    assert!(
        old_fleet
            .load()
            .unwrap()
            .unwrap()
            .roster
            .member("desk")
            .is_none()
    );

    // A stranger holding a roster of its own gets nothing either.
    let other_dir = tempfile::tempdir().unwrap();
    let other = FleetDir::new(other_dir.path());
    let other_root = RootKey::generate().unwrap();
    let mut theirs = pace_network::fleet::Roster::new();
    theirs.version = 1;
    theirs
        .enroll("s", Role::Viewer, stranger.fingerprint(), None, 0)
        .unwrap();
    other
        .create(&other_root.public(), &other_root.sign(&theirs).unwrap())
        .unwrap();
    assert!(matches!(
        door::fetch(at, &stranger, &other).await,
        Err(NetError::Refused(_))
    ));
    server.abort();

    // And a door held by someone else, serving a roster the root key did
    // not sign, changes nothing on the device that asks.
    let impostor_dir = tempfile::tempdir().unwrap();
    let impostor = FleetDir::new(impostor_dir.path());
    let forger = RootKey::generate().unwrap();
    let mut forged = now.roster.clone();
    forged.version = 99;
    forged.clock.clear();
    forged.rekeyed.clear();
    forged
        .enroll("thief", Role::Host, stranger.fingerprint(), None, 0)
        .unwrap();
    impostor
        .create(&forger.public(), &forger.sign(&forged).unwrap())
        .unwrap();
    let listener = Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &stranger,
        Arc::new(|_| true),
    )
    .unwrap();
    let at = listener.local_addr();
    let server = tokio::spawn(async move { door::serve(&listener, &impostor).await });
    assert_eq!(door::fetch(at, &phone, &phone_fleet).await.unwrap(), 0);
    let after = phone_fleet.load().unwrap().unwrap();
    assert!(after.roster.member("thief").is_none());
    assert_eq!(after.roster.version, now.roster.version);
    server.abort();
}
