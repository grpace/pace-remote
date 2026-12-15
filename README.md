<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo/lockup-on-dark.svg">
    <img alt="Pace Remote" src="brand/logo/lockup.svg" width="405" height="64">
  </picture>
</p>

<p align="center">
  Every computer you own, from any device you are holding:<br>
  its screen, games, a shell where <code>ssh</code> works with no keys to copy, and its files.<br>
  No account and no server of ours. Apache-2.0, and an open protocol.
</p>

<p align="center">
  <a href="#an-open-protocol-you-can-build-on">Protocol</a> ·
  <a href="docs/getting-started.md">Getting Started</a> ·
  <a href="#five-minutes-to-your-first-screen">Five Minutes</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="docs/security.md">Security</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/app/hero-dark.png">
  <img alt="The Pace Remote app with studio's screen filling the window: a desktop with a browser on a trip plan, a file manager full of photos and a text editor, the Session Bar open over them. Two more computers' screens, a terminal and a file list wait in the row of tabs" src="docs/images/app/hero-light.png">
</picture>

Pace Remote is for someone with a few computers of their own (a desktop,
a laptop, a home server, a Mac) who wants to use each one from the others
and from a phone. Install it, type one code per device, and from then on:

```sh
ssh studio                  # a shell, with no keys to copy and no prompts
rsync -a photos/ studio:    # scp, rsync, Git and editors work the same way
pace open studio            # its screen, with sound, clipboard and controllers
```

An AI agent on any of your devices gets the same thing: it uses that
device's `ssh`, and sees and drives your computers' screens through `pace
mcp` ([AI Agents](docs/agents.md)). It can do what you can on your
computers, and can't change who is in your fleet.

```sh
claude mcp add pace -- pace mcp    # Claude Code: your computers' screens, as tools
codex mcp add pace -- pace mcp     # Codex; Antigravity, Cursor, VS Code and others too
```

**Version 0.1.0.** [What Works Today](#what-works-today) says how far
each feature has been taken on each platform.

## What You Get

- **SSH with no setup.** No keys to copy and no host key prompts. Joining
  adds one `Include` line to `~/.ssh/config` (and `~/.gitconfig` on Windows).
- **The screen.** A low-latency stream with hardware encoding, sound,
  clipboard both ways, several monitors and up to 120 fps.
- **Games.** Controllers with rumble, or a touch controller on a phone, and
  a picture preset for each computer, such as Games, Sharp Text or Save Data.
- **Plain remote desktop, and more.** It opens on the computer's own monitors.
  **Add a Screen** gives it one your device's shape, and a switch blanks its own.
- **Files.** Browse, upload and download with transfers that resume. Drop
  files on a screen to send them, or drag them out of one.
- **Everything in one window.** Screens, terminals and files are tabs. Show
  several computers side by side, and copy on one and paste on another.
- **Shells that survive.** A terminal tab keeps running when the connection
  drops, the app quits or Pace Remote updates.
- **Phones and tablets, laid out for them.** A switcher on a phone, a side
  panel on a tablet, a little laptop on a foldable, and fingers as a trackpad.
- **Guests.** Invite someone to one computer with a link or a QR code, for as
  long as you like. They see the one screen you pick (or all of them), never join your
  fleet, and get the keyboard only if you hand it over. Without the app, they
  watch in a web browser, straight from the computer ([web](docs/web.md)).
- **The sign-in screen too.** After a restart, sign in through the app (a
  Mac's is seen, not typed at). A sleeping computer can be woken
  through another one on its network.
- **Your devices, your keys.** Each computer checks every caller against one
  list of your devices, signed by the fleet key your admin devices hold.
- **AI agents at the screen.** An agent on one of your devices takes
  screenshots, clicks and types on your computers, as an MCP server or with
  `pace look`, `pace click` and `pace type`. It uses that device's access,
  and the computer's own screen shows what it looks at and where it acts,
  with a Stop for whoever is there.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/apple/duo-laptop-render-dark.webp">
  <img alt="A folding iPhone stood up like a little laptop, opening the computer studio: studio's desktop above the fold, with a browser on a trip plan, a text editor and a file manager of photos, and a full keyboard and trackpad below" src="docs/images/apple/duo-laptop-render-light.webp">
</picture>

<p align="center">
  <img alt="An iPhone held sideways playing a platform game on studio, with the touch controller's sticks and buttons over the picture" src="docs/images/apple/game-touch-controller.png" width="720">
</p>

Your computers reach each other three ways, and every one of them asks
for a device your fleet lists:

- **[Tailscale](https://tailscale.com), the recommended way**: private to
  you, from anywhere, through the Tailscale app or the one built into Pace Remote.
- **Your local network**: a computer that shares with no Tailscale in use
  turns on Local Network, and your devices on the same network find it.
- **Open to the internet**: an advanced switch, off by default, for a port
  you forward from your router. Anyone can knock; only your fleet's keys get in.

[How It Works](docs/how-it-works.md) explains the keys and the recovery
code in five minutes, and [Security](docs/security.md#what-each-way-in-asks)
says what each way in checks and what it does not.

## Install

One file for each device, from the
[latest release](https://github.com/grpace/pace-remote/releases/latest).
Tailscale is recommended and not required: install its app signed in as
the same user on each device, or sign in to the one built into Pace Remote
after installing.

| Your device | The file | Install it |
|---|---|---|
| Fedora 45 | `pace-remote-…-fedora45-x86_64.rpm` (`…-aarch64.rpm` on ARM) | `sudo dnf install ./pace-remote-*.rpm` |
| Debian 13, Ubuntu 26.04 | `pace-remote-…-debian13-amd64.deb`, `…-ubuntu26.04-amd64.deb` (`…-arm64.deb` on ARM) | `sudo apt install ./pace-remote-*.deb` |
| Any other Linux | `pace-remote-…-linux-x86_64.AppImage` (`…-linux-aarch64.AppImage` on ARM) | `chmod +x` it and run it |
| Windows 11 | `pace-remote-…-windows-x86_64-setup.exe` | Open it ([not signed yet](docs/windows.md#install)) |
| A Mac with Apple silicon | `pace-remote-…-macos-arm64.dmg` | Drag it to Applications ([not signed yet](docs/macos.md#install)) |
| Android | `pace-remote-…-android.apk` | Open it on the phone or tablet ([docs/android.md](docs/android.md#install)) |
| iPhone, iPad | [Public beta on TestFlight](https://testflight.apple.com/join/tZ6TfWzc); the full App Store release is coming soon | [docs/apple.md](docs/apple.md) |

Each file is also one command from a checkout, such as
`scripts/package.sh rpm --in fedora:45` ([packaging](packaging/README.md)).
To build from source, see [development](docs/development.md#set-up). To
remove it, see [uninstall](docs/uninstall.md).

## Five Minutes to Your First Screen

<p align="center">
  <img alt="A 25-second clip of the Pace Remote app. Add opens a dialog, a join code is typed, and the computer studio joins the fleet. Open studio brings its screen into a tab, and a line typed there appears in its text editor" src="docs/images/app/add-and-open.webp">
</p>

<p align="center">
  <sub>Recorded on a test fleet on one computer, so its delays are not a real network's.</sub>
</p>

1. In the app on your first device, walk through the three setup steps:
   name the device, choose how your devices connect (Tailscale, or the
   same Wi-Fi for now), and choose **Start a New Fleet**. Save the
   recovery code it shows next in your password manager.
2. On another computer or phone, choose **Join a Fleet**.
3. On your first device, choose **Add a Device**. It shows a join code as a
   QR code for a phone to scan; **Enter Join Code** takes the code a
   computer or server shows instead.
4. Click the computer to open its screen. Hover a Ready card for quick
   **Terminal** and **Files** buttons, or press **Ctrl+K** (**Cmd+K** on a
   Mac) to jump anywhere. In a terminal, `ssh` and its name already work.

With commands:

```sh
pace create                        # on your first device
pace join --name studio --share    # on the computer: shows a code
pace add                           # on your first device: type the code
pace share on                      # on the computer: share it from each sign-in
ssh studio                         # on your first device
pace open studio
```

**Or have an AI assistant do it with you.** Tell it, on the computer you
want to set up: "Read
https://raw.githubusercontent.com/grpace/pace-remote/main/docs/agent-setup.md
and set up Pace Remote on this computer." It stops where a step is yours: a
passphrase, a code, a permission ([Agent Setup](docs/agent-setup.md)).

[Getting Started](docs/getting-started.md) has the whole path, and you
can [try it on one computer](docs/getting-started.md#trying-it-on-one-computer)
without Tailscale.

## An Open Protocol You Can Build On

Pace Remote's stream is not a private format behind an app. It is
[written down](docs/protocol.md) to the datagram, Apache-2.0 licensed, and
checked from outside by `pace-conform`, which plays either side of a
session against any host or viewer:

```sh
# Plays a viewer against your host, with a device key its fleet lists
cargo run --release -p pace-conform -- host --at 127.0.0.1:47600 --key device-key.pem

# Plays a host for your viewer to open, with the key the viewer expects
cargo run --release -p pace-conform -- viewer --listen 127.0.0.1:47600 --key device-key.pem
```

- **One encrypted QUIC connection** carries the picture, input, sound,
  clipboard, files and control. Video rides unreliable datagrams with
  parity, selective resends and a send rate the app controls, so a lost
  packet never holds up the next picture.
- **A lost frame is rebuilt from one the viewer already has,** where the
  encoder allows it, instead of a full picture squeezed into a frame's
  bytes, so the picture stays sharp right after a dropout.
- **Identity with no account or server:** each device has its own key, in
  the system's secure store where available and otherwise a private file.
  The fleet key on your admin devices signs the list of your devices, and
  a signed, witnessed log records who opened what.

The same pieces suit anything that needs low-latency video or trusted access
between devices you own: robots and lab instruments, cameras, KVM boxes,
another viewer written in another language. A stable release that raises
the protocol's version still speaks the previous stable release's
([Compatibility](docs/protocol.md#13-compatibility)).

## What Works Today

Each cell says how far a feature has been taken on that platform:
**Hardware**, run on real hardware in the conditions it is for; **Lab**,
run with something standing in (a virtual machine, a throwaway display, a
simulated network, the iPhone simulator, the Android emulator); **Built**,
compiled for that platform and never run there; **Written**, in the source
and not yet compiled for that platform; **Planned**, designed and not
written; **n/a**, the platform has no such thing.

| A computer being opened | Linux | Windows | macOS |
|---|---|---|---|
| Screen, mouse, keyboard, sound and clipboard | Lab | Lab | Hardware |
| Hardware video encoding | Hardware (NVIDIA), Built (AMD, Intel) | Hardware (NVIDIA), Built (AMD, Intel) | Hardware |
| SSH, SFTP and running terminals | Lab | Lab | Hardware |
| Added screens and the privacy screen | Lab | Lab, with an optional driver; the privacy screen Built | Hardware |
| One Screen While Connected (the other monitors off while you're in) | Lab | Lab | Hardware, on displays made for the check: the other displays mirror the one kept |
| Sign-in and lock screens | Lab | Lab | Hardware: seen, not typed at, until Apple grants its virtual keyboard entitlement ([macOS](docs/macos.md#the-system-service)) |
| Game controllers | Lab | Lab | Built, waits on an Apple entitlement |

| A device opening one | Linux | Windows | macOS | iPhone, iPad | Android |
|---|---|---|---|---|---|
| The app: your fleet, Add and Remove | Lab | Lab | Hardware | Lab | Lab |
| Viewing a screen | Lab | Lab | Hardware | Lab | Lab |
| Video decoded on the GPU | Hardware | Hardware (NVIDIA), Built (AMD, Intel) | Hardware | Lab | Built |
| Terminal, running terminals and files | Lab | Lab | Hardware | Lab | Lab |
| Game controllers | Lab | Built | Built | Lab | Lab |

Android, iPhone and iPad open computers and are never opened. Each
platform's guide says what was actually run, and
[docs/verification.md](docs/verification.md) is the list still to check.

<details>
<summary><b>Every Feature on Every Platform</b></summary>

A cell grades the feature's main path, with the same grades as above.

**A computer being opened:**

| | Linux | Windows | macOS |
|---|---|---|---|
| Screen, mouse and keyboard | Lab (GNOME and KDE Plasma open with no dialog; their portal is the fallback) | Lab | Hardware |
| Hardware video encoding | Hardware (NVIDIA), Built (AMD, Intel) | Hardware (NVIDIA), Built (AMD, Intel) | Hardware |
| The picture kept on the GPU from capture to encoder | Lab (NVIDIA: KDE Plasma on Wayland with one monitor, and the system service with every monitor); Built (GNOME, the portal, AMD and Intel through VA-API). X11, wlroots and a Wayland desktop with several monitors on the no-dialog route read it through memory | Hardware (NVIDIA, one monitor); Built (AMD, Intel) | Built |
| Software video encoding | Hardware | Lab | Built |
| Codec chosen for the devices and the network | Lab | Built | Lab |
| AV1 encoding | Built (NVIDIA RTX 40 and newer, AMD, Intel) | Built | n/a: no Mac encodes AV1 |
| HEVC 4:4:4 encoding, for sharp text | Hardware (NVIDIA); Built (Intel, Ice Lake and newer, through VA-API). Not on AMD, whose encoders make 4:2:0 only | Hardware (NVIDIA); Built (Intel through Quick Sync, where its encoder takes 4:4:4). Not on AMD, whose encoders make 4:2:0 only | n/a: Apple's hardware HEVC encoder makes no 4:4:4 |
| Following a slow network | Lab | Lab | Lab |
| After a lost frame, a frame that refers back to one the device has, not a keyframe | Lab (NVIDIA H.264 and HEVC, software); Built (NVIDIA AV1). AMD and Intel send a keyframe: their streams' headers are written here with one reference frame, and keeping more is not built | Hardware (NVIDIA NVENC H.264 and HEVC, Media Foundation on NVIDIA H.264); Built (NVIDIA AV1, AMD, Intel, software) | Built: the encoder's recovery frames run in a test (H.264 and HEVC) |
| Several monitors | Lab: each one, or all as one picture, the system service included at the sign-in, lock and desktop screens | Hardware (three monitors as one picture); Lab (per-monitor) | Built |
| A screen the viewer's size | Lab (X11, GNOME and KDE Plasma with no dialog, Sway, Hyprland) | Lab, with Pace Remote's own driver, which you add if you want it ([not signed by Microsoft](docs/windows.md#add-screens-on-this-computer)), or another driver's monitor | Hardware |
| Privacy screen | Lab (X11, GNOME, KDE Plasma, Sway, Hyprland) | Built | Hardware |
| Sign-in and lock screens | Lab | Lab | Built |
| Starting by itself | Lab | Lab | Lab: started and restarted by launchd, not yet across a real log out or restart |
| A new key when the service takes over, its old one refused | Lab | Lab | Lab |
| SSH and SFTP, on by default | Lab | Lab | Hardware |
| Running terminals | Lab | Lab | Hardware |
| A running terminal's name, running line and folder | Lab | Built; the folder lookup run on its own in the virtual machine | Hardware |
| Sends nothing to a device whose picture is off its screen | Lab | Built | Built |
| Clipboard | Lab | Lab | Hardware |
| A large copy crosses only when something pastes it | Lab (X11); Built (Wayland) | Lab, the service too | Built: its keeper run on a test pasteboard |
| Dropped files | Lab | Lab | Hardware |
| Files dragged out of a screen | Lab (X11). Not possible on Wayland, which shows a drag only to the window under the pointer | Lab, the service too. Not from an elevated program, which Windows keeps from telling this one | Built |
| Sound | Lab | Lab | Hardware |
| A viewer's microphone, as a microphone here | Lab; the system service too, through its owner's helper: Built, the helper's part Lab | Not possible yet: needs a signed audio driver | Lab: an audio plug-in an administrator adds with `sudo pace share microphone on`, which needs nothing from Apple; installed on a Mac and recorded from, the system service too ([macOS](docs/macos.md#a-viewers-microphone)) |
| Game controllers | Lab; a host that isn't the system service needs `sudo pace share controllers on` once | Lab, rumble built and not run | Built, and refused by macOS until Apple grants the project its virtual HID entitlement, the system service included: the host and `pace doctor` say so (Lab). Then each controller is a virtual DualShock 4, with rumble ([macOS](docs/macos.md#game-controllers)) |
| Controllers presented as themselves (PlayStation, Nintendo) | Lab, against a stand-in device | Lab, off by default: a DualShock 4 only, because ViGEmBus makes only Xbox 360 and DualShock 4 controllers | Built, a DualShock 4 only; waits on the same entitlement |
| A controller's motion and touchpad, on a DualShock 4 presented as itself | Lab, through the kernel's own driver (`/dev/uhid`), read by SDL | Lab, through ViGEmBus | Built, in the DualShock 4's own reports (the bytes the Linux host's are); waits on the same entitlement |
| A game's rumble and light color back from a DualShock 4 | Lab, through the kernel's own driver (`/dev/uhid`) | Lab, through ViGEmBus | Built: rumble from every controller, the light from one presented as itself; waits on the same entitlement |
| Wake through another computer | Lab | Built | Built |
| Activity log | Lab | Lab | Hardware |
| Reached through the built-in Tailscale | Lab | Lab | Lab |
| The built-in Tailscale at the sign-in screen, with no Tailscale app | Lab | Lab | Built |
| Reached on the local network | Lab | Built | Lab |
| Open to the internet, behind a warning | Lab | Built | Built |
| Connected sign, with Disconnect | Lab | Lab, example device only | Hardware |
| An AI agent's mark on the screen (what it looks at, where it acts, Stop), left out of every picture | Lab (X11; KDE Plasma on Wayland). GNOME, Sway, Hyprland and the system service can't leave it out of the picture, so it shows there | Lab, in the virtual machine: left out of Desktop Duplication's picture | Hardware, a host run as the signed-in user: left out of the picture. The system service and several monitors not run |
| A guest asking to be let in, said by a system notification with Let In and Turn Away | Lab | Lab, example guest only | Built: a notification under the app's name from its bundle, taken back once answered |
| Several of your devices on it at once | Lab (X11); Built (Wayland) | Built | Hardware, once, with the iPad simulator as the second device |
| A second, smaller video for a device on a slow connection | Lab (NVIDIA, software); Built (AMD, Intel) | Built | Lab, once over loopback |
| Guests, let in by an invite | Lab (X11); Built (Wayland) | Built | Lab, once over loopback. A guest's controller waits on the same Apple entitlement |
| A guest sees only the screens its invite names: the one monitor you pick, or all of them | Lab (X11, three monitors); Built (Wayland, the system service) | Lab, in a virtual machine with two displays | Built |
| A guest from elsewhere, through a port the router opens for the invite, on IPv4 and IPv6 | Lab, against a private test router | Built | Built |
| A guest in a web browser, with nothing installed, over WebTransport on the guest port | Lab (X11, Chrome and Firefox) | Built | Built |
| This computer's own firewall read before the router opens that port, and in `pace doctor` | Lab (firewalld); Built (ufw, nftables as root) | Built | Built |
| A desktop for a server with none (`pace share headless`) | Lab | n/a (always has a desktop) | n/a (always has a desktop) |
| Self-update with rollback | Lab | Lab | Lab |
| Update manifests that expire | Lab | Lab | Lab |
| An update cut off part way is undone | Lab | Lab | Lab |
| Ten minutes on trial after an update | Lab | Lab | Built |
| Updating on its own, in a window | Lab | Built | Built; a Mac build without a Developer ID signature only says a new version is out, since replacing it would cost its Screen Recording and Accessibility permissions |

**A device opening one:**

| | Linux | Windows | macOS | iPhone, iPad | Android |
|---|---|---|---|---|---|
| The app: fleet, Add, Remove | Lab | Lab | Hardware | Lab | Lab |
| Renaming a computer | Lab | Lab | Hardware (`pace rename`); Built (the app) | Lab | Lab |
| Two admin devices changing the fleet at once | Lab | Built | Built | Built | Built |
| A device added before the fleet has a computer gets its list from an admin device | Lab | Built | Built | Built | Built |
| Joining with one code | Lab | Built | Built | Lab | Lab |
| The app's current pages | Lab | Built | Hardware, opened once | Lab | Lab |
| Viewing a screen | Lab | Lab | Hardware | Lab | Lab |
| Touch gestures, the same on every device, direct or as a trackpad | Lab, with a compositor's touch | Lab, with synthetic touches in a virtual machine | Built, for a Mac with a touch display or an iPad in Sidecar (macOS 27); not run on one. On a Mac being opened, touches arrive as clicks and drags, as on every computer: macOS has no public way to post a touch | Lab | Lab |
| A real mouse and keyboard: every button and key | Lab | Built | Lab, with events posted to the system | Built, needs a real iPad mouse | Lab |
| Video decoded on the GPU | Hardware | Hardware (NVIDIA), Built (AMD, Intel) | Hardware | Lab | Built |
| Decoding on from a recovery frame after a loss | Lab (FFmpeg, NVDEC, Vulkan Video; HEVC and H.264) | Hardware (D3D11VA and Vulkan on NVIDIA took the H.264 probes and ran live sessions); live loss recovery in the Windows viewer Built | Built: VideoToolbox took HEVC and H.264 ones in a test | Lab: the simulator's decoder took the H.264 probes | Lab: the emulator's decoder took the H.264 probes |
| A decoder that can't keep up: sent what it shows, skips ahead to the present, and marks it beside the Session Bar's delay | Lab (software decoding held to a tenth of a core) | Built | Built | Built | Lab (an emulator held to one or two cores) |
| AV1 decoded on the GPU | Lab | Built | Built (M3 and newer) | Built (A17 Pro, M3 and newer) | Built |
| AV1 decoded on the CPU where the GPU has none (dav1d), offered last | Lab (the AppImage; the `.rpm` and `.deb` through the system's FFmpeg) | Built | Lab (the Mac app) | Not built: the app decodes AV1 only in VideoToolbox, which has no software AV1, and carries no dav1d yet | Built (Android's own dav1d decoder) |
| Several computers at once | Lab | Built | Hardware, one tab | Lab | Lab |
| Joining a computer another device has open, Here Now and Disconnect Others | Lab | Built | Built | Lab | Lab |
| Inviting a guest, Let In, and what each guest may do | Lab | Built | Lab (`pace guest`); Built (the app) | Built | Built |
| Joining as a guest, with no fleet | Lab | Built | Built | Lab | Lab |
| Watching as a guest in a web browser: picture, sound, a controller, the keyboard and mouse when allowed | Lab (Chrome and Firefox) | Built (Chrome, Edge, Firefox) | Built (Chrome, Firefox; Safari where it has WebTransport) | Built (Safari where it has WebTransport) | Built (Chrome) |
| Choosing which screens a guest sees, and This Screen Isn't Available while it is not shown | Lab | Built | Built | Lab, as the guest; Built, choosing | Lab |
| Each monitor offered by its name, place and size, "main" only where the computer calls it so, listed with nobody watching | Lab (X11) | Built | Built | Built | Lab |
| An invite link that is a web page: a guest without the app is told where to get it, one with it is taken to Join as a Guest | Built (the page in Chromium) | Built | Built | Built | Lab: the page opened the app in Chrome |
| A guest's knock heard with the app out of sight, or on another of your devices, and taken back everywhere once it is answered | Lab: a notice from the next check of the computers | Built | Built | Lab: a notification with Let In and Turn Away for the half minute iOS allows, and the knock with a working Let In on coming back | Lab: a foreground service, and a notification with Let In and Turn Away |
| A computer's card naming who has it open, guests included | Lab | Built | Built | Lab | Built |
| Told when a guest of one monitor sees nothing because of what you show, with the one fix | Lab | Built | Built | Built | Built |
| Adding a screen, and blanking the computer's monitors | Lab | Built | Hardware (a window of its own); Built (the app) | Lab (adding a screen); Built (blanking) | Lab |
| An added screen as the main one or beside the monitors, the last choice kept with the computer, Use as a Second Screen | Lab (X11, KDE, GNOME, the system service on GNOME). Sway and Hyprland have no main screen, so beside the monitors only; the system service adds one on the signed-in desktop, not at the sign-in or lock screen | Lab, with the optional display driver | Lab | Lab (iPad) | Lab (tablet) |
| Groups and Connect All | Lab | Built | Built | Lab | Lab |
| Reconnecting by itself | Lab | Built | Hardware | Lab | Lab |
| Full screen: the picture alone, the pointer and pill out of the way, a screen this size offered | Lab (X11, KDE Plasma) | Lab | Lab, on an added screen | Lab | Lab |
| Terminal that keeps running | Lab | Lab | Hardware | Lab | Lab |
| Naming a shell, Find, whose size it has, its text size, scrollback and bell | Lab | Built | Built | Lab | Lab |
| Open tabs and file lists back after a restart | Lab | Built | Built | Lab | Lab |
| Saying when the stream is reduced | Lab | Lab | Hardware | Built | Lab |
| A screen behind another stops its stream | n/a: tabs keep theirs | n/a: tabs keep theirs | n/a: tabs keep theirs | Built | Lab |
| HEVC 4:4:4, where the hardware decodes it | Hardware | Hardware (Vulkan Video on NVIDIA); Built (AMD, Intel) | Hardware | Built, decode not run: the simulator has no such decoder | Built, decode not run: the emulator has none, and Android lists no such profile, so one frame is decoded to find out |
| Zooming a tile in Side by Side | Built: a touchscreen's pinch, in the app's tabs and tiles | Built: a touchscreen's pinch, in the app's tabs and tiles | Built: the trackpad's pinch, in the app's tabs and tiles | Built | Lab, one screen forced to a tile |
| A screen at another size drawn through a sharp filter, so small text stays crisp | Lab (a window of its own through Vulkan and OpenGL; the app's tabs) | Hardware (Direct3D 11 window and wgpu app tab on NVIDIA); Built (AMD, Intel) | Lab, a window of its own; Built, the app's tabs | Lab (the iPad simulator) | Lab (phone and tablet emulators) |
| The panel switched to the stream's rate | n/a | n/a | n/a | Built: a ProMotion screen held at the session's rate while the picture shows, not run on one | Built: the call runs in the emulator, a real panel not tried |
| A warning before the built-in Tailscale's key expires | Lab | Built | Built | Lab, words only | Lab, words only |
| Files | Lab | Lab | Hardware | Lab | Lab |
| Dropping files on a screen | Lab | Lab | Built | Built (iPad) | Lab (tablet) |
| Dragging files out of a screen | Lab (X11, KDE on Wayland) | Lab | Built | Built (iPad, a chip to lift into another app). Not on iPhone, which shows one app at a time | Built (tablets and foldables, files only: a folder cannot be lent between apps). Not on phones, which show one app at a time |
| `ssh`, `scp`, `rsync`, Git with no setup | Lab | Lab | Lab | n/a | n/a |
| Computer use for AI agents (`pace mcp`, `pace look`, `click`, `type`, `key`) | Lab: Claude Code and Antigravity drove a stand-in computer, and clicks landed on each of three monitors | Lab, in the virtual machine on a Windows host | Lab, against a Linux stand-in | n/a: agents run where the `pace` command does, on a computer | n/a: agents run where the `pace` command does, on a computer |
| Clipboard | Lab | Lab | Hardware | Lab | Built |
| A large copy fetched only when something pastes it | Lab (X11, KDE on Wayland). GNOME on Wayland lets no other thread hold the clipboard, so it comes at once | Lab | Built: its keeper run on a test pasteboard | Comes at once: another app pastes while this one is in the background, where it cannot answer | Comes at once, for the same reason |
| Sound | Lab | Built | Hardware | Lab | Built |
| Sending this device's microphone (to a Linux or Mac computer) | Lab | Built | Lab, a test tone in place of the microphone | Built | Built |
| Game controllers | Lab | Built | Built | Lab | Lab |
| Sending a controller's motion and touchpad | Lab | Built | Built | Lab, with a scripted controller; a real one's sensors are built | Lab. The touchpad only under Lock the Mouse: Android keeps it for its own pointer otherwise |
| Showing a game's light on the controller | Built | Built | Built | Built | Built |
| A touch controller over the picture | Lab, with a compositor's touch, in the app's tabs and the viewer's window | Lab, with synthetic touches in a virtual machine, in the app's tabs and the viewer's window | Lab, by mouse with the touch rows forced on: no touch display here | Lab | Lab |
| Picture presets for each computer | Lab | Built | Built | Lab | Lab |
| Every key to a tab (Alt+Tab, the Windows or Command key) | Lab (X11, KWin) | Lab | Built, needs Accessibility | n/a: the system keeps its own shortcuts | n/a: the system keeps its own shortcuts |
| Lock the Mouse | Lab (X11, KWin) | Lab | Built, needs Accessibility | Built on the iPad with a mouse or trackpad, not run: the simulator has none to lock. n/a on the iPhone, which grants no pointer lock | Lab, with a virtual mouse |
| Being told of an update | n/a: the app updates with the computer (above) | n/a: the app updates with the computer (above) | n/a: the app updates with the computer (above) | n/a: left to the App Store | Lab, for a copy installed from an APK; Google Play updates its own |
| Recovery code | Lab | Lab | Built | Lab | Built |
| Keys in the system's secure store | Lab | Lab | Hardware | Lab | Lab |
| Fleet changes ask for you first, and say which change | Lab | Lab | Lab: a passphrase, and the question naming its change. Touch ID waits for a copy signed with a Keychain group of its own, which takes a Developer ID | Lab; the prompt naming its change is Built | Lab; the prompt naming its change is Built |
| Signing in to the built-in Tailscale | Lab | Lab | Lab | Built | Lab |
| Finding computers on the local network | Lab | Built | Built | Lab | Built |
| Phone and tablet layouts | n/a | n/a | n/a | Lab | Lab |
| External display | n/a | n/a | n/a | Lab | Lab |

**Installing:**

| | Linux | Windows | macOS | Android |
|---|---|---|---|---|
| One file to install and remove | Lab | Lab | Built | Built |
| The same files for another processor: ARM (aarch64) on Linux, Intel on a Mac | Lab: the ARM `.deb`, `.rpm` and AppImage, installed, run and removed under emulation | Planned: ARM | Built: Intel | ARM64 and x86-64 in one APK |
| A signature the system trusts | Not needed | Planned | Planned | The project's own key |
| A published release | 0.1.0 | 0.1.0 | 0.1.0 | 0.1.0, as an APK |

Android shares no screen of its own, and neither does an iPhone or iPad:
they open computers.
[docs/architecture.md](docs/architecture.md#12-built-and-planned) has the
full list.

</details>

## How It Compares

**Beside Sunshine and Moonlight**, measured the same way on one computer
through a simulated network:

- A change on a still page shows in 5 ms against 21 to 31.
- Full-screen motion shows in 10 ms against 14 at 1080p, and 13 against
  18 at 1440p.
- The first picture comes in 0.76 to 0.89 s against 2.3 to 2.5 s.
- With a 150 ms outage every 3 s, 99% of pictures show within 74 ms
  against 117, at the same frame rate (55 pictures a second against 56).
- Streaming a GPU-heavy game at 1080p60 cost the game about 5% of its
  frames, where Sunshine cost 41% (X11; level at 1440p).
- **It loses** on the viewer's CPU (7 to 13% of a core against
  Moonlight's 4 to 5 on clean and lossy links), on its worst frame at 5% loss,
  on a clean 5 Mb/s link's tail (99% of pictures within 63 ms against
  58), and on a 2 Mb/s link, where it scrolls at 30 frames a second
  against 60.

One computer is not a real network. Over real home Wi-Fi, from a Linux
host to a MacBook Pro, full-screen motion was on the Mac's screen 17 ms
after capture (median; 107 ms at the 99th percentile, the Wi-Fi's). The method and every number are in
[docs/performance.md](docs/performance.md), and
[the FAQ](docs/faq.md) says how it differs from other kinds of tools.

## Documentation

- [Getting Started](docs/getting-started.md): install to a working fleet.
- [Using Pace Remote](docs/using.md): screens, terminals, files and the rest.
- [Troubleshooting](docs/troubleshooting.md): when something is wrong.
- [How It Works](docs/how-it-works.md) and [Security](docs/security.md):
  who can reach your computers, and what is not protected yet.
- [All the docs](docs/README.md), including each platform and the
  [wire protocol](docs/protocol.md).

## Contributing

Fixes, measurements and runs on hardware nobody here has tried are all
welcome. [CONTRIBUTING.md](CONTRIBUTING.md) gets you from a clone to a
change you can send in, and
[the backlog](docs/backlog.md#good-first-changes) has small changes to
start with. Report a vulnerability privately, as
[SECURITY.md](SECURITY.md) describes.

## License

Pace Remote is created by [Greg.Tech](https://greg.tech); its site is
[remote.greg.tech](https://remote.greg.tech).

Apache-2.0. See [LICENSE](LICENSE). The licenses of the code Pace Remote
builds on, including SDL3 and FFmpeg, which it links dynamically, are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
