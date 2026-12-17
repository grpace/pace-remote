//! Streams that carry clipboard content and files (`pace_protocol::share`):
//! opened below control and input in priority, with their messages read
//! and written here so both ends frame them the same way.

use pace_clipboard::{Promised, Source};
use pace_protocol::share::{Clip, ClipItem, ClipKind, MAX_CLIPBOARD, Share};
use std::{io, sync::Arc, time::Duration};

/// Priority of every sharing stream's sending half. Control and input
/// streams keep quinn's default of 0, so their data always leaves first;
/// video datagrams are written into each packet ahead of any stream data.
pub const PRIORITY: i32 = -10;

/// A viewing device's clipboard switch, which the sharing job of each of
/// its connections follows: on unless the person turned it off. With it
/// off, the device offers nothing and takes nothing, and its `Hello` says
/// so, so the host offers it nothing either.
pub struct ClipboardSwitch(tokio::sync::watch::Sender<bool>);

impl Default for ClipboardSwitch {
    fn default() -> Self {
        Self::new(true)
    }
}

impl ClipboardSwitch {
    /// A switch that starts on or off.
    pub fn new(on: bool) -> Self {
        Self(tokio::sync::watch::Sender::new(on))
    }

    /// Turns sharing the clipboard on or off.
    pub fn set(&self, on: bool) {
        self.0
            .send_if_modified(|was| std::mem::replace(was, on) != on);
    }

    /// Whether the clipboard is shared now.
    pub fn is_on(&self) -> bool {
        *self.0.borrow()
    }

    /// Follows the switch: its value now, and each change.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<bool> {
        self.0.subscribe()
    }
}

/// Opens a sharing stream.
pub async fn open(
    conn: &quinn::Connection,
) -> Result<(quinn::SendStream, quinn::RecvStream), quinn::ConnectionError> {
    let (send, recv) = conn.open_bi().await?;
    lower(&send);
    Ok((send, recv))
}

/// Puts the sending half of an accepted sharing stream below control and
/// input too.
pub fn lower(send: &quinn::SendStream) {
    let _ = send.set_priority(PRIORITY);
}

/// Sends one sharing message, framed.
pub async fn send(stream: &mut quinn::SendStream, msg: &Share) -> io::Result<()> {
    stream
        .write_all(&msg.encode())
        .await
        .map_err(io::Error::from)
}

/// Reads one message. `Ok(None)` when the peer finished the stream cleanly
/// between messages.
pub async fn recv(stream: &mut quinn::RecvStream) -> io::Result<Option<Share>> {
    let mut prefix = [0u8; 4];
    match stream.read_exact(&mut prefix).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(read_error(e)),
    }
    let len = Share::body_len(prefix).map_err(invalid)?;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await.map_err(read_error)?;
    Share::decode_body(&body).map(Some).map_err(invalid)
}

/// Reads exactly `len` raw bytes that follow a message.
///
/// The memory this takes grows with what has arrived, not with what was
/// announced: `len` is the peer's word, read from a header of a few
/// bytes, and a buffer of that size made before any content came let a
/// peer hold megabytes here for the price of the header.
pub async fn recv_bytes(stream: &mut quinn::RecvStream, len: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    recv_bytes_into(stream, len, &mut out).await?;
    Ok(out)
}

/// [`recv_bytes`], into a buffer the caller keeps: after an error or a
/// time limit it holds what had arrived, and no more room than that
/// needed.
pub async fn recv_bytes_into(
    stream: &mut quinn::RecvStream,
    len: u64,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    let len = usize::try_from(len).map_err(invalid)?;
    out.clear();
    while out.len() < len {
        match stream
            .read_chunk(len - out.len(), true)
            .await
            .map_err(io::Error::from)?
        {
            Some(chunk) => out.extend_from_slice(&chunk.bytes),
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the other side stopped in the middle",
                ));
            }
        }
    }
    Ok(())
}

/// How long a fetch of `items` may take before it is given up: ten
/// seconds, and a second more for every 128 KiB the offer named, which is
/// the pace of a link of one megabit a second. A clipboard of a few lines
/// has ten seconds; the largest item there can be (32 MiB), four and a
/// half minutes.
pub fn fetch_time(items: &[ClipItem]) -> Duration {
    let named: u64 = wanted(items).iter().map(|i| i.size).sum();
    FETCH_BASE + Duration::from_secs(named / (128 << 10))
}

/// The part of [`fetch_time`] every fetch has.
pub const FETCH_BASE: Duration = Duration::from_secs(10);

/// The items of an offer that are fetched: each kind once (the first the
/// offer lists), and only what is within the size limit.
fn wanted(items: &[ClipItem]) -> Vec<ClipItem> {
    let mut wanted: Vec<ClipItem> = Vec::new();
    for item in items {
        let fits = item.size > 0 && item.size <= MAX_CLIPBOARD;
        if fits && !wanted.iter().any(|w| w.kind == item.kind) {
            wanted.push(*item);
        }
    }
    wanted
}

/// The one clipboard fetch a session has in progress.
///
/// Every offer a peer sends is a few bytes. Were each to start a fetch
/// of its own that nothing ended, a peer that offered again and again,
/// and then answered each fetch with a size and no content, would hold a
/// task, a stream and that size in memory for every offer it had made.
/// Here a newer offer ends the fetch of the older one, which was not
/// going to be used anyway, and each fetch has a time limit
/// ([`fetch_time`]).
pub struct Fetching {
    running: Option<tokio::task::AbortHandle>,
    base: Duration,
}

impl Default for Fetching {
    fn default() -> Self {
        Self {
            running: None,
            base: FETCH_BASE,
        }
    }
}

impl Fetching {
    /// With another base than [`FETCH_BASE`], for a test that cannot wait
    /// ten seconds.
    #[doc(hidden)]
    pub fn within(base: Duration) -> Self {
        Self {
            running: None,
            base,
        }
    }

    /// Takes the offer `serial`: ends the fetch still in progress, if
    /// there is one, and fetches this one. `done` is given the content
    /// when it arrived whole and in time, and is not called otherwise.
    pub fn take<F>(&mut self, conn: &quinn::Connection, serial: u64, items: Vec<ClipItem>, done: F)
    where
        F: FnOnce(Clip) + Send + 'static,
    {
        self.stop();
        let conn = conn.clone();
        let limit = fetch_time(&items) - FETCH_BASE + self.base;
        let fetch = tokio::spawn(async move {
            match tokio::time::timeout(limit, fetch(&conn, serial, &items)).await {
                // What is done with it (it is put on this machine's
                // clipboard, after a look through all of it) is not for
                // the thread a session's connection runs on.
                Ok(Ok(Some(clip))) => {
                    let _ = tokio::task::spawn_blocking(move || done(clip)).await;
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => tracing::debug!("could not fetch the other side's clipboard: {e}"),
                Err(_) => tracing::debug!(
                    "gave up fetching the other side's clipboard after {} s",
                    limit.as_secs()
                ),
            }
        });
        self.running = Some(fetch.abort_handle());
    }

    /// Ends the fetch in progress, if there is one: its content is no
    /// longer wanted.
    pub fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }
}

/// Content this big is looked through on another thread than the
/// caller's, which may be the one a session's connection runs on:
/// megabytes take milliseconds.
const BIG: usize = 256 * 1024;

/// Fetched text as a string, or nothing if it is not UTF-8.
async fn text_of(bytes: Vec<u8>) -> Option<String> {
    if bytes.len() < BIG {
        return String::from_utf8(bytes).ok();
    }
    tokio::task::spawn_blocking(move || String::from_utf8(bytes).ok())
        .await
        .ok()
        .flatten()
}

/// A clip with its digest ([`Clip::digest`]), worked out off the
/// caller's thread when there is a lot of it.
pub async fn digested<C>(clip: C) -> (C, u64)
where
    C: std::ops::Deref<Target = Clip> + Send + 'static,
{
    let size = clip.text.as_ref().map_or(0, String::len) + clip.png.as_ref().map_or(0, Vec::len);
    if size < BIG {
        let digest = clip.digest();
        return (clip, digest);
    }
    let big = tokio::task::spawn_blocking(move || {
        let digest = clip.digest();
        (clip, digest)
    });
    big.await.expect("a digest does not panic")
}

impl Drop for Fetching {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A copy larger than this, in all its kinds, is claimed and fetched when
/// something pastes. One this small is fetched at once: it costs less than
/// a frame of video, a paste of it needs no round trip, and it stays
/// pasteable here after the session ends, which is what a person expects
/// of a line of text copied before closing the window.
pub const CLAIM_FROM: u64 = 256 << 10;

/// Whether this offer waits for a paste rather than being fetched now.
pub fn worth_claiming(items: &[ClipItem]) -> bool {
    wanted(items).iter().map(|i| i.size).sum::<u64>() > CLAIM_FROM
}

/// A peer's offer as a claim's content: each kind is fetched from the peer
/// the first time something here pastes it.
struct FromPeer {
    conn: quinn::Connection,
    runtime: tokio::runtime::Handle,
    serial: u64,
    items: Vec<ClipItem>,
    stopped: tokio::sync::watch::Receiver<bool>,
    failed: Box<dyn Fn(&str) + Send + Sync>,
}

impl Source for FromPeer {
    fn fetch(&self, kind: ClipKind) -> Result<Vec<u8>, String> {
        let item = wanted(&self.items)
            .into_iter()
            .find(|i| i.kind == kind)
            .ok_or("the other side didn't offer that kind of content")?;
        let one = [item];
        let limit = fetch_time(&one);
        let mut stopped = self.stopped.clone();
        let fetched = self.runtime.block_on(async {
            tokio::select! {
                got = tokio::time::timeout(limit, fetch(&self.conn, self.serial, &one)) => got,
                _ = stopped.wait_for(|stop| *stop) => Ok(Ok(None)),
            }
        });
        let clip = match fetched {
            Ok(Ok(Some(clip))) => clip,
            Ok(Ok(None)) => return Err("the other side no longer holds that copy".to_owned()),
            Ok(Err(e)) => return Err(format!("the connection failed: {e}")),
            Err(_) => {
                return Err(format!(
                    "it didn't arrive within {} seconds",
                    limit.as_secs()
                ));
            }
        };
        clip.bytes(kind)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| "the other side sent none of it".to_owned())
    }

    fn failed(&self, why: &str) {
        (self.failed)(why);
    }
}

/// The claim a session has made on this machine's clipboard: a newer
/// offer ends a fetch of the older one still under way, as with
/// [`Fetching`].
#[derive(Default)]
pub struct Claims(Option<tokio::sync::watch::Sender<bool>>);

impl Claims {
    /// The content of the offer `serial`, to claim the clipboard with.
    /// `failed` hears why, when a paste could not be given it. Called on
    /// the session's runtime.
    pub fn make(
        &mut self,
        conn: &quinn::Connection,
        serial: u64,
        items: Vec<ClipItem>,
        failed: impl Fn(&str) + Send + Sync + 'static,
    ) -> Arc<Promised> {
        self.stop();
        let (stop, stopped) = tokio::sync::watch::channel(false);
        self.0 = Some(stop);
        let offered = items.clone();
        Promised::new(
            wanted(&offered),
            FromPeer {
                conn: conn.clone(),
                runtime: tokio::runtime::Handle::current(),
                serial,
                items,
                stopped,
                failed: Box::new(failed),
            },
        )
    }

    /// Ends a fetch of the last claim still under way.
    pub fn stop(&mut self) {
        if let Some(stop) = self.0.take() {
            let _ = stop.send(true);
        }
    }
}

impl Drop for Claims {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Fetches the offer `serial` from the peer that made it: the kinds among
/// `items` within the size limit. `None` when the peer no longer holds it.
///
/// The answer is held to the offer: a kind once, no kind that was not
/// asked for, and no more of it than the offer said there was. Callers
/// go through [`Fetching`], which adds one fetch at a time and a time
/// limit.
pub async fn fetch(
    conn: &quinn::Connection,
    serial: u64,
    items: &[ClipItem],
) -> io::Result<Option<Clip>> {
    let wanted = wanted(items);
    let kinds: Vec<ClipKind> = wanted.iter().map(|i| i.kind).collect();
    if kinds.is_empty() {
        return Ok(None);
    }
    let (mut send, mut answer) = open(conn).await?;
    self::send(
        &mut send,
        &Share::ClipboardFetch {
            serial,
            kinds: kinds.clone(),
        },
    )
    .await?;
    let _ = send.finish();
    let mut clip = Clip::default();
    let mut taken: Vec<ClipKind> = Vec::new();
    loop {
        match recv(&mut answer).await? {
            None => break,
            Some(Share::ClipboardGone) => return Ok(None),
            Some(Share::ClipboardData { kind, size }) => {
                let offered = wanted.iter().find(|i| i.kind == kind).map(|i| i.size);
                let refusal = match offered {
                    None => Some("the peer sent clipboard content that wasn't asked for"),
                    Some(_) if taken.contains(&kind) => {
                        Some("the peer sent the same kind of clipboard content twice")
                    }
                    Some(offered) if size > offered => {
                        Some("the peer sent more clipboard content than it offered")
                    }
                    Some(_) => None,
                };
                if let Some(why) = refusal {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, why));
                }
                taken.push(kind);
                let bytes = recv_bytes(&mut answer, size).await?;
                match kind {
                    // Text that is not UTF-8 is dropped rather than mangled.
                    ClipKind::Text => clip.text = text_of(bytes).await,
                    ClipKind::Png => clip.png = Some(bytes),
                }
            }
            Some(other) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unexpected answer to a clipboard fetch: {other:?}"),
                ));
            }
        }
    }
    if let Some(why) = clip
        .png
        .as_deref()
        .and_then(pace_protocol::share::png_refusal)
    {
        tracing::warn!("refused the clipboard image the peer copied: {why}");
    }
    let clip = clip.within_limits();
    Ok((!clip.is_empty()).then_some(clip))
}

/// Answers a fetch with the kinds asked for from `held`, the content the
/// fetch's offer named, or with `ClipboardGone` when that is no longer held.
/// A kind is sent once, however often the fetch names it.
pub async fn answer_fetch(
    send: &mut quinn::SendStream,
    kinds: &[ClipKind],
    held: Option<&Clip>,
) -> io::Result<()> {
    let Some(clip) = held else {
        self::send(send, &Share::ClipboardGone).await?;
        let _ = send.finish();
        return Ok(());
    };
    let mut sent: Vec<ClipKind> = Vec::new();
    for &kind in kinds {
        if sent.contains(&kind) {
            continue;
        }
        sent.push(kind);
        if let Some(bytes) = clip.bytes(kind) {
            let size = bytes.len() as u64;
            self::send(send, &Share::ClipboardData { kind, size }).await?;
            send.write_all(bytes).await.map_err(io::Error::from)?;
        }
    }
    let _ = send.finish();
    Ok(())
}

fn read_error(e: quinn::ReadExactError) -> io::Error {
    match e {
        quinn::ReadExactError::FinishedEarly(_) => io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the other side stopped in the middle",
        ),
        quinn::ReadExactError::ReadError(e) => e.into(),
    }
}

fn invalid(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// Paces a file upload so it gives way on a slow uplink. Stream priority
/// orders what leaves this device, but once packets are in the network the
/// uplink's queue is shared: a file sent as fast as QUIC allows fills it,
/// and every key, click and acknowledgement then waits behind seconds of
/// file (measured: clicks took 335 ms instead of 100 on a 2 Mb/s link).
/// So the upload is metered by the queue it causes, as LEDBAT meters a
/// background transfer: the round trip over its floor. It speeds up while
/// that stays under [`UploadBrake::QUEUE`] and slows down above it, by as
/// much as it is off, so it settles where the queue is about that long.
///
/// A looser meter is felt: holding the rate with a queue of 30 to 60 ms,
/// slowing only past that, and going half again faster every tenth of a
/// second under 15 ms, a click over a 20 Mb/s uplink with a 40 ms round
/// trip shows in 135 ms at the median, and one in ten takes 245, where
/// they take 66 and 80 with no upload (measured).
pub struct UploadBrake {
    /// Bytes a second allowed now.
    rate: f64,
    tokens: f64,
    last: std::time::Instant,
    checked: std::time::Instant,
}

impl Default for UploadBrake {
    fn default() -> Self {
        let now = std::time::Instant::now();
        Self {
            rate: 1e6,
            tokens: 0.0,
            last: now,
            checked: now,
        }
    }
}

impl UploadBrake {
    /// The most written in one go.
    pub const SLICE: usize = 16 << 10;

    /// The queue an upload may hold in front of this device's input, as
    /// the round trip over its floor: what a key or a click then waits,
    /// at most. The round trip also carries the video's own queue on the
    /// way down, which its host keeps under this, so an upload beside a
    /// busy picture is only slower.
    const QUEUE: std::time::Duration = std::time::Duration::from_millis(15);

    /// How much the rate moves in a tenth of a second when the queue is
    /// as far off as it gets: a quarter, so an upload doubles in a third
    /// of a second while nothing queues.
    const STEP: f64 = 0.25;

    /// How much to write in one go now: what 5 ms at the rate comes to,
    /// a packet at least, so that on a slow uplink a write is never many
    /// milliseconds of queue by itself (16 KiB is 64 ms at 2 Mb/s).
    pub fn slice(&self) -> usize {
        ((self.rate * 0.005) as usize).clamp(1200, Self::SLICE)
    }

    /// Waits until `bytes` may be written.
    pub async fn admit(&mut self, conn: &quinn::Connection, bytes: usize) {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        if now - self.checked >= Duration::from_millis(100) {
            self.checked = now;
            let path = conn.stats().path;
            let queue = path.rtt.saturating_sub(path.min_rtt);
            self.rate = Self::steer(self.rate, queue);
        }
        let burst = (self.rate * 0.02).max(Self::SLICE as f64);
        self.tokens = (self.tokens + self.rate * (now - self.last).as_secs_f64()).min(burst);
        self.last = now;
        self.tokens -= bytes as f64;
        if self.tokens < 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(-self.tokens / self.rate)).await;
        }
    }

    /// The rate for the next tenth of a second, given the queue now.
    fn steer(rate: f64, queue: std::time::Duration) -> f64 {
        let off = 1.0 - queue.as_secs_f64() / Self::QUEUE.as_secs_f64();
        (rate * (1.0 + Self::STEP * off.clamp(-1.0, 1.0))).clamp(16e3, 4e9)
    }
}
