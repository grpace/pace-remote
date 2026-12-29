# Troubleshooting

Start with `pace doctor` on the computer that has the problem. It checks
everything the host needs and says what to fix. `--json` prints the result
for a script, and the app shows the same checks on **This Computer**, under
**System Health**. For more detail from any program, run it with
`RUST_LOG=debug`.

## What `pace doctor` Checks

`FAIL` stops the host from running. `warn` turns off one thing, or is
advice.

| Check | When it is not ok |
|---|---|
| Tailscale | Not installed: Pace Remote listens on this computer only, unless Local Network or Open to the Internet is on. Install the Tailscale app, or sign in to the built-in one with `pace tailnet sign-in`. Not connected: run `tailscale up` |
| Reached | Says each way the computer listens now. A warning means it is open to the internet: `pace share set open-to-internet off` when you do not need that |
| Guests on IPv6 | Whether an invite for someone elsewhere can use IPv6 here as well as IPv4 |
| Firewall, Windows Firewall, macOS Firewall | This computer's own firewall keeps callers out. On Linux, firewalld or ufw doesn't let in the guest port (or, with Local Network or Open to the Internet on, the screen's port), and it names the command that does. On Windows, run `pace share firewall --add` in a command prompt run as administrator. On a Mac, set `pace-host` to Allow incoming connections in System Settings, Network, Firewall, Options |
| Wi-Fi Power Saving | On Linux, the Wi-Fi radio sleeps between packets, so input and pictures can wait tens of milliseconds for it. It names the command that turns that off; Pace Remote never changes it. Not shown on a cable |
| Network Priority | Windows can't mark the stream's packets as video, so Wi-Fi carries them as any others. On Windows Server, add the qWave feature |
| Tailscale Key Expiry | The computer drops off the tailnet when its key expires. Turn off key expiry for it in Tailscale's admin console |
| Tailscale Updates | Run `sudo tailscale set --auto-update` |
| Tailscale Tags | A tagged computer has no owner, so your tailnet's access rules decide who reaches it. Make sure they let only your own devices in |
| Screen Capture, Screen Recording | No display: run inside the graphical session, or pass `--display`. On Wayland, it names the portal package you need. On a Mac, turn on Screen & System Audio Recording for Pace Remote in System Settings, Privacy & Security. Already on and still refused, or no dialog came? **Reset Permissions** on the Permissions page, or `pace doctor reset-permissions`, clears Pace Remote's own entries and restarts sharing so macOS asks again ([macOS](macos.md#permissions)) |
| Direct Screen Sharing | KDE Plasma or GNOME doesn't offer its own sharing to Pace Remote, so the desktop's portal asks once at the screen. On Plasma before 6.8, install the `.rpm` or `.deb` and sign in again |
| Input | Without XTEST (X11) or the portal's remote control (Wayland), the host is view-only |
| Accessibility | A Mac's host is view-only without it: turn it on in System Settings, Privacy & Security. Already on and still refused: **Reset Permissions**, as for Screen Recording |
| Screen-Sharing Consent | On Wayland, the first device to connect makes the desktop ask ([Linux](linux.md#wayland)) |
| A Screen for the Device, Privacy Screen | Whether this computer can make a screen of a device's size and blank its monitors, and what it lacks |
| Display Driver | On Windows, Pace Remote's optional display driver is installed and not running. As administrator: `pace share screens --remove`, then `pace share screens --install` |
| Clipboard | On a wlroots desktop, it needs `wlr-data-control` or XWayland. On a Mac, set `pace-host` to Always Allow under Paste from Other Apps |
| Connected Sign | Where this desktop shows who is connected: a tray, a notification, or nowhere |
| Focus Hints | No accessibility bus: install `at-spi2-core`, or open a phone's keyboard by hand |
| Hardware and Software Encoder | The host needs one: a GPU encoder that starts, or Cisco's OpenH264. It lists each one found and how it fared. If the loaded NVIDIA driver and the installed libraries have different versions on Linux, save your work and restart the computer when convenient. Run `pace doctor` again to check NVENC. Software encoding can keep the screen available in the meantime |
| Screen Lock | GNOME shares no picture of a locked screen: turn off Automatic Screen Lock, or use the system service |
| Sound | No sound server the host can reach: it names what to install |
| Microphone | On a Mac, Pace Remote Microphone is not installed, so a device's Use My Microphone has nothing to speak into here. At the Mac: `sudo pace share microphone on` ([macOS](macos.md#a-viewers-microphone)) |
| Game Controllers | The host cannot add a virtual controller: it gives the fix for this system |
| DualShock 4 for Games | On Linux, whether a PlayStation controller reaches games through the kernel's own driver (`/dev/uhid`), with its motion, touchpad and light. Only flagged under **System Health** after a DualShock 4 has connected and fallen back to `uinput` |
| Fleet Key on a Shared Computer | This computer holds a fleet key that signs without asking and has SSH on. Run `pace admin protect` |
| Fleet Key | The fleet key signs without asking you. Run `pace admin protect` |
| Fleet | Whether this computer is in a fleet, and how many devices may connect |
| Device Key, Key Storage | The key's file is readable by others, or no secure store could take it, with the reason |
| Service | Not installed: `pace share on` |
| Service Folder | On Windows, a service's folder that cannot be trusted is not used. An administrator can look at it and delete it |
| Running Terminals | Where running terminals are kept, and why if they would end with the host |
| Sleep | A sleeping computer drops off the tailnet. It says whether it can be [woken](using.md#waking-a-computer) |
| After a Restart | Whether it comes back alone: the system service, automatic login, and what blocks it |
| Updates | The version, channel and last update |

## Messages When Opening a Computer

| Message | What to do |
|---|---|
| `Couldn't reach desk: It isn't answering over Tailscale…` (or on the local network, or at its address) | Start sharing on the computer, and check the two share a way to each other: both on the tailnet (`pace tailnet`), or on the same network with Local Network on. If it may be asleep: **Wake**, or `pace wake desk` |
| `this device was removed from fleet …` | See [When This Device Was Removed](using.md#when-this-device-was-removed) |
| `the computer says this device was removed …, but its proof doesn't show it` | Something claimed it without proof, and nothing changed. Check which computer you reached |
| `desk doesn't admit this device yet` | It was added since the computer last got the list. Open Pace Remote on an admin device once, or run `pace status --sync`. If it was removed, add it again |
| `the computer's key (sha256:…) is not in this device's fleet roster` | The computer is not in your fleet, or was added since. `pace add` it, or `pace status --sync` |
| `the computer refused this device's key` | Add this device: **Join a Fleet** on it, **Add a Device** on an admin device |
| `studio is open on …, the most it can have open at once` | Eight devices have it. Close one, or connect with `--disconnect-others` (Disconnect Others) |
| `… which is neither a tailnet address nor one of a local network` | A name led to an address on the internet. Use the computer's fleet name, or for a computer you opened to the internet set its address, written out as numbers |
| `Couldn't find desk on …` | Check the name with `pace status`. A device that isn't on a tailnet looks only on its local network |
| `Couldn't start the video decoder` | Leave `--decoder` at its default, which falls back to software |
| `desk is sending a picture, but this device can't decode it` | Disconnect and open it again. If it repeats, choose another **Video Codec** in Settings |
| `The computer sent a picture of …, larger than this device can show` | Lower its resolution, or show one monitor instead of all of them |
| `desk needs an update`, `This device needs an update` | The two run versions of Pace Remote that can't talk to each other, and the message names both: update the one it says. A stable release also speaks the stable release before it ([protocol.md](protocol.md#13-compatibility)); nightlies need not |
| `the computer's screen went away` | The user logged out or the display manager restarted. Connect again once someone is signed in |
| `nobody is signed in to a desktop on this computer` | The host runs as a service and nobody is signed in. Sign in, or use **Keep Sharing at the Sign-In and Lock Screen** |
| `desk's screen is blank, and its desktop shares no picture until someone moves the mouse there` | GNOME turned its screen off, and lets no program wake it but a mouse. On the computer: Settings, Power, Screen Blank, **Never**; or share as the system service, which has a mouse of its own (`sudo pace share on --system`) |
| The picture is black, and the computer's monitors were asleep | The computer wakes them, or ends its screen saver, when you open it and keeps them awake while you look; a locked one shows its lock screen. If it stays black, run `pace doctor wake` there: it does the same and says what it found |
| `the computer stopped sharing its screen: …` | Capture or the encoder failed. Connect again, and if it repeats, run `pace doctor` there |
| **No picture from desk** | The connection works and no picture comes. The message names the stage. Run `pace doctor` there; on a Mac, check Screen Recording. If it is the encoder, change the screen's resolution or turn sharing off and on |

## Messages on the Computer

| Message | What to do |
|---|---|
| `refused a key the fleet roster does not list` | Add it if it is yours. Otherwise nothing: it got nothing |
| `a device removed from the fleet called` | Nothing, unless a line follows saying a device proved the recovery code and it was not you |
| `the computer was removed from its fleet` | See [When This Device Was Removed](using.md#when-this-device-was-removed) |
| `a wrong code from …` | After three wrong codes, `pace join` stops. Run it again for a new code |
| `no admin device typed the code within …` | `pace join` waits 15 minutes, or as long as `--timeout SECONDS` says, then stops having joined nothing. Run it again for a new code |
| `this computer only accepts its owner's devices` | Another Tailscale user's device tried to connect. Nothing to do |
| `couldn't check the caller with Tailscale` | Check `tailscale status` on the computer |
| `Tailscale isn't running on this computer` | Sign in to Tailscale (the app, or `pace tailnet sign-in`), or turn on Local Network. A running host notices within a few seconds |
| `this computer's system service keeps its Tailscale` | Your account uses that node and cannot change it. Sign it out or forget it as an administrator: `sudo pace tailnet sign-out`, or on Windows `pace tailnet sign-out` from a prompt run as administrator |
| `this computer's system service keeps its Tailscale, and it isn't answering` | The service is stopped or starting. `pace share` says how it is doing |
| `the built-in Tailscale … is not installed beside this program` | This copy came without `pace-tailnet`. Install Pace Remote again, or from source run `scripts/build-tailnet.sh` |
| `no picture has gone to the viewer for 3 s` | The stage named produced nothing, and the viewer shows why |
| `listening on …, which is neither loopback nor this computer's tailnet address` | `--listen` named another address, so only the device key protects the host. Use the default, or loopback |
| `host-settings.json can be changed by other users` | `chmod 600` the file it names |

## Messages From `ssh`

| Message | What to do |
|---|---|
| `Could not resolve hostname desk` | This device's ssh_config does not include the fleet's. Run `pace ssh --setup`, or use `pace ssh desk` |
| `nothing answers on TCP …:47601` | Turn SSH on there (`pace share set ssh on`), or give its port with `pace ssh desk --port` |
| `desk … isn't reachable` | Check that it is on, and that the two share a way to each other: Tailscale connected on both, or the same network with Local Network on |
| `this device (sha256:…) isn't in desk's fleet` | Add it on an admin device. If it was added, `pace status --sync` |
| `this device (sha256:…) was removed` | Add it again if that was a mistake |
| `desk accepts SSH only from its owner's devices` | Tailscale says this device belongs to another user |
| `the device answering as desk shows key …` then `Host key verification failed` | Something other than desk answered. If desk was reinstalled, add it again |
| `no device called attic is in your fleet` | Use a name from `pace status` |
| A command hangs just after changing networks | The shared connection is still on the old network. It gives up within 45 seconds; `ssh -O exit desk` closes it now |
| `SSH was turned off on this computer` | Turn it on again there, if that was a mistake |

## Logs

Where each program writes what it did, for your own reading or to send with a
report. The data folder is `~/.local/share/pace-remote` on Linux,
`~/Library/Application Support/pace-remote` on a Mac and
`%LOCALAPPDATA%\pace-remote` on Windows.

| What | Linux | macOS | Windows |
|---|---|---|---|
| Your own host (sharing this computer) | `journalctl --user -u pace-host.service` | `host.log` in the data folder | `host.log` in the data folder |
| The system service | `journalctl -u pace-host-system.service -u pace-host-keeper.service`, and `journalctl --user -u pace-host-helper.service` for the helper | `/Library/Logs/Pace Remote/`: `host.log`, `helper.log`, `login-window.log` | `C:\ProgramData\Pace Remote\service\host.log` |
| An update installed on its own | `update-auto.log` in the data folder, or in the service's folder for the system service | the same | the same |
| The desktop app | `app/logs/` in the data folder: `view-<name>.log` for each computer opened in a window of its own | the same | the same |
| A bug in the desktop app | `app/last-crash.txt` in the data folder: what stopped, where, and a backtrace | the same | the same |

When a bug stops part of Pace Remote, it says so: **Pace Remote Ran Into a
Bug** names what stopped, and the desktop app shows it at once or, when the
bug closed the app, the next time it opens. The note it names is the most
useful thing to send with a report.

On an iPhone or iPad, the app's lines go to the system log: open Console on a
Mac with the device connected and filter on the process `PaceRemote`. On
Android, `adb logcat -s pace pace-client` shows the app's, the core's
included.

## Asking for Help

**Copy for AI** puts a short description of the problem on the clipboard, to
paste into any AI assistant or a bug report. It is:

- on the panel of a session that ended, couldn't open, or shows no picture;
- in a session's **Statistics**, for one that is slow or looks wrong;
- beside **System Health** on This Computer, and on the **Permissions** page,
  where something needs fixing;
- `pace doctor --for-ai`, in a terminal on the computer that is shared.

```console
$ pace doctor --for-ai
I need help with Pace Remote. It opens the screens, terminals and files of my own computers from my other devices.

## What Happened

I was checking how this computer is shared with my other devices.

## The Facts

- This device: Linux (Fedora 45), KDE Plasma, Wayland, x86_64, Pace Remote 0.1.0

## What the Checks Found

- Software Encoder (sharing needs this): Cisco's OpenH264, the software video encoder, isn't installed or isn't one Pace Remote may use. `pace share openh264 install` downloads it.
...
```

It says what you were doing, what Pace Remote told you, each end's system and
version, how the two reach each other, the codec, size and rates of the
picture, and what the checks found. **It holds no names, addresses, accounts,
file paths, keys or codes.** Pace Remote writes every word of it from lists of
its own: an error's text, or anything another computer said, is never copied
into it. So where it can't say more, it says so, and points at `pace doctor`,
whose output you should read before you send it.

At its foot it points the assistant to [Agent Setup](agent-setup.md), which
tells it how to find out more.

## Reporting a Problem

[CONTRIBUTING.md](../CONTRIBUTING.md#reporting-a-problem) says what to
include. `pace doctor --for-ai` is the quickest thing to send, and the output
of `pace doctor` the most useful.
