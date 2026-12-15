#!/usr/bin/env bash
# Gets what a Windows build of the viewer links against, into
# .deps/windows/: SDL3's Visual C++ development package (zlib license),
# prebuilt by its project, and FFmpeg built here from its release, LGPL,
# with only the decoders the viewer uses and dav1d built into libavcodec.
# The DLLs ship next to the viewer.
#
# It needs clang-cl, lld, llvm-lib, nasm, meson, ninja and pkg-config, and
# the Windows SDK and C runtime cargo-xwin downloads, under Microsoft's
# license terms, the first time it runs:  cargo xwin build --release --target x86_64-pc-windows-msvc -p pace-viewer
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

dest="$root/.deps/windows"
out="$root/target/package"
# shellcheck source=packaging/libs.sh
. "$root/packaging/libs.sh"

mkdir -p "$dest"
if [ ! -f "$dest/sdl3/lib/x64/SDL3.lib" ]; then
  echo "Downloading SDL3 $sdl_version..."
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  # Checked against the SHA-256 packaging/libs.sh names before it is
  # unpacked: its SDL3.dll goes into the installer as it is.
  zip="$(fetch "https://github.com/libsdl-org/SDL/releases/download/release-$sdl_version/SDL3-devel-$sdl_version-VC.zip" \
    "SDL3-devel-$sdl_version-VC.zip" "$sdl_vc_sha256")"
  rm -rf "$dest/sdl3"
  mkdir "$tmp/sdl"
  unzip -q "$zip" -d "$tmp/sdl"
  mv "$tmp/sdl/SDL3-$sdl_version" "$dest/sdl3"
fi

# FFmpeg is built here once; its configuration file says it was.
# Built again when packaging/libs.sh names another FFmpeg or dav1d.
if ! ffmpeg_is_current "$dest/ffmpeg"; then
  build_ffmpeg_windows "$dest/ffmpeg"
fi

echo "SDL3:   $dest/sdl3/lib/x64"
echo "FFmpeg: $dest/ffmpeg/lib, DLLs in $dest/ffmpeg/bin"
