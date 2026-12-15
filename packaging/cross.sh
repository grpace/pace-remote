# shellcheck shell=bash disable=SC2154,SC2034 # settings shared with scripts/package.sh
# Building a Linux package for another processor (--arch): part of
# scripts/package.sh, which reads this file.
#
# The programs are cross-compiled, never emulated: Rust and C are compiled
# for ARCH on this machine, and linked against the libraries of the system
# the package is for, built by that system for ARCH. So a package made here
# links the same SDL3, FFmpeg and C library as one made on that system's
# own ARM computer. It runs in a container of that system (--in), where the
# libraries can be installed as root without touching this machine:
#
#   Debian, Ubuntu  apt's multiarch: the :arm64 libraries beside the
#                   system's own, and Debian's cross compiler
#                   (crossbuild-essential-arm64). Ubuntu keeps ARM in a
#                   second archive, ports.ubuntu.com.
#   Fedora          a second root folder of Fedora's own aarch64 packages
#                   (dnf --forcearch, scriptlets not run), compiled
#                   against and linked with clang and lld, which build for
#                   any processor.
#
# What cannot be done here is running the result: that needs an aarch64
# computer, or qemu-user's emulator, which `scripts/package.sh check` uses
# when the system has it registered.

# apt_add_arch: with --deps, lets apt install the other processor's
# libraries.
apt_add_arch() {
  [ "$cross" = 1 ] || return 0
  [ "$host_arch" = x86_64 ] || die "a Debian or Ubuntu package for $arch is cross-compiled from x86_64"
  dpkg --add-architecture "$deb_arch"
  local id codename
  # shellcheck disable=SC1091
  id="$(. /etc/os-release && echo "$ID")"
  # shellcheck disable=SC1091
  codename="$(. /etc/os-release && echo "$VERSION_CODENAME")"
  [ "$id" = ubuntu ] || return 0
  # Ubuntu's archive holds x86 only; every other processor is on ports.
  if [ -f /etc/apt/sources.list.d/ubuntu.sources ]; then
    grep -q '^Architectures:' /etc/apt/sources.list.d/ubuntu.sources \
      || sed -i '/^Types:/a Architectures: amd64' /etc/apt/sources.list.d/ubuntu.sources
    cat >/etc/apt/sources.list.d/ubuntu-ports.sources <<EOF
Types: deb
URIs: http://ports.ubuntu.com/ubuntu-ports
Suites: $codename $codename-updates $codename-security
Components: main universe
Architectures: $deb_arch
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
EOF
  else
    sed -i 's/^deb http/deb [arch=amd64] http/' /etc/apt/sources.list
    local suite
    for suite in "$codename" "$codename-updates" "$codename-security"; do
      echo "deb [arch=$deb_arch] http://ports.ubuntu.com/ubuntu-ports $suite main universe"
    done >/etc/apt/sources.list.d/ubuntu-ports.list
  fi
}

# apt_for PACKAGE...: the packages, for the processor the package is for.
apt_for() {
  local package
  for package in "$@"; do
    if [ "$cross" = 1 ]; then echo "$package:$deb_arch"; else echo "$package"; fi
  done
}

# apt_cross_tools: Debian's compiler for the other processor, when it is one.
apt_cross_tools() {
  [ "$cross" = 0 ] || echo "crossbuild-essential-$deb_arch"
}

# Fedora's aarch64 packages are unpacked here, at a path with no space
# (the C compiler's flags cannot carry one), inside the container.
fedora_sysroot_dir=/opt/pace-remote-sysroot

# fedora_sysroot PACKAGE...: with --deps, Fedora's own packages for ARCH,
# unpacked into a root folder of their own. Their scriptlets are not run
# (they are programs for the other processor); nothing here needs them.
# Kept under target/package/sysroot, so a second build skips the download.
fedora_sysroot() {
  as_root
  local keep releasever
  releasever="$(. /etc/os-release && echo "$VERSION_ID")"
  keep="$out/sysroot/fedora$releasever-$arch"
  # Made whole or made again: a half-made one is not kept.
  [ -f "$keep/.made" ] || rm -rf "$keep"
  # The top-level links Fedora's filesystem package lays down (/lib64 and
  # the rest lead into /usr), made first: without its scriptlets, a
  # package that comes before it would make them folders.
  mkdir -p "$keep/usr/bin" "$keep/usr/sbin" "$keep/usr/lib" "$keep/usr/lib64"
  local top
  for top in bin sbin lib lib64; do
    [ -e "$keep/$top" ] || ln -s "usr/$top" "$keep/$top"
  done
  ln -sfn "$keep" "$fedora_sysroot_dir"
  dnf install -y -q --installroot="$fedora_sysroot_dir" --forcearch="$arch" --use-host-config \
    --releasever="$releasever" --setopt=install_weak_deps=False --setopt=tsflags=noscripts \
    "$@" >"$out/sysroot/fedora$releasever-$arch.log" 2>&1 \
    || { tail -n 20 "$out/sysroot/fedora$releasever-$arch.log" >&2; die "Fedora's $arch packages could not be installed into $keep"; }
  touch "$keep/.made"
}

# cross_env debian|fedora: points cargo, the C compiler and pkg-config at
# the other processor, and the tools that read and strip the programs.
cross_env() {
  local triple gnu ar var
  triple="$(rust_target)"
  var="$(echo "$triple" | tr 'a-z-' 'A-Z_')"
  gnu="$arch-linux-gnu"
  case "$1" in
    debian)
      need "$gnu-gcc" "apt install crossbuild-essential-$deb_arch"
      ar="$gnu-ar"
      strip_tool="$gnu-strip"
      objdump_tool="$gnu-objdump"
      export PKG_CONFIG_LIBDIR="/usr/lib/$gnu/pkgconfig:/usr/share/pkgconfig"
      # dpkg-shlibdeps looks for the libraries of this processor.
      export DEB_HOST_ARCH="$deb_arch"
      ;;
    fedora)
      [ -d "$fedora_sysroot_dir/usr/lib64" ] \
        || die "a Fedora package for $arch is cross-compiled in a container of Fedora: add --in fedora:<release>"
      need clang "dnf install clang lld llvm"
      need ld.lld "dnf install lld"
      need llvm-strip "dnf install llvm"
      # Compilers by the names Debian's cross compilers have, so the rest
      # is the same for both: clang for ARCH against Fedora's ARCH root.
      local tool
      for tool in gcc g++; do
        cat >"/usr/local/bin/$gnu-$tool" <<EOF
#!/bin/sh
exec $([ "$tool" = gcc ] && echo clang || echo clang++) --target=$arch-redhat-linux --sysroot=$fedora_sysroot_dir -fuse-ld=lld -Wno-unused-command-line-argument "\$@"
EOF
        chmod 755 "/usr/local/bin/$gnu-$tool"
      done
      ar=llvm-ar
      strip_tool=llvm-strip
      objdump_tool=llvm-objdump
      export PKG_CONFIG_SYSROOT_DIR="$fedora_sysroot_dir"
      export PKG_CONFIG_LIBDIR="$fedora_sysroot_dir/usr/lib64/pkgconfig:$fedora_sysroot_dir/usr/share/pkgconfig"
      ;;
  esac
  export "CARGO_TARGET_${var}_LINKER=$gnu-gcc"
  export "CC_${triple//-/_}=$gnu-gcc" "CXX_${triple//-/_}=$gnu-g++" "AR_${triple//-/_}=$ar"
  export PKG_CONFIG_ALLOW_CROSS=1
  if command -v rustup >/dev/null 2>&1; then
    rustup target add "$triple" >/dev/null 2>&1 || die "rustup could not add the $triple target"
  fi
}

# For the libraries the AppImage builds from source (packaging/libs.sh).

# cmake_cross: SDL3's cmake options for the other processor.
cmake_cross() {
  [ "$cross" = 1 ] || return 0
  echo "-DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=$arch"
  echo "-DCMAKE_C_COMPILER=$arch-linux-gnu-gcc -DCMAKE_CXX_COMPILER=$arch-linux-gnu-g++"
}

# ffmpeg_cross: FFmpeg's configure options for the other processor.
ffmpeg_cross() {
  [ "$cross" = 1 ] || return 0
  echo "--enable-cross-compile --target-os=linux --arch=$arch --cross-prefix=$arch-linux-gnu- --pkg-config=pkg-config"
}

# meson_cross WORK: writes meson's description of the other processor into
# WORK, and prints the file, for libdrm's --cross-file.
meson_cross() {
  cat >"$1/meson-$arch.ini" <<EOF
[binaries]
c = '$arch-linux-gnu-gcc'
ar = '$arch-linux-gnu-ar'
strip = '$arch-linux-gnu-strip'
pkg-config = 'pkg-config'

[host_machine]
system = 'linux'
cpu_family = '$arch'
cpu = '$arch'
endian = 'little'
EOF
  echo "$1/meson-$arch.ini"
}

# configure_cross: libva's configure option for the other processor.
configure_cross() {
  [ "$cross" = 0 ] || echo "--host=$arch-linux-gnu"
}
