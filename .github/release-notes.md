## What's New in ${VERSION}

**A steadier picture**

- The picture **keeps its quality** on Wi-Fi and cellular. Ordinary radio jitter was sometimes taken for a slow connection, and a mostly still screen could stay blurry on a fast one.
- When a connection really does slow down, the picture **comes back within seconds**.
- From a Linux or Windows computer it **changes size without a pause** as you turn your phone, resize a window or lose bandwidth.
- Large and fast pictures get **more data**: up to 28 Mb/s at 1080p and 120 frames a second and 40 Mb/s at 4K, unless you set a limit of your own.
- Streaming **runs ahead of other work** on a busy computer, and its packets ask Wi-Fi to go first.

**On your phone**

- After a hiccup the **newest picture shows at once**, and a delay it leaves behind is won back.
- Leave the app and your computer stops sending; come back and the picture is there again.
- Android keeps the Wi-Fi radio awake during a session, and the picture no longer comes back black.

**Easier to steer**

- **Picture** has its own button, with four choices: Balanced, Work, Games and Save Data. If you used Sharp Text you now have Work, and Smooth Motion is Games.
- **Statistics** say what you get out of what you could ("42 of 60 fps"). Turn on **Keep in View** to watch them as you play.
- "Lower Quality" shows only when there is a difference to see.
- In the desktop app, typing goes on after you press a button on the Session Bar.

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
