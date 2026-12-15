#!/usr/bin/env bash
# Builds a Linux package twice, from two copies of the source in two
# different folders, and says whether the two files are the same bytes:
# the check that a published package is what its commit builds, whoever
# builds it (packaging/README.md, "Reproducible Builds").
#
#   scripts/reproduce.sh rpm      --in fedora:45
#   scripts/reproduce.sh deb      --in debian:13
#   scripts/reproduce.sh appimage --in ubuntu:22.04
#   scripts/reproduce.sh rpm --in fedora:45 --against pace-remote-…-fedora45-x86_64.rpm
#
# Options:
#   --in IMAGE      build inside a container of IMAGE, as scripts/package.sh does
#   --deps          install what the build needs first, as root (for CI,
#                   which already runs in the container)
#   --against FILE  build once and compare with FILE, a package someone
#                   else built: a published nightly, or the release
#                   workflow's own. Build with the version, channel and
#                   commit it was built with (PACE_VERSION, PACE_CHANNEL,
#                   PACE_COMMIT; the release's notes name them), from that
#                   commit
#
# Each copy is the checkout's tracked files as they are now, uncommitted
# changes included, put in target/reproduce/KIND/ at paths of different
# lengths. Every date in a package is the last commit's
# (SOURCE_DATE_EPOCH), unless SOURCE_DATE_EPOCH is set. When the two
# differ, the files inside them that differ are listed; diffoscope, where
# it is installed, says how.
#
# Exits 0 when the packages are the same, 1 when they differ.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

die() { echo "reproduce: $*" >&2; exit 2; }

kind="" against="" args=()
while [ $# -gt 0 ]; do
  case "$1" in
    rpm|deb|appimage) kind="$1" ;;
    --in) args+=(--in "${2:?--in needs an image}"); shift ;;
    --deps) args+=(--deps) ;;
    --against) against="$(readlink -f "${2:?--against needs a file}")"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
  shift
done
[ -n "$kind" ] || { usage >&2; exit 2; }
[ -z "$against" ] || [ -f "$against" ] || die "no such file: $against"
case "$kind" in rpm) ext=rpm ;; deb) ext=deb ;; appimage) ext=AppImage ;; esac

if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
  SOURCE_DATE_EPOCH="$(git -c safe.directory="$root" -C "$root" log -1 --format=%ct)" || die "set SOURCE_DATE_EPOCH: this is not a git checkout"
fi
export SOURCE_DATE_EPOCH

work="$root/target/reproduce/$kind"
# Two folders of different depths and names, so that any path compiled in
# shows up as a difference.
copies=("$work/one/pace-remote")
[ -n "$against" ] || copies+=("$work/second-build/src/pace-remote-copy")
rm -rf "$work"

files=()
for copy in "${copies[@]}"; do
  mkdir -p "$copy"
  ( cd "$root" && git -c safe.directory="$root" ls-files -z | tar --null -T - -cf - ) | tar -xf - -C "$copy"
  echo "== Building $kind in $copy"
  "$copy/scripts/package.sh" "$kind" "${args[@]}" >"$copy.log" 2>&1 \
    || { tail -n 30 "$copy.log" >&2; die "the build in $copy failed (the whole log: $copy.log)"; }
  built=("$copy"/target/package/*."$ext")
  [ -f "${built[0]}" ] || die "the build in $copy made no .$ext"
  files+=("${built[0]}")
done
[ -z "$against" ] || files+=("$against")

a="${files[0]}" b="${files[1]}"
echo
sha256sum "$a" "$b"
if cmp -s "$a" "$b"; then
  echo
  echo "Reproduced: the two builds are the same bytes."
  exit 0
fi

# What inside them differs.
unpack() { # FILE FOLDER
  mkdir -p "$2"
  case "$1" in
    *.rpm) ( cd "$2" && rpm2cpio "$1" | cpio -idm --quiet ) ;;
    *.deb) dpkg-deb -R "$1" "$2" ;;
    *.AppImage) ( cd "$2" && chmod +x "$1" && "$1" --appimage-extract >/dev/null && mv squashfs-root/* squashfs-root/.[!.]* . 2>/dev/null; rmdir squashfs-root 2>/dev/null || true ) ;;
  esac
}
echo
echo "Not reproduced: the two builds differ."
{ unpack "$a" "$work/unpacked/a" && unpack "$b" "$work/unpacked/b"; } || true
( cd "$work/unpacked/a" && find . -type f -exec sha256sum {} + | sort -k2 ) >"$work/a.sums" 2>/dev/null || true
( cd "$work/unpacked/b" && find . -type f -exec sha256sum {} + | sort -k2 ) >"$work/b.sums" 2>/dev/null || true
if cmp -s "$work/a.sums" "$work/b.sums"; then
  echo "Every file inside is the same: what differs is the package's own header, dates or order."
else
  echo "Files inside that differ:"
  diff "$work/a.sums" "$work/b.sums" | awk '/^[<>]/ { print $3 }' | sort -u | sed 's/^/  /'
fi
if command -v diffoscope >/dev/null 2>&1; then
  diffoscope --text "$work/diffoscope.txt" "$a" "$b" >/dev/null 2>&1 || true
  echo "diffoscope's report: $work/diffoscope.txt"
fi
exit 1
