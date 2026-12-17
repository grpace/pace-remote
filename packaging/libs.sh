# shellcheck shell=bash disable=SC2154,SC2034 # settings shared with the scripts that read this
# Building the two libraries the viewer loads, for the packages that carry
# them (the Mac app, the Linux AppImage and, through
# scripts/fetch-windows-deps.sh, the Windows installer): part of
# scripts/package.sh, which reads this file.
#
# SDL3 is zlib-licensed. FFmpeg is LGPL only when it is configured without
# its GPL parts, which is the whole reason it is built here rather than
# taken from Homebrew or a distribution, whose builds turn them on. Both
# are built from their projects' release archives, as shared libraries,
# so a person can put their own build in their place, as the LGPL asks.
# FFmpeg's libavcodec carries dav1d (BSD-2-Clause), VideoLAN's AV1
# decoder, built in as a static library: FFmpeg's own AV1 decoder works
# only through a GPU, and dav1d decodes AV1 on the CPU.

# Each download is named with its SHA-256, and nothing is unpacked, built
# or bundled unless the file is that one (fetch). A new version is taken on
# purpose: read its changes, then change the version and its hash
# together. A version given in the environment (SDL_VERSION and the like)
# needs its hash given with it (SDL_SHA256).
sdl_version="${SDL_VERSION:-3.4.20}"
sdl_sha256="${SDL_SHA256:-$([ -n "${SDL_VERSION:-}" ] || echo f3bb06f55bed9557227a700af2ea62e49497ebdf58037732a731a5fb3ef8581f)}"
# SDL's prebuilt development package for Visual C++, whose SDL3.dll the
# Windows installer carries (scripts/fetch-windows-deps.sh).
sdl_vc_sha256="${SDL_VC_SHA256:-$([ -n "${SDL_VERSION:-}" ] || echo 1ec3009655ee37b1f73e52b3b120acc5afd8abaf9532f3303b1bf1dfe91b5969)}"
ffmpeg_version="${FFMPEG_VERSION:-9.0.2}"
ffmpeg_sha256="${FFMPEG_SHA256:-$([ -n "${FFMPEG_VERSION:-}" ] || echo 8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e)}"
dav1d_version="${DAV1D_VERSION:-1.5.5}"
dav1d_sha256="${DAV1D_SHA256:-$([ -n "${DAV1D_VERSION:-}" ] || echo ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e)}"
# What a bundled FFmpeg is built from. A build kept from an earlier run is
# used again only while this reads the same (ffmpeg-recipe.txt beside it).
ffmpeg_recipe="ffmpeg $ffmpeg_version, dav1d $dav1d_version"
# The configure options that build dav1d into libavcodec (build_dav1d
# first): the decoder libavcodec takes for AV1 when no GPU decodes it.
ffmpeg_dav1d=(--enable-libdav1d --enable-decoder=libdav1d)
# What FFmpeg's GPU decoding on Linux is built against (build_linux_gpu).
# The two header projects publish no release files, so each is taken as
# the archive of the commit its release tag names: a tag can be moved, a
# commit cannot.
vulkan_headers_version="1.4.341.0"
vulkan_headers_commit="b5c8f996196ba4aa6d8f97e52b5d3b6e70f7e4e2"
vulkan_headers_sha256="7937d8ec21785736436d9ff52564db7d55992070b5ac98324472cce6e425a7ba"
nv_headers_version="12.1.14.1"
nv_headers_commit="7c8e7fc751f803c672b42c37d9199c8a4f98b327"
nv_headers_sha256="cadb3affdbe9121e411ad5407b686f58deafe3b9b03a3d86af354453a23ebf07"
libdrm_version="${LIBDRM_VERSION:-2.4.124}"
libdrm_sha256="${LIBDRM_SHA256:-$([ -n "${LIBDRM_VERSION:-}" ] || echo ac36293f61ca4aafaf4b16a2a7afff312aa4f5c37c9fbd797de9e3c0863ca379)}"
libva_version="${LIBVA_VERSION:-2.22.0}"
libva_sha256="${LIBVA_SHA256:-$([ -n "${LIBVA_VERSION:-}" ] || echo e3da2250654c8d52b3f59f8cb3f3d8e7fb1a2ee64378dbc400fbc5663de7edb8)}"

# What no FFmpeg in a package of ours may have been configured with: its
# GPL or nonfree parts, or an OpenH264 its builder compiled from source
# (Cisco's patent license covers only the binary Cisco distributes, so no
# package holds any other build of it).
ffmpeg_refused='--enable-gpl\|--enable-nonfree\|--enable-libopenh264'

# refuse_ffmpeg LIBAVCODEC...: fails unless each library (which carries the
# line it was configured with) is one a package may hold.
refuse_ffmpeg() {
  local library configured found
  for library in "$@"; do
    [ -f "$library" ] || die "$library is not there to check"
    # Read to the end, never `grep -q`: that stops at the first match,
    # `strings` then dies of a closed pipe, and under `pipefail` a match
    # would read as no match.
    configured="$(strings -a "$library" | grep -- '--prefix=\|--enable-\|--disable-' || true)"
    [ -n "$configured" ] || die "$library does not say how it was configured, so it cannot be checked"
    found="$(printf '%s\n' "$configured" | grep -o -- "$ffmpeg_refused" | sort -u | tr '\n' ' ' || true)"
    [ -z "$found" ] || die "the FFmpeg in $library was configured with $found: it may not be bundled (packaging/README.md, What Is Bundled)"
  done
}

# sha256_of FILE: the file's SHA-256, in hex.
sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

# fetch URL FILE SHA256: downloads once, into target/package/sources, and
# checks the file against SHA256 each time it is asked for, a copy kept
# from an earlier build included. Prints the file's path only when it is
# that file.
fetch() {
  local url="$1" file="$out/sources/$2" sha256="${3:-}" got
  [ -n "$sha256" ] || die "no SHA-256 is named for $2: a version given in the environment needs its hash beside it (packaging/libs.sh)"
  mkdir -p "$out/sources"
  if [ -s "$file" ] && [ "$(sha256_of "$file")" != "$sha256" ]; then
    echo "The copy of $2 kept from an earlier build is not the file this build names: downloading it again" >&2
    rm -f "$file"
  fi
  if [ ! -s "$file" ]; then
    rm -f "$file.part"
    curl -fsSL --retry 3 -o "$file.part" "$url" || die "could not download $url"
    got="$(sha256_of "$file.part")"
    if [ "$got" != "$sha256" ]; then
      rm -f "$file.part"
      die "$url is not the file this build names (its SHA-256 is $got, not $sha256): refusing it"
    fi
    mv "$file.part" "$file"
  fi
  echo "$file"
}

# unpack_rpms FOLDER INTO: unpacks each package `dnf download` put in
# FOLDER into INTO, once rpm has found it signed by a key this system's
# package manager trusts: a download is not checked by dnf itself.
unpack_rpms() {
  local from="$1" into="$2" rpm said
  mkdir -p "$into"
  for rpm in "$from"/*.rpm; do
    said="$(LC_ALL=C rpm -K "$rpm" 2>&1)" || die "$(basename "$rpm") is not signed by a key this system trusts: $said"
    case "$said" in
      *"signatures OK"*) ;;
      *) die "$(basename "$rpm") is not signed by a key this system trusts: $said" ;;
    esac
    rpm="$(cd "$(dirname "$rpm")" && pwd)/$(basename "$rpm")"
    ( cd "$into" && rpm2cpio "$rpm" | cpio -idm --quiet ) || die "could not unpack $(basename "$rpm")"
  done
}

# build_sdl3 WORK PREFIX [cmake options]: SDL3 as a shared library in PREFIX.
build_sdl3() {
  local work="$1" prefix="$2" archive
  shift 2
  [ -f "$prefix/include/SDL3/SDL.h" ] && return 0
  need cmake
  archive="$(fetch "https://github.com/libsdl-org/SDL/releases/download/release-$sdl_version/SDL3-$sdl_version.tar.gz" "SDL3-$sdl_version.tar.gz" "$sdl_sha256")"
  rm -rf "$work/SDL3-$sdl_version"
  tar -xzf "$archive" -C "$work"
  echo "Building SDL3 $sdl_version..."
  cmake -S "$work/SDL3-$sdl_version" -B "$work/sdl-build" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DSDL_SHARED=ON -DSDL_STATIC=OFF -DSDL_TEST_LIBRARY=OFF -DSDL_TESTS=OFF -DSDL_EXAMPLES=OFF \
    "$@" >"$work/sdl.log" 2>&1 \
    && cmake --build "$work/sdl-build" --parallel >>"$work/sdl.log" 2>&1 \
    && cmake --install "$work/sdl-build" >>"$work/sdl.log" 2>&1 \
    || { tail -n 30 "$work/sdl.log" >&2; die "SDL3 did not build (the whole log: $work/sdl.log)"; }
}

# ffmpeg_is_current PREFIX: whether PREFIX holds an FFmpeg built from
# this recipe (ffmpeg_recipe), so it need not be built again.
ffmpeg_is_current() {
  [ -f "$1/include/libavcodec/avcodec.h" ] && [ "$(cat "$1/ffmpeg-recipe.txt" 2>/dev/null)" = "$ffmpeg_recipe" ]
}

# build_dav1d WORK PREFIX [meson options]: dav1d as a static library in
# PREFIX, with its pkg-config file, for build_ffmpeg to build into
# libavcodec (with "${ffmpeg_dav1d[@]}" among its options).
build_dav1d() {
  local work="$1" prefix="$2" archive
  shift 2
  [ -f "$prefix/lib/pkgconfig/dav1d.pc" ] && grep -q "^Version: $dav1d_version\$" "$prefix/lib/pkgconfig/dav1d.pc" && return 0
  need meson "dnf install meson; apt install meson; brew install meson; or pip install meson"
  need ninja "dnf install ninja-build; apt install ninja-build; brew install ninja"
  archive="$(fetch "https://downloads.videolan.org/pub/videolan/dav1d/$dav1d_version/dav1d-$dav1d_version.tar.xz" "dav1d-$dav1d_version.tar.xz" "$dav1d_sha256")"
  rm -rf "$work/dav1d-$dav1d_version" "$work/dav1d-build"
  tar -xJf "$archive" -C "$work"
  echo "Building dav1d $dav1d_version..."
  # Neither its tools nor its tests: the library alone, position
  # independent, as it ends up inside a shared libavcodec.
  { meson setup "$work/dav1d-build" "$work/dav1d-$dav1d_version" --buildtype=release \
      --prefix="$prefix" --libdir=lib -Ddefault_library=static -Db_staticpic=true \
      -Denable_tools=false -Denable_tests=false -Denable_examples=false "$@" \
    && meson compile -C "$work/dav1d-build" && meson install -C "$work/dav1d-build"; } >"$work/dav1d.log" 2>&1 \
    || { tail -n 30 "$work/dav1d.log" >&2; die "dav1d did not build (the whole log: $work/dav1d.log)"; }
}

# build_ffmpeg WORK PREFIX [configure options]: libavcodec and libavutil,
# LGPL, with only what the viewer decodes: H.264, HEVC and AV1 (dav1d's
# AV1 too, given "${ffmpeg_dav1d[@]}").
build_ffmpeg() {
  local work="$1" prefix="$2" archive
  shift 2
  ffmpeg_is_current "$prefix" && return 0
  archive="$(fetch "https://ffmpeg.org/releases/ffmpeg-$ffmpeg_version.tar.xz" "ffmpeg-$ffmpeg_version.tar.xz" "$ffmpeg_sha256")"
  rm -rf "$work/ffmpeg-$ffmpeg_version"
  tar -xJf "$archive" -C "$work"
  echo "Building FFmpeg $ffmpeg_version (LGPL, decoders only)..."
  ( cd "$work/ffmpeg-$ffmpeg_version" \
    && ./configure --prefix="$prefix" --enable-shared --disable-static \
         --disable-programs --disable-doc --disable-autodetect \
         --disable-avdevice --disable-avformat --disable-avfilter \
         --disable-swscale --disable-swresample \
         --disable-everything --enable-decoder=h264,hevc,av1 \
         --enable-parser=h264,hevc,av1 "$@" \
    && sed -i.orig "/^#define FFMPEG_CONFIGURATION /s|$root|/pace-remote|g" config.h \
    && rm -f config.h.orig \
    && make -j"$(getconf _NPROCESSORS_ONLN)" && make install ) >"$work/ffmpeg.log" 2>&1 \
    || { tail -n 30 "$work/ffmpeg.log" >&2; die "FFmpeg did not build (the whole log: $work/ffmpeg.log)"; }
  # The check that matters: a GPL build, or one with an OpenH264 in it,
  # must never be bundled.
  if grep -q -- "$ffmpeg_refused" "$work/ffmpeg-$ffmpeg_version/ffbuild/config.mak" \
     || ! grep -q 'License: LGPL' "$work/ffmpeg.log"; then
    die "the FFmpeg that was built is not a plain LGPL build: refusing to package it"
  fi
  # The line it was configured with, kept beside the libraries. Here and in
  # the library itself it names the checkout /pace-remote, as the programs
  # do, so the library is the same bytes wherever it is built.
  sed -n 's/^FFMPEG_CONFIGURATION=//p' "$work/ffmpeg-$ffmpeg_version/ffbuild/config.mak" \
    | sed "s|$root|/pace-remote|g" >"$prefix/ffmpeg-configuration.txt"
  echo "$ffmpeg_recipe" >"$prefix/ffmpeg-recipe.txt"
}

# fetch_vulkan_headers WORK PREFIX: Vulkan's headers (Apache-2.0 or MIT),
# for a library the driver brings and FFmpeg opens at run time.
fetch_vulkan_headers() {
  local work="$1" prefix="$2" archive
  archive="$(fetch "https://github.com/KhronosGroup/Vulkan-Headers/archive/$vulkan_headers_commit.tar.gz" "Vulkan-Headers-$vulkan_headers_version-${vulkan_headers_commit:0:12}.tar.gz" "$vulkan_headers_sha256")"
  rm -rf "$work/vulkan-headers" && mkdir "$work/vulkan-headers"
  tar -xzf "$archive" -C "$work/vulkan-headers" --strip-components=1
  mkdir -p "$prefix/include"
  cp -r "$work/vulkan-headers/include/vulkan" "$work/vulkan-headers/include/vk_video" "$prefix/include/"
}

# find_nasm: the assembler FFmpeg's fast x86 code needs, on the PATH or
# unpacked without root from Fedora's package into target/package/tools.
find_nasm() {
  if command -v nasm >/dev/null 2>&1; then
    command -v nasm
    return
  fi
  local tools="$out/tools/nasm" tmp
  if [ ! -x "$tools/usr/bin/nasm" ]; then
    command -v dnf >/dev/null 2>&1 && command -v rpm2cpio >/dev/null 2>&1 \
      || die "nasm is not installed (Fedora: dnf install nasm; Debian and Ubuntu: apt install nasm)"
    tmp="$(mktemp -d)"
    ( cd "$tmp" && dnf download nasm >/dev/null ) || die "could not download Fedora's nasm package"
    unpack_rpms "$tmp" "$tools"
    rm -rf "$tmp"
  fi
  echo "$tools/usr/bin/nasm"
}

# build_ffmpeg_windows PREFIX: libavcodec and libavutil for Windows, LGPL,
# with Direct3D 11 and Vulkan decoding and dav1d, cross-compiled with clang-cl
# against the Windows SDK and C runtime cargo-xwin already downloaded, so
# the DLLs use the same C runtime as the programs. It builds in a scratch
# folder: FFmpeg's makefiles do not take a path with a space in it.
build_ffmpeg_windows() {
  local prefix="$1" xwin="${XWIN_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/cargo-xwin}/xwin"
  local work scratch nasm
  if [ ! -d "$xwin/crt/include" ]; then
    # cargo-xwin downloads them the first time it builds anything.
    need cargo-xwin "cargo install cargo-xwin --locked"
    ( cd "$root" && cargo xwin build --target x86_64-pc-windows-msvc -p pace-protocol ) \
      || die "cargo-xwin could not get the Windows SDK"
  fi
  need clang-cl "it comes with LLVM, which cargo-xwin needs too"
  need lld-link "it comes with LLD, which cargo-xwin needs too"
  need llvm-lib "it comes with LLVM"
  need llvm-nm "it comes with LLVM"
  nasm="$(realpath "$(find_nasm)")"
  work="$(mktemp -d)"
  scratch="$work/prefix"
  mkdir -p "$scratch"
  fetch_vulkan_headers "$work" "$scratch"
  (
    export INCLUDE="$xwin/crt/include;$xwin/sdk/include/ucrt;$xwin/sdk/include/um;$xwin/sdk/include/shared"
    export LIB="$xwin/crt/lib/x86_64;$xwin/sdk/lib/um/x86_64;$xwin/sdk/lib/ucrt/x86_64"
    # FFmpeg's export list is made with Microsoft's lib.exe, or with `nm`
    # when NM is set, which make passes on with the value --nm gave it.
    mkdir -p "$work/shims"
    printf '#!/bin/sh\nexec llvm-lib "$@"\n' >"$work/shims/lib.exe"
    chmod +x "$work/shims/lib.exe"
    # By name, so no path of this machine ends up in the library's
    # configuration line.
    ln -s "$nasm" "$work/shims/nasm"
    export PATH="$work/shims:$PATH" NM=llvm-nm
    export INCLUDE="$scratch/include;$INCLUDE"
    # dav1d through meson, told it is building for Windows with the same
    # compiler, linker and assembler.
    cat >"$work/windows.cross" <<CROSS
[binaries]
c = ['clang-cl', '--target=x86_64-pc-windows-msvc']
c_ld = 'lld-link'
ar = 'llvm-lib'
nasm = 'nasm'
[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
CROSS
    # With the C runtime linked in statically, as clang-cl builds FFmpeg.
    build_dav1d "$work" "$scratch" --cross-file "$work/windows.cross" -Db_vscrt=mt
    # meson names the static library libdav1d.a; FFmpeg's MSVC build
    # asks the linker for dav1d.lib.
    cp "$scratch/lib/libdav1d.a" "$scratch/lib/dav1d.lib"
    export PKG_CONFIG_LIBDIR="$scratch/lib/pkgconfig"
    build_ffmpeg "$work" "$scratch" --toolchain=msvc --target-os=win64 --arch=x86_64 \
      --pkg-config=pkg-config --pkg-config-flags=--static "${ffmpeg_dav1d[@]}" \
      --enable-cross-compile --cc=clang-cl --cxx=clang-cl --ld=lld-link --ar=llvm-lib \
      --nm=llvm-nm --ranlib=true --x86asmexe=nasm --disable-debug \
      --extra-cflags=--target=x86_64-pc-windows-msvc \
      --enable-d3d11va --enable-vulkan \
      --enable-hwaccel=h264_d3d11va,h264_d3d11va2,hevc_d3d11va,hevc_d3d11va2,av1_d3d11va,av1_d3d11va2 \
      --enable-hwaccel=h264_vulkan,hevc_vulkan,av1_vulkan
  )
  # FFmpeg puts a DLL's import library beside it; the build looks in lib.
  mkdir -p "$scratch/lib"
  mv "$scratch"/bin/*.lib "$scratch/lib/" 2>/dev/null || true
  refuse_ffmpeg "$scratch"/bin/avcodec-*.dll
  rm -rf "$prefix"
  mkdir -p "$prefix"
  # dav1d is inside avcodec's DLL: its static library is not kept.
  rm -f "$scratch/lib/libdav1d.a" "$scratch/lib/dav1d.lib" "$scratch/lib/pkgconfig/dav1d.pc"
  cp -r "$scratch/bin" "$scratch/lib" "$scratch/include" "$scratch/ffmpeg-configuration.txt" \
    "$scratch/ffmpeg-recipe.txt" "$prefix/"
  rm -rf "$work"
}

# build_linux_gpu WORK PREFIX: what FFmpeg's three GPU decoding paths on
# Linux are built against, into PREFIX. Two are headers only, for
# libraries the driver brings and FFmpeg opens at run time: Vulkan's
# (Apache-2.0 or MIT) and NVIDIA's codec headers (MIT). VA-API's library,
# libva, and libdrm under it (both MIT) are built as static libraries and
# end up inside libavutil: a new libva loads the drivers of an old
# system, the other way round does not work, and a viewer must still
# start on a machine that has neither.
build_linux_gpu() {
  local work="$1" prefix="$2" archive
  local pieces=(include/vulkan/vulkan.h include/ffnvcodec/dynlink_loader.h lib/libdrm.a lib/libva.a lib/libva-drm.a)
  local piece complete=1
  for piece in "${pieces[@]}"; do
    [ -s "$prefix/$piece" ] || complete=0
  done
  [ "$complete" = 0 ] || return 0
  need meson "apt install meson ninja-build"
  mkdir -p "$prefix/include" "$prefix/lib/pkgconfig"
  echo "Building what FFmpeg's GPU decoding needs: Vulkan and NVIDIA headers, libdrm $libdrm_version, libva $libva_version..."
  # Keep the first failure in the CI log. Later builds can find a system
  # library and hide the reason the bundled one is missing.
  (
    trap 'if [ "$?" -ne 0 ]; then tail -n 50 "$work/gpu.log" >&3; fi' EXIT
    fetch_vulkan_headers "$work" "$prefix"

    archive="$(fetch "https://github.com/FFmpeg/nv-codec-headers/archive/$nv_headers_commit.tar.gz" "nv-codec-headers-$nv_headers_version-${nv_headers_commit:0:12}.tar.gz" "$nv_headers_sha256")"
    rm -rf "$work/nv-codec-headers" && mkdir "$work/nv-codec-headers"
    tar -xzf "$archive" -C "$work/nv-codec-headers" --strip-components=1
    make -C "$work/nv-codec-headers" install PREFIX="$prefix"

    archive="$(fetch "https://dri.freedesktop.org/libdrm/libdrm-$libdrm_version.tar.xz" "libdrm-$libdrm_version.tar.xz" "$libdrm_sha256")"
    rm -rf "$work/libdrm-$libdrm_version" && tar -xJf "$archive" -C "$work"
    rm -rf "$work/libdrm-build"
    # For another processor (--arch), meson is told which (packaging/cross.sh).
    local meson_cross_file=()
    [ "${cross:-0}" = 0 ] || meson_cross_file=(--cross-file "$(meson_cross "$work")")
    meson setup "$work/libdrm-build" "$work/libdrm-$libdrm_version" --buildtype=release \
      ${meson_cross_file[@]+"${meson_cross_file[@]}"} \
      --prefix="$prefix" --libdir=lib -Ddefault_library=static -Db_staticpic=true \
      -Dintel=disabled -Dradeon=disabled -Damdgpu=disabled -Dnouveau=disabled -Dvmwgfx=disabled \
      -Dman-pages=disabled -Dvalgrind=disabled -Dcairo-tests=disabled -Dtests=false
    meson install -C "$work/libdrm-build"

    archive="$(fetch "https://github.com/intel/libva/releases/download/$libva_version/libva-$libva_version.tar.bz2" "libva-$libva_version.tar.bz2" "$libva_sha256")"
    rm -rf "$work/libva-$libva_version" && tar -xjf "$archive" -C "$work"
    # With its configure script: its meson files build shared libraries
    # only. Where it looks for the system's VA-API drivers is named: its
    # default is under the build's own folder, which no other machine has
    # (and which made the library differ with the folder it was built in).
    # Debian and Ubuntu, then Fedora, then Arch and the rest. Its settings
    # file is the system's /etc/libva.conf for the same reason.
    # shellcheck disable=SC2046 # the configure options, split into words on purpose
    ( cd "$work/libva-$libva_version" \
      && PKG_CONFIG_PATH="$prefix/lib/pkgconfig" ./configure $(configure_cross) --prefix="$prefix" --libdir="$prefix/lib" \
           --sysconfdir=/etc \
           --with-drivers-path="/usr/lib/${arch:-$(uname -m)}-linux-gnu/dri:/usr/lib64/dri:/usr/lib/dri" \
           --enable-static --disable-shared --with-pic --enable-drm \
           --disable-x11 --disable-glx --disable-wayland --disable-docs \
      && make -j"$(getconf _NPROCESSORS_ONLN)" && make install )
  ) 3>&2 >"$work/gpu.log" 2>&1
  for piece in "${pieces[@]}"; do
    [ -s "$prefix/$piece" ] \
      || { tail -n 30 "$work/gpu.log" >&2; die "what FFmpeg's GPU decoding needs did not build: no $piece (the whole log: $work/gpu.log)"; }
  done
}
