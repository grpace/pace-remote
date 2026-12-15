//! Bitstreams as the platform decoders take them: the phones' and the Mac
//! viewer's VideoToolbox, Android's MediaCodec. For H.264 and
//! HEVC the host sends Annex B (NAL units after start codes, parameter sets
//! repeated on each keyframe); VideoToolbox wants the parameter sets apart,
//! to build a format description, and every other NAL unit behind a 4-byte
//! big-endian length. MediaCodec takes Annex B as it is, and only needs the
//! parameter sets apart to start a decoder. For AV1 the host sends OBUs; a
//! platform decoder is configured from an `av1C` record and takes the OBUs
//! without the temporal delimiter.

use pace_protocol::control::Codec;

/// Turns one codec's Annex B frames into length-prefixed ones and keeps the
/// parameter sets last seen, so the app only rebuilds its format
/// description when they change.
pub struct Converter {
    codec: Codec,
    sets: Vec<Vec<u8>>,
    found: Vec<(u8, Vec<u8>)>,
    /// AV1 only: the sequence header last seen, and the size it gives.
    sequence: Vec<u8>,
    size: (u32, u32),
}

impl Converter {
    /// A converter for one stream of `codec`, with no parameter sets seen
    /// yet.
    pub fn new(codec: Codec) -> Self {
        Self {
            codec,
            sets: Vec::new(),
            found: Vec::new(),
            sequence: Vec::new(),
            size: (0, 0),
        }
    }

    /// The picture's size where the stream gives it apart (AV1); else 0.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// AV1: copies the OBUs a decoder takes, and returns the `av1C` record
    /// when the stream's sequence header changes.
    ///
    /// Every sequence header in the unit is read, as the desktop viewer
    /// reads them: a decoder applies each in turn, so the pictures follow
    /// the last. The decoder is configured from that one and given only
    /// that one, so what it is told and what it applies agree; a header of
    /// another size anywhere in the unit reconfigures it. A unit with a
    /// header too large for any viewer is dropped whole.
    fn convert_av1(&mut self, frame: &[u8], out: &mut Vec<u8>) -> Option<Vec<Vec<u8>>> {
        use pace_protocol::av1;
        let mut last: Option<(av1::Obu, av1::SequenceHeader)> = None;
        let mut resized = false;
        for obu in av1::obus(frame).filter(|o| o.kind == av1::OBU_SEQUENCE_HEADER) {
            let Some(header) = av1::SequenceHeader::parse(&frame[obu.payload..obu.end]) else {
                continue;
            };
            if !pace_protocol::video::picture_allowed(header.width, header.height) {
                return None;
            }
            resized |= !self.sequence.is_empty() && (header.width, header.height) != self.size;
            last = Some((obu, header));
        }
        for obu in av1::obus(frame) {
            let kept = match obu.kind {
                av1::OBU_TEMPORAL_DELIMITER => false,
                av1::OBU_SEQUENCE_HEADER => {
                    last.as_ref().is_some_and(|(l, _)| l.start == obu.start)
                }
                _ => true,
            };
            if kept {
                out.extend_from_slice(&frame[obu.start..obu.end]);
            }
        }
        let (obu, header) = last?;
        let obu = &frame[obu.start..obu.end];
        if obu == self.sequence && !resized {
            return None;
        }
        self.sequence = obu.to_vec();
        self.size = (header.width, header.height);
        Some(vec![header.av1c(obu)])
    }

    /// Writes the frame's picture data to `out` (cleared first). Returns the
    /// parameter sets, in the order VideoToolbox takes them (VPS, SPS, PPS),
    /// when they differ from the last ones seen.
    pub fn convert(&mut self, annex_b: &[u8], out: &mut Vec<u8>) -> Option<Vec<Vec<u8>>> {
        out.clear();
        if self.codec == Codec::Av1 {
            return self.convert_av1(annex_b, out);
        }
        self.found.clear();
        for nal in nal_units(annex_b) {
            match self.kind(nal) {
                Nal::Set(kind) => self.found.push((kind, nal.to_vec())),
                Nal::Delimiter => {}
                Nal::Picture => {
                    out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    out.extend_from_slice(nal);
                }
            }
        }
        self.new_sets()
    }

    /// H.264 and HEVC kept as Annex B (MediaCodec): only the frame's
    /// parameter sets are read, and returned when they differ from the
    /// last ones seen. Also says whether the frame carries any.
    pub fn scan(&mut self, annex_b: &[u8]) -> (Option<Vec<Vec<u8>>>, bool) {
        self.found.clear();
        let mut rest = find_start(annex_b).map_or(&annex_b[..0], |(_, after)| &annex_b[after..]);
        // Parameter sets come before the picture's first slice, so the
        // slices, nearly all of the frame, are never read.
        while let Some(&head) = rest.first() {
            if self.slice(head) {
                break;
            }
            let (nal, next) = match find_start(rest) {
                Some((at, after)) => (&rest[..at], &rest[after..]),
                None => (rest, &rest[rest.len()..]),
            };
            rest = next;
            let end = nal.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
            if end > 0
                && let Nal::Set(kind) = self.kind(&nal[..end])
            {
                self.found.push((kind, nal[..end].to_vec()));
            }
        }
        let carried = !self.found.is_empty();
        (self.new_sets(), carried)
    }

    /// Whether a NAL unit with this first byte is part of the picture
    /// itself (a slice): H.264 types 1 to 5, HEVC types 0 to 31.
    fn slice(&self, head: u8) -> bool {
        match self.codec {
            Codec::Hevc => (head >> 1) & 0x3F <= 31,
            _ => matches!(head & 0x1F, 1..=5),
        }
    }

    /// The parameter sets last seen, each after a start code, then `frame`:
    /// a keyframe that came without its own, so a decoder started on it
    /// has them.
    pub fn with_sets(&self, frame: &[u8]) -> Vec<u8> {
        let size = self.sets.iter().map(|s| s.len() + 4).sum::<usize>() + frame.len();
        let mut out = Vec::with_capacity(size);
        for set in &self.sets {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(set);
        }
        out.extend_from_slice(frame);
        out
    }

    fn kind(&self, nal: &[u8]) -> Nal {
        let kind = match self.codec {
            Codec::Hevc => (nal[0] >> 1) & 0x3F,
            _ => nal[0] & 0x1F,
        };
        match (self.codec, kind) {
            // Parameter sets: VPS, SPS, PPS; SPS and PPS.
            (Codec::Hevc, 32..=34) | (Codec::H264, 7 | 8) => Nal::Set(kind),
            // Access unit delimiters carry nothing a decoder needs.
            (Codec::Hevc, 35) | (Codec::H264, 9) => Nal::Delimiter,
            _ => Nal::Picture,
        }
    }

    /// The parameter sets in `found`, when they differ from the last seen.
    fn new_sets(&mut self) -> Option<Vec<Vec<u8>>> {
        if self.found.is_empty() {
            return None;
        }
        self.found.sort_by_key(|(kind, _)| *kind);
        let changed = self.found.len() != self.sets.len()
            || self.found.iter().zip(&self.sets).any(|((_, a), b)| a != b);
        if !changed {
            return None;
        }
        self.sets = self.found.drain(..).map(|(_, nal)| nal).collect();
        Some(self.sets.clone())
    }
}

/// What a NAL unit is to a decoder.
enum Nal {
    /// A parameter set, by its type.
    Set(u8),
    Delimiter,
    Picture,
}

/// The NAL units of an Annex B stream, without their start codes.
fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = match find_start(data) {
        Some((_, after)) => &data[after..],
        None => &data[data.len()..],
    };
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (nal, next) = match find_start(rest) {
            Some((at, after)) => (&rest[..at], &rest[after..]),
            None => (rest, &rest[rest.len()..]),
        };
        rest = next;
        // A 4-byte start code's first zero, and any zero padding, end up at
        // the tail of the unit before it. No NAL unit ends in a zero byte.
        let end = nal.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        Some(&nal[..end])
    })
    .filter(|nal| !nal.is_empty())
}

/// Where the next `00 00 01` starts, and where the unit after it begins.
fn find_start(data: &[u8]) -> Option<(usize, usize)> {
    data.windows(3)
        .position(|w| w == [0, 0, 1])
        .map(|at| (at, at + 3))
}

/// The parameter sets a frame carries, as a decoder's identity: two
/// keyframes with the same ones are decoded by one decoder without its
/// starting afresh. Empty for a frame that carries none.
pub fn parameter_sets(codec: Codec, frame: &[u8]) -> Vec<Vec<u8>> {
    let mut converter = Converter::new(codec);
    let sets = if codec == Codec::Av1 {
        converter.convert(frame, &mut Vec::new())
    } else {
        converter.scan(frame).0
    };
    sets.unwrap_or_default()
}

/// The stream as the phone and tablet apps take it: each frame converted
/// and handed to the app's listener.
pub struct ForApp {
    listener: std::sync::Arc<dyn crate::SessionListener>,
    stream: Option<(crate::VideoCodec, Converter)>,
    /// H.264 and HEVC stay Annex B, as Android's MediaCodec takes them:
    /// the host's frame is handed on without a copy.
    annex_b: bool,
}

impl ForApp {
    /// A stream whose frames go to `listener`.
    pub fn new(listener: std::sync::Arc<dyn crate::SessionListener>) -> Self {
        Self {
            listener,
            stream: None,
            annex_b: cfg!(target_os = "android"),
        }
    }
}

impl crate::FrameSink for ForApp {
    fn stream(&mut self, codec: Codec, _chroma: pace_protocol::control::Chroma, _size: (u32, u32)) {
        // Its parameter sets are passed on afresh.
        self.stream = Some((codec.into(), Converter::new(codec)));
    }

    fn upcoming(
        &mut self,
        upcoming: pace_protocol::control::Upcoming,
        ready: crate::UpcomingReady,
    ) {
        let mut converter = Converter::new(upcoming.codec);
        let (data, sets) = if self.annex_b && upcoming.codec != Codec::Av1 {
            let (sets, _) = converter.scan(&upcoming.start);
            (upcoming.start, sets)
        } else {
            let mut data = Vec::new();
            let sets = converter.convert(&upcoming.start, &mut data);
            (data, sets)
        };
        let same = self.stream.as_ref().is_some_and(|(codec, stream)| {
            *codec == upcoming.codec.into() && sets.as_ref() == Some(&stream.sets)
        });
        // Nothing to start a decoder with, or the one in use goes on.
        let Some(parameter_sets) = sets.filter(|_| !same) else {
            return ready.say();
        };
        let (width, height) = match converter.size() {
            (0, 0) => (upcoming.width, upcoming.height),
            size => size,
        };
        // The app says when (`Session::upcoming_ready`).
        self.listener.upcoming(
            upcoming.id,
            crate::VideoFrame {
                codec: upcoming.codec.into(),
                number: 0,
                keyframe: true,
                reduced: false,
                parameter_sets,
                data,
                width,
                height,
                capture_us: 0,
                received_us: 0,
            },
        );
    }

    fn frame(&mut self, frame: pace_protocol::video::Frame, received_us: u64) -> crate::Taken {
        let Some((codec, converter)) = self.stream.as_mut() else {
            return crate::Taken::default();
        };
        let pace_protocol::video::Frame {
            meta,
            data: annex_b,
        } = frame;
        let (data, sets) = if self.annex_b && *codec != crate::VideoCodec::Av1 {
            // The host's own buffer, handed on: the bindings take it.
            let (sets, carried) = converter.scan(&annex_b);
            if meta.keyframe && !carried {
                (converter.with_sets(&annex_b), sets)
            } else {
                (annex_b, sets)
            }
        } else {
            // A new buffer per frame: the bindings take ownership of it.
            let mut data = Vec::with_capacity(annex_b.len());
            let sets = converter.convert(&annex_b, &mut data);
            (data, sets)
        };
        if data.is_empty() {
            return crate::Taken::default();
        }
        let (width, height) = converter.size();
        let decoded = self.listener.frame(crate::VideoFrame {
            codec: *codec,
            number: meta.frame,
            keyframe: meta.keyframe,
            reduced: meta.reduced,
            parameter_sets: sets.unwrap_or_default(),
            data,
            width,
            height,
            capture_us: meta.capture_us,
            received_us,
        });
        // The app asks for a keyframe itself (`Session::request_keyframe`),
        // and says what it showed (`Session::frame_shown`).
        crate::Taken {
            decoded,
            pictured: false,
            want_key: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_protocol::av1;

    /// A real keyframe, from SVT-AV1 (`crates/pace-viewer/probe`): 256x256.
    const KEYFRAME: &[u8] = include_bytes!("../../pace-viewer/probe/av1.obu");

    /// SVT-AV1's sequence header OBU for a 512x512 stream.
    const HEADER_512: &[u8] = &[
        0x0a, 0x0b, 0x00, 0x00, 0x00, 0x0c, 0x47, 0xff, 0xfe, 0x35, 0x7c, 0xc0, 0x20,
    ];

    /// The keyframe's unit with `headers` in place of its own header.
    fn unit(headers: &[&[u8]]) -> Vec<u8> {
        let td = av1::obus(KEYFRAME).next().unwrap();
        let (sh, _) = av1::sequence_header(KEYFRAME).unwrap();
        let mut out = KEYFRAME[..td.end].to_vec();
        for h in headers {
            out.extend_from_slice(h);
        }
        out.extend_from_slice(&KEYFRAME[td.end + sh.len()..]);
        out
    }

    /// The phones' decoder is configured from, and given, the last
    /// sequence header in a unit, as the desktop viewer follows every one:
    /// a header of another size anywhere in it reconfigures the decoder.
    #[test]
    fn every_av1_sequence_header_counts() {
        let (sh, _) = av1::sequence_header(KEYFRAME).unwrap();
        let mut c = Converter::new(Codec::Av1);
        let mut out = Vec::new();
        let sets = c.convert(KEYFRAME, &mut out).expect("configured");
        assert_eq!(c.size(), (256, 256));
        assert_eq!(&sets[0][4..], sh);
        assert!(c.convert(KEYFRAME, &mut out).is_none());

        // The larger header last: the pictures follow it.
        let sets = c
            .convert(&unit(&[sh, HEADER_512]), &mut out)
            .expect("reconfigured");
        assert_eq!(c.size(), (512, 512));
        assert_eq!(&sets[0][4..], HEADER_512);
        let headers: Vec<_> = av1::sequence_headers(&out).collect();
        assert_eq!(headers.len(), 1);
        assert_eq!((headers[0].width, headers[0].height), (512, 512));

        // Back at 256, with a 512 header before the last in the unit:
        // the first header alone matches nothing, the last one is new.
        c.convert(KEYFRAME, &mut out).expect("reconfigured");
        let sets = c
            .convert(&unit(&[HEADER_512, sh]), &mut out)
            .expect("reconfigured");
        assert_eq!(c.size(), (256, 256));
        assert_eq!(&sets[0][4..], sh);
        let headers: Vec<_> = av1::sequence_headers(&out).collect();
        assert_eq!(headers.len(), 1);
        assert_eq!((headers[0].width, headers[0].height), (256, 256));
    }
}
