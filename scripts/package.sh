#!/usr/bin/env bash
# Builds what a person installs: one file for each platform.
#
#   scripts/package.sh rpm        a .rpm for the Fedora release this runs on
#   scripts/package.sh deb        a .deb for the Debian or Ubuntu release this runs on
#   scripts/package.sh appimage   an AppImage for any other Linux: one file to
#                                 download and run, carrying SDL3 and an LGPL
#                                 FFmpeg; also what `pace update` downloads
#   scripts/package.sh windows    the Windows installer, cross-compiled here
#   scripts/package.sh macos      the Mac app in a disk image (run it on a Mac)
#   scripts/package.sh check FILE --in IMAGE
#                                 install a built .rpm or .deb in a container
#                                 of IMAGE, or run a built AppImage there
#                                 (with and without FUSE), use it, remove
#                                 it, and look for what is left
#
# Options:
#   --in IMAGE    build inside a container of IMAGE (podman, or docker), so the
#                 package is made on the system it is for whatever this machine
#                 runs: --in fedora:45, --in debian:13, --in ubuntu:26.04. The
#                 container gets this checkout and your cargo and rustup
#                 folders, and nothing else of yours. Implies --deps.
#   --arch ARCH   the processor the package is for: x86_64 or aarch64 (arm64)
#                 on Linux, arm64 or x86_64 on a Mac. This machine's when not
#                 given. A Linux package for another processor is
#                 cross-compiled in a container of its system (--in), against
#                 that system's own libraries for ARCH: scripts/package.sh deb
#                 --arch aarch64 --in debian:13. No emulator is needed.
#   --deps        install what the build needs with the system's package
#                 manager first (as root: for a container or CI, not for your
#                 own machine)
#   --no-build    package the programs already built by an earlier run
#   --test-keys   appimage, windows and macos only: a copy that also trusts
#                 the public test key, for trying an update end to end
#                 against a local server (docs/updates.md). Its name says
#                 TEST-KEYS; never publish it.
#   --no-driver   windows only: leave the optional display driver out
#                 (packaging/windows/driver/README.md); the installer is
#                 otherwise the same, and Add Screens on This Computer then
#                 says this copy has no driver
#
# The version is PACE_VERSION, or the workspace's (Cargo.toml). PACE_CHANNEL
# and PACE_COMMIT are compiled in as for any release build. PACE_CHANNEL
# also makes it a release build, which stops when it cannot carry the
# built-in Tailscale (pace-tailnet, which needs Go); a developer's build is
# made without it, and says so.
#
# Everything lands in target/package/. Each kind is built in a folder of its
# own under target/package/build/, apart from `cargo build`'s, because a
# packaged build differs: it knows what installed it (PACE_PACKAGE), so that
# `pace update` leaves a package manager's files to the package manager.
#
# What each package holds, and why, is in packaging/README.md.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

out="$root/target/package"
programs=(pace-remote pace pace-host pace-viewer)

# The Tailscale built into Pace Remote (go/tailnet): one static program that
# asks nothing of the system it runs on, so with --in it is built once on
# this machine, outside the container, and copied into the package. Prints
# the file. Where it cannot be built (no Go), a developer's package is made
# without it, and this says so; the programs then use the Tailscale app, the
# local network or an open port. A release build (PACE_CHANNEL set, as the
# release workflow sets it) stops here instead: a release always carries it.
tailnet_program() { # desktop | windows
  local os="$1" name="$1" goarch=""
  # For another processor (--arch), Go cross-compiles it as it is.
  if [ "$os" = desktop ] && [ "${cross:-0}" = 1 ]; then
    name="desktop-$arch"
    goarch="$([ "$arch" = aarch64 ] && echo arm64 || echo amd64)"
  fi
  local file="$out/tailnet/$name/pace-tailnet" log="$out/tailnet/$name.log"
  [ "$os" != windows ] || file="$file.exe"
  if [ "${build:-1}" = 1 ] && { [ ! -s "$file" ] || [ -n "$(find "$root/go/tailnet" -newer "$file" -type f -print -quit 2>/dev/null)" ]; }; then
    mkdir -p "$(dirname "$file")"
    ( [ -z "$goarch" ] || export GOARCH="$goarch"
      "$root/scripts/build-tailnet.sh" "$os" --out "$file" ) >"$log" 2>&1 || rm -f "$file"
  fi
  if [ -s "$file" ]; then
    echo "$file"
    return 0
  fi
  local why="pace-tailnet ($os) was not built"
  [ ! -s "$log" ] || why="$why: $(tail -n 1 "$log") (the log is $log)"
  if [ -n "${PACE_CHANNEL:-}" ]; then
    echo "package: $why" >&2
    echo "package: a release build ($PACE_CHANNEL) must carry the built-in Tailscale: install Go at the version go/tailnet/go.mod names, or unset PACE_CHANNEL for a developer's build" >&2
    return 1
  fi
  echo "package: $why, so this package is made without the built-in Tailscale (a release build stops here)" >&2
}


kind="" image="" deps=0 build=1 file="" test_keys=0 driver=1 arch=""
while [ $# -gt 0 ]; do
  case "$1" in
    rpm|deb|appimage|windows|macos) kind="$1" ;;
    check) kind=check; file="${2:?check needs a package file}"; shift ;;
    --in) image="${2:?--in needs an image}"; shift ;;
    --arch) arch="${2:?--arch needs x86_64 or aarch64}"; shift ;;
    --deps) deps=1 ;;
    --no-build) build=0 ;;
    --test-keys) test_keys=1 ;;
    --no-driver) driver=0 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
  shift
done
[ -n "$kind" ] || { usage >&2; exit 2; }

version="${PACE_VERSION:-$(grep -m1 '^version' "$root/Cargo.toml" | cut -d'"' -f2)}"

# The processor the package is for, in Rust's words (x86_64, aarch64), and
# whether that is another one than this machine's: then the programs are
# cross-compiled (packaging/cross.sh).
host_arch="$(uname -m)"
case "$host_arch" in arm64) host_arch=aarch64 ;; esac
case "${arch:-$host_arch}" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) die "--arch $arch? The packages are built for x86_64 and aarch64" ;;
esac
cross=0
[ "$arch" = "$host_arch" ] || cross=1
# Debian's word for it.
deb_arch="$([ "$arch" = aarch64 ] && echo arm64 || echo amd64)"
# Every date a package carries is the commit's, so the same source makes the
# same bytes on any machine, on any day (packaging/README.md, "Reproducible
# Builds"; scripts/reproduce.sh checks it). Settled here, before a container
# starts, which may have no git.
if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
  SOURCE_DATE_EPOCH="$(git -c safe.directory="$root" -C "$root" log -1 --format=%ct 2>/dev/null || true)"
fi
[ -z "${SOURCE_DATE_EPOCH:-}" ] || export SOURCE_DATE_EPOCH

# --- Inside a container -----------------------------------------------------

# Runs this script again inside IMAGE. The container sees this checkout at
# /pace-remote, whatever its path is out here: the paths compiled into the
# programs and the libraries are then the same for every checkout, and a
# path with a space (which libtool, CMake and rpmbuild's steps split) never
# reaches the build. It also sees the cargo and rustup folders, so nothing
# is downloaded twice. It is thrown away afterwards.
if [ -n "$image" ]; then
  engine="$(command -v podman || command -v docker)" || die "--in needs podman or docker"
  if [ "$kind" = check ]; then
    file="$(readlink -f "$file")"
    [ -f "$file" ] || die "no such package: $file"
    script=check.sh
    fuse=()
    case "$file" in
      *.AppImage)
        script=check-appimage.sh
        # The AppImage mounts itself with FUSE when the system has it:
        # give the container the device, and the right to mount.
        [ -e /dev/fuse ] && fuse=(--device /dev/fuse --cap-add SYS_ADMIN)
        ;;
    esac
    # A package for another processor is checked in that processor's
    # build of IMAGE, under qemu-user: the one the system registers for it
    # (qemu-user-static), or else qemu-ARCH(-static) on the PATH or named
    # by QEMU_USER, which packaging/linux/emulated.sh registers inside the
    # container alone. Its build is run by its digest, so IMAGE's tag goes
    # on naming this machine's own.
    local_arch="$host_arch"
    case "$(basename "$file")" in
      *-aarch64.* | *-arm64.*) local_arch=aarch64 ;;
      *-x86_64.* | *-amd64.*) local_arch=x86_64 ;;
    esac
    command=(sh /check.sh "/package/$(basename "$file")")
    emulate=()
    if [ "$local_arch" != "$host_arch" ]; then
      oci_arch="$([ "$local_arch" = aarch64 ] && echo arm64 || echo amd64)"
      digest="$("$engine" manifest inspect "$image" 2>/dev/null | python3 -c '
import json, sys
for m in json.load(sys.stdin).get("manifests", []):
    p = m.get("platform", {})
    if p.get("os") == "linux" and p.get("architecture") == sys.argv[1]:
        print(m["digest"]); break' "$oci_arch")" || true
      [ -n "$digest" ] || die "$image has no linux/$oci_arch build (or it could not be looked up)"
      repo="${image%@*}"
      case "${repo##*/}" in *:*) repo="${repo%:*}" ;; esac
      image="$repo@$digest"
      if [ ! -e "/proc/sys/fs/binfmt_misc/qemu-$local_arch" ]; then
        qemu="${QEMU_USER:-$(command -v "qemu-$local_arch-static" || command -v "qemu-$local_arch" || true)}"
        [ -x "$qemu" ] || die "checking a $local_arch package here needs qemu-user: install qemu-user-static, or name a static qemu-$local_arch with QEMU_USER"
        emulate=(--cap-add SYS_ADMIN -v "$(readlink -f "$qemu"):/qemu:ro"
          -v "$root/packaging/linux/emulated.sh:/emulated.sh:ro" --entrypoint /qemu)
        command=(/bin/sh /emulated.sh "$local_arch" "${command[@]}")
        # fusermount3 is setuid, which a program run through an emulator
        # registered this way is not: the AppImage is checked unpacked.
        fuse=()
      fi
    fi
    exec "$engine" run --rm --security-opt label=disable "${fuse[@]}" ${emulate[@]+"${emulate[@]}"} \
      -v "$(dirname "$file"):/package:ro" -v "$root/packaging/linux/$script:/check.sh:ro" \
      "$image" "${command[@]}"
  fi
  cargo_home="${CARGO_HOME:-$HOME/.cargo}"
  rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
  [ -x "$cargo_home/bin/cargo" ] || die "no cargo in $cargo_home: install rustup first"
  args=(--deps --arch "$arch")
  [ "$build" = 1 ] || args+=(--no-build)
  [ "$test_keys" = 0 ] || args+=(--test-keys)
  case "$kind" in
    windows|macos) die "--in is for the Linux packages: the $kind build runs on this machine" ;;
  esac
  # Built out here, where Go is: the container finds it in the checkout.
  tailnet_program desktop >/dev/null || exit 1
  # Where the checkout is inside the container: the name reproducible_flags
  # gives it in the paths it compiles in.
  inside=/pace-remote
  mounts=(-v "$root:$inside")
  if [ -d "$root/.deps/usr" ] && [ ! -L "$root/.deps" ]; then
    # .deps/usr holds this machine's FFmpeg headers (scripts/fetch-dev-deps.sh),
    # which the viewer's build prefers. A package is built against the
    # container's own FFmpeg, so they are hidden from it. (A .deps that is
    # a link out of the checkout leads nowhere inside the container.) An
    # empty folder bound over it: podman mounts a tmpfs before the binds,
    # so one would sit under the checkout's own .deps/usr, hiding nothing.
    mkdir -p "$root/target/package/empty"
    mounts+=(-v "$root/target/package/empty:$inside/.deps/usr:ro")
  fi
  exec "$engine" run --rm --security-opt label=disable \
    "${mounts[@]}" -v "$cargo_home:/opt/cargo" -v "$rustup_home:/opt/rustup" \
    -e CARGO_HOME=/opt/cargo -e RUSTUP_HOME=/opt/rustup \
    -e RUSTC_WRAPPER= -e CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=cc \
    -e PACE_VERSION -e PACE_CHANNEL -e PACE_COMMIT -e SDL_VERSION -e SDL_SHA256 \
    -e FFMPEG_VERSION -e FFMPEG_SHA256 -e LIBDRM_VERSION -e LIBDRM_SHA256 \
    -e LIBVA_VERSION -e LIBVA_SHA256 -e APPIMAGE_RUNTIME -e APPIMAGE_RUNTIME_SHA256 \
    -e SOURCE_DATE_EPOCH -e CARGO_BUILD_JOBS -e RUSTUP_TOOLCHAIN -e PACE_OUTSIDE="$root" \
    -w "$inside" "$image" "$inside/scripts/package.sh" "$kind" "${args[@]}"
fi

case "$kind" in
  appimage | windows | macos) ;;
  *) [ "$test_keys" = 0 ] || die "--test-keys is for the AppImage, the Windows build and the Mac app only" ;;
esac
case "$kind" in
  windows) ;;
  *) [ "$driver" = 1 ] || die "--no-driver is for the Windows build only" ;;
esac
case "$kind" in
  windows) [ "$arch" = x86_64 ] || die "the Windows build is for x86_64 only" ;;
esac
[ "$kind" != check ] || die "check installs and removes a package: give it a container with --in IMAGE"
# The AppImage builds C libraries whose build tools (libtool, CMake,
# configure) split a path at its spaces. In a container the checkout is
# always /pace-remote; here it is wherever it is.
if [ "$kind" = appimage ] && [ "$build" = 1 ] && [[ "$root" == *" "* ]]; then
  die "the AppImage cannot be built in a folder whose path has a space ($root): build it in a container (--in ubuntu:22.04), which sees the checkout at /pace-remote, or from a checkout at a path without one"
fi
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

# --- Shared pieces ----------------------------------------------------------

# The system this runs on, as "fedora45", "debian13", "ubuntu26.04".
system() {
  # shellcheck disable=SC1091
  ( . /etc/os-release && echo "${ID}${VERSION_ID}" )
}

as_root() {
  [ "$(id -u)" = 0 ] || die "--deps installs system packages, so it needs root: it is for a container or CI"
}

# Compiles the four programs into $1 (a cargo target folder) as a packaged
# build of kind $2, with any more arguments passed to cargo. For another
# processor, cargo is told the target (cross_setup set up the rest).
compile() {
  local target="$1" package="$2"
  shift 2
  [ "$build" = 1 ] || return 0
  need cargo "install rustup: https://rustup.rs"
  local targets=()
  [ "$cross" = 0 ] || targets=(--target "$(rust_target)")
  # No PACE_PACKAGE for a copy that updates itself (the AppImage).
  ( cd "$root" && export CARGO_TARGET_DIR="$target" && { [ -z "$package" ] || export PACE_PACKAGE="$package"; } \
      && reproducible_flags \
      && cargo build --release --locked -p pace-app -p pace-cli -p pace-host -p pace-viewer \
           ${targets[@]+"${targets[@]}"} "$@" )
}

# Rust's name for the system the package is for.
rust_target() {
  if [ "$(uname -s)" = Darwin ]; then echo "$arch-apple-darwin"; else echo "$arch-unknown-linux-gnu"; fi
}

# Where compile put the programs, in the cargo target folder $1.
built_in() {
  if [ "$cross" = 0 ]; then echo "$1/release"; else echo "$1/$(rust_target)/release"; fi
}

# The tools that read and strip the programs: this machine's own, or the
# other processor's (cross_setup).
strip_tool="${strip_tool:-strip}"
objdump_tool="${objdump_tool:-objdump}"

# What makes the programs the same bytes wherever the checkout is: every
# path compiled in (panic messages, file!(), the C shims' and crates' debug
# lines, which the linker's build ID is computed over even after they are
# stripped) names the checkout /pace-remote and the crate sources /cargo,
# not this machine's folders. For the cargo build only: CFLAGS here are
# shell-quoted for the cc crate (CC_SHELL_ESCAPED_FLAGS), since a checkout
# path may hold a space, which CMake and FFmpeg's configure would not read.
reproducible_flags() {
  local cargo_home rustflags
  cargo_home="$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd)"
  rustflags="${CARGO_ENCODED_RUSTFLAGS:-$(printf '%s' "${RUSTFLAGS:-}" | tr -s ' ' '\037')}"
  rustflags="${rustflags:+$rustflags$'\x1f'}--remap-path-prefix=$root=/pace-remote"
  rustflags="$rustflags"$'\x1f'"--remap-path-prefix=$cargo_home=/cargo"
  export CARGO_ENCODED_RUSTFLAGS="$rustflags"
  unset RUSTFLAGS
  local map="'-ffile-prefix-map=$root=/pace-remote' '-ffile-prefix-map=$cargo_home=/cargo'"
  export CC_SHELL_ESCAPED_FLAGS=1 CFLAGS="${CFLAGS:+$CFLAGS }$map" CXXFLAGS="${CXXFLAGS:+$CXXFLAGS }$map"
}

# Gives every file and folder under $1 the commit's date, and the folders
# one mode whatever the umask was, so a package's listing is the same
# wherever it was built.
settle_tree() {
  find "$1" -type d -exec chmod 755 {} +
  [ -z "${SOURCE_DATE_EPOCH:-}" ] || find "$1" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
}

# A packaged build that trusts the test key must never leave the machine.
refuse_test_keys() {
  local program
  for program in "$@"; do
    if grep -q "PACE-REMOTE-TEST-KEYS-BUILD" "$program"; then
      die "$program was built with the test-keys feature: never package it"
    fi
  done
}

# Copies the programs from $1 to $2, without their debugging line tables:
# 490 MB becomes 110. The symbol table stays, so a crash still names its
# functions.
programs_into() {
  local from="$1" to="$2" program
  mkdir -p "$to"
  for program in "${programs[@]}"; do
    [ -x "$from/$program" ] || die "$from/$program is missing: build first (drop --no-build)"
    install -m755 "$from/$program" "$to/$program"
    "$strip_tool" --strip-debug "$to/$program"
  done
  refuse_test_keys "$to"/*
  # Beside them, where they look for it.
  local tailnet
  tailnet="$(tailnet_program desktop)" || exit 1
  [ -z "$tailnet" ] || install -m755 "$tailnet" "$to/pace-tailnet"
}

# The desktop entry, with the paceremote:// link handler, and the icon at
# every size the kit has, into $1 (a "share" folder).
desktop_into() {
  local share="$1" size
  install -Dm644 "$root/crates/pace-app/assets/pace-remote.desktop" \
    "$share/applications/pace-remote.desktop"
  for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 "$root/brand/icon/png/app-icon-$size.png" \
      "$share/icons/hicolor/${size}x${size}/apps/pace-remote.png"
  done
  install -Dm644 "$root/brand/icon/app-icon.svg" \
    "$share/icons/hicolor/scalable/apps/pace-remote.svg"
  # What software centers show (packaging/linux/com.paceremote.app.metainfo.xml),
  # dated by the commit like every other file here.
  local day
  day="$(date -u -d "@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y-%m-%d)"
  mkdir -p "$share/metainfo"
  sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$day/" \
    "$root/packaging/linux/com.paceremote.app.metainfo.xml" \
    > "$share/metainfo/com.paceremote.app.metainfo.xml"
  chmod 644 "$share/metainfo/com.paceremote.app.metainfo.xml"
}

# Lays the files out under $1 as a package installs them under /usr.
# $2 is the folder of built programs.
stage_usr() {
  local stage="$1" from="$2"
  rm -rf "$stage"
  programs_into "$from" "$stage/usr/bin"
  desktop_into "$stage/usr/share"
  # Names the host for KWin before Plasma 6.8, which opens its screen sharing
  # only to a program whose desktop entry asks (docs/linux.md, "Wayland").
  install -Dm644 "$root/packaging/linux/com.paceremote.host.desktop" \
    "$stage/usr/share/applications/com.paceremote.host.desktop"
  install -Dm644 "$root/packaging/linux/60-pace-remote-controllers.rules" \
    "$stage/usr/lib/udev/rules.d/60-pace-remote-controllers.rules"
  install -Dm644 "$root/packaging/linux/after-install.sh" "$stage/usr/share/pace-remote/after-install.sh"
  install -Dm644 "$root/packaging/linux/before-remove.sh" "$stage/usr/share/pace-remote/before-remove.sh"
  # The system service (docs/linux.md, "The System Service"): its units,
  # the owner's helper's unit, and the account it runs as. Installed and
  # not turned on, none of it runs: `pace share on --system`
  # turns it on, once, as an administrator.
  local unit
  for unit in pace-host-system.service pace-host-keeper.service pace-host-keeper.socket; do
    install -Dm644 "$root/packaging/linux/system/$unit" "$stage/usr/lib/systemd/system/$unit"
  done
  install -Dm644 "$root/packaging/linux/system/pace-host-helper.service" \
    "$stage/usr/lib/systemd/user/pace-host-helper.service"
  install -Dm644 "$root/packaging/linux/system/pace-remote.sysusers" \
    "$stage/usr/lib/sysusers.d/pace-remote.conf"
  # What the system's administrator prompt says for the host's steps.
  install -Dm644 "$root/packaging/linux/system/com.paceremote.host.policy" \
    "$stage/usr/share/polkit-1/actions/com.paceremote.host.policy"
}

done_with() {
  echo
  # In a container, the path as it is out there (PACE_OUTSIDE).
  local shown="$1"
  [ -z "${PACE_OUTSIDE:-}" ] || shown="$PACE_OUTSIDE${1#"$root"}"
  echo "Built $shown"
  echo "  $(du -h "$1" | cut -f1), sha256 $(sha256sum "$1" | cut -d' ' -f1)"
}

# --- Fedora -----------------------------------------------------------------

package_rpm() {
  local libs=(SDL3-devel ffmpeg-free-devel pipewire-devel)
  if [ "$deps" = 1 ]; then
    as_root
    if [ "$cross" = 0 ]; then
      dnf install -y --setopt=install_weak_deps=False \
        gcc gcc-c++ cmake pkgconf-pkg-config "${libs[@]}" vulkan-headers rpm-build binutils
    else
      # Clang and lld for the other processor (packaging/cross.sh), gcc
      # for the build scripts, which run here.
      dnf install -y --setopt=install_weak_deps=False \
        gcc gcc-c++ clang lld llvm cmake pkgconf-pkg-config vulkan-headers rpm-build binutils
      fedora_sysroot glibc-devel gcc gcc-c++ vulkan-headers "${libs[@]}"
    fi
  fi
  [ "$cross" = 0 ] || cross_env fedora
  need rpmbuild "dnf install rpm-build"
  local system work
  system="$(system)"
  work="$out/build/$system"
  [ "$cross" = 0 ] || work="$work-$arch"
  compile "$work/target" rpm
  stage_usr "$work/stage" "$(built_in "$work/target")"
  install -Dm644 "$root/LICENSE" "$work/stage/usr/share/licenses/pace-remote/LICENSE"
  install -Dm644 "$root/THIRD_PARTY_NOTICES.md" \
    "$work/stage/usr/share/licenses/pace-remote/THIRD_PARTY_NOTICES.md"
  rm -rf "$work/rpm"
  # A release's "-" would end an RPM version: "0.0.2-nightly.1" is written
  # "0.0.2~nightly.1", which also sorts before 0.0.2 as it should.
  # rpmbuild's own steps leave paths unquoted, so a checkout whose path
  # has a space builds through a link that has none.
  # The link goes in a folder of this account's own (mktemp -d makes it
  # 0700), never at a name in /tmp another account could take first.
  local at="$work" link_dir=""
  if [[ "$work" == *" "* ]]; then
    link_dir="$(mktemp -d "${TMPDIR:-/tmp}/pace-remote-rpm.XXXXXX")"
    at="$link_dir/work"
    ln -s "$work" "$at"
  fi
  local ok=0
  settle_tree "$work/stage"
  # The build host and time an .rpm records are made constant, and every
  # file's date the commit's (SOURCE_DATE_EPOCH, set above).
  rpmbuild -bb "$root/packaging/linux/pace-remote.spec" --target "$arch" \
    --define "_topdir $at/rpm" \
    --define "_buildhost reproducible" \
    --define "use_source_date_epoch_as_buildtime 1" \
    --define "clamp_mtime_to_source_date_epoch 1" \
    --define "pr_version ${version//-/\~}" \
    --define "pr_tailnet $([ -x "$work/stage/usr/bin/pace-tailnet" ] && echo 1 || echo 0)" \
    --define "pr_stage $at/stage" >"$work/rpmbuild.log" 2>&1 || ok=$?
  [ -z "$link_dir" ] || { rm -f "$at"; rmdir "$link_dir"; }
  [ "$ok" = 0 ] || { tail -n 30 "$work/rpmbuild.log" >&2; die "rpmbuild failed (the whole log: $work/rpmbuild.log)"; }
  local built file
  built="$(find "$work/rpm/RPMS" -name '*.rpm' | head -n1)"
  [ -n "$built" ] || die "rpmbuild wrote no package"
  file="$out/pace-remote-$version-$system-$arch.rpm"
  cp "$built" "$file"
  done_with "$file"
}

# --- Debian and Ubuntu ------------------------------------------------------

# The installed size in KiB as dpkg-gencontrol counts it: each file rounded
# up to a KiB, one for each folder and link. `du` would count the build
# machine's file system blocks, which differ from one machine to the next.
installed_size() {
  find "$1" -printf '%y %s\n' | awk '$1 == "f" { kib += int(($2 + 1023) / 1024); next } { kib += 1 } END { print kib }'
}

package_deb() {
  if [ "$deps" = 1 ]; then
    as_root
    export DEBIAN_FRONTEND=noninteractive
    # The libraries for the processor the package is for (apt_for).
    apt_add_arch
    apt-get update -qq
    # shellcheck disable=SC2046 # a list of package names, split into words on purpose
    apt-get install -y -qq --no-install-recommends \
      build-essential cmake pkg-config dpkg-dev ca-certificates $(apt_cross_tools) \
      $(apt_for libsdl3-dev libavcodec-dev libavutil-dev libvulkan-dev libpipewire-0.3-dev) >/dev/null
  fi
  [ "$cross" = 0 ] || cross_env debian
  need dpkg-deb
  need dpkg-shlibdeps "apt install dpkg-dev"
  local system work stage
  system="$(system)"
  work="$out/build/$system"
  [ "$cross" = 0 ] || work="$work-$arch"
  stage="$work/stage"
  compile "$work/target" deb
  stage_usr "$stage" "$(built_in "$work/target")"
  # Debian keeps a package's license in one "copyright" file.
  mkdir -p "$stage/usr/share/doc/pace-remote"
  {
    echo "Pace Remote is licensed under the Apache License 2.0, below."
    echo "The notices of everything it is built on follow in THIRD_PARTY_NOTICES.md.gz."
    echo
    cat "$root/LICENSE"
  } >"$stage/usr/share/doc/pace-remote/copyright"
  gzip -9n <"$root/THIRD_PARTY_NOTICES.md" >"$stage/usr/share/doc/pace-remote/THIRD_PARTY_NOTICES.md.gz"

  # What the programs link, as this release's package names: SDL3, FFmpeg's
  # libavcodec and libavutil, the C library.
  local shlibs
  mkdir -p "$work/shlibs/debian"
  printf 'Source: pace-remote\n\nPackage: pace-remote\nArchitecture: %s\n' "$deb_arch" \
    >"$work/shlibs/debian/control"
  shlibs="$(cd "$work/shlibs" && dpkg-shlibdeps -O "$stage"/usr/bin/* 2>/dev/null \
    | sed -n 's/^shlibs:Depends=//p')"
  [ -n "$shlibs" ] || die "dpkg-shlibdeps found no dependencies"

  # Cisco's OpenH264, for a computer with no NVIDIA GPU. Only Cisco's own
  # binary: libopenh264-cisco8 downloads it from Cisco (Ubuntu has it in
  # universe, Debian in contrib, which a person has to have turned on; apt
  # passes over a recommendation it cannot find). The distribution's own
  # libopenh264-8 is built from source and the host refuses it; where that
  # is all there is, `pace share openh264 install` (a button in the app)
  # fetches Cisco's, and after-install.sh says so.
  local recommends="libopenh264-cisco8, xdg-desktop-portal"

  mkdir -p "$stage/DEBIAN"
  cat >"$stage/DEBIAN/control" <<EOF
Package: pace-remote
Version: ${version//-/\~}-1~$system
Architecture: $deb_arch
Maintainer: Pace Remote <https://github.com/grpace/pace-remote>
Installed-Size: $(installed_size "$stage/usr")
Depends: $shlibs
Recommends: $recommends
Suggests: tailscale
Section: net
Priority: optional
Homepage: https://github.com/grpace/pace-remote
Description: Open your own computers from any of your devices: screen, terminal and files
 Pace Remote opens every computer you own from any of your devices: its
 screen, with sound, clipboard and game controllers; a terminal, where ssh,
 scp and rsync work with no keys to copy; and its files. Your devices reach
 each other over Tailscale (its app, or the one built into Pace Remote), the
 local network, or a port you open, and each computer lets in only the
 devices your fleet lists. There is no account to make and no server of ours.
 .
 This package holds the app (pace-remote), the host that shares this
 computer (pace-host), the viewer (pace-viewer) and the command line
 (pace). Sharing is off until you turn it on in the app, which starts the
 host as your own service. It also holds a system service, off until an
 administrator turns it on (pace share on --system), that
 starts with the computer and shows the sign-in and lock screens.
EOF
  cat >"$stage/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    sh /usr/share/pace-remote/after-install.sh
fi
EOF
  cat >"$stage/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = remove ]; then
    sh /usr/share/pace-remote/before-remove.sh
fi
EOF
  chmod 755 "$stage/DEBIAN/postinst" "$stage/DEBIAN/prerm"
  local file="$out/pace-remote-$version-$system-$deb_arch.deb"
  settle_tree "$stage"
  # dpkg-deb dates the archive by SOURCE_DATE_EPOCH and lists files in order.
  dpkg-deb --root-owner-group --build "$stage" "$file" >/dev/null
  done_with "$file"
}

# --- The rest ---------------------------------------------------------------

# Filled in by the files below, so each platform's steps sit together.
for part in cross libs appimage windows macos; do
  # shellcheck disable=SC1090
  [ -f "$root/packaging/$part.sh" ] && . "$root/packaging/$part.sh"
done

mkdir -p "$out"
# A release build finds out before the long build that it cannot be made.
if [ -n "${PACE_CHANNEL:-}" ]; then
  if [ "$kind" = windows ]; then tailnet_program windows; else tailnet_program desktop; fi >/dev/null || exit 1
fi
case "$kind" in
  rpm) package_rpm ;;
  deb) package_deb ;;
  *) declare -F "package_$kind" >/dev/null || die "$kind is not built yet"; "package_$kind" ;;
esac
