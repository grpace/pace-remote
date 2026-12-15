#!/usr/bin/env python3
"""How clean the sound a viewer plays is: clicks, dropouts and bandwidth.

    scripts/sound-quality.py signal sine|noise OUT.wav [--seconds 60]
    scripts/sound-quality.py read sine|noise REC [--json]

`signal sine` writes a steady 750 Hz tone at -6 dBFS in both channels.
Anything that breaks it (a gap, a skip, a concealed frame that does not
fit, a device that ran dry) shows as a spike in what is left once the
tone itself is taken away, so `read sine` counts every discontinuity,
however short, and every dropout (5 ms or more at under half the level).

`signal noise` writes white noise at -12 dBFS, the left and right
channels independent of each other. `read noise` says up to which
frequency the sound reaches (where its level falls 20 dB under its
level at 1 to 4 kHz) and how wide the stereo is in each band: the side
(L-R) over the middle (L+R) in decibels, 0 for two channels as
independent as they were sent, far below 0 for sound folded to mono.

REC is a WAV file; raw 32-bit float stereo at 48 kHz when it ends in
.f32 (as `parec --format=float32le --channels=2` and `PACE_SOUND_TAP`
write it); or else raw signed 16-bit stereo at 48 kHz. Float keeps a
quiet signal measurable: the tone at -70 dBFS (`--level -70`), for a
device whose sound reaches real speakers.

Play the signal into the sink the host records and record the one the
viewer plays into, both on a private sound server (docs/performance.md,
"Sound"). A tone at -6 dBFS is loud: nothing here may reach speakers.
"""

import argparse
import cmath
import json
import math
import random
import sys
import wave
from array import array

RATE = 48_000
TONE_HZ = 750.0
TONE_LEVEL = 0.5  # -6 dBFS
NOISE_LEVEL = 0.25  # peak, about -17 dBFS RMS
WINDOW = 96  # 2 ms
ENVELOPE = 240  # 5 ms
FFT = 2048


def write_wav(path, left, right):
    """16-bit, or 32-bit float raw when the name ends in .f32 (for a
    signal too quiet for 16 bits)."""
    if path.endswith(".f32"):
        frames = array("f")
        for a, b in zip(left, right):
            frames.append(a)
            frames.append(b)
        with open(path, "wb") as f:
            f.write(frames.tobytes())
        return
    frames = array("h")
    for a, b in zip(left, right):
        frames.append(max(-32767, min(32767, int(a * 32767))))
        frames.append(max(-32767, min(32767, int(b * 32767))))
    with wave.open(path, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(frames.tobytes())


def signal(kind, path, seconds, level_db=None):
    n = int(seconds * RATE)
    if kind == "sine":
        step = 2 * math.pi * TONE_HZ / RATE
        level = TONE_LEVEL if level_db is None else 10 ** (level_db / 20)
        tone = [level * math.sin(step * i) for i in range(n)]
        write_wav(path, tone, tone)
    else:
        rng = random.Random(7)
        left = [rng.uniform(-NOISE_LEVEL, NOISE_LEVEL) for _ in range(n)]
        right = [rng.uniform(-NOISE_LEVEL, NOISE_LEVEL) for _ in range(n)]
        write_wav(path, left, right)


def load(path):
    """Left and right, as floats."""
    if path.endswith(".f32"):
        raw = array("f")
        with open(path, "rb") as f:
            data = f.read()
        raw.frombytes(data[: len(data) // 8 * 8])
        return list(raw[0::2]), list(raw[1::2])
    raw = array("h")
    if path.endswith(".wav"):
        with wave.open(path, "rb") as w:
            if w.getframerate() != RATE or w.getnchannels() != 2 or w.getsampwidth() != 2:
                sys.exit(f"{path}: want 16-bit stereo at {RATE} Hz")
            raw.frombytes(w.readframes(w.getnframes()))
    else:
        with open(path, "rb") as f:
            data = f.read()
        raw.frombytes(data[: len(data) // 4 * 4])
    left = [s / 32768 for s in raw[0::2]]
    right = [s / 32768 for s in raw[1::2]]
    return left, right


def median(values):
    s = sorted(values)
    return s[len(s) // 2] if s else 0.0


def playing_span(x):
    """The first and last sample of the stretch the viewer played: from
    the first 5 ms at a third of the typical level to the last."""
    rms = []
    for i in range(0, len(x) - ENVELOPE, ENVELOPE):
        rms.append(math.sqrt(sum(v * v for v in x[i : i + ENVELOPE]) / ENVELOPE))
    peak = max(rms) if rms else 0.0
    loud = [r for r in rms if r > peak / 10]
    if not loud:
        return None, rms
    typical = median(loud)
    on = [i for i, r in enumerate(rms) if r > typical / 3]
    return (on[0] * ENVELOPE, (on[-1] + 1) * ENVELOPE, typical), rms


def read_sine(x):
    span, rms = playing_span(x)
    if span is None:
        return {"error": "nothing was played"}
    start, end, typical = span
    # Skip the first and last half second: how playback starts and stops
    # is not what is measured.
    start += RATE // 2
    end -= RATE // 2
    c2 = 2 * math.cos(2 * math.pi * TONE_HZ / RATE)
    # What is left of a pure tone at TONE_HZ once it is taken away:
    # x[n+1] + x[n-1] - 2cos(w) x[n] is zero for any amplitude and phase.
    peaks = []
    for w in range(start, end - WINDOW, WINDOW):
        m = 0.0
        for n in range(w, w + WINDOW):
            r = abs(x[n + 1] + x[n - 1] - c2 * x[n])
            if r > m:
                m = r
        peaks.append(m)
    floor = median(peaks)
    # A click: far above the coding noise, and big enough to hear at
    # the tone's level (0.002 of full scale at -6 dBFS).
    threshold = max(8 * floor, 0.006 * typical)
    events, last = [], -10
    for i, m in enumerate(peaks):
        if m > threshold:
            if i - last > 5:  # 10 ms apart are separate events
                events.append(round((start + i * WINDOW) / RATE, 3))
            last = i
    low = typical / 2
    dropouts, last = [], -10
    first_env, last_env = start // ENVELOPE, end // ENVELOPE
    for i in range(first_env, min(last_env, len(rms))):
        if rms[i] < low:
            if i - last > 2:
                dropouts.append(round(i * ENVELOPE / RATE, 3))
            last = i
    minutes = (end - start) / RATE / 60
    return {
        "seconds": round((end - start) / RATE, 1),
        "level_dbfs": round(20 * math.log10(typical * math.sqrt(2)), 1),
        "noise_floor": round(20 * math.log10(max(floor, 1e-9) / typical), 1),
        "clicks": len(events),
        "clicks_per_minute": round(len(events) / minutes, 1) if minutes else 0,
        "dropouts": len(dropouts),
        "dropouts_per_minute": round(len(dropouts) / minutes, 1) if minutes else 0,
        "first_clicks_s": events[:20],
        "first_dropouts_s": dropouts[:20],
    }


def fft(a):
    """In-place iterative radix-2 FFT of a list of complex numbers."""
    n = len(a)
    j = 0
    for i in range(1, n):
        bit = n >> 1
        while j & bit:
            j ^= bit
            bit >>= 1
        j |= bit
        if i < j:
            a[i], a[j] = a[j], a[i]
    size = 2
    while size <= n:
        w = cmath.exp(-2j * math.pi / size)
        half = size // 2
        for start in range(0, n, size):
            wk = 1
            for k in range(start, start + half):
                t = wk * a[k + half]
                a[k + half] = a[k] - t
                a[k] = a[k] + t
                wk *= w
        size *= 2
    return a


def spectrum(x, start, end, segments=120):
    """Mean power per FFT bin, over up to `segments` Hann windows."""
    hann = [0.5 - 0.5 * math.cos(2 * math.pi * i / FFT) for i in range(FFT)]
    power = [0.0] * (FFT // 2)
    hop = max(FFT, (end - start - FFT) // segments)
    count = 0
    for s in range(start, end - FFT, hop):
        out = fft([complex(x[s + i] * hann[i]) for i in range(FFT)])
        for k in range(FFT // 2):
            power[k] += abs(out[k]) ** 2
        count += 1
    return [p / max(count, 1) for p in power]


def read_noise(left, right):
    span, _ = playing_span(left)
    if span is None:
        return {"error": "nothing was played"}
    start, end, _ = span
    start += RATE // 2
    end -= RATE // 2
    mid = [(a + b) / 2 for a, b in zip(left, right)]
    side = [(a - b) / 2 for a, b in zip(left, right)]
    pl, pm, ps = spectrum(left, start, end), spectrum(mid, start, end), spectrum(side, start, end)
    hz = RATE / FFT
    ref = [p for k, p in enumerate(pl) if 1000 <= k * hz <= 4000]
    ref_power = sum(ref) / len(ref)
    top = 0.0
    for k, p in enumerate(pl):
        if p > ref_power / 100:  # within 20 dB
            top = k * hz
    width = {}
    for lo in range(0, 24000, 4000):
        m = sum(p for k, p in enumerate(pm) if lo <= k * hz < lo + 4000)
        s = sum(p for k, p in enumerate(ps) if lo <= k * hz < lo + 4000)
        if m > 0 and s > 0:
            width[f"{lo // 1000}-{lo // 1000 + 4} kHz"] = round(10 * math.log10(s / m), 1)
    return {"bandwidth_hz": round(top), "stereo_side_over_mid_db": width}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("signal")
    s.add_argument("kind", choices=["sine", "noise"])
    s.add_argument("out")
    s.add_argument("--seconds", type=float, default=60)
    s.add_argument("--level", type=float, help="the tone's level, dBFS (-6)")
    r = sub.add_parser("read")
    r.add_argument("kind", choices=["sine", "noise"])
    r.add_argument("rec")
    r.add_argument("--json", action="store_true")
    a = p.parse_args()
    if a.cmd == "signal":
        signal(a.kind, a.out, a.seconds, a.level)
        return
    left, right = load(a.rec)
    result = read_sine(left) if a.kind == "sine" else read_noise(left, right)
    if a.json:
        print(json.dumps(result))
    else:
        for k, v in result.items():
            print(f"{k}: {v}")


if __name__ == "__main__":
    main()
