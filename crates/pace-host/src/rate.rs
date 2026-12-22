//! Rate control: how many bits a second the session sends, and how they
//! are spent.
//!
//! Two pure parts, run off the frame path about ten times a second by the
//! session's steering task (`crate::steer`):
//!
//! - [`Controller`] owns one number, the target bitrate for everything the
//!   session sends (video, its parity and sound), between a floor and the
//!   cap agreed at connect. It is delay-based, in the manner of Google
//!   Congestion Control and SCReAM: it backs off when the one-way delay to
//!   the viewer shows a queue building, before packets are lost, and probes
//!   upward slowly when the path is clear. Loss is a second signal: alone,
//!   and moderate, it is parity's business, not the rate's.
//! - [`Ladder`] spends the target: the encoder's bitrate, the parity
//!   share, then the frame rate and, where the host can scale cheaply, the
//!   picture's size, each step with hysteresis so it does not flap. It
//!   also keeps within what the viewer's decoder shows
//!   ([`decoder::DecoderGauge`]) and what this computer's own encoder
//!   makes ([`host::HostGauge`]), which have nothing to do with the path.
//!
//! Both take plain numbers and a clock reading, so tests drive them with
//! simulated paths (see the tests at the end).

use pace_protocol::control::GivesUp;
use std::{collections::VecDeque, time::Duration};

pub mod decoder;
pub mod host;

/// The rate a session starts at when nothing is known about the path. A
/// reconnect starts lower when its viewer's last session ended lower
/// (`crate::steer`), never higher: the path may have changed.
pub const START_KBPS: u32 = 4_000;
/// The most a session starts at when the viewer said its link is metered:
/// a phone on cellular pays for the first second's climb too.
pub const METERED_START_KBPS: u32 = 2_000;

/// How fast the target climbs at the start of a session while the viewer's
/// reports show the queue empty (under `STARTUP_EMPTY_MS`): sixteenfold a
/// second, 4 Mb/s to 20 in about 0.6 seconds. With a little queue it
/// doubles a second, and it stops at the first sign of a real one. A
/// viewer that sends no reports gets the round trip's slower signal, and
/// a doubling a second.
const STARTUP_GROWTH: f64 = 16.0;
const STARTUP_GROWTH_SLOW: f64 = 2.0;
const STARTUP_EMPTY_MS: f64 = 5.0;
/// The target stays within this many times the most the viewer has been
/// seen receiving (`PROVEN_SECONDS`): the delay shows a queue only a
/// report later, and what the path has carried bounds the overshoot when
/// the screen turns busy. While the screen uses the target the climb also
/// stays within this many times what the viewer last reported receiving.
const STARTUP_AHEAD: f64 = 1.5;
/// How long what the viewer received is remembered as proof of what the
/// path carries. Short enough to forget a path that got slower without an
/// outage; a probe proves it again before it is forgotten.
const PROVEN_SECONDS: u64 = 120;
/// Probes: while the screen sends little, a short burst at the bound
/// proves the path carries it (the bound then rises half again), so a
/// fast path is ready for the next scroll at its full rate. A probe lasts
/// `PROBE_LEN`, its reports are read until `PROBE_READ` after it started,
/// and the next waits `PROBE_GAP` after that. One that gets less than
/// `PROBE_SHORT` of its rate through twice running has found the path's
/// limit, and probing upward stops there.
const PROBE_LEN: Duration = Duration::from_millis(200);
const PROBE_READ: Duration = Duration::from_millis(450);
const PROBE_GAP: Duration = Duration::from_millis(500);
const PROBE_SHORT: f64 = 0.7;
/// After an outage the target was held, and the first reports cover the
/// keyframe's arrival only in part: the proof binds again this long after
/// the first video, from what the reports since have shown. Until then the
/// delay and the frames' trains watch the path.
const PROOF_AFTER_OUTAGE: Duration = Duration::from_millis(500);
/// At a session's start, likewise: before the first frame arrives the
/// viewer has received only the start probe, if anything, and the first
/// report with video covers the first keyframe's arrival only in part.
/// Bound by those, the first tick cut a 5 Mb/s path's start to 0.6 to
/// 0.8 Mb/s. The proof binds two reports after the first video.
const PROOF_AFTER_START: Duration = Duration::from_millis(200);
/// A proof this old is proven again, at its own rate, by a probe.
const PROBE_REFRESH: u64 = 100;
/// At the start, before the path has shown a limit, probes begin with the
/// first frames: the screen counts as sending little when its last
/// `STARTUP_QUIET` sent under half the target (not the last second, which
/// holds the first keyframe for a second; the climb judges a busy screen
/// the same way), the queue must be empty (under `STARTUP_EMPTY_MS`, not
/// just low), and the next probe follows as soon as the last one is read,
/// with no `PROBE_GAP`. Each probe is still at the bound, half again what
/// the path has carried, so a still first picture sharpens sooner, on
/// evidence, and a slow path is found as before.
const STARTUP_QUIET: f64 = 0.25;

/// A queue this long in front of the viewer means the path is overused.
const QUEUE_HIGH_MS: f64 = 40.0;
/// At a limit the path has shown twice running, with a busy screen: the
/// queue past this, persisting, is enough to cut. The stream itself is
/// what builds a queue there, so waiting for `QUEUE_HIGH_MS` only lets
/// every climb past the limit cost 40 ms of delay before it is undone.
const QUEUE_AT_LIMIT_MS: f64 = 20.0;
/// Two cuts whose delivered rates are within this share of each other
/// found the same limit.
const SAME_LIMIT: f64 = 0.15;
/// Below this the path counts as clear and the rate may rise.
const QUEUE_LOW_MS: f64 = 12.0;
/// A queue growing this fast (ms per second) counts as overuse once it is
/// past `QUEUE_RISING_MS`, before it reaches `QUEUE_HIGH_MS`.
const SLOPE_HIGH: f64 = 60.0;
const QUEUE_RISING_MS: f64 = 15.0;
/// Loss above this share is the link failing, whatever the delay says.
const LOSS_HEAVY: f64 = 0.2;
/// A cut for loss alone (the queue is empty) is a question put to the
/// path: is the rate what loses the packets? It is asked of a stream that
/// uses its target, since only then does a cut lower what is sent, and
/// read `LOSS_JUDGED` later: with the loss under `LOSS_ANSWERED` of what it
/// was, the rate was the cause (a link that drops what it cannot carry
/// without queueing it), and what got through is the path's limit.
/// Otherwise the loss is the radio's own: the target goes back where it
/// was, and that loss is parity's business, not the rate's, until it is
/// under `LOSS_CLEAR`. Undone as a queue's cut is (`maybe_undo`), a cut
/// for loss came back 200 ms later, every 200 ms, for as long as the loss
/// lasted; cut again each time it was not, a stream on a radio losing a
/// quarter of its packets went to the floor and stayed.
const LOSS_JUDGED: Duration = Duration::from_secs(1);
const LOSS_ANSWERED: f64 = 0.75;
const LOSS_CLEAR: f64 = 0.1;
/// The most one cut takes off the target, as the share left, unless the
/// path itself showed the rate: trains that agree, or a stream that used
/// its target and was sent `SHOWN_OVER` times what arrived or more. A
/// screen that sends little received what it was sent, which says what
/// the path carries at least; cut to 0.85 of that, a game's quiet moment
/// took a 20 Mb/s target to 425 kb/s in one step. Such a cut teaches no
/// limit either, so the target is back as soon as the queue is gone.
const CUT_MOST: f64 = 0.5;
const SHOWN_OVER: f64 = 1.2;
/// Without a report for this long, the link is taken to be down: the rate
/// is held, not lowered, so it is not stuck low when the link returns.
const OUTAGE: Duration = Duration::from_secs(1);
/// After a shorter outage (`Tick::outage_ended`), loss and the delay are
/// not read for two round trips and this long: QUIC declares what was sent
/// into it lost in one batch, and what waited through it arrives late.
/// Read, a 150 ms outage every 3 s cut a 5 Mb/s stream to the 300 kb/s
/// floor for seconds.
const AFTER_SHORT_OUTAGE: Duration = Duration::from_millis(300);
/// Data on its way this long (or two round trips, if more) with nothing
/// acknowledged: the link is not carrying anything (a stall, an outage
/// beginning), so frames waiting in the host say nothing about the target.
const SILENT: Duration = Duration::from_millis(100);
/// A viewer that has sent no report this long into a session sends none:
/// the round trip stands in for the delay. A viewer reports from its
/// hello on, ten times a second, so its first report is here within a
/// round trip of the session's start; waiting 2 s for it left a viewer
/// that never reports climbing from 4 Mb/s to 16 with no signal read.
const NO_REPORTS_YET: Duration = Duration::from_millis(500);
/// So does a viewer whose reports stopped this long ago while it went on
/// acknowledging what it is sent (in `ACKED_TICKS` ticks since the last
/// report): its link carries, so this is no outage, and a rate held for
/// one would answer to nothing.
const NO_REPORTS: Duration = Duration::from_secs(2);
const ACKED_TICKS: u32 = 10;
/// How far back the lowest delay is remembered: the path's own delay, with
/// no queue. Short enough to follow a new path after a handover.
const BASELINE_SECONDS: usize = 10;
/// Delay samples the trend is fitted over (about a second).
const TREND_SAMPLES: usize = 10;
/// A queue counts only when this many delay samples in a row show one
/// (past `QUEUE_RISING_MS`), and all but the first of them a long one (past
/// `QUEUE_HIGH_MS`) or the trend a fast rise (`SLOPE_HIGH`). On Wi-Fi a
/// single frame can arrive tens of milliseconds late with no queue behind
/// it (the radio held it, then sent what it held at once); a queue that the
/// stream itself builds is still there at the next report, and was already
/// growing at the one before. While the screen sends well under the
/// target, one sample more: such a stream cannot fill a path quickly, and
/// its samples are few, so a late one weighs more.
const PERSIST: usize = 2;
const PERSIST_LIGHT: usize = 3;
/// A cut is undone when, within `UNDO_WITHIN`, the queue reads under
/// `QUEUE_LOW_MS` this many samples in a row while the screen sent less
/// than the lowered target all along: the cut did not change what was
/// sent, so it is not what emptied the queue.
const UNDO_SAMPLES: u8 = 2;
const UNDO_WITHIN: Duration = Duration::from_secs(3);

/// Trains (`pace_protocol::report`): each frame of several datagrams leaves
/// the host as a burst, so a link slower than the burst spreads it, and the
/// viewer reports how fast the frames' datagrams arrived. On a path that
/// limits the stream, that is the path's rate, report after report, at no
/// cost in traffic or delay; on any other path it is only "at least this",
/// and jitter or a radio's stalls scatter it. So readings count as the
/// path's rate when the last `TRAIN_AGREE` of them, no older than
/// `TRAIN_FRESH`, are within `TRAIN_SPREAD` of each other and under
/// `TRAIN_BINDING` times the target (the host's bursts leave at twice the
/// target or faster, so a reading under that was shaped by the path, not by
/// the host). Then the stream holds at `TRAIN_CRUISE` of it: under the
/// limit, with no climb past it to find it again and no queue. What is
/// held there is what the host sends, not the target: parity and headers
/// come on top of the encoder's bitrate, and an encoder on a busy picture
/// sends more than it was asked (`spend`). At 0.93 a clean 5 Mb/s path
/// stood in a 35 to 50 ms queue about a second in every twenty: frames
/// are not all one size, a link 93% used has no room to drain a large
/// one before the next, and a viewer that reads its datagrams late reads
/// its trains 5 to 35% fast, which put the stream at the link's own rate.
const TRAIN_AGREE: usize = 3;
const TRAIN_KEPT: usize = 5;
const TRAIN_FRESH: Duration = Duration::from_millis(1000);
const TRAIN_SPREAD: f64 = 1.3;
const TRAIN_BINDING: f64 = 1.5;
const TRAIN_CRUISE: f64 = 0.85;
/// A path held at the trains' rate keeps `TRAIN_CRUISE` of it in reserve
/// for frames larger than their share, and for a viewer that reads its
/// datagrams late (5 to 35% fast). But a path whose queue stays empty
/// while those readings agree closely is not hiding one: the cruise then
/// climbs to `CRUISE_MOST` after `CRUISE_HOLD`, at `CRUISE_CLIMB` a
/// second, and drops straight back to `TRAIN_CRUISE` at the first queue
/// or loss. On a 20 Mb/s path 0.93 ran with no queue in the lab, and the
/// climb is how it is taken only where the readings show it is safe.
const CRUISE_MOST: f64 = 0.93;
const CRUISE_AGREE: f64 = 1.15;
const CRUISE_HOLD: Duration = Duration::from_secs(1);
const CRUISE_CLIMB: f64 = 0.02;
/// A queue under this is empty (the reports' floor was subtracted, so
/// this is the reading's own noise): the path has room it is not using.
const CRUISE_EMPTY_MS: f64 = 5.0;
/// The most the host is taken to send for each kilobit of target.
const SPEND_MOST: f64 = 1.4;
/// A path that the trains showed to be the limit got faster when
/// `TRAIN_AGREE` readings in a row are this many times that limit or more:
/// the limit is forgotten and the target climbs as at the start, within
/// what each new reading shows.
const TRAIN_FASTER: f64 = 1.25;
/// A release that was wrong shows at once: the climb queues, and the cut
/// that follows within `RELEASE_JUDGED` finds the old limit again (within
/// `SAME_LIMIT`). Then the trains read too fast on this path (a viewer
/// that reads its datagrams in batches, a hop that clumps them), and no
/// limit is released on their word for `RELEASE_DISTRUST`; the careful
/// climb past it still finds a path that really got faster.
const RELEASE_JUDGED: Duration = Duration::from_secs(5);
const RELEASE_DISTRUST: Duration = Duration::from_secs(60);

/// A train says what the path carries only as finely as the radio lets
/// it: a light screen's frame at 120 a second is five datagrams, and a few
/// milliseconds between two of them, which is a radio's slots and no
/// queue, read as 5 to 10 Mb/s on a path that carries hundreds. Those
/// readings agree with each other as well as a slow path's do. So a train
/// binds the target only where the stream itself comes near it, within
/// this many times what the host sends; or where a burst says the same.
const TRAIN_USED: f64 = 1.3;
/// A burst: datagrams no viewer shows, sent at once, as many as the rate
/// in question carries in this long, between these many. Long enough that
/// what a radio puts between two datagrams is small beside it, and on a
/// path that really is that slow, a queue of as long, once.
pub const BURST_LEN: Duration = Duration::from_millis(40);
pub const BURST_DATAGRAMS: (u32, u32) = (8, 32);
/// A burst that nothing answered by then was lost.
const BURST_LOST: Duration = Duration::from_millis(1000);
/// How long what a burst read stands for the trains of a light screen.
const BURST_STANDS: Duration = Duration::from_secs(30);
/// A limit is asked about again this long after it was found, and each
/// time it stands, after twice as long, up to `RECHECK_MOST`. Without it a
/// limit that was a moment's (a radio's stall in two probes, a handover)
/// held a screen that sends little for good: what it sends says nothing of
/// what the path carries, and the target does not climb on a guess.
const RECHECK_FIRST: Duration = Duration::from_secs(1);
const RECHECK_MOST: Duration = Duration::from_secs(32);
/// Where no burst can ask (a viewer that does not read them, a link that
/// costs by the byte), the limit is let go of instead, no sooner than
/// this: what the path has proven still bounds the target.
const RECHECK_BLIND: Duration = Duration::from_secs(4);
/// Bursts unanswered in a row, with none ever answered, that say the
/// viewer does not read them (0.1.6 and before).
const BURSTS_UNREAD: u8 = 3;

/// One tick's worth of what the host knows about the path.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tick {
    /// Time since the session started.
    pub t: Duration,
    /// From the viewer's receiver reports since the last tick, if any came.
    pub report: Option<Feedback>,
    /// QUIC's smoothed and lowest round trip.
    pub rtt: Duration,
    pub min_rtt: Duration,
    /// What the host sent since the last tick, video and parity, in
    /// kilobits per second.
    pub sent_kbps: u32,
    /// Packets QUIC sent and declared lost since the last tick.
    pub sent_packets: u64,
    pub lost_packets: u64,
    /// How long video waited in the host before it could be sent: in QUIC's
    /// queue (as time at the target rate), or before that as frames.
    pub backlog: Duration,
    /// How long data has been on its way with nothing acknowledged
    /// (`pace_network::RateHandle::silent_for`); zero when nothing is.
    pub silent: Duration,
    /// Since the last tick an acknowledgment ended a silence long enough to
    /// be an outage, too short for the reports to stop (`OUTAGE`)
    /// (`pace_network::RateHandle::outage_spells`).
    pub outage_ended: bool,
    /// The link is quiet now: nothing has been acknowledged for longer than
    /// a live path leaves it (`pace_network::RateHandle::quiet`).
    pub quiet: bool,
    /// The viewer acknowledged something new since the last tick
    /// (`pace_network::RateHandle::acked_mark`): its link carries, whether
    /// or not it reports.
    pub acked: bool,
}

/// What the viewer's reports since the last tick said.
#[derive(Debug, Clone, Copy, Default)]
pub struct Feedback {
    /// Video received per second.
    pub received_kbps: u32,
    /// The highest rate among the reports, each over its own interval:
    /// a short burst shows its rate here, not diluted by the quiet report
    /// beside it.
    pub peak_kbps: u32,
    /// The smallest one-way delay seen (viewer clock less host clock, so
    /// with an unknown constant offset), when any frame arrived.
    pub delay_us: Option<i64>,
    /// A report covered much longer than the viewer reports at: the viewer
    /// itself was held up (a loaded machine), and read its datagrams late.
    /// Its delay says nothing about the path.
    pub stalled: bool,
    /// How fast frames' own datagrams arrived (the report's `train`): the
    /// path's rate when it is the limit, and at least this otherwise.
    /// `None` when no frame was long enough to tell.
    pub train_kbps: Option<u32>,
    /// How fast the last burst ([`Controller::burst`]) crossed.
    pub burst_kbps: Option<u32>,
    /// No report covered a whole interval (the one sent at once for the
    /// start probe, the empty ones of a silence): the viewer was heard,
    /// and `received_kbps` and `peak_kbps` are not rates.
    pub unrated: bool,
}

/// What the controller makes of the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathState {
    /// Early in a session: climbing quickly until the first sign of a limit.
    #[default]
    Startup,
    /// Clear: the rate may rise.
    Clear,
    /// A queue is building, or just was: the rate holds.
    Holding,
    /// The rate was just lowered.
    Backing,
    /// No reports and nothing acknowledged: the link is down, the rate is
    /// held.
    Outage,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Decision {
    pub target_kbps: u32,
    pub state: PathState,
    /// The queue in front of the viewer, as the controller sees it.
    pub queue_ms: f32,
    /// Share of packets lost, smoothed.
    pub loss: f32,
    /// Whether the path has shown a limit below the cap this session: the
    /// rate is lower because of the network, not the screen.
    pub limited: bool,
    /// Whether the target is where what the path has proven holds it: the
    /// screen sends little, so the target stays near what it uses. Not a
    /// reason to lower the frame rate, and says nothing of the path's
    /// limit.
    pub held: bool,
    /// Whether the screen sends well under the target (under half), for
    /// the trace.
    pub light: bool,
    /// The queue that counts: the shortest of the last few samples
    /// (`PERSIST`).
    pub persistent_ms: f32,
    /// The path's rate as the frames' trains show it, kilobits per second,
    /// while they agree; 0 otherwise. For the trace.
    pub path_kbps: u32,
    /// Heavy loss with no queue behind it: the path is not full, so
    /// parity follows the loss rather than giving way to the picture.
    pub for_loss: bool,
}

/// The lowest delay over the last few seconds, one minimum per second.
#[derive(Debug, Default)]
struct Baseline {
    seconds: VecDeque<(u64, i64)>,
}

/// The most the viewer received in a tick, over the last
/// `PROVEN_SECONDS`, one maximum per second.
#[derive(Debug, Default)]
struct Proven {
    seconds: VecDeque<(u64, f64)>,
}

impl Proven {
    fn add(&mut self, t: Duration, kbps: f64) {
        let s = t.as_secs();
        match self.seconds.back_mut() {
            Some((at, max)) if *at == s => *max = max.max(kbps),
            _ => {
                self.seconds.push_back((s, kbps));
                while self
                    .seconds
                    .front()
                    .is_some_and(|(at, _)| at + PROVEN_SECONDS <= s)
                {
                    self.seconds.pop_front();
                }
            }
        }
    }

    fn get(&self) -> Option<f64> {
        self.seconds.iter().map(|(_, k)| *k).reduce(f64::max)
    }

    /// The highest proof and how many seconds ago it was made.
    fn best(&self, t: Duration) -> Option<(u64, f64)> {
        self.seconds
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|&(at, k)| (t.as_secs().saturating_sub(at), k))
    }
}

/// A cut that may yet be undone: what it changed, and what has been seen
/// since.
#[derive(Debug, Clone, Copy)]
struct Cut {
    at: Duration,
    target: f64,
    lowered: f64,
    limit_at: Option<f64>,
    limited: bool,
    state: PathState,
    last_decrease: Option<Duration>,
    /// The most the screen sent (smoothed) since.
    sent: f64,
    /// Samples in a row since then that read the queue clear.
    clear: u8,
}

/// What a cut answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// A queue in front of the viewer that persists.
    Queue,
    /// Heavy loss with no queue behind it.
    Loss,
}

/// The question a cut for loss alone puts to the path, kept until the
/// loss is under `LOSS_CLEAR`.
#[derive(Debug, Clone, Copy)]
struct LossTest {
    /// The target before the cut, which it goes back to unless the rate
    /// turned out to be what lost the packets.
    target: f64,
    /// The cut: when, the loss then, and what got through.
    at: Duration,
    loss: f64,
    delivered: f64,
    /// It has been read (`LOSS_JUDGED`), and the loss answered to it.
    judged: bool,
    answered: bool,
}

/// A probe for the steering task to send: datagrams at `kbps` for `len`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Probe {
    pub kbps: u32,
    pub len: Duration,
}

/// A probe under way: when it started, its rate, and the most the viewer
/// has reported receiving since.
#[derive(Debug, Clone, Copy)]
struct Probing {
    started: Duration,
    kbps: f64,
    peak: f64,
    /// What the host managed to send, once the probe task says.
    sent: Option<f64>,
}

/// What a burst under way asks.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asks {
    /// Whether a light screen's trains read the path or the radio.
    Trains,
    /// Whether the limit still stands.
    Limit,
    /// Whether the path carries more than it has proven.
    More,
}

/// The most one burst raises the target by, in times of it: it says how
/// fast a few datagrams crossed, and the next one is longer.
const MORE_MOST: f64 = 4.0;

impl Baseline {
    fn add(&mut self, t: Duration, delay: i64) {
        let s = t.as_secs();
        match self.seconds.back_mut() {
            Some((at, min)) if *at == s => *min = (*min).min(delay),
            _ => {
                self.seconds.push_back((s, delay));
                while self
                    .seconds
                    .front()
                    .is_some_and(|(at, _)| at + BASELINE_SECONDS as u64 <= s)
                {
                    self.seconds.pop_front();
                }
            }
        }
    }

    fn get(&self) -> Option<i64> {
        self.seconds.iter().map(|(_, d)| *d).min()
    }
}

pub struct Controller {
    cap: f64,
    floor: f64,
    adaptive: bool,
    target: f64,
    state: PathState,
    /// The received rate when the path last showed its limit.
    limit_at: Option<f64>,
    /// The last two cuts found the same limit (`SAME_LIMIT`): a link's
    /// own rate, not cross traffic or a radio's moment.
    limit_repeated: bool,
    last_decrease: Option<Duration>,
    /// Start of the current stretch of clear path, for probing faster the
    /// longer the path stays clear.
    clear_since: Option<Duration>,
    last_t: Option<Duration>,
    /// When the startup climb last grew the target: a tick without a
    /// report does not grow it, and its time is owed to the next one.
    grown_at: Option<Duration>,
    last_report: Option<Duration>,
    /// The viewer reports: its reports' delay is the queue's measure.
    /// False until the first report, and again once reports have stopped
    /// on a link that carries (`NO_REPORTS`), until the next one.
    reports_seen: bool,
    /// Ticks since the last report in which the viewer acknowledged
    /// something.
    acked_unreported: u32,
    baseline: Baseline,
    /// The round trip's own recent floor, for a viewer that does not
    /// report: QUIC's lowest is the connection's whole life's, and a path
    /// that changed to a longer one under it (a tailnet's direct path to
    /// its relay) would read as a queue for good.
    rtt_floor: Baseline,
    /// Recent (seconds, queue ms), for the trend.
    recent: VecDeque<(f64, f64)>,
    queue_ms: f64,
    loss: f64,
    /// What the host sent, smoothed over about a second, and over
    /// `STARTUP_QUIET`.
    sent: f64,
    sent_recent: f64,
    /// What it sent in each of the last two ticks, unsmoothed (`offered`).
    sent_last: [f64; 2],
    received: f64,
    /// The last reports' rate, unsmoothed.
    latest_received: f64,
    limited: bool,
    /// Loss is not read until then, after an outage.
    loss_quiet_until: Option<Duration>,
    /// Packets sent and declared lost since loss was last read, and when
    /// that was.
    loss_sent: u64,
    loss_lost: u64,
    loss_read_at: Option<Duration>,
    /// Neither loss nor the delay is read until then, after a short outage
    /// (`AFTER_SHORT_OUTAGE`).
    short_outage_until: Option<Duration>,
    /// What the path has been seen to carry.
    proven: Proven,
    held: bool,
    probing: Option<Probing>,
    last_probe: Option<Duration>,
    /// Probes in a row that got less than `PROBE_SHORT` of their rate
    /// through.
    probes_short: u8,
    /// The queue that counts: the shortest of the last samples but one
    /// (`PERSIST`), while all of them show a queue.
    persistent: f64,
    /// Cuts since the queue last read clear.
    episode_cuts: u8,
    /// The last cut, while it may be undone.
    cut: Option<Cut>,
    /// Heavy loss with an empty queue, and what a cut showed of it.
    loss_test: Option<LossTest>,
    /// The viewer's link costs money by the byte: no probes.
    metered: bool,
    /// The last train readings: (when, kilobits per second).
    trains: VecDeque<(Duration, f64)>,
    /// This tick's reading, if its report had one.
    train_now: Option<f64>,
    /// The limit in `limit_at` is the one the trains show.
    train_limit: bool,
    /// The share of a path the trains show that the stream holds, from
    /// `TRAIN_CRUISE` up to `CRUISE_MOST` while the queue stays empty,
    /// and since when it has (`adapt_cruise`).
    cruise_ratio: f64,
    cruise_empty_since: Option<Duration>,
    /// What the host sends for each kilobit of target while the picture
    /// uses it: never under one, quick to rise and slow to fall.
    spend: f64,
    /// At the start and after an outage: no video has arrived yet, so
    /// nothing is proven either way, and how long after the first video
    /// the proof binds (`PROOF_AFTER_START`, `PROOF_AFTER_OUTAGE`); and
    /// once it has arrived, the moment the proof binds.
    awaiting_video: Option<Duration>,
    proof_from: Option<Duration>,
    /// The last limit released on the trains' word, and when.
    released: Option<(Duration, f64)>,
    /// No release before then (`RELEASE_DISTRUST`).
    no_release_until: Option<Duration>,
    /// The burst under way: when it was sent, and what it asks.
    burst: Option<(Duration, Asks)>,
    /// What the last one read, and when.
    burst_read: Option<(Duration, f64)>,
    /// Whether any was ever answered, and how many in a row were not.
    bursts_answered: bool,
    bursts_unanswered: u8,
    /// When the limit is asked about next, how long after that again, and
    /// whether one burst has already read the path faster.
    recheck_at: Option<Duration>,
    recheck_gap: Duration,
    recheck_faster: bool,
    /// When a burst may next ask whether the path carries more, and how
    /// long after one that said no.
    more_at: Option<Duration>,
    more_gap: Duration,
}

impl Controller {
    /// A controller for a session whose rate may go from `floor_kbps` to
    /// `cap_kbps`, starting at `start_kbps` (clamped to that range). With
    /// `adaptive` off it measures and reports but holds the cap.
    pub fn new(cap_kbps: u32, floor_kbps: u32, start_kbps: u32, adaptive: bool) -> Self {
        let cap = cap_kbps.max(1) as f64;
        let floor = (floor_kbps as f64).min(cap);
        let target = if adaptive {
            (start_kbps as f64).clamp(floor, cap)
        } else {
            cap
        };
        Self {
            cap,
            floor,
            adaptive,
            target,
            state: PathState::Startup,
            limit_at: None,
            limit_repeated: false,
            last_decrease: None,
            clear_since: None,
            last_t: None,
            grown_at: None,
            last_report: None,
            reports_seen: false,
            acked_unreported: 0,
            rtt_floor: Baseline::default(),
            baseline: Baseline::default(),
            recent: VecDeque::with_capacity(TREND_SAMPLES + 1),
            queue_ms: 0.0,
            loss: 0.0,
            sent: 0.0,
            sent_recent: 0.0,
            sent_last: [0.0; 2],
            received: 0.0,
            latest_received: 0.0,
            limited: false,
            loss_quiet_until: None,
            loss_sent: 0,
            loss_lost: 0,
            loss_read_at: None,
            short_outage_until: None,
            proven: Proven::default(),
            held: false,
            probing: None,
            last_probe: None,
            probes_short: 0,
            persistent: 0.0,
            episode_cuts: 0,
            cut: None,
            loss_test: None,
            metered: false,
            trains: VecDeque::with_capacity(TRAIN_KEPT + 1),
            train_now: None,
            train_limit: false,
            cruise_ratio: TRAIN_CRUISE,
            cruise_empty_since: None,
            spend: 1.0,
            awaiting_video: Some(PROOF_AFTER_START),
            proof_from: None,
            released: None,
            no_release_until: None,
            burst: None,
            burst_read: None,
            bursts_answered: false,
            bursts_unanswered: 0,
            recheck_at: None,
            recheck_gap: RECHECK_FIRST,
            recheck_faster: false,
            more_at: None,
            more_gap: RECHECK_FIRST,
        }
    }

    /// A new cap and floor, for a viewer that chose another picture preset
    /// mid-session. The target stays where the path put it, within them:
    /// a higher cap is climbed to as the path proves it, as at the start.
    pub fn set_cap(&mut self, cap_kbps: u32, floor_kbps: u32) {
        self.cap = cap_kbps.max(1) as f64;
        self.floor = (floor_kbps as f64).min(self.cap);
        self.target = if self.adaptive {
            self.target.clamp(self.floor, self.cap)
        } else {
            self.cap
        };
    }

    /// The viewer's link costs money by the byte, or stopped costing it:
    /// while it does, nothing is sent to learn the path (no probes), so an
    /// idle screen costs only what it sends. A busy screen still raises
    /// the target, a report at a time, as it proves the path.
    pub fn set_metered(&mut self, metered: bool) {
        self.metered = metered;
    }

    /// What the probe task managed to send of the probe under way, in
    /// kilobits per second: on a busy host, or behind a send buffer that
    /// video occupied, less than it was asked. The probe is judged against
    /// that, not its rate, so a host that could not send does not take its
    /// own shortfall for the path's limit.
    pub fn probe_sent(&mut self, kbps: u32) {
        if let Some(p) = &mut self.probing {
            p.sent = Some(kbps as f64);
        }
    }

    pub fn target_kbps(&self) -> u32 {
        self.target as u32
    }

    /// The start probe showed a path slower than the start: the target
    /// starts just under what it read, as at a limit the trains show, and
    /// that is the path's limit until frames' trains show it faster
    /// (`release_a_faster_path`).
    pub fn start_at_limit(&mut self, path_kbps: u32) {
        if !self.adaptive {
            return;
        }
        let rate = path_kbps.max(1) as f64;
        let ceiling = self.cruise(rate).max(self.floor);
        self.limit_at = Some(rate);
        self.train_limit = true;
        self.state = PathState::Clear;
        if ceiling < self.cap {
            self.limited = true;
        }
        self.target = self.target.min(ceiling);
    }

    pub fn update(&mut self, tick: &Tick) -> Decision {
        let dt = self
            .last_t
            .map_or(0.0, |last| tick.t.saturating_sub(last).as_secs_f64());
        self.last_t = Some(tick.t);
        // A stalled viewer read its datagrams in batches: its trains say
        // nothing either.
        self.train_now = tick
            .report
            .filter(|r| !r.stalled)
            .and_then(|r| r.train_kbps)
            .map(f64::from);
        let smooth = |old: f64, new: f64, seconds: f64| {
            let a = (dt / seconds).clamp(0.0, 1.0);
            old + a * (new - old)
        };
        // Rates start from their first reading, not from zero.
        self.sent = if self.sent == 0.0 {
            tick.sent_kbps as f64
        } else {
            smooth(self.sent, tick.sent_kbps as f64, 1.0)
        };
        self.sent_recent = if self.sent_recent == 0.0 {
            tick.sent_kbps as f64
        } else {
            smooth(self.sent_recent, tick.sent_kbps as f64, STARTUP_QUIET)
        };
        self.sent_last = [self.sent_last[1], tick.sent_kbps as f64];
        // What the encoder makes of its target, while the screen uses it.
        if tick.sent_kbps as f64 > 0.5 * self.target && dt > 0.0 {
            // Never under one: a picture that needs less than its target
            // says nothing of what the host sends when it needs all of it.
            // Learned at 0.8 from an easy stretch, the cruise let a 20 Mb/s
            // link's stream send 23.7 when the picture turned busy, for a
            // second, three times a run. Quick to rise for the same
            // reason, and slow to fall.
            let ratio = (tick.sent_kbps as f64 / self.target).clamp(1.0, SPEND_MOST);
            let seconds = if ratio > self.spend { 1.0 } else { 5.0 };
            self.spend = smooth(self.spend, ratio, seconds);
        }
        // Loss counts only while reports flow: QUIC declares the packets
        // sent into an outage lost in one batch once the link is back, which
        // says nothing about the path then.
        let heard = tick.report.is_some() || !self.reports_seen;
        if tick.outage_ended {
            let rtt = tick.rtt.max(Duration::from_millis(5));
            self.short_outage_until = Some(tick.t + rtt * 2 + AFTER_SHORT_OUTAGE);
        }
        let after_short_outage = self.short_outage_until.is_some_and(|until| tick.t < until);
        // A tick whose report is late keeps its packets for the next one
        // that has a report: QUIC declares a loss when an acknowledgment
        // shows a later packet arrived, which a late report's tick lacks,
        // so its losses come a tick later. Each loss is counted once,
        // against every packet sent since the last reading, and weighs as
        // long as they took to send. Read a tick at a time, the late
        // tick's packets were dropped from the count and its losses were
        // read against half the packets they belong to.
        self.loss_sent += tick.sent_packets;
        self.loss_lost += tick.lost_packets;
        if after_short_outage || self.loss_quiet_until.is_some_and(|q| tick.t < q) {
            (self.loss_sent, self.loss_lost) = (0, 0);
            self.loss_read_at = Some(tick.t);
        } else if heard && self.loss_sent > 0 {
            let lost = self.loss_lost as f64 / self.loss_sent as f64;
            let covered = self
                .loss_read_at
                .map_or(dt, |at| tick.t.saturating_sub(at).as_secs_f64());
            let a = (covered / 0.5).clamp(0.0, 1.0);
            self.loss += a * (lost.min(1.0) - self.loss);
            (self.loss_sent, self.loss_lost) = (0, 0);
            self.loss_read_at = Some(tick.t);
        }

        // Is anyone listening? A viewer that reports and then stops is on
        // a link that went down.
        if let Some(report) = tick.report {
            if self
                .last_report
                .is_some_and(|last| tick.t.saturating_sub(last) > OUTAGE)
            {
                // Back after an outage, maybe on another path (Wi-Fi to
                // cellular, a hotel's network to a fast one): its delay is
                // learned afresh, and its limit, if it has one, found
                // again.
                self.baseline = Baseline::default();
                self.limit_at = None;
                self.limit_repeated = false;
                self.limited = false;
                self.probes_short = 0;
                self.last_probe = None;
                self.recent.clear();
                self.last_decrease = Some(tick.t);
                self.clear_since = None;
                self.state = PathState::Holding;
                self.loss = 0.0;
                self.loss_quiet_until = Some(tick.t + Duration::from_secs(2));
                self.proven = Proven::default();
                self.probing = None;
                self.cut = None;
                self.loss_test = None;
                self.episode_cuts = 0;
                self.persistent = 0.0;
                self.trains.clear();
                self.train_limit = false;
                // The host sent only probes into the outage, so the first
                // reports after it show next to nothing: not a proof of a
                // path that carries next to nothing.
                self.awaiting_video = Some(PROOF_AFTER_OUTAGE);
                self.proof_from = None;
            }
            if let Some(after) = self.awaiting_video
                && report.delay_us.is_some()
            {
                self.awaiting_video = None;
                self.proof_from = Some(tick.t + after);
            }
            if let Some(kbps) = report.burst_kbps {
                self.read_burst(tick.t, kbps as f64);
            }
            self.last_report = Some(tick.t);
            self.reports_seen = true;
            self.acked_unreported = 0;
            if let Some(kbps) = self.train_now {
                self.trains.push_back((tick.t, kbps));
                if self.trains.len() > TRAIN_KEPT {
                    self.trains.pop_front();
                }
            }
            while self
                .trains
                .front()
                .is_some_and(|&(at, _)| tick.t.saturating_sub(at) > TRAIN_FRESH)
            {
                self.trains.pop_front();
            }
            // A tick of reports that covered no interval says the viewer
            // is there, not that it received nothing: read as a rate, the
            // empty reports that cross first after a silence pulled what
            // the path delivers toward zero just as a cut might read it.
            if !report.unrated {
                self.latest_received = report.received_kbps as f64;
                let peak = report.peak_kbps.max(report.received_kbps) as f64;
                if peak > 0.0 && self.awaiting_video.is_none() {
                    self.proven.add(tick.t, peak);
                }
                if let Some(p) = &mut self.probing {
                    p.peak = p.peak.max(peak);
                }
                self.received = if self.received == 0.0 {
                    report.received_kbps as f64
                } else {
                    smooth(self.received, report.received_kbps as f64, 0.5)
                };
            }
        } else if self.reports_seen
            && self
                .last_report
                .is_some_and(|last| tick.t.saturating_sub(last) > OUTAGE)
        {
            // Reports stopped. With nothing acknowledged either, the link
            // is down. A viewer that goes on acknowledging is there, on a
            // link that carries, and only its reports are missing: held as
            // for an outage, the rate would answer to no queue, no loss
            // and no backlog for as long as that lasted, and the viewer
            // would have no say in the encoder's settings.
            if tick.acked && !tick.quiet {
                self.acked_unreported += 1;
            }
            let since = self
                .last_report
                .map_or(Duration::ZERO, |last| tick.t.saturating_sub(last));
            if since < NO_REPORTS || self.acked_unreported < ACKED_TICKS {
                self.state = PathState::Outage;
                self.cruise_ratio = TRAIN_CRUISE;
                self.cruise_empty_since = None;
                return self.decision();
            }
            self.reports_stopped();
        }
        // A report is late: the path's signals wait for it rather than
        // guess, but frames waiting in the host are known here.
        let late = self.reports_seen && tick.report.is_none();

        // A backlog in the host counts once the session is under way: the
        // first keyframe always waits a moment in the pacer.
        let backlog_ms = if tick.t >= Duration::from_secs(2) {
            tick.backlog.as_secs_f64() * 1000.0
        } else {
            0.0
        };
        // Frames waiting in the host: the encoder makes more than can
        // leave. Says nothing about the path's capacity, only that the
        // target is too high for it.
        // Not just after a decrease, when the backlog is what was made at
        // the old rate, still draining.
        // Nor while nothing is acknowledged at all: frames wait then
        // because the link is down, whatever the target.
        let backlogged = backlog_ms > 2.0 * QUEUE_HIGH_MS
            && tick.silent < SILENT.max(tick.rtt * 2)
            && self
                .last_decrease
                .is_none_or(|at| tick.t.saturating_sub(at) >= Duration::from_secs(3));
        // A decrease shows in the delay a round trip later; the round trip
        // without its queue, since the queue is what is being judged.
        let rtt = tick.min_rtt.max(Duration::from_millis(5));
        let settled = self
            .last_decrease
            .is_none_or(|at| tick.t.saturating_sub(at) >= (rtt + Duration::from_millis(200)));
        if late {
            if self.adaptive && backlogged && settled {
                self.back_off_for_backlog(tick.t);
            }
            self.hold_to_proof();
            return self.decision();
        }

        // The queue: one-way delay over its recent floor, from the viewer's
        // reports; or, from a viewer that does not report, the round trip
        // over its floor.
        let queue = if self.reports_seen {
            // A stalled viewer read its datagrams late: its delay is its
            // own, not the path's.
            // Nor what waited through a short outage: its delay is the
            // outage's.
            match tick
                .report
                .filter(|r| !r.stalled && !after_short_outage)
                .and_then(|r| r.delay_us)
            {
                Some(delay) => {
                    self.baseline.add(tick.t, delay);
                    let base = self.baseline.get().unwrap_or(delay);
                    // The viewer chose both numbers: saturate rather than
                    // overflow on a crafted pair.
                    Some(delay.saturating_sub(base) as f64 / 1000.0)
                }
                None => None, // nothing arrived to measure: an idle screen
            }
        } else if tick.rtt > Duration::ZERO {
            // Its floor is kept from the first tick, so a queue the blind
            // first seconds built does not become the floor.
            let rtt = tick.rtt.as_micros() as i64;
            self.rtt_floor.add(tick.t, rtt);
            let base = self.rtt_floor.get().unwrap_or(rtt);
            (tick.t >= NO_REPORTS_YET).then(|| (rtt - base) as f64 / 1000.0)
        } else {
            None
        };
        if let Some(q) = queue {
            self.queue_ms = q;
            self.recent.push_back((tick.t.as_secs_f64(), q));
            if self.recent.len() > TREND_SAMPLES {
                self.recent.pop_front();
            }
        } else {
            // With nothing in flight the queue drains.
            self.queue_ms = smooth(self.queue_ms, 0.0, 0.5);
        }
        let slope = self.slope();
        let q = self.queue_ms;
        // The queue that counts: one late sample is not a queue. The
        // shortest of the last `persist` samples must show one, and of the
        // last `persist - 1` a long one; the trend counts from the first.
        let persist = if self.light() { PERSIST_LIGHT } else { PERSIST };
        let shortest = |n: usize| {
            if self.recent.len() < persist {
                return 0.0;
            }
            self.recent
                .iter()
                .rev()
                .take(n)
                .map(|&(_, q)| q)
                .fold(f64::INFINITY, f64::min)
        };
        let (building, pq) = (shortest(persist), shortest(persist - 1));
        self.persistent = if building > QUEUE_RISING_MS { pq } else { 0.0 };
        if let Some(q) = queue {
            if q < QUEUE_LOW_MS {
                self.episode_cuts = 0;
            }
            if self.adaptive {
                self.maybe_undo(tick.t, q);
            }
        }
        if self
            .cut
            .is_some_and(|c| tick.t.saturating_sub(c.at) > UNDO_WITHIN)
        {
            self.cut = None;
        }
        if let Some(c) = &mut self.cut {
            c.sent = c.sent.max(self.sent);
        }

        // At a limit found twice running, with the screen using the
        // target, a shorter queue is enough (`QUEUE_AT_LIMIT_MS`).
        let at_known_limit = self.limit_repeated
            && !self.light()
            && self.limit_at.is_some_and(|l| {
                // Cruising under a limit the trains show is at it too:
                // the target is then never within 0.95 of the limit
                // itself, and a 20 to 40 ms queue there was held, not cut.
                self.target >= 0.95 * l
                    || (self.train_limit && self.target >= 0.95 * self.cruise(l))
            });
        // On a very slow path one packet's own time on the link is tens of
        // milliseconds, and the reading steps by that: a queue there means
        // two packets' time, as far as `QUEUE_HIGH_MS`.
        let high = if at_known_limit {
            let two_packets = 2.0 * 9.6 * 1000.0 / self.limit_at.unwrap_or(f64::MAX).max(1.0);
            QUEUE_AT_LIMIT_MS.max(two_packets).min(QUEUE_HIGH_MS)
        } else {
            QUEUE_HIGH_MS
        };
        let queue_overused = building > QUEUE_RISING_MS && (pq > high || slope > SLOPE_HIGH);
        if self.adaptive {
            self.read_loss_test(tick.t);
        }
        // Loss counts against the rate until a cut has shown it is not the
        // rate's doing.
        let loss_overused = self.loss > LOSS_HEAVY
            && self
                .loss_test
                .is_none_or(|test| !test.judged || test.answered);
        let path_overused = queue_overused || loss_overused;
        let overused = path_overused || backlogged;
        let clear = q < QUEUE_LOW_MS && slope < SLOPE_HIGH / 2.0 && backlog_ms < QUEUE_HIGH_MS;

        if self.adaptive {
            self.release_a_faster_path(tick.t);
        }
        if !self.adaptive {
            self.state = if overused {
                PathState::Holding
            } else {
                PathState::Clear
            };
            return self.decision();
        }

        // After a decrease the queue takes a while to drain; lowering again
        // while it visibly shrinks would undershoot the path.
        let draining = slope < -SLOPE_HIGH / 4.0
            && self
                .last_decrease
                .is_some_and(|at| tick.t.saturating_sub(at) < Duration::from_secs(3));
        if !clear {
            self.grown_at = None;
        }
        if overused {
            self.clear_since = None;
            if tick.quiet {
                // The link went quiet as this report was sent: an outage
                // beginning, or a radio's stall. What the viewer received
                // stopped short, and the queue is what waited for it; a
                // cut from them went to a tenth of the path at the start
                // of a session, and took seconds to climb back.
                if self.state != PathState::Backing {
                    self.state = PathState::Holding;
                }
            } else if settled && !draining && !path_overused {
                self.back_off_for_backlog(tick.t);
            } else if settled && !draining && queue_overused {
                self.decrease(tick.t, self.persistent, Why::Queue);
            } else if settled
                && !draining
                && self.busy()
                && self.loss_test.is_none_or(|test| test.judged)
            {
                // Loss alone, heavy, on a stream that uses its target: one
                // cut, to see whether the rate is what loses the packets
                // (`LossTest`).
                self.decrease(tick.t, 0.0, Why::Loss);
            } else if self.state != PathState::Backing || (settled && !queue_overused) {
                self.state = PathState::Holding;
            }
        } else if self.loss_test.is_some_and(|test| !test.judged) {
            // A cut for loss not yet read: the target stays where it put
            // it, whatever the loss does meanwhile.
            self.state = PathState::Holding;
            self.clear_since = None;
            self.grown_at = None;
        } else if clear && (self.state != PathState::Backing || settled) {
            self.increase(tick.t, dt);
        } else if self.state != PathState::Startup {
            // Between the thresholds, or draining after a decrease: hold.
            self.state = PathState::Holding;
            self.clear_since = None;
            self.grown_at = None;
        }
        self.adapt_cruise(tick.t, dt);
        self.hold_to_trains();
        self.hold_to_proof();
        self.decision()
    }

    /// The viewer stopped reporting on a link that carries: from here it
    /// is steered as one that never reported, by the round trip, until a
    /// report comes (which is then read as the first after an outage:
    /// everything the reports taught is learned afresh).
    fn reports_stopped(&mut self) {
        self.reports_seen = false;
        self.acked_unreported = 0;
        self.rtt_floor = Baseline::default();
        self.recent.clear();
        self.queue_ms = 0.0;
        self.persistent = 0.0;
        self.trains.clear();
        self.train_limit = false;
        self.cruise_ratio = TRAIN_CRUISE;
        self.cruise_empty_since = None;
        self.received = 0.0;
        self.latest_received = 0.0;
        self.probing = None;
        self.cut = None;
        self.loss_test = None;
        self.state = PathState::Holding;
    }

    /// The path's rate, when the trains agree on one (`TRAIN_AGREE`).
    fn path_rate(&self) -> Option<f64> {
        if self.trains.len() < TRAIN_AGREE {
            return None;
        }
        let (mut low, mut high) = (f64::INFINITY, 0.0f64);
        for &(_, k) in &self.trains {
            low = low.min(k);
            high = high.max(k);
        }
        if high > TRAIN_SPREAD * low {
            return None;
        }
        let mut sorted = [0.0; TRAIN_KEPT];
        let n = self.trains.len();
        for (slot, &(_, k)) in sorted.iter_mut().zip(&self.trains) {
            *slot = k;
        }
        sorted[..n].sort_unstable_by(f64::total_cmp);
        Some(sorted[(n - 1) / 2])
    }

    /// Holds the target just under the path's rate while the trains show
    /// that the path is what limits the stream, and takes that rate as the
    /// path's limit: no climb past it to find it again, so no queue. After
    /// a cut there (a keyframe's burst, a busier moment) the target comes
    /// straight back to it once the queue is gone (`increase`).
    fn hold_to_trains(&mut self) {
        if !self.adaptive {
            return;
        }
        let Some(rate) = self.path_rate() else {
            return;
        };
        if rate >= TRAIN_BINDING * self.target || !self.binds(rate) {
            return;
        }
        let ceiling = self.cruise(rate).max(self.floor);
        self.limit_at = Some(rate);
        self.limit_repeated = true;
        self.train_limit = true;
        if self.state == PathState::Startup {
            self.state = PathState::Clear;
        }
        if ceiling < self.cap {
            self.limited = true;
        }
        if self.target > ceiling {
            self.target = ceiling;
        }
    }

    /// Whether a train's `rate` is the path's word and not the radio's
    /// (`TRAIN_USED`).
    fn binds(&self, rate: f64) -> bool {
        // Now, not smoothed: a screen that just turned quiet sent plenty in
        // the last second, and its small frames would bind by that.
        let sent = self.sent_last[0].max(self.sent_last[1]);
        match self.burst_stands() {
            // A burst is longer than a frame, so finer: what it read stands
            // until a queue says the path is another by now.
            Some(read) if self.queue_ms < QUEUE_RISING_MS => read < TRAIN_SPREAD * rate,
            _ => rate < TRAIN_USED * sent,
        }
    }

    /// Whether the stream comes near what its trains agree the path carries.
    fn fills_path(&self) -> bool {
        let sent = self.sent_last[0].max(self.sent_last[1]);
        self.path_rate()
            .is_some_and(|rate| rate < TRAIN_USED * sent)
    }

    /// Whether a train's `rate` is known to be the radio's: a burst showed
    /// the path faster; or, where none can be asked, the limit was let go
    /// of and the stream comes nowhere near the reading.
    fn outdone(&self, rate: f64) -> bool {
        self.burst_stands()
            .is_some_and(|read| read >= TRAIN_SPREAD * rate)
            || (!self.can_burst() && self.released.is_some() && !self.binds(rate))
    }

    /// What the last burst read, while it stands.
    fn burst_stands(&self) -> Option<f64> {
        let now = self.last_t?;
        self.burst_read
            .filter(|&(at, _)| now.saturating_sub(at) < BURST_STANDS)
            .map(|(_, kbps)| kbps)
    }

    /// Whether a burst can be asked and read: not over a link that costs
    /// by the byte, nor of a viewer that never answered one.
    fn can_burst(&self) -> bool {
        !self.metered && (self.bursts_answered || self.bursts_unanswered < BURSTS_UNREAD)
    }

    /// Whether to send a burst now, and the rate it is sized by, kilobits
    /// per second (`BURST_LEN`): call once per tick, after `update`. What
    /// it read comes back as `Feedback::burst_kbps`.
    pub fn burst(&mut self, t: Duration) -> Option<u32> {
        if let Some((at, _)) = self.burst {
            if t.saturating_sub(at) < BURST_LOST {
                return None;
            }
            self.burst = None;
            self.bursts_unanswered = self.bursts_unanswered.saturating_add(1);
        }
        if !self.adaptive
            || !self.reports_seen
            || self.awaiting_video.is_some()
            || self.probing.is_some()
            || self.state == PathState::Outage
            || self.state == PathState::Backing
            || self.queue_ms >= QUEUE_LOW_MS
        {
            return None;
        }
        if self.limit_at.is_none() || self.target >= 0.9 * self.cap {
            self.recheck_at = None;
            self.recheck_faster = false;
        } else if t
            >= *self.recheck_at.get_or_insert(
                t + if self.can_burst() {
                    self.recheck_gap
                } else {
                    self.recheck_gap.max(RECHECK_BLIND)
                },
            )
        {
            if self.no_release_until.is_some_and(|until| t < until) {
                return None;
            }
            if self.fills_path() {
                // Its own frames measure the path (`release_a_faster_path`),
                // and a burst would only queue behind them.
                self.recheck_at = Some(t + self.recheck_gap);
                return None;
            }
            if self.can_burst() {
                self.burst = Some((t, Asks::Limit));
                return self.limit_at.map(|l| l.max(self.target) as u32);
            }
            // A stream that uses its target finds the path's rate by
            // climbing.
            if self.light() {
                self.recheck_gap = (self.recheck_gap.max(RECHECK_BLIND) * 2).min(RECHECK_MOST);
                self.release(t);
            }
            return None;
        }
        // The target stands where the proof holds it, and a screen that uses
        // more than half of it proves next to nothing beyond and is not
        // probed (`probe`): it stayed at 3 Mb/s of 20 for as long as it
        // sent 2.
        if self.can_burst()
            && self.held
            && self.limit_at.is_none()
            && self.more_at.is_none_or(|at| t >= at)
        {
            self.burst = Some((t, Asks::More));
            return Some(self.target as u32);
        }
        // A light screen's trains say the path is slow: is it?
        if self.can_burst()
            && self.burst_stands().is_none()
            && let Some(rate) = self.path_rate()
            && rate < TRAIN_BINDING * self.target
            && !self.binds(rate)
        {
            self.burst = Some((t, Asks::Trains));
            return Some(rate as u32);
        }
        None
    }

    /// A burst crossed the path at `kbps`.
    fn read_burst(&mut self, t: Duration, kbps: f64) {
        let Some((_, asks)) = self.burst.take() else {
            return;
        };
        self.bursts_answered = true;
        self.bursts_unanswered = 0;
        self.burst_read = Some((t, kbps));
        match asks {
            Asks::Trains => return,
            Asks::More => {
                let more = (self.cruise_ratio * kbps).min(MORE_MOST * self.target);
                if more > self.target {
                    self.proven.add(t, more / STARTUP_AHEAD);
                }
                (self.more_at, self.more_gap) = if kbps >= TRAIN_FASTER * self.target {
                    (Some(t), RECHECK_FIRST)
                } else {
                    (
                        Some(t + self.more_gap),
                        (self.more_gap * 2).min(RECHECK_MOST),
                    )
                };
                return;
            }
            Asks::Limit => {}
        }
        let Some(limit) = self.limit_at else {
            return;
        };
        if kbps < TRAIN_FASTER * limit {
            self.recheck_faster = false;
            self.recheck_gap = (self.recheck_gap * 2).min(RECHECK_MOST);
            self.recheck_at = Some(t + self.recheck_gap);
        } else if !self.recheck_faster {
            // Once may be a viewer that read them all late, at once.
            self.recheck_faster = true;
            self.recheck_at = Some(t + Duration::from_millis(200));
        } else {
            self.release(t);
        }
    }

    /// The target that sends `cruise_ratio` of a path's rate.
    fn cruise(&self, rate: f64) -> f64 {
        self.cruise_ratio * rate / self.spend
    }

    /// Whether the last `TRAIN_AGREE` readings are within `spread` of
    /// each other: the path's rate, not a viewer's own jitter.
    fn trains_agree(&self, spread: f64) -> bool {
        if self.trains.len() < TRAIN_AGREE {
            return false;
        }
        let mut recent = self.trains.iter().rev().take(TRAIN_AGREE);
        let (mut low, mut high) = (f64::INFINITY, 0.0f64);
        for &(_, k) in &mut recent {
            low = low.min(k);
            high = high.max(k);
        }
        high <= spread * low
    }

    /// Climbs the cruise from `TRAIN_CRUISE` toward `CRUISE_MOST` while a
    /// path the trains show as the limit carries the stream with an empty
    /// queue and no loss, and the readings agree closely: the reserve
    /// 0.85 keeps is only needed where a viewer reads its datagrams late
    /// or frames are not all one size, and the readings are the evidence
    /// that this is not such a path. A queue or a loss drops it straight
    /// back, and only a new stretch of empty queue starts the climb again.
    /// The climb goes a tick at a time, and only while the readings agree:
    /// a stretch of empty queue whose readings agreed only at its end
    /// starts from where it is, not at the top.
    fn adapt_cruise(&mut self, t: Duration, dt: f64) {
        let room = self.reports_seen
            && self.train_limit
            && self.state != PathState::Backing
            && self.queue_ms < CRUISE_EMPTY_MS
            && self.loss <= LOSS_FREE as f64;
        if !room {
            self.cruise_empty_since = None;
            self.cruise_ratio = TRAIN_CRUISE;
            return;
        }
        let since = *self.cruise_empty_since.get_or_insert(t);
        if t.saturating_sub(since) < CRUISE_HOLD || !self.trains_agree(CRUISE_AGREE) {
            return;
        }
        self.cruise_ratio = (self.cruise_ratio + dt * CRUISE_CLIMB).min(CRUISE_MOST);
    }

    /// A limit is gone when the trains read well above it several times
    /// running: the path got faster (a better network, a download that
    /// ended), or a cut went further than the path (a report that an
    /// outage cut short). The target then climbs as at the start, within
    /// what each new reading shows, instead of creeping up from the old
    /// limit over many seconds: from a cut's limit that went below the
    /// trains, 5% of the limit a second.
    fn release_a_faster_path(&mut self, t: Duration) {
        let Some(limit) = self.limit_at else {
            return;
        };
        if self.no_release_until.is_some_and(|until| t < until) {
            return;
        }
        let fresh = self.trains.len() >= TRAIN_AGREE
            && self
                .trains
                .iter()
                .rev()
                .take(TRAIN_AGREE)
                .all(|&(_, k)| k >= TRAIN_FASTER * limit);
        if !fresh || self.light() || self.state == PathState::Backing {
            return;
        }
        self.release(t);
    }

    /// Lets go of the limit: the target climbs as at the start.
    fn release(&mut self, t: Duration) {
        let Some(limit) = self.limit_at else {
            return;
        };
        self.recheck_at = None;
        self.recheck_faster = false;
        self.released = Some((t, limit));
        self.limit_at = None;
        self.limit_repeated = false;
        self.train_limit = false;
        self.limited = false;
        self.state = PathState::Startup;
        self.grown_at = None;
        self.clear_since = None;
    }

    /// Reads the cut made for loss once it can be read (`LOSS_JUDGED`),
    /// and forgets the question once the loss has ended.
    fn read_loss_test(&mut self, t: Duration) {
        let Some(test) = &mut self.loss_test else {
            return;
        };
        if !test.judged && t.saturating_sub(test.at) >= LOSS_JUDGED {
            test.judged = true;
            test.answered = self.loss < LOSS_ANSWERED * test.loss;
            if test.answered {
                // The rate was what lost them: what got through at the
                // cut is the path's limit, as a queue's cut finds one.
                let delivered = test.delivered;
                self.limit_repeated = self
                    .limit_at
                    .is_some_and(|l| (delivered / l - 1.0).abs() < SAME_LIMIT);
                self.limit_at = Some(delivered);
                self.limited = true;
            } else {
                // Less was sent and as much was lost: not the rate's doing.
                self.target = self.target.max(test.target).clamp(self.floor, self.cap);
            }
        }
        if test.judged && self.loss < LOSS_CLEAR {
            self.loss_test = None;
        }
    }

    fn decision(&self) -> Decision {
        Decision {
            target_kbps: self.target.round() as u32,
            state: self.state,
            queue_ms: self.queue_ms as f32,
            loss: self.loss as f32,
            limited: (self.limited || self.loss_test.is_some_and(|test| !test.judged))
                && self.target < 0.9 * self.cap,
            held: self.held,
            light: self.adaptive && self.reports_seen && self.light(),
            persistent_ms: self.persistent as f32,
            path_kbps: self.path_rate().map_or(0, |r| r as u32),
            for_loss: self.loss > LOSS_HEAVY && self.persistent <= 0.0,
        }
    }

    /// Whether the screen sends well under the target: over the last
    /// second and over the last quarter, so a screen that just turned busy
    /// counts as busy at once.
    fn light(&self) -> bool {
        self.sent.max(self.sent_recent) < 0.5 * self.target
    }

    /// What the host put to the path while the reports a cut reads were
    /// made: the less of the last two ticks. A tick and a report do not
    /// cover the same tenth of a second, so one tick's rate beside one
    /// report's says little; two running that both sent more than arrived
    /// say the path held some back.
    fn offered(&self) -> f64 {
        self.sent_last[0].min(self.sent_last[1])
    }

    /// Whether the stream uses its target now, so that what the viewer
    /// received of it is the path's word: by the smoothed readings
    /// (`light`), which lag a screen that just went quiet by up to a
    /// second, and by the last two ticks, which do not.
    fn busy(&self) -> bool {
        !self.light() && self.offered() >= 0.5 * self.target
    }

    /// Undoes the last cut when the queue has read clear since it, and the
    /// cut cannot be what cleared it: the screen sent less than the lowered
    /// target all along, so the cut changed nothing that was sent. What
    /// was there was not this stream's queue (a radio that held a few
    /// frames, another flow's burst that has passed), and the path carries
    /// what it carried before. On a path that really is slow, the queue a
    /// stream builds stays until the stream sends less, so it does not read
    /// clear while the stream sends as much as before.
    fn maybe_undo(&mut self, t: Duration, q: f64) {
        let Some(c) = &mut self.cut else {
            return;
        };
        if t == c.at {
            return;
        }
        if q >= QUEUE_LOW_MS {
            c.clear = 0;
            return;
        }
        c.clear += 1;
        if c.clear < UNDO_SAMPLES || c.sent.max(self.sent) >= 0.9 * c.lowered {
            return;
        }
        let c = self.cut.take().unwrap();
        self.target = self.target.max(c.target);
        self.limit_at = c.limit_at;
        // The cut that set it is taken back; the earlier one alone does not
        // make the limit a repeated one.
        self.limit_repeated = false;
        self.limited = c.limited;
        self.state = c.state;
        self.last_decrease = c.last_decrease;
        self.episode_cuts = 0;
    }

    /// Whether to probe now, and how: call once per tick, after `update`.
    /// Only while the screen sends less than half the target and the path
    /// is clear: then nothing else proves what the path carries, and a
    /// probe costs the screen nothing.
    pub fn probe(&mut self, t: Duration) -> Option<Probe> {
        if let Some(p) = self.probing {
            if t.saturating_sub(p.started) < PROBE_READ {
                return None;
            }
            self.probing = None;
            self.last_probe = Some(t);
            // Judged against what left the host, when that was less than
            // asked: a host too busy to send its probe has not found the
            // path's limit.
            let sent = p.sent.map_or(p.kbps, |s| s.min(p.kbps));
            if p.peak < PROBE_SHORT * sent {
                self.probes_short += 1;
                if self.probes_short >= 2 {
                    // What got through is the path's limit: no probing
                    // above it, no climbing past it on an idle screen, and
                    // the start's fast climb is over. The stream is limited
                    // by the path from here, and paced as such.
                    self.limit_at = Some(p.peak.max(self.floor));
                    self.limit_repeated = false;
                    self.limited = true;
                    self.probes_short = 0;
                    if self.state == PathState::Startup {
                        self.state = PathState::Clear;
                    }
                }
            } else {
                self.probes_short = 0;
            }
            return None;
        }
        if self.metered {
            return None;
        }
        // At the start, with no limit seen: sooner, and only on an empty
        // queue (`STARTUP_QUIET`).
        let (queue_max, gap) = if self.starting() {
            (STARTUP_EMPTY_MS, Duration::ZERO)
        } else {
            (QUEUE_LOW_MS, PROBE_GAP)
        };
        let sent = self.sending();
        let quiet = self.adaptive
            && self.reports_seen
            && matches!(self.state, PathState::Startup | PathState::Clear)
            && self.queue_ms < queue_max
            && self.loss < 0.05
            && sent < 0.5 * self.target
            && self.last_probe.is_none_or(|at| t.saturating_sub(at) >= gap);
        if !quiet {
            return None;
        }
        let bound = self.proof_bound()?;
        let kbps = if self.held && bound < self.cap && self.limit_at.is_none() {
            // A step more than has been proven.
            bound
        } else {
            // What is about to be forgotten, proven again at its own rate.
            match self.proven.best(t) {
                Some((age, kbps)) if age >= PROBE_REFRESH => kbps.min(self.cap),
                _ => return None,
            }
        };
        self.probing = Some(Probing {
            started: t,
            kbps,
            peak: 0.0,
            sent: None,
        });
        Some(Probe {
            kbps: kbps.round() as u32,
            len: PROBE_LEN,
        })
    }

    /// The start, before the path has shown a limit.
    fn starting(&self) -> bool {
        self.state == PathState::Startup && self.limit_at.is_none()
    }

    /// What the screen sends, for judging whether it uses the target: at
    /// the start over the last `STARTUP_QUIET`, so the first keyframe does
    /// not count as a busy screen for a second; after, over a second.
    fn sending(&self) -> f64 {
        if self.starting() {
            self.sent_recent
        } else {
            self.sent
        }
    }

    /// Frames wait in the host: lower the target by a step.
    fn back_off_for_backlog(&mut self, t: Duration) {
        self.target = (self.target * 0.85).clamp(self.floor, self.cap);
        if let Some(test) = &mut self.loss_test {
            test.target = test.target.min(self.target);
        }
        self.last_decrease = Some(t);
        self.limited = true;
        self.state = PathState::Backing;
    }

    /// The most the target may be: `STARTUP_AHEAD` times the most the
    /// viewer has been seen receiving, once it has received anything.
    /// Before that nothing bounds it but the delay: the first picture is
    /// on its way, and holding it to nothing would only make it late.
    fn proof_bound(&self) -> Option<f64> {
        if !self.reports_seen || self.awaiting_video.is_some() {
            return None;
        }
        if self
            .proof_from
            .is_some_and(|from| self.last_t.is_some_and(|t| t < from))
        {
            return None;
        }
        self.proven
            .get()
            .map(|p| (p * STARTUP_AHEAD).max(self.floor))
    }

    /// Keeps the target within reach of what the path has proven: on an
    /// idle desktop, near what the screen uses, so the first scroll after
    /// it does not send a burst the path never showed it can carry. A
    /// screen that uses its target raises the bound as fast as it climbs.
    fn hold_to_proof(&mut self) {
        self.held = false;
        if !self.adaptive {
            return;
        }
        if let Some(proof) = self.proof_bound() {
            // A screen that sends little waits at a limit the path has
            // shown, so its first busy frames do not queue past it.
            let mut bound = proof;
            if self.sent < 0.5 * self.target
                && let Some(l) = self.limit_at
            {
                bound = bound.min(l.max(self.floor));
            }
            if self.target > bound {
                self.target = bound;
            }
            // Held by the proof, not by a limit the path has shown: at a
            // limit, the frame rate is fitted to it as for any limit, so a
            // screen that turns busy there does not start at a frame rate
            // the path cannot give enough bits.
            self.held = self.target >= 0.999 * proof && self.target < self.cap;
        }
    }

    /// Slope of the queue over the recent samples, ms per second.
    fn slope(&self) -> f64 {
        let n = self.recent.len();
        if n < 3 {
            return 0.0;
        }
        let (mut st, mut sq) = (0.0, 0.0);
        for &(t, q) in &self.recent {
            st += t;
            sq += q;
        }
        let (mt, mq) = (st / n as f64, sq / n as f64);
        let (mut num, mut den) = (0.0, 0.0);
        for &(t, q) in &self.recent {
            num += (t - mt) * (q - mq);
            den += (t - mt) * (t - mt);
        }
        if den <= 0.0 { 0.0 } else { num / den }
    }

    /// Lowers the target to a little under what the path delivers, more
    /// when a long queue has to drain.
    fn decrease(&mut self, t: Duration, queue_ms: f64, why: Why) {
        // What got through: the viewer's count, or what was sent if it does
        // not report, but never more than the target itself.
        // While a queue builds, what gets through is the path's rate; the
        // latest reading follows a sudden drop that the smoothed one lags.
        // Unless the smoothed reading still holds a quiet stretch from
        // before the screen turned busy: then it is far below the latest,
        // which is the path's rate, and would cut the target to what an
        // idle screen used.
        let delivered = if self.reports_seen && self.received > 0.0 {
            if self.latest_received > 0.0 && self.received < 0.7 * self.latest_received {
                self.latest_received
            } else if self.latest_received > 0.0 {
                self.received.min(self.latest_received)
            } else {
                self.received
            }
        } else {
            self.sent
        };
        let mut delivered = if delivered > 0.0 {
            delivered
        } else {
            self.target
        };
        // Nor below what the frames' trains agree the path carries, while
        // they read it as the limit (`TRAIN_BINDING`), up to the target: a
        // report that an outage cut short, or the losses an outage made,
        // read as a path that carries a tenth of what it does, and the cut
        // to it took seconds to climb back from. A path that really slowed
        // reads slower at its next train, and the trains then disagree
        // until the old readings age out.
        let trains = self
            .path_rate()
            .filter(|&rate| rate < TRAIN_BINDING * self.target && self.binds(rate));
        if let Some(rate) = trains {
            delivered = delivered.max(rate.min(self.target));
        }
        // What the path itself showed takes the target wherever it says:
        // trains that agree, or a stream that used its target and was sent
        // clearly more than arrived.
        let light = !self.busy();
        let shown = trains.is_some() || (!light && self.offered() >= SHOWN_OVER * delivered);
        // A screen that sends well under the target says little about what
        // the path carries: what it received is what it was sent. The path
        // has proven more (probes, a busier screen in the last two
        // minutes), so the first cut follows that. If the queue is still
        // there after it, the stream's own rate is the evidence again: a
        // path that cannot carry even what an idle screen sends.
        if light
            && self.episode_cuts == 0
            && let Some(p) = self.proven.get()
        {
            delivered = delivered.max(p.min(self.target));
        }
        let beta = if queue_ms < 100.0 {
            0.85
        } else {
            (0.85 - (queue_ms - 100.0) / 1000.0).max(0.5)
        };
        // Under what the path delivers in what is sent, not in the target:
        // a target of 0.85 of it, with parity and headers on top, sent the
        // path's whole rate, and the queue stood until a second cut.
        let mut lowered = (beta * delivered / self.spend).min(self.target * 0.95);
        // What a screen that sent little received takes the target down by
        // half at most (`CUT_MOST`); if the queue outlasts that, the next
        // cut goes on from there.
        if !shown {
            lowered = lowered.max(CUT_MOST * self.target);
        }
        let lowered = lowered.clamp(self.floor, self.cap);
        match why {
            Why::Queue => {
                // The first cut since the queue was last clear may be
                // undone (`maybe_undo`); a second means the queue
                // outlasted it.
                self.cut = (self.episode_cuts == 0).then_some(Cut {
                    at: t,
                    target: self.target,
                    lowered,
                    limit_at: self.limit_at,
                    limited: self.limited,
                    state: self.state,
                    last_decrease: self.last_decrease,
                    sent: self.sent,
                    clear: 0,
                });
                self.episode_cuts = self.episode_cuts.saturating_add(1);
                self.burst_read = None;
                if let Some((at, limit)) = self.released.take()
                    && t.saturating_sub(at) < RELEASE_JUDGED
                    && (delivered / limit - 1.0).abs() < SAME_LIMIT
                {
                    self.no_release_until = Some(t + RELEASE_DISTRUST);
                }
                // A limit is what the path showed, never what a screen
                // that sent little happened to send.
                if shown {
                    self.limit_repeated = self
                        .limit_at
                        .is_some_and(|l| (delivered / l - 1.0).abs() < SAME_LIMIT);
                    self.limit_at = Some(delivered);
                    self.limited = true;
                    self.recheck_at = None;
                    if !self.limit_repeated {
                        self.recheck_gap = RECHECK_FIRST;
                    }
                }
                // A cut for loss is taken back no higher than this one
                // left the target.
                if let Some(test) = &mut self.loss_test {
                    test.target = test.target.min(lowered);
                }
            }
            // No limit is taken from it until the loss has answered
            // (`read_loss_test`).
            Why::Loss => {
                self.loss_test = Some(LossTest {
                    target: self.target,
                    at: t,
                    loss: self.loss,
                    delivered,
                    judged: false,
                    answered: false,
                });
            }
        }
        self.target = lowered;
        self.last_decrease = Some(t);
        self.state = PathState::Backing;
    }

    /// Raises the target: quickly while starting up, then carefully near
    /// the last limit, then faster the longer the path stays clear.
    fn increase(&mut self, t: Duration, dt: f64) {
        let app_limited = self.sending() < 0.5 * self.target;
        // The time since the last growth, not the last tick: ticks and
        // reports interleave, and a tick that waited for a late report grew
        // nothing, so the climb ran at about half the rate it is set to.
        let since = self
            .grown_at
            .map_or(dt, |at| t.saturating_sub(at).as_secs_f64())
            .min(0.25);
        self.grown_at = Some(t);
        if self.state == PathState::Startup {
            // Quickly, until the path shows a limit.
            let growth = if self.reports_seen && self.queue_ms < STARTUP_EMPTY_MS {
                STARTUP_GROWTH
            } else {
                STARTUP_GROWTH_SLOW
            };
            let mut grown = self.target * growth.powf(since);
            // Where no burst has measured the path: that says more than what
            // a screen happens to send, and the proof bounds it below.
            if !app_limited && self.latest_received > 0.0 && self.burst_stands().is_none() {
                grown = grown.min(STARTUP_AHEAD * self.latest_received);
            }
            if let Some(bound) = self.proof_bound() {
                grown = grown.min(bound);
            }
            // Nor past what the last frames' trains showed: on a path
            // slower than the climb, the first keyframe already measured
            // it.
            // Whatever the screen sends: a climb that waits for a burst to
            // say the reading was the radio's costs a moment, one past a
            // slow path's rate a queue.
            if let Some(train) = self.train_now.filter(|&k| !self.outdone(k)) {
                grown = grown.min(self.cruise(train));
            }
            self.target = grown.max(self.target).min(self.cap);
            return;
        }
        self.state = PathState::Clear;
        let clear_from = *self.clear_since.get_or_insert(t);
        // At a limit the trains show, the path's rate is known: straight
        // back to just under it (`hold_to_trains` keeps it there).
        if self.train_limit
            && let Some(rate) = self.path_rate()
            && self.target < self.cruise(rate)
            && !app_limited
        {
            self.target = self.cruise(rate).min(self.cap);
            return;
        }
        // With no limit shown, as quickly as at the start up to what the
        // path has proven, and no further: after an idle stretch the screen
        // turning busy raises the bound a report at a time, and the target
        // follows it, rather than creeping up a few percent a second.
        if self.limit_at.is_none()
            && let Some(bound) = self.proof_bound()
        {
            let grown = (self.target * STARTUP_GROWTH.powf(since))
                .min(bound)
                .min(self.cap);
            let grown = match self.train_now.filter(|&k| !self.outdone(k)) {
                Some(train) => grown.min(self.cruise(train).max(self.target)),
                None => grown,
            };
            if grown > self.target {
                self.target = grown;
                return;
            }
        }
        // Well under where the path last showed its limit, it is safe to
        // climb quickly back to near it; near it, carefully.
        if let Some(l) = self.limit_at.filter(|&l| self.target < 0.8 * l) {
            self.target = (self.target * (1.0 + 0.3 * since))
                .min(0.8 * l)
                .min(self.cap);
            return;
        }
        let near = self.limit_at.is_some_and(|l| self.target < 1.1 * l);
        if app_limited && self.limit_at.is_some_and(|l| self.target >= l) {
            // The screen sends less than the target: rising further would
            // only be a guess about the path, paid for when it next moves.
            return;
        }
        let grown = if near {
            let l = self.limit_at.unwrap_or(self.target);
            self.target + (0.05 * l).max(50.0) * since
        } else {
            let secs = t.saturating_sub(clear_from).as_secs_f64();
            let rate = (0.1 + 0.03 * secs).min(0.5);
            self.target * (1.0 + rate * since)
        };
        self.target = grown.min(self.cap);
        if self.limit_at.is_some_and(|l| self.target > 2.0 * l) {
            self.limit_at = None;
            self.limit_repeated = false;
        }
        if self.target >= 0.9 * self.cap {
            self.limited = false;
        }
    }
}

/// A stream said to be reduced is said to be at full quality again only
/// once it has been so this long. A cut that is undone a moment later (a
/// radio's stall, `maybe_undo`) and a loss that comes and goes each said
/// "reduced" and "at full quality" in turn, several times a second, to
/// the log, to the viewer and to the pacer, which sends differently for
/// each.
const REDUCED_HOLD: Duration = Duration::from_secs(2);

/// Whether the stream is said to be reduced: at once when it is, and no
/// longer only after `REDUCED_HOLD` at full quality.
#[derive(Debug, Default)]
pub struct Reduced {
    said: bool,
    full_since: Option<Duration>,
}

impl Reduced {
    /// Takes whether the stream is reduced now, and returns what is said
    /// of it.
    pub fn update(&mut self, t: Duration, reduced: bool) -> bool {
        if reduced {
            self.said = true;
            self.full_since = None;
        } else if self.said {
            let since = *self.full_since.get_or_insert(t);
            if t.saturating_sub(since) >= REDUCED_HOLD {
                self.said = false;
                self.full_since = None;
            }
        }
        self.said
    }
}

/// Loss above this share, with frames paced loosely, is taken for a path
/// that drops what arrives fast, and answered by pacing gently
/// ([`Gentle`]): the share above which parity is raised too
/// (`LOSS_PARITY`).
const GENTLE_LOSS: f32 = 0.01;
/// How long gentle pacing lasts past the last such loss; twice as long
/// each time the loss is back within `GENTLE_AGAIN` of its end, up to
/// `GENTLE_HOLD_MOST`.
const GENTLE_HOLD: Duration = Duration::from_secs(30);
const GENTLE_HOLD_MOST: Duration = Duration::from_secs(16 * 60);
const GENTLE_AGAIN: Duration = Duration::from_secs(10);

/// Whether the path loses what it is sent fast, so that frames are paced
/// gently (`crate::steer::Pacer`).
///
/// A path can carry far more than the stream and still hold little: a
/// relay or a radio with a queue of a few dozen packets drops the rest of
/// a frame that arrives at once, with no delay to show for it. Cutting
/// the rate does not mend that (`LOSS_JUDGED`), and the round trip does
/// not show it; sending the same frame more slowly does. So loss is first
/// answered by the pace: gently from the first reading over
/// `GENTLE_LOSS`, and for `GENTLE_HOLD` after the last. Loss that is back
/// as soon as the pace is loose again is the pace's doing, and each time
/// the hold doubles, so such a path is tried loosely ever less often;
/// loss that never stops while paced gently is the radio's own, and
/// costs the largest frames a few milliseconds.
#[derive(Debug)]
pub struct Gentle {
    until: Option<Duration>,
    hold: Duration,
}

impl Default for Gentle {
    fn default() -> Self {
        Self {
            until: None,
            hold: GENTLE_HOLD,
        }
    }
}

impl Gentle {
    /// Takes the share of packets lost lately, and returns whether to
    /// pace gently now.
    pub fn update(&mut self, t: Duration, loss: f32) -> bool {
        if loss > GENTLE_LOSS {
            match self.until {
                // Lost again soon after the pace was let loose.
                Some(until) if t > until && t - until <= GENTLE_AGAIN => {
                    self.hold = (self.hold * 2).min(GENTLE_HOLD_MOST);
                }
                // Long after: another matter, taken as the first was.
                Some(until) if t > until => self.hold = GENTLE_HOLD,
                _ => {}
            }
            self.until = Some(t + self.hold);
        }
        self.until.is_some_and(|until| t <= until)
    }
}

/// The share of its ceiling a viewer that puts the delay first (Games) is
/// sent at most while [`SendsLess`] says so. No lower: under this a stream
/// is said to be reduced (`crate::steer`).
const LESS_SHARE: f64 = 0.7;
/// How long the loss is averaged over to judge it, after `LESS_SETTLES`,
/// which it takes to show what is sent now.
const LESS_READ: Duration = Duration::from_millis(2000);
const LESS_SETTLES: Duration = Duration::from_millis(1000);
/// Sending less is kept when it leaves this share of the loss or under.
const LESS_HELPS: f64 = 0.5;
/// Where it did not help, how long until it is tried again.
const LESS_AGAIN: Duration = Duration::from_secs(60);

/// Whether to send a viewer that puts the delay first less than its ceiling,
/// because its path still loses what it is sent gently.
///
/// A path with a very short queue drops the end of each frame however it is
/// paced, and a smaller frame fits: measured, a queue of sixteen packets
/// lost 14% of a stream at its ceiling and 3% at `LESS_SHARE` of it. A
/// radio's own loss is the same at either, and there the detail would be
/// given up for nothing. So it is tried, and kept only where the loss
/// answers.
#[derive(Debug, Default)]
pub struct SendsLess {
    /// What the loss came to at the ceiling, while less is sent to compare.
    trying: Option<f64>,
    kept: bool,
    /// The reading under way: when it began, the sum and the count.
    read: Option<(Duration, f64, u32)>,
    not_before: Duration,
}

impl SendsLess {
    /// The most to send, of a ceiling of `cap_kbps`, while less is sent.
    pub fn most_kbps(cap_kbps: u32) -> u32 {
        (LESS_SHARE * cap_kbps as f64).ceil() as u32
    }

    /// Takes whether frames are paced gently for the path's loss
    /// ([`Gentle`]) and the loss now, and returns whether to send less.
    pub fn update(&mut self, t: Duration, gentle: bool, loss: f32) -> bool {
        if !gentle {
            *self = Self::default();
            return false;
        }
        if self.kept || t < self.not_before {
            return self.kept;
        }
        let (since, sum, count) = self.read.get_or_insert((t, 0.0, 0));
        let lasted = t.saturating_sub(*since);
        if lasted >= LESS_SETTLES {
            *sum += loss as f64;
            *count += 1;
        }
        if lasted >= LESS_SETTLES + LESS_READ {
            let loss = *sum / *count as f64;
            self.read = None;
            match self.trying.take() {
                None if loss > GENTLE_LOSS as f64 => self.trying = Some(loss),
                None => {}
                Some(before) if loss <= LESS_HELPS * before => self.kept = true,
                Some(_) => self.not_before = t + LESS_AGAIN,
            }
        }
        self.kept || self.trying.is_some()
    }
}

/// Bits per pixel per frame below which text smears: the frame rate (then
/// the size) steps down.
const BPP_LOW: f64 = 0.015;
/// And at or above which, at the next rung up, it steps back up.
const BPP_HIGH: f64 = 0.022;
const STEP_DOWN_AFTER: Duration = Duration::from_secs(1);
const STEP_UP_AFTER: Duration = Duration::from_secs(3);
/// Parity changes at most this often.
const PARITY_EVERY: Duration = Duration::from_secs(2);
/// Parity on a path that is the limit and has lost under `LOSS_FREE` of
/// its packets for `LEAN_AFTER`: the first loss is answered by a resend,
/// a round trip late, and by the full share from then on.
const LEAN_PARITY: u8 = 10;
/// The least parity while the path loses more than 1% of its packets: two
/// datagrams for a frame of five or more.
const LOSS_PARITY: u8 = 21;
const LOSS_FREE: f32 = 0.001;
const LEAN_AFTER: Duration = Duration::from_secs(3);
/// Bytes on the wire for each byte of video: the 32-byte header per
/// datagram of about 1150, and QUIC's own framing.
const OVERHEAD: f64 = 1.06;
/// The share of what a viewer's decoder shows that it is sent, so what
/// waits for it drains.
const DECODER_SHARE: f64 = 0.8;
/// The fewest frames a second a decoder's limit leaves: a picture that
/// still moves.
const DECODER_FPS_LEAST: u32 = 2;
/// Bits per pixel at most while a decoder sets the frame rate: fewer
/// frames would each get more bits, and a software decoder spends its
/// time on bits as well as pixels.
const DECODER_BPP_MOST: f64 = 0.2;

/// Bits per pixel at most while this computer's encoder sets the frame
/// rate: an encoder on the CPU spends its time on bits as well as pixels,
/// and fewer frames would each get more of them.
const HOST_BPP_MOST: f64 = 0.2;
/// The fewest frames a second the host's own limit leaves.
const HOST_FPS_LEAST: u32 = 5;

/// How the target is spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spend {
    /// What the encoder aims at, video only.
    pub encoder_kbps: u32,
    pub fps: u32,
    /// Parity per frame, in percent of its data fragments.
    pub parity: u8,
    /// The picture's size, in percent of the full size (each side).
    pub scale: u8,
    /// The frame rate or size is lower than the target affords, for the
    /// viewer's decoder.
    pub decoder: bool,
    /// The frame rate is lower than the target affords, for this
    /// computer's own encoder.
    pub host: bool,
}

/// What the ladder needs to know about the session.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// The full-size picture, in pixels.
    pub pixels: u64,
    /// The frame rate agreed at connect.
    pub max_fps: u32,
    /// The parity the host's settings ask for.
    pub parity: u8,
    /// Sound's share of the target, kilobits per second.
    pub audio_kbps: u32,
    /// Whether the host can scale the picture cheaply.
    pub can_scale: bool,
    /// What this viewer would have given up first.
    pub gives_up: GivesUp,
}

pub struct Ladder {
    shape: Shape,
    /// Rungs, best first: (frame rate, scale percent).
    rungs: Vec<(u32, u8)>,
    rung: usize,
    /// Since when the current rung has been too rich, or the next one up
    /// affordable.
    low_since: Option<Duration>,
    high_since: Option<Duration>,
    /// The next update chooses the rung the target affords with no wait
    /// (`Ladder::fit_at_once`).
    first: bool,
    parity: u8,
    parity_changed: Option<Duration>,
    /// Since when no loss has been seen, and whether parity is lean for it.
    loss_free_since: Option<Duration>,
    lean: bool,
    /// The most the viewer's decoder shows, pixels a second
    /// ([`decoder::DecoderGauge`]); `None` while it keeps up. And the
    /// largest frame its rung sends, in pixels, whatever the scale asked
    /// (a second encode in software is never more than half as wide).
    decoder_pps: Option<f64>,
    decoder_frame_most: f64,
    /// The most frames a second this computer's encoder is asked for
    /// ([`host::HostGauge`]); `None` while it keeps up.
    host_fps: Option<u32>,
}

/// The ladder's rungs for a session, best first: (frame rate, scale
/// percent). A viewer that gives up the frame rate first keeps every pixel
/// until a quarter of the frames is not enough; one that gives up size
/// first keeps every frame until the picture is half as wide.
fn rungs(shape: &Shape) -> Vec<(u32, u8)> {
    let full = shape.max_fps.max(1);
    let mut rates: Vec<u32> = Vec::with_capacity(3);
    for fps in [full, full / 2, full / 4] {
        if fps >= 5 && rates.last() != Some(&fps) {
            rates.push(fps);
        }
    }
    if rates.is_empty() {
        rates.push(full);
    }
    let sizes: &[u8] = if shape.can_scale { &[75, 50] } else { &[] };
    let mut rungs = Vec::with_capacity(rates.len() + sizes.len());
    match shape.gives_up {
        GivesUp::FrameRate => {
            rungs.extend(rates.iter().map(|&fps| (fps, 100)));
            let slowest = *rates.last().unwrap();
            rungs.extend(sizes.iter().map(|&scale| (slowest, scale)));
        }
        GivesUp::Size => {
            rungs.push((full, 100));
            rungs.extend(sizes.iter().map(|&scale| (full, scale)));
            let smallest = sizes.last().copied().unwrap_or(100);
            rungs.extend(rates[1..].iter().map(|&fps| (fps, smallest)));
        }
    }
    rungs
}

impl Ladder {
    pub fn new(shape: Shape) -> Self {
        let rungs = rungs(&shape);
        Self {
            shape,
            rungs,
            rung: 0,
            low_since: None,
            high_since: None,
            first: false,
            parity: shape.parity,
            parity_changed: None,
            loss_free_since: None,
            lean: false,
            decoder_pps: None,
            decoder_frame_most: f64::INFINITY,
            host_fps: None,
        }
    }

    /// The most frames a second this computer's encoder is asked for from
    /// now on (`None` while it keeps up).
    pub fn set_host(&mut self, fps: Option<u32>) {
        self.host_fps = fps;
    }

    /// The most the viewer's decoder shows, pixels a second, from now on
    /// (`None` while it keeps up), and the largest frame its rung sends.
    pub fn set_decoder(&mut self, pps: Option<f64>, frame_most: f64) {
        self.decoder_pps = pps;
        self.decoder_frame_most = frame_most;
    }

    /// The size of a frame sent at `scale` percent, in pixels.
    fn pixels_at(&self, scale: u8) -> f64 {
        let s = scale as f64 / 100.0;
        (self.shape.pixels as f64 * s * s)
            .min(self.decoder_frame_most)
            .max(1.0)
    }

    /// `spend`, within what the viewer's decoder shows: the size of the
    /// first rung from the one in use whose frames it shows, as many
    /// frames a second of it as it shows, and no more bits a frame than
    /// `DECODER_BPP_MOST`. As the ladder steps, frame rate before size for
    /// a viewer that gives up frame rate first, size first for one that
    /// gives up size.
    pub fn within_decoder(&self, spend: Spend) -> Spend {
        let Some(limit) = self.decoder_pps else {
            return spend;
        };
        let budget = limit * DECODER_SHARE;
        let costs = |(fps, scale): (u32, u8)| fps as f64 * self.pixels_at(scale);
        if costs((spend.fps, spend.scale)) <= budget {
            return spend;
        }
        let from = self
            .rungs
            .iter()
            .position(|&r| r == (spend.fps, spend.scale))
            .unwrap_or(self.rung);
        let scale = self.rungs[from..]
            .iter()
            .find(|&&r| costs(r) <= budget)
            .or(self.rungs.last())
            .map_or(spend.scale, |&(_, scale)| scale.min(spend.scale));
        let fps = ((budget / self.pixels_at(scale)).floor() as u32)
            .min(spend.fps)
            .max(DECODER_FPS_LEAST);
        let most = fps as f64 * self.pixels_at(scale) * DECODER_BPP_MOST / 1000.0;
        Spend {
            encoder_kbps: (spend.encoder_kbps as f64).min(most).max(50.0).round() as u32,
            fps,
            scale,
            decoder: true,
            ..spend
        }
    }

    /// `spend`, within what this computer's own encoder makes: no more
    /// frames a second, and no more bits a frame than `HOST_BPP_MOST`. By
    /// frame rate alone, whatever the viewer would give up first: a frame
    /// fewer is that much less work for any encoder, where a smaller
    /// picture is not (OpenH264 took as long over a frame at 75% of 1080p
    /// as at all of it, scaling it down costing what encoding less saved),
    /// and a new frame rate costs the stream nothing where a new size
    /// costs it a keyframe.
    pub fn within_host(&self, spend: Spend) -> Spend {
        let Some(fps) = self.host_fps.map(|fps| fps.max(HOST_FPS_LEAST)) else {
            return spend;
        };
        if fps >= spend.fps {
            return spend;
        }
        let most = fps as f64 * self.pixels_at(spend.scale) * HOST_BPP_MOST / 1000.0;
        Spend {
            encoder_kbps: (spend.encoder_kbps as f64).min(most).max(50.0).round() as u32,
            fps,
            host: true,
            ..spend
        }
    }

    /// `spend`, within both: what the viewer's decoder shows, then what
    /// this computer makes.
    pub fn within_both(&self, spend: Spend) -> Spend {
        self.within_host(self.within_decoder(spend))
    }

    /// The session starts at a rate measured for this path (the start
    /// probe found it slower than the start, or the device's last session
    /// ended lower): the first update takes the rung that rate affords at
    /// once. At 2 Mb/s, the first second at 60 frames a second of 1080p
    /// motion made NVENC send twice its bitrate, and queued 120 to 280 ms.
    /// Not at the ordinary start, which climbs within a second.
    pub fn fit_at_once(&mut self) {
        self.first = true;
    }

    /// A new frame rate agreed and what gives way first, for a viewer
    /// that chose another picture preset mid-session: the rungs are made
    /// again, and the next update takes the one the target affords at
    /// once.
    pub fn set_shape(&mut self, max_fps: u32, gives_up: GivesUp) {
        self.shape.max_fps = max_fps;
        self.shape.gives_up = gives_up;
        self.rungs = rungs(&self.shape);
        self.rung = 0;
        (self.low_since, self.high_since) = (None, None);
        self.first = true;
    }

    /// The full-size picture changed size.
    pub fn set_pixels(&mut self, pixels: u64) {
        self.shape.pixels = pixels;
    }

    fn bpp(&self, video_kbps: f64, rung: usize) -> f64 {
        let (fps, scale) = self.rungs[rung];
        let s = scale as f64 / 100.0;
        let pixels = (self.shape.pixels as f64 * s * s).max(1.0);
        video_kbps * 1000.0 / (fps as f64 * pixels)
    }

    pub fn update(&mut self, t: Duration, d: &Decision) -> Spend {
        // Parity: more when loss is seen on a path that is not full, less
        // when the path itself is the limit, never above half the data.
        let base = self.shape.parity;
        // Heavy loss with no queue behind it is no full path: parity is
        // what answers it, and halving it there left a stream losing a
        // quarter of its packets with 7% parity.
        let congested = matches!(d.state, PathState::Backing | PathState::Holding) && !d.for_loss;
        if d.loss > LOSS_FREE {
            self.loss_free_since = None;
        } else if self.loss_free_since.is_none() {
            self.loss_free_since = Some(t);
        }
        // Lean on a path that is the limit and loses nothing: there every
        // byte of parity is one the picture does not get, or one more in
        // the link's queue, and parity rounds up, so a frame of seven
        // datagrams carried two more at 15% (29%) and carries one at 10%.
        let lean = d.limited
            && self
                .loss_free_since
                .is_some_and(|since| t.saturating_sub(since) >= LEAN_AFTER);
        let want = if base == 0 {
            0
        } else if congested {
            (base / 2).max(5)
        } else if d.loss > 0.01 {
            // At least `LOSS_PARITY`: the share rounds up to whole
            // datagrams, and 15 to 20% of a frame of five or six is one,
            // which 5% loss beats in one frame of twenty-three; two, one
            // in a hundred and seventy.
            let from_loss = 5.0 + 3.0 * d.loss as f64 * 100.0;
            (from_loss.round() as u8).clamp(base.max(LOSS_PARITY), 50)
        } else if lean {
            LEAN_PARITY.min(base)
        } else {
            base
        };
        // Back from lean at once: the loss that ends it is already here.
        let from_lean = self.lean && !lean && want > self.parity;
        if want != self.parity
            && (from_lean
                || self
                    .parity_changed
                    .is_none_or(|at| t.saturating_sub(at) >= PARITY_EVERY))
        {
            self.parity = want;
            self.parity_changed = Some(t);
            self.lean = lean && want < base;
        }

        let video = ((d.target_kbps as f64 - self.shape.audio_kbps as f64)
            / (1.0 + self.parity as f64 / 100.0)
            / OVERHEAD)
            .max(50.0);

        if std::mem::take(&mut self.first) {
            while self.rung + 1 < self.rungs.len() && self.bpp(video, self.rung) < BPP_LOW {
                self.rung += 1;
            }
        }
        // Frame rate, then size: down when a frame gets too few bits to keep
        // text sharp, up when the next rung up would get plenty. Not for a
        // target held near what an idle screen uses: it rises with the
        // screen, and a lowered frame rate would take seconds to return.
        if self.bpp(video, self.rung) < BPP_LOW && self.rung + 1 < self.rungs.len() && !d.held {
            let since = *self.low_since.get_or_insert(t);
            if t.saturating_sub(since) >= STEP_DOWN_AFTER {
                self.rung += 1;
                self.low_since = None;
            }
        } else {
            self.low_since = None;
        }
        if self.rung > 0 && self.bpp(video, self.rung - 1) >= BPP_HIGH {
            let since = *self.high_since.get_or_insert(t);
            if t.saturating_sub(since) >= STEP_UP_AFTER {
                // To the best rung the target affords, not by way of those
                // between: each size on the way is a keyframe, and three
                // seconds more of a small picture.
                while self.rung > 0 && self.bpp(video, self.rung - 1) >= BPP_HIGH {
                    self.rung -= 1;
                }
                self.high_since = None;
            }
        } else {
            self.high_since = None;
        }
        let (fps, scale) = self.rungs[self.rung];
        self.within_both(Spend {
            encoder_kbps: video.round() as u32,
            fps,
            parity: self.parity,
            scale,
            decoder: false,
            host: false,
        })
    }
}

#[cfg(test)]
mod tests;
