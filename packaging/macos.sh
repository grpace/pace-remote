# shellcheck shell=bash disable=SC2154 # the settings scripts/package.sh makes
# The Mac app: part of scripts/package.sh, which reads this file. Run on a
# Mac with Xcode's command line tools, Rust (rustup), cmake, meson, ninja
# and pkg-config (Homebrew: brew install cmake meson ninja pkgconf).
#
# What it makes: "Pace Remote.app", with the app, the viewer and the fleet
# commands in Contents/MacOS (each finds the others beside itself, as
# everywhere), the host in a helper app of its own in Contents/Helpers
# (with a link to it in Contents/MacOS), SDL3 and an LGPL FFmpeg in
# Contents/Frameworks, and a disk image holding the app and a link to
# Applications.
#
# Signing. Without a certificate the app is signed ad hoc, which macOS
# needs to run anything on Apple silicon and which Gatekeeper does not
# accept from a download (docs/macos.md says what a person sees). With
#
#   PACE_SIGN_IDENTITY="Developer ID Application: Name (TEAMID)"
#
# every program, library and the bundle are signed with it, with the
# hardened runtime and a timestamp; and with
#
#   PACE_NOTARY_PROFILE=<a notarytool keychain profile>
#
# the disk image is sent to Apple for notarization and the ticket stapled.
# And with
#
#   PACE_PROVISION_PROFILE=<a Developer ID provisioning profile for the
#                           application identifier com.paceremote.pace-remote>
#
# the app and `pace`, the two programs that sign for the fleet, are given a
# place of their own in the Mac's Keychain (keychain-entitlements.plist),
# which is what lets the fleet's root key be kept behind Touch ID for Pace
# Remote alone. Without it the key waits for a passphrase.
#
# For an Intel Mac, on Apple silicon or an Intel Mac alike:
#
#   scripts/package.sh macos --arch x86_64
#
# compiles SDL3, FFmpeg, the programs and the built-in Tailscale for
# x86_64 (FFmpeg's x86 code needs nasm: brew install nasm), into a disk
# image named for it.

package_macos() {
  [ "$(uname -s)" = Darwin ] || die "the Mac app is built on a Mac (docs/macos.md)"
  [ "$deps" = 0 ] || die "--deps is not for the Mac build: install Xcode's command line tools, rustup, cmake, meson, ninja and pkg-config"
  need codesign "install Xcode's command line tools: xcode-select --install"
  need hdiutil
  local mac_arch work prefix app minimum identity profile team keychain
  # Apple's word for the processor, in the disk image's name.
  mac_arch="$([ "$arch" = aarch64 ] && echo arm64 || echo x86_64)"
  work="$out/build/macos"
  [ "$cross" = 0 ] || work="$work-$mac_arch"
  prefix="$work/libs"
  # The oldest macOS the libraries and the programs are built to load on.
  # Nothing older than the Mac this was run on has been tried.
  minimum="${MACOSX_DEPLOYMENT_TARGET:-13.0}"
  export MACOSX_DEPLOYMENT_TARGET="$minimum"
  mkdir -p "$work"

  # A copy for trying updates end to end, which trusts the public test
  # key: named so nobody takes it for a release (as the AppImage's).
  local label="" features=()
  if [ "$test_keys" = 1 ]; then
    label="-TEST-KEYS"
    features=(--features pace-update/test-keys)
    refuse_test_keys() { :; }
  fi

  # For the other processor (--arch): each library and program is
  # compiled for it, which Apple's compiler does on either.
  local sdl_cross=() ffmpeg_cross=() cargo_cross=()
  if [ "$cross" = 1 ]; then
    sdl_cross=(-DCMAKE_OSX_ARCHITECTURES="$mac_arch")
    ffmpeg_cross=(--enable-cross-compile --target-os=darwin --arch="$arch"
      --cc="clang -arch $mac_arch" --extra-ldflags="-arch $mac_arch")
    # FFmpeg's fast x86 code needs nasm; without it the slow C stands in
    # (VideoToolbox decodes on the GPU either way).
    [ "$mac_arch" != x86_64 ] || command -v nasm >/dev/null 2>&1 || ffmpeg_cross+=(--disable-x86asm)
    cargo_cross=(--target "$(rust_target)")
    # pkg-config's answers are for the libraries built above, for that
    # processor.
    export PKG_CONFIG_ALLOW_CROSS=1
    rustup target add "$(rust_target)" >/dev/null || die "rustup could not add $(rust_target)"
  fi

  if [ "$build" = 1 ]; then
    build_sdl3 "$work" "$prefix" -DCMAKE_OSX_DEPLOYMENT_TARGET="$minimum" \
      ${sdl_cross[@]+"${sdl_cross[@]}"}
    # dav1d for AV1 on a Mac whose media engine has none (before M3).
    # FFmpeg finds it, and nothing of Homebrew's, through pkg-config. For
    # the other processor it is compiled for that one, without its
    # assembly (which would need nasm or a cross file).
    need pkg-config "brew install pkgconf"
    local dav1d_flags="'-mmacosx-version-min=$minimum'" dav1d_more=()
    if [ "$cross" = 1 ]; then
      dav1d_flags="'-arch','$mac_arch',$dav1d_flags"
      dav1d_more=(-Denable_asm=false)
    fi
    build_dav1d "$work" "$prefix" -Dc_args="[$dav1d_flags]" -Dc_link_args="[$dav1d_flags]" \
      ${dav1d_more[@]+"${dav1d_more[@]}"}
    PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig" build_ffmpeg "$work" "$prefix" \
      --pkg-config-flags=--static "${ffmpeg_dav1d[@]}" --enable-videotoolbox \
      --enable-hwaccel=h264_videotoolbox,hevc_videotoolbox,av1_videotoolbox \
      --install-name-dir=@rpath --extra-cflags="-mmacosx-version-min=$minimum" \
      --extra-ldflags="-mmacosx-version-min=$minimum" ${ffmpeg_cross[@]+"${ffmpeg_cross[@]}"}
    # The viewer is linked against these two, not Homebrew's, and looks
    # for them in the bundle's Frameworks folder.
    ( cd "$root" && PKG_CONFIG_PATH="$prefix/lib/pkgconfig" PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig" \
        LIBRARY_PATH="$prefix/lib" \
        RUSTFLAGS="-C link-arg=-Wl,-rpath,@executable_path/../Frameworks" \
        CARGO_TARGET_DIR="$work/target" PACE_PACKAGE=app \
        cargo build --release --locked -p pace-app -p pace-cli -p pace-host -p pace-viewer \
          ${cargo_cross[@]+"${cargo_cross[@]}"} ${features[@]+"${features[@]}"} )
  fi

  app="$work/Pace Remote.app"
  rm -rf "$app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources"
  local program
  local built
  built="$(built_in "$work/target")"
  for program in "${programs[@]}"; do
    [ -x "$built/$program" ] || die "$program is missing: build first (drop --no-build)"
    cp "$built/$program" "$app/Contents/MacOS/$program"
    strip -S "$app/Contents/MacOS/$program"
  done
  refuse_test_keys "$app/Contents/MacOS"/*
  # The host runs from a small helper app of its own inside this one,
  # "Contents/Helpers/Pace Remote Host.app" (com.paceremote.host),
  # because the entitlements Apple grants per app (a virtual game
  # controller, lasting screen recording) come in a provisioning profile,
  # and only a bundle can carry one. Contents/MacOS/pace-host stays, as a
  # link to it, so every program and the system service's install find
  # the host beside themselves as before.
  local host_app="$app/Contents/Helpers/Pace Remote Host.app"
  mkdir -p "$host_app/Contents/MacOS"
  mv "$app/Contents/MacOS/pace-host" "$host_app/Contents/MacOS/pace-host"
  ln -s "../Helpers/Pace Remote Host.app/Contents/MacOS/pace-host" "$app/Contents/MacOS/pace-host"
  # The Tailscale built into Pace Remote, beside the programs that start it.
  local tailnet
  tailnet="$(tailnet_program desktop)" || exit 1
  [ -z "$tailnet" ] || cp "$tailnet" "$app/Contents/MacOS/pace-tailnet"

  # The libraries, under the names the app and the viewer ask for (the app
  # decodes and plays the screens it shows itself), each naming itself and
  # the others by @rpath so that nothing points outside the bundle.
  local lib name dep
  for lib in "$prefix"/lib/libSDL3.[0-9]*.dylib "$prefix"/lib/libavcodec.[0-9]*.dylib \
             "$prefix"/lib/libavutil.[0-9]*.dylib; do
    [ -L "$lib" ] && continue
    name="$(otool -D "$lib" | tail -n1 | xargs basename)"
    cp "$lib" "$app/Contents/Frameworks/$name"
    install_name_tool -id "@rpath/$name" "$app/Contents/Frameworks/$name"
  done
  # Never an FFmpeg with GPL parts, or with an OpenH264 in it.
  refuse_ffmpeg "$app/Contents/Frameworks"/libavcodec.*.dylib
  for lib in "$app/Contents/Frameworks"/*.dylib "$app/Contents/MacOS/pace-viewer" \
             "$app/Contents/MacOS/pace-remote"; do
    otool -L "$lib" | awk 'NR>1 {print $1}' | while read -r dep; do
      case "$dep" in
        "$prefix"/*|/opt/homebrew/*|/usr/local/*)
          install_name_tool -change "$dep" "@rpath/$(basename "$dep")" "$lib" ;;
      esac
    done
  done
  install_name_tool -add_rpath "@loader_path" "$app/Contents/Frameworks"/libavcodec.*.dylib 2>/dev/null || true
  # Nothing in the bundle may still load from Homebrew or the build folder.
  if otool -L "$app/Contents/MacOS"/* "$app/Contents/Frameworks"/* \
       | grep -E "^\s+(/opt/homebrew|/usr/local|$work)" ; then
    die "a program in the bundle still loads a library from outside it (above)"
  fi

  # The icon, from the kit's Mac tile, at every size macOS asks for.
  local iconset="$work/pace-remote.iconset" size
  rm -rf "$iconset"
  mkdir -p "$iconset"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$root/brand/icon/png/app-icon-macos-1024.png" \
      --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$((size * 2))" "$((size * 2))" "$root/brand/icon/png/app-icon-macos-1024.png" \
      --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$iconset" -o "$app/Contents/Resources/pace-remote.icns"
  cp "$root/LICENSE" "$root/THIRD_PARTY_NOTICES.md" "$app/Contents/Resources/"
  # A Mac's version is three numbers: a nightly's suffix is left off here
  # and stays in what the programs print.
  sed -e "s/@VERSION@/${version%%-*}/g" -e "s/@MINIMUM@/$minimum/g" \
    "$root/packaging/macos/Info.plist" >"$app/Contents/Info.plist"
  plutil -lint "$app/Contents/Info.plist" >/dev/null || die "Info.plist is not valid"
  sed -e "s/@VERSION@/${version%%-*}/g" -e "s/@MINIMUM@/$minimum/g" \
    "$root/packaging/macos/Host-Info.plist" >"$host_app/Contents/Info.plist"
  plutil -lint "$host_app/Contents/Info.plist" >/dev/null || die "the host's Info.plist is not valid"

  # Signing, inside out: libraries, the helper programs, then the bundle.
  identity="${PACE_SIGN_IDENTITY:--}"
  local options=(--force --sign "$identity")
  if [ "$identity" != "-" ]; then
    options+=(--options runtime --timestamp --entitlements "$root/packaging/macos/entitlements.plist")
  fi
  for lib in "$app/Contents/Frameworks"/*.dylib; do
    codesign "${options[@]}" "$lib"
  done
  # The fleet's root key in the Keychain, for the app and `pace` alone:
  # their own entitlements, and the profile that lets them claim those.
  profile="${PACE_PROVISION_PROFILE:-}"
  local key_options=("${options[@]}")
  if [ "$identity" != "-" ] && [ -n "$profile" ]; then
    [ -r "$profile" ] || die "PACE_PROVISION_PROFILE names no file: $profile"
    team="$(printf '%s' "$identity" | sed -n 's/.*(\([A-Z0-9]\{10\}\))$/\1/p')"
    [ -n "$team" ] || die "PACE_SIGN_IDENTITY doesn't end in a team: \"Developer ID Application: Name (TEAMID)\""
    keychain="$work/keychain-entitlements.plist"
    sed "s/@TEAM@/$team/g" "$root/packaging/macos/keychain-entitlements.plist" >"$keychain"
    plutil -lint "$keychain" >/dev/null || die "keychain-entitlements.plist is not valid"
    cp "$profile" "$app/Contents/embedded.provisionprofile"
    key_options=(--force --sign "$identity" --options runtime --timestamp --entitlements "$keychain")
  fi
  for program in pace pace-viewer pace-tailnet; do
    [ -e "$app/Contents/MacOS/$program" ] || continue
    if [ "$program" = pace ]; then
      codesign "${key_options[@]}" --identifier "com.paceremote.$program" "$app/Contents/MacOS/$program"
    else
      codesign "${options[@]}" --identifier "com.paceremote.$program" "$app/Contents/MacOS/$program"
    fi
  done
  # The host's helper app, signed as a bundle so that its Info.plist and,
  # once Apple grants them, its own entitlements and provisioning profile
  # (embedded.provisionprofile) are sealed into its signature.
  local host_options=(--force --sign "$identity")
  if [ "$identity" != "-" ]; then
    host_options+=(--options runtime --timestamp --entitlements "$root/packaging/macos/host-entitlements.plist")
  fi
  codesign "${host_options[@]}" "$host_app"
  codesign "${key_options[@]}" "$app"
  codesign --verify --deep --strict "$app" || die "the bundle's signature does not verify"
  # macOS ends at once a program that claims an entitlement its profile does
  # not grant. `pace` is not the bundle's own program, so whether the
  # bundle's profile speaks for it is checked here: if it does not start,
  # it is signed without a place in the Keychain, and on that Mac changes
  # to the fleet are made in the app (`pace` says so when asked for one).
  if [ -n "${keychain:-}" ] && ! "$app/Contents/MacOS/pace" --version >/dev/null 2>&1; then
    echo "  note: pace does not start with the Keychain entitlements; signing it without them"
    codesign "${options[@]}" --identifier "com.paceremote.pace" "$app/Contents/MacOS/pace"
    codesign "${key_options[@]}" "$app"
    codesign --verify --deep --strict "$app" || die "the bundle's signature does not verify"
    "$app/Contents/MacOS/pace" --version >/dev/null || die "pace does not start"
  fi

  local image="$out/pace-remote-$version-macos-$mac_arch$label.dmg" stage="$work/image"
  rm -rf "$stage" "$image"
  mkdir -p "$stage"
  cp -R "$app" "$stage/"
  ln -s /Applications "$stage/Applications"
  # A busy disk image service can decline a mount. Retry creation only,
  # keeping its diagnostic and checking the result before signing.
  local attempt
  for attempt in 1 2 3; do
    if hdiutil create -volname "Pace Remote" -srcfolder "$stage" -ov -format UDZO "$image"; then
      break
    fi
    [ "$attempt" -lt 3 ] || die "could not create $image"
    sleep "$((attempt * 5))"
  done
  hdiutil verify "$image"
  if [ "$identity" != "-" ]; then
    codesign --force --sign "$identity" --timestamp "$image"
    if [ -n "${PACE_NOTARY_PROFILE:-}" ]; then
      xcrun notarytool submit "$image" --keychain-profile "$PACE_NOTARY_PROFILE" --wait
      xcrun stapler staple "$image"
      xcrun stapler validate "$image"
      codesign --verify --strict "$image"
    fi
  fi
  done_with "$image"
  echo "  the app itself: $app"
  echo "  signed: $(codesign -dv "$app" 2>&1 | sed -n 's/^Signature=//p;s/^Authority=//p' | head -n1)"
}
