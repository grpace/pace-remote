#!/usr/bin/env python3
"""Writes the example home folder scripts/picture-desktop.sh shows.

Everything in it is made up: a garden plan, invoices, recipes, a budget, a
trip plan page for the browser, and photos that are drawn landscapes. The
wallpaper is drawn here too, so nothing in the picture comes from this
machine or from anyone else.

    home.py OUT --size 1920x1080 [--layout photos]
    home.py OUT --title-bars FOLDER --name NAME --scale 1.5
        makes NAME of a window manager's theme, its pictures drawn larger
"""

import argparse
import io
import math
import os
import random
import zipfile

from PIL import Image, ImageChops, ImageDraw, ImageFilter

TEXT = {
    "Documents/Garden Plan.txt": """Garden Plan

Spring
- Start tomatoes indoors in March
- Move the herbs to the south bed
- Order seed potatoes

Summer
- Mulch the raised beds
- Stake the climbing beans

This week
""",
    "Documents/Notes.txt": """Notes

- Call about the roof gutters on Thursday
- Library books are due on the 3rd
- Ask Sam for the bread recipe
""",
    "Documents/Reading List.md": """# Reading List

- The Overstory
- A Psalm for the Wild-Built
- The Soul of a New Machine
- Braiding Sweetgrass
""",
    "Documents/Recipes/Tomato Soup.md": """# Tomato Soup

- 1 kg ripe tomatoes
- 1 onion, 2 cloves garlic
- 500 ml stock, a little cream

Roast the tomatoes, soften the onion, blend everything, season.
""",
    "Documents/Recipes/Sourdough Notes.txt": """Sourdough notes

Feed the starter at 20:00, mix at 08:00.
75% water, 2% salt. Bake at 250 C, lid on for 20 min.
""",
    "Documents/Recipes/Weeknight Curry.md": """# Weeknight Curry

Chickpeas, spinach, coconut milk, curry paste. 25 minutes.
""",
}

PLAN_PAGE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Trip to the Coast</title>
<style>
  :root { --ink: #18202e; --soft: #5d6677; --line: #e3e6ec; --sea: #1f6f8b; --paper: #f6f7f9; }
  * { box-sizing: border-box; }
  body { margin: 0; font: 15px/1.55 Inter, "Noto Sans", sans-serif; color: var(--ink); background: var(--paper); }
  header { display: flex; align-items: center; gap: 30px; padding: 14px 40px; background: #fff;
           border-bottom: 1px solid var(--line); }
  header b { font-size: 17px; letter-spacing: -0.01em; }
  header b span { color: var(--sea); }
  nav { display: flex; gap: 22px; color: var(--soft); }
  nav .on { color: var(--ink); font-weight: 600; }
  header .who { margin-left: auto; width: 30px; height: 30px; border-radius: 50%;
                background: linear-gradient(135deg, #6aa5c0, #2f5f7a); }
  .hero { position: relative; height: 330px; background: url("hero.jpg") center 62% / cover; }
  .hero div { position: absolute; left: 40px; bottom: 30px; color: #fff;
              text-shadow: 0 2px 14px rgba(0, 0, 0, 0.35); }
  .hero h1 { margin: 0; font-size: 44px; line-height: 1.1; letter-spacing: -0.02em; }
  .hero p { margin: 8px 0 0; font-size: 17px; opacity: 0.95; }
  main { display: grid; grid-template-columns: 1.6fr 1fr; gap: 28px; padding: 28px 40px 48px; }
  .card { background: #fff; border: 1px solid var(--line); border-radius: 14px; padding: 20px 22px; }
  h2 { font-size: 17px; margin: 0 0 14px; }
  .day { display: grid; grid-template-columns: 74px 1fr; gap: 14px; padding: 12px 0;
         border-top: 1px solid var(--line); }
  .day:first-of-type { border-top: none; padding-top: 0; }
  .day b { display: block; font-size: 15px; }
  .day small { color: var(--soft); }
  .day ul { margin: 0; padding: 0; list-style: none; }
  .day li { margin: 2px 0; }
  .day li span { display: inline-block; width: 50px; color: var(--soft); font-variant-numeric: tabular-nums; }
  .places { display: grid; grid-template-columns: repeat(3, 1fr); gap: 12px; margin-top: 18px; }
  .places figure { margin: 0; }
  .places img { width: 100%; aspect-ratio: 3 / 2; object-fit: cover; border-radius: 10px; display: block; }
  .places figcaption { font-size: 13px; color: var(--soft); margin-top: 6px; }
  aside { display: grid; gap: 20px; align-content: start; }
  .wx { display: grid; grid-template-columns: repeat(3, 1fr); text-align: center; gap: 8px; }
  .wx i { display: block; width: 30px; height: 30px; margin: 6px auto; border-radius: 50%; background: #f4c24d; }
  .wx i.c { background: radial-gradient(circle at 60% 40%, #f4c24d 0 40%, transparent 41%),
                    radial-gradient(ellipse at 40% 70%, #c9d3df 0 55%, transparent 56%); }
  .wx b { font-size: 18px; }
  .wx small { display: block; color: var(--soft); }
  .check label { display: flex; gap: 10px; align-items: center; padding: 5px 0; }
  .check input { width: 16px; height: 16px; accent-color: var(--sea); }
  .check .done { color: var(--soft); text-decoration: line-through; }
</style>
</head>
<body>
<header><b>Trip to the <span>Coast</span></b>
<nav><span class="on">Plan</span><span>Map</span><span>Packing</span><span>Budget</span></nav><i class="who"></i></header>
<div class="hero"><div><h1>Three days on the coast</h1><p>Jun 12&ndash;14 &middot; 2 people &middot; 340 km</p></div></div>
<main>
<section class="card"><h2>Itinerary</h2>
<div class="day"><div><b>Fri</b><small>Jun 12</small></div><ul>
<li><span>08:30</span>Leave, coffee on the way</li><li><span>13:00</span>Lunch in the harbor town</li>
<li><span>17:30</span>Walk out to Lighthouse Point</li></ul></div>
<div class="day"><div><b>Sat</b><small>Jun 13</small></div><ul>
<li><span>07:00</span>Low tide: the pools at North Cove</li><li><span>11:00</span>Ridge Trail loop, 9 km</li>
<li><span>19:00</span>Dinner, then sunset from the bluff</li></ul></div>
<div class="day"><div><b>Sun</b><small>Jun 14</small></div><ul>
<li><span>09:00</span>Farmers market</li><li><span>12:00</span>Drive home by the inland road</li></ul></div>
<div class="places">
<figure><img src="lighthouse-point.jpg" alt=""><figcaption>Lighthouse Point</figcaption></figure>
<figure><img src="north-cove.jpg" alt=""><figcaption>North Cove</figcaption></figure>
<figure><img src="ridge-trail.jpg" alt=""><figcaption>Ridge Trail</figcaption></figure></div>
</section>
<aside>
<section class="card"><h2>Weather</h2><div class="wx">
<div><small>Fri</small><i></i><b>21&deg;</b><small>Sunny</small></div>
<div><small>Sat</small><i class="c"></i><b>18&deg;</b><small>Some cloud</small></div>
<div><small>Sun</small><i></i><b>22&deg;</b><small>Sunny</small></div></div></section>
<section class="card check"><h2>Packing</h2>
<label class="done"><input type="checkbox" checked>Rain jackets</label>
<label class="done"><input type="checkbox" checked>Walking shoes</label>
<label class="done"><input type="checkbox" checked>Tide table</label>
<label><input type="checkbox">Camera and charger</label>
<label><input type="checkbox">Picnic blanket</label>
<label><input type="checkbox">Binoculars</label></section>
</aside>
</main>
</body>
</html>
"""

PHOTOS_PAGE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Photos</title>
<style>
  :root { --ink: #16211f; --soft: #64716d; --line: #e2e7e4; --paper: #fbfcfb; }
  * { box-sizing: border-box; }
  body { margin: 0; font: 15px/1.5 Inter, "Noto Sans", sans-serif; color: var(--ink); background: var(--paper); }
  header { display: flex; align-items: center; gap: 28px; padding: 14px 32px; border-bottom: 1px solid var(--line); }
  header b { font-size: 17px; }
  nav { display: flex; gap: 22px; color: var(--soft); }
  nav .on { color: var(--ink); font-weight: 600; }
  main { padding: 26px 32px; }
  h1 { font-size: 28px; line-height: 1.2; letter-spacing: -0.02em; margin: 0; }
  p { margin: 4px 0 20px; color: var(--soft); }
  .grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; }
  .grid img { width: 100%; height: 100%; min-height: 0; object-fit: cover; border-radius: 10px; display: block; }
  .grid .big { grid-column: span 2; grid-row: span 2; }
  .grid img:not(.big) { aspect-ratio: 3 / 2; }
</style>
</head>
<body>
<header><b>Photos</b><nav><span class="on">Library</span><span>Albums</span><span>Places</span></nav></header>
<main><h1>Up on the Ridge</h1><p>May 23 &middot; 9 photos</p>
<div class="grid"><img class="big" src="Ridge Trail.jpg" alt=""><img src="Morning Fog.jpg" alt=""><img src="Meadow.jpg" alt="">
<img src="North Cove.jpg" alt=""><img src="Early Light.jpg" alt=""><img src="Pine Slope.jpg" alt=""><img src="Last Light.jpg" alt="">
<img src="Lookout.jpg" alt=""><img src="Lighthouse Point.jpg" alt=""></div></main>
</body>
</html>
"""


def pdf(title: str, lines: list[str]) -> bytes:
    """A small, valid one-page PDF."""
    text = "BT /F1 18 Tf 72 720 Td (" + title + ") Tj ET\n"
    y = 690
    for line in lines:
        text += f"BT /F1 12 Tf 72 {y} Td ({line}) Tj ET\n"
        y -= 18
    objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        "/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        f"<< /Length {len(text)} >>\nstream\n{text}endstream",
    ]
    out = io.BytesIO()
    out.write(b"%PDF-1.4\n")
    offsets = []
    for i, body in enumerate(objs, 1):
        offsets.append(out.tell())
        out.write(f"{i} 0 obj\n{body}\nendobj\n".encode())
    xref = out.tell()
    out.write(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode())
    for off in offsets:
        out.write(f"{off:010d} 00000 n \n".encode())
    out.write(f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    return out.getvalue()


def ods() -> bytes:
    """A spreadsheet file a file manager knows by its contents."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        z.writestr("mimetype", "application/vnd.oasis.opendocument.spreadsheet",
                   compress_type=zipfile.ZIP_STORED)
        z.writestr("META-INF/manifest.xml",
                   '<?xml version="1.0" encoding="UTF-8"?>\n'
                   '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">'
                   '<manifest:file-entry manifest:full-path="/" '
                   'manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>'
                   "</manifest:manifest>")
    return out.getvalue()


def lerp(a, b, t):
    return tuple(int(x + (y - x) * t) for x, y in zip(a, b))

PALETTES = {
    "dawn":  dict(sky=[(58, 66, 120), (238, 160, 150), (252, 214, 170)], sun=(255, 236, 200), sunpos=(0.68, 0.50),
                  far=(196, 150, 170), near=(52, 44, 78), sea=[(232, 170, 160), (70, 70, 112)]),
    "day":   dict(sky=[(70, 130, 200), (150, 196, 232), (222, 236, 244)], sun=(255, 250, 235), sunpos=(0.25, 0.18),
                  far=(150, 180, 200), near=(38, 78, 62), sea=[(110, 170, 200), (24, 74, 104)]),
    "dusk":  dict(sky=[(30, 34, 74), (176, 90, 110), (246, 170, 100)], sun=(255, 210, 150), sunpos=(0.40, 0.56),
                  far=(150, 92, 118), near=(26, 22, 44), sea=[(220, 140, 110), (34, 32, 66)]),
    "fog":   dict(sky=[(150, 170, 186), (204, 214, 220), (230, 234, 236)], sun=(250, 250, 246), sunpos=(0.75, 0.30),
                  far=(176, 192, 202), near=(58, 80, 86), sea=None),
}

def ridge(w, base, amp, rnd, rough):
    ph = [rnd.uniform(0, 6.28) for _ in range(4)]
    fr = [rnd.uniform(0.8, 1.4), rnd.uniform(2, 3.5), rnd.uniform(5, 8), rnd.uniform(11, 17)]
    pts, walk = [], 0.0
    for x in range(0, w + 8, 8):
        u = x / w
        walk = walk * 0.9 + rnd.uniform(-1, 1) * rough
        y = sum(math.sin(u * f * 6.28 + p) / (i + 1) ** 1.3 for i, (f, p) in enumerate(zip(fr, ph)))
        pts.append((x, base - amp * y - walk))
    return pts

def landscape(size, name, seed, sea=True, layers=5):
    p = PALETTES[name]; rnd = random.Random(seed)
    w, h = size
    img = Image.new("RGB", size); d = ImageDraw.Draw(img)
    hz = int(h * (0.62 if sea and p["sea"] else 0.70))
    s0, s1, s2 = p["sky"]
    for y in range(hz + 40):
        t = y / hz
        c = lerp(s0, s1, min(1, t / 0.6)) if t < 0.6 else lerp(s1, s2, min(1, (t - 0.6) / 0.4))
        d.line([(0, y), (w, y)], fill=c)
    # sun and its glow
    sx, sy = int(p["sunpos"][0] * w), int(p["sunpos"][1] * h)
    q = 8
    glow = Image.new("L", (w // q, h // q), 0); g = ImageDraw.Draw(glow)
    r = h * 0.30 / q; g.ellipse([sx / q - r, sy / q - r, sx / q + r, sy / q + r], fill=110)
    glow = glow.filter(ImageFilter.GaussianBlur(h * 0.12 / q)).resize(size, Image.BICUBIC)
    img = Image.composite(Image.new("RGB", size, p["sun"]), img, glow)
    d = ImageDraw.Draw(img)
    rs = int(h * 0.045); d.ellipse([sx - rs, sy - rs, sx + rs, sy + rs], fill=p["sun"])
    # water
    if sea and p["sea"]:
        a, b = p["sea"]
        for y in range(hz, h):
            d.line([(0, y), (w, y)], fill=lerp(a, b, ((y - hz) / (h - hz)) ** 0.7))
        for k in range(70):
            y = hz + int((h - hz) * (k / 70) ** 1.6) + 2
            half = int(w * 0.02 + rnd.uniform(0, w * 0.06) * (1 - k / 90))
            x = sx + rnd.randint(-int(w * 0.03), int(w * 0.03))
            d.line([(x - half, y), (x + half, y)], fill=lerp(p["sun"], a, 0.25 + k / 120), width=max(1, h // 400))
    # ridges, far to near; on the coast they stop short of the right edge
    for i in range(layers):
        t = i / (layers - 1)
        col = lerp(p["far"], p["near"], t ** 0.9)
        base = hz - h * 0.16 + h * 0.10 * t if not sea else hz - h * 0.04 + h * 0.07 * t
        amp = h * (0.05 + 0.05 * t)
        pts = ridge(w, base, amp, rnd, h * 0.004 * (1 + 2 * t))
        if sea and p["sea"]:
            cut = w * (0.55 - 0.08 * i)
            pts = [(x, y + max(0, (x - cut) / w) * h * 0.9) for x, y in pts]
            bottom = hz + int(h * 0.02 * i) if i < layers - 1 else h
            if i == layers - 1:
                pts = [(x, y + h * 0.10) for x, y in pts]
            poly = pts + [(w, bottom), (0, bottom)]
        else:
            poly = pts + [(w, h), (0, h)]
        layer = Image.new("RGB", size, col); m = Image.new("L", size, 0)
        ImageDraw.Draw(m).polygon(poly, fill=255)
        if sea and p["sea"] and i < layers - 1:
            ImageDraw.Draw(m).rectangle([0, bottom, w, h], fill=0)
        img = Image.composite(layer, img, m.filter(ImageFilter.GaussianBlur(max(0.6, 2.5 * (1 - t)))))
    noise = Image.effect_noise(size, 18).convert("RGB")
    img = Image.blend(img, ImageChops.overlay(img, noise), 0.16)
    return img.filter(ImageFilter.GaussianBlur(0.6))


def title_bars(source: str, out: str, scale: float) -> None:
    """The window manager's theme in `source` with its title bars `scale`
    times as large: they are pictures, so no setting of its own does it."""
    os.makedirs(out, exist_ok=True)
    for name in os.listdir(source):
        path, to = os.path.join(source, name), os.path.join(out, name)
        if name.endswith(".png"):
            img = Image.open(path).convert("RGBA")
            size = [max(1, round(n * scale)) for n in img.size]
            img.resize(size, Image.LANCZOS).save(to)
        elif name == "themerc":
            with open(path) as f, open(to, "w") as t:
                for line in f:
                    key, _, value = line.strip().partition("=")
                    if key.startswith(("button_", "title_horizontal", "title_vertical", "frame_border")):
                        line = f"{key}={round(int(value) * scale)}\n"
                    t.write(line)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--size", default="1920x1080")
    ap.add_argument("--layout", default="browse")
    ap.add_argument("--title-bars")
    ap.add_argument("--name")
    ap.add_argument("--scale", type=float, default=1.0)
    args = ap.parse_args()
    out = args.out
    if args.title_bars:
        title_bars(args.title_bars, os.path.join(out, ".themes", args.name, "xfwm4"), args.scale)
        return
    w, h = (int(n) for n in args.size.split("x"))
    at = lambda *p: os.path.join(out, *p)  # noqa: E731

    for d in ["Desktop", "Documents/Invoices", "Documents/Recipes", "Documents/Trip to the Coast",
              "Downloads", "Music", "Pictures", "Videos", ".local/share/backgrounds"]:
        os.makedirs(at(d), exist_ok=True)
    for path, body in TEXT.items():
        with open(at(path), "w") as f:
            f.write(body)
    for n, (month, total) in enumerate([("September", "1,240.00"), ("October", "980.00"),
                                         ("November", "1,415.00")], 31):
        with open(at(f"Documents/Invoices/Invoice 2026-0{n}.pdf"), "wb") as f:
            f.write(pdf(f"Invoice 2026-0{n}", [f"Garden design, {month}", f"Total: {total}"]))
    trip = pdf("Trip to the Coast", ["Fri: Lighthouse Point", "Sat: North Cove, Ridge Trail"])
    for path in ["Documents/Trip to the Coast.pdf", "Desktop/Trip to the Coast.pdf"]:
        with open(at(path), "wb") as f:
            f.write(trip)
    for path in ["Documents/Budget 2026.ods", "Desktop/Budget 2026.ods"]:
        with open(at(path), "wb") as f:
            f.write(ods())

    # The photos: (file, palette, seed, sea)
    photos = [("Lighthouse Point.jpg", "dawn", 3, True), ("North Cove.jpg", "day", 4, True),
              ("Harbor at Dusk.jpg", "dusk", 5, True), ("Morning Fog.jpg", "fog", 6, False),
              ("Ridge Trail.jpg", "day", 8, False), ("Last Light.jpg", "dusk", 7, False)]
    drawn = {}
    for name, palette, seed, sea in photos:
        drawn[name] = landscape((1500, 1000), palette, seed, sea=sea)
        drawn[name].save(at("Pictures", name), quality=88)
    drawn["Lighthouse Point.jpg"].save(at("Desktop/Lighthouse Point.jpg"), quality=88)
    page = at("Documents/Trip to the Coast")
    with open(os.path.join(page, "plan.html"), "w") as f:
        f.write(PLAN_PAGE)
    landscape((1800, 900), "day", 11, sea=True).save(os.path.join(page, "hero.jpg"), quality=88)
    for name, file in [("Lighthouse Point.jpg", "lighthouse-point.jpg"),
                       ("North Cove.jpg", "north-cove.jpg"), ("Ridge Trail.jpg", "ridge-trail.jpg")]:
        drawn[name].resize((600, 400), Image.LANCZOS).save(os.path.join(page, file), quality=88)
    if args.layout == "photos":
        # Another computer's desktop: another place, and its photos in a page.
        for name, palette, seed, sea in [("Meadow.jpg", "day", 12, False), ("Early Light.jpg", "dawn", 14, False),
                                         ("Pine Slope.jpg", "fog", 16, False), ("Lookout.jpg", "day", 17, True)]:
            landscape((1500, 1000), palette, seed, sea=sea).save(at("Pictures", name), quality=88)
        with open(at("Pictures/photos.html"), "w") as f:
            f.write(PHOTOS_PAGE)
        landscape((w, h), "day", 8, sea=False).save(at(".local/share/backgrounds/scene.png"))
    else:
        landscape((w, h), "dusk", 21, sea=True).save(at(".local/share/backgrounds/scene.png"))


if __name__ == "__main__":
    main()
