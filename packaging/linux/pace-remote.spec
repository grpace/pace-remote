# The Fedora package. It is built from programs that are already compiled:
# scripts/package.sh builds them, lays the files out as they are installed
# (the "stage"), and calls rpmbuild with the definitions below. Nothing is
# compiled here, so this file only says what the package is, what it needs
# and what it runs when it is installed and removed.
#
#   pr_version   the package's version (a release's "-" written as "~")
#   pr_stage     the staged files, as a root folder
#   pr_scripts   packaging/linux

Name:           pace-remote
Version:        %{pr_version}
Release:        1%{?dist}
Summary:        Open your own computers from any of your devices: screen, terminal and files
License:        Apache-2.0
URL:            https://github.com/grpace/pace-remote

# The programs are stripped by scripts/package.sh, which keeps their line
# tables, so a crash still names its place: no separate debug package.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

# rpmbuild reads the programs and adds what they link: SDL3, FFmpeg's
# libavcodec and libavutil (Fedora's LGPL build, or RPM Fusion's in its
# place), and the C library. What the host only opens at run time is
# named here.
#
# Cisco's OpenH264, from the fedora-cisco-openh264 repository Fedora turns
# on by default: the host's encoder on a computer whose GPU cannot encode, and,
# with Fedora's ffmpeg-free, the viewer's only H.264 decoder. Required,
# not recommended: Fedora Workstation ships noopenh264, an empty stand-in
# that openh264 replaces, and dnf leaves a recommendation out rather than
# replace an installed package, which left both the host and the viewer
# without H.264.
Requires:       openh264
# before-remove.sh acts as each account, not as root, in that account's
# folder: setpriv (or runuser).
Requires(preun): util-linux
# Sound, and the screen of a Wayland desktop.
Recommends:     pipewire-libs
Recommends:     xdg-desktop-portal
# The recommended way your devices reach this one; the local network and
# the Tailscale node built into Pace Remote work without it.
Suggests:       tailscale

%description
Pace Remote opens every computer you own from any of your devices: its
screen, with sound, clipboard and game controllers; a terminal, where ssh,
scp and rsync work with no keys to copy; and its files. Your devices reach
each other over Tailscale (its app, or the one built into Pace Remote), the
local network, or a port you open, and each computer lets in only the
devices your fleet lists. There is no account to make and no server of ours.

This package holds the app (pace-remote), the host that shares this
computer (pace-host), the viewer (pace-viewer) and the command line
(pace). Sharing is off until you turn it on in the app, which starts the
host as your own service. It also holds a system service, off until an
administrator turns it on (pace share on --system), that
starts with the computer and shows the sign-in and lock screens.

%install
cp -a "%{pr_stage}/." "%{buildroot}/"

%post
sh %{_datadir}/pace-remote/after-install.sh without-openh264-note

# Once the whole transaction is in, openh264 among it.
%posttrans
sh %{_datadir}/pace-remote/after-install.sh openh264-note

%preun
if [ "$1" -eq 0 ]; then
    sh %{_datadir}/pace-remote/before-remove.sh
fi

%files
%dir %{_datadir}/licenses/pace-remote
%license %{_datadir}/licenses/pace-remote/LICENSE
%license %{_datadir}/licenses/pace-remote/THIRD_PARTY_NOTICES.md
%{_bindir}/pace-remote
%{_bindir}/pace
%{_bindir}/pace-host
%{_bindir}/pace-viewer
%if 0%{?pr_tailnet}
%{_bindir}/pace-tailnet
%endif
%{_datadir}/applications/pace-remote.desktop
%{_datadir}/applications/com.paceremote.host.desktop
%{_datadir}/icons/hicolor/*/apps/pace-remote.*
%{_datadir}/metainfo/com.paceremote.app.metainfo.xml
%dir %{_datadir}/pace-remote
%{_datadir}/pace-remote/after-install.sh
%{_datadir}/pace-remote/before-remove.sh
%{_prefix}/lib/udev/rules.d/60-pace-remote-controllers.rules
# The system service: off until `pace share on --system`.
%{_prefix}/lib/systemd/system/pace-host-system.service
%{_prefix}/lib/systemd/system/pace-host-keeper.service
%{_prefix}/lib/systemd/system/pace-host-keeper.socket
%{_prefix}/lib/systemd/user/pace-host-helper.service
%{_prefix}/lib/sysusers.d/pace-remote.conf
%{_datadir}/polkit-1/actions/com.paceremote.host.policy
