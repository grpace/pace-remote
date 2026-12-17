//! The host's sound on a phone: audio datagrams go into the buffer the
//! desktop viewer uses (`pace_sound::Jitter`), and the app's audio engine
//! pulls samples from it on its own render thread through
//! `Session::audio_render`. Muting keeps the buffer running and hands out
//! silence, so unmuting is instant and in step.

use pace_protocol::audio::{AudioPacket, AudioState};
use pace_sound::{Counts, Inbox, Jitter};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

pub struct Sound {
    /// What the session's thread leaves for the buffer: it never waits
    /// for the device's thread, which holds `jitter` while it decodes.
    arrived: Inbox,
    jitter: Mutex<Jitter>,
    muted: AtomicBool,
    low_latency: AtomicBool,
}

impl Sound {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            arrived: Inbox::default(),
            jitter: Mutex::new(Jitter::new()?),
            muted: AtomicBool::new(false),
            low_latency: AtomicBool::new(false),
        })
    }

    /// Takes a datagram if it is audio. Returns whether it was.
    pub fn feed(&self, datagram: &[u8]) -> bool {
        let Some(packet) = AudioPacket::parse(datagram) else {
            return false;
        };
        self.arrived.push(&packet);
        true
    }

    /// A connection starts, and the host said this about sound. Returns
    /// why there is none, or `None` when it plays.
    pub fn session(&self, state: Option<&AudioState>) -> Option<String> {
        self.arrived.reset();
        match state {
            Some(AudioState::On) => None,
            Some(AudioState::Off(reason)) => Some(format!("the computer says {reason}")),
            None => Some("the computer sends none".to_owned()),
        }
    }

    /// Fills `buf` (interleaved stereo at 48 kHz) with what plays next,
    /// to play as it is. `ahead_us` is how much the device holds ahead of
    /// it, `offset` the host clock less this one.
    pub fn render(&self, buf: &mut [f32], ahead_us: u64, offset: i64) {
        let low_latency = self.low_latency.load(Ordering::Relaxed);
        match self.jitter.lock() {
            Ok(mut jitter) => {
                jitter.set_low_latency(low_latency);
                jitter.take(&self.arrived);
                jitter.fill(buf, ahead_us, offset);
            }
            Err(_) => buf.fill(0.0),
        }
        if self.muted.load(Ordering::Relaxed) {
            buf.fill(0.0);
        }
    }

    pub fn set_low_latency(&self, on: bool) {
        self.low_latency.store(on, Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    /// The counts so far, and the median delay in milliseconds.
    pub fn counts(&self) -> (Counts, f32) {
        self.jitter
            .lock()
            .map(|j| (j.counts(), j.delay_p50_ms()))
            .unwrap_or_default()
    }

    /// One line on how sound went, for the log.
    pub fn summary(&self) -> String {
        self.jitter.lock().map(|j| j.summary()).unwrap_or_default()
    }
}
