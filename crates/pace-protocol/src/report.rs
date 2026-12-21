//! Receiver reports: what the viewer saw of the video in the last tenth of
//! a second, so the host's rate controller can tell a queue building on the
//! way to the viewer from one building on the way back, and how its decoder
//! keeps up with what arrives.
//!
//! The host already knows the round trip and which packets QUIC declared
//! lost. What it cannot know is the delay in one direction: a round trip
//! also grows when the viewer's uplink is busy (a file being sent), which
//! says nothing about the video's path. The viewer can measure that delay
//! for each frame, up to a constant offset between the two clocks, from the
//! header every video datagram already carries: when it arrived, less when
//! the host began sending it (`capture_us + host_us`). The offset cancels
//! out of a trend, which is all the controller reads.
//!
//! Receiver report, viewer to host, a datagram about every 100 ms:
//!
//! ```text
//!  0  u8   kind            4 = receiver report
//!  1  u8   flags           bit 0: `decoded` holds a frame
//!  2  u16  stream          the stream `decoded` is of (`crate::video`)
//!  4  u32  seq             one more for each report, wrapping
//!  8  u32  interval_us     microseconds this report covers
//! 12  u32  bytes           video datagram bytes received in it, headers
//!                          and parity included
//! 16  u32  packets         video datagrams received in it
//! 20  u16  samples         frames whose first datagram arrived in it
//! 22  u16  train           how fast the frames' own datagrams arrived, in
//!                          units of 16 kbit/s (the median over the frames
//!                          that ended in the interval; see below). 0 when
//!                          no frame was long enough to tell
//! 24  i64  delay_us        the smallest one-way delay among those frames:
//!                          arrival on the viewer's clock less the host's
//!                          `capture_us + host_us`. Meaningless when
//!                          `samples` is 0
//! 32  u32  decoded         the newest frame the viewer's decoder took:
//!                          it has every frame it needs up to this one,
//!                          which a host's encoder may refer back to when
//!                          the frames after it are lost (`crate::video`,
//!                          "Recovery")
//! 36  u16  finished        frames the decoder finished in it: shown, or
//!                          passed over for a later picture
//! 38  u16  behind_ms       how long, now, frames have waited for the
//!                          decoder past what it holds (see below)
//! ```
//!
//! **Behind.** Frames handed toward the decoder (queued for it, or in it)
//! and not yet finished are waiting. A decoder may hold up to two of them
//! until later ones come ([`DECODER_HOLDS`]), so `behind_ms` is the time
//! since the frame two after the oldest waiting one arrived: 0 while two
//! or fewer wait, and on a still screen, where a frame held for the next
//! is not a decoder behind. A host that sees it stay up while `finished`
//! stays under `samples` sends that viewer fewer pixels a second.
//!
//! **Trains.** A host sends a frame's datagrams as one burst, faster than
//! its target rate. A link slower than the burst spreads them out: they
//! arrive at the link's own rate, whatever the stream's average is. So each
//! frame of several datagrams measures the path as it crosses it, with no
//! extra traffic and no queue: the bytes after the frame's first datagram,
//! over the time from the first datagram's arrival to the last one's. A
//! reading well above the stream's rate says only that the path carries at
//! least that; one near it is the path's limit. `train` carries the median
//! of the interval's readings, so one frame that the viewer read late (in a
//! batch, too fast) or that a radio held (too slow) does not decide it.
//!
//! **Probes.** A host learns more of a path by sending datagrams no viewer
//! shows: video datagrams with no capture time (`capture_us` 0), of a frame
//! numbered far behind. Reports count their bytes, and they are never a
//! delay sample. A viewer reads datagrams and reports from the moment it
//! has said `Hello`, and before the session's first frame such datagrams
//! are the host's *start probe*: they make a train of their own, which
//! ends at its last data fragment (`index` one less than `count`) or at
//! the next report, and the viewer reports at once when one ends
//! ([`ReportBuilder::take_probe`]). Later on, several of them cut from one
//! payload are a *burst*, read the same way: the report sent at once
//! carries the burst's train and not the frames'. A single one belongs to
//! no train.

use bytes::{BufMut, Bytes, BytesMut};

/// The first byte of a receiver report.
pub const KIND_REPORT: u8 = 4;
/// A report's length: a host ignores one of any other.
pub const REPORT_LEN: usize = 40;
/// Frames a decoder may hold until later ones come, which `behind_ms`
/// does not count (Android's software H.264 decoder holds two).
pub const DECODER_HOLDS: usize = 2;
const FLAG_DECODED: u8 = 1;

/// The unit of a report's `train` field, kilobits per second: 16 bits of
/// it reach a gigabit, and a faster path reads as that.
pub const TRAIN_UNIT_KBPS: u32 = 16;
/// A frame measures the path when it has at least this many datagrams
/// (parity included): three gaps between arrivals.
pub const TRAIN_MIN_DATAGRAMS: u32 = 4;
/// Readings kept per report, for their median: more frames than arrive in
/// a tenth of a second at 120 a second.
const TRAIN_READINGS: usize = 16;

/// How often a viewer reports.
pub const REPORT_EVERY_US: u64 = 100_000;

/// What video reached a viewer over about 100 ms (docs/protocol.md,
/// section 7.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReceiverReport {
    /// The stream `decoded` is of.
    pub stream: u16,
    pub seq: u32,
    pub interval_us: u32,
    pub bytes: u32,
    pub packets: u32,
    pub samples: u16,
    /// How fast frames' own datagrams arrived, kilobits per second, rounded
    /// to `TRAIN_UNIT_KBPS`; 0 when unknown.
    pub train_kbps: u32,
    pub delay_us: i64,
    /// The newest frame the viewer handed its decoder, once there is one.
    pub decoded: Option<u32>,
    /// Frames its decoder finished in the interval: shown, or passed over
    /// for a later picture.
    pub finished: u16,
    /// How long frames have waited for its decoder past what it holds,
    /// in milliseconds, as the report was taken; 0 while it keeps up.
    pub behind_ms: u16,
}

impl ReceiverReport {
    /// The datagram, ready to send.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(REPORT_LEN);
        buf.put_u8(KIND_REPORT);
        buf.put_u8(if self.decoded.is_some() {
            FLAG_DECODED
        } else {
            0
        });
        buf.put_u16_le(self.stream);
        buf.put_u32_le(self.seq);
        buf.put_u32_le(self.interval_us);
        buf.put_u32_le(self.bytes);
        buf.put_u32_le(self.packets);
        buf.put_u16_le(self.samples);
        // Rounded up, so a slow path's reading is never the 0 of "unknown".
        buf.put_u16_le(
            self.train_kbps
                .div_ceil(TRAIN_UNIT_KBPS)
                .min(u16::MAX as u32) as u16,
        );
        buf.put_i64_le(self.delay_us);
        buf.put_u32_le(self.decoded.unwrap_or(0));
        buf.put_u16_le(self.finished);
        buf.put_u16_le(self.behind_ms);
        buf.freeze()
    }

    /// Reads a report; anything else, or a malformed one, is `None`.
    pub fn parse(pkt: &[u8]) -> Option<Self> {
        if pkt.len() != REPORT_LEN || pkt[0] != KIND_REPORT {
            return None;
        }
        let u16_at = |i: usize| u16::from_le_bytes([pkt[i], pkt[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes(pkt[i..i + 4].try_into().unwrap());
        Some(Self {
            stream: u16_at(2),
            seq: u32_at(4),
            interval_us: u32_at(8),
            bytes: u32_at(12),
            packets: u32_at(16),
            samples: u16_at(20),
            train_kbps: u16_at(22) as u32 * TRAIN_UNIT_KBPS,
            delay_us: i64::from_le_bytes(pkt[24..32].try_into().unwrap()),
            decoded: (pkt[1] & FLAG_DECODED != 0).then(|| u32_at(32)),
            finished: u16_at(36),
            behind_ms: u16_at(38),
        })
    }

    /// The video received per second over the report's interval, in
    /// kilobits.
    pub fn kbps(&self) -> u32 {
        if self.interval_us == 0 {
            return 0;
        }
        (self.bytes as u64 * 8_000 / self.interval_us as u64) as u32
    }
}

/// Builds reports from the video datagrams a viewer receives. Cheap enough
/// to call for every datagram: a few comparisons, no allocation.
#[derive(Debug, Default)]
pub struct ReportBuilder {
    seq: u32,
    since_us: u64,
    bytes: u32,
    packets: u32,
    samples: u16,
    delay_us: i64,
    /// The stream followed (`crate::video`): frames are numbered within
    /// one, and the host moves a viewer between its two.
    stream: u16,
    /// The latest capture time among the frames seen of it.
    newest_us: u64,
    /// The newest frame number seen, so only the first datagram of each new
    /// frame is a delay sample: later ones also carry the time the frame
    /// took to leave, and resends are late on purpose.
    newest: Option<u32>,
    /// The newest frame's train so far: when its first datagram arrived
    /// and its last, the bytes after the first, and its datagrams.
    train_first_us: u64,
    train_last_us: u64,
    train_bytes: u32,
    train_datagrams: u32,
    /// The trains that ended in this interval, kilobits per second.
    trains: [u32; TRAIN_READINGS],
    trains_len: usize,
    /// The start probe's train so far, as for a frame's; and whether one
    /// ended since the last report, which then goes at once.
    probe_first_us: u64,
    probe_last_us: u64,
    probe_bytes: u32,
    probe_datagrams: u32,
    probe_ended: bool,
    /// The newest frame handed to the decoder, and its stream.
    decoded: Option<(u16, u32)>,
    /// Frames the decoder finished since the last report, and how far
    /// behind it is now, as the viewer last said.
    finished: u32,
    behind_ms: u32,
}

impl ReportBuilder {
    /// A builder that has seen nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Notes one datagram that arrived at `now_us` (viewer clock, Unix
    /// micros). Anything but video is ignored.
    pub fn on_datagram(&mut self, pkt: &[u8], now_us: u64) {
        if pkt.len() < crate::video::HEADER_LEN || pkt[0] != crate::video::KIND_VIDEO {
            return;
        }
        if self.since_us == 0 {
            self.since_us = now_us;
        }
        self.bytes = self.bytes.saturating_add(pkt.len() as u32);
        self.packets = self.packets.saturating_add(1);
        let stream = u16::from_le_bytes([pkt[2], pkt[3]]);
        let capture_us = u64::from_le_bytes(pkt[16..24].try_into().unwrap());
        // A probe: counted above, and never a delay sample. The start
        // probe's datagrams, and a burst's, make a train of their own.
        if capture_us == 0 {
            self.on_probe(pkt, now_us);
            return;
        }
        if stream != self.stream {
            // Of the stream this viewer was moved off, or a probe (which
            // carries no capture time): counted above, part of no train.
            if capture_us <= self.newest_us {
                return;
            }
            // The host moved this viewer to its other stream, whose
            // frames are numbered apart.
            self.end_train();
            self.train_datagrams = 0;
            self.stream = stream;
            self.newest = None;
        }
        let frame = u32::from_le_bytes(pkt[4..8].try_into().unwrap());
        // Wrapping comparison: a frame within half the number space ahead
        // of the newest is newer.
        let newer = self
            .newest
            .is_none_or(|n| frame != n && frame.wrapping_sub(n) < 1 << 31);
        if !newer {
            // More of the newest frame: its train goes on. Datagrams of
            // older frames (resends, probes) belong to no train.
            if self.newest == Some(frame) {
                self.train_last_us = now_us;
                self.train_bytes = self.train_bytes.saturating_add(pkt.len() as u32);
                self.train_datagrams += 1;
            }
            return;
        }
        self.end_train();
        self.newest = Some(frame);
        self.newest_us = self.newest_us.max(capture_us);
        (self.train_first_us, self.train_last_us) = (now_us, now_us);
        (self.train_bytes, self.train_datagrams) = (0, 1);
        let host_us = u32::from_le_bytes(pkt[24..28].try_into().unwrap()) as u64;
        let delay = now_us as i64 - capture_us.wrapping_add(host_us) as i64;
        if self.samples == 0 || delay < self.delay_us {
            self.delay_us = delay;
        }
        self.samples = self.samples.saturating_add(1);
    }

    /// One datagram of the start probe or of a burst: its last data
    /// fragment ends the train.
    fn on_probe(&mut self, pkt: &[u8], now_us: u64) {
        let index = u16::from_le_bytes([pkt[8], pkt[9]]);
        let count = u16::from_le_bytes([pkt[10], pkt[11]]);
        if count < TRAIN_MIN_DATAGRAMS as u16 {
            return;
        }
        // One whose end was lost is not part of the next.
        if now_us.saturating_sub(self.probe_last_us) > REPORT_EVERY_US {
            (self.probe_bytes, self.probe_datagrams) = (0, 0);
        }
        if self.probe_datagrams == 0 {
            self.probe_first_us = now_us;
        } else {
            self.probe_bytes = self.probe_bytes.saturating_add(pkt.len() as u32);
        }
        self.probe_last_us = now_us;
        self.probe_datagrams += 1;
        if index.saturating_add(1) >= count {
            self.end_probe();
        }
    }

    /// The start probe's train is over: its rate is a reading, as a
    /// frame's would be.
    fn end_probe(&mut self) {
        if self.newest.is_some() {
            // A burst's reading is not one of the frames'.
            self.trains_len = 0;
        }
        if self.probe_datagrams >= TRAIN_MIN_DATAGRAMS && self.trains_len < TRAIN_READINGS {
            let span = self
                .probe_last_us
                .saturating_sub(self.probe_first_us)
                .max(1);
            let kbps = self.probe_bytes as u64 * 8_000 / span;
            self.trains[self.trains_len] =
                kbps.min(u16::MAX as u64 * TRAIN_UNIT_KBPS as u64) as u32;
            self.trains_len += 1;
            self.probe_ended = true;
        }
        (self.probe_bytes, self.probe_datagrams) = (0, 0);
    }

    /// A report now, however soon after the last, when the train of the
    /// start probe or of a burst just ended: the host waits on its reading.
    pub fn take_probe(&mut self, now_us: u64) -> Option<ReceiverReport> {
        if !std::mem::take(&mut self.probe_ended) {
            return None;
        }
        Some(self.report(now_us))
    }

    /// The newest frame the decoder took, which the next reports name.
    pub fn decoded(&mut self, stream: u16, frame: u32) {
        self.decoded = Some((stream, frame));
    }

    /// How the decoder keeps up, for the next report: frames it finished
    /// since the last one, and how long frames have waited for it past
    /// what it holds, in milliseconds.
    pub fn decoder(&mut self, finished: u32, behind_ms: u32) {
        self.finished = self.finished.saturating_add(finished);
        self.behind_ms = behind_ms;
    }

    /// The newest frame's train is over (a newer frame began): its rate is
    /// a reading, if it was long enough to give one.
    fn end_train(&mut self) {
        if self.train_datagrams < TRAIN_MIN_DATAGRAMS || self.trains_len == TRAIN_READINGS {
            return;
        }
        // Datagrams read in one batch arrive "at once": a path at least as
        // fast as the field can say.
        let span = self
            .train_last_us
            .saturating_sub(self.train_first_us)
            .max(1);
        let kbps = self.train_bytes as u64 * 8_000 / span;
        self.trains[self.trains_len] = kbps.min(u16::MAX as u64 * TRAIN_UNIT_KBPS as u64) as u32;
        self.trains_len += 1;
    }

    /// The report for the time since the last one, once `REPORT_EVERY_US`
    /// has passed. Reports keep coming while nothing arrives, so the host
    /// can tell a quiet screen from a broken link.
    pub fn take(&mut self, now_us: u64) -> Option<ReceiverReport> {
        if self.since_us == 0 {
            self.since_us = now_us;
            return None;
        }
        let interval = now_us.saturating_sub(self.since_us);
        // A tenth of the interval early still counts: the timer that calls
        // this fires every `REPORT_EVERY_US`, a little earlier or later
        // each time, and waiting for a full interval made about every
        // third report wait for the next tick and cover two. The interval
        // is sent as it was, so rates stay exact.
        if interval < REPORT_EVERY_US * 9 / 10 {
            return None;
        }
        // A start probe still arriving gives what it has shown so far.
        if self.probe_datagrams > 0 && self.newest.is_none() {
            self.end_probe();
            self.probe_ended = false;
        }
        Some(self.report(now_us))
    }

    /// The report for the time since the last one, and the next begun.
    fn report(&mut self, now_us: u64) -> ReceiverReport {
        let interval = now_us.saturating_sub(self.since_us);
        let report = ReceiverReport {
            stream: self.decoded.map_or(0, |(stream, _)| stream),
            decoded: self.decoded.map(|(_, frame)| frame),
            seq: self.seq,
            interval_us: interval.min(u32::MAX as u64) as u32,
            bytes: self.bytes,
            packets: self.packets,
            samples: self.samples,
            train_kbps: {
                // The median (the lower of the middle two), at least one
                // unit so a reading is never "unknown".
                let trains = &mut self.trains[..self.trains_len];
                trains.sort_unstable();
                match trains.len() {
                    0 => 0,
                    n => trains[(n - 1) / 2].max(TRAIN_UNIT_KBPS),
                }
            },
            delay_us: if self.samples > 0 { self.delay_us } else { 0 },
            finished: self.finished.min(u16::MAX as u32) as u16,
            behind_ms: self.behind_ms.min(u16::MAX as u32) as u16,
        };
        self.seq = self.seq.wrapping_add(1);
        self.since_us = now_us;
        (self.bytes, self.packets, self.samples) = (0, 0, 0);
        self.finished = 0;
        self.trains_len = 0;
        report
    }

    /// A report now, however soon after the last, if no video arrived
    /// since: while a viewer hears nothing from its host at all it says so
    /// often, so the first of these to get through tells the host the link
    /// is back (protocol section 7.8). `None` once anything has arrived:
    /// the next regular report covers that.
    pub fn take_empty(&mut self, now_us: u64) -> Option<ReceiverReport> {
        if self.since_us == 0 || self.packets > 0 {
            return None;
        }
        let report = ReceiverReport {
            stream: self.decoded.map_or(0, |(stream, _)| stream),
            decoded: self.decoded.map(|(_, frame)| frame),
            seq: self.seq,
            interval_us: now_us.saturating_sub(self.since_us).min(u32::MAX as u64) as u32,
            ..ReceiverReport::default()
        };
        self.seq = self.seq.wrapping_add(1);
        self.since_us = now_us;
        Some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{FrameMeta, Packetizer};

    #[test]
    fn a_report_round_trips_and_other_datagrams_are_not_reports() {
        let report = ReceiverReport {
            stream: 0,
            seq: 7,
            interval_us: 100_250,
            bytes: 26_000,
            packets: 23,
            samples: 6,
            train_kbps: 4_752,
            delay_us: -1_234_567,
            decoded: Some(1_234),
            finished: 11,
            behind_ms: 640,
        };
        let wire = report.encode();
        assert_eq!(wire.len(), REPORT_LEN);
        assert_eq!(ReceiverReport::parse(&wire), Some(report));
        assert_eq!((wire[1], &wire[32..36]), (1, &1_234u32.to_le_bytes()[..]));
        // A viewer that has decoded nothing yet says so with the flag.
        let none = ReceiverReport {
            decoded: None,
            ..report
        };
        assert_eq!(ReceiverReport::parse(&none.encode()), Some(none));
        assert_eq!(none.encode()[1], 0);
        // The train is rounded up to its unit and held at the field's top.
        assert_eq!(&wire[22..24], &297u16.to_le_bytes());
        let odd = ReceiverReport {
            train_kbps: 5,
            ..report
        };
        assert_eq!(ReceiverReport::parse(&odd.encode()).unwrap().train_kbps, 16);
        let fast = ReceiverReport {
            train_kbps: 3_000_000,
            ..report
        };
        assert_eq!(
            ReceiverReport::parse(&fast.encode()).unwrap().train_kbps,
            65_535 * 16
        );
        assert_eq!(report.kbps(), 2074);
        assert_eq!(&wire[36..], [11, 0, 0x80, 2]);
        assert_eq!(ReceiverReport::parse(&wire[..39]), None);
        let mut resend = wire.to_vec();
        resend[0] = crate::video::KIND_RESEND;
        assert_eq!(ReceiverReport::parse(&resend), None);
    }

    #[test]
    fn the_builder_samples_the_first_datagram_of_each_new_frame() {
        let mut packetizer = Packetizer::new(0);
        let mut out = Vec::new();
        let mut b = ReportBuilder::new();
        let t0 = 1_000_000_000u64;
        assert_eq!(b.take(t0), None);
        // Two frames sent 10 ms apart; each spends 1 ms in the host.
        for (frame, sent) in [(0u32, t0), (1, t0 + 10_000)] {
            let meta = FrameMeta {
                stream: 0,
                frame,
                keyframe: frame == 0,
                reduced: false,
                format: crate::control::Format::H264_420,
                capture_us: sent - 1_000,
                host_us: 1_000,
                recovers_from: None,
            };
            packetizer.packetize(meta, &[7u8; 3000], 1200, &mut out);
            // The first datagram 5 ms in flight, the rest later still.
            for (i, pkt) in out.iter().enumerate() {
                b.on_datagram(pkt, sent + 5_000 + i as u64 * 2_000);
            }
        }
        // A resend of frame 0, very late: not a sample.
        b.on_datagram(&out[0].clone(), t0 + 90_000);
        b.on_datagram(&[3u8; 40], t0 + 90_000); // audio: ignored
        // The decoder finished three frames and is a quarter second behind.
        b.decoder(3, 250);
        let r = b.take(t0 + 100_000).unwrap();
        assert_eq!((r.finished, r.behind_ms), (3, 250));
        assert_eq!(r.samples, 2);
        assert_eq!(r.delay_us, 5_000);
        assert_eq!(r.packets, 7);
        assert_eq!(r.interval_us, 100_000);
        // Nothing arrives: the next report still comes, empty.
        let r = b.take(t0 + 200_000).unwrap();
        assert_eq!((r.seq, r.samples, r.bytes, r.finished), (1, 0, 0, 0));
        // A timer that fires a moment early still gets a report each
        // tick, not one every other tick covering two.
        let r = b.take(t0 + 299_000).unwrap();
        assert_eq!(r.interval_us, 99_000);
        assert_eq!(b.take(t0 + 300_000), None);
        // In a silence, empty reports come as often as they are asked for,
        // and stop with the first datagram.
        let r = b.take_empty(t0 + 310_000).unwrap();
        assert_eq!((r.seq, r.interval_us, r.bytes), (3, 11_000, 0));
        b.on_datagram(&out[0].clone(), t0 + 315_000);
        assert_eq!(b.take_empty(t0 + 320_000), None);
    }

    /// A viewer the host moved to its other stream goes on sampling: the
    /// new stream's frames are numbered apart, and far behind or ahead
    /// they are still the newest. What comes late of the stream it left,
    /// and probes, are counted and sample nothing.
    #[test]
    fn the_builder_follows_a_viewer_to_the_hosts_other_stream() {
        let mut packetizer = Packetizer::new(0);
        let mut b = ReportBuilder::new();
        let t0 = 1_000_000_000u64;
        assert_eq!(b.take(t0), None);
        let mut datagram = |stream: u16, frame: u32, keyframe: bool, capture_us: u64| {
            let meta = FrameMeta {
                stream,
                frame,
                keyframe,
                reduced: false,
                format: crate::control::Format::H264_420,
                capture_us,
                host_us: 0,
                recovers_from: None,
            };
            let mut out = Vec::new();
            packetizer.packetize(meta, &[7u8; 500], 1200, &mut out);
            out.remove(0)
        };
        // The main stream, far along; each datagram 4 ms in flight.
        b.on_datagram(&datagram(0, 70_000, true, t0), t0 + 4_000);
        b.on_datagram(&datagram(0, 70_001, false, t0 + 10_000), t0 + 14_000);
        // Moved to the low stream, which has only just begun.
        b.on_datagram(&datagram(1, 3, true, t0 + 20_000), t0 + 23_000);
        b.on_datagram(&datagram(1, 4, false, t0 + 30_000), t0 + 33_000);
        // Late, of the stream it left; and a probe, with no capture time.
        b.on_datagram(&datagram(0, 70_002, true, t0 + 15_000), t0 + 60_000);
        b.on_datagram(&datagram(0, 9, false, 0), t0 + 61_000);
        b.on_datagram(&datagram(1, 5, false, t0 + 60_000), t0 + 63_000);
        let r = b.take(t0 + 100_000).unwrap();
        assert_eq!((r.packets, r.samples, r.delay_us), (7, 5, 3_000));
    }

    /// The host's start probe and its bursts later on measure the path as a
    /// frame would, and are reported as soon as they end: never a delay
    /// sample, never beside a frame's train, and a probe of single
    /// datagrams is no train.
    #[test]
    fn probes_cut_from_one_payload_measure_the_path() {
        let mut packetizer = Packetizer::new(0);
        let mut b = ReportBuilder::new();
        let t0 = 1_000_000_000u64;
        assert_eq!(b.take(t0), None);
        let probe = |packetizer: &mut Packetizer, frames: usize| {
            let meta = FrameMeta {
                stream: 0,
                frame: 0u32.wrapping_sub(1 << 30),
                keyframe: false,
                reduced: false,
                format: crate::control::Format::H264_420,
                capture_us: 0,
                host_us: 0,
                recovers_from: None,
            };
            let mut out = Vec::new();
            // Datagrams of 1036 bytes: 1000 of payload behind the header.
            packetizer.packetize(meta, &vec![0u8; frames * 1000], 1036, &mut out);
            out
        };
        // Twenty datagrams, each 4 ms behind the one before: a path of
        // about 2 Mb/s, slower than they were sent.
        let sent = probe(&mut packetizer, 20);
        assert_eq!(sent.len(), 20);
        for (i, pkt) in sent.iter().enumerate() {
            b.on_datagram(pkt, t0 + 1_000 + i as u64 * 4_000);
            // Nothing to say until the last.
            if i + 1 < sent.len() {
                assert_eq!(b.take_probe(t0 + 1_000 + i as u64 * 4_000), None);
            }
        }
        let r = b.take_probe(t0 + 77_000).expect("reported at once");
        // 19 datagrams of 1036 bytes after the first, over 76 ms.
        assert_eq!(r.train_kbps, 19 * 1036 * 8_000 / 76_000u32);
        assert!((1_900..2_200).contains(&r.train_kbps), "{}", r.train_kbps);
        assert_eq!((r.packets, r.samples), (20, 0));
        assert_eq!(b.take_probe(t0 + 77_100), None);
        // The first frame samples the delay; a burst after it is reported at
        // once, and the regular report after that has nothing of it.
        let meta = FrameMeta {
            stream: 0,
            frame: 0,
            keyframe: true,
            reduced: false,
            format: crate::control::Format::H264_420,
            capture_us: t0 + 100_000,
            host_us: 0,
            recovers_from: None,
        };
        let mut frame = Vec::new();
        packetizer.packetize(meta, &[7u8; 500], 1200, &mut frame);
        b.on_datagram(&frame[0], t0 + 103_000);
        // One whose end was lost, then a whole one: only the second counts.
        for (i, pkt) in probe(&mut packetizer, 20).iter().take(9).enumerate() {
            b.on_datagram(pkt, t0 + 110_000 + i as u64 * 1_000);
        }
        for (i, pkt) in probe(&mut packetizer, 20).iter().enumerate() {
            b.on_datagram(pkt, t0 + 310_000 + i as u64 * 4_000);
        }
        let r = b.take_probe(t0 + 386_000).expect("reported at once");
        assert_eq!((r.packets, r.samples, r.delay_us), (30, 1, 3_000));
        assert_eq!(r.train_kbps, 19 * 1036 * 8_000 / 76_000u32);
        for pkt in probe(&mut packetizer, 1) {
            b.on_datagram(&pkt, t0 + 390_000);
        }
        assert_eq!(b.take_probe(t0 + 390_000), None);
        let r = b.take(t0 + 486_000).unwrap();
        assert_eq!((r.packets, r.samples, r.train_kbps), (1, 0, 0));
    }

    #[test]
    fn a_frames_datagrams_measure_the_path_they_crossed() {
        let mut packetizer = Packetizer::new(0);
        let mut out = Vec::new();
        let mut b = ReportBuilder::new();
        let t0 = 1_000_000_000u64;
        assert_eq!(b.take(t0), None);
        let mut frame = |b: &mut ReportBuilder, n: u32, len: usize, at: u64, gap_us: u64| {
            let meta = FrameMeta {
                stream: 0,
                frame: n,
                keyframe: n == 0,
                reduced: false,
                format: crate::control::Format::H264_420,
                capture_us: at,
                host_us: 0,
                recovers_from: None,
            };
            packetizer.packetize(meta, &vec![7u8; len], 1200, &mut out);
            for (i, pkt) in out.iter().enumerate() {
                b.on_datagram(pkt, at + i as u64 * gap_us);
            }
            (
                out.len(),
                out.iter().skip(1).map(|p| p.len()).sum::<usize>(),
                out[0].clone(),
            )
        };
        // Three frames of ten datagrams or so, each datagram 2 ms behind the
        // one before: a path of about 4.7 Mb/s. Then one the viewer read in
        // a single batch, and a short one that says nothing.
        let (count, after_first, _) = frame(&mut b, 0, 11_000, t0, 2_000);
        frame(&mut b, 1, 11_000, t0 + 25_000, 2_000);
        frame(&mut b, 2, 11_000, t0 + 50_000, 2_000);
        frame(&mut b, 3, 11_000, t0 + 75_000, 0);
        frame(&mut b, 4, 2_000, t0 + 80_000, 2_000);
        // A train is read when the next frame begins: the batch counts once
        // frame 4 arrives, frame 4 itself (too short) never.
        frame(&mut b, 5, 2_000, t0 + 95_000, 2_000);
        let expected = after_first as u64 * 8_000 / ((count as u64 - 1) * 2_000);
        let r = b.take(t0 + 100_000).unwrap();
        // Four readings, three of them the path and one "at once": the
        // lower of the middle two.
        assert_eq!(r.train_kbps as u64, expected);
        assert!((4_000..5_500).contains(&r.train_kbps), "{}", r.train_kbps);
        // Nothing long enough since: unknown.
        let r = b.take(t0 + 200_000).unwrap();
        assert_eq!(r.train_kbps, 0);
        // A late copy of an old frame (a resend, a probe) is in no train.
        let (.., old) = frame(&mut b, 6, 11_000, t0 + 210_000, 1_000);
        frame(&mut b, 7, 2_000, t0 + 240_000, 1_000);
        b.on_datagram(&old, t0 + 290_000);
        frame(&mut b, 8, 2_000, t0 + 295_000, 1_000);
        let r = b.take(t0 + 300_000).unwrap();
        assert!((8_500..10_000).contains(&r.train_kbps), "{}", r.train_kbps);
    }
}
