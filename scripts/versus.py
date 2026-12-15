#!/usr/bin/env python3
"""Reads what scripts/versus.sh recorded and turns it into numbers.

    versus.py run DIR            one run: prints its result as JSON
    versus.py quality DIR PACE_SCENE ASSETS SCENE
                                 scores the frames saved off the client's
                                 display against the host's (writes
                                 quality.json in DIR)
    versus.py table DIR          every run under DIR: summary.json and a
                                 table, one row a run
    versus.py report DIR...      a Markdown table over scenario folders:
                                 the median of the runs and their range
    versus.py game DIR...        what streaming cost the game load
                                 (--scene game): each product beside
                                 the game alone, as a Markdown table

Times come from pace-scope's log (scope.csv): when each new timecode
appeared on the client's display, and from run.json: when the client was
started, the measured window, the outage. Standard library only.
"""
import glob
import json
import os
import re
import statistics
import subprocess
import sys


def pct(values, p):
    if not values:
        return None
    s = sorted(values)
    k = (len(s) - 1) * p
    lo = int(k)
    hi = min(lo + 1, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def full_time(beacon, now):
    """The beacon's 32-bit millisecond clock, put back on the full one."""
    t = (int(now) & ~0xFFFFFFFF) | beacon
    if t > now + (1 << 31):
        t -= 1 << 32
    return t


def read_scope(path):
    frames, clicks, meta = [], [], {}
    with open(path) as fh:
        for line in fh:
            p = line.strip().split(",")
            if p[0] == "f":
                sent, reply = float(p[1]), float(p[2])
                frames.append({
                    "seen": (sent + reply) / 2,
                    "rtt": reply - sent,
                    "beacon": int(p[3]),
                    "id": None if p[4] == "-" else int(p[4]),
                    "toggle": p[5] == "1",
                })
            elif p[0] == "c":
                clicks.append(float(p[1]))
            elif p[0] == "g":
                meta["grabs"] = int(p[1])
                meta["grab_seconds"] = float(p[2])
                meta["grab_gap_us"] = {"p50": int(p[3]), "p99": int(p[4]), "max": int(p[5])}
    return frames, clicks, meta


def summary(values, digits=1):
    if not values:
        return None
    return {
        "n": len(values),
        "p50": round(pct(values, 0.5), digits),
        "p95": round(pct(values, 0.95), digits),
        "p99": round(pct(values, 0.99), digits),
        "max": round(max(values), digits),
    }


def relay_rates(path, t0, t1):
    """Mean kbit/s each way over [t0, t1], from pace-relay's log."""
    down, up = [], []
    pat = re.compile(r"^(\d+) down (\d+) kbit/s.*?; up (\d+) kbit/s")
    try:
        with open(path) as fh:
            for line in fh:
                m = pat.match(line)
                if m and t0 <= int(m.group(1)) <= t1:
                    down.append(int(m.group(2)))
                    up.append(int(m.group(3)))
    except FileNotFoundError:
        pass
    mean = lambda v: round(sum(v) / len(v)) if v else None
    return mean(down), mean(up)


def relay_back(path, cut):
    """When pace-relay ended the outage that began at about `cut` (Unix
    ms), from its log's settings lines."""
    down = None
    try:
        with open(path) as fh:
            for line in fh:
                m = re.match(r"^(\d+) settings: .*?outage: (true|false)", line)
                if not m or int(m.group(1)) < cut - 200:
                    continue
                if m.group(2) == "true":
                    down = int(m.group(1))
                elif down is not None:
                    return int(m.group(1))
    except FileNotFoundError:
        pass
    return None


def gpu_use(path, pids):
    """Mean encoder and decoder use (percent of the GPU's) by these PIDs,
    from `nvidia-smi pmon -s u`."""
    enc, dec, sm = [], [], []
    try:
        with open(path) as fh:
            rows = [l.split() for l in fh if l.strip() and not l.startswith("#")]
    except FileNotFoundError:
        return None
    by_sample = {}
    for r in rows:
        if len(r) < 7 or not r[1].isdigit():
            continue
        if int(r[1]) not in pids:
            continue
        num = lambda v: 0.0 if v == "-" else float(v)
        by_sample.setdefault(int(r[1]), []).append((num(r[3]), num(r[5]), num(r[6])))
    out = {}
    for pid, samples in by_sample.items():
        out[pid] = {
            "sm": round(statistics.mean(s[0] for s in samples), 1),
            "enc": round(statistics.mean(s[1] for s in samples), 1),
            "dec": round(statistics.mean(s[2] for s in samples), 1),
        }
    return out


def game_frames(path, t0, t1):
    """The game's frame times (ms) within [t0, t1] (Unix ms), from the
    log scripts/frametime.c writes: one Unix time in microseconds a frame."""
    try:
        with open(path) as fh:
            times = [int(l) / 1000 for l in fh if l.strip()]
    except FileNotFoundError:
        return None
    shown = [t for t in times if t0 <= t <= t1]
    if len(shown) < 2:
        return None
    gaps = [b - a for a, b in zip(shown, shown[1:])]
    med = pct(gaps, 0.5)
    lows = sorted(gaps)[-max(1, len(gaps) // 100):]
    return {
        "fps": round((len(shown) - 1) / ((shown[-1] - shown[0]) / 1000), 1),
        "frame_ms": summary(gaps, 2),
        # The frame rate of the slowest 1% of frames, as game benchmarks
        # report it, and the frames that took more than twice the median.
        "low1_fps": round(1000 / statistics.mean(lows), 1),
        "spikes": sum(g > 2 * med for g in gaps),
    }


def read_snapshot(path):
    """A snapshot versus.sh took: the time, each CPU's busy and total
    jiffies, and the user+system jiffies of each process and thread
    listed, by name."""
    snap = {"cpus": {}, "procs": {}, "threads": {}}
    try:
        lines = open(path).read().splitlines()
    except FileNotFoundError:
        return None
    for line in lines:
        if line.startswith("# time "):
            snap["time"] = int(line.split()[2])
        elif line.startswith("cpu"):
            p = line.split()
            v = [int(x) for x in p[1:]]
            idle = v[3] + v[4]
            snap["cpus"][p[0]] = (sum(v[:8]) - idle, sum(v[:8]))
        elif line.startswith(("proc ", "thread ")):
            kind, rest = line.split(" ", 1)
            if ")" not in rest:
                continue
            name = rest[rest.index("(") + 1:rest.rindex(")")]
            f = rest[rest.rindex(")") + 2:].split()
            pid = int(rest.split(" ", 1)[0])
            # utime and stime are fields 14 and 15 of stat; f starts at 3.
            used = int(f[11]) + int(f[12])
            snap["procs" if kind == "proc" else "threads"][pid] = (name, used)
    return snap


def cpu_use(d):
    """Percent of a core: each CPU, the host's threads (summed by name),
    and the display server, KWin and the game, over the window."""
    a = read_snapshot(os.path.join(d, "cpu-start.txt"))
    b = read_snapshot(os.path.join(d, "cpu-end.txt"))
    if not a or not b or "time" not in a or "time" not in b:
        return None
    secs = (b["time"] - a["time"]) / 1000
    hz = os.sysconf("SC_CLK_TCK")
    cores = {}
    for name, (busy1, total1) in b["cpus"].items():
        busy0, total0 = a["cpus"].get(name, (busy1, total1))
        if total1 > total0:
            cores[name] = round(100 * (busy1 - busy0) / (total1 - total0), 1)
    def used(kind):
        out = {}
        for pid, (name, j1) in b[kind].items():
            if pid in a[kind]:
                pct_core = 100 * (j1 - a[kind][pid][1]) / hz / secs
                out[name] = round(out.get(name, 0) + pct_core, 1)
        return out
    threads = {k: v for k, v in sorted(used("threads").items(), key=lambda kv: -kv[1]) if v > 0}
    return {"cores": cores, "threads": threads, "procs": used("procs")}


def dmon_use(path):
    """Means over the window of `nvidia-smi dmon -s puct`: power, the
    engines' busy percent, clocks and PCIe MB/s each way."""
    try:
        lines = open(path).read().splitlines()
    except FileNotFoundError:
        return None
    head = None
    rows = []
    for line in lines:
        if line.startswith("# gpu"):
            head = line[1:].split()
        elif head and line.strip() and not line.startswith("#"):
            p = line.split()
            if len(p) == len(head):
                rows.append(dict(zip(head, p)))
    if not rows:
        return None
    out = {}
    for key, name in (("pwr", "power_w"), ("sm", "sm"), ("mem", "mem"), ("enc", "enc"),
                      ("dec", "dec"), ("pclk", "clock_mhz"), ("rxpci", "pcie_rx_mbs"),
                      ("txpci", "pcie_tx_mbs")):
        vals = [float(r[key]) for r in rows if key in r and r[key] not in ("-", "")]
        if vals:
            out[name] = round(statistics.mean(vals), 1)
    return out


def vram_mb(path, pid):
    """The GPU memory (MB) process `pid` held, from `nvidia-smi pmon -s m`."""
    try:
        for line in open(path):
            p = line.split()
            if len(p) >= 4 and not line.startswith("#") and p[1] == str(pid) and p[3] != "-":
                return int(p[3])
    except (FileNotFoundError, ValueError):
        pass
    return None


def run(d):
    meta = json.load(open(os.path.join(d, "run.json")))
    if meta["product"] == "none" or not os.path.exists(os.path.join(d, "scope.csv")):
        frames, clicks, scope = [], [], {}
    else:
        frames, clicks, scope = read_scope(os.path.join(d, "scope.csv"))
    t0, t1 = meta["t_window_ms"], meta["t_end_ms"]
    fps = meta["fps"]
    res = {k: meta[k] for k in ("product", "run", "scene", "size", "fps", "link", "outage_s",
                                "decode", "codec", "bitrate_kbps", "rival_bitrate_kbps", "vsync", "client_display", "load_start", "load_end")}
    for k in ("host_display", "host_capture", "game_quality", "game_fps", "pin_host", "pin_client", "variant_env"):
        if k in meta:
            res[k] = meta[k]
    res["instrument"] = scope

    # Time to the first picture: the client started, the strip on its screen.
    res["first_picture_ms"] = round(frames[0]["seen"] - meta["t_client_ms"]) if frames else None

    # Within the measured window, leaving out the outage and the second
    # after it, which the recovery number covers.
    cut, back = meta.get("t_cut_ms"), meta.get("t_back_ms")
    def in_window(t):
        if not (t0 <= t <= t1):
            return False
        return not (cut and cut <= t <= back + 1000)
    win = [f for f in frames if in_window(f["seen"])]

    # Only a new timecode is a latency sample: a change of the scene's
    # strip or of the toggle alone shows an old one.
    lat = [f["seen"] - full_time(f["beacon"], f["seen"])
           for prev, f in zip(win, win[1:]) if f["beacon"] != prev["beacon"]]
    res["latency_ms"] = summary(lat)

    # Pacing: the time between new pictures on the client's screen.
    gaps = [b["seen"] - a["seen"] for a, b in zip(win, win[1:])
            if in_window(a["seen"]) and b["seen"] - a["seen"] < 1000]
    nominal = 1000 / fps
    pacing = summary(gaps, 2)
    if pacing:
        secs = (t1 - t0) / 1000 - ((back - cut) / 1000 + 1 if cut else 0)
        pacing["fps"] = round(len(win) / secs, 1)
        pacing["stdev"] = round(statistics.pstdev(gaps), 2)
        pacing["late"] = sum(g > 1.5 * nominal for g in gaps)
        pacing["early"] = sum(g < 0.5 * nominal for g in gaps)
    res["pacing_ms"] = pacing
    # Scene frames: how many the client's screen skipped or showed twice.
    ids = [f["id"] for f in win if f["id"] is not None]
    if meta["scene"] not in ("typing", "pauses") and len(ids) > 1:
        steps = [b - a for a, b in zip(ids, ids[1:])]
        res["scene_frames"] = {
            "shown": len(ids),
            "repeated": sum(s == 0 for s in steps),
            "skipped": sum(max(s - 1, 0) for s in steps if s > 0),
        }

    # Clicks: from the click to the first picture with the toggle flipped.
    reacts = []
    for c in clicks:
        if not (t0 <= c <= t1):
            continue
        before = [f for f in frames if f["seen"] <= c]
        if not before:
            continue
        state = before[-1]["toggle"]
        after = next((f for f in frames if f["seen"] > c and f["toggle"] != state), None)
        if after and after["seen"] - c < 1000:
            reacts.append(after["seen"] - c)
    res["click_ms"] = summary(reacts)

    # Recovery: the link back, to the first picture drawn after it. The
    # relay reads its control file a moment after the script writes it, so
    # the link's return is the relay's own log line, not the script's.
    if cut:
        back = relay_back(os.path.join(d, "relay.log"), cut) or back
        first = next((f for f in frames if f["seen"] > back
                      and full_time(f["beacon"], f["seen"]) >= back), None)
        res["recovery_ms"] = round(first["seen"] - back) if first else None
        res["outage_actual_ms"] = back - cut

    # A step in the link: how long until the host sent three quarters of
    # the new rate (or of its cap, if lower), from its rate trace, whose
    # lines start with Unix milliseconds.
    step = meta.get("t_step_ms")
    if step:
        m = re.search(r"rate=(\d+)", meta.get("step", ""))
        aim = 0.75 * min(int(m.group(1)) if m else meta["bitrate_kbps"], meta["bitrate_kbps"])
        used, before = None, []
        try:
            with open(os.path.join(d, "rate.trace")) as fh:
                for line in fh:
                    p = line.split()
                    sent = next((int(w[5:]) for w in p if w.startswith("sent=")), None)
                    if sent is None:
                        continue
                    if int(p[0]) < step:
                        before.append(sent)
                    elif sent >= aim and used is None:
                        used = int(p[0]) - step
        except FileNotFoundError:
            pass
        res["step"] = {"to": meta.get("step"), "used_after_ms": used,
                       "sent_before_kbps": round(statistics.mean(before[-30:])) if before else None}
        lat_after = [f["seen"] - full_time(f["beacon"], f["seen"])
                     for prev, f in zip(win, win[1:])
                     if f["beacon"] != prev["beacon"] and f["seen"] >= step]
        lat_before = [f["seen"] - full_time(f["beacon"], f["seen"])
                      for prev, f in zip(win, win[1:])
                      if f["beacon"] != prev["beacon"] and f["seen"] < step]
        res["step"]["latency_before_ms"] = summary(lat_before)
        res["step"]["latency_after_ms"] = summary(lat_after)

    # A change of scene: the second before it and the second after, as the
    # client's screen showed them.
    switch = meta.get("t_switch_ms")
    if switch:
        def second(a, b):
            shown = [f for f in frames if a <= f["seen"] < b]
            lat = [f["seen"] - full_time(f["beacon"], f["seen"])
                   for prev, f in zip(shown, shown[1:]) if f["beacon"] != prev["beacon"]]
            gaps = [y["seen"] - x["seen"] for x, y in zip(shown, shown[1:])]
            return {"latency_ms": summary(lat), "pictures": len(shown),
                    "longest_gap_ms": round(max(gaps), 1) if gaps else None}
        res["switch"] = {"to": meta.get("switch"),
                         "before": second(switch - 1000, switch),
                         "after": second(switch, switch + 1000),
                         "then": second(switch + 1000, switch + 3000)}

    down, up = relay_rates(os.path.join(d, "relay.log"), t0, t1)
    res["wire_kbps"] = {"down": down, "up": up}
    span = (t1 - t0) / 1000
    res["cpu_percent"] = {
        "host": round(100 * meta["host_cpu_s"] / span, 1),
        "client": round(100 * meta["client_cpu_s"] / span, 1),
    }
    gpu = gpu_use(os.path.join(d, "gpu.txt"), {meta["host_pid"], meta["client_pid"]}) or {}
    res["gpu"] = {
        "host": gpu.get(meta["host_pid"]),
        "client": gpu.get(meta["client_pid"]),
    }
    qpath = os.path.join(d, "quality.json")
    if os.path.exists(qpath):
        res["quality"] = json.load(open(qpath))
    if meta.get("scene") == "game":
        own = os.path.join(d, "game-frames.log")
        res["game"] = game_frames(own if os.path.exists(own) else
                                  os.path.join(os.path.dirname(os.path.normpath(d)), "game-frames.log"), t0, t1)
    res["cpu"] = cpu_use(d)
    res["gpu_all"] = dmon_use(os.path.join(d, "dmon.txt"))
    res["host_vram_mb"] = vram_mb(os.path.join(d, "vram.txt"), meta["host_pid"])
    print(json.dumps(res, indent=1))


def quality(d, scene_bin, assets, scene):
    """SSIM, PSNR and VMAF of the frames saved off the client's display
    against the same scene frames rendered as the host showed them. The
    two strips at the top (the beacon and the frame number) are cropped
    out: they differ by design."""
    w, h = (int(v) for v in open(os.path.join(assets, "screen.size")).read().split("x"))
    dumps = sorted(glob.glob(os.path.join(d, "frames", "*.bgra")))
    if not dumps:
        return
    got = os.path.join(d, "frames", "got.raw")
    ref = os.path.join(d, "frames", "ref.raw")
    with open(got, "wb") as g, open(ref, "wb") as r:
        for path in dumps:
            n = int(os.path.basename(path).split(".")[0])
            tmp = os.path.join(d, "frames", "one.ref")
            subprocess.run([scene_bin, "--scene", scene, "--assets", assets,
                            "--render", str(n), "--out", tmp], check=True)
            g.write(open(path, "rb").read())
            r.write(open(tmp, "rb").read())
            os.remove(tmp)
    crop = f"crop={w}:{h - 64}:0:64"
    def ffmpeg(lavfi):
        cmd = ["ffmpeg", "-hide_banner", "-nostats",
               "-f", "rawvideo", "-pix_fmt", "bgra", "-s", f"{w}x{h}", "-i", got,
               "-f", "rawvideo", "-pix_fmt", "bgra", "-s", f"{w}x{h}", "-i", ref,
               "-lavfi", lavfi, "-f", "null", "-"]
        return subprocess.run(cmd, capture_output=True, text=True).stderr
    stats = os.path.join(d, "frames", "ssim.txt")
    psnr_stats = os.path.join(d, "frames", "psnr.txt")
    log = ffmpeg(f"[0]{crop},format=yuv420p[a];[1]{crop},format=yuv420p[b];[a][b]ssim=stats_file={stats};"
                 f"[0]{crop},format=yuv420p[c];[1]{crop},format=yuv420p[e];[c][e]psnr=stats_file={psnr_stats}")
    out = {"frames": len(dumps)}
    m = re.search(r"SSIM .*All:([0-9.]+)", log)
    if m:
        out["ssim"] = round(float(m.group(1)), 4)
    # Each frame's, in the order saved: the worst picture, and the spread.
    try:
        per = [float(re.search(r"All:([0-9.]+)", l).group(1)) for l in open(stats) if "All:" in l]
    except (OSError, AttributeError):
        per = []
    if per:
        out["ssim_min"] = round(min(per), 4)
        out["ssim_p10"] = round(pct(per, 0.10), 4)
        out["ssim_frames"] = [round(v, 4) for v in per]
    m = re.search(r"PSNR .*average:([0-9.inf]+)", log)
    if m:
        out["psnr_db"] = round(float(m.group(1)), 2) if m.group(1) != "inf" else None
    # Each frame's too: one bad picture moves the average by decibels.
    try:
        out["psnr_frames"] = [round(float(re.search(r"psnr_avg:([0-9.]+|inf)", l).group(1)), 2)
                              for l in open(psnr_stats) if "psnr_avg:" in l]
    except (OSError, AttributeError, ValueError):
        pass
    log = ffmpeg(f"[0]{crop},format=yuv420p[a];[1]{crop},format=yuv420p[b];[a][b]libvmaf=n_threads=4")
    m = re.search(r"VMAF score: ([0-9.]+)", log)
    if m:
        out["vmaf"] = round(float(m.group(1)), 2)
    json.dump(out, open(os.path.join(d, "quality.json"), "w"))
    # The frames are large; the scores are what is kept.
    for path in dumps + [got, ref, stats, psnr_stats]:
        if os.path.exists(path):
            os.remove(path)


def table(d):
    results = []
    for path in sorted(glob.glob(os.path.join(d, "*", "result.json"))):
        try:
            results.append(json.load(open(path)))
        except json.JSONDecodeError:
            pass
    json.dump(results, open(os.path.join(d, "summary.json"), "w"), indent=1)
    def g(r, *keys):
        for k in keys:
            r = r.get(k) if isinstance(r, dict) else None
        return r
    cols = [
        ("load", lambda r: r["load_start"]),
        ("first ms", lambda r: r["first_picture_ms"]),
        ("lat p50", lambda r: g(r, "latency_ms", "p50")),
        ("p95", lambda r: g(r, "latency_ms", "p95")),
        ("p99", lambda r: g(r, "latency_ms", "p99")),
        ("max", lambda r: g(r, "latency_ms", "max")),
        ("fps", lambda r: g(r, "pacing_ms", "fps")),
        ("gap p99", lambda r: g(r, "pacing_ms", "p99")),
        ("late", lambda r: g(r, "pacing_ms", "late")),
        ("click p50", lambda r: g(r, "click_ms", "p50")),
        ("recover", lambda r: r.get("recovery_ms")),
        ("step used ms", lambda r: g(r, "step", "used_after_ms")),
        ("Mb/s", lambda r: g(r, "wire_kbps", "down") and round(g(r, "wire_kbps", "down") / 1000, 2)),
        ("SSIM", lambda r: g(r, "quality", "ssim")),
        ("worst", lambda r: g(r, "quality", "ssim_min")),
        ("VMAF", lambda r: g(r, "quality", "vmaf")),
        ("host cpu%", lambda r: g(r, "cpu_percent", "host")),
        ("client cpu%", lambda r: g(r, "cpu_percent", "client")),
    ]
    head = ["product", "run"] + [c[0] for c in cols]
    print(" | ".join(head))
    for r in results:
        row = [r["product"], str(r["run"])]
        for _, f in cols:
            try:
                v = f(r)
            except (KeyError, TypeError):
                v = None
            row.append("" if v is None else str(v))
        print(" | ".join(row))


def report(dirs):
    """A Markdown table over several scenario folders: for each number, the
    median of the runs, with their range when they differ."""
    def g(r, *keys):
        for k in keys:
            r = r.get(k) if isinstance(r, dict) else None
        return r
    cols = [
        ("Load", lambda r: r["load_start"], 1),
        ("Screen to screen p50", lambda r: g(r, "latency_ms", "p50"), 1),
        ("p95", lambda r: g(r, "latency_ms", "p95"), 1),
        ("p99", lambda r: g(r, "latency_ms", "p99"), 1),
        ("Worst", lambda r: g(r, "latency_ms", "max"), 0),
        ("Pictures/s", lambda r: g(r, "pacing_ms", "fps"), 1),
        ("Gap p99", lambda r: g(r, "pacing_ms", "p99"), 1),
        ("First picture, s", lambda r: r["first_picture_ms"] and r["first_picture_ms"] / 1000, 1),
        ("Click p50", lambda r: g(r, "click_ms", "p50"), 1),
        ("Back after outage, ms", lambda r: r.get("recovery_ms"), 0),
        ("New rate used after, ms", lambda r: g(r, "step", "used_after_ms"), 0),
        ("Mb/s on the wire", lambda r: g(r, "wire_kbps", "down") and g(r, "wire_kbps", "down") / 1000, 1),
        ("SSIM", lambda r: g(r, "quality", "ssim"), 3),
        ("Worst SSIM", lambda r: g(r, "quality", "ssim_min"), 3),
        ("VMAF", lambda r: g(r, "quality", "vmaf"), 1),
        ("Host CPU %", lambda r: g(r, "cpu_percent", "host"), 0),
        ("Client CPU %", lambda r: g(r, "cpu_percent", "client"), 0),
        ("NVENC %", lambda r: g(r, "gpu", "host", "enc"), 0),
        ("Decoder %", lambda r: g(r, "gpu", "client", "dec"), 0),
    ]
    rows = []
    used = [False] * len(cols)
    for d in dirs:
        results = []
        for path in sorted(glob.glob(os.path.join(d, "*", "result.json"))):
            results.append(json.load(open(path)))
        for prod in ("pace", "sunshine"):
            rs = [r for r in results if r["product"] == prod]
            if not rs:
                continue
            cells = []
            for i, (_, f, digits) in enumerate(cols):
                vals = []
                for r in rs:
                    try:
                        v = f(r)
                    except (KeyError, TypeError):
                        v = None
                    if v is not None:
                        vals.append(v)
                if not vals:
                    cells.append("")
                    continue
                used[i] = True
                fmt = lambda v: f"{v:.{digits}f}"
                med = fmt(statistics.median(vals))
                lo, hi = fmt(min(vals)), fmt(max(vals))
                cells.append(med if lo == hi or len(vals) < 2 else f"{med} ({lo} to {hi})")
            rows.append((os.path.basename(os.path.normpath(d)), prod, len(rs), cells))
    keep = [i for i, u in enumerate(used) if u]
    print("| Scenario | Product | Runs | " + " | ".join(cols[i][0] for i in keep) + " |")
    print("|---|---|---|" + "---|" * len(keep))
    for name, prod, n, cells in rows:
        label = "This project" if prod == "pace" else "Sunshine + Moonlight"
        print(f"| {name} | {label} | {n} | " + " | ".join(cells[i] for i in keep) + " |")


def game(dirs):
    """What streaming cost the game load: for each scenario folder, the
    game alone and each product, the median of their runs (with the
    range), and the change from the game alone."""
    def g(r, *keys):
        for k in keys:
            r = r.get(k) if isinstance(r, dict) else None
        return r
    def host_cpu(r):
        # The host's own CPU, and what its capture asks of the display
        # server (the X server reads the screen back for it), KWin and the
        # game are in their own columns.
        return g(r, "cpu_percent", "host") if r["product"] != "none" else 0
    def proc(name):
        def f(r):
            procs = g(r, "cpu", "procs") or {}
            vals = [v for k, v in procs.items() if k.startswith(name)]
            return sum(vals) if vals else None
        return f
    def all_cores(r):
        cores = g(r, "cpu", "cores") or {}
        return cores.get("cpu")
    cols = [
        ("Game fps", lambda r: g(r, "game", "fps"), 1),
        ("Frame p50 ms", lambda r: g(r, "game", "frame_ms", "p50"), 2),
        ("p99", lambda r: g(r, "game", "frame_ms", "p99"), 2),
        ("Worst", lambda r: g(r, "game", "frame_ms", "max"), 1),
        ("1% low fps", lambda r: g(r, "game", "low1_fps"), 1),
        ("Spikes", lambda r: g(r, "game", "spikes"), 0),
        ("Host CPU %", host_cpu, 0),
        ("Display server CPU %", proc("Xwayland"), 0),
        ("KWin CPU %", proc("kwin"), 0),
        ("PipeWire CPU %", proc("pipewire"), 0),
        ("Game CPU %", proc("heaven"), 0),
        ("All CPUs %", all_cores, 1),
        ("GPU 3D %", lambda r: g(r, "gpu_all", "sm"), 0),
        ("Memory ctl %", lambda r: g(r, "gpu_all", "mem"), 0),
        ("NVENC %", lambda r: g(r, "gpu_all", "enc"), 0),
        ("PCIe in MB/s", lambda r: g(r, "gpu_all", "pcie_rx_mbs"), 0),
        ("PCIe out MB/s", lambda r: g(r, "gpu_all", "pcie_tx_mbs"), 0),
        ("Watts", lambda r: g(r, "gpu_all", "power_w"), 0),
        ("Host GPU memory MB", lambda r: r.get("host_vram_mb"), 0),
        ("Latency p50", lambda r: g(r, "latency_ms", "p50"), 1),
        ("p99", lambda r: g(r, "latency_ms", "p99"), 1),
        ("Pictures/s", lambda r: g(r, "pacing_ms", "fps"), 1),
        ("Load", lambda r: r["load_start"], 1),
    ]
    labels = {"none": "Game alone", "pace": "This project", "sunshine": "Sunshine + Moonlight"}
    print("| Scenario | Streamed by | Runs | " + " | ".join(c[0] for c in cols) + " |")
    print("|---|---|---|" + "---|" * len(cols))
    for d in dirs:
        results = []
        for path in sorted(glob.glob(os.path.join(d, "*", "result.json"))):
            results.append(json.load(open(path)))
        alone = {}
        variants = sorted({r["product"] for r in results if r["product"].startswith("pace-")})
        for prod in ["none", "pace"] + variants + ["sunshine"]:
            rs = [r for r in results if r["product"] == prod]
            if not rs:
                continue
            cells = []
            for i, (name, f, digits) in enumerate(cols):
                vals = []
                for r in rs:
                    try:
                        v = f(r)
                    except (KeyError, TypeError):
                        v = None
                    if v is not None:
                        vals.append(v)
                if not vals:
                    cells.append("")
                    continue
                med = statistics.median(vals)
                fmt = lambda v: f"{v:.{digits}f}"
                cell = fmt(med)
                if len(vals) > 1 and fmt(min(vals)) != fmt(max(vals)):
                    cell += f" ({fmt(min(vals))} to {fmt(max(vals))})"
                if prod == "none":
                    alone[i] = med
                elif i < 2 and alone.get(i):
                    # Each run beside the game alone in the same round:
                    # what else used the machine moves both alike.
                    pairs = []
                    for r in rs:
                        base = next((x for x in results if x["product"] == "none"
                                     and x["run"] == r["run"]), None)
                        try:
                            v, b0 = f(r), f(base) if base else None
                        except (KeyError, TypeError):
                            v, b0 = None, None
                        if v is not None and b0:
                            pairs.append(100 * (v - b0) / b0)
                    if pairs:
                        cell += f", {statistics.median(pairs):+.1f}% beside it"
                cells.append(cell)
            name = os.path.basename(os.path.normpath(d))
            label = labels.get(prod, f"This project, {prod[5:]}")
            print(f"| {name} | {label} | {len(rs)} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(0)
    cmd = sys.argv[1]
    if cmd == "run":
        run(sys.argv[2])
    elif cmd == "quality":
        quality(*sys.argv[2:6])
    elif cmd == "table":
        table(sys.argv[2])
    elif cmd == "report":
        report(sys.argv[2:])
    elif cmd == "game":
        game(sys.argv[2:])
