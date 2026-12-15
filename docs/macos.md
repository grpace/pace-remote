# macOS

## For Humans

Pace Remote runs on a Mac with Apple silicon (an M1 or newer), and it is
the same app as everywhere else. What differs is how
carefully macOS guards the screen, and that is most of this page.

A Mac lets no program watch the screen or move the pointer until its owner
says yes in System Settings. Sharing a Mac therefore starts with two
permissions: Screen Recording, so the picture can be sent, and
Accessibility, so your other device's mouse and keyboard work. Without the
second, your devices can watch and not touch. macOS asks for one at a
time, and the page lists each prompt.

Two more things are worth knowing. The app is not signed with an Apple
developer certificate yet, so macOS stops it the first time you open it,
and the page shows how to open it anyway. Until it is signed, macOS also
asks for those permissions again after every update. And a Mac that should
be reachable before anyone logs in needs the optional system service,
which has run in part: it shows the login window, which macOS lets no
program type at, and has not yet run at the lock screen.

Everything here ran on one MacBook Pro.

---

Pace Remote is built for Apple silicon and macOS 13 and later. Setting up a
fleet is the same everywhere ([Getting Started](getting-started.md)).
Everything that has run, ran on one 14-inch MacBook Pro (M1 Pro, macOS 27)
against Linux computers over a tailnet.

## Install

One file, `pace-remote-…-macos-arm64.dmg` for Apple silicon, or
`pace-remote-…-macos-x86_64.dmg` for an Intel Mac, from the
[latest release](https://github.com/grpace/pace-remote/releases/latest), or
built on a Mac with `scripts/package.sh macos` (add `--arch x86_64` for
Intel; the Intel build compiles in CI and has not run on Intel hardware yet)
([packaging](../packaging/README.md)). Open it and drag **Pace Remote** to
**Applications**, then open it from there. It needs nothing from Homebrew.
The `pace` command is at
`/Applications/Pace Remote.app/Contents/MacOS/pace`. The host,
`pace-host`, is a small helper app inside it
(`Contents/Helpers/Pace Remote Host.app`, with a link at
`Contents/MacOS/pace-host`), so that it can carry the permissions Apple
grants per app; macOS still names it Pace Remote.

From the first stable release on, Homebrew installs it too: `brew install
grpace/tap/pace-remote` (a cask, updated by the release workflow).

![The disk image in Finder: the Pace Remote app beside a link to Applications](images/macos/disk-image.png)

**The app is not signed yet**, so macOS stops a
downloaded copy:

1. Opening it shows "“Pace Remote” Not Opened." Choose **Done**.

   ![Gatekeeper: "Pace Remote" Not Opened, with Move to Trash and Done](images/macos/gatekeeper-not-opened.png)

2. In System Settings, Privacy & Security, under Security, choose **Open
   Anyway**, confirm, and give your password or Touch ID. (This step has
   been seen up to the button, and not confirmed.)
3. Keep it in Applications. Sharing refuses to start from the disk image or
   a temporary copy, because it would stop at the next login.

**Updates.** Settings, About, **Update Now**, or `pace update`. Until the
project has a Developer ID, macOS treats each new version as another
program and asks for its permissions again. With the system service on, an
update asks once for an administrator to update the service's own copy
([Updates](updates.md#the-system-service)).

To remove it, see [uninstall](uninstall.md#macos).

## Permissions

A Mac asks its owner before any program sees the screen or controls the
pointer. Turning on **Share This Computer** brings up these prompts, each
naming Pace Remote. macOS shows one at a time, so Screen Recording comes
first and Accessibility the next time sharing starts:

| Permission | What it is for | Where | Without it |
|---|---|---|---|
| Screen & System Audio Recording | The screen and sound | Privacy & Security | The host cannot run |
| Accessibility | The viewer's mouse and keyboard, and Cmd+Tab into a tab with Capture Keys on | Privacy & Security (named "Device Control and Data Access" on macOS 27) | View-only |
| Incoming connections | Your devices reaching the host, by any way in: the firewall goes by program, so a block keeps out the local network too, and `pace doctor` says so | Asked when the firewall is on | Devices get no answer |
| Paste from Other Apps (macOS 15.4 and later) | Sending what you copy on the Mac | Privacy & Security: set to Always Allow | What you copy stays on the Mac |
| Files & Folders, Downloads | Saving dropped files | Asked the first time | The viewer is told where to allow it |
| Microphone | **Use My Microphone**, when this Mac views a Linux or Mac computer | Asked the first time you turn it on | Nothing is sent |

![macOS's prompt when sharing starts: "Pace Remote" would like to record this computer's screen and audio](images/macos/prompt-screen-recording.png)

The first viewer to connect brings one more question, to "bypass the system
private window picker". Click **Allow**. After granting, restart sharing so
the host picks the grants up. **Open in System Terminal** also asks to
control Terminal, once.

**Settings, Permissions** (built) lists each permission sharing needs
right now, for the running host and, with Keep Sharing at the Sign-In and
Lock Screen on, for the system service's copy, plus the app's own
microphone. Each answer is the program's own, asked every few seconds while
the page is open, not System Settings' switch, so a switch an update voided
reads **Not Counted** instead of looking on. Each row has the one button
that opens the right pane, and the path of the program to add with + beside
**Show in Finder** and **Copy**. First run opens it after sharing starts;
the Fleet page points there while one is off.

macOS grants these per program. While a host is running, `pace doctor` and
This Computer report **that host's** grants, whichever program asks, so a
host that cannot capture shows under Needs Fixing. With no host running they
report the program they run from. The host's log (`host.log` in the data
folder) says what it lacks at each start.

Each build asks once. A host restarted without the grant does not raise the
dialog again, and waits for the switch and a restart of sharing.

**macOS asks again about once a month.** Since macOS 15, the system
confirms Screen & System Audio Recording again roughly every month and
after some system updates, with a dialog on the Mac's own screen. Until
someone at the Mac clicks **Allow**, the host cannot capture, so a Mac
nobody sits at is unreachable from then on: the sign-in and lock screens
too. Apple ends these questions for remote desktop apps with an
entitlement it grants on request, which Pace Remote does not have yet.

### A New Build Loses the Permissions

macOS ties each grant to a program's signature. An app signed ad hoc, which
every build is today, is known only by its exact contents, so a rebuilt or
updated host counts as a new program even though System Settings still
shows it switched on. To fix it, select the old entry, remove it with the −
button, start the host so it asks again, and switch on the new entry.

**Building from source,** `scripts/mac-dev-sign.sh` keeps the grants across
builds. Run it after `cargo build --release`. It makes a self-signed
certificate in a keychain of its own and signs the programs with it, and
`--remove` deletes it. Gatekeeper does not trust this certificate, so it is
for a development computer only. A Developer ID would solve this for
releases.

## Start at Login

**Share This Computer**, or `pace share on`, installs a launch agent
(`~/Library/LaunchAgents/pace-host.plist`), with no administrator rights.
launchd starts it at login and again if it exits, and `pace share off`
removes it. Kept shells are held by a process of their own, so they survive
the host restarting, and end when you log out or restart the Mac.

## The System Service

For a Mac nobody sits at: a host that starts before anyone logs in, shows
the login window to a viewer, and keeps a session through a locked screen.

**Partly run.** On one Mac (macOS 27, unsigned), turned on and off from
the app's switch, it showed a viewer the real login window. Typing and
clicking at the login window do not work: macOS drops them (see What
macOS itself decides). The lock screen and a restart have not been run
([what is left](verification.md#as-root)). It is off until an
administrator turns it on, and turning it off puts the key back.

**Turn it on** with **Keep Sharing at the Sign-In and Lock Screen** on the
app's This Computer page, once sharing is on. macOS asks for an
administrator's password once. In that one step the app copies its
programs to a folder only root can change, installs the service from the
copy, and approves the Mac's new key when this device holds the fleet
key. By hand, an administrator makes the same copy and runs the install
from it:

```sh
sudo mkdir -p "/Library/Application Support/Pace Remote/bin"
sudo install -m 755 "/Applications/Pace Remote.app/Contents/MacOS/"{pace,pace-host,pace-tailnet} "/Library/Application Support/Pace Remote/bin/"
sudo "/Library/Application Support/Pace Remote/bin/pace" share on --system
```

Use `install` and not `cp` to replace a program that is already there: `cp`
writes into the old file, and macOS then kills the next run because the
file no longer matches its cached code signature.

The install refuses to run from anywhere else, because a program running as
you could change the file before it became a root service. It moves this
Mac's key to a folder only root can read and Time Machine skips, where it
stays a file ([why](security.md#where-keys-live)), pins your fleet's list,
and installs three launchd jobs:

| Job | Runs as | Does |
|---|---|---|
| `com.paceremote.host` (daemon) | root | Listens, admits, runs the session. Reads no screen |
| `com.paceremote.loginwindow` (agent) | root, only at the login window | Reads the login window. Types at it too, where macOS lets it (below) |
| `com.paceremote.helper` (agent) | You | Your screen, shells, files, clipboard and sound |

On Linux only a small helper is root. On a Mac the daemon must be, which is
a larger thing to trust ([security](security.md#honest-limits)).

**Its two permissions.** The copied `pace-host` needs Screen & System
Audio Recording and Accessibility, which System Settings lists as
`pace-host`. macOS asks for each once for each version: Accessibility when
the service starts, Screen Recording when a viewer first connects. Until
Screen Recording is on, a viewer sees black and is told which switch to
turn on, and the picture comes by itself within a few seconds of turning
it on. The same two grants serve the login window, where the service's
root agent reads the screen. A copy that is not signed is a new program
to macOS after every update: its old `pace-host` row still looks on and
no longer counts. Select it, press −, and let macOS ask again (or add
`/Library/Application Support/Pace Remote/bin/pace-host` with +).

There is no `pace doctor console` on a Mac, as Linux has (the command says
why): the login window can only be read from inside its own session, by the
agent launchd starts there, so no command run from a terminal can read it
the way the service does. To check it, log out with the service on and open
the Mac from another device.

**Its new key.** The install makes the Mac a new key, because a
program could have copied the old one. The app that turned the service on
approves it in the same step, when the device holds the fleet key and
reaches the service (at the computer's address, or the one Set Address
gave it); otherwise, on an admin device, press **Approve New Key** on the
Fleet page, or run `pace rekey`: the old key is refused from then on. The
audit log moves to the service with the key, and back when it is turned
off. Joining a fleet with the service on asks for an administrator's
password.

**What macOS itself decides:**

- **FileVault:** after a restart, Apple's unlock screen comes before any
  program runs. `sudo fdesetup authrestart` restarts past it once.
- **The login window can be seen, not typed at.** loginwindow turns on
  Secure Event Input there, and macOS drops every key and click a program
  posts, a root agent's included. A viewer says so as the sign-in or lock
  screen comes up ("You can see it, but typing and clicking there don't
  reach it"), rather than letting keys vanish. Log in at the Mac, or turn
  on Screen Sharing in System Settings for that moment. Typing there waits
  on Apple's virtual HID entitlement, whose keyboard macOS treats as
  hardware ([Game Controllers](#game-controllers) waits on the same one):
  a copy signed with it types through a virtual keyboard while Secure Event
  Input is on, and stops saying so. That path is built and has not run.
- **The lock screen cannot be read.** The viewer shows black and says the
  Mac is locked. Whether what you type reaches it has not been run:
  loginwindow holds Secure Event Input there too.

**Which tailnet SSH uses** is the service's choice. Your helper follows it
and never another: with the built-in Tailscale chosen, SSH waits for the
service's node, saying so in `helper.log`, even while the Tailscale app is
connected to a different tailnet.

**Remove it:** turn off **Keep Sharing at the Sign-In and Lock Screen**,
which shares from your sign-in again, or `sudo pace share off`, after
which you turn sharing back on yourself. The key and the Tailscale device
go back to you first, and the programs are removed last. If they cannot
go back, nothing is removed and the service starts again. The service's
logs stay in `/Library/Logs/Pace Remote/`.

**To try it,** on a Mac you can log out of, saying where it stops
(`/Library/Logs/Pace Remote/` has a log per job):

1. Turn it on from the app. Does `pace share` say it runs? (Ran.)
2. Open the Mac from another device, after switching on the permissions.
   (Ran: black with the reason, then the picture without a reconnect.)
3. Lock it. Does the viewer stay connected? Type the password blind.
4. Log out. Does the viewer show the login window, and can you type?
   (Ran: the picture yes, typing no.)
5. Restart with `sudo fdesetup authrestart`, and open it before login.
6. `sudo pace share off`. Is everything as it was? (Ran: yes, but for
   the logs.)

## How It Differs on a Mac

- **Capture and encoding:** ScreenCaptureKit and VideoToolbox (H.264, HEVC),
  scaled on the GPU to fit the viewer's screen. VideoToolbox is handed
  ScreenCaptureKit's own frames, with nothing copied, which has run on a
  Mac host; the second, smaller encode it scales itself, and reading the
  screen no more than twice as often as the stream sends a frame, have
  not ([verification](verification.md#the-mac)). VideoToolbox's
  low-latency rate control drops the frames after a keyframe until it has
  paid for it, a keyframe asked for included, so the host asks again with
  each frame until one comes, in the encoder's trial as in a session.
- **Viewing:** VideoToolbox decodes, in a session of the viewer's own as on
  the phones, and Metal draws straight from the GPU, with the shader the
  phones use too (`crates/pace-viewer/shaders/picture.metal`): bilinear at
  one stream pixel on one screen pixel, and through the sharp filter
  ([architecture](architecture.md#scaling-and-display-density)) at any other
  size, unless `--scaler linear`. The app's tabs draw such a picture
  through the same filter with wgpu, which is built and has not run on a
  Mac (`PACE_SCALER=linear` turns it off). Drawing from the GPU
  about halved the viewer's CPU, and the session of its own halved the
  decode ([performance](performance.md#findings)).
- **Input:** a PC keyboard's Ctrl stays Control, and its Windows key is
  Command. The Mac's own mouse and keyboard keep working during a session.
- **Clipboard:** text and images, with an image copied as TIFF sent as PNG.
- **Sound:** ScreenCaptureKit's system audio, under the screen's permission.
  A viewer's microphone the other way is an audio plug-in an administrator
  adds ([A Viewer's Microphone](#a-viewers-microphone)).
- **Tailscale:** the standalone app and `tailscaled` are read directly. The
  App Store build's path is written from Tailscale's sources and not run.
- **Keys:** a device's key is made in the Secure Enclave, a host's is sealed
  by it (the system service's is a file only root can read), and the root
  key is behind your passphrase, then sealed by the Secure Enclave. Touch ID
  stands before it only in a copy of Pace Remote signed with a Keychain
  group of its own, which takes a Developer ID the project does not have
  yet ([security](security.md#the-person-before-the-root-key-signs)).

### A Screen the Viewer's Size

A viewer that adds a screen from its Monitors menu gets a display the Mac makes
for the session (a `CGVirtualDisplay`): one more display of the desktop,
as large as the viewer's own, gone when the last device leaves. It joins
the desktop one of two ways, which the Monitors menu switches at any time:

- **Extra Screen Beside Monitors:** to the right of the Mac's displays,
  like plugging in one more. Nothing moves. This is what a person working
  at the Mac gets.
- **Extra Screen as Main:** the menu bar, the Dock and new windows come to
  it, and macOS moves every open window onto it, leaving the Mac's own
  display empty until it goes. When a device does not say, it is the main
  one only while nobody is using the Mac (no input there for five minutes,
  or locked) or its displays are blanked.

The displays and windows go back where they were when it goes, and macOS
puts them back itself if the host stops. **Use as a Second Screen** always
adds it beside the others, in a picture of its own while other devices
view the Mac's. A Mac with no display of its own lit (a MacBook
with its lid closed and no monitor) has no others: macOS drops the display
it was showing the desktop on as soon as another appears, so an added
screen is its main and only one. The host does not make one beside its
displays then; the device asks first, and makes it the main screen on a
yes ([Screens](using.md#screens)). `pace doctor` says when the Mac is in
that state. To put it somewhere else, drag it in System
Settings, Displays. It needs no driver and no
administrator. macOS has two scales, so
a viewer whose display is at 150% or more gets a Retina display (the
desktop at half the pixels, in points) and one below gets a display at one
pixel a point. When the viewer's screen turns or changes size, the display
takes the new size in place and keeps its windows; one larger than it was
made for is made anew. `pace doctor` says whether this macOS has such displays,
and `pace doctor screen --size 2420x1668 --scale 200` makes one for ten
seconds (`--then 1668x2420` then turns it, as a tablet turned upright
would). If the viewer's connection drops, rather than the viewer leaving, the made
screen waits 60 seconds for that device to come back, with its windows
where they were.

macOS tells a program of a display that appears only through an
application's events, so the host runs those on its main thread, as an
application with no Dock icon, menu bar or window; without them, a display
made after the first in the host's run came up with no size, and a turned
tablet or the next session got none. If a display cannot be made anyway,
the viewer is told why and gets no picture until it is, never the Mac's own
display.

macOS remembers the resolution each display was last in. If you change the
made display's resolution in System Settings, the next one of that size
comes up as you left it; the host then makes it once more as a display
macOS has not met, and says so if that is not the size asked either.

The Mac's system service does not make one for the login window: there a
viewer that asked for one gets no picture and the reason, and can choose
the Mac's own displays instead.

### The Privacy Screen

The **Blank studio's Monitors** switch sets the brightness table of each of the
Mac's own displays to black. The picture sent is read before that table,
so the viewer sees the screen and the Mac shows black; a display made for
the viewer is left alone. macOS puts the tables back by itself when the
host stops, however it stops, so a crash leaves no display dark. Night
Shift and True Tone write the same tables, and the host blanks again
within a second.

### One Screen While Connected

macOS turns no display off for a program, so **One Screen While Connected**
has every other display mirror the one you see, and **Sized to This
Device** switches that display to its mode nearest your screen's shape.
Both are made for the host alone, and macOS puts them back by itself when
the host stops, however it stops. A Mac whose display is asleep refuses
the mirroring, and the host says so.

To check it without touching your own displays, `pace-host one-screen-test`
makes two displays of its own (`--made 1920x1080 1280x800`), keeps the
first, mirrors the second onto it, holds, and puts it back, listing every
display before, during and after; `--sized 2048x1536` also takes the mode
nearest that shape, `--dry-run` only says what it would mirror, and `--die`
ends without putting anything back, to see macOS do it.

### Game Controllers

A Mac host's controllers wait on Apple. macOS adds a virtual controller
(`IOHIDUserDeviceCreateWithProperties`) only for a program signed with the
restricted `com.apple.developer.hid.virtual.device` entitlement. Apple
grants it to an app's ID in the Developer portal (Identifiers, the App ID,
Capability Requests, "HID Virtual Device"), and it arrives in a
provisioning profile. The kernel asks for it itself, of every program
(`IOHIDResourceDeviceUserClient::initWithTask` in Apple's published
IOHIDFamily source): running as root, or as the system service, changes
nothing. A driver extension is no way around it either, since HIDDriverKit
needs DriverKit's own entitlements from Apple and this one as well. Until
the grant, the host tells the viewer why, `pace doctor` says the same, and
the session carries on without controllers.

What is built for the day it arrives, and has never run:

- **Every controller is a virtual DualShock 4,** in the same USB reports the
  Linux host hands its kernel. It is the one controller macOS, SDL and
  Steam all know without a driver of their own, so games list it, and a
  game's rumble comes back from it whatever the device's controller is.
- **Presented as itself** (`gamepads-as-themselves`, on by default), a
  PlayStation controller also carries its motion and touchpad, and the
  color a game gives its light comes back.
- **A generic HID gamepad** is the fallback, should macOS refuse the
  DualShock 4 and still make devices. Nothing comes back from that one:
  macOS has no road for rumble to a controller it does not know.
- macOS names such a device's transport "Virtual" whatever it is told. SDL
  reads the controller regardless; whether Apple's Game Controller
  framework lists it is the first thing to find out
  ([verification](verification.md#the-mac)).
- **A viewer on the same Mac leaves them alone.** Each device carries the
  property `PaceRemoteVirtualController`, and the app and the viewer pass
  on no controller that has it, so a Mac that is a host and also opens a
  computer does not send the host's controllers round again. Another
  program's virtual controller is still taken as the person's.

The host's helper app inside the bundle (`com.paceremote.host`) is where
the entitlement and its profile go (`packaging/macos/host-entitlements.plist`).
A Mac as the viewer already passes its controllers on to a Linux or Windows
computer.

### A Viewer's Microphone

While a device has **Use My Microphone** on ([Sound](using.md#sound)),
programs on the Mac can record from a microphone called **Pace Remote
Microphone**. It is off until an administrator adds it:

```sh
sudo pace share microphone on       # `off` removes it, `status` says how it stands
```

- **Why `sudo`, and nothing from Apple.** macOS has no way for a program to
  add a microphone by itself. It has audio server plug-ins: bundles in
  `/Library/Audio/Plug-Ins/HAL`, which the Mac's sound server (`coreaudiod`)
  loads into a sandboxed helper, in user space. That folder is the
  administrator's, so the command needs `sudo` once. It needs no kernel
  extension, no driver extension and no entitlement: nothing from Apple, and
  nothing that depends on how Pace Remote itself is signed.
- **What the command does.** It writes Pace Remote's plug-in there, signs it
  on this Mac, and restarts the Mac's sound so macOS loads it: every
  program's sound stops for a moment, and a host sending the Mac's sound
  to a viewer picks it up again by itself. `pace doctor` has a Microphone
  line that says whether it is installed, loaded, and this account's to
  use.
- **When it appears.** Only while a device is using it, as on Linux. Pace
  Remote never makes it the Mac's input: choose it in the call or recorder,
  or in System Settings, Sound. A program that records from it asks for
  macOS's Microphone permission, as for any microphone. When the device
  turns its microphone off, the microphone goes, and a program recording
  from it stops hearing it: choose it again after the device turns it back
  on.
- **Who can speak into it.** Only the host of an account the command was run
  for: the account that ran `sudo`, and the system service. Each has a key
  of its own in a file only it can read, under
  `/Library/Application Support/Pace Remote/microphone`. The plug-in holds
  only the keys' hashes, and takes sound from no process that has not shown
  it a key, so no other account and no other app can put words in the
  microphone. A program that joins while a host plays, which macOS lets
  any program do, is mixed in as silence. Run the command from another
  account to add that account.
- **After an update** that changes the plug-in, `pace doctor` says the
  installed one is from another version: run the command again.

It has run on one Mac ([what has been run](#what-has-been-run)); what is
left is in [verification](verification.md#the-mac).

## Build

With Xcode's command line tools and Homebrew:

```sh
brew install rust sdl3 ffmpeg pkgconf cmake
cargo build --release -p pace-viewer -p pace-host -p pace-app -p pace-cli
```

Builds from source link Homebrew's FFmpeg. The app bundle carries an LGPL
build of its own, because Homebrew's is GPL and may not be bundled.

## Full Screen Here

When this Mac is the one you view from, [full screen](using.md#screens) is a
full-screen Space of its own, on the display the app's window is on, and the
window's green button does the same as the Session Bar's Full Screen: either
way in, either way out. Swiping between Spaces with three or four fingers
still works. On a display with a notch macOS keeps the picture below the
camera, with a black band beside it where the menu bar shows; on one without,
the menu bar slides down over the picture when the pointer reaches the top,
and the Session Bar opens under it. Reduced motion is **Reduce motion** in
Accessibility, Display.

## What Has Been Run

Once each, on one M1 Pro on macOS 27, with Linux computers over a tailnet
on home Wi-Fi or stand-in machines through a pipe. The Mac runs with its
lid closed, on the placeholder display macOS makes. What has not been run
is in [verification.md](verification.md#the-mac).

| Area | What ran |
|---|---|
| As a host | Capture, VideoToolbox (HEVC, H.264), the picture fitted to a viewer, keys and pointing, SSH and SFTP, running terminals through a restart and an update, the clipboard, sound, sessions on a still screen |
| As a viewer | Its own VideoToolbox decoder (HEVC 4:2:0 and 4:4:4, H.264) drawn from the GPU, a change of format mid-session, full screen, reconnecting, the clipboard, a file dragged from Finder, sound, the sharp scaler |
| The app | From its disk image on a private fleet: joining, managing the fleet, a recovery code, a screen in a tab and in its own window, a terminal, Files, Approve New Key, the offline states, updating from test releases and rolling back |
| Screens | A screen the viewer's size (3456x2234) beside the built-in one and as the main one, turned in place, kept for a viewer that comes back, the privacy screen, an added screen that cannot be made, One Screen While Connected on two displays made for the check (on, sized, put back on exit and after a kill), the conformance runner (22 steps) |
| Several devices, a second encode for slower devices, guests | Over loopback with windowless viewers; no input sent, nothing decoded |
| Recovery frames | VideoToolbox's encoders and decoder in tests, and NVENC's and OpenH264's decoded bit for bit |
| The ways in | The built-in Tailscale against a private control server; Local Network found by a simulator on the same Mac |
| Keys | The Secure Enclave, the fleet key behind a passphrase (`pace admin protect`, Protect the Fleet Key), a change named at its prompt |
| The system service, as root | Turned on and off from the app's switch with one password each, the new key approved in that step, its keys root's alone, `pace rekey`, the built-in Tailscale moved to it, macOS asking once for each permission and the picture coming without a reconnect, the real login window shown to a viewer, `sudo launchctl kickstart -k` at the login window, `sudo pace share off` |
| Pace Remote Microphone | Installed and removed, a tone from a windowless viewer recorded 60 to 80 ms later, a program with no key refused, through the service too |
| The connected sign | The menu bar item with a viewer and an SSH login, each ended from it |
| Touch and controllers | The touch rows forced on and worked by mouse; `pace doctor` and a session saying why no controller is made without Apple's entitlement |

Built and not run on a Mac: several screens at once, groups, several
displays, typing at the login window (macOS drops it), the app dragged to
Applications, a host's game controllers (they wait on Apple), and touch on
a touch display.

## Limits

- **Encoding the whole Retina screen is slow:** about 25 ms a frame at
  3456x2234, so a busy screen streams at about 35 fps. Fitted to a 1080p
  viewer it is about 9 ms and 46 to 52 fps.
- **Updates lose the permissions** until the app is signed.
- **Screen Recording is confirmed again about monthly**, at the Mac
  ([Permissions](#permissions)).
- **A host that starts at login cannot capture the lock or login screens.**
  The system service shows the login window, and cannot type at it: macOS
  drops posted keys there.

[verification.md](verification.md#macos) keeps the list of what to check.
