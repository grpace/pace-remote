#!/usr/bin/env bash
# Unpacks the FFmpeg development headers into .deps/ without root, for
# Fedora machines where `sudo dnf install ffmpeg-devel` is not an option.
# The viewer's build script looks in .deps/ before asking pkg-config.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

deps="$root/.deps"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

pkg=ffmpeg-devel
rpm -q ffmpeg-free >/dev/null 2>&1 && pkg=ffmpeg-free-devel

echo "Downloading $pkg..."
(cd "$tmp" && dnf download --arch "$(uname -m)" "$pkg" >/dev/null)
rm -rf "$deps"
mkdir -p "$deps"
(cd "$deps" && rpm2cpio "$tmp"/*.rpm | cpio -idm --quiet)

# The package's libfoo.so links point at libraries it does not contain.
# Point them at the installed ones.
for lib in avcodec avutil; do
  # Library file names are plain (libavcodec.so.62), so ls is safe here.
  # shellcheck disable=SC2012
  installed="$(ls /usr/lib64/lib$lib.so.[0-9]* 2>/dev/null | sort -V | head -1)"
  if [ -z "$installed" ]; then
    echo "lib$lib is not installed; install ffmpeg first." >&2
    exit 1
  fi
  ln -sf "$installed" "$deps/usr/lib64/lib$lib.so"
done

echo "Headers are in $deps/usr/include/ffmpeg"
