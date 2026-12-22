//! Measuring: each picture's times into the statistics and the frame
//! trace, the beacon's timecode and the probe's clicks read off the
//! picture, the log's figures every two seconds, and the scripted end and
//! redials of a measurement run.

use super::*;
use pace_network::lock::Locked;
use std::ops::ControlFlow;

/// A click the probe sent and is waiting to see the effect of.
pub(super) struct PendingClick {
    sent_us: u64,
    toggle_before: bool,
}

/// The beacon's timecode in a picture, if it shows one, and the size in
/// percent the picture has of the screen the strip was drawn on: a host
/// sends a smaller one over a slow path. The strip's check bits tell a
/// wrong size from the right one.
fn read_beacon(frame: &Decoded) -> Option<(Reading, usize)> {
    let (w, h) = (frame.width, frame.height);
    [100, 75, 50].into_iter().find_map(|size| {
        let at = |x: usize, y: usize| (y * size / 100) * w + x * size / 100;
        let (w, h) = (w * 100 / size, h * 100 / size);
        let reading = match frame.layout {
            // Green, as the strip is black and white.
            Layout::Bgrx => Reading::from_samples(w, h, |x, y| frame.y[at(x, y) * 4 + 1]),
            Layout::I420 | Layout::Nv12 => Reading::from_samples(w, h, |x, y| frame.y[at(x, y)]),
        };
        reading.map(|r| (r, size))
    })
}

impl View<'_> {
    /// `--click-every`: a click on the beacon's toggle, and one given up
    /// on after two seconds.
    pub(super) fn probe_click(&mut self) {
        if let Some(every) = self.args.click_every_ms
            && self.pending_click.is_none()
            && self.last_toggle.is_some()
            && self.last_click.elapsed() >= Duration::from_millis(every)
        {
            self.last_click = Instant::now();
            let video_size = (
                self.video_size.0 as usize * 100 / self.beacon_size,
                self.video_size.1 as usize * 100 / self.beacon_size,
            );
            let x =
                ((TOGGLE_CELL * CELL_W + CELL_W / 2) as f32 / video_size.0 as f32 * 65535.0) as u16;
            let y = ((CELL_H / 2) as f32 / video_size.1 as f32 * 65535.0) as u16;
            self.pending_click = Some(PendingClick {
                sent_us: now_micros(),
                toggle_before: self.last_toggle.unwrap_or(false),
            });
            self.session.input(InputEvent::PointerAbs { x, y });
            self.session.input(InputEvent::Button {
                button: 1,
                down: true,
            });
            self.session.input(InputEvent::Button {
                button: 1,
                down: false,
            });
        }
        if self
            .pending_click
            .as_ref()
            .is_some_and(|c| now_micros() - c.sent_us > 2_000_000)
        {
            self.stats.clicks_unanswered += 1;
            self.pending_click = None;
        }
    }

    /// After the drawing: the pass's picture counted, then handed back
    /// to the decoder to be used again.
    pub(super) fn account(&mut self, frame: Option<Decoded>, on_gpu: bool, now: Instant) {
        let session = self.session;
        if self.recent.tick(now, session.recovery().frames_given_up) {
            self.measure();
        }
        if self.watching_glass {
            glass::take(&mut self.on_glass);
            for &(captured, shown) in &self.on_glass {
                self.stats.on_glass(captured, shown);
            }
        }
        let Some(frame) = frame else {
            return;
        };
        let stats = &mut self.stats;
        let presented_us = now_micros();
        let previous_us = self.last_presented_us.replace(presented_us);
        let offset = session.clock_offset_us();
        session.frame_shown(frame.meta.map_or(0, |m| m.capture_us));
        self.recent.frame(
            frame.meta.map(|meta| {
                (presented_us as i64 - (meta.capture_us as i64 - offset)) as f32 / 1000.0
            }),
        );
        if let Some(meta) = frame.meta {
            let captured = meta.capture_us as i64 - offset;
            let ms = |us: i64| us as f32 / 1000.0;
            stats.first_picture(crate::stats::FirstPicture {
                end_to_end_ms: ms(presented_us as i64 - captured),
                host_ms: ms(meta.host_us as i64),
                network_ms: ms(frame.received_us as i64 - captured - meta.host_us as i64),
                decode_ms: ms(frame.decoded_us as i64 - frame.received_us as i64),
                present_ms: ms(presented_us as i64 - frame.decoded_us as i64),
                bytes: frame.bytes,
                keyframe: meta.keyframe,
            });
        }
        if self.started.elapsed() >= WARM_UP
            && let Some(meta) = frame.meta
        {
            // The host's capture time, on this machine's clock.
            let captured = meta.capture_us as i64 - offset;
            let ms = |us: i64| us as f32 / 1000.0;
            stats.count_frame(frame.bytes, on_gpu);
            if let Some(t) = self.frame_trace.as_mut() {
                use std::io::Write;
                let _ = writeln!(
                    t,
                    "{} {} {:.2} {:.2} {:.2} {:.2} {:.2}",
                    presented_us / 1000,
                    frame.bytes,
                    ms(presented_us as i64 - captured),
                    ms(meta.host_us as i64),
                    ms(frame.received_us as i64 - captured - meta.host_us as i64),
                    ms(frame.decoded_us as i64 - frame.received_us as i64),
                    ms(presented_us as i64 - frame.decoded_us as i64),
                );
            }
            stats.end_to_end.add(ms(presented_us as i64 - captured));
            stats.host.add(ms(meta.host_us as i64));
            stats.network.add(ms(frame.received_us as i64
                - captured
                - meta.host_us as i64));
            stats
                .decode
                .add(ms(frame.decoded_us as i64 - frame.received_us as i64));
            stats
                .present
                .add(ms(presented_us as i64 - frame.decoded_us as i64));
            if let Some(last) = previous_us {
                stats
                    .present_interval
                    .add(ms(presented_us as i64 - last as i64));
            }

            if self.args.beacon
                && let Some((reading, size)) = read_beacon(&frame)
            {
                self.beacon_size = size;
                let host_now_ms = ((presented_us as i64 + offset) / 1000) as u32;
                let age = host_now_ms.wrapping_sub(reading.time_ms) as i32;
                // Each drawing counts once, when it is first seen. Later
                // frames of a still screen show the same timecode aging.
                if self.last_timecode != Some(reading.time_ms) && (0..5000).contains(&age) {
                    stats.beacon.add(age as f32);
                }
                self.last_timecode = Some(reading.time_ms);
                if let Some(click) = &self.pending_click
                    && reading.toggle != click.toggle_before
                {
                    stats
                        .click
                        .add(ms(presented_us as i64 - click.sent_us as i64));
                    self.pending_click = None;
                }
                self.last_toggle = Some(reading.toggle);
            }
        } else if self.args.beacon
            && let Some((reading, size)) = read_beacon(&frame)
        {
            self.beacon_size = size;
            self.last_toggle = Some(reading.toggle);
        }
        self.handoff.spare.locked().push(frame);
    }

    /// Every two seconds, the stream's figures in the log.
    pub(super) fn log_now_and_then(&mut self) {
        if self.last_log.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_log = Instant::now();
        let (fps, end_to_end, host, network, decode, present) = self.stats.recent_log();
        let loss = self.session.recovery();
        let host_rate = &self.host_rate;
        let sent = match host_rate.rate {
            Some(rate) => format!(
                "{} sent, target {} at {} fps{}",
                pace_client::keeping_up::bitrate(host_rate.sent_kbps),
                pace_client::keeping_up::bitrate(rate.target_kbps),
                rate.fps,
                match (rate.reduced, rate.decoder, rate.encoder) {
                    (_, true, _) => ", reduced for this decoder",
                    (_, false, true) => ", reduced for the computer's encoder",
                    (true, false, false) => ", reduced for a slow connection",
                    (false, false, false) => "",
                }
            ),
            None => format!(
                "{} sent",
                pace_client::keeping_up::bitrate(host_rate.sent_kbps)
            ),
        };
        tracing::info!(
            "{:.0} fps, {sent}, end to end p50 {:.1} ms p99 {:.1} ms (host {:.1}, network {:.1}, decode {:.1}, present {:.1}); \
             loss: {} frames rebuilt, {} packets resent, {} given up, {} recovered, {} keyframes asked",
            fps,
            end_to_end.p50,
            end_to_end.p99,
            host.mean,
            network.mean,
            decode.mean,
            present.mean,
            loss.frames_rebuilt,
            loss.packets_resent,
            loss.frames_given_up,
            loss.recovered,
            loss.keyframe_requests,
        );
    }

    /// A measurement run's script: `--duration` ends it (`Break`), and
    /// `--simulate-redial-at` connects again at each of its times.
    pub(super) fn scripted(&mut self) -> ControlFlow<()> {
        if self
            .args
            .duration
            .is_some_and(|d| self.started.elapsed().as_secs_f32() >= d)
        {
            return ControlFlow::Break(());
        }
        if self
            .args
            .simulate_redial_at
            .get(self.redials)
            .is_some_and(|&at| self.started.elapsed().as_secs_f32() >= at)
        {
            self.redials += 1;
            self.session.connect_again();
        }
        ControlFlow::Continue(())
    }
}
