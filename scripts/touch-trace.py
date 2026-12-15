#!/usr/bin/env python3
"""Reads an iPhone or iPad touch trace and says how the pointer moved.

The app writes the trace when launched with `-PaceTouchTrace YES` (debug
builds; `apps/apple/PaceRemote/TouchTrace.swift`), to
`Documents/touch-trace.txt` in its container. Each line is a time on
`CACurrentMediaTime`'s clock, a kind and `key=value` fields:

  touch   a finger sample as it arrived (ts: when it was sensed)
  move    one trackpad step: steered delta (points), pointer before (b) and
          after (p), the computer's word it restarted from, if any (t),
          where it would have gone without the picture's edges (w), and the
          touches' times it spans (since, at)
  place   the pointer drawn, as fractions (f) and view points: from the
          shared core's per-frame place (drawn), or this device's own
          (local); older traces said local or remote
  remote  the computer's word that is drawn changed
  heard   a datagram from the computer saying where its pointer is
  monitors, picture, pan
          what the picture shows, its size, the view following the pointer
  frame   a display frame began (ts, target) and where the pointer's layer was

Usage: scripts/touch-trace.py touch-trace.txt [--frames]
(--frames also prints one line per display frame while a finger moved.)
"""

import statistics as st
import sys
from collections import Counter


def parse(path):
    events = []
    for line in open(path):
        parts = line.split()
        if len(parts) < 2:
            continue
        fields = dict(p.split("=", 1) for p in parts[2:] if "=" in p)
        if parts[2:3] == ["none"]:
            fields["none"] = "1"
        events.append((float(parts[0]), parts[1], fields))
    return events


def pct(values, q):
    if not values:
        return float("nan")
    values = sorted(values)
    return values[min(len(values) - 1, int(q * len(values)))]


def summary(name, values, unit=""):
    if not values:
        print(f"  {name}: none")
        return
    print(
        f"  {name}: n={len(values)} median={st.median(values):.2f}{unit} "
        f"p95={pct(values, 0.95):.2f}{unit} max={max(values):.2f}{unit}"
    )


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if not args:
        sys.exit(__doc__)
    show_frames = "--frames" in sys.argv
    ev = parse(args[0])
    kinds = Counter(k for _, k, _ in ev)
    print(f"{args[0]}: {len(ev)} events, {ev[-1][0] - ev[0][0]:.1f} s: {dict(kinds)}")
    for t, k, f in ev:
        if k == "start":
            print(f"  screen {f.get('screen_fps')} fps, scale {f.get('scale')}")

    frames = [(t, f) for t, k, f in ev if k == "frame"]
    periods = [b[0] - a[0] for a, b in zip(frames, frames[1:])]
    period = st.median(periods) if periods else 1 / 60
    print(f"\nDisplay frames: median period {period * 1000:.2f} ms ({1 / period:.0f} Hz)")

    # Drags: from the first finger down to the last finger up.
    drags, down, start = [], set(), None
    for t, k, f in ev:
        if k != "touch":
            continue
        if f["phase"] == "down":
            if not down:
                start = t
            down.add(f["id"])
        elif f["phase"] == "up":
            down.discard(f["id"])
            if not down and start is not None:
                drags.append((start, t))
                start = None
    moving = lambda t: any(a <= t <= b for a, b in drags)
    print(f"Drags: {len(drags)}")
    for t, k, f in ev:
        if k in ("monitors", "picture"):
            print(f"  {t:.3f} {k}: " + " ".join(f"{a}={b}" for a, b in f.items()))

    # Touch delivery.
    print("\nTouch delivery (moved samples):")
    moved = [(t, f) for t, k, f in ev if k == "touch" and f["phase"] == "moved"]
    summary("sensed to arrived", [(t - float(f["ts"])) * 1000 for t, f in moved], " ms")
    gaps = [(b[0] - a[0]) * 1000 for a, b in zip(moved, moved[1:]) if b[0] - a[0] < 0.25]
    summary("between arrivals", gaps, " ms")
    late = [g for g in gaps if g > 1.5 * period * 1000]
    print(f"  arrivals more than 1.5 frames apart: {len(late)}")
    print(f"  samples gathered per event: {dict(sorted(Counter(int(f['coalesced']) for _, f in moved).items()))}")

    # Steps: the finger's step before each move, and what the pointer did.
    print("\nSteps (finger step to steered step, points):")
    last_xy, finger_since, gains, flips_told = {}, 0.0, [], []
    for t, k, f in ev:
        if k == "touch":
            xy = (float(f["x"]), float(f["y"]))
            if f["phase"] == "moved" and f["id"] in last_xy:
                px, py = last_xy[f["id"]]
                finger_since += ((xy[0] - px) ** 2 + (xy[1] - py) ** 2) ** 0.5
            last_xy[f["id"]] = xy
        elif k == "move":
            steered = (float(f["dx"]) ** 2 + float(f["dy"]) ** 2) ** 0.5
            if finger_since > 0.05:
                gains.append(steered / finger_since)
            finger_since = 0.0
            if "tx" in f:
                sw, sh = float(f["sw"]), float(f["sh"])
                jump = (
                    ((float(f["tx"]) - float(f["bx"])) * sw) ** 2
                    + ((float(f["ty"]) - float(f["by"])) * sh) ** 2
                ) ** 0.5
                flips_told.append((t, jump))
    summary("gain (steered / finger)", gains)
    swings = [abs(b - a) / max(a, 1e-6) for a, b in zip(gains, gains[1:])]
    summary("gain change step to step (fraction)", swings)
    print(f"  steps whose gain changed by more than 25%: {sum(s > 0.25 for s in swings)}")
    print(f"\nRestarts from the computer's word (a step that started where the computer said): {len(flips_told)}")
    for t, jump in flips_told[:20]:
        print(f"  {t:.3f}: jumped {jump:.1f} pt from this device's place{'  (in a drag)' if moving(t) else ''}")
    heard = [(t, f) for t, k, f in ev if k == "heard"]
    in_drag = [h for h in heard if moving(h[0])]
    print(f"Datagrams heard from the computer: {len(heard)} ({len(in_drag)} during drags)")
    for t, f in in_drag[:10]:
        print(f"  {t:.3f}: seq {f['seq']} shown {f['shown']} at {float(f['x']):.4f},{float(f['y']):.4f}")
    clamps = [
        (t, f)
        for t, k, f in ev
        if k == "move" and "wx" in f
        and (abs(float(f["wx"]) - float(f["px"])) > 1e-5 or abs(float(f["wy"]) - float(f["py"])) > 1e-5)
    ]
    print(f"Steps held by the picture's edge (wanted beyond 0..1): {len(clamps)}")
    for t, f in clamps[:10]:
        print(f"  {t:.3f}: wanted {float(f['wx']):.4f},{float(f['wy']):.4f} got {float(f['px']):.4f},{float(f['py']):.4f}")

    # Local and remote flips in what was drawn.
    places = [(t, f) for t, k, f in ev if k == "place"]
    flips = []
    for a, b in zip(places, places[1:]):
        if a[1]["src"] != b[1]["src"]:
            d = ((float(b[1]["x"]) - float(a[1]["x"])) ** 2 + (float(b[1]["y"]) - float(a[1]["y"])) ** 2) ** 0.5
            flips.append((b[0], a[1]["src"], b[1]["src"], d))
    print(f"\nDrawn source flips (local and remote): {len(flips)}")
    for t, was, now, d in flips[:30]:
        print(f"  {t:.3f}: {was} -> {now}, jumped {d:.1f} pt{'  (in a drag)' if moving(t) else ''}")
    remotes = [(t, f) for t, k, f in ev if k == "remote"]
    print(f"Changes in the computer's word: {len(remotes)} ({sum(moving(t) for t, _ in remotes)} in drags)")

    # Per display frame while a finger moved.
    print("\nPer display frame while dragging:")
    lands, cursor_steps, finger_steps, ratio, empty_run, longest_empty = [], [], [], [], 0, 0
    pi = ti = 0
    prev_cursor = prev_finger = None
    anim = 0
    rows = []
    last_set = None
    for (t0, f0), (t1, _) in zip(frames, frames[1:]):
        # The layer drawn somewhere it was never set: neither where it was
        # set at the last frame (committed since) nor where it is set now
        # (a move made this frame, not yet committed). An animation.
        if "cx" in f0:
            set_now = (float(f0["cx"]), float(f0["cy"]))
            shown = (float(f0["sx"]), float(f0["sy"]))
            far = lambda a: a is None or abs(a[0] - shown[0]) + abs(a[1] - shown[1]) > 0.01
            if far(set_now) and far(last_set) and last_set is not None:
                anim += 1
            last_set = set_now
        n, cursor, finger = 0, prev_cursor, prev_finger
        while pi < len(places) and places[pi][0] < t1:
            if places[pi][0] >= t0:
                n += 1
                cursor = (float(places[pi][1]["x"]), float(places[pi][1]["y"]))
            pi += 1
        while ti < len(moved) and moved[ti][0] < t1:
            if moved[ti][0] >= t0:
                finger = (float(moved[ti][1]["x"]), float(moved[ti][1]["y"]))
            ti += 1
        if moving(t0) and moving(t1):
            lands.append(n)
            empty_run = empty_run + 1 if n == 0 else 0
            longest_empty = max(longest_empty, empty_run)
            if cursor and prev_cursor and finger and prev_finger:
                c = ((cursor[0] - prev_cursor[0]) ** 2 + (cursor[1] - prev_cursor[1]) ** 2) ** 0.5
                g = ((finger[0] - prev_finger[0]) ** 2 + (finger[1] - prev_finger[1]) ** 2) ** 0.5
                cursor_steps.append(c)
                finger_steps.append(g)
                if g > 0.5:
                    ratio.append(c / g)
                rows.append((t0, n, g, c))
        prev_cursor, prev_finger = cursor, finger
    print(f"  cursor moves landing per frame: {dict(sorted(Counter(lands).items()))}")
    print(f"  longest run of frames with no cursor move: {longest_empty}")
    summary("finger step per frame", finger_steps, " pt")
    summary("cursor step per frame", cursor_steps, " pt")
    summary("cursor / finger per frame", ratio)
    if len(cursor_steps) > 2:
        # Unevenness: how far each frame's step is from its neighbors' mean.
        def wobble(s):
            return [abs(s[i] - (s[i - 1] + s[i + 1]) / 2) for i in range(1, len(s) - 1)]

        summary("cursor step wobble (vs neighbors)", wobble(cursor_steps), " pt")
        summary("finger step wobble (vs neighbors)", wobble(finger_steps), " pt")
    print(f"  frames where the layer was drawn where it was never set (animating): {anim}")
    on_picture(ev, frames, places, moved, moving)
    stroke_starts(ev, frames, places, drags)
    long_frames = [(a[0], (b[0] - a[0]) * 1000) for a, b in zip(frames, frames[1:]) if b[0] - a[0] > 1.5 * period]
    print(f"  frame gaps over 1.5 periods: {len(long_frames)} ({sum(moving(t) for t, _ in long_frames)} in drags)")
    for t, ms in long_frames[:10]:
        print(f"    {t:.3f}: {ms:.1f} ms")
    locked(ev, moving)
    if show_frames:
        print("\n  time        moves  finger_pt  cursor_pt")
        for t, n, g, c in rows:
            print(f"  {t:.4f}  {n:5d}  {g:9.2f}  {c:9.2f}")


def on_picture(ev, frames, places, moved, moving):
    """The pointer's step each frame across the picture (fractions times the
    picture's drawn size, so a view following the pointer does not count),
    in frames where the finger moved: how evenly it goes."""
    size = {}
    for t, k, f in ev:
        if k == "move":
            size[t] = (float(f["sw"]), float(f["sh"]))
    sizes = sorted(size.items())
    steps, finger_moved = [], []
    pi = ti = si = 0
    sw = sh = None
    prev = None
    for (t0, _), (t1, _) in zip(frames, frames[1:]):
        at, n = None, 0
        while pi < len(places) and places[pi][0] < t1:
            if places[pi][0] >= t0 or at is None:
                at = (float(places[pi][1]["fx"]), float(places[pi][1]["fy"]))
            pi += 1
        while ti < len(moved) and moved[ti][0] < t1:
            if moved[ti][0] >= t0:
                n += 1
            ti += 1
        while si < len(sizes) and sizes[si][0] < t1:
            sw, sh = sizes[si][1]
            si += 1
        if at is not None and prev is not None and sw and moving(t0):
            steps.append((((at[0] - prev[0]) * sw) ** 2 + ((at[1] - prev[1]) * sh) ** 2) ** 0.5)
            finger_moved.append(n > 0)
        if at is not None:
            prev = at
    idx = [i for i in range(1, len(steps) - 1) if finger_moved[i - 1] and finger_moved[i] and finger_moved[i + 1]]
    print("\nOn the picture, frames where the finger moved (a view following the pointer not counted):")
    summary("pointer step per frame", [steps[i] for i in idx], " pt")
    print(f"  frames with no step: {sum(steps[i] < 1e-6 for i in idx)} of {len(idx)}")
    summary("step wobble (vs neighbors)", [abs(steps[i] - (steps[i - 1] + steps[i + 1]) / 2) for i in idx], " pt")
    import math
    summary(
        "step to step change |ln ratio|",
        [abs(math.log(steps[i] / steps[i - 1])) for i in idx if steps[i] > 0.5 and steps[i - 1] > 0.5],
    )


def stroke_starts(ev, frames, places, drags):
    """Each stroke's first frames: the largest step the drawn pointer took
    across the picture in the 50 ms after the stroke's first move, against
    the stroke's usual step over the 200 ms after that. Near 1, the stroke
    starts as it goes on; well above it, it starts with a hop."""
    moves = [(t, f) for t, k, f in ev if k == "move"]
    ratios = []
    for a, b in drags:
        first = next(((t, f) for t, f in moves if a <= t <= b), None)
        if first is None:
            continue
        sw, sh = float(first[1]["sw"]), float(first[1]["sh"])

        def steps(t0, t1):
            seq = [(float(f["fx"]), float(f["fy"])) for t, f in places if t0 <= t <= t1]
            return [(((q[0] - p[0]) * sw) ** 2 + ((q[1] - p[1]) * sh) ** 2) ** 0.5 for p, q in zip(seq, seq[1:])]

        head = steps(first[0] - 0.02, first[0] + 0.05)
        rest = [s for s in steps(first[0] + 0.05, min(b, first[0] + 0.25)) if s > 0]
        if head and rest:
            ratios.append(max(head) / st.median(rest))
    print("\nStroke starts (largest drawn step in the first 50 ms, over the stroke's median step after):")
    summary("start hop", ratios)


def locked(ev, moving, window=0.1, min_pt=12.0):
    """Stretches where the finger steered one way and the drawn pointer
    stayed put or went back: in 100 ms windows, the steered points against
    the drawn pointer's movement across the picture (fractions times the
    picture's shown size, so a view following the pointer does not count)."""
    print("\nLocked stretches (steered >= 12 pt one way, drawn pointer went < 25% of it):")
    moves = [(t, f) for t, k, f in ev if k == "move"]
    places = [(t, f) for t, k, f in ev if k == "place"]
    found, i = [], 0
    while i < len(moves):
        t0 = moves[i][0]
        group = []
        while i < len(moves) and moves[i][0] < t0 + window:
            group.append(moves[i])
            i += 1
        if not moving(t0):
            continue
        sx = sum(float(f["dx"]) for _, f in group)
        sy = sum(float(f["dy"]) for _, f in group)
        size = (sx * sx + sy * sy) ** 0.5
        if size < min_pt:
            continue
        sw, sh = float(group[-1][1]["sw"]), float(group[-1][1]["sh"])
        before = [p for p in places if p[0] < t0]
        after = [p for p in places if p[0] <= group[-1][0] + 0.001]
        if not before or not after:
            continue
        a, b = before[-1][1], after[-1][1]
        ax = (float(b["fx"]) - float(a["fx"])) * sw
        ay = (float(b["fy"]) - float(a["fy"])) * sh
        along = (ax * sx + ay * sy) / size
        if along < 0.25 * size:
            why = []
            if any("tx" in f for _, f in group):
                why.append("restarted from the computer's word")
            if any(abs(float(f["wx"]) - float(f["px"])) > 1e-5 or abs(float(f["wy"]) - float(f["py"])) > 1e-5 for _, f in group if "wx" in f):
                px, py = float(group[-1][1]["px"]), float(group[-1][1]["py"])
                why.append(edge_reason(shown_monitors(ev, t0), (px, py), (sx / sw, sy / sh)))
            if any(f["src"] == "remote" for t, f in places if t0 <= t <= group[-1][0] + 0.001):
                why.append("drawn from the computer's word")
            found.append((t0, size, along, float(b["fx"]), float(b["fy"]), why or ["unexplained"]))
    print(f"  {len(found)} windows")
    print("  by reason: " + ", ".join(f"{n} {r}" for r, n in Counter(", ".join(w) for *_, w in found).most_common()))
    for t, size, along, fx, fy, why in found[:30]:
        print(f"  {t:.3f}: steered {size:.0f} pt, drawn moved {along:+.0f} pt along it, at {fx:.3f},{fy:.3f}: {', '.join(why)}")


def shown_monitors(ev, t):
    """What the picture showed at `t`: whether every monitor, and each
    monitor's place in the all-monitors picture, as fractions of it."""
    line = None
    for te, k, f in ev:
        if te > t:
            break
        if k == "monitors":
            line = f
    if line is None:
        return None
    rects = []
    for entry in line.get("list", "").split(";"):
        if "@" not in entry:
            continue
        x, y, wh = entry.rsplit("@", 1)[1].split(",")
        w, h = wh.split("x")
        rects.append((float(x), float(y), float(w), float(h)))
    return line.get("all") == "1", rects


def edge_reason(shown, at, way):
    """Why a step was held where it was. With one monitor shown, the
    picture's edge is that monitor's: the pointer stays on it. With every
    monitor shown, a held step is fine where no monitor lies on past the
    pointer the way it was steered (the desk's edge), and a lock-out where
    one does."""
    if shown is None or not shown[0]:
        return "held at the edge of the monitor shown"
    n = (way[0] ** 2 + way[1] ** 2) ** 0.5 or 1.0
    for k in (0.005, 0.02, 0.05):
        x, y = at[0] + way[0] / n * k, at[1] + way[1] / n * k
        if any(rx <= x < rx + rw and ry <= y < ry + rh for rx, ry, rw, rh in shown[1]):
            return "HELD SHORT OF A MONITOR (lock-out)"
    return "held at the desk's edge (no monitor that way)"


if __name__ == "__main__":
    main()
