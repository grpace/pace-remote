## What's New in ${VERSION}

**A Mac that keeps up**

- A Mac you open from another device **keeps its frame rate**. A few seconds into a session its encoder dropped to half its speed, and the picture and the pointer with it, to 35 to 40 frames a second. It now stays at full speed, up to twice as fast over each frame.
- The pointer you steer with your phone's trackpad **follows your finger closely** again.
- On any computer, a picture that hardly moves is no longer taken for one that is hard to make, and a picture that was turned down for the computer's sake is tried in full again by itself.
- On a Linux device with an NVIDIA card, a Mac's picture could turn green. It no longer does.

**Games, quicker**

- **Games** now sends what motion needs and no more: 28 Mb/s at 1080p and 120 frames a second instead of 80. Every frame is smaller and gets to you sooner, above all over Wi-Fi.
- On a connection that drops packets because it holds few of them, Games sends less where that helps.
- A bitrate you set yourself still wins.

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
