#!/usr/bin/env python3
"""Builds the Pace Remote logo files from their definition here.

    python3 -m venv venv && venv/bin/pip install cairosvg
    venv/bin/python brand/build.py

Writes brand/logo/*.svg, brand/icon/*.svg, the PNG and ICO exports in
brand/icon/png, and the lockups and wordmark the desktop app draws
(crates/pace-app/assets). Run it after changing a number or a color below; the files
it writes are committed, so nothing else needs the package.

The logo is a construction, not a typeface. Every letter of "pace remote"
is drawn here on one grid, as center lines with one round stroke, from the
mark's own shape: a screen. No font is involved.
"""

import io
import pathlib
import struct

import cairosvg
from PIL import Image, ImageChops  # Pillow comes with cairosvg

ROOT = pathlib.Path(__file__).resolve().parent

# Colors: the same values as brand/tokens.json (graphite 950, 800, 50, 0).
INK = "#0E0E0D"
INK_TOP = "#292927"
PAPER = "#F4F3F0"
PAPER_TOP = "#FFFFFF"
# The lamp (signal 400), and its bright middle (signal 300).
SIGNAL = "#36D07A"
SIGNAL_CORE = "#6FE09B"

# The grid. Every edge and every end of the wordmark is on a whole unit.
STROKE = 4  # the line
THIN = 3  # the line across the middle of a and e
OPENING = 6  # the white above and below that line
# A letter is line, opening, thin line, opening, line: 23 units tall.
XHEIGHT = STROKE + OPENING + THIN + OPENING + STROKE
# The screen, the shape every letter comes from, is one stroke wider than
# it is tall: 27 by 23.
WIDE = XHEIGHT + STROKE
CORNER = 6  # outside; the inside turns on CORNER - STROKE about the same center
DESCENT = 2 * STROKE  # how far the p's stem drops
ASCENT = OPENING  # how far the t rises
SHORT = 1  # an open end stops this far short of the letter's edge
ARM_IN = CORNER  # where the a's arm starts
T_WIDE = 5 * STROKE
M_COUNTER = 4 * STROKE  # m: three stems and two counters
M_WIDE = 3 * STROKE + 2 * M_COUNTER

# Space. A letter's side is closed (a stem or the side of a screen), half
# open (the a's arm, the e's lip) or open (c, r, t). The gap between two
# letters follows from the two sides that meet; the values were set by
# measuring the white between each pair and rounding to the grid.
GAP_CLOSED, GAP_HALF, GAP_OPEN = 5, 4, 3
WORD_GAP = 3 * STROKE
SIDES = {
    "p": "cc", "a": "hc", "c": "co", "e": "ch",
    "r": "co", "m": "cc", "o": "cc", "t": "oo",
}  # fmt: skip

# The mark on a tile. One unit of the wordmark is 1.25 units of the 64-unit
# tile, so the mark's line is 5. Up to 32 pixels a heavier cut is used, so
# every edge of the letter is on a whole pixel: SMALL on quarters of the
# tile (one pixel at 16, two at 32), and CUT_24 drawn on the 24-pixel
# tile's own pixels, where quarters would fall on half pixels. Both lines
# are an eighth of the tile.
TILE = 64
TILE_CORNER = 14.5
MARK_SCALE = 1.25
SMALL = {"stroke": 8, "wide": 32, "tall": 28, "drop": 12, "corner": 10}
CUT_24 = {"stroke": 3, "wide": 12, "tall": 11, "drop": 5, "corner": 4}

# The tray's cuts: the heavy cut on each size's own pixels. A size and its
# double are the same drawing (16 and 32, 20 and 40, 22 and 44, 24 and 48),
# so a panel that halves the larger one lands on the smaller.
CUT_16 = {"stroke": 2, "wide": 8, "tall": 7, "drop": 3, "corner": 2.5}
CUT_20 = {"stroke": 3, "wide": 12, "tall": 10, "drop": 4, "corner": 4}


def doubled(cut):
    return {name: value * 2 for name, value in cut.items()}


TRAY_CUTS = {
    16: CUT_16,
    20: CUT_20,
    22: CUT_24,
    24: CUT_24,
    32: doubled(CUT_16),
    40: doubled(CUT_20),
    44: doubled(CUT_24),
    48: doubled(CUT_24),
}
# A Mac's menu bar: the bare mark, 18 points tall at two pixels a point.
MENU_BAR_SIDE = 36
MENU_BAR_CUT = doubled(CUT_24)


def lines(d, color, s=STROKE, cap="round"):
    return (
        f'<path d="{d}" fill="none" stroke="{color}" stroke-width="{s:g}" '
        f'stroke-linecap="{cap}" stroke-linejoin="round"/>'
    )


def screen_p(stroke, wide, tall, drop, corner):
    """The p: a whole screen, and a stem down its left side. The screen is
    a closed shape, so its opening has four round corners like a bezel.
    Center lines; the screen's top left corner is at 0, 0."""
    h = stroke / 2
    r = corner - h
    left, top, right, bottom = h, h, wide - h, tall - h
    return (
        f"M{left + r:g} {top:g}H{right - r:g}A{r:g} {r:g} 0 0 1 {right:g} {top + r:g}"
        f"V{bottom - r:g}A{r:g} {r:g} 0 0 1 {right - r:g} {bottom:g}H{left + r:g}"
        f"A{r:g} {r:g} 0 0 1 {left:g} {bottom - r:g}V{top + r:g}"
        f"A{r:g} {r:g} 0 0 1 {left + r:g} {top:g}Z"
        f"M{left:g} {top + r:g}V{tall + drop - h:g}"
    )


def letters(color):
    """Each letter of the wordmark: letter -> (shapes, width). The baseline
    is at y 0 and the letters stand up to -XHEIGHT."""
    s, h = STROKE, STROKE / 2
    r = CORNER - h  # the corner's radius on the center line
    left, right = h, WIDE - h
    top, bottom = -XHEIGHT + h, -h
    bar = -XHEIGHT + STROKE + OPENING + THIN / 2  # the thin line's center
    out = {}

    def arch(x0, x1):
        """A stem's shoulder: up from x0, across, and round the corner at x1."""
        return (
            f"M{x0:g} {top + r:g}A{r:g} {r:g} 0 0 1 {x0 + r:g} {top:g}H{x1 - r:g}"
            f"A{r:g} {r:g} 0 0 1 {x1:g} {top + r:g}"
        )

    def rounded(x0, y0, x1, y1, rad):
        return (
            f"M{x0 + rad:g} {y0:g}H{x1 - rad:g}A{rad:g} {rad:g} 0 0 1 {x1:g} {y0 + rad:g}"
            f"V{y1 - rad:g}A{rad:g} {rad:g} 0 0 1 {x1 - rad:g} {y1:g}H{x0 + rad:g}"
            f"A{rad:g} {rad:g} 0 0 1 {x0:g} {y1 - rad:g}V{y0 + rad:g}"
            f"A{rad:g} {rad:g} 0 0 1 {x0 + rad:g} {y0:g}Z"
        )

    # Three sides of the screen, open on the right: the body of c and e.
    def open_right(start, end):
        return (
            f"{start}H{left + r:g}A{r:g} {r:g} 0 0 0 {left:g} {top + r:g}V{bottom - r:g}"
            f"A{r:g} {r:g} 0 0 0 {left + r:g} {bottom:g}H{end:g}"
        )

    lip = WIDE - SHORT - h  # where an open end's center line stops

    # p: the mark. o: the screen.
    p = screen_p(s, WIDE, XHEIGHT, DESCENT, CORNER)
    out["p"] = (f'<g transform="translate(0 {-XHEIGHT})">{lines(p, color)}</g>', WIDE)
    out["o"] = (lines(rounded(left, top, right, bottom, r), color), WIDE)
    # c: the screen, open on the right.
    out["c"] = (lines(open_right(f"M{lip:g} {top:g}", lip), color), WIDE - SHORT)
    # e: the screen, opened at the lower right, with the thin line across.
    e = open_right(f"M{right:g} {bar:g}V{top + r:g}A{r:g} {r:g} 0 0 0 {right - r:g} {top:g}", lip)
    out["e"] = (lines(e, color) + lines(f"M{left:g} {bar:g}H{right:g}", color, THIN, "butt"), WIDE)
    # a: an arm over a closed bowl. The bowl's top is the thin line, so it
    # is drawn as one filled shape with the counter cut out of it.
    arm = f"M{ARM_IN + h:g} {top:g}H{right - r:g}A{r:g} {r:g} 0 0 1 {right:g} {top + r:g}V{bottom:g}"
    roof = bar - THIN / 2
    bowl = (
        f"M{right:g} {roof:g}H{CORNER:g}A{CORNER:g} {CORNER:g} 0 0 0 0 {roof + CORNER:g}V{-CORNER:g}"
        f"A{CORNER:g} {CORNER:g} 0 0 0 {CORNER:g} 0H{right:g}Z"
    ) + rounded(s, roof + THIN, right - h, -s, CORNER - s)
    out["a"] = (lines(arm, color) + f'<path d="{bowl}" fill="{color}" fill-rule="evenodd"/>', WIDE)
    # r: the screen's top left. Stem, top line and corner, and the arm runs
    # down to stop on the thin line's top edge, where a and e divide.
    arm_end = -XHEIGHT + STROKE + OPENING - h
    out["r"] = (
        lines(f"M{left:g} {top:g}V{bottom:g}" + arch(left, right) + f"V{arm_end:g}", color),
        WIDE,
    )
    # m: three stems, two shoulders.
    mid, far = STROKE + M_COUNTER + h, M_WIDE - h
    out["m"] = (
        lines(
            f"M{left:g} {top:g}V{bottom:g}" + arch(left, mid) + f"V{bottom:g}"
            + arch(mid, far) + f"V{bottom:g}",
            color,
        ),
        M_WIDE,
    )  # fmt: skip
    # t: a stem one stroke in, a crossbar on the x-height, and a foot.
    stem, end = STROKE + h, T_WIDE - h
    out["t"] = (
        lines(
            f"M{stem:g} {-XHEIGHT - ASCENT + h:g}V{bottom - r:g}A{r:g} {r:g} 0 0 0 {stem + r:g} {bottom:g}"
            f"H{end:g}M{h:g} {top:g}H{end:g}",
            color,
        ),
        T_WIDE,
    )
    return out


def gap(before, after):
    """The space between two letters, from the two sides that meet."""
    sides = SIDES[before][1] + SIDES[after][0]
    if "o" in sides:
        return GAP_OPEN
    return GAP_HALF if "h" in sides else GAP_CLOSED


def wordmark(color, text="pace remote", second=None):
    """The wordmark, its baseline at y 0. Returns it and its width. `second`
    is another color for the second word, where a quieter one is wanted."""
    glyphs = letters(color)
    x, parts, before = 0, [], ""
    for ch in text:
        if ch == " ":
            x += WORD_GAP
            before = ""
            if second:
                glyphs = letters(second)
            continue
        if before:
            x += gap(before, ch)
        shape, width = glyphs[ch]
        parts.append(f'<g transform="translate({x:g} 0)">{shape}</g>')
        x += width
        before = ch
    return "".join(parts), x


WORD_TOP, WORD_BOTTOM = -XHEIGHT - ASCENT, DESCENT
WORD_HEIGHT = WORD_BOTTOM - WORD_TOP


def mark(color):
    """The mark alone: the p. Its box is WIDE by XHEIGHT + DESCENT."""
    return lines(screen_p(STROKE, WIDE, XHEIGHT, DESCENT, CORNER), color)


def mark_small(color, c=SMALL):
    """A heavy cut, for 32 pixels and under. SMALL's box is 32 by 40."""
    return lines(screen_p(c["stroke"], c["wide"], c["tall"], c["drop"], c["corner"]), color, c["stroke"])


def svg(width, height, body, view=None):
    view = view or f"0 0 {width:g} {height:g}"
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width:g}" height="{height:g}" '
        f'viewBox="{view}" role="img" aria-label="Pace Remote">{body}</svg>\n'
    )


def tile(radius=TILE_CORNER, dark=True, small=False, inset=0, cut24=False):
    """The app icon: the mark on a plain tile. The tile's shading stays
    inside one neutral, top to bottom. From 48 pixels up, a hairline keeps
    a dark tile visible on a dark dock. `small` and `cut24` take the heavy
    cuts. `inset` leaves a margin around the tile, as macOS wants."""
    small = small or cut24
    top, bottom, letter = (INK_TOP, INK, PAPER) if dark else (PAPER_TOP, PAPER, INK)
    edge = "#FFFFFF" if dark else "#0E0E0D"
    # Each tile's shading has its own name, so two logo files set inline in
    # one page do not take each other's.
    shade = "pace-tile-ink" if dark else "pace-tile-paper"
    shape = (
        f'<defs><linearGradient id="{shade}" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{top}"/><stop offset="1" stop-color="{bottom}"/>'
        "</linearGradient></defs>"
        f'<rect width="{TILE}" height="{TILE}" rx="{radius}" fill="url(#{shade})"/>'
    )
    if radius and not small:
        shape += (
            f'<rect x="0.5" y="0.5" width="{TILE - 1}" height="{TILE - 1}" rx="{radius - 0.5}" '
            f'fill="none" stroke="{edge}" stroke-opacity="0.10"/>'
        )
    if cut24:
        # On the 24-pixel tile's own pixels: one is 64/24 units.
        c = CUT_24
        x, y = (24 - c["wide"]) / 2, (24 - c["tall"] - c["drop"]) / 2
        shape += (
            f'<g transform="scale({TILE / 24:.6g}) translate({x:g} {y:g})">'
            f"{mark_small(letter, c)}</g>"
        )
    elif small:
        # On quarters of the tile: at 16 and 32 pixels every edge is on a pixel.
        shape += f'<g transform="translate(16 12)">{mark_small(letter)}</g>'
    else:
        k = MARK_SCALE
        x = (TILE - WIDE * k) / 2
        y = (TILE - (XHEIGHT + DESCENT) * k) / 2
        shape += f'<g transform="translate({x:g} {y:g}) scale({k})">{mark(letter)}</g>'
    if inset:
        k = (TILE - 2 * inset) / TILE
        return f'<g transform="translate({inset} {inset}) scale({k})">{shape}</g>'
    return shape


def lit_counter(c, x, y, ids):
    """The p's counter as a lamp: signal green, brightest at its middle.
    It reaches a quarter pixel under the letter, so no seam shows."""
    s, wide, tall = c["stroke"], c["wide"], c["tall"]
    cx, cy = x + wide / 2, y + tall / 2
    defs = (
        f'<radialGradient id="{ids}-core" gradientUnits="userSpaceOnUse" cx="{cx:g}" cy="{cy:g}" '
        f'r="{(wide - 2 * s) * 0.62:g}"><stop offset="0" stop-color="{SIGNAL_CORE}"/>'
        f'<stop offset="1" stop-color="{SIGNAL}"/></radialGradient>'
    )
    shape = (
        f'<rect x="{x + s - 0.25:g}" y="{y + s - 0.25:g}" width="{wide - 2 * s + 0.5:g}" '
        f'height="{tall - 2 * s + 0.5:g}" rx="{c["corner"] - s + 0.25:g}" fill="url(#{ids}-core)"/>'
    )
    return defs, shape


def bloom(c, x, y, ids, strength=0.62):
    """The lamp's light falling on what is around the letter."""
    cx, cy = x + c["wide"] / 2, y + c["tall"] / 2
    return (
        f'<radialGradient id="{ids}-bloom" gradientUnits="userSpaceOnUse" cx="{cx:g}" cy="{cy:g}" '
        f'r="{c["wide"] * 0.85:g}"><stop offset="0" stop-color="{SIGNAL}" '
        f'stop-opacity="{strength:g}"/><stop offset="0.55" stop-color="{SIGNAL}" '
        f'stop-opacity="{strength * 0.36:g}"/><stop offset="1" stop-color="{SIGNAL}" '
        'stop-opacity="0"/></radialGradient>'
    )


def tray_icon(side, connected):
    """The tray's icon at `side` pixels: the tile and the p, and while
    someone is connected the p's counter lit, its light on the tile."""
    c = TRAY_CUTS[side]
    x, y = (side - c["wide"]) // 2, (side - c["tall"] - c["drop"]) // 2
    radius = side * TILE_CORNER / TILE
    defs = (
        '<linearGradient id="tray-tile" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{INK_TOP}"/><stop offset="1" stop-color="{INK}"/>'
        "</linearGradient>"
    )
    body = f'<rect width="{side}" height="{side}" rx="{radius:g}" fill="url(#tray-tile)"/>'
    if connected:
        defs += bloom(c, x, y, "tray")
        body += f'<rect width="{side}" height="{side}" rx="{radius:g}" fill="url(#tray-bloom)"/>'
        core_defs, core = lit_counter(c, x, y, "tray")
        defs += core_defs
        body += core
    letter = mark_small(PAPER, c)
    body += f'<g transform="translate({x} {y})">{letter}</g>'
    return svg(side, side, f"<defs>{defs}</defs>{body}")


def menu_bar_mark():
    """A Mac's menu bar: the bare p, black on clear, for a template image
    the system colors for its bar."""
    c, side = MENU_BAR_CUT, MENU_BAR_SIDE
    x, y = (side - c["wide"]) // 2, (side - c["tall"] - c["drop"]) // 2
    return svg(side, side, f'<g transform="translate({x} {y})">{mark_small("#000000", c)}</g>')


def menu_bar_lamp():
    """What lies over the template while someone is connected: the lit
    counter and a little of its light, with the letter cut out, so the p
    itself stays the system's color. Returns a PNG."""
    c, side = MENU_BAR_CUT, MENU_BAR_SIDE
    x, y = (side - c["wide"]) // 2, (side - c["tall"] - c["drop"]) // 2
    core_defs, core = lit_counter(c, x, y, "lamp")
    defs = bloom(c, x, y, "lamp", 0.26) + core_defs
    light = svg(
        side,
        side,
        f'<defs>{defs}</defs><rect width="{side}" height="{side}" fill="url(#lamp-bloom)"/>{core}',
    )
    def raster(text):
        data = cairosvg.svg2png(bytestring=text.encode(), output_width=side, output_height=side)
        return Image.open(io.BytesIO(data)).convert("RGBA")

    lamp = raster(light)
    letter = raster(menu_bar_mark()).getchannel("A")
    lamp.putalpha(ImageChops.multiply(lamp.getchannel("A"), ImageChops.invert(letter)))
    out = io.BytesIO()
    lamp.save(out, "PNG")
    return out.getvalue()


def horizontal(color, second=None):
    body, width = wordmark(color, second=second)
    return svg(width, WORD_HEIGHT, body, f"0 {WORD_TOP} {width:g} {WORD_HEIGHT}")


LOCKUP_GAP = 5 * STROKE  # between the tile and the wordmark


def lockup(color, dark_tile):
    """The tile and the wordmark on one line: the tile is 64 of the
    wordmark's units, centered on the letters' middle."""
    words, width = wordmark(color)
    body = (
        f"{tile(dark=dark_tile)}"
        f'<g transform="translate({TILE + LOCKUP_GAP} {TILE / 2 + XHEIGHT / 2:g})">{words}</g>'
    )
    return svg(TILE + LOCKUP_GAP + width, TILE, body)


def stacked(color, dark_tile):
    """The app icon above the wordmark, for splash screens and covers. On
    a dark background the light tile is used, so the tile does not vanish."""
    words, width = wordmark(color)
    k = 0.5  # the wordmark's scale under a 64-unit tile
    total = max(TILE, width * k)
    below = TILE + 3 * STROKE  # the top of the t
    body = (
        f'<g transform="translate({(total - TILE) / 2:g} 0)">{tile(dark=dark_tile)}</g>'
        f'<g transform="translate({(total - width * k) / 2:g} {below}) scale({k}) translate(0 {-WORD_TOP})">{words}</g>'
    )
    return svg(total, below + WORD_HEIGHT * k, body)


def social():
    """The cover image: 1280 by 640. The wordmark alone, no text, so it
    needs no font wherever it is rendered. No lamp: the kit's lamp is a
    small light beside a word, and the card has no word to put it by."""
    words, width = wordmark(PAPER)
    k = 2.6
    body = (
        f'<rect width="1280" height="640" fill="{INK}"/>'
        f'<g transform="translate({(1280 - width * k) / 2:.1f} {320 + XHEIGHT * k / 2:.1f}) scale({k})">{words}</g>'
    )
    return svg(1280, 640, body)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def ico(pngs):
    """A Windows .ico holding the given PNGs (size, bytes)."""
    header = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries, blobs = b"", b""
    for size, data in pngs:
        side = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
        blobs += data
    return header + entries + blobs


def main():
    logo, icon = ROOT / "logo", ROOT / "icon"
    tray = icon / "tray"
    for folder in (logo, icon, icon / "png", tray):
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.iterdir():
            if old.is_file():
                old.unlink()
    size = (WIDE, XHEIGHT + DESCENT)
    write(logo / "mark.svg", svg(*size, mark(INK)))
    write(logo / "mark-on-dark.svg", svg(*size, mark(PAPER)))
    write(logo / "mark-mono.svg", svg(*size, mark("currentColor")))
    # For a tray, a menu bar or a toolbar: the heavy cut, one color.
    write(logo / "mark-small.svg", svg(32, 40, mark_small("currentColor")))
    write(logo / "wordmark.svg", horizontal(INK))
    write(logo / "wordmark-on-dark.svg", horizontal(PAPER))
    write(logo / "wordmark-mono.svg", horizontal("currentColor"))
    write(logo / "lockup.svg", lockup(INK, True))
    write(logo / "lockup-on-dark.svg", lockup(PAPER, False))
    write(logo / "stacked.svg", stacked(INK, True))
    write(logo / "stacked-on-dark.svg", stacked(PAPER, False))
    write(logo / "social-card.svg", social())

    # The app icon. Desktop systems get the rounded tile; iOS and Android
    # mask a full square themselves; macOS wants a margin around the tile.
    variants = {
        "app-icon": svg(TILE, TILE, tile()),
        "app-icon-light": svg(TILE, TILE, tile(dark=False)),
        "app-icon-square": svg(TILE, TILE, tile(0)),
        "app-icon-square-light": svg(TILE, TILE, tile(0, dark=False)),
        "app-icon-macos": svg(TILE, TILE, tile(inset=6.25)),
        "favicon": svg(TILE, TILE, tile(small=True)),
        "app-icon-24": svg(TILE, TILE, tile(cut24=True)),
        # The light tile's heavy cuts, for a dark background at 32 pixels
        # and under, where the ink tile would vanish.
        "favicon-light": svg(TILE, TILE, tile(dark=False, small=True)),
        "app-icon-24-light": svg(TILE, TILE, tile(dark=False, cut24=True)),
    }
    for name, text in variants.items():
        write(icon / f"{name}.svg", text)

    def png(text, side):
        return cairosvg.svg2png(bytestring=text.encode(), output_width=side, output_height=side)

    pngs = []
    for side in (16, 24, 32, 48, 64, 128, 256, 512, 1024):
        # Each size up to 32 takes the cut whose edges land on its pixels.
        name = {16: "favicon", 24: "app-icon-24", 32: "favicon"}.get(side, "app-icon")
        data = png(variants[name], side)
        (icon / "png" / f"app-icon-{side}.png").write_bytes(data)
        if side <= 256:
            pngs.append((side, data))
    for name in ("app-icon-light", "app-icon-square", "app-icon-square-light", "app-icon-macos"):
        (icon / "png" / f"{name}-1024.png").write_bytes(png(variants[name], 1024))
    (icon / "png" / "apple-touch-icon-180.png").write_bytes(png(variants["app-icon-square"], 180))
    (icon / "pace-remote.ico").write_bytes(ico(pngs))

    # The tray's mark, plain and connected, at each size a panel asks for,
    # and a Mac's menu bar: the template and the lamp that lies over it.
    write(icon / "tray.svg", tray_icon(32, False))
    write(icon / "tray-connected.svg", tray_icon(32, True))
    for side in TRAY_CUTS:
        (tray / f"tray-{side}.png").write_bytes(png(tray_icon(side, False), side))
        (tray / f"tray-connected-{side}.png").write_bytes(png(tray_icon(side, True), side))
    (tray / "menu-bar.png").write_bytes(png(menu_bar_mark(), MENU_BAR_SIDE))
    (tray / "menu-bar-lamp.png").write_bytes(menu_bar_lamp())

    (logo / "social-card.png").write_bytes(
        cairosvg.svg2png(bytestring=social().encode(), output_width=1280, output_height=640)
    )

    # What the desktop app draws: the lockups on its first screen and in
    # Settings at three times their 405 by 64 size, and the sidebar's
    # wordmark in white, tinted as it is drawn, at four times 321 by 37.
    assets = ROOT.parent / "crates" / "pace-app" / "assets"
    for name, text in (
        ("lockup", lockup(INK, True)),
        ("lockup-on-dark", lockup(PAPER, False)),
    ):
        (assets / f"{name}.png").write_bytes(
            cairosvg.svg2png(bytestring=text.encode(), output_width=1215, output_height=192)
        )
    (assets / "wordmark.png").write_bytes(
        cairosvg.svg2png(
            bytestring=horizontal("#FFFFFF").encode(), output_width=1284, output_height=148
        )
    )


if __name__ == "__main__":
    main()
