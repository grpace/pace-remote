#!/usr/bin/env python3
"""The sound's delay, host to viewer, read from a recording of both.

    scripts/sound-delay.py signal OUT.wav [--seconds 60]
    scripts/sound-delay.py read REC.raw [--json]

`signal` writes the test sound: a 5 ms burst of quiet noise every 300 ms,
silence between. Play it into the sink the host records, and have the
viewer play into another (`scripts/measure.sh` with
PACE_MEASURE_AUDIO_SOURCE and PACE_MEASURE_AUDIO_SINK).

`read` takes a recording in which the left channel is what the host was
given and the right what the viewer played, both on one clock (raw
signed 16-bit stereo at 48 kHz, as `parec --format=s16le --channels=2`
writes it from a sink both are linked into). Each burst on the left is
matched with the first on the right within 290 ms; the gap between them
is that burst's delay, end to end. It prints the median and tail over the
run, the median of the first five seconds of playback (how the sound
starts) and of the last ten (where it settled), and how many bursts never
arrived while the viewer was playing.

Run it only on a private sound server: nothing here should reach speakers.
"""

import argparse
import json
import random
import sys
import wave
from array import array

RATE = 48_000
EVERY = 0.300
BURST = 0.005
LEVEL = 0.1  # about -20 dBFS at its peaks
THRESHOLD = int(0.02 * 32767)
MATCH_WITHIN = 0.290


def signal(path, seconds):
    rng = random.Random(7)
    frames = array("h")
    every = int(EVERY * RATE)
    burst = int(BURST * RATE)
    for i in range(int(seconds * RATE)):
        v = 0
        if i % every < burst:
            v = int(rng.uniform(-LEVEL, LEVEL) * 32767)
        frames.append(v)
        frames.append(v)
    with wave.open(path, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(frames.tobytes())


def onsets(samples):
    """Sample indices where a burst starts: over the threshold after at
    least half the spacing below it."""
    found = []
    quiet_for = int(EVERY / 2 * RATE)
    last = -quiet_for
    for i, v in enumerate(samples):
        if v > THRESHOLD or v < -THRESHOLD:
            if i - last >= quiet_for:
                found.append(i)
            last = i
    return found


def pct(sorted_values, q):
    if not sorted_values:
        return None
    return sorted_values[min(len(sorted_values) - 1, round((len(sorted_values) - 1) * q))]


def read(path):
    data = array("h")
    with open(path, "rb") as f:
        data.frombytes(f.read())
    if sys.byteorder != "little":
        data.byteswap()
    left, right = data[0::2], data[1::2]
    sent, played = onsets(left), onsets(right)
    if not played:
        return {"error": "the viewer played no bursts"}
    within = int(MATCH_WITHIN * RATE)
    first_play, last_play = played[0], played[-1]
    readings = []  # (seconds since the viewer's first burst, delay in ms)
    missing = 0
    j = 0
    for s in sent:
        while j < len(played) and played[j] < s:
            j += 1
        if j < len(played) and played[j] - s <= within:
            readings.append(((played[j] - first_play) / RATE, (played[j] - s) * 1000 / RATE))
            j += 1
        elif first_play - within <= s <= last_play:
            missing += 1
    delays = sorted(d for _, d in readings)
    start = sorted(d for t, d in readings if t < 5)
    end_at = (last_play - first_play) / RATE - 10
    settled = sorted(d for t, d in readings if t >= end_at)
    r1 = lambda v: None if v is None else round(v, 1)
    return {
        "bursts": len(readings),
        "missing": missing,
        "delay_ms": {"p50": r1(pct(delays, 0.5)), "p99": r1(pct(delays, 0.99)), "max": r1(delays[-1])},
        "first_5_s_p50_ms": r1(pct(start, 0.5)),
        "first_burst_ms": r1(readings[0][1]) if readings else None,
        "last_10_s_p50_ms": r1(pct(settled, 0.5)),
    }


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("signal")
    s.add_argument("out")
    s.add_argument("--seconds", type=float, default=60)
    r = sub.add_parser("read")
    r.add_argument("recording")
    r.add_argument("--json", action="store_true")
    a = p.parse_args()
    if a.cmd == "signal":
        signal(a.out, a.seconds)
        return
    out = read(a.recording)
    if a.json:
        print(json.dumps(out))
    elif "error" in out:
        print(out["error"], file=sys.stderr)
        sys.exit(1)
    else:
        d = out["delay_ms"]
        print(
            f"delay p50 {d['p50']} ms, p99 {d['p99']} ms, max {d['max']} ms; "
            f"first 5 s p50 {out['first_5_s_p50_ms']} ms, last 10 s p50 {out['last_10_s_p50_ms']} ms; "
            f"{out['bursts']} bursts, {out['missing']} missing"
        )


if __name__ == "__main__":
    main()
