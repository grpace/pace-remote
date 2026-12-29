#!/usr/bin/env python3
"""Makes the store listings' pictures from captures of the apps.

    scripts/store-pictures/build.py                 every set
    scripts/store-pictures/build.py app-store-iphone google-play-phone
    scripts/store-pictures/build.py --final         refuse a missing or stand-in capture
    scripts/store-pictures/build.py --list          print the captures to take, and stop

sets.json says everything: each set's size, each panel's words and where
each capture sits. A set is laid out as one wide strip over one drawn
coast (landscape.py), then cut into panels, so the land and a device may
run on from one panel into the next.

A capture is looked for in captures/ (the real ones, committed), then
where its "standin" in sets.json points, then in --standins. One that is
nowhere is drawn as a labeled blank, so a set can be judged before every
capture exists.

Needs Chromium (CHROMIUM names one; otherwise the one on the PATH, or
Playwright's in ~/.cache/ms-playwright) and Pillow. Writes
target/store-pictures/<set>/NN-name.png, each the store's exact size
with no alpha channel, and <set>.png, a contact sheet.
"""

import argparse
import concurrent.futures
import glob
import html
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from urllib.parse import quote

from PIL import Image, ImageDraw, ImageFont

import landscape

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
FONTS = ROOT / "brand" / "fonts"

# A drawn device, as shares of its short side: bezel, corner. Nothing on
# them is any maker's own (no sensor housing, button or switch), which is
# what Apple asks of a generic device in marketing.
FRAMES = {
    "phone": (0.030, 0.150),
    "tablet": (0.030, 0.062),
    "computer": (0.016, 0.026),
}
# With no frame a capture is a plain screen: its corner alone.
CARDS = {"phone": 0.085, "tablet": 0.030, "computer": 0.016}


def chromium():
    named = os.environ.get("CHROMIUM")
    if named:
        return named
    for name in ("chromium", "chromium-browser", "google-chrome", "chrome"):
        if shutil.which(name):
            return shutil.which(name)
    found = sorted(glob.glob(os.path.expanduser("~/.cache/ms-playwright/chromium*/*/chrome*")))
    found = [f for f in found if os.access(f, os.X_OK) and os.path.isfile(f)]
    if not found:
        sys.exit("store-pictures: no Chromium found; set CHROMIUM to one")
    return found[-1]


def find_capture(key, spec, standins):
    """(path, how) for a capture: 'real', 'standin' or (None, 'missing')."""
    for ext in ("png", "jpg", "webp"):
        real = HERE / "captures" / f"{key}.{ext}"
        if real.exists():
            return real, "real"
    if spec.get("standin"):
        path = ROOT / spec["standin"]
        if path.exists():
            return path, "standin"
    for ext in ("png", "jpg", "webp"):
        path = Path(standins) / f"{key}.{ext}"
        if path.exists():
            return path, "standin"
    return None, "missing"


def url(path):
    return "file://" + quote(str(path))


def shot_html(shot, panel_w, panel_h, framed, captures, found):
    """One capture, in a drawn device or as a plain screen."""
    key = shot["capture"]
    spec = captures[key]
    cw, ch = spec["size"]
    kind = shot["kind"]
    outer_w = shot["w"] * panel_w
    path, how = found[key]
    if path:
        inner = f'<img src="{url(path)}" alt="">'
    else:
        inner = f'<div class="blank"><b>{html.escape(key)}</b><span>{cw} x {ch}</span></div>'
    if framed:
        bezel_share, corner_share = FRAMES[kind]
        # The bezel and corner go by the device's short side.
        if cw <= ch:
            bezel = outer_w * bezel_share
        else:
            bezel = outer_w * bezel_share * ch / cw
        screen_w = outer_w - 2 * bezel
        screen_h = screen_w * ch / cw
        outer_h = screen_h + 2 * bezel
        corner = min(outer_w, outer_h) * corner_share
        style = (f"width:{outer_w:.1f}px;height:{outer_h:.1f}px;padding:{bezel:.1f}px;"
                 f"border-radius:{corner:.1f}px;--in:{max(corner - bezel, 4):.1f}px")
        cls = f"dev {kind}"
    else:
        outer_h = outer_w * ch / cw
        corner = min(outer_w, outer_h) * CARDS[kind]
        style = f"width:{outer_w:.1f}px;height:{outer_h:.1f}px;--in:{corner:.1f}px"
        cls = "dev card"
    left = shot["x"] * panel_w - outer_w / 2
    if "bottom" in shot:
        top = shot["bottom"] * panel_h - outer_h
    else:
        top = shot["top"] * panel_h
    extra = ""
    if kind == "computer" and framed and shot.get("stand", True):
        # A monitor's neck and foot, under the screen.
        neck_w, neck_h, foot_w, foot_h = outer_w * 0.09, outer_w * 0.075, outer_w * 0.30, outer_w * 0.016
        extra = (f'<i class="neck" style="left:{left + outer_w / 2 - neck_w / 2:.1f}px;top:{top + outer_h - 2:.1f}px;'
                 f'width:{neck_w:.1f}px;height:{neck_h:.1f}px"></i>'
                 f'<i class="foot" style="left:{left + outer_w / 2 - foot_w / 2:.1f}px;top:{top + outer_h + neck_h - 2:.1f}px;'
                 f'width:{foot_w:.1f}px;height:{foot_h:.1f}px;border-radius:{foot_h / 2:.1f}px {foot_h / 2:.1f}px 2px 2px"></i>')
    return (f'{extra}<div class="{cls}" style="left:{left:.1f}px;top:{top:.1f}px;{style};z-index:{shot.get("z", 1)}">'
            f'<div class="glass">{inner}</div></div>')


def set_html(name, spec, captures, found):
    w, h = spec["size"]
    panels = spec["panels"]
    n = len(panels)
    unit = w / 1000
    land = spec.get("land", {})
    svg = landscape.svg(n * w, h, unit, horizon=land.get("horizon", 0.8), sun=land.get("sun", 1.5),
                        seed=land.get("seed", 7), light=land.get("light"), dusk=land.get("dusk", 0.0))
    typ = spec["type"]
    framed = spec.get("frames", True)
    parts = []
    for k, panel in enumerate(panels):
        shots = []
        # A capture may lie across this panel from the one before it.
        for j in range(max(0, k - 2), k + 1):
            for shot in panels[j].get("shots", []):
                if j + shot.get("span", 1) > k:
                    moved = dict(shot, x=shot["x"] + j - k)
                    shots.append(shot_html(moved, w, h, framed, captures, found))
        t = dict(typ, **panel.get("text", {}))
        lines = "<br>".join(html.escape(line) for line in panel["headline"])
        note = f'<p class="note">{html.escape(panel["note"])}</p>' if panel.get("note") else ""
        mark = f'<img class="mark" src="{url(ROOT / "brand/logo/wordmark-on-dark.svg")}" alt="">' if panel.get("wordmark") else ""
        words = (f'<div class="words {t.get("align", "left")}" style="left:{t["x"] * w:.1f}px;top:{t["y"] * h:.1f}px;'
                 f'width:{(1 - 2 * t["x"]) * w:.1f}px;--size:{t["size"] * w:.1f}px;--note:{t["note"] * w:.1f}px">'
                 f"{mark}<h1>{lines}</h1>{note}</div>")
        parts.append(f'<section style="left:{k * w}px;width:{w}px;height:{h}px">{"".join(shots)}{words}</section>')
    css = (HERE / "panel.css").read_text().replace("FONTS", url(FONTS))
    return (f'<!doctype html><meta charset="utf-8"><title>{html.escape(name)}</title><style>{css}'
            f":root{{--w:{w}px;--h:{h}px;--u:{unit}px}}</style>"
            f'<body><div id="strip" style="width:{n * w}px;height:{h}px">{svg}{"".join(parts)}</div>')


def render(chrome, page, k, w, h, out):
    """Panel k of a set's strip, as an opaque PNG of exactly w by h."""
    one = page.with_name(f"panel-{k}.html")
    one.write_text(page.read_text().replace('<div id="strip" style="', f'<div id="strip" style="transform:translateX({-k * w}px);'))
    subprocess.run([chrome, "--headless", "--no-sandbox", "--hide-scrollbars", "--force-device-scale-factor=1",
                    f"--window-size={w},{h}", f"--screenshot={out}", url(one)], check=True, capture_output=True)
    one.unlink()
    picture = Image.open(out).convert("RGB")
    if picture.size != (w, h):
        sys.exit(f"store-pictures: {out} came out {picture.size}, not {w} x {h}")
    picture.save(out, optimize=True)


def sheet(name, spec, files, out):
    """A contact sheet: the set in rows, and its first three small, as a
    search result shows them."""
    w, h = spec["size"]
    face = FONTS / "static" / "HostGrotesk-Medium.ttf"
    font = ImageFont.truetype(str(face), 26) if face.exists() else ImageFont.load_default()
    upright = h > w
    row_h, per_row, small_w = (760, 8, 150) if upright else (430, 4, 300)
    if w > 3 * h // 2 and len(files) == 1:
        row_h = h
    gap, pad, label = 20, 40, 60
    pictures = [Image.open(f) for f in files]
    big = [p.resize((round(w * row_h / h), row_h), Image.LANCZOS) for p in pictures]
    rows = [big[i:i + per_row] for i in range(0, len(big), per_row)]
    small = [p.resize((small_w, round(h * small_w / w)), Image.LANCZOS) for p in pictures[:3]] if len(files) > 1 else []
    width = max(max(sum(p.width for p in row) + gap * (len(row) - 1) for row in rows), 900) + 2 * pad
    height = pad + label + len(rows) * (row_h + gap) + (label + small[0].height if small else 0) + pad
    page = Image.new("RGB", (width, height), "#F9F8F6")
    draw = ImageDraw.Draw(page)
    count = f"{len(files)} pictures" if len(files) > 1 else "1 picture"
    draw.text((pad, pad), f"{spec['store']}: {spec['title']}   {w} x {h}   {count}", fill="#171716", font=font)
    y = pad + label
    for row in rows:
        x = pad
        for p in row:
            page.paste(p, (x, y))
            x += p.width + gap
        y += row_h + gap
    if small:
        draw.text((pad, y), "The first three at a search result's size", fill="#65635E", font=font)
        x = pad
        for p in small:
            page.paste(p, (x, y + label - 12))
            x += p.width + 10
    page.save(out, optimize=True)


def expand(sets):
    """A set that says "like" is another set at its own size, with its own captures."""
    for name, spec in sets.items():
        if "like" in spec:
            base = json.loads(json.dumps(sets[spec["like"]]).replace(spec["swap"][0], spec["swap"][1]))
            base.update({k: v for k, v in spec.items() if k not in ("like", "swap")})
            sets[name] = base
    return sets


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("sets", nargs="*", help="the sets to make (default: all)")
    ap.add_argument("--out", default=str(ROOT / "target" / "store-pictures"))
    ap.add_argument("--standins", default=str(ROOT / "target" / "store-pictures" / "standins"),
                    help="a folder of stand-in captures, laid out as captures/ is")
    ap.add_argument("--final", action="store_true", help="fail unless every capture is a real one")
    ap.add_argument("--list", action="store_true", help="print the captures to take, as Markdown")
    args = ap.parse_args()

    manifest = json.loads((HERE / "sets.json").read_text())
    captures = manifest["captures"]
    sets = expand(manifest["sets"])
    found = {key: find_capture(key, spec, args.standins) for key, spec in captures.items()}

    if args.list:
        print("| File | Device | Size | Theme | Now | The scene to stage |\n|---|---|---|---|---|---|")
        for key, spec in captures.items():
            print(f"| `captures/{key}.png` | {spec['device']} | {spec['size'][0]}×{spec['size'][1]} | {spec['theme']} | {found[key][1]} | {spec['scene']} |")
        return

    wanted = args.sets or list(sets)
    for name in wanted:
        if name not in sets:
            sys.exit(f"store-pictures: no set called {name}; sets.json has {', '.join(sets)}")
    used = {shot["capture"] for name in wanted for panel in sets[name]["panels"] for shot in panel.get("shots", [])}
    for key in sorted(used):
        path, how = found[key]
        if how == "real":
            size = Image.open(path).size
            if list(size) != captures[key]["size"]:
                sys.exit(f"store-pictures: {path} is {size[0]} x {size[1]}; sets.json wants {captures[key]['size']}")
    short = sorted(key for key in used if found[key][1] != "real")
    if args.final and short:
        sys.exit("store-pictures: --final needs a real capture for each of:\n  " + "\n  ".join(f"captures/{k}.png ({found[k][1]})" for k in short))

    chrome = chromium()
    out = Path(args.out)
    for name in wanted:
        spec = sets[name]
        w, h = spec["size"]
        folder = out / name
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.glob("*.png"):
            old.unlink()
        page = folder / "set.html"
        page.write_text(set_html(name, spec, captures, found))
        files = [folder / f"{k + 1:02d}-{panel['name']}.png" for k, panel in enumerate(spec["panels"])]
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            list(pool.map(lambda kf: render(chrome, page, kf[0], w, h, kf[1]), enumerate(files)))
        page.unlink()
        (folder / "alt-text.md").write_text("".join(
            f"{f.name}: {panel['alt']}\n" for f, panel in zip(files, spec["panels"])))
        sheet(name, spec, files, out / f"{name}.png")
        print(f"{name}: {len(files)} of {w} x {h} in {folder}")
    if short:
        print("stand-in or missing captures (the set is not final):\n  " + "\n  ".join(f"{k} ({found[k][1]})" for k in short))


if __name__ == "__main__":
    main()
