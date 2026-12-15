#!/usr/bin/env python3
"""Pace Remote's apt and dnf repository, made from a release's packages.

    packaging/channels/linux-repos.py --packages DIR --out DIR --url URL
                                      [--key KEYID] [--channel stable|nightly]

Reads every .deb and .rpm in --packages (the files a stable release
publishes: scripts/package.sh deb and rpm) and writes into --out a folder to
serve as it is, at --url:

    pace-remote.asc                        the repository's public key
    pace-remote.repo                       dnf's description of the repository
    apt/pace-remote-<system>.sources       apt's, one for each suite below
    apt/pool/main/*.deb                    the packages
    apt/dists/<system>/                    one suite per system the .deb names
                                           (debian13, ubuntu26.04): Packages,
                                           Release, InRelease, Release.gpg
    rpm/fedora/<release>/<arch>/           the .rpm and its repodata

--key names the GnuPG key (in the keyring GNUPGHOME points at, or your own)
that signs the apt suites' Release files, each .rpm and dnf's repomd.xml.
Without it the repository is written unsigned, which no system accepts
without being told to: for trying the layout only.

--url says where the folder will be served; it is written into the two
descriptions and nowhere else, so a folder made for one place can be moved
by writing them again. With SOURCE_DATE_EPOCH set, every date in the
metadata is that one, so the same packages index to the same files (the
signatures excepted, which carry the time they were made).

Needs: python3, dpkg-deb, createrepo_c, and with --key gpg and rpmsign. The
release workflow runs it in a Fedora container: release.yml for every
release, kept as the run's artifact, and channels.yml for each stable
release it publishes; packaging/README.md, "Release Channels".
"""
import argparse
import calendar
import gzip
import hashlib
import os
import re
import shutil
import subprocess
import sys
import time

DEB = re.compile(r"^pace-remote-(?P<version>.+)-(?P<system>(debian|ubuntu)[0-9.]+)-(?P<arch>[a-z0-9]+)\.deb$")
RPM = re.compile(r"^pace-remote-(?P<version>.+)-fedora(?P<release>[0-9]+)-(?P<arch>[a-z0-9_]+)\.rpm$")


def now():
    """The time to write into the metadata: SOURCE_DATE_EPOCH when set."""
    epoch = os.environ.get("SOURCE_DATE_EPOCH")
    return int(epoch) if epoch else calendar.timegm(time.gmtime())


def die(message):
    print(f"linux-repos: {message}", file=sys.stderr)
    sys.exit(1)


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def need(tool, why):
    if shutil.which(tool) is None:
        die(f"{tool} is not installed ({why})")


def digests(path):
    sums = {"MD5Sum": hashlib.md5(), "SHA1": hashlib.sha1(), "SHA256": hashlib.sha256()}
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            for h in sums.values():
                h.update(block)
    return {name: h.hexdigest() for name, h in sums.items()}


def sign_release(release, key):
    folder = os.path.dirname(release)
    base = ["gpg", "--batch", "--yes", "--local-user", key, "--digest-algo", "SHA256"]
    run(*base, "--clearsign", "--output", os.path.join(folder, "InRelease"), release)
    run(*base, "--armor", "--detach-sign", "--output", os.path.join(folder, "Release.gpg"), release)


def apt(debs, out, key, channel):
    root = os.path.join(out, "apt")
    pool = os.path.join(root, "pool", "main")
    os.makedirs(pool, exist_ok=True)
    suites = {}
    for path in debs:
        found = DEB.match(os.path.basename(path))
        if not found:
            die(f"{os.path.basename(path)} is not named as scripts/package.sh names a .deb")
        suites.setdefault(found["system"], []).append((path, found["arch"]))
    for suite, files in sorted(suites.items()):
        arches = sorted({arch for _, arch in files})
        listed = []
        for arch in arches:
            stanzas = []
            for path, file_arch in files:
                if file_arch != arch:
                    continue
                name = os.path.basename(path)
                shutil.copy2(path, os.path.join(pool, name))
                control = subprocess.run(
                    ["dpkg-deb", "--field", path], check=True, capture_output=True, text=True
                ).stdout.rstrip("\n")
                sums = digests(path)
                stanzas.append(
                    f"{control}\nFilename: pool/main/{name}\nSize: {os.path.getsize(path)}\n"
                    f"MD5sum: {sums['MD5Sum']}\nSHA1: {sums['SHA1']}\nSHA256: {sums['SHA256']}\n"
                )
            folder = os.path.join(root, "dists", suite, "main", f"binary-{arch}")
            os.makedirs(folder, exist_ok=True)
            packages = "\n".join(stanzas).encode()
            with open(os.path.join(folder, "Packages"), "wb") as f:
                f.write(packages)
            with gzip.GzipFile(os.path.join(folder, "Packages.gz"), "wb", mtime=0) as f:
                f.write(packages)
            listed += [f"main/binary-{arch}/Packages", f"main/binary-{arch}/Packages.gz"]
        dist = os.path.join(root, "dists", suite)
        lines = [
            "Origin: Pace Remote",
            "Label: Pace Remote",
            f"Suite: {suite}",
            f"Codename: {suite}",
            "Date: " + time.strftime("%a, %d %b %Y %H:%M:%S UTC", time.gmtime(now())),
            f"Architectures: {' '.join(arches)}",
            "Components: main",
            f"Description: Pace Remote's {channel} releases",
        ]
        for field in ("MD5Sum", "SHA1", "SHA256"):
            lines.append(f"{field}:")
            for rel in listed:
                path = os.path.join(dist, rel)
                lines.append(f" {digests(path)[field]} {os.path.getsize(path):>16} {rel}")
        release = os.path.join(dist, "Release")
        with open(release, "w") as f:
            f.write("\n".join(lines) + "\n")
        if key:
            sign_release(release, key)
        print(f"apt: {suite} ({', '.join(arches)}), {len(files)} package(s)")


def dnf(rpms, out, key):
    releases = {}
    for path in rpms:
        found = RPM.match(os.path.basename(path))
        if not found:
            die(f"{os.path.basename(path)} is not named as scripts/package.sh names an .rpm")
        releases.setdefault((found["release"], found["arch"]), []).append(path)
    for (release, arch), files in sorted(releases.items()):
        folder = os.path.join(out, "rpm", "fedora", release, arch)
        os.makedirs(folder, exist_ok=True)
        for path in files:
            copy = os.path.join(folder, os.path.basename(path))
            shutil.copy2(path, copy)
            if key:
                run("rpmsign", "--define", f"_gpg_name {key}", "--addsign", copy, stdout=subprocess.DEVNULL)
        stamp = ["--revision", str(now()), "--set-timestamp-to-revision"] if "SOURCE_DATE_EPOCH" in os.environ else []
        run("createrepo_c", "--quiet", *stamp, folder)
        if key:
            repomd = os.path.join(folder, "repodata", "repomd.xml")
            run("gpg", "--batch", "--yes", "--local-user", key, "--armor", "--detach-sign",
                "--output", repomd + ".asc", repomd)
        print(f"dnf: fedora {release} ({arch}), {len(files)} package(s)")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--packages", required=True, help="the folder holding the release's .deb and .rpm files")
    parser.add_argument("--out", required=True, help="an empty folder to write the repository into")
    parser.add_argument("--key", help="the GnuPG key that signs (its id or fingerprint)")
    parser.add_argument("--url", required=True,
                        help="where --out will be served, for pace-remote.repo and the .sources files")
    parser.add_argument("--channel", choices=["stable", "nightly"], default="stable",
                        help="which releases the repository carries: it names the repository")
    args = parser.parse_args()

    need("dpkg-deb", "Fedora: dnf install dpkg; Debian and Ubuntu: it is there")
    need("createrepo_c", "Fedora: dnf install createrepo_c; Debian and Ubuntu: apt install createrepo-c")
    if args.key:
        need("gpg", "dnf or apt install gnupg2")
        need("rpmsign", "Fedora: dnf install rpm-sign; Debian and Ubuntu: apt install rpm")
    names = sorted(os.listdir(args.packages))
    debs = [os.path.join(args.packages, n) for n in names if n.endswith(".deb")]
    rpms = [os.path.join(args.packages, n) for n in names if n.endswith(".rpm")]
    if not debs and not rpms:
        die(f"no .deb or .rpm in {args.packages}")
    if os.path.exists(args.out) and os.listdir(args.out):
        die(f"{args.out} is not empty")
    os.makedirs(args.out, exist_ok=True)
    url = args.url.rstrip("/")

    apt(debs, args.out, args.key, args.channel)
    dnf(rpms, args.out, args.key)
    # A nightly repository has a name of its own, so it can sit beside the
    # stable one.
    repo_id = "pace-remote" if args.channel == "stable" else f"pace-remote-{args.channel}"
    title = "Pace Remote" if args.channel == "stable" else f"Pace Remote ({args.channel})"
    for suite in sorted(os.listdir(os.path.join(args.out, "apt", "dists"))) if debs else []:
        with open(os.path.join(args.out, "apt", f"{repo_id}-{suite}.sources"), "w") as f:
            f.write(
                "Types: deb\n"
                f"URIs: {url}/apt\n"
                f"Suites: {suite}\n"
                "Components: main\n"
                + ("Signed-By: /etc/apt/keyrings/pace-remote.asc\n" if args.key else "Trusted: yes\n")
            )
    if rpms:
        with open(os.path.join(args.out, "pace-remote.repo"), "w") as f:
            f.write(
                f"[{repo_id}]\n"
                f"name={title}\n"
                f"baseurl={url}/rpm/fedora/$releasever/$basearch\n"
                "enabled=1\n"
                f"gpgcheck={1 if args.key else 0}\n"
                f"repo_gpgcheck={1 if args.key else 0}\n"
                + (f"gpgkey={url}/pace-remote.asc\n" if args.key else "")
            )
    if args.key:
        with open(os.path.join(args.out, "pace-remote.asc"), "wb") as f:
            f.write(run("gpg", "--batch", "--armor", "--export", args.key, capture_output=True).stdout)
    else:
        print("unsigned: no --key, so apt and dnf will refuse this repository unless told to trust it")
    # GitHub Pages runs Jekyll on a folder unless told not to.
    open(os.path.join(args.out, ".nojekyll"), "w").close()
    print(f"wrote {args.out}, to be served at {url}")


if __name__ == "__main__":
    main()
