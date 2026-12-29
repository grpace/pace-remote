#!/usr/bin/env bash
# A realistic desktop for the pictures in docs/images: Xfce with a top bar
# and a dock, a few icons on the desktop, a file manager, a text editor
# and a browser showing a trip plan, on a stand-in host's display.
#
#   scripts/picture-desktop.sh up --display :N [--theme light|dark] [--layout browse|edit|photos] [--scale N]
#                                           start it, and return once it is drawn
#   scripts/picture-desktop.sh run ...      the same in the foreground, until stopped
#                                           (scripts/standin.sh up --desktop uses it)
#   scripts/picture-desktop.sh down --display :N
#   scripts/picture-desktop.sh build        build the container image only
#
# The desktop runs in a podman container (scripts/picture-desktop/) with no
# network, no GPU and no devices, as a user called "you" on a computer
# called "studio", in a home folder of made-up files (home.py). It draws on
# the display through that display's X socket and nothing else of this
# machine reaches it: no disk, account, address or name of yours appears.
#
# --layout browse   the browser, the photos in the file manager over its
#                   corner and the text editor beside it (the default)
# --layout edit     the text editor in front, the documents in the file
#                   manager and the browser behind, for typing into it
# --layout photos   another computer's desktop: a page of photos in the
#                   browser over a day in the hills, so two computers in one
#                   picture do not show the same screen
# --scale N         everything drawn N times as large (1.5, 2), as a dense
#                   screen's own setting does: for a phone's or a tablet's
#                   screen, and for a picture that is shown small
#
# PICTURE_DESKTOP_TZ names the time zone its clock shows (UTC unless set),
# so a picture taken beside a phone or a tablet shows the same time.
# PICTURE_DESKTOP_CLOCK is what the clock says instead of the time, such as
# "Tue Jun 9  09:41", for the 9:41 a store's pictures show.
#
# The desktop sizes itself to the display. Starting it takes a few seconds;
# the first time, building its image takes a few minutes.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

src="$root/scripts/picture-desktop"
work="${PICTURE_DESKTOP_DIR:-$root/target/picture-desktop}"

command -v podman >/dev/null 2>&1 || die "podman is not installed"

image() {
  local tag
  tag="$(cat "$src/Containerfile" "$src/policies.json" | sha256sum | cut -c1-12)"
  echo "localhost/pace-picture-desktop:$tag"
}

build() {
  local img
  img="$(image)"
  podman image exists "$img" && return 0
  echo "picture-desktop: building $img (a few minutes the first time)" >&2
  podman build -q -t "$img" -f "$src/Containerfile" "$src" >/dev/null
}

# Reads the options, builds the image when it is missing and writes the
# example home; sets n, name, args.
prepare() {
  local theme=light layout=browse scale=1 dir size wm
  n=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --display) n="${2#:}"; shift 2 ;;
      --theme) theme="$2"; shift 2 ;;
      --layout) layout="$2"; shift 2 ;;
      --scale) scale="$2"; shift 2 ;;
      *) die "unknown option $1" ;;
    esac
  done
  [ -n "$n" ] || die "--display is needed"
  [ "$n" -ge 55 ] || die "display :$n is below :55; those belong to the person at this machine"
  [ -S "/tmp/.X11-unix/X$n" ] || die "display :$n is not running"
  case "$theme" in light | dark) ;; *) die "--theme is light or dark" ;; esac
  case "$layout" in browse | edit | photos) ;; *) die "--layout is browse, edit or photos" ;; esac
  [[ "$scale" =~ ^[1-3](\.[0-9]+)?$ ]] || die "--scale is a number from 1 to 3"
  name="pace-picture-desktop-$n"
  podman container exists "$name" && die "a desktop is already on :$n (down first)"
  build
  # The size of the monitor at the top left where the display has several,
  # the one the windows are placed on.
  size="$(DISPLAY=":$n" xrandr 2>/dev/null | awk '/ connected/ { for (i = 3; i <= 4; i++) if ($i ~ /^[0-9]+x[0-9]+\+0\+0$/) { split($i, s, "+"); print s[1]; exit } }')"
  [ -n "$size" ] || size="$(DISPLAY=":$n" xdpyinfo | awk '/dimensions:/ { print $2 }')"
  dir="$work/$n"
  rm -rf "$dir"
  mkdir -p "$dir/home"
  python3 "$src/home.py" "$dir/home" --size "$size" --layout "$layout"
  if [ "$scale" != 1 ]; then
    wm=Arc-Lighter
    [ "$theme" = light ] || wm=Arc-Dark
    mkdir "$dir/title-bars"
    podman run --rm --network none "$(image)" tar -C "/usr/share/themes/$wm/xfwm4" -c . | tar -x -C "$dir/title-bars"
    python3 "$src/home.py" "$dir/home" --title-bars "$dir/title-bars" --name "$wm-Scaled" --scale "$scale"
  fi
  cp "$src/session.sh" "$dir/session.sh"
  # No network, no devices, no capabilities; the hostname and the user are
  # the pictures' own. Firefox's sandbox needs the system calls seccomp
  # would refuse it inside a container.
  args=(--name "$name" --rm --init --network none --hostname studio
    --user you --cap-drop all --security-opt label=disable --security-opt seccomp=unconfined
    --shm-size 512m -e DISPLAY=":$n" -e THEME="$theme" -e LAYOUT="$layout"
    -e SCALE="$scale" -e CLOCK="${PICTURE_DESKTOP_CLOCK:-}"
    -e TZ="${PICTURE_DESKTOP_TZ:-UTC}"
    -v "/tmp/.X11-unix/X$n:/tmp/.X11-unix/X$n" -v "$dir:/scene:ro"
    "$(image)" dbus-run-session -- bash /scene/session.sh)
}

cmd_run() {
  prepare "$@"
  exec podman run "${args[@]}"
}

cmd_up() {
  prepare "$@"
  podman run -d "${args[@]}" >/dev/null
  for _ in $(seq 120); do
    podman logs "$name" 2>/dev/null | grep -q 'picture-desktop: ready' && {
      echo "picture-desktop: up on :$n"
      return 0
    }
    podman container exists "$name" || break
    sleep 0.5
  done
  podman logs "$name" 2>&1 | tail -20 >&2 || true
  die "the desktop did not come up on :$n"
}

cmd_down() {
  local n=""
  [ "${1:-}" = --display ] && n="${2#:}"
  [ -n "$n" ] || die "--display is needed"
  podman stop -t 3 "pace-picture-desktop-$n" >/dev/null 2>&1 || true
}

case "${1:-}" in
  up) shift; cmd_up "$@" ;;
  run) shift; cmd_run "$@" ;;
  down) shift; cmd_down "$@" ;;
  build) build ;;
  *) usage; exit 1 ;;
esac
