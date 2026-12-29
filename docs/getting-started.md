# Getting Started

From nothing to opening one of your computers from another, in about
five minutes per device. Each step shows the app first, then the same
thing with commands. Once you are set up, [Using Pace Remote](using.md)
covers everything else. To have an AI assistant do these steps with you,
give it [Agent Setup](agent-setup.md).

## What You Need

- **A way for your devices to meet.** One of the three below. Whichever
  you use, only a device your fleet lists gets in.
- **On a computer you want to reach:** Linux (X11, or KDE Plasma, GNOME,
  Sway or Hyprland on Wayland), Windows 11, or a Mac with Apple silicon
  (an Intel build is on the release page too, not yet run on Intel
  hardware). A GPU encoder is used when there is one, and Cisco's
  OpenH264 otherwise.
- **To open one from:** any of those, an iPhone or iPad, or an Android
  phone or tablet.

| Way | Reaches | How it is turned on |
|---|---|---|
| **Tailscale** (recommended) | Anywhere, privately | Install the [Tailscale](https://tailscale.com) app on each device, signed in as the same user. Or, with no app, sign in to the Tailscale built into Pace Remote: **Settings**, **Tailscale**, or `pace tailnet sign-in` |
| **Local Network** | The same network | By itself: a computer that shares with no Tailscale in use turns it on and says so. Or **This Computer**, **Local Network**, or `pace share set local-network on` |
| **Open to the Internet** (advanced) | Wherever you forward a port | **This Computer**, **Open to the Internet**, past a warning, or `pace share set open-to-internet on`. [What it takes](using.md#open-to-the-internet) |

## Install

Each file is on the
[latest release](https://github.com/grpace/pace-remote/releases/latest), and
is also one command from a checkout ([packaging](../packaging/README.md)).

| System | Install |
|---|---|
| Fedora 45 | `sudo dnf install ./pace-remote-*-fedora45-x86_64.rpm` (`…-aarch64.rpm` on ARM) |
| Debian 13, Ubuntu 26.04 | `sudo apt install ./pace-remote-*-debian13-amd64.deb` (or `…-ubuntu26.04-amd64.deb`; `…-arm64.deb` on ARM) |
| Any other Linux with glibc 2.35 or newer | `chmod +x pace-remote-*.AppImage`, then run it. **Add to Launcher** on its This Computer page puts it in your menu and adds the `pace` command |
| Windows 11 | Run `pace-remote-…-windows-x86_64-setup.exe` ([what Windows shows for an unsigned installer](windows.md#install)) |
| Mac | Open the `.dmg` (`…-macos-arm64.dmg` for Apple silicon; `…-macos-x86_64.dmg` for Intel, not yet run on Intel hardware) and drag Pace Remote to Applications ([macos.md](macos.md#install)) |
| iPhone and iPad | [App Store](https://apps.apple.com/app/pace-remote/id6847438042) ([apple.md](apple.md)) |
| Android | Open `pace-remote-…-android.apk` on the phone or tablet; Google Play is coming soon ([android.md](android.md#install)) |

Installing shares nothing. You get two programs: **`pace-remote`**, the
app, and **`pace`**, the same from a terminal. A computer without an
NVIDIA GPU may need Cisco's OpenH264 to share its screen: the app offers
**Get OpenH264 From Cisco**, or run `pace share openh264 install`.
[linux.md](linux.md#install) explains why it is a separate download.

## Create Your Fleet

A **fleet** is your devices under one signed list. You create it once,
on your first device (a laptop, say).

**In the app:** open Pace Remote and walk through the three setup steps.
(Someone who only has an invite to another person's computer chooses
**Join as a Guest** at the top instead, and skips them all.)

1. **Name This Device**: type any name, such as "Sam's Laptop". Every app
   shows it as you typed it; only `ssh` and its address use a plain form
   of it (sams-laptop).
2. **Connect Your Devices**: on the same Wi-Fi your devices find each other
   at once. To reach them from anywhere, choose **Sign In to Tailscale
   Here** (a free Tailscale account, inside Pace Remote) or **Use the
   Tailscale App**, or **Set Up Later** and do it from Settings. The step
   is skipped when Tailscale is already connected.
3. **Start or Join a Fleet**: on your first device, choose **Start a New
   Fleet**; on every one after it, **Join a Fleet**. On a computer it
   offers to set a **passphrase** for the fleet's key (or you can choose
   **Skip (No Passphrase)** and add one later). With **Share This
   Computer's Screen** on (it starts on for a desktop, and off for a
   laptop), this computer starts sharing right away.
4. **Save Your Recovery Code**: the fleet's [recovery
   code](#keep-your-recovery-code), shown once. Save it in a password
   manager or on paper (**Copy**, **Share…** on a phone, **Save to
   Downloads** on a computer), type its last four characters, and choose
   **I've Saved It**. **Later** puts it off; the Fleet page then asks for
   one until you make it.

**With commands:**

```console
$ pace create
```

It asks for a passphrase of at least ten characters that protects the
fleet's key on this device, then shows the recovery code. **Save the
passphrase in your password manager** (or somewhere else as safe) before
you go on: nobody can recover it for you, and if it is lost only the
recovery code gets the fleet back. Changing the fleet
asks for it each time and says which change it is for, so nothing running
as you, an AI agent included, can change the fleet by itself.

## Add a Computer or Device

You can pair either way: scan a QR code shown by an admin device from a
phone, or enter a short join code shown by a new computer or server.

**In the app:**

1. **Desktop to phone or tablet (fastest):** on an admin device, click
   **Add a Device**, on Home or Fleet. It shows a single-use, 5-minute QR code
   (`paceremote://pair/…`) under **Show Join Code**. Point your phone's
   system Camera app at the screen to open the confirmation sheet and tap
   **Join** (or choose **Join a Fleet** in Pace Remote and scan from
   inside the app), then compare the device-key fingerprint shown on both
   devices and click **Add** on your desktop (choosing the **Admin** role
   only if you want that device to hold a copy of the fleet key too). If a device already has that name, you can accept a suggested
   name or replace the existing device inline.
2. **Adding another computer or server:** on the new device, choose
   **Join a Fleet** (leaving **Share This Computer's Screen** on for a
   computer you want to open; turning it off for a laptop you only open
   others from). It shows its code at once. On an admin device, choose
   **Add a Device**, then **Enter Join Code** (or **Scan QR Code** on a
   phone), and enter that code. If the admin device shows a code instead,
   choose **Enter Join Code Instead** on the new computer and type that
   one. A code works for 15 minutes; an admin device's QR code for 5.
   Its **Role** is chosen on the admin device: **Host Only** for a
   computer that should be opened and never open your others.
3. A computer that shares starts by itself, now and after each restart.
   To keep sharing before sign-in too, turn on **Keep Sharing at the
   Sign-In and Lock Screen** on **This Computer**. If its desktop needs a
   permission first (a Wayland dialog, a Mac's Screen Recording and
   Accessibility), **Permissions** on **This Computer** surfaces it with
   direct links and fixes (including **Ask for Consent Now** on Linux
   Wayland). With no Tailscale in use it turns on Local Network, and
   Windows asks an administrator to let your local network through its
   firewall.

![Join a Fleet: the code to type on the admin device, and its QR code for a phone](images/app/join-code-dark.png)

**With commands**, which is also the way for a server with no screen:

```console
$ pace join --name desk --share      # on the new computer: shows a code
$ pace add                           # on your first device: type the code
                                     # (--host-only: it can be opened, and opens nothing)
$ pace share on                      # on the new computer: share it from each sign-in
                                     # (on an admin device this also adds it to the fleet)
```

A server with no desktop at all can get one to share: `pace share headless
--install` ([Linux](linux.md#a-server-with-no-desktop)).

**Roles.** Every device in your fleet has one, and the Fleet page shows
them all:

| Role | Opens your computers | Changes your fleet | For |
|---|---|---|---|
| **Admin** | Yes | Yes: it holds a copy of the fleet key, so it adds, renames and removes devices, sets roles, edits groups and reads activity logs | The devices you carry |
| **Standard** | Yes | No | A spare device, or a computer you use |
| **Host Only** | No: your devices open it, and it opens none of them | No | A computer other people use |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/app/fleet-roles-dark.png">
  <img alt="The Fleet page: a table of seven devices, each with its picture, what it is, its role and its status. macbook and studio are Standard, media-pc, server and workshop are Host Only, and laptop and tablet are Admin" src="images/app/fleet-roles-light.png" width="700">
</picture>

Change one in **Device Access…** in the device's menu, on an admin device
(`pace role NAME admin`, `standard` or `host-only`). What Host Only does
and doesn't cover is in [Security](security.md#host-only-computers).

When you unlock an admin device for routine changes, a chip at the top of
the Fleet page says **Unlocked · X min Left**; press it to lock at once.
Changing a role, removing a device or using a recovery code always asks
again.

## Open a Screen

The app opens on **Home**: the computers you can open, with what each one's
screen looked like when you last had it open here. The one you used last
leads.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/app/home-dark.png">
  <img alt="Home: studio leads with its last picture large beside Open Screen, Terminal and Files; under it macbook, media-pc and server, each with its own picture, and workshop, asleep, with a Wake button" src="images/app/home-light.png">
</picture>

A computer says **Ready** once it answers. Click it, and its screen opens;
if its monitors were asleep, they wake. **Terminal** and **Files** are on
each card too, and **Wake** on a computer that is asleep.

Your computers stay in the sidebar, so the next one is a click away, and
going back to one brings back what you had in front there. The strip at the
top belongs to the computer you are on: its screen, its terminals and its
files, and **+** for another. **Side by Side**, above the computers, shows
every open screen at once. Keys, the clipboard and sound follow the screen
you last clicked.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/app/rail-dark.png">
  <img alt="studio's screen filling the window, with the sidebar folded to a rail of the computers' pictures, studio's Screen, Terminal and Files in the strip above, and the Session Bar open over the picture" src="images/app/rail-light.png">
</picture>

The button beside the wordmark folds the sidebar into a rail, as here.
**Ctrl+K** (**Cmd+K** on a Mac) finds any computer, open tab or action by
name, wherever you are ([its other keys](using.md#the-app)).

From a terminal:

```console
$ pace open desk
```

**Pop Out** moves a screen to a window of its own, and **Full Screen** gives
it the whole display, every key going to the computer. Three shortcuts are
worth knowing:

| Shortcut | What it does |
|---|---|
| Ctrl+Alt+Shift+F | Full screen |
| Ctrl+Alt+Shift+G | Releases the keyboard and mouse. This always gets you out |
| Ctrl+Alt+Shift+Q | Disconnects |

[Using Pace Remote](using.md#screens) has the rest.

## Use `ssh`

There is nothing to set up. On any desktop device in the fleet:

```console
$ ssh desk
[you@desk ~]$
$ scp desk:report.pdf .
$ rsync -a photos/ desk:photos/
$ git clone desk:src/project.git
```

Pace Remote keeps a file of its own with your computers in it, included
from `~/.ssh/config` by one line, and updates it as computers come and
go. It never touches your other lines.

In the app, **Terminal** on a computer's card opens a shell in a tab, with
no terminal program needed. That shell keeps running on the
computer when the tab closes or the connection drops, and the tab gets
it back ([Terminal](using.md#the-terminal)).

Every device in your fleet can sign in to every computer you share, as
that computer's user. To keep one out of it: `pace share set ssh off`
on that computer.

**AI agents.** Run your agent on any device in the fleet and it uses
that device's `ssh`, `scp`, `rsync` and `git`. For the screens too, add
`pace mcp` to it (`claude mcp add pace -- pace mcp` for Claude Code,
`codex mcp add pace -- pace mcp` for Codex), and it takes screenshots,
clicks and types. [AI Agents](agents.md) says how for Antigravity,
Cursor, VS Code and the rest. An agent
can do what you can do on your computers, but it cannot change who is in
the fleet, because that asks for you. Its logins and screens show in each
computer's **Recent Activity** under the device's name.

## Move Files

**Files** on a computer's card opens its files in a tab. Download,
upload, or drag files from your file manager onto the list. Transfers
carry on from where they stopped if the connection drops. You can also
drop files on a screen, and they land in that computer's Downloads
folder. [Files](using.md#files) has the details.

## Group Your Computers

A group is a name for computers you open together, such as Home or Lab.
Every device in your fleet shows the same groups.

- **Make one:** in a computer's menu, under **Groups**, choose **New
  Group…**.
- **Open one:** pick it in the row of chips on Home and click
  **Open All**.

```sh
pace group add Lab desk studio      # made if new
pace open --group Lab               # every computer in it
```

## Phones and Tablets

Install the app ([iPhone and iPad](apple.md), [Android](android.md)),
choose **Join a Fleet** and add it from a device you have, typing the
code or scanning it. A phone or tablet opens computers and is never
opened itself.

- **Phone:** the screen fills it, a switcher moves between open
  computers, and a key row adds Esc, Tab, Ctrl and the arrows. Fingers
  work as on a laptop's trackpad ([every gesture](using.md#screens)).
- **Tablet:** computers side by side, with a side panel for a computer's
  terminal and files.
- **Foldable, stood up like a laptop:** the screen above the crease, a
  keyboard and trackpad below.
- **Attached mouse or keyboard:** works as if plugged into the computer.
  With no game controller, **Touch Controller** draws one over the picture.

## Keep Your Recovery Code

The recovery code gets your fleet back if a device is lost or stolen.
On any device, choose **Use Recovery Code** (in the Fleet page's menu,
or on the first screen of a new device), or run `pace recover`.

- **It cuts off a stolen admin device** by replacing the fleet's key, so
  the stolen copy no longer counts.
- **It takes the fleet back** if every admin device is gone.

You choose who stays, and it shows the **next** code: each code works
once. If a stolen device is on your tailnet, also remove it in
Tailscale's admin console, which cuts it off at once. For a device that is merely gone and
held no key, **Remove** in its menu (`pace remove phone`) is enough.
[Lost or Stolen Devices](using.md#lost-or-stolen-devices) covers each case.

## Host Settings

What a computer serves and how it streams are settings. What it serves is
on by default, the two ways in beside Tailscale are off
([How Your Devices Reach a Computer](using.md#how-your-devices-reach-a-computer)),
and `pace share` lists them all, after a few lines on the service that
shares the computer:

```console
$ pace share
ssh                    on       default  SSH and SFTP for the devices in this fleet
ssh-port               47601    default  TCP port for SSH
port                   47600    default  UDP port this computer's screen is served on
guest-port             47603    default  UDP port guests are heard on, open only while an invite lives
guest-public           off      default  public address and port you forwarded to the guest port by hand, for invites to someone elsewhere
guest-web              on       default  let a guest watch in a web browser, with nothing installed
local-network          off      default  also listen on the local network, where your devices find this computer
open-to-internet       off      default  listen on every address, for a port you forward: only the fleet's keys get in
codec                  auto     default  video codec
chroma                 auto     default  chroma sampling to prefer
encoder                auto     default  video encoder
encoder-preset         auto     default  how long the GPU encoder may work on a frame: p1 is fastest (NVENC's auto), p3 spends more GPU time for fewer bits
fps                    120      default  highest frame rate a viewer may ask for (above 60, a 1080p picture)
bitrate                auto     default  highest video bitrate, kilobits per second (auto: by the picture's size and frame rate)
min-bitrate            300      default  lowest video bitrate on a slow network, kilobits per second
adaptive               on       default  follow the network: lower the bitrate, then frame rate, when it is slow
agent-marks            on       default  while an AI agent uses this computer, outline what it looks at and mark where it points (its chip with Stop shows either way)
clipboard              on       default  share the clipboard with viewers, both ways
file-drop              on       default  accept files dropped on a viewer's window
file-drop-limit        4096     default  largest file a viewer may drop, in MiB (4096 is 4 GiB)
audio                  on       default  send this computer's sound to viewers
microphone             on       default  let a viewer turn on its microphone here (Linux, macOS)
gamepads               on       default  let viewers' game controllers play games here
gamepads-as-themselves on       default  present a PlayStation or Nintendo controller as itself rather than as an Xbox one
audio-bitrate          192      default  sound bitrate, kilobits per second
fec                    15       default  parity per video frame, percent of its packets

File: /home/you/.local/share/pace-remote/host/host-settings.json
No host is running from this data directory.
$ pace share set fps 60
$ pace share unset fps
```

A running host picks up a change within two seconds: SSH and the
clipboard at once, stream settings from the next session.

## When Something Is Wrong

Run `pace doctor` on the computer. It checks everything the host needs
and says what to fix:

```console
$ pace doctor
[ok  ] Tailscale: desk.example-tailnet.ts.net at 100.64.0.1, owned by you@example.com
[ok  ] Screen Capture: X display, 1280x720
[ok  ] Hardware Encoder: NVIDIA NVENC on NVIDIA GeForce RTX 3070, used by default
[warn] After a Restart: waits at the sign-in screen
       Install the system service (Keep Sharing at the Sign-In and Lock Screen in the app, ...)
Pace Remote can share this computer.
```

`FAIL` lines stop the host from running, and `warn` lines turn off one
thing or are advice. The app shows the same checks on **This Computer**,
under **System Health**, and nothing when all is well.
[Troubleshooting](troubleshooting.md) explains each check and message.

To ask an AI assistant or someone else about a problem, press **Copy for
AI** where Pace Remote says what went wrong, or run `pace doctor --for-ai`.
It describes the problem in plain words, with no names, addresses or keys
in it ([Asking for Help](troubleshooting.md#asking-for-help)).

## Trying It on One Computer

Separate folders can stand in for separate machines, with no second
computer and no Tailscale. From a checkout of the repository, which has
the demo device list:

```sh
export PACE_NO_AUDIO=1       # one machine would play its own sound back to itself
pace-remote --data-dir /tmp/pace-demo/laptop --demo-tailnet crates/pace-app/demo-tailnet.json
```

Choose **Start a New Fleet**. In a second terminal, make a computer called
`studio`, then choose **Add a Device** in the app and type the code it shows:

```sh
export PACE_NO_AUDIO=1
pace --data-dir /tmp/pace-demo/studio join --name studio --share \
  --host-address 127.0.0.1:47692 --listen 127.0.0.1:47702
```

When it has joined, give it a throwaway screen and share it:

```sh
Xvnc :55 -geometry 1280x720 -SecurityTypes None -localhost &
DISPLAY=:55 xterm &
pace --data-dir /tmp/pace-demo/studio share now --display :55 --listen 127.0.0.1:47692
```

Click studio in the app to open it. `rm -rf /tmp/pace-demo` removes
everything. For a whole stand-in fleet in one command, see
[development.md](development.md#a-stand-in-fleet).
