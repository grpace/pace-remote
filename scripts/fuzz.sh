#!/usr/bin/env bash
# Builds and runs the fuzz targets in fuzz/ (docs/fuzzing.md).
#
#   scripts/fuzz.sh build                 build every target
#   scripts/fuzz.sh check                 type-check every target, without
#                                         building it (what scripts/ci.sh runs)
#   scripts/fuzz.sh list                  name every target
#   scripts/fuzz.sh run TARGET [SECONDS] [libFuzzer options...]
#                                         fuzz one target (60 s by default),
#                                         starting from its seeds and the
#                                         corpus kept from earlier runs
#   scripts/fuzz.sh seeds [CAPTURED_DIR]  write fuzz/seeds again
#   scripts/fuzz.sh missing               why the targets cannot be built
#                                         here; nothing when they can
#
# Needs a nightly Rust toolchain (rustup toolchain install nightly) and
# cargo-fuzz (cargo install cargo-fuzz). PACE_FUZZ_TOOLCHAIN names the
# toolchain; otherwise the newest nightly installed is used.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

export PATH="$HOME/.cargo/bin:$PATH"
cd "$root/fuzz"

# Why the targets cannot be built here, or nothing when they can.
missing() {
  if ! command -v rustup >/dev/null 2>&1; then
    echo "rustup is not installed, so no nightly toolchain can be named"
  elif [ -z "$(toolchain)" ]; then
    echo "no nightly Rust toolchain is installed (rustup toolchain install nightly)"
  elif ! rustup toolchain list 2>/dev/null | grep -q "^$(toolchain)"; then
    echo "the toolchain PACE_FUZZ_TOOLCHAIN names, $(toolchain), is not installed"
  elif ! cargo fuzz --version >/dev/null 2>&1; then
    echo "cargo-fuzz is not installed (cargo install cargo-fuzz --locked)"
  fi
}

toolchain() {
  if [ -n "${PACE_FUZZ_TOOLCHAIN:-}" ]; then
    echo "$PACE_FUZZ_TOOLCHAIN"
    return
  fi
  rustup toolchain list 2>/dev/null | awk '/^nightly/ {print $1}' | sort | tail -1
}

need_tools() {
  local why
  why="$(missing)"
  if [ -n "$why" ]; then
    echo "can't build the fuzz targets: $why" >&2
    exit 1
  fi
}

case "${1:-}" in
  build)
    need_tools
    cargo "+$(toolchain)" fuzz build -O
    ;;
  check)
    need_tools
    cargo "+$(toolchain)" fuzz check
    ;;
  missing)
    missing
    ;;
  list)
    need_tools
    cargo "+$(toolchain)" fuzz list
    ;;
  run)
    need_tools
    target="${2:?name a target: scripts/fuzz.sh list}"
    seconds="${3:-60}"
    shift $(($# < 3 ? $# : 3))
    mkdir -p "corpus/$target" "seeds/$target" target/scratch
    # Targets that write (the fleet folder, the witness store) do it here.
    export PACE_FUZZ_SCRATCH="$root/fuzz/target/scratch"
    export PACE_STANDIN_ONLY=1 PACE_NO_AUDIO=1
    dict=()
    [ ! -f "dicts/$target.dict" ] || dict=("-dict=dicts/$target.dict")
    cargo "+$(toolchain)" fuzz run -O "$target" "corpus/$target" "seeds/$target" -- \
      -max_total_time="$seconds" -rss_limit_mb=2048 -timeout="${PACE_FUZZ_TIMEOUT:-60}" -print_final_stats=1 \
      "${dict[@]}" "$@"
    ;;
  seeds)
    shift
    cargo run --release --example seeds -- "$@"
    ;;
  *)
    usage
    [ "${1:-}" = -h ] || [ "${1:-}" = --help ] || exit 2
    ;;
esac
