"""The made-up coast behind the store pictures, drawn as one SVG.

One wide evening coast in the picture desktop's style
(scripts/picture-desktop/home.py): a sky, a low sun, hazy ridges on the
horizon, the sea, dark headlands in front and a lighthouse. It is drawn
once across a whole set, so the land runs on from one panel into the
next. Nothing in it is a photograph or a real place.

    landscape.svg(width, height, unit, horizon, sun, seed, light, dusk) -> str

`unit` is one thousandth of a panel's width, so the same hills come out
at any panel size. `horizon` is the sea's line as a share of the height;
`sun` and `light` (the lighthouse) are places in panel widths from the
left.
"""

import math
import random

TAU = math.tau

# Evening on the coast. The sky's top is the brand's graphite, so words
# set over it read as they do on the app's dark ground.
SKY = [(0.00, "#0E0E0D"), (0.30, "#15131C"), (0.55, "#27203A"), (0.74, "#4E3150"),
       (0.87, "#8E4A56"), (0.95, "#CD7655"), (1.00, "#F2A56B")]
SEA = [(0.00, "#D98A62"), (0.10, "#8C5560"), (0.34, "#3B2C4C"), (1.00, "#17131F")]
SUN = "#FFD9A8"
FAR = (150, 96, 112)
NEAR = (20, 17, 28)


def _mix(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def _hex(c):
    return "#%02X%02X%02X" % c


def _ridge(rnd, width, unit, base, amp, rough, freqs, gap=None):
    """A skyline: slow waves, with a walk on top that makes it rock. It
    sinks to `base` around `gap`, where the sun needs open water."""
    phase = [rnd.uniform(0, TAU) for _ in freqs]
    step = 5 * unit
    pts, walk, x = [], 0.0, -step
    while x <= width + step:
        u = x / (1000 * unit)
        walk = walk * 0.9 + rnd.uniform(-1, 1) * rough
        y = sum(math.sin(u * f * TAU + p) / (i + 1) ** 1.2 for i, (f, p) in enumerate(zip(freqs, phase)))
        rise = amp * y + walk
        if gap is not None:
            rise = max(0.0, rise + amp * 0.55) * (1 - math.exp(-(((x - gap) / (300 * unit)) ** 2)))
        pts.append((x, base - rise))
        x += step
    return pts


def _path(pts, floor):
    d = "M%.1f %.1f" % (pts[0][0], floor) + "".join("L%.1f %.1f" % p for p in pts)
    return d + "L%.1f %.1fZ" % (pts[-1][0], floor)


def _stops(stops):
    return "".join('<stop offset="%g" stop-color="%s"/>' % s for s in stops)


def _height_at(pts, x):
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        if x0 <= x <= x1:
            return y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    return pts[-1][1]


def svg(width, height, unit, horizon=0.8, sun=1.5, seed=7, light=None, dusk=0.0):
    rnd = random.Random(seed)
    hz = height * horizon
    u = unit
    panel = 1000 * u
    # `dusk` leaves out that share of the sky's dark top, for a wide, low picture.
    sky = [(max(0.0, (at - dusk) / (1 - dusk)), color) for at, color in SKY if at >= dusk]
    out = ['<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d">' % (width, height, width, height),
           '<defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>' % _stops(sky),
           '<linearGradient id="sea" x1="0" y1="0" x2="0" y2="1">%s</linearGradient>' % _stops(SEA),
           '<radialGradient id="glow"><stop offset="0" stop-color="%s" stop-opacity=".55"/>'
           '<stop offset=".45" stop-color="%s" stop-opacity=".16"/><stop offset="1" stop-color="%s" stop-opacity="0"/></radialGradient>' % (SUN, SUN, SUN),
           '<clipPath id="above"><rect width="%d" height="%.1f"/></clipPath></defs>' % (width, hz),
           '<rect width="%d" height="%.1f" fill="url(#sky)"/>' % (width, hz + 1)]

    # The sun, half under the sea's line, and its light in the air.
    sx = sun * panel
    out.append('<g clip-path="url(#above)"><ellipse cx="%.1f" cy="%.1f" rx="%.1f" ry="%.1f" fill="url(#glow)"/>'
               '<circle cx="%.1f" cy="%.1f" r="%.1f" fill="%s"/></g>' % (sx, hz, 620 * u, 330 * u, sx, hz + 8 * u, 46 * u, SUN))

    # Ridges on the horizon, the far ones lost in the haze.
    for i in range(3):
        t = i / 2
        pts = _ridge(rnd, width, u, hz, (30 + 20 * i) * u, 1.2 * u * (1 + i), (0.37, 0.93, 2.1, 4.3), gap=sx)
        out.append('<path d="%s" fill="%s" opacity="%.2f"/>' % (_path(pts, hz + 1), _hex(_mix(FAR, NEAR, 0.18 + 0.34 * t)), 0.62 + 0.16 * i))

    # The sea, and the sun lying on it in strokes.
    out.append('<rect y="%.1f" width="%d" height="%.1f" fill="url(#sea)"/>' % (hz, width, height - hz))
    depth = height - hz
    for k in range(56):
        f = (k / 56) ** 1.6
        y = hz + 6 * u + depth * 0.8 * f
        half = (20 + rnd.uniform(0, 90) * (1 - 0.5 * f)) * u
        x = sx + rnd.uniform(-40, 40) * u * (1 + 2.5 * f)
        out.append('<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" rx="%.1f" fill="%s" opacity="%.2f"/>'
                   % (x - half, y, 2 * half, 3.4 * u, 1.7 * u, SUN, 0.8 * (1 - f) ** 1.2 + 0.06))

    # Headlands in front: land rises where the slow wave is high and the
    # sea shows through where it is low, so the coast has coves.
    headland = None
    for i in range(3):
        t = i / 2
        base = hz + (96 + 110 * i) * u
        pts = _ridge(rnd, width, u, base, (118 + 26 * i) * u, 1.1 * u * (1 + i), (0.23 + 0.06 * i, 0.61, 1.7, 3.9))
        out.append('<path d="%s" fill="%s"/>' % (_path(pts, height + 1), _hex(_mix((64, 44, 70), NEAR, 0.35 + 0.65 * t))))
        if i == 0:
            headland = pts

    # A lighthouse on the first line of headlands, lit.
    if light is not None:
        lx = light * panel
        ly = _height_at(headland, lx) + 3 * u
        dark = _hex(_mix((64, 44, 70), NEAR, 0.5))
        out.append('<g transform="translate(%.1f %.1f) scale(%.3f)" fill="%s">'
                   '<path d="M-7 0 -4.600 -44h9.200L7 0z"/><rect x="-7.500" y="-47" width="15" height="3.400" rx="1"/>'
                   '<rect x="-4" y="-55" width="8" height="8.500"/><path d="M-5.500 -55 0 -61.500 5.500 -55z"/>'
                   '<circle cx="0" cy="-51" r="2.600" fill="%s"/></g>' % (lx, ly, 2.2 * u, dark, SUN))
        out.append('<circle cx="%.1f" cy="%.1f" r="%.1f" fill="url(#glow)" opacity=".8"/>' % (lx, ly - 112 * u, 56 * u))
    out.append("</svg>")
    return "".join(out)
