//! A guest's browser at the guest port, over real QUIC on loopback, played
//! by a client of this test's own that speaks the browser's protocols: the
//! ALPN choice, who is answered with HTTP/3 and who is not, the page a
//! session may come from, and the browser's proof of an invite
//! (docs/protocol.md, section 10.10, "A guest in a browser").

use pace_network::{
    Fingerprint, Identity, Listener, ServerTrust, connect,
    guest::{self, Calling, Invites, NotProven},
    recv_control,
    web::{Admission, Door, h3},
};
use pace_protocol::control::{Control, GuestScreens};
use quinn::crypto::rustls::QuicClientConfig;
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const PAGE: &str = pace_protocol::guest::web::ORIGIN;
const NOW: u64 = 1_795_000_000;

/// Takes whatever certificate the computer shows and keeps its hash, as a
/// browser does with `serverCertificateHashes` before it compares.
#[derive(Debug, Default)]
struct Pinned(Mutex<Option<[u8; 32]>>);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.0.lock().unwrap() = Some(Sha256::digest(cert).into());
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

/// A browser's QUIC connection to `addr`, offering HTTP/3. The certificate
/// it was shown, by its hash.
async fn browser_connects(addr: SocketAddr) -> Option<(quinn::Connection, [u8; 32])> {
    let pinned = Arc::new(Pinned::default());
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .dangerous()
    .with_custom_certificate_verifier(pinned.clone())
    .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let config = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).unwrap()));
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    endpoint.set_default_client_config(config);
    let conn = tokio::time::timeout(
        Duration::from_secs(3),
        endpoint.connect(addr, "127.0.0.1").unwrap(),
    )
    .await
    .ok()?
    .ok()?;
    let shown = pinned.0.lock().unwrap().expect("a certificate was shown");
    Some((conn, shown))
}

/// A literal field, as a browser may write one (RFC 9204, section 4.5.6).
fn field(out: &mut Vec<u8>, name: &str, value: &str) {
    match name.len() {
        n @ 0..=6 => out.push(0x20 | n as u8),
        n => out.extend_from_slice(&[0x27, n as u8 - 7]),
    }
    out.extend_from_slice(name.as_bytes());
    out.push(value.len() as u8);
    out.extend_from_slice(value.as_bytes());
}

/// Asks for a session as a page at `origin` does: the status answered.
async fn ask_for_session(conn: &quinn::Connection, origin: &str) -> u16 {
    let mut control = conn.open_uni().await.unwrap();
    control.write_all(&h3::settings()).await.unwrap();
    // Kept open, as HTTP/3 has it, for as long as the connection.
    std::mem::forget(control);
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let mut body = vec![0, 0];
    for (name, value) in [
        (":method", "CONNECT"),
        (":scheme", "https"),
        (":authority", "127.0.0.1"),
        (":path", pace_protocol::guest::web::PATH),
        (":protocol", "webtransport"),
        ("origin", origin),
    ] {
        field(&mut body, name, value);
    }
    let mut frame = vec![0x01];
    h3::put_number(&mut frame, body.len() as u64);
    frame.extend(body);
    send.write_all(&frame).await.unwrap();
    std::mem::forget(send);
    let mut head = [0u8; 10];
    match tokio::time::timeout(Duration::from_secs(3), recv.read_exact(&mut head)).await {
        Ok(Ok(())) => std::str::from_utf8(&head[7..10]).unwrap().parse().unwrap(),
        _ => 0,
    }
}

/// [`ask_for_session`], and what the computer says on the request's stream
/// after its answer, for a second.
async fn ask_and_hear(conn: &quinn::Connection, origin: &str) -> (u16, Vec<u8>) {
    let mut control = conn.open_uni().await.unwrap();
    control.write_all(&h3::settings()).await.unwrap();
    std::mem::forget(control);
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let mut body = vec![0, 0];
    for (name, value) in [
        (":method", "CONNECT"),
        (":scheme", "https"),
        (":authority", "127.0.0.1"),
        (":path", pace_protocol::guest::web::PATH),
        (":protocol", "webtransport"),
        ("origin", origin),
    ] {
        field(&mut body, name, value);
    }
    let mut frame = vec![0x01];
    h3::put_number(&mut frame, body.len() as u64);
    frame.extend(body);
    send.write_all(&frame).await.unwrap();
    std::mem::forget(send);
    let mut said = Vec::new();
    let mut chunk = [0u8; 256];
    let until = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Ok(Ok(Some(n))) = tokio::time::timeout_at(until, recv.read(&mut chunk)).await {
        said.extend_from_slice(&chunk[..n]);
    }
    let status = said
        .get(7..10)
        .and_then(|digits| std::str::from_utf8(digits).ok()?.parse().ok())
        .unwrap_or(0);
    (status, said)
}

/// A guest port that answers browsers while `open` is set.
fn guest_port(host: &Identity, open: Arc<AtomicBool>) -> Listener {
    let door = Door::new(
        Admission {
            origins: vec![PAGE.to_owned()],
        },
        move || open.load(Ordering::Relaxed),
    );
    Listener::bind(
        "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        host,
        Arc::new(|_| true),
    )
    .unwrap()
    .with_guests(Arc::new(door))
}

/// A caller that stops its response before finishing the request, so the
/// answer can't be written, or that asks from a page that is not the
/// project's, is closed: no connection is left that the computer holds
/// outside every count until the last invite ends, and none is handed on
/// (a security review found such connections kept for good).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_that_opens_no_session_is_closed() {
    const CALLERS: usize = 12;
    let host = Identity::generate().unwrap();
    let door = Arc::new(guest_port(&host, Arc::new(AtomicBool::new(true))));
    let at = door.local_addr();
    let serving = door.clone();
    tokio::spawn(async move { while serving.accept().await.is_some() {} });
    let handed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (serving, counted) = (door.clone(), handed.clone());
    tokio::spawn(async move {
        loop {
            drop(serving.accept_browser().await);
            counted.fetch_add(1, Ordering::Relaxed);
        }
    });
    let mut callers = Vec::new();
    for n in 0..CALLERS {
        let Some((conn, _)) = browser_connects(at).await else {
            continue;
        };
        let mut control = conn.open_uni().await.unwrap();
        control.write_all(&h3::settings()).await.unwrap();
        std::mem::forget(control);
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        let mut body = vec![0, 0];
        // Half from a page that is not the project's, half from the
        // project's page: each stops the stream its answer comes on.
        let origin = if n % 2 == 0 {
            "https://not-the-project.example"
        } else {
            PAGE
        };
        for (name, value) in [
            (":method", "CONNECT"),
            (":scheme", "https"),
            (":authority", "127.0.0.1"),
            (":path", pace_protocol::guest::web::PATH),
            (":protocol", "webtransport"),
            ("origin", origin),
        ] {
            field(&mut body, name, value);
        }
        let mut frame = vec![0x01];
        h3::put_number(&mut frame, body.len() as u64);
        frame.extend(body);
        // The response must already be stopped when the host can parse
        // CONNECT. Once the last byte arrives it can legitimately answer.
        let (last, prefix) = frame.split_last().unwrap();
        send.write_all(prefix).await.unwrap();
        recv.stop(0u32.into()).unwrap();
        send.write_all(std::slice::from_ref(last)).await.unwrap();
        std::mem::forget(send);
        callers.push(conn);
    }
    assert!(!callers.is_empty());
    // Well inside the handshake's and the session's own limits (5 s each)
    // and QUIC's idle timeout, which a keep-alive would hold off anyway.
    let open = |callers: &[quinn::Connection]| {
        callers
            .iter()
            .filter(|c| c.close_reason().is_none())
            .count()
    };
    let until = tokio::time::Instant::now() + Duration::from_secs(12);
    while open(&callers) > 0 && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(open(&callers), 0, "connections the computer never closed");
    assert_eq!(
        handed.load(Ordering::Relaxed),
        0,
        "handed on with no session"
    );
}

/// Only a guest port answers HTTP/3, and only while it says so; there it
/// takes a session from the project's page alone; and an app is still an
/// app there.
#[tokio::test]
async fn only_a_guest_port_with_an_invite_answers_a_browser() {
    let host = Identity::generate().unwrap();
    // The fleet's own port: no HTTP/3 at all.
    let fleet = Listener::bind(
        "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        &host,
        Arc::new(|_| true),
    )
    .unwrap();
    let fleet_at = fleet.local_addr();
    let _held = tokio::spawn(async move { while fleet.accept().await.is_some() {} });
    assert!(browser_connects(fleet_at).await.is_none());

    // A guest port with no invite out.
    let open = Arc::new(AtomicBool::new(false));
    let door = Arc::new(guest_port(&host, open.clone()));
    let at = door.local_addr();
    let serving = door.clone();
    let _apps = tokio::spawn(async move { while serving.accept().await.is_some() {} });
    let serving = door.clone();
    let _browsers = tokio::spawn(async move {
        loop {
            let browser = serving.accept_browser().await;
            assert!(browser.conn.app().is_none());
            assert!(browser.conn.certificate().is_some());
            // Held as long as the test.
            std::mem::forget(browser);
        }
    });
    assert!(browser_connects(at).await.is_none());

    // With one: a page that is not the project's is turned away, and so is
    // one that does not say which it is; the project's is let through.
    open.store(true, Ordering::Relaxed);
    let (conn, _) = browser_connects(at).await.expect("answered now");
    assert_eq!(ask_for_session(&conn, "https://example.com").await, 403);
    let (conn, _) = browser_connects(at).await.unwrap();
    assert_eq!(ask_for_session(&conn, PAGE).await, 200);

    // An app at the same port shows its key and offers its own protocol,
    // as ever.
    let app = Identity::generate().unwrap();
    let session = connect(at, &app, ServerTrust::FirstUse).await.unwrap();
    assert_eq!(session.peer, host.fingerprint());
}

/// A browser's key, made as WebCrypto makes it: P-256.
struct Key {
    spki: Vec<u8>,
    pair: ring::signature::EcdsaKeyPair,
}

impl Key {
    fn new() -> Self {
        use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let mut spki = hex::decode("3059301306072a8648ce3d020106082a8648ce3d030107034200").unwrap();
        spki.extend_from_slice(pair.public_key().as_ref());
        Self { spki, pair }
    }

    fn sign(&self, text: &[u8]) -> Vec<u8> {
        self.pair
            .sign(&ring::rand::SystemRandom::new(), text)
            .unwrap()
            .as_ref()
            .to_vec()
    }
}

/// How a browser's proof went, seen from both ends.
async fn prove(
    link: &pace_protocol::guest::GuestLink,
    pin: Option<[u8; 32]>,
    key: &Key,
    signer: &Key,
) -> (Result<Fingerprint, &'static str>, bool) {
    let host = Identity::generate().unwrap();
    let invites = Arc::new(Invites::default());
    invites
        .make_as(
            NOW,
            false,
            GuestScreens::All,
            vec!["127.0.0.1:1".parse().unwrap()],
            link.invite,
            [0x5a; 10],
            host.fingerprint(),
        )
        .unwrap();
    let port = Arc::new(guest_port(&host, Arc::new(AtomicBool::new(true))));
    let at = port.local_addr();
    // Handshakes are read where an app's sessions are taken.
    let reading = port.clone();
    let _read = tokio::spawn(async move { while reading.accept().await.is_some() {} });
    let held = invites.clone();
    let server = tokio::spawn(async move {
        let browser = port.accept_browser().await;
        let calling = Calling::Browser {
            certificate: browser.conn.certificate().unwrap(),
        };
        let proved = guest::host_proofs(&browser.conn, &held, calling, NOW).await;
        let outcome = match proved {
            Ok((_, peer)) => Ok(peer),
            Err(NotProven::Wrong { .. }) => Err("wrong"),
            Err(NotProven::Refused(_)) => Err("refused"),
            Err(NotProven::Other(_)) => Err("other"),
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        outcome
    });
    let (conn, shown) = browser_connects(at).await.unwrap();
    assert_eq!(ask_for_session(&conn, PAGE).await, 200);
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    // The session's own stream: its mark, and the session's number.
    send.write_all(&[0x40, 0x41, 0]).await.unwrap();
    let proving = pace_web::proof::Proving::begin(link, pin.unwrap_or(shown), &key.spki);
    send.write_all(&proving.opening(link, "Sam (Chrome on Linux)"))
        .await
        .unwrap();
    let host_msg = match recv_control(&mut recv).await {
        Ok(Some(Control::PairStart { spake, .. })) => spake,
        other => panic!("{other:?}"),
    };
    let proved = proving.heard(&host_msg).unwrap();
    // The key named is `key`; the signature is `signer`'s.
    let confirm = proved.confirm(signer.sign(&proved.to_sign()));
    send.write_all(&confirm).await.unwrap();
    let back = match recv_control(&mut recv).await {
        Ok(Some(Control::PairConfirm { mac, .. })) => proved.check(&mac),
        _ => false,
    };
    (server.await.unwrap(), back)
}

/// The browser proves the invite and the key it names, and the computer
/// proves the invite back; with the wrong secret, a certificate other than
/// the one shown, or a signature by another key, neither is believed.
#[tokio::test]
async fn a_browser_proves_its_invite_and_its_key() {
    let link = pace_protocol::guest::GuestLink {
        at: vec!["127.0.0.1:1".parse().unwrap()],
        invite: 0x1234_5678,
        secret: [0x5a; 10],
        ends: NOW + 900,
        name: String::new(),
        web: Vec::new(),
    };
    let key = Key::new();
    let (outcome, back) = prove(&link, None, &key, &key).await;
    let expected = Fingerprint::from_bytes(Sha256::digest(&key.spki).into());
    assert_eq!(outcome, Ok(expected));
    assert!(back, "the computer proved the invite back");

    let mut wrong = link.clone();
    wrong.secret[0] ^= 1;
    assert_eq!(prove(&wrong, None, &key, &key).await, (Err("wrong"), false));
    // A link that names another certificate: another computer, which
    // would have to show it.
    assert_eq!(
        prove(&link, Some([7; 32]), &key, &key).await,
        (Err("wrong"), false)
    );
    // The right secret, and a signature by a key other than the one named.
    let other = Key::new();
    assert_eq!(
        prove(&link, None, &key, &other).await,
        (Err("wrong"), false)
    );
}

/// A browser past the count a computer holds from one address is told the
/// computer is full, in a session that ends at once with the apps' code for
/// it, which its page can read; it is not left to guess from silence.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_past_the_count_is_told_the_computer_is_full() {
    let host = Identity::generate().unwrap();
    let port = Arc::new(guest_port(&host, Arc::new(AtomicBool::new(true))));
    let at = port.local_addr();
    let reading = port.clone();
    tokio::spawn(async move { while reading.accept().await.is_some() {} });
    // Kept, as a host keeps a browser while it proves its invite.
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (serving, keeping) = (port.clone(), kept.clone());
    tokio::spawn(async move {
        loop {
            let browser = serving.accept_browser().await;
            keeping.lock().unwrap().push(browser);
        }
    });
    let mut held = Vec::new();
    for _ in 0..pace_network::web::LIVE_FROM_ONE {
        let (conn, _) = browser_connects(at).await.unwrap();
        assert_eq!(ask_for_session(&conn, PAGE).await, 200);
        held.push(conn);
    }
    let (conn, _) = browser_connects(at).await.unwrap();
    let (status, said) = ask_and_hear(&conn, PAGE).await;
    assert_eq!(status, 200, "answered where its page can read why");
    // The capsule that ends a session (0x2843), its length, then its code.
    let ends = said
        .windows(2)
        .position(|w| w == [0x68, 0x43])
        .expect("the session is ended at once");
    let (_, length) = h3::number(&said[ends + 2..]).expect("its length");
    let code = &said[ends + 2 + length..ends + 6 + length];
    assert_eq!(
        u32::from_be_bytes(code.try_into().unwrap()),
        pace_protocol::control::CLOSE_FULL
    );
    assert_eq!(kept.lock().unwrap().len(), pace_network::web::LIVE_FROM_ONE);
}

/// A browser that opens a session and names no invite is let go within
/// [`guest::INVITE_NAMED_WITHIN`], well before the proofs' own limit: a
/// stranger can't hold one of the few places a computer keeps for browsers
/// by saying nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_that_names_no_invite_is_let_go() {
    let host = Identity::generate().unwrap();
    let invites = Arc::new(Invites::default());
    let port = Arc::new(guest_port(&host, Arc::new(AtomicBool::new(true))));
    let at = port.local_addr();
    let reading = port.clone();
    tokio::spawn(async move { while reading.accept().await.is_some() {} });
    let server = tokio::spawn(async move {
        let browser = port.accept_browser().await;
        let calling = Calling::Browser {
            certificate: browser.conn.certificate().unwrap(),
        };
        let began = tokio::time::Instant::now();
        let proved = tokio::time::timeout(
            guest::PROOFS_WITHIN,
            guest::host_proofs(&browser.conn, &invites, calling, NOW),
        )
        .await;
        (
            matches!(proved, Ok(Err(NotProven::Other(_)))),
            began.elapsed(),
        )
    });
    let (conn, _) = browser_connects(at).await.unwrap();
    assert_eq!(ask_for_session(&conn, PAGE).await, 200);
    // Its exchange's stream, opened and left silent.
    let (_send, _recv) = conn.open_bi().await.unwrap();
    let (let_go, after) = server.await.unwrap();
    assert!(let_go, "silence is not a proof");
    assert!(
        after < guest::INVITE_NAMED_WITHIN + Duration::from_millis(500),
        "let go after {after:?}"
    );
}
