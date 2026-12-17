# Packaging

## For Humans

Packaging is the step between working code and something a person can
install: one file per system that puts the programs in the right places
and can take them all away again. This page says what each file is, how it
is built and why it is built that way.

Every system has its own kind: an `.rpm` for Fedora, a `.deb` for Debian
and Ubuntu, an AppImage (a single file that runs as it is) for other Linux
systems, an installer for Windows, a disk image for a Mac and an `.apk`
for Android. Each one carries what Pace Remote needs to run or, on Linux,
names what the system should install beside it. One piece is always left
out: Cisco's video encoder, whose license holds only when your own
computer downloads it from Cisco. The Mac app is signed with a Developer
ID and notarized by Apple, and the Android APK is signed with the
project's own key; the Windows installer is not signed yet.

One command builds each file. For the Linux files, another proves it: it
installs the file on a clean system, tries the programs, removes it, and
fails if anything is left behind.

---

One command builds each file:

```sh
scripts/package.sh rpm      --in fedora:45       # Fedora
scripts/package.sh deb      --in debian:13       # Debian 13
scripts/package.sh deb      --in ubuntu:26.04    # Ubuntu 26.04
scripts/package.sh appimage --in ubuntu:22.04    # every other Linux: one file to run
scripts/package.sh windows                       # the Windows installer, from Linux
scripts/package.sh macos                         # the Mac app in a disk image, on a Mac
```

Everything lands in `target/package/`. `--in IMAGE` builds inside a container
of that image (podman or docker, no root needed), which sees the checkout at
`/pace-remote` wherever it is out here, so a checkout whose path has a space
builds too. Without `--in`, the AppImage needs a checkout path without a
space (the C libraries' build tools split one) and says so before it starts.
`scripts/package.sh --help` has the rest, and the release workflow runs the
same commands.

For an ARM computer (a Raspberry Pi 5, an Ampere server, a Snapdragon
laptop running Linux), add `--arch aarch64`; for an Intel Mac, `--arch
x86_64` on a Mac:

```sh
scripts/package.sh rpm      --arch aarch64 --in fedora:45
scripts/package.sh deb      --arch aarch64 --in debian:13
scripts/package.sh appimage --arch aarch64 --in ubuntu:22.04
scripts/package.sh macos    --arch x86_64
```

On an x86_64 machine these cross-compile: no emulator, no ARM computer
([Other Processors](#other-processors) says how).

To prove a Linux package, install it somewhere that is not your device:

```sh
scripts/package.sh check target/package/pace-remote-0.1.0-fedora45-x86_64.rpm --in fedora:45
```

This installs it in a clean container, checks its files and libraries, runs each
program and `pace doctor`, turns sharing on, removes the package, and fails if
anything is left outside the person's data folder.

## What Is Built

| File | For | Installs with | Updated by |
|---|---|---|---|
| `pace-remote-…-fedora45-x86_64.rpm`, `…-aarch64.rpm` | Fedora 45 | `sudo dnf install ./file.rpm` | A newer `.rpm` |
| `pace-remote-…-debian13-amd64.deb`, `…-ubuntu26.04-amd64.deb`, and each `…-arm64.deb` | Debian 13, Ubuntu 26.04 | `sudo apt install ./file.deb` | A newer `.deb` |
| `pace-remote-…-linux-x86_64.AppImage`, `…-linux-aarch64.AppImage` | Any other Linux with glibc 2.35 or newer | `chmod +x` and run it | Itself |
| `pace-remote-…-windows-x86_64-setup.exe` | Windows 11 | A double click | Itself |
| `pace-remote-…-macos-arm64.dmg` | A Mac with Apple silicon, macOS 13 or newer | Dragging the app to Applications | Itself |
| `pace-remote-…-macos-x86_64.dmg` | An Intel Mac, macOS 13 or newer | Dragging the app to Applications | Itself |
| `pace-remote-…-android.apk` | Android 8.0 or newer | Opening it, once installing from the browser is allowed | A newer APK; the app says when there is one |

Every desktop file holds the same four programs: `pace-remote` (the app),
`pace`, and the two engines they start, `pace-host` and `pace-viewer`. Beside
them goes `pace-tailnet`, the Tailscale built into Pace Remote
([go/tailnet](../go/tailnet/README.md)); the APK carries the same node as a
library, `tailnet.aar`.

The Linux files also carry what software centers (GNOME Software, KDE
Discover) show for the app: `packaging/linux/com.paceremote.app.metainfo.xml`,
installed as `/usr/share/metainfo/com.paceremote.app.metainfo.xml` with the
version and the commit's date filled in. `scripts/package.sh check` validates
it with the system's own `appstreamcli`, and `scripts/ci.sh` validates the
file itself.

- **How it is built.** `pace-tailnet` is one static program, built with Go
  at the version `go/tailnet/go.mod` names (`scripts/build-tailnet.sh`).
  With `--in` it is built once on this machine, outside the container, and
  copied in. The release workflow sets up Go in every job instead, inside
  the container for the Linux packages, as it does Rust. The APK's library
  also needs gomobile and gobind: `scripts/build-tailnet.sh tools` installs
  the versions `go.mod` pins.
- **A release always carries it.** `PACE_CHANNEL`, which the release
  workflow sets, makes `scripts/package.sh` and `scripts/build-android.sh`
  release builds: they stop, before the long build, when the Tailscale
  cannot be built, and say why.
- **A developer's build goes on without it.** With no `PACE_CHANNEL` and no
  Go, the package or the app is made without it and the script says so;
  the programs then use the Tailscale app, the local network or an open
  port.

Six of them were made as a nightly release build with it, the way the
workflow makes them: the `.rpm` (Go inside the `fedora:45` container), the Ubuntu
26.04 `.deb` and the AppImage (with `--in`), the Windows installer and its
update archive, the Mac app and the APK. Without Go each one stopped with
the message above
([verification](../docs/verification.md#a-published-release)).

## Where the Pieces Are

| Path | What |
|---|---|
| `scripts/package.sh` | The one entry: options, the container, the `.rpm` and the `.deb` |
| `scripts/reproduce.sh` | Builds a Linux package twice, or once against a published one, and compares ([below](#reproducible-builds)) |
| `packaging/appimage.sh`, `windows.sh`, `macos.sh` | The other three |
| `packaging/libs.sh` | SDL3 and FFmpeg built from their releases |
| `packaging/cross.sh` | A Linux file for another processor: the other system's libraries and the cross compiler ([Other Processors](#other-processors)) |
| `packaging/linux/AppRun` | What the AppImage runs: picks one of the four programs |
| `crates/pace-update/src/bin/pace-release.rs` (`appimage`) | Packs the AppImage |
| `crates/pace-update/src/appimage.rs` | How a program knows it runs from an AppImage |
| `crates/pace-cli/src/launcher.rs` | Add to Launcher |
| `packaging/linux/pace-remote.spec` | The `.rpm` |
| `packaging/linux/com.paceremote.host.desktop` | The host's own desktop entry, hidden from menus: the name the desktop portal's dialog shows (the host registers as `com.paceremote.host`), and the KDE Plasma Wayland interfaces it may use (`X-KDE-Wayland-Interfaces`; [docs/linux.md](../docs/linux.md)) |
| `packaging/linux/after-install.sh`, `before-remove.sh` | What both native packages run as root. What touches a home folder runs as that person |
| `packaging/linux/60-pace-remote-controllers.rules` | Gives the person at the computer the hidraw and motion nodes of a DualShock 4 a host made, and keeps a controller's touchpad off the desktop's pointer. It matches only devices a host made: `/dev/uinput` and `/dev/uhid` themselves are given only after `sudo pace share controllers on` ([docs/linux.md](../docs/linux.md#game-controllers)) |
| `packaging/linux/system/` | The system service's units and account |
| `packaging/linux/check.sh`, `check-appimage.sh` | The install, use and removal check |
| `packaging/linux/emulated.sh` | Runs that check for another processor under qemu-user, registered in the container alone |
| `packaging/windows/pace-remote.nsi`, `welcome.bmp` | The Windows installer and uninstaller (NSIS), and its welcome page's picture |
| `packaging/windows/driver/` | The optional Windows display driver ([its README](windows/driver/README.md)), built by `scripts/build-windows-driver.sh` |
| `packaging/macos/Info.plist`, `entitlements.plist` | The Mac app's description, and what its Developer ID signature asks for |
| `packaging/macos/keychain-entitlements.plist` | What the app and `pace` ask for instead when a provisioning profile is given: a Keychain group of their own, for the fleet's key |
| `packaging/macos/Host-Info.plist`, `host-entitlements.plist` | The same for the host's helper app inside it (`Contents/Helpers/Pace Remote Host.app`) |
| `packaging/channels/` | What feeds the release channels below: `linux-repos.py` (the apt and dnf repository), `aur.sh` (the AUR's `PKGBUILD`), `homebrew.sh` (the cask) |
| `.github/workflows/release.yml`, `channels.yml` | The release workflow, and what it starts once a stable release is published |

The desktop entry is `crates/pace-app/assets/pace-remote.desktop`, and every
icon comes from `brand/icon/`.

## The Decisions

### What Is Bundled

- **SDL3** (zlib) is bundled on Windows, in the Mac app and in the AppImage. The
  `.rpm` and `.deb` depend on the distribution's package.
- **FFmpeg** is bundled only as an LGPL build, as separate libraries a person can
  replace.
  - **Every package that carries it** has `libavcodec` and `libavutil` built here
    (`build_ffmpeg` in `packaging/libs.sh`): the H.264, HEVC and AV1 decoders,
    the system's GPU decoding and dav1d, and nothing else. On Linux, libva and
    libdrm are linked statically, because a new libva loads an older system's
    drivers and the reverse fails. Windows' is cross-compiled with clang-cl
    against the SDK cargo-xwin downloads (`scripts/fetch-windows-deps.sh`), with
    Direct3D 11 and Vulkan decoding.
  - **dav1d** (BSD-2-Clause, VideoLAN's AV1 decoder) is built from its release
    as a static library inside `libavcodec` (`build_dav1d`), so a viewer whose
    GPU has no AV1 still decodes it on the CPU. FFmpeg's own AV1 decoder works
    only through a GPU. The viewer offers AV1 decoded this way last, and outside
    `codecs_hw`, so a host sends it only when nothing decoded on a GPU is in
    common or when it is the codec the person chose.
  - **Built again when the recipe changes.** A build kept from an earlier run
    (`target/package/build/…/libs`, `.deps/windows/ffmpeg`) is used again only
    while its `ffmpeg-recipe.txt` names the FFmpeg and dav1d versions
    `packaging/libs.sh` names.
  - **What it needs:** nasm, meson, ninja and pkg-config beside the compiler
    (`--deps` installs them in a container; Homebrew has them for the Mac).
  - **Never copied:** Homebrew's FFmpeg and most distributions' are GPL builds.
  - **The check.** Every bundling step runs `refuse_ffmpeg`, which reads the
    library's configuration line and refuses `--enable-gpl`, `--enable-nonfree`
    and `--enable-libopenh264`, with no exception.
- **Cisco's OpenH264 is never in any package.** Its patent license holds only when
  the person's own computer downloads it from Cisco. So the `.rpm` requires
  Fedora's `openh264` (served by Cisco), the `.deb`s recommend
  `libopenh264-cisco8`, and everywhere else `pace share openh264 install`
  downloads it and checks a hash compiled into the program. Install scripts
  download nothing themselves.
- **A library Cisco did not distribute is never loaded**
  ([the rule](../docs/linux.md#which-openh264-library-the-host-loads)).
- **Every download is pinned.** Each archive a build fetches (SDL3, FFmpeg,
  dav1d, libdrm, libva, the Vulkan and NVIDIA headers, SDL3's Visual C++ package, the
  AppImage runtime) is named in `packaging/libs.sh` or `packaging/appimage.sh`
  with its SHA-256, checked each time it is used, a copy kept from an earlier
  build included, before anything unpacks or builds it. The two header
  projects publish no release files, so each is taken as the archive of the
  commit its tag names. A newer version is taken on purpose: its version and
  hash change together (a version set in the environment, such as
  `SDL_VERSION`, needs its hash beside it, `SDL_SHA256`). Fedora packages
  unpacked without root (`nasm`, `nsis`) are checked with `rpm -K` against the
  system's keys first.
- **NVIDIA's libraries** are the driver's, and the host opens them when present.
- **The programs are stripped of their line tables** and keep their symbol tables,
  so a crash report still names its functions.
- **Every package and both phone apps carry `THIRD_PARTY_NOTICES.md`**
  (`scripts/notices.sh`): the Rust crates, the Go modules of the built-in
  Tailscale and the Android app's libraries, each with its license. The phone
  apps show it under **Settings**, **About**, **Acknowledgements**.

### Who Updates What

`pace update` replaces the programs in the folder they run from, after checking
a signed manifest ([updates](../docs/updates.md)). The `.rpm` and `.deb` know the
package manager owns `/usr/bin` (`PACE_PACKAGE`, compiled in), so they report a
newer version and change nothing; the apt and dnf repository below updates them.
The Mac app replaces itself whole, never file by file, which would break its
signature.

### Reproducible Builds

The Linux packages are reproducible: the same commit builds the same bytes,
whoever builds it, in whatever folder, on whatever day. So a nightly need not
be taken on trust of GitHub Actions: anyone can build it again and compare.

```sh
scripts/reproduce.sh rpm      --in fedora:45     # builds it twice, in two folders, and compares
scripts/reproduce.sh deb      --in debian:13
scripts/reproduce.sh appimage --in ubuntu:22.04
```

What makes them so, in `scripts/package.sh`:

- **No path of the build machine.** In a container (`--in`) the checkout
  is mounted at `/pace-remote`, so the build itself never sees where it is
  out here, even a path with a space. Rust's and the C code's paths name the
  checkout `/pace-remote` and the crate sources `/cargo`
  (`--remap-path-prefix`, `-ffile-prefix-map`), so nothing a program
  carries (panic messages, the line tables, and the linker's build ID,
  computed over them before they are stripped) depends on where it was
  built. The AppImage's SDL3, libdrm, libva and FFmpeg are built the same
  way, and FFmpeg's configure line, which it keeps, names `/pace-remote` too.
  libva is told where the system keeps its VA-API drivers and `libva.conf`,
  rather than defaulting to folders under the build's own.
- **No clock and no host name.** Every date is the last commit's
  (`SOURCE_DATE_EPOCH`): the files inside each package, the `.rpm`'s build
  time, the `.deb`'s archive, the AppImage's SquashFS. The `.rpm`'s build
  host is `reproducible`.
- **Stable order and modes.** Each folder gets mode 755 whatever the umask,
  and the `.deb`'s `Installed-Size` counts the files, not the build
  machine's disk blocks.

**Where it is checked.** The release workflow's `linux-reproduce` job builds
each Linux package again from the same commit, on another runner and in
another folder, and compares it byte for byte with the one the build job
made (`scripts/reproduce.sh --against`). Nothing is published unless they
are the same.

**Checking a nightly yourself.** The nightly's notes name its version, commit
and Rust release. Build that commit with them and compare with the published
file, in the image the workflow names in `.github/workflows/release.yml` (by
digest):

```sh
git clone https://github.com/grpace/pace-remote && cd pace-remote
git checkout COMMIT
gh release download nightly --pattern '*-fedora45-x86_64.rpm'
PACE_VERSION=VERSION PACE_CHANNEL=nightly PACE_COMMIT=COMMIT RUSTUP_TOOLCHAIN=RUST \
  scripts/reproduce.sh rpm --in fedora:45@sha256:… --against pace-remote-nightly-fedora45-x86_64.rpm
```

It prints both SHA-256s and says whether they are the same; when they are
not, it lists the files inside that differ (and diffoscope, if installed,
says how). The build also needs Go at the version `go/tailnet/go.mod` names,
for `pace-tailnet`. What stays outside the check: the `.rpm` and `.deb` are
built with the distribution's compiler and against its SDL3 and FFmpeg
headers as they were that day, so a later rebuild matches only while the
image's packages have not changed in a way that reaches the programs.

What has run: `scripts/reproduce.sh` for the Fedora 45 `.rpm`, the Debian 13
`.deb` and the AppImage, each built twice in containers from two copies of the
checkout at different paths: the two `.rpm`s, the two `.deb`s and the two
AppImages were each the same bytes. The x86_64 AppImage built from a checkout
whose path has a space was the same bytes as one built from a path without,
and the Fedora 45 `.rpm` and Debian 13 `.deb` built from that checkout too.
The Ubuntu 26.04 `.deb` is made the same way and was not built twice here. The workflow's `linux-reproduce` job has not
run ([verification](../docs/verification.md#a-published-release)).

The Windows installer and the Mac app are not reproducible yet.

### The Service

No package starts a host. A computer shares once it is in a fleet, and the app
does both, because a host started before joining would hold the port joining
needs.

- **Linux:** the unit is the person's own file. On upgrade the packages restart a
  running host. On removal they end each person's kept shells and stop the host,
  so a removed program does not go on sharing a screen.
- **Linux, the system service:** the `.rpm` and `.deb` carry its units, and none
  runs until `pace share on --system` writes the one file they wait on. **The
  AppImage cannot be this service:** what starts with the computer must be a
  program only root can change.
- **Windows:** the installer records which way sharing should start, in the file
  `start-as-service` beside the programs.
- **macOS:** the launch agent names the host inside the app. The host is a helper
  app of its own there (`Contents/Helpers/Pace Remote Host.app`,
  `com.paceremote.host`), because the entitlements Apple grants per app
  (virtual game controllers, lasting screen recording) come in a provisioning
  profile, which only a bundle can carry; `Contents/MacOS/pace-host` links to
  it, so everything finds the host where it always did. The system service runs
  only from a copy in `/Library/Application Support/Pace Remote/bin`, which only
  root can change; that copy is the program alone, so once the managed
  entitlements exist it has to become a copy of the helper app.
  **Pace Remote Microphone** is not a file in the bundle: `pace-host` carries
  the audio plug-in's program (built with it, `crates/pace-host/build.rs`),
  and `sudo pace share microphone on` writes the bundle into
  `/Library/Audio/Plug-Ins/HAL` with that Mac's key hashes in its Info.plist
  and signs it there, ad hoc, with the system's `codesign`. So it is the same
  from a disk image and from source, and a Developer ID never signs it: a
  bundle made for one Mac cannot carry a signature made elsewhere
  ([macos.md](../docs/macos.md#a-viewers-microphone)).

### Signatures

The Mac app in a release is signed with the project's Developer ID and
notarized by Apple. Windows has no code-signing certificate yet, so its
installer is unsigned. `packaging/macos.sh` signs and notarizes when given an
identity
(`PACE_SIGN_IDENTITY`, `PACE_NOTARY_PROFILE`): the libraries and programs, the
host's helper app with its own entitlements, then the app, whose entitlements
ask for the microphone and for Apple Events (**Open in System Terminal** drives
Terminal through `osascript`). The release
workflow's macOS job does this when its secrets are set (`MACOS_CERTIFICATE`,
`MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGN_IDENTITY`, and for notarizing an App
Store Connect API key or an Apple ID; the job lists them), and says in its log
which it lacks. A stable draft requires the Developer ID, the Keychain
profile and notarization for both architectures. The job validates each
stapled ticket and disk image signature before upload. It builds the app first with no secret in reach, then imports
the certificate in one step that packs and signs the built programs again
(`scripts/package.sh macos --no-build`) and deletes the keychain as it ends.
That is how 0.1.0's two disk images were signed and notarized. A build from
source, with no identity given, is signed ad hoc. Updates do not depend on any
of these:
they are trusted through the Ed25519 signature on their manifest.

**The fleet's key and the Mac's signature.** A Mac keeps the fleet's root key in
its Keychain, behind Touch ID, only for a program the Keychain can tell from
every other: one signed with an application identifier and a keychain group,
which macOS lets a program claim only when a provisioning profile grants them
([security](../docs/security.md#the-person-before-the-root-key-signs)). Given

    PACE_PROVISION_PROFILE=<a Developer ID provisioning profile for the
                            application identifier com.paceremote.pace-remote>

beside `PACE_SIGN_IDENTITY`, `packaging/macos.sh` puts the profile in the bundle
and signs the app and `pace`, the two programs that sign for the fleet, with
`packaging/macos/keychain-entitlements.plist`: the application identifier, the
team, and one keychain group, and no leave to load a library someone else
signed. The viewer, the host and the Tailscale node are signed without it, so
none of them can read the key. `pace` is not the bundle's own program, and
macOS may not let the bundle's profile speak for it: the script starts it
once, and if it does not start, signs it without the Keychain entitlements
and says so (changes to the fleet are then made in the app on that Mac). The
release workflow takes the profile as the secret `MACOS_PROVISION_PROFILE`.
Without a profile nothing changes: the app is signed as before, and the
fleet's key waits for a passphrase. The released app carries the profile; the
fleet key in the Keychain behind Touch ID is built, and has not yet run on a
Mac.

The Windows installer carries the optional display driver unsigned and does not
install it. When a person turns it on, their own PC signs it for that one
install ([docs/windows.md](../docs/windows.md#add-screens-on-this-computer)).
Releases carry it. `scripts/package.sh windows --no-driver` leaves it out of a
build, and its [README](windows/driver/README.md#the-kit-and-its-terms) records
the driver kit's terms.

### Android

Every native library in the APK and the bundle is aligned for 16 KB memory
pages, as Google Play requires, and both carry arm64-v8a and x86_64 only
([docs/phone-apps.md](../docs/phone-apps.md#build-and-run)).

The release page offers an APK (`scripts/build-android.sh apk`), built by the
release workflow's `android` job for stable and nightly releases when its
secrets are set (`ANDROID_APP_KEYSTORE`, base64, with
`ANDROID_APP_KEYSTORE_PASSWORD`, `ANDROID_APP_KEY_ALIAS` and
`ANDROID_APP_KEY_PASSWORD`); without them a nightly skips the APK and a stable release stops. The job
checks the APK against the app signing certificate so it can update an
installed copy. It
builds the APK unsigned (`PACE_ANDROID_UNSIGNED=1`) and signs it with
`apksigner` in a step of its own, the only one the keystore is written out for.
A release build is never signed with the debug key: without its key, Gradle
stops unless told how to sign it (`scripts/build-android.sh` tells it to use the
debug key for a developer's build, and says so).

**One app signing key.** The APK is signed with the app signing key, and the
same key is given to Google Play App Signing when the app is enrolled (Play
Console's "use a key exported from Android Studio or a keystore" option),
rather than one Play generates. A Play install and an APK install then carry
the same signature and update each other; with two keys a person would have to
uninstall, losing the device's key, to move between them. The store's bundle is
signed with a separate upload key. The maintainer makes the app signing key
offline and keeps it out of the repository; its certificate's SHA-256 goes in
each release's notes.

**Version codes.** The workflow derives `versionCode` from the version
(major × 1,000,000 + minor × 10,000 + patch × 100), and a nightly one less than
the stable release it leads to, so each update installs over the one before.
Moving from a stable release back to an older nightly needs an uninstall.

**Updates.** The APK doesn't update itself. The manifest the workflow signs
names it (`android`), and the app shows a notice with a link to the release
page when its channel offers a newer version (docs/android.md, "Install").

### Release Channels

Set up once, then fed by `.github/workflows/channels.yml` each time a stable
release is published (a draft from `release.yml`, published once `stable.json`
is signed). Nightlies never reach them. First the release's `stable.json` must
verify with the stable key built into the programs (`pace-release verify`), and
each file a job downloads must be named in it with the same size and SHA-256
(`packaging/channels/check-assets.py`): sign it with the `.deb` and `.rpm` files
too, each under its own file name as the platform. Each job needs one secret,
kept in a GitHub environment of its own (`channels-repository`, `channels-aur`,
`channels-homebrew`, `channels-site`), and says in its log when it is missing:

| Channel | What the job does | Secret |
|---|---|---|
| apt and dnf | Downloads the release's `.deb` and `.rpm`, signs and indexes them with `packaging/channels/linux-repos.py`, and publishes the folder with GitHub Pages, at `https://grpace.github.io/pace-remote`: `apt/` (one suite per system, `debian13`, `ubuntu26.04`), `rpm/fedora/<release>/`, `pace-remote.repo` and the key, `pace-remote.asc` | `REPO_GPG_PRIVATE_KEY`: the repository's signing key, armored, with no passphrase |
| AUR (planned: the account is not set up yet) | Writes `pace-remote-bin`'s `PKGBUILD` and `.SRCINFO` with `packaging/channels/aur.sh` (the AppImage's programs unpacked into `/opt/pace-remote`) and pushes them | `AUR_SSH_KEY`: the AUR account's private SSH key |
| Homebrew | Writes `Casks/pace-remote.rb` with `packaging/channels/homebrew.sh` and pushes it to `grpace/homebrew-tap` | `HOMEBREW_TAP_DEPLOY_KEY`: a deploy key that may push to that repository alone |
| The site | Runs the site's `scripts/sync-release.py` in `grpace/pace-remote-site`, which points its version and each download link (`https://remote.greg.tech/download/<name>`: `windows`, `mac`, `mac-intel`, `fedora`, `ubuntu`, `debian`, `appimage`, `android`, each Linux one with `-arm` too) at the release, and pushes it, which deploys the site | `SITE_DEPLOY_KEY`: a deploy key that may push to that repository alone |

The apt and dnf repository is live, at the address above, and holds the newest
stable release only. The Homebrew cask is live too, in `grpace/homebrew-tap`,
and so are the site's download links, which always open the newest stable
release's file.
The AUR package is planned: its job is written and waits for its account.

**Every release's repository, as a file.** `release.yml` also makes the
repository from each run's own `.deb` and `.rpm`, nightly or stable, and keeps
it as the run's artifact `repository-linux`, published nowhere: the folder
above, ready to serve, its `pace-remote.repo` and
`apt/pace-remote-<system>.sources` naming the address in the repository
variable `PACE_REPO_URL`. It is signed with `REPO_GPG_PRIVATE_KEY` from the
`release-repository` environment, and without it made unsigned, which the job
says. A nightly one is named `pace-remote-nightly`, so it can sit beside the
stable one. A person adds it once:

```sh
# Fedora
sudo dnf config-manager addrepo --from-repofile=URL/pace-remote.repo
sudo dnf install pace-remote
# Debian 13 (or ubuntu26.04 in place of debian13)
sudo curl -o /etc/apt/keyrings/pace-remote.asc URL/pace-remote.asc
sudo curl -o /etc/apt/sources.list.d/pace-remote.sources URL/apt/pace-remote-debian13.sources
sudo apt update && sudo apt install pace-remote
```

and `dnf upgrade` or `apt upgrade` brings each newer release. Each script also
runs on its own against any folder, to see what it writes:

```sh
packaging/channels/linux-repos.py --packages target/package --out target/repo --url URL --key KEYID
packaging/channels/aur.sh 0.1.0 pace-remote-0.1.0-linux-x86_64.AppImage /tmp/aur
packaging/channels/homebrew.sh 0.1.0 pace-remote-0.1.0-macos-arm64.dmg /tmp/tap
```

What has run: each script against a throwaway folder, with packages of an
earlier build and a throwaway key. Fedora's dnf and Ubuntu's apt read the
signed repository and offered the package; `makepkg` built the AUR package in
Arch, and its `.SRCINFO` matched `makepkg --printsrcinfo`. Then
`linux-repos.py` against freshly built packages with a throwaway Ed25519 key,
served as `file://` in throwaway containers: Fedora 45 installed the `.rpm`
with `gpgcheck` and `repo_gpgcheck` on, and Debian 13 the `.deb` through the
`.sources` file and the key; with the repository made again from a newer
build, `dnf upgrade` and `apt upgrade` each moved the package from 0.1.0 to
0.1.1. The workflows themselves are checked with actionlint, run as a tool
(`go run github.com/rhysd/actionlint/cmd/actionlint@v1.7.7`), and have not
run.

The nightly schedule in `release.yml` is kept off during early releases, so a
nightly is started by hand (`workflow_dispatch`) when one is wanted.

### The AppImage

- **Four programs, one file.** `AppRun` runs the one named first
  (`Pace-Remote.AppImage pace doctor`), or the one whose name the file was started
  by, and the app otherwise.
- **It mounts somewhere new at every run,** so whatever must start a program later
  names the AppImage file instead (`pace_update::appimage::Lasting`): the systemd
  unit, the ssh_config, the terminal the app opens, and the launcher entry.
- **Moved or deleted.** The launcher entry has `TryExec` and the service's unit has
  `ConditionPathExists`, so neither loops. Opened from its new place, **Point It
  Here** rewrites them.
- **No FUSE:** `--appimage-extract` once makes a folder of the programs, which also
  lets a person replace the bundled FFmpeg or SDL3, as the LGPL asks.
- **Updates** use the project's own signed manifest, not AppImage's zsync, so
  there is one thing to trust.
- **What builds it.** `scripts/package.sh appimage` compiles on Ubuntu 22.04
  (glibc 2.35). `pace-release appimage` writes the runtime and a SquashFS image
  with the `backhand` crate (MIT or Apache-2.0). The runtime is
  [AppImage/type2-runtime](https://github.com/AppImage/type2-runtime) (MIT),
  checked against a SHA-256 in `packaging/appimage.sh`, as everything a release
  build downloads is (`fetch` in `packaging/libs.sh`). No appimagetool, linuxdeploy
  or mksquashfs is used, so nothing under the GPL is involved.

### Other Processors

Every Linux file is also made for 64-bit ARM (aarch64), and the Mac app
for Intel. The programs are the same source; what differs is how they are
compiled.

- **On an x86_64 machine, the ARM files are cross-compiled, never
  emulated** (`packaging/cross.sh`). Inside the container of the system
  the file is for, Rust and C are compiled for aarch64 and linked against
  that system's own aarch64 libraries, so the file names the same SDL3,
  FFmpeg and C library as one made on an ARM computer. Debian and Ubuntu
  install those with apt's multiarch (`libsdl3-dev:arm64` beside the
  system's own) and compile with Debian's cross compiler,
  `crossbuild-essential-arm64`; Ubuntu keeps ARM in its second archive,
  `ports.ubuntu.com`. Fedora has no multiarch, so its aarch64 packages are
  unpacked into a root folder of their own (`dnf --forcearch`, kept under
  `target/package/sysroot/`) and compiled against with clang and lld. The
  AppImage builds SDL3, FFmpeg, libdrm and libva for aarch64 the same way,
  with cmake, configure and meson told the processor.
- **The release workflow builds them natively instead,** on GitHub's ARM
  runners (`ubuntu-24.04-arm`): the same command without `--arch`, in the
  same pinned containers, which are multi-platform. There the tests and the
  package check run as they do on x86_64.
- **Checking one here.** `scripts/package.sh check FILE --in IMAGE` sees the
  processor in the file's name and runs the check in that processor's
  build of IMAGE, under qemu-user. Where the system has registered no
  emulator for it, a static `qemu-aarch64` on the PATH or named by
  `QEMU_USER` is registered inside that container alone
  (`packaging/linux/emulated.sh`, with the binfmt_misc a kernel since 6.7
  gives each container), so nothing about this machine changes. Debian's
  `qemu-user-static` package holds one; `apt-get download` it in a
  container and unpack it with `dpkg-deb -x` to use it without installing
  anything.
- **OpenH264** on ARM is Cisco's own `libopenh264-2.6.0-linux-arm64.8.so`,
  which `pace share openh264 install` fetches and checks as on x86_64
  (`crates/pace-host/src/codec.rs`); the `.rpm` still requires Fedora's
  `openh264`, which Cisco serves for aarch64 too.
- **The Intel Mac app** (`scripts/package.sh macos --arch x86_64`) is
  compiled on any Mac: SDL3 with `CMAKE_OSX_ARCHITECTURES`, FFmpeg
  cross-configured (with nasm for its x86 code), the programs with
  `--target x86_64-apple-darwin` and `pace-tailnet` with `GOARCH=amd64`.
  It has not been run yet. One universal app for both processors is not
  made: two smaller files, each updated through its own manifest entry
  (`macos-aarch64`, `macos-x86_64`), do the same job.

## Adding a Distribution

Run `scripts/package.sh rpm` or `deb` with `--in` and the new image, then `check`
it in the same image. Dependencies are read from the programs. It needs SDL3 and
FFmpeg 7 or newer in the distribution's repositories; where they are missing, the
AppImage is the answer.
