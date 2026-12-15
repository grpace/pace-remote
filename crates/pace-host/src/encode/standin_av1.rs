//! A stand-in for a GPU's AV1 encoder, for proving the AV1 path on a
//! machine whose GPU cannot encode it. Built only with the `standin-av1`
//! feature, used only when `PACE_TEST_AV1_ENCODER` is set, and never part
//! of a release: it runs the `ffmpeg` program on this machine, with
//! SVT-AV1, as a separate process, and is slower than any real one.
//!
//! It takes the place of hardware in the choice of format, so a session
//! negotiates, streams, switches and decodes real AV1 end to end. What it
//! cannot show is anything about a real GPU's encoder or its bitrate.

use super::{Encoded, EncoderConfig, Format, Rect};
use anyhow::{Context, bail, ensure};
use pace_protocol::av1;
use std::{
    io::{Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

/// Whether a session may use it.
pub fn asked() -> bool {
    std::env::var_os("PACE_TEST_AV1_ENCODER").is_some_and(|v| !v.is_empty())
}

/// The longest a frame is waited for.
const ANSWER: Duration = Duration::from_millis(1200);

struct Process {
    child: Child,
    stdin: ChildStdin,
    units: Receiver<Vec<u8>>,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct StandInAv1 {
    config: EncoderConfig,
    size: (u32, u32),
    frame: Vec<u8>,
    process: Option<Process>,
    out: Vec<u8>,
    encode_us: u32,
}

impl StandInAv1 {
    pub fn open(config: EncoderConfig) -> anyhow::Result<Self> {
        let size = config.source.unwrap_or((config.width, config.height));
        let mut encoder = Self {
            config,
            size,
            frame: vec![0; size.0 as usize * size.1 as usize * 4],
            process: None,
            out: Vec::new(),
            encode_us: 0,
        };
        encoder.process = Some(encoder.start()?);
        Ok(encoder)
    }

    /// A new `ffmpeg`, whose first frame is a keyframe.
    fn start(&self) -> anyhow::Result<Process> {
        let (w, h) = self.size;
        let mut child = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "rawvideo"])
            .args(["-pix_fmt", "bgr0", "-video_size", &format!("{w}x{h}")])
            .args(["-framerate", &self.config.fps.to_string(), "-i", "pipe:0"])
            .args([
                "-vf",
                &format!(
                    "scale={}:{}:out_color_matrix=bt709:out_range=tv,format=yuv420p",
                    self.config.width, self.config.height
                ),
            ])
            .args(["-color_primaries", "bt709", "-color_trc", "bt709"])
            .args(["-colorspace", "bt709", "-color_range", "tv"])
            .args(["-c:v", "libsvtav1", "-preset", "12", "-crf", "40"])
            .args([
                "-g",
                "100000",
                "-svtav1-params",
                "pred-struct=1:lookahead=0",
            ])
            .args(["-flush_packets", "1", "-f", "obu", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("cannot start ffmpeg for the stand-in AV1 encoder")?;
        let stdin = child.stdin.take().context("ffmpeg has no input")?;
        let mut stdout = child.stdout.take().context("ffmpeg has no output")?;
        let (tx, units) = channel();
        std::thread::spawn(move || {
            let (mut held, mut chunk) = (Vec::new(), vec![0u8; 1 << 16]);
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 {
                    return;
                }
                held.extend_from_slice(&chunk[..n]);
                // A temporal unit ends with its frame.
                loop {
                    let end = av1::obus(&held)
                        .find(|obu| obu.kind == av1::OBU_FRAME)
                        .map(|obu| obu.end);
                    let Some(end) = end else { break };
                    if tx.send(held[..end].to_vec()).is_err() {
                        return;
                    }
                    held.drain(..end);
                }
            }
        });
        Ok(Process {
            child,
            stdin,
            units,
        })
    }

    pub fn describe(&self) -> String {
        "stand-in AV1 (SVT-AV1 through ffmpeg, for testing)".to_owned()
    }

    pub fn format(&self) -> Format {
        self.config.format
    }

    pub fn upload(&mut self, pixels: &[u8], stride: usize, rect: Rect) -> anyhow::Result<()> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let (x, y, rw, rh) = (
            rect.x as usize,
            rect.y as usize,
            rect.width as usize,
            rect.height as usize,
        );
        ensure!(x + rw <= w && y + rh <= h, "upload outside the frame");
        ensure!(
            rh > 0 && pixels.len() >= stride * (rh - 1) + rw * 4,
            "too few pixels for the upload"
        );
        for row in 0..rh {
            let from = &pixels[row * stride..row * stride + rw * 4];
            self.frame[(y + row) * w * 4 + x * 4..][..rw * 4].copy_from_slice(from);
        }
        Ok(())
    }

    pub fn encode(&mut self, force_key: bool) -> anyhow::Result<Encoded<'_>> {
        let started = Instant::now();
        if force_key {
            self.process = None;
            self.process = Some(self.start()?);
        }
        let process = self
            .process
            .as_mut()
            .context("the encoder is not running")?;
        process
            .stdin
            .write_all(&self.frame)
            .and_then(|()| process.stdin.flush())
            .context("ffmpeg stopped taking frames")?;
        let Ok(unit) = process.units.recv_timeout(ANSWER) else {
            bail!("ffmpeg returned no frame in {} ms", ANSWER.as_millis());
        };
        self.out = unit;
        self.encode_us = started.elapsed().as_micros() as u32;
        Ok(Encoded {
            keyframe: av1::contents(&self.out).key_frame,
            data: &self.out,
            qp: None,
            token: 0,
            recovers_from: None,
        })
    }

    pub fn last_timings(&self) -> (u32, u32) {
        (0, self.encode_us)
    }

    /// It codes at a fixed quality: the rate is what it comes to.
    pub fn set_bitrate(&mut self, _bitrate_kbps: u32) -> anyhow::Result<()> {
        Ok(())
    }
}
