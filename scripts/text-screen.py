#!/usr/bin/env python3
"""A text-heavy test screen: a code editor and a terminal full of small
colored text on a dark background, with the usual window chrome around
them. It is drawn as pictures, not by a real editor, so every run and
every machine shows exactly the same pixels.

    scripts/text-screen.py --display :71 [--every SECONDS] [--pages DIR] [--passing]

It shows page 0 full screen and moves to the next page every SECONDS, or
on SIGUSR1 when --every is not given, so a measurement can change the
whole screen when it is ready for it. With --pages DIR it also writes the
pages there as PNG and exits without showing anything.

The terminal shows a failing test run, red text being what 4:2:0 handles
worst. --passing shows a clean run instead, for pictures, and is never
used for measuring, so every measurement sees the same pixels.

Needs Python 3 with Tk (Fedora: python3-tkinter) and Pillow
(python3-pillow). The text is this repository's own source, shown under a
neutral path and prompt.
"""

import argparse
import os
import re
import signal
import sys
import tempfile

from PIL import Image, ImageDraw, ImageFont

W, H = 1920, 1080
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# A dark theme with saturated text colors: the case 4:2:0 handles worst.
BG = (30, 30, 30)
PANEL = (37, 37, 38)
CHROME = (51, 51, 52)
BORDER = (68, 68, 68)
TEXT = (212, 212, 212)
DIM = (133, 133, 133)
SELECT = (9, 71, 113)
STATUS = (0, 99, 156)
COLORS = {
    "keyword": (86, 156, 214),
    "control": (197, 134, 192),
    "type": (78, 201, 176),
    "string": (206, 145, 120),
    "number": (181, 206, 168),
    "comment": (106, 153, 85),
    "macro": (220, 220, 170),
    "attr": (156, 220, 254),
    "plain": TEXT,
}
KEYWORDS = set(
    "fn let mut pub use mod struct enum impl const static unsafe extern "
    "crate self Self super where as ref move dyn type trait async".split()
)
CONTROL = set("if else match for while loop return break continue in await".split())
TOKEN = re.compile(
    r"(?P<comment>//.*)|(?P<string>\"(?:[^\"\\]|\\.)*\"?)|(?P<attr>#!?\[[^\]]*\]?)"
    r"|(?P<macro>\b[a-z_]+!)|(?P<number>\b\d[\d_]*(?:\.\d+)?\w*)"
    r"|(?P<word>\b[A-Za-z_]\w*\b)|(?P<other>.)"
)

PAGES = [
    ("crates/pace-protocol/src/video.rs", 150),
    ("crates/pace-protocol/src/control.rs", 64),
    ("crates/pace-host/src/session.rs", 60),
    ("crates/pace-viewer/src/decode.rs", 236),
]

TERMINAL = [
    [("user@workstation", (106, 200, 120)), (":", TEXT), ("~/project", (97, 175, 239)), ("$ cargo test --release", TEXT)],
    [("   Compiling", (106, 200, 120)), (" pace-protocol v0.0.1 (~/project/crates/pace-protocol)", TEXT)],
    [("warning", (229, 192, 123)), (": unused variable: `frame_interval`", TEXT)],
    [("  --> ", (97, 175, 239)), ("crates/pace-viewer/src/net.rs:212:9", TEXT)],
    [("    Finished", (106, 200, 120)), (" `release` profile [optimized] target(s) in 41.07s", TEXT)],
    [("     Running", (106, 200, 120)), (" unittests src/lib.rs", TEXT)],
    [("test video::tests::parity_rebuilds_a_lost_fragment ... ", TEXT), ("ok", (106, 200, 120))],
    [("test video::tests::resend_asks_only_for_what_parity_cannot_cover ... ", TEXT), ("ok", (106, 200, 120))],
    [("test control::tests::older_peers_are_understood ... ", TEXT), ("FAILED", (240, 80, 80))],
    [("error", (240, 80, 80)), (": test failed, to rerun pass `-p pace-protocol --lib`", TEXT)],
    [("test result: ", TEXT), ("FAILED", (240, 80, 80)), (". 32 passed; ", TEXT), ("1 failed", (240, 80, 80)), ("; 0 ignored", (229, 192, 123))],
    [("user@workstation", (106, 200, 120)), (":", TEXT), ("~/project", (97, 175, 239)), ("$ ", TEXT)],
]

# --passing: the same run, every test passing, shown in order.
PASSING = [
    [("user@workstation", (106, 200, 120)), (":", TEXT), ("~/project", (97, 175, 239)), ("$ cargo test --release -p pace-protocol", TEXT)],
    [("   Compiling", (106, 200, 120)), (" pace-protocol v0.1.0 (~/project/crates/pace-protocol)", TEXT)],
    [("    Finished", (106, 200, 120)), (" `release` profile [optimized] target(s) in 41.07s", TEXT)],
    [("     Running", (106, 200, 120)), (" unittests src/lib.rs", TEXT)],
    [("test video::tests::parity_rebuilds_every_loss_pattern_it_covers ... ", TEXT), ("ok", (106, 200, 120))],
    [("test video::tests::accepts_fragments_in_any_order_and_ignores_duplicates ... ", TEXT), ("ok", (106, 200, 120))],
    [("test control::tests::round_trips_through_the_length_prefix ... ", TEXT), ("ok", (106, 200, 120))],
    [("", TEXT)],
    [("test result: ", TEXT), ("ok", (106, 200, 120)), (". 102 passed; 0 failed; 0 ignored", TEXT)],
    [("", TEXT)],
    [("user@workstation", (106, 200, 120)), (":", TEXT), ("~/project", (97, 175, 239)), ("$ ", TEXT)],
]

TREE = [
    (0, "PROJECT", True),
    (1, "crates", True),
    (2, "pace-host", True),
    (3, "shim", False),
    (3, "src", True),
    (4, "capture.rs", False),
    (4, "encode.rs", False),
    (4, "session.rs", False),
    (2, "pace-measure", False),
    (2, "pace-network", False),
    (2, "pace-protocol", True),
    (3, "src", True),
    (4, "control.rs", False),
    (4, "input.rs", False),
    (4, "lib.rs", False),
    (4, "video.rs", False),
    (2, "pace-viewer", True),
    (3, "src", True),
    (4, "decode.rs", False),
    (4, "window.rs", False),
    (1, "docs", False),
    (1, "scripts", False),
    (1, "Cargo.toml", False),
    (1, "README.md", False),
]


def font(size, bold=False):
    names = ["NotoSansMono-Bold.ttf" if bold else "NotoSansMono-Regular.ttf", "DejaVuSansMono.ttf"]
    for name in names:
        for folder in ["/usr/share/fonts/google-noto", "/usr/share/fonts/dejavu-sans-mono-fonts",
                       "/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/TTF"]:
            path = os.path.join(folder, name)
            if os.path.exists(path):
                return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def ui_font(size):
    for path in ["/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
                 "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
                 "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]:
        if os.path.exists(path):
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def highlight(line):
    for m in TOKEN.finditer(line):
        kind = m.lastgroup
        text = m.group()
        if kind == "word":
            if text in KEYWORDS:
                kind = "keyword"
            elif text in CONTROL:
                kind = "control"
            elif text[0].isupper():
                kind = "type"
            else:
                kind = "plain"
        elif kind == "other":
            kind = "plain"
        yield text, COLORS[kind]


def page(index, passing=False):
    path, start = PAGES[index % len(PAGES)]
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        lines = f.read().splitlines()
    img = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(img)
    mono, ui, ui_small = font(13), ui_font(13), ui_font(11)
    name = os.path.basename(path)

    # Title bar.
    d.rectangle([0, 0, W, 30], fill=CHROME)
    for i, c in enumerate([(237, 106, 94), (245, 191, 79), (98, 197, 84)]):
        d.ellipse([12 + i * 20, 9, 24 + i * 20, 21], fill=c)
    title = f"{name} - project - Editor"
    d.text(((W - d.textlength(title, font=ui)) / 2, 7), title, font=ui, fill=DIM)

    # Activity bar and side bar with the file tree.
    d.rectangle([0, 30, 48, H - 26], fill=CHROME)
    for i, c in enumerate([(200, 200, 200), DIM, DIM, DIM, (106, 200, 120)]):
        d.rounded_rectangle([12, 46 + i * 48, 36, 70 + i * 48], radius=4, outline=c, width=2)
    d.rectangle([48, 30, 300, H - 26], fill=PANEL)
    d.text((64, 40), "EXPLORER", font=ui_small, fill=DIM)
    for row, (depth, label, folder) in enumerate(TREE):
        y = 66 + row * 22
        if label == name:
            d.rectangle([48, y - 2, 300, y + 18], fill=SELECT)
        x = 60 + depth * 14
        icon = (220, 180, 90) if folder else ((222, 120, 80) if label.endswith(".rs") else (97, 175, 239))
        d.text((x, y), ("v " if folder else "  "), font=ui, fill=DIM)
        d.rectangle([x + 14, y + 4, x + 24, y + 14], fill=icon)
        d.text((x + 30, y), label, font=ui, fill=TEXT)

    # Tabs.
    d.rectangle([300, 30, W, 65], fill=PANEL)
    tabs = [name, "lib.rs", "Cargo.toml", "performance.md"]
    x = 300
    for i, tab in enumerate(tabs):
        width = int(d.textlength(tab, font=ui)) + 56
        d.rectangle([x, 30, x + width, 65], fill=BG if i == 0 else CHROME, outline=BORDER)
        d.rectangle([x + 12, 43, x + 20, 51], fill=(222, 120, 80) if tab.endswith(".rs") else (97, 175, 239))
        d.text((x + 28, 40), tab, font=ui, fill=TEXT if i == 0 else DIM)
        x += width
    d.text((316, 70), f"crates > {path.split('/')[1]} > src > {name}", font=ui_small, fill=DIM)

    # Code with line numbers.
    line_h, top = 19, 92
    rows = (740 - top) // line_h
    for row in range(rows):
        n = start + row
        if n > len(lines):
            break
        y = top + row * line_h
        if row == 7:
            d.rectangle([300, y - 1, W, y + line_h - 2], fill=(42, 45, 46))
        number = str(n)
        d.text((360 - d.textlength(number, font=mono), y), number, font=mono,
               fill=(198, 198, 198) if row == 7 else DIM)
        x = 384
        for text, color in highlight(lines[n - 1].replace("\t", "    ")):
            if x > W - 140:
                break
            d.text((x, y), text, font=mono, fill=color)
            x += d.textlength(text, font=mono)
    # Minimap.
    d.rectangle([W - 120, 65, W - 14, 740], fill=(37, 37, 38))
    for row, line in enumerate(lines[: 330]):
        y = 70 + row * 2
        if y > 736:
            break
        indent = len(line) - len(line.lstrip())
        length = min(len(line.strip()), 50)
        if length:
            c = COLORS["comment"] if line.strip().startswith("//") else (120, 120, 140)
            d.line([W - 116 + indent, y, W - 116 + indent + length, y], fill=c)

    # Terminal panel.
    d.rectangle([300, 750, W, H - 26], fill=BG, outline=BORDER)
    for i, label in enumerate(["PROBLEMS", "OUTPUT", "TERMINAL", "PORTS"]):
        d.text((316 + i * 110, 758), label, font=ui_small, fill=TEXT if label == "TERMINAL" else DIM)
    d.line([536, 776, 606, 776], fill=(97, 175, 239), width=2)
    lines_shown = PASSING if passing else TERMINAL[(index % 3):] + TERMINAL[: (index % 3)]
    for row, parts in enumerate(lines_shown):
        x, y = 316, 788 + row * line_h
        if y > H - 46:
            break
        for text, color in parts:
            d.text((x, y), text, font=mono, fill=color)
            x += d.textlength(text, font=mono)

    # Status bar.
    d.rectangle([0, H - 26, W, H], fill=STATUS)
    status = "main   0 errors  0 warnings" if passing else "main*   0 errors  1 warning"
    d.text((12, H - 21), status, font=ui, fill=(255, 255, 255))
    right = f"Ln {start + 7}, Col 9   Spaces: 4   UTF-8   LF   Rust"
    d.text((W - 16 - d.textlength(right, font=ui), H - 21), right, font=ui, fill=(255, 255, 255))
    return img


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--display")
    parser.add_argument("--every", type=float)
    parser.add_argument("--pages")
    parser.add_argument("--passing", action="store_true")
    args = parser.parse_args()

    out = args.pages or tempfile.mkdtemp(prefix="text-screen-")
    files = []
    for i in range(len(PAGES)):
        path = os.path.join(out, f"page{i}.png")
        page(i, args.passing).save(path)
        files.append(path)
    if args.pages:
        return

    import tkinter as tk

    root = tk.Tk(screenName=args.display)
    root.overrideredirect(True)
    root.geometry(f"{W}x{H}+0+0")
    images = [tk.PhotoImage(file=f) for f in files]
    label = tk.Label(root, image=images[0], borderwidth=0, highlightthickness=0)
    label.pack()
    state = {"page": 0, "flip": False}

    def show_next():
        state["page"] = (state["page"] + 1) % len(images)
        label.configure(image=images[state["page"]])

    def poll():
        if state["flip"]:
            state["flip"] = False
            show_next()
        root.after(5, poll)

    def tick():
        show_next()
        root.after(int(args.every * 1000), tick)

    signal.signal(signal.SIGUSR1, lambda *_: state.update(flip=True))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    if args.every:
        root.after(int(args.every * 1000), tick)
    root.after(5, poll)
    root.mainloop()


if __name__ == "__main__":
    main()
