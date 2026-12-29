## What's New in ${VERSION}

**SSH commands start at once**

- From Linux and a Mac, commands to the same computer share one connection. After the first, `ssh`, `scp`, `rsync`, Git and `pace ssh` start with no wait to connect, and a script or an AI agent can run dozens at a time.
- The connection closes after five minutes unused. Both computers need ${VERSION}; with an older one, SSH works as before. [How it works](https://github.com/grpace/pace-remote/blob/main/docs/using.md#ssh).

**Better control of a KDE desktop on Wayland**

- Two-finger scrolling from a phone or tablet, and a mouse wheel from another computer, moved about a tenth as far as they should. Scrolling now follows your fingers, smoothly.
- With more than one monitor, the pointer could vanish near the edge between two of them. It stays in sight. This also applies to other Wayland desktops.
- Both fixes are in the computer you control: update that one.

**Fixed**

- An SSH command canceled while it was not reading its input kept running on the other computer.
- A device turned away over SSH is told why in plain words, also by `scp` and Git.

**Security**

- Updates for published advisories in the SSH server (GHSA-h769-3ghw-f874: a stranger who could reach its port could use up processor time before logging in), the Linux message bus library (RUSTSEC-2026-0740, RUSTSEC-2026-0741) and the built-in Tailscale (GO-2026-7051).

## Install

| Your device | Get it |
|---|---|
| Fedora 45 | `pace-remote-${VERSION}-fedora45-x86_64.rpm` (`…-aarch64.rpm` on ARM): `sudo dnf install ./pace-remote-*.rpm` |
| Debian 13, Ubuntu 26.04 | `pace-remote-${VERSION}-debian13-amd64.deb` or `…-ubuntu26.04-amd64.deb` (`…-arm64.deb` on ARM): `sudo apt install ./pace-remote-*.deb` |
| Any other Linux | `pace-remote-${VERSION}-linux-x86_64.AppImage` (`…-linux-aarch64.AppImage` on ARM): `chmod +x` it and run it |
| Windows 11 | `pace-remote-${VERSION}-windows-x86_64-setup.exe` ([unsigned installer](https://github.com/grpace/pace-remote/blob/main/docs/windows.md#install)) |
| Mac | `pace-remote-${VERSION}-macos-arm64.dmg` for Apple silicon (`…-macos-x86_64.dmg` for Intel, not yet run on Intel hardware), signed with Developer ID and notarized by Apple: drag it to Applications |
| Android | `pace-remote-${VERSION}-android.apk`. Install over your current APK to keep your pairing |
| iPhone and iPad | **[Get it on the App Store](https://apps.apple.com/app/pace-remote/id6847438042)** |

Then pair your devices: [Getting Started](https://github.com/grpace/pace-remote/blob/main/docs/getting-started.md).
