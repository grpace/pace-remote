#!/usr/bin/env bash
# A stand-in fleet on this one machine, for proving a change by running the
# real programs: separate home folders stand in for separate machines,
# throwaway X displays for their screens, loopback addresses for a tailnet.
#
#   scripts/standin.sh up [options]         build, then start the fleet
#   scripts/standin.sh status               what is running, and how to use it
#   scripts/standin.sh as MACHINE [CMD...]  run a command (or a shell) as a machine
#   scripts/standin.sh view HOST [--as MACHINE] [--direct] [pace open options]
#                                           open HOST's screen in a viewer window
#   scripts/standin.sh app [MACHINE]        open the desktop app as MACHINE
#   scripts/standin.sh shot MACHINE [FILE] [--app | --view | --window REGEX]
#                                           save a picture of MACHINE's display,
#                                           or of the app's or viewer's window
#   scripts/standin.sh link HOST SETTINGS...|off
#                                           put pace-relay (a slow or lossy
#                                           network) in front of HOST
#   scripts/standin.sh host HOST start|stop|restart [pace share now options]
#   scripts/standin.sh desktop light|dark [browse|edit]
#                                           the first host's screen shows a
#                                           realistic desktop instead
#                                           (scripts/picture-desktop.sh)
#   scripts/standin.sh env                  for `eval`: the guard, and the
#                                           machines' names as commands
#   scripts/standin.sh down                 stop what this started, and nothing else
#
# What `up` leaves running:
#
#   laptop    manages the fleet (holds the root key); the app and viewers run here
#   studio    a host: a 1920x1080 screen showing an editor and a terminal
#   server    a host: a 1280x720 screen with a terminal
#   tablet    a second viewing device
#
# Hosts serve SSH, as every new host does.
#
# Options of `up`:
#   --hosts N        how many hosts, 1 to 4 (2: studio, server, media-pc, macbook)
#   --monitors N     give the first host N monitors side by side
#   --size WxH       the first host's screen (1920x1080)
#   --stores         give the machines the key stores real computers have,
#                    each its own and none of them yours: laptop a keyring
#                    (a private session bus and GNOME Keyring), studio,
#                    and tablet a software TPM (swtpm), server
#                    none, so its keys stay files. Without it every key is
#                    a file, as PACE_STANDIN_ONLY has it (docs/security.md,
#                    "Where Keys Live")
#   --link SETTINGS  start with pace-relay in front of the first host, e.g.
#                    --link "rate=2000 delay=20" (keys: pace-relay --help)
#   --app            open the desktop app on laptop when everything is up
#   --tablet-on-laptop
#                    tablet shares laptop's display, for a run with one
#                    display fewer
#   --hosts-share-display
#                    every host on the first host's display, for a picture
#                    of the fleet on few displays: their screens are the same
#   --display N      the first of the displays to use, one a machine (free
#                    ones from :100 up unless given; never below :55)
#   --port N         the first of four ports: stream, SSH, joining, relay
#                    (47600, the programs' own defaults: each machine has an
#                    address of its own, so every host uses the same four)
#   --net 127.A.B    the machines' loopback network (from the folder's path,
#                    so two checkouts do not meet)
#   --desktop light|dark
#                    the first host shows a realistic desktop, the one the
#                    pictures in docs/images show, instead of the test screen
#   --no-build       run what is in target/release without building
#
# Environment: STANDIN_DIR, where everything is kept (target/standin);
# STANDIN_BIN, the programs to run (target/release); STANDIN_SCALE, the
# app's display scale (1.25, as the pictures in docs/ use).
#
# Every stand-in machine runs with a home folder of its own, so nothing here
# reads or writes yours, and with PACE_STANDIN_ONLY and PACE_NO_AUDIO
# set (docs/development.md, "A Stand-In Fleet"). Where the kernel allows a
# user namespace, each also has its own hostname and no Tailscale, so no
# real name of yours reaches its data, its logs or a picture.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

state="${STANDIN_DIR:-$root/target/standin}"
bin="${STANDIN_BIN:-$root/target/release}"
scale="${STANDIN_SCALE:-1.25}"
conf="$state/rig.conf"
pids="$state/pids"


# --- The rig's own record ---------------------------------------------------

# rig.conf holds what `up` decided, as shell assignments.
declare -A display=() address=() role=() size=()
machines=() hosts=()
net="" port="" run="" namespaces=0 plain=0 up_done=1 desktop=""
load() {
  [ -f "$conf" ] || die "no stand-in fleet here: run scripts/standin.sh up"
  # shellcheck disable=SC1090
  . "$conf"
}
save() {
  # -g: `load` reads them inside a function, and they are the script's.
  {
    declare -p display address role size machines hosts
    declare -p net port run namespaces plain
  } | sed 's/^declare /declare -g /' >"$conf"
}
is_machine() { [ -n "${role[${1:-}]:-}" ]; }
is_host() { [ "${role[${1:-}]:-}" = host ]; }
want_machine() { is_machine "$1" || die "no machine called $1; there are: ${machines[*]}"; }
want_host() { is_host "$1" || die "$1 is not a host; the hosts are: ${hosts[*]}"; }

# A process is known by its PID and the time it started, so a number the
# system gave to something else later is never stopped by mistake.
started_at() {
  local stat fields
  stat="$(cat "/proc/$1/stat" 2>/dev/null)" || return 1
  # After the name, which may hold spaces: the 20th field is the start time.
  read -ra fields <<<"${stat##*) }"
  echo "${fields[19]}"
}
alive() { [ "$(started_at "$1" 2>/dev/null)" = "$2" ]; }
running() { # LABEL: prints the PID of the live process with that label
  local pid at label
  [ -f "$pids" ] || return 1
  while read -r pid at label; do
    if [ "$label" = "$1" ] && alive "$pid" "$at"; then echo "$pid"; return 0; fi
  done <"$pids"
  return 1
}

# spawn LABEL COMMAND...: starts COMMAND detached from this terminal, its
# output in logs/LABEL.log, and records it. The command writes its own PID
# before it replaces the shell, so the number is the program's.
spawn() {
  local label="$1" pidfile="$state/logs/$1.pid" pid
  shift
  mkdir -p "$state/logs"
  rm -f "$pidfile"
  setsid bash -c 'echo $$ >"$0"; exec "$@"' "$pidfile" "$@" \
    >"$state/logs/$label.log" 2>&1 </dev/null &
  for _ in $(seq 50); do [ -s "$pidfile" ] && break; sleep 0.1; done
  pid="$(cat "$pidfile" 2>/dev/null)" || die "could not start $label"
  rm -f "$pidfile"
  echo "$pid $(started_at "$pid" || echo gone) $label" >>"$pids"
  echo "$pid"
}

# Each recorded program leads a process group of its own (`spawn`), so what
# it started (the viewer the app opened, a shell's commands) ends with it.
stop_one() { # PID START LABEL
  alive "$1" "$2" || return 0
  local to="$1"
  [ "$(ps -o pgid= -p "$1" 2>/dev/null | tr -d ' ')" = "$1" ] && to="-$1"
  kill -- "$to" 2>/dev/null || true
  for _ in $(seq 30); do alive "$1" "$2" || return 0; sleep 0.1; done
  kill -KILL -- "$to" 2>/dev/null || true
}
stop_label() { # LABEL: stops every live process recorded under it
  local pid at label
  [ -f "$pids" ] || return 0
  while read -r pid at label; do
    [ "$label" = "$1" ] && stop_one "$pid" "$at" "$label"
  done <"$pids"
  return 0
}
stop_all() {
  local pid at label
  [ -f "$pids" ] || return 0
  # Last started first: a program whose display went away first can hang.
  tac "$pids" | while read -r pid at label; do stop_one "$pid" "$at" "$label"; done
  : >"$pids"
}

# strays: the PIDs of programs running as one of this fleet's machines,
# known by the machine's home folder in their environment, never by name.
strays() {
  local name patterns=()
  for name in "${machines[@]}"; do patterns+=(-e "HOME=$state/$name/home"); done
  { grep -lzxF "${patterns[@]}" /proc/[0-9]*/environ 2>/dev/null || true; } | cut -d/ -f3
}

as() { local machine="$1"; shift; "$state/bin/$machine" "$@"; }

# --- Setting a machine up ---------------------------------------------------

display_free() { [ ! -e "/tmp/.X11-unix/X$1" ] && [ ! -e "/tmp/.X$1-lock" ]; }

# free_displays COUNT FROM: the first number at or after FROM, in steps of
# ten, where COUNT displays in a row are free.
free_displays() {
  local n="$2" i
  while :; do
    for ((i = 0; i < $1; i++)); do
      display_free "$((n + i))" || { n=$((n + 10)); continue 2; }
    done
    echo "$n"
    return 0
  done
}

# The file that makes a machine: bin/NAME runs a command with that machine's
# home, display and hostname, and nothing of the environment it was called
# from except what a person sets on purpose (PACE_*, RUST_LOG, SDL_*).
write_wrapper() {
  local name="$1" inner='exec "$@"'
  if [ "$namespaces" = 1 ]; then
    inner="$(printf 'exec unshare -r -u -m %q %q "$@"' "$state/bin/.enter" "$name")"
  fi
  cat >"$state/bin/$name" <<EOF
#!/usr/bin/env bash
# Runs a command as the stand-in machine "$name". Written by
# scripts/standin.sh up; with no command, a shell.
keep=()
while IFS='=' read -r -d '' key value; do
  case "\$key" in
    PACE_* | RUST_LOG | RUST_BACKTRACE | SDL_* | WINIT_X11_SCALE_FACTOR | TERM | COLORTERM | LANG | LC_*)
      keep+=("\$key=\$value") ;;
  esac
done < <(env -0)
# A shell asked for by a person says where it is; the shells a host starts
# for SSH, and the terminal on its screen, stay as a real machine's.
[ "\$#" -gt 0 ] || { set -- $(printf %q "$state/$name/shell"); keep+=(STANDIN_HINT=1); }
# This machine's own key stores, when the fleet was started with --stores.
stores=()
[ ! -f $(printf %q "$state/$name/stores.env") ] || mapfile -t stores <$(printf %q "$state/$name/stores.env")
set -- env -i SDL_VIDEODRIVER=x11 "\${keep[@]}" \\
  PATH=$(printf %q "$bin:$state/bin:/usr/local/bin:/usr/bin:/bin") \\
  HOME=$(printf %q "$state/$name/home") \\
  SHELL=$(printf %q "$state/$name/shell") \\
  XDG_RUNTIME_DIR=$(printf %q "$run/$name") \\
  DISPLAY=:${display[$name]} XDG_SESSION_TYPE=x11 \\
  PACE_NO_AUDIO=1 PACE_STANDIN_ONLY=1 STANDIN_MACHINE=$name "\${stores[@]}" \\
  "\$@"
$inner
EOF
  chmod +x "$state/bin/$name"
}

# A stand-in machine runs only the programs in $bin. Its PATH goes on to
# the system's folders (for xterm, xrandr and the rest), where an installed
# Pace Remote may be: older, and what would run were $bin to lack one.
# These stand in front of it and refuse.
write_guards() {
  local name
  for name in pace pace-host pace-viewer pace-remote pace-relay; do
    cat >"$state/bin/$name" <<EOF
#!/bin/sh
echo "standin: $name is not in $(printf %q "$bin"): build it (cargo build --release). A stand-in machine never runs the copy installed on this computer." >&2
exit 127
EOF
    chmod +x "$state/bin/$name"
  done
}

# What a machine's command passes through on its way into its namespaces
# (user, hostname, mounts; no root needed): bin/.enter NAME COMMAND...
write_enter() {
  cat >"$state/bin/.enter" <<EOF
#!/bin/sh
# Written by scripts/standin.sh up. Runs as root of a new user namespace.
hostname "\$1"
shift
# This machine has no Tailscale: its programs find no daemon to ask, so
# nothing of the real tailnet reaches its data, its logs or a picture.
if [ -d /var/run/tailscale ]; then mount -t tmpfs tmpfs /var/run/tailscale; fi
# OpenSSH refuses system settings that root does not own, and the real
# root has no name in here: \`pace ssh\` runs the system's ssh.
if [ -d /etc/ssh/ssh_config.d ]; then mount -t tmpfs tmpfs /etc/ssh/ssh_config.d; fi
# Back to this user's own ID, so the programs are not root in here.
exec unshare --user --map-user=$(id -u) --map-group=$(id -g) "\$@"
EOF
  chmod +x "$state/bin/.enter"
}

make_machine() {
  local name="$1" home="$state/$1/home"
  mkdir -p "$home/.local/share/pace-remote" "$home/Documents" "$home/Downloads" "$run/$name"
  chmod 700 "$run/$name"
  # What lets the programs use this home's default folders under
  # PACE_STANDIN_ONLY (crates/pace-network/src/standin.rs).
  echo "A stand-in machine's folder, made by scripts/standin.sh." \
    >"$home/.local/share/pace-remote/stand-in"
  printf 'Things to do on %s\n\n- Try the change.\n- Look at the result.\n' "$name" \
    >"$home/Documents/notes.txt"
  # The shell SSH sessions and terminals start: a neutral prompt, and a
  # command given with -c still runs.
  local hint="This shell is the stand-in machine $name (display :${display[$name]}, ${address[$name]}): fleet and the app use its folders, not yours."
  if is_host "$name"; then
    hint="$hint Its host is run with: scripts/standin.sh host $name start|stop|restart [options]"
  fi
  cat >"$state/$name/bashrc" <<EOF
PS1='you@$name:\\w\\$ '
alias ls='ls --color=auto'
cd ~
if [ -n "\${STANDIN_HINT:-}" ]; then
  unset STANDIN_HINT
  echo $(printf %q "$hint")
fi
EOF
  cat >"$state/$name/shell" <<EOF
#!/bin/sh
[ "\$#" -gt 0 ] && exec bash "\$@"
exec bash --rcfile $(printf %q "$state/$name/bashrc") -i
EOF
  chmod +x "$state/$name/shell"
  write_wrapper "$name"
}

# start_stores NAME: gives a machine key stores of its own, as real
# computers have them, so the programs keep its keys there instead of in
# files (docs/security.md, "Where Keys Live"). Nothing of the person's is
# used: the keyring is a GNOME Keyring on a session bus made here, with a
# password of no value, and the TPM is a software one (swtpm).
start_stores() {
  local name="$1" env="$state/$1/stores.env" kind=tpm bus
  case "$name" in
    laptop) kind=keyring ;;
    server) kind=none ;;
  esac
  echo "PACE_KEY_STORE=auto" >"$env"
  case "$kind" in
    keyring)
      bus="unix:path=$run/$name/bus"
      spawn "bus-$name" env -i PATH="$PATH" HOME="$state/$name/home" \
        XDG_RUNTIME_DIR="$run/$name" dbus-daemon --session --nofork --address="$bus" >/dev/null
      for _ in $(seq 50); do [ -S "$run/$name/bus" ] && break; sleep 0.1; done
      [ -S "$run/$name/bus" ] || die "$name's session bus did not start; see $state/logs/bus-$name.log"
      printf 'stand-in' >"$state/$name/keyring-password"
      spawn "keyring-$name" env -i PATH="$PATH" HOME="$state/$name/home" \
        XDG_RUNTIME_DIR="$run/$name" XDG_DATA_HOME="$state/$name/home/.local/share" \
        DBUS_SESSION_BUS_ADDRESS="$bus" \
        bash -c 'exec gnome-keyring-daemon --foreground --unlock --components=secrets <"$0"' \
        "$state/$name/keyring-password" >/dev/null
      for _ in $(seq 50); do
        DBUS_SESSION_BUS_ADDRESS="$bus" dbus-send --session --print-reply \
          --dest=org.freedesktop.DBus /org/freedesktop/DBus \
          org.freedesktop.DBus.NameHasOwner string:org.freedesktop.secrets 2>/dev/null |
          grep -q 'boolean true' && break
        sleep 0.1
      done
      {
        echo "DBUS_SESSION_BUS_ADDRESS=$bus"
        # A computer with no TPM.
        echo "PACE_TPM_DEVICE=$run/$name/no-tpm"
      } >>"$env"
      ;;
    tpm)
      mkdir -p "$state/$name/tpm"
      spawn "tpm-$name" env -i PATH="$PATH" swtpm socket --tpm2 \
        --tpmstate "dir=$state/$name/tpm" --server "type=unixio,path=$run/$name/tpm" \
        --flags not-need-init,startup-clear >/dev/null
      for _ in $(seq 50); do [ -S "$run/$name/tpm" ] && break; sleep 0.1; done
      [ -S "$run/$name/tpm" ] || die "$name's software TPM did not start; see $state/logs/tpm-$name.log"
      echo "PACE_TPM_DEVICE=$run/$name/tpm" >>"$env"
      ;;
    none) echo "PACE_TPM_DEVICE=$run/$name/no-tpm" >>"$env" ;;
  esac
}

# The device list the app reads instead of Tailscale's, as NAME sees it.
write_demo() {
  local name="$1" file="$state/$1/demo.json" m os sep="" login
  {
    echo '{'
    echo '  "devices": ['
    for m in "$name" "${machines[@]}"; do
      [ "$m" = "$name" ] && [ -n "$sep" ] && continue
      os=linux
      [ "$m" = tablet ] && os=iOS
      printf '%s    {"name": "%s.example-tailnet.ts.net", "address": "%s", "port": %s, "os": "%s"%s}' \
        "$sep" "$m" "${address[$m]}" "$port" "$os" "$([ "$m" = "$name" ] && echo ', "me": true')"
      sep=$',\n'
    done
    echo
    echo '  ],'
    # Longest first, so a short rule never eats part of a longer one.
    echo '  "replace": ['
    printf '    ["%s", "/home/you"],\n' "$state/$name/home"
    printf '    ["%s", "/usr/bin"],\n' "$bin"
    printf '    ["%s", "/home/you/pace-remote"]' "$root"
    if [ "$namespaces" != 1 ]; then
      printf ',\n    ["%s", "%s"]' "$(cat /proc/sys/kernel/hostname)" "$name"
    fi
    login="$(id -un)"
    [ "${#login}" -ge 4 ] && printf ',\n    ["%s", "you"]' "$login"
    echo
    echo '  ],'
    echo "  \"join_port\": $((port + 2))"
    echo '}'
  } >"$file"
}

start_display() {
  local name="$1" n="${display[$1]}"
  [ "$n" -ge 55 ] || die "display :$n is below :55; those belong to the person at this machine"
  display_free "$n" || die "display :$n is in use (pass --display with a free one)"
  spawn "display-$name" env -i PATH="$PATH" HOME="$state/$name/home" \
    Xvnc ":$n" -geometry "${size[$name]}" -depth 24 -SecurityTypes None -localhost \
    -rfbport -1 -rfbunixpath "$run/$name/screen.vnc" >/dev/null
  for _ in $(seq 50); do
    as "$name" xdpyinfo >/dev/null 2>&1 && return 0
    sleep 0.1
  done
  die "display :$n did not start; see $state/logs/display-$name.log"
}

host_address() { echo "${address[$1]}:$port"; }

start_host() {
  local name="$1"
  shift
  [ -z "$(running "host-$name" || true)" ] || die "$name's host is already running"
  spawn "host-$name" "$state/bin/$name" pace share now --display ":${display[$name]}" \
    --listen "$(host_address "$name")" "$@" >/dev/null
  for _ in $(seq 50); do
    grep -q 'listening on' "$state/logs/host-$name.log" 2>/dev/null && return 0
    [ -n "$(running "host-$name" || true)" ] || break
    sleep 0.1
  done
  tail -5 "$state/logs/host-$name.log" >&2
  die "$name's host did not start; its log is $state/logs/host-$name.log"
}

# Something on each host's screen worth looking at: the first host shows
# the text-heavy test screen when it fits, the others a terminal.
fill_screen() {
  local name="$1" first="$2" w h
  w="${size[$name]%%x*}"
  h="${size[$name]##*x}"
  as "$name" xsetroot -solid "$3" -cursor_name left_ptr 2>/dev/null || true
  if [ "$first" = 1 ] && [ -n "$desktop" ]; then
    start_desktop "$name" "$desktop"
    return 0
  fi
  if [ "$first" = 1 ] && [ "$h" -ge 1080 ] &&
    python3 -c 'import tkinter, PIL' 2>/dev/null; then
    spawn "screen-$name" "$state/bin/$name" python3 "$root/scripts/text-screen.py" \
      --display ":${display[$name]}" --every 3 >/dev/null
    [ "$w" -gt 1920 ] || return 0
    # More than one monitor: a terminal on the second.
    spawn "term-$name" "$state/bin/$name" xterm -fa monospace -fs 12 -bg '#101418' -fg '#d8dee9' \
      -geometry "100x30+$((1920 + 80))+80" -e "$state/$name/shell" >/dev/null
    return 0
  fi
  if command -v xterm >/dev/null 2>&1; then
    spawn "term-$name" "$state/bin/$name" xterm -fa monospace -fs 12 -bg '#101418' -fg '#d8dee9' \
      -geometry 100x30+60+60 -e "$state/$name/shell" >/dev/null
  fi
}

# The realistic desktop (scripts/picture-desktop.sh) on a host's display,
# in the foreground of a recorded process, so `down` stops it as it does
# everything else.
start_desktop() { # HOST light|dark [browse|edit]
  local name="$1" log="$state/logs/screen-$1.log"
  stop_label "screen-$name"
  spawn "screen-$name" "$root/scripts/picture-desktop.sh" run --display ":${display[$name]}" \
    --theme "$2" --layout "${3:-browse}" >/dev/null
  for _ in $(seq 1200); do
    grep -q 'picture-desktop: ready' "$log" 2>/dev/null && return 0
    [ -n "$(running "screen-$name" || true)" ] || break
    sleep 0.5
  done
  tail -5 "$log" >&2
  die "the desktop did not come up on $name's display; see $log"
}

# Brings a machine in as a person would: it waits with a join code, and the
# admin device types it. `--share` joins a host. Other arguments go to
# `pace add`.
join_machine() {
  local name="$1" log="$state/logs/join-$1.log" code share=()
  shift
  if [ "${1:-}" = --share ]; then
    share=(--share --host-address "$(host_address "$name")")
    shift
  fi
  spawn "join-$name" "$state/bin/$name" pace join --name "$name" "${share[@]}" \
    --listen "${address[$name]}:$((port + 2))" >/dev/null
  for _ in $(seq 50); do
    grep -qE '^ +[0-9A-Z]{4,5}(-[0-9A-Z]{4,5})+$' "$log" 2>/dev/null && break
    sleep 0.1
  done
  code="$(grep -oE '^ +[0-9A-Z]{4,5}(-[0-9A-Z]{4,5})+$' "$log" | head -1 | tr -d ' ')" ||
    die "$name showed no code; see $log"
  echo "$code" | as laptop pace add --name "$name" "$@" >>"$log.add" 2>&1 ||
    die "could not add $name; see $log.add"
  for _ in $(seq 50); do [ -z "$(running "join-$name" || true)" ] && break; sleep 0.1; done
  stop_label "join-$name"
}

start_link() { # HOST SETTINGS...
  local name="$1" control="$state/$1/link.control" args=() kv
  shift
  if [ -n "$(running "link-$name" || true)" ]; then
    printf '%s\n' "$@" >>"$control"
    return 0
  fi
  : >"$control"
  for kv in "$@"; do args+=(--set "$kv"); done
  spawn "link-$name" "$state/bin/$name" pace-relay \
    --listen "${address[$name]}:$((port + 3))" --to "$(host_address "$name")" \
    --control "$control" --stamp "${args[@]}" >/dev/null
}

# --- Commands ---------------------------------------------------------------

cmd_up() {
  local n_hosts=2 monitors=1 first_size=1920x1080 link="" app=0 first_display="" build=1 tablet_on_laptop=0
  local stores=0 hosts_share=0
  local name i w h mon
  port=47600 net=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --hosts) n_hosts="$2"; shift 2 ;;
      --monitors) monitors="$2"; shift 2 ;;
      --size) first_size="$2"; shift 2 ;;
      --stores) stores=1; shift ;;
      --link) link="$2"; shift 2 ;;
      --app) app=1; shift ;;
      --display) first_display="${2#:}"; shift 2 ;;
      --tablet-on-laptop) tablet_on_laptop=1; shift ;;
      --hosts-share-display) hosts_share=1; shift ;;
      --port) port="$2"; shift 2 ;;
      --net) net="$2"; shift 2 ;;
      --desktop) desktop="$2"; shift 2 ;;
      --no-build) build=0; shift ;;
      *) die "unknown option for up: $1 (scripts/standin.sh --help)" ;;
    esac
  done
  case "$n_hosts" in 1 | 2 | 3 | 4) ;; *) die "--hosts takes 1 to 4" ;; esac
  case "$monitors" in 1 | 2 | 3) ;; *) die "--monitors takes 1 to 3" ;; esac
  [[ "$first_size" =~ ^[0-9]+x[0-9]+$ ]] || die "--size takes WIDTHxHEIGHT"
  [ -z "$first_display" ] || [ "$first_display" -ge 55 ] ||
    die "display :$first_display is below :55; those belong to the person at this machine"
  need Xvnc "TigerVNC's server: tigervnc-x11-server on Fedora"
  need xdpyinfo "the X utilities: xdpyinfo on Fedora"
  need setsid
  if [ "$stores" = 1 ]; then
    need swtpm "a software TPM: swtpm on Fedora"
    need gnome-keyring-daemon "GNOME Keyring: gnome-keyring on Fedora"
    need dbus-daemon
    need dbus-send
  fi

  if [ -f "$pids" ]; then
    local pid at label
    while read -r pid at label; do
      alive "$pid" "$at" && die "a stand-in fleet is already up here ($label is running): run scripts/standin.sh down first"
    done <"$pids"
  fi
  if [ "$build" = 1 ]; then
    (cd "$root" && PATH="$HOME/.cargo/bin:$PATH" cargo build --release --quiet)
  fi
  for name in pace pace-host pace-viewer pace-remote pace-relay; do
    [ -x "$bin/$name" ] || die "$bin/$name is missing: build first (cargo build --release)"
  done

  # A clean start every time. Only a folder this script made is removed.
  if [ -e "$state" ]; then
    [ -f "$pids" ] || [ -z "$(ls -A "$state")" ] ||
      die "$state exists and is not a stand-in fleet's folder; move it away or set STANDIN_DIR"
    rm -rf "$state"
  fi
  mkdir -p "$state/bin" "$state/logs" "$state/shots"
  : >"$pids"
  # A start that fails half way leaves nothing running, and its logs.
  up_done=0
  trap '[ "$up_done" = 1 ] || { echo "standin: up did not finish: stopping what it started; the logs are in $state/logs" >&2; stop_all; case "$run" in /tmp/pace-standin-*) rm -rf "$run" ;; esac; }' EXIT

  # Sockets need short paths, so the machines' runtime folders are in /tmp:
  # a few sockets each, removed by `down`.
  local tag
  tag="$(printf %s "$state" | cksum | cut -d' ' -f1)"
  run="/tmp/pace-standin-$(id -u)-$tag"
  rm -rf "$run"
  mkdir -p "$run"
  chmod 700 "$run"
  [ -n "$net" ] || net="127.$((64 + tag % 128)).$((tag / 128 % 254 + 1))"
  [[ "$net" =~ ^127\.[0-9]+\.[0-9]+$ ]] || die "--net takes a loopback network, such as 127.90.1"

  namespaces=0
  if unshare -r -u -m true 2>/dev/null; then namespaces=1; fi

  local names=(studio server media-pc macbook)
  hosts=("${names[@]:0:$n_hosts}")
  machines=(laptop "${hosts[@]}" tablet)
  if [ -z "$first_display" ]; then
    first_display="$(free_displays "${#machines[@]}" "$((100 + tag % 40 * 10))")"
  fi
  [ "$first_display" -ge 55 ] || die "display :$first_display is below :55; those belong to the person at this machine"
  i=0
  for name in "${machines[@]}"; do
    display[$name]=$((first_display + i))
    if [ "$tablet_on_laptop" = 1 ] && [ "$name" = tablet ]; then display[$name]=$first_display; fi
    if [ "$hosts_share" = 1 ] && [ "$i" -gt 1 ] && [ "$name" != tablet ]; then
      display[$name]=$((first_display + 1))
    fi
    address[$name]="$net.$((i + 1))"
    role[$name]=viewer
    # Room for a 1920x1080 host's picture at full size, with its window.
    size[$name]=2200x1300
    i=$((i + 1))
  done
  role[laptop]="admin"
  for name in "${hosts[@]}"; do
    role[$name]=host
    size[$name]=1280x720
  done
  w="${first_size%%x*}"
  h="${first_size##*x}"
  size[${hosts[0]}]="$((w * monitors))x$h"
  save

  echo "Starting a stand-in fleet in $state"
  write_enter
  write_guards
  for name in "${machines[@]}"; do
    make_machine "$name"
    if { [ "$tablet_on_laptop" != 1 ] || [ "$name" != tablet ]; } &&
      { [ "$hosts_share" != 1 ] || [ "$name" = laptop ] || [ "$name" = tablet ] || [ "$name" = "${hosts[0]}" ]; }; then
      start_display "$name"
    fi
    if [ "$stores" = 1 ]; then start_stores "$name"; fi
  done
  for name in "${machines[@]}"; do write_demo "$name"; done
  if [ "$monitors" -gt 1 ]; then
    name="${hosts[0]}"
    for ((mon = 0; mon < monitors; mon++)); do
      as "$name" xrandr --setmonitor "DP-$((mon + 1))" \
        "$w/508x$h/286+$((mon * w))+0" "$([ "$mon" = 0 ] && echo VNC-0 || echo none)" >/dev/null
    done
  fi

  as laptop pace create --name laptop >"$state/logs/fleet.log" 2>&1 ||
    die "could not create the fleet; see $state/logs/fleet.log"
  local colors=('#1b2a3a' '#2a2433' '#1f3329' '#3a2a1b')
  i=0
  for name in "${hosts[@]}"; do
    join_machine "$name" --share
    as "$name" pace share set audio off >/dev/null
    as "$name" pace share set gamepads off >/dev/null
    as "$name" pace share set ssh-port "$((port + 1))" >/dev/null
    # Running before the next one joins: adding a host passes the new
    # roster to the others, and waits for those that do not answer.
    if [ "$hosts_share" != 1 ] || [ "$i" = 0 ]; then
      fill_screen "$name" "$((i == 0))" "${colors[$i]}"
    fi
    start_host "$name"
    i=$((i + 1))
  done
  join_machine tablet
  # Every host learns of the devices that joined after it.
  as laptop pace status --sync >>"$state/logs/fleet.log" 2>&1 || true
  # laptop's `ssh <host>`, as anything running there uses it (ssh reads
  # the account's real home, so the rig names this file with -F).
  as laptop pace ssh --setup --ssh-config "$state/laptop/home/.ssh/config" \
    --port "$((port + 1))" >>"$state/logs/fleet.log" 2>&1 || true
  if [ -n "$link" ]; then
    # shellcheck disable=SC2086
    start_link "${hosts[0]}" $link
  fi
  if [ "$app" = 1 ]; then cmd_app laptop; fi
  up_done=1
  echo
  cmd_status
}

cmd_status() {
  load
  local name pid at label up=0 me="scripts/standin.sh"
  printf '%-9s %-22s %-8s %-11s %s\n' MACHINE ROLE DISPLAY SCREEN ADDRESS
  for name in "${machines[@]}"; do
    case "${role[$name]}" in
      admin) label="manages the fleet" ;;
      host) label="host" ;;
      *) label="views" ;;
    esac
    printf '%-9s %-22s %-8s %-11s %s\n' "$name" "$label" ":${display[$name]}" "${size[$name]}" \
      "$(is_host "$name" && host_address "$name" || echo "${address[$name]}")"
  done
  echo
  echo "Running:"
  while read -r pid at label; do
    if alive "$pid" "$at"; then
      printf '  %-18s pid %s\n' "$label" "$pid"
      up=1
    fi
  done <"$pids"
  [ "$up" = 1 ] || echo "  nothing (scripts/standin.sh up starts it again, from nothing)"
  for name in "${hosts[@]}"; do
    [ -n "$(running "link-$name" || true)" ] &&
      echo "  $name is also reached through a shaped link at ${address[$name]}:$((port + 3))"
  done
  local ssh_port=""
  [ "$port" = 47600 ] || ssh_port=" --port $((port + 1))"
  cat <<EOF

Use it. Each line runs as the machine it names, never as you:
  $me view ${hosts[0]}                 ${hosts[0]}'s screen in a viewer window on laptop's display
  $me shot laptop --view          a picture of that window (without --view, the whole display)
  $me app                         the desktop app as laptop, at scale $scale
  $me shot laptop --app           a picture of the app's window
  $me as laptop pace status       any command as a machine
  $me as laptop pace ssh ${hosts[0]}$ssh_port uname -a
  $me as laptop ssh -F $state/laptop/home/.ssh/config ${hosts[0]} uname -a
                                                 plain ssh, as an AI agent on laptop would use it
  $me as ${hosts[0]}                   a shell as ${hosts[0]}
  $me host ${hosts[0]} restart --encoder software
                                                 its host again, with other options
  $me link ${hosts[0]} rate=2000 delay=20
                                                 a slow network in front of it
  $me down                        stop all of it

Logs are in $state/logs, pictures in $state/shots.
Each machine is also a command: $state/bin/laptop pace status
EOF
  if [ "$namespaces" != 1 ]; then
    echo
    echo "This kernel does not let a user make namespaces, so the machines show this computer's"
    echo "real hostname and ask its real Tailscale: check a picture before sharing it."
  fi
}

cmd_as() {
  load
  [ $# -ge 1 ] || die "usage: scripts/standin.sh as MACHINE [COMMAND...]"
  want_machine "$1"
  exec "$state/bin/$1" "${@:2}"
}

cmd_view() {
  load
  local host="" from=laptop direct=0 args=() to label
  while [ $# -gt 0 ]; do
    case "$1" in
      --as) from="$2"; shift 2 ;;
      --direct) direct=1; shift ;;
      *) if [ -z "$host" ]; then host="$1"; else args+=("$1"); fi; shift ;;
    esac
  done
  [ -n "$host" ] || die "usage: scripts/standin.sh view HOST [--as MACHINE] [pace open options]"
  want_host "$host"
  want_machine "$from"
  to="$host"
  if [ "$direct" = 0 ] && [ -n "$(running "link-$host" || true)" ]; then
    to="${address[$host]}:$((port + 3))"
  fi
  label="view-$from-$host"
  stop_label "$label"
  spawn "$label" "$state/bin/$from" pace open "$to" --no-gamepads "${args[@]}" >/dev/null
  local log="$state/logs/$label.log"
  for _ in $(seq 100); do
    grep -qE "connected to |Couldn't connect" "$log" 2>/dev/null && break
    [ -n "$(running "$label" || true)" ] || break
    sleep 0.1
  done
  if grep -q "Couldn't connect" "$log" 2>/dev/null; then
    # A refusal is a result too: the window stays, saying why.
    grep -m1 "Couldn't connect" "$log" >&2
    echo "The viewer's window on display :${display[$from]} says so too: scripts/standin.sh shot $from --view" >&2
    exit 1
  fi
  if [ -z "$(running "$label" || true)" ]; then
    tail -5 "$log" >&2
    die "the viewer ended; its log is $log"
  fi
  # The first picture on the screen, then a moment to settle.
  for _ in $(seq 50); do
    grep -q 'presenting' "$log" 2>/dev/null && break
    sleep 0.1
  done
  sleep 1
  echo "$from is viewing $host ($to) on display :${display[$from]}."
  echo "A picture: scripts/standin.sh shot $from --view    Its log: $state/logs/$label.log"
}

app_window() { as "$1" xdotool search --name '^Pace Remote$' 2>/dev/null | tail -1; }

cmd_app() {
  [ ${#machines[@]} -gt 0 ] || load
  local name="${1:-laptop}" label
  want_machine "$name"
  shift || true
  need xdotool "to find the app's window"
  label="app-$name"
  stop_label "$label"
  WINIT_X11_SCALE_FACTOR="$scale" spawn "$label" "$state/bin/$name" pace-remote \
    --demo-tailnet "$state/$name/demo.json" "$@" >/dev/null
  for _ in $(seq 100); do
    [ -n "$(app_window "$name")" ] && break
    [ -n "$(running "$label" || true)" ] || break
    sleep 0.1
  done
  if [ -z "$(app_window "$name")" ]; then
    tail -5 "$state/logs/$label.log" >&2
    die "the app's window did not appear; its log is $state/logs/$label.log"
  fi
  as "$name" xdotool windowmove "$(app_window "$name")" 0 0
  sleep 1.5
  echo "The app is open as $name on display :${display[$name]}, at scale $scale."
  echo "A picture: scripts/standin.sh shot $name --app"
  echo "Click and type: scripts/standin.sh as $name xdotool mousemove 200 300 click 1"
}

cmd_shot() {
  load
  local name="" file="" window="" id geometry x y w h
  while [ $# -gt 0 ]; do
    case "$1" in
      --app) window='^Pace Remote$'; shift ;;
      --view) window=' - Pace Remote$'; shift ;;
      --window) window="$2"; shift 2 ;;
      *) if [ -z "$name" ]; then name="$1"; else file="$1"; fi; shift ;;
    esac
  done
  [ -n "$name" ] || die "usage: scripts/standin.sh shot MACHINE [FILE] [--app | --view | --window REGEX]"
  want_machine "$name"
  need import "ImageMagick"
  [ -n "$file" ] || file="$state/shots/$name-$(date +%H%M%S).png"
  mkdir -p "$(dirname "$file")"
  if [ -n "$window" ]; then
    # The whole display, cut to the window: grabbing a window that has just
    # closed can hang the X server.
    id="$(as "$name" xdotool search --name "$window" | tail -1)" || true
    [ -n "$id" ] || die "no window named $window on $name's display"
    geometry="$(as "$name" xdotool getwindowgeometry --shell "$id")"
    x="$(sed -n 's/^X=//p' <<<"$geometry")" y="$(sed -n 's/^Y=//p' <<<"$geometry")"
    w="$(sed -n 's/^WIDTH=//p' <<<"$geometry")" h="$(sed -n 's/^HEIGHT=//p' <<<"$geometry")"
    as "$name" import -window root -crop "${w}x${h}+${x}+${y}" +repage "$file"
  else
    as "$name" import -window root "$file"
  fi
  echo "$file"
}

cmd_link() {
  load
  [ $# -ge 2 ] || die "usage: scripts/standin.sh link HOST SETTINGS...|off"
  local name="$1"
  shift
  want_host "$name"
  if [ "$1" = off ]; then
    stop_label "link-$name"
    echo "The link in front of $name is gone."
    return 0
  fi
  start_link "$name" "$@"
  echo "$name through the link: ${address[$name]}:$((port + 3)) ($*)."
  echo "scripts/standin.sh view $name goes through it; add --direct to go around."
}

cmd_host() {
  load
  [ $# -ge 2 ] || die "usage: scripts/standin.sh host HOST start|stop|restart [pace share now options]"
  local name="$1" what="$2"
  shift 2
  want_host "$name"
  case "$what" in
    stop) stop_label "host-$name" ;;
    start) start_host "$name" "$@" ;;
    restart) stop_label "host-$name"; start_host "$name" "$@" ;;
    *) die "host takes start, stop or restart" ;;
  esac
  echo "$name's host: $what. Its log is $state/logs/host-$name.log"
}

cmd_desktop() {
  load
  case "${1:-}" in light | dark) ;; *) die "usage: scripts/standin.sh desktop light|dark [browse|edit]" ;; esac
  case "${2:-browse}" in browse | edit) ;; *) die "the layout is browse or edit" ;; esac
  start_desktop "${hosts[0]}" "$1" "${2:-browse}"
}

cmd_env() {
  # No stand-in fleet is needed for the guard itself.
  echo "export PACE_STANDIN_ONLY=1 PACE_NO_AUDIO=1"
  echo "unset WAYLAND_DISPLAY WAYLAND_SOCKET"
  if [ -f "$conf" ]; then
    printf 'export PATH=%q:%q:"$PATH"\n' "$state/bin" "$bin"
  fi
}

cmd_down() {
  [ -f "$conf" ] || { echo "No stand-in fleet here."; return 0; }
  load
  stop_all
  # What a machine's own programs left running (the ssh-agent `pace ssh`
  # starts), or someone started by hand (`as studio pace share now &`), is
  # this fleet's too, and its displays are gone.
  local pid left
  left="$(strays | tr '\n' ' ')"
  if [ -n "${left// /}" ]; then
    echo "Also stopping what the machines left running: $left"
    # shellcheck disable=SC2086
    kill $left 2>/dev/null || true
    sleep 1
    for pid in $(strays); do kill -KILL "$pid" 2>/dev/null || true; done
  fi
  case "$run" in /tmp/pace-standin-*) rm -rf "$run" ;; esac
  echo "Stopped. The machines' folders and logs stay in $state until the next up."
}

case "${1:-}" in
  up) shift; cmd_up "$@" ;;
  status) cmd_status ;;
  as) shift; cmd_as "$@" ;;
  view) shift; cmd_view "$@" ;;
  app) shift; cmd_app "$@" ;;
  shot) shift; cmd_shot "$@" ;;
  link) shift; cmd_link "$@" ;;
  host) shift; cmd_host "$@" ;;
  desktop) shift; cmd_desktop "$@" ;;
  env) cmd_env ;;
  down) cmd_down ;;
  -h | --help | help | "") usage ;;
  *) die "unknown command: $1 (scripts/standin.sh --help)" ;;
esac
