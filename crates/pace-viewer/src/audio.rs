//! Sound: the host's audio, played through SDL. The buffer between the
//! network and the device is the session's (`pace_sound::Jitter`, inside
//! `pace_client`), shared with the phone apps: SDL's audio thread asks the
//! session for samples when the device needs them and plays them as they
//! are. The buffer itself plays a little faster or slower to take up the
//! drift between the two machines' clocks; SDL's own speed change, which
//! this used before, clicked each time the speed moved.
//!
//! The device opens before the session connects, so the host is asked for
//! sound only when it can be played.

use anyhow::anyhow;
use pace_client::Session;
use pace_protocol::audio::{CHANNELS, SAMPLE_RATE};
use sdl3::audio::{
    AudioCallback, AudioFormat, AudioRecordingCallback, AudioSpec, AudioStream,
    AudioStreamWithCallback,
};
use std::sync::{Arc, OnceLock, Weak};

/// Samples per channel SDL asks for at a time: 10 ms. 5 ms underran on
/// SDL's PipeWire driver.
const DEVICE_FRAMES: &str = "480";

/// The sound as the user sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    /// The host's sound is playing here.
    Playing,
    /// The person muted it here.
    Muted,
    /// No sound this session, and why.
    Off(String),
}

impl Sound {
    /// What a notice says of it, as every app says it.
    pub fn describe(&self) -> Vec<String> {
        use pace_client::{Moment, says};
        says(match self {
            Self::Playing => Moment::Muted { muted: false },
            Self::Muted => Moment::Muted { muted: true },
            Self::Off(why) => Moment::NoSound { why: why.clone() },
        })
    }
}

/// One session's sound: the open device, when there is one, and what to
/// say about it.
pub struct Audio {
    player: Option<Player>,
    session: Arc<OnceLock<Weak<Session>>>,
    muted: bool,
    /// Why there is no sound, while there is none.
    off: Option<String>,
    /// This device's microphone, while the computer takes it.
    recorder: Option<Recorder>,
}

/// The open sound device. It lives on the thread that opened it.
struct Player {
    stream: AudioStreamWithCallback<Playout>,
    _sdl: sdl3::Sdl,
}

impl Drop for Player {
    /// Stops SDL calling `Playout` before anything of it is freed.
    ///
    /// The `sdl3` crate's stream frees its callback before it destroys the
    /// SDL stream, so SDL's audio thread could still be in the callback,
    /// or call it once more, with that memory gone. SDL calls the callback
    /// with the stream's lock held, and setting the callback takes that
    /// lock, so once this returns no call is under way and none comes;
    /// then the fields drop in safety.
    fn drop(&mut self) {
        // SAFETY: the stream is live until this struct's fields drop,
        // after this; a null callback with null userdata turns it off.
        unsafe {
            sdl3::sys::audio::SDL_SetAudioStreamGetCallback(
                self.stream.raw(),
                None,
                std::ptr::null_mut(),
            );
        }
    }
}

impl Audio {
    /// Opens the sound device unless `off` (the person's choice, or
    /// `$PACE_NO_AUDIO`). Without sound, says why in the log. Call on the
    /// program's main thread.
    pub fn open(off: bool) -> Self {
        let session = Arc::new(OnceLock::new());
        let (player, why) = if off {
            (None, Some("turned off on this device".to_owned()))
        } else {
            match open(session.clone()) {
                Ok(player) => (Some(player), None),
                Err(e) => {
                    tracing::warn!("no audio: {e:#}");
                    (None, Some(format!("{e:#}")))
                }
            }
        };
        Self {
            player,
            session,
            muted: false,
            off: why,
            recorder: None,
        }
    }

    /// Whether the person has this device's microphone on.
    pub fn microphone_wanted(&self) -> bool {
        self.session
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|s| s.microphone().wanted)
    }

    /// The person's switch for the microphone. Says why it stays off,
    /// when this device has no sound at all.
    pub fn toggle_microphone(&mut self) -> Option<String> {
        if pace_network::audio_off_by_environment() {
            return Some("Sound is turned off on this device.".to_owned());
        }
        let session = self.session.get().and_then(Weak::upgrade)?;
        let on = !session.microphone().wanted;
        session.set_microphone(on);
        None
    }

    /// Records while the computer takes the microphone, and stops when it
    /// no longer does. Called on the program's main thread, once a pass.
    /// What to say when something changed, of `host`, the computer.
    pub fn follow_microphone(&mut self, host: &str) -> Option<Vec<String>> {
        use pace_client::MicrophoneStep;
        let session = self.session.get().and_then(Weak::upgrade)?;
        match session.microphone_step(host.to_owned(), self.recorder.is_some()) {
            MicrophoneStep::Start { said } => match open_recorder(self.session.clone()) {
                Ok(recorder) => {
                    self.recorder = Some(recorder);
                    Some(said)
                }
                Err(e) => {
                    tracing::warn!("no microphone: {e:#}");
                    Some(session.microphone_failed(format!("{e:#}")))
                }
            },
            MicrophoneStep::Stop { said } => {
                self.recorder = None;
                Some(said)
            }
            MicrophoneStep::Say { said } => Some(said),
            MicrophoneStep::Stay => None,
        }
    }

    /// Whether to ask the host for sound: there is a device to play it.
    pub fn wanted(&self) -> bool {
        self.player.is_some()
    }

    /// The session whose sound this plays, once it exists.
    pub fn attach(&self, session: &Arc<Session>) {
        let _ = self.session.set(Arc::downgrade(session));
    }

    /// A connection began: `sound_off` is why the host sends no sound, or
    /// `None` while it does (`StreamInfo::sound_off`).
    pub fn connected(&mut self, sound_off: Option<String>) {
        if self.player.is_some() {
            if let Some(why) = &sound_off {
                tracing::info!("no audio: {why}");
            }
            self.off = sound_off;
        }
    }

    /// How the sound stands now.
    pub fn sound(&self) -> Sound {
        match &self.off {
            Some(why) => Sound::Off(why.clone()),
            None if self.muted => Sound::Muted,
            None => Sound::Playing,
        }
    }

    /// Mutes or unmutes, when there is sound to mute. Returns the result.
    pub fn toggle_mute(&mut self) -> Sound {
        if self.off.is_none() {
            self.set_muted(!self.muted);
        }
        self.sound()
    }

    /// Mutes or unmutes this session's sound on this computer. The buffer
    /// keeps running, so unmuting is instant and in step.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(session) = self.session.get().and_then(Weak::upgrade) {
            session.set_muted(muted);
        }
    }
}

/// The open microphone. It lives on the thread that opened it.
struct Recorder {
    stream: AudioStreamWithCallback<Recording>,
    _sdl: sdl3::Sdl,
}

impl Drop for Recorder {
    /// Stops SDL calling `Recording` before anything of it is freed, for
    /// the reason `Player`'s drop gives.
    fn drop(&mut self) {
        // SAFETY: the stream is live until this struct's fields drop,
        // after this; a null callback with null userdata turns it off.
        unsafe {
            sdl3::sys::audio::SDL_SetAudioStreamPutCallback(
                self.stream.raw(),
                None,
                std::ptr::null_mut(),
            );
        }
    }
}

/// SDL's side of the microphone: called on its audio thread.
struct Recording {
    session: Arc<OnceLock<Weak<Session>>>,
    bytes: Vec<u8>,
    samples: Vec<f32>,
}

impl AudioRecordingCallback<f32> for Recording {
    fn callback(&mut self, stream: &mut AudioStream, _samples: i32) {
        use std::io::Read;
        // All that is waiting, so nothing builds up behind this call.
        let waiting = stream.available_bytes().unwrap_or(0).max(0) as usize;
        self.bytes.resize(waiting, 0);
        let Ok(read) = stream.read(&mut self.bytes) else {
            return;
        };
        self.samples.clear();
        self.samples.extend(
            self.bytes[..read]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_ne_bytes(*b)),
        );
        if let Some(session) = self.session.get().and_then(Weak::upgrade) {
            session.microphone_samples(&self.samples);
        }
    }
}

fn open_recorder(session: Arc<OnceLock<Weak<Session>>>) -> anyhow::Result<Recorder> {
    let sdl = sdl3::init().map_err(|e| anyhow!("couldn't start SDL: {e}"))?;
    let audio = sdl
        .audio()
        .map_err(|e| anyhow!("couldn't start SDL's audio: {e}"))?;
    let spec = AudioSpec::new(
        Some(SAMPLE_RATE as i32),
        Some(1),
        Some(AudioFormat::f32_sys()),
    );
    let recording = Recording {
        session,
        bytes: Vec::new(),
        samples: Vec::new(),
    };
    let stream = audio
        .default_recording_device()
        .open_recording_stream_with_callback(&spec, recording)
        .map_err(|e| anyhow!("{e}"))?;
    stream.resume().map_err(|e| anyhow!("{e}"))?;
    tracing::info!(
        "recording the microphone through SDL's {} driver",
        audio.current_audio_driver()
    );
    Ok(Recorder { stream, _sdl: sdl })
}

fn open(session: Arc<OnceLock<Weak<Session>>>) -> anyhow::Result<Player> {
    // A short device period: SDL's default is several times longer.
    sdl3::hint::set("SDL_AUDIO_DEVICE_SAMPLE_FRAMES", DEVICE_FRAMES);
    let sdl = sdl3::init().map_err(|e| anyhow!("couldn't start SDL: {e}"))?;
    let audio = sdl
        .audio()
        .map_err(|e| anyhow!("couldn't start SDL's audio: {e}"))?;
    let spec = AudioSpec::new(
        Some(SAMPLE_RATE as i32),
        Some(CHANNELS as i32),
        Some(AudioFormat::f32_sys()),
    );
    let playout = Playout {
        session,
        device_frames: 0,
        buf: Vec::new(),
    };
    // The default device itself, not a device opened first: SDL opens a
    // device of its own for the stream, which follows the system's default
    // output when it changes.
    let mut stream = audio
        .default_playback_device()
        .open_playback_stream_with_callback(&spec, playout)
        .map_err(|e| anyhow!("couldn't open the sound device: {e}"))?;
    // Asked of SDL directly: the crate's `AudioDevice` closes its device
    // when dropped, which would unbind the stream.
    let mut device_frames = 0;
    // SAFETY: the stream is live; SDL writes the spec and the frame count
    // into the locals and keeps no pointer to them.
    unsafe {
        use sdl3::sys::audio as a;
        let device = a::SDL_GetAudioStreamDevice(stream.raw());
        let mut spec = std::mem::zeroed();
        if device != 0 && !a::SDL_GetAudioDeviceFormat(device, &mut spec, &mut device_frames) {
            device_frames = 0;
        }
    }
    if let Some(mut locked) = stream.lock() {
        locked.device_frames = device_frames.max(0) as u32;
    }
    stream
        .resume()
        .map_err(|e| anyhow!("couldn't start the sound device: {e}"))?;
    tracing::info!(
        "playing sound through SDL's {} driver on {}, {device_frames} samples a period",
        audio.current_audio_driver(),
        stream
            .device_name()
            .unwrap_or_else(|| "the default device".to_owned())
    );
    Ok(Player { stream, _sdl: sdl })
}

/// SDL's side: called on its audio thread whenever the device needs more.
struct Playout {
    session: Arc<OnceLock<Weak<Session>>>,
    device_frames: u32,
    buf: Vec<f32>,
}

impl AudioCallback<f32> for Playout {
    fn callback(&mut self, stream: &mut AudioStream, requested: i32) {
        let want = requested.max(0) as usize;
        self.buf.clear();
        self.buf.resize(want, 0.0);
        let queued = stream.queued_bytes().unwrap_or(0).max(0) as u64;
        // Already ahead of what is handed over now: what SDL holds, and a
        // device period.
        let ahead_us = queued * 1_000_000 / (SAMPLE_RATE as u64 * CHANNELS as u64 * 4)
            + self.device_frames as u64 * 1_000_000 / SAMPLE_RATE as u64;
        // Silence until the session exists, and once it is gone.
        if let Some(session) = self.session.get().and_then(Weak::upgrade) {
            session.audio_fill(&mut self.buf, ahead_us);
        }
        let _ = stream.put_data_f32(&self.buf);
    }
}
