//! Every way a computer is reached ends in the same handshake, and that
//! handshake is the lock: a caller without a key the fleet lists is
//! refused whichever way it came, on the tailnet, the local network or a
//! port opened to the internet. Real QUIC handshakes over loopback, and
//! over a stand-in for the built-in node's relay.

use pace_network::{
    Fingerprint, Identity, Listener, NetError, ServerTrust, connect, connect_through,
    knocks::{Knocks, Rules},
    node::RelaySocket,
    reach::{Asks, Listeners, Way},
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

/// The policy a host gives every listener: the roster's keys.
fn roster(listed: Fingerprint) -> pace_network::ClientPolicy {
    Arc::new(move |fp| *fp == listed)
}

async fn heard(listeners: &Listeners) -> (Way, Result<pace_network::Session, NetError>) {
    tokio::time::timeout(Duration::from_secs(10), listeners.accept())
        .await
        .expect("a handshake ends")
        .expect("the listeners are open")
}

/// Whichever way a caller comes, the host judges its key in the
/// handshake: one the fleet does not list is refused, and one it lists is
/// admitted. No way asks for less: the local network and the open port
/// ask nothing else of a caller, which is exactly why this must hold
/// there.
#[tokio::test]
async fn no_way_admits_a_key_the_fleet_does_not_list() {
    let host = Identity::generate().unwrap();
    let member = Identity::generate().unwrap();
    let stranger = Identity::generate().unwrap();
    for way in [Way::Tailscale, Way::Lan, Way::Open, Way::Given] {
        let listener = Listener::bind(
            "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            &host,
            roster(member.fingerprint()),
        )
        .unwrap();
        let listeners = Listeners::new(vec![(way, listener)]);
        let at = listeners.places()[0].1;
        let trust = || ServerTrust::Pinned(host.fingerprint());

        // A stranger knocks. In TLS 1.3 its own side may finish before
        // the host has judged its certificate, so the host's word is the
        // one that counts: refused, with the key it showed.
        let knock = tokio::spawn({
            let (stranger, trust) = (stranger.clone(), trust());
            async move { connect(at, &stranger, trust).await }
        });
        match heard(&listeners).await {
            (came, Err(NetError::KeyRefused(key))) => {
                assert_eq!(came, way);
                assert_eq!(key, stranger.fingerprint(), "{way:?}");
            }
            (_, Ok(_)) => panic!("{way:?} let a key in that the fleet does not list"),
            (_, Err(e)) => panic!("{way:?}: {e}"),
        }
        // And whatever its side thought, it holds no connection.
        if let Ok(Ok(session)) = knock.await {
            let closed = tokio::time::timeout(Duration::from_secs(5), session.conn.closed()).await;
            assert!(closed.is_ok(), "{way:?} left a stranger's connection open");
        }

        // A device the fleet lists is let in, and the host is told which
        // way it came, which decides what else is asked of it.
        let came_in = tokio::spawn({
            let (member, trust) = (member.clone(), trust());
            async move { connect(at, &member, trust).await }
        });
        let (came, session) = heard(&listeners).await;
        assert_eq!(came, way);
        assert_eq!(session.unwrap().peer, member.fingerprint());
        assert_eq!(came_in.await.unwrap().unwrap().peer, host.fingerprint());
        listeners.close();
    }
    // What is asked beside the key differs; that the key is asked does
    // not. Written out, so a way added later is put here by hand.
    assert_eq!(Way::Lan.asks(), Asks::LocalAddress);
    assert_eq!(Way::Open.asks(), Asks::Nothing);
}

/// What a host heard from one caller within a moment: `None` when it was
/// turned away before any handshake.
async fn one_knock(
    listeners: &Listeners,
    at: SocketAddr,
    who: &Identity,
    host: &Identity,
) -> Option<Result<pace_network::Session, NetError>> {
    let caller = tokio::spawn({
        let (who, trust) = (who.clone(), ServerTrust::Pinned(host.fingerprint()));
        async move { connect(at, &who, trust).await }
    });
    let heard = tokio::time::timeout(Duration::from_millis(1500), listeners.accept()).await;
    caller.abort();
    heard.ok().flatten().map(|(_, result)| result)
}

/// An address that keeps offering a key the fleet does not list is
/// turned away before its handshake, and a device the fleet lists at that
/// same address (people share one behind a router) still gets in at its
/// next try, which clears it.
#[tokio::test]
async fn a_barred_address_is_refused_and_a_listed_key_still_gets_in() {
    let host = Identity::generate().unwrap();
    let member = Identity::generate().unwrap();
    let stranger = Identity::generate().unwrap();
    let knocks = Arc::new(Knocks::with(Rules {
        strikes: 3,
        wicket: Duration::from_secs(2),
        bar: Duration::from_secs(60),
        loopback: true,
        ..Rules::default()
    }));
    let listener = Listener::bind(
        "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        &host,
        roster(member.fingerprint()),
    )
    .unwrap()
    .with_knocks(knocks.clone());
    let listeners = Listeners::new(vec![(Way::Open, listener)]);
    let at = listeners.places()[0].1;

    for n in 0..3 {
        assert!(
            matches!(
                one_knock(&listeners, at, &stranger, &host).await,
                Some(Err(NetError::KeyRefused(_)))
            ),
            "strike {n} is judged by its key"
        );
    }
    assert!(knocks.barred(at.ip()));

    // Its one try, and then nothing of the next is read.
    assert!(matches!(
        one_knock(&listeners, at, &stranger, &host).await,
        Some(Err(NetError::KeyRefused(_)))
    ));
    assert!(
        one_knock(&listeners, at, &stranger, &host).await.is_none(),
        "a barred address was heard twice in one wicket"
    );

    // The owner's device, at the same address, at its next try.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let came = one_knock(&listeners, at, &member, &host).await;
    let session = came
        .expect("the wicket opens")
        .expect("a listed key is let in");
    assert_eq!(session.peer, member.fingerprint());
    // What a host does with a key the roster lists.
    knocks.vouch(at.ip());
    assert!(!knocks.barred(at.ip()));
    listeners.close();
}

/// Stands in for two built-in nodes and the tailnet between them: what one
/// program's relay socket sends comes out of the other's, each datagram
/// with the sender's tailnet address in front, as `go/tailnet` frames it.
async fn tailnet_between(a: SocketAddr, b: SocketAddr) -> (RelaySocket, RelaySocket) {
    const HEADER: usize = 26;
    async fn pair() -> (tokio::net::UdpSocket, tokio::net::UdpSocket) {
        let program = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let node = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        program.connect(node.local_addr().unwrap()).await.unwrap();
        node.connect(program.local_addr().unwrap()).await.unwrap();
        (program, node)
    }
    let (program_a, node_a) = pair().await;
    let (program_b, node_b) = pair().await;
    let (token_a, token_b) = ([0xA1u8; 8], [0xB2u8; 8]);
    fn framed(token: [u8; 8], from: SocketAddr, payload: &[u8]) -> Vec<u8> {
        let ip = match from.ip() {
            std::net::IpAddr::V4(v4) => v4.to_ipv6_mapped(),
            std::net::IpAddr::V6(v6) => v6,
        };
        let mut out = token.to_vec();
        out.extend_from_slice(&ip.octets());
        out.extend_from_slice(&from.port().to_be_bytes());
        out.extend_from_slice(payload);
        out
    }
    /// The destination a program named, when the datagram carries its
    /// relay's token.
    fn named(token: [u8; 8], datagram: &[u8]) -> Option<SocketAddr> {
        if datagram.len() < HEADER || datagram[..8] != token {
            return None;
        }
        let mut ip = [0u8; 16];
        ip.copy_from_slice(&datagram[8..24]);
        let ip = std::net::Ipv6Addr::from(ip);
        let ip = ip
            .to_ipv4_mapped()
            .map_or(std::net::IpAddr::V6(ip), std::net::IpAddr::V4);
        Some(SocketAddr::new(
            ip,
            u16::from_be_bytes([datagram[24], datagram[25]]),
        ))
    }
    tokio::spawn(async move {
        let (mut from_a, mut from_b) = (vec![0u8; 2048], vec![0u8; 2048]);
        loop {
            tokio::select! {
                Ok(size) = node_a.recv(&mut from_a) => {
                    if named(token_a, &from_a[..size]) == Some(b) {
                        let _ = node_b.send(&framed(token_b, a, &from_a[HEADER..size])).await;
                    }
                }
                Ok(size) = node_b.recv(&mut from_b) => {
                    if named(token_b, &from_b[..size]) == Some(a) {
                        let _ = node_a.send(&framed(token_a, b, &from_b[HEADER..size])).await;
                    }
                }
                else => return,
            }
        }
    });
    (
        RelaySocket::standing_in(program_a, token_a, a),
        RelaySocket::standing_in(program_b, token_b, b),
    )
}

/// Through the built-in node the handshake is the same one: a key the
/// fleet does not list is refused, a listed one is admitted, and the host
/// sees the caller at its tailnet address, which is the address it asks
/// Tailscale about.
#[tokio::test]
async fn the_built_in_node_carries_the_same_handshake() {
    let host = Identity::generate().unwrap();
    let member = Identity::generate().unwrap();
    let stranger = Identity::generate().unwrap();
    let caller_at: SocketAddr = "100.64.0.2:40000".parse().unwrap();
    let host_at: SocketAddr = "100.64.0.1:47600".parse().unwrap();
    for (who, listed) in [(&stranger, false), (&member, true)] {
        let (caller_socket, host_socket) = tailnet_between(caller_at, host_at).await;
        let listener =
            Listener::bind_relay(host_socket, &host, roster(member.fingerprint())).unwrap();
        assert_eq!(listener.local_addr(), host_at);
        let listeners = Listeners::new(vec![(Way::BuiltIn, listener)]);
        let knock = tokio::spawn({
            let (who, trust) = (who.clone(), ServerTrust::Pinned(host.fingerprint()));
            async move { connect_through(caller_socket, host_at, &who, trust).await }
        });
        match (heard(&listeners).await, listed) {
            ((Way::BuiltIn, Ok(session)), true) => {
                assert_eq!(session.peer, member.fingerprint());
                // Who the host asks Tailscale about.
                assert_eq!(session.conn.remote_address(), caller_at);
                assert_eq!(knock.await.unwrap().unwrap().peer, host.fingerprint());
            }
            ((Way::BuiltIn, Err(NetError::KeyRefused(key))), false) => {
                assert_eq!(key, stranger.fingerprint());
            }
            ((way, result), _) => panic!("{way:?}: {:?}", result.map(|s| s.peer)),
        }
        listeners.close();
    }
    assert_eq!(Way::BuiltIn.asks(), Asks::Tailscale);
}
