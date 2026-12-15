//! Sound capture on Windows: WASAPI loopback of a playback device (the
//! default one, or the one `--audio-source` names), which hands over
//! whatever that device is playing. Windows converts to 48 kHz stereo
//! float for us (`AUTOCONVERTPCM`).
//!
//! Loopback delivers nothing while nothing plays, so a read gives up after
//! a short wait and says so, letting the session check whether to stop.

use crate::{audio::duration_of, platform::SoundCapture};
use anyhow::{Context, bail};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::PROPERTYKEY,
    Media::Audio::{
        AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioCaptureClient,
        IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole,
        eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        STGM_READ,
    },
};

/// A device's name as Sound settings shows it (`PKEY_Device_FriendlyName`),
/// written out to spare a whole feature of the `windows` crate.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows_core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// Windows' tag for 32-bit float samples (`WAVE_FORMAT_IEEE_FLOAT`).
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// The buffer WASAPI keeps for us, in 100 ns units: 250 ms. Loopback runs
/// at the engine's own period (10 ms, usually) whatever this is, so it
/// adds no delay: it is how late a read may be before sound is lost, each
/// loss a click. 20 ms was too little for a busy machine, or the system
/// service asking the owner's helper for each frame.
const BUFFER_100NS: i64 = 2_500_000;

/// How long a read waits for sound before saying nothing is playing.
const IDLE: Duration = Duration::from_millis(50);

pub struct WasapiLoopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    /// Samples read from WASAPI and not yet handed out, interleaved.
    pending: Vec<f32>,
    frame_samples: usize,
    /// The device's name, for `describe`.
    name: String,
    /// Whether it is the default playback device.
    default: bool,
    /// Times WASAPI said sound was lost before it was read.
    lost: u64,
}

// SAFETY: the COM objects are created in the multithreaded apartment, so
// they may be used from any thread; `&mut self` keeps it to one at a time.
unsafe impl Send for WasapiLoopback {}

impl Drop for WasapiLoopback {
    fn drop(&mut self) {
        // The first packet after starting always says so.
        if self.lost > 1 {
            tracing::info!(
                "sound capture: sound was lost {} times before it was read",
                self.lost - 1
            );
        }
        // SAFETY: the client is live; stopping a stopped client is harmless.
        let _ = unsafe { self.client.Stop() };
    }
}

impl SoundCapture for WasapiLoopback {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        // SAFETY: joins this thread to the multithreaded apartment; a
        // thread already in it gets S_FALSE, which is fine.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: plain COM calls with valid arguments; each result is
        // checked before use.
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .context("cannot list Windows' sound devices")?;
        let (device, name) = match source {
            Some(source) => find_output(&devices, source)?,
            None => {
                // SAFETY: as above.
                let device = unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) }
                    .context("Windows has no default playback device")?;
                let name = friendly_name(&device).unwrap_or_default();
                (device, name)
            }
        };
        let what = if source.is_some() {
            format!("the playback device \"{name}\"")
        } else {
            "the default playback device".to_owned()
        };
        // SAFETY: as above.
        let (client, capture) = unsafe {
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .with_context(|| format!("cannot open {what}"))?;
            let channels = pace_protocol::audio::CHANNELS as u16;
            let rate = pace_protocol::audio::SAMPLE_RATE;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * channels as u32 * 4,
                nBlockAlign: channels * 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER_100NS,
                    0,
                    &format,
                    None,
                )
                .with_context(|| format!("cannot start loopback capture of {what}"))?;
            let capture: IAudioCaptureClient = client
                .GetService()
                .with_context(|| format!("cannot start loopback capture of {what}"))?;
            client
                .Start()
                .with_context(|| format!("cannot start loopback capture of {what}"))?;
            (client, capture)
        };
        Ok(Self {
            client,
            capture,
            pending: Vec::with_capacity(frame_samples * 4),
            frame_samples,
            name,
            default: source.is_none(),
            lost: 0,
        })
    }

    fn describe(&self) -> String {
        match (self.default, self.name.is_empty()) {
            (true, true) => "the default playback device through WASAPI loopback".to_owned(),
            (true, false) => format!(
                "the default playback device ({}) through WASAPI loopback",
                self.name
            ),
            (false, _) => format!(
                "the playback device \"{}\" through WASAPI loopback",
                self.name
            ),
        }
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        let channels = pace_protocol::audio::CHANNELS;
        let need = self.frame_samples * channels;
        let started = Instant::now();
        while self.pending.len() < need {
            // SAFETY: the capture client is live; GetBuffer's pointer is
            // valid for `frames` frames until ReleaseBuffer.
            unsafe {
                let packet = self.capture.GetNextPacketSize()?;
                if packet == 0 {
                    if started.elapsed() >= IDLE {
                        // Nothing playing: what was gathered is stale.
                        self.pending.clear();
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let len = frames as usize * channels;
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                    self.lost += 1;
                }
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.pending.resize(self.pending.len() + len, 0.0);
                } else {
                    let samples = std::slice::from_raw_parts(data.cast::<f32>(), len);
                    self.pending.extend_from_slice(samples);
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        out.copy_from_slice(&self.pending[..need]);
        self.pending.drain(..need);
        // The frame's first sample is about a frame plus what is still
        // pending old: near enough, as WASAPI hands over each period as
        // soon as the engine has mixed it.
        let pending = self.pending.len() / channels;
        Ok(Some(duration_of(self.frame_samples + pending)))
    }
}

/// The active playback device `source` names: its endpoint ID, its name as
/// Sound settings shows it (any case), or a part of that name only one
/// device has. A name that matches none or several says which there are.
fn find_output(devices: &IMMDeviceEnumerator, source: &str) -> anyhow::Result<(IMMDevice, String)> {
    let mut outputs = Vec::new();
    // SAFETY: plain COM calls on a live enumerator; each result is checked.
    unsafe {
        let all = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .context("cannot list Windows' playback devices")?;
        for i in 0..all.GetCount()? {
            let Ok(device) = all.Item(i) else { continue };
            let id = device_id(&device).unwrap_or_default();
            let name = friendly_name(&device).unwrap_or_default();
            outputs.push((device, id, name));
        }
    }
    let wanted = source.to_lowercase();
    let pick = |i: usize, outputs: &mut Vec<(IMMDevice, String, String)>| {
        let (device, _, name) = outputs.swap_remove(i);
        Ok((device, name))
    };
    if let Some(i) = outputs
        .iter()
        .position(|(_, id, name)| id == source || name.to_lowercase() == wanted)
    {
        return pick(i, &mut outputs);
    }
    let partial: Vec<usize> = (0..outputs.len())
        .filter(|&i| outputs[i].2.to_lowercase().contains(&wanted))
        .collect();
    if let [i] = partial[..] {
        return pick(i, &mut outputs);
    }
    let names: Vec<String> = outputs
        .iter()
        .map(|(_, _, name)| format!("\"{name}\""))
        .collect();
    let names = if names.is_empty() {
        "Windows has none active".to_owned()
    } else {
        format!("these are active: {}", names.join(", "))
    };
    if partial.is_empty() {
        bail!("no playback device is called \"{source}\"; {names}");
    }
    bail!("several playback devices match \"{source}\"; give more of the name: {names}")
}

/// A device's endpoint ID.
fn device_id(device: &IMMDevice) -> anyhow::Result<String> {
    // SAFETY: GetId hands over a string the caller frees with CoTaskMemFree,
    // which happens once it has been copied.
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text?)
    }
}

/// A device's name as Sound settings shows it.
fn friendly_name(device: &IMMDevice) -> anyhow::Result<String> {
    // SAFETY: plain COM calls on a live device; the PROPVARIANT frees
    // itself when dropped.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let value = store.GetValue(&FRIENDLY_NAME)?;
        Ok(value.to_string())
    }
}
