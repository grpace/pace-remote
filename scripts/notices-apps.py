#!/usr/bin/env python3
"""The parts of THIRD_PARTY_NOTICES.md that are not Rust crates and that a
tool can list: scripts/notices.sh runs this and appends what it prints.

    notices-apps.py go        the Go modules the built-in Tailscale links,
                              each with its own license file
    notices-apps.py android   the Java and Kotlin libraries the Android app
                              links, with the license each one's POM names

Both run offline. `go` needs Go and the modules in its module cache (a
build of go/tailnet put them there); `android` needs Java and the
libraries in .deps/gradle (a build of the Android app put them there).
Without them it exits with 3 and says why on stderr, and scripts/notices.sh
keeps that part of the committed file as it is.
"""

import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FENCE = "~~~~~~"

# Every platform the node is built for, and what gomobile links into the
# phone apps beside the node's own package.
GO_PLATFORMS = ["android/arm64", "android/amd64", "ios/arm64", "linux/amd64",
                "linux/arm64", "windows/amd64", "darwin/arm64"]
GO_PACKAGES = ["./mobile", "./cmd/pace-tailnet", "golang.org/x/mobile/bind/seq",
               "golang.org/x/mobile/bind/java", "golang.org/x/mobile/bind/objc"]
GO_TAGS = "ts_omit_peerapiserver"


def unavailable(why):
    print(f"notices-apps: {why}", file=sys.stderr)
    sys.exit(3)


def kind(text):
    """A license's short name, from its text: only for the heading."""
    t = " ".join(text.split())
    if "Apache License" in t and "Version 2.0" in t:
        return "Apache License 2.0"
    if "Mozilla Public License" in t and "2.0" in t:
        return "Mozilla Public License 2.0"
    if "Permission is hereby granted, free of charge" in t:
        return "MIT License"
    if "Permission to use, copy, modify, and/or distribute" in t or \
            "Permission to use, copy, modify, and distribute" in t:
        return "ISC License"
    if "Redistribution and use in source and binary forms" in t:
        if "Neither the name" in t or "names of its contributors" in t or "name of the copyright holder" in t:
            return "BSD 3-Clause License"
        return "BSD 2-Clause License"
    return "License"


def clean(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").split("\n")]
    while lines and not lines[0]:
        lines.pop(0)
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines)


def go():
    env = dict(os.environ)
    env["PATH"] = f"{Path.home()}/.local/bin:{env.get('PATH', '')}"
    # Offline, and nothing written to go.mod or go.sum.
    env.update(GOFLAGS="-mod=readonly", GOPROXY="off", GOTOOLCHAIN="local")
    tailnet = ROOT / "go" / "tailnet"
    try:
        goroot = subprocess.run(["go", "env", "GOROOT"], env=env, capture_output=True,
                                text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        unavailable("Go is not installed, so the Go modules were not listed")
    modules = {}
    for platform in GO_PLATFORMS:
        goos, goarch = platform.split("/")
        run = subprocess.run(
            ["go", "list", "-deps", "-tags", GO_TAGS, "-f",
             "{{with .Module}}{{if not .Main}}{{.Path}}\t{{.Version}}\t{{.Dir}}{{end}}{{end}}",
             *GO_PACKAGES],
            cwd=tailnet, env={**env, "GOOS": goos, "GOARCH": goarch, "CGO_ENABLED": "1"},
            capture_output=True, text=True)
        if run.returncode != 0:
            last = (run.stderr.strip().splitlines() or ["(no message)"])[-1]
            unavailable(f"go list failed for {platform} (are go/tailnet's modules downloaded?): {last}")
        for line in run.stdout.splitlines():
            if line.strip():
                path, version, folder = line.split("\t")
                modules[path] = (version, folder)

    # Modules with the same license text share one copy of it.
    texts = {}
    missing = []
    for path in sorted(modules):
        version, folder = modules[path]
        names = sorted(os.listdir(folder)) if folder and os.path.isdir(folder) else []
        licenses = [n for n in names if re.match(r"(?i)^(licen[cs]e|copying)(\.(md|txt))?$", n)]
        if not licenses:
            missing.append((path, version))
            continue
        parts = [clean(Path(folder, n).read_text(errors="replace")) for n in licenses]
        for extra in ("PATENTS", "NOTICE"):
            if extra in names:
                parts.append(clean(Path(folder, extra).read_text(errors="replace")))
        texts.setdefault("\n\n".join(parts), []).append((path, version))

    out = ["", "## Go Modules", "",
           "The Tailscale built into Pace Remote (`go/tailnet`) is compiled with",
           "Go's standard library and the Go modules below, on one platform or",
           "another, each under its own license file. Listed by `scripts/notices.sh`",
           "from `go list` for every platform the node is built for, with the",
           "license files from the module cache (`go/tailnet/go.sum` pins each one).",
           "", "### Go and Its Standard Library", "", FENCE + "text",
           clean(Path(goroot, "LICENSE").read_text()), FENCE]
    for text, users in sorted(texts.items(), key=lambda item: (kind(item[0]), item[1][0][0])):
        out += ["", f"### {kind(text)}", "", "Used by:", ""]
        out += [f"- [{p} {v}](https://pkg.go.dev/{p}@{v})" for p, v in users]
        out += ["", FENCE + "text", text, FENCE]
    if missing:
        out += ["", "### Not Found in the Module Cache", "",
                "Their license files were not in the module cache when this file was",
                "made, so only the module and version are listed:", ""]
        out += [f"- {p} {v}" for p, v in missing]
    print("\n".join(out))


def pom_licenses(cache, group, artifact, version, depth=0):
    """The licenses a library's POM names, following its parents."""
    folder = cache / group / artifact / version
    poms = sorted(folder.glob(f"*/{artifact}-{version}.pom")) if folder.is_dir() else []
    if not poms:
        # Read as "no license named", a cache without them made a page that
        # said so of a hundred libraries that name one.
        unavailable(f"{group}:{artifact} {version}'s POM is not in the Gradle cache: in apps/android, "
                    "GRADLE_USER_HOME=../../.deps/gradle ./gradlew --refresh-dependencies :app:dependencies")
    if depth > 5:
        return []
    root = ET.parse(poms[0]).getroot()
    ns = {"m": root.tag[1:].split("}")[0]} if root.tag.startswith("{") else {"m": ""}
    q = (lambda tag: f"m:{tag}") if ns["m"] else (lambda tag: tag)
    found = [(lic.findtext(q("name"), "", ns).strip(), lic.findtext(q("url"), "", ns).strip())
             for lic in root.findall(f"{q('licenses')}/{q('license')}", ns)]
    if found:
        return found
    parent = root.find(q("parent"), ns)
    if parent is None:
        return []
    return pom_licenses(cache, parent.findtext(q("groupId"), "", ns).strip(),
                        parent.findtext(q("artifactId"), "", ns).strip(),
                        parent.findtext(q("version"), "", ns).strip(), depth + 1)


def short(name, url):
    t = f"{name} {url}".lower()
    if "apache" in t:
        return "Apache License 2.0"
    if "mit" in t.split() or "mit license" in t or "opensource.org/licenses/mit" in t:
        return "MIT License"
    if "bsd" in t:
        return "BSD License"
    return name or url or "Not named in its POM"


def android():
    app = ROOT / "apps" / "android"
    home = Path(os.environ.get("GRADLE_USER_HOME") or ROOT / ".deps" / "gradle")
    cache = home / "caches" / "modules-2" / "files-2.1"
    if not cache.is_dir():
        unavailable(f"no Gradle cache at {home}: build the Android app first (scripts/build-android.sh)")
    try:
        run = subprocess.run(
            ["./gradlew", "--offline", "--console=plain", "-q", ":app:dependencies",
             "--configuration", "releaseRuntimeClasspath"],
            cwd=app, env={**os.environ, "GRADLE_USER_HOME": str(home)},
            capture_output=True, text=True)
    except OSError as e:
        unavailable(f"Gradle could not start: {e}")
    if run.returncode != 0:
        unavailable("Gradle could not list the app's libraries offline: "
                    + (run.stderr.strip().splitlines() or ["(no message)"])[-1])
    coordinate = re.compile(r"[+\\]--- ([^\s:]+):([^\s:]+):?(\S*)(?: -> (\S+))?(.*)$")
    libraries = {}
    for line in run.stdout.splitlines():
        m = coordinate.search(line)
        if not m or "(c)" in m.group(5) or "(n)" in m.group(5):
            continue
        group, artifact, version = m.group(1), m.group(2), m.group(4) or m.group(3)
        if group == "project" or not version:
            continue
        libraries[(group, artifact)] = version
    if not libraries:
        unavailable("Gradle listed no libraries for releaseRuntimeClasspath")

    by_license = {}
    texts = {}
    for (group, artifact), version in sorted(libraries.items()):
        # Kotlin Multiplatform libraries keep the Android code in an
        # `-android` library of their own (`ui.aar`), listed beside them.
        archives = sorted(a for a in (cache / group / artifact / version).glob("*/*.[ja]ar")
                          if not a.name.endswith("-sources.jar"))
        if not archives:
            continue  # a BOM or a multiplatform library's root: no code of its own
        found = pom_licenses(cache, group, artifact, version)
        names = sorted({short(n, u) for n, u in found}) or ["Not named in its POM"]
        # JNA is offered under the LGPL or Apache-2.0; Pace Remote takes Apache-2.0.
        if "Apache License 2.0" in names:
            names = ["Apache License 2.0"]
        name = " or ".join(names)
        entry = f"`{group}:{artifact}` {version}"
        by_license.setdefault(name, []).append(entry)
        if name != "Apache License 2.0":
            # Any other license's text, from the library itself.
            texts[entry] = license_in(archives[0]) or (
                f"(No license file in the library: see {found[0][1]})" if found and found[0][1]
                else "(No license file in the library, and its POM names none.)")

    out = ["", "## Android Libraries", "",
           "The Java and Kotlin libraries the Android app links, from Google's Maven",
           "repository and Maven Central. Listed by `scripts/notices.sh` from the",
           "app's resolved release dependencies (Gradle's `releaseRuntimeClasspath`),",
           "with the license each library's POM names. Where a library offers a",
           "choice (JNA: Apache-2.0 or LGPL-2.1), the one shown is the one Pace",
           "Remote uses it under. The Apache License 2.0's text is printed once,",
           "above, under Rust Crates; the native code inside these libraries is",
           "under \"Inside the Android Libraries\", above."]
    for name in sorted(by_license):
        out += ["", f"### {name}", ""]
        out += [f"- {entry}" for entry in by_license[name]]
        for entry in by_license[name]:
            if entry in texts:
                out += ["", f"{entry}:", "", FENCE + "text", texts[entry], FENCE]
    print("\n".join(out))


def license_in(archive):
    """The license file a .jar or an .aar carries, if it carries one."""
    import zipfile
    with zipfile.ZipFile(archive) as z:
        names = [n for n in z.namelist() if re.match(r"(?i)^(META-INF/)?licen[cs]e(\.(md|txt))?$", n)]
        if not names and archive.suffix == ".aar" and "classes.jar" in z.namelist():
            import io
            with zipfile.ZipFile(io.BytesIO(z.read("classes.jar"))) as inner:
                names = [n for n in inner.namelist() if re.match(r"(?i)^(META-INF/)?licen[cs]e(\.(md|txt))?$", n)]
                return clean(inner.read(names[0]).decode(errors="replace")) if names else None
        return clean(z.read(names[0]).decode(errors="replace")) if names else None


if __name__ == "__main__":
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(0)
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "go":
        go()
    elif what == "android":
        android()
    else:
        print("usage: notices-apps.py go|android", file=sys.stderr)
        sys.exit(2)
