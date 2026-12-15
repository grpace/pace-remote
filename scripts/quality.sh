#!/usr/bin/env bash
# Measures picture quality: how close the viewer's screen comes to the
# host's, on the text-heavy test screen (scripts/text-screen.py). Prints a
# JSON report of PSNR and SSIM for luma and for each chroma plane.
#
#   scripts/quality.sh [--codec auto|h264|hevc] [--chroma 420|444]
#                      [--bitrate KBPS] [--encoder auto|nvenc|vaapi|software]
#                      [--decoder auto|software|vulkan|cuda|vaapi] [--pages N]
#                      [--settle SECONDS] [--at SECONDS,...] [--relay SETTINGS]
#                      [--keep DIR] [--out FILE]
#
# Two throwaway X servers: the host's screen shows the test screen, and the
# viewer opens a real window, at 1:1 scale, on the second. For each page
# the test screen flips to it, waits --settle seconds (default 1.5, well
# past the frames the host sends to sharpen a still picture), and both
# screens are captured. The numbers compare the two captures in BT.709
# limited-range YUV 4:4:4, the color space the stream uses, so chroma
# error is measured at full resolution. --keep saves the captures.
#
# --at       capture the viewer at each of these times after a flip instead
#            of once after --settle, to see how soon a new page is sharp
#            ("0.2,0.5,1,2"): the report then has a mean for each time.
#            Each capture takes a little while, so the times are when it
#            began.
# --relay    put pace-relay between the viewer and the host, as
#            scripts/measure.sh does ("rate=2000 delay=20").
#
# The host display is :$PACE_MEASURE_DISPLAY (default 57) and the viewer's
# the next one up; the port is $PACE_MEASURE_PORT (default 47657), and the
# relay's the one after. PACE_MEASURE_NO_BUILD=1 and PACE_MEASURE_BIN work
# as for scripts/measure.sh. Needs
# what scripts/measure.sh needs, plus ImageMagick's `import`, Python 3
# with Tk and Pillow, and ffmpeg.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

# Nothing here may fall back to this user's own Pace Remote folders, tailnet
# address or desktop (docs/development.md, "The Guard for Real Data").
export PACE_STANDIN_ONLY=1

codec=auto chroma=420 bitrate=20000 encoder=auto decoder=auto pages=4 settle=1.5 at="" relay="" keep="" out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --codec) codec="$2"; shift 2 ;;
    --chroma) chroma="$2"; shift 2 ;;
    --bitrate) bitrate="$2"; shift 2 ;;
    --encoder) encoder="$2"; shift 2 ;;
    --decoder) decoder="$2"; shift 2 ;;
    --pages) pages="$2"; shift 2 ;;
    --settle) settle="$2"; shift 2 ;;
    --at) at="$2"; shift 2 ;;
    --relay) relay="$2"; shift 2 ;;
    --keep) keep="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

bin="${PACE_MEASURE_BIN:-$root/target/release}"
number="${PACE_MEASURE_DISPLAY:-57}"
source=":$number"
view=":$((number + 1))"
port="${PACE_MEASURE_PORT:-47657}"
work="$(mktemp -d)"
pids=()

cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

[ -n "${PACE_MEASURE_NO_BUILD:-}${PACE_MEASURE_BIN:-}" ] || (cd "$root" && cargo build --release --quiet)

for d in "$source" "$view"; do
  Xvnc "$d" -geometry 1920x1080 -depth 24 -SecurityTypes None \
    -localhost -interface 127.0.0.1 -rfbport "$((5900 + ${d#:}))" \
    >"$work/xvnc${d#:}.log" 2>&1 &
  pids+=($!)
done
for d in "$source" "$view"; do
  for _ in $(seq 50); do
    DISPLAY="$d" xdpyinfo >/dev/null 2>&1 && break
    sleep 0.1
  done
done

python3 "$root/scripts/text-screen.py" --display "$source" &
screen_pid=$!
pids+=("$screen_pid")
sleep 2

# One machine, one fleet of its own: the host's key is made first so the
# fleet lists it, then the fleet. The run has its own fleet folder: without
# it both programs would read this machine's real fleet, if it has one.
"$bin/pace-host" --data-dir "$work/host" --fleet-dir "$work/fleet" audit >/dev/null
"$bin/pace" --data-dir "$work" create --name quality >/dev/null
"$bin/pace-host" --data-dir "$work/host" --fleet-dir "$work/fleet" run --display "$source" \
  --listen "127.0.0.1:$port" --bitrate "$bitrate" --encoder "$encoder" \
  --codec "$codec" --chroma "$chroma" --no-audio 2>"$work/host.log" &
pids+=($!)
sleep 1

connect_to="127.0.0.1:$port"
if [ -n "$relay" ]; then
  relay_args=()
  for kv in $relay; do relay_args+=(--set "$kv"); done
  "$bin/pace-relay" --listen "127.0.0.1:$((port + 1))" --to "127.0.0.1:$port" \
    "${relay_args[@]}" 2>"$work/relay.log" &
  pids+=($!)
  connect_to="127.0.0.1:$((port + 1))"
fi

env -u WAYLAND_DISPLAY DISPLAY="$view" SDL_VIDEODRIVER=x11 RUST_LOG=info \
  "$bin/pace-viewer" --data-dir "$work/viewer" --fleet-dir "$work/fleet" connect "$connect_to" \
  --window 1920x1080 --decoder "$decoder" --no-audio 2>"$work/viewer.log" &
viewer_pid=$!
pids+=("$viewer_pid")
sleep 3
if ! kill -0 "$viewer_pid" 2>/dev/null; then
  cat "$work/viewer.log" "$work/host.log" >&2
  exit 1
fi

metrics() {
  # PSNR and SSIM of $1 (viewer) against $2 (host), per plane.
  local yuv="scale=out_color_matrix=bt709:out_range=tv,format=yuv444p"
  ffmpeg -hide_banner -nostats -i "$1" -i "$2" -lavfi \
    "[0:v]$yuv,split[a1][a2];[1:v]$yuv,split[b1][b2];[a1][b1]psnr;[a2][b2]ssim" \
    -f null - 2>&1 | grep -E 'PSNR y:|SSIM Y:'
}

results=()
if [ -z "$at" ]; then
  for i in $(seq 0 $((pages - 1))); do
    # The screen starts on page 0; each later page is one flip further.
    if [ "$i" -gt 0 ]; then kill -USR1 "$screen_pid"; fi
    sleep "$settle"
    DISPLAY="$view" import -window root "$work/view$i.png"
    DISPLAY="$source" import -window root "$work/host$i.png"
    results+=("$(metrics "$work/view$i.png" "$work/host$i.png" | tr '\n' ' ')")
  done
else
  # Page 0 is the session's first picture; the pages measured are flips
  # from a page that had time to settle.
  IFS=, read -ra times <<<"$at"
  sleep "$settle"
  for i in $(seq 1 "$pages"); do
    kill -USR1 "$screen_pid"
    flipped=$(date +%s.%N)
    for t in "${times[@]}"; do
      wait_for=$(echo "$flipped + $t - $(date +%s.%N)" | bc)
      if [ "$(echo "$wait_for > 0" | bc)" = 1 ]; then sleep "$wait_for"; fi
      DISPLAY="$view" import -window root "$work/view$i-$t.png"
    done
    DISPLAY="$source" import -window root "$work/host$i.png"
    for t in "${times[@]}"; do
      results+=("at=$t $(metrics "$work/view$i-$t.png" "$work/host$i.png" | tr '\n' ' ')")
    done
    sleep "$settle"
  done
fi
if [ -n "$keep" ]; then
  mkdir -p "$keep"
  cp "$work"/view*.png "$work"/host*.png "$keep"/
fi

streaming="$(sed 's/\x1b\[[0-9;]*m//g' "$work/host.log" | grep -m1 'streaming ' || true)"
codec_used="$(printf '%s' "$streaming" | sed -n 's/.*, codec \(.*\), encoder .*/\1/p')"
decoder_used="$(sed 's/\x1b\[[0-9;]*m//g' "$work/viewer.log" |
  sed -n 's/.*decoding with \([A-Za-z0-9]*\):.*/\1/p' | head -1)"
load="$(cut -d' ' -f1 /proc/loadavg)"

report="$(python3 - "$codec" "$chroma" "$bitrate" "$codec_used" "$decoder_used" "$load" "${results[@]}" <<'EOF'
import json, re, sys
codec, chroma, bitrate, used, decoder, load, *pages = sys.argv[1:]
rows = []
for text in pages:
    psnr = dict(re.findall(r"\b([yuv]):([\d.]+|inf)", text))
    ssim = dict(re.findall(r"\b([YUV]):([\d.]+)", text))
    row = {
        "psnr_y": float(psnr["y"]), "psnr_u": float(psnr["u"]), "psnr_v": float(psnr["v"]),
        "ssim_y": float(ssim["Y"]), "ssim_u": float(ssim["U"]), "ssim_v": float(ssim["V"]),
    }
    at = re.match(r"at=([\d.]+) ", text)
    if at:
        row["at_s"] = float(at.group(1))
    rows.append(row)
def mean(rs):
    return {k: round(sum(r[k] for r in rs) / len(rs), 4) for k in rs[0] if k != "at_s"}
out = {
    "codec": codec, "chroma": chroma, "bitrate_kbps": int(bitrate), "codec_used": used,
    "decoder_used": decoder, "load_average_at_end": float(load), "pages": rows,
}
times = sorted({r["at_s"] for r in rows if "at_s" in r})
if times:
    out["mean_at"] = {str(t): mean([r for r in rows if r.get("at_s") == t]) for t in times}
else:
    out["mean"] = mean(rows)
print(json.dumps(out, indent=2))
EOF
)"
if [ -n "$out" ]; then
  printf '%s\n' "$report" >"$out"
fi
printf '%s\n' "$report"
