# Removing Pace Remote

Pace Remote comes out the way it went in. What every way leaves, on purpose,
is yours: this device's keys, its place in your fleet and your settings, in
one [data folder](#the-data-folder) you delete yourself.

**First, take the device out of your fleet** from an admin device: **Remove**
in its menu, or `pace remove <name>`. If it is your only admin device, read
[Lost or Stolen Devices](using.md#lost-or-stolen-devices) first, because the
fleet's key goes with it.

## The Short Version

| Installed from | Remove with |
|---|---|
| The `.rpm` | `sudo dnf remove pace-remote` |
| The `.deb` | `sudo apt remove pace-remote` |
| The AppImage | [Three steps](#the-appimage) |
| The Windows installer | Settings, Apps, Installed apps, Pace Remote, Uninstall |
| The Mac app | Turn off **Share This Computer**, then drag it to the Trash |
| iPhone, iPad, Android | Remove it from the fleet, then delete the app. Its keys go with it |
| A build from source | `pace share off`, then delete the folder |

Linux packages' removal and the AppImage's steps ran in containers, the Windows
uninstaller in a virtual machine, and a Mac's removal once with a copy outside
Applications.

## Stop Sharing

`pace share off`, or turn off **Share This Computer**. Removing the programs
does this for you, except on a Mac. It stops the host and removes what starts
it, and ends your **kept shells** there, which otherwise outlive the host on
purpose.

**A system service** comes out with an administrator's password: `sudo pace
share off` on Linux or a Mac. It stops the service, gives the host's key back to
your data folder so the computer stays in your fleet (`--delete-data` deletes
it instead), and deletes what the install made: on Linux `/var/lib/pace-remote`
and `/etc/pace-remote`; on a Mac the three launchd jobs and
`/Library/Application Support/Pace Remote`. What stays is the `pace-remote`
account on Linux, which owns nothing afterward (`sudo userdel pace-remote`), and
the service's logs on a Mac (`/Library/Logs/Pace Remote`).

## The Data Folder

| Platform | Folder |
|---|---|
| Linux | `~/.local/share/pace-remote` (or `$XDG_DATA_HOME/pace-remote`) |
| Windows | `%LOCALAPPDATA%\pace-remote` |
| macOS | `~/Library/Application Support/pace-remote` |

It holds this device's keys, the fleet's list, settings, logs and the activity
log ([what is where](using.md#where-things-are-kept)). Removing the programs
leaves it, so the device stays itself if you install again. The Windows
uninstaller asks. Once sharing is stopped:

```sh
rm -rf ~/.local/share/pace-remote                  # Linux
rm -rf ~/Library/Application\ Support/pace-remote  # macOS
```

```bat
rmdir /s /q "%LOCALAPPDATA%\pace-remote"
```

Deleting the last admin device's fleet key means nobody can change the fleet
again, short of its recovery code. To keep the fleet, make another device an
admin first (`pace admin add <name>`).

**What a deleted folder leaves in the system's stores.** A key the TPM or Secure
Enclave kept leaves nothing. Three stores keep an entry of their own, which
`pace keys` lists, each with the folder that still uses it, and
`pace keys --remove-unused` takes out once no folder does. Run it after
deleting the folder, as the account that used it. By hand:

- **A keyring** (Linux): `secret-tool clear application pace-remote`.
- **Windows' key store:** each key is named `PaceRemote-…`. `certutil -user -key`
  lists them (with `-csp "Microsoft Platform Crypto Provider"` for the TPM's),
  and `-delkey <name>` deletes one.
- **A Mac's Keychain:** the items are under the service name Pace Remote. They
  are there on a Mac with no Secure Enclave, and for an admin device's fleet key
  in the released app, which is signed for the Keychain.

**`pace leave` is not an uninstall.** It moves the fleet's files and this
device's keys aside, so it can join again with new keys, and deletes nothing.

## Your SSH Config

Joining adds two lines at the top of `~/.ssh/config`:

```
# Pace Remote: your fleet's computers, kept up to date by Pace Remote
Include /home/you/.local/share/pace-remote/fleet/ssh/config
```

Leaving the fleet takes them out, and nothing else in the file is touched.
On Windows, Pace Remote also adds one `[include]` to `~/.gitconfig`, which
leaving takes out too, and so does the uninstaller, for the account that runs
it. Elsewhere, uninstalling without leaving leaves them: they do no harm, since
OpenSSH skips an `Include` whose file is gone. `pace ssh --forget` takes them
out.

## Linux

The packages remove the programs, launcher entry, icons, controller rules
(the packaged one, and the one `sudo pace share controllers on` wrote) and the
system service, giving the host's key back to the account it was installed
for. They stop sharing for every account that turned it on, and end its kept
shells.

Beyond that, you may have:

| What | How to remove it |
|---|---|
| Lingering (`loginctl enable-linger`) | `loginctl disable-linger`, if nothing else needs it |
| After the AppImage: `/etc/udev/rules.d/60-pace-remote-seat.rules`, if controllers were turned on | `sudo pace share controllers off` before deleting the file, or `sudo rm` the rule, then `sudo udevadm control --reload` |
| What the package manager brought (SDL3, FFmpeg, OpenH264) | `dnf remove` takes what nothing needs; `sudo apt autoremove` |
| Cisco's OpenH264, if downloaded | **Remove OpenH264** on the app's This Computer page, `pace share openh264 remove`, or it goes with the data folder |
| The desktop's record of your screen-sharing consent | Its privacy or screen-sharing settings |

### The AppImage

1. **Stop sharing:** turn off Share This Computer, or `pace share off`. This is
   the step that matters: a running host keeps sharing even after its file is
   deleted, until it is stopped or you sign out.
2. **Remove From Launcher** on This Computer, or `pace launcher remove`.
3. **Delete the file,** and the hidden `.pace-remote-previous` and
   `.pace-remote-staging` beside it.

If you only deleted the file, nothing can start, and these stay behind:

```sh
systemctl --user disable --now pace-host.service
rm ~/.config/systemd/user/pace-host.service
rm ~/.local/share/applications/pace-remote.desktop
rm ~/.local/share/icons/hicolor/*/apps/pace-remote.png
rm ~/.local/bin/pace-remote ~/.local/bin/pace ~/.local/bin/pace-host ~/.local/bin/pace-viewer
```

## Windows

The uninstaller (`uninstall.exe /S` for no questions) removes the programs, the
Start menu entry, the `paceremote://` link handler, the service or sign-in task,
the firewall rules, the Ctrl+Alt+Del policy and Pace Remote's display driver if
it was added, puts a service's key back in your folder, and asks whether to
delete your data folder. Apart from those, Pace Remote writes nothing to the
registry. The [ViGEmBus](https://github.com/nefarius/ViGEmBus) driver is yours
to remove if nothing else uses it.

## macOS

Dragging the app to the Trash removes the programs and nothing else, so stop
sharing first. If the app is already in the Trash:

```sh
launchctl bootout gui/$(id -u)/pace-host; rm ~/Library/LaunchAgents/pace-host.plist
```

| What macOS keeps | How to remove it |
|---|---|
| `.pace-remote-previous` beside the app, after an update | `rm -rf /Applications/.pace-remote-previous /Applications/.pace-remote-staging` |
| Screen Recording and Accessibility entries | System Settings, Privacy & Security: select it and press − |
| The firewall's entries | System Settings, Network, Firewall, Options |
| Permission to control Terminal | `tccutil reset AppleEvents com.paceremote.pace-remote` |
| Pace Remote Microphone, if an administrator added it | `sudo pace share microphone off`, before the app goes to the Trash |
| The development signing certificate, if you made one | `scripts/mac-dev-sign.sh --remove` |
