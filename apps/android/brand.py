#!/usr/bin/env python3
"""Turns the brand kit's logo and icon into Android vector drawables.

    brand.py BRAND_DIR RES_DIR

The kit's files (brand/logo, brand/icon) are small SVGs made by
brand/build.py: rectangles, paths, groups that move and scale, and one
top-to-bottom gradient on the icon's tile. Android draws vectors from its
own XML, so scripts/build-android.sh runs this to write them, and the app
never carries a copy of the logo that could drift from the kit:

    drawable/logo.xml, drawable-night/logo.xml   the lockup, ink and paper
    drawable/wordmark.xml, drawable-night/...   the wordmark, ink and paper
    drawable/mark.xml                            the mark, for the rail
    drawable/ic_launcher_background.xml          the icon's tile
    drawable/ic_launcher_foreground.xml          the mark on it

It reads only what those files use and stops at anything else, so a
change to the kit that it cannot draw fails the build instead of drawing
wrong.
"""

import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

SVG = "{http://www.w3.org/2000/svg}"
HEAD = '<?xml version="1.0" encoding="utf-8"?>\n<!-- Made by apps/android/brand.py from brand/. Do not edit. -->\n'


def number(text):
    value = float(text)
    return str(int(value)) if value == int(value) else f"{value:g}"


def color(value, opacity=None):
    """#RRGGBB, with an opacity, as Android's #AARRGGBB."""
    if not re.fullmatch(r"#[0-9A-Fa-f]{6}", value):
        raise SystemExit(f"brand.py: a color it cannot read: {value}")
    alpha = "" if opacity is None else f"{round(float(opacity) * 255):02X}"
    return f"#{alpha}{value[1:].upper()}"


def rect_path(e):
    x, y = float(e.get("x", 0)), float(e.get("y", 0))
    w, h, r = float(e.get("width")), float(e.get("height")), float(e.get("rx", 0))
    n = number
    if r == 0:
        return f"M{n(x)},{n(y)}h{n(w)}v{n(h)}h{n(-w)}z"
    return (
        f"M{n(x + r)},{n(y)}h{n(w - 2 * r)}a{n(r)},{n(r)} 0 0 1 {n(r)},{n(r)}"
        f"v{n(h - 2 * r)}a{n(r)},{n(r)} 0 0 1 {n(-r)},{n(r)}"
        f"h{n(-(w - 2 * r))}a{n(r)},{n(r)} 0 0 1 {n(-r)},{n(-r)}"
        f"v{n(-(h - 2 * r))}a{n(r)},{n(r)} 0 0 1 {n(r)},{n(-r)}z"
    )


def gradients(svg):
    """Each linear gradient's stops, by id: [(offset, color)]."""
    found = {}
    for g in svg.iter(f"{SVG}linearGradient"):
        if (g.get("x1"), g.get("x2"), g.get("y1"), g.get("y2")) != ("0", "0", "0", "1"):
            raise SystemExit("brand.py: a gradient that is not top to bottom")
        found[g.get("id")] = [(s.get("offset"), color(s.get("stop-color"))) for s in g.iter(f"{SVG}stop")]
    return found


def shape(e, data, grads, box, pad):
    """One rectangle or path as a <path>. `box` is the shape's top and
    bottom, for a gradient that runs its height."""
    attrs = [f'android:pathData="{data}"']
    inner = ""
    fill = e.get("fill", "#000000")
    if fill.startswith("url(#"):
        stops = grads[fill[5:-1]]
        items = "".join(f'<item android:offset="{o}" android:color="{c}"/>' for o, c in stops)
        inner = (
            f'\n{pad}    <aapt:attr name="android:fillColor">'
            f'<gradient android:type="linear" android:startX="0" android:startY="{number(box[0])}" '
            f'android:endX="0" android:endY="{number(box[1])}">{items}</gradient></aapt:attr>\n{pad}'
        )
    elif fill != "none":
        attrs.append(f'android:fillColor="{color(fill, e.get("fill-opacity"))}"')
    if e.get("fill-rule") == "evenodd":
        attrs.append('android:fillType="evenOdd"')
    stroke = e.get("stroke")
    if stroke and stroke != "none":
        attrs.append(f'android:strokeColor="{color(stroke, e.get("stroke-opacity"))}"')
        attrs.append(f'android:strokeWidth="{number(e.get("stroke-width", "1"))}"')
        for name, to in (("stroke-linecap", "strokeLineCap"), ("stroke-linejoin", "strokeLineJoin")):
            if e.get(name):
                attrs.append(f'android:{to}="{e.get(name)}"')
    body = f"{pad}<path " + " ".join(attrs)
    return body + (f">{inner}</path>\n" if inner else "/>\n")


def group_open(transform, pad):
    attrs = []
    for name, args in re.findall(r"(\w+)\(([^)]*)\)", transform or ""):
        values = [float(v) for v in args.replace(",", " ").split()]
        if name == "translate":
            attrs += [f'android:translateX="{number(values[0])}"', f'android:translateY="{number(values[1] if len(values) > 1 else 0)}"']
        elif name == "scale":
            attrs += [f'android:scaleX="{number(values[0])}"', f'android:scaleY="{number(values[-1])}"']
        else:
            raise SystemExit(f"brand.py: a transform it cannot draw: {name}")
    # Android scales, then moves: the kit writes "translate(...) scale(...)",
    # which is the same thing. Two of one kind would not be.
    if len(attrs) > 4 or len(re.findall(r"translate", transform or "")) > 1:
        raise SystemExit(f"brand.py: a transform it cannot draw: {transform}")
    return f"{pad}<group " + " ".join(attrs) + ">\n" if attrs else f"{pad}<group>\n"


def draw(e, grads, pad="    "):
    tag = e.tag.replace(SVG, "")
    if tag == "defs":
        return ""
    if tag == "rect":
        y, h = float(e.get("y", 0)), float(e.get("height"))
        return shape(e, rect_path(e), grads, (y, y + h), pad)
    if tag == "path":
        return shape(e, e.get("d"), grads, (0, 0), pad)
    if tag == "g":
        inner = "".join(draw(child, grads, pad + "    ") for child in e)
        return group_open(e.get("transform"), pad) + inner + f"{pad}</group>\n"
    raise SystemExit(f"brand.py: an element it cannot draw: {tag}")


def vector(width, height, view_w, view_h, body):
    return (
        HEAD
        + '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        + '    xmlns:aapt="http://schemas.android.com/aapt"\n'
        + f'    android:width="{number(width)}dp" android:height="{number(height)}dp"\n'
        + f'    android:viewportWidth="{number(view_w)}" android:viewportHeight="{number(view_h)}">\n'
        + body
        + "</vector>\n"
    )


def whole(path):
    """A file of the kit as one drawable, at its own size. A view box that
    does not start at 0 (the wordmark's starts above its letters) is
    moved to."""
    svg = ET.parse(path).getroot()
    x, y, w, h = (float(v) for v in svg.get("viewBox").split())
    grads = gradients(svg)
    if not (x or y):
        return vector(w, h, w, h, "".join(draw(child, grads) for child in svg))
    body = "".join(draw(child, grads, "        ") for child in svg)
    return vector(
        w, h, w, h,
        f'    <group android:translateX="{number(-x)}" android:translateY="{number(-y)}">\n'
        + body
        + "    </group>\n",
    )


def icon(path):
    """The square icon as an adaptive icon's two layers. A layer is 108
    across and a launcher shows its middle 72, masked to its own shape: the
    kit's 64-unit tile is drawn across those 72 (as the kit's rule for iOS
    and Android has it, the system rounds the square itself), and the
    tile's shading runs on under the mask's edge."""
    svg = ET.parse(path).getroot()
    grads = gradients(svg)
    tile = next(e for e in svg if e.tag == f"{SVG}rect")
    stops = grads[tile.get("fill")[5:-1]]
    items = "".join(f'<item android:offset="{o}" android:color="{c}"/>' for o, c in stops)
    background = vector(
        108, 108, 108, 108,
        '    <path android:pathData="M0,0h108v108h-108z">\n'
        '        <aapt:attr name="android:fillColor"><gradient android:type="linear" android:startX="0" '
        f'android:startY="18" android:endX="0" android:endY="90">{items}</gradient></aapt:attr>\n'
        "    </path>\n",
    )
    mark = "".join(draw(e, grads, "        ") for e in svg if e.tag == f"{SVG}g")
    foreground = vector(
        108, 108, 108, 108,
        '    <group android:translateX="18" android:translateY="18" android:scaleX="1.125" android:scaleY="1.125">\n'
        + mark
        + "    </group>\n",
    )
    return background, foreground


def main():
    brand, res = Path(sys.argv[1]), Path(sys.argv[2])
    (res / "drawable").mkdir(parents=True, exist_ok=True)
    (res / "drawable-night").mkdir(parents=True, exist_ok=True)
    (res / "drawable" / "logo.xml").write_text(whole(brand / "logo" / "lockup.svg"))
    (res / "drawable-night" / "logo.xml").write_text(whole(brand / "logo" / "lockup-on-dark.svg"))
    # The mark alone, at the rail's top, where the app tints it.
    (res / "drawable" / "mark.xml").write_text(whole(brand / "logo" / "mark.svg"))
    # The wordmark alone, for About and the sidebar.
    (res / "drawable" / "wordmark.xml").write_text(whole(brand / "logo" / "wordmark.svg"))
    (res / "drawable-night" / "wordmark.xml").write_text(whole(brand / "logo" / "wordmark-on-dark.svg"))
    background, foreground = icon(brand / "icon" / "app-icon-square.svg")
    (res / "drawable" / "ic_launcher_background.xml").write_text(background)
    (res / "drawable" / "ic_launcher_foreground.xml").write_text(foreground)


if __name__ == "__main__":
    main()
