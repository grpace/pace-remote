#!/usr/bin/env python3
"""Records part of an X display as an animated WebP, with the pointer.

Made for the README's clip (docs/images/app/add-and-open.webp) with
permissive tools only: Pillow grabs the display and writes the WebP, and
the X server's XFixes extension gives the pointer's picture, which a grab
leaves out. This machine's FFmpeg may be a GPL build, so it is not used.

    picture-clip.py record --display :N --area WxH+X+Y --out FRAMES_DIR
        grabs frames until stopped (SIGINT or SIGTERM)
    picture-clip.py make FRAMES_DIR OUT.webp [--hold 1.4] [--quality Q]
        drops repeated frames, caps each still moment at --hold seconds,
        and writes an animated WebP that loops: lossless, or lossy at
        quality Q
"""

import argparse
import ctypes
import ctypes.util
import glob
import os
import signal
import time

from PIL import Image, ImageChops, ImageGrab


class XFixesCursorImage(ctypes.Structure):
    _fields_ = [
        ("x", ctypes.c_short), ("y", ctypes.c_short),
        ("width", ctypes.c_ushort), ("height", ctypes.c_ushort),
        ("xhot", ctypes.c_ushort), ("yhot", ctypes.c_ushort),
        ("cursor_serial", ctypes.c_ulong),
        ("pixels", ctypes.POINTER(ctypes.c_ulong)),
        ("atom", ctypes.c_ulong), ("name", ctypes.c_char_p),
    ]


class Pointer:
    """The pointer's picture and place, from XFixes."""

    def __init__(self, display: str):
        self.x11 = ctypes.CDLL(ctypes.util.find_library("X11"))
        self.xfixes = ctypes.CDLL(ctypes.util.find_library("Xfixes"))
        self.x11.XOpenDisplay.restype = ctypes.c_void_p
        self.x11.XFree.argtypes = [ctypes.c_void_p]
        self.xfixes.XFixesGetCursorImage.restype = ctypes.POINTER(XFixesCursorImage)
        self.xfixes.XFixesGetCursorImage.argtypes = [ctypes.c_void_p]
        self.dpy = self.x11.XOpenDisplay(display.encode())
        if not self.dpy:
            raise SystemExit(f"cannot open display {display}")

    def grab(self):
        ptr = self.xfixes.XFixesGetCursorImage(self.dpy)
        if not ptr:
            return None
        c = ptr.contents
        w, h = c.width, c.height
        # Each pixel is a premultiplied ARGB value in an unsigned long.
        raw = bytearray(w * h * 4)
        for i in range(w * h):
            v = c.pixels[i] & 0xFFFFFFFF
            a = v >> 24
            r, g, b = (v >> 16) & 255, (v >> 8) & 255, v & 255
            if a:
                r, g, b = (min(255, r * 255 // a), min(255, g * 255 // a), min(255, b * 255 // a))
            raw[i * 4:i * 4 + 4] = bytes((r, g, b, a))
        img = Image.frombytes("RGBA", (w, h), bytes(raw))
        place = (c.x - c.xhot, c.y - c.yhot)
        self.x11.XFree(ptr)
        return img, place


def record(args) -> None:
    size, _, at = args.area.partition("+")
    w, h = (int(n) for n in size.split("x"))
    x, y = (int(n) for n in at.split("+"))
    os.makedirs(args.out, exist_ok=True)
    pointer = Pointer(args.display)
    stop = []
    signal.signal(signal.SIGTERM, lambda *_: stop.append(1))
    signal.signal(signal.SIGINT, lambda *_: stop.append(1))
    start = time.monotonic()
    n = 0
    while not stop:
        t = time.monotonic() - start
        frame = ImageGrab.grab(bbox=(x, y, x + w, y + h), xdisplay=args.display).convert("RGB")
        p = pointer.grab()
        if p:
            img, (px, py) = p
            frame.paste(img, (px - x, py - y), img)
        frame.save(os.path.join(args.out, f"{n:05d}-{int(t * 1000):07d}.png"))
        n += 1
        time.sleep(max(0.0, 1 / args.fps - (time.monotonic() - start - t)))


def make(args) -> None:
    files = sorted(glob.glob(os.path.join(args.frames, "*.png")))
    if not files:
        raise SystemExit("no frames")
    stamps = [int(os.path.basename(f).split("-")[1][:-4]) for f in files]
    frames, durations = [], []
    last = None
    for i, f in enumerate(files):
        img = Image.open(f).convert("RGB")
        end = stamps[i + 1] if i + 1 < len(files) else stamps[i] + 1000
        if last is not None and ImageChops.difference(img, last).getbbox() is None:
            durations[-1] += end - stamps[i]
            continue
        frames.append(img)
        durations.append(end - stamps[i])
        last = img
    hold = int(args.hold * 1000)
    durations = [min(d, hold) for d in durations]
    durations[-1] = max(durations[-1], hold)
    # A desktop of photos and gradients costs several megabytes lossless;
    # --quality makes it lossy, which keeps text sharp at 85 and above.
    lossless = args.quality is None
    frames[0].save(args.out, save_all=True, append_images=frames[1:], duration=durations,
                   loop=0, lossless=lossless, method=4 if not lossless else 6,
                   quality=100 if lossless else args.quality)
    print(f"{args.out}: {len(frames)} frames, {sum(durations) / 1000:.1f} s, "
          f"{os.path.getsize(args.out) / 1e6:.2f} MB")


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("record")
    r.add_argument("--display", required=True)
    r.add_argument("--area", required=True)
    r.add_argument("--out", required=True)
    r.add_argument("--fps", type=float, default=10)
    m = sub.add_parser("make")
    m.add_argument("frames")
    m.add_argument("out")
    m.add_argument("--hold", type=float, default=1.4)
    m.add_argument("--quality", type=int, help="lossy, at this quality (0 to 100)")
    args = ap.parse_args()
    if args.cmd == "record":
        if int(args.display.lstrip(":").split(".")[0]) < 55:
            raise SystemExit(f"display {args.display} is below :55; those belong to the person at this machine")
        record(args)
    else:
        make(args)


if __name__ == "__main__":
    main()
