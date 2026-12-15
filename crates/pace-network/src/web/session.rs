//! One browser's WebTransport session on a finished QUIC connection: the
//! HTTP/3 said before it, its streams and datagrams told from HTTP/3's
//! own, and its end, both ways.
//!
//! A connection carries one session and nothing else. Everything up to its
//! answer is held to the time the listener gives a handshake; after it,
//! only a small task stays, which hands the session's streams to whoever
//! reads them ([`crate::Conn`]) and hears its end. Video, sound and
//! receiver reports go past that task: a datagram is the connection's
//! own, with the session's number in front.

use super::h3::{self, Bad, frame, uni};
use crate::NetError;
use bytes::{BufMut, Bytes, BytesMut};
use quinn::{Connection, ConnectionError, RecvStream, SendStream, VarInt};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

/// How long a stream has to say what it is, and the QUIC connection stays
/// after the session's end was said, for the browser to read it.
const STREAM_HEAD: Duration = Duration::from_secs(5);
const LINGER: Duration = Duration::from_millis(500);

/// Streams of the session that wait to be taken at most: the exchange, the
/// control stream and the input stream are all a guest has.
const WAITING: usize = 4;

/// Bytes a stream this computer reads past may carry, in all, until the
/// guest has proved its invite: what a browser says on field compression's
/// streams and on its control stream after its settings is a few bytes, or
/// none. A guest that proved one is held to no such count for the rest of
/// its visit, however long (`Web::proven`).
const PAST_MOST: u64 = 64 * 1024;

/// What a browser is told when the computer holds as many as it takes.
const BUSY: &[u8] =
    b"this computer has as many browsers connecting as it takes. Try again in a moment";

/// Frames of kinds nobody knows that may come before a stream's first.
const UNKNOWN_FRAMES: usize = 16;

/// Streams refused on one connection (a second request, a stream of no
/// session, one of a kind HTTP/3 has none of) before it is closed.
const REFUSED_MOST: u32 = 16;

/// How a task that reads one stream of the connection ended.
enum Done {
    Fine,
    /// The stream was refused.
    Refused,
    /// The connection is to be closed, with this.
    Bad(Bad),
}

/// What a caller must ask for to be given a session.
#[derive(Debug, Clone, Default)]
pub struct Admission {
    /// The pages that may ask, as their origins.
    pub origins: Vec<String>,
}

impl Admission {
    /// The status `request` is answered with: 200 opens the session.
    fn judge(&self, request: &h3::Request) -> u16 {
        // A browser says truthfully which page is asking, so a page that
        // is not the project's can't have a visitor's browser knock here.
        // Anything that is not a browser says what it likes, and gets
        // nothing by it: the invite is still to be proved.
        let known = |origin: &String| {
            self.origins
                .iter()
                .any(|known| known.eq_ignore_ascii_case(origin))
        };
        if !request.is_web_transport() {
            400
        } else if request.path != pace_protocol::guest::web::PATH {
            404
        } else if !request.origin.as_ref().is_some_and(known) {
            403
        } else {
            200
        }
    }
}

type Pair = (SendStream, RecvStream);

/// A session, shared by every clone of its [`crate::Conn`].
pub(crate) struct Web {
    /// What every datagram of the session starts with.
    mark: Vec<u8>,
    number: u64,
    streams: tokio::sync::Mutex<mpsc::Receiver<Pair>>,
    one_way: tokio::sync::Mutex<mpsc::Receiver<RecvStream>>,
    over: watch::Sender<Option<ConnectionError>>,
    /// The end this side chose, for the session's task to say.
    ending: mpsc::Sender<Vec<u8>>,
    /// Marked datagrams are written here, one behind another, so that a
    /// video fragment costs a copy and not an allocation.
    out: Mutex<BytesMut>,
    /// The certificates this browser's computer shows (`super::Door`).
    pub(crate) door: Arc<super::Door>,
    /// The SHA-256 of the one it showed this browser.
    pub(crate) certificate: [u8; 32],
    /// Set once the guest proved its invite: what is read past is no longer
    /// counted.
    proven: Arc<AtomicBool>,
}

fn refused(bad: Bad) -> NetError {
    NetError::Refused(format!("a browser at the guest port: {}", bad.why))
}

/// Why no session was opened, and whether it counts against the caller's
/// address (`crate::knocks`): it said something no browser says, or asked
/// from a page that is not the project's.
pub(crate) struct Unopened {
    pub e: NetError,
    pub strike: bool,
}

/// Opens the one session of a browser's connection. The caller bounds it
/// in time. A caller that asks for anything else is answered, and closed:
/// whatever ends here closes the connection, and every task that read one
/// of its streams ends with this future, dropped or not. `place` is its
/// place among the browsers its computer holds, kept as long as it is.
pub(crate) async fn open(
    conn: &Connection,
    door: Arc<super::Door>,
    certificate: [u8; 32],
    place: Option<super::Place>,
) -> Result<Arc<Web>, Unopened> {
    match opened(conn, door, certificate, place).await {
        Ok(web) => Ok(web),
        Err(Failed::Bad(why)) => {
            conn.close(why.code.into(), b"");
            Err(Unopened {
                e: refused(why),
                strike: true,
            })
        }
        Err(Failed::Asked(e)) => {
            conn.close(h3::code::NO_ERROR.into(), b"");
            Err(Unopened { e, strike: true })
        }
        Err(Failed::Net(e)) => {
            conn.close(h3::code::NO_ERROR.into(), b"");
            Err(Unopened { e, strike: false })
        }
        Err(Failed::Busy) => {
            conn.close(h3::code::NO_ERROR.into(), b"");
            Err(Unopened {
                e: NetError::Refused(
                    "a browser at the guest port: as many are here as are held".into(),
                ),
                strike: false,
            })
        }
    }
}

enum Failed {
    Bad(Bad),
    /// Answered with a refusal: a page that is not the project's, or a
    /// request for something else.
    Asked(NetError),
    Net(NetError),
    /// No place for it ([`super::Door::place`]): told so, and not struck.
    Busy,
}

impl From<Bad> for Failed {
    fn from(bad: Bad) -> Self {
        Self::Bad(bad)
    }
}

impl From<NetError> for Failed {
    fn from(e: NetError) -> Self {
        Self::Net(e)
    }
}

impl From<ConnectionError> for Failed {
    fn from(e: ConnectionError) -> Self {
        Self::Net(e.into())
    }
}

fn io(e: impl std::fmt::Display) -> NetError {
    NetError::Control(e.to_string())
}

/// What a stream turned out to be.
enum Heard {
    /// A frame of the caller's control stream: its settings. The rest of
    /// the stream is read past for as long as the connection lasts.
    Settings(Vec<u8>),
    /// A request, and the stream it is answered on.
    Request(Vec<u8>, SendStream, RecvStream),
}

async fn opened(
    conn: &Connection,
    door: Arc<super::Door>,
    certificate: [u8; 32],
    place: Option<super::Place>,
) -> Result<Arc<Web>, Failed> {
    // This end's control stream stays open as long as the connection.
    let mut control = conn.open_uni().await?;
    control.write_all(&h3::settings()).await.map_err(io)?;

    // Every stream's task is held here, and ends when this does unless the
    // session's task takes them on: a stream held by a task nobody keeps
    // would keep its connection open (quinn closes one nothing holds).
    let mut tasks = JoinSet::new();
    let proven = Arc::new(AtomicBool::new(false));
    let (heard_tx, mut heard) = mpsc::channel::<Result<Heard, Bad>>(4);
    let (settings, request) = {
        let mut settings = None;
        let mut request = None;
        loop {
            tokio::select! {
                stream = conn.accept_uni() => {
                    tasks.spawn(before_one_way(stream?, heard_tx.clone(), proven.clone()));
                }
                stream = conn.accept_bi(), if request.is_none() => {
                    let (send, recv) = stream?;
                    tasks.spawn(before(send, recv, heard_tx.clone()));
                }
                Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Ok(Done::Bad(bad)) = done {
                        return Err(bad.into());
                    }
                }
                Some(said) = heard.recv() => match said? {
                    Heard::Settings(body) => {
                        if settings.replace(body).is_some() {
                            return Err(Bad {
                                code: h3::code::FRAME_UNEXPECTED,
                                why: "it said its settings twice",
                            }
                            .into());
                        }
                    }
                    Heard::Request(body, send, recv) => request = Some((body, send, recv)),
                },
            }
            if settings.is_some() && request.is_some() {
                break (
                    settings.take().expect("heard"),
                    request.take().expect("heard"),
                );
            }
        }
    };
    if !h3::takes_datagrams(&settings)? {
        return Err(Bad {
            code: h3::code::MISSING_SETTINGS,
            why: "it takes no datagrams",
        }
        .into());
    }
    let (body, mut send, recv) = request;
    let asked = h3::request(&body)?;
    let status = door.admission().judge(&asked);
    if status == 200 && place.is_none() {
        // Room for none: said where the page can read it, as a session that
        // ends at once with the apps' code for a full computer (a browser
        // keeps an answer's status from its page).
        send.write_all(&h3::response(200)).await.map_err(io)?;
        let _ = send
            .write_all(&h3::close(pace_protocol::control::CLOSE_FULL, BUSY))
            .await;
        let _ = tokio::time::timeout(LINGER, conn.closed()).await;
        return Err(Failed::Busy);
    }
    send.write_all(&h3::response(status)).await.map_err(io)?;
    if status != 200 {
        // Not finished: see `run`, where a finished stream crashed Chrome.
        // Given a moment to read why, and then closed.
        let _ = tokio::time::timeout(LINGER, conn.closed()).await;
        return Err(Failed::Asked(NetError::Refused(format!(
            "a caller at the guest port asked for {} from {} and was answered {status}",
            pace_protocol::text::shown_within(&asked.path, 64),
            asked
                .origin
                .as_deref()
                .map_or("no page".into(), |o| pace_protocol::text::shown_within(
                    o, 64
                )),
        ))));
    }

    let number = VarInt::from(send.id()).into_inner();
    let mut mark = Vec::with_capacity(8);
    h3::put_number(&mut mark, number / 4);
    let (bi_tx, streams) = mpsc::channel(WAITING);
    let (uni_tx, one_way) = mpsc::channel(WAITING);
    let (ending, end_asked) = mpsc::channel(1);
    let place = place.expect("a session opens only with a place");
    let web = Arc::new(Web {
        mark,
        number,
        streams: streams.into(),
        one_way: one_way.into(),
        over: watch::Sender::new(None),
        ending,
        out: Mutex::default(),
        door,
        certificate,
        proven: proven.clone(),
    });
    // The task holds no clone of the session, so that a session everybody
    // let go of is closed (`Web`'s `Drop`), as a QUIC connection is.
    tokio::spawn(run(
        conn.clone(),
        web.over.clone(),
        number,
        Ends {
            control,
            send,
            recv,
            end_asked,
            tasks,
            place,
            proven,
        },
        (bi_tx, uni_tx),
    ));
    Ok(web)
}

/// A unidirectional stream before the session is open: the caller's
/// control stream, or one of the two that keep field compression's table,
/// which this computer never uses and reads past.
async fn before_one_way(
    mut recv: RecvStream,
    heard: mpsc::Sender<Result<Heard, Bad>>,
    proven: Arc<AtomicBool>,
) -> Done {
    // Never given up on in time, though it may say nothing for long: HTTP/3
    // has a browser end its connection when a stream it holds open is
    // stopped. QUIC's own count of streams bounds how many there are, and
    // `PAST_MOST` what each may carry.
    let Some(kind) = read_number(&mut recv).await else {
        return Done::Fine;
    };
    match kind {
        uni::CONTROL => {
            let said = read_frame(&mut recv, frame::SETTINGS, h3::MAX_SETTINGS).await;
            let Some(said) = said else {
                return Done::Fine;
            };
            if heard.send(said.map(Heard::Settings)).await.is_err() {
                return Done::Fine;
            }
            read_past(recv, proven).await
        }
        uni::QPACK_ENCODER | uni::QPACK_DECODER => read_past(recv, proven).await,
        _ => not_known(recv),
    }
}

/// A unidirectional stream of a kind this computer has no use for: a push
/// stream, which a client never opens, or one HTTP/3 has no name for.
/// Stopped, as RFC 9114 (section 6.2) allows, and counted.
fn not_known(mut recv: RecvStream) -> Done {
    let _ = recv.stop(VarInt::from(h3::code::STREAM_CREATION));
    Done::Refused
}

/// A bidirectional one: the request.
async fn before(
    send: SendStream,
    mut recv: RecvStream,
    heard: mpsc::Sender<Result<Heard, Bad>>,
) -> Done {
    if let Some(said) = read_frame(&mut recv, frame::HEADERS, h3::MAX_REQUEST).await {
        let _ = heard
            .send(said.map(|body| Heard::Request(body, send, recv)))
            .await;
    }
    Done::Fine
}

/// Reads a stream's bytes and keeps none, so that what a browser says on
/// its control streams does not fill them: up to `PAST_MOST` until the
/// guest has proved its invite, and past that the connection is closed.
async fn read_past(mut recv: RecvStream, proven: Arc<AtomicBool>) -> Done {
    let mut scratch = [0u8; 256];
    let mut read = 0u64;
    while let Ok(Some(n)) = recv.read(&mut scratch).await {
        read += n as u64;
        if read > PAST_MOST && !proven.load(Ordering::Relaxed) {
            return Done::Bad(Bad {
                code: h3::code::EXCESSIVE_LOAD,
                why: "it said more on a stream it uses for nothing than any browser does",
            });
        }
    }
    Done::Fine
}

/// Reads `length` bytes and keeps none.
async fn skip(recv: &mut RecvStream, mut length: u64) -> Option<()> {
    let mut scratch = [0u8; 256];
    while length > 0 {
        let n = length.min(scratch.len() as u64) as usize;
        recv.read_exact(&mut scratch[..n]).await.ok()?;
        length -= n as u64;
    }
    Some(())
}

async fn read_number(recv: &mut RecvStream) -> Option<u64> {
    let mut bytes = [0u8; 8];
    recv.read_exact(&mut bytes[..1]).await.ok()?;
    let length = 1usize << (bytes[0] >> 6);
    recv.read_exact(&mut bytes[1..length]).await.ok()?;
    h3::number(&bytes[..length]).map(|(value, _)| value)
}

/// The first frame of a stream, which must be of `kind` and no longer than
/// `most`; frames of kinds nobody knows are passed over, as HTTP/3 has it,
/// up to `UNKNOWN_FRAMES` of them and `most` bytes in all. `None` when the
/// stream or the connection ended first.
async fn read_frame(recv: &mut RecvStream, kind: u64, most: usize) -> Option<Result<Vec<u8>, Bad>> {
    let too_much = |why| {
        Some(Err(Bad {
            code: h3::code::EXCESSIVE_LOAD,
            why,
        }))
    };
    let (mut passed, mut frames) = (0u64, 0usize);
    loop {
        let named = read_number(recv).await?;
        let length = read_number(recv).await?;
        if named == kind {
            if length > most as u64 {
                return too_much("a frame longer than any honest one");
            }
            let mut body = vec![0u8; length as usize];
            recv.read_exact(&mut body).await.ok()?;
            return Some(Ok(body));
        }
        if matches!(
            named,
            frame::DATA | frame::HEADERS | frame::SETTINGS | frame::SESSION
        ) {
            return Some(Err(Bad {
                code: h3::code::FRAME_UNEXPECTED,
                why: "a frame where another belongs",
            }));
        }
        passed = passed.saturating_add(length);
        frames += 1;
        if passed > most as u64 || frames > UNKNOWN_FRAMES {
            return too_much("more frames of no known kind than any browser sends");
        }
        skip(recv, length).await?;
    }
}

/// What the session's task keeps of its connection.
struct Ends {
    control: SendStream,
    send: SendStream,
    recv: RecvStream,
    end_asked: mpsc::Receiver<Vec<u8>>,
    /// The tasks that read the connection's other streams: they end with
    /// this one.
    tasks: JoinSet<Done>,
    place: super::Place,
    proven: Arc<AtomicBool>,
}

/// The session's task: its streams handed on, and its end heard or said.
async fn run(
    conn: Connection,
    over: watch::Sender<Option<ConnectionError>>,
    number: u64,
    ends: Ends,
    (streams, one_way): (mpsc::Sender<Pair>, mpsc::Sender<RecvStream>),
) {
    let Ends {
        control,
        mut send,
        mut recv,
        mut end_asked,
        mut tasks,
        place,
        proven,
    } = ends;
    let (_control, _place) = (control, place);
    let mut refusals = 0u32;
    let mut capsules = h3::Capsules::default();
    let mut chunk = [0u8; 512];
    let end = |why: ConnectionError| {
        over.send_if_modified(|over| {
            let first = over.is_none();
            if first {
                *over = Some(why);
            }
            first
        })
    };
    loop {
        tokio::select! {
            why = conn.closed() => {
                end(left(why));
                return;
            }
            asked = end_asked.recv() => {
                // Said on the request's stream, and the connection closed
                // once the browser has it, or shortly whether it does or
                // not. The stream is never finished: Chrome 156 crashes
                // the page's whole process when it is (docs/web.md,
                // "Browsers"), and the connection's end ends it anyway.
                if let Some(capsule) = asked {
                    let said = async {
                        let _ = send.write_all(&capsule).await;
                        conn.closed().await;
                    };
                    let _ = tokio::time::timeout(LINGER, said).await;
                }
                conn.close(h3::code::NO_ERROR.into(), b"");
                return;
            }
            read = recv.read(&mut chunk) => {
                if proven.load(Ordering::Relaxed) {
                    capsules.uncounted();
                }
                let ended = match read {
                    Ok(Some(n)) => match capsules.push(&chunk[..n]) {
                        Ok(None) => continue,
                        Ok(Some(ended)) => ended,
                        Err(bad) => {
                            end(ConnectionError::LocallyClosed);
                            conn.close(bad.code.into(), b"");
                            return;
                        }
                    },
                    // Finished with no words: an end with none.
                    Ok(None) => (0, Vec::new()),
                    Err(_) => {
                        // The browser let go of the request: the page is
                        // gone. QUIC's own end, if that is what it was, says
                        // more.
                        let gone = tokio::time::timeout(LINGER, conn.closed()).await;
                        end(gone.map_or_else(|_| closed_by_page(0, Vec::new()), left));
                        conn.close(h3::code::NO_ERROR.into(), b"");
                        return;
                    }
                };
                end(closed_by_page(ended.0, ended.1));
                let _ = tokio::time::timeout(LINGER, conn.closed()).await;
                conn.close(h3::code::NO_ERROR.into(), b"");
                return;
            }
            stream = conn.accept_uni() => {
                let Ok(recv) = stream else { continue };
                tasks.spawn(after_one_way(recv, number, one_way.clone(), proven.clone()));
            }
            stream = conn.accept_bi() => {
                let Ok((send, recv)) = stream else { continue };
                tasks.spawn(after(send, recv, number, streams.clone()));
            }
            Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                let bad = match done {
                    Ok(Done::Bad(bad)) => bad,
                    Ok(Done::Refused) if refusals >= REFUSED_MOST => Bad {
                        code: h3::code::EXCESSIVE_LOAD,
                        why: "it opened more streams that were refused than any browser does",
                    },
                    Ok(Done::Refused) => {
                        refusals += 1;
                        continue;
                    }
                    _ => continue,
                };
                tracing::debug!("a browser's session closed: {}", bad.why);
                end(ConnectionError::LocallyClosed);
                conn.close(bad.code.into(), b"");
                return;
            }
        }
    }
}

/// The browser's end of the session, as the end of an app's connection
/// reads: the code and words its page gave.
fn closed_by_page(code: u32, reason: Vec<u8>) -> ConnectionError {
    ConnectionError::ApplicationClosed(quinn::ApplicationClose {
        error_code: code.into(),
        reason: reason.into(),
    })
}

/// A QUIC end seen from the session: a browser that closes a connection
/// gives HTTP/3's codes, which are not Pace Remote's and mean only that
/// the page went away.
fn left(why: ConnectionError) -> ConnectionError {
    match why {
        ConnectionError::ApplicationClosed(_) => closed_by_page(0, Vec::new()),
        other => other,
    }
}

/// A unidirectional stream once the session is open.
async fn after_one_way(
    mut recv: RecvStream,
    number: u64,
    to: mpsc::Sender<RecvStream>,
    proven: Arc<AtomicBool>,
) -> Done {
    // As before the session opened: field compression's streams may open
    // this late, and are read past, never stopped.
    let Some(kind) = read_number(&mut recv).await else {
        return Done::Fine;
    };
    match kind {
        uni::SESSION => {}
        uni::QPACK_ENCODER | uni::QPACK_DECODER => return read_past(recv, proven).await,
        _ => return not_known(recv),
    }
    match tokio::time::timeout(STREAM_HEAD, read_number(&mut recv)).await {
        Ok(Some(n)) if n == number => {
            let _ = to.send(recv).await;
            Done::Fine
        }
        _ => {
            let _ = recv.stop(VarInt::from(h3::code::REQUEST_REJECTED));
            Done::Refused
        }
    }
}

/// A bidirectional one: the session's, or a request too many.
async fn after(
    mut send: SendStream,
    mut recv: RecvStream,
    number: u64,
    to: mpsc::Sender<Pair>,
) -> Done {
    let head = async {
        let kind = read_number(&mut recv).await?;
        Some(kind == frame::SESSION && read_number(&mut recv).await? == number)
    };
    if let Ok(Some(true)) = tokio::time::timeout(STREAM_HEAD, head).await {
        let _ = to.send((send, recv)).await;
        Done::Fine
    } else {
        let code = VarInt::from(h3::code::REQUEST_REJECTED);
        let _ = send.reset(code);
        let _ = recv.stop(code);
        Done::Refused
    }
}

impl Web {
    /// How the session ended, once it has.
    pub fn close_reason(&self) -> Option<ConnectionError> {
        self.over.borrow().clone()
    }

    pub async fn closed(&self) -> ConnectionError {
        let mut over = self.over.subscribe();
        match over.wait_for(Option::is_some).await {
            Ok(over) => over.clone().expect("waited for"),
            Err(_) => ConnectionError::LocallyClosed,
        }
    }

    /// Ends the session from here: over at once for everything that uses
    /// it, and said to the browser behind it.
    pub fn close(&self, code: VarInt, reason: &[u8]) {
        let first = self.over.send_if_modified(|over| {
            let first = over.is_none();
            if first {
                *over = Some(ConnectionError::LocallyClosed);
            }
            first
        });
        if first {
            let code = u32::try_from(code.into_inner()).unwrap_or(u32::MAX);
            let _ = self.ending.try_send(h3::close(code, reason));
        }
    }

    pub async fn accept_bi(&self) -> Result<Pair, ConnectionError> {
        let mut streams = self.streams.lock().await;
        tokio::select! {
            biased;
            why = self.closed() => Err(why),
            Some(stream) = streams.recv() => Ok(stream),
        }
    }

    pub async fn accept_uni(&self) -> Result<RecvStream, ConnectionError> {
        let mut streams = self.one_way.lock().await;
        tokio::select! {
            biased;
            why = self.closed() => Err(why),
            Some(stream) = streams.recv() => Ok(stream),
        }
    }

    /// `datagram` with the session's number in front.
    pub fn marked(&self, datagram: &[u8]) -> Bytes {
        /// Room for some fifty fragments: taken again once they are sent.
        const ROOM: usize = 64 * 1024;
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let length = self.mark.len() + datagram.len();
        if out.capacity() < length {
            out.reserve(ROOM.max(length));
        }
        out.put_slice(&self.mark);
        out.put_slice(datagram);
        out.split().freeze()
    }

    /// The guest proved its invite: what it sends is no longer counted
    /// against the limits for callers that have not.
    pub fn proved(&self) {
        self.proven.store(true, Ordering::Relaxed);
    }

    pub fn mark_len(&self) -> usize {
        self.mark.len()
    }

    /// A datagram of this session without its number. `None` for another's.
    pub fn unmarked(&self, datagram: Bytes) -> Option<Bytes> {
        let (number, used) = h3::number(&datagram)?;
        (number == self.number / 4).then(|| datagram.slice(used..))
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        // Nobody holds it any more: ended as a dropped QUIC connection is.
        self.close(0u32.into(), b"");
    }
}
