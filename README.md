<p align="center">
<picture><source media="(prefers-color-scheme: dark)" srcset="brand/logo/lockup-on-dark.svg"><img alt="Pace Remote" src="brand/logo/lockup.svg" width="405" height="64"></picture>
</p>

<h3 align="center">Every Computer You Own, From Any Device You Are Holding</h3>

<p align="center">
  A free, open source remote desktop for the computers you own: each one's screen, a terminal on it,<br>
  its files and its games, from your phone, your tablet or another computer.<br>
  No Pace Remote account, no server of ours, and a protocol you can build on.
</p>

<p align="center">
  <a href="#install"><b>Download</b></a> ·
  <a href="https://remote.greg.tech">Website</a> ·
  <a href="docs/getting-started.md">Getting Started</a> ·
  <a href="docs/protocol.md">The Protocol</a> ·
  <a href="docs/security.md">Security</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <sub>Version 0.2.1 · Linux, Windows, macOS, iPhone, iPad and Android · Apache-2.0</sub>
</p>
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app/hero-dark.png"><img alt="The Pace Remote app with the computer studio open: its desktop, with a browser on a trip plan, a file manager full of photos and a text editor, the Session Bar over them. The sidebar has every computer with a small picture of its screen, and the strip above has studio's screen, a terminal and its files" src="docs/images/app/hero-light.png"></picture>

**New in 0.2.1** · SSH commands start at once: from Linux and a Mac,
commands to the same computer share one connection, so a script or an AI
agent can run dozens at a time. On KDE's Wayland desktop, two fingers
scroll smoothly and the pointer stays in sight between monitors.

Install Pace Remote on each of your devices and pair them once, with a QR
code or a short join code. From then on, every computer is a click away,
and the tools you already use just work:

```sh
ssh studio                  # a shell, with no keys to copy and no prompts
rsync -a photos/ studio:    # scp, rsync, Git and editors work the same way
pace open studio            # its screen, with sound, clipboard and controllers
```

## Install

One file for each device. Each link below downloads it from the
[latest release](https://github.com/grpace/pace-remote/releases/latest),
whichever version that is.

| Your device | Get it |
|---|---|
| Fedora 45 | [`.rpm`](https://remote.greg.tech/download/fedora) ([ARM64](https://remote.greg.tech/download/fedora-arm)), or the [dnf repository](docs/linux.md#install) |
| Ubuntu 26.04 | [`.deb`](https://remote.greg.tech/download/ubuntu) ([ARM64](https://remote.greg.tech/download/ubuntu-arm)), or the [apt repository](docs/linux.md#install) |
| Debian 13 | [`.deb`](https://remote.greg.tech/download/debian) ([ARM64](https://remote.greg.tech/download/debian-arm)), or the [apt repository](docs/linux.md#install) |
| Any other Linux | [AppImage](https://remote.greg.tech/download/appimage) ([ARM64](https://remote.greg.tech/download/appimage-arm)) |
| Windows 11 | [Installer](https://remote.greg.tech/download/windows) ([not signed yet](docs/windows.md#install)) |
| macOS 13 and later | [Apple silicon](https://remote.greg.tech/download/mac) or [Intel](https://remote.greg.tech/download/mac-intel) disk image, signed and notarized by Apple (the Intel build is not yet run on Intel hardware), or [Homebrew](docs/macos.md#install) |
| iPhone, iPad | [App Store](https://apps.apple.com/app/pace-remote/id6847438042) ([beta builds on TestFlight](https://testflight.apple.com/join/tZ6TfWzc)) |
| Android 8.0 and later | [APK](https://remote.greg.tech/download/android), signed with the project's key; Google Play distribution is planned |

On the same network your devices find each other at once. To reach your
computers from anywhere, [Tailscale](https://tailscale.com) is the
recommended way: a free Tailscale account, through its app or the one built
into Pace Remote, signed in to once. Without it, turn on **Local Network** for devices on the same
network, or **Open to the Internet** for a port you forward yourself.

## Screens, Terminals and Files

The app opens on **Home**: your computers, each with what its screen last
showed. One press opens a computer, or wakes one that is asleep.

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app/home-dark.png"><img alt="Home in the Pace Remote app: studio leads with a large picture of its screen beside Open Screen, Terminal and Files. Under it are a Mac laptop, a Windows desktop with a game on it, a Linux server, and a computer that is asleep, with a Wake button" src="docs/images/app/home-light.png"></picture>

There are three ways into each one: its screen, a terminal and its files,
side by side in the strip at the top. Your other computers wait in the
sidebar, and several can share the window. Sound comes with the screen, and
the clipboard is shared both ways.

<table>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app/terminal-dark.png"><img alt="A terminal on studio in the Pace Remote app: a project's Git log and status, and a script that builds six pages" src="docs/images/app/terminal-light.png"></picture><br><b>A Terminal.</b> In the app, or <code>ssh studio</code> from your own. What runs there keeps running when the connection drops.</td>
<td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app/files-dark.png"><img alt="studio's Documents folder in the Pace Remote app, with Download and Upload Files" src="docs/images/app/files-light.png"></picture><br><b>Its Files.</b> Browse, upload and download, with transfers that resume. Drop a file on a screen to send it there.</td></tr>
</table>

- **The picture.** Encoded on the GPU, up to 120 fps, in AV1, HEVC or
  H.264, across one monitor or all of them. **Picture** on a screen's bar
  picks what it favors: Games for motion, Work for text.
- **After a restart too.** Sign in to a computer from the app, unlock its
  screen, or wake a sleeping one through another on its network.
- **Guests.** Invite someone to one computer with a link or a QR code.
  They see only the screen you pick, in the app or in a web browser with
  nothing installed.

### Your Phone Becomes a Little Laptop

Stand a folding phone up like a laptop: the computer's screen above the
fold, a full keyboard and a trackpad below. Any phone or tablet with a
keyboard works the same way.

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/apple/duo-laptop-render-dark.webp"><img alt="A folding iPhone stood up like a little laptop, opening the computer studio: studio's desktop above the fold, with a browser on a trip plan, a text editor and a file manager of photos, and a full keyboard and trackpad below" src="docs/images/apple/duo-laptop-render-light.webp"></picture>

### Your Tablet Becomes Another Monitor

**Use as a Second Screen** adds a monitor to the computer you are sitting
at, beside your others or as the main one. Drag a window across, and there
it is. Any iPad, Android tablet or phone, beside any Linux, Windows or Mac
computer.

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/apple/ipad-second-screen-full-dark.png"><img alt="A 13-inch iPad held sideways as studio's added screen in full screen, a file manager of photos dragged across to it from studio's own monitor" src="docs/images/apple/ipad-second-screen-full-light.png"></picture>

### For Games

A controller connected to your device is passed to the computer, up to
four at once, and rumble comes back. On a phone, a touch controller sits
over the picture until a real one connects.

<table>
<tr>
<td width="60%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/app/game-dark.png"><img alt="A platform game running on media-pc, played in the Pace Remote app on another computer" src="docs/images/app/game-light.png"></picture></td>
<td width="40%"><img alt="An iPhone held sideways playing a platform game on media-pc, with the touch controller's sticks and buttons over the picture" src="docs/images/apple/game-touch-controller.png"></td></tr>
</table>

## Set Up Your Fleet

Your fleet is your computers and devices. Pair each one once:

1. On your first device, name it, choose how your devices connect, and
   choose **Start a New Fleet**. Save the recovery code it shows.
2. On a phone or tablet, choose **Join a Fleet** and scan the QR code your
   first device shows under **Add a Device**.
3. For another computer or server, switch **Add a Device** to **Enter Join
   Code** and type the code it shows.
   Choose its **Role** there too: **Host Only** is for one that other
   people use, which you open and which can't open the rest.

Then click any Ready computer on Home to open its screen, or press **Ctrl+K**
(**Cmd+K** on a Mac) to jump anywhere. The same from a terminal:

```sh
pace create                        # on your first device
pace join --name studio --share    # on the computer: shows a code
pace add                           # on your first device: type the code
```

<details>
<summary><b>Watch the 20-second setup clip</b></summary>
<p align="center"><img alt="A 20-second clip of the Pace Remote app. Add a Device opens a dialog, a join code is typed, and the computer studio joins the fleet and appears on Home. Opening it brings its screen up, and a line typed there appears in its text editor" src="docs/images/app/add-and-open.webp"></p>
</details>

[Getting Started](docs/getting-started.md) has the whole path. Or hand
[Agent Setup](docs/agent-setup.md) to your AI assistant, and it sets up
Pace Remote with you, stopping where a step is yours.

## For AI Agents

Put every computer you own to work. An agent on your laptop can run the
slow tests on the faster PC over `ssh`, then open the app there and look at
the result. Commands and files need no setup; for the screens, Pace Remote
serves your fleet over MCP, so Claude Code, Codex or any other agent takes
screenshots, clicks and types on each computer, with the access of the
device it runs on.

```sh
claude mcp add pace -- pace mcp
codex mcp add pace -- pace mcp
```

> These tests are slow on my laptop. Run them on studio, then open the app
> there and check the new Settings page.

Each computer shows what the agent looks at and where it acts, with a
**Stop** for whoever is there, and records it as your device. It can't
change who is in your fleet. [AI Agents](docs/agents.md) has the setup for
Claude Desktop and other clients.

## An Open Protocol You Can Build On

Pace Remote's stream is [documented to the byte](docs/protocol.md),
Apache-2.0, with a checker for your own app. One encrypted QUIC connection
carries the picture, sound, input, clipboard, files and control, and a
lost packet never holds up the next picture.

| | Median, capture to shown |
|---|---|
| A typed character, on your screen | **5 ms** |
| Full-screen motion, 1080p at 60 fps | **10 ms** |
| The first picture, after you open | **0.8 s** |
| Over home Wi-Fi, to a MacBook Pro | **17 ms** |

The first three are on one computer through a simulated network, beside
Sunshine and Moonlight measured the same way.
[Performance](docs/performance.md) has the method, every number, and where
Pace Remote loses.

`pace-conform` plays either side of a session, to check your own host or
viewer against the spec
([Checking an Implementation](docs/protocol.md#checking-an-implementation)).

Nothing sits in the middle: what you see and type goes directly between
your devices, or through Tailscale's relays, which can't read it. Each
device's key stays in its system's secure store, and one list, signed by a
key only your admin devices hold, says who gets in.
[How It Works](docs/how-it-works.md) explains it in five minutes, and
[Security](docs/security.md) says what each way in checks.

## What Works Today

| | Linux | Windows | macOS | iPhone, iPad | Android |
|---|---|---|---|---|---|
| Opened: its screen, terminals and files | ✓ | ✓ | ✓ | n/a | n/a |
| Opening your other computers | ✓ | ✓ | ✓ | ✓ | ✓ |
| The sign-in and lock screens | ✓ | ✓ | Seen, not typed at yet | n/a | n/a |
| Game controllers, passed to the computer | ✓ | ✓ | Waits on an Apple entitlement | ✓ | ✓ |
| Use as a Second Screen | ✓ | ✓, with an optional driver | ✓ | ✓ | ✓ |

Phones and tablets open computers and are never opened. Much of it has
run on real hardware, and the rest in virtual machines, on throwaway
displays, and in the iPhone simulator and Android emulator.
[Platform Status](docs/platform-status.md) grades every feature on every
platform.

## Documentation

[Getting Started](docs/getting-started.md) ·
[Using Pace Remote](docs/using.md) ·
[Troubleshooting](docs/troubleshooting.md) · [FAQ](docs/faq.md) ·
[Security](docs/security.md) · [The Protocol](docs/protocol.md) ·
[All the Docs](docs/README.md)

## Contributing

Fixes, measurements and runs on hardware not yet tried are all welcome.
[Contributing](CONTRIBUTING.md) gets you from a clone to a change you can
send in, and the [Backlog](docs/backlog.md#good-first-changes) has small
changes to start with. Report a vulnerability privately, as
[SECURITY.md](SECURITY.md) describes.

## License

Pace Remote is created by [Greg.Tech](https://greg.tech) and licensed under
[Apache-2.0](LICENSE). What it builds on, including SDL3 and FFmpeg (linked
dynamically), is listed with each license in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
