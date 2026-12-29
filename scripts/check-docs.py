#!/usr/bin/env python3
"""Checks the documentation for what goes stale when several people edit
the same documents. Run by scripts/ci.sh (its Docs step), or by hand:

    python3 scripts/check-docs.py

Each check prints what to fix, with the file and line. The checks:

  fences     every code fence in every Markdown file is closed
  links      every relative link names a file that exists, and every
             #anchor a heading (GitHub's rules) or an id in that file
  vectors    every test docs/protocol.md's Test Vectors table names exists
  old name   no tracked file names the product's old name, except the
             GitHub repository's, which still has it
  tokens     each platform's generated token file is current, and no theme
             writes a shared color, size or timing as a literal
  contrast   the kit's contrast floors (brand/README.md, "Color") hold for
             every pair of colors that meet, in both themes
  parity     every shared component brand/README.md's parity table lists
             is there, by its name, on every platform, but for a name the
             table marks (planned)

The checks that compare documents with the code are Rust tests, run with
the rest (cargo test): crates/pace-protocol/tests/docs.rs and
crates/pace-network/tests/docs.rs (docs/protocol.md against the messages and
signed documents), and docs_getting_started_shows_every_setting in
crates/pace-host/src/settings.rs (the settings sample).

Standard library only, so it needs nothing installed.
"""

import os
import re
import subprocess
import sys
import unicodedata

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# The product's earlier names, in any spelling. Nothing tracked may carry
# one: not a doc, a flag, an identifier or an address.
OLD_NAME = re.compile(r"beam[\s_-]?fleet|nomad[\s_-]?fleet", re.IGNORECASE)
# The first of them left its two initials on launch arguments and keys:
# a capitalized word glued to those two capital letters.
OLD_INITIALS = re.compile(r"(?<![A-Za-z])BF(?=[A-Z][a-z])")

problems = []


def problem(path, line, what):
    problems.append(f"{path}:{line}: {what}")


def tracked(pattern=None):
    """The repository's files, and new ones not yet added that Git does
    not ignore."""
    args = ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"]
    if pattern:
        args.append(pattern)
    out = subprocess.run(args, cwd=ROOT, capture_output=True, check=True).stdout
    return sorted({p for p in out.decode().split("\0") if p and os.path.isfile(os.path.join(ROOT, p))})


def read(path):
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        return f.read().split("\n")


FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")


def unfenced(lines):
    """Yields (number, line) for the lines outside code fences, and
    reports a fence left open."""
    fence = None
    for n, line in enumerate(lines, 1):
        m = FENCE.match(line)
        if fence is None:
            if m and not (m.group(1)[0] == "`" and "`" in m.group(2)):
                fence = (m.group(1), n)
                continue
            yield n, line
        elif m and m.group(1)[0] == fence[0][0] and len(m.group(1)) >= len(fence[0]) and not m.group(2).strip():
            fence = None
    if fence is not None:
        yield None, fence


def without_code_spans(line):
    return re.sub(r"(`+)(?:(?!\1).)+?\1", "", line)


def slug(heading):
    """GitHub's anchor for a heading: the text as shown, lowercased, with
    everything but letters, digits, spaces, hyphens and underscores
    removed, and spaces made hyphens."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", heading)  # links show their text
    text = re.sub(r"<[^>]+>", "", text)  # HTML tags
    text = text.replace("`", "").replace("*", "")
    text = text.strip().lower()
    out = []
    for c in text:
        cat = unicodedata.category(c)
        if c in " -_" or cat[0] in "LN":
            out.append("-" if c == " " else c)
    return "".join(out)


def anchors(path, cache={}):
    if path in cache:
        return cache[path]
    found = set()
    counts = {}
    lines = read(path)
    for n, line in unfenced(lines):
        if n is None:
            continue
        m = re.match(r"^ {0,3}#{1,6}\s+(.*?)\s*#*\s*$", line)
        if m:
            base = slug(m.group(1))
            k = counts.get(base, 0)
            counts[base] = k + 1
            found.add(base if k == 0 else f"{base}-{k}")
        for m in re.finditer(r"""<a\s+(?:id|name)=["']([^"']+)["']""", line):
            found.add(m.group(1))
    cache[path] = found
    return found


LINK = re.compile(r"!?\[(?:[^\[\]]|\[[^\]]*\])*\]\(\s*<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\s*\)")
REFDEF = re.compile(r"^ {0,3}\[[^\]]+\]:\s*<?(\S+?)>?(?:\s|$)")
HTML_LINK = re.compile(r"""(?:href|src|srcset)=["']([^"']+)["']""")


def check_fences_and_links(md_files):
    for path in md_files:
        lines = read(path)
        for n, line in unfenced(lines):
            if n is None:
                fence, at = line
                problem(path, at, f"the code fence {fence} opened here is never closed: add a closing {fence}")
                break
            text = without_code_spans(line)
            targets = [m.group(1) for m in LINK.finditer(text)]
            m = REFDEF.match(text)
            if m:
                targets.append(m.group(1))
            targets += [t for m in HTML_LINK.finditer(text) for t in m.group(1).split(",")]
            for target in targets:
                check_link(path, n, target.strip().split(" ")[0])


def check_link(path, n, target):
    if not target or re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*:", target) or target.startswith("//"):
        return  # a URL with a scheme: https:, mailto:
    file, _, anchor = target.partition("#")
    file = file.split("?")[0]
    if file:
        resolved = os.path.normpath(os.path.join(os.path.dirname(path), file))
        if not os.path.exists(os.path.join(ROOT, resolved)):
            problem(path, n, f"the link to {target} names a file that does not exist")
            return
    else:
        resolved = path
    if anchor and resolved.endswith(".md") and os.path.isfile(os.path.join(ROOT, resolved)):
        if anchor not in anchors(resolved):
            problem(path, n, f"the link to {target} names no heading in {resolved} (GitHub would make #{anchor} from a heading; check the heading's words)")


def check_vectors():
    path = "docs/protocol.md"
    lines = read(path)
    inside = False
    for n, line in enumerate(lines, 1):
        if line.startswith("## "):
            inside = line.startswith("## 14.") or "Test Vectors" in line
            continue
        if not inside:
            continue
        for m in re.finditer(r"`(crates/[^`]+\.rs)`: `([a-z0-9_]+)`", line):
            file, test = m.groups()
            full = os.path.join(ROOT, file)
            if not os.path.isfile(full):
                problem(path, n, f"the test vector table names {file}, which does not exist")
            elif not re.search(rf"\bfn {test}\b", open(full, encoding="utf-8").read()):
                problem(path, n, f"the test vector table names {test} in {file}, which has no such test")


def check_old_name():
    for path in tracked():
        try:
            text = open(os.path.join(ROOT, path), encoding="utf-8").read()
        except (UnicodeDecodeError, IsADirectoryError, FileNotFoundError):
            continue
        for n, line in enumerate(text.split("\n"), 1):
            for m in list(OLD_NAME.finditer(line)) + list(OLD_INITIALS.finditer(line)):
                problem(path, n, f"carries an old product name ({m.group(0)}): the product is Pace Remote (pace-remote, paceremote), and its repository is grpace/pace-remote")


# Each platform's theme, which takes every shared color and size from the
# file scripts/tokens.py writes for it, and what may not be written there
# as a literal: a 24-bit color, or a size or a timing as a number.
THEMES = {
    "crates/pace-brand/src/lib.rs": [
        (r"Rgba::hex\(0x[0-9A-Fa-f]{6}\)", "a color"),
        (r"pub const [A-Z0-9_]+: (f32|u32) = -?\d", "a size or a timing"),
    ],
    "crates/pace-app/src/theme.rs": [
        (r"\b0x[0-9A-Fa-f]{6}\b", "a color"),
        (r"pub const [A-Z0-9_]+: f32 = -?\d", "a size"),
    ],
    "apps/apple/PaceRemote/Theme.swift": [
        (r"\b0x[0-9A-Fa-f]{6}\b", "a color"),
        (r"static let (?!defaultValue)\w+(: (CGFloat|Double))? = -?\d", "a size or a timing"),
    ],
    "apps/android/app/src/main/kotlin/com/paceremote/app/Theme.kt": [
        (r"\b0x[0-9A-Fa-f]{8}\b", "a color"),
        (r"val \w+ = -?\d+(\.\d+)?\.dp\b", "a size"),
        (r"const val \w+ = -?\d", "a size or a timing"),
    ],
}


# The files that draw the shared components: a color, one of the kit's
# opacities or a motion's duration written here as a literal drifts from
# the other platforms the day the kit changes. A line that must keep one (an image drawn untinted,
# a mask) says why after `// not a kit color:`.
APP = "apps/android/app/src/main/kotlin/com/paceremote/app/"
SWIFT_COMPONENT = [
    (r"\b0x[0-9A-Fa-f]{6}\b|Color\(red:", "a color"),
    (r"\bColor\.(white|black|gray)\b", "a color"),
    (r"opacity\(0\.(45|75)\)", "one of the kit's opacities"),
    (r"\.(easeIn|easeOut|easeInOut|linear|spring|snappy|smooth)\((duration|response): *[0-9]", "a motion's duration"),
]
KOTLIN_COMPONENT = [
    (r"Color\(0x[0-9A-Fa-f]{8}\)", "a color"),
    (r"\bColor\.(White|Black|Gray)\b", "a color"),
    (r"\b0\.(45|75)f\b", "one of the kit's opacities"),
    (r"\btween\([1-9]|durationMillis *= *[1-9]", "a motion's duration"),
]
RUST_COMPONENT = [
    (r"\b0x[0-9A-Fa-f]{6}\b|Color32::from_rgb\(", "a color"),
    (r"Color32::(WHITE|BLACK)\b", "a color"),
    (r"gamma_multiply\(0\.(45|75)\)", "one of the kit's opacities"),
    (r"animate_\w+_with_time\([^)]*\b[0-9]+\.[0-9]+", "a motion's duration"),
]
COMPONENTS = {
    **{f"apps/apple/PaceRemote/{f}.swift": SWIFT_COMPONENT for f in ("Components", "FlowView", "Notices", "Gallery")},
    **{f"{APP}{f}.kt": KOTLIN_COMPONENT for f in ("Components", "FlowView", "Notices", "Corners", "Gallery")},
    **{f: RUST_COMPONENT for f in (
        "crates/pace-app/src/flow.rs",
        "crates/pace-app/src/widgets.rs",
        "crates/pace-viewer/src/kit.rs",
        "crates/pace-viewer/src/session_bar.rs",
        "crates/pace-viewer/src/overlay.rs",
    )},
}


# What is drawn on what, and the least contrast it keeps (WCAG's ratio;
# brand/README.md, "Color"): roles of a theme, or of its accent.
GROUNDS = ("ground", "ground-hover", "background", "surface", "surface-sunken", "surface-hover", "popover")
FLOORS = [
    (("text",), GROUNDS + ("ground-quiet", "row-hover", "quiet"), 7.0),
    (("text-muted",), GROUNDS + ("ground-quiet", "row-hover", "quiet"), 4.5),
    (("text-faint",), ("ground", "background", "surface", "surface-sunken"), 4.5),
    (("warning-text", "danger-text", "accent-text"), ("ground", "background", "surface", "surface-sunken"), 4.5),
    (("live", "warning", "danger"), ("ground", "ground-hover", "background", "surface", "surface-hover"), 3.0),
    (("accent",), ("ground", "background", "surface"), 3.0),
    (("on-accent",), ("accent", "accent-hover"), 4.5),
]
# The page is one sheet lifted off the window's ground, so the two are told
# apart in either theme without a line between them.
SHEET_FLOOR = {"light": 1.18, "dark": 1.07}


def luminance(rgb):
    def linear(v):
        return v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4

    r, g, b = (linear(int(rgb[i : i + 2], 16) / 255) for i in (0, 2, 4))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    light, dark = sorted((luminance(a), luminance(b)), reverse=True)
    return (light + 0.05) / (dark + 0.05)


def check_contrast(tokens):
    path = "brand/tokens.json"
    kit = tokens.load()
    for theme, roles in kit["theme"].items():
        for name, accent in ((k, v) for k, v in kit["accent"].items() if isinstance(v, dict)):
            colors = {**roles, **accent[theme]}
            of = lambda role: tokens.resolve(kit, colors[role])
            for texts, grounds, floor in FLOORS:
                for text in texts:
                    for ground in grounds:
                        ratio = contrast(of(text), of(ground))
                        if ratio < floor:
                            problem(path, 1, f"{theme}, {name}: {text} on {ground} is {ratio:.2f}:1, under the kit's {floor}:1")
        apart = contrast(tokens.resolve(kit, roles["ground"]), tokens.resolve(kit, roles["background"]))
        if apart < SHEET_FLOOR[theme]:
            problem(path, 1, f"{theme}: the page and the window's ground are {apart:.2f}:1 apart, under {SHEET_FLOOR[theme]}:1")


def check_tokens():
    """The generated token files are what brand/tokens.json makes, and no
    theme or component writes a shared value as a literal."""
    import glob
    import importlib.util

    spec = importlib.util.spec_from_file_location("tokens", os.path.join(ROOT, "scripts", "tokens.py"))
    tokens = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tokens)
    for path in tokens.stale():
        problem(path, 1, "is not what brand/tokens.json makes: run python3 scripts/tokens.py")
    check_contrast(tokens)
    rules = dict(THEMES)
    rules.update(COMPONENTS)
    for f in glob.glob(os.path.join(ROOT, "crates/pace-app/src/widgets/*.rs")):
        rules[os.path.relpath(f, ROOT)] = RUST_COMPONENT
    for path, patterns in rules.items():
        for n, line in enumerate(read(path), 1):
            if "// not a kit color:" in line:
                continue
            code = line.split("//")[0]
            for pattern, what in patterns:
                if re.search(pattern, code):
                    problem(path, n, f"writes {what} as a literal: take it from the generated tokens (scripts/tokens.py), adding it to brand/tokens.json first if the kit lacks it")


# Where each column of brand/README.md's parity table is looked for: its
# folders, its files' extension, its language.
PARITY = [
    ("crates/pace-client/src", ".rs", "rust"),
    ("crates/pace-app/src crates/pace-brand/src", ".rs", "rust"),
    ("apps/apple/PaceRemote", ".swift", "swift"),
    ("apps/android/app/src/main/kotlin", ".kt", "kotlin"),
]
# How a name is defined: an item, or a line that starts with it (an
# enum's variant). A scoped name (`Walk::status_row`, `widgets::switch`)
# is looked for by its last part.
DEFINES = {
    "rust": r"\b(?:fn|struct|enum|const|static|mod|type|trait)\s+{n}\b|^\s*{n}\s*(?:\{{|\(|,|$)",
    "swift": r"\b(?:struct|class|enum|func|case|protocol|typealias|let|var)\s+{n}\b",
    "kotlin": r"\b(?:fun|class|object|interface|val|var|typealias)\s+{n}\b|^\s*{n}\s*(?:\(|,|;|$)",
}
# Blocks drawn too simply to need a row of their own: words, a heading, a
# line, a spinner with its sentence, a value that changed.
PARITY_PLAIN_BLOCKS = {"Text", "Heading", "Working", "Change", "Divider"}


def uncommented(text):
    """The source without its comments, so a name a comment mentions is
    never taken for a definition."""
    text = re.sub(r"/\*[\s\S]*?\*/", "", text)
    return re.sub(r"(?m)(^|\s)//.*$", r"\1", text)


def block_variants(flow):
    """The variants of `pub enum Block` in the flow's source."""
    m = re.search(r"\bpub enum Block\s*\{", flow)
    if not m:
        return set()
    depth, i = 0, m.end() - 1
    for j in range(i, len(flow)):
        depth += (flow[j] == "{") - (flow[j] == "}")
        if depth == 0:
            return set(re.findall(r"(?m)^    ([A-Z]\w*)\b", flow[i + 1 : j]))
    return set()


def parity_scope(dirs, ext):
    """The source under these folders, without comments."""
    out = []
    for d in dirs.split():
        for base, _, names in os.walk(os.path.join(ROOT, d)):
            for f in names:
                if f.endswith(ext):
                    out.append(uncommented(open(os.path.join(base, f), encoding="utf-8").read()))
    return "\n".join(out)


def defined(source, name, lang):
    """Whether `name` is defined in this source, by its last part."""
    last = [p for p in re.split(r"::|\.", name) if p][-1]
    return re.search(DEFINES[lang].format(n=re.escape(last)), source, re.M) is not None


def check_parity():
    """Every name brand/README.md's parity table gives a component is
    defined on its platform, and every block a flow can show has a row."""
    path = "brand/README.md"
    lines = read(path)
    try:
        start = lines.index("## Parity")
    except ValueError:
        problem(path, 1, "has no \"## Parity\" table naming each shared component on every platform")
        return
    sources = {}
    named = set()
    for n, line in enumerate(lines[start + 1 :], start + 2):
        if line.startswith("## "):
            break
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) != 5 or cells[0] in ("Component", "---") or set(cells[0]) <= {"-"}:
            continue
        for (dirs, ext, lang), cell in zip(PARITY, cells[1:]):
            # A name marked (planned) is what that platform will call it.
            for name in re.findall(r"`([^`]+)`(?! \(planned\))", cell):
                if "/" in name:
                    if not os.path.exists(os.path.join(ROOT, name)):
                        problem(path, n, f"{cells[0]}: {name} does not exist")
                    continue
                if dirs == PARITY[0][0] and name.startswith("Block::"):
                    named.add(name.split("::")[1])
                if (dirs, ext) not in sources:
                    sources[(dirs, ext)] = parity_scope(dirs, ext)
                if not defined(sources[(dirs, ext)], name, lang):
                    problem(path, n, f"{cells[0]}: {name} is not defined under {dirs}: rename it in the table and on every platform together, or build it where it is missing")
    # Every block a flow can show is drawn by a named piece on each
    # platform, or is one of the plain few.
    flow = uncommented(open(os.path.join(ROOT, "crates/pace-client/src/flow.rs"), encoding="utf-8").read())
    variants = block_variants(flow)
    for v in sorted(variants - named - PARITY_PLAIN_BLOCKS):
        problem(path, start + 1, f"the parity table has no row for Block::{v}: add one naming what draws it on every platform, or add it to PARITY_PLAIN_BLOCKS in scripts/check-docs.py if it is only words")


def main():
    md_files = tracked("*.md")
    check_fences_and_links(md_files)
    check_vectors()
    check_old_name()
    check_tokens()
    check_parity()
    for p in problems:
        print(p)
    if problems:
        print(f"\n{len(problems)} problem(s) in the documentation. Each line says the file, the line and what to fix.")
        return 1
    print(f"Docs: {len(md_files)} Markdown files: fences, links and anchors, test vectors and the old name all hold; every platform's theme takes its values from the generated tokens, and every shared component is on every platform or marked (planned).")
    return 0


if __name__ == "__main__":
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(0)
    sys.exit(main())
