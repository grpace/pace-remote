#!/usr/bin/env bash
# Measures this project and Sunshine with Moonlight the same way, on one
# machine: the same test content on the host's display, the same shaped
# network between them, and the same instrument reading the client's
# display from outside either viewer. See docs/performance.md, "Beside
# Sunshine and Moonlight", for the method and what it cannot see.
#
#   scripts/versus.sh [--product pace|sunshine|both|none|all|none,pace]
#                     [--scene typing|pauses|scroll|motion|game]
#                     [--size 1920x1080] [--fps 60] [--seconds 20] [--runs 1]
#                     [--link "rate=20000 delay=20"] [--outage SECONDS]
#                     [--step "SECONDS:rate=20000 ..."] [--switch SECONDS:SCENE]
#                     [--quality] [--dump-every MS] [--dump-window P:F:L]
#                     [--clicks] [--decode cpu|gpu]
#                     [--codec hevc|h264] [--bitrate KBPS] [--rival-bitrate KBPS]
#                     [--vsync] [--out DIR]
#                     [--client-display xvnc|gpu] [--moonlight-env "K=V ..."]
#                     [--pace-env "K=V ..."] [--pace-host "OPTIONS"]
#                     [--pace-view "OPTIONS"] [--host-display xvnc|gpu|hypr]
#                     [--host-capture x11|kwin]
#                     [--game-quality low|medium|high|ultra] [--game-fps N] [--game-lead S]
#                     [--pin-host CPUS] [--pin-client CPUS] [--pace-ab "NAME:K=V ..."]
#                     [--quiet-load L] [--displays H,C]
#
# --product   which to run; `both` alternates them, run by run. `none`
#             streams nothing, for what the host's screen does on its own
#             (with --scene game: the game's frame rate without a stream);
#             `all` is none, this project and Sunshine, in an order that
#             turns each round; `none,pace` leaves Sunshine out.
# --scene     what the host shows (pace-scene): text being typed on a
#             still page, a page scrolling, or a detailed picture panning.
#             `pauses`: the typed page, typed into for 2 s and then held
#             still for 4, with the beacon nearly still too, for what a
#             host makes of a page that stops changing (with --quality;
#             it gives few latency samples).
#             `game`: a GPU-heavy game load (Unigine Heaven, fetched by
#             scripts/versus-get.sh game) rendered by this machine's GPU on
#             the host's display, which must then be `--host-display gpu`.
#             Each run also records the game's own frame times, the CPU of
#             every core and of the host's threads, the display server's
#             CPU, and the GPU's engines and PCIe traffic. See
#             docs/performance.md, "What Streaming Costs a Game".
# --link      the path between them, pace-relay's settings for both
#             directions (rate in kbit/s, delay and jitter in ms one way,
#             loss in percent; see pace-relay --help). Empty: no shaping.
# --outage    cut the link for this many seconds, 8 s into the measured
#             window, and measure how long the picture takes to come back.
# --step      change the link this many seconds into the measured window,
#             to these settings, and say how long this project's stream took
#             to use the new rate (from the host's rate trace).
# --switch    change what the host shows this many seconds into the
#             measured window, to this scene (`--scene typing --switch
#             8:motion`: a desktop where someone types that starts playing a
#             video), and score the second before it and the second after
#             (the delay, and the longest wait between pictures).
# --quality   also save frames off the client's display and score them
#             against the host's (SSIM and PSNR, and VMAF where ffmpeg has it),
#             each frame's SSIM too, so the worst picture is known.
# --dump-every  with --quality, how often a frame is saved, in ms (400).
# --dump-window  with --quality, save frames only in these moments:
#             PERIOD:FROM:LEN in ms on the Unix clock (pace-scope
#             --dump-window). With a link of "flap_every=3000 flap_for=150"
#             (pace-relay's repeated outages), "3000:150:500" scores the
#             half second after each outage.
# --clicks    click through the viewer every 333 ms and time the reaction.
#             Sunshine is run without input (see below), so only this
#             project gets a number.
# --decode    where both clients decode. `cpu` (the default): FFmpeg on
#             the CPU, and both draw through SDL's OpenGL renderer, the
#             like-for-like path on a display with no GPU behind it (Xvnc).
#             `gpu`: both decode on the GPU. This project's viewer takes
#             the first GPU decoder that works (Vulkan Video, then CUDA,
#             then VA-API) and falls back to the CPU if none does.
#             Moonlight asks for hardware decoding; on Xvnc it is also
#             told to prefer Vulkan Video with libplacebo (PREFER_VULKAN=1),
#             its only GPU path that reaches that screen (its default,
#             VDPAU, presents nowhere there). On `--client-display gpu`
#             Moonlight keeps its own choice.
# --client-display  what the clients draw on. `xvnc` (the default): a
#             virtual X server in system memory with no GPU, where OpenGL is
#             Mesa's software rasterizer. `gpu`: a rootful Xwayland on a
#             private headless KWin, drawn by this machine's GPU, so each
#             client can take its own hardware path to the screen. The
#             instrument reads either the same way (MIT-SHM from the X
#             server); on `gpu` each grab is also a read back from the GPU.
# --bitrate   this project's highest bitrate (it adapts below it to the
#             path), and Moonlight's bitrate unless --rival-bitrate is given:
#             Sunshine holds the bitrate Moonlight asks for, so on a slow
#             link an informed user sets it under the link's rate.
# --vsync     this project's viewer waits for the display's refresh.
# --moonlight-env  environment for Moonlight in place of the one --decode
#             picks (for trying its other renderers), e.g. "PREFER_VULKAN=1".
# --pace-env  environment for this project's host and viewer, for traces
#             and experiments, e.g. "RUST_LOG=quinn_proto=trace".
# --pace-host more options for this project's host (`pace-host run`), e.g.
#             "--encoder-preset p1".
# --pace-view more options for this project's viewer (`pace-viewer connect`),
#             e.g. "--present copy".
# --host-display  what the host shows its picture on: `xvnc` (the
#             default); `gpu`, the same GPU-backed display as
#             --client-display gpu; or `hypr`, a full-screen window on a
#             private headless Hyprland, which this project's host reads
#             with wlr-screencopy, as on a wlroots desktop (Sunshine is not
#             set up for it). Its programs come from target/versus/hyprland
#             (scripts/versus-get.sh hyprland).
# --host-capture  how this project's host reads a GPU-backed host display:
#             `x11` (the default), MIT-SHM from its X server, as on an X11
#             desktop; or `kwin`, KWin's own screencast through a private
#             PipeWire, as on a KDE Plasma Wayland desktop. The X server is
#             then one full-screen window of KWin's, and the host reads KWin's
#             screen. Sunshine reads X11 either way.
# --game-quality  Heaven's quality and tessellation for --scene game
#             (high: High quality, normal tessellation, the default).
# --game-fps  hold the game to this many frames a second (a game with its
#             frame rate capped, or waiting for the display), instead of as
#             many as the GPU makes.
# --game-lead  how far into the game's flight each run's measured window
#             starts, in seconds (30): the same stretch every run.
# --pin-host, --pin-client  run each side's programs on these CPUs only
#             (taskset lists, e.g. 0-11 and 12-15): the host's display, the
#             game, the scene and each host on the first; the client's
#             display, each client, the instrument and the link on the
#             second, so a client on the same machine takes no time from the
#             game's cores.
# --pace-ab   one more product, `pace-NAME`: this project with this
#             environment added to its host and viewer, run beside the
#             others in each round, for comparing a change behind a switch
#             with the same lab, game and load. Give it once for each.
#             `PACE_BIN=DIR` among the words runs the host and viewer from
#             DIR instead (another build, such as the one before a change).
# --quiet-load L  before each run, wait (up to 10 minutes) until the
#             machine's one-minute load is under L and no other program is
#             using the GPU's video encoder, so a busy moment from others is
#             not measured. The run records the load either way.
# --displays H,C  the X display numbers made for the host and the client
#             (400,401 by default; never below 55), for a second lab
#             beside a running one.
# --out       where results go (default target/versus/runs/<time>):
#             one JSON per run and summary.json, and a table on stdout.
#
# Sunshine (host) and Moonlight (client) are not part of this repository:
# scripts/versus-get.sh downloads the pinned releases into target/versus/.
#
# Isolation. Everything runs inside a private user, network and mount
# namespace: the host and the client each get a network namespace of
# their own, joined only by pace-relay's TUN link, so nothing in the lab
# can be reached from this machine's network or reach it. Inside, the
# system D-Bus (Sunshine's mDNS goes through Avahi on it), the session's
# runtime folder (sound, the session bus, Wayland), /dev/uinput (Sunshine's
# virtual input devices would reach the real desktop) and the X sockets
# of displays below :400 are hidden. Displays :400 and :401 are created
# for the run and refused if they exist. A GPU-backed display's KWin sees
# only the GPU's render node: the card nodes (which drive real monitors),
# nvidia-modeset and the input devices are hidden from the whole lab.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

bin="$root/target/release"
versus="$root/target/versus"

product=both scene=motion size=1920x1080 fps=60 seconds=20 runs=1 link="" outage="" step="" switch="" dump_every=400 dump_window=""
moonlight_env=- pace_env="" pace_host_opts="" pace_view_opts="" rival_bitrate="" vsync=0 quality=0 clicks=0 decode=cpu client_display_kind=xvnc codec=hevc bitrate=20000 out=""
host_display_kind=xvnc host_capture=x11 game_quality=high game_fps=0 game_lead=30 pin_host="" pin_client="" quiet_load=""
declare -A pace_ab=()
host_display=400 client_display=401
args=("$@")
while [ $# -gt 0 ]; do
  case "$1" in
    --product) product="$2"; shift 2 ;;
    --scene) scene="$2"; shift 2 ;;
    --size) size="$2"; shift 2 ;;
    --fps) fps="$2"; shift 2 ;;
    --seconds) seconds="$2"; shift 2 ;;
    --runs) runs="$2"; shift 2 ;;
    --link) link="$2"; shift 2 ;;
    --outage) outage="$2"; shift 2 ;;
    --step) step="$2"; shift 2 ;;
    --switch) switch="$2"; shift 2 ;;
    --quality) quality=1; shift ;;
    --dump-every) dump_every="$2"; shift 2 ;;
    --dump-window) dump_window="$2"; shift 2 ;;
    --clicks) clicks=1; shift ;;
    --decode) decode="$2"; shift 2 ;;
    --moonlight-env) moonlight_env="$2"; shift 2 ;;
    --pace-env) pace_env="$2"; shift 2 ;;
    --pace-host) pace_host_opts="$2"; shift 2 ;;
    --pace-view) pace_view_opts="$2"; shift 2 ;;
    --client-display) client_display_kind="$2"; shift 2 ;;
    --host-display) host_display_kind="$2"; shift 2 ;;
    --host-capture) host_capture="$2"; shift 2 ;;
    --game-quality) game_quality="$2"; shift 2 ;;
    --game-fps) game_fps="$2"; shift 2 ;;
    --game-lead) game_lead="$2"; shift 2 ;;
    --pin-host) pin_host="$2"; shift 2 ;;
    --pin-client) pin_client="$2"; shift 2 ;;
    --quiet-load) quiet_load="$2"; shift 2 ;;
    --pace-ab) pace_ab["${2%%:*}"]="${2#*:}"; shift 2 ;;
    --codec) codec="$2"; shift 2 ;;
    --bitrate) bitrate="$2"; shift 2 ;;
    --rival-bitrate) rival_bitrate="$2"; shift 2 ;;
    --vsync) vsync=1; shift ;;
    --out) out="$2"; shift 2 ;;
    --displays) host_display="${2%,*}"; client_display="${2#*,}"; shift 2 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done
for d in "$host_display" "$client_display"; do
  if [ "$d" -lt 55 ]; then
    echo "refusing display :$d: displays below :55 may be someone's live session" >&2
    exit 2
  fi
done
case "$product" in
  pace) products=(pace) ;; sunshine) products=(sunshine) ;; both) products=(pace sunshine) ;;
  none) products=(none) ;; all) products=(none pace sunshine) ;; none,pace) products=(none pace) ;;
  *) echo "bad --product" >&2; exit 2 ;;
esac
for name in "${!pace_ab[@]}"; do products+=("pace-$name"); done
if [ "$scene" = game ] && [ "$host_display_kind" != gpu ]; then
  echo "--scene game needs --host-display gpu: the game is drawn by the GPU" >&2
  exit 2
fi
if [ "$host_display_kind" = hypr ] && [[ " ${products[*]} " == *" sunshine "* ]]; then
  echo "--host-display hypr measures this project alone: pass --product pace" >&2
  exit 2
fi
if [ "$host_capture" = kwin ] && [ "$host_display_kind" != gpu ]; then
  echo "--host-capture kwin needs --host-display gpu" >&2
  exit 2
fi
width="${size%x*}" height="${size#*x}"

# ---------------------------------------------------------------------------
# Outside the lab: check, build, make the content, then enter the lab.
if [ -z "${VERSUS_IN_LAB:-}" ]; then
  for d in "$host_display" "$client_display"; do
    if [ -e "/tmp/.X11-unix/X$d" ] || [ -e "/tmp/.X$d-lock" ]; then
      echo "display :$d is in use; pick others with --displays H,C" >&2
      exit 1
    fi
  done
  if [[ " ${products[*]} " == *" sunshine "* ]] &&
    { [ ! -x "$versus/sunshine/squashfs-root/usr/bin/sunshine" ] || [ ! -x "$versus/moonlight/squashfs-root/AppRun" ]; }; then
    echo "Sunshine and Moonlight are not in $versus; run scripts/versus-get.sh first" >&2
    exit 1
  fi
  if [ "$host_display_kind" = hypr ] && [ ! -x "$versus/hyprland/usr/bin/Hyprland" ]; then
    echo "Hyprland is not in $versus/hyprland; run scripts/versus-get.sh hyprland first" >&2
    exit 1
  fi
  export PATH="$HOME/.cargo/bin:$PATH"
  [ -n "${VERSUS_NO_BUILD:-}" ] || (cd "$root" && cargo build --release --quiet -p pace-host -p pace-viewer -p pace-cli -p pace-measure)
  if [ "$scene" = game ]; then
    if [ ! -x "$versus/game/heaven/bin/heaven_x64" ]; then
      echo "the game load is not in $versus/game; run scripts/versus-get.sh game first" >&2
      exit 1
    fi
    # The frame-time logger preloaded into the game, built from source.
    if [ ! -s "$versus/frametime.so" ] || [ "$root/scripts/frametime.c" -nt "$versus/frametime.so" ]; then
      cc -shared -fPIC -O2 -o "$versus/frametime.so" "$root/scripts/frametime.c" -ldl
    fi
  else
    [ -s "$versus/assets/$size/screen.size" ] || python3 "$root/scripts/versus-assets.py" "$versus/assets/$size" "$size"
  fi
  [ -n "$out" ] || out="$versus/runs/$(date +%Y%m%d-%H%M%S)"
  mkdir -p "$out" "$versus/lab"
  out="$(cd "$out" && pwd)"
  exec unshare --user --map-root-user --net --mount --propagation private \
    env -i PATH=/usr/local/bin:/usr/bin:/bin VERSUS_IN_LAB=1 HOME="$versus/lab/home" \
    VERSUS_OUT="$out" VERSUS_UID="$(id -u)" TERM=dumb LANG=C.UTF-8 bash "${BASH_SOURCE[0]}" "${args[@]}"
fi

# ---------------------------------------------------------------------------
# Inside the lab.
out="$VERSUS_OUT"
lab="$versus/lab"
mkdir -p "$HOME" "$lab/run"
export XDG_RUNTIME_DIR="$lab/run/xdg" XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
export PACE_STANDIN_ONLY=1 PACE_NO_AUDIO=1 SDL_AUDIODRIVER=dummy SDL_AUDIO_DRIVER=dummy PULSE_SERVER=unix:/nonexistent
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent

hide() { if [ -e "$1" ]; then mount --bind /dev/null "$1" 2>/dev/null || true; fi; }
hide /run/dbus/system_bus_socket
hide /var/run/dbus/system_bus_socket
hide /dev/uinput
hide /dev/uhid
# The session's runtime folder, replaced by an empty one only the lab sees.
private_run="/run/user/$VERSUS_UID"
mount -t tmpfs tmpfs "$private_run"
for sock in /tmp/.X11-unix/X*; do
  n="${sock##*/X}"
  [ "$n" -lt 400 ] 2>/dev/null && hide "$sock"
done
# A KWin of the lab's own draws with the GPU through its render node
# alone. The card nodes, which drive the real monitors, nvidia-modeset and
# the input devices are hidden from everything in the lab before it
# starts, and it is refused if one is still there.
if [ "$client_display_kind" = gpu ] || [ "$host_display_kind" != xvnc ]; then
  dri="$lab/run/dri"
  mkdir -p "$dri"
  mount -t tmpfs -o mode=755 tmpfs "$dri"
  for node in /dev/dri/renderD*; do
    touch "$dri/${node##*/}"
    mount --bind "$node" "$dri/${node##*/}"
  done
  mount --rbind "$dri" /dev/dri
  hide /dev/nvidia-modeset
  [ -d /dev/input ] && mount -t tmpfs tmpfs /dev/input
  # The lab's own PipeWire (--host-capture kwin) must not find a sound card.
  [ -d /dev/snd ] && mount -t tmpfs tmpfs /dev/snd
  # (A hidden node is /dev/null, device 1:3, in its place.)
  if ls /dev/dri/card* >/dev/null 2>&1 || ls /dev/input/event* >/dev/null 2>&1 ||
    { [ -e /dev/nvidia-modeset ] && [ "$(stat -c %t:%T /dev/nvidia-modeset)" != 1:3 ]; }; then
    echo "refusing a GPU display: a card, nvidia-modeset or input node is still visible" >&2
    exit 1
  fi
fi
# Each side's programs on its own CPUs, when asked.
on_host_cpus=() on_client_cpus=()
[ -n "$pin_host" ] && on_host_cpus=(taskset -c "$pin_host")
[ -n "$pin_client" ] && on_client_cpus=(taskset -c "$pin_client")

pids=()
cleanup() {
  for ((i = ${#pids[@]} - 1; i >= 0; i--)); do kill "${pids[$i]}" 2>/dev/null || true; done
  sleep 0.5
  for ((i = ${#pids[@]} - 1; i >= 0; i--)); do kill -9 "${pids[$i]}" 2>/dev/null || true; done
  wait 2>/dev/null || true
}
trap cleanup EXIT
now_ms() { date +%s%3N; }
# Asks a process to end, then makes it: Moonlight does not end on SIGTERM.
stop() {
  kill "$1" 2>/dev/null || true
  for _ in $(seq 30); do kill -0 "$1" 2>/dev/null || break; sleep 0.1; done
  kill -9 "$1" 2>/dev/null || true
  wait "$1" 2>/dev/null || true
}

# Two machines: this namespace is the host's, a child's is the client's.
ip link set lo up
unshare --net sleep infinity &
keeper=$!
pids+=("$keeper")
client_ns="/proc/$keeper/ns/net"
on_client() { nsenter --net="$client_ns" "$@"; }
sleep 0.2
: >"$lab/run/relay.control"
relay_args=()
for kv in $link; do relay_args+=(--set "$kv"); done
"${on_client_cpus[@]}" "$bin/pace-relay" --between "/proc/$$/ns/net" "$client_ns" --tun wan0 \
  --control "$lab/run/relay.control" --stamp "${relay_args[@]}" 2>"$lab/run/relay.log" &
pids+=($!)
for _ in $(seq 100); do
  ip link show wan0 >/dev/null 2>&1 && on_client ip link show wan0 >/dev/null 2>&1 && break
  sleep 0.05
done
ip addr add 10.77.0.1/24 dev wan0 && ip link set wan0 up
on_client sh -c 'ip link set lo up && ip addr add 10.77.0.2/24 dev wan0 && ip link set wan0 up'
host_ip=10.77.0.1

# The path, checked with a plain probe before anything is trusted to it.
probe="$(on_client ping -c 20 -i 0.05 -q "$host_ip" | tail -1)"
echo "link: ${link:-unshaped}; ping: $probe" | tee "$out/link.txt"

# The two displays. The second argument is the side whose CPUs it runs
# on: host or client.
start_display() {
  local -n cpus="on_${2}_cpus"
  "${cpus[@]}" Xvnc ":$1" -geometry "$size" -depth 24 -SecurityTypes None -localhost \
    -interface 127.0.0.1 -rfbport "$((5900 + $1))" -nolisten tcp -AlwaysShared \
    >"$lab/run/xvnc$1.log" 2>&1 &
  pids+=($!)
  for _ in $(seq 100); do DISPLAY=":$1" xdpyinfo >/dev/null 2>&1 && return; sleep 0.05; done
  echo "Xvnc :$1 did not start" >&2; exit 1
}
# A GPU-backed X display: rootful Xwayland on a headless KWin of its own,
# with a private session bus, all in the lab's private runtime folder.
start_gpu_display() {
  local -n cpus="on_${2}_cpus"
  # Short: a Wayland socket's path must fit in 108 bytes.
  local rt="$private_run/kwin$1"
  mkdir -p "$rt" && chmod 700 "$rt"
  dbus-daemon --session --nofork --address="unix:path=$rt/bus" >"$lab/run/kwin-bus$1.log" 2>&1 &
  pids+=($!)
  for _ in $(seq 50); do [ -S "$rt/bus" ] && break; sleep 0.05; done
  # KWin's screencast goes through PipeWire: a private one, with its own
  # session manager and no sound devices, in KWin's runtime folder.
  if [ "$2" = host ] && [ "$host_capture" = kwin ]; then
    local pwc="$lab/run/pipewire"
    mkdir -p "$pwc"
    # A copy, so the system's drop-ins (an AirPlay finder among them) are
    # not read.
    cp /usr/share/pipewire/pipewire.conf "$pwc/pipewire.conf"
    XDG_RUNTIME_DIR="$rt" PIPEWIRE_RUNTIME_DIR="$rt" DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" \
      "${cpus[@]}" pipewire -c "$pwc/pipewire.conf" >"$lab/run/pipewire.log" 2>&1 &
    pids+=($!)
    pipewire_pid=$!
    for _ in $(seq 50); do [ -S "$rt/pipewire-0" ] && break; sleep 0.1; done
    XDG_RUNTIME_DIR="$rt" PIPEWIRE_RUNTIME_DIR="$rt" DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" \
      "${cpus[@]}" wireplumber -p policy >"$lab/run/wireplumber.log" 2>&1 &
    pids+=($!)
    host_rt="$rt"
  fi
  XDG_RUNTIME_DIR="$rt" DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" \
    "${cpus[@]}" kwin_wayland --virtual --no-lockscreen --no-global-shortcuts --no-kactivities \
    --socket wl-versus --width "$width" --height "$height" >"$lab/run/kwin$1.log" 2>&1 &
  pids+=($!)
  eval "kwin_pid_$2=\$!"
  for _ in $(seq 100); do [ -S "$rt/wl-versus" ] && break; sleep 0.1; done
  # The virtual output refreshes at 60 Hz; a faster stream gets a mode to
  # match, or clients that wait for the refresh would be held to 60.
  if [ "$fps" -gt 60 ]; then
    XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY=wl-versus DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" \
      kscreen-doctor "output.1.addCustomMode.$width.$height.$((fps * 1000)).full" >/dev/null 2>&1
    sleep 0.5
    XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY=wl-versus DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" \
      kscreen-doctor output.1.mode.2 >/dev/null 2>&1
    XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY=wl-versus DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" \
      kscreen-doctor -o 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' | grep -m1 'Modes' >"$lab/run/kwin-mode.txt"
  fi
  # The host's X server fills KWin's screen, as a game does.
  local whole=()
  [ "$2" = host ] && whole=(-fullscreen)
  XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY=wl-versus "${cpus[@]}" Xwayland ":$1" -geometry "$size" "${whole[@]}" -nolisten tcp \
    >"$lab/run/xwayland$1.log" 2>&1 &
  pids+=($!)
  eval "xserver_pid_$2=\$!"
  for _ in $(seq 100); do DISPLAY=":$1" xdpyinfo >/dev/null 2>&1 && return; sleep 0.1; done
  echo "the GPU display :$1 did not start" >&2; exit 1
}
# A private Hyprland with one headless output of the host's size, and on it
# a rootful full-screen Xwayland for the scenes. Hyprland has no headless
# start of its own: it nests in a headless labwc, both from a tree of their
# own (target/versus/hyprland), and is told of no graphics card, which the
# lab hides from it besides.
hypr_tree="$versus/hyprland"
start_hypr_display() {
  hypr_rt="$private_run/hy"
  mkdir -p "$hypr_rt" && chmod 700 "$hypr_rt"
  mkdir -p "$hypr_tree$hypr_rt" "$hypr_tree"/{dev,proc,sys} "$hypr_tree"/root/.config/{hypr,labwc}
  mount --rbind /dev "$hypr_tree/dev"
  mount --rbind /proc "$hypr_tree/proc"
  mount --rbind /sys "$hypr_tree/sys"
  mount --bind "$hypr_rt" "$hypr_tree$hypr_rt"
  mount -t tmpfs tmpfs "$hypr_tree/tmp"
  local hz=60
  [ "$fps" -gt 60 ] && hz="$fps"
  cat >"$hypr_tree/root/.config/hypr/hyprland.lua" <<LUA
hl.config({ xwayland = { enabled = false }, animations = { enabled = false },
  general = { gaps_in = 0, gaps_out = 0, border_size = 0 },
  decoration = { rounding = 0, blur = { enabled = false }, shadow = { enabled = false } },
  misc = { disable_hyprland_logo = true, disable_splash_rendering = true } })
hl.monitor({ output = "HEADLESS-2", mode = "${size}@${hz}", position = "0x0", scale = 1 })
hl.monitor({ output = "WAYLAND-1", mode = "640x480", position = "9000x0", scale = 1 })
LUA
  local within=(env -i PATH=/usr/bin HOME=/root XDG_RUNTIME_DIR="$hypr_rt")
  (cd / && exec "${within[@]}" WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_LIBINPUT_NO_DEVICES=1 \
    chroot "$hypr_tree" labwc) >"$lab/run/labwc.log" 2>&1 &
  pids+=($!)
  for _ in $(seq 100); do [ -S "$hypr_rt/wayland-0" ] && break; sleep 0.1; done
  (cd / && exec "${within[@]}" WAYLAND_DISPLAY=wayland-0 AQ_DRM_DEVICES=/nonexistent \
    "${on_host_cpus[@]}" chroot "$hypr_tree" Hyprland --i-am-really-stupid) >"$lab/run/hyprland.log" 2>&1 &
  kwin_pid_host=$!
  pids+=($!)
  local instance socket
  hypr_sig=""
  for _ in $(seq 100); do
    for instance in "$hypr_rt"/hypr/*; do
      [ -S "$instance/.socket.sock" ] || continue
      hypr_sig="${instance##*/}"
      break 2
    done
    sleep 0.1
  done
  [ -n "$hypr_sig" ] || die "Hyprland did not open its control socket"
  sleep 1
  # What this project's host asks Hyprland with, first on the host's PATH.
  cat >"$lab/run/hyprctl" <<SH
#!/bin/sh
exec env -i PATH=/usr/bin HOME=/root XDG_RUNTIME_DIR="$hypr_rt" HYPRLAND_INSTANCE_SIGNATURE="$hypr_sig" chroot "$hypr_tree" hyprctl "\$@"
SH
  chmod +x "$lab/run/hyprctl"
  "$lab/run/hyprctl" output create headless HEADLESS-2 >"$lab/run/hyprctl.log" 2>&1 || true
  sleep 0.5
  "$lab/run/hyprctl" eval 'hl.monitor({ output = "WAYLAND-1", disabled = true })' >>"$lab/run/hyprctl.log" 2>&1 || true
  sleep 0.5
  "$lab/run/hyprctl" -j monitors all >"$out/monitors.json" 2>&1 || true
  hypr_wl=""
  for socket in "$hypr_rt"/wayland-[1-9]*; do
    [ -S "$socket" ] || continue
    hypr_wl="${socket##*/}"
    break
  done
  [ -n "$hypr_wl" ] || die "Hyprland did not open a Wayland socket"
  XDG_RUNTIME_DIR="$hypr_rt" WAYLAND_DISPLAY="$hypr_wl" "${on_host_cpus[@]}" Xwayland ":$1" -geometry "$size" -fullscreen -nolisten tcp \
    >"$lab/run/xwayland$1.log" 2>&1 &
  xserver_pid_host=$!
  pids+=($!)
  for _ in $(seq 100); do DISPLAY=":$1" xdpyinfo >/dev/null 2>&1 && return; sleep 0.1; done
  echo "the Hyprland display :$1 did not start" >&2
  exit 1
}
kwin_pid_host="" xserver_pid_host="" pipewire_pid="" host_rt=""
if [ "$host_display_kind" = hypr ]; then
  start_hypr_display "$host_display"
elif [ "$host_display_kind" = gpu ]; then
  start_gpu_display "$host_display" host
else
  start_display "$host_display" host
  xserver_pid_host=$!
fi
if [ "$client_display_kind" = gpu ]; then
  start_gpu_display "$client_display" client
else
  start_display "$client_display" client
fi
export DISPLAY=":$host_display"

# The game load: Unigine Heaven flying its scene, the size of the screen,
# with each frame's time logged by scripts/frametime.c. It is started
# afresh for each run and measured over the same stretch of its flight
# (--game-lead seconds after its first frame), since what it draws, and so
# its frame rate, changes along the way.
game_pid=""
if [ "$scene" = game ]; then
  case "$game_quality" in
    low) game_defines=QUALITY_LOW,TESSELLATION_DISABLED ;;
    medium) game_defines=QUALITY_MEDIUM,TESSELLATION_MODERATE ;;
    high) game_defines=QUALITY_HIGH,TESSELLATION_NORMAL ;;
    ultra) game_defines=QUALITY_ULTRA,TESSELLATION_EXTREME ;;
    *) echo "bad --game-quality" >&2; exit 2 ;;
  esac
  held=""
  [ "$game_fps" -gt 0 ] && held=", held to $game_fps fps"
  echo "game: Unigine Heaven, $game_quality, $size$held, measured from ${game_lead} s into its flight" | tee -a "$out/link.txt"
fi
# Starts the game for run folder $1 and waits until it draws; sets
# game_pid and game_start_ms (its first frame, Unix ms).
start_game() {
  : >"$1/game-frames.log"
  # FRAMETIME_FPS: the logger holds the game to a frame rate, as a game's
  # own limit would.
  (cd "$versus/game/heaven/bin" &&
    exec env DISPLAY=":$host_display" LD_LIBRARY_PATH=./x64 \
      LD_PRELOAD="$versus/frametime.so" FRAMETIME_LOG="$1/game-frames.log" FRAMETIME_FPS="$game_fps" \
      "${on_host_cpus[@]}" ./heaven_x64 -data_path ../ -sound_app null \
      -engine_config ../data/heaven_4.0.cfg -system_script heaven/unigine.cpp \
      -video_app opengl -video_mode -1 -video_width "$width" -video_height "$height" \
      -video_fullscreen 0 -video_multisample 2 \
      -extern_define "RELEASE,LANGUAGE_EN,$game_defines") >"$1/game.log" 2>&1 &
  game_pid=$!
  pids+=("$game_pid")
  # Loading its world takes several seconds, with a frame now and then; it
  # is flying once frames come quickly. The first frame after the loading's
  # last long pause starts the clock.
  for _ in $(seq 600); do [ "$(wc -l <"$1/game-frames.log")" -gt 120 ] && break; sleep 0.1; done
  game_start_ms=$(awk 'NR == 1 || $1 - last > 1000000 { start = $1 } { last = $1 } END { print int(start / 1000) }' "$1/game-frames.log")
}
# Heaven does not end on SIGTERM.
stop_game() {
  [ -n "$game_pid" ] || return 0
  kill -9 "$game_pid" 2>/dev/null || true
  wait "$game_pid" 2>/dev/null || true
  game_pid=""
}

# Per process: user and system CPU seconds so far.
cpu_s() { awk '{printf "%.2f", ($14 + $15) / 100}' "/proc/$1/stat" 2>/dev/null || echo 0; }
# What versus.py reads the CPU from: every core's time (/proc/stat), the
# host's threads, and the host's display server, its KWin and the game.
snapshot() {
  {
    echo "# time $(now_ms)"
    grep '^cpu' /proc/stat
    local p t
    for p in "${xserver_pid_host:-}" "${kwin_pid_host:-}" "${game_pid:-}" "${pipewire_pid:-}"; do
      [ -n "$p" ] && [ -r "/proc/$p/stat" ] && echo "proc $(cat "/proc/$p/stat")"
    done
    if [ "$2" != 0 ]; then
      for t in /proc/"$2"/task/*; do
        echo "thread $(cat "$t/stat" 2>/dev/null)"
      done
    fi
  } >"$1"
}

# --- This project ----------------------------------------------------------
pace_dir="$lab/pace"
pace_ready=0
pace_setup() {
  [ "$pace_ready" = 1 ] && return
  rm -rf "$pace_dir" && mkdir -p "$pace_dir"
  # A fleet of one machine: the host's key first, so the fleet lists it.
  "$bin/pace-host" --data-dir "$pace_dir/host" --fleet-dir "$pace_dir/fleet" audit >/dev/null
  "$bin/pace" --data-dir "$pace_dir" create --name versus >/dev/null
  # SSH off: it would look for this machine's tailnet address (the
  # Tailscale app answers from outside the lab's namespace) and serve
  # there. The lab measures the screen only.
  "$bin/pace-host" --data-dir "$pace_dir/host" --fleet-dir "$pace_dir/fleet" settings set ssh off >/dev/null
  pace_ready=1
}
pace_host() {
  # Where it reads the screen: the X server, or KWin's screencast.
  local where=(DISPLAY=":$host_display") display=(--display ":$host_display")
  if [ "$host_capture" = kwin ]; then
    where=(WAYLAND_DISPLAY=wl-versus XDG_RUNTIME_DIR="$host_rt" PIPEWIRE_RUNTIME_DIR="$host_rt"
      DBUS_SESSION_BUS_ADDRESS="unix:path=$host_rt/bus" XDG_CURRENT_DESKTOP=KDE)
    display=(--backend wayland)
  elif [ "$host_display_kind" = hypr ]; then
    where=(PATH="$lab/run:$PATH" WAYLAND_DISPLAY="$hypr_wl" XDG_RUNTIME_DIR="$hypr_rt"
      HYPRLAND_INSTANCE_SIGNATURE="$hypr_sig" XDG_CURRENT_DESKTOP=Hyprland XDG_SESSION_TYPE=wayland)
    display=(--backend wayland)
  fi
  # shellcheck disable=SC2086 # split on purpose: K=V words and options
  env "${where[@]}" PACE_RATE_TRACE="$1/rate.trace" PACE_FRAME_TRACE="$1/frames.trace" $pace_env $variant_env "${on_host_cpus[@]}" "$pace_bin/pace-host" --data-dir "$pace_dir/host" --fleet-dir "$pace_dir/fleet" \
    run "${display[@]}" --listen "$host_ip:49100" --fps "$fps" --bitrate "$bitrate" \
    --codec "$codec" --no-audio $pace_host_opts 2>"$1/host.log" &
  host_pid=$!
}
pace_client() {
  local dec=software pace_vsync=()
  [ "$decode" = gpu ] && dec=auto
  [ "$vsync" = 1 ] && pace_vsync=(--vsync)
  # shellcheck disable=SC2086 # split on purpose: K=V words
  nsenter --net="$client_ns" env DISPLAY=":$client_display" SDL_VIDEODRIVER=x11 RUST_LOG=warn PACE_VIEW_FRAME_TRACE="$1/view-frames.trace" $pace_env $variant_env \
    "${on_client_cpus[@]}" "$pace_bin/pace-viewer" --data-dir "$pace_dir/viewer" --fleet-dir "$pace_dir/fleet" \
    connect "$host_ip:49100" --allow-any-address --fps "$fps" --bitrate "$bitrate" \
    --window "$size" --decoder "$dec" --no-audio --no-gamepads --no-clipboard \
    --stats-json "$1/pace-stats.json" "${pace_vsync[@]}" $pace_view_opts 2>"$1/client.log" &
  client_pid=$!
}

# --- Sunshine and Moonlight ------------------------------------------------
sun_bin="$versus/sunshine/squashfs-root/usr/bin/sunshine"
moon_bin="$versus/moonlight/squashfs-root/AppRun"
sun_dir="$HOME/.config/sunshine"
sun_ready=0
sunshine_config() {
  mkdir -p "$sun_dir"
  local nv_codec_hevc=1
  [ "$codec" = h264 ] && nv_codec_hevc=0
  cat >"$sun_dir/sunshine.conf" <<EOF
sunshine_name = lab-host
min_log_level = info
system_tray = disabled
upnp = disabled
address_family = ipv4
bind_address = $host_ip
origin_web_ui_allowed = pc
capture = x11
encoder = nvenc
stream_audio = disabled
mouse = disabled
keyboard = disabled
controller = disabled
hevc_mode = $((nv_codec_hevc + 1))
file_apps = $sun_dir/apps.json
credentials_file = $sun_dir/credentials.json
file_state = $sun_dir/state.json
log_path = $sun_dir/sunshine.log
pkey = $sun_dir/key.pem
cert = $sun_dir/cert.pem
EOF
  cat >"$sun_dir/apps.json" <<'EOF'
{"env": {}, "apps": [{"name": "Desktop", "image-path": "desktop.png"}]}
EOF
  # A random web-interface login nobody is told, so the web page is never
  # left open for a first visitor to claim. Stored hashed, as Sunshine
  # keeps it; the password itself is never written anywhere.
  if [ ! -s "$sun_dir/credentials.json" ]; then
    python3 -I - "$sun_dir/credentials.json" <<'EOF'
import hashlib, json, secrets, string, sys
password = secrets.token_urlsafe(24)
salt = "".join(secrets.choice(string.ascii_letters) for _ in range(16))
digest = hashlib.sha256((password + salt).encode()).hexdigest().upper()
with open(sys.argv[1], "w") as fh:
    json.dump({"username": "lab-" + secrets.token_hex(4), "salt": salt, "password": digest}, fh)
EOF
    chmod 600 "$sun_dir/credentials.json"
  fi
}
sun_host() {
  local fifo="$lab/run/sunshine.pin"
  rm -f "$fifo" && mkfifo "$fifo"
  # -0: pairing PINs come from stdin, not the web interface.
  (exec 3<>"$fifo"; DISPLAY=":$host_display" exec "${on_host_cpus[@]}" "$sun_bin" -0 "$sun_dir/sunshine.conf" <&3 >"$1/host.log" 2>&1) &
  host_pid=$!
  for _ in $(seq 100); do
    ss -tln | grep -q "$host_ip:47989" && return
    sleep 0.1
  done
  echo "Sunshine did not start; see $1/host.log" >&2
  return 1
}
# Run in the background with `&` straight from here, not through a shell
# function, so that $! is Moonlight's own process. With CPU decoding,
# Vulkan is hidden from it so that it draws with SDL's OpenGL renderer as
# the other viewer does; with GPU decoding it is asked to prefer Vulkan.
moon_env=(VK_DRIVER_FILES=/nonexistent)
# On the GPU display Moonlight's own choice (VDPAU on NVIDIA) works and
# is left alone; on Xvnc VDPAU presents nowhere, so Vulkan is preferred.
[ "$decode" = gpu ] && moon_env=(VERSUS=1)
[ "$decode" = gpu ] && [ "$client_display_kind" = xvnc ] && moon_env=(PREFER_VULKAN=1)
# shellcheck disable=SC2206 # split on purpose: K=V words
[ "$moonlight_env" != - ] && moon_env=(VERSUS=1 $moonlight_env)
moonlight=(nsenter --net="$client_ns" env DISPLAY=":$client_display" HOME="$HOME"
  XDG_CONFIG_HOME="$XDG_CONFIG_HOME" QT_QPA_PLATFORM=xcb SDL_AUDIODRIVER=dummy "${moon_env[@]}"
  "${on_client_cpus[@]}" "$moon_bin")
sun_pair() {
  [ "$sun_ready" = 1 ] && return
  sunshine_config
  if [ ! -s "$lab/paired" ]; then
    local d="$out/pairing"
    mkdir -p "$d"
    # What a failed pairing left: Moonlight keeps the host it could not
    # pair with and looks only for it again, so every later run fails.
    rm -f "$XDG_CONFIG_HOME/Moonlight Game Streaming Project/Moonlight.conf" "$sun_dir/state.json"
    sun_host "$d"
    local pin
    pin="$(printf '%04d' $((RANDOM % 10000)))"
    "${moonlight[@]}" pair "$host_ip" --pin "$pin" >"$d/moonlight.log" 2>&1 &
    local mp=$!
    sleep 3
    echo "$pin" >"$lab/run/sunshine.pin"
    # Moonlight's pair command stays open on its result; Sunshine's state
    # file says when the client is saved.
    local ok=0
    for _ in $(seq 200); do
      grep -q '"cert"' "$sun_dir/state.json" 2>/dev/null && { ok=1; break; }
      sleep 0.1
    done
    # Sunshine saves the client a request before Moonlight's last one
    # (the pairing challenge) is answered and Moonlight saves the host:
    # stopped before then, Moonlight is left unpaired with Sunshine
    # believing it paired.
    local conf="$XDG_CONFIG_HOME/Moonlight Game Streaming Project/Moonlight.conf"
    if [ "$ok" = 1 ]; then
      ok=0
      for _ in $(seq 100); do
        grep -qE '^1\\srvcert=.{100}' "$conf" 2>/dev/null && { ok=1; break; }
        sleep 0.1
      done
    fi
    stop "$mp"
    stop "$host_pid"
    [ "$ok" = 1 ] || die "pairing failed; see $d"
    echo yes >"$lab/paired"
  fi
  sun_ready=1
}
sun_client() {
  local dec=software vcodec=HEVC
  [ "$decode" = gpu ] && dec=hardware
  [ "$codec" = h264 ] && vcodec=H.264
  # The lowest-latency choices Moonlight offers: no V-Sync, no frame
  # pacing, the stream at the display's own size and full screen.
  "${moonlight[@]}" stream "$host_ip" Desktop --resolution "$size" --fps "$fps" --bitrate "${rival_bitrate:-$bitrate}" \
    --no-vsync --no-frame-pacing --display-mode borderless --video-codec "$vcodec" \
    --video-decoder "$dec" --audio-config stereo --no-audio-on-host --no-quit-after \
    --no-performance-overlay --no-hdr --no-yuv444 --no-game-optimization \
    >"$1/client.log" 2>&1 &
  client_pid=$!
}

# --- One run ---------------------------------------------------------------
warmup=3
# Waits for a quiet moment: the load under --quiet-load, and the GPU's
# video encoder idle.
wait_quiet() {
  [ -n "$quiet_load" ] || return 0
  local waited=0
  while [ "$waited" -lt 600 ]; do
    local load enc
    load="$(cut -d' ' -f1 /proc/loadavg)"
    enc="$(nvidia-smi --query-gpu=utilization.encoder --format=csv,noheader,nounits 2>/dev/null | head -1)"
    if awk "BEGIN{exit !($load < $quiet_load)}" && [ "${enc:-0}" -eq 0 ]; then
      [ "$waited" -gt 0 ] && echo "   (waited ${waited} s for a quiet moment)"
      return 0
    fi
    sleep 2
    waited=$((waited + 2))
  done
  echo "   (no quiet moment in 10 minutes; measured anyway)"
}

one_run() {
  local prod="$1" n="$2"
  local d="$out/$prod-$n"
  mkdir -p "$d"
  wait_quiet
  echo "== $prod, run $n: $scene $size@$fps, link '${link:-none}'${outage:+, outage ${outage}s}"
  : >"$lab/run/relay.control"
  for kv in $link; do echo "$kv" >>"$lab/run/relay.control"; done
  echo outage=0 >>"$lab/run/relay.control"

  # The game, or a test scene, for this run.
  local scene_pid=""
  if [ "$scene" = game ]; then
    start_game "$d"
  else
    DISPLAY=":$host_display" "${on_host_cpus[@]}" "$bin/pace-scene" --display ":$host_display" --scene "$scene" \
      --assets "$versus/assets/$size" --fps "$fps" 2>"$d/scene.log" &
    scene_pid=$!
    pids+=("$scene_pid")
  fi
  # The beacon is what is timed: busy scenes redraw it four times a
  # frame; on the typing scene it changes 20 times a second, so the
  # desktop stays as still as a desktop where someone types.
  local hz=$((fps * 4))
  [ "$scene" = typing ] && hz=20
  # On the pauses scene a page that holds still is what is measured: a
  # beacon ticking through the holds would be a change of its own.
  [ "$scene" = pauses ] && hz=0.1
  DISPLAY=":$host_display" "${on_host_cpus[@]}" "$bin/pace-beacon" --display ":$host_display" --hz "$hz" &
  local beacon_pid=$!
  pids+=("$beacon_pid")
  sleep 1

  host_pid="" client_pid="" variant_env="" pace_bin="$bin"
  [[ "$prod" == pace-* ]] && variant_env="${pace_ab[${prod#pace-}]}"
  local w kept=""
  for w in $variant_env; do
    case "$w" in PACE_BIN=*) pace_bin="${w#PACE_BIN=}" ;; *) kept="$kept $w" ;; esac
  done
  variant_env="$kept"
  case "$prod" in
    pace | pace-*) pace_setup; pace_host "$d" ;;
    sunshine) sun_pair; sun_host "$d" ;;
  esac
  [ -n "$host_pid" ] && pids+=("$host_pid")
  sleep 2

  # The scope runs long enough for a slow start; the window is cut later.
  local total=$((30 + warmup + seconds + 2))
  local scope_args=(--display ":$client_display" --at "0,0" --seconds "$total" --out "$d/scope.csv")
  [ "$clicks" = 1 ] && scope_args+=(--click-every-ms 333)
  [ "$quality" = 1 ] && scope_args+=(--dump-every-ms "$dump_every" --dump-dir "$d/frames")
  [ "$quality" = 1 ] && [ -n "$dump_window" ] && scope_args+=(--dump-window "$dump_window")
  local scope_pid=""
  if [ "$prod" != none ]; then
    "${on_client_cpus[@]}" "$bin/pace-scope" "${scope_args[@]}" 2>"$d/scope.log" &
    scope_pid=$!
    pids+=("$scope_pid")
  fi
  sleep 0.2

  local load_start t_client
  load_start="$(cut -d' ' -f1 /proc/loadavg)"
  t_client="$(now_ms)"
  case "$prod" in
    pace | pace-*) pace_client "$d" ;;
    sunshine) sun_client "$d" ;;
  esac
  [ -n "$client_pid" ] && pids+=("$client_pid")

  # The window opens $warmup seconds after the first picture (or 30 s
  # after the client's start if none came), so a slow start is counted in
  # the first-picture time and not against the frame rate.
  if [ "$prod" != none ]; then
    for _ in $(seq 300); do grep -q '^f,' "$d/scope.csv" 2>/dev/null && break; sleep 0.1; done
  fi
  sleep "$warmup"
  # The game's window is the same stretch of its flight in every run.
  if [ "$scene" = game ]; then
    local wait_ms=$((game_start_ms + game_lead * 1000 - $(now_ms)))
    [ "$wait_ms" -gt 0 ] && sleep "$(awk "BEGIN{print $wait_ms / 1000}")"
  fi
  # nsenter, env and Moonlight's AppRun all exec, so these are the
  # programs' own processes.
  local cpid="${client_pid:-0}" hpid="${host_pid:-0}"
  local t_window host_cpu0 client_cpu0
  t_window="$(now_ms)"
  host_cpu0="$(cpu_s "$hpid")"; client_cpu0="$(cpu_s "$cpid")"
  snapshot "$d/cpu-start.txt" "$hpid"
  nvidia-smi pmon -s u -d 1 -c "$seconds" >"$d/gpu.txt" 2>&1 &
  local gpu_pid=$!
  # The whole GPU each second: power, its engines (sm is the 3D and
  # compute work, mem the memory controller, enc and dec the video
  # engines), clocks and PCIe traffic each way.
  nvidia-smi dmon -s puct -d 1 -c "$seconds" >"$d/dmon.txt" 2>&1 &
  local dmon_pid=$!
  local t_cut="" t_back="" t_step="" t_switch=""
  if [ -n "$switch" ]; then
    sleep "${switch%%:*}"
    # The new scene, and the beacon at the rate a busy scene has it.
    kill "$scene_pid" 2>/dev/null || true
    wait "$scene_pid" 2>/dev/null || true
    DISPLAY=":$host_display" "$bin/pace-scene" --display ":$host_display" --scene "${switch#*:}" \
      --assets "$versus/assets/$size" --fps "$fps" 2>>"$d/scene.log" &
    scene_pid=$!
    pids+=("$scene_pid")
    t_switch="$(now_ms)"
    if [ "${switch#*:}" != typing ] && [ "$hz" != $((fps * 4)) ]; then
      kill "$beacon_pid" 2>/dev/null || true
      wait "$beacon_pid" 2>/dev/null || true
      DISPLAY=":$host_display" "$bin/pace-beacon" --display ":$host_display" --hz $((fps * 4)) &
      beacon_pid=$!
      pids+=("$beacon_pid")
    fi
    sleep "$((seconds - ${switch%%:*}))"
  elif [ -n "$step" ]; then
    sleep "${step%%:*}"
    t_step="$(now_ms)"
    for kv in ${step#*:}; do echo "$kv" >>"$lab/run/relay.control"; done
    sleep "$((seconds - ${step%%:*}))"
  elif [ -n "$outage" ]; then
    sleep 8
    t_cut="$(now_ms)"; echo outage=1 >>"$lab/run/relay.control"
    sleep "$outage"
    t_back="$(now_ms)"; echo outage=0 >>"$lab/run/relay.control"
    sleep "$((seconds - 8 - outage))"
  else
    sleep "$seconds"
  fi
  local t_end host_cpu1 client_cpu1 load_end
  t_end="$(now_ms)"
  host_cpu1="$(cpu_s "$hpid")"; client_cpu1="$(cpu_s "$cpid")"
  snapshot "$d/cpu-end.txt" "$hpid"
  # The GPU memory each process holds (the host's encoders, the game's).
  nvidia-smi pmon -s m -c 1 >"$d/vram.txt" 2>&1 || true
  load_end="$(cut -d' ' -f1 /proc/loadavg)"
  # What the client's display showed, for checking by eye: after the
  # measured window, since reading the whole screen holds it up for a
  # moment (a gap of up to a quarter second was seen).
  import -display ":$client_display" -window root -resize 50% "$d/client.png" 2>/dev/null || true
  wait "$gpu_pid" "$dmon_pid" 2>/dev/null || true
  if [ -n "$scope_pid" ]; then
    kill "$scope_pid" 2>/dev/null || true
    wait "$scope_pid" 2>/dev/null || true
  fi

  [ -n "$client_pid" ] && stop "$client_pid"
  [ -n "$host_pid" ] && stop "$host_pid"
  kill "$beacon_pid" $scene_pid 2>/dev/null || true
  wait "$beacon_pid" $scene_pid 2>/dev/null || true
  stop_game
  cp "$lab/run/relay.log" "$d/relay.log"

  cat >"$d/run.json" <<EOF
{"product": "$prod", "run": $n, "scene": "$scene", "size": "$size", "fps": $fps,
 "link": "$link", "outage_s": ${outage:-0}, "decode": "$decode", "codec": "$codec",
 "bitrate_kbps": $bitrate, "rival_bitrate_kbps": ${rival_bitrate:-$bitrate}, "vsync": $vsync, "moonlight_env": "${moon_env[*]}", "client_display": "$client_display_kind", "t_client_ms": $t_client, "t_window_ms": $t_window,
 "t_end_ms": $t_end, "t_cut_ms": ${t_cut:-null}, "t_back_ms": ${t_back:-null},
 "t_step_ms": ${t_step:-null}, "step": "${step#*:}",
 "t_switch_ms": ${t_switch:-null}, "switch": "${switch#*:}",
 "load_start": $load_start, "load_end": $load_end,
 "host_pid": $hpid, "client_pid": $cpid, "game_pid": ${game_pid:-0},
 "host_display": "$host_display_kind", "host_capture": "$host_capture", "game_quality": "$game_quality", "game_fps": $game_fps,
 "pin_host": "$pin_host", "pin_client": "$pin_client", "variant_env": "$variant_env", "pace_bin": "$pace_bin",
 "host_cpu_s": $(awk "BEGIN{print $host_cpu1 - $host_cpu0}"), "client_cpu_s": $(awk "BEGIN{print $client_cpu1 - $client_cpu0}")}
EOF
  if [ "$quality" = 1 ]; then
    python3 -I "$root/scripts/versus.py" quality "$d" "$bin/pace-scene" "$versus/assets/$size" "$scene" || true
  fi
  python3 -I "$root/scripts/versus.py" run "$d" >"$d/result.json"
}

# With the game, each round starts with the next product in turn, so no
# product always runs first after the one before it, or last.
for n in $(seq "$runs"); do
  order=("${products[@]}")
  if [ "$scene" = game ]; then
    k=$(((n - 1) % ${#products[@]}))
    order=("${products[@]:k}" "${products[@]:0:k}")
  fi
  for prod in "${order[@]}"; do
    one_run "$prod" "$n"
  done
done
python3 -I "$root/scripts/versus.py" table "$out"
