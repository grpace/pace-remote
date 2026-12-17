#!/usr/bin/env bash
# Builds pace-tailnet, the Tailscale node built into Pace Remote (go/tailnet):
# a small Go program around Tailscale's own embeddable node, tsnet.
#
#   scripts/build-tailnet.sh [desktop]   for this machine, into target/release
#   scripts/build-tailnet.sh windows     for Windows (x86_64), cross-compiled,
#                                        into target/x86_64-pc-windows-msvc/release
#   scripts/build-tailnet.sh android     the library the Android app carries,
#                                        into target/tailnet/tailnet.aar
#   scripts/build-tailnet.sh ios         the framework the iPhone and iPad app
#                                        carries (on a Mac), into
#                                        target/tailnet/Tailnet.xcframework
#   scripts/build-tailnet.sh tools       installs gomobile and gobind, which
#                                        android and ios need, at the versions
#                                        go/tailnet/go.mod pins, into GOBIN
#                                        (default ~/go/bin)
#   scripts/build-tailnet.sh check       whether a newer Tailscale (tailscale.com)
#                                        or Go is out than go/tailnet/go.mod pins;
#                                        exits 1 when one is. Run before every
#                                        new version; pushing a v* tag runs it
#                                        (.githooks/pre-push)
#   scripts/build-tailnet.sh update      moves go/tailnet/go.mod to the newest
#                                        Tailscale and Go, then builds the
#                                        desktop node to show it still builds
#   --out FILE                           somewhere else
#
# Needs Go (the version go/tailnet/go.mod names) on PATH or in ~/.local/bin.
# Nothing is installed system-wide. The desktop programs look for
# pace-tailnet beside themselves, so a build from source that skips this
# runs as before, with the Tailscale app only; a release build does not
# (scripts/package.sh, scripts/build-android.sh, scripts/build-apple.sh).
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

PATH="$HOME/.local/bin:$HOME/go/bin:$PATH"
what="desktop" out=""
while [ $# -gt 0 ]; do
  case "$1" in
    desktop | windows | android | ios | tools | check | update) what="$1" ;;
    --out) out="$2"; shift ;;
    -h | --help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
  shift
done
need go "https://go.dev/dl, unpacked anywhere on PATH"
# Where `tools` puts gomobile and gobind, and where gomobile looks for gobind.
gobin="$(go env GOBIN)"
gobin="${gobin:-$(go env GOPATH)/bin}"
PATH="$gobin:$PATH"

cd "$root/go/tailnet"

# The pinned and the newest of Tailscale's module and of Go (stable releases).
latest_versions() {
  ts_pinned="$(go list -mod=mod -m -f '{{.Version}}' tailscale.com)"
  ts_latest="$(go list -mod=mod -m -u -f '{{if .Update}}{{.Update.Version}}{{else}}{{.Version}}{{end}}' tailscale.com)"
  go_pinned="$(awk '$1 == "go" { print $2; exit }' go.mod)"
  go_latest="$(curl -fsS 'https://go.dev/dl/?mode=json' \
    | python3 -c 'import json, sys; print(json.load(sys.stdin)[0]["version"].removeprefix("go"))')" \
    || die "could not ask go.dev for the newest Go"
}
case "$what" in
  check)
    latest_versions
    behind=0
    echo "Tailscale: $ts_pinned pinned, $ts_latest newest"
    echo "Go: $go_pinned pinned, $go_latest newest"
    [ "$ts_pinned" = "$ts_latest" ] || behind=1
    [ "$go_pinned" = "$go_latest" ] || behind=1
    if [ "$behind" = 1 ]; then
      echo "The built-in Tailscale is behind: run scripts/build-tailnet.sh update, then test it." >&2
      exit 1
    fi
    exit 0
    ;;
  update)
    latest_versions
    go get "tailscale.com@$ts_latest"
    # GOTOOLCHAIN (auto) fetches this Go wherever the module is built, and the
    # release workflow reads it from go.mod.
    go mod edit -go="$go_latest"
    go mod tidy
    echo "Tailscale $ts_pinned -> $ts_latest, Go $go_pinned -> $go_latest"
    # THIRD_PARTY_NOTICES.md lists the Go modules too. Its script keeps the
    # committed list where it can't read them (a Go older than go.mod asks
    # for, under GOTOOLCHAIN=local), which would leave the old versions.
    if command -v cargo-about >/dev/null 2>&1 || [ -x "$HOME/.cargo/bin/cargo-about" ]; then
      notices_log="$("$root/scripts/notices.sh" 2>&1 >/dev/null)" || die "scripts/notices.sh failed: $notices_log"
      if grep -q "Go Modules kept as committed" <<<"$notices_log"; then
        die "THIRD_PARTY_NOTICES.md kept the old Go modules: install Go $go_latest (go.dev/dl) as this machine's go, then run scripts/notices.sh"
      fi
    else
      echo "Run scripts/notices.sh with Go $go_latest installed: the notices list the Go modules." >&2
    fi
    what=desktop
    ;;
esac
# Tailscale's peer API (Taildrop and the like) is left out: Pace Remote uses
# none of it, and it would listen on a real TCP port of the computer. The node
# refuses to start in a build that has it (node/node.go).
tags=ts_omit_peerapiserver
# Stamp Tailscale's own version so binaries built with -buildvcs=false or
# gomobile report the real version (e.g. 1.106.3) instead of -ERR-BuildInfo.
ts_ver="$(awk '$1 == "tailscale.com" { sub(/^v/, "", $2); print $2; exit }' go.mod)"
[ -n "$ts_ver" ] || die "could not read tailscale.com version from go/tailnet/go.mod"
ver_ldflags="-X tailscale.com/version.longStamp=${ts_ver} -X tailscale.com/version.shortStamp=${ts_ver}"
# Smaller, and the same bytes wherever it is built from (no build id, no
# commit stamped in: the release workflow's containers also cannot ask git
# about a checkout another user owns).
flags=(-trimpath -buildvcs=false -tags "$tags" -ldflags "-s -w -buildid= ${ver_ldflags}")
case "$what" in
  tools)
    # go.mod lists both as tools, so go.sum checks what is downloaded.
    GOBIN="$gobin" go install tool
    echo "$gobin/gomobile"
    echo "$gobin/gobind"
    exit 0
    ;;
  desktop)
    out="${out:-$root/target/release/pace-tailnet}"
    mkdir -p "$(dirname "$out")"
    CGO_ENABLED=0 go build "${flags[@]}" -o "$out" ./cmd/pace-tailnet
    ;;
  windows)
    out="${out:-$root/target/x86_64-pc-windows-msvc/release/pace-tailnet.exe}"
    mkdir -p "$(dirname "$out")"
    CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go build "${flags[@]}" -o "$out" ./cmd/pace-tailnet
    ;;
  android)
    need gomobile "scripts/build-tailnet.sh tools"
    out="${out:-$root/target/tailnet/tailnet.aar}"
    mkdir -p "$(dirname "$out")"
    : "${ANDROID_HOME:=$HOME/Android/Sdk}"
    export ANDROID_HOME
    # gomobile compiles a little Java: a JDK on PATH, at JAVA_HOME, or the
    # one scripts/build-android.sh keeps for Gradle.
    if ! command -v javac >/dev/null; then
      jdk="${JAVA_HOME:-}"
      [ -x "$jdk/bin/javac" ] || jdk="$(dirname "$(dirname "$(find -L "$root/.deps/gradle" -maxdepth 6 -name javac -type f 2>/dev/null | sort | tail -n 1)")")"
      [ -x "$jdk/bin/javac" ] || die "no JDK found (javac): set JAVA_HOME"
      PATH="$jdk/bin:$PATH"
    fi
    # Whole or not at all: a build that fails leaves no file behind.
    # Segments aligned for 16 KB pages, as Google Play requires (NDKs
    # before r28 link for 4 KB by default).
    gomobile bind -androidapi 26 -target=android/arm64,android/amd64 -tags "$tags" \
      -javapkg com.paceremote -ldflags "-s -w ${ver_ldflags} -extldflags=-Wl,-z,max-page-size=16384" \
      -o "$out.new.aar" ./mobile
    mv "$out.new.aar" "$out"
    rm -f "${out%.aar}.new-sources.jar" "$out.new-sources.jar"
    ;;
  ios)
    need gomobile "scripts/build-tailnet.sh tools"
    out="${out:-$root/target/tailnet/Tailnet.xcframework}"
    mkdir -p "$(dirname "$out")"
    rm -rf "$out"
    gomobile bind -target=ios,iossimulator -tags "$tags" -ldflags "-s -w ${ver_ldflags}" -o "$out" ./mobile
    ;;
esac
echo "$out"
