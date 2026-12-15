#!/usr/bin/env bash
# Downloads the Sunshine and Moonlight releases scripts/versus.sh compares
# against, checks them against pinned SHA-256 sums, and unpacks them under
# target/versus/ for this user only: no root, no system install, nothing
# added to the repository. Both are GPL software by their own authors; they
# are run here, never copied into this project or linked with it.
# `scripts/versus-get.sh game` fetches the game load instead.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

dir="$root/target/versus"
mkdir -p "$dir/dl"

# name, URL, SHA-256 (from the release pages' published digests).
get() {
  local name="$1" url="$2" sum="$3"
  local file="$dir/dl/$name.AppImage"
  if [ ! -s "$file" ] || ! echo "$sum  $file" | sha256sum -c --quiet - 2>/dev/null; then
    echo "downloading $name from $url"
    curl -fL --retry 3 -o "$file" "$url"
  fi
  echo "$sum  $file" | sha256sum -c --quiet - || die "checksum mismatch for $name"
  chmod +x "$file"
  if [ ! -d "$dir/$name/squashfs-root" ]; then
    mkdir -p "$dir/$name"
    # An AppImage unpacks itself without FUSE.
    (cd "$dir/$name" && env -u APPDIR -u APPIMAGE -u LD_LIBRARY_PATH "$file" --appimage-extract >/dev/null)
  fi
}

# The game load for `versus.sh --scene game`, asked for by name: Unigine
# Heaven 4.0, a free benchmark (not open source; run here, never shipped
# or linked). Its maker publishes no digest; this is the one first fetched.
if [ "${1:-}" = game ]; then
  file="$dir/dl/Unigine_Heaven-4.0.run"
  sum=52db2e5dedd5621d7c2bfa936b482c0a7cc69b30616278ef199513d494d8e397
  if [ ! -s "$file" ] || ! echo "$sum  $file" | sha256sum -c --quiet - 2>/dev/null; then
    echo "downloading Unigine Heaven 4.0 (290 MB)"
    curl -fL --retry 3 -o "$file" https://assets.unigine.com/d/Unigine_Heaven-4.0.run
  fi
  echo "$sum  $file" | sha256sum -c --quiet - || die "checksum mismatch for Heaven"
  if [ ! -x "$dir/game/heaven/bin/heaven_x64" ]; then
    rm -rf "$dir/game/heaven" && mkdir -p "$dir/game/heaven"
    # A Makeself archive: its files only, through tar, with no installer
    # run and no terminal opened.
    (cd "$dir/game/heaven" && env -u DISPLAY -u WAYLAND_DISPLAY TMPDIR="$PWD" sh "$file" --nox11 --tar xf >/dev/null)
  fi
  echo "Unigine Heaven 4.0 is in $dir/game/heaven"
  exit 0
fi

# The Hyprland a lab's host display runs (`versus.sh --host-display hypr`),
# asked for by name: Hyprland and labwc, installed in an Arch Linux
# container and copied out as a tree of their own, which the lab runs them
# from. Nothing is installed on this machine.
if [ "${1:-}" = hyprland ]; then
  command -v podman >/dev/null || die "podman is needed to make the Hyprland tree"
  tree="$dir/hyprland"
  if [ ! -x "$tree/usr/bin/Hyprland" ]; then
    rm -rf "$tree" && mkdir -p "$tree"
    name="pace-versus-hyprland-$$"
    podman run --name "$name" --network=host docker.io/library/archlinux:latest \
      pacman -Syu --noconfirm --needed hyprland labwc mesa
    # Device nodes are not copied: the lab binds its own.
    podman export "$name" | tar -x -C "$tree" --exclude='dev/*' 2>/dev/null || true
    podman rm "$name" >/dev/null
  fi
  [ -x "$tree/usr/bin/Hyprland" ] || die "the Hyprland tree is incomplete; remove $tree and try again"
  echo "Hyprland and labwc are in $tree"
  exit 0
fi

get sunshine \
  https://github.com/SunshineStream/Sunshine/releases/download/v2026.914.233613/Sunshine_2026.914.233613_x86_64.AppImage \
  6f80297a853bcf8cda114ff131b5c0a8c9a4d96a2a9c3dee1f04c39c54206846
get moonlight \
  https://github.com/moonlight-stream/moonlight-qt/releases/download/v6.2.0/Moonlight-6.2.0-x86_64.AppImage \
  787b0dcbd42ae90620e76fb8d77d7c441ba6473a91c2d7fc3a0fc2466f992437
echo "Sunshine 2026.914.233613 and Moonlight 6.2.0 are in $dir"
