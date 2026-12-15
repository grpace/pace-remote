# OpenH264 API Headers

`codec_api.h`, `codec_app_def.h`, `codec_def.h` and `codec_ver.h` are
copied unchanged from [cisco/openh264](https://github.com/cisco/openh264),
tag `v2.6.0`, directory `codec/api/wels`. They are BSD-2-Clause licensed;
the notice is at the top of each file and in `LICENSE`, copied from the
same tag.

Only the headers are here. The library itself is never built from source
or linked into the host: `pace-host` loads Cisco's prebuilt binary at run
time, which is what carries Cisco's H.264 patent license. The structures
in these headers changed between 2.5 and 2.6 (the library's file name
moved from `.so.7` to `.so.8` with them), so the host refuses any version
outside 2.6 to 2.7, the two that were run (`shim/openh264.c`).

A library is used only when it is a file Cisco distributed: its SHA-256
matches one Cisco publishes (2.6.0 everywhere, and 2.7.0 on Linux), or
the system's package manager says it came in a package Cisco serves
(Fedora's `openh264`, openSUSE's `libopenh264-8`). Anything else, such as
Homebrew's own build, is refused, and `pace doctor` says why
(`crates/pace-host/src/codec.rs`).

Where the host looks, in order:

| OS | Places |
|---|---|
| Linux | the system service's own copy (when it runs as the service); the copy `pace share openh264 install` fetched, `~/.local/share/pace-remote/lib/libopenh264-2.6.0-linux64.8.so` (`-linux-arm64` on ARM); then `libopenh264.so.8` in `/usr/lib64`, `/usr/lib/x86_64-linux-gnu` (or `aarch64-linux-gnu`), `/usr/lib`, `/usr/local/lib64` and `/usr/local/lib` |
| Windows | beside the programs: `openh264-2.6.0-win64.dll` |
| macOS | the system service's own copy (when it runs as the service); the fetched copy, `~/Library/Application Support/pace-remote/lib/libopenh264-2.6.0-mac-arm64.dylib` (`-mac-x64` on Intel); then `libopenh264.8.dylib` in `/opt/homebrew/lib` and `/usr/local/lib`, looked at only so the refusal can say so |

Nothing is found by name through the loader's own search
(`LD_LIBRARY_PATH`, the current directory). `pace share openh264 install`
downloads Cisco's binary from Cisco and checks it against the sums above.

Cisco's binaries are at
<https://github.com/cisco/openh264/releases/tag/v2.6.0>. On Fedora, the
`openh264` package comes from the `fedora-cisco-openh264` repository,
which Cisco serves for that reason.
