# Linux

## For Humans

Linux is not one system but many: different desktop environments, graphics
cards and ways of installing software. Most of this page exists because of
that. The app works as it does everywhere else; what changes most is how a
Linux computer shares its screen.

Three things are worth knowing. First, the desktop environment decides how
its screen may be shared. Older ones (X11) simply allow it. Newer ones
(Wayland) guard the screen: on GNOME, KDE Plasma, Sway and Hyprland, Pace
Remote normally talks to the desktop directly and nothing asks. Where that
direct way is missing, as for the single-file AppImage on older KDE
Plasma, the desktop asks you once, at the screen. Second, video is
compressed by the graphics card where it can be, and by the processor
otherwise, which works everywhere and takes more of the processor's time.
Third, a computer normally shares only while you are signed in. The
optional system service also shows the sign-in and lock screens, for a
machine you restart from afar.

One limit: compressing video on a graphics card has only ever run on
NVIDIA. AMD and Intel cards are written for and have never been tried. The
page says throughout what has run on real hardware and what has only been
built.

---

Linux is where Pace Remote is developed and where most of it has run.
[Getting Started](getting-started.md) sets it up.

## Install

| File | For |
|---|---|
| `.rpm` | Fedora 45 |
| `.deb` | Debian 13 and Ubuntu 26.04, one file each |
| AppImage | Any other Linux with glibc 2.35 or newer |

Each comes for x86_64 and for 64-bit ARM (aarch64: a Raspberry Pi 5, an
Ampere server, a Snapdragon laptop), with the same programs in both.

From the first stable release on, each release also reaches an apt and a dnf
repository of the project's own, and `pace-remote-bin` on the AUR, so `apt
upgrade`, `dnf upgrade` or an AUR helper keeps Pace Remote current
([packaging](../packaging/README.md#release-channels)). The AUR package is the
AppImage's programs unpacked into `/opt/pace-remote`, so it updates through the
AUR helper, not through `pace update`. Each is added once:

```sh
# Fedora 45
sudo dnf config-manager addrepo --from-repofile=https://grpace.github.io/pace-remote/pace-remote.repo
sudo dnf install pace-remote
# Debian 13 (on Ubuntu 26.04, ubuntu26.04 in place of debian13)
sudo curl -o /etc/apt/keyrings/pace-remote.asc https://grpace.github.io/pace-remote/pace-remote.asc
sudo curl -o /etc/apt/sources.list.d/pace-remote.sources https://grpace.github.io/pace-remote/apt/pace-remote-debian13.sources
sudo apt update && sudo apt install pace-remote
# Arch Linux, with an AUR helper such as yay
yay -S pace-remote-bin
```

The repository's signing key, `pace-remote.asc`, has the fingerprint
`2A608E431958E32B852ECA78A88FCFB2B124EB88`; `gpg --show-keys pace-remote.asc`
prints it, to compare before you trust the key.

The `.rpm` and `.deb` bring SDL3, FFmpeg's libraries and, where the
system packages it, Cisco's OpenH264. On Fedora Workstation that replaces
`noopenh264`, an empty stand-in. On Debian it needs the `contrib`
component; without it, the install tells you to run `pace share openh264
install`, which needs no root.

**On Fedora, which FFmpeg matters.** The `.rpm` accepts Fedora's own
`ffmpeg-free` or RPM Fusion's `ffmpeg`. Only RPM Fusion's decodes H.264 on
the GPU. With `ffmpeg-free` the viewer decodes H.264 in software through
OpenH264, which works, more slowly. That decoder shows only Constrained
Baseline pictures at once, so the viewer asks the host for that profile.
The viewer holds that library to the host's rule: only
a binary Cisco distributed is used. With any other, it offers the codecs it
can still decode and says why H.264 is not among them.

**The AppImage** is the whole of Pace Remote in one file, with SDL3 and an
LGPL build of FFmpeg inside. Name another program to run it:

```sh
./pace-remote-*.AppImage pace doctor
./pace-remote-*.AppImage pace launcher add     # the launcher entry and the `pace` command
```

If you move the file afterward, open it from its new place and choose
**Point It Here** on This Computer (`pace launcher add`). Where FUSE is
missing (a container or a small server), unpack it once:

```sh
./pace-remote-*.AppImage --appimage-extract
mv squashfs-root ~/pace-remote
~/pace-remote/usr/bin/pace launcher add
```

The AppImage cannot install a system service, which needs root. Game
controllers work as with the packages, below.

### Which OpenH264 Library the Host Loads

A computer with no usable GPU encoder encodes H.264 on its CPU with
OpenH264. Cisco pays the H.264 patent royalties only for the binary Cisco
distributes, so the host loads a library only when it can tell it is that
one (`decide` in `crates/pace-openh264/src/lib.rs`):

| It loads | How it knows |
|---|---|
| A file that is byte for byte one Cisco publishes | Its SHA-256 is compiled into the program (Cisco's 2.6.0 and 2.7.0). This is what `pace share openh264 install` and `libopenh264-cisco8` download |
| Fedora's `openh264` | The RPM database says vendor `Fedora Project`, signed, and the file is unchanged. Fedora hands it out only from Cisco's servers |
| openSUSE's `libopenh264-8` | The same, with vendor `openSUSE` |

Anything else is refused, including builds from source such as Debian's
`libopenh264-8` and Arch's `openh264`, and the host says what to do. It
opens the library by full path from its own folder or the system's library
folders, so `LD_LIBRARY_PATH` cannot substitute another. This guards
against using a library by accident, not against someone who can already
write to `/usr/lib`. The viewer never loads OpenH264 itself: it asks FFmpeg
for an H.264 decoder.

## Encoding on the GPU

| GPU | Encoder | State |
|---|---|---|
| NVIDIA | NVENC (driver 530 or newer): H.264, HEVC, HEVC 4:4:4 | Run on an RTX 3070 |
| NVIDIA RTX 40 and newer | NVENC: AV1 | **Built, never run on such a GPU** |
| AMD, Intel | VA-API: H.264, and HEVC and AV1 when asked for by name; HEVC 4:4:4 on Intel from Ice Lake on (AMD's encoders make 4:2:0 only) | **Built, never run on such a GPU** |

The host tries NVENC, then VA-API on each AMD or Intel GPU, and puts each
through a trial with real frames before using it. One that fails is passed
over, the log says why, and the next is tried, down to OpenH264. If an
encoder stops in mid-session, the viewer reconnects by itself to the next
one.

**If you have an AMD or Intel GPU**, these three commands tell us what
happens, and their output is worth pasting into an issue:

```sh
vainfo                # what the driver offers (libva-utils)
pace doctor           # every GPU encoder found, and how each fared
pace doctor bench     # each timed; run it with a video or game playing
```

`vainfo` must list `VAEntrypointEncSlice` or `VAEntrypointEncSliceLP`
beside an H.264 profile. Good is `ok` for H.264, a few milliseconds a
frame, and a picture that looks right; a garbled or green picture is
something the host cannot see for itself.

| System | AMD | Intel |
|---|---|---|
| Fedora | `mesa-va-drivers-freeworld` (RPM Fusion) | `intel-media-driver` (RPM Fusion) |
| Debian, Ubuntu | `mesa-va-drivers` | `intel-media-va-driver-non-free` |
| Arch, SteamOS | `mesa` | `intel-media-driver` |

HEVC through VA-API is off until asked for, because a mistake in the
headers this program writes would show as garbage rather than an error:
`pace share set codec hevc`. To name an encoder yourself: `pace share
set encoder nvenc`, `vaapi` or `software`, and `auto` to let it choose.

## Game Controllers

A viewer's controller reaches games here as a virtual controller, which the
host makes through `/dev/uinput`, or `/dev/uhid` for a DualShock 4. Only
root may open those until something gives them to someone:

- **The system service** needs nothing: its root keeper opens them and keeps
  them, writing what the service sends only while the screen is the login
  screen's, nobody's or the owner's.
- **A host that is not the service** needs them given to the person signed in
  at the computer. No package does that by itself. An administrator turns it
  on, and off again:

  ```sh
  sudo pace share controllers on     # off, or status
  ```

  It writes `/etc/udev/rules.d/60-pace-remote-seat.rules`, which gives both
  devices to whoever holds the computer's active seat session (udev's
  `uaccess`). Removing the package removes it too.

What that grants is wider than Pace Remote: **every account that signs in at
this computer** may create keyboards and controllers while it is at the
screen, and a program that opened either device keeps it after its account
signs out or switches to another user, until the program closes it (the
system takes back only the right to open it again). So turn it on where
everyone who signs in here may type into whoever comes next, as on most
personal computers. Steam's device rules (`steam-devices`) grant
`/dev/uinput` the same way, so where Steam is installed, plain controllers
already work. `pace doctor` says when controllers cannot be made, and why.

The packages always install `60-pace-remote-controllers.rules`, which matches
only the devices a host made: it hands a DualShock 4's touchpad, light and
motion nodes to the person at the computer, and keeps a controller's touchpad
off the desktop's pointer.

## A Viewer's Microphone

While a device has **Use My Microphone** on ([Sound](using.md#sound)), a
PipeWire source called **Pace Remote Microphone** exists here, at the lowest
priority, so it never becomes the default over a microphone the computer has.
Choose it in the call or recorder, or in the system's sound settings. Under
the [system service](#the-system-service) your own helper makes it, in your
session, and the service passes it the device's sound; the service itself
has no sound of its own to put a microphone in.

## Wayland

On KDE Plasma and GNOME the host talks to the compositor itself, by itself
when `WAYLAND_DISPLAY` is set and no `--display` is given. **Nothing asks at
the screen.** Installing the host and turning sharing on is your consent, as
on X11, so a computer nobody sits at can be opened. Only devices on your
fleet's list and guests you invited can connect, and the connected sign tells
whoever is at the computer who is in.

| Desktop | The picture, every monitor | Keyboard and mouse | An added screen |
|---|---|---|---|
| GNOME | Mutter's `org.gnome.Mutter.ScreenCast` | Mutter's `org.gnome.Mutter.RemoteDesktop` | A virtual monitor of Mutter's |
| KDE Plasma 6.8 and later | KWin's `zkde_screencast_unstable_v1` | KWin's `org_kde_kwin_fake_input` | A virtual output of KWin's |
| KDE Plasma before 6.8 | The same, for a program whose desktop entry names them | The same | The same |

KWin before 6.8 opens these two protocols only to a program whose desktop
entry lists them. The `.rpm`, `.deb` and AUR package install that entry
(`com.paceremote.host.desktop`, hidden from menus). An AppImage has no fixed
path for an entry to name, so there it uses the portal.

The same entry names the host to the portal: the host registers with it
(`org.freedesktop.host.portal.Registry`, xdg-desktop-portal 1.19 and later)
as `com.paceremote.host`, so the portal's dialog and the desktop's list of
permissions say "Pace Remote". An AppImage gets the entry from **Add to
Launcher** (`pace launcher add`), which writes it naming the AppImage.

**When the direct way is not there.** Both desktops call these interfaces
private, and a later version may change them. If one is missing or refuses,
the host says so in its log and uses the desktop's screen-sharing portal
instead, which asks once at the screen:

- **KDE Plasma:** a "Remote Control Requested" dialog, "Allow Pace Remote
  to gain remote control privileges?" (an AppImage not added to the
  launcher is "an unidentifiable application" there). Leave "Allow the
  application to do this without asking next time" ticked and click
  **Allow**. Every monitor is shared.
- **GNOME:** a "Remote Desktop" dialog. Turn on **Allow Remote
  Interaction** (without it your devices only watch), pick the screen,
  leave **Remember This Selection** ticked, and click **Share**.

  ![GNOME's Remote Desktop dialog: Remember This Selection, Allow Remote Interaction, and the screen to share](images/gnome-remote-desktop-dialog.png)

`pace doctor` says which way this computer uses. `pace share consent` is
for the portal alone: it brings up that dialog while you are at the computer,
so nobody has to answer it later, and on a desktop reached directly it says
there is nothing to allow. To be asked again, delete `wayland-portal-token`
in the host's folder. To use the portal on purpose, start the host with
`PACE_WAYLAND_CAPTURE=portal`.

- **A locked screen on GNOME:** GNOME shares no picture of one, and locks
  after five idle minutes by default. Turn off Automatic Screen Lock, or
  use [the system service](#the-system-service).
- **GNOME's own indicator** stays in the top bar while a viewer is connected,
  and its stop button ends the session.
- **The clipboard** on GNOME goes through the same session as the screen, for
  as long as a viewer has it open (through the portal, under the dialog's
  Allow Clipboard Access switch). On KDE Plasma it goes through KWin's
  `ext-data-control`, and through XWayland on a Plasma too old to offer it.

- **Typed text from a phone.** KDE Plasma, Sway and Hyprland type any
  character, such as é on a US layout, ✓ or 日. **GNOME types only what its
  keyboard layout has** and drops the rest: it lets no program load a keymap
  of its own. Add a layout that has the character in Settings.
- **Above 60 frames a second:** a viewer that asks for more (a 120 Hz
  phone, the Games preset) gets up to 120 by default (`pace share set fps`
  changes it), at a 1080p picture, on a monitor that refreshes that fast.
- **The picture stays on the GPU** when one monitor is shared: the
  desktop hands its pictures to the encoder as DMA-BUFs rather than copying
  them to memory, which leaves the CPU and PCIe bus to a game
  ([performance](performance.md#what-streaming-costs-a-game)). NVENC
  copies what changed on the GPU; on AMD and Intel, VA-API's video
  processor converts each picture there for the encoder, as KDE's own
  remote desktop does (built, never run on such a GPU: the desktop is
  asked for linear buffers, the only ones every VA-API driver reads, and a
  driver that refuses them sends the picture through memory again, with no
  reconnect). The host's log says `through PipeWire (DMA-BUFs, read by the
  encoder on the GPU)`. Every monitor at once, wlroots desktops, and HEVC
  4:4:4 through VA-API still read it through memory.
- **Sound** is read straight from PipeWire, so GNOME shows no microphone
  icon while a viewer is connected. Where PipeWire is not running, it is
  read through PulseAudio.

### Sway, Hyprland and Other wlroots Desktops

On these desktops the host talks to the compositor itself. Nothing asks
at the screen, so a computer nobody sits at can be opened: turning sharing
on is your consent, as on X11.

| What | How |
|---|---|
| The screen, every monitor | `wlr-screencopy`, on a thread of its own, at the monitor's refresh rate |
| Keyboard and mouse | The `virtual-keyboard` and `wlr-virtual-pointer` protocols |
| Clipboard, both ways | `wlr-data-control`, with no XWayland needed |
| A screen the viewer's size | A headless output, through `swaymsg` or `hyprctl` |
| Privacy screen | The monitors powered off, their workspaces moved to that screen |
| Connected sign | An icon in Waybar's `tray`, or a notification (mako, dunst) |
| Focus hints | The accessibility bus (AT-SPI), from programs that speak on it |

`pace doctor` lists each of these for your compositor, says what is
missing and how to get it.

- **Hyprland with `ecosystem:enforce_permissions` on** refuses the screen
  until you allow the host. `pace doctor` prints the line for your
  config, with the program's real path:
  `hl.permission({ binary = "/usr/bin/pace-host", type = "screencopy", mode = "allow" })`.
- **Monitors that are asleep** are woken when a viewer connects, as a
  moved mouse would. **A computer with no monitor** gets a screen at the
  viewer's size for the session.
- **The pointer is part of the picture** here, because these compositors
  do not hand over its shape. It moves with the stream's delay rather
  than at once in the viewer.
- **River, labwc, Wayfire and others** that offer the same protocols get
  the screen, input and clipboard. A screen the viewer's size and the
  privacy screen need Sway's or Hyprland's commands.
- **To go through the portal instead,** start the host with
  `PACE_WAYLAND_CAPTURE=portal`. It then shares the one monitor picked at
  the screen, and asks there. A compositor with no `wlr-screencopy` uses
  the portal by itself.

## A Screen the Viewer's Size

A viewer that adds a screen from its Monitors menu gets a screen made for the
session, as large as its own display. `pace doctor` says whether this
computer can make one and how, and `pace doctor screen --size 2420x1668`
makes one for ten seconds and puts everything back, so you can see what a
viewer would get (`--privacy` blanks the monitors meanwhile, and `--then
1668x2420` gives it a new size halfway, as a tablet turned upright would).
`--shot made.png` also reads the made screen's picture meanwhile, as a
session would, writes the last one to that file and says whether it is all
black: a window dragged onto the made screen should be in it.
A screen that cannot be made, or made again, is never stood in for: the
viewer gets no picture and the reason, with Try Again.

**On X11** the host works through RandR, one of three ways:

- **A computer with no monitor**, whose X server is a virtual one (Xvnc,
  Xvfb, the dummy driver): its one output takes a mode of the viewer's
  size, and goes back afterwards.
- **A graphics card with nothing plugged in:** the X screen itself is
  sized, and a monitor is defined over it for window managers.
- **Beside real monitors:** a spare, disconnected output is lit at the
  viewer's size, to the right of the others. Kernel graphics drivers allow
  that; NVIDIA's own driver may refuse, and the viewer is told so.

X11 has one scale for the whole desktop. A viewer whose display doubles
everything gets a screen of half its pixels, shown larger, so text is the
size it is on the viewer's own.

**On Wayland** KDE Plasma and GNOME make a virtual output for the session,
sized to the viewer and given its display scale, with no dialog. Through the
[portal](#wayland) the desktop asks once more the first time (a screen of its
own is another kind of sharing), and the host keeps that answer beside the
first (`wayland-portal-token-made`). Sway and Hyprland make a headless output
through their own command, which the host reads directly, with no setup.

**How it joins the desktop.** The Monitors menu offers **Extra Screen as
Main** and **Extra Screen Beside Monitors**, and switches at any time. When a
device does not say, the made screen is the main one only while nobody is
using the computer (no input there for five minutes, or a locked session) or
its monitors are blanked.

| Desktop | Extra Screen as Main | Extra Screen Beside Monitors |
|---|---|---|
| X11 | The RandR primary output | Beside the monitors. A computer whose only screen is the made one has nothing to put it beside, and the menu says so |
| KDE Plasma | First in KDE's screen priority | Last in it |
| GNOME | Mutter's primary monitor | Beside the primary |
| Sway, Hyprland | These desktops have no main screen, and the menu says so | Always |

A desktop that cannot say how long it has been idle counts as in use, so
nothing moves. Everything goes back when the screen goes, and the watcher
puts it back if the host dies first. **Use as a Second Screen** always adds
it beside the monitors, in a picture of its own while other devices view
the computer's; move it in the desktop's display settings. Where nothing
can go beside them (a virtual server's one output, or no spare output on
the graphics driver), the device is told why and nothing is resized.

If the viewer's connection drops, rather than the viewer leaving, the made
screen waits 60 seconds for that device to come back, with its windows
where they were. Only that device gets it, and a guest's screen is
never kept. The computer's own monitors show again at once.

## The Privacy Screen

**On X11** every lit monitor's brightness table goes to black. The picture
sent is read before that table, so the viewer sees the screen and the
monitor shows black. (Putting the monitor to sleep would not last: the X
server wakes it at the next key, the viewer's included.)

**All Monitors with an added screen** holds the added screen too, on X11, on
GNOME and KDE Plasma, and on Sway and Hyprland. Through the portal, which
shares one picture at a time, All Monitors goes back to the computer's own and
the added screen is removed.

**On Wayland** a compositor gives a program no such table, and a monitor
that is off sends no picture. So the privacy screen works together with an
added screen: the computer's own outputs are turned off (KDE Plasma
through `kscreen-doctor`, GNOME through Mutter's display settings, Sway
and Hyprland through `swaymsg` and `hyprctl`) while the session works in
the screen made for it, and their windows move there. On Sway and Hyprland
each workspace goes back to its monitor afterward. Without a screen of its
own the switch says so.

Either way the monitors come back when the session ends, and a small
watcher process (`pace-host display-guard`) puts them back if the host is
killed or crashes first. It does the same for a screen made for a viewer:
on X11 the screen returns to its size and a spare output goes dark, and on
Sway and Hyprland the made output is removed. The host starts the watcher
before it changes anything. If the watcher cannot start, the host leaves
the screens alone and the viewer is told why.

## A Server With No Desktop

A server usually has no monitor, display manager or desktop, so there is
nothing to share. One command gives it a desktop that needs no graphics
hardware and shares it:

```sh
pace share headless --install      # installs Xvfb and Xfce if missing, through sudo
pace share headless --size 2560x1440
pace share headless --off          # removes the desktop; sharing stays on
```

Without `--install` it prints the exact package command for `dnf`,
`apt-get`, `pacman` or `zypper` and changes nothing. If a desktop is already
installed (Xfce, MATE, LXQt, KDE Plasma, Openbox, IceWM or Fluxbox) it uses
that one.

It runs as a service of your own account (`pace-desktop.service`), which
starts with the computer with nobody signed in. Its screen is a virtual X
server (`Xvfb`) that opens no network port and is readable only by your
account. Adding a screen works on it, and `pace share off` removes it
along with sharing. A computer that already has a desktop is told to use
`pace share on` instead.

## The System Service

For a computer nobody sits at. After a restart it is on your tailnet
before anyone signs in, and a viewer shows its sign-in screen. A locked
screen is shown too, and you unlock it by typing the password. The session
does not end when the screen locks.

![The sign-in screen of a Fedora computer in the viewer, after a restart with nobody signed in, with a notice that shells and files work](images/linux/sign-in-screen.png)

**Install it** with an administrator's password, on a computer already in
your fleet, from the `.rpm` or `.deb`:

- In the app: This Computer, **Keep Sharing at the Sign-In and Lock Screen**.
- In a terminal: `sudo pace share on --system` (`--owner NAME` when the
  account whose computer it is did not run `sudo`).

**Three programs, as three accounts:**

| Unit | Runs as | Does |
|---|---|---|
| `pace-host-system.service` | `pace-remote`, an account owning one folder | Holds the computer's key (sealed by the TPM where there is one), decides who is admitted, runs the session |
| `pace-host-keeper.service` | root, with no network | Hands the host the screen's framebuffers, and keeps its keyboard, pointer and controllers |
| `pace-host-helper.service` | You | Your shells, files, clipboard, sound and a viewer's microphone |

[Security](security.md#linux-and-macos-what-runs-as-whom) says what each is
kept from. Logs: `journalctl -u pace-host-system.service -u
pace-host-keeper.service`, and `journalctl --user -u
pace-host-helper.service`.

**What you get.** The sign-in screen, lock screen and desktop in one
session, with no screen-sharing dialog on GNOME or KDE. Shells and files
work before anyone signs in. The clipboard and sound wait for your desktop.
If another account is using the screen, a viewer is told so and shown
nothing.

**An added screen and blanking the monitors** work on your signed-in desktop:
the service hands over to your own helper, which makes the screen or blanks
the monitors there, with no dialog. Only where the desktop has to use [the
portal](#wayland) does it want a person's consent: the host then asks as soon
as you are signed in after turning it on, while you are at the computer, and
never again. If you were not there, run `pace share consent` at the computer:
until then, a device asking for an added screen waits on a dialog nobody can
answer.
The made screen's picture comes through your helper, always in shared
memory: the helper hands it on as pixels, so it never asks the desktop for
pictures kept on the GPU (which only an encoder in its own process could
read). Where the pointer is and its shape come through the helper too,
from the desktop's own word on the made screen: on it, at its place there
and drawn at its scale; on one of your monitors, not shown on that device.
The pointer and keyboard still go through the keeper's devices: the
service keeps reading
your desktop's arrangement while it shows that screen, finds the screen in
it by name, and puts a touch on it at the place it was made, at any display
scale. KDE Plasma brings back the layout it last had with that screen
added, and that can move your own monitors (to where they stood when a
screen was last added); the helper puts them back where they were a moment
before, and moves the made screen to their right if it would overlap one.
At the sign-in and lock screens nobody's desktop is there to do it, so the
menu says "A screen can't be added while Pace Remote runs at the sign-in
screen."

**Every monitor as one picture.** The Monitors menu offers **All
Monitors** wherever more than one monitor is lit, at the sign-in and lock
screens as on the desktop. The service reads each monitor's own image from
the graphics card, turns it upright, and puts it where the desktop placed
that monitor, on the same grid of pixels the menu's sizes use. A monitor is
read again only when it shows a new frame (each at its own refresh rate)
or, at most every tenth of a second, to catch a program that draws without
one, and only what changed is handed on. A picture larger than the
encoders take (4096 pixels wide) or the device's screen is sent smaller,
and the menu says by how much ("6000 × 2654 at 46%"). Clicks and touches
land on the monitor under them, at the place on it they were made.

**On the GPU.** On a computer with a GPU, the service draws each
monitor's framebuffer into the picture on that GPU: turned upright, scaled
to the size sent and, in All Monitors, put in its place, there. With an
NVIDIA GPU, NVENC reads that picture where it is, so nothing crosses to the
processor's memory: a 4K monitor sent to a phone costs the service about a
tenth of a core at 60 frames a second, beside a game
([performance](performance.md#the-system-services-console-on-the-gpu)).
The log says `the console's framebuffers (DP-3, drawn on the GPU, which
the encoder reads in place)`. On AMD and Intel the picture is drawn in a
linear layout and VA-API's video processor converts it where it is for
the encoder (built, never run on such a GPU; `pace doctor bench
--console-test 3840x2160 --encoder vaapi` checks it without reading
anyone's screen). With software encoding, or a VA-API driver that will not
take the picture, it is read back at the size sent (`drawn on the GPU,
then read back`). A screen that flipped to another
framebuffer is drawn again; one that did not (a text console, a program
that draws on the screen itself) is compared with its last picture on the
GPU, a tile at a time, at most every tenth of a second. Where the GPU will
not draw a framebuffer, the service reads it on the processor as before
and says why in its log; a virtual machine's or a server's display chip,
whose framebuffers are plain memory, is always read that way.
`PACE_KMS_GPU=0` in the service's environment reads on the processor
everywhere.

**When the GPU does not answer.** A graphics card nearly out of memory (a
game holding most of it) may not fail a call but sit in it: NVIDIA's
driver, refused a channel for a new context, was seen to take half a
minute to open and then never finish a frame. So the service makes every
call into the graphics driver on a thread of its own and waits for it at
most 3 seconds to open and 2 to answer each call after. Past that the
thread is left behind and the screens are read without that GPU from the
next frame: mapped as plain memory where the framebuffer allows it. A card
whose framebuffers only its driver can read (an NVIDIA card's, laid out in
its own tiles) cannot be read without the GPU, so the session ends within
seconds and the viewer is told why in place of "Connecting…", for
example: `the graphics driver did not finish opening the GPU in 3 s: the
graphics card is nearly out of memory (7383 of 8192 MB in use): closing a
game or another program that uses it frees some`. While a thread left
behind is still in its call, that card's driver is not opened again: the
next session goes without it at once. The same words follow an encoder on
the GPU that would not start (NVENC says
`cannot start CUDA on the NVIDIA GPU (error 210, CUDA_ERROR_ALREADY_ACQUIRED)`
when it cannot get the memory a context needs; nothing smaller can be
asked of it, so the host encodes in software).
`PACE_TEST_GPU=stall` in the service's environment makes opening the
graphics driver wait forever, and `fail` makes it fail as out of memory,
without touching the GPU, and tries the GPU even on a virtual machine's
display, so this can be tried anywhere.

**Check it** with `pace share` and `pace doctor`. **Run `sudo pace
doctor console` on your own graphics card before you rely on this:** it
reads each screen once, the way the service does (`--shot file.png` saves
what it read), draws it on the GPU and says whether that matches and
whether the encoder reads it there. On an NVIDIA card it reads monitors
through the driver, including a framebuffer in 16-bit floats (KWin's for
HDR and wide color; an HDR monitor's light is shown as an ordinary monitor
would show it). A
monitor the desktop turned on its side is shown upright, and clicks land
where they are made: the service learns the turn from the owner's desktop
while someone is signed in, and from the sign-in screen's own settings
(GDM's `monitors.xml`, SDDM's or Plasma Login Manager's
`kwinoutputconfig.json`) before.

**Its new key.** The install makes the computer a new key, because
a program could have copied the old one. The app that turned the service on
approves it in the same step (it asks for the fleet's passphrase, when there
is one); otherwise, on an admin device, press **Approve New Key** on the Fleet
page, or run `pace rekey`: the old key is refused from then on. Until then the
computer answers with the old one, and the Fleet page and `pace status
--sync` say so. The audit log moves to the service with the key, and back to
you when the service is turned off. The administrator's prompt names Pace
Remote and what it is for (a polkit action the packages install; an AppImage
has none, so the prompt shows the command).

**Remove it:** turn off **Keep Sharing at the Sign-In and Lock Screen**, or `sudo pace
share off`. It gives the key back to your folder, so the computer stays in
your fleet (`--delete-data` deletes it instead).

**Things to know:**

- Joining a fleet with the service on (`pace join --share`, or **Join a
  Fleet**) asks for an administrator's password. The service takes the new
  fleet within a few seconds.
- A startup disk that asks for a passphrase stops before any of this
  starts, unless a TPM unlocks it.
- **Tailscale needs no app.** The built-in one moves to the service when you
  turn it on, keeping its name and address, and starts with the computer.
  Where the Tailscale app is used instead, it must start with the computer.
- The service's account uses the GPU through its render node, with the
  `render` group. Where a system keeps NVIDIA's device files to the `video`
  group (Debian), the service encodes in software until you add it:
  `sudo systemctl edit pace-host-system.service`, then `[Service]` and
  `SupplementaryGroups=render video`.
- The service cannot read your folder, so it uses the system's Cisco
  OpenH264, or a checked copy of yours.
- With several monitors, one is shown at a time, and a click lands where it
  points however they are arranged, turned or scaled. On your desktop the
  arrangement, which monitor is turned and which is the primary come from
  the desktop (GNOME, KDE Plasma, Sway, Hyprland, or any X11 session),
  through your helper; if it cannot be asked for a moment, the last
  arrangement it gave stands.
  At GDM's sign-in screen it comes from GDM's `monitors.xml`, read when the
  service starts (`sudo systemctl restart pace-host-keeper` after changing
  it). At other sign-in screens monitors are taken as left to right.
- **A console the service cannot read** (a graphics driver that shows it no
  framebuffer): while you are signed in and unlocked, the viewer gets your
  desktop through your helper instead, after the desktop's usual
  screen-sharing dialog. A locked screen or a sign-in screen then ends the
  session and says why.
- Text typed from a phone follows the system's layout (`localectl`).
- On GNOME on Wayland, text copied in most programs reaches the viewer only
  while an X11 window has the focus, with or without the service.

## Full Screen Here

How [full screen](using.md#screens) behaves when this Linux computer is the
one you view from:

- **X11:** the window asks the window manager for full screen, so a bare X
  server with none keeps it a window. KDE's window menu and a window
  manager's own full-screen key are followed, as the Session Bar's button
  is. The keyboard is grabbed, so Alt+Tab and Super reach the computer.
- **Wayland (KDE Plasma, GNOME):** the desktop decides where a new window
  goes, so it opens where the desktop puts it, usually the monitor with the
  pointer. **Move Window to Next Monitor** works there only in full screen,
  where the window asks for the next monitor's own output. The keys
  shortcuts-inhibit lets through reach the computer; GNOME asks once
  whether Pace Remote may have them.
- Reduced motion is GNOME's Animations switch or Plasma's animation speed
  at instant.

## A Picture at Another Size

When this computer shows a screen larger or smaller than one of its
pixels to one of the stream's, the picture goes through the sharp scaler
([architecture.md](architecture.md#scaling-and-display-density), "The
picture at another size"), on the GPU, whichever way it is drawn:

- **A window of its own drawing from the GPU** (Vulkan Video and SDL's
  Vulkan renderer): the presenter runs the scaler as a compute shader into
  a picture of exactly the size shown, from the decoder's planes, and SDL
  draws that one to one (`shim/present_vk.c`, `shaders/scale.wgsl`).
- **A window drawing copies** (SDL's OpenGL or OpenGL ES renderer): SDL
  draws the picture at its own size into a texture, which turns YUV into
  RGB, and the scaler draws that over the window (`shim/scale_gl.c`,
  `shaders/scale.frag`).
- **The app's tabs** (egui's OpenGL): a paint callback draws the picture
  through the same GLSL, with the tab's rounded corners.

Where the window is drawn in software (Mesa's llvmpipe, as on a virtual
machine with no GPU; the viewer's log says `drawn in software`) the filter
would cost about 15 ms a frame at 1920x1080, so a picture at another size
keeps bilinear filtering there, the cheapest that still looks right,
unless `PACE_SCALER=sharp` asks for the filter. The app's tabs do the same
on llvmpipe. A window drawing copies through SDL's Vulkan renderer (the rare
fallback after the GPU's own way failed in a session) is drawn bilinear.

## What Has Been Run

Once each, on an Intel i5-12600K with an NVIDIA RTX 3070: the programs as
stand-in machines on throwaway Xvnc displays, private headless
compositors, and stock desktops in virtual machines with no GPU. The
numbers are in [performance.md](performance.md); what has not been run is
in [verification.md](verification.md).

| Area | Run on |
|---|---|
| The stream: NVENC (H.264, HEVC, 4:4:4) and OpenH264, Vulkan Video and NVDEC, loss recovery and recovery frames, codec choice and a forced codec, a second encode for slower devices, several devices at once | Stand-in machines behind `pace-relay`, and to a MacBook over real Wi-Fi |
| The picture kept on the GPU (DMA-BUFs into NVENC), and its fall back to shared memory | A private headless KWin 6.8 |
| The system service's console drawn on the GPU into NVENC: one monitor scaled, 4K unscaled, turned a quarter each way, 8-bit, 10-bit and half-float framebuffers, the picture compared with the processor's reading, beside Unigine Heaven | `pace-host bench --console-test` (the service's capture against a stand-in screen on the RTX 3070, not a real monitor's framebuffer) |
| X11: a screen the viewer's size, the privacy screen and its watcher after a killed host, an added screen that cannot be made, a made screen kept across a dropped connection | Xvnc, and an Xorg with the dummy driver |
| `wlr-screencopy` on a thread of its own: 60 new pictures a second at 60 where it read 30, monitors added, removed and resized during a session, a screen made for the viewer with the privacy screen, a monitor put to sleep and woken, the damage audit; a change from HEVC 4:2:0 to 4:4:4 with no pause there and on KWin's DMA-BUFs | Hyprland 0.57 in a private headless session (`scripts/versus.sh --host-display hypr`), KWin 6.8 |
| Wayland with no dialog, and the portal as the fallback: the picture, input, the clipboard, added screens, All Monitors, display scales, the privacy screen, a killed host | GNOME 51 in a virtual machine, KWin 6.8, Sway 1.12 and Hyprland 0.57 in private headless sessions |
| How a session that can't start, is refused or ends is shown: "Couldn't reach studio" with Wake, Waking, and the picture once the stand-in host answered the packet; the reconnecting banner's Wake; another device's Disconnect Others; a protocol version the host refused ("studio needs an update"), in the app's tab, the viewer's dialog and `pace open`; `pace open` waiting while `pace wake` ran | Stand-in machines with `test-seams` hosts |
| The system service: a restart, signing in through the viewer, lock and unlock, two monitors (one turned, clicks landing to the pixel at KDE's lock screen), its key sealed by an emulated TPM, the built-in Tailscale as the service's | GNOME on Fedora 45 and Ubuntu 26.04, and KDE Plasma on Fedora, in virtual machines |
| The system service's All Monitors on the maintainer's desk (a 4K monitor at 150% between two KWin turns to portrait, the 4K the main one): the picture placed, turned and sent at 21% and 46%; each monitor's corners and middle pointed at from the desktop viewer, tapped from the iPhone simulator and the Android emulator, and checked against KWin's own pointer (within one device pixel); switching between one monitor and all of them from each; the sign-in screen's three monitors as one picture | KDE Plasma on Fedora in a virtual machine with three displays |
| Use as a Second Screen through the system service, with the maintainer's monitor layout: touches at 100% and 200% landing where aimed on the made screen (checked against KWin's own pointer), a window there dragged and its button pressed from the Android emulator, KWin's remembered layout moving a monitor and the helper putting it back, the first picture at the phone's full size, and the monitors as they were after Disconnect | KDE Plasma on Fedora in a virtual machine with three displays; the Android emulator and the `probe` example |
| The made screen on NVIDIA, through the owner's helper as the service drives it: its picture (black before, when the helper asked for DMA-BUFs nobody read) and where the pointer is and its shape (the made screen's middle and a corner to the pixel, not shown on each of the three monitors, 64 pixels square at 200%); the same made screen from the host itself to the `probe` example and the desktop viewer | A private headless KWin 6.8 compositing with OpenGL ES on the RTX 3070, shaped like the maintainer's desk; the helper's capture job driven over its pipe as the service drives it |
| `pace type` through the system service's keyboard, paced: a web form's fields (`pace click`, `pace key ctrl+a`, `pace type` each) and a 95-character line with capitals, doubled letters and shifted digits, exact in a Firefox form every time with four busy loops loading the machine (before, 3 of 7 garbled, with `SYN_DROPPED` from the kernel and Firefox's add-ons opened by a stuck Shift); a typing command killed midway left no key down. The same line through X11 into a Tk editor, exact unpaced | KDE Plasma on Fedora in a virtual machine (`libinput debug-events` as the second reader); stand-in machines on Xvnc |
| A server with no desktop (`pace share headless --install`) | Fedora 45 with its desktop removed |
| The packages: a first run from the launcher, a fleet both ways, the service, a reinstall over a running host, removal | The `.rpm` on Fedora 45, the `.deb` and the AppImage on Ubuntu 26.04, in virtual machines; the AppImage also in containers of Ubuntu 22.04, Debian 13, Arch and openSUSE Tumbleweed |
| The ways in: the built-in Tailscale, Local Network with no Tailscale, Open to the Internet refusing another fleet's key | Stand-in machines and a private control server (headscale) |
| The built-in Tailscale against Tailscale's own service: signing in on its real page from the app, the screen, a terminal and files over a direct path and a relayed one, a restart without signing in again, Sign Out | Two stand-in machines on one computer, on the maintainer's tailnet |
| Guests: an invite from the app and from `pace guest`, Let In, a controller, Keyboard and Mouse, Remove; a guest from elsewhere through UPnP, PCP and NAT-PMP | Stand-in machines; a real miniupnpd in private network namespaces |
| Which screens a guest sees: invites for the main monitor, one monitor and all of them from the app, `pace guest` and an Android tablet; This Screen Isn't Available while another monitor or every monitor is shown, and while its monitor is unplugged; a monitor plugged in that is never its; the screens changed while it watches; the picture going to its monitor once the owner left | Stand-in machines, studio with three monitors on Xvnc (X11) |
| An invite's connection that drops and comes back: the app frozen past QUIC's 30 s idle timeout while a guest knocked, then the knock shown with a working Let In; the host frozen, then "Couldn't reach studio" with Try Again and every answer waiting, and the invite back by itself. A knock heard by a second running app (tablet) at its check and its notice gone within a second of Let In on laptop. A card naming a guest ("Open on laptop and Guest Sam"), and catching up 40 s after a viewer was killed. The viewer's "Guest Sam sees nothing now" staying its 12 s | Stand-in machines (X11) |
| The maintainer's own KDE Plasma 6.8 on Wayland: sharing with no dialog and through the portal (its dialog naming Pace Remote), each monitor and All Monitors at 150% and 100% with clicks at the monitors' edges, the monitors' names and Next Monitor, NVENC, input, a lock during a session, the clipboard with Klipper, the keyboard grab and the app's title bar; `doctor console` on the NVIDIA card, at the lock screen too, with turned monitors and a 16-bit framebuffer | An RTX 3070 with a 4K monitor and two portrait ones, the viewer on a throwaway display of the same computer |
| One Screen While Connected: on, off, Sized to This Device, a second device, a monitor plugged in meanwhile, and every monitor put back after Disconnect, a dropped link and a killed host | The maintainer's three monitors; a private KWin with phones, tablets and foldables as the devices; GNOME and KDE in virtual machines (KDE through the system service); an Xorg with the dummy driver |
| A second screen beside another device's session: its own added screen and encode while that device shows Monitor 1, a touch landing on the added screen, One Screen from the other device leaving it on, the other device's Monitors menu naming it, a dropped connection coming back to the same screen, and nothing resized where there is no room (a virtual server's one output); One Screen refused up front where monitors share one output, and a failed ask told to the device that asked | An Xorg with the dummy driver and Xvnc (X11); a private KWin on its direct route (Wayland) |
| No stale picture from a desktop's short damage (`PACE_DAMAGE_AUDIT=1`) | A private KWin shaped like the maintainer's desk; GNOME 51 in a virtual machine and a headless Sway, both at 150% |
| Drags, dropped files and large copies, with a slow clipboard owner | Qt programs on X11 and in a private KWin |
| The connected sign: the tray icon and its menu, the notification where there is no tray, the app's icon carrying it | A real KDE Plasma 6.8 panel in a private headless session; Waybar and mako |
| The app and the viewer: every page and flow, tabs, running terminals, files, sound, controllers, updates, recovery, groups, the fleet key's passphrase, the sharp scaler, a viewer drawing in software | Stand-in machines, with test audio devices and virtual controllers |
| A bug said, not a silent close: the app's panic on a thread of its own (shown at once) and on its main thread (shown at the next start), its viewer window ended by a crash; the app's window and the viewer's at 1 by 1 pixel and minimized, and the host's screen changed four times under both | Stand-in machines on Xvnc |
| A host stopped mid-session (SIGTERM, as an update or the service manager stops it): its devices told first, then every screen and encoder let go of before the process ends; 50 stops while streaming with NVENC, each within 1.2 s, 10 more with the GPU's memory nearly full, and two whose encoder close never returned, which ended within 7.4 s and said why | Stand-in machines (X11) |
| A viewer window closed and the app quit while decoding with NVDEC, at random moments (the window's close, SIGTERM, SIGINT; before and after the first picture): 60 closes of the viewer and 50 of the app with a tab open, 34 of them with the GPU's memory nearly full, each ending within 3 s, none hung or crashed; Vulkan Video the same, 15 closes; a decoder close made slower than the viewer waits ended at the wait without exit handlers | Stand-in machines (X11), Vulkan hidden for the app's NVDEC |
| A session's labels in the core's words (`session_words`, `files_words`, `terminal_words`, `running_words`): the app's Session Bar tooltips and More menu, Share the Clipboard turned off for one session with its hint and notice (Settings left on), the viewer's More menu and the same switch, a Files tab's row menu ("Delete Documents…", "Open Terminal Here") and an empty folder, a terminal's menu and Find ("4 of 4", "No Matches"), Running Terminals and its End question | Stand-in machines (X11) |
| What a session says, in the core's words (`pace_client::says`): in the app's tab, studio's one monitor at Next Monitor, "No sound", Capture Keys on and off, Lock the Mouse, both let go, studio's clipboard sharing turned off and on there, Here Now, Disconnect Others (its "Disconnecting tablet…" replaced at once by "tablet disconnected from studio."), "Reconnected to studio." after a host restart, a download's line in the Files drawer; in the viewer's window, the outcome of files sent with `--send-files` | Stand-in machines (X11) |

## Limits

Not yet run: a screen lit beside a real monitor, a real monitor blanked by
the privacy screen, focus hints on a wlroots desktop, river, labwc or
Wayfire as hosts, VA-API on any GPU, the system service streaming from a
real graphics card or on Debian, a real GNOME or wlroots desktop, a real
controller or speakers, a computer actually woken from sleep, signing out
and back in, an upgrade between package versions, or an update from a
published release. [verification.md](verification.md) keeps the list.
