//! Sound: what this computer's speakers play goes to the viewer as Opus.
//!
//! A session that a viewer asked sound for starts one thread, which reads
//! the loopback of the default output (`platform::SoundCapture`), encodes
//! each 5 ms frame and sends it at once as a datagram of its own
//! (`pace_protocol::audio`). It never goes through the video send task, so
//! audio never queues behind a frame being cut up and paced out; the only
//! queue it shares with video is the connection's datagram buffer, which
//! the video task keeps short. When even that buffer is full, the frame is
//! dropped rather than pushing out video already queued: a late frame is
//! worth nothing to the viewer.
//!
//! When the machine has no sound to capture (no sound server, no output
//! device), the session goes on without it, the host logs "no audio: …",
//! and the viewer is told why in its `Welcome`.

use crate::platform::{Sound, SoundCapture};
use bytes::BytesMut;
use opusic_c::{Application, Bitrate, Channels, Encoder, InbandFec, SampleRate};
use pace_network::{Conn, quinn};
use pace_protocol::{
    audio::{AudioPacket, AudioState, CHANNELS, DEFAULT_BITRATE_KBPS, SAMPLE_RATE},
    now_micros,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

/// Opus frame length in milliseconds: 5 measured about 7 ms less delay
/// end to end than 10, for more datagrams.
const FRAME_MS: u32 = 5;

/// The host's sound options.
#[derive(Debug, Clone, clap::Args)]
pub struct AudioArgs {
    /// Opus bitrate for the sound sent to viewers, in kilobits per second.
    #[arg(long, default_value_t = DEFAULT_BITRATE_KBPS,
          value_parser = clap::value_parser!(u32).range(16..=512))]
    pub audio_bitrate: u32,
    /// Send no sound, even to a viewer that asks for it. Also turned on
    /// by a non-empty $PACE_NO_AUDIO, so test runs on a machine someone
    /// is using never record what it plays.
    #[arg(long)]
    pub no_audio: bool,
    /// Testing only: capture this source instead of the default output's
    /// loopback (on Linux, a PulseAudio or PipeWire source name such as
    /// `mysink.monitor`; on Windows, a playback device's name as Sound
    /// settings shows it, or a part of it only one device has; a Mac
    /// captures what the whole Mac plays and has none to choose).
    #[arg(long, hide = true)]
    pub audio_source: Option<String>,
    /// Carry no viewer's microphone (the `microphone` setting).
    #[arg(skip)]
    pub no_microphone: bool,
}

impl Default for AudioArgs {
    fn default() -> Self {
        Self {
            audio_bitrate: DEFAULT_BITRATE_KBPS,
            no_audio: false,
            audio_source: None,
            no_microphone: false,
        }
    }
}

impl AudioArgs {
    /// The source to capture: the option, or the default output's
    /// loopback (`None`).
    fn source(&self) -> Option<String> {
        self.audio_source.clone().filter(|s| !s.is_empty())
    }
}

/// Opens the capture briefly, for `doctor`: what it captures, or why not.
/// Not even briefly under `$PACE_NO_AUDIO`, which promises a test run
/// that this machine's sound is never recorded.
pub fn probe() -> anyhow::Result<String> {
    if pace_network::audio_off_by_environment() {
        anyhow::bail!("not checked: PACE_NO_AUDIO is set, so the sound is not opened");
    }
    // On a Mac the capture is set up without starting: starting it would
    // record what the Mac plays, and the permission is the screen's.
    #[cfg(target_os = "macos")]
    {
        crate::macos::audio::probe()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let source = AudioArgs::default().source();
        Sound::open(source.as_deref(), frame_samples()).map(|s| s.describe())
    }
}

/// What to do when `probe` fails, for `doctor`.
pub const FIX: &str = if cfg!(windows) {
    "Without it, sessions have no sound. Check that Windows has a playback device \
     (Settings > System > Sound) and that the Windows Audio service is running."
} else if cfg!(target_os = "macos") {
    "Without it, sessions have no sound. Sound is captured with the screen's permission: in \
     System Settings, Privacy & Security, Screen & System Audio Recording, turn on pace-host \
     (or the program it is started from), and run it with the screen unlocked. Needs macOS 13 \
     or later."
} else {
    "Without it, sessions have no sound. Install PipeWire's PulseAudio support \
     (pipewire-pulseaudio) or PulseAudio, and run the host in the signed-in user's session \
     so it can reach that user's sound server."
};

fn frame_samples() -> usize {
    (SAMPLE_RATE * FRAME_MS / 1000) as usize
}

/// The sound of one session. Stops when dropped.
pub struct AudioSender {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for AudioSender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread ends at its next read, which is a frame or two on
        // most systems and as long as the sound server likes on some:
        // waited for where waiting holds nothing up, since a session
        // drops this on the thread its connection runs on.
        if let Some(thread) = self.thread.take() {
            pace_network::join_elsewhere(thread);
        }
    }
}

/// A guest's gate to the sound: the picture's (`picture::gate`), `true`
/// while the guest gets nothing, once the picture is joined. Until then,
/// and while it is `true`, no sound is sent.
pub type Gate = Arc<std::sync::OnceLock<Arc<AtomicBool>>>;

/// Starts sending sound to the viewer on `conn`, if it asked (`wanted`)
/// and this host has any. Returns what to tell the viewer in `Welcome`
/// (`None` when it did not ask) and the running sender. `gate`: the
/// viewer is a guest, sent sound only while this is open.
pub async fn start(
    conn: &Conn,
    wanted: bool,
    args: &AudioArgs,
    gate: Option<Gate>,
) -> (Option<AudioState>, Option<AudioSender>) {
    if !wanted {
        return (None, None);
    }
    if args.no_audio || pace_network::audio_off_by_environment() {
        // `no_audio` is `--no-audio` or the setting (`pace share set
        // audio off`), which a session reads as the same flag.
        let why = if pace_network::audio_off_by_environment() {
            "sound is off for every program on that computer (PACE_NO_AUDIO)"
        } else {
            "sound is turned off in that computer's sharing settings"
        };
        return (Some(AudioState::Off(why.to_owned())), None);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (opened_tx, opened) = oneshot::channel();
    let thread = {
        let (conn, args, stop) = (conn.clone(), args.clone(), stop.clone());
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                pace_network::frame_path::raise(pace_network::frame_path::Work::Sound);
                run(conn, &args, &stop, gate, opened_tx)
            })
    };
    let started = match thread {
        Ok(thread) => match opened.await {
            Ok(Ok(described)) => Ok((described, thread)),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(anyhow::anyhow!("the audio thread stopped")),
        },
        Err(e) => Err(anyhow::Error::from(e).context("cannot start the audio thread")),
    };
    match started {
        Ok((described, thread)) => {
            tracing::info!("sending sound: {described}");
            (
                Some(AudioState::On),
                Some(AudioSender {
                    stop,
                    thread: Some(thread),
                }),
            )
        }
        Err(e) => {
            tracing::warn!("no audio: {e:#}");
            (Some(AudioState::Off(format!("{e:#}"))), None)
        }
    }
}

/// The audio thread: capture, encode and send until `stop` or the
/// connection ends. `opened` hears whether the capture and encoder opened.
fn run(
    conn: Conn,
    args: &AudioArgs,
    stop: &AtomicBool,
    gate: Option<Gate>,
    opened: oneshot::Sender<anyhow::Result<String>>,
) {
    let frame = frame_samples();
    let setup = (|| {
        let source = args.source();
        let sound = Sound::open(source.as_deref(), frame)?;
        let mut encoder = Encoder::new(Channels::Stereo, SampleRate::Hz48000, Application::Audio)
            .map_err(|e| anyhow::anyhow!("cannot start the Opus encoder: {e:?}"))?;
        let set = |r: Result<(), opusic_c::ErrorCode>| {
            r.map_err(|e| anyhow::anyhow!("cannot set up the Opus encoder: {e:?}"))
        };
        set(encoder.set_bitrate(Bitrate::Value(args.audio_bitrate * 1000)))?;
        // In-band FEC rides in SILK frames only, so at music bitrates,
        // where Opus codes in CELT, it seldom applies. Mode 2 keeps music
        // in CELT rather than forcing SILK to make room for it; the copy
        // of the previous frame in every datagram is what covers a loss.
        set(encoder.set_inband_fec(InbandFec::Mode2))?;
        set(encoder.set_packet_loss(5))?;
        let lookahead = encoder.get_look_ahead().unwrap_or(0);
        let lookahead_age = duration_of(lookahead as usize);
        let described = format!(
            "{}, Opus {} kb/s in {} ms frames (+{:.1} ms lookahead)",
            sound.describe(),
            args.audio_bitrate,
            FRAME_MS,
            lookahead as f32 * 1000.0 / SAMPLE_RATE as f32
        );
        anyhow::Ok((sound, encoder, described, lookahead_age))
    })();
    let (mut sound, mut encoder, lookahead) = match setup {
        Ok((sound, encoder, described, lookahead)) => {
            let _ = opened.send(Ok(described));
            (sound, encoder, lookahead)
        }
        Err(e) => {
            let _ = opened.send(Err(e));
            return;
        }
    };

    let mut pcm = vec![0f32; frame * CHANNELS];
    // Opus packets: this frame's, and the previous one's to carry along.
    let (mut current, mut previous) = (vec![0u8; 1500], Vec::<u8>::with_capacity(1500));
    let mut buf = BytesMut::with_capacity(1 << 14);
    let mut seq = 0u32;
    let (mut sent, mut dropped) = (0u64, 0u64);
    let result = (|| {
        while !stop.load(Ordering::Relaxed) {
            let Some(age) = sound.read(&mut pcm)? else {
                // Nothing playing (Windows sends nothing then): the next
                // frame starts afresh, with nothing before it to carry.
                previous.clear();
                continue;
            };
            // Read and let go of: a guest hears nothing of a screen it is
            // not shown.
            if gate
                .as_ref()
                .is_some_and(|g| g.get().is_none_or(|b| b.load(Ordering::Relaxed)))
            {
                previous.clear();
                continue;
            }
            // Opus delays what it encodes by its lookahead, so a frame
            // decodes to sound captured that much before its input began.
            let capture_us = now_micros().saturating_sub((age + lookahead).as_micros() as u64);
            let len = encoder
                .encode_float_to_slice(&pcm, &mut current)
                .map_err(|e| anyhow::anyhow!("Opus could not encode: {e:?}"))?;
            let max = conn.max_datagram_size().unwrap_or(1100);
            let mut packet = AudioPacket {
                frame_samples: frame as u16,
                seq,
                capture_us,
                frame: &current[..len],
                prev: (!previous.is_empty()).then_some(&previous[..]),
            };
            if pace_protocol::audio::HEADER_LEN + len + previous.len() > max {
                packet.prev = None;
            }
            let datagram = packet.encode(&mut buf);
            if conn.datagram_send_buffer_space() >= datagram.len() {
                match conn.send_datagram(datagram) {
                    Ok(()) => sent += 1,
                    Err(quinn::SendDatagramError::ConnectionLost(_)) => break,
                    Err(e) => return Err(anyhow::Error::from(e).context("cannot send sound")),
                }
            } else {
                dropped += 1;
            }
            previous.clear();
            previous.extend_from_slice(&current[..len]);
            seq = seq.wrapping_add(1);
        }
        anyhow::Ok(())
    })();
    if let Err(e) = result {
        tracing::warn!("sound stopped: {e:#}");
    }
    tracing::info!("sound: {sent} frames sent, {dropped} dropped because the link was full");
}

/// How long `samples` per channel last.
pub fn duration_of(samples: usize) -> Duration {
    Duration::from_micros(samples as u64 * 1_000_000 / SAMPLE_RATE as u64)
}
