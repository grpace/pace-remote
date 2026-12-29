## What's New in ${VERSION}

**A new design, built around your computers**

- **Home** leads with the computer you used last, then shows every other as a card with a picture of its screen. Screen, terminal and files are one press away on each.
- **The sidebar** keeps every computer in reach, with its picture, and folds to a narrow strip to make room. The tabs above are now those of the computer in front.
- **Fleet** lists every device in one place, with its role and status.
- The same design is on Linux, Windows, macOS, iPhone, iPad and Android.
- **Shortcuts moved by one:** Ctrl (Cmd on a Mac) and 1 to 4 are Home, Fleet, This Computer and Settings.

**Last pictures**

- The picture on a card stays on the device you hold, in a folder only your account can open. It is never kept of a guest's visit, and **Keep Last Pictures** in Settings turns it off and deletes them. [What is and isn't kept](https://github.com/grpace/pace-remote/blob/main/docs/security.md#last-pictures).

**Opening a computer wakes its display**

- Open a computer whose monitors are asleep, or whose screen saver is running, and you see its desktop. The same goes for an AI agent, which used to get a black picture. A locked computer stays locked. The computer you open needs ${VERSION}.
- `pace doctor wake` tries it on the computer itself.

**Fixed**

- iPhone and iPad: a file transfer of more than a few seconds could end the app, and standing a folding phone up with a screen open could freeze it.
- A click could land where the pointer was, just as a dropped connection came back.
- A session behind another could wrongly say "No picture".
- Windows: resting on Maximize offers the snap layouts, and the window no longer opens over the taskbar at a high display scale.
- The desktop app uses almost no processor time at rest: about 1% of a core, from about 10%.
- Linux: another program on the same computer could cut Pace Remote off from the system's message bus (RUSTSEC-2026-0724).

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
