#!/usr/bin/env python3
"""Checks files downloaded from a stable release against its stable.json.

    packaging/channels/check-assets.py --manifest VERIFIED.json --version X.Y.Z FILE...

VERIFIED.json is what `pace-release verify stable.json` printed: the
manifest, once its signature was checked against the keys built into the
programs. A stable manifest verifies only with the stable key, which
never enters CI. Each FILE must be named in it, under the release's own
download address, with the same size and SHA-256; the channels
(channels.yml) feed only files that pass, so what apt, dnf, the AUR and
Homebrew hand out is what the maintainer signed.
"""

import argparse
import hashlib
import json
import os
import sys


def die(message):
    print(f"check-assets: {message}", file=sys.stderr)
    sys.exit(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--manifest", required=True, help="the verified manifest, as JSON")
    parser.add_argument("--version", required=True, help="the release's version, such as 0.1.0")
    parser.add_argument("files", nargs="+")
    args = parser.parse_args()

    with open(args.manifest, encoding="utf-8") as f:
        manifest = json.load(f)
    if manifest.get("channel") != "stable":
        die(f"the manifest is for the {manifest.get('channel')!r} channel, not stable")
    if manifest.get("version") != args.version:
        die(f"the manifest is for version {manifest.get('version')!r}, not {args.version}")
    named = {}
    for artifact in manifest.get("artifacts", {}).values():
        url = artifact.get("url", "")
        if not url.startswith("https://") or f"/releases/download/v{args.version}/" not in url:
            die(f"the manifest names {url!r}, which is not this release's download")
        named[url.rsplit("/", 1)[-1]] = artifact

    for path in args.files:
        name = os.path.basename(path)
        artifact = named.get(name)
        if artifact is None:
            die(f"{name} is not in the signed manifest: sign stable.json with every file the channels carry")
        digest = hashlib.sha256()
        size = 0
        with open(path, "rb") as f:
            for block in iter(lambda: f.read(1 << 20), b""):
                digest.update(block)
                size += len(block)
        if size != artifact.get("size") or digest.hexdigest() != artifact.get("sha256", "").lower():
            die(f"{name} is not the file the signed manifest names (size {size}, SHA-256 {digest.hexdigest()})")
        print(f"{name}: as signed")


if __name__ == "__main__":
    main()
