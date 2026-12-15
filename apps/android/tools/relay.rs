//! A small relay for trying the Android app in an emulator against
//! computers on the development machine (docs/phone-apps.md, "Trying It in
//! the Emulator").
//!
//! An emulator's network is its own: the machine it runs on is at
//! 10.0.2.2 there, and only that machine's 127.0.0.1. A stand-in fleet's
//! machines each have a loopback address of their own (127.x.y.z), and a
//! fleet's list names them by those. So the same relay runs twice:
//!
//! - in the emulator, taking what the app sends to a machine's own
//!   address there and passing it to a port of 10.0.2.2;
//! - on the development machine, taking that port of 127.0.0.1 and
//!   passing it to the machine's real address.
//!
//! The app then connects to the addresses its fleet's list holds,
//! unchanged, and never to anything but a loopback address.
//!
//!     relay udp:LISTEN=TO tcp:LISTEN=TO ...
//!     relay back:LISTEN=VIA          on the development machine
//!     relay front:VIA=TO             in the emulator
//!
//! `back` and `front` are one path in the other direction, for a caller
//! on the development machine that reaches the app (an admin device
//! adding the phone by its join code): the emulator's side calls out to
//! `VIA` and keeps that open, so nothing on the development machine
//! listens anywhere but 127.0.0.1. One caller at a time.
//!
//! Standard library only, so `rustc` builds it for the emulator with the
//! NDK's linker and nothing else (`scripts/android-emulator.sh`). A
//! testing aid: it checks nothing and encrypts nothing, which is right
//! for a path that carries only what the programs already protect.

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn main() {
    let rules: Vec<String> = std::env::args().skip(1).collect();
    if rules.is_empty() {
        eprintln!("usage: relay udp:LISTEN=TO | tcp:LISTEN=TO | back:LISTEN=VIA | front:VIA=TO ...");
        std::process::exit(2);
    }
    let mut running = Vec::new();
    for rule in rules {
        let Some((kind, rest)) = rule.split_once(':') else { bad(&rule) };
        let Some((a, b)) = rest.split_once('=') else { bad(&rule) };
        let (Ok(a), Ok(b)) = (a.parse::<SocketAddr>(), b.parse::<SocketAddr>()) else { bad(&rule) };
        let job: Box<dyn FnOnce() + Send> = match kind {
            "udp" => Box::new(move || udp(a, b)),
            "tcp" => Box::new(move || tcp(a, b)),
            "back" => Box::new(move || back(a, b)),
            "front" => Box::new(move || front(a, b)),
            _ => bad(&rule),
        };
        eprintln!("relay: {kind} {a} to {b}");
        running.push(thread::spawn(job));
    }
    for job in running {
        let _ = job.join();
    }
}

fn bad(rule: &str) -> ! {
    eprintln!("relay: cannot read `{rule}`");
    std::process::exit(2);
}

/// Datagrams from each caller of `listen` go to `to` from a socket of
/// that caller's own, and what comes back there goes back to the caller.
fn udp(listen: SocketAddr, to: SocketAddr) {
    let front = Arc::new(UdpSocket::bind(listen).unwrap_or_else(|e| fail(listen, e)));
    let callers: Arc<Mutex<HashMap<SocketAddr, (Arc<UdpSocket>, Instant)>>> = Arc::default();
    let mut buf = vec![0u8; 65536];
    loop {
        let Ok((n, from)) = front.recv_from(&mut buf) else { continue };
        let mut map = callers.lock().unwrap();
        map.retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(120));
        let up = match map.get_mut(&from) {
            Some((up, seen)) => {
                *seen = Instant::now();
                up.clone()
            }
            None => {
                let any: SocketAddr = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }.parse().unwrap();
                let Ok(up) = UdpSocket::bind(any) else { continue };
                if up.connect(to).is_err() {
                    continue;
                }
                let up = Arc::new(up);
                map.insert(from, (up.clone(), Instant::now()));
                let (down, front, callers) = (up.clone(), front.clone(), callers.clone());
                thread::spawn(move || {
                    let mut buf = vec![0u8; 65536];
                    let _ = down.set_read_timeout(Some(Duration::from_secs(30)));
                    loop {
                        match down.recv(&mut buf) {
                            Ok(n) => {
                                let _ = front.send_to(&buf[..n], from);
                            }
                            // Quiet, or refused: go on while the caller is known.
                            Err(_) => {
                                if !callers.lock().unwrap().contains_key(&from) {
                                    return;
                                }
                            }
                        }
                    }
                });
                up
            }
        };
        drop(map);
        let _ = up.send(&buf[..n]);
    }
}

/// Each connection to `listen` is joined to a new one to `to`.
fn tcp(listen: SocketAddr, to: SocketAddr) {
    let listener = TcpListener::bind(listen).unwrap_or_else(|e| fail(listen, e));
    for caller in listener.incoming().flatten() {
        thread::spawn(move || {
            let Ok(up) = TcpStream::connect_timeout(&to, Duration::from_secs(5)) else { return };
            let _ = caller.set_nodelay(true);
            let _ = up.set_nodelay(true);
            let (Ok(mut a), Ok(mut b)) = (caller.try_clone(), up.try_clone()) else { return };
            let (mut c, mut d) = (up, caller);
            thread::spawn(move || pipe(&mut a, &mut c));
            pipe(&mut b, &mut d);
        });
    }
}

fn pipe(from: &mut TcpStream, to: &mut TcpStream) {
    let mut buf = [0u8; 16384];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}

/// The first byte of everything on the path between `back` and `front`.
const HELLO: u8 = 0;
const DATA: u8 = 1;

/// On the development machine: what a caller sends `listen` goes down the
/// path the emulator's side opened to `via`, and what comes up it goes
/// back to that caller.
fn back(listen: SocketAddr, via: SocketAddr) {
    let outer = Arc::new(UdpSocket::bind(listen).unwrap_or_else(|e| fail(listen, e)));
    let path = Arc::new(UdpSocket::bind(via).unwrap_or_else(|e| fail(via, e)));
    let caller: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
    let far: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
    {
        let (outer, path, caller, far) = (outer.clone(), path.clone(), caller.clone(), far.clone());
        thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            loop {
                let Ok((n, from)) = path.recv_from(&mut buf) else { continue };
                if n == 0 {
                    continue;
                }
                *far.lock().unwrap() = Some(from);
                if buf[0] == DATA
                    && let Some(to) = *caller.lock().unwrap()
                {
                    let _ = outer.send_to(&buf[1..n], to);
                }
            }
        });
    }
    let mut buf = vec![0u8; 65536];
    buf[0] = DATA;
    loop {
        let Ok((n, from)) = outer.recv_from(&mut buf[1..]) else { continue };
        *caller.lock().unwrap() = Some(from);
        if let Some(to) = *far.lock().unwrap() {
            let _ = path.send_to(&buf[..n + 1], to);
        }
    }
}

/// In the emulator: keeps a path open to `via`, hands what comes down it
/// to `to` (the app), and sends the app's answers back up.
fn front(via: SocketAddr, to: SocketAddr) {
    let any: SocketAddr = "0.0.0.0:0".parse().unwrap();
    let path = Arc::new(UdpSocket::bind(any).unwrap_or_else(|e| fail(any, e)));
    // The emulator's network may not be up yet at its start: wait for it.
    while let Err(e) = path.connect(via) {
        eprintln!("relay: {via}: {e}; trying again");
        thread::sleep(Duration::from_secs(2));
    }
    let inner = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap_or_else(|e| fail(to, e)));
    inner.connect(to).unwrap_or_else(|e| fail(to, e));
    {
        let path = path.clone();
        thread::spawn(move || loop {
            let _ = path.send(&[HELLO]);
            thread::sleep(Duration::from_secs(1));
        });
    }
    {
        let (path, inner) = (path.clone(), inner.clone());
        thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            buf[0] = DATA;
            loop {
                // The app is not listening yet: its refusal is no reason to stop.
                if let Ok(n) = inner.recv(&mut buf[1..]) {
                    let _ = path.send(&buf[..n + 1]);
                }
            }
        });
    }
    let mut buf = vec![0u8; 65536];
    loop {
        if let Ok(n) = path.recv(&mut buf)
            && n > 1
            && buf[0] == DATA
        {
            let _ = inner.send(&buf[1..n]);
        }
    }
}

fn fail(at: SocketAddr, e: std::io::Error) -> ! {
    eprintln!("relay: {at}: {e}");
    std::process::exit(1);
}
