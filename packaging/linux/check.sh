#!/bin/sh
# Proves a built .rpm or .deb the way a person meets it: installs it on a
# clean system with the system's own package manager, uses what it
# installed, removes it, and looks for anything left behind.
#
# Run it as root in a throwaway container, never on a machine you keep:
#
#   scripts/package.sh check target/package/pace-remote-….rpm --in fedora:45
#
# It stops at the first thing that is wrong. A container has no service
# manager, no udev and no desktop, so what needs those (the service
# actually starting, the rule taking effect, a window opening) is not
# proven here; docs/verification.md lists it.
set -eu

package="$1"
[ "$(id -u)" = 0 ] || { echo "check: run this in a container, as root" >&2; exit 1; }
say() { printf '\n== %s\n' "$*"; }
fail() { echo "check: FAILED: $*" >&2; exit 1; }

# The check's own tools, which a minimal container image can lack.
if ! command -v runuser >/dev/null 2>&1 || ! command -v useradd >/dev/null 2>&1; then
  if command -v dnf >/dev/null 2>&1; then dnf install -y util-linux shadow-utils >/dev/null 2>&1; fi
fi
# appstreamcli, to validate the metainfo with the system's own version of it.
if command -v dnf >/dev/null 2>&1; then
  dnf install -y appstream >/dev/null 2>&1 || true
elif command -v apt-get >/dev/null 2>&1; then
  apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq appstream >/dev/null 2>&1 || true
fi

# Every path that names the product, before and after.
ours() { find / -xdev \( -path /proc -o -path /sys -o -path /dev -o -path "$(dirname "$package")" \) -prune \
    -o \( -iname '*pace-remote*' -o -iname '*paceremote*' -o -name 'pace' -o -name 'pace-*' \) -print 2>/dev/null | sort; }
before="$(ours)"

say "Install"
case "$package" in
  *.rpm)
    dnf install -y "$package" >/tmp/install.log 2>&1 || { tail -n 30 /tmp/install.log; fail "dnf install"; }
    grep -E "^ (pace-remote|openh264|SDL3|libavcodec|libavutil|pipewire-libs)" /tmp/install.log || true
    rpm -q pace-remote
    rpm -V pace-remote || fail "rpm -V: installed files differ from the package"
    echo "requires:"; rpm -qR pace-remote | sed 's/^/  /'
    ;;
  *.deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y "$package" >/tmp/install.log 2>&1 || { tail -n 30 /tmp/install.log; fail "apt install"; }
    dpkg -s pace-remote | grep -E '^(Status|Version|Depends|Recommends)'
    ;;
  *) fail "not a .rpm or .deb: $package" ;;
esac

say "Files"
for file in /usr/bin/pace-remote /usr/bin/pace /usr/bin/pace-host /usr/bin/pace-viewer \
    /usr/share/applications/pace-remote.desktop \
    /usr/share/applications/com.paceremote.host.desktop \
    /usr/share/icons/hicolor/256x256/apps/pace-remote.png \
    /usr/share/icons/hicolor/scalable/apps/pace-remote.svg \
    /usr/lib/udev/rules.d/60-pace-remote-controllers.rules \
    /usr/share/pace-remote/after-install.sh /usr/share/pace-remote/before-remove.sh \
    /usr/lib/systemd/system/pace-host-system.service \
    /usr/lib/systemd/system/pace-host-keeper.service \
    /usr/lib/systemd/system/pace-host-keeper.socket \
    /usr/lib/systemd/user/pace-host-helper.service \
    /usr/lib/sysusers.d/pace-remote.conf \
    /usr/share/metainfo/com.paceremote.app.metainfo.xml; do
  [ -e "$file" ] || fail "$file is missing"
  ls -l "$file"
done
grep -q '^Exec=pace-remote -- %u$' /usr/share/applications/pace-remote.desktop || fail "the desktop entry's Exec"
if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate /usr/share/applications/pace-remote.desktop \
    /usr/share/applications/com.paceremote.host.desktop || fail "desktop-file-validate"
  echo "desktop-file-validate: ok"
fi
# What software centers read. The screenshots' addresses are not fetched:
# the check has no network to trust.
if command -v appstreamcli >/dev/null 2>&1; then
  appstreamcli validate --no-net --pedantic /usr/share/metainfo/com.paceremote.app.metainfo.xml \
    || fail "appstreamcli validate"
fi

say "Every library the programs link is installed"
for program in pace-remote pace pace-host pace-viewer; do
  if ldd "/usr/bin/$program" | grep "not found"; then fail "$program misses a library"; fi
  echo "$program: $(ldd "/usr/bin/$program" | grep -cv 'not found') libraries, none missing"
done
ldd /usr/bin/pace-viewer | grep -E 'SDL3|avcodec|avutil' | sed 's/ (0x.*//'

say "The programs run"
for program in pace-remote pace pace-host pace-viewer; do
  printf '%s --version: ' "$program"; "$program" --version || fail "$program --version"
  "$program" --help >/dev/null || fail "$program --help"
done

# As a person, not root: a home folder of their own.
useradd -m tester 2>/dev/null || true
as() { runuser -u tester -- env HOME=/home/tester XDG_RUNTIME_DIR=/tmp/tester-run "$@"; }
mkdir -p /tmp/tester-run && chown tester /tmp/tester-run && chmod 700 /tmp/tester-run

say "pace-host doctor (no desktop, no Tailscale here: it should say so, not crash)"
as pace-host doctor >/tmp/doctor.log 2>&1 && code=0 || code=$?
cat /tmp/doctor.log
[ "$code" -le 1 ] || fail "doctor ended with $code"
grep -qi 'tailscale' /tmp/doctor.log || fail "doctor said nothing about Tailscale"

say "Updates step aside for the package manager"
as pace-host update --check 2>&1 | tee /tmp/update.log
grep -q "package" /tmp/update.log || fail "update --check does not say a package manager updates this copy"
if as pace-host update >/tmp/update2.log 2>&1; then fail "pace-host update did not refuse"; fi
cat /tmp/update2.log

say "Cisco's OpenH264, downloaded from Cisco by the person"
as pace-host openh264 status
if as pace-host openh264 install; then
  as pace-host openh264 status | grep '^Downloaded' >/dev/null || fail "openh264 status after install"
  as pace-host doctor 2>&1 | grep -i -A1 'software encoder' || true
else
  echo "(no network to Cisco from here: the download was not tried)"
fi

say "Sharing turned on, as the app does it (the service manager is missing here, so only the file)"
as pace-host service install >/tmp/service.log 2>&1 || true
tail -n 3 /tmp/service.log
unit=/home/tester/.config/systemd/user/pace-host.service
[ -f "$unit" ] || fail "service install wrote no unit"
grep '^ExecStart' "$unit"

say "Remove"
case "$package" in
  *.rpm) dnf remove -y pace-remote >/tmp/remove.log 2>&1 || { tail -n 30 /tmp/remove.log; fail "dnf remove"; } ;;
  *.deb) apt-get purge -y pace-remote >/tmp/remove.log 2>&1 || { tail -n 30 /tmp/remove.log; fail "apt purge"; } ;;
esac
grep "Pace Remote:" /tmp/remove.log || fail "the removal did not stop the person's service"
[ ! -e "$unit" ] || fail "$unit is still there"

say "What is left"
after="$(ours)"
left="$(printf '%s\n' "$after" | grep -vxF "$before" || true)"
# The person's own folder stays on purpose: keys, the fleet, settings, and
# the OpenH264 they downloaded.
unexpected="$(printf '%s\n' "$left" | grep -v '^/home/tester/.local/share/pace-remote' | grep -v '^$' || true)"
printf '%s\n' "$left" | sed 's/^/  left: /'
[ -z "$unexpected" ] || fail "left behind outside the person's data folder: $unexpected"
for program in pace-remote pace pace-host pace-viewer; do
  [ ! -e "/usr/bin/$program" ] || fail "/usr/bin/$program is still there"
done
echo
echo "check: PASSED for $(basename "$package")"
