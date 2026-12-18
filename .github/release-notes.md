## What's New in ${VERSION}

- On iPhone, iPad and Android you see the **computer's own pointer**, at its real size, drawn into the picture by the computer. Choose **Pointer** in Settings to have your phone draw one instead. Linux, Windows and Mac computers all draw their pointer, including at the Linux sign-in and lock screens.
- The pointer **no longer jumps** when it changes shape (arrow, hand, text cursor) on a Linux computer's sign-in screen or desktop.
- **Trackpad mode** moves the pointer more evenly when touches arrive in bursts, and short swipes finish sooner after you lift your finger.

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
