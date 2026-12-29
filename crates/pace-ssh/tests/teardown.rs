//! A login the host ends ends what it runs, whatever the client does with
//! its connection: a device removed from the fleet whose client never
//! closes its side of TCP still has its command ended, and its login
//! leaves the list of who is connected.
#![cfg(unix)]

use pace_network::{
    Identity,
    fleet::{FleetDir, Role, RootKey, Roster},
};
use pace_ssh::{SshArgs, gate};
use russh::{
    ChannelMsg,
    client::{self, Handler},
    keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key},
};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct AnyHost;

impl Handler for AnyHost {
    type Error = russh::Error;
    async fn check_server_key(&mut self, _: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// Carries a client's connection to `server`, and never passes on the
/// client's end of it: the server sees a client that keeps its side open
/// after it was told to go.
async fn never_closing(server: SocketAddr) -> SocketAddr {
    let front = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let at = front.local_addr().unwrap();
    tokio::spawn(async move {
        let (client, _) = front.accept().await.unwrap();
        let server = TcpStream::connect(server).await.unwrap();
        let (mut client_read, mut client_write) = client.into_split();
        let (mut server_read, mut server_write) = server.into_split();
        tokio::spawn(async move {
            let mut buf = [0u8; 8192];
            while let Ok(n) = server_read.read(&mut buf).await {
                if n == 0 || client_write.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
        });
        let mut buf = [0u8; 8192];
        while let Ok(n) = client_read.read(&mut buf).await {
            if n == 0 || server_write.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        // Held open, unwritten, for longer than the test runs.
        tokio::time::sleep(Duration::from_secs(120)).await;
        drop(server_write);
    });
    at
}

fn running(pid_file: &Path) -> bool {
    let Some(pid) = std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
    else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_device_loses_its_command_even_holding_its_connection() {
    let base =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("teardown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let root = RootKey::generate().unwrap();
    let host = Identity::generate().unwrap();
    let device = Identity::generate().unwrap();
    let mut roster = Roster::new();
    roster.version = 1;
    roster
        .enroll("host", Role::Host, host.fingerprint(), None, 1)
        .unwrap();
    roster
        .enroll("device", Role::Viewer, device.fingerprint(), None, 1)
        .unwrap();
    let fleet = FleetDir::new(base.join("fleet"));
    fleet
        .create(&root.public(), &root.sign(&roster).unwrap())
        .unwrap();

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let args = SshArgs {
        ssh: true,
        ssh_port: Some(port),
        loopback: Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        lan: false,
        open: false,
    };
    let server = pace_ssh::start(&args, &host, &fleet, false, None)
        .await
        .unwrap()
        .expect("SSH is on");

    let via = never_closing(server.addr).await;
    let mut session = client::connect_stream(
        Arc::new(client::Config::default()),
        TcpStream::connect(via).await.unwrap(),
        AnyHost,
    )
    .await
    .unwrap();
    let pem = pace_network::keystore::pem_of(device.pkcs8_der().unwrap());
    let key = PrivateKeyWithHashAlg::new(Arc::new(decode_secret_key(&pem, None).unwrap()), None);
    assert!(
        session
            .authenticate_publickey("pace", key)
            .await
            .unwrap()
            .success()
    );
    let channel = session.channel_open_session().await.unwrap();
    let pid_file = base.join("pid");
    channel
        .exec(
            true,
            format!("echo $$ > '{}'; exec sleep 60", pid_file.display()).as_bytes(),
        )
        .await
        .unwrap();
    let started = Instant::now();
    while !running(&pid_file) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the command never started"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let logins = gate::watch_logins();
    assert_eq!(logins.borrow().len(), 1);

    // The device is removed from the fleet.
    roster.remove("device");
    roster.version = 2;
    fleet.adopt(&root.sign(&roster).unwrap()).unwrap();

    // The host checks the roster every 5 s, and gives a goodbye under a
    // second: by 8 s the command and the login are gone.
    let removed = Instant::now();
    while running(&pid_file) || !logins.borrow().is_empty() {
        assert!(
            removed.elapsed() < Duration::from_secs(8),
            "the removed device's command or login outlived its removal: running {}, logins {:?}",
            running(&pid_file),
            *logins.borrow()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop((channel, session));

    // It comes back with the same key: a channel tells it why it is refused
    // and runs nothing, whatever it asks for.
    let mut session = client::connect_stream(
        Arc::new(client::Config::default()),
        TcpStream::connect(server.addr).await.unwrap(),
        AnyHost,
    )
    .await
    .unwrap();
    let key = PrivateKeyWithHashAlg::new(Arc::new(decode_secret_key(&pem, None).unwrap()), None);
    let _ = session.authenticate_publickey("pace", key).await;
    let ran = base.join("ran");
    let touch = format!("touch '{}'", ran.display());
    let mut channel = session.channel_open_session().await.unwrap();
    channel.exec(true, touch.as_bytes()).await.unwrap();
    channel.data(touch.as_bytes()).await.unwrap();
    let (mut said, mut status) = (Vec::new(), None);
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::ExtendedData { data, .. } => said.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            ChannelMsg::Data { data } => panic!("a refused device was sent {data:?}"),
            _ => {}
        }
    }
    let said = String::from_utf8_lossy(&said).into_owned();
    assert!(said.contains("was removed from host's fleet"), "{said:?}");
    assert_eq!(status, Some(255));
    assert!(!ran.exists(), "a refused device's command ran");
    assert!(logins.borrow().is_empty());
    server.stop().await;
    let _ = std::fs::remove_dir_all(&base);
}
