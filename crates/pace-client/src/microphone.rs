//! This device's microphone, for a computer that takes one: the app hands
//! over samples, and this encodes them and sends them as audio datagrams
//! (`pace_protocol::audio`). It sends only after the person turned it on and
//! the host answered yes, and asks again after a reconnect.

use bytes::BytesMut;
use opusic_c::{Application, Bitrate, Channels, Encoder, InbandFec, SampleRate};
use pace_network::lock::Locked;
use pace_network::quinn;
use pace_protocol::{
    audio::{AudioPacket, HEADER_LEN, MIC_BITRATE_KBPS, MIC_FRAME_SAMPLES},
    control::Control,
    now_micros,
};
use std::sync::Mutex;
use tokio::sync::mpsc;

/// Whether a computer of this system plays a device's microphone into its
/// programs, so Use My Microphone is offered for it: Linux, and a Mac
/// (whose answer says how to turn it on there when nobody has). `host_os`
/// is as `StreamInfo::host_os` names it; empty before it is known.
#[uniffi::export]
pub fn takes_microphone(host_os: String) -> bool {
    matches!(host_os.as_str(), "linux" | "macos")
}

/// How the microphone stands, for the app's switch.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct MicrophoneState {
    /// The person turned it on.
    pub wanted: bool,
    /// The computer is taking it.
    pub on: bool,
    /// Why the computer is not, when it said.
    pub why: Option<String>,
}

/// What an app's recorder does next for the microphone, and what it
/// says (`Session::microphone_step`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MicrophoneStep {
    /// Nothing changes.
    Stay,
    /// The computer takes it: start recording, and say `said`; if it
    /// won't open, `Session::microphone_failed` says so instead.
    Start { said: Vec<String> },
    /// Stop recording, and say `said`.
    Stop { said: Vec<String> },
    /// Say `said`: the computer's refusal, once.
    Say { said: Vec<String> },
}

#[derive(Default)]
struct Inner {
    state: MicrophoneState,
    /// The refusal last said, so it is said once.
    told: Option<String>,
    link: Option<(quinn::Connection, mpsc::Sender<Control>)>,
    encoder: Option<Encoder>,
    /// Samples not yet making a whole frame.
    pending: Vec<f32>,
    packet: Vec<u8>,
    previous: Vec<u8>,
    buf: BytesMut,
    seq: u32,
}

#[derive(Default)]
pub struct Mic {
    inner: Mutex<Inner>,
}

fn encoder() -> Option<Encoder> {
    let mut opus = Encoder::new(Channels::Mono, SampleRate::Hz48000, Application::Voip)
        .map_err(|e| tracing::warn!("cannot start the microphone's encoder: {e:?}"))
        .ok()?;
    let _ = opus.set_bitrate(Bitrate::Value(MIC_BITRATE_KBPS * 1000));
    let _ = opus.set_inband_fec(InbandFec::Mode1);
    let _ = opus.set_packet_loss(10);
    Some(opus)
}

impl Mic {
    /// A connection is up: a microphone left on is asked for again.
    pub fn connected(&self, conn: quinn::Connection, to_host: mpsc::Sender<Control>) {
        let mut mic = self.inner.locked();
        mic.state.on = false;
        mic.previous.clear();
        mic.pending.clear();
        if mic.state.wanted {
            let _ = to_host.try_send(Control::Microphone { on: true });
        }
        mic.link = Some((conn, to_host));
    }

    /// The host's answer.
    pub fn answered(&self, on: bool, why: Option<String>) {
        let mut mic = self.inner.locked();
        mic.state.on = on && mic.state.wanted;
        mic.state.why = why;
        if !on {
            // Refused: the switch goes back off and says why.
            mic.state.wanted = false;
            mic.pending.clear();
            mic.previous.clear();
        }
    }

    /// The person's switch.
    pub fn set(&self, on: bool) {
        let mut mic = self.inner.locked();
        mic.state.wanted = on;
        mic.state.why = None;
        mic.told = None;
        if !on {
            mic.state.on = false;
            mic.pending.clear();
            mic.previous.clear();
        }
        if let Some((_, to_host)) = &mic.link {
            let _ = to_host.try_send(Control::Microphone { on });
        }
    }

    pub fn state(&self) -> MicrophoneState {
        self.inner.locked().state.clone()
    }

    /// What the app's recorder does next, `recording` or not, for the
    /// session with `host`.
    pub fn step(&self, host: &str, recording: bool) -> MicrophoneStep {
        use crate::{Moment, says};
        let mut mic = self.inner.locked();
        let why = mic.state.why.clone();
        match (mic.state.on, recording) {
            (true, false) => MicrophoneStep::Start {
                said: says(Moment::MicrophoneOn { host: host.into() }),
            },
            (false, true) => {
                mic.told.clone_from(&why);
                MicrophoneStep::Stop {
                    said: says(Moment::MicrophoneOff { why }),
                }
            }
            (false, false) if why.is_some() && why != mic.told => {
                mic.told.clone_from(&why);
                MicrophoneStep::Say {
                    said: says(Moment::MicrophoneOff { why }),
                }
            }
            _ => MicrophoneStep::Stay,
        }
    }

    /// Mono samples at 48 kHz from the device. Dropped unless the computer
    /// is taking them.
    pub fn feed(&self, samples: &[f32]) {
        let mut guard = self.inner.locked();
        let mic = &mut *guard;
        if !mic.state.on {
            return;
        }
        let Some((conn, _)) = mic.link.clone() else {
            return;
        };
        if mic.encoder.is_none() {
            mic.encoder = encoder();
        }
        let Some(opus) = &mut mic.encoder else {
            return;
        };
        mic.pending.extend_from_slice(samples);
        let mut used = 0;
        while mic.pending.len() - used >= MIC_FRAME_SAMPLES {
            let frame = &mic.pending[used..used + MIC_FRAME_SAMPLES];
            used += MIC_FRAME_SAMPLES;
            mic.packet.resize(1500, 0);
            let Ok(len) = opus.encode_float_to_slice(frame, &mut mic.packet) else {
                continue;
            };
            let max = conn.max_datagram_size().unwrap_or(1100);
            let carried = HEADER_LEN + len + mic.previous.len() <= max && !mic.previous.is_empty();
            let datagram = AudioPacket {
                frame_samples: MIC_FRAME_SAMPLES as u16,
                seq: mic.seq,
                capture_us: now_micros(),
                frame: &mic.packet[..len],
                prev: carried.then_some(&mic.previous[..]),
            }
            .encode(&mut mic.buf);
            // A late frame is worth nothing, so a full link drops it.
            if conn.datagram_send_buffer_space() >= datagram.len() {
                let _ = conn.send_datagram(datagram);
            }
            mic.previous.clear();
            mic.previous.extend_from_slice(&mic.packet[..len]);
            mic.seq = mic.seq.wrapping_add(1);
        }
        mic.pending.drain(..used);
    }
}
