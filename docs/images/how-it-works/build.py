#!/usr/bin/env python3
"""Draws the diagrams in docs/how-it-works.md, light and dark.

    uv run --no-project --with fonttools --with brotli \\
        python docs/images/how-it-works/build.py

Writes <name>-light.svg and <name>-dark.svg beside this file. The SVGs are
committed, so nothing else needs the packages. Run it after changing a word
or a number below.

Each picture is drawn to the brand kit (brand/README.md): the graphite
ramp, one lamp of signal green for a machine that is live, ink as the one
accent (the root key), Host Grotesk for words and Martian Mono for what a
person compares. The fonts are cut down to the letters used and carried
inside each file, since GitHub shows an SVG as an image, which may load
nothing from outside itself. The canvas is 560 wide and no text is under
16, so a picture shrunk to a phone's width still reads.
"""

import base64
import io
import pathlib

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

HERE = pathlib.Path(__file__).resolve().parent
FONTS = HERE.parents[2] / "brand" / "fonts" / "static"
W = 560

# The two themes, from brand/tokens.json.
THEMES = {
    "light": {
        "bg": "#F4F3F0",  # graphite 50
        "surface": "#FFFFFF",
        "sunken": "#EBEAE6",  # graphite 100
        "border": "#DEDCD7",  # graphite 200
        "strong": "#C8C6C0",  # graphite 300
        "text": "#171716",  # graphite 900
        "muted": "#575652",  # graphite 600
        "faint": "#65635E",  # graphite 550
        "live": "#14964F",  # signal 600
        "accent": "#171716",  # ink
        "on-accent": "#FFFFFF",
    },
    "dark": {
        "bg": "#171716",  # graphite 900
        "surface": "#1F1F1D",  # graphite 850
        "sunken": "#0E0E0D",  # graphite 950
        "border": "#292927",  # graphite 800
        "strong": "#3D3C39",  # graphite 700
        "text": "#F4F3F0",  # graphite 50
        "muted": "#A3A19B",  # graphite 400
        "faint": "#8C8A84",  # graphite 450
        "live": "#36D07A",  # signal 400
        "accent": "#F4F3F0",  # ink, dark
        "on-accent": "#0E0E0D",
    },
}

FACES = {
    # key: (file, CSS family, weight)
    "r": ("HostGrotesk-Regular.ttf", "HG", 400),
    "m": ("HostGrotesk-Medium.ttf", "HG", 500),
    "b": ("HostGrotesk-SemiBold.ttf", "HG", 600),
    "mono": ("MartianMonoNarrow-Regular.ttf", "MM", 400),
}
_fonts = {k: TTFont(FONTS / f) for k, (f, _, _) in FACES.items()}
_used = {k: set(" ") for k in FACES}


def width(s, size, face):
    font = _fonts[face]
    cmap, hmtx = font.getBestCmap(), font["hmtx"]
    upm = font["head"].unitsPerEm
    return sum(hmtx[cmap.get(ord(c), cmap[ord("?")])][0] for c in s) * size / upm


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


class Pic:
    def __init__(self, name, height, alt):
        self.name, self.h, self.alt = name, height, alt
        self.out = []
        self.add(f'<rect width="{W}" height="{height}" rx="16" class="f-bg"/>')

    def add(self, s):
        self.out.append(s)

    # Text. `face` is r, m, b or mono; `role` a theme color.
    def text(self, x, y, s, size=16, face="r", role="text", anchor="start", fit=None):
        _used[face].update(s)
        w = width(s, size, face)
        if fit is not None:
            assert w <= fit, f"{self.name}: {s!r} is {w:.0f} wide, room for {fit}"
        cls = f"{'m' if face == 'mono' else 'h'}{face} f-{role}"
        self.add(
            f'<text x="{x:g}" y="{y:g}" font-size="{size}" class="{cls}"'
            f'{"" if anchor == "start" else f" text-anchor={chr(34)}{anchor}{chr(34)}"}>{esc(s)}</text>'
        )
        return w

    def rect(self, x, y, w, h, r=12, fill="surface", stroke="border", dash=False, sw=1):
        s = f' class="f-{fill}' + (f' s-{stroke}"' if stroke else '"')
        d = ' stroke-dasharray="5 4"' if dash else ""
        sw = f' stroke-width="{sw}"' if stroke else ""
        self.add(f'<rect x="{x + 0.5:g}" y="{y + 0.5:g}" width="{w - 1:g}" height="{h - 1:g}" rx="{r}"{s}{sw}{d}/>')

    def card(self, x, y, w, h, **k):
        self.rect(x, y, w, h, 12, **k)

    def lamp(self, x, y, on=True):
        if on:
            self.add(f'<circle cx="{x}" cy="{y}" r="4" class="f-live"/>')
        else:
            self.add(f'<circle cx="{x}" cy="{y}" r="3.25" fill="none" class="s-faint" stroke-width="1.5"/>')

    def icon(self, kind, x, y, size=20, role="text"):
        """One of the app's icons (crates/pace-app/src/widgets.rs), drawn
        on its 20-unit grid at (x, y)."""
        s = size / 20
        g = [f'<g transform="translate({x:g} {y:g}) scale({s:g})" fill="none" class="s-{role}" '
             'stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">']

        def rr(x0, y0, x1, y1, r):
            g.append(f'<rect x="{x0}" y="{y0}" width="{x1 - x0:g}" height="{y1 - y0:g}" rx="{r}"/>')

        def line(*pts):
            g.append('<path d="M' + " L".join(f"{a:g} {b:g}" for a, b in pts) + '"/>')

        def dot(cx, cy, r):
            g.append(f'<circle cx="{cx}" cy="{cy}" r="{r}" stroke="none" class="f-{role}"/>')

        if kind == "desktop":
            rr(2.5, 3.5, 17.5, 13.5, 2.5)
            line((7, 17), (13, 17))
            line((10, 13.5), (10, 17))
        elif kind == "laptop":
            rr(4, 4.5, 16, 12.5, 2)
            line((2, 15.5), (18, 15.5))
        elif kind == "server":
            rr(3, 3, 17, 9, 2)
            rr(3, 11, 17, 17, 2)
            dot(6, 6, 0.9)
            dot(6, 14, 0.9)
        elif kind == "phone":
            rr(6, 2.5, 14, 17.5, 2.5)
            line((9, 15), (11, 15))
        elif kind == "agent":
            rr(3.5, 6.5, 16.5, 16.5, 3)
            dot(7.75, 11.5, 1.1)
            dot(12.25, 11.5, 1.1)
            line((10, 6.5), (10, 4))
            dot(10, 3, 1.2)
        elif kind == "key":
            g.append('<circle cx="6.5" cy="10" r="3.5"/>')
            line((10, 10), (17.5, 10))
            line((14.5, 10), (14.5, 13))
            line((17, 10), (17, 12.5))
        elif kind == "check":
            line((4.5, 10.5), (8, 14), (15.5, 6))
        elif kind == "cross":
            line((5.5, 5.5), (14.5, 14.5))
            line((14.5, 5.5), (5.5, 14.5))
        elif kind == "wait":
            g.append('<circle cx="10" cy="10" r="7"/>')
            line((10, 6), (10, 10), (13, 12))
        elif kind == "paper":
            rr(4.5, 2.5, 15.5, 17.5, 2)
            line((7.5, 7), (12.5, 7))
            line((7.5, 10), (12.5, 10))
            line((7.5, 13), (10.5, 13))
        else:
            raise ValueError(kind)
        g.append("</g>")
        self.add("".join(g))

    def glyph(self, kind, x, y, size=40, role="text", faint=False):
        """A machine: its icon in a sunken square with an 8 corner."""
        self.rect(x, y, size, size, 8, fill="sunken", stroke=None)
        self.icon(kind, x + size / 4, y + size / 4, size / 2, "faint" if faint else role)

    def keycap(self, x, y, size=32):
        """The root key: the one thing drawn in the accent."""
        self.rect(x, y, size, size, 8, fill="accent", stroke=None)
        self.icon("key", x + size * 0.2, y + size * 0.2, size * 0.6, "on-accent")

    def arrow(self, x1, y1, x2, y2, role="muted", head=True):
        self.add(f'<path d="M{x1:g} {y1:g} L{x2:g} {y2:g}" class="s-{role}" stroke-width="2" fill="none"/>')
        if head:
            import math

            a = math.atan2(y2 - y1, x2 - x1)
            p = [(x2, y2)]
            for da in (2.6, -2.6):
                p.append((x2 + 9 * math.cos(a + da), y2 + 9 * math.sin(a + da)))
            pts = " ".join(f"{px:.1f},{py:.1f}" for px, py in p)
            self.add(f'<polygon points="{pts}" class="f-{role}"/>')

    def machine(self, x, y, w, kind, name, sub=None, lamp=None, faint=False, h=72):
        """A card for one machine, as the app's fleet page draws it."""
        self.card(x, y, w, h, fill="bg" if faint else "surface", stroke="strong" if faint else "border", dash=faint)
        self.glyph(kind, x + 16, y + (h - 40) / 2, faint=faint)
        tx = x + 68
        room = w - 68 - 14
        if sub:
            self.text(tx, y + h / 2 - 3, name, 19, "b", "faint" if faint else "text", fit=room)
            if lamp is not None:
                self.lamp(tx + 4, y + h / 2 + 15, lamp)
                self.text(tx + 15, y + h / 2 + 21, sub, 16, "r", "muted", fit=room - 15)
            else:
                self.text(tx, y + h / 2 + 21, sub, 16, "r", "muted", fit=room)
        else:
            self.text(tx, y + h / 2 + 7, name, 19, "b", "faint" if faint else "text", fit=room)

    def row(self, x, y, icon, s, room, role="text", icon_role=None):
        """A line of a list, with a check, a cross or a wait before it."""
        self.icon(icon, x, y - 15, 20, icon_role or ("muted" if icon != "check" else "text"))
        self.text(x + 30, y, s, 16, "r", role, fit=room - 30)

    def label(self, x, y, s, fit=W - 40):
        self.text(x, y, s, 16, "m", "muted", fit=fit)

    def svg(self, theme):
        c = THEMES[theme]
        css = [f".f-{k}{{fill:{v}}}.s-{k}{{stroke:{v}}}" for k, v in c.items()]
        css.append(".hr,.hm,.hb{font-family:HG,'Host Grotesk',system-ui,-apple-system,'Segoe UI',sans-serif}")
        css.append(".hr{font-weight:400}.hm{font-weight:500}.hb{font-weight:600}")
        css.append(".mmono{font-family:MM,'Martian Mono',ui-monospace,Menlo,Consolas,monospace}")
        return (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{self.h}" '
            f'viewBox="0 0 {W} {self.h}" role="img" aria-labelledby="t">'
            f'<title id="t">{esc(self.alt)}</title><style>{FONT_CSS}{"".join(css)}</style>'
            + "".join(self.out)
            + "</svg>\n"
        )


# ---------------------------------------------------------------- pictures

PICS = []


def pic(name, height, alt):
    p = Pic(name, height, alt)
    PICS.append(p)
    return p


def network():
    p = pic(
        "network",
        488,
        "Inside your tailnet, phone and laptop each connect to desk. desk listens only on its "
        "tailnet address and checks two things: Tailscale says the caller is signed in as you, "
        "and the roster lists its key. Outside the tailnet, the internet finds no open port, "
        "and there is no server of Pace Remote's at all.",
    )
    p.rect(20, 20, 520, 336, 16, fill="bg", stroke="strong", sw=1.5)
    p.label(40, 52, "Your Tailnet")
    p.machine(40, 72, 226, "phone", "phone", "Your device", lamp=True)
    p.machine(294, 72, 226, "laptop", "laptop", "Your device", lamp=True)
    p.arrow(153, 146, 153, 192, "text")
    p.arrow(407, 146, 407, 192, "text")
    p.card(40, 196, 480, 140)
    p.glyph("desktop", 56, 212)
    p.text(108, 229, "desk", 19, "b")
    p.text(108, 251, "Listens on its tailnet address only", 16, "r", "muted", fit=400)
    for i, (n, s) in enumerate(
        [("1", "Tailscale: is the caller signed in as you?"), ("2", "Roster: is its key in your fleet?")]
    ):
        y = 282 + i * 32
        p.rect(56, y - 18, 24, 24, 4, fill="sunken", stroke=None)
        p.text(68, y, n, 15, "mono", "text", anchor="middle")
        p.text(92, y, s, 16, "r", "text", fit=420)
    p.machine(20, 376, 252, "desktop", "The Internet", "Finds no open port", faint=True, h=92)
    p.machine(288, 376, 252, "server", "Our Servers", "There are none", faint=True, h=92)


def roster():
    p = pic(
        "roster",
        736,
        "Five machines, phone, laptop, desk, studio and tablet, each keep a copy of the "
        "roster; three hold version 7 and two still hold version 6. When laptop (version 7) "
        "connects to studio (version 6), studio takes version 7, but only because the fleet's "
        "root key signed it and it is newer. The roster lists each member, its keys and whether "
        "it is an admin device, and the keys that were removed.",
    )
    p.label(20, 44, "Every machine keeps a copy")
    machines = [("phone", "phone", 7), ("laptop", "laptop", 7), ("desktop", "desk", 7),
                ("desktop", "studio", 6), ("phone", "tablet", 6)]
    for i, (kind, name, v) in enumerate(machines):
        x = 20 + i * 106
        p.card(x, 60, 96, 128)
        p.glyph(kind, x + 28, 76)
        p.text(x + 48, 140, name, 17, "b", "text", anchor="middle")
        p.rect(x + 26, 152, 44, 24, 6, fill="sunken", stroke=None)
        p.text(x + 48, 169, f"v{v}", 15, "mono", "text" if v == 7 else "faint", anchor="middle")

    p.label(20, 230, "When two meet, the older copy takes the newer")
    p.machine(20, 246, 180, "laptop", "laptop", "Holds v7")
    p.machine(360, 246, 180, "desktop", "studio", "Holds v6")
    p.text(280, 272, "roster v7", 15, "mono", "text", anchor="middle")
    p.arrow(208, 290, 352, 290, "text")
    p.card(20, 334, 520, 128)
    p.text(40, 366, "studio keeps v7 only if", 17, "b", fit=480)
    p.row(40, 400, "check", "The fleet's root key signed it", 480)
    p.row(40, 432, "check", "It is newer than the copy studio holds", 480)

    p.label(20, 500, "What a roster says")
    p.card(20, 516, 520, 200, fill="sunken", stroke=None)
    p.keycap(36, 532, 28)
    p.text(76, 552, "Roster v7, signed by the root key", 17, "b", fit=440)
    lines = [
        ("member", "phone", "admin device"),
        ("member", "laptop", "admin device"),
        ("member", "desk", ""),
        ("member", "studio", ""),
        ("member", "tablet", ""),
        ("removed", "2 keys", ""),
    ]
    for i, (a, b, c) in enumerate(lines):
        y = 590 + i * 22
        p.text(40, y, a, 14, "mono", "faint")
        p.text(132, y, b, 14, "mono", "text")
        if c:
            p.text(252, y, c, 14, "mono", "muted")


def admin():
    p = pic(
        "admin",
        596,
        "Left: phone and laptop, the devices you carry, hold the fleet's root key as admin "
        "devices. Right: desk, studio and server, which share their screens, never hold it. "
        "Below: with every admin device off, opening a computer, shells and files, SSH from "
        "every device, passing the roster on and audit copies still work; adding or removing "
        "a device, making an admin device and reading audit logs wait for an admin device.",
    )
    p.label(20, 44, "Hold the Root Key", fit=250)
    p.label(290, 44, "Never Hold It", fit=250)
    for i, (kind, name) in enumerate([("phone", "phone"), ("laptop", "laptop")]):
        y = 60 + i * 84
        p.machine(20, y, 250, kind, name, "You carry it")
        p.keycap(222, y + 20)
    for i, (kind, name, sub) in enumerate(
        [("desktop", "desk", "Shares its screen"), ("desktop", "studio", "Shares its screen"),
         ("server", "server", "Shares its screen")]
    ):
        p.machine(290, 60 + i * 84, 250, kind, name, sub)

    p.label(20, 350, "With every admin device off")
    p.card(20, 366, 250, 210)
    p.text(36, 396, "Still Works", 17, "b")
    for i, s in enumerate(["Opening a computer", "Shells and files", "SSH from every device",
                           "Passing the roster on", "Audit copies"]):
        p.row(36, 430 + i * 30, "check", s, 218)
    p.card(290, 366, 250, 210)
    p.text(306, 396, "Waits for an Admin Device", 17, "b", fit=220)
    for i, s in enumerate(["Adding a device", "Removing a device", "Making an admin device",
                           "Reading audit logs"]):
        p.row(306, 430 + i * 30, "wait", s, 218)


def recovery():
    p = pic(
        "recovery",
        716,
        "From top to bottom: the recovery code, kept on paper or in a password manager and on "
        "no device, names the fleet's root key. The root key, on admin devices only, signs the "
        "roster and requests to read audit logs. The roster "
        "lists each machine's device key, which is made on that machine and never leaves it. "
        "Below, the chain of handovers: link 1, signed by root key A, names the code; link 2, "
        "signed by the code, names root key B after a device was stolen.",
    )
    # The code
    p.card(20, 20, 520, 104)
    p.icon("paper", 36, 36, 24, "text")
    p.text(72, 54, "Recovery Code", 19, "b")
    p.text(36, 84, "On paper or in a password manager. On no device.", 16, "r", "muted", fit=488)
    p.text(36, 110, "•••• " * 7 + "••••", 15, "mono", "text", fit=488)
    p.arrow(64, 128, 64, 172, "text")
    p.text(84, 156, "names which root key is the fleet's", 16, "r", "muted", fit=440)
    # The root key
    p.rect(20, 176, 520, 72, 12, fill="accent", stroke=None)
    p.icon("key", 36, 196, 32, "on-accent")
    p.text(84, 207, "Root Key", 19, "b", "on-accent")
    p.text(84, 230, "On admin devices only", 16, "r", "on-accent")
    p.arrow(64, 252, 64, 296, "text")
    p.text(84, 280, "signs", 16, "r", "muted")
    # What it signs
    p.card(20, 300, 520, 72)
    x = 36
    for s in ["Roster", "Audit Reads"]:
        w = width(s, 16, "m") + 28
        p.rect(x, 320, w, 32, 8, fill="sunken", stroke=None)
        p.text(x + w / 2, 341, s, 16, "m", "text", anchor="middle")
        x += w + 10
    assert x <= 530
    p.arrow(64, 376, 64, 420, "text")
    p.text(84, 404, "the roster lists", 16, "r", "muted")
    p.card(20, 424, 520, 72)
    p.text(36, 454, "Device Keys", 19, "b")
    p.text(36, 478, "Made on each machine. Never leave it.", 16, "r", "muted", fit=488)

    p.label(20, 536, "The chain of handovers")
    p.card(20, 552, 236, 92)
    p.text(36, 582, "Link 1", 17, "b")
    p.text(36, 606, "Root key A names", 16, "r", "muted", fit=206)
    p.text(36, 628, "the code", 16, "r", "muted", fit=206)
    p.arrow(260, 598, 300, 598, "text")
    p.card(304, 552, 236, 92)
    p.text(320, 582, "Link 2", 17, "b")
    p.text(320, 606, "The code names key B:", 16, "r", "muted", fit=206)
    p.text(320, 628, "a device was stolen", 16, "r", "muted", fit=206)
    p.text(20, 676, "Only the code adds a link. Each machine keeps", 16, "r", "text", fit=520)
    p.text(20, 698, "the chain it saw first and takes it only longer.", 16, "r", "text", fit=520)


def audit():
    p = pic(
        "audit",
        548,
        "studio's audit log as three lines, numbered 41 to 43: a viewing session from phone, "
        "then an SSH login from laptop and a kept shell it started. Each line holds the hash of the "
        "line before it and is signed by studio. As each line is written, studio hands it to "
        "desk and up to three more computers, which keep a copy they never change.",
    )
    p.label(20, 44, "studio's audit log")
    entries = [
        ("#41", "phone", "Viewing session", "7a03…", "4be1…"),
        ("#42", "laptop", "SSH login", "4be1…", "9f2c…"),
        ("#43", "laptop", "Kept shell started: build", "9f2c…", "c871…"),
    ]
    for i, (n, who, what, prev, own) in enumerate(entries):
        y = 60 + i * 96
        p.card(20, y, 520, 72)
        p.text(36, y + 30, n, 15, "mono", "faint")
        p.text(84, y + 30, who, 17, "b")
        p.text(84, y + 56, what, 16, "r", "muted", fit=300)
        p.text(524, y + 30, f"prev {prev}", 14, "mono", "faint", anchor="end")
        p.text(524, y + 56, f"hash {own}", 14, "mono", "text", anchor="end")
    # Drawn over the cards: each line's hash is the next line's prev.
    for i in range(2):
        y = 60 + i * 96
        cx = 524 - width(entries[i][4], 14, "mono") / 2
        p.arrow(cx, y + 62, cx, y + 112, "text")
    p.label(20, 382, "Every line leaves studio as it is written")
    p.machine(20, 398, 220, "desktop", "studio", "Signs each line")
    p.machine(320, 398, 220, "desktop", "desk", "Witness")
    p.arrow(244, 434, 312, 434, "text")
    p.card(20, 490, 520, 40, fill="sunken", stroke=None)
    p.text(36, 516, "Up to four witnesses keep a copy and never change it.", 16, "r", "text", fit=488)


network()
roster()
admin()
recovery()
audit()


def embed(face):
    file, family, weight = FACES[face]
    font = TTFont(FONTS / file)
    opts = Options()
    opts.flavor = "woff2"
    opts.layout_features = ["kern", "tnum"]
    opts.name_IDs = [0, 1, 2]  # keep the copyright notice and the name
    sub = Subsetter(opts)
    sub.populate(text="".join(sorted(_used[face])) + "?")
    sub.subset(font)
    font.flavor = "woff2"
    buf = io.BytesIO()
    font.save(buf)
    data = base64.b64encode(buf.getvalue()).decode()
    return f"@font-face{{font-family:{family};font-weight:{weight};src:url(data:font/woff2;base64,{data}) format('woff2')}}"


FONT_CSS = "".join(embed(f) for f in FACES)

for p in PICS:
    for theme in THEMES:
        (HERE / f"{p.name}-{theme}.svg").write_text(p.svg(theme), encoding="utf-8")
        print(f"wrote {p.name}-{theme}.svg")

# The alt text, for the guide.
for p in PICS:
    print(f"\n{p.name}: {p.alt}")
