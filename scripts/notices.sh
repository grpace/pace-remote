#!/usr/bin/env bash
# Regenerates THIRD_PARTY_NOTICES.md: the hand-written notices for the
# pieces that are not Rust crates (in scripts/notices.hbs), then every Rust
# crate's license, found by cargo-about from Cargo.lock (about.toml), then
# the Go modules the built-in Tailscale links and the libraries the Android
# app links (scripts/notices-apps.py). The desktop packages and both phone
# apps carry the file.
#
#   scripts/notices.sh          rewrite THIRD_PARTY_NOTICES.md
#   scripts/notices.sh --check  fail if the committed file is out of date
#
# Needs cargo-about: cargo install cargo-about --locked --features cli
# Runs offline (--frozen), so the result depends only on Cargo.lock and the
# crates already downloaded, never on the network. The Go modules need Go
# and go/tailnet's modules downloaded (scripts/build-tailnet.sh did that),
# the Android libraries Java and .deps/gradle (scripts/build-android.sh did
# that); without them that part of the committed file is kept as it is,
# and the script says so.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

check=0
case "${1:-}" in
  "") ;;
  --check) check=1 ;;
  *) usage >&2; exit 2 ;;
esac

out="$root/THIRD_PARTY_NOTICES.md"
cd "$root"
export PATH="$HOME/.cargo/bin:$PATH"

if ! cargo about --version >/dev/null 2>&1; then
  echo "cargo-about is not installed. Install it with:" >&2
  echo "  cargo install cargo-about --locked --features cli" >&2
  exit 1
fi

# --frozen cannot download crates, so make sure they are here first.
cargo fetch --locked --quiet

tmp="$(mktemp)"
trap 'rm -f "$tmp" "$tmp.part" "$tmp.log"' EXIT
cargo about generate --frozen --config "$root/about.toml" \
  "$root/scripts/notices.hbs" -o "$tmp" 2>"$tmp.log" || {
  cat "$tmp.log" >&2
  rm -f "$tmp.log"
  exit 1
}
rm -f "$tmp.log"

# One section of the committed file, from its heading to the next one at
# its level, with the blank line before it.
committed() {
  awk -v want="## $1" '
    $0 == want { on = 1 }
    on && /^## / && $0 != want { exit }
    on { lines[n++] = $0 }
    END { while (n > 0 && lines[n - 1] == "") n--; print ""; for (i = 0; i < n; i++) print lines[i] }
  ' "$out"
}
for part in "go:Go Modules" "android:Android Libraries"; do
  status=0
  python3 "$root/scripts/notices-apps.py" "${part%%:*}" >"$tmp.part" 2>"$tmp.log" || status=$?
  if [ "$status" = 0 ]; then
    cat "$tmp.part" >>"$tmp"
  elif [ "$status" = 3 ] && grep -qx "## ${part#*:}" "$out"; then
    echo "$(cat "$tmp.log"); ${part#*:} kept as committed." >&2
    committed "${part#*:}" >>"$tmp"
  else
    cat "$tmp.log" >&2
    rm -f "$tmp.part" "$tmp.log"
    exit 1
  fi
done
rm -f "$tmp.part" "$tmp.log"

if [ "$check" = 1 ]; then
  if ! cmp -s "$tmp" "$out"; then
    echo "THIRD_PARTY_NOTICES.md is out of date: run scripts/notices.sh and commit the result." >&2
    diff -u "$out" "$tmp" | head -n 40 >&2 || true
    exit 1
  fi
  echo "THIRD_PARTY_NOTICES.md is up to date."
else
  # Copied, not moved: mktemp's file is private (mode 600).
  cat "$tmp" >"$out"
  echo "Wrote $out"
fi
