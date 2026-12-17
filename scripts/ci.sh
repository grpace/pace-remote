#!/usr/bin/env bash
# Runs the project's checks locally, in order, and stops at the first
# failure: the CI. Run --quick before a commit and a pull request, and the
# full run before a merge.
#
#   scripts/ci.sh            every check below except the smoke stream
#   scripts/ci.sh --quick    checks 0 to 4 only: test keys, format, clippy,
#                            the tests, and the docs (the pre-push hook);
#                            the release programs' test switches are
#                            checked in the full run
#   scripts/ci.sh --smoke    every check, then a few seconds of the real
#                            stream through scripts/measure.sh
#
# The checks, in order:
#   0. no crate turns on the test-keys feature (pace-update), nor
#      pace-network's test-seams: the first would trust a key whose secret is
#      public, the second would let an environment variable choose where a
#      host sends wake packets
#   1. cargo fmt --check
#   2. cargo clippy, warnings denied
#   3. cargo test, release mode. The tests named docs_* compare
#      documents with the code (docs/protocol.md against the wire types,
#      docs/getting-started.md's settings sample). Then the release
#      programs are built and must not hold the name of a test switch
#      (PACE_WAKE_TEST), which they would only if they read it
#   4. the documentation: scripts/check-docs.py (code fences, links and
#      anchors, the protocol's test vector table, the old product name,
#      the brand kit's tokens and its parity table)
#   5. cargo deny: dependency licenses, crate sources, banned crates
#   6. cargo deny: security advisories (RustSec)
#   7. THIRD_PARTY_NOTICES.md matches Cargo.lock (scripts/notices.sh)
#   8. shellcheck on the scripts and packaging/, when shellcheck is
#      installed (its settings: .shellcheckrc), and appstreamcli on what
#      the Linux packages tell software centers, when it is installed
#   9. the Android app still builds for the emulator: the shared core,
#      its Kotlin bindings and the app's Kotlin against them, and Android
#      lint finds no error in it (scripts/build-android.sh lint), when an
#      Android NDK is installed. A change to a type the apps share (a new
#      ButtonRole) fails here, not on the next person to open the app, and
#      so does a call to an API newer than the app's minSdk with no
#      version check, a crash on older Android. The Swift app
#      builds only on a Mac (scripts/build-apple.sh sim).
#  10. the fuzz targets in fuzz/ still compile against the parsers
#      (scripts/fuzz.sh check), when a nightly toolchain and cargo-fuzz
#      are installed
#  11. the Rust half of a guest's web page lints clean for WebAssembly
#      (scripts/build-web.sh check), when the wasm32-unknown-unknown target
#      is installed
#  12. with --smoke: a short stream on a throwaway X display. Fails if no
#      frame was presented, or if keyframes were requested with no packet
#      loss configured. Uses PACE_MEASURE_DISPLAY and PACE_MEASURE_PORT
#      like scripts/measure.sh (display :57 and port 47657 by default).
#
# Needs cargo-deny and cargo-about (each check says how to install them).
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

# The smoke run starts real programs: never record or play through the
# sound devices of the machine the checks run on. And no test or program
# started here may fall back to this user's own Pace Remote folders
# (docs/development.md, "The Guard for Real Data").
export PACE_NO_AUDIO=1 PACE_STANDIN_ONLY=1

mode=full
case "${1:-}" in
  "") ;;
  --quick) mode=quick ;;
  --smoke) mode=smoke ;;
  -h | --help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac

cd "$root"
# rustup's tools may not be on PATH in a git hook or a fresh shell.
export PATH="$HOME/.cargo/bin:$PATH"

if [ -t 1 ]; then
  bold=$'\e[1m' red=$'\e[31m' green=$'\e[32m' dim=$'\e[2m' reset=$'\e[0m'
else
  bold="" red="" green="" dim="" reset=""
fi

names=() results=() times=()
started_all=$SECONDS

summary() {
  echo
  echo "${bold}Summary${reset}"
  local i
  for i in "${!names[@]}"; do
    printf '  %-7s %-34s %4ss\n' "${results[$i]}" "${names[$i]}" "${times[$i]}"
  done
  printf '  %-7s %-34s %4ss\n' "" "total" "$((SECONDS - started_all))"
}

# step NAME HINT COMMAND...: runs COMMAND, records its time, and on failure
# prints HINT and the summary, then exits.
step() {
  local name="$1" hint="$2"
  shift 2
  echo
  echo "${bold}==> $name${reset}"
  local started=$SECONDS status=0
  "$@" || status=$?
  names+=("$name")
  times+=("$((SECONDS - started))")
  if [ "$status" -ne 0 ]; then
    results+=("${red}FAILED${reset}")
    echo
    echo "${red}${bold}FAILED: $name${reset} (exit $status)"
    [ -n "$hint" ] && echo "$hint"
    summary
    exit 1
  fi
  results+=("${green}ok${reset}")
}

skipped() {
  names+=("$1")
  times+=(0)
  results+=("${dim}skipped${reset}")
  echo
  echo "${bold}==> $1${reset}"
  echo "skipped: $2"
}

need_cargo_tool() {
  if ! cargo "$1" --version >/dev/null 2>&1; then
    echo "cargo-$1 is not installed. Install it (no root needed) with:"
    echo "  cargo install cargo-$1 --locked${2:+ $2}"
    return 1
  fi
}

licenses() {
  need_cargo_tool deny && cargo deny --locked check licenses bans sources
}

advisories() {
  need_cargo_tool deny && cargo deny --locked check advisories
}

notices() {
  need_cargo_tool about "--features cli" && scripts/notices.sh --check
}

# The test-keys feature may be named only where it is defined: a crate
# that turned it on would put the test key into every release build.
no_test_keys() {
  local found
  found="$(grep -n 'test-keys' crates/*/Cargo.toml | grep -v '^crates/pace-update/Cargo.toml:' || true)"
  if [ -n "$found" ]; then
    echo "These turn on pace-update's test-keys feature, which must never reach a release:"
    echo "$found"
    return 1
  fi
  # pace-update's own defaults, and whatever they turn on, must not reach
  # it either: the grep above leaves the crate that defines it alone.
  found="$(cargo metadata --no-deps --format-version 1 --offline 2>/dev/null | python3 -c '
import json, sys
crate = next(p for p in json.load(sys.stdin)["packages"] if p["name"] == "pace-update")
features, todo, seen = crate["features"], ["default"], set()
while todo:
    name = todo.pop()
    if name in seen:
        continue
    seen.add(name)
    todo += [f for f in features.get(name, []) if f in features]
print("test-keys" if "test-keys" in seen else "")
')" || { echo "cannot read pace-update's features (cargo metadata)"; return 1; }
  if [ -n "$found" ]; then
    echo "pace-update's default features turn on test-keys, which must never reach a release"
    return 1
  fi
  found="$(grep -n 'test-seams' crates/*/Cargo.toml | grep -v '^crates/pace-network/Cargo.toml:' || true)"
  if [ -n "$found" ]; then
    echo "These turn on pace-network's test-seams feature, which must never reach a release:"
    echo "$found"
    return 1
  fi
}

# A release program that reads a test switch holds the variable's name;
# one built without the switch does not.
release_ignores_test_switches() {
  cargo build --release --quiet -p pace-host -p pace-cli -p pace-app --bins
  local program honored=0
  for program in pace-host pace pace-remote; do
    if grep -aq PACE_WAKE_TEST "target/release/$program"; then
      echo "target/release/$program reads PACE_WAKE_TEST: a release build must not."
      honored=1
    fi
  done
  return "$honored"
}

shell_scripts() {
  shellcheck scripts/*.sh scripts/picture-desktop/session.sh packaging/*.sh packaging/*/*.sh \
    packaging/linux/AppRun
}

# The metainfo as scripts/package.sh fills it in.
metainfo() {
  local dir status=0
  dir="$(mktemp -d)"
  sed -e 's/@VERSION@/0.0.0/' -e 's/@DATE@/2026-01-01/' packaging/linux/com.paceremote.app.metainfo.xml \
    > "$dir/com.paceremote.app.metainfo.xml"
  appstreamcli validate --no-net --pedantic "$dir/com.paceremote.app.metainfo.xml" || status=1
  rm -rf "$dir"
  return "$status"
}

smoke() {
  local report status=0
  report="$(mktemp)"
  scripts/measure.sh --seconds 5 --out "$report" >/dev/null &&
    check_smoke_report "$report" || status=1
  rm -f "$report"
  return "$status"
}

check_smoke_report() {
  python3 - "$1" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
e2e = r["end_to_end_ms"]
print(f"{r['frames_presented']} frames presented, {r['fps']:.1f} fps, "
      f"capture to presented p50 {e2e['p50']:.1f} ms, p99 {e2e['p99']:.1f} ms, "
      f"{r['keyframe_requests']} keyframe requests, decoder {r['decoder']}")
failed = []
if r["frames_presented"] == 0:
    failed.append("no frames were presented")
if r["simulated_loss_percent"] == 0 and r["keyframe_requests"] > 0:
    failed.append(f"{r['keyframe_requests']} keyframes were requested with no loss configured")
for reason in failed:
    print(f"smoke test: {reason}", file=sys.stderr)
sys.exit(1 if failed else 0)
PY
}

step "No test keys" "" no_test_keys
step "Format" "Run: cargo fmt" \
  cargo fmt --all --check
step "Clippy" "" \
  cargo clippy --all-targets --quiet -- -D warnings
step "Tests (release)" \
  "A test named docs_* compares a document with the code: its message names the document and what it lacks." \
  cargo test --release --quiet
step "Docs" \
  "Each line above names the file and what to fix. A change to docs alone can fail here; docs/development.md, Local CI, says why." \
  python3 scripts/check-docs.py

if [ "$mode" != quick ]; then
  step "Release ignores test switches" \
    "Gate the switch behind pace-network's test-seams feature (see docs/development.md)." \
    release_ignores_test_switches
  step "Dependency licenses and sources" \
    "The policy and its exceptions are in deny.toml." licenses
  step "Security advisories" \
    "Update the crate, or record why it is safe as an ignore entry with a reason in deny.toml." \
    advisories
  step "Third-party notices" "" notices
  if command -v shellcheck >/dev/null 2>&1; then
    step "Shellcheck" "" shell_scripts
  else
    skipped "Shellcheck" "shellcheck is not installed (sudo dnf install ShellCheck)"
  fi
  if command -v appstreamcli >/dev/null 2>&1; then
    step "Linux metainfo" "packaging/linux/com.paceremote.app.metainfo.xml: what appstreamcli says above." metainfo
  else
    skipped "Linux metainfo" "appstreamcli is not installed (sudo dnf install appstream)"
  fi
  if [ -d "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}/ndk" ]; then
    step "Android app" \
      "crates/pace-client must compile for Android (code for one system only belongs behind a cfg), and the Kotlin app against its bindings: a new case in a shared enum needs a branch in each app. A lint error is fixed, not suppressed: an API newer than minSdk gets a version check and a fallback (docs/phone-apps.md, Build and Run)." \
      scripts/build-android.sh lint
  else
    skipped "Android app" "no Android NDK is installed (docs/phone-apps.md, Build and Run)"
  fi
  fuzz_missing="$(scripts/fuzz.sh missing 2>&1 || true)"
  if [ -z "$fuzz_missing" ]; then
    step "Fuzz targets compile" \
      "A change to a parser's API breaks its fuzz target: fix the target in fuzz/fuzz_targets (docs/fuzzing.md)." \
      scripts/fuzz.sh check
  else
    skipped "Fuzz targets compile" "$fuzz_missing (docs/fuzzing.md)"
  fi
  if rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
    step "Web page for WebAssembly" \
      "crates/pace-web and what it uses of pace-protocol must build for the browser: code for one system only belongs behind a cfg (docs/web.md)." \
      scripts/build-web.sh check
  else
    skipped "Web page for WebAssembly" "the wasm32-unknown-unknown target is not installed (rustup target add wasm32-unknown-unknown)"
  fi
fi

if [ "$mode" = smoke ]; then
  step "Smoke stream" \
    "Needs Xvnc, xdpyinfo and a video encoder the host can use: NVENC, or Cisco's OpenH264 (pace doctor says which it has). Run scripts/measure.sh --seconds 5 to see the full output." \
    smoke
fi

summary
echo "${green}${bold}All checks passed.${reset}"
