## What's New in ${VERSION}

- **Games** favors the latest picture after packet loss. It also uses a shorter sound buffer. On phones and tablets, motion presets time frames to the screen's refresh.
- Pace Remote repeats recent **keyboard and pointer events** to help them arrive on a lossy connection. The computer ignores duplicates.
- **Picture quality** adapts when the computer is too busy to encode every frame. The session tells you when the computer is the limit.
- **NVIDIA diagnostics on Linux** explain when a driver update needs a restart. If hardware encoding is unavailable, software encoding uses at most the pixel count of a 1080p picture.
- On desktop, scroll **More → Picture** to reach every preset and the size controls, even in a short window.
- You can **update one device at a time** and keep using the picture controls. The App Store may offer the iPhone and iPad update separately.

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
