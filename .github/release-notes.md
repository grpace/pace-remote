## What's New in ${VERSION}

**A computer that opens nothing**

- A computer in your fleet can be **Host Only**: your devices open its screen, terminal and files as before, and it can't open theirs or change your fleet. It suits a family PC, a shop's counter, or any computer other people use.
- Choose it as you **add the computer**, or later in **Device Access**. Changing it back needs no new code.
- **Your other computers do the refusing**, whatever program asks: the app, SSH, or an AI agent on that computer. One still on 0.1.8 refuses it too. What the computer had open ends within seconds.

**Roles you can see**

- Every device has one role: **Admin**, **Standard** or **Host Only**. Admin and Host Only show as a badge on its card, on every platform, and searching for a role finds the devices that have it.
- **Add a Device** and **Device Access** offer it as one choice, which says what a change does before you make it. In a terminal: `pace role studio host-only`, and `pace status` lists everyone's.

**Fixed**

- A computer that left its fleet and joined again within half an hour couldn't use `pace ssh`.
- The join code a new computer shows no longer runs past its column.
- A computer's sharing service no longer takes the fleet key from anyone. The Admin role offers it to the person there instead.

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
