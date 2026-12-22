#!/usr/bin/env bash
# Measures the stream end to end on one machine: a throwaway X display, the
# host capturing it, and the viewer over loopback. Prints the viewer's
# latency report as JSON.
#
#   scripts/measure.sh [--fps 60] [--seconds 15] [--beacon-hz 240] [--motion]
#                      [--text] [--bitrate KBPS]
#                      [--loss PERCENT] [--burst LENGTH] [--fec PERCENT]
#                      [--decoder auto|software|vulkan|cuda|vaapi]
#                      [--encoder auto|nvenc|vaapi|software] [--codec auto|h264|hevc|av1]
#                      [--chroma auto|420|444] [--out FILE]
#                      [--relay SETTINGS] [--relay-steps STEPS]
#                      [--send-file PATH] [--trace-dir DIR] [--click-every MS]
#                      [--motion-at SECONDS] [--motion-size WxH]
#                      [--host-restart SECONDS:DOWN[:SIGNAL]]
#                      [--viewer-stop SECONDS:LENGTH]
#                      [--viewers N] [--watcher-relay SETTINGS]
#                      [--full-resolution] [--redial-at SECONDS,...]
#                      [--picture PRESET] [--vsync]
#
# --beacon-hz  how often the screen changes. 240 keeps it changing all the
#              time; 2 leaves it idle between changes, which shows how soon
#              a single change is captured.
# --motion     also play a full-screen 60 fps test pattern, so the encoder
#              and decoder work on real motion at the full bitrate.
# --motion-at  start that pattern this many seconds after the viewer, so
#              the session begins on a still screen and then turns busy
#              (how a desktop left idle meets its first scroll).
# --motion-size  the pattern's size (default 1920x1080, the whole screen).
#              A small one, such as 480x270, is a light stream: one small
#              window moving on an otherwise still desktop.
# --text       also show the text-heavy test screen (scripts/text-screen.py:
#              an editor and a terminal of small colored text), turning to
#              a new page every second.
# --bitrate    the host's highest bitrate, in kbps (default 20000), or auto
#              for what the picture and the preset ask, as a host is by default.
#
# --loss       drop this percentage of video packets at the viewer, to see
#              recovery from loss. Resend requests are dropped at the same
#              rate on their way out.
# --burst      with --loss: lose packets in runs of this average length
#              instead of one at a time.
# --fec        parity the host adds to each frame, in percent (default 15).
# --encoder    the host's video encoder; the report says which one ran.
# --codec      the codec the host streams; auto takes the best both ends
#              have. The report says which was asked for and which ran.
# --chroma     the chroma sampling the host prefers: auto takes 4:4:4 when the
#              link has bits to spare; 444 is used when both ends can (HEVC
#              only).
#
# --relay      put pace-relay between the viewer and the host, imitating a
#              slow or lossy network: space-separated key=value settings
#              ("rate=2000 delay=20 loss=2"; see pace-relay --help). The
#              relay listens on the port after the host's. Its keys: rate
#              (kbit/s), delay and jitter (ms), spikes (stalls a second, as
#              Wi-Fi has them: nothing delivered for spike_min to spike_max
#              ms, 30 to 80 by default, then all of it at once), loss
#              (percent), burst, queue (ms), outage; prefix down. or up. for
#              one direction. A home Wi-Fi path, roughly:
#              "delay=4 jitter=6 spikes=3".
# --relay-steps  change the relay's settings during the run:
#              "SECONDS:key=value,key=value;SECONDS:..." counted from the
#              viewer's start, e.g. "10:rate=1000;25:rate=20000" or
#              "10:outage=1;20:outage=0".
# --send-file  have the viewer send this file to the host once connected,
#              as if it had been dropped on its window.
# --click-every  how often the viewer clicks the beacon, in ms (333). Make
#              it longer than the round trip, or a click may be matched
#              with the answer to the one before.
# --host-restart  stop the host this many seconds after the viewer starts
#              (SIGTERM, as a service manager stops it for an update or a
#              reboot; KILL for a crash) and start it again DOWN seconds
#              later, e.g. "10:3" or "10:3:KILL".
# --viewer-stop  stop the viewer process (SIGSTOP) at SECONDS and continue
#              it LENGTH seconds later, e.g. "10:30". Its threads and timers
#              stop, but both its clocks run on, so it imitates the network
#              going away for a sleeping computer, not the sleep itself: a
#              real sleep stops the monotonic clock, which is what tells a
#              program that it slept.
# --viewers    how many devices have the screen open at once (1). The
#              first is the one measured, as always; each of the others
#              is another device of the same fleet that joins a second
#              later and only watches. The report gains "watchers": what
#              each of them measured.
# --watcher-relay  put pace-relay in front of the watchers only (settings
#              as --relay), so one device is on a slow link and the
#              measured one is not: what the slow one costs the other.
#              --relay-steps then change that link during the run.
# --full-resolution  have every viewer ask for the screen's own size.
#              Without it the stream is 1024x576: the viewers present
#              offscreen, where SDL's display is 1024x768, and the host
#              fits the picture to that. With it the 1920x1080 screen is
#              encoded and decoded whole, as on a desk.
# --redial-at  have the measured viewer connect again at each of these
#              times, as a lost connection would: its connection
#              closed and a new one opened at once, to the same host. The
#              report's "connects" says where each connection's time to its
#              first frame went, and "first_pictures" each one's first
#              pictures, stage by stage.
# --picture    have the measured viewer choose this picture preset
#              (balanced, work, games, save-data), as from its Session Bar. Games asks for the
#              present after a loss where Work asks for every frame.
# --vsync      have the measured viewer wait for the display's refresh, as
#              its --vsync does; with a preset that favors motion its
#              pictures are then paced to the refresh (PACE_SMOOTH_PRESENT=0
#              turns that off, to compare). The report's
#              present_interval_ms is the time between pictures shown.
# --trace-dir  keep the logs and traces here: the host's rate controller
#              each tick (rate.trace), each frame the host's encoder made
#              (frames.trace: its size, quantizer and how long the capture
#              waited for room before it), the viewer's frame rate and delay
#              each second (view.trace), the relay's each second
#              (relay.log), and both programs' logs.
#
# PACE_MEASURE_DISPLAY and PACE_MEASURE_PORT pick the throwaway display
# and the host's port; PACE_MEASURE_NO_BUILD=1 skips the build and runs
# the programs already in target/release, and PACE_MEASURE_BIN names
# another folder of them (a build saved from before a change, to run in
# turn with the new one).
# PACE_MEASURE_WINDOW (WIDTHxHEIGHT, 1920x1080 by default) sizes the
# measured viewer's window, so a picture shown at another size than the
# stream's is measured too (with PACE_SCALER=linear or sharp).
#
# The viewer presents through SDL's offscreen driver, which draws with the
# GPU but opens no window, so this never touches a real desktop session.
# What it cannot include is the monitor: add up to one refresh interval.
#
# Sound stays off the machine's real devices: the viewer plays into SDL's
# dummy audio driver, and the host sends no sound unless
# PACE_MEASURE_AUDIO_SOURCE names a source for it to capture (a test
# sink's monitor, never the real output's; `default` captures the default
# output as a real host does, and is refused unless the sound server is a
# private one). PACE_MEASURE_AUDIO_SINK has the measured viewer play
# through PulseAudio instead of the dummy driver; SDL plays to the server's
# default sink whatever the sink is named, so make that sink the default
# and, with `default`, point the host's capture at the signal's sink with
# PIPEWIRE_NODE. The sound's delay can then be read from the two sinks'
# monitors (scripts/sound-delay.py), and its clicks, dropouts and
# bandwidth from the viewer's sink (scripts/sound-quality.py); both only
# on a private sound server.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

fps=60 seconds=15 hz=240 motion=0 motion_size=1920x1080 text=0 bitrate=20000 loss=0 burst=1 fec=15 decoder=auto encoder=auto codec=auto chroma=auto out=""
relay="" relay_steps="" send_file="" trace_dir="" click_every=333 motion_at=""
host_restart="" viewer_stop="" viewers=1 watcher_relay="" full=() redial=() picture=() vsync=()
while [ $# -gt 0 ]; do
  case "$1" in
    --fps) fps="$2"; shift 2 ;;
    --seconds) seconds="$2"; shift 2 ;;
    --beacon-hz) hz="$2"; shift 2 ;;
    --motion) motion=1; shift ;;
    --text) text=1; shift ;;
    --bitrate) bitrate="$2"; shift 2 ;;
    --loss) loss="$2"; shift 2 ;;
    --burst) burst="$2"; shift 2 ;;
    --fec) fec="$2"; shift 2 ;;
    --decoder) decoder="$2"; shift 2 ;;
    --encoder) encoder="$2"; shift 2 ;;
    --codec) codec="$2"; shift 2 ;;
    --chroma) chroma="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --relay) relay="$2"; shift 2 ;;
    --relay-steps) relay_steps="$2"; shift 2 ;;
    --send-file) send_file="$2"; shift 2 ;;
    --trace-dir) trace_dir="$2"; shift 2 ;;
    --click-every) click_every="$2"; shift 2 ;;
    --motion-at) motion_at="$2"; shift 2 ;;
    --motion-size) motion_size="$2"; shift 2 ;;
    --host-restart) host_restart="$2"; shift 2 ;;
    --viewer-stop) viewer_stop="$2"; shift 2 ;;
    --viewers) viewers="$2"; shift 2 ;;
    --watcher-relay) watcher_relay="$2"; shift 2 ;;
    --full-resolution) full=(--full-resolution); shift ;;
    --vsync) vsync=(--vsync); shift ;;
    --redial-at) redial=(--simulate-redial-at "$2"); shift 2 ;;
    --picture) picture=(--picture "$2"); shift 2 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

# Nothing here may fall back to this user's own Pace Remote folders, tailnet
# address or desktop (docs/development.md, "The Guard for Real Data").
export PACE_STANDIN_ONLY=1

bin="${PACE_MEASURE_BIN:-$root/target/release}"
display=":${PACE_MEASURE_DISPLAY:-57}"
window="${PACE_MEASURE_WINDOW:-1920x1080}"
port="${PACE_MEASURE_PORT:-47657}"
work="$(mktemp -d)"
pids=()

cleanup() {
  # Last started first: a player whose X server went away first can hang.
  # A stopped viewer (--viewer-stop) is continued first, or it would not end.
  for ((i = ${#pids[@]} - 1; i >= 0; i--)); do
    kill -CONT "${pids[$i]}" 2>/dev/null || true
    kill "${pids[$i]}" 2>/dev/null || true
  done
  wait 2>/dev/null || true
  if [ -n "$trace_dir" ]; then
    mkdir -p "$trace_dir"
    cp "$work"/*.log "$work"/*.trace "$trace_dir"/ 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

[ -n "${PACE_MEASURE_NO_BUILD:-}${PACE_MEASURE_BIN:-}" ] || (cd "$root" && cargo build --release --quiet)

# A virtual X server nobody else uses, reachable only from this machine.
Xvnc "$display" -geometry 1920x1080 -depth 24 -SecurityTypes None \
  -localhost -interface 127.0.0.1 -rfbport "$((5900 + ${display#:}))" \
  >"$work/xvnc.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do
  DISPLAY="$display" xdpyinfo >/dev/null 2>&1 && break
  sleep 0.1
done

if [ "$motion" = 1 ]; then
  DISPLAY="$display" SDL_VIDEODRIVER=x11 ffplay -loglevel quiet -noborder -left 0 -top 0 \
    -f lavfi "testsrc2=size=$motion_size:rate=60" >/dev/null 2>&1 &
  pids+=($!)
  sleep 1
fi

if [ "$text" = 1 ]; then
  python3 "$root/scripts/text-screen.py" --display "$display" --every 1 &
  pids+=($!)
  sleep 2
fi

DISPLAY="$display" "$bin/pace-beacon" --hz "$hz" &
pids+=($!)

# One machine, one fleet of its own: the host's key is made first so the
# fleet lists it, then the fleet. The run has its own fleet folder: without
# it both programs would read this machine's real fleet, if it has one.
"$bin/pace-host" --data-dir "$work/host" --fleet-dir "$work/fleet" audit >/dev/null
"$bin/pace" --data-dir "$work" create --name measure >/dev/null
audio=(--no-audio)
if [ "${PACE_MEASURE_AUDIO_SOURCE:-}" = default ]; then
  # The default output, as a host captures it on a real computer: only
  # where that is a private sound server's, never this desktop's.
  case "${PIPEWIRE_RUNTIME_DIR:-}:${PULSE_SERVER:-}" in
    :* | *: | "/run/user/$(id -u)"*)
      echo "PACE_MEASURE_AUDIO_SOURCE=default needs a private sound server" \
        "(PIPEWIRE_RUNTIME_DIR and PULSE_SERVER set to its own)" >&2
      exit 2 ;;
  esac
  audio=()
elif [ -n "${PACE_MEASURE_AUDIO_SOURCE:-}" ]; then
  audio=(--audio-source "$PACE_MEASURE_AUDIO_SOURCE")
fi
# Files sent with --send-file land in the work directory, never the
# user's own Downloads.
mkdir -p "$work/downloads"
host_bitrate=(--bitrate "$bitrate")
[ "$bitrate" != auto ] || host_bitrate=()
start_host() {
  XDG_DOWNLOAD_DIR="$work/downloads" PACE_RATE_TRACE="$work/rate.trace" PACE_FRAME_TRACE="$work/frames.trace" "$bin/pace-host" --data-dir "$work/host" --fleet-dir "$work/fleet" run --display "$display" \
    --listen "127.0.0.1:$port" --fps "$fps" "${host_bitrate[@]}" --encoder "$encoder" --codec "$codec" --chroma "$chroma" --fec "$fec" \
    "${audio[@]}" 2>>"$work/host.log" &
  host_pid=$!
  pids+=("$host_pid")
}
start_host
sleep 1

# The viewer connects straight to the host, or through the relay.
connect_to="127.0.0.1:$port"
if [ -n "$relay" ]; then
  relay_port=$((port + 1))
  relay_args=()
  for kv in $relay; do relay_args+=(--set "$kv"); done
  : >"$work/relay.control"
  "$bin/pace-relay" --listen "127.0.0.1:$relay_port" --to "127.0.0.1:$port" \
    --control "$work/relay.control" --stamp "${relay_args[@]}" 2>"$work/relay.log" &
  pids+=($!)
  connect_to="127.0.0.1:$relay_port"
  if [ -n "$relay_steps" ]; then
    (
      start=$(date +%s.%N)
      IFS=';' read -ra steps <<<"$relay_steps"
      for step in "${steps[@]}"; do
        at="${step%%:*}"
        wait_for=$(echo "$start + $at - $(date +%s.%N)" | bc)
        if [ "$(echo "$wait_for > 0" | bc)" = 1 ]; then sleep "$wait_for"; fi
        echo "${step#*:}" | tr ',' '\n' >>"$work/relay.control"
      done
    ) &
    pids+=($!)
  fi
fi
files=()
if [ -n "$send_file" ]; then files=(--send-files "$send_file"); fi

if [ -n "$motion_at" ]; then
  # `exec` so the PID kept is the player's own, which cleanup stops.
  (
    sleep "$motion_at"
    DISPLAY="$display" SDL_VIDEODRIVER=x11 exec ffplay -loglevel quiet -noborder -left 0 -top 0 \
      -f lavfi "testsrc2=size=$motion_size:rate=60" >/dev/null 2>&1
  ) &
  pids+=($!)
fi

# The other devices that have the screen open meanwhile (--viewers): each
# joins the fleet as a person's second device does, with a code the first
# types, and then only watches. With --watcher-relay they are on a slow
# link and the measured viewer is not.
watch_at="127.0.0.1:$port"
if [ -n "$watcher_relay" ]; then
  [ -z "$relay" ] || { echo "--relay and --watcher-relay both want the port after the host's" >&2; exit 2; }
  relay_args=()
  for kv in $watcher_relay; do relay_args+=(--set "$kv"); done
  : >"$work/relay.control"
  "$bin/pace-relay" --listen "127.0.0.1:$((port + 1))" --to "127.0.0.1:$port" \
    --control "$work/relay.control" --stamp "${relay_args[@]}" 2>"$work/relay.log" &
  pids+=($!)
  watch_at="127.0.0.1:$((port + 1))"
  # --relay-steps change the watchers' link here, as they do --relay's.
  if [ -n "$relay_steps" ]; then
    (
      start=$(date +%s.%N)
      IFS=';' read -ra steps <<<"$relay_steps"
      for step in "${steps[@]}"; do
        at="${step%%:*}"
        wait_for=$(echo "$start + $at - $(date +%s.%N)" | bc)
        if [ "$(echo "$wait_for > 0" | bc)" = 1 ]; then sleep "$wait_for"; fi
        echo "${step#*:}" | tr ',' '\n' >>"$work/relay.control"
      done
    ) &
    pids+=($!)
  fi
fi
for ((w = 1; w < viewers; w++)); do
  "$bin/pace" --data-dir "$work/watcher$w" join --name "watcher$w" \
    --listen "127.0.0.1:$((port + 1 + w))" >"$work/join$w.log" 2>&1 &
  join_pid=$!
  pids+=("$join_pid")
  for _ in $(seq 50); do
    grep -qE '^ +[0-9A-Z]{4,5}(-[0-9A-Z]{4,5})+$' "$work/join$w.log" 2>/dev/null && break
    sleep 0.1
  done
  code="$(grep -oE '^ +[0-9A-Z]{4,5}(-[0-9A-Z]{4,5})+$' "$work/join$w.log" | head -1 | tr -d ' ')"
  [ -n "$code" ] || { cat "$work/join$w.log" >&2; echo "watcher $w showed no join code" >&2; exit 1; }
  echo "$code" | "$bin/pace" --data-dir "$work" add --name "watcher$w" >"$work/add$w.log" 2>&1 ||
    { cat "$work/add$w.log" >&2; exit 1; }
  wait "$join_pid" 2>/dev/null || true
done

load="$(cut -d' ' -f1 /proc/loadavg)"
watcher_pids=()
for ((w = 1; w < viewers; w++)); do
  (
    # The measured viewer opens the screen; the others join it.
    sleep 1
    exec env -u WAYLAND_DISPLAY -u DISPLAY SDL_VIDEODRIVER=offscreen SDL_AUDIO_DRIVER=dummy \
      RUST_LOG="${RUST_LOG:-warn}" \
      "$bin/pace-viewer" --data-dir "$work/watcher$w/viewer" --fleet-dir "$work/watcher$w/fleet" \
      connect "$watch_at" --fps "$fps" --duration "$((seconds > 3 ? seconds - 2 : 1))" \
      --window 1920x1080 "${full[@]}" --decoder "$decoder" --no-gamepads \
      --stats-json "$work/watcher$w.json" 2>"$work/watcher$w.log"
  ) &
  watcher_pids+=($!)
  pids+=($!)
done
# The measured viewer also says where each connection's time to its first
# frame went (pace_client's "first picture" line), for the report.
sound_out=(SDL_AUDIO_DRIVER=dummy)
if [ -n "${PACE_MEASURE_AUDIO_SINK:-}" ]; then
  sound_out=(SDL_AUDIO_DRIVER=pulseaudio "PULSE_SINK=$PACE_MEASURE_AUDIO_SINK")
fi
env -u WAYLAND_DISPLAY -u DISPLAY SDL_VIDEODRIVER=offscreen "${sound_out[@]}" \
  RUST_LOG="${RUST_LOG:-warn,pace_client::net=info}" PACE_VIEW_TRACE="$work/view.trace" \
  "$bin/pace-viewer" --data-dir "$work/viewer" --fleet-dir "$work/fleet" connect "$connect_to" "${files[@]}" \
  --fps "$fps" --beacon --click-every-ms "$click_every" --duration "$seconds" \
  --window "$window" "${full[@]}" "${redial[@]}" "${picture[@]}" "${vsync[@]}" \
  --simulate-loss "$loss" --simulate-burst "$burst" --decoder "$decoder" \
  --stats-json "$work/report.json" 2>"$work/viewer.log" &
viewer_pid=$!
pids+=("$viewer_pid")

# Events during the run, each with a Unix time in milliseconds, so a trace
# can be read against them (events.log in --trace-dir).
stamp() { echo "$(date +%s%3N) $*" >>"$work/events.log"; }
if [ -n "$host_restart" ]; then
  IFS=: read -r at down signal <<<"$host_restart"
  sleep "$at"
  kill -s "${signal:-TERM}" "$host_pid" 2>/dev/null || true
  stamp "host stopped (${signal:-TERM})"
  wait "$host_pid" 2>/dev/null || true
  sleep "$down"
  start_host
  stamp "host started"
fi
if [ -n "$viewer_stop" ]; then
  IFS=: read -r at length <<<"$viewer_stop"
  sleep "$at"
  kill -STOP "$viewer_pid"
  stamp "viewer stopped"
  sleep "$length"
  kill -CONT "$viewer_pid"
  stamp "viewer continued"
fi
wait "$viewer_pid" || {
  cat "$work/viewer.log" "$work/host.log" >&2
  exit 1
}
for pid in "${watcher_pids[@]}"; do wait "$pid" 2>/dev/null || true; done
# What each watcher measured, for the report.
watchers=""
for ((w = 1; w < viewers; w++)); do
  if [ -s "$work/watcher$w.json" ]; then
    one="$(python3 - "$work/watcher$w.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
keep = {k: r[k] for k in ("frames_presented", "fps", "video_kbps", "keyframe_requests", "frames_given_up")}
keep["end_to_end_ms"] = {k: r["end_to_end_ms"][k] for k in ("p50", "p90", "p99", "max")}
print(json.dumps(keep))
PY
)"
  else
    cat "$work/watcher$w.log" >&2 || true
    one='{"failed": true}'
  fi
  watchers="${watchers:+$watchers, }$one"
done

# The encoder and codec that actually ran: with `auto` they depend on the
# machine and the viewer.
streaming="$(sed 's/\x1b\[[0-9;]*m//g' "$work/host.log" | grep -m1 'streaming ' || true)"
used="$(printf '%s' "$streaming" | sed -n 's/.*, encoder \(.*\) viewer=.*/\1/p')"
codec_used="$(printf '%s' "$streaming" | sed -n 's/.*, codec \(.*\), encoder .*/\1/p')"

# Each connection's time to its first frame, from the viewer's log: the
# whole, and the handshake, the fleet exchange, hello to welcome and the
# first frame after it.
connects="$(sed 's/\x1b\[[0-9;]*m//g' "$work/viewer.log" | python3 -c '
import json, re, sys
out = []
for line in sys.stdin:
    m = re.search(r"first picture (\d+) ms after connecting: (.*)$", line)
    if not m:
        continue
    one = {"total_ms": int(m.group(1))}
    for step in m.group(2).split(", "):
        s = re.match(r"(.+) (\d+) ms$", step.strip())
        if s:
            one[s.group(1).replace(" ", "_") + "_ms"] = int(s.group(2))
    out.append(one)
print(json.dumps(out))
')"

# Machine load matters to these numbers, so it goes in the report.
report="$(sed "1s/{/{\n  \"connects\": ${connects//\//\\/},\n  \"viewers\": $viewers,\n  \"watcher_relay\": \"$watcher_relay\",\n  \"watchers\": [${watchers//\//\\/}],\n  \"load_average_at_start\": $load,\n  \"fps_cap\": $fps,\n  \"beacon_hz\": $hz,\n  \"motion\": $motion,\n  \"text\": $text,\n  \"bitrate_cap_kbps\": ${bitrate/#auto/null},\n  \"simulated_loss_percent\": $loss,\n  \"loss_burst\": $burst,\n  \"fec_percent\": $fec,\n  \"decoder\": \"$decoder\",\n  \"encoder\": \"$encoder\",\n  \"encoder_used\": \"$used\",\n  \"codec\": \"$codec\",\n  \"chroma\": \"$chroma\",\n  \"codec_used\": \"$codec_used\",/" "$work/report.json")"
if [ -n "$out" ]; then
  printf '%s\n' "$report" >"$out"
fi
printf '%s\n' "$report"
