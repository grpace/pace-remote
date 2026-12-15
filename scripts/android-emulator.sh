#!/usr/bin/env bash
# The Android app in an emulator, against the stand-in fleet on this
# machine (docs/phone-apps.md, "Trying It in the Emulator").
#
#   scripts/android-emulator.sh up AVD [options]   start the emulator, carry
#                                                   the stand-in fleet's
#                                                   addresses into it, and
#                                                   install the app
#   scripts/android-emulator.sh status             what is running, and the
#                                                   commands to use it
#   scripts/android-emulator.sh check              whether the emulator's own
#                                                   network still carries UDP
#                                                   and TCP to this machine, and
#                                                   the first host's SSH through
#                                                   the relays
#   scripts/android-emulator.sh down               stop what this started
#
# Before `up`: `scripts/standin.sh up` (the fleet) and
# `scripts/build-android.sh emulator` (the app). The AVD is one you made
# for this, with `avdmanager` or Android Studio: an x86_64 image, API 26
# or later.
#
# Options of `up`:
#   --serial-port N   the emulator's console port (5554: `emulator-5554`)
#   --x-display :N    draw on this X display with the machine's own GPU
#                     (`-gpu host`). For a machine where the emulator's
#                     software renderer cannot start; give it a throwaway
#                     display (Xvnc), never the one you work on
#   --window          show the emulator's window (none by default)
#   --cold            boot from nothing, not from the AVD's saved state (a
#                     state saved with another renderer can crash it)
#   --guest-port N    also carry the first host's guest port (the one it
#                     hears guests on, `pace share set guest-port N`), so
#                     the app can join that computer as a guest
#
# An emulator has a network of its own: this machine is 10.0.2.2 there,
# and only its 127.0.0.1. The stand-in machines each have a loopback
# address of their own, and the fleet's list names them by those. So a
# small relay (apps/android/tools/relay.rs) runs twice, in the emulator
# and here, and the app connects to the addresses its fleet's list holds,
# unchanged. Nothing listens anywhere but 127.0.0.1, and the emulator is
# started without sound.
#
# Where the kernel lets a user make namespaces, the emulator runs in one
# where this machine's display cards (/dev/dri/card*) cannot be opened:
# it draws on the X display it was given and nowhere else.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

cd "$root"
export PATH="$HOME/.cargo/bin:$PATH"

sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
adb="$sdk/platform-tools/adb"
state="$root/target/android-emulator"
tools="$root/target/android-tools"
apk="$root/apps/android/app/build/outputs/apk/debug/app-debug.apk"
package=com.paceremote.app


# The stand-in fleet's machines: "name role address[:port]" a line.
fleet() {
  PACE_STANDIN_ONLY=1 PACE_NO_AUDIO=1 env -u WAYLAND_DISPLAY scripts/standin.sh status 2>/dev/null |
    awk '$NF ~ /^127\./ { role = ($2 == "host") ? "host" : "device"; print $1, role, $NF }'
}

build_relay() {
  mkdir -p "$tools"
  local source="$root/apps/android/tools/relay.rs"
  if [ ! -x "$tools/relay-host" ] || [ "$source" -nt "$tools/relay-host" ]; then
    rustc --edition 2024 -O "$source" -o "$tools/relay-host"
  fi
  if [ ! -x "$tools/relay-x86_64" ] || [ "$source" -nt "$tools/relay-x86_64" ]; then
    local ndk prebuilt
    ndk="${ANDROID_NDK_HOME:-$(find "$sdk/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V | tail -n 1)}"
    case "$(uname -s)" in Linux) prebuilt=linux-x86_64 ;; Darwin) prebuilt=darwin-x86_64 ;; *) prebuilt=windows-x86_64 ;; esac
    rustup target add x86_64-linux-android >/dev/null 2>&1 || true
    rustc --edition 2024 -O --target x86_64-linux-android \
      -C "linker=$ndk/toolchains/llvm/prebuilt/$prebuilt/bin/x86_64-linux-android26-clang" \
      "$source" -o "$tools/relay-x86_64"
  fi
}

stop() {
  local file="$state/$1.pid"
  [ -f "$file" ] || return 0
  local pid
  pid="$(cat "$file")"
  if kill -0 "$pid" 2>/dev/null; then kill "$pid" 2>/dev/null || true; fi
  rm -f "$file"
}

up() {
  local avd="" serial_port=5554 x_display="" window=0 guest_port="" cold=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --serial-port) serial_port="$2"; shift 2 ;;
      --x-display) x_display="$2"; shift 2 ;;
      --guest-port) guest_port="$2"; shift 2 ;;
      --cold) cold=1; shift ;;
      --window) window=1; shift ;;
      -*) echo "unknown option $1" >&2; exit 2 ;;
      *) avd="$1"; shift ;;
    esac
  done
  [ -n "$avd" ] || { usage >&2; exit 2; }
  [ -x "$adb" ] || die "No Android SDK at $sdk: set ANDROID_HOME"
  local machines
  machines="$(fleet)"
  [ -n "$machines" ] || die "No stand-in fleet is running: scripts/standin.sh up"
  mkdir -p "$state"
  build_relay

  # The stand-in fleet's first port: stream, then SSH, then joining.
  local base
  base="$(echo "$machines" | awk '$2 == "host" { split($3, a, ":"); print a[2]; exit }')"
  # One port of 127.0.0.1 a host (its stream over UDP, its SSH over
  # TCP), one for a machine waiting to be added, two for a caller that
  # reaches the app.
  local here=() there=() k=0 name role address ip waiting=""
  while read -r name role address; do
    ip="${address%%:*}"
    if [ "$role" = host ]; then
      here+=("udp:127.0.0.1:$((base + k))=$ip:$base" "tcp:127.0.0.1:$((base + k))=$ip:$((base + 1))")
      there+=("udp:$ip:$base=10.0.2.2:$((base + k))" "tcp:$ip:$((base + 1))=10.0.2.2:$((base + k))")
      k=$((k + 1))
    elif [ "$name" != laptop ] && [ -z "$waiting" ]; then
      waiting="$ip"
      here+=("udp:127.0.0.1:$((base + 7))=$ip:$((base + 2))")
      there+=("udp:$ip:$((base + 2))=10.0.2.2:$((base + 7))")
    fi
  done <<<"$machines"
  here+=("back:127.0.0.1:$((base + 8))=127.0.0.1:$((base + 9))")
  there+=("front:10.0.2.2:$((base + 9))=127.0.0.1:$((base + 8))")
  # The first host's guest port, where an invite's link says it is.
  if [ -n "$guest_port" ]; then
    ip="$(echo "$machines" | awk '$2 == "host" { split($3, a, ":"); print a[1]; exit }')"
    here+=("udp:127.0.0.1:$((base + 6))=$ip:$guest_port")
    there+=("udp:$ip:$guest_port=10.0.2.2:$((base + 6))")
  fi

  stop relay
  setsid nohup "$tools/relay-host" "${here[@]}" >"$state/relay.log" 2>&1 &
  echo $! >"$state/relay.pid"

  local serial="emulator-$serial_port"
  local options=(-avd "$avd" -port "$serial_port" -no-audio -no-metrics -no-boot-anim)
  [ "$window" = 1 ] || options+=(-no-window)
  [ "$cold" = 0 ] || options+=(-no-snapshot)
  # Kept off this machine's display cards: the emulator draws on the X
  # display it was given (or on none), never on a screen of the machine's.
  local confined=()
  if unshare -rm true 2>/dev/null; then
    {
      echo '#!/bin/sh'
      echo '# Written by scripts/android-emulator.sh. Runs as root of a new user'
      echo '# namespace: the display cards become /dev/null, then back to this user.'
      echo 'for card in /dev/dri/card*; do'
      echo '  [ -e "$card" ] || continue'
      echo '  mount --bind /dev/null "$card" || exit 1'
      echo 'done'
      echo "exec unshare --user --map-user=$(id -u) --map-group=$(id -g) \"\$@\""
    } >"$state/confine"
    chmod 755 "$state/confine"
    confined=(unshare -rm "$state/confine")
  else
    echo "This kernel lets no user make namespaces: the emulator is not kept off the display cards." >&2
  fi
  if [ -n "$x_display" ]; then
    options+=(-gpu host)
    env -u WAYLAND_DISPLAY -u XAUTHORITY DISPLAY="$x_display" ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk" \
      setsid nohup "${confined[@]}" "$sdk/emulator/emulator" "${options[@]}" >"$state/emulator.log" 2>&1 &
  else
    env -u WAYLAND_DISPLAY -u DISPLAY ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk" \
      setsid nohup "${confined[@]}" "$sdk/emulator/emulator" "${options[@]}" >"$state/emulator.log" 2>&1 &
  fi
  echo $! >"$state/emulator.pid"
  echo "$serial" >"$state/serial"
  echo "$base" >"$state/base"

  echo "Starting $avd as $serial…"
  local booted=""
  for _ in $(seq 1 90); do
    booted="$("$adb" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r' || true)"
    [ "$booted" = 1 ] && break
    kill -0 "$(cat "$state/emulator.pid")" 2>/dev/null || die "The emulator stopped: $state/emulator.log"
    sleep 2
  done
  [ "$booted" = 1 ] || die "$serial did not start: $state/emulator.log"

  "$adb" -s "$serial" push "$tools/relay-x86_64" /data/local/tmp/relay >/dev/null
  "$adb" -s "$serial" shell "chmod 755 /data/local/tmp/relay; pkill -x relay; nohup /data/local/tmp/relay ${there[*]} >/data/local/tmp/relay.log 2>&1 &"
  if [ -f "$apk" ]; then
    "$adb" -s "$serial" install -r "$apk" >/dev/null && echo "Installed the app."
  else
    echo "No app built yet: scripts/build-android.sh emulator, then $0 status for the install command."
  fi
  status
}

status() {
  [ -f "$state/serial" ] || { echo "Nothing started here: $0 up AVD"; return 0; }
  local serial base
  serial="$(cat "$state/serial")"
  base="$(cat "$state/base")"
  cat <<EOF
$serial is up, with the stand-in fleet's addresses carried into it.

  $adb -s $serial install -r $apk
      the app again, after a build
  $adb -s $serial shell am start -n $package/.MainActivity --es PaceListenAt 127.0.0.1:$((base + 8))
      the app, waiting for the device that adds it where this machine can
      call: Join a Fleet shows a code, and
      \`scripts/standin.sh as laptop pace add\` takes it
  $adb -s $serial shell am start -n $package/.MainActivity --es PaceOpen studio
      the app, opening studio's screen at once (debug builds only)
  $adb -s $serial logcat -s pace
      what the app says

A lock screen first, or the app will not join:
  $adb -s $serial shell locksettings set-pin 1234
EOF
}

# The path piece by piece, so an app that reaches nothing can be told
# from an emulator whose network stopped (seen once, 2026-12-08: the app
# reached no stand-in host and no website for a while, then both came
# back with nothing changed here).
check() {
  [ -f "$state/serial" ] || die "Nothing started here: $0 up AVD"
  local serial base host ip port answer bad=0
  serial="$(cat "$state/serial")"
  base="$(cat "$state/base")"
  port=$((base + 5))
  # UDP to this machine and back: what every stream and status check rides.
  python3 -c '
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("127.0.0.1", int(sys.argv[1])))
s.settimeout(6)
try:
    d, a = s.recvfrom(100)
    s.sendto(b"back " + d, a)
except OSError:
    pass
' "$port" &
  local echo=$!
  sleep 0.3
  answer="$("$adb" -s "$serial" shell "echo udp | timeout 3 toybox nc -u 10.0.2.2 $port" 2>/dev/null | tr -d '\r' || true)"
  wait "$echo" 2>/dev/null || true
  if [ "$answer" = "back udp" ]; then
    echo "UDP from the emulator to this machine: works"
  else
    echo "UDP from the emulator to this machine: nothing came back"; bad=2
  fi
  # The first host's SSH, through both relays: TCP end to end.
  host="$(fleet | awk '$2 == "host" { print $1, $3; exit }')"
  if [ -n "$host" ]; then
    ip="${host#* }"; ip="${ip%%:*}"
    answer="$("$adb" -s "$serial" shell "timeout 3 toybox nc $ip $((base + 1)) </dev/null" 2>/dev/null | head -c 7 || true)"
    if [ "$answer" = "SSH-2.0" ]; then
      echo "${host%% *}'s SSH through the relays: works"
    else
      echo "${host%% *}'s SSH through the relays: no answer"; [ "$bad" = 2 ] || bad=1
    fi
  fi
  if "$adb" -s "$serial" shell "pgrep -x relay" >/dev/null 2>&1; then
    echo "The relay in the emulator: running"
  else
    echo "The relay in the emulator: not running (up again starts it)"; [ "$bad" = 2 ] || bad=1
  fi
  if [ -f "$state/relay.pid" ] && kill -0 "$(cat "$state/relay.pid")" 2>/dev/null; then
    echo "The relay here: running"
  else
    echo "The relay here: not running (up again starts it)"; [ "$bad" = 2 ] || bad=1
  fi
  if [ "$bad" = 2 ]; then
    echo "The emulator's own network has stopped carrying UDP: nothing the app does reaches a host. Restart the emulator ($0 down, then up)."
  fi
  [ "$bad" = 0 ]
}

down() {
  if [ -f "$state/serial" ]; then
    "$adb" -s "$(cat "$state/serial")" emu kill >/dev/null 2>&1 || true
  fi
  stop emulator
  stop relay
  rm -f "$state/serial" "$state/base"
  echo "Stopped."
}

case "${1:-}" in
  up) shift; up "$@" ;;
  status) status ;;
  check) check ;;
  down) down ;;
  -h | --help) usage ;;
  *) usage >&2; exit 2 ;;
esac
