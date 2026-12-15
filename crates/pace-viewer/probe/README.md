# Probe Pictures

One 256x256 keyframe per format. The viewer decodes each on its decoder
before connecting and offers the host only the codecs that came out as a
picture (`src/decode.rs`). 256x256 is above every hardware decoder's
minimum size.

| File | Format |
|---|---|
| `h264.264` | H.264 High, 4:2:0, Annex B |
| `h264-baseline.264` | H.264 Constrained Baseline, 4:2:0, Annex B: what a host's software encoder sends, tried when the High picture does not come out at once (OpenH264's decoder holds it back) |
| `hevc.265` | HEVC Main, 4:2:0, Annex B |
| `hevc444.265` | HEVC Range Extensions, 4:4:4, Annex B |
| `av1.obu` | AV1 Main, 4:2:0, low-overhead OBUs |

Made from FFmpeg's `testsrc2` pattern, with no B-frames so each picture
comes out of a low-delay decoder at once, as the real stream's do:

```sh
src="testsrc2=size=256x256:rate=30"
ffmpeg -f lavfi -i $src -frames:v 1 -pix_fmt yuv420p -c:v h264_nvenc -profile:v high -bf 0 -tune ull -qp 40 -rc constqp h264.264
ffmpeg -f lavfi -i $src -frames:v 1 -pix_fmt yuv420p -c:v libopenh264 h264-baseline.264
ffmpeg -f lavfi -i $src -frames:v 1 -pix_fmt yuv420p -c:v hevc_nvenc -profile:v main -bf 0 -tune ull -qp 40 -rc constqp hevc.265
ffmpeg -f lavfi -i $src -frames:v 1 -pix_fmt yuv444p -c:v hevc_nvenc -profile:v rext -bf 0 -tune ull -qp 40 -rc constqp hevc444.265
ffmpeg -f lavfi -i $src -frames:v 1 -pix_fmt yuv420p -c:v libsvtav1 -crf 55 -preset 10 -svtav1-params pred-struct=1 -f obu av1.obu
```

The encoders are NVIDIA's NVENC, Cisco's OpenH264 and SVT-AV1 (BSD); the files are their
output, not their code.
