# shellcheck shell=bash disable=SC2154 # the settings scripts/package.sh makes
# The Linux AppImage: part of scripts/package.sh, which reads this file.
# One file a person downloads, marks as a program and runs, on any Linux
# with glibc 2.35 or newer; and the file `pace update` downloads.
#
# It carries what the native packages take from the system: SDL3 and
# FFmpeg's libavcodec and libavutil, both built here from their releases.
# FFmpeg is an LGPL build with only what the viewer uses: the H.264, HEVC
# and AV1 decoders, the three ways a GPU decodes them on Linux (Vulkan,
# NVIDIA's NVDEC, VA-API), and dav1d inside libavcodec for AV1 on the
# CPU. The programs find both beside
# themselves, in usr/bin. Build it on an old system, so that it runs on newer ones:
#
#   scripts/package.sh appimage --in ubuntu:22.04
#
# One thing is downloaded that is not source: the AppImage runtime
# (AppImage/type2-runtime, MIT), the small static program at the front of
# the file that mounts or unpacks the rest. The file
# system behind it is written by `pace-release appimage` with the
# `backhand` crate (MIT or Apache-2.0), so no appimagetool, linuxdeploy or
# mksquashfs is part of the build. packaging/README.md has the reasons.

# The runtime's release and its SHA-256. A new release is taken on
# purpose: read its changes, then change both.
# Each processor has its own runtime (runtime-x86_64, runtime-aarch64).
runtime_release="${APPIMAGE_RUNTIME:-20251108}"
runtime_sha256() {
  if [ -n "${APPIMAGE_RUNTIME_SHA256:-}" ] || [ -n "${APPIMAGE_RUNTIME:-}" ]; then
    echo "${APPIMAGE_RUNTIME_SHA256:-}"
    return
  fi
  case "$arch" in
    x86_64) echo 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    aarch64) echo 00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
  esac
}
# The oldest C library the file may ask for: Ubuntu 22.04's.
glibc_floor="2.35"

package_appimage() {
  if [ "$deps" = 1 ]; then
    as_root
    export DEBIAN_FRONTEND=noninteractive
    # For another processor (--arch), its libraries beside these
    # (packaging/cross.sh).
    apt_add_arch
    apt-get update -qq
    # The compiler, then everything SDL3 can talk to: it opens these at
    # run time, so a library missing on someone's machine only turns that
    # one thing off.
    # shellcheck disable=SC2046 # a list of package names, split into words on purpose
    apt-get install -y -qq --no-install-recommends \
      build-essential cmake pkg-config curl ca-certificates xz-utils bzip2 \
      nasm meson ninja-build wayland-protocols libwayland-bin $(apt_cross_tools) \
      $(apt_for libpipewire-0.3-dev libasound2-dev libpulse-dev libdbus-1-dev libudev-dev \
        libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxfixes-dev libxi-dev \
        libxss-dev libxtst-dev libxkbcommon-dev libwayland-dev libdecor-0-dev \
        libdrm-dev libgbm-dev libegl1-mesa-dev libgl1-mesa-dev libgles2-mesa-dev \
        libvulkan-dev libibus-1.0-dev) >/dev/null
  fi
  [ "$cross" = 0 ] || cross_env debian
  local work prefix
  work="$out/build/appimage"
  [ "$cross" = 0 ] || work="$work-$arch"
  prefix="$work/libs"
  mkdir -p "$work"

  # A copy for trying updates end to end, which trusts the public test
  # key: named so nobody takes it for a release, and never signed by any
  # other key (pace-release refuses).
  local label="" features=() tool=appimage
  if [ "$test_keys" = 1 ]; then
    label="-TEST-KEYS"
    features=(--features pace-update/test-keys)
    # The tool too, so it signs a manifest for a server on this machine.
    tool=appimage,test-keys
  fi

  if [ "$build" = 1 ]; then
    # The paths compiled into the libraries name the checkout /pace-remote,
    # as the programs' do (reproducible_flags), so the file is the same
    # wherever it is built. (CMake and configure split CFLAGS at spaces;
    # package.sh refuses a checkout whose path has one, outside a
    # container, where the checkout is always /pace-remote.)
    local map="-ffile-prefix-map=$root=/pace-remote"
    # shellcheck disable=SC2046
    CFLAGS="${CFLAGS:+$CFLAGS }$map" build_sdl3 "$work" "$prefix" $(cmake_cross)
    # FFmpeg, from its release: the decoders the viewer uses and the GPU
    # paths of Linux, nothing else. Its makefiles find libva and libdrm
    # through pkg-config, as static libraries.
    CFLAGS="${CFLAGS:+$CFLAGS }$map" build_linux_gpu "$work" "$prefix"
    # dav1d for the same processor as FFmpeg: meson's cross file when
    # building for the other one.
    dav1d_cross=()
    [ "${cross:-0}" = 0 ] || dav1d_cross=(--cross-file "$(meson_cross "$work")")
    CFLAGS="${CFLAGS:+$CFLAGS }$map" build_dav1d "$work" "$prefix" ${dav1d_cross[@]+"${dav1d_cross[@]}"}
    # --disable-debug, and the path map in --extra-cflags, which FFmpeg's
    # configure also hands its assembler (it has no --extra-asflags): it
    # enables -g by default and assembles ARM64 .S files through AS, whose
    # unmapped build paths changed .note.gnu.build-id before strip
    # --strip-debug ran below.
    # shellcheck disable=SC2046
    PKG_CONFIG_PATH="$prefix/lib/pkgconfig" build_ffmpeg "$work" "$prefix" $(ffmpeg_cross) \
      --enable-pic --disable-debug --pkg-config-flags=--static "${ffmpeg_dav1d[@]}" \
      --extra-cflags="-I$prefix/include${map:+ $map}" \
      --extra-ldflags="-L$prefix/lib" \
      --enable-vulkan --enable-ffnvcodec --enable-nvdec --enable-libdrm --enable-vaapi \
      --enable-hwaccel=h264_vulkan,hevc_vulkan,av1_vulkan \
      --enable-hwaccel=h264_nvdec,hevc_nvdec,av1_nvdec \
      --enable-hwaccel=h264_vaapi,hevc_vaapi,av1_vaapi
    # DT_RPATH, not the newer DT_RUNPATH: only the old one also applies to
    # what the libraries themselves load (FFmpeg's libswresample).
    export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
    export RUSTFLAGS="-C link-arg=-Wl,-rpath,\$ORIGIN,--disable-new-dtags"
    compile "$work/target" "" "${features[@]}"
    # The tool that packs the file, built beside the programs.
    ( cd "$root" && CARGO_TARGET_DIR="$work/target" \
        cargo build --release --locked -p pace-update --features "$tool" --bin pace-release )
  fi

  # The folder the file holds. The programs and their libraries sit
  # together in usr/bin: that folder, unpacked, is a whole install, and
  # is what an update of an unpacked copy replaces.
  local dir="$work/AppDir" bin="$work/AppDir/usr/bin" lib dep
  rm -rf "${work:?}/AppDir"
  # Asked for by name (--test-keys), so the refusal every other package
  # gets is turned off here.
  if [ "$test_keys" = 1 ]; then
    # shellcheck disable=SC2317 # replaces the function of that name for the rest of the build
    refuse_test_keys() { :; }
  fi
  programs_into "$(built_in "$work/target")" "$bin"
  # The libraries the viewer loads, and what those load, by their sonames.
  # The app loads the same ones, for the screens it shows itself.
  local queue=("$bin/pace-viewer")
  while [ ${#queue[@]} -gt 0 ]; do
    lib="${queue[0]}"
    queue=("${queue[@]:1}")
    while read -r dep; do
      if [ -e "$prefix/lib/$dep" ] && [ ! -e "$bin/$dep" ]; then
        cp -L "$prefix/lib/$dep" "$bin/$dep"
        "$strip_tool" --strip-debug "$bin/$dep"
        queue+=("$bin/$dep")
      fi
    done < <("$objdump_tool" -p "$lib" | sed -n 's/^ *NEEDED *//p')
  done
  ls "$bin"/libavcodec.so.* "$bin"/libSDL3.so.* >/dev/null 2>&1 \
    || die "the viewer does not link the bundled FFmpeg and SDL3"
  chmod 644 "$bin"/*.so.*
  # Never an FFmpeg with GPL parts, or with an OpenH264 in it.
  refuse_ffmpeg "$bin"/libavcodec.so.*

  install -m755 "$root/packaging/linux/AppRun" "$dir/AppRun"
  desktop_into "$dir/usr/share"
  # The host's own entry, by which a desktop's screen-sharing dialog names
  # Pace Remote: Add to Launcher writes it out naming this file, and the AUR
  # package installs it as it is.
  install -Dm644 "$root/packaging/linux/com.paceremote.host.desktop" \
    "$dir/usr/share/applications/com.paceremote.host.desktop"
  # What tools that list AppImages read: the entry and the icon at the top.
  install -m644 "$root/crates/pace-app/assets/pace-remote.desktop" "$dir/pace-remote.desktop"
  install -m644 "$root/brand/icon/png/app-icon-256.png" "$dir/pace-remote.png"
  ln -s pace-remote.png "$dir/.DirIcon"
  install -Dm644 "$root/LICENSE" "$dir/usr/share/licenses/pace-remote/LICENSE"
  install -m644 "$root/THIRD_PARTY_NOTICES.md" "$dir/usr/share/licenses/pace-remote/"
  install -Dm644 "$root/packaging/linux/60-pace-remote-controllers.rules" \
    "$dir/usr/share/pace-remote/60-pace-remote-controllers.rules"
  # How the bundled FFmpeg was configured, for whoever builds their own.
  install -m644 "$prefix/ffmpeg-configuration.txt" "$dir/usr/share/pace-remote/ffmpeg-configuration.txt"

  local newest
  # pace-tailnet is one static program, and asks for no C library.
  newest="$(find "$bin" -type f ! -name pace-tailnet -exec "$objdump_tool" -T {} + \
    | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n1)"
  echo "Newest C library the programs ask for: $newest"
  if [ "$(printf '%s\n' "GLIBC_$glibc_floor" "$newest" | sort -V | tail -n1)" != "GLIBC_$glibc_floor" ]; then
    die "the programs ask for $newest, newer than the glibc $glibc_floor this file promises: build on an older system (--in ubuntu:22.04)"
  fi

  local runtime
  runtime="$(fetch "https://github.com/AppImage/type2-runtime/releases/download/$runtime_release/runtime-$arch" "appimage-runtime-$runtime_release-$arch" "$(runtime_sha256)")"

  # Dated by the commit when there is one, so the same source packs to
  # the same bytes.
  local file="$out/pace-remote-$version$label-linux-$arch.AppImage"
  SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct 2>/dev/null || date +%s)}" \
    "$work/target/release/pace-release" appimage --runtime "$runtime" --dir "$dir" --out "$file"
  done_with "$file"
}
