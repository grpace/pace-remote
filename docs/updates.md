# Updates

Each device updates itself, with `pace update` or **Update Now** in the
app's Settings, under About.

**What has been run.** Each path has run once, from test builds and a local
server, on Linux, in a Windows virtual machine and on an M1 Pro.

```sh
pace update --check       # what would happen; changes nothing
pace update               # update now
pace update --rollback    # back to the version before the last update
pace update --auto notify                  # check by itself, and say when there is one
pace update --auto on --window 02:00-05:00   # check and install, in those hours
pace update --auto off                     # the default: only when asked
```

## Channels

- **nightly:** built from `main` by the release workflow when `main` has
  changed since the last one. The nightly schedule is off during early
  releases, so a nightly is started by hand for now.
- **stable:** tagged releases, signed with a key that never leaves the
  maintainer's machine. Its `stable.json` also names
  each `.deb` and `.rpm`, under its own file name, so that the apt and dnf
  repositories, the Homebrew cask (and the planned AUR package) can check
  every file they carry against it: they feed nothing the signed manifest
  does not name (packaging/README.md,
  "Release Channels").

A device follows the channel its build came from (stable for a build from
source).

## Who Updates What

| Installed from | Updated by |
|---|---|
| The Linux AppImage | Itself. The new file takes the old one's place, under the same name, and the old one is kept in a hidden `.pace-remote-previous` beside it |
| A folder unpacked from the AppImage, or a build from source | Itself, from the release's AppImage |
| The Windows installer | Itself. Only an administrator can write to its folder, so `pace update` needs an administrator's prompt, and the app asks for approval. The version in Windows' list of apps follows it. A sign-in task that runs from another folder is updated too |
| An `.rpm` or a `.deb` | The package manager: install the newer package. `pace update --check` still says when there is one |
| The Mac app | Itself, the whole app at once, with the old one kept for a rollback |

A **system service** (the one that starts with the computer, before anyone signs
in) runs a copy of its own that only an administrator can change. See
[The System Service](#the-system-service).

On a Mac, the released app is signed with a Developer ID, so an update
replaces it in place and macOS keeps its Screen Recording and Accessibility
permissions. A build from source is signed ad hoc and loses them when it is
replaced, and says so first
([macOS](macos.md#a-new-build-loses-the-permissions)).

## What Is Checked

Nothing is installed unless every one of these holds, and each refusal says
which failed:

1. The manifest (the channel's list of what to download) is **signed by a key
   compiled into the running program**. No file, setting or environment
   variable can add a key, and the nightly key signs nightlies only.
2. It is **for this device's channel**, with a build for **this platform**.
3. It has **not expired**, and was **not signed before the newest one this
   device has read**. The dates are signed with the rest, so an old manifest
   served again cannot hide a newer release, or say "up to date" for ever.
4. Its version is **newer than the one running**. An update never goes back.
5. The download is **https** and matches the manifest's **size and SHA-256**.
6. The archive holds all four programs, as plain files at its top level
   (and `pace-tailnet`, the built-in Tailscale, when the release was built
   with it).

A manifest counts for 30 days on the nightly channel and 180 on stable. A channel
with nothing new signs its manifest again before then, with `pace-release renew`.

A Mac's disk image is also attached read-only, and the app in it must be whole
with a signature that verifies. The released app is signed with a
Developer ID, so only the same signer can replace it.

## What Happens, and When It Fails

1. The archive is downloaded, checked and unpacked beside the programs.
2. The current programs are kept in `.pace-remote-previous`, and the new ones
   put in place.
3. If the host runs as a service, it is restarted, and the update waits up to
   **a minute** for the new version to come up and stay up 10 seconds. The
   restart ends open sessions. **It does not end kept shells.**
4. If it does not come up, **the previous version is put back** and the
   service restarted on it. The reason is shown by `pace update --check` and
   `pace doctor`.
5. For **ten minutes** after it came up, the new version is on trial, which
   covers what a first minute does not reach: reconnecting to the tailnet, and
   the first viewer. If its host stops by itself in that time, the previous
   version is put back and started. A host that was asked to stop, or a desktop
   session that changed, does not count.

If the update stops in the middle of step 2, in a power cut say, the next start
of `pace-host` puts the previous version back whole. On a Mac, the old and new
app trade places in one step, so Applications never goes without one. If the
host is not a service, stop `pace share now` and run it again for the new
version.

## Updating on Its Own

Off by default: until it is told otherwise a computer's host reads no manifest
by itself and installs nothing. Each computer is set on its own, in **Settings**,
under About, or with `pace update --auto`:

| Setting | What it does |
|---|---|
| **Off** | Nothing, until someone asks |
| **Tell Me** (`notify`) | Reads the manifest every six hours while the host runs, and `pace update --check` and `pace doctor` say what it found |
| **Install** (`on`) | The same, and installs inside the window (`--window 02:00-05:00`, this computer's time; any time without one) |

A version that was installed and did not stay is not tried again by itself. An
update that would need an administrator's approval is left for a person, since
nobody is there to answer the prompt, and so is a Mac build signed ad hoc
(from source), which would lose its permissions.

## The System Service

Updating the copy you run also has to reach the copy the service runs:

| | Where the service's copy is | What an update does |
|---|---|---|
| Windows | `C:\Program Files\Pace Remote` | Asks once for an administrator (User Account Control) |
| macOS | `/Library/Application Support/Pace Remote/bin` | Asks once for an administrator (macOS' own dialog) |
| Linux | `/usr/bin`, from the `.rpm` or `.deb` | Leaves it to the package manager, whose upgrade restarts the service |

1. Your own copy is updated first.
2. With your approval, **the service's own program updates itself**. It downloads
   the release and makes every check above with the keys compiled into it, so
   nothing from a folder your account can write is run or copied as an
   administrator.
3. It restarts the service (on a Mac, its helpers too) and waits for the new
   version. If that version does not come up, the service's copy goes back to the
   previous one.

**If the service cannot be reached** (the prompt is declined, or nobody is at the
screen to answer it), your own copy stays updated and is not rolled back. The update
says which version the service still runs and the command that updates it:

```sh
sudo "/Library/Application Support/Pace Remote/bin/pace-host" update    # macOS
```

On Windows, run `"C:\Program Files\Pace Remote\pace-host.exe" update` from a
command prompt opened with Run as administrator. Running `pace update` again, or
**Update Now** in the app, asks again.

## Rolling Back

`pace update --rollback` puts back the version the last update replaced and
waits for it to come up. It works once, for that one version, from a copy kept
on this device. A system service's own copy is rolled back on its own, by running
the same command from that copy as an administrator.

## In the App

Settings, About shows the version and channel, what the channel offers, the
last update, **Check for Updates**, **Update Now** and **Update on Its Own**
(Off, Tell Me, Install; the window is set with `pace update --auto on --window`). While Settings is
open the app reads the channel's manifest, at most once an hour, to show what it offers; it installs
nothing unless someone presses Update Now or the computer is set to Install. The open app keeps
running the old version until it is started again. A computer on an older
version than the app says "update available" on its card: update it there.

## The Android App

An Android copy installed from its APK reads its channel's manifest when the
app starts, at most every six hours, by the same rules (`pace_update::decide`,
platform `android`), and shows a notice linking to the release page when a newer
version is out. It installs nothing. A copy from Google Play never checks
([android.md](android.md#install)).

## Planned

- The phone apps updating through their stores.
