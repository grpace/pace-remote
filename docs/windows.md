# Windows

## For Humans

Pace Remote on Windows is the same app as everywhere else: install one
file, join your fleet (the devices that are yours), and this PC can open
your other computers or be opened by them. This page covers
what Windows itself adds.

Three things. Windows guards its network with a firewall, so the installer
adds rules that open Pace Remote to your private network, and to the local
network for guests you invite, and not to the internet. Windows also keeps
the sign-in screen apart from your desktop, like a lobby before the
office. The service, which the installer recommends and an administrator
approves, is what shows the sign-in screen, the lock screen and Windows'
permission prompts; without it they appear as a still picture. And the
installer is not signed yet, so Windows warns you of an unknown publisher,
and the page shows what you will see.

One limit: most of the Windows features so far ran in a Windows 11 virtual
machine with no graphics card. Hardware encoding on an NVIDIA GPU (NVENC and
Media Foundation, including through the SYSTEM console helper and the custom
NV12 shader), zero-copy GPU capture, GPU shader scaling, frame recovery, and
the viewer and app tabs decoding and drawing on the GPU (D3D11VA zero-copy,
Direct3D 11 and wgpu sharp scalers, and live Vulkan Video HEVC 4:4:4) have run
on a real Windows 11 PC with an RTX 3080; AMD and Intel GPUs have not run yet,
and the page says how to try them.

---

Pace Remote runs on Windows 11, the only version tried. Setting up a fleet
is the same everywhere ([Getting Started](getting-started.md)). For AMD and
Intel GPU encoders and viewers, [Encoding on the GPU](#encoding-on-the-gpu)
and [Drawing From the GPU](#drawing-from-the-gpu) say how to try them.

## Install

One file, `pace-remote-…-windows-x86_64-setup.exe`, from the
[latest release](https://github.com/grpace/pace-remote/releases/latest), or
built from a checkout with `scripts/package.sh windows`
([packaging](../packaging/README.md)).

| What it installs | Where |
|---|---|
| The programs, SDL3 and an LGPL build of FFmpeg | `C:\Program Files\Pace Remote` |
| A Start menu entry | For every account |
| Cisco's OpenH264 (a component you can untick) | Downloaded from Cisco during the install |
| Firewall rules, for tailnet addresses, and for guests and an admin device's list of devices the local network too (a component you can untick). Local Network and Open to the Internet add their own when turned on | Windows Firewall |

**The programs are not signed yet**, so a downloaded copy meets two
warnings:

1. **SmartScreen:** "Windows protected your PC." Choose **More info**, then
   **Run anyway**.

   ![SmartScreen: Windows protected your PC, with only Don't run](images/windows/install-smartscreen.png)

   ![After More info: the app's name, Unknown publisher, and Run anyway](images/windows/install-smartscreen-more-info.png)

2. **The approval prompt**, the yellow one for an unknown publisher.

   ![The approval prompt for an unknown publisher](images/windows/install-approval.png)

Microsoft Defender raised nothing in the test computer. Another device's
Defender, or a company's policy, may judge an unsigned installer
differently.

The installer asks how the computer is shared once it is in your fleet:

- **Start With Windows as a Service** (recommended) is
  [the service](#the-service). Windows asks for an administrator's approval
  when sharing starts. If nobody approves, it shares at sign-in instead.
- **Start When I Sign In** is [the sign-in task](#start-at-sign-in), which
  needs no administrator.

For a silent install: `setup.exe /S`, with `/SHARING=task`, `/NOCODEC` and
`/NOFIREWALL` for the choices. Installing again over an older copy keeps
the computer's key and its place in your fleet. To remove it, see
[uninstall](uninstall.md#windows).

**Updates.** `pace update` from an administrator's prompt, or **Update
Now** in the app's Settings, which asks for approval because only an
administrator can write to the program's folder. A copy elsewhere updates
itself and asks once to bring the service's copy along
([Updates](updates.md#the-system-service)).

## Set Up the Host

1. **Join:** Join a Fleet in the app, or `pace join --share` from your
   desktop (not as administrator), then `pace add` on an admin device.
2. **OpenH264**, if you unticked it: `pace share openh264 install` from an
   administrator's prompt, or **Get OpenH264 From Cisco** in the app. The
   host loads only a file whose SHA-256 is the one Cisco published.
3. **Firewall**, if the installer did not add the rules:
   `pace share firewall --add` as administrator.
4. **Check:** `pace doctor`.
5. **Start it** [as a service](#the-service) or
   [at sign-in](#start-at-sign-in).

### The Firewall

The installer's rules stay until it is uninstalled: `pace share off` leaves
them, so the computer can be shared at sign-in again. Its rules also name
`pace-viewer.exe` in a rule that lets nothing new in to it, so a first session
raises no firewall prompt; what the viewer asked for still comes back.

`pace share firewall --add` writes one inbound rule: UDP, `pace-host.exe`,
port 47600, from `100.64.0.0/10` and `fd7a:115c:a1e0::/48` only. With
`--ssh` it writes a second for TCP 47601. A third lets a
[guest](using.md#guests) you invited reach the guest port (UDP 47603) from
the tailnet or from this PC's own local network; that port answers only
while an invite lives. With `--guests-elsewhere` it adds one more, for a guest
elsewhere on the internet: the same port from any address, which the host
hears only while your router holds it open for an invite. Three more, one
each for `pace-host.exe`, `pace-remote.exe` and `pace.exe`, let a device of
your fleet ask an admin device for the fleet's list of devices (UDP 47604,
from the tailnet or this PC's own local network). It also removes
rules Windows' own first-run prompt may have left, and `--remove` takes them
all away. Tailscale's
own rules already admit the tailnet on Domain and Private networks; this is
needed where the tailnet's network is Public.

The other two ways in have rules of their own, for the screen and for SSH:

| Way | Rules admit | Written by | Removed by |
|---|---|---|---|
| Local Network | This PC's own subnets (`LocalSubnet`), in every network profile, because Windows often calls a home network Public | The switch in the app, with an administrator's approval, or `pace share firewall --add --local-network` | The switch, or `pace share firewall --remove --local-network` |
| Open to the Internet | Any address | The switch, or `pace share firewall --add --open-to-internet` | The switch, or `pace share firewall --remove --open-to-internet` |

`pace doctor` checks the rule for each way that is on, and flags one left
behind after its switch went off. A rule you made by hand that does the same
job is accepted and left alone.

### What Is Different From Linux

- **SSH:** an interactive login opens `cmd.exe` in a pseudo console, in your
  profile folder. SFTP and `scp` name files as `/C:/Users/you/...`. Windows'
  own OpenSSH server is neither needed nor touched.
- **From Windows:** plain `ssh`, `scp` and `sftp` reach your computers by
  name as soon as the PC joins, using Windows' own OpenSSH client. Git for
  Windows brings an `ssh` that cannot reach the fleet's key, so Pace Remote
  adds one `[include]` to `~/.gitconfig` that gives the fleet's computers
  Windows' `ssh`. Leaving the fleet takes both lines out.
- **Clipboard:** text, and images as PNG and as a bitmap.
- **Sound:** captured from the default playback device with WASAPI, or
  for a trial from another playback device: `--audio-source` takes its
  name as Sound settings shows it, or a part of it only one device has.
- **Game controllers** need the
  [ViGEmBus](https://github.com/nefarius/ViGEmBus) driver, which Steam and
  many controller tools install too. Pace Remote does not install it.
  ViGEmBus is no longer developed, so a signed driver of our own is planned.
  With `pace share set gamepads-as-themselves on`, a PlayStation controller
  is a DualShock 4 with its motion and touchpad, and a game's rumble and
  light color come back to it. Motion and touch need ViGEmBus 1.17 or later.
  The host marks each controller it plugs in, so the app and the viewer on
  the same PC leave it alone rather than passing it back to a host as one
  of yours; another program's ViGEmBus controller (a remapper's) is still
  yours.
- **Keys** are kept by Windows: a device's in the TPM (or Windows' key store
  without one), a host's sealed by data protection, and the fleet key behind
  your passphrase and then data protection. Windows Hello is not used for it:
  a Hello key opens for any program of your account that names it
  ([security](security.md#the-person-before-the-root-key-signs)). Files are under
  `%LOCALAPPDATA%\pace-remote`, so a roaming profile never copies a key.

## Encoding on the GPU

| GPU | Encoder | Codecs |
|---|---|---|
| NVIDIA (driver 531.61 or newer) | NVENC | H.264, HEVC, HEVC 4:4:4; AV1 on RTX 40 and newer |
| AMD | AMF | H.264, HEVC; AV1 on RDNA 3 and newer |
| Intel | Quick Sync, through Media Foundation | H.264, HEVC; HEVC 4:4:4 from Ice Lake on, where the transform takes it; AV1 on Arc and newer |
| Any other | The GPU's Media Foundation encoder | H.264, HEVC, AV1 where it has one |
| None that works | Cisco's OpenH264, on the CPU | H.264 |

The host tries the encoder of the GPU showing the screen first, and puts
each through a trial with real frames before using it, so a failure falls
back rather than breaks. If an encoder stops in mid-session, the viewer
reconnects by itself to the next one.

**Run on NVIDIA (GeForce RTX 3080) for both NVENC and Media Foundation;
not yet run on AMD (AMF) or Intel (Quick Sync).** If you have a Windows PC
with an AMD or Intel GPU (or an RTX 40+ for AV1), run these from a command
prompt in your session (not as administrator) with a video or game playing,
and paste both outputs into an issue, whatever they say:

```powershell
pace doctor
pace doctor bench
```

Good looks like `ok` for H.264, `picture stays on the GPU`, a few
milliseconds a frame, and a picture that looks right. Tell us about any
`passed over` with its reason, `FAILED while encoding`, or a garbled or
green picture, which the host cannot see for itself.

To name an encoder: `pace share set encoder nvenc` (or `amf`, `qsv`, `mf`,
`software`, and `auto` to let it choose).

The service encodes in a helper in the console session, beside the
capture. To time that path too, from a prompt running as the system
account (`psexec -s`, or a scheduled task as SYSTEM):

```powershell
pace-host bench --through-helper --encoder nvenc
```

A frame with nothing new on the screen (one that only sharpens a still
picture) is encoded again from what the GPU already converted: nothing is
drawn or read back for it.

### Drawing From the GPU

The viewer decodes with D3D11VA and draws each picture on the GPU, falling
back to copying through memory if anything fails. **D3D11VA zero-copy GPU
presentation and Vulkan Video decoding have run on an NVIDIA RTX 3080; AMD and
Intel GPUs have not run yet.** To test it on another GPU, with something moving
on the other computer:

```powershell
pace open <name> --duration 30 --stats-json gpu.json 2> gpu.log
pace open <name> --duration 30 --stats-json copy.json --present copy 2> copy.log
```

A good result: `gpu.log` ends with `pictures are drawn straight from the GPU
that decodes them`, the Session Bar's Statistics says **Drawn: From the
GPU**, `frames_from_gpu` is nearly all of `frames_presented`, and
`decode_ms` and `present_ms` are lower than in `copy.json`. Open an issue
with the four files, your GPU and its driver version.

A picture shown at another size than the stream's is drawn through the
sharp scaler ([architecture.md](architecture.md#scaling-and-display-density),
"The picture at another size"): SDL's Direct3D 11 renderer draws it into
a texture of its own size, and a shader of the viewer's, compiled by
Windows' own `d3dcompiler_47.dll`, draws that over the window
(`shim/scale_d3d11.c`). On WARP, Windows' software rasterizer for a
computer with no GPU driver, it keeps bilinear filtering, as Linux does on
llvmpipe. **Run on an NVIDIA RTX 3080** in both the standalone viewer and the
app's wgpu tabs (AMD and Intel GPUs not run yet): to test it, open a computer
whose screen is larger than the window, and compare a picture of small text
with one from `pace open <name> --scaler linear`. The log says `a picture
shown at another size is drawn with the sharp scaler (direct3d11)`, or why
not. The app's tabs draw such a picture through the same filter with wgpu
(`PACE_SCALER=linear` turns it off).

## The Service

For a computer nobody sits at. After a restart it is on your tailnet before
anyone signs in, and a viewer shows its sign-in screen.

![The Windows sign-in screen in the viewer, with a notice that nobody is signed in](images/windows/sign-in-screen.png)

**Install it** with an administrator's approval: **Also at the Sign-In
Screen** on This Computer, or `pace share on` from an administrator's
prompt. It does this:

- Runs the programs from `C:\Program Files\Pace Remote`.
- Moves the computer's settings and fleet to `C:\ProgramData\Pace Remote`,
  and its key to a folder inside that only the system and administrators
  can read.
- Makes the computer a new key, which takes over once an admin device signs
  it in. The app that turned the service on does that in the same step;
  otherwise **Approve New Key** on the Fleet page, or `pace rekey`. Until then
  a copy of the old key still works ([why](security.md#where-keys-live)).
- Pins the fleet: the service follows a newer list only if that fleet's
  fleet key signed it.
- Sets the policy that lets a service send Ctrl+Alt+Del.
- Adds the firewall rules.
- Installs the service `PaceRemoteHost`, as the system account.

Its log is `C:\ProgramData\Pace Remote\service\host.log`.

There is no `pace doctor console` on Windows, as Linux has: the service
reads the sign-in and lock screens with the same capture it uses for the
desktop (its capture helper, as the system account, on whichever desktop
has the input), and only the service can open that desktop. To check it,
lock the computer and open it from another device. Linux has a check of
its own because there the service reads the graphics card's memory, a path
no session on the desktop uses.

**What you get.** The sign-in screen, the lock screen, UAC prompts and the
desktop in one session, and Ctrl+Alt+Del (Ctrl+Alt+End in the viewer).

![A User Account Control prompt in the viewer, with a notice that the computer is asking for permission](images/windows/permission-prompt.png)

**What waits for a sign-in.** Nothing you ask for ever runs as the system
account. Shells, SFTP and kept shells run as the account the service was
installed for, while it is signed in, at the screen or disconnected behind
another account. The clipboard, sound and dropped files belong to whoever is
at the screen. While the account is signed in nowhere, they are refused with
the reason. Sign in through the viewer and they work at once.

**Joining a fleet with the service on.** `pace join --share` or **Join a
Fleet** asks for an administrator's approval, then pairs as usual. The
service takes the new fleet within a few seconds.

**Remove it:** turn off **Keep Sharing at the Sign-In and Lock Screen**, or `pace share off`
from an administrator's prompt. It puts everything back and moves the key to
your folder (`--delete-data` deletes it instead).

**Things to know:**

- **Tailscale needs no app.** The built-in one moves to the service when you
  turn it on, keeping its name and address, and runs with nobody signed in.
  With the Tailscale app instead, turn on Run Unattended (its tray menu,
  Preferences), or the computer is off your tailnet until someone signs in.
- **BitLocker with a PIN** stops before Windows starts. BitLocker unlocked
  by the TPM alone starts by itself.
- Automatic sign-in is not needed, and gives your desktop to anyone at the
  device.

## Start at Sign-In

The lesser mode, for an account without administrator rights. **Share This
Computer**, or `pace share on` from your desktop, registers a scheduled
task named `pace-host`. It starts at your sign-in, in your session, and a
small supervisor restarts the host if it stops. Nothing is shared before
that sign-in, and the lock screen and UAC prompts show as a still picture
that takes no input. Its log is `%LOCALAPPDATA%\pace-remote\host\host.log`.

Kept shells outlive the host in both modes: a process of their own holds
them, reachable only by your account, until you sign out or restart.

## Build

Cross-compiled from Linux with `cargo-xwin`. `scripts/fetch-windows-deps.sh`
downloads SDL3 and builds an LGPL FFmpeg with clang-cl and `nasm`:

```sh
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin --locked
scripts/fetch-windows-deps.sh
cargo xwin build --release --target x86_64-pc-windows-msvc \
  -p pace-host -p pace-viewer -p pace-app -p pace-cli
```

`scripts/package.sh windows` also builds the optional display driver
(`scripts/build-windows-driver.sh`, see
[its README](../packaging/windows/driver/README.md)), gathers the DLLs and
writes the installer. To try the driver from a build of your own, copy
`pace-display.dll` and `pace-display.inf` from `target/windows-driver/` beside
`pace-host.exe`.
For testing inside a virtual machine, `pace-host` has `capture-test`,
`input-test` and `cursor-test` commands, run in the signed-in session: a
program in session 0 sees no desktop.

## A Screen the Viewer's Size

Windows makes a display only through a display driver (an *indirect
display driver*). Pace Remote has its own, which you add only if you want
it. Without any driver, a viewer that adds a screen from its Monitors menu is told
why not and how to add it, and can still show and control the PC's own
monitors.

### Add Screens on This Computer

In the app, open **This Computer** and choose **Add Screens on This Computer**. Or
in a command prompt opened with **Run as Administrator**:

```sh
pace share screens --install    # says what it does, then asks
pace share screens              # how it stands
pace share screens --remove     # takes it all away
```

A viewer that adds a screen from its Monitors menu then gets a monitor of exactly its
size. The monitor exists only while the viewer uses it, and goes if the host
crashes. Uninstalling Pace Remote removes the driver too.

**The driver is not signed by Microsoft.** Windows installs a driver package
only when a certificate it trusts has signed it, so the install does this on
your PC:

1. Makes a certificate for signing code and nothing else, valid for one day,
   with a private key that exists only in memory and is never saved.
2. Trusts that certificate, signs the driver with it, and has Windows install
   the driver.
3. Takes the certificate back out of Windows' trusted list. The key ends with
   the program, so nothing else can ever be signed with it.

What you will see: Windows asks for an administrator's approval once, and
Device Manager lists **Pace Remote Display** under Display adapters as a driver
that is not digitally signed. Secure Boot stays on, and Windows does not need
test mode. [Security](security.md#the-display-driver-on-windows) says what this
trusts and what it does not.

On a PC with **Smart App Control** on, Windows may refuse to run the driver.
The install then says so and takes it off again. `pace doctor` reports how the
driver stands.

### With Another Virtual Display Driver

Without Pace Remote's driver, if another virtual display driver is installed
and its monitor is part of the desktop (a PC with no monitor usually runs
one), the host puts that monitor in a mode of the viewer's size for the
session, and keeps it for 60 seconds if the viewer's connection drops, when
the driver lists such a mode. Add the sizes of your devices in that driver's
own settings. The change is the kind Windows undoes by itself when the
program that made it ends, so a host that crashes leaves the monitor as it
was. `pace doctor` names the driver it found, and
`pace doctor screen --size 2420x1668` tries it for ten seconds.

### How It Joins the Desktop

The added monitor joins the desktop one of two ways, which the Monitors menu
switches at any time. **Extra Screen Beside Monitors** puts it right of the
others (another driver's monitor stays where you placed it), and nothing
moves. **Extra Screen as Main** makes it the primary display, so the taskbar
and new windows go to it. When a device does not say, it is the main one only
while nobody is using the PC (no input there for five minutes, or at the lock
or sign-in screen) or its monitors are blanked. The layout is applied and not
saved, it goes back when the screen does, and a small watcher puts it back if
the host dies first. **Use as a Second Screen** always leaves it beside the
monitors, in a picture of its own while other devices view the PC's; move
it in Settings, System, Display. It needs the display driver: without it
the device is told so, and no monitor of the PC is resized for it.

### Scale

Windows gives a program no way to set one monitor's scale, so a viewer
whose display doubles everything gets a screen of half its pixels, shown
larger.

## The Privacy Screen

The **Blank studio's Monitors** switch covers each of the PC's own monitors with a
black window that Windows leaves out of every capture (Windows 10 version
2004 and later). The viewer sees the desktop; the monitor shows black, and
the pointer passes through. The windows belong to the host and go with it,
however it ends.

What it does not cover: the sign-in screen and permission prompts, which
Windows draws on a desktop of their own, and the pointer, which Windows
draws above every window. Not yet run on Windows.

## Full Screen Here

When this Windows computer is the one you view from,
[full screen](using.md#screens) is a borderless window that covers one
monitor: no display mode changes, so switching is instant and the picture
stays sharp. The taskbar stays away while the window has the focus, and the
keyboard hook sends Alt+Tab and the Windows keys to the computer. It opens
on the monitor the app's window is on, and **Move Window to Next Monitor**
moves it. Reduced motion is **Animation effects** in Settings,
Accessibility, Visual effects.

## What Has Been Run

Once each. What has not been run is in
[verification.md](verification.md#windows).

### On a Windows 11 PC With an NVIDIA GPU

A Ryzen 7 5800X with an RTX 3080 and three monitors (1920x1080,
2560x1440 at 144 Hz, 1920x1080), without the service or the display driver
installed.

| Area | What ran |
|---|---|
| `pace doctor` and `pace doctor bench` | Desktop Duplication at 2560x1440 with the picture kept on the GPU, NVENC (H.264, HEVC, HEVC 4:4:4) and Media Foundation (H.264, HEVC) |
| The host in a session, to a Linux viewer over a tailnet | Each encoder at 2560x1440, a change from 4:2:0 to 4:4:4 mid-session, the picture scaled on the GPU, three monitors as one picture, recovery frames behind `pace-relay` with no keyframe asked for, `--audio-source`, a color chart through Media Foundation within 1 of 255 |
| The service's capture helper | `pace-host bench --through-helper` as the system account, the picture kept on the GPU |
| The viewer, from a Linux host | H.264 and HEVC drawn straight from the GPU through D3D11VA, with and without `--vsync`, beside `--present copy`; HEVC 4:4:4 through Vulkan Video; the sharp scaler and an odd-sized window |
| The app | A screen in a tab through wgpu, with the sharp scaler |

Measured there at 2560x1440, median and 99th percentile: NVENC encodes
HEVC 4:2:0 in 5.3 and 12.1 ms, H.264 in 5.2 and 11.9 ms and HEVC 4:4:4 in
9.7 and 14.8 ms, and grabs a frame in 0.13 ms. The viewer drawing a
1080p60 stream from the GPU shows a picture 11.6 ms after capture at the
median, against 18.4 ms copying it, for a fifth of the processor time.

### In a Windows 11 Virtual Machine

Windows 11 Pro under QEMU/KVM with no GPU and two processors, against
Linux computers over a tailnet or a port forward.

| Area | What ran |
|---|---|
| The installer | Downloaded, through SmartScreen and the approval prompt, the app opened, sharing as the service and as the sign-in task, updated with the service installed and rolled back, uninstalled |
| The fleet | Start a New Fleet with the passphrase and the recovery code, `pace create`, `join` and `add`, Approve New Key, Rename, keys in an emulated TPM, SSH and SFTP, running terminals, `pace ssh --setup` with `scp` and Git |
| The service | A restart with nobody signed in, signing in through the viewer, lock and unlock, UAC prompts, Ctrl+Alt+Del, its keys out of the owner's reach, `pace rekey`, the owner's junctions refused |
| A session | Capture, input, OpenH264, a change of resolution, two monitors, the clipboard, dropped files, sound, controllers through ViGEmBus (an Xbox controller and a DualShock 4 with motion, touchpad, rumble and light) |
| Guests | At the service's UAC prompt and lock screen: no picture, and no keys taken |
| Which screens a guest sees | In the virtual machine with two displays, the host in the user's session: a guest of the main monitor sees it alone, and moves to the other at once when the owner chooses it |
| The display driver | An added screen through the service, and one that cannot be made, with the conformance runner |
| Drags and large copies | A real OLE drag source and drop target, by hand and through the service |
| Touch | Synthetic touches: the touch controller and Edit Layout in the app's tab and the viewer |
| The built-in Tailscale | Signing in against a private control server, moving to the service, the sign-in screen through it after a restart |
| The connected sign | `pace-host sign --example`: the icon, its menu and Disconnect |

Built and linted, and not run on Windows: Local Network and Open to the
Internet, several devices on one computer, the second encode for slower
devices, a guest from elsewhere, side by side, Pop Out, groups, and AMD
and Intel GPUs.

## Limits

- As the sign-in task, capture pauses and input is refused at the lock
  screen and UAC prompts. The service follows them.
- Not yet run under the service: fast user switching, a Remote Desktop
  connection taking the console, a domain account, Windows Hello, BitLocker,
  and sound.
- All monitors as one picture are composed on the CPU.
- Typed text is paced at about 33 characters a second, because Windows
  programs misread faster input, so a long paste is slow.
- Animated cursors are sent as their first frame.
- AV1 encoding is built and has not run on a GPU; HDR and 10-bit are not
  built.

[verification.md](verification.md#windows) keeps the list of what to check.
