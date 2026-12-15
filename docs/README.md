# Pace Remote Documentation

Every guide, grouped by what you came to do.

The long technical pages (the protocol, architecture, security,
performance, fuzzing, development, packaging and the desktop platform
guides) open with a **For Humans** section: the subject in plain words,
before the engineering.

## Using It

| Guide | What it covers |
|---|---|
| [Getting Started](getting-started.md) | Install to a working fleet: a screen, `ssh`, files, groups, phones, the recovery code |
| [Using Pace Remote](using.md) | The app, screens and shortcuts, touch gestures, mice and keyboards, picture presets, the terminal, files, clipboard, sound and microphone, controllers, guests, waking, and managing your fleet |
| [A Guest in a Web Browser](web.md) | Watching as a guest with nothing installed: what it does, which browsers, trying it here, and publishing the page |
| [AI Agents](agents.md) | An agent on one of your devices sees and drives your computers' screens: `pace mcp` for Claude, Codex, Antigravity, Cursor, VS Code and other MCP clients, `pace look` and `pace click` for scripts |
| [Agent Setup](agent-setup.md) | A page to give your AI assistant: it installs Pace Remote, sets up your fleet with you, and finds out what is wrong |
| [Troubleshooting](troubleshooting.md) | What `pace doctor` checks, and what each message means |
| [FAQ](faq.md) | Short answers, and how it compares with other tools |
| [Updates](updates.md) | What is checked before installing, and rolling back |
| [Removing Pace Remote](uninstall.md) | Everything it puts on each platform, and how to take it away |

## Each Platform

| Guide | What it covers |
|---|---|
| [Linux](linux.md) | Packages, GPU encoding, Wayland and wlroots desktops, a server with no desktop, and the system service for the sign-in screen |
| [Windows](windows.md) | The installer, the firewall, GPU encoding, and the service |
| [macOS](macos.md) | The disk image, permissions, and the system service |
| [iPhone and iPad](apple.md) | Building the app, touch, tablet and foldable layouts |
| [Android](android.md) | Building the app, layouts, and trying it in an emulator |

## How It Works

| Guide | What it covers |
|---|---|
| [How It Works](how-it-works.md) | The trust model in pictures, in five minutes |
| [Security](security.md) | What is exposed, to whom, where keys live, and the honest limits |
| [Architecture](architecture.md) | The design, and what is built and planned |
| [Protocol](protocol.md) | The wire protocol as a specification, with test vectors and a conformance runner |
| [Performance](performance.md) | Measured latency and rates, how they were taken, and where it loses |
| [Reporting a vulnerability](../SECURITY.md) | Where to send it and what is in scope |

## Building It

| Guide | What it covers |
|---|---|
| [Contributing](../CONTRIBUTING.md) | Your first hour: build, try, find your way, send a change |
| [Development](development.md) | Setting up on each platform, which crate to open, local checks, every test switch, stand-in fleets |
| [Fuzzing](fuzzing.md) | The fuzz targets for every parser of another machine's bytes, how to run them, and what each covers |
| [Packaging](../packaging/README.md) | How each installable file is built, and why |
| [Backlog](backlog.md) | What is left to build, with [good first changes](backlog.md#good-first-changes) |
| [Verification](verification.md) | What is built and has not been run yet, by what running it needs |
| [Journeys](journeys.md) | Every moment a person has with Pace Remote, as the code does it today, the questions each must answer, and the real conditions the rigs miss |
| [Brand kit](../brand/README.md) | The name, logo, color, type and voice |
| [Pictures](images/README.md) | The screenshots for the docs, the website and the stores, and how they were taken |
| [Third-party notices](../THIRD_PARTY_NOTICES.md) | The licenses of what Pace Remote builds on |

## Words Used Here

| Word | Meaning |
|---|---|
| Tailnet | Your private Tailscale network: the devices signed in to your account |
| Fleet | Your computers and devices, under one signed list |
| Host | A computer that can be opened: it shares its screen and serves SSH |
| Viewer | What shows a host's screen: the app, or `pace open` |
| Your fleet's list | Who is in the fleet, signed by its fleet key and checked on every connection. The protocol and architecture docs call it the roster |
| Admin device | A device holding the fleet key, so it can add and remove devices |
| Join code | The code a new device shows, typed or scanned on an admin device |
| Guest | Someone outside your fleet, let in to one computer by an invite, until you remove them or they leave |
| Recovery code | Kept off your devices. It replaces a stolen fleet key or takes the fleet back |
| Kept shell | A shell that keeps running on the computer when the tab closes or the connection drops. The apps list them as Running Terminals |
| Keyframe | A video frame that stands alone |
| Parity | Extra packets sent with each frame, from which a lost packet can be rebuilt |
