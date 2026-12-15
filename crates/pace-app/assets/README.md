# The App's Assets

| File | What it is |
|---|---|
| `pace-remote.desktop` | The Linux desktop entry. The `.rpm` and `.deb` install it in `/usr/share/applications/`, and Add to Launcher writes it to `~/.local/share/applications/` for an AppImage, naming the file (`crates/pace-cli/src/launcher.rs`, which embeds it) |
| `lockup.png`, `lockup-on-dark.png` | The kit's lockups (`brand/logo/lockup*.svg`) at three times size, shown on the first screen and in Settings. Written by `brand/build.py` |
| `wordmark.png` | The kit's wordmark (`brand/logo/wordmark-mono.svg`) in white at four times size, tinted with the text color at the top of the sidebar. Written by `brand/build.py` |

On Windows, `build.rs` embeds `brand/icon/pace-remote.ico` in
`pace-remote.exe` as its program icon.

The desktop entry's icon is the kit's `brand/icon/png/app-icon-256.png`,
installed as `pace-remote.png` in the hicolor icon theme by the packages, at every size the kit has. The window
icon is the same file, embedded through `pace-brand`.
