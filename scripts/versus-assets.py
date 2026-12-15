#!/usr/bin/env python3
"""Makes the pictures `pace-scene` draws, for one screen size.

    scripts/versus-assets.py OUT_DIR WIDTHxHEIGHT

Writes raw BGRX pictures with a `.size` file beside each:

- typing_blank / typing_full: an editor page, without and with the block
  the `typing` scene types into (and typing.grid, where its characters are);
- scroll: a long page of source code, the screen's width;
- motion: a detailed picture twice the screen's size each way (a fractal
  with fine grain from `ffmpeg`), which the `motion` scene pans across.

Everything is drawn from fixed seeds, so the same command gives the same
pictures on any machine with the same fonts. Needs Pillow and ffmpeg.
"""
import os
import random
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFont

FONTS = [
    "/usr/share/fonts/google-noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
]
WORDS = (
    "let mut frame buffer encode packet send receive window pixel queue rate "
    "delay match return struct impl self fn pub use async await loop if else "
    "while for in Some None Ok Err width height stride offset len clone into"
).split()
PALETTE = [(36, 41, 46), (215, 58, 73), (0, 92, 197), (34, 134, 58), (111, 66, 193), (227, 98, 9)]


def font(size):
    for path in FONTS:
        if os.path.exists(path):
            return ImageFont.truetype(path, size)
    sys.exit("no monospaced font found; install Noto Sans Mono or DejaVu Sans Mono")


def code_line(rng):
    indent = "    " * rng.randint(0, 3)
    return indent + " ".join(rng.choice(WORDS) for _ in range(rng.randint(2, 12))) + rng.choice([";", " {", "", ","])


def draw_code(draw, rng, f, x, y0, y1, line_h):
    y = y0
    while y < y1:
        line = code_line(rng)
        cx = x
        for word in line.split(" "):
            draw.text((cx, y), word, font=f, fill=rng.choice(PALETTE))
            cx += draw.textlength(word + " ", font=f)
        y += line_h


def save(img, out, name):
    if os.environ.get("VERSUS_PNG"):
        img.save(os.path.join(out, name + ".png"))
    r, g, b, a = img.convert("RGBA").split()
    with open(os.path.join(out, name + ".bgra"), "wb") as fh:
        fh.write(Image.merge("RGBA", (b, g, r, a)).tobytes())
    with open(os.path.join(out, name + ".size"), "w") as fh:
        fh.write(f"{img.width}x{img.height}\n")


def main():
    out, size = sys.argv[1], sys.argv[2]
    w, h = (int(v) for v in size.split("x"))
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "screen.size"), "w") as fh:
        fh.write(f"{w}x{h}\n")
    scale = h / 1080
    f = font(round(15 * scale))
    line_h = round(22 * scale)

    # An editor: a sidebar, a page of code, and a block typed into.
    rng = random.Random(1)
    page = Image.new("RGB", (w, h), (250, 250, 250))
    d = ImageDraw.Draw(page)
    side = round(260 * scale)
    d.rectangle([0, 0, side, h], fill=(240, 242, 245))
    for i, y in enumerate(range(round(90 * scale), h - line_h, line_h)):
        d.text((round(16 * scale), y), rng.choice(WORDS) + rng.choice([".rs", ".md", ".toml", "/"]), font=f, fill=(80, 80, 90))
    draw_code(d, rng, f, side + round(20 * scale), round(80 * scale), h - line_h, line_h)
    # The typed block: a clear area in the page's lower part.
    gx, gy = side + round(20 * scale), round(h * 0.62)
    cell_w = round(d.textlength("M", font=f))
    cols, rows = (w - gx - round(40 * scale)) // cell_w, 8
    d.rectangle([gx - 4, gy - 4, gx + cols * cell_w + 4, gy + rows * line_h + 4], fill=(255, 255, 255))
    blank = page.copy()
    text = " ".join(code_line(rng).strip() for _ in range(200))
    for i, ch in enumerate(text[: cols * rows]):
        d.text((gx + (i % cols) * cell_w, gy + (i // cols) * line_h), ch, font=f, fill=PALETTE[0])
    save(blank, out, "typing_blank")
    save(page, out, "typing_full")
    with open(os.path.join(out, "typing.grid"), "w") as fh:
        fh.write(f"{gx} {gy} {cell_w} {line_h} {cols} {rows}\n")

    # A long page of code to scroll.
    tall = Image.new("RGB", (w, h * 6), (255, 255, 255))
    d = ImageDraw.Draw(tall)
    draw_code(d, random.Random(2), f, round(40 * scale), 0, tall.height - line_h, line_h)
    save(tall, out, "scroll")

    # A detailed picture to pan: a fractal with fine grain.
    mw, mh = 2 * w, 2 * h
    raw = subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
         f"mandelbrot=size={mw}x{mh}:start_scale=0.012:maxiter=2048:inner=period:outer=normalized_iteration_count",
         "-vf", "noise=alls=10:all_seed=7,eq=saturation=1.3", "-frames:v", "1",
         "-pix_fmt", "bgra", "-f", "rawvideo", "-"],
        check=True, capture_output=True).stdout
    with open(os.path.join(out, "motion.bgra"), "wb") as fh:
        fh.write(raw)
    with open(os.path.join(out, "motion.size"), "w") as fh:
        fh.write(f"{mw}x{mh}\n")


if __name__ == "__main__":
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(0)
    main()
