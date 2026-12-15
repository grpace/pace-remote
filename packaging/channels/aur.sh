#!/usr/bin/env bash
# The AUR package pace-remote-bin, for a stable release: its PKGBUILD and
# .SRCINFO, written into a folder (the AUR package's git checkout, or any
# folder to look at).
#
#   packaging/channels/aur.sh VERSION APPIMAGE OUT
#
# VERSION is the release's (0.1.0), APPIMAGE the release's
# pace-remote-VERSION-linux-x86_64.AppImage (only its SHA-256 is read), OUT
# the folder. The package installs the AppImage's programs unpacked into
# /opt/pace-remote, with links in /usr/bin, the desktop entry, the icons
# and the controller rule: no FUSE needed, and the AUR helper updates it.
# The release workflow (.github/workflows/channels.yml) runs it on each
# stable release and pushes the result; packaging/README.md, "Release
# Channels".
set -euo pipefail

# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/../../scripts/common.sh"
help_asked "$@"
[ $# -eq 3 ] || { usage >&2; exit 2; }
version="$1" appimage="$2" out="$3"
repo="${PACE_REPO:-grpace/pace-remote}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "$version is not a stable version"
[ -f "$appimage" ] || die "no file at $appimage"
sum="$(sha256sum "$appimage" | cut -d' ' -f1)"
mkdir -p "$out"
file="pace-remote-$version-linux-x86_64.AppImage"
url="https://github.com/$repo/releases/download/v\${pkgver}/pace-remote-\${pkgver}-linux-x86_64.AppImage"

cat >"$out/PKGBUILD" <<EOF
# Maintainer: Pace Remote <https://github.com/$repo>
# Written by packaging/channels/aur.sh in Pace Remote's repository, on
# each stable release: change that script, not this file.
pkgname=pace-remote-bin
pkgver=$version
pkgrel=1
pkgdesc="Open your own computers from any of your devices: screen, terminal and files"
arch=(x86_64)
url="https://github.com/$repo"
license=(Apache-2.0)
depends=(glibc hicolor-icon-theme)
optdepends=('tailscale: reach your computers over your tailnet with the Tailscale app')
provides=(pace-remote)
conflicts=(pace-remote)
options=(!strip !debug)
source=("$file::$url")
noextract=("$file")
sha256sums=('$sum')

prepare() {
  chmod +x "$file"
  rm -rf squashfs-root
  ./"$file" --appimage-extract >/dev/null
}

package() {
  install -d "\$pkgdir/opt/pace-remote" "\$pkgdir/usr/bin"
  cp -a squashfs-root/usr "\$pkgdir/opt/pace-remote/"
  for program in pace-remote pace pace-host pace-viewer; do
    ln -s "/opt/pace-remote/usr/bin/\$program" "\$pkgdir/usr/bin/\$program"
  done
  [ ! -e squashfs-root/usr/bin/pace-tailnet ] \\
    || ln -s /opt/pace-remote/usr/bin/pace-tailnet "\$pkgdir/usr/bin/pace-tailnet"
  install -Dm644 squashfs-root/usr/share/applications/pace-remote.desktop \\
    "\$pkgdir/usr/share/applications/pace-remote.desktop"
  install -Dm644 squashfs-root/usr/share/applications/com.paceremote.host.desktop \\
    "\$pkgdir/usr/share/applications/com.paceremote.host.desktop"
  cp -a squashfs-root/usr/share/icons "\$pkgdir/usr/share/"
  install -Dm644 squashfs-root/usr/share/metainfo/com.paceremote.app.metainfo.xml \\
    "\$pkgdir/usr/share/metainfo/com.paceremote.app.metainfo.xml"
  install -Dm644 squashfs-root/usr/share/pace-remote/60-pace-remote-controllers.rules \\
    "\$pkgdir/usr/lib/udev/rules.d/60-pace-remote-controllers.rules"
  install -Dm644 squashfs-root/usr/share/licenses/pace-remote/LICENSE \\
    "\$pkgdir/usr/share/licenses/\$pkgname/LICENSE"
}
EOF

cat >"$out/.SRCINFO" <<EOF
pkgbase = pace-remote-bin
	pkgdesc = Open your own computers from any of your devices: screen, terminal and files
	pkgver = $version
	pkgrel = 1
	url = https://github.com/$repo
	arch = x86_64
	license = Apache-2.0
	depends = glibc
	depends = hicolor-icon-theme
	optdepends = tailscale: reach your computers over your tailnet with the Tailscale app
	provides = pace-remote
	conflicts = pace-remote
	noextract = $file
	options = !strip
	options = !debug
	source = $file::https://github.com/$repo/releases/download/v$version/$file
	sha256sums = $sum

pkgname = pace-remote-bin
EOF
echo "wrote $out/PKGBUILD and $out/.SRCINFO for $version"
