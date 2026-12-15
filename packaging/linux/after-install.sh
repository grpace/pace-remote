#!/bin/sh
# Runs as root after the package's files are in place, on a first install,
# an upgrade and a reinstall. Shared by the .rpm and the .deb (scripts/package.sh).
# `after-install.sh without-openh264-note` skips the note at its end; the
# .rpm runs that from %post and the note alone (`openh264-note`) from
# %posttrans. Every step is allowed to fail: a container or a chroot has no udev and no
# service manager, and the package is still installed.

step="${1:-}"

# The rule for the controllers a host makes takes effect now, not at the
# next boot. It gives nobody /dev/uinput or /dev/uhid: an administrator
# turns that on (`sudo pace share controllers on`, docs/linux.md).
if [ "$step" != openh264-note ] && command -v udevadm >/dev/null 2>&1 && [ -d /run/udev ]; then
    udevadm control --reload >/dev/null 2>&1 || :
fi

# The account the system service runs as (off until an administrator
# turns the service on), and the new units, known to the service manager.
if [ "$step" != openh264-note ] && [ -d /run/systemd/system ]; then
    if command -v systemd-sysusers >/dev/null 2>&1; then
        systemd-sysusers /usr/lib/sysusers.d/pace-remote.conf >/dev/null 2>&1 || :
    fi
    # The group the service's unit runs with. systemd makes it on every
    # system it runs; made here only where something left it out, since a
    # second line for it in a sysusers file clashes with the system's own.
    getent group render >/dev/null 2>&1 || groupadd -r render >/dev/null 2>&1 || :
    systemctl daemon-reload >/dev/null 2>&1 || :
    # A system service that is running still runs the old program after an
    # upgrade or a reinstall: start it, and its root helper, on the new
    # one. Neither is started if it was not running.
    systemctl try-restart pace-host-keeper.service pace-host-system.service \
        >/dev/null 2>&1 || :
fi

# Hosts that are running as a person's service still run the old program
# after an upgrade or a reinstall. Start them again on the new one.
# Nothing is started that was not running, so on a first install this
# does nothing.
if [ "$step" != openh264-note ] && [ -d /run/systemd/system ]; then
    # Who has a service manager running is asked of the system's, not
    # read from a folder that is the account's own.
    for runtime in /run/user/*; do
        uid="${runtime##*/}"
        systemctl is-active --quiet "user@$uid.service" 2>/dev/null || continue
        user="$(id -nu "$uid" 2>/dev/null)" || continue
        # One at a time: asked for both at once, a unit this account does
        # not have keeps the other from being restarted.
        for unit in pace-host.service pace-host-helper.service; do
            systemctl --user --machine="$user@.host" try-restart "$unit" \
                >/dev/null 2>&1 || :
        done
    done
fi
# Software H.264 comes only from a library Cisco distributed, which no
# package may carry. Where the system has none the host admits (Debian's
# own libopenh264-8 is built from source), say in three lines how to get it:
# without it only a computer whose GPU encodes (NVIDIA, or AMD or Intel
# through VA-API) can share its screen.
#
# The .rpm asks for this note apart, once its whole transaction is done
# (%posttrans): during it, the RPM database does not yet list the openh264
# package installed beside this one, and the host would refuse a library
# it admits a moment later.
[ "$step" = without-openh264-note ] && exit 0
if [ -x /usr/bin/pace-host ] \
    && ! /usr/bin/pace-host openh264 status 2>/dev/null | grep -q '^Admitted:'; then
    echo "Pace Remote: to share this computer's screen without a GPU encoder, get Cisco's"
    echo "OpenH264: choose Get OpenH264 From Cisco in the app (This Computer), or run"
    echo "'pace share openh264 install' as yourself. It downloads from Cisco; no root needed."
fi
exit 0
