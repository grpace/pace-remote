# Platform Status

How far each feature of Pace Remote has been taken on each platform, as of
version 0.1.9. The [README](../README.md#what-works-today) has the short
version; this page has every feature.

## For Humans

Pace Remote is one product on Linux, Windows, macOS, iPhone, iPad and
Android, and every feature is built for each of them. Not every one has
been run everywhere yet. Each cell below says how far a feature has got:

- **Hardware**: run on real hardware, in the conditions it is for.
- **Lab**: run with something standing in: a virtual machine, a throwaway
  display, a simulated network, the iPhone simulator, the Android emulator.
- **Built**: compiled for that platform, not yet run there.
- **Written**: in the source, not yet compiled for that platform.
- **Planned**: designed, not written.
- **n/a**: the platform has no such thing.

[Verification](verification.md) is the list of what still needs running,
grouped by the hardware it needs. If you have that hardware, a run is one
of the most useful things you can send in ([Contributing](../CONTRIBUTING.md)).

## Summary

| A computer being opened | Linux | Windows | macOS |
|---|---|---|---|
| Screen, mouse, keyboard, sound and clipboard | Lab | Lab | Hardware |
| Hardware video encoding | Hardware (NVIDIA), Built (AMD, Intel) | Hardware (NVIDIA), Built (AMD, Intel) | Hardware |
| SSH, SFTP and running terminals | Lab | Lab | Hardware |
| Added screens and the privacy screen | Lab | Lab, with an optional driver; the privacy screen Built | Hardware |
| One Screen While Connected (the other monitors off while you're in) | Lab | Lab | Hardware, on displays made for the check: the other displays mirror the one kept |
| Woken when a device opens it, its screen saver ended, and kept awake while one looks | Lab (X11, KDE Plasma, labwc, the system service). A GNOME host that isn't the system service is kept awake, and woken only where it may open `/dev/uinput`: GNOME gives a program no other way that leaves its lock alone | Lab | Built; kept awake: Hardware |
| Sign-in and lock screens | Lab | Lab | Hardware: seen, not typed at, until Apple grants its virtual keyboard entitlement ([macOS](macos.md#the-system-service)) |
| Game controllers | Lab | Lab | Built, waits on an Apple entitlement |

| A device opening one | Linux | Windows | macOS | iPhone, iPad | Android |
|---|---|---|---|---|---|
| The app: your fleet, Add and Remove | Lab | Lab | Hardware | Lab | Lab |
| Viewing a screen | Lab | Lab | Hardware | Lab | Lab |
| Video decoded on the GPU | Hardware | Hardware (NVIDIA), Built (AMD, Intel) | Hardware | Lab | Built |
| Terminal, running terminals and files | Lab | Lab | Hardware | Lab | Lab |
| Game controllers | Lab | Built | Built | Lab | Lab |

Android, iPhone and iPad open computers and are never opened.

## Every Feature on Every Platform

A cell grades the feature's main path, with the same grades as above.

### A Computer Being Opened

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
| A screen the viewer's size | Lab (X11, GNOME and KDE Plasma with no dialog, Sway, Hyprland) | Lab, with Pace Remote's own driver, which you add if you want it ([not signed by Microsoft](windows.md#add-screens-on-this-computer)), or another driver's monitor | Hardware |
| Privacy screen | Lab (X11, GNOME, KDE Plasma, Sway, Hyprland) | Built | Hardware |
| Sign-in and lock screens | Lab | Lab | Hardware: seen, not typed at, until Apple grants its virtual keyboard entitlement |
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
| A viewer's microphone, as a microphone here | Lab; the system service too, through its owner's helper: Built, the helper's part Lab | Not possible yet: needs a signed audio driver | Lab: an audio plug-in an administrator adds with `sudo pace share microphone on`, which needs nothing from Apple; installed on a Mac and recorded from, the system service too ([macOS](macos.md#a-viewers-microphone)) |
| Game controllers | Lab; a host that isn't the system service needs `sudo pace share controllers on` once | Lab, rumble built and not run | Built, and refused by macOS until Apple grants the project its virtual HID entitlement, the system service included: the host and `pace doctor` say so (Lab). Then each controller is a virtual DualShock 4, with rumble ([macOS](macos.md#game-controllers)) |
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
| Updating on its own, in a window | Lab | Built | Built: the released app is signed with a Developer ID, so a new version replaces it and keeps its Screen Recording and Accessibility permissions. A build from source, signed ad hoc, loses them and asks again |

### A Device Opening One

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
| No video sent while the app is out of sight, and a picture at once on coming back | n/a | n/a | n/a | Lab (iPhone simulator) | Lab |
| The Wi-Fi radio kept awake in a session | n/a | n/a | n/a | No: iOS has no such setting for an app | Built: the lock is held in the emulator, a real radio not tried |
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
| Fleet changes ask for you first, and say which change | Lab | Lab | Lab: a passphrase, and the question naming its change. Touch ID is Built: the released app carries a Keychain group of its own, not yet run | Lab; the prompt naming its change is Built | Lab; the prompt naming its change is Built |
| Signing in to the built-in Tailscale | Lab | Lab | Lab | Built | Lab |
| Finding computers on the local network | Lab | Built | Built | Lab | Built |
| Phone and tablet layouts | n/a | n/a | n/a | Lab | Lab |
| External display | n/a | n/a | n/a | Lab | Lab |

### Installing

| | Linux | Windows | macOS | iPhone, iPad | Android |
|---|---|---|---|---|---|
| One file to install and remove | Lab | Lab | Built | n/a: the App Store installs it | Built |
| The same files for another processor: ARM (aarch64) on Linux, Intel on a Mac | Lab: the ARM `.deb`, `.rpm` and AppImage, installed, run and removed under emulation | Planned: ARM | Built: Intel, not yet run on Intel hardware | n/a | ARM64 and x86-64 in one APK |
| A signature the system trusts | Not needed; the apt and dnf repositories are signed | Planned | A Developer ID, notarized by Apple | Apple's, through the App Store | The project's own key |
| Where to install | [Linux downloads](../README.md#install), apt and dnf | [Windows installer](../README.md#install) | [Disk images and Homebrew](macos.md#install) | [App Store](apple.md) and TestFlight for betas | [APK](android.md#install). Google Play is Planned |

[Architecture](architecture.md#12-built-and-planned) has the full list of
what is built and planned.

## What Has Been Run

What each platform has actually been run on, beyond the grades above.

### Linux

Once each, on an Intel i5-12600K with an NVIDIA RTX 3070: the programs as
stand-in machines on throwaway Xvnc displays, private headless
compositors, and stock desktops in virtual machines with no GPU. The
numbers are in [performance.md](performance.md); what has not been run is
in [verification.md](verification.md).

| Area | Run on |
|---|---|
| The stream: NVENC (H.264, HEVC, 4:4:4) and OpenH264, Vulkan Video and NVDEC, loss recovery and recovery frames, codec choice and a forced codec, a second encode for slower devices, several devices at once | Stand-in machines behind `pace-relay`, and to a MacBook over real Wi-Fi |
| The picture kept on the GPU (DMA-BUFs into NVENC), and its fall back to shared memory | A private headless KWin 6.8 |
| The system service's picture changing size under a session, the new encoder opened beside the one in use | `PACE_TEST_CONSOLE` with `scripts/measure.sh` over a link that slows and recovers (NVENC on the RTX 3070, a stand-in screen, not a real monitor's framebuffer) |
| The system service's console drawn on the GPU into NVENC: one monitor scaled, 4K unscaled, turned a quarter each way, 8-bit, 10-bit and half-float framebuffers, the picture compared with the processor's reading, beside Unigine Heaven | `pace-host bench --console-test` (the service's capture against a stand-in screen on the RTX 3070, not a real monitor's framebuffer) |
| X11: a screen the viewer's size, the privacy screen and its watcher after a killed host, an added screen that cannot be made, a made screen kept across a dropped connection | Xvnc, and an Xorg with the dummy driver |
| `wlr-screencopy` on a thread of its own: 60 new pictures a second at 60 where it read 30, monitors added, removed and resized during a session, a screen made for the viewer with the privacy screen, a monitor put to sleep and woken, the damage audit; a change from HEVC 4:2:0 to 4:4:4 with no pause there and on KWin's DMA-BUFs | Hyprland 0.57 in a private headless session (`scripts/versus.sh --host-display hypr`), KWin 6.8 |
| Wayland with no dialog, and the portal as the fallback: the picture, input, the clipboard, added screens, All Monitors, display scales, the privacy screen, a killed host | GNOME 51 in a virtual machine, KWin 6.8, Sway 1.12 and Hyprland 0.57 in private headless sessions |
| How a session that can't start, is refused or ends is shown: "Couldn't reach studio" with Wake, Waking, and the picture once the stand-in host answered the packet; the reconnecting banner's Wake; another device's Disconnect Others; a protocol version the host refused ("studio needs an update"), in the app's tab, the viewer's dialog and `pace open`; `pace open` waiting while `pace wake` ran | Stand-in machines with `test-seams` hosts |
| The system service: a restart, signing in through the viewer, lock and unlock, two monitors (one turned, clicks landing to the pixel at KDE's lock screen), its key sealed by an emulated TPM, the built-in Tailscale as the service's | GNOME on Fedora 45 and Ubuntu 26.04, and KDE Plasma on Fedora, in virtual machines |
| The system service's All Monitors on a desk of three monitors (a 4K monitor at 150% between two KWin turns to portrait, the 4K the main one): the picture placed, turned and sent at 21% and 46%; each monitor's corners and middle pointed at from the desktop viewer, tapped from the iPhone simulator and the Android emulator, and checked against KWin's own pointer (within one device pixel); switching between one monitor and all of them from each; the sign-in screen's three monitors as one picture | KDE Plasma on Fedora in a virtual machine with three displays |
| Use as a Second Screen through the system service, with the same three-monitor layout: touches at 100% and 200% landing where aimed on the made screen (checked against KWin's own pointer), a window there dragged and its button pressed from the Android emulator, KWin's remembered layout moving a monitor and the helper putting it back, the first picture at the phone's full size, and the monitors as they were after Disconnect | KDE Plasma on Fedora in a virtual machine with three displays; the Android emulator and the `probe` example |
| The made screen on NVIDIA, through the owner's helper as the service drives it: its picture (black before, when the helper asked for DMA-BUFs nobody read) and where the pointer is and its shape (the made screen's middle and a corner to the pixel, not shown on each of the three monitors, 64 pixels square at 200%); the same made screen from the host itself to the `probe` example and the desktop viewer | A private headless KWin 6.8 compositing with OpenGL ES on the RTX 3070, shaped like that three-monitor desk; the helper's capture job driven over its pipe as the service drives it |
| `pace type` through the system service's keyboard, paced: a web form's fields (`pace click`, `pace key ctrl+a`, `pace type` each) and a 95-character line with capitals, doubled letters and shifted digits, exact in a Firefox form every time with four busy loops loading the machine (before, 3 of 7 garbled, with `SYN_DROPPED` from the kernel and Firefox's add-ons opened by a stuck Shift); a typing command killed midway left no key down. The same line through X11 into a Tk editor, exact unpaced | KDE Plasma on Fedora in a virtual machine (`libinput debug-events` as the second reader); stand-in machines on Xvnc |
| A server with no desktop (`pace share headless --install`) | Fedora 45 with its desktop removed |
| The packages: a first run from the launcher, a fleet both ways, the service, a reinstall over a running host, removal | The `.rpm` on Fedora 45, the `.deb` and the AppImage on Ubuntu 26.04, in virtual machines; the AppImage also in containers of Ubuntu 22.04, Debian 13, Arch and openSUSE Tumbleweed |
| The ways in: the built-in Tailscale, Local Network with no Tailscale, Open to the Internet refusing another fleet's key | Stand-in machines and a private control server (headscale) |
| The built-in Tailscale against Tailscale's own service: signing in on its real page from the app, the screen, a terminal and files over a direct path and a relayed one, a restart without signing in again, Sign Out | Two stand-in machines on one computer, on a real tailnet |
| Guests: an invite from the app and from `pace guest`, Let In, a controller, Keyboard and Mouse, Remove; a guest from elsewhere through UPnP, PCP and NAT-PMP | Stand-in machines; a real miniupnpd in private network namespaces |
| Which screens a guest sees: invites for the main monitor, one monitor and all of them from the app, `pace guest` and an Android tablet; This Screen Isn't Available while another monitor or every monitor is shown, and while its monitor is unplugged; a monitor plugged in that is never its; the screens changed while it watches; the picture going to its monitor once the owner left | Stand-in machines, studio with three monitors on Xvnc (X11) |
| An invite's connection that drops and comes back: the app frozen past QUIC's 30 s idle timeout while a guest knocked, then the knock shown with a working Let In; the host frozen, then "Couldn't reach studio" with Try Again and every answer waiting, and the invite back by itself. A knock heard by a second running app (tablet) at its check and its notice gone within a second of Let In on laptop. A card naming a guest ("Open on laptop and Guest Sam"), and catching up 40 s after a viewer was killed. The viewer's "Guest Sam sees nothing now" staying its 12 s | Stand-in machines (X11) |
| A real KDE Plasma 6.8 desktop on Wayland: sharing with no dialog and through the portal (its dialog naming Pace Remote), each monitor and All Monitors at 150% and 100% with clicks at the monitors' edges, the monitors' names and Next Monitor, NVENC, input, a lock during a session, the clipboard with Klipper, the keyboard grab and the app's title bar; `doctor console` on the NVIDIA card, at the lock screen too, with turned monitors and a 16-bit framebuffer | An RTX 3070 with a 4K monitor and two portrait ones, the viewer on a throwaway display of the same computer |
| One Screen While Connected: on, off, Sized to This Device, a second device, a monitor plugged in meanwhile, and every monitor put back after Disconnect, a dropped link and a killed host | A real desktop with three monitors; a private KWin with phones, tablets and foldables as the devices; GNOME and KDE in virtual machines (KDE through the system service); an Xorg with the dummy driver |
| A second screen beside another device's session: its own added screen and encode while that device shows Monitor 1, a touch landing on the added screen, One Screen from the other device leaving it on, the other device's Monitors menu naming it, a dropped connection coming back to the same screen, and nothing resized where there is no room (a virtual server's one output); One Screen refused up front where monitors share one output, and a failed ask told to the device that asked | An Xorg with the dummy driver and Xvnc (X11); a private KWin on its direct route (Wayland) |
| No stale picture from a desktop's short damage (`PACE_DAMAGE_AUDIT=1`) | A private KWin shaped like that three-monitor desk; GNOME 51 in a virtual machine and a headless Sway, both at 150% |
| Drags, dropped files and large copies, with a slow clipboard owner | Qt programs on X11 and in a private KWin |
| The connected sign: the tray icon and its menu, the notification where there is no tray, the app's icon carrying it | A real KDE Plasma 6.8 panel in a private headless session; Waybar and mako |
| The app and the viewer: every page and flow, tabs, running terminals, files, sound, controllers, updates, recovery, groups, the fleet key's passphrase, the sharp scaler, a viewer drawing in software | Stand-in machines, with test audio devices and virtual controllers |
| A bug said, not a silent close: the app's panic on a thread of its own (shown at once) and on its main thread (shown at the next start), its viewer window ended by a crash; the app's window and the viewer's at 1 by 1 pixel and minimized, and the host's screen changed four times under both | Stand-in machines on Xvnc |
| A host stopped mid-session (SIGTERM, as an update or the service manager stops it): its devices told first, then every screen and encoder let go of before the process ends; 50 stops while streaming with NVENC, each within 1.2 s, 10 more with the GPU's memory nearly full, and two whose encoder close never returned, which ended within 7.4 s and said why | Stand-in machines (X11) |
| A viewer window closed and the app quit while decoding with NVDEC, at random moments (the window's close, SIGTERM, SIGINT; before and after the first picture): 60 closes of the viewer and 50 of the app with a tab open, 34 of them with the GPU's memory nearly full, each ending within 3 s, none hung or crashed; Vulkan Video the same, 15 closes; a decoder close made slower than the viewer waits ended at the wait without exit handlers | Stand-in machines (X11), Vulkan hidden for the app's NVDEC |
| A session's labels in the core's words (`session_words`, `files_words`, `terminal_words`, `running_words`): the app's Session Bar tooltips and More menu, Share the Clipboard turned off for one session with its hint and notice (Settings left on), the viewer's More menu and the same switch, a Files tab's row menu ("Delete Documents…", "Open Terminal Here") and an empty folder, a terminal's menu and Find ("4 of 4", "No Matches"), Running Terminals and its End question | Stand-in machines (X11) |
| What a session says, in the core's words (`pace_client::says`): in the app's tab, studio's one monitor at Next Monitor, "No sound", Capture Keys on and off, Lock the Mouse, both let go, studio's clipboard sharing turned off and on there, Here Now, Disconnect Others (its "Disconnecting tablet…" replaced at once by "tablet disconnected from studio."), "Reconnected to studio." after a host restart, a download's line in the Files drawer; in the viewer's window, the outcome of files sent with `--send-files` | Stand-in machines (X11) |
| Packets marked as video, read off the wire in a network namespace: the handshake unmarked and all after it CS4 with ECN beside it, both ways, IPv4 and IPv6; the built-in Tailscale's own packets the same; a network that drops every marked packet (the first picture 3.4 s after connecting, then 57 frames a second); beside a 0.1.6 host and a 0.1.6 viewer; over home Wi-Fi to a Mac, the mark intact | Stand-in machines, a private headscale |
| The frame path's threads at nice -5 with a 0.5 ms slice, allowed directly and through RealtimeKit; `pace doctor`'s Wi-Fi Power Saving beside what `iw` says | Stand-in machines, an Intel Wi-Fi card |

### Windows

Once each. What has not been run is in
[verification.md](verification.md#windows).

#### On a Windows 11 PC With an NVIDIA GPU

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

#### In a Windows 11 Virtual Machine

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
| The desktop app, against Linux stand-in hosts | Setup, Home with real last pictures, Fleet, This Computer, Settings, the search palette, Ctrl+1 to 4 and K; a screen in a tab with the Session Bar and its menus, Full Screen, side by side, a window of its own, a terminal, files, tabs back after a restart, closing to the tray. The title row: dragging, double-click, the three buttons, resizing from every edge and corner, snap layouts from Maximize. Light and dark following Windows, at 100, 150, 175 and 200% |
| Touch | Synthetic touches: the touch controller and Edit Layout in the app's tab and the viewer |
| The built-in Tailscale | Signing in against a private control server, moving to the service, the sign-in screen through it after a restart |
| The connected sign | `pace-host sign --example`: the icon, its menu and Disconnect |
| Packets marked as video (CS5, ECN beside it, read with `pktmon`), and unmarked again after; frame threads in the Multimedia Class Scheduler (priority 12 to 15); the GPU's high class | A small program around the same code, as the system account and as an ordinary one |

Built and linted, and not run on Windows: Local Network and Open to the
Internet, several devices on one computer, the second encode for slower
devices, a guest from elsewhere, side by side, Pop Out, groups, and AMD
and Intel GPUs.

### macOS

Once each, on one M1 Pro on macOS 27, with Linux computers over a tailnet
on home Wi-Fi or stand-in machines through a pipe. The Mac runs with its
lid closed, on the placeholder display macOS makes. What has not been run
is in [verification.md](verification.md#the-mac).

| Area | What ran |
|---|---|
| As a host | Capture, VideoToolbox (HEVC, H.264), the picture fitted to a viewer, keys and pointing, SSH and SFTP, running terminals through a restart and an update, the clipboard, sound, sessions on a still screen |
| As a viewer | Its own VideoToolbox decoder (HEVC 4:2:0 and 4:4:4, H.264) drawn from the GPU, a change of format mid-session, full screen, reconnecting, the clipboard, a file dragged from Finder, sound, the sharp scaler |
| The app | From its disk image on a private fleet: joining, managing the fleet, a recovery code, a screen in a tab and in its own window, a terminal, Files, Approve New Key, the offline states, updating from test releases and rolling back |
| The desktop app in its new shape, looked at through its own frames (a program over SSH may not read the screen there) | Setup, Home with real last pictures, Fleet, This Computer, Settings, the search palette, Cmd+1 to 4 and K; a screen in a tab with the Session Bar, a window of its own keeping a last picture, a terminal, files, tabs back after a restart. The traffic lights beside the wordmark and over the rail, and gone in full screen. Light and dark, at 2x |
| Screens | A screen the viewer's size (3456x2234) beside the built-in one and as the main one, turned in place, kept for a viewer that comes back, the privacy screen, an added screen that cannot be made, One Screen While Connected on two displays made for the check (on, sized, put back on exit and after a kill), the conformance runner (22 steps) |
| Several devices, a second encode for slower devices, guests | Over loopback with windowless viewers; no input sent, nothing decoded |
| Recovery frames | VideoToolbox's encoders and decoder in tests, and NVENC's and OpenH264's decoded bit for bit |
| The ways in | The built-in Tailscale against a private control server; Local Network found by a simulator on the same Mac |
| Keys | The Secure Enclave, the fleet key behind a passphrase (`pace admin protect`, Protect the Fleet Key), a change named at its prompt |
| The system service, as root | Turned on and off from the app's switch with one password each, the new key approved in that step, its keys root's alone, `pace rekey`, the built-in Tailscale moved to it, macOS asking once for each permission and the picture coming without a reconnect, the real login window shown to a viewer, `sudo launchctl kickstart -k` at the login window, `sudo pace share off` |
| Pace Remote Microphone | Installed and removed, a tone from a windowless viewer recorded 60 to 80 ms later, a program with no key refused, through the service too |
| The connected sign | The menu bar item with a viewer and an SSH login, each ended from it |
| Touch and controllers | The touch rows forced on and worked by mouse; `pace doctor` and a session saying why no controller is made without Apple's entitlement |
| Ahead of other work | The mark (CS4, ECN beside it) and the frame threads' class, in a small program around the same code |

Built and not run on a Mac: several screens at once, groups, several
displays, typing at the login window (macOS drops it), the app dragged to
Applications, a host's game controllers (they wait on Apple), and touch on
a touch display.

### iPhone and iPad

Once each, in the iOS 27 simulators (iPhone, iPad and the folding iPhone
Duo), against stand-in Linux computers and a Mac. On a real iPhone, one
guest's session only: the computer let it in from a cellular network
through a home router's opened port and sent it HEVC 4:4:4 for under a
minute, and the app crashed in the Session Bar (since fixed, and guarded
in the simulator). What the phone showed was not recorded.

| Area | What ran |
|---|---|
| First run and the fleet | Naming the device, joining by a code, creating a fleet, Add a Device, Remove, roles, a recovery code with Face ID, Use Recovery Code, groups, Wake, Recent Activity, the lock chip, what a device that is not an admin device shows. Creating a fleet going on to Save Your Recovery Code with Share…, Later leaving a banner that can't be put away, a join code kept waiting through the app in the background, Add's QR code too, Leave the Fleet's words |
| A session | VideoToolbox decoding H.264, touch and trackpad, typing with correction, the Session Bar and key row, monitors, added screens, reconnecting, the clipboard, sound, a scripted controller, the touch controller, the largest text sizes |
| The decoder | Behind `pace-relay`: the picture stepped to 50% and back, rotation, a session hidden and shown, 5% loss, stalls; the H.264 recovery probe |
| Several devices | Joining a computer another device has open, Here Now, Disconnect Others; the 13-inch iPad's Use as a Second Screen while another device viewed Monitor 1 (a screen of its own, its Monitors menu muting Blank and One Screen with why), and against a computer with no room beside its monitors (No Picture From studio and why, nothing resized); One Screen muted up front, and not asked for, where a computer's monitors share one output |
| A session that can't start | "Couldn't reach studio" with Close and Try Again, Try Again connecting anew (against a Mac fleet whose computer never ran); Wake and the reconnecting banner's words not yet on iOS |
| Guests | Join as a Guest from an invite link, Let In, Keyboard and Mouse granted and taken back, Remove; the owner's bar with a guest watching |
| Which screens a guest sees | An iPhone as the guest of one monitor, let in from an Android tablet: This Screen Isn't Available while every monitor was shown, its monitor once it was |
| A session's labels in the core's words | The iPhone 18 Pro Max simulator against stand-in Linux computers through a UDP pipe: the Session Bar's buttons and switches, Share the Clipboard off for one session with its notice (Settings' value left on), Terminal and Files' menu, Files' rows with their dates and an empty folder, Running Terminals on studio and its End question |
| The typing preview as a text field | The iPhone 18 Pro Max simulator against a stand-in Linux computer through a UDP pipe, with a text editor there reporting its text and caret after each step, which matched the preview's each time: typing, a tap on a misspelled word and a spelling replacement picked, the key row's arrows then typing in the middle, a word selected and deleted, a word selected and typed over, Backspace in the middle and at the start (where the computer deleted the space before), an autocorrection on the space bar, the space bar's trackpad to the start and part way, three lines and the Session Bar's pill kept above them, Hide with typing going on unseen, a tap on the picture emptying it, and the Terminal still typing through the same field (Backspace with nothing typed reaching the shell). The simulator's hardware keyboard was turned off for it (Simulator's own menu does that; a headless one needed CoreSimulator's call) |
| Hidden typing as a password | The iPhone Air simulator, software keyboard, as a guest of a stand-in Linux computer with a text editor reporting its text: Hide with the keyboard already up and Shift on for a sentence, then `pass`, two spaces and `w` arrived as `pass  w` (before the fix, `Pass` and then `pass. w`); Backspace while hidden; Show bringing suggestions back; the Terminal Keyboard sending `y  w` as typed |
| What a session says, in the core's words | The iPhone 18 Pro Max simulator against stand-in Linux computers through a UDP pipe: the Session Bar's switches, Trackpad, the statistics line (a still screen and a moving one), Mute with no sound, studio's clipboard sharing turned off and on there, Here Now, Disconnect Others (replaced at once by the "disconnected" news), a download's line in Files |
| The Session Bar's panel, held sideways | Against a stand-in Linux computer with three monitors, one of them 4K, through a UDP pipe: the iPhone Air sideways (and at accessibility extra large text), the iPad Pro 13-inch, and the iPhone Duo open, closed and stood up like a laptop; Monitors and Picture opening in the panel under the row, scrolled by a pan with their fades and scroll bar, Picture's six presets with their whole sentences, the row paged by its chevron and resting on whole buttons |
| A knock while the app was away: an invite made on the iPhone Air simulator, the app sent home for 75 s (past the half minute iOS gives it and the 30 s idle timeout), a guest knocking meanwhile, then the app opened by its icon: the knock shown with a working Let In and the guest let in. Join as a Guest alone on screen in a device with no fleet; a card naming a guest. Not seen: the notification prompt at Make Invite Link and "Notifications are off", since that simulator had notifications allowed already and its runtime can't reset them | iPhone Air simulator against stand-in Linux computers through a UDP pipe |
| What is typed into, kept in sight | The iPhone Air simulator held sideways against a stand-in whose 4K monitor had a text field near its top and one near its foot, no focus hints (the stand-ins have no accessibility bus), the software keyboard turned on: fitted whole, the top field staying where it was as the keyboard and typing preview came up (before, the picture shrank into the 96 points above them) and the bottom field raised, at full size, clear of the Session Bar's pill; zoomed in, a field out of sight above or below brought in above the keyboard; the same in direct mode by a tap on the field; the view from before coming back when the keyboard went down. Not run: a focus hint steering it, an iPad, the iPhone held upright fitted |
| Terminal and Files | Running terminals, transfers, Download |
| Trackpad mode | The iPad Pro 13-inch simulator against a stand-in Linux computer with a landscape and a portrait monitor, through a UDP pipe: a 45° stroke moving the pointer as far across as down on the portrait monitor and on All Monitors, each chosen mid-session (before, 524 across for 189 down); a tap pressing at once and letting go 250 ms later, where the computer's pointer was after someone there moved it, and the next stroke starting there. The iPhone Air simulator held sideways against a stand-in with a 4K monitor between two upright ones: zoomed in about 1.6 times, the view following the pointer toward the left edge from about 130 points in, the pointer closing on 77 points from the edge as the view eased in; a finger's touch to the pointer drawn here, p50 10.5 ms (p90 19 ms), most of it the simulator delivering its synthetic touch. Not seen: iOS holding back a touch at the top edge, which the simulator's synthetic touches never meet (they arrived as soon at the top edge as in the middle, with only the bottom edge kept) |
| Layouts | The phone's switcher, the iPad's side by side and side panel, a second window, an external display stand-in |
| The iPhone Duo | Folded, flat, half open as a book and stood up like a laptop, from the simulator's own hinge (iOS 27.1): a screen and a terminal on the deck, typing, the trackpad, opening a computer stood up, turning and folding mid-session, the Session Bar and the dock kept off the crease, light and dark, the largest text |
| The ways in | A fleet made and a Mac opened over the local network with no Tailscale |
| The sharp scaler | On the iPad, beside `-PaceScaler linear` |
| The main thread's stack | The Session Bar of a guest's session on the iPhone Air simulator, measured: 222 KB as it starts and 288 KB unfolded, against 920 KB and 1.5 MB with that fix taken back, which crashed in the simulator's `SessionBar.body` once its stack was a device's |

The simulator's VideoToolbox offers H.264 alone, so HEVC, HEVC 4:4:4 and
AV1 have not been decoded by the app.

### Android

Once each, in emulators only (a phone, a tablet and a foldable on API 35,
a phone on API 36, and a phone on Android 8, API 26, the oldest the app
runs on), against stand-in Linux computers. Nothing has run
on a real device.

| Area | What ran |
|---|---|
| First run and the fleet | Naming the device, joining by a typed code as an admin device and as an ordinary one, refused without a screen lock, Add confirmed with the PIN, New Group and Connect All, Remove, replacing a device by name, the lock chip. Creating a fleet going on to Save Your Recovery Code with Share…, then Permissions, then a banner that can't be put away; a join code typed on the stand-in laptop while the app was in the background, its PIN question shown on the app's return; the recovery code at the largest text |
| A session | HEVC and H.264 in the emulator's software decoders, taps, the Session Bar and key row, typing with correction, a host restarted, added screens, blanking the monitors, the Video Codec setting, 200% text |
| The decoder | Behind `pace-relay`: one decoder kept while the picture stepped to 50% and back, rotation, the fold's poses, a session hidden and shown, 5% loss; the H.264 recovery probe |
| Several devices | Joining a computer other devices have open, Here Now, Disconnect Others |
| A session's labels in the core's words | Against stand-in Linux computers: the Session Bar's buttons and switches, Share the Clipboard off for one session with its notice (Settings' value left on), Files' rows with their dates, a row's menu, Delete's question and an empty folder, Running Terminals, Find |
| The typing preview as a text field | Against a stand-in Linux computer, with Gboard and a text editor there reporting its text and caret after each step, which matched the preview's each time: Gboard's autocorrection, a tap placing the caret and a comma typed there, a suggestion picked, a word held to select it and typed over, another deleted, Backspace in the middle and at the start, the space bar swiped to move the caret, the key row's ← past the typed text emptying it, Hide with typing going on unseen, a tap on the picture emptying it, the keyboard put away and raised again, and the Terminal still typing through the same field |
| Hidden typing as a password | Against a stand-in Linux computer with Gboard and a text editor reporting its text: Hide with Gboard up and Shift on, then `pass`, two spaces and `w` arrived as `pass  w`, from Gboard's password layout |
| What a session says, in the core's words | Against stand-in Linux computers: the Session Bar's switches, Trackpad, Paste and a second Paste ("Nothing pasted?"), Mute with no sound, studio's clipboard sharing turned off and on there, Here Now, Disconnect Others, a download's line in Files with its rate |
| The Session Bar's panel, held sideways | A phone emulator held sideways against a stand-in Linux computer with three monitors, one of them 4K, at the usual font and at 2.0: Monitors and Picture opening in the panel under the row, scrolled by a swipe with their fades and scroll bar, Picture's six presets with their whole sentences, the row paged by its chevron and resting on whole buttons |
| A session that can't start or ends | "Couldn't reach studio" with Close and Wake, Waking and the picture after it; the reconnecting banner's Wake |
| Guests | Join as a Guest from an invite link, Let In, Remove; Invite a Guest, a knock and Share |
| Which screens a guest sees | A tablet as the guest of one monitor, and This Screen Isn't Available while another is shown; the same tablet as an owner's device choosing the screens of a new invite and changing a guest's |
| Notifications asked for at Make Invite Link (the system's prompt over the invite, on a fresh install), and "Notifications are off" with Open Settings after Don't Allow, gone as the app came back with them allowed; a knock's notice in the app and the system's notification with the app away, each gone within 2 s of the guest let in or turned away from `pace guest` on laptop; Join as a Guest alone on screen in a device with no fleet | The phone emulator (Android 15) against stand-in Linux computers |
| Terminal and Files | A shell, a folder listed and deleted, a 1.8 GB download finishing with the screen off, a file dropped from the Files app in split screen |
| Layouts | Two computers with the switcher, tablet tabs, Side by Side, the side panel, Open in New Window, Android's simulated external display |
| The foldable | Folded, flat, half open as a book and stood up like a laptop, from the emulator's posture and hinge sensor: a screen and a terminal on the deck, typing, the trackpad moving the pointer and scrolling, turning and folding mid-session, the Session Bar, its panel and the dock kept off the crease, a sheet above it and a question below it |
| Trackpad mode | The phone emulator against a stand-in Linux computer with a landscape and a portrait monitor, by timed `uinput` touches: 45° strokes as far across as down on All Monitors and on the computer's second, smaller encode (before, 40 across for 126 down); tap-and-drag from a second touch 93 dp from the tap carrying the tap's own press (before, no drag); a double tap as two clicks; drag lock letting go; a tap at the computer's pointer after someone there moved it. Against a stand-in with a 4K monitor between two upright ones: the phone upright with the 4K screen zoomed in about 3.6 times, the view following the pointer to the picture's end and back, the pointer held about 15% in from the edge as the view moved (the computer's own pointer moving by more than the pointer did on the phone). Not measured: what dispatching touches as they come saves, since the emulator, starved by another virtual machine, delivered touches about 260 ms late |
| What is typed into, kept in sight | The phone emulator with Gboard against a stand-in whose 4K monitor had a text field near its top and one near its foot, no focus hints: held upright and zoomed in, a field out of sight to the right, above or below brought in above the keyboard and the pill; the view from before coming back when the keyboard went down. Held sideways, the keyboard, key row and preview leave about 48 dp, which the Session Bar's pill all but fills: the field is raised there, and the pill can cover part of it |
| Input | A virtual keyboard and mouse with Lock the Mouse, a virtual Xbox controller with rumble, a virtual DualShock 4's motion and touchpad |
| The ways in | The built-in Tailscale against a private control server |
| Quick Open | The shortcuts, a group's link, the widget |
| Packaging | 16 KB page alignment of every native library, the store bundle signed with a throwaway key, the update notice against a test-key manifest, Acknowledgements |
| The sharp scaler | The presenter at another size, and the switch between it and the direct path |
| Android 8 (API 26) | First run, joining as an admin device with the PIN, studio's screen in H.264, the Session Bar, the touch controller, keys from a keyboard reaching the computer, Invite a Guest with Share…, a 3 MB download into the app's own folder (Android 9 and older; later ones save to Downloads) matching the computer's copy |
| Bugs it goes on after | An error thrown on one of its threads and in a task: the notice, and the app still running; a guest's session turned to all four sides with the Session Bar open, and the app's process ended in the background and opened again |

The emulator's software H.264 decoder shows each picture two late and has
no low-latency mode, and its timing says nothing of a phone's hardware
decoder.

