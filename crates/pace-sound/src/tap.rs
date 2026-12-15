//! `PACE_SOUND_TAP=FILE`: a copy of every sample handed to the device,
//! as raw 32-bit float stereo at 48 kHz (what `parec --format=float32le`
//! writes), for `scripts/sound-quality.py` to read. For measuring only:
//! it is written on a thread of its own, so the device's thread only
//! copies.

use std::{
    io::Write,
    sync::mpsc::{SyncSender, sync_channel},
};

pub(crate) struct Tap(SyncSender<Vec<f32>>);

impl Tap {
    /// The tap `PACE_SOUND_TAP` asks for, if it does and the file opens.
    pub(crate) fn from_env() -> Option<Self> {
        let path = std::env::var_os("PACE_SOUND_TAP").filter(|p| !p.is_empty())?;
        let file = match std::fs::File::create(&path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!("no sound tap: {}: {e}", path.to_string_lossy());
                return None;
            }
        };
        let (tx, rx) = sync_channel::<Vec<f32>>(4096);
        std::thread::Builder::new()
            .name("sound-tap".into())
            .spawn(move || {
                let mut out = std::io::BufWriter::new(file);
                for chunk in rx {
                    let bytes: Vec<u8> = chunk.iter().flat_map(|s| s.to_le_bytes()).collect();
                    if out.write_all(&bytes).is_err() {
                        return;
                    }
                }
                let _ = out.flush();
            })
            .ok()?;
        tracing::info!("sound tap: {}", path.to_string_lossy());
        Some(Self(tx))
    }

    /// What the device was handed now.
    pub(crate) fn send(&self, samples: &[f32]) {
        let _ = self.0.try_send(samples.to_vec());
    }
}
