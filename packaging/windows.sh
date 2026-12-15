# shellcheck shell=bash disable=SC2154 # the settings scripts/package.sh makes
# The Windows installer: part of scripts/package.sh, which reads this file.
#
# The programs are cross-compiled here with cargo-xwin, as docs/windows.md
# describes, and the installer is compiled by NSIS's makensis, which runs
# on Linux. Beside the installer it writes the archive `pace update`
# downloads: the same files, flat, as .tar.zst.

# Finds makensis: on the PATH, or unpacked without root from Fedora's
# package into target/package/tools (as scripts/fetch-dev-deps.sh does for
# the FFmpeg headers).
find_makensis() {
  if command -v makensis >/dev/null 2>&1; then
    command -v makensis
    return
  fi
  local tools="$out/tools/nsis"
  if [ ! -x "$tools/usr/bin/makensis" ]; then
    command -v dnf >/dev/null 2>&1 && command -v rpm2cpio >/dev/null 2>&1 \
      || die "makensis is not installed (Fedora: dnf install mingw32-nsis; Debian and Ubuntu: apt install nsis)"
    echo "Unpacking NSIS into $tools (no root needed)..." >&2
    local tmp
    tmp="$(mktemp -d)"
    # Two packages: the compiler, and the stubs and plugins it puts in an
    # installer.
    ( cd "$tmp" && dnf download mingw-nsis-base mingw32-nsis >/dev/null ) \
      || die "could not download Fedora's NSIS packages"
    unpack_rpms "$tmp" "$tools"
    rm -rf "$tmp"
  fi
  echo "$tools/usr/bin/makensis"
}

package_windows() {
  local target=x86_64-pc-windows-msvc
  local work="$out/build/windows"
  if [ "$deps" = 1 ]; then
    die "--deps and --in are not for the Windows build: it needs cargo-xwin, clang and lld on this machine (docs/windows.md, Build)"
  fi
  need llvm-readobj "it comes with LLVM, which cargo-xwin needs too"
  [ -f "$root/.deps/windows/sdl3/lib/x64/SDL3.dll" ] && ffmpeg_is_current "$root/.deps/windows/ffmpeg" \
    || "$root/scripts/fetch-windows-deps.sh"
  # --test-keys: a copy that also trusts the public test key, to try an
  # update of the installed programs against a server on the test machine.
  # Its files say TEST-KEYS, and nothing refuses it here as everything else
  # is refused.
  local label="" features=()
  if [ "$test_keys" = 1 ]; then
    label="-TEST-KEYS"
    features=(--features pace-update/test-keys)
    refuse_test_keys() { :; }
  fi
  if [ "$build" = 1 ]; then
    need cargo-xwin "cargo install cargo-xwin --locked"
    ( cd "$root" && CARGO_TARGET_DIR="$work/target" \
        cargo xwin build --release --locked --target "$target" \
        -p pace-app -p pace-cli -p pace-host -p pace-viewer "${features[@]}" )
  fi

  local files="$work/files" program
  rm -rf "$files"
  mkdir -p "$files"
  for program in "${programs[@]}"; do
    [ -f "$work/target/$target/release/$program.exe" ] \
      || die "$program.exe is missing: build first (drop --no-build)"
    cp "$work/target/$target/release/$program.exe" "$files/"
  done
  refuse_test_keys "$files"/*.exe
  # The Tailscale built into Pace Remote, beside the programs that start it.
  local tailnet
  tailnet="$(tailnet_program windows)" || exit 1
  [ -z "$tailnet" ] || cp "$tailnet" "$files/pace-tailnet.exe"

  # The libraries the viewer loads: SDL3 (zlib license), and from the LGPL
  # build of FFmpeg only the ones the viewer's imports lead to.
  cp "$root/.deps/windows/sdl3/lib/x64/SDL3.dll" "$files/"
  local ffmpeg="$root/.deps/windows/ffmpeg/bin" queue=("$files/pace-viewer.exe") file dll
  # Never a GPL build, and never one with an OpenH264 in it.
  refuse_ffmpeg "$ffmpeg"/avcodec-*.dll
  while [ ${#queue[@]} -gt 0 ]; do
    file="${queue[0]}"
    queue=("${queue[@]:1}")
    while read -r dll; do
      if [ -f "$ffmpeg/$dll" ] && [ ! -f "$files/$dll" ]; then
        cp "$ffmpeg/$dll" "$files/"
        queue+=("$files/$dll")
      fi
    done < <(llvm-readobj --coff-imports "$file" | sed -n 's/^ *Name: //p' | sort -u)
  done
  ls "$files"/avcodec-*.dll >/dev/null 2>&1 || die "the viewer does not import FFmpeg's avcodec: was it built?"
  # The optional display driver, which waits beside the programs until a
  # person turns it on. Built here, so the installer never needs Windows;
  # left out with --no-driver.
  if [ "$driver" = 1 ]; then
    if [ "$build" = 1 ] || [ ! -f "$root/target/windows-driver/pace-display.dll" ]; then
      "$root/scripts/build-windows-driver.sh"
    fi
    cp "$root/target/windows-driver/pace-display.dll" "$root/target/windows-driver/pace-display.inf" "$files/"
  else
    echo "Leaving the display driver out (--no-driver)"
  fi
  # Windows opens .txt with a double click; the notices stay Markdown.
  cp "$root/LICENSE" "$files/LICENSE.txt"
  cp "$root/THIRD_PARTY_NOTICES.md" "$files/"

  # The archive the updater downloads: the same files at its top level.
  local archive="$out/pace-remote-$version-windows-x86_64$label.tar.zst"
  ( cd "$files" && tar --zstd -cf "$archive" -- * )
  done_with "$archive"

  local makensis installer="$out/pace-remote-$version-windows-x86_64$label-setup.exe"
  makensis="$(find_makensis)"
  # Unpacked from Fedora's package, makensis finds its own files (the
  # stubs, the plugins, the include folder) through NSISDIR.
  if [ -d "$out/tools/nsis/usr/share/nsis" ] && [ "$makensis" = "$out/tools/nsis/usr/bin/makensis" ]; then
    export NSISDIR="$out/tools/nsis/usr/share/nsis"
  fi
  "$makensis" -V2 -DVERSION="$version" -DFILES="$files" -DOUTFILE="$installer" \
    -DBRAND="$root/brand" "$root/packaging/windows/pace-remote.nsi" >"$work/makensis.log" 2>&1 \
    || { tail -n 30 "$work/makensis.log" >&2; die "makensis failed (the whole log: $work/makensis.log)"; }
  done_with "$installer"
}
