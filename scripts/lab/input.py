#!/usr/bin/env python3
"""Pointer, keys and screenshots for a Linux lab machine, through QEMU.

The events go in through QEMU's own USB tablet and keyboard (QMP
input-send-event), so the machine's desktop sees a real input device, as it
would a person's; nothing runs inside the machine. Coordinates are the
machine's screen pixels, as in its screenshot.

    input.py DOMAIN shot FILE.png
    input.py DOMAIN click X Y [left|right|middle] [--double]
    input.py DOMAIN move X Y
    input.py DOMAIN drag X1 Y1 X2 Y2
    input.py DOMAIN scroll X Y up|down [N]
    input.py DOMAIN type TEXT          (US layout; \\n is Enter; - reads stdin)
    input.py DOMAIN key COMBO...       (ctrl-alt-t, super, ret, esc, shift-tab, f10)
"""
import json
import os
import struct
import subprocess
import sys
import tempfile
import time

CONNECT = os.environ.get("LIBVIRT_DEFAULT_URI", "qemu:///session")

PLAIN = {c: c for c in "abcdefghijklmnopqrstuvwxyz0123456789"}
PLAIN.update({" ": "spc", "\n": "ret", "\t": "tab", "-": "minus", "=": "equal",
              "[": "bracket_left", "]": "bracket_right", ";": "semicolon",
              "'": "apostrophe", "`": "grave_accent", "\\": "backslash",
              ",": "comma", ".": "dot", "/": "slash"})
SHIFTED = {"!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7",
           "*": "8", "(": "9", ")": "0", "_": "minus", "+": "equal",
           "{": "bracket_left", "}": "bracket_right", ":": "semicolon",
           '"': "apostrophe", "~": "grave_accent", "|": "backslash",
           "<": "comma", ">": "dot", "?": "slash"}
NAMES = {"ctrl": "ctrl", "alt": "alt", "shift": "shift", "super": "meta_l",
         "enter": "ret", "return": "ret", "escape": "esc", "space": "spc",
         "backspace": "backspace", "del": "delete", "pageup": "pgup",
         "pagedown": "pgdn", "altgr": "alt_r"}


def qmp(domain, command, arguments=None):
    message = {"execute": command}
    if arguments is not None:
        message["arguments"] = arguments
    out = subprocess.run(["virsh", "-c", CONNECT, "qemu-monitor-command", domain,
                          json.dumps(message)],
                         check=True, capture_output=True, text=True).stdout
    return json.loads(out).get("return")


def events(domain, evs):
    qmp(domain, "input-send-event", {"events": evs})


def shot(domain, path):
    # Through libvirt, which hands the picture to this program: QEMU itself
    # may not write outside libvirt's folders (SELinux).
    path = os.path.abspath(path)
    subprocess.run(["virsh", "-c", CONNECT, "screenshot", domain, "--file", path],
                   check=True, capture_output=True)
    with open(path, "rb") as f:
        head = f.read(24)
    return struct.unpack(">II", head[16:24])


def screen_size(domain):
    with tempfile.TemporaryDirectory() as d:
        return shot(domain, os.path.join(d, "s.png"))


def point(domain, x, y):
    w, h = screen_size(domain)
    ax = round(int(x) * 32767 / max(w - 1, 1))
    ay = round(int(y) * 32767 / max(h - 1, 1))
    return [{"type": "abs", "data": {"axis": "x", "value": ax}},
            {"type": "abs", "data": {"axis": "y", "value": ay}}]


def button(name, down):
    return {"type": "btn", "data": {"down": down, "button": name}}


def key(code, down):
    return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}


def press(domain, codes):
    events(domain, [key(c, True) for c in codes])
    time.sleep(0.03)
    events(domain, [key(c, False) for c in reversed(codes)])
    time.sleep(0.03)


def combo(text):
    codes = []
    for part in text.lower().split("-"):
        codes.append(NAMES.get(part, part))
    return codes


def type_text(domain, text):
    for ch in text:
        if ch in PLAIN:
            press(domain, [PLAIN[ch]])
        elif ch.isalpha() and ch.lower() in PLAIN:
            press(domain, ["shift", ch.lower()])
        elif ch in SHIFTED:
            press(domain, ["shift", SHIFTED[ch]])
        else:
            sys.exit(f"input: no US key types {ch!r}")


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    domain, what, args = sys.argv[1], sys.argv[2], sys.argv[3:]
    if what == "shot":
        w, h = shot(domain, args[0])
        print(f"{args[0]} {w}x{h}")
    elif what == "move":
        events(domain, point(domain, args[0], args[1]))
    elif what == "click":
        name = next((a for a in args[2:] if a in ("left", "right", "middle")), "left")
        events(domain, point(domain, args[0], args[1]))
        time.sleep(0.05)
        for _ in range(2 if "--double" in args else 1):
            events(domain, [button(name, True)])
            time.sleep(0.05)
            events(domain, [button(name, False)])
            time.sleep(0.08)
    elif what == "drag":
        events(domain, point(domain, args[0], args[1]))
        time.sleep(0.05)
        events(domain, [button("left", True)])
        x1, y1, x2, y2 = (int(a) for a in args[:4])
        for i in range(1, 11):
            events(domain, point(domain, x1 + (x2 - x1) * i // 10, y1 + (y2 - y1) * i // 10))
            time.sleep(0.03)
        events(domain, [button("left", False)])
    elif what == "scroll":
        events(domain, point(domain, args[0], args[1]))
        wheel = "wheel-up" if args[2] == "up" else "wheel-down"
        for _ in range(int(args[3]) if len(args) > 3 else 3):
            events(domain, [button(wheel, True)])
            events(domain, [button(wheel, False)])
            time.sleep(0.05)
    elif what == "type":
        text = sys.stdin.read().rstrip("\n") if args == ["-"] else " ".join(args)
        type_text(domain, text.replace("\\n", "\n"))
    elif what == "key":
        for c in args:
            press(domain, combo(c))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(0)
    main()
