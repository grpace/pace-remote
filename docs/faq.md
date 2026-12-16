# FAQ

Short answers, true as of today. "Planned" means designed and not built.
[What Works Today](../README.md#what-works-today) grades each feature on
each platform.

## What Is Pace Remote?

A free, open source remote desktop for every computer you own, from any
device you are holding: its screen, games, a shell where `ssh` works with
no keys to copy, and its files. There is no Pace Remote account and no
server of ours. You install it, type one code per device, and each one trusts your
other devices from then on. AI agents on your devices use the same SSH.

## Do I Need Tailscale?

No. On one network nothing else is needed. Tailscale, with a free
Tailscale account, is the recommended way to reach your computers from
anywhere, and it adds a second check: Tailscale tells each computer whose
device is calling.

- **With the Tailscale app**, Pace Remote uses it as it is.
- **Without the app**, sign in to the Tailscale built into Pace Remote
  (Settings, Tailscale, or `pace tailnet sign-in`). It is a device of its
  own on your tailnet that carries only Pace Remote.
- **With no Tailscale at all**, turn on Local Network on a computer (This
  Computer, or `pace share set local-network on`), and your devices on the
  same network find it and open it.
- **Open to the Internet** is an advanced switch for a port you forward
  from your router. Anyone can knock, and only your fleet's keys get in.

Every one of them asks for a device key your fleet lists.
[Security](security.md#what-each-way-in-asks) says what each way checks
beside that.

## How Is This Different From a Game Streamer?

Game streamers that pair one PC with a client are the closest in how the
stream works. Pace Remote does games and work in one app: one list of your
devices, with game controllers, SSH and files beside the stream, on every
platform. Measured beside Sunshine and Moonlight on one computer, it was
ahead on most of what was timed, cost a game a fraction of the frames
Sunshine did, and was behind on the viewer's CPU
([the numbers](performance.md#beside-sunshine-and-moonlight)). Pace Remote
is Apache-2.0 and uses no GPL code.

## How Is This Different From VNC or RDP?

VNC sends screen updates over TCP, usually compressed on the CPU, and is
usually reached through an open port and a password. RDP is Microsoft's, built
into Windows, with printers and drives. Pace Remote streams hardware-encoded
video over QUIC, lets in only your own devices by key, and works the same
across Linux, Windows and macOS. It does not speak either protocol. VNC's
strength is exact pixels; here, HEVC 4:4:4 keeps colored text sharp where both
ends have it.

## How Is This Different From a Remote Desktop Service?

Most remote desktop services find your devices through their own
rendezvous and relay servers, or an account with them. Pace Remote has no
account and no server of ours: your devices find each other through
Tailscale, your local network or a port you open, and one signed list of
your devices decides who gets in, for the screen and SSH together.

## How Is This Different From Tailscale SSH or OpenSSH?

Tailscale SSH gives a shell by your Tailscale identity on Linux and macOS.
OpenSSH runs everywhere, forwards ports and has decades of hardening, and you
manage its keys yourself. Pace Remote's SSH works on Linux, Windows and Mac
hosts with no key management, and sits beside the screen and files. It keeps
shells running across dropped connections. It forwards no ports (`ssh -L`,
`-R`, `-D`) and does not touch your system's `sshd`.

## Does It Work Without an NVIDIA GPU?

Yes. A host encodes with its GPU where it can and with Cisco's OpenH264 on the
CPU otherwise. NVIDIA's encoder on Linux and Windows and a Mac's encoder
have run on real hardware; AMD and Intel are built and wait for someone with
the hardware
([Linux](linux.md#encoding-on-the-gpu),
[Windows](windows.md#encoding-on-the-gpu)). A viewer decodes on the GPU where
it can, and in software otherwise.

## Can It See the Sign-In Screen?

Yes on Windows and Linux, when installed to start with the computer, so far
run in virtual machines and stand-ins
([Windows](windows.md#the-service), [Linux](linux.md#the-system-service)). On a
Mac the service shows the login window, and macOS lets no program type there
([macOS](macos.md#the-system-service)).

## Can Someone at the Computer Keep Using It?

Yes, by design. A computer opens on its own monitors with nothing changed,
and its keyboard and mouse keep working beside your device's: you share
control, as two people at one desk would. Its monitors change only when you
choose: blanked, all but one turned off (One Screen), or dark while you work
on an added screen alone. Even then its keyboard and mouse still reach the
session
([Using](using.md#screens)).

## Is the Stream Encrypted?

Yes. Everything travels in one QUIC connection with TLS 1.3, both ends prove
who they are with their own keys, and on a tailnet that runs inside
Tailscale's WireGuard tunnel. See [Security](security.md).

## What About My Phone?

There are native apps for iPhone and iPad, and for Android phones, tablets and
foldables. They open computers, use a terminal and files, and can manage the
fleet. Android's app is an APK on the
[release page](https://github.com/grpace/pace-remote/releases/latest), and
Google Play is coming soon ([Android](android.md)). iPhone and iPad are in
public beta on [TestFlight](https://testflight.apple.com/join/tZ6TfWzc), and
the full App Store release is coming soon ([iPhone and iPad](apple.md)). A
phone opens computers and is never opened itself.

## What Can AI Agents Do?

Run an agent on any device in your fleet, and `ssh`, `scp`, `rsync` and `git`
reach your computers with that device's key. Through `pace mcp` it also sees
and drives their screens: screenshots, clicks and typing
([AI Agents](agents.md)). It can do what you can do there, but cannot change
who is in the fleet, because that asks for you. Its logins are in each
computer's activity log under the device.

## How Fast Is It?

Over home Wi-Fi from a Linux host to a MacBook Pro, full-screen motion was on
the Mac's screen 17 ms after capture (median; 107 ms at the 99th percentile,
the Wi-Fi's). With both ends on one computer, a typed character is on
screen in 5 ms and 1080p60 full-screen motion in 10 ms. The monitor's own
delay comes on top, and a wired link and a cellular link have not been
measured. [Performance](performance.md) has every number, including where it
loses.

## Can More Than One Person Watch?

Every device in your fleet can: up to eight of them open the same computer at
once, each seeing the same screen and controlling it
([Using](using.md#screens)). Someone outside your fleet can come in as a
[guest](using.md#guests): one device, let in to one computer by a link that
expires, to watch, listen and use a controller, and the keyboard and mouse
only if you give them. A guest reaches the computer on the same network,
through Tailscale, or from elsewhere through a port your router opens for as
long as the invite lives.

## What License Is It Under?

Apache-2.0. Every Rust dependency is under a permissive license, checked by
`cargo deny`. The viewer links SDL3 (zlib) and FFmpeg (LGPL) dynamically. See
[THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
