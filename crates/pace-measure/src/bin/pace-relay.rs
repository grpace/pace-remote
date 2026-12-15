//! A UDP relay that imitates a slow or lossy network, for tests on one
//! machine without root (no `tc netem`). Not shipped in releases.
//!
//! The viewer connects to `--listen`; the relay forwards to `--to` (the
//! host) from a socket of its own and sends the host's answers back to the
//! viewer that spoke last. Each direction is its own link with:
//!
//! - a rate, as a token bucket with no burst allowance: a packet leaves
//!   when the one before it has finished leaving;
//! - a queue of bounded length, in milliseconds at that rate, which drops
//!   arriving packets from the tail when full;
//! - a fixed delay with random jitter (packets stay in order);
//! - stalls, as Wi-Fi has them: at random moments (`spikes` a second on
//!   average) the link delivers nothing for 30 to 80 ms (`spike_min`,
//!   `spike_max`), then releases everything it held together, in order.
//!   A packet caught behind a stall is late by up to its length and the
//!   ones behind it arrive in a burst. Stalls hold delivery, not the rate
//!   limit's clock: they add delay without taking capacity away, which is
//!   the case a delay-based controller must not mistake for a queue;
//! - random loss, alone or in runs (a two-state model);
//! - a path MTU: packets larger than `mtu` bytes (an IP packet's, headers
//!   included) are dropped without a word, as a tunnel or a router that
//!   sends no "too big" message drops them;
//! - an outage switch, which drops everything;
//! - outages again and again: `flap_for` ms of outage at the start of
//!   every `flap_every` ms, counted on the Unix clock (an outage begins
//!   whenever the Unix time in ms is a multiple of `flap_every`), so a
//!   tool reading the viewer's screen can tell which moments followed one;
//! - a new path: each time `rebind` takes a new value, the relay sends to
//!   the host from a new socket, so the host sees its viewer come from
//!   another port (as after a NAT rebinding), and anything the host still
//!   sends to the old one is lost.
//!
//! With `--between HOST_NETNS VIEWER_NETNS` (Linux) it is instead a link
//! between two network namespaces, as between two machines: it makes a
//! TUN device named `--tun` in each and carries every IP packet from one to
//! the other through the same two directions, so TCP, UDP and ICMP of any
//! program cross the very same shaped path. That is how two products can
//! be compared on equal terms without root and without `tc netem`
//! (`scripts/versus.sh`). The namespaces are given as paths such as
//! `/proc/PID/ns/net`; the caller gives each device its address.
//!
//! Settings come from the command line and from `--control FILE`, read
//! again whenever it changes: lines of `key=value`, where a key is `rate`
//! (kbit/s, 0 for no limit), `delay` (ms, one way), `jitter` (ms), `spikes`
//! (stalls a second), `spike_min` and `spike_max` (ms), `loss` (percent),
//! `burst` (average run of losses), `queue` (ms), `mtu` (bytes, 0 for
//! none), `outage` (0 or 1),
//! `flap_every` and `flap_for` (ms; 0 for none), for
//! both directions, or prefixed `down.` (host to viewer) or
//! `up.` (viewer to host) for one; and `rebind` (any number, for both).
//! Each second the relay prints a line per
//! direction to stderr: rate forwarded, packets dropped by the queue, by
//! loss and for their size, and the queue's length.

use anyhow::Context;
use clap::Parser;
use std::{
    collections::VecDeque,
    net::{SocketAddr, UdpSocket},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

/// The settings' keys, for `--help`.
const KEYS: &str = "Settings (--set and the --control file), key=value:
  rate        kbit/s, 0 for no limit
  delay       ms, one way
  jitter      ms
  spikes      stalls a second, as Wi-Fi has them
  spike_min   ms a stall lasts at least (30)
  spike_max   ms a stall lasts at most (80)
  loss        percent
  burst       average run of losses
  queue       ms of queue at the rate (200)
  mtu         bytes, 0 for none
  outage      0 or 1
  flap_every  ms between repeated outages, 0 for none
  flap_for    ms each repeated outage lasts
  rebind      any new value sends to the host from a new socket
Each applies to both directions; prefix down. (host to viewer) or up.
(viewer to host) for one. A home Wi-Fi path, roughly: delay=4 jitter=6
spikes=3.";

#[derive(Parser)]
#[command(
    about = "A UDP relay that imitates a slow or lossy network, for tests",
    after_help = KEYS
)]
struct Args {
    /// Where the viewer connects.
    #[arg(long, required_unless_present = "between")]
    listen: Option<SocketAddr>,
    /// The host.
    #[arg(long, required_unless_present = "between")]
    to: Option<SocketAddr>,
    /// Instead of a UDP relay, a link between two network namespaces: the
    /// host's, then the viewer's (paths such as /proc/PID/ns/net).
    #[arg(long, num_args = 2, value_names = ["HOST_NETNS", "VIEWER_NETNS"], conflicts_with_all = ["listen", "to"])]
    between: Vec<PathBuf>,
    /// The TUN device's name in each namespace, with --between.
    #[arg(long, default_value = "wan0")]
    tun: String,
    /// Settings file, read again whenever it changes.
    #[arg(long)]
    control: Option<PathBuf>,
    /// Starting settings, `key=value` as in the control file.
    #[arg(long = "set", value_name = "KEY=VALUE")]
    set: Vec<String>,
    /// Print each second's numbers with a Unix timestamp, for traces.
    #[arg(long)]
    stamp: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Link {
    rate_kbps: f64,
    delay_ms: f64,
    jitter_ms: f64,
    spikes: f64,
    spike_min_ms: f64,
    spike_max_ms: f64,
    loss: f64,
    burst: f64,
    queue_ms: f64,
    mtu: f64,
    outage: bool,
    flap_every_ms: f64,
    flap_for_ms: f64,
}

impl Link {
    /// Whether the link is out: switched off, or in one of its repeated
    /// outages.
    fn out(&self) -> bool {
        if self.outage {
            return true;
        }
        if self.flap_every_ms < 1.0 || self.flap_for_ms <= 0.0 {
            return false;
        }
        (unix_ms() % self.flap_every_ms as u128) < self.flap_for_ms as u128
    }
}

impl Default for Link {
    fn default() -> Self {
        Self {
            rate_kbps: 0.0,
            delay_ms: 0.0,
            jitter_ms: 0.0,
            spikes: 0.0,
            spike_min_ms: 30.0,
            spike_max_ms: 80.0,
            loss: 0.0,
            burst: 1.0,
            queue_ms: 200.0,
            mtu: 0.0,
            outage: false,
            flap_every_ms: 0.0,
            flap_for_ms: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Settings {
    down: Link,
    up: Link,
    /// A change sends to the host from a new socket.
    rebind: f64,
}

impl Settings {
    fn apply(&mut self, line: &str) -> anyhow::Result<()> {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return Ok(());
        }
        let (key, value) = line
            .split_once('=')
            .with_context(|| format!("not key=value: {line}"))?;
        let value: f64 = value
            .trim()
            .parse()
            .with_context(|| format!("not a number: {line}"))?;
        if key.trim() == "rebind" {
            self.rebind = value;
            return Ok(());
        }
        let (links, key): (Vec<&mut Link>, &str) = match key.trim().split_once('.') {
            Some(("down", k)) => (vec![&mut self.down], k),
            Some(("up", k)) => (vec![&mut self.up], k),
            None => (vec![&mut self.down, &mut self.up], key.trim()),
            Some(_) => anyhow::bail!("unknown direction: {line}"),
        };
        for link in links {
            match key {
                "rate" => link.rate_kbps = value,
                "delay" => link.delay_ms = value,
                "jitter" => link.jitter_ms = value,
                "spikes" => link.spikes = value.max(0.0),
                "spike_min" => link.spike_min_ms = value.max(0.0),
                "spike_max" => link.spike_max_ms = value.max(0.0),
                "loss" => link.loss = value / 100.0,
                "burst" => link.burst = value.max(1.0),
                "queue" => link.queue_ms = value,
                "mtu" => link.mtu = value.max(0.0),
                "outage" => link.outage = value != 0.0,
                "flap_every" => link.flap_every_ms = value.max(0.0),
                "flap_for" => link.flap_for_ms = value.max(0.0),
                _ => anyhow::bail!("unknown setting: {line}"),
            }
        }
        Ok(())
    }
}

/// One direction: the queue of packets on their way, and what happened.
struct Pipe {
    /// When each queued packet is delivered, in order.
    queue: VecDeque<(Instant, Vec<u8>)>,
    /// When the link finishes sending what it already holds.
    busy_until: Instant,
    last_delivery: Instant,
    /// The next stall (start, end), on the delivery clock, while `spikes`
    /// is on.
    stall: Option<(Instant, Instant)>,
    stalls: u64,
    in_burst: bool,
    dice: u64,
    forwarded: u64,
    tail_dropped: u64,
    too_big: u64,
    lost: u64,
    /// Bytes on the wire around what is forwarded: IP and UDP headers for
    /// the UDP relay, none for whole IP packets.
    overhead: usize,
}

impl Pipe {
    fn new(seed: u64) -> Self {
        let now = Instant::now();
        Self {
            queue: VecDeque::new(),
            busy_until: now,
            last_delivery: now,
            stall: None,
            stalls: 0,
            in_burst: false,
            dice: seed | 1,
            forwarded: 0,
            tail_dropped: 0,
            too_big: 0,
            lost: 0,
            overhead: 28,
        }
    }

    fn chance(&mut self) -> f64 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice % 1_000_000) as f64 / 1_000_000.0
    }

    fn lose(&mut self, link: &Link) -> bool {
        if link.loss <= 0.0 {
            return false;
        }
        if link.burst <= 1.0 {
            return self.chance() < link.loss;
        }
        let p = link.loss.min(0.99);
        let switch = if self.in_burst {
            1.0 / link.burst
        } else {
            p / (link.burst * (1.0 - p))
        };
        if self.chance() < switch {
            self.in_burst = !self.in_burst;
        }
        self.in_burst
    }

    /// Takes a packet that just arrived.
    fn arrive(&mut self, link: &Link, packet: Vec<u8>, now: Instant) {
        // An IP packet as carried: a UDP payload here has its headers
        // (`overhead`) added, a TUN device's packet has them already.
        if link.mtu >= 1.0 && (packet.len() + self.overhead) as f64 > link.mtu {
            self.too_big += 1;
            return;
        }
        if link.out() {
            self.lost += 1;
            return;
        }
        if self.lose(link) {
            self.lost += 1;
            return;
        }
        let start = self.busy_until.max(now);
        if link.rate_kbps > 0.0 {
            // Tail drop: the queue already holds more than its limit.
            if start.saturating_duration_since(now).as_secs_f64() * 1000.0 > link.queue_ms {
                self.tail_dropped += 1;
                return;
            }
            let serialize = (packet.len() + self.overhead) as f64 * 8.0 / (link.rate_kbps * 1000.0);
            self.busy_until = start + Duration::from_secs_f64(serialize);
        } else {
            self.busy_until = now;
        }
        let jitter = if link.jitter_ms > 0.0 {
            self.chance() * link.jitter_ms
        } else {
            0.0
        };
        let mut at = (self.busy_until + Duration::from_secs_f64((link.delay_ms + jitter) / 1000.0))
            .max(self.last_delivery);
        if link.spikes > 0.0 {
            at = self.stalled(link, at, now);
        }
        self.last_delivery = at;
        self.queue.push_back((at, packet));
    }

    /// When a packet due at `at` is delivered, given the stalls: one due
    /// during a stall waits for its end. Stalls start at random (a Poisson
    /// process at `spikes` a second) and each lasts between `spike_min`
    /// and `spike_max`. `at` never goes backwards, so the windows are drawn
    /// in order as delivery reaches them.
    fn stalled(&mut self, link: &Link, at: Instant, now: Instant) -> Instant {
        let next = |pipe: &mut Self, from: Instant| {
            let gap = -(1.0 - pipe.chance()).max(1e-6).ln() / link.spikes;
            let (lo, hi) = (
                link.spike_min_ms.min(link.spike_max_ms),
                link.spike_max_ms.max(link.spike_min_ms),
            );
            let len = lo + pipe.chance() * (hi - lo);
            let start = from + Duration::from_secs_f64(gap);
            (start, start + Duration::from_secs_f64(len / 1000.0))
        };
        // After a quiet stretch, start drawing from now rather than catch
        // up window by window.
        let mut stall = match self.stall {
            Some((_, end)) if end + Duration::from_secs(2) >= now => self.stall.unwrap(),
            _ => next(self, now),
        };
        while stall.1 <= at {
            stall = next(self, stall.1);
        }
        self.stall = Some(stall);
        if at >= stall.0 {
            if at < stall.1 && self.last_delivery < stall.0 {
                self.stalls += 1;
            }
            stall.1
        } else {
            at
        }
    }

    fn queued_ms(&self, now: Instant) -> f64 {
        self.busy_until.saturating_duration_since(now).as_secs_f64() * 1000.0
    }
}

fn read_control(path: &PathBuf, base: &Settings) -> anyhow::Result<Settings> {
    let mut s = *base;
    for line in std::fs::read_to_string(path)?.lines() {
        s.apply(line)?;
    }
    Ok(s)
}

/// A socket that `rebind` can replace while the relay runs.
type Socket = Arc<Mutex<Arc<UdpSocket>>>;

/// Forwards packets arriving on `from` out of `out` to whatever `dest`
/// holds, through `pipe`.
fn forward(
    from: Socket,
    out: Socket,
    dest: Arc<Mutex<Option<SocketAddr>>>,
    // Where packets arriving on `from` came from is remembered here.
    source: Option<Arc<Mutex<Option<SocketAddr>>>>,
    settings: Arc<Mutex<Settings>>,
    pipe: Arc<Mutex<Pipe>>,
    down: bool,
) {
    let mut buf = vec![0u8; 65_536];
    loop {
        // Wait for a packet, but no longer than the next delivery.
        let wait = {
            let p = pipe.lock().unwrap();
            p.queue
                .front()
                .map(|(at, _)| at.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::from_millis(50))
                .clamp(Duration::from_micros(100), Duration::from_millis(50))
        };
        let from = from.lock().unwrap().clone();
        let _ = from.set_read_timeout(Some(wait));
        if let Ok((n, addr)) = from.recv_from(&mut buf) {
            if let Some(source) = &source {
                *source.lock().unwrap() = Some(addr);
            }
            let s = *settings.lock().unwrap();
            let link = if down { s.down } else { s.up };
            pipe.lock()
                .unwrap()
                .arrive(&link, buf[..n].to_vec(), Instant::now());
        }
        let now = Instant::now();
        let out = out.lock().unwrap().clone();
        let mut p = pipe.lock().unwrap();
        while p.queue.front().is_some_and(|(at, _)| *at <= now) {
            let (_, packet) = p.queue.pop_front().unwrap();
            if let Some(to) = *dest.lock().unwrap() {
                let _ = out.send_to(&packet, to);
                p.forwarded += packet.len() as u64;
            }
        }
    }
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let mut base = Settings::default();
    for line in &args.set {
        base.apply(line)?;
    }
    let settings = Arc::new(Mutex::new(base));
    let down = Arc::new(Mutex::new(Pipe::new(0x2545_f491_4f6c_dd1d)));
    let up = Arc::new(Mutex::new(Pipe::new(0x9e37_79b9_7f4a_7c15)));

    if !args.between.is_empty() {
        #[cfg(target_os = "linux")]
        {
            tun::start(&args, settings.clone(), down.clone(), up.clone())?;
            return report(&args, base, settings, None, down, up);
        }
        #[cfg(not(target_os = "linux"))]
        anyhow::bail!("--between works on Linux only");
    }
    let (listen, to) = (args.listen.unwrap(), args.to.unwrap());

    let viewer_side: Socket = Arc::new(Mutex::new(Arc::new(
        UdpSocket::bind(listen).context("cannot bind --listen")?,
    )));
    let any: SocketAddr = if to.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    let host_side: Socket = Arc::new(Mutex::new(Arc::new(UdpSocket::bind(any)?)));
    let viewer = Arc::new(Mutex::new(None));
    let host = Arc::new(Mutex::new(Some(to)));

    {
        let (from, out) = (viewer_side.clone(), host_side.clone());
        let (dest, source, s, pipe) = (host.clone(), viewer.clone(), settings.clone(), up.clone());
        std::thread::spawn(move || forward(from, out, dest, Some(source), s, pipe, false));
    }
    {
        let (from, out) = (host_side.clone(), viewer_side.clone());
        let (dest, s, pipe) = (viewer.clone(), settings.clone(), down.clone());
        std::thread::spawn(move || forward(from, out, dest, None, s, pipe, true));
    }
    eprintln!("relaying {listen} to {to}");
    report(&args, base, settings, Some((host_side, any)), down, up)
}

/// Reads the control file as it changes, and prints each second's numbers.
fn report(
    args: &Args,
    base: Settings,
    settings: Arc<Mutex<Settings>>,
    // The UDP relay's socket toward the host, which `rebind` replaces.
    rebinder: Option<(Socket, SocketAddr)>,
    down: Arc<Mutex<Pipe>>,
    up: Arc<Mutex<Pipe>>,
) -> anyhow::Result<()> {
    let mut stamp: Option<SystemTime> = None;
    let mut last = [[0u64; 5]; 2];
    let mut tick = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(path) = &args.control {
            let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            if changed.is_some() && changed != stamp {
                stamp = changed;
                match read_control(path, &base) {
                    Ok(s) => {
                        let mut current = settings.lock().unwrap();
                        if *current != s {
                            eprintln!("{} settings: {s:?}", unix_ms());
                            if let Some((host_side, any)) = &rebinder
                                && current.rebind != s.rebind
                            {
                                match UdpSocket::bind(any) {
                                    Ok(socket) => {
                                        eprintln!(
                                            "{} sending to the host from {:?}",
                                            unix_ms(),
                                            socket.local_addr()
                                        );
                                        *host_side.lock().unwrap() = Arc::new(socket);
                                    }
                                    Err(e) => eprintln!("rebind: {e}"),
                                }
                            }
                            *current = s;
                        }
                    }
                    Err(e) => eprintln!("control file: {e:#}"),
                }
            }
        }
        if tick.elapsed() >= Duration::from_secs(1) {
            let secs = tick.elapsed().as_secs_f64();
            tick = Instant::now();
            let now = Instant::now();
            let (d, u) = (down.lock().unwrap(), up.lock().unwrap());
            let line = |name: &str, p: &Pipe, [fwd, tail, lost, big, stalls]: [u64; 5]| {
                format!(
                    "{name} {:.0} kbit/s, {} tail-dropped, {} lost, {} too big, {} stalls, queue {:.0} ms, {} bytes",
                    (p.forwarded - fwd) as f64 * 8.0 / 1000.0 / secs,
                    p.tail_dropped - tail,
                    p.lost - lost,
                    p.too_big - big,
                    p.stalls - stalls,
                    p.queued_ms(now),
                    p.forwarded
                )
            };
            let prefix = if args.stamp {
                format!("{} ", unix_ms())
            } else {
                String::new()
            };
            eprintln!(
                "{prefix}{}; {}",
                line("down", &d, last[0]),
                line("up", &u, last[1])
            );
            last = [&d, &u].map(|p| [p.forwarded, p.tail_dropped, p.lost, p.too_big, p.stalls]);
        }
    }
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// The link between two network namespaces.
#[cfg(target_os = "linux")]
mod tun {
    use super::{Args, Pipe, Settings};
    use anyhow::{Context, bail};
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        path::Path,
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    /// `_IOW('T', 202, int)`, which the libc crate does not name.
    const TUNSETIFF: libc::c_ulong = 0x4004_54ca;

    /// Makes a TUN device called `name` inside the network namespace at
    /// `netns`. The calling thread is left in that namespace.
    fn open_in(netns: &Path, name: &str) -> anyhow::Result<OwnedFd> {
        let ns = File::open(netns).with_context(|| format!("cannot open {}", netns.display()))?;
        // SAFETY: setns with a namespace file this process opened; it only
        // moves the calling thread.
        if unsafe { libc::setns(ns.as_raw_fd(), libc::CLONE_NEWNET) } != 0 {
            bail!(
                "cannot enter {}: {}",
                netns.display(),
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: open with a constant, NUL-terminated path.
        let fd = unsafe { libc::open(c"/dev/net/tun".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            bail!(
                "cannot open /dev/net/tun: {}",
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: fd was just opened and is owned from here on.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: ifreq is plain data; zeroed is a valid value.
        let mut ifr: libc::ifreq = unsafe { std::mem::zeroed() };
        if name.len() >= ifr.ifr_name.len() {
            bail!("device name too long: {name}");
        }
        for (d, s) in ifr.ifr_name.iter_mut().zip(name.bytes()) {
            *d = s as libc::c_char;
        }
        ifr.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as libc::c_short;
        // SAFETY: TUNSETIFF reads an ifreq, which ifr is, for this fd.
        if unsafe { libc::ioctl(fd.as_raw_fd(), TUNSETIFF as _, &ifr) } != 0 {
            bail!(
                "cannot make {name} in {}: {}",
                netns.display(),
                std::io::Error::last_os_error()
            );
        }
        Ok(fd)
    }

    pub fn start(
        args: &Args,
        settings: Arc<Mutex<Settings>>,
        down: Arc<Mutex<Pipe>>,
        up: Arc<Mutex<Pipe>>,
    ) -> anyhow::Result<()> {
        let host = Arc::new(open_in(&args.between[0], &args.tun)?);
        let viewer = Arc::new(open_in(&args.between[1], &args.tun)?);
        for pipe in [&down, &up] {
            pipe.lock().unwrap().overhead = 0;
        }
        {
            let (from, to, s) = (host.clone(), viewer.clone(), settings.clone());
            std::thread::spawn(move || carry(&from, &to, s, down, true));
        }
        {
            let (from, to) = (viewer, host);
            std::thread::spawn(move || carry(&from, &to, settings, up, false));
        }
        eprintln!(
            "linking {} and {} through {}",
            args.between[0].display(),
            args.between[1].display(),
            args.tun
        );
        Ok(())
    }

    /// Carries packets read from `from` to `to` through `pipe`.
    fn carry(
        from: &OwnedFd,
        to: &OwnedFd,
        settings: Arc<Mutex<Settings>>,
        pipe: Arc<Mutex<Pipe>>,
        down: bool,
    ) {
        let mut buf = vec![0u8; 65_536];
        loop {
            let wait = {
                let p = pipe.lock().unwrap();
                p.queue
                    .front()
                    .map(|(at, _)| at.saturating_duration_since(Instant::now()))
                    .unwrap_or(Duration::from_millis(50))
                    .clamp(Duration::from_micros(100), Duration::from_millis(50))
            };
            let mut fd = libc::pollfd {
                fd: from.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // poll() counts whole milliseconds; under one, spin on a
            // non-blocking check instead of sleeping late.
            let ms = wait.as_millis() as i32;
            // SAFETY: one valid pollfd for an open descriptor.
            let ready = unsafe { libc::poll(&mut fd, 1, ms) } > 0;
            if ready {
                // SAFETY: reads into a buffer of its stated length.
                let n = unsafe { libc::read(from.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n > 0 {
                    let s = *settings.lock().unwrap();
                    let link = if down { s.down } else { s.up };
                    pipe.lock()
                        .unwrap()
                        .arrive(&link, buf[..n as usize].to_vec(), Instant::now());
                }
            } else if ms == 0 {
                std::thread::sleep(Duration::from_micros(50));
            }
            let now = Instant::now();
            let mut p = pipe.lock().unwrap();
            while p.queue.front().is_some_and(|(at, _)| *at <= now) {
                let (_, packet) = p.queue.pop_front().unwrap();
                // SAFETY: writes a whole packet from a live buffer.
                unsafe { libc::write(to.as_raw_fd(), packet.as_ptr().cast(), packet.len()) };
                p.forwarded += packet.len() as u64;
            }
        }
    }
}
