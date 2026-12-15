#!/bin/sh
# Runs as root before the package's files are removed for good (not on an
# upgrade). Shared by the .rpm and the .deb (scripts/package.sh).
#
# A person turns sharing on from the app, which writes a service for that
# person alone: ~/.config/systemd/user/pace-host.service, running
# /usr/bin/pace-host. Removing the package must stop that host: a program
# that was removed must not go on sharing a screen from memory until the
# next sign-out. So that one file is stopped and removed, for each person
# who has it, and only when it runs this package's program. Nothing else
# in anyone's home folder is touched: keys, the fleet and settings stay
# (docs/uninstall.md says where they are).
#
# Root itself looks at nothing in a home folder and removes nothing
# there. Every path under one is its account's to point wherever it
# likes (a link in place of a folder, a unit file written to be found),
# and root following it would delete, as root, whatever it led to. Each
# account's own file is looked for and removed as that account, which
# can do nothing there it could not do by itself.

program=/usr/bin/pace-host

# The system service first, if an administrator turned it on: stopped and
# turned off, and this computer's host key given back to the account it
# was installed for (the service held it in /var/lib/pace-remote, which
# goes with it). The program does it, while it is still here.
if [ -f /etc/pace-remote/system.json ] && [ -x "$program" ]; then
    "$program" service uninstall || :
fi

# The rule `pace share controllers on` wrote, which gives the person at
# the computer /dev/uinput and /dev/uhid: it goes with the program.
rule=/etc/udev/rules.d/60-pace-remote-seat.rules
if [ -f "$rule" ] && [ ! -L "$rule" ]; then
    rm -f "$rule"
    command -v udevadm >/dev/null 2>&1 && udevadm control --reload >/dev/null 2>&1 || :
fi

# What runs as each account: its kept shells, which a process of their
# own holds so that they outlive the host and must not outlive the
# package (the program ends them, and that process, while it is still
# here); then its own unit, if it runs this package's program, stopped,
# turned off and removed.
as_the_account='
unit=pace-host.service
program=/usr/bin/pace-host
dir="$HOME/.config/systemd/user"
file="$dir/$unit"
XDG_RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR
[ -x "$program" ] && "$program" shells --end >/dev/null 2>&1
[ -f "$file" ] || exit 0
grep -q "^ExecStart=\"\\{0,1\\}$program[\" ]" "$file" || exit 0
manager=no
[ -S "$XDG_RUNTIME_DIR/systemd/private" ] && manager=yes
[ "$manager" = yes ] && systemctl --user disable --now "$unit" >/dev/null 2>&1
rm -f "$file" "$dir/default.target.wants/$unit"
[ "$manager" = yes ] && systemctl --user daemon-reload >/dev/null 2>&1
echo "Pace Remote: stopped sharing for $(id -un) and removed $file"
exit 0
'

# With the account's own user, group and groups, and nothing of root's
# environment: setpriv, or runuser where there is no setpriv (both come
# with util-linux).
if command -v setpriv >/dev/null 2>&1; then
    how=setpriv
elif command -v runuser >/dev/null 2>&1; then
    how=runuser
else
    echo "Pace Remote: neither setpriv nor runuser is here, so nobody's own sharing" \
        "service was looked for. As each person who shares this computer:" \
        "systemctl --user disable --now pace-host.service"
    exit 0
fi

getent passwd 2>/dev/null | while IFS=: read -r user _ uid gid _ home _; do
    # Accounts with no home folder of their own have no such file.
    case "$home" in
        "" | / | /dev/null | /nonexistent | /proc | /proc/* | /sys | /sys/*) continue ;;
    esac
    case "$uid$gid" in
        "" | *[!0-9]*) continue ;;
    esac
    if [ "$how" = setpriv ]; then
        setpriv --reuid="$uid" --regid="$gid" --init-groups --reset-env \
            /bin/sh -c "$as_the_account" </dev/null || :
    else
        runuser -u "$user" -- /usr/bin/env -i HOME="$home" USER="$user" LOGNAME="$user" \
            PATH=/usr/bin:/bin /bin/sh -c "$as_the_account" </dev/null || :
    fi
done
exit 0
