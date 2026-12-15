#!/usr/bin/env bash
# Builds the page a guest watches a computer with in a web browser
# (apps/web, docs/web.md), as the files its site serves.
#
#   scripts/build-web.sh                 build it into target/web/
#   scripts/build-web.sh serve [PORT]    build it, and serve it on this
#                                        computer alone (8797), with the
#                                        headers its site must send
#   PACE_WEB_ORIGIN=URL scripts/build-web.sh
#                                        headers for a copy served at URL
#                                        (the site's container, say)
#
# target/web/site/ is what the project's site serves (guest.html at /guest,
# guest-assets/), and target/web/Caddyfile.guest the lines its Caddyfile
# takes for them.
#   scripts/build-web.sh check           lint the Rust half for WebAssembly
#
# Needs the wasm32-unknown-unknown target (rustup target add
# wasm32-unknown-unknown) and wasm-bindgen's command, of the very version
# Cargo.lock names: it is built once into target/web-tools if the one on
# the PATH is another.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

export PATH="$HOME/.cargo/bin:$PATH"
cd "$root"
target=wasm32-unknown-unknown
target_dir="${CARGO_TARGET_DIR:-target}"

if ! rustup target list --installed | grep -qx "$target"; then
  echo "the page is built for WebAssembly: rustup target add $target" >&2
  exit 1
fi

if [ "${1:-}" = check ]; then
  cargo clippy --target "$target" -p pace-web -- -D warnings
  exit
fi

version="$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)"
bindgen=wasm-bindgen
if [ "$("$bindgen" --version 2>/dev/null || true)" != "wasm-bindgen $version" ]; then
  bindgen="$target_dir/web-tools/bin/wasm-bindgen"
  if [ "$("$bindgen" --version 2>/dev/null || true)" != "wasm-bindgen $version" ]; then
    cargo install --locked --root "$target_dir/web-tools" --target-dir "$target_dir/web-tools/build" \
      wasm-bindgen-cli --version "$version"
  fi
fi

# Small before fast: a guest waits for it once, and its work is bytes.
CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=fat \
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_PANIC=abort \
  cargo build --release --target "$target" -p pace-web --target-dir "$target_dir/web-build"

# What the project's site serves (docs/development.md, "Publishing the Guest Page"): the page at
# /guest, its files in a folder of their own beside the site's /assets.
out="$target_dir/web"
rm -rf "$out"
site="$out/site"
guest="$site/guest-assets"
mkdir -p "$guest/fonts"
"$bindgen" --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$guest" \
  "$target_dir/web-build/$target/release/pace_web.wasm"
cp apps/web/src/*.js apps/web/src/*.css "$guest/"
cp apps/web/src/guest.html "$site/guest.html"
cp brand/logo/lockup.svg brand/logo/lockup-on-dark.svg brand/icon/favicon.svg \
  brand/icon/png/apple-touch-icon-180.png "$guest/"
cp brand/fonts/static/HostGrotesk-{Regular,Medium,SemiBold}.ttf \
  brand/fonts/static/MartianMonoNarrow-Regular.ttf \
  brand/fonts/HostGrotesk-OFL.txt brand/fonts/MartianMono-OFL.txt "$guest/fonts/"

# Where it is published: the one origin hosts take a browser from and
# invite links start with (pace_protocol::guest::web::ORIGIN).
origin="$(sed -n '/macro_rules! guest_origin/,/}/s/^ *"\(https:[^"]*\)".*/\1/p' crates/pace-protocol/src/guest/web.rs)"
[ -n "$origin" ] || { echo "can't read the page's origin from crates/pace-protocol/src/guest/web.rs" >&2; exit 1; }
printf '%s\n' "$origin" >"$out/ORIGIN"

# The headers name the origin the page's scripts come from: the published
# one, or, to try the page here, the one it is served at (PACE_WEB_ORIGIN;
# `serve` takes http://localhost:PORT).
page_origin="${PACE_WEB_ORIGIN:-$origin}"
if [ "${1:-}" = serve ] && [ -z "${PACE_WEB_ORIGIN:-}" ]; then
  page_origin="http://localhost:${2:-8797}"
fi
sed "s|{origin}|$page_origin|g" apps/web/_headers >"$out/_headers"

# The same headers as the site's Caddyfile lines: a named matcher and a
# header block for each path.
python3 -I - "$out/_headers" >"$out/Caddyfile.guest" <<'PY'
import re, sys
print("\t# The guest page and its files (Pace Remote's scripts/build-web.sh, from")
print("\t# apps/web/_headers): replace these lines whole when they change.")
block = None
for line in open(sys.argv[1], encoding="utf-8"):
    text = line.rstrip()
    if not text or text.lstrip().startswith("#"):
        continue
    if not line.startswith((" ", "\t")):
        if block:
            print("\t}")
        name = "guest_" + ("assets" if text.endswith("*") else "page")
        print(f"\t@{name} path {text}")
        print(f"\theader @{name} {{")
        block = name
    else:
        key, value = text.strip().split(":", 1)
        value = value.strip().replace('"', '\\"')
        print(f'\t\t{key} "{value}"')
if block:
    print("\t}")
PY

echo "built $out, to be published at $origin/guest, its headers naming $page_origin (docs/development.md, \"Publishing the Guest Page\"):"
(cd "$out" && find . -type f -printf '%8s  %P\n' | sort -k2)
if [ "${1:-}" = serve ]; then
  exec python3 apps/web/serve.py "$out" "${2:-8797}"
fi
