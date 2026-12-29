# Development

## For Humans

This page is for people who want to change Pace Remote, not only use it.
It covers building the programs from the source code, finding the part you
want to change, and proving that your change works. Most of that happens
on Linux, where the Windows programs are built too; the Mac, iPhone and
iPad ones are built on a Mac.

The idea worth knowing is the stand-in fleet. A fleet is one person's
devices, and Pace Remote is about several of them talking to each other.
Nobody should need four computers to test one fix. So one command starts
four pretend machines on a single Linux computer, each with a folder, a
screen and a network address of its own, like a model railway of a real
setup. You try your change there, where a mistake costs nothing and your
real devices are never touched.

The rest is checks and measurements: one command runs every check a change
must pass, and others time the stream, so that "faster" is a number and
not a feeling.

---

[CONTRIBUTING.md](../CONTRIBUTING.md) says how to propose a change, and the
rules a change must meet.

## Set Up

To use Pace Remote you do not build it: install the package for your
system ([getting-started.md](getting-started.md#install)). This page is
for changing it.

| Platform | What builds there | How |
|---|---|---|
| Linux | Every program for Linux, and the Windows programs by cross-compiling | Below |
| Linux, macOS or Windows | The Android app, with the Android SDK and NDK | [phone-apps.md](phone-apps.md#build-and-run) |
| macOS | The Mac programs, and the iPhone and iPad app | [macos.md](macos.md#build), [phone-apps.md](phone-apps.md#build-on-a-mac) |
| Windows | Nothing yet: the Windows programs are cross-compiled from Linux | [windows.md](windows.md#build) |

The Rust version is pinned by `rust-toolchain.toml` (stable, edition
2024), and `rustup` installs it on the first `cargo` command in the
repository. NVIDIA's libraries, Cisco's OpenH264, PipeWire and PulseAudio
are never linked: the host opens them at run time, so the whole workspace
builds on a machine with no NVIDIA GPU and no sound server.

**Fedora** (what the project is developed and measured on: Fedora 45,
with RPM Fusion's FFmpeg):

```sh
sudo dnf install https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm
sudo dnf swap ffmpeg-free ffmpeg --allowerasing
sudo dnf config-manager setopt fedora-cisco-openh264.enabled=1
sudo dnf install git gcc cmake pkgconf-pkg-config SDL3-devel ffmpeg-devel vulkan-headers pipewire-devel openh264 rustup \
  tigervnc-x11-server xterm
rustup-init -y --default-toolchain none && . "$HOME/.cargo/env"
git clone https://github.com/grpace/pace-remote.git && cd pace-remote
cargo build --release
```

RPM Fusion's FFmpeg decodes H.264 on the GPU, as every
measurement in [performance.md](performance.md) did; with Fedora's own
`ffmpeg-free` (skip the first two lines, and install `ffmpeg-free-devel`
for `ffmpeg-devel`) everything builds and runs, but the viewer decodes
H.264 on the CPU ([getting-started.md](getting-started.md#install)).
`openh264` is Cisco's encoder from the `fedora-cisco-openh264`
repository (on by default in Fedora 45), for a host with no GPU encoder
(NVIDIA's NVENC, or VA-API on AMD and Intel).
`tigervnc-x11-server` (for `Xvnc`) and `xterm` are for trying changes on
throwaway displays ([Trying a Change](#trying-a-change)), where
`scripts/standin.sh` also uses `xdpyinfo` and, for pictures and the app,
ImageMagick and `xdotool`. The list as a
whole has not been run on a fresh install: the development machine got
its FFmpeg headers from `scripts/fetch-dev-deps.sh`, below.

**Debian 13 and Ubuntu 26.04** (the release build of the four programs
ran with exactly these in a container of each, when their packages were
built; nothing else of this page has been tried there):

```sh
sudo apt install git build-essential cmake pkg-config libsdl3-dev libavcodec-dev libavutil-dev libvulkan-dev libpipewire-0.3-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none
```

Ubuntu 24.04 and earlier have no SDL3 package.

**Without root on Fedora,** `scripts/fetch-dev-deps.sh` downloads the
FFmpeg development package and unpacks its headers into `.deps/` (ignored
by git). The viewer's build script looks there before asking `pkg-config`.
The FFmpeg libraries themselves must be installed. A build that stops
with "FFmpeg development files not found" needs one or the other.

**To run what you build,** add `target/release` to your `PATH`, or call
the programs by their path. The app finds `pace-viewer` and `pace-host`
beside itself.

## Build and Test

| Task | Command |
|---|---|
| Build | `cargo build --release` |
| Test | `cargo test` |
| Lint (must be clean) | `cargo clippy --all-targets -- -D warnings` |
| Format | `cargo fmt` |
| Every check at once | `scripts/ci.sh` (below) |

Development builds are optimized too (`opt-level = 2` in `Cargo.toml`):
the stream is unusable without it.

Tests that need an NVIDIA GPU print `skipped:` and the reason, and pass,
where there is none. The transport tests in
`crates/pace-network/tests/loopback.rs` run real QUIC sessions over loopback.

What cargo runs keeps new keys in files (`.cargo/config.toml` sets
`PACE_KEY_STORE=file`), so a test never puts a key in your keyring or
your computer's TPM; a program you start from `target/release` yourself
uses the system's stores, as an installed one does
([security.md](security.md#where-keys-live)). The decisions about where
a key goes are tested on stores made of memory
(`crates/pace-network/src/keystore/tests.rs`), and the TPM's commands
against `swtpm` where it is installed.

### When Something Panics

A bug must never close an app without a word, so these hold wherever an
app runs:

- **A lock is taken as a panic left it.** `std`'s `lock().unwrap()` panics
  in every thread after the one that panicked holding the lock, and in the
  phone apps a panic in a call from Swift or Kotlin ends the app (UniFFI
  raises it there as an error the generated code does not catch). The apps'
  Rust takes locks with `pace_network::lock::Locked::locked()` instead.
  `pace-client` denies `unwrap`, `expect` and `panic!` outside its tests,
  and the desktop app and viewer deny `unwrap`: what can fail says so.
- **Every panic is written down.** The desktop programs log each one,
  on any thread (`pace_network::log::tell_panics`); the desktop app also
  keeps it in `app/crash.txt` and shows **Pace Remote Ran Into a Bug** at
  once or at its next start, and says so when its viewer window stopped by
  a panic or a crash. The core writes a panic to the phone's own log
  (os_log, logcat), and a session that a panic stopped ends with words
  that say so.
- **The phones go on after a bug on a thread of their own.** On Android, a
  task or one of the app's threads that ends in an error nothing caught
  shows a notice (`AppModel.bug`); only the main thread's ends the app.
- **A simulator has an iPhone's stack.** A simulator gives the main thread
  8 MB of stack and an iPhone or iPad 1 MB, and a debug build sizes
  SwiftUI's nested view types on the stack at run time, so a body drawn in
  several layouts can overflow only on a device ("Thread stack size
  exceeded"). A debug build in the simulator puts an unreadable page half
  a device's stack below the top of the main thread's
  (`apps/apple/PaceRemote/MainStack.swift`), so such a body crashes there,
  in any walk, with `EXC_BAD_ACCESS` in its `body`. Erase the view drawn
  more than once (`AnyView`), as the Session Bar does.

## Where to Make a Change

| To change | Open |
|---|---|
| A message, an input event or a video packet on the wire | `crates/pace-protocol`: no I/O, every client embeds it. Start here, with a test ([Changing the Wire Format](#changing-the-wire-format)) |
| Connecting, device keys, the roster, joining with a code, the audit log's witnesses, the ways a computer is reached | `crates/pace-network`: QUIC, key pinning, the fleet (`fleet.rs`, `exchange.rs`, `join.rs`, `pairing.rs`, `witness.rs`), where keys are kept (`keystore/`), the ways in and what each asks of a caller (`reach.rs`), which Tailscale is in use (`tailnet.rs`, `tailscale.rs`, `node.rs`), the local network (`lan.rs`), guests (`guest.rs`), asking the router for a port (`portmap/`) and waking a computer (`wake/`) |
| What a shared computer does: capture, encoding, input, sound, clipboard, files, the doctor, its settings | `crates/pace-host`: one session over the traits in `platform.rs`; X11 in `x11/`, Wayland in `wayland/` (`linux/` chooses between them), Windows in `windows/`, macOS in `macos/`; the system service that shows the sign-in and lock screens in `system/`; encoders in `encode.rs` and `encode/`; the rate controller in `rate.rs` and `steer.rs` |
| A screen a person walks through to change their fleet (first run, Add a Device, Remove, Make Admin, the recovery code, groups, Recent Activity, Wake, This Computer), or a word on one | `crates/pace-client/src/flows/`: each flow's steps and words, once, for every app ([architecture.md](architecture.md#flows-one-walk-drawn-by-every-app)). The apps only draw: `crates/pace-app/src/flow.rs`, `apps/apple/PaceRemote/FlowView.swift`, `apps/android/app/src/main/kotlin/com/paceremote/app/FlowView.kt` |
| What a phone's keyboard sends a computer for each change, and the typing preview | `crates/pace-client/src/typing.rs`; the field, the preview that holds it and the key row are `apps/apple/PaceRemote/KeyboardField.swift`, and on Android `session/Keyboard.kt` and `session/KeyRow.kt` |
| Touch gestures on every device, the touch controller, or what a picture preset asks | `crates/pace-client`: `touch.rs` (one recognizer, with every timing), `touch_pad.rs`, `preset.rs`. The apps only feed them touches and draw the result |
| A session on any client: connecting, the fleet exchange, loss recovery, reconnecting, sharing, monitors, sound, controllers | `crates/pace-client`: `net/` is one connection (and `net/ending.rs` how it ended, in words), `running.rs` starts and runs a session, `session.rs` is what the app calls on an open one, `reconnecting.rs` brings a dropped one back, `native.rs` is what the desktop adds; the phone reaches it through UniFFI |
| A screen in a window of its own (Pop Out, `pace open`): drawing, the Session Bar, input capture | `crates/pace-viewer`: `window.rs` presents, `session_bar.rs` and `overlay.rs` draw on top. Its library, which the app uses too: `decode.rs` and `pipeline.rs` decode, `audio.rs`, `gamepad.rs` |
| The desktop app's pages | `crates/pace-app`: egui. First run in `setup.rs`, the fleet in `fleet.rs`, This Computer and Settings in `pages.rs`, components in `widgets.rs`, appearance in `theme.rs` |
| The desktop app's pages: Home, the Fleet table, the sidebar and its rail, the last pictures on them | `crates/pace-app`: `home.rs`, `fleet_table.rs`, `sidebar.rs`, `pictures.rs`, and the cards in `widgets/computer.rs`; what they say and in which order is `crates/pace-client/src/home.rs` and `status.rs` |
| What is open in the desktop app: screens, terminals and files as tabs, or screens side by side | `crates/pace-app`: `workspace.rs` (the strip, the tabs, the grid, the terminal), `titlebar.rs` (the window's own title bar and its buttons on each system), `screen.rs` (one screen and the bar over it), `input.rs` (keys and the pointer, from the event loop), `clip.rs` (the clipboard), `files_view.rs` |
| Colors, sizes and fonts in the desktop app and the viewer | `brand/tokens.json` first, then `crates/pace-brand`, which carries them to Rust |
| The `pace` command and SSH from your devices | `crates/pace-cli`: the command in `src/bin/pace/` (`main.rs`, `ssh.rs`), `activity.rs`; the fleet operations the desktop app and the phone share are in `lib.rs` |
| The host's SSH and SFTP server, which keys it admits, kept shells | `crates/pace-ssh`: the server in `server/`, which keys are admitted and trusted in `key.rs`, kept shells in `kept/` and the process that holds them in `hold/`, the ssh-agent on your devices in `agent.rs` |
| A terminal tab and file transfers, shared by the desktop app and the phone | `crates/pace-ssh` with its `session` feature: `terminal.rs` (the kept shell's tab, keys, pastes), `transfers.rs`, `words.rs` (what they say), `place.rs` (how an app reaches a computer) |
| Updates: manifests, checking signatures, installing, rolling back | `crates/pace-update` |
| The tray's mark, and how the app's icon carries the connected sign | `crates/pace-sign`; the pictures come from `brand/build.py` |
| Sound on the receiving side | `crates/pace-sound`: the adaptive buffer and Opus decoding |
| The system clipboard, and a claim on it fetched when something pastes | `crates/pace-clipboard` |
| Files dragged out of a screen | The host's `drag.rs` (what is being dragged), the viewer's `drag/` (each system's drag source) |
| Which OpenH264 library may be used, by the host and the viewer | `crates/pace-openh264`; fetching it is the host's `codec.rs` |
| The iPhone and iPad app | `apps/apple` (SwiftUI) over `crates/pace-client`, the session as a library reached through UniFFI. Needs a Mac |
| The Android app | `apps/android` (Kotlin, Jetpack Compose) over the same library, through UniFFI's Kotlin bindings ([phone-apps.md](phone-apps.md#how-the-android-app-works)). Tried in an emulator against the stand-in fleet with `scripts/android-emulator.sh` |
| The Tailscale node built into Pace Remote | `go/tailnet`, the only Go in the product ([its README](../go/tailnet/README.md)) |
| What turns the programs into one file to install | `packaging/` and `scripts/package.sh` ([Packages](#packages)) |
| A parser of another machine's bytes, under a fuzzer | `fuzz/` ([fuzzing.md](fuzzing.md)) |
| Measuring latency | `crates/pace-measure` and `scripts/measure.sh` ([Measure](#measure)); beside Sunshine and Moonlight, `scripts/versus.sh` ([Beside Sunshine and Moonlight](#beside-sunshine-and-moonlight)) |
| Checking a host or viewer against the protocol | `crates/pace-conform` ([protocol](protocol.md#checking-an-implementation)) |

### How a Session Flows

1. The app reads the fleet's roster and asks Tailscale which devices are
   online, then opens `studio` in a tab: a session of `pace_client`'s,
   in the app's own process. (`pace open`, and Pop Out, start the
   viewer, `pace-viewer`, which runs the same session in a window of its
   own.)
2. The session looks `studio` up in Tailscale's device list and opens one
   QUIC connection; both ends prove their device keys in TLS 1.3
   ([Why QUIC](architecture.md#why-quic)).
3. The host asks Tailscale who the caller is, then the fleet exchange
   passes on what each side lacks of the roster and checks the caller's key is in it
   ([protocol.md, 4.2](protocol.md#42-the-fleet-exchange)).
4. `Hello` and `Welcome` settle the version, codec, size and frame rate
   ([protocol.md, 4.3](protocol.md#43-hello-and-welcome)).
5. The host's session captures what changed on the screen and encodes it
   on the GPU, or in software
   ([Host: Capture and Encode](architecture.md#host-capture-and-encode)).
6. Each frame is cut into datagrams with parity packets, paced to the
   rate the controller allows
   ([Loss, Pacing and Rate Control](architecture.md#loss-pacing-and-rate-control)).
7. The viewer reassembles frames, rebuilds lost packets from parity or
   asks for them again, decodes and presents
   ([Viewer: Decode and Present](architecture.md#viewer-decode-and-present)).
8. Mouse, keyboard and controller input go back as small binary events,
   injected on the host ([protocol.md, 6](protocol.md#6-input)).
9. Sound, the clipboard and files travel on their own streams of the same
   connection ([Channels](architecture.md#channels)).
10. The viewer's receiver reports tell the host about delay and loss, and
    the rate follows them.

### How the Crates Fit

Each crate depends only on those below it:

- `pace-protocol`, `pace-openh264`, `pace-brand` and `pace-measure` at
  the bottom, with no network I/O.
- `pace-clipboard`, `pace-sound` and `pace-update` on `pace-protocol`.
- `pace-network` on `pace-protocol` and `pace-clipboard`.
- `pace-ssh` on `pace-network`.
- `pace-sign` on `pace-network` and `pace-brand`.
- `pace-cli` on `pace-network`, `pace-ssh` and `pace-update`.
- `pace-host` on those, `pace-cli`, `pace-sign`, `pace-openh264` and
  `pace-brand`.
- `pace-client` on `pace-network`, `pace-sound`, `pace-ssh`, `pace-cli`
  (managing the fleet), `pace-update` (the Android app's update notice)
  and `pace-brand` (the terminal's colors).
- `pace-viewer` on `pace-client` (the session), `pace-openh264`,
  `pace-brand`, `pace-update` (for its version line) and `pace-measure`
  (to read the beacon's timecode).
- `pace-app` on `pace-client`, `pace-viewer` (its library: the decoder,
  sound, controllers), `pace-cli`, `pace-ssh`, `pace-sign`,
  `pace-brand` and what they use.
- `pace-conform` on `pace-network` and `pace-protocol` only, with none of the
  host's or the client's session code, so it checks the wire.

Outside `crates/`: `apps/apple` is the iPhone and iPad app, `apps/android`
the Android app, `go/tailnet` the built-in Tailscale node, `brand/` the
brand kit (with the fonts, in `brand/fonts/`), `packaging/` what turns the
programs into packages, `fuzz/` the fuzz targets (a workspace of their
own), `scripts/` the local CI, measurement, dependency downloads and
helpers (sharing `scripts/common.sh`, [Local CI](#local-ci)),
`third_party/` vendored headers and one Rust crate carried with a change
(`vte`, the terminal parser; the root `Cargo.toml` points every build at
it), each with a README naming its source, version and license, and
`docs/` the documentation.

Inside `pace-host`, `main.rs` names the modules and `host.rs` runs a
command: `host/cli.rs` defines them, and `host/serve.rs` is `run`,
accepting devices on the ways in `host/network.rs` opens. The screen
while any device has it open is `picture.rs`:

- **The picture.** One capture thread grabs, encodes and cuts each frame
  into datagrams (`picture/frames.rs`, opening it in
  `picture/frames/open.rs` and the second encode for slower links in
  `picture/frames/low.rs`); one thread injects every viewer's input
  (`picture/hands.rs`) and one says where the pointer is
  (`picture/place.rs`). `picture/hub.rs` is how sessions join it,
  `picture/viewer.rs` one device's state, and `picture/recovery.rs` what
  it keeps to answer a loss.
- **Each session.** `session.rs` runs one viewer's own jobs side by side:
  a task that sends the frames at that link's pace, its steering
  (`steer.rs`, `rate.rs`), one that answers control messages and one that
  reads input.
- **The operating system,** reached only through the traits in
  `platform.rs`: `x11/` for X11 (`capture.rs`, `inject.rs`,
  `cursor.rs`), `wayland/` for Wayland (the desktop portal, PipeWire
  through `shim/pipewire.c`, the compositor's keymap and output sizes),
  with `linux/` choosing between them at run time and holding what both
  share (sound, the firewall, focus); `windows/` for Windows,
  `macos/` (with `shim/macos.m`) for macOS, and `system/` for the system
  service (on Linux it reads the screen from the kernel's framebuffers,
  through `shim/kms_egl.c`).
- **Encoders.** `encode.rs` with `encode/` wraps NVENC, VA-API, AMF,
  Media Foundation (and Quick Sync through it), OpenH264 and
  VideoToolbox.
- **Checks.** `doctor.rs` is `pace doctor`, with each system's own checks
  in `doctor/linux.rs`, `doctor/windows.rs` and `doctor/macos.rs`.

A session's client side is `pace-client`: `running.rs` connects and runs
it, `net/` receives and reassembles (with `pace-protocol`'s
`video/receive.rs`), and `session.rs` is what an app calls. The desktop
viewer decodes on the frame thread (`pace-viewer`'s `pipeline.rs` and
`decode.rs`) and presents on the main thread, as SDL requires
(`window.rs`: the loop, a pass at a time, over one `View` that holds
its state, with each job in a module under `window/`: `input` for SDL's
events, `actions` for what the bar and the shortcuts ask, `link` for the
session's word, `picture` for the decoder's pictures, `sizing`, `draw`,
`measure`, and the textures, pointer, status and dialogs).

## Trying a Change

A change is proven by running the real programs once and looking at the
result. Everything can run on one machine, and one command sets it up:

```sh
scripts/standin.sh up        # builds, then starts a stand-in fleet in a few seconds
```

### A Stand-In Fleet

`up` leaves four stand-in machines running on this computer. Each has a
home folder of its own under `target/standin/`, so its keys, its fleet and
its settings sit where a real machine keeps them; a throwaway X display
for a screen; and a loopback address of its own where a real one has a
tailnet address.

| Machine | What it is |
|---|---|
| `laptop` | The admin device: it holds the root key. The app and the viewers run here |
| `studio` | A host: a 1920x1080 screen showing an editor and a terminal (`scripts/text-screen.py`, a new page every three seconds) |
| `server` | A host: a 1280x720 screen with a terminal |
| `tablet` | A second viewing device, added by its join code, so an admin device too |

The hosts serve SSH. `up` ends by printing the
machines with their displays and addresses, and these commands
(`scripts/standin.sh status` prints them again):

| To | Run |
|---|---|
| Open a host's screen in a viewer | `scripts/standin.sh view studio`, on laptop's display; `--as tablet` for the other device |
| Have two devices on one computer | Both of the above, one after the other: the second joins the first. With a link in front of the host, `view studio --direct` goes around it, so one device is on the slow link and the other is not |
| Save a picture | `scripts/standin.sh shot laptop --view` (the viewer's window), `--app` (the app's), or neither (the whole display) |
| Open the desktop app | `scripts/standin.sh app`, as laptop, at the scale the pictures in these docs use (1.25, a 1400x950 window) |
| Click and type in it | `scripts/standin.sh as laptop xdotool mousemove 1100 355 click 1` |
| Run any command as a machine | `scripts/standin.sh as laptop pace status`; with no command, a shell as that machine |
| Open a shell on a host over SSH | `scripts/standin.sh as laptop pace ssh studio` |
| Run a host with other options | `scripts/standin.sh host studio restart --encoder software` |
| Put a slow network in front of a host | `scripts/standin.sh link studio rate=2000 delay=20` (`pace-relay`; `view` then goes through it, and `link studio off` removes it) |
| Stop all of it | `scripts/standin.sh down` |

`up` takes the choices that change the fleet itself: `--hosts 3`,
`--monitors 2` (the first host gets two monitors side by side), `--link "rate=2000
delay=20"`, `--desktop light` and `--app`. `scripts/standin.sh --help` lists them all.

**A desktop for pictures.** The pictures in `docs/images` show studio with a
realistic desktop instead of the test screen: Xfce with a top bar and a
dock, a few icons, a file manager on a folder of photos, a text editor on a
garden plan and Firefox on a trip plan page. `scripts/picture-desktop.sh`
draws it on any throwaway display, and `--desktop light|dark` (on `up`) or
`scripts/standin.sh desktop dark edit` (any time) puts it on studio's:

```sh
scripts/standin.sh up --desktop light       # studio shows the desktop
scripts/standin.sh desktop dark edit        # dark, the editor in front, for typing into
scripts/picture-desktop.sh up --display :60 # on a display of your own
```

It runs in a podman container (`scripts/picture-desktop/`; building it the
first time takes a few minutes and needs the network) with no network, no
GPU and no devices, as a user called `you` on a computer called `studio`,
and reaches the display only through its X socket. Its home folder is made
fresh each time by `scripts/picture-desktop/home.py`: made-up documents,
invoices and recipes, and photos and a wallpaper that are drawn landscapes,
so nothing on screen is yours or anyone else's. The bar shows the menu and
the clock only, the file manager no disks. The clock is UTC unless
`PICTURE_DESKTOP_TZ` names a time zone, for a picture taken beside a phone
whose status bar shows the time, and `PICTURE_DESKTOP_CLOCK="Tue Jun 9
09:41"` makes it say that instead. It sizes itself to the display,
so `xrandr` studio's screen to the picture's size first. Two options of
the script suit a picture: `--scale 1.5` draws everything that much
larger, as a dense screen's own setting does, for a phone's or a tablet's
screen and for a picture shown small; and `--layout photos` is another
computer's desktop, a page of photos over a day in the hills, so Home does
not show one screen twice.

`scripts/picture-clip.py` records part of a display as an animated WebP,
the pointer included, with Pillow and the X server's XFixes, never FFmpeg
(whose builds here may be GPL): `record --display :N --area WxH+X+Y --out
DIR` until stopped, then `make DIR clip.webp --quality 88`. That is how the
README's clip was made.
Every `up` starts from nothing; `down` stops what the fleet started, by
process ID, and leaves the folders and logs (`target/standin/logs`) to
read until the next `up`.

**What keeps it off your own things.** A command run as a machine gets
that machine's environment and nothing of yours: its own `HOME`, its own
`DISPLAY`, a private runtime folder, `PACE_NO_AUDIO=1` and
`PACE_STANDIN_ONLY=1` ([below](#the-guard-for-real-data)). Only what you
set on purpose passes through: `PACE_*`, `RUST_LOG`, `SDL_*`. A stand-in
host makes no controller touchpad or `uhid` controller, which a desktop on
the same kernel would take for real devices, unless a switch says it runs
in a machine of its own ([Test Switches](#test-switches-and-releases)). So no
stand-in reads your Pace Remote data, your `~/.ssh` or your settings,
shares the desktop you are sitting at, opens a window on it, or touches
its clipboard or its sound. A machine runs only the programs in
`target/release` (or `STANDIN_BIN`): one missing there is refused, never
found instead in a copy of Pace Remote installed on this computer, which
would be an older build. Where the kernel lets a user make namespaces
(most distributions), each machine also has its own hostname and finds
no Tailscale, so a picture or a log shows `studio`, never the name of
your computer or your tailnet; `up` says so when it cannot. The script
refuses displays below `:55`.

**Key stores.** A stand-in machine keeps its keys in files, as every
machine did before keys went to the system's own stores
([security.md](security.md#where-keys-live)): it has no keyring or TPM of
its own, and must not use yours. `up --stores` gives the machines stores
of their own, none of them yours: `laptop` a keyring (a session bus and a
GNOME Keyring started for it, with a password of no value), `studio` and
`tablet` a software TPM each (`swtpm`), and `server` none, so its keys stay files and its `doctor` says why. Then `tablet`'s key is
made in its TPM and signs every handshake there, `studio`'s is sealed by
its TPM, and `laptop`'s are in its keyring.

The root key asks for its person at a terminal, and `up` has none, so
the fleet starts with a root key that signs unasked, and says so in
`pace status`. To try the passphrase, run `scripts/standin.sh as laptop
pace admin protect` in a terminal (with `--stores`: without it, keys are as
they were before stores and nothing asks), and the app's dialog with
`scripts/standin.sh app`.

**Two at once.** The machines' addresses come from the folder's path, the
displays are the first free ones from `:100` up, and the ports are the
programs' own defaults on those addresses, so two checkouts do not meet.
`--display`, `--port` and `--net` choose them by hand, and `STANDIN_DIR`
puts a second fleet beside the first in one checkout.

**What it does not stand in for.** Tailscale's part: a host on loopback
asks nobody who its caller is, and names are not looked up (the app is
given a device list with `--demo-tailnet`; a command takes the address
`status` prints). Nor a Wayland desktop, sound, a service that starts at
sign-in, a second operating system or a real network: each has its own
way, in [linux.md](linux.md), [verification.md](verification.md) and
[Measure](#measure).

### A Guest on the Stand-In Fleet

A [guest](using.md#guests) is a device with no fleet, so any empty folder
can be one. Make an invite from the laptop and open it from a folder of
its own, on one of the rig's displays:

```sh
scripts/standin.sh as laptop pace guest invite studio
scripts/standin.sh as tablet pace --data-dir /path/to/empty-folder open --guest 'LINK' --as Sam
scripts/standin.sh as laptop pace guest list studio                 # Who asks, who is in
scripts/standin.sh as laptop pace guest allow sam --on studio       # Let In
scripts/standin.sh as laptop pace guest allow sam --on studio --keyboard-mouse on
scripts/standin.sh as laptop pace guest allow sam --on studio --turn-away
scripts/standin.sh as laptop pace guest end sam --on studio         # Remove
```

`list` takes the computer as its argument; `allow` and `end` name the
guest (its first word is enough, or the invite's number from `list`) and
take the computer with `--on`.

The app on the laptop shows the same under Invite a Guest in studio's
menu. A guest's controller makes a real virtual controller on the
machine running the host, which that machine's desktop sees too: leave
`gamepads` off there, as the rig does, unless the host runs where that
cannot reach your own desktop.

A guest in a web browser needs the page served here and a host that takes
it from that page: [Trying the Page Here](#trying-the-page-here). Use a browser with a
profile of its own (Playwright's Chrome for Testing and Firefox work
headless), never your own.

### A Guest From Elsewhere

`scripts/router-lab.sh` makes a private home network without root: a
computer, a real router (miniupnpd, with real NAT) and a machine on the
internet, each in a network namespace of its own, none with a route to
this machine's network. Run the stand-in fleet on its computer, and name
the test router: under `PACE_STANDIN_ONLY` no other router is ever asked.

```sh
scripts/router-lab.sh up                  # or: upnp, pmp, refuse, off, cgnat, double, v6open
in_home() { scripts/router-lab.sh in home env PACE_STANDIN_ONLY=1 PACE_NO_AUDIO=1 \
  PACE_TEST_GATEWAY=192.168.77.1 'PACE_TEST_GATEWAY6=fe80::1%eth0' \
  STANDIN_DIR="$PWD/target/standin-router" "$@"; }
in_home scripts/standin.sh up --no-build --hosts 1 --display 530 --port 52000
in_home scripts/standin.sh host studio restart --local-network --port 52005 --guest-port 52004
in_home target/standin-router/bin/laptop pace guest invite studio --elsewhere
scripts/router-lab.sh mappings            # what the router holds open
scripts/router-lab.sh in world env PACE_STANDIN_ONLY=1 PACE_NO_AUDIO=1 \
  target/release/examples/probe /path/to/empty-folder guest 'LINK' Sam
in_home scripts/standin.sh down
scripts/router-lab.sh down
```

The lab has IPv6 as a home does, unless started with `up MODE ipv4-only`: a
public address on the computer with no NAT, the router at `fe80::1`, and a
firewall that drops what comes in until a pinhole is opened. `mappings` lists
both the IPv4 forwards and the pinholes. In `cgnat`, only IPv6 reaches the
computer; in `v6open`, the router speaks no protocol and lets IPv6 through.

### The Probe

`probe` connects to a computer through `pace-client`, as the phone apps do,
and prints what happens: a way to check the client side, or play a
device on the stand-in fleet, with no app around it. Build it with
`cargo build --release -p pace-client --example probe`
(`target/release/examples/probe`), and give it a data folder first:

| Mode | What it does |
|---|---|
| `DATA HOST[:PORT] [SECONDS] [WORDS...]` | Opens the computer for that long and prints the session: its state, the codec, the monitors, the other devices. Words play a device: `pad`, `still-pad`, `type=TEXT`, `paste=TEXT`, `send=PATH`, `click=X,Y`, `show=ID`, `fit`, `hide`, `mic`, `sound`, `codecs=…`, `asked=…` and more |
| `DATA join NAME ADDRESS` | Walks the first-run flow as an app does, printing each screen it would draw |
| `DATA status`, `hosts`, `sync` | The fleet as the device sees it |
| `DATA guest LINK NAME [SECONDS]` | Joins as a guest with an invite's link, then opens the computer |
| `DATA files MEMBER SSH-PORT ls\|put\|get\|holds\|rm ...` | Uses a computer's files as the phones do |

The comment at the top of `crates/pace-client/examples/probe.rs` says what
each word does.

### The Guard for Real Data

Every program falls back to things that belong to whoever runs it: the
data folder under their home, their tailnet address, the desktop they are
sitting at. That is right for a user and wrong on a development machine,
where one forgotten `--data-dir` once started a host on its owner's real
device key. A shell that only ever means stand-ins sets
`PACE_STANDIN_ONLY=1`, and under it a program takes none of those by
default:

| Under the guard | Is refused unless |
|---|---|
| Asking a router to open a port | `PACE_TEST_GATEWAY` names a private address, which alone is then asked |
| Listening on a public IPv6 address, or asking a router for a pinhole | `PACE_TEST_GATEWAY6` names a link-local or unique-local router with its interface (`fe80::1%eth0`), which alone is then asked |
| Using the default data folder (`~/.local/share/pace-remote`) | `--data-dir` (and `--fleet-dir`) name one, or the default folder holds a file named `stand-in`: it is a stand-in machine's, whose home was pointed there on purpose |
| `pace share now` listening on the tailnet address, `pace join` waiting there, an offer of the root key there | `--listen` names an address |
| `pace share now` or `pace doctor bench` sharing the desktop the shell is on | `--display` names an X display, or `--backend wayland` asks for the Wayland session |
| `pace doctor reset-permissions` (the app's Reset Permissions) clearing macOS's entries | `PACE_TEST_TCC_BUNDLES` names test bundles (`com.paceremote.test…`, comma between), whose entries alone are cleared: the real bundle IDs are the installed app's |
| `pace share on` and `off` | `PACE_TEST_SERVICE` names a test service, `pace-host-test` and more (`pace-host-test-moved`): a launch agent, systemd user unit or scheduled task of that name, apart from the real one, which `pace share on`, `off`, `pace share`, `pace doctor` and the app's start then use. Give it `--data-dir`, `--fleet-dir` and the host's own `--display`, `--listen` and `--no-audio` after `--`: the service manager's environment holds no guard. A system service or the Windows service is never touched under it |
| `pace ssh --setup` changing `~/.ssh/config` | `--ssh-config FILE` or `--print`; or the home is a stand-in machine's |
| `pace`, the app and the host keeping `~/.ssh/config` (and on Windows `~/.gitconfig`) in step with the roster | The home is a stand-in machine's; with `--data-dir` they never touch it |
| `pace launcher add` and `remove` (the app's Add to Launcher) changing your own launcher | The home is a stand-in machine's |

"The home is a stand-in machine's" means the default folder holds the
`stand-in` file and the home is not the account's own (the one the system
records for it, whatever `HOME` says). That last part holds with or
without the guard: a trial fleet made in an account's own default folder
(a walk of a Mac's system service, whose launch agents only read the real
home) is kept off that person's `~/.ssh/config`, gitconfig and launcher
once the folder holds the `stand-in` file, even when the app is opened
from the Dock or the Start menu, where no environment says "trial". Make
that file before such a walk, and delete the folder after it.

Each refusal says what to pass instead:

```console
$ pace share now
pace-host: PACE_STANDIN_ONLY is set, so this will not use your own Pace Remote folder, /home/you/.local/share/pace-remote. Name a stand-in machine's folders instead (--data-dir, and --fleet-dir for pace-host and pace-viewer), or run it as one of the machines `scripts/standin.sh up` makes: `scripts/standin.sh as studio <command>`
```

What sets it: every stand-in machine, `scripts/ci.sh`,
`scripts/measure.sh`, `scripts/quality.sh` and `scripts/versus.sh`. For
your own shell in a checkout, or a coding agent's, set
`PACE_STANDIN_ONLY=1` in that shell's or agent's environment, or:

```sh
eval "$(scripts/standin.sh env)"    # the guard, no sound, and the machines' names as commands
studio pace share                   # after `up`: each machine is a command
```

A person who uses Pace Remote never sets it, so it costs them nothing.
It can only take away: a program run with it does nothing the same
program would not do without it, so a release reads it like any other
build ([Test Switches and Releases](#test-switches-and-releases)). What
it cannot do is help a shell that does not set it, and it does not
choose where the viewer's or the app's window opens: that is the
`DISPLAY` they are given, which is why the stand-in machines each have
their own.

### By Hand

The same pieces, when a change needs a fleet the script does not make:
separate data folders stand in for separate machines (`pace --data-dir`
names one, and keeps the host's, the viewer's and the fleet's folders
inside it),
hosts listen on loopback (`--listen`), and a throwaway X display stands
in for a screen:

```sh
Xvnc :55 -geometry 1920x1080 -SecurityTypes None -localhost &   # TigerVNC's server
DISPLAY=:55 import -window root shot.png                        # a picture of it, with ImageMagick
```

[Trying It on One Machine](getting-started.md#trying-it-on-one-computer)
shows a fleet made that way, with the app's `--demo-tailnet FILE`, which
gives it a device list instead of asking Tailscale
([Demo Mode](#demo-mode-and-sharing)). On a machine someone is using:

- Set `PACE_STANDIN_ONLY=1` and `PACE_NO_AUDIO=1` first, and unset
  `WAYLAND_DISPLAY`: the first makes a host say so when it was given no
  folder, display or address of its own, and the second keeps the host
  from recording what the machine plays and the viewer from playing it
  back. A test of sound itself uses a private PipeWire instance with null
  sinks.
- Displays numbered 55 and up, ports of your own, and stop what you
  started by its process ID, not its name.

**Before you send it:** `scripts/ci.sh --quick` (format, lint, tests), and
in the pull request, what you ran and what you saw. If you skipped
checking something, add a line to [verification.md](verification.md).

**What needs a test.** Only what a person using the app would not notice
and where a mistake is costly: the wire format, loss recovery, and the
security decisions (which key or caller is admitted, which update is
trusted). [CONTRIBUTING.md](../CONTRIBUTING.md#how-a-change-is-proven)
says why.

### The Built-In Tailscale

The node built into Pace Remote is Go ([go/tailnet](../go/tailnet/README.md)),
built apart from cargo:

```sh
scripts/build-tailnet.sh        # target/release/pace-tailnet, beside the programs
```

It needs Go at the version `go/tailnet/go.mod` names, unpacked anywhere on
`PATH`, and for the phone apps gomobile and gobind
(`scripts/build-tailnet.sh tools` installs the versions `go.mod` pins). A
build that skips it runs as before, with the Tailscale app only, and the
build scripts say so; a release build (`PACE_CHANNEL` set) stops instead.

**Every new version starts with the newest Tailscale and Go.**
`scripts/build-tailnet.sh check` compares what `go.mod` pins with the
newest `tailscale.com` and Go, and `scripts/build-tailnet.sh update` moves
to them and builds the node. Pushing a `v*` tag runs the check
(`.githooks/pre-push`) and refuses the push while either is behind, since
the tag starts the release builds.

**Never try it against your own tailnet.** A test signs in to a control
server of its own: [headscale](https://headscale.net) (BSD-3-Clause) on
loopback, with a throwaway user and key. Under `PACE_STANDIN_ONLY` the
node refuses to sign in anywhere that was not named.

```sh
headscale -c rig/config.yaml serve &                    # server_url and listen_addr on 127.0.0.1
headscale -c rig/config.yaml users create rig
headscale -c rig/config.yaml preauthkeys create --user 1 --reusable > rig/key

scripts/standin.sh as studio pace tailnet control http://127.0.0.1:51500
scripts/standin.sh as studio pace tailnet sign-in --auth-key-file rig/key
scripts/standin.sh host studio restart                  # now also on its tailnet address
scripts/standin.sh as laptop pace open 100.64.0.1:47600
```

Each stand-in machine has its own node and its own address on that
tailnet, in its own data folder. Signing in on the page instead (the
apps' Settings, Tailscale) shows headscale's address for it, which
`headscale auth register --auth-id ID --user rig` approves. A phone app in
an emulator reaches the same server at `http://10.0.2.2:51500`, and one in
the iPhone simulator at `http://127.0.0.1:51500` on its Mac (carried there
with `ssh -R`).

**Local Network** on a stand-in machine listens on this computer's real
network and announces itself there, so give it a port of your own and
keep the run short: `scripts/standin.sh host server restart
--local-network --port 51508`. The stand-in machines' own addresses are
loopback ones that everything reaches, so to see a device find a computer
by its announcement alone, start that host where its roster address does
not lead (`--listen` on another loopback address).

### Stock Desktops in Virtual Machines

The stand-ins share one machine, its GPU and its desktop. To see what a
person meets on a desktop as its distribution ships it (GNOME on
Wayland, no NVIDIA GPU, Fedora's `ffmpeg-free`), `scripts/linux-lab.sh`
runs stock Fedora Workstation and Ubuntu desktop installs as virtual
machines, on a tailnet of their own whose control server is
[headscale](https://headscale.net) (BSD-3-Clause, a lab tool only:
nothing of it ships), run as you on loopback. Nothing joins your own
tailnet, and the machines have no window on your desktop, no sound
device of yours and no clipboard of yours: their screens are VNC sockets,
driven through QEMU.

```sh
scripts/linux-lab.sh base fedora45     # once: installs Workstation unattended (10 to 20 minutes)
scripts/linux-lab.sh create laptop     # a machine from it, in seconds (a copy-on-write disk)
scripts/linux-lab.sh create desk
scripts/linux-lab.sh up laptop desk    # starts them and the network (about a minute)
scripts/linux-lab.sh tailnet laptop    # Tailscale from its own repository, joined to the lab's tailnet
scripts/linux-lab.sh tailnet desk
scripts/linux-lab.sh copy desk target/package/pace-remote-*-fedora45-x86_64.rpm
scripts/linux-lab.sh ssh desk 'sudo dnf install -y ./pace-remote-*.rpm'
scripts/linux-lab.sh login desk        # signs in at GDM, as a person would
scripts/linux-lab.sh shot desk desk.png
scripts/linux-lab.sh click desk 640 400; scripts/linux-lab.sh type desk 'pace'; scripts/linux-lab.sh key desk ret
scripts/linux-lab.sh down              # shuts every lab machine down
```

`base ubuntu2604` does the same with Ubuntu's desktop installer
(`create pc ubuntu2604`). `snap NAME TAG` and `revert NAME TAG` keep a
machine as it is and go back to it; `forget NAME` deletes it, and
`--help` has the rest.

- **What is not stock:** each machine has OpenSSH with the lab's key,
  `sudo` without a password for its user, and a second network card on a
  private LAN (a UDP hub on loopback, `scripts/lab/hub.py`) where
  Tailscale finds a direct path between them. Everything else is the
  distribution's own install, updated at install time.
- **Where it keeps things:** `~/.local/share/pace-remote-lab`
  (`PACE_LAB`), outside any checkout: the
  installers (7.3 GB), the base
  images (about 6 GB each on disk, 40 GB at most) and one copy-on-write
  disk per machine (2 to 3 GB after a walk), headscale's state, logs, and
  `secrets/` (the lab user's password, the lab's SSH key and the
  tailnet's pre-auth key, readable only by you).
- **An SSH login starts the user's services** (`systemd --user`), so a
  host installed as a service starts at boot when the lab logs in to
  check on a machine, where on a real computer it waits for someone to
  sign in. Sign in with `login` before judging what a restart does.
- **The system service is tried here and nowhere else.** A host that
  starts with the computer ([linux.md](linux.md#the-system-service))
  needs root to install and a login screen to show, which the stand-in
  fleet has neither of. Build the package (`scripts/package.sh rpm`),
  install it in a machine, `sudo pace share on --system`,
  restart the machine and open it from another with nobody signed in.
  To try a change without a package each time, copy the new
  `pace-host` over `/usr/bin/pace-host` in the machine and restart
  `pace-host-system.service`, `pace-host-keeper.service` and the
  owner's `pace-host-helper.service`. To try it with the built-in
  Tailscale, leave the Tailscale app out, `pace tailnet control
  http://control.example:48400`, and sign in with a key from a file before
  turning the service on (add `control.example` to the machine's
  `/etc/hosts`, as `scripts/linux-lab.sh tailnet` does).
- **Ports and names:** 48400 to 48402 for headscale, 48410 for the hub,
  48420 plus the machine's number for its SSH, 48430 plus it for its end
  of the LAN. The machines reach headscale through their default
  gateway, which passt maps to this computer's loopback, under the name
  `control.example`; their tailnet names end in `tailnet.example`.

## Local CI

The workflows in `.github/workflows/` run only when started by hand (and
the release workflow on a `v*` tag), and the checks run on your machine
instead:

```sh
scripts/ci.sh            # everything below except the smoke stream
scripts/ci.sh --quick    # the test-key checks, format, clippy, tests and the docs
scripts/ci.sh --smoke    # everything, then a few seconds of the real stream
```

It works from any directory, runs the checks in order, stops at the first
failure with what to do about it, and ends with a summary of each step and
its time:

| Step | What it checks |
|---|---|
| No test keys | No crate turns on `pace-update`'s `test-keys` feature, whose key's secret half is public, nor `pace-network`'s `test-seams` ([Test Switches and Releases](#test-switches-and-releases)) |
| Format | `cargo fmt --all --check` |
| Clippy | `cargo clippy --all-targets -- -D warnings` |
| Tests (release) | `cargo test --release`, the tests that compare documents with the code among them ([below](#the-docs-step)) |
| Docs | `scripts/check-docs.py`: the documentation against itself, the brand kit's tokens and its parity table ([below](#the-docs-step)) |
| Release ignores test switches | Full run only: the release programs do not hold the name `PACE_WAKE_TEST`, which they would only if they read it |
| Dependency licenses and sources | `cargo deny --locked check licenses bans sources`, with the policy in `deny.toml` |
| Security advisories | `cargo deny --locked check advisories`, against RustSec's database (fetched over the network) |
| Third-party notices | `THIRD_PARTY_NOTICES.md` matches `Cargo.lock` (`scripts/notices.sh --check`) |
| Shellcheck | `shellcheck` on `scripts/` and `packaging/`, with the settings in `.shellcheckrc`; skipped, and said so, when shellcheck is not installed |
| Android app | `scripts/build-android.sh lint`: `crates/pace-client` compiles for Android, the Kotlin app compiles against its bindings (a new case in an enum the apps share needs a branch in each), and Android lint finds no error in the app (an API newer than its minSdk called without a version check, which crashes on an older Android, among them); skipped, and said so, when no Android NDK is installed. The Swift app builds only on a Mac (`scripts/build-apple.sh sim`) |
| Fuzz targets compile | `scripts/fuzz.sh check`: every target in `fuzz/` still compiles against the parsers, without being built or run ([Fuzzing](fuzzing.md)); skipped, and said so, without a nightly toolchain and cargo-fuzz |
| Web page for WebAssembly | `scripts/build-web.sh check`: `crates/pace-web` and what it uses of `pace-protocol` lint clean for the browser ([web](web.md)); skipped, and said so, without the `wasm32-unknown-unknown` target |
| Smoke stream (`--smoke`) | Runs `scripts/measure.sh --seconds 5`; fails if no frame was presented, or if keyframes were requested with no packet loss configured |

**Faster builds.** Two optional tools make every build quicker, most of all
with several checkouts or worktrees side by side: [sccache](https://github.com/mozilla/sccache)
caches compiled crates across them, and [mold](https://github.com/rui314/mold)
links far faster than the default linker. Set them for your own machine
in `~/.cargo/config.toml`, not in the repository:

```toml
[build]
rustc-wrapper = "sccache"

[target.x86_64-unknown-linux-gnu]
linker = "clang"
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

(`sudo dnf install sccache mold clang` on Fedora.) Give each worktree its
own `target/`; a shared one makes builds queue on Cargo's lock. With
sccache, choose a worktree's folder with `--target-dir`, not
`CARGO_TARGET_DIR`, which sccache counts in its cache key.

The tools it needs beyond Rust, installed without root:

```sh
cargo install cargo-deny --locked
cargo install cargo-about --locked --features cli
```

ShellCheck is `sudo dnf install ShellCheck` on Fedora. The shell scripts
share `scripts/common.sh`: `root` (the checkout), `die`, `need` (a tool,
and how to get it) and `help_asked`, which prints the comment at a
script's top for `--help`. So every script answers `--help` with the
words in its file, and a new script starts by sourcing it and documents
itself in that comment. The smoke stream
needs what `scripts/measure.sh` needs (below); set `PACE_MEASURE_DISPLAY`
and `PACE_MEASURE_PORT` to keep it off displays and ports in use.

To run the quick checks before every push, install the git hook, which
runs the repository's `.githooks/pre-push`. It is opt-in, refuses to
replace a pre-push hook it did not write, and is skipped for one push with
`PACE_SKIP_CI=1 git push`:

```sh
scripts/install-hooks.sh                # install
scripts/install-hooks.sh --uninstall    # remove
```

### The Docs Step

Many people edit the same documents, so the checks cover them too, and a
change to the docs alone can fail. Both halves run in `--quick` as well:
the script in about a second, and the Rust tests named `docs_*` with the
rest of the tests. Each failure names the file, the line and what to fix:

| Check | What it catches | Where |
|---|---|---|
| Code fences | A fence opened and never closed, which turns the rest of the page into code | `scripts/check-docs.py` |
| Links | A relative link to a file that does not exist, or to an `#anchor` no heading makes (GitHub's rules: lowercase, punctuation dropped, spaces as hyphens) or no `<a id>` names | `scripts/check-docs.py` |
| Test vectors | Every test in `docs/protocol.md`'s Test Vectors table exists | `scripts/check-docs.py` |
| An old name | Any earlier name of the product, in any spelling, in any tracked file | `scripts/check-docs.py` |
| Tokens | Each platform's generated constants (`crates/pace-brand/src/tokens.rs`, `Tokens.swift`, `Tokens.kt`) are what `brand/tokens.json` makes, and no theme (`pace-brand`, `pace-app`'s `theme.rs`, `Theme.swift`, `Theme.kt`) writes a color, size or timing as a literal, nor a file that draws the shared components (`Components`, `FlowView`, `Notices`, the desktop's widgets and flow, the viewer's kit) a color or one of the kit's opacities; a line that must keep one says why after `// not a kit color:` ([brand/README.md](../brand/README.md#changing-the-kit)) | `scripts/check-docs.py` |
| Parity | Every shared component in [brand/README.md](../brand/README.md#parity)'s parity table is defined, by the name the table gives it, in the core and on every platform. A scoped name (`Walk::status_row`, `widgets::switch`) is looked for by its last part, comments do not count, and every block a flow can show has a row unless it is only words | `scripts/check-docs.py` |
| The protocol | Every control and sharing message has a row in `docs/protocol.md` whose Fields cell names all its fields; every object inside one (a monitor, a wake card) and every signed document (the roster, a succession) has its keys named together in one table, cell or paragraph; every enumerated value appears | `crates/pace-protocol/tests/docs.rs`, `crates/pace-network/tests/docs.rs` |
| The settings sample | `docs/getting-started.md`'s sample of `pace share` lists every setting with its default | `docs_getting_started_shows_every_setting` in `crates/pace-host/src/settings.rs` |

Run the script alone with `python3 scripts/check-docs.py`; it needs only
Python 3. The protocol check takes the names from the code, so a new
message or field fails it until the document describes it. It cannot
tell whether a field's type, optionality or meaning is right, and it
does not read the binary layouts (datagrams, input events), which the
test vectors pin instead.

### The License Policy

Every Rust dependency must be under a permissive license: MIT, Apache-2.0,
BSD, ISC, Zlib or Unicode. GPL, LGPL and AGPL crates fail the check: a crate
is compiled into the program, so dynamic linking does not apply to it. The
few exceptions are listed in `deny.toml`, each with its reason:
`option-ext` and UniFFI's crates under MPL-2.0, which is copyleft per file
only, used unmodified; two crates under BSL-1.0 (Boost, permissive) for the
Windows clipboard; and one under CDLA-Permissive-2.0 that no Pace Remote
program compiles in. New exceptions need a written reason there too, and
so does any ignored security advisory.

Crates come from crates.io only; a git dependency fails the sources check
until it is added to `deny.toml` on purpose.

### Third-Party Notices

`THIRD_PARTY_NOTICES.md` is generated: never edit it by hand. Its first
part, for what is not a Rust crate (the vendored NVENC, VA-API and AMF
headers, the graphics driver libraries, Opus, PulseAudio, PipeWire,
libxkbcommon, SDL3, FFmpeg, OpenH264, NSIS, the AppImage runtime,
Tailscale and the fonts), is written in the template
`scripts/notices.hbs`; then comes every crate's license, found by
`cargo-about` using `about.toml`, and last the Go modules the built-in
Tailscale links and the libraries the Android app links
(`scripts/notices-apps.py`). After changing dependencies or the
template:

```sh
scripts/notices.sh
```

It runs offline, so the crates' part depends only on `Cargo.lock`. The Go
part needs Go and `go/tailnet`'s modules downloaded (`scripts/build-tailnet.sh`
does that), and the Android part Java and `.deps/gradle`
(`scripts/build-android.sh` does that); without them the script keeps that
part of the committed file as it is, and says so.

## Measure

**Performance is measured, not assumed.** A change to capture, encode,
transport, decode or present reruns the measurement and updates
[performance.md](performance.md) when the numbers move.

```sh
scripts/measure.sh                      # 15 s at 60 fps, desktop content
scripts/measure.sh --fps 120
scripts/measure.sh --beacon-hz 2        # an idle desktop: one change every 500 ms
scripts/measure.sh --motion             # full-screen 60 fps test pattern too
scripts/measure.sh --loss 2             # drop 2% of video packets at the viewer
scripts/measure.sh --decoder software   # or vulkan, cuda, vaapi
scripts/measure.sh --text               # the text-heavy test screen, a new page every second
scripts/measure.sh --codec hevc --chroma 444 --bitrate 4000
# idle, then busy, through a simulated 2 Mb/s path, keeping the host's rate trace
scripts/measure.sh --beacon-hz 2 --motion-at 14 --seconds 20 \
  --relay "rate=2000 delay=20" --trace-dir /tmp/run
# coming back: a 20 s outage, the host restarted (or killed), the viewer stopped
scripts/measure.sh --seconds 36 --relay "delay=20" --relay-steps "8:outage=1;28:outage=0" --trace-dir /tmp/run
scripts/measure.sh --seconds 28 --relay "delay=20" --host-restart 8:2:KILL --trace-dir /tmp/run
scripts/measure.sh --seconds 48 --relay "delay=20" --viewer-stop 8:30 --trace-dir /tmp/run
# the screen's own 1080p (the default is 1024x576, the offscreen viewer's display)
scripts/measure.sh --motion --full-resolution
# a build saved from before a change, in turn with the new one
PACE_MEASURE_BIN=/path/to/saved/programs scripts/measure.sh --motion
```

It starts a throwaway 1920x1080 X server (`Xvnc`, display `:57` and UDP
port 47657; `PACE_MEASURE_*` choose others and which programs run,
[The Scripts' Variables](#the-scripts-variables)),
runs `pace-beacon` on it, a host capturing it, and a viewer
over loopback through SDL's offscreen driver, which uses the GPU but opens
no window. It prints the viewer's report as JSON (`--out FILE` saves it).
It needs `Xvnc` and `xdpyinfo` (TigerVNC's server and the X utilities), an
NVIDIA GPU, and `ffplay` for `--motion`. Without an NVIDIA GPU you cannot
take the before-and-after run a change to the frame path needs: say so
under "Not checked" in the pull request. What each number means is in
[performance.md](performance.md#what-each-number-means).

`--codec auto|h264|hevc|av1` and `--chroma auto|420|444` set what the host
streams, and the report records what was asked for (`codec`, `chroma`) and what the
session used (`codec_used`): with `auto` it depends on the GPU and the
viewer, and it may change during the run (the host's log says when and
why). `--bitrate` caps the host's bitrate, in kb/s.

**Sound.** The host sends sound only when `PACE_MEASURE_AUDIO_SOURCE`
names a source to capture (`default`: the default output, through the
PipeWire stream a real host uses), and the viewer plays into SDL's dummy
driver unless `PACE_MEASURE_AUDIO_SINK` is set. Both belong to a private
sound server with null sinks (never the desktop's own; `default` is
refused unless `PIPEWIRE_RUNTIME_DIR` and `PULSE_SERVER` name another
server). SDL plays to the server's default sink, so make the viewer's
sink the default, and point the host at the signal's sink with
`PIPEWIRE_NODE=sink-name`. For the delay, play `scripts/sound-delay.py
signal`'s test sound into the host's sink, link both sinks' monitors'
left channels into a third, record that, and `scripts/sound-delay.py
read` gives each burst's delay end to end. For clicks, dropouts and
bandwidth, play `scripts/sound-quality.py signal sine` (or `noise`),
record the viewer's sink, and read it with `scripts/sound-quality.py
read`; `PACE_SOUND_TAP` beside it keeps what the buffer handed the
device, to tell the player's faults from Pace Remote's
([performance](performance.md#sound)).

**AV1 without an AV1 GPU.** `cargo build --release -p pace-host --features
standin-av1`, run with `PACE_TEST_AV1_ENCODER=1`, adds a stand-in encoder
that pipes frames to the `ffmpeg` program (SVT-AV1). A session then
negotiates, streams, changes format and decodes real AV1 on a GPU that
cannot encode it. It is in no release, and says nothing about a real
encoder's speed or bitrate.

**Through a slow network.** `--relay` puts `pace-relay` (built with the
workspace, never shipped) between the viewer and the host, on the port
after the host's; it imitates a link with a rate limit, a delay and
jitter, Wi-Fi's stalls, random or bursty loss, a tail-dropping queue and
a path MTU that drops larger packets without a word (`mtu=1280`, a
tailnet's), each direction on its own (`scripts/measure.sh --help` lists the keys, and the top of
`crates/pace-measure/src/bin/pace-relay.rs` says what each does). A stall (`spikes`, how
many a second on average) is what a radio does now and then: it delivers
nothing for 30 to 80 ms (`spike_min`, `spike_max`), then everything it
held at once, in order. It adds delay without taking capacity away, so a
rate controller must not take it for a queue; `delay=4 jitter=6
spikes=3` is roughly a home Wi-Fi path. `--motion-size 320x180` makes
the `--motion` pattern a small window instead of the whole screen, a
light stream. `--relay-steps` changes the relay during the
run, and `--trace-dir` keeps the host's rate controller each tick
(`rate.trace`, from `PACE_RATE_TRACE`), each frame its encoder made
(`frames.trace`, from `PACE_FRAME_TRACE`: the frame's size, its
quantizer, the bitrate and frame rate it was made at, and how long the
capture waited for room in the viewers' queues before it, a quiet link
not counted), the viewer's
frame rate and delay each second (`view.trace`, from `PACE_VIEW_TRACE`)
and the relay's own log. `PACE_VIEW_FRAME_TRACE` names a file the
viewer writes a line to for each picture it shows, stage by stage (host,
network, decode, present), which says where a late picture was late;
`scripts/versus.sh` keeps it for every run as `view-frames.trace`:

```sh
scripts/measure.sh --motion --relay "rate=2000 delay=20 queue=300"
scripts/measure.sh --motion --click-every 1000 --relay "rate=2000 delay=150 loss=2 queue=600"
scripts/measure.sh --motion --seconds 70 --relay "rate=20000 delay=20" \
  --relay-steps "15:rate=1000;35:rate=20000"
scripts/measure.sh --motion --relay "rate=20000 delay=20" --relay-steps "15:outage=1;25:outage=0"
scripts/measure.sh --motion --relay "rate=2000 delay=20" --send-file big.bin
scripts/measure.sh --beacon-hz 2 --seconds 40 --relay "delay=4 jitter=6 spikes=3"
```

`PACE_TEST_EMPTY_ENCODER=1` in a host's environment throws away every
frame its encoder makes, as an encoder that returns nothing would, so the
host never sends a picture: to see what both ends say (the host's log
after 3 s, the viewer's No Picture panel). Off unless set; the host warns
in its log when it is on. For example, with a viewer window on a second
throwaway display:

```sh
PACE_NO_AUDIO=1 PACE_TEST_EMPTY_ENCODER=1 pace share now --display :94 --listen 127.0.0.1:47920 &
PACE_NO_AUDIO=1 DISPLAY=:95 SDL_VIDEODRIVER=x11 pace open 127.0.0.1:47920 --window 1280x720
```

`PACE_FAIL_SCREEN` in a host's environment makes a screen a viewer asks
for fail to be made: `make` every one, `remake` only one made again for a
screen that turned or changed size. The viewer should then get a black
picture, **No picture from** the host with the reason and **Try Again**,
and never one of the host's own monitors; blanked monitors should stay
blank. `pace doctor screen --size 2420x1668 --then 1668x2420` shows the
same without a viewer. `only` makes an X11 host behave as a Mac with no
display of its own lit does: a screen asked for beside its monitors is
held back, and the device asks **Use This Device as studio's Only
Screen?** (`pace open studio --second-screen` is the short way there).

`PACE_TEST_LOW_RUNG_FAILS=1` in a host's environment makes the second
encoder, the one for devices that cannot keep up with the first
([architecture](architecture.md#several-viewers-of-one-computer)), refuse
to open, as a GPU with no encode session left does: to see every device
share one picture again, the host say so in its log, and the fast
device's statistics name the one that holds it down. To see the second
encode itself, put one of two devices behind a slow link:

```sh
scripts/measure.sh --motion --viewers 2 --watcher-relay "rate=3000 delay=20" --trace-dir /tmp/run
scripts/standin.sh link studio rate=3000 delay=20   # then: view studio --direct, and view studio --as tablet
```

`PACE_TEST_ENCODER_STOPS=N` in a host's environment treats a GPU's
encoder as stopped after N frames of a session, as a driver that fails
would: to see the host mark it failed and close the connection, the
viewer connect again by itself, and the next session run on the next
encoder (software, when the GPU has one encoder), with the viewer saying
"It now encodes with ...". The software encoder is never stopped by it.

To time capture and encoding alone, with no network or viewer:

```sh
pace doctor bench --display :57                   # every encoder this computer has, one after another
pace doctor bench --display :57 --encoder nvenc   # one encoder, in detail
pace doctor bench --display :57 --encoder nvenc --codec hevc --chroma 444
```

`--full` grabs the whole screen every frame, as a game would change it.
Without `--encoder` the report names each encoder with its GPU and
driver, and says why one was passed over: it is what to paste into an
issue ([windows.md](windows.md#encoding-on-the-gpu),
[linux.md](linux.md#encoding-on-the-gpu)).

**The Windows GPU path on a computer with no GPU.** Two switches let a
virtual machine with a basic display adapter carry a real session
through everything around a vendor's encoder, so that only the encoder
itself is left for real hardware:

- `PACE_MF_SOFTWARE=1` with `--encoder mf` lets Media Foundation's path
  take Microsoft's own H.264 encoder, which runs on the CPU, where there
  is no GPU's transform: the color conversion on Direct3D's software
  device, the transform's settings, a keyframe on demand, a bitrate
  changed while it runs, the trial. Without both, that encoder is never
  a candidate.
- `PACE_TEST_GPU_CAPTURE=1` makes Desktop Duplication's capture read
  the desktop image as a texture even where the driver keeps it in
  system memory, so the capture has a picture "on the GPU" for the
  encoder to read in place, as it has on a real one.

Set both in the environment of the host. The service takes its own from
its entry in the registry, read when it starts, and its capture helper
inherits them:

```powershell
New-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\PaceRemoteHost" -Name Environment -PropertyType MultiString -Value @("PACE_MF_SOFTWARE=1", "PACE_TEST_GPU_CAPTURE=1") -Force
Restart-Service PaceRemoteHost
```

With `encoder mf` set, it then logs `encoding beside the capture with
Microsoft H.264 (software): the picture stays on the GPU`
([Windows](windows.md#encoding-on-the-gpu)).

To measure picture quality, how close the viewer's screen comes to the
host's:

```sh
scripts/quality.sh --codec hevc --chroma 444 --bitrate 4000 --keep shots/
```

It shows the text-heavy test screen (`scripts/text-screen.py`) on one
throwaway X server and opens a real viewer window, at 1:1 scale, on a
second (the display after `PACE_MEASURE_DISPLAY`). For each page it waits
for the picture to settle, captures both screens, and reports PSNR and
SSIM for luma and each chroma plane, compared in BT.709 limited-range YUV
4:4:4. It needs ImageMagick's `import`, ffmpeg, and Python 3 with Tk and
Pillow (`python3-tkinter`, `python3-pillow`). `--keep` saves the captures.
To see how soon a turned page is sharp, `--at 0.15,0.3,0.6,1.2,2.4`
captures the viewer at each of those times after a turn, and `--relay`
puts `pace-relay` in front of the viewer as `scripts/measure.sh` does:

```sh
scripts/quality.sh --decoder software --relay "rate=2000 delay=20" --at 0.15,0.3,0.6,1.2,2.4
```

`scripts/text-screen.py` draws an editor and a terminal of small colored
text on a dark background, with window chrome, from this repository's own
source under a neutral path and prompt. It is drawn as pictures, so the
pixels are the same on every machine for a given checkout. Its terminal
shows a failing test in red, the color 4:2:0 handles worst; `--passing`
shows a clean run instead, for pictures, and is never used for measuring.

`pace-beacon --display :57` draws a timecode that `pace open NAME --beacon`
reads back from the video; with it, `--click-every-ms` clicks the beacon
that often, to time a click to the picture that shows it.

### Beside Sunshine and Moonlight

`scripts/versus.sh` measures this project and Sunshine with Moonlight the
same way: the same test content on the host's display, the same shaped
network between host and client, and the same instrument reading the
client's display from outside either viewer. The method and the
results are in [performance.md](performance.md#beside-sunshine-and-moonlight).

```sh
scripts/versus-get.sh            # Sunshine and Moonlight, pinned and checksummed, into target/versus/
scripts/versus.sh --client-display gpu --decode gpu --scene motion --runs 3
scripts/versus.sh --client-display gpu --decode gpu --scene typing --clicks
scripts/versus.sh --client-display gpu --decode gpu --scene motion --fps 120
scripts/versus.sh --client-display gpu --decode gpu --scene motion \
  --link "rate=5000 delay=20" --rival-bitrate 4000
scripts/versus.sh --client-display gpu --decode gpu --scene motion --link "delay=20" --outage 1
scripts/versus.sh --client-display gpu --decode gpu --scene motion --product pace \
  --link "rate=5000 delay=20" --seconds 30 --step "12:rate=20000"   # a link that gets faster
scripts/versus.sh --client-display gpu --decode gpu --scene typing --switch 8:motion \
  --link "rate=2000 delay=20" --rival-bitrate 1600   # typing that turns into a video
scripts/versus.sh --client-display gpu --decode gpu --scene motion --quality
scripts/versus.py report target/versus/runs/*/   # one Markdown table over many runs
```

**A wlroots desktop.** `--host-display hypr` puts the host's picture on a
private headless Hyprland, nested in a headless labwc, which this
project's host reads with `wlr-screencopy` as on a Sway or Hyprland
desktop; Sunshine is not set up for it, so it runs with `--product pace`.
Both come from a tree of their own made in an Arch Linux container
(`scripts/versus-get.sh hyprland`, with podman); the lab shows them no
graphics card. Its `scene_frames` say how many of the scene's pictures
the client's screen skipped, which is what a capture that misses a
refresh shows as.

```sh
scripts/versus-get.sh hyprland
scripts/versus.sh --client-display gpu --decode gpu --host-display hypr --product pace \
  --scene motion --runs 3 --pace-ab "before:PACE_BIN=DIR"
```

**What streaming costs a game.** `--scene game` runs a GPU-heavy game
load, Unigine Heaven (free to use, not open source; fetched by
`scripts/versus-get.sh game` and run only as a tool), on a GPU-backed host
display, and records the game's own frame times through a small preloaded
logger (`scripts/frametime.c`), beside the host's CPU per thread, every
core, the display server's and KWin's CPU, and the GPU's engines and PCIe
traffic (`nvidia-smi dmon`). `--product all` runs the game alone, with
this project streaming it and with Sunshine and Moonlight, turning the
order each round; `--pace-ab NAME:ENV` adds this project with a switch
set (`PACE_BIN=DIR` among its words runs another build, such as the one
from before a change). `versus.py game` prints the table, each product beside the game
alone. The method and the numbers are in
[performance.md](performance.md#what-streaming-costs-a-game).

```sh
scripts/versus-get.sh game
# The lab in a scope of its own beside the desktop's apps, so builds in
# the background do not take the game's processor time.
systemd-run --user --scope scripts/versus.sh --scene game --host-display gpu \
  --product all --runs 3 --pin-host 0-11 --pin-client 12-15
systemd-run --user --scope scripts/versus.sh --scene game --host-display gpu \
  --host-capture kwin --product all --pace-ab "shm:PACE_DMABUF=0" --runs 3 \
  --pin-host 0-11 --pin-client 12-15        # KDE Plasma's screencast, DMA-BUF against shared memory
scripts/versus.py game target/versus/runs/*/
```

The game's display is a rootful Xwayland on a private headless KWin that
sees only the GPU's render node: the card nodes, which drive real
monitors, `nvidia-modeset` and the input devices are hidden from the whole
lab, and it refuses to start if one is still visible. Heaven does not end
on SIGTERM; the lab's cleanup kills it.

A number is only as quiet as the machine was: each run's result holds
the load average at its start and end (`load_start`, `load_end`), and
the published table kept only runs that began after the load average
fell under 4.5 and saw none over 6, running a pair again otherwise.
After an outage, the link's return is taken from `pace-relay`'s own log
line, since it reads its settings a moment after the script writes them.
`--pace-env`, `--pace-host` and `--pace-view` pass an environment and
options to this project's host and viewer, for traces and for trying a
setting (`--pace-host "--encoder-preset p3"`, `--pace-view "--present
copy"`).

What it starts, all inside a private user, network and mount namespace
(`unshare`, no root):

- **Two machines on one computer.** The host and the client each get a
  network namespace; `pace-relay --between` joins them through a TUN
  device in each and shapes everything that crosses (TCP, UDP and ICMP
  alike) with the same model as its UDP mode, so both products cross the
  very same link. `--link` takes its settings. Nothing in the lab can be
  reached from this machine's network: check with `ss -tulpn` while it
  runs.
- **The host's display**, `Xvnc :400`, showing `pace-scene` (`typing`,
  `pauses`, `scroll` or `motion`, drawn from pictures
  `scripts/versus-assets.py` makes; each frame carries its number in a
  strip under the beacon) and `pace-beacon`. `pauses` types for two
  seconds and holds the page still for four, with the beacon nearly
  still, for what the host makes of a page that stops changing; with
  `--quality` each scored frame's SSIM and PSNR are kept in its
  `quality.json`.
- **The client's display**, `:401`: Xvnc, or with `--client-display gpu`
  a rootful Xwayland on a private headless KWin, drawn by the GPU.
- **The instrument**, `pace-scope`, grabbing a small region of the
  client's display about every half millisecond (MIT-SHM) and writing
  when each new timecode appeared there. With `--clicks` it clicks
  through the viewer (XTest); with `--quality` it saves whole frames,
  which `scripts/versus.py` scores against the frame `pace-scene
  --render` makes (SSIM, PSNR and VMAF, with ffmpeg).

Sunshine is kept off the real network and the desktop: the system
D-Bus (its mDNS goes through Avahi), the session's runtime folder (sound,
the session bus, Wayland), `/dev/uinput` (its virtual input devices
would reach the live desktop) and X displays below `:400` are hidden in
the lab; UPnP is off; its web interface gets a random login that is never
written down, and pairing PINs go to it on stdin (`-0`). Everything
lives under `target/versus/`, which Git ignores. The script refuses
displays below `:55`, and `:400` and `:401` if they are in use
(`--displays H,C` picks others).

## Demo Mode and Sharing

The app's `--demo-tailnet FILE` ([getting-started.md](getting-started.md#trying-it-on-one-computer))
stands in for Tailscale so several stand-in machines can run on one
computer; `crates/pace-app/demo-tailnet.json` shows the format. A device's
`os` picks the glyph on its card. `join_port` makes Join a Fleet wait, and
Make Admin offer the key, on this device's loopback address at that port.
`state` (`NeedsLogin`, `Stopped` or `missing`) pretends Tailscale is signed
out, off or not installed. `replace` swaps text in what `pace doctor`
reports, such as a real tailnet name, for examples. In that mode **Share This Computer never installs a service**, and
neither does the start that follows Join a Fleet with sharing on (on
first run or Share This Computer under This Computer): a service shares the desktop session the service
manager knows, which on a development machine is its owner's. Instead the
app starts the host engine, `pace-host`, as its own child, listening
on the demo file's port for this device, on Linux with `--display $DISPLAY --backend
x11` (the app's own throwaway display), logging to
`<data-dir>/app/logs/demo-host.log`. Turning it off, or the app ending,
stops it, and This Computer says "A stand-in's host runs it while this
app runs, never a service." A device whose demo entry has no `port` refuses to share, so the
host can never listen on the real tailnet address.

The seam is the demo flag itself, which nobody passes by accident; there
is no environment variable. `scripts/standin.sh app` runs the app that
way, as a stand-in machine on its own display. The real service path
(`pace share on`) is not exercised this way; see
`docs/verification.md`.

## Waking Stand-In Machines

Wake-on-LAN cannot be watched without a sleeping machine and, on a
real network, a packet capture that needs root. So a build of `pace-host`
and `pace` with pace-network's `test-seams` feature reads one test-only
environment variable, `PACE_WAKE_TEST`, the path of a JSON file that
stands in for the machine's network adapters and says where every magic
packet is delivered instead of a broadcast address. A release never
reads it: build the programs for this on purpose, into a target
directory of their own so the release programs stay clean,

```sh
CARGO_TARGET_DIR=target/seams cargo build --release -p pace-host -p pace-cli \
  --features pace-network/test-seams
```

and give the host a file like this one:

```json
{
  "adapters": [
    {"name": "enp4s0", "mac": "02:00:5e:00:00:5d", "kind": "wired",
     "network": "192.0.2.0/24", "broadcast": "192.0.2.255",
     "gateway": "02:00:5e:00:00:01", "wake": "on", "address": "192.0.2.20"}
  ],
  "send_to": "127.0.0.1:48399"
}
```

It is off unless set, and nothing sets it: a host started with it
publishes these adapters in its wake card instead of its own, and
sends packets from loopback to `send_to`; its report still says where
each was meant for (a stand-in adapter's broadcast address, or
255.255.255.255). The stand-in adapters must describe a machine as every
card must (protocol.md section 5.5): a broadcast address that is their
network's own, at most 8 of them. Give each stand-in host its own
file on the same made-up network (`192.0.2.0/24` is reserved for
documentation), stop one host, run `pace wake` against it, and listen on
`send_to` with a few lines of Python: a magic packet is 6 bytes of `ff`
and the hardware address 16 times. Starting the stopped host again when
the packet arrives stands in for it waking; what that showed is in
[Platform Status](platform-status.md#linux). The same stands in for a
session's own Wake: open the stopped host's screen from the app or a
phone ("Couldn't reach studio", with Wake), or stop the host while its
screen is open (the reconnecting banner's Wake). The other host must be
a `test-seams` build too, since it is the one that sends the packet.

## The Guest Web Page

A guest can watch a computer in a web browser with nothing installed
([web.md](web.md) says what the guest gets). The page connects straight to
the computer over WebTransport; nothing goes through a server of the
project's, and the site only serves the page.

| Page | |
|---|---|
| Where it lives | `apps/web`: the page, its scripts and styles, and the headers its site sends (`_headers`, one block for each path) |
| What it shares with the apps | `crates/pace-web`, Rust built for the browser: pace-protocol's messages, the proof, reassembly, receiver reports, input, the session's rules and the words a guest reads |
| How it is built | `scripts/build-web.sh`, into `target/web/` |
| What the computer runs for it | `pace_network::web` (choosing TLS by protocol, HTTP/3 and WebTransport) and `pace_network::guest` (the proof); see [protocol](protocol.md#a-guest-in-a-browser) and [security](security.md#a-guest-in-a-browser) |

### Trying the Page Here

Build the page and serve it on this computer alone, with the headers its site sends:

```sh
rustup target add wasm32-unknown-unknown   # once
scripts/build-web.sh serve                  # http://localhost:8797/guest
```

A computer takes a session only from the project's page (`https://remote.greg.tech`) or one its
owner names. Name the local one on a stand-in host, give it a guest port of its own, and
make an invite:

```sh
scripts/standin.sh up --hosts 1
PACE_GUEST_WEB_ORIGIN=http://localhost:8797 scripts/standin.sh host studio restart --guest-port 47604
scripts/standin.sh as laptop pace guest invite studio
```

Open the invite with the page's address in front of `#` changed to the local one
(`http://localhost:8797/guest#…`) in a browser with a profile of its own, and
choose **Watch in This Browser**. `pace guest allow sam --on studio` lets the guest in,
and `--keyboard-mouse on` gives them the keyboard and mouse
([A Guest on the Stand-In Fleet](#a-guest-on-the-stand-in-fleet)).

`scripts/build-web.sh check` lints the Rust half for WebAssembly; the full `scripts/ci.sh` runs it.

### What the Computer Does for Particular Browsers

Each of these was found by running the browser:

- It never stops the browser's QPACK streams, though it reads nothing from them: Chrome
  ends the connection when they are stopped.
- It ends a session with WebTransport's close capsule and leaves the request stream
  open, then closes the connection half a second later: Chrome 156's page crashes when
  the stream is finished as the specification allows.
- It sends no settings of WebTransport's draft 14: Safari would then wait for flow
  control the computer does not send.

### Publishing the Guest Page

The page is published on the project's site, `https://remote.greg.tech`, at `/guest`.
The site is static files served by Caddy from a repository of its own; pushing its
`main` branch deploys it.

**Nothing on the page's origin may run any script but the page's own.** Everything the
page keeps (each invite's key, a certificate a computer named later, the invite in the
tab) is the origin's, and so is the Origin a computer checks: any other script there
could register a service worker over the page and use them. The site's marketing pages
run none: its Caddyfile sends them `script-src 'none'`. The origin is one constant,
`pace_protocol::guest::web::ORIGIN`, which hosts take browsers from and invite links
start with (`https://remote.greg.tech/guest#…`); `scripts/build-web.sh` reads it and
says where to publish. Links written before the site moved
(`https://greg.tech/remote/guest#…`) are still read by the apps, and that address sends
a browser on to `/guest` with the fragment kept.

`scripts/build-web.sh` makes what the site takes:

| Built here | In the site's repository |
|---|---|
| `target/web/site/guest.html` | `site/guest.html`: the page, at `/guest` |
| `target/web/site/guest-assets/` | `site/guest-assets/`: its scripts, WebAssembly, styles, fonts and pictures, apart from the site's own `/assets` |
| `target/web/Caddyfile.guest` | The lines for those two paths in `Caddyfile`, made from `apps/web/_headers` |

1. Run `scripts/build-web.sh` here. Its headers name the published origin; for a copy
   tried elsewhere, name that one: `PACE_WEB_ORIGIN=http://localhost:8798
   scripts/build-web.sh` (`serve` names its own).
2. Copy `target/web/site/` over the site's `site/` (`cp -r target/web/site/. SITE/site/`).
   It replaces `guest.html` and `guest-assets/` and touches nothing else.
3. In the site's `Caddyfile`, put the lines of `target/web/Caddyfile.guest` in place of
   the guest page's own block (`@guest_page` and `@guest_assets`, or the older `@guest`).
   The first time, two more lines change, so that the site's headers for every other
   path stay off these two:

   ```caddyfile
   @notguest not path /guest /guest-assets/*
   header @notguest Permissions-Policy "camera=(), microphone=(), geolocation=(), payment=(), usb=(), interest-cohort=()"
   ```

   The first in place of `@notguest not path /guest`, the second in place of the
   `Permissions-Policy` line in the site-wide `header` block. That block deletes a header
   (`-Server`), which has Caddy apply all of it after every other `header`, so a
   Permissions-Policy there would replace the page's.
4. Try it in the site's container before pushing, with a stand-in host naming that
   address:

   ```sh
   podman build -t pace-remote-site . && podman run --rm -p 127.0.0.1:8798:80 pace-remote-site
   PACE_GUEST_WEB_ORIGIN=http://localhost:8798 scripts/standin.sh host studio restart --guest-port 47604
   ```

   Open an invite at `http://localhost:8798/guest#…`, and check the headers:
   `curl -sI http://localhost:8798/guest` and `/guest-assets/worker.js` carry the page's,
   `/` and `/privacy` keep `script-src 'none'`.
5. Push the site's `main`, which deploys it.

The app-link files the site serves (`/.well-known/apple-app-site-association` and
`/.well-known/assetlinks.json`) say which builds of the apps may open `/guest` links
themselves ([iPhone and iPad](phone-apps.md#invite-links), [Android](phone-apps.md#release-builds)); they belong to the
site's repository, not this build.

The page's headers, and why:

| Header | Why |
|---|---|
| `Content-Security-Policy: default-src 'none'; script-src https://remote.greg.tech/guest-assets/ 'wasm-unsafe-eval'; worker-src https://remote.greg.tech/guest-assets/; connect-src 'self' https:; style-src 'self'; font-src 'self'; img-src 'self' blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types pace-remote` | Only scripts in the page's own folder run (a CSP source can name a path only with its origin, so `apps/web/_headers` writes `{origin}`, which the build fills in), WebAssembly may be compiled, nothing loads from another site, and nothing may frame it. A script starts only from an address the page's Trusted Types policy made, which it makes for the page's own files (`watch.js`). `connect-src` names only the scheme, since the computer's address is in the invite: the page itself connects nowhere but the computer it names |
| `Referrer-Policy: no-referrer` | The page sends its address to nobody |
| `Permissions-Policy` | No camera, microphone, location, payment or USB; controllers, full screen and the local network for the page itself. Keyboard Lock is not a feature this header names: it works in full screen without it |
| `Cross-Origin-Opener-Policy` and `-Embedder-Policy` | Alone in its process, the page gets the precise clock receiver reports are measured by |
| `Cross-Origin-Resource-Policy: same-origin` (its files) | No other site can load the page's scripts or WebAssembly |
| `Cache-Control: no-cache` | A changed page or script is fetched at once, never mixed with an older one |

The invite is the link's fragment (after `#`), which a browser never sends to the site.
The page reads it once and takes it out of the address bar, so it stays out of the
browser's history, a bookmark and a shared screen; the tab keeps it (`sessionStorage`) so
a reload, and **Join Again** after one, still find it, and closing the tab forgets it. The
page sends it nowhere but to the computer the link names, over a certificate the link
names. A browser keeps one key for each invite, under the link's hash, and forgets it
and any certificate the computer named later when the visit is over for good.

## The Component Gallery

Every component the apps share (buttons and their groups, choice rows,
the kinds of field, banners, notices, the lock chip, large print, the
invite link, steps, codes) is on one page in each app, in its states, for
side-by-side screenshots when checking that the platforms still match
([brand/README.md](../brand/README.md#parity)). Its content is one flow
in the core (`FlowKind::Gallery`, `crates/pace-client/src/flows/gallery.rs`),
drawn by each app's own flow renderer, so the three show the same blocks;
its buttons at the foot raise real notices through the same effects a
flow uses, so a notice's look, its time and holding or putting it away
can be compared too. Nothing in the apps leads to it:

| App | How to open it |
|---|---|
| Desktop | Start `pace-remote` with `PACE_GALLERY=1` in its environment: the gallery takes the place of the pages |
| Desktop viewer | Start `pace-viewer` (or `scripts/standin.sh view studio`) with `PACE_GALLERY=1`: the gallery's notices over the picture, all at once, on the picture's ground at the window's foot |
| iPhone and iPad | Launch with the argument `-PaceGallery YES` (Xcode's scheme, `xcrun simctl launch … -PaceGallery YES`, or the device tool's `--launch-args`) |
| Android (debug builds) | `adb shell am start -n com.paceremote.app/.MainActivity --ez PaceGallery true`; `--ez PaceGallery false` puts the app back |

Its first section, Notices, is the notice in its states, drawn still so
they can be put side by side: over a page one line (with the quiet check,
and with the spinner), two lines with the lamp, one with an action and a
title that wraps; over a picture the same without a mark. The words are
the core's (`gallery_notices`), so every app shows the same ones.

Shoot it in both themes on each platform, at the same scroll positions.
A new shared component gets a block or a row here as it is built.

## Test Switches and Releases

Every switch a developer sets to try something on one computer is in this
table, and each is either compiled out of a release or can do nothing
there that the person setting it could not do anyway. The sections above
say how to use them.

| Switch | Read by | What it does | In a release |
|---|---|---|---|
| `PACE_GALLERY` | `pace-remote`, `pace-viewer` | `1` shows the component gallery in place of the app's pages (the viewer: the gallery's notices over its picture) ([The Component Gallery](#the-component-gallery)); `-PaceGallery YES` on iOS and `--ez PaceGallery true` on Android (debug builds only) do the same | Read: it only shows sample components; nothing in it reaches a computer or the fleet |
| `PACE_STANDIN_ONLY` | every program | The guard ([The Guard for Real Data](#the-guard-for-real-data)): a program will not fall back to the user's own data folder, tailnet address, desktop, router, keyring or TPM, and says what to pass instead | Read: it only refuses. Nothing is admitted, trusted or reached with it that is not without it, so there is nothing for a release to keep out |
| `PACE_NO_AUDIO` | `pace-host`, `pace-viewer` | A non-empty value turns sound off, so a test run never records or plays through the machine's own sound devices | Read: it only takes something away |
| `PACE_SOUND_TAP` | `pace-viewer`, `pace-remote` and the phone apps (`-PaceSoundTap` on iOS, `--es PaceSoundTap` on Android, debug builds) | A file: every sample the session's sound hands the device is copied there, before muting, as raw 16-bit stereo at 48 kHz, for `scripts/sound-quality.py` ([performance](performance.md#sound)) | Read: it writes where whoever starts the program says, what that program plays |
| `PACE_KEY_STORE` | every program | `file` keeps new keys in files, as before the system's stores; `auto` uses the stores even under `PACE_STANDIN_ONLY`, which otherwise means `file`. `.cargo/config.toml` sets `file` for what cargo runs ([Build and Test](#build-and-test)). It never changes where a key that is already kept is read from. An install of the Mac's system service passes it to its launchd jobs; the Linux and Windows services do not receive it | Read: it can only choose a weaker place for a key of the person's own, as they could by other means |
| `PACE_TPM_DEVICE` | every program, on Linux | Another TPM than `/dev/tpmrm0`, or the socket of a software one (`swtpm socket`), which is how the TPM is tried without a chip or without root. Under `PACE_STANDIN_ONLY` no TPM is used unless this names one. A key made in the TPM it names is useless in any other | Read |
| `PACE_TEST_GATEWAY`, `PACE_TEST_GATEWAY6` | `pace-host` | The one router a stand-in machine may ask for a port, and the one IPv6 router (as `fe80::1%eth0`) it may ask for a pinhole ([A Guest From Elsewhere](#a-guest-from-elsewhere)) | Read only under `PACE_STANDIN_ONLY`, and mean nothing without it |
| `PACE_STANDIN_TOUCHPAD`, `PACE_STANDIN_UHID` | `pace-host` on Linux | Under `PACE_STANDIN_ONLY` a host makes no controller touchpad (through `/dev/uinput`) and no `uhid` controller, which the desktop on the same kernel would take for real devices. These let a host in a machine of its own make them | Mean nothing without `PACE_STANDIN_ONLY` |
| `PACE_STANDIN_MICROPHONE` | `pace-host` on macOS | Lets a stand-in machine play into the Mac's Pace Remote Microphone, which it otherwise leaves alone because the Mac's sound is whoever is using the Mac's. `pace share microphone on` under the guard changes nothing on the Mac unless it is given a folder of its own (`--trial-dir`) | Means nothing without `PACE_STANDIN_ONLY` |
| `PACE_PASTEBOARD`, `PACE_DRAG_PASTEBOARD` | every program on macOS; `pace-host` on macOS | A named pasteboard to use in place of the general one, and one to watch for drags in place of the system's, so a test never touches the person's clipboard or reads a real drag | Read only under `PACE_STANDIN_ONLY` |
| `PACE_SIGN`, `PACE_SIGN_BUS`, `PACE_SIGN_DIALOG`, `PACE_SIGN_LINK` | `pace-host`, `pace-remote` | A stand-in host shows its connected sign only with `PACE_SIGN=show`, and on Linux only on the private session bus `PACE_SIGN_BUS` names; it opens a dialog only with `PACE_SIGN_DIALOG` set; and its sign reaches an app only through the link `PACE_SIGN_LINK` names, so a trial never reaches the person's own desktop or app | Mean nothing without `PACE_STANDIN_ONLY` |
| `PACE_AWAY_AFTER` | `pace-host` | Seconds without input at the computer before nobody counts as using it (five minutes otherwise), which decides whether a screen made for a viewer joins as the main one: to try both sides without waiting | Read only under `PACE_STANDIN_ONLY` |
| `PACE_FAIL_SCREEN` | `pace-host` | `make` makes every screen a viewer asks for fail to be made, `remake` only one made again for a screen that turned or changed size; `only` holds back a screen asked for beside the monitors, as a Mac with no display of its own lit does ([Measure](#measure) says what to look for) | Read: it only takes something away; the viewer gets the black picture it gets on such a computer |
| `PACE_TEST_EMPTY_ENCODER` | `pace-host` | Throws away every frame the encoder makes, so the host sends no picture, and warns in its log ([Measure](#measure)) | Read: only someone who can already start that host can set it, and it only takes something away |
| `PACE_TEST_ENCODER_STOPS` | `pace-host` | Treats a GPU's encoder as stopped after that many frames of a session, so the host marks it failed and the next session encodes on the next encoder; the software encoder is never stopped by it | Read: as above |
| `PACE_TEST_LOW_RUNG_FAILS` | `pace-host` | The second encoder, for devices that cannot keep up with the first, refuses to open, as on a GPU with no encode session left, so every device shares one picture | Read: as above |
| `PACE_TEST_SOUND_START_MS` | `pace-host` on macOS | Gives the Mac's sound capture that many milliseconds to start (at most the usual 10 s), so a slow or failed start can be tried; 0 gives up before the start completes | Read: as above; it only takes sound away |
| `PACE_TEST_NO_SCREEN_RECORDING` | the macOS system service's helper | The helper takes the Screen Recording permission as not given and never reads the screen, so a viewer is sent black with the reason, as on a Mac where the permission is off | Read: it only takes the screen away |
| `PACE_TEST_PRESENT_FAILS` | `pace-viewer` | A number: the viewer refuses that many pictures into drawing them from the GPU, then copies them through system memory, as it does when drawing from the GPU really fails | Read: it only takes something away |
| `PACE_TEST_METERED_FILE` | `pace-viewer` | The viewer takes the file's word ("1" for metered) in place of the system's on whether its connection is metered, so a change can be tried without touching a network setting | Read: it only changes what the viewer tells the host about its own link, which `--metered` does too |
| `PACE_TEST_AV1_ENCODER` | `pace-host` | Adds a stand-in AV1 encoder that pipes frames to the `ffmpeg` program ([Measure](#measure)) | Compiled out: read only in a build with the `standin-av1` feature |
| `PACE_TEST_DUMP_BASELINE`, `PACE_TEST_DUMP_RECOVERY` | `pace-host`'s tests | A folder: the encoder tests write a stream there to replay through OpenH264's decoder, and the stream a viewer gets with and without loss, to check decoders with | Compiled out: read only by `cargo test` |
| `PACE_WAKE_TEST` | `pace-host`, `pace` | A JSON file of stand-in network adapters, and where every magic packet goes instead of a broadcast address ([Waking Stand-In Machines](#waking-stand-in-machines)) | Compiled out: read only with pace-network's `test-seams` feature. It would let an environment variable choose where a host sends packets, so `scripts/ci.sh` fails if any crate turns the feature on or a release program holds the variable's name |
| `pace-update`'s `test-keys` feature | every program | Trusts a test key whose secret half is public, for trying an update end to end ([updates.md](updates.md)) | Compiled out. `scripts/ci.sh` checks it the same way, and `pace-release` refuses to sign such a build |
| `PACE_UPDATE_DIE_AFTER`, `PACE_UPDATE_TICK_SECS` | `pace-update`, `pace-host` | The first stops a swap after that many files, as a power cut would; the second shortens how often a computer checks for updates | Compiled out or ignored: each works only in a build with the `test-keys` feature |
| `PACE_RATE_TRACE`, `PACE_FRAME_TRACE`, `PACE_VIEW_TRACE`, `PACE_VIEW_FRAME_TRACE` | `pace-host`, `pace-viewer` | A file for a trace: the host's rate controller each tick, each frame the host's encoder made, the viewer's frame rate and delay each second, and each picture the viewer shows, stage by stage ([Measure](#measure)) | Read: they write a file where the variable says, which the person setting it could write anyway; nothing in them is secret |
| `PACE_QUIC_THREADS` | `pace-host` | How many threads the host spreads its callers' connections over, 1 to 4, in place of half the processors ([architecture.md](architecture.md#why-quic)) | Read: it only changes how that host uses its own processors |
| `PACE_DMABUF` | `pace-host` on Linux | `0` has a Wayland screencast hand over its pictures in shared memory instead of keeping them on the GPU: the way back where the GPU's picture is wrong, and for comparing the two | Read: it only changes how that host's own screen is read |
| `PACE_WAYLAND_CAPTURE` | `pace-host` | `portal` has a GNOME, KDE Plasma or wlroots desktop share through its portal, which asks at the screen ([linux.md](linux.md#wayland)) | Read: it only adds a question |
| `PACE_KMS_GPU` | the Linux system service | `0` reads the console's screens on the processor instead of drawing them on the GPU, the way back where the GPU's picture is wrong ([linux.md](linux.md#the-system-service)) | Read: only root sets the service's environment, and it only changes how that computer's own screen is read |
| `PACE_TEST_CONSOLE` | a Linux host under `PACE_STANDIN_ONLY` | `2560x1440@120` has a whole session show a stand-in screen of that size and rate, painted on the GPU, as the system service shows a monitor: drawn on the GPU at the size sent. The way to see the service's picture change size, with NVENC or VA-API, without its root or a monitor | Read only under `PACE_STANDIN_ONLY`, and means nothing without it |
| `PACE_TEST_CONSOLE` on a Mac | a Mac host under `PACE_STANDIN_ONLY` | `1776x1152@60` has a whole session show made-up pictures in place of the Mac's screen, a small block moving over lines of ink; `1776x1152@60:700/300` moves it for 700 ms and rests for 300 in turn, as a pointer under a hand does. Nothing asks for a permission, and nothing a viewer does reaches the Mac. The way to time its encoder and steering with the real host, also over SSH (`PACE_FRAME_TRACE`, `PACE_RATE_TRACE`) | Read only under `PACE_STANDIN_ONLY`, and means nothing without it |
| `PACE_TEST_GPU` | the Linux system service | `stall` makes opening the console's graphics driver wait forever, as a GPU out of memory was seen to, and `fail` makes it fail at once as out of memory; neither touches the GPU, and either tries it even on a virtual machine's display, so the fallback to reading without it can be tried anywhere ([linux.md](linux.md#the-system-service)) | Read: only root sets the service's environment, and it only takes the GPU away |
| `PACE_KMS_READ` | the Linux system service | `driver` has the service read every framebuffer through the graphics driver, even one it could map as plain memory; `map` fails rather than fall back to the driver ([linux.md](linux.md#the-system-service)) | Read: only root sets the service's environment, and it only changes how that computer's own screen is read |
| `PACE_MF_SOFTWARE`, `PACE_TEST_GPU_CAPTURE` | `pace-host` on Windows | The first lets `--encoder mf` use Microsoft's software H.264 encoder; the second has the capture read the desktop image as a texture where the driver keeps it in memory ([Measure](#measure)) | Read: each only changes how that host's own screen is encoded, by whoever can already start it |
| `PACE_SCALER` | `pace-remote`, `pace-viewer` | `linear` draws a picture shown at another size with the GPU's bilinear filtering, as `--scaler linear` does for the viewer ([using.md](using.md)); `sharp` keeps the sharp scaler even on a software rasterizer, which otherwise draws bilinear, in the viewer and the app's tabs (`--scaler sharp` does the same for the viewer) | Read: a person may set it too |
| `PACE_VSYNC` | `pace-remote` | `1` has the app's window wait for the display's refresh before showing what it drew, as `--vsync` does for the viewer ([using.md](using.md)): no tearing on a desktop without a compositor, a refresh or more of delay on a screen in a tab | Read: a person may set it too |
| `--demo-tailnet FILE` | `pace-remote` | The app believes the device list in the file instead of Tailscale ([Demo Mode and Sharing](#demo-mode-and-sharing)) | Read: it is a command-line flag, which nobody passes by accident; a host it starts listens only on the demo device's loopback address and port, and every other host still asks Tailscale about every caller |
| `-PaceDataDir`, `-PaceListenAt`, `-PaceOpen`, `-PaceNoControllers`, `-PaceControllerTest`, `-PaceFoldPose`, `-PaceFoldCrease`, `-PaceDeckKeyboard`, `-PaceExternalDisplay`, `-PaceMeteredPath`, `-PaceAudioIOBuffer`, `-PaceNoTailnet`, `-PaceKeyDays`, `-PaceTouchTrace` | the phone app | Launch arguments for the simulator; [phone-apps.md](phone-apps.md#trying-the-flows) says what each does | Compiled out of release builds (`#if DEBUG`) |
| `PaceListenAt`, `PaceDataDir`, `PaceOpen`, `PaceFoldPose`, `PaceFoldCrease` (launch extras) | the Android app | Launch extras for the emulator; [phone-apps.md](phone-apps.md#trying-it-in-the-emulator) says what each does | Read by debug builds only (`BuildConfig.DEBUG`) |
| `-PaceInterfaceOrientation`, `-PaceOrientationDelay` | the phone app | Turn the app to an orientation, for pictures | Read: they only turn the app, as the person could |

Some other `PACE_` names in the code are how the programs speak to each
other, not switches, and nobody sets them by hand: `PACE_CALLED_AS`,
`PACE_SUPERVISED`, `PACE_VIEW_REPORT` and `PACE_VIEW_FOCUS_PIPE` (what
starts a host or a viewer sets them), `PACE_APPIMAGE` and `PACE_APPDIR`
(the AppImage's `AppRun`), and `PACE_REMOTE_DIR`, `PACE_REMOTE_KEPT_SHELL`
and `PACE_REMOTE_QUOTE` (what the host's SSH server gives a shell). What a
build compiles in (`PACE_VERSION`, `PACE_CHANNEL`, `PACE_COMMIT`,
`PACE_PACKAGE`) is in [packaging/README.md](../packaging/README.md), the
phone builds' own settings in
[phone-apps.md](phone-apps.md), and the fuzzer's in [fuzzing.md](fuzzing.md).

### The Scripts' Variables

The scripts read a few variables of their own; each script's `--help`
says the same.

| Variable | Script | What it does |
|---|---|---|
| `STANDIN_DIR` | `scripts/standin.sh` | Where the fleet is kept (`target/standin`): another folder puts a second fleet beside the first |
| `STANDIN_BIN` | `scripts/standin.sh` | The programs the machines run (`target/release`), such as a package's ([Packages](#packages)) |
| `STANDIN_SCALE` | `scripts/standin.sh` | The app's display scale (1.25, as the pictures in the docs use) |
| `PICTURE_DESKTOP_TZ` | `scripts/picture-desktop.sh` | The time zone the picture desktop's clock shows (UTC), for a picture taken beside a phone whose status bar shows the time |
| `PICTURE_DESKTOP_DIR` | `scripts/picture-desktop.sh` | Where its container's state is kept (`target/picture-desktop`) |
| `PACE_MEASURE_DISPLAY`, `PACE_MEASURE_PORT` | `scripts/measure.sh`, `scripts/quality.sh`, `scripts/ci.sh --smoke` | The throwaway X display (`:57`; `quality.sh`'s viewer takes the next one up) and the host's UDP port (47657; a relay takes the one after) |
| `PACE_MEASURE_NO_BUILD` | `scripts/measure.sh`, `scripts/quality.sh` | `1` runs what is in `target/release` without building |
| `PACE_MEASURE_BIN` | `scripts/measure.sh`, `scripts/quality.sh` | Another folder of programs, such as a build saved from before a change, to run in turn with the new one |
| `PACE_MEASURE_WINDOW` | `scripts/measure.sh` | The measured viewer's window (`1920x1080`), so a picture shown at another size than the stream's is measured too, with `PACE_SCALER` |
| `PACE_MEASURE_AUDIO_SOURCE`, `PACE_MEASURE_AUDIO_SINK` | `scripts/measure.sh` | A source for the host to capture (it sends no sound without one), and a sink for the measured viewer to play into (SDL's dummy driver otherwise): both on a private sound server only ([Measure](#measure)) |
| `VERSUS_NO_BUILD` | `scripts/versus.sh` | Runs the programs already built, without building first |
| `PACE_LAB`, `LAB_CPUS`, `LAB_MEMORY_MIB` | `scripts/linux-lab.sh` | Where the lab keeps everything (`~/.local/share/pace-remote-lab`), and each machine's processors (4) and memory (6144 MiB) |
| `ROUTER_LAB_DIR`, `ROUTER_LAB_MINIUPNPD` | `scripts/router-lab.sh` | Where the lab is kept (`target/router-lab`), and a `miniupnpd` to run (on Fedora it is otherwise unpacked from its package) |
| `WINVM`, `WINVM_TIMEOUT`, `WINVM_URI` | `scripts/winvm.sh` | The libvirt domain (`tiny11`), the seconds to wait for a command (120), and the libvirt connection (`qemu:///session`) |
| `QEMU_USER` | `scripts/package.sh check` | A static `qemu-aarch64` to check an ARM package with ([packaging/README.md](../packaging/README.md#other-processors)) |

## Changing the Wire Format

Every protocol change starts in `crates/pace-protocol`, with a test, because
every client embeds that crate. The protocol as a specification is
[protocol.md](protocol.md); a change to the wire updates it too.

- **Control messages** (`control.rs`) are JSON on the second bidirectional
  stream (the fleet exchange has the first), behind a 4-byte length: the `Control` enum, tagged by `type` in
  snake case. Add a variant, a round-trip test, and handling on both ends.
- **Input events** (`input.rs`) are a fixed binary layout: one type byte,
  then little-endian fields. A new event takes the next type number. Extend
  `all_events()` in the tests so it round-trips.
- **Video packets** (`video.rs`) have a 32-byte header documented at the
  top of the file; its last 16 bits carry the frame's parity count.
  Reassembly has its own tests for loss, reordering,
  duplicates and wrapping frame numbers.

The protocol version is `pace_protocol::VERSION`, sent in `Hello` and
`Welcome`, and the ALPN name is `paceremote/0`. A new optional field whose
default means what a peer without it would mean (as `codecs_444` and
`h264_recovery` do) does not need a new version; anything an older peer would
misread does. A host refuses a viewer of another version, with a message
saying both versions. From 0.1.0 on, a stable release that raises the
version also speaks the previous stable one, so a half-updated fleet stays
reachable ([protocol.md](protocol.md#13-compatibility), section 13; the
second version is built when a release first needs one). Update the channel table in
[architecture.md](architecture.md#channels) when a channel changes.

## The C Shims

Small C files sit where a vendor API is easier to reach from C. Each
wraps the API in a handful of functions and holds no policy: the Rust side
decides sizes, rates and when to ask for a keyframe.

| Shim | Wraps | Built and linked |
|---|---|---|
| `crates/pace-host/shim/nvenc.c` | NVIDIA NVENC: with the CUDA driver API on Linux, with a Direct3D 11 device on Windows | Compiled by `build.rs` with the `cc` crate against the vendored `third_party/nv-codec-headers/nvEncodeAPI.h`. Opens `libcuda.so.1` and `libnvidia-encode.so.1` with `dlopen` on Linux and `nvEncodeAPI64.dll` from System32 on Windows, at run time, so it builds anywhere and fails cleanly without NVIDIA's driver. One function makes the encoder's settings for both |
| `crates/pace-host/shim/vaapi.c` | VA-API (libva), for AMD and Intel GPUs on Linux | Compiled against the vendored `third_party/libva` headers. Opens `libva.so.2` and `libva-drm.so.2` with `dlopen` at run time. It moves values into libva's structures; the stream's shape and its headers are decided and written in `src/encode/vaapi.rs` and `bits.rs` |
| `crates/pace-host/shim/amf.c` | AMD's AMF, for AMD GPUs on Windows | Compiled on Windows against the vendored `third_party/amf` headers, through their C interface. Opens `amfrt64.dll` from System32 at run time |
| `crates/pace-host/shim/openh264.c` | Cisco's OpenH264 encoder | Opened at run time (`dlopen`, or `LoadLibrary` on Windows) against the vendored headers in `third_party/openh264`. The shim opens the one file it is given by its full path; `crates/pace-host/src/codec.rs` chooses that file, and only one Cisco distributed ([linux.md](linux.md#which-openh264-library-the-host-loads)) |
| `crates/pace-host/shim/pipewire.c` | PipeWire, for Wayland capture | Opens `libpipewire-0.3` at run time, so an X11-only machine needs no PipeWire; compiled against its headers |
| `crates/pace-host/shim/macos.m` | ScreenCaptureKit, VideoToolbox and CGEvent | Objective-C, compiled by `build.rs` on macOS only, linking Apple's frameworks |
| `crates/pace-host/shim/macos_sign.m` | The connected sign's process on a Mac: an application with no Dock icon or window, and a notice that stays until answered | Objective-C, compiled on macOS only. The menu bar item itself is the `tray-icon` crate's |
| `crates/pace-host/shim/microphone_driver.c`, `macos_microphone.c`, `microphone_driver_check.c` | Pace Remote Microphone on a Mac: the audio server plug-in itself, the host's side that plays a viewer's microphone into it through Core Audio, and a check that loads the plug-in as macOS's audio server does, for the host's tests | Plain C, macOS only. `build.rs` links the plug-in as its own program, which `pace-host` carries; who may play into it is decided in `src/macos/microphone_driver.rs` |
| `crates/pace-host/shim/scale.cu` | The box filter that shrinks a picture on an NVIDIA GPU for NVENC on Linux, the same one the CPU runs (`src/encode/shrink.rs`) | Not compiled by the build: `scale.ptx`, checked in, is what the driver compiles when the encoder opens, so no CUDA toolkit is needed. `scripts/build-scale-ptx.sh` makes it again with clang |
| `crates/pace-host/shim/kms_egl.c` | EGL and OpenGL ES, for the Linux system service to read a framebuffer kept in the driver's own layout | Compiled on Linux with no EGL header (it declares the few names it uses); opens `libEGL`, `libGLESv2` and `libgbm` with `dlopen` only when a framebuffer needs them. Which buffer, and what to do with the pixels, is decided in `src/system/kms.rs` |
| `crates/pace-viewer/shim/decode.c` | FFmpeg's `libavcodec` H.264, HEVC and AV1 decoders and its hardware devices | Compiled by `build.rs` against FFmpeg's headers from `.deps/` or `pkg-config`; links `libavcodec` and `libavutil` dynamically. One device serves a decoder per codec; the viewer's probe pictures are in `crates/pace-viewer/probe/` |
| `crates/pace-viewer/shim/decode_vt.c` | On a Mac: a VideoToolbox decompression session of the viewer's own, as the phones have, in place of FFmpeg's wrapper | Plain C, compiled on macOS only, linking VideoToolbox and CoreMedia. `src/decode/vt.rs` turns the stream into parameter sets and length-prefixed frames, and decides when to describe the stream again |
| `crates/pace-viewer/shim/present_vk.c`, `present_d3d11.c`, `present_mtl.m` | Keeping a picture decoded on the GPU (Vulkan Video, D3D11VA, VideoToolbox) on the GPU all the way to the screen, with SDL's renderer; on a Mac also when each picture reached the screen, for `--stats-json` | Compiled by `build.rs` beside `decode.c`: `present_d3d11.c` on Windows, `present_mtl.m` on macOS |
| `crates/pace-viewer/shim/scale_gl.c`, `scale_d3d11.c` | The sharp scaler ([architecture](architecture.md#scaling-and-display-density)) in the middle of SDL's OpenGL and Direct3D 11 renderers, which have only bilinear filtering | Compiled by `build.rs` beside `decode.c`: `scale_gl.c` everywhere (it finds GL's functions through SDL at run time), `scale_d3d11.c` on Windows |
| `crates/pace-viewer/shim/scale_spv.h`, `yuv444_spv.h` | SPIR-V for the Vulkan path, from the shaders in `crates/pace-viewer/shaders/` | Generated by `scripts/shaders.sh` and checked in; never edited by hand |
| `crates/pace-viewer/shim/metered_mac.m`, `front_mac.m`, `drag_mac.m` | On a Mac: whether the connection is metered (Network framework), bringing the viewer's window to the front, and dragging out files still on their way from the other computer | Objective-C, compiled on macOS only |
| `crates/pace-clipboard/shim/keeper.m` | The Mac pasteboard's promise, held in a small process of its own whose main thread has nothing else to do | Objective-C, macOS only |
| `crates/pace-sign/shim/macos_lamp.m`, `macos_link.m` | The lit counter on the menu bar mark, and a `paceremote://` link the Mac app was opened with | Objective-C, macOS only |

The Rust side declares each function in an `unsafe extern "C"` block
(in `encode/`, `system/kms.rs`, `decode.rs` and their like) and wraps it
in a safe type. Every `unsafe`
block carries a `SAFETY:` comment saying why it is sound. Keep it that way:
unsafe code stays small and at the edges, and logic belongs in Rust.

## Packages

`scripts/package.sh` builds what a person installs, one file a platform,
into `target/package/`:

```sh
scripts/package.sh rpm      --in fedora:45       # Fedora
scripts/package.sh deb      --in debian:13       # Debian; --in ubuntu:26.04 for Ubuntu
scripts/package.sh appimage --in ubuntu:22.04    # every other Linux: one file, and the Linux update
scripts/package.sh windows                       # the installer, cross-compiled here
scripts/package.sh macos                         # on a Mac: the app in a disk image
scripts/package.sh check FILE --in IMAGE         # install, use and remove a Linux package in a clean container
```

`--in IMAGE` builds inside a container (podman or docker, no root), so a
package links the libraries of the system it is for; each kind has its
own build folder under `target/package/build/`, apart from `cargo
build`'s. The Windows build needs what [windows.md](windows.md#build)
lists, and NSIS's `makensis`, which it unpacks from Fedora's package
without root when it is not installed. What each file holds, where its
pieces are, and why (what is bundled, who updates what, what removal
does) is in [packaging/README.md](../packaging/README.md).

To try a packaged build on a display, point the stand-in fleet at its
programs: `STANDIN_BIN=<folder> scripts/standin.sh up --no-build`, where
the folder holds the package's four programs and the build's test tools
(`pace-relay`, `pace-scene`, `pace-beacon`).

## Releases

`pace-release` signs and checks release manifests:

```sh
pace-release keygen --out key.secret      # prints the public key to add to TRUSTED_KEYS
pace-release manifest --channel nightly --version 0.1.0-nightly.20261118.1 \
  --commit <sha> --base-url <url> --out nightly.json linux-x86_64=dist/pace-remote-nightly-linux-x86_64.AppImage
pace-release verify nightly.json          # against the built-in keys; --key <hex> to trust another
pace-release renew --in nightly.json --out renewed.json   # the same offer, signed again with new dates
```

The signing key is read from the `PACE_RELEASE_KEY` environment variable,
never from the command line. `.github/workflows/release.yml` builds every
package with `scripts/package.sh` and publishes them with a signed nightly
manifest, which names the Linux AppImages, the Windows archive, the Mac
disk images and the Android APK; a `v*` tag drafts a stable release whose manifest is
signed on the maintainer's machine, never in the workflow. It built and
published [0.1.0](https://github.com/grpace/pace-remote/releases/tag/v0.1.0). The trust chain
is described in [security.md](security.md#updates-and-releases).

When the maintainer makes new release keys, the secret halves stay with
the maintainer and only the public halves come back, as a file of
`key=value` lines. `scripts/apply-release-keys.sh FILE` puts them where
the project pins them: the stable and nightly keys in `TRUSTED_KEYS`, the
Android signing certificate's SHA-256 in [android.md](android.md#install)
and the apt and dnf repository key's fingerprint in
[linux.md](linux.md). It then runs `scripts/ci.sh --quick` and commits
those files (`--no-commit` leaves them for you to look at).

## Windows VM Helper

The Windows programs are cross-compiled on Linux
([windows.md](windows.md#build)); to run them without leaving Linux,
`scripts/winvm.sh` runs a PowerShell command inside a libvirt Windows guest
through the QEMU guest agent, as SYSTEM, and prints its output and exit
code. There is no network path into the guest.

```console
$ scripts/winvm.sh '$PSVersionTable.PSVersion.ToString()'
5.1.26100.9818
```

Raise `WINVM_TIMEOUT` for anything long, such as a build; `WINVM` and
`WINVM_URI` name another guest and libvirt connection
([The Scripts' Variables](#the-scripts-variables)).

The guest needs the QEMU guest agent running. The command travels
base64-encoded, so quoting inside it is never reinterpreted. To move files
in, serve a folder on this machine's `127.0.0.1` and download it from
`10.0.2.2` inside the guest (QEMU's user networking).
