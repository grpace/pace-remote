#!/usr/bin/env bash
# Installs rustup, for a release build in a container that has no Rust
# (.github/workflows/release.yml): rustup's own installer, at the version
# named here, checked against its SHA-256 before it runs. rustup then
# fetches the toolchain rust-toolchain.toml names, checking each part
# against the signed manifest of its release.
#
#   scripts/rustup-init.sh      installs into ~/.cargo and ~/.rustup
#
# A new rustup is taken on purpose: read its changes, then change both
# lines (https://static.rust-lang.org/rustup/archive/VERSION/TARGET/rustup-init.sha256).
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

version="1.29.3"
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64)
    target=x86_64-unknown-linux-gnu
    sha256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
    ;;
  Linux-aarch64)
    target=aarch64-unknown-linux-gnu
    sha256=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282
    ;;
  *) echo "rustup-init.sh: no rustup installer is named for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$tmp/rustup-init" \
  "https://static.rust-lang.org/rustup/archive/$version/$target/rustup-init"
got="$(sha256sum "$tmp/rustup-init" | cut -d' ' -f1)"
if [ "$got" != "$sha256" ]; then
  echo "rustup-init.sh: the rustup installer that was downloaded is not rustup $version's (its SHA-256 is $got, not $sha256)" >&2
  exit 1
fi
chmod +x "$tmp/rustup-init"
"$tmp/rustup-init" -y --no-modify-path --default-toolchain none
