# Android App

Pace Remote for Android is a native app (Kotlin and Jetpack Compose) for
Android 8.0 and later: phones, tablets and phones that fold. It joins your
fleet and opens any computer in it: its screen, a terminal, and its files.
It can be an admin device. Android is a viewer: it opens computers and is
never opened.

**It has run only in the Android emulator.** The build for a real phone
compiles and has never run on one.

| | | |
|---|---|---|
| <img alt="The Fleet page in dark: media-pc, server and studio, each Ready with its arrow and its menu" src="images/android/fleet-dark.png" width="240"> | <img alt="A session on a phone: studio's desktop with a browser on a trip plan, the Session Bar folded to a pill at the bottom" src="images/android/session.png" width="240"> | <img alt="A terminal tab: a shell on studio, a command and its output" src="images/android/terminal.png" width="240"> |
| Fleet | studio's screen | A shell on studio |

| | |
|---|---|
| <img alt="A foldable stood up like a laptop: studio's screen above the crease, a full keyboard and a trackpad below" src="images/android/laptop-pose.png" width="420"> | <img alt="A tablet showing studio and server side by side, each tile with its name, delay and buttons" src="images/android/side-by-side.png" width="420"> |
| The laptop pose | Two computers side by side on a tablet |

## Install

Pace Remote for Android comes as an APK on the project's
[release page](https://github.com/grpace/pace-remote/releases/latest), until
its Google Play listing exists. To build it yourself, see
[Build and Run](#build-and-run).

1. On the phone, open the release page and download
   `pace-remote-<version>-android.apk`.
2. Open it. Android asks to let your browser (or Files app) install unknown
   apps: allow it, for that app only, and go back. You can turn it off again
   afterward, in Settings, **Apps**, **Special app access**, **Install unknown
   apps**.
3. Install, then open Pace Remote.

To check that the APK is the project's, on a computer with Android's build
tools: `apksigner verify --print-certs pace-remote-<version>-android.apk`
prints its signing certificate's "certificate SHA-256 digest", which must be
`1275c1140dd015e6a6cb26bf772c52c7c5cd4a589e395e26f36d4bea6e356eea`.
Every APK and the Play listing are signed with this one key, so a later APK
installs over an earlier one, and the Play version over either, keeping your
fleet.

A copy installed from an APK does not update itself. When its channel offers a
newer version, the Fleet page says so, with **Get It** to open the release
page. It reads the same signed list of releases the desktops read and trusts it
by the same rules ([updates](updates.md)); it downloads nothing and installs
nothing. A copy from Google Play never shows this: Play updates it.

## Build and Run

A debug build, built from source, is what has run; the store's bundle is
built the same way ([below](#release-builds)). One command builds it, on Linux, macOS or
Windows (Git Bash):

```sh
scripts/build-android.sh            # for the emulator and for devices
scripts/build-android.sh emulator   # x86_64 only: quicker
scripts/build-android.sh lint       # x86_64, then Android lint: what scripts/ci.sh runs
scripts/build-android.sh device     # arm64 only
scripts/build-android.sh check      # does the core still compile for Android
adb install -r apps/android/app/build/outputs/apk/debug/app-debug.apk
```

It needs rustup, python3, a JDK (17 or newer) and the Android SDK with an
NDK, at `$ANDROID_HOME` (by default `~/Android/Sdk`). Android Studio installs
those, or:

```sh
sdkmanager "ndk;28.2.13676358" "platforms;android-37.0" "build-tools;36.0.0"
```

Google Play takes only native libraries whose segments are aligned for
16 KB memory pages. NDK r28 and newer link that way by default; the scripts
also ask for it by name (`-z max-page-size=16384`, for the Rust core and for
the built-in Tailscale's `libgojni.so`), so an older NDK such as r27 makes
the same libraries. To check an APK:

```sh
readelf -lW lib.so | grep LOAD        # each segment's alignment: 0x4000
zipalign -c -P 16 -v 4 app-debug.apk  # from the SDK's build-tools
```

The app runs on Android 8 (API 26, its `minSdk`) and later. A call to
anything newer is guarded by the version with a fallback for older
systems, since on one without it the call ends the app; Android lint
says where one is not, and any lint error fails `scripts/build-android.sh
lint`, and with it `scripts/ci.sh`. Its full report, warnings included,
is `apps/android/app/build/reports/lint-results-debug.html`.

Gradle and what it fetches are kept in `.deps/gradle`. To work in Android
Studio, run the script once and open `apps/android`.

### Release Builds

```sh
scripts/build-android.sh bundle     # apps/android/app/build/outputs/bundle/release/app-release.aab
```

```sh
scripts/build-android.sh apk        # apps/android/app/build/outputs/apk/release/app-release.apk
```

Both carry the core for arm64 and x86_64, and only those two ABIs: the app's
Gradle build keeps every library to them (JNA and zxing-cpp also come with
32-bit ones), even a plain `./gradlew bundleRelease`; `-Ppace.abis=arm64-v8a`
narrows it further. They are signed with the key the
environment names, and nothing in the repository: `PACE_ANDROID_KEYSTORE` (the
keystore file), `PACE_ANDROID_KEYSTORE_PASSWORD`, `PACE_ANDROID_KEY_ALIAS` and
`PACE_ANDROID_KEY_PASSWORD`. The APK is signed with the app signing key, the
bundle with the upload key ([packaging](../packaging/README.md#android)).
Without them the script signs each with the debug key and says so, except
for a release build (`PACE_CHANNEL` set), which stops instead;
`PACE_ANDROID_UNSIGNED=1` leaves it unsigned for a later step to sign, as
the release workflow does. Gradle on its own refuses a release build with
no key and no `-Ppace.releaseSigning` (`none` or `debug`). The app targets
Android 16 (API 36), the level Play asks of a new app.

`scripts/build-android.sh emulator --test-keys` builds a copy that also trusts
the public test key and, through a file `update-manifest-url` in its data
folder, reads its release list from a local server: for trying the update
notice against a manifest signed with `PACE_RELEASE_KEY=test`, served on the
emulator's loopback with `adb reverse`. Never publish one.

**Invite links** (`https://remote.greg.tech/guest#…`, and
`https://greg.tech/remote/guest#…` as links were written before) open the app itself
once Android has checked each site's `/.well-known/assetlinks.json` against the key the
installed build is signed with; otherwise the page opens it. The file names a key by its
SHA-256 certificate fingerprint, so it must list every key a build people install is
signed with: the app signing key for the APK, and the key Play signs with for an install
from the store (Play Console, **App Integrity**). `adb shell pm get-app-links
com.paceremote.app` says whether a device has checked them.

## What It Needs

- **A way to your computers.** Tailscale's Android app, connected, or the
  Tailscale built into Pace Remote, signed in under **Settings**,
  **Tailscale**: a device of its own on your tailnet that carries only
  Pace Remote. With neither, computers on the same Wi-Fi that have
  **Local Network** on are found and opened
  ([How Your Devices Reach a Computer](using.md#how-your-devices-reach-a-computer)).
- **A screen lock** (a PIN, pattern, password or fingerprint). A device
  that can open your computers must not be usable by whoever picks it up,
  so without one the app shows no join code.

## Join Your Fleet

Name the device and choose **Join a Fleet**. The app shows a code and its
QR code. On an admin device, **Add a Device** takes it, typed or scanned. A phone or
tablet becomes an admin device when it joins, unless the one adding it says
otherwise, and then adds others the same way: tap **Add a Device**, type or
scan a code,
and confirm with the screen lock.

## Using a Session

Tap a computer to open its screen.

- **Picture and Touch Controller:** the Session Bar's **Picture** lists
  the [presets](using.md#screens) in the bar's panel, each with what it
  does, and chooses one for this computer; **Monitors** opens there too,
  scrolling under the bar's buttons where the screen is short. Its
  controller button draws a controller over the picture for a game without
  one. **Edit Controller Layout**, under Picture while it is up, moves and
  sizes each control, for each way the device is held
  ([Game Controllers](using.md#game-controllers)).
- **Touch** works as on a laptop's trackpad, in two modes. In direct mode a
  touch lands where it is. In trackpad mode one finger steers a drawn
  pointer. The Session Bar switches between them, and
  [Touch](using.md#screens) has every gesture: taps with one, two
  and three fingers, dragging, scrolling with momentum, and pinch to zoom.
  **Settings, Touch and Trackpad** has Pointer Speed, Natural Scrolling,
  Tap-and-Drag and Three-Finger Drag. Some phones take a three-finger swipe
  for a screenshot: turn that off in the phone's own settings if it gets in
  the way of a three-finger drag.
- **The Session Bar** is a pill at the bottom: a lamp, the connection's
  quality and delay, and the Keyboard button. Tap it to unfold the name, a
  switcher, statistics and the session's switches. While the screen has the
  whole display it rests out of sight a few seconds after the last touch; a
  touch brings it back, and a tap where it rests unfolds it. It stays while
  TalkBack is on.
- **Full Screen** on a tablet, a foldable opened out or ChromeOS: the button
  in the strip of tabs, a tab's menu or the unfolded Session Bar gives the
  screen the whole display, sticky immersive: the strip, the side panel and
  the system's bars go, and a swipe from an edge shows the bars for a moment.
  **Exit Full Screen** in the Session Bar brings them back. A phone's screen
  always has the whole display. The first time, Android says how its bars
  come back; Pace Remote's own word waits until that is answered. An added
  screen (Use as a Second Screen) is the display's own shape, so in full
  screen it fills the glass edge to edge, under the gesture bar, as a
  monitor's picture does.
- **A hardware keyboard or mouse** works as on a computer, whatever has the
  focus on screen: every mouse button as a press and a release, side buttons
  included, a wheel in fine steps, the computer's pointer shape on Android's
  own pointer, and every key as its physical key, media keys too. **Meta Key**
  in Settings can swap Meta and Control for a Linux or Windows computer.
  Android keeps its Meta shortcuts (Meta+C opens Contacts, for one), so those
  never reach the computer. With a mouse attached, the Session Bar has **Lock
  the Mouse**: the system's pointer goes away and the mouse's own movement
  reaches the computer, for games and 3D programs. Ctrl+Alt+Shift+R locks and
  lets go, as in the desktop viewer.
- **Typing** uses your own keyboard, with autocorrect, suggestions, swipe
  and voice, and a word corrected on the space bar reaches the computer
  corrected. The **key row** above it adds Esc, Tab, Ctrl, the arrows, Alt,
  function keys and Paste; a chevron at an edge says it goes on, and scrolls
  it. The **typing preview** over it is a text field: tap or drag the
  caret (or swipe the space bar), select, delete or type over a selection,
  and the computer's field follows. **Hide** at its end hides the text
  (for a password), and the key beside it puts the keyboard away. **Terminal Keyboard**, remembered per computer,
  turns correction off and sends every key at once.
- **Use My Microphone,** in the Session Bar of a session with a Linux
  computer or a Mac (the kinds that take one), carries this device's
  microphone there ([Sound](using.md#sound)).
- **Reconnecting.** A dropped link shows a banner over the last picture, and
  the session comes back by itself.

### Added Screens and Blanking the Monitors

A computer opens as plain remote desktop of **its own monitors**, exactly as
they are set up, and nothing changes on it. The Session Bar's **Monitors**
menu offers more: **Extra Screen Beside Monitors** and **Extra Screen as
Main** add a screen with this device's pixels and display scale, the way up
you hold it, so a tablet works in a tablet-shaped desktop; **Blank studio's Monitors** blanks the
computer's own. **Use as a Second Screen**, on each computer's menu, makes
this device a monitor beside the computer you are sitting at. [Using Pace
Remote](using.md#screens) says what each does and what the computer
remembers; a row the computer cannot do is muted, with its reason under it.

### Game Controllers

A controller connected to the device is passed to the computer, up to four,
with rumble back through its motors. The Session Bar shows how many. Hold
Back and Start for a second to open the bar from the controller: the D-pad
moves along it, A chooses, B folds it, and the game sees the controller at
rest meanwhile. When the app's window loses the focus, controllers rest on
the computer and stay plugged in.

On Android 12 and later, a controller's motion sensors and light reach a
computer that presents them. Its touchpad does only while **Lock the Mouse**
is on: Android keeps that surface for its own pointer, and hands an app the
fingers only under pointer capture.

### An External Display

Plug in or cast to a display and the computer's screen moves there, whole,
while this device becomes its trackpad and keyboard. **Show Here** in the
Session Bar or the strip of tabs brings it back, and the choice is
remembered. The picture stays on the display while you look at the Fleet
page.

### A Computer in Its Own Window

On a tablet, a foldable or ChromeOS, **Open in New Window** (in a computer's
menu or its tab's) gives that computer a window of its own, beside this one
in split screen or as another floating window. Keys, sound and controllers
follow the window last touched, and closing what it shows closes the window.

### Several Computers at Once

On a phone a switcher moves between open computers. A tablet (or any window
at least 700 dp wide) shows them as tabs, with terminals and files in the
same strip, and offers:

- **Side by Side:** every open screen as a tile, which zooms as a screen
  shown alone does.
- **The side panel:** a terminal or the files of the computer in front,
  beside its screen.

### The Laptop Pose

Stand a folding phone up like a laptop and the session splits at the crease:
the screen takes the half above it, and below is a keyboard and trackpad
laid out like a MacBook's deck. The picture sits in a bezel on the lid, its top corners turning with the display's, and an added screen (**Extra Screen as Main**) is made the lid's own size, so it fills that bezel one pixel to a pixel. The key in Touch ID's place opens the
Session Bar, which leads with Monitors, Mute, Picture and Guests: the deck is
the keyboard and the trackpad, so the bar offers neither, and the lid is
touched where a finger lands, as a touchscreen laptop's. Attach a hardware keyboard and the keys go away, leaving the
trackpad. TalkBack names each key and presses it with a double tap.

A terminal stood up the same way keeps its text above the crease and types
with the same deck; its trackpad scrolls the scrollback. A sheet with
fields opens above the crease, so the keyboard comes up below it, and a
question opens below it, as iOS places its own. Turning the
phone, or folding and opening it, keeps the session and the shell. Held open
as a book, the Session Bar, its panel and the dock move to one side of the
crease, so nothing a finger aims at sits on it. Stood up like a laptop
there is one thing at a time (no side panel or side by side): the half above
the crease is too short for two.

### Quick Open

Long-press the app's icon for shortcuts to your computers and groups, or add
the Quick Open widget to a home screen. Both open a screen in one tap, and a
group's opens all of its computers.

### Terminal and Files

**Open Terminal** starts a shell over SSH with the device's own key. Each
tab's shell keeps running on the computer when the app leaves the front or
the network drops, and **Running Terminals** lists them on every computer. A tab's
menu has **Find** and **Rename…**, Settings has the terminal's text size,
scrollback and bell, and open tabs and file lists come back after a restart.
**Browse Files** shows a computer's folders over SFTP: downloads land in Downloads, uploads come
from the system's file picker, and deleting a folder takes what it holds,
after saying how much. A transfer goes on while the phone is locked or
another app is in front, with a notification saying what is moving.

**A guest asking to come in, with the app away.** While an invite that asks
first waits to be used, the app keeps listening for it after you leave it
(to send the link in another app, or with the phone locked), as a
foreground service with a quiet **Waiting for Your Guest** notification. A
guest asking is a notification of its own with **Let In** (after the
phone's unlock) and **Turn Away**; tapping it opens Invite a Guest, and it
goes as soon as the guest is answered anywhere or gives up. On Android 13
and later the app asks for notifications as you press **Make Invite
Link**, and while they are off the invite says so. The service ends when
the invite is used, ended or runs out. Both have channels of their own in
the system's notification settings.

**Dropping files on a screen.** On a tablet or foldable in split screen or
a desktop mode, drag files from another app onto a computer's screen. They
go to that computer's Downloads, as **Send Files** sends them.

**Dragging files out of a screen (tablets and foldables).** Carry a drag on
the computer to the edge of the picture and a chip appears while the files
come. Hold it and drag it into the app beside this one. A drag between apps
carries content URIs, which must name files that exist and cannot name a
folder, so a folder stays behind and the chip says so. A phone shows one app
at a time, so it has no chip.

**A large copy on the computer** comes to the clipboard at once. An app in
the background cannot answer a paste, so a copy here cannot wait for one as
a desktop's does.

## Where Keys Live

- **The device key** is a P-256 key made in the
  [Android Keystore](https://developer.android.com/privacy-and-security/keystore),
  which signs with it and never gives it out.
- **The fleet key**, on an admin device, is encrypted under a Keystore
  key that works only after you unlock with your fingerprint, face or screen
  lock. The app may use it for 60 seconds, and leaving the app ends that.

[Security](security.md#where-keys-live) has the whole picture.

## How It Works

The protocol, transport, device key and every flow come from the Rust crate
`crates/pace-client`, through Kotlin bindings
[UniFFI](https://mozilla.github.io/uniffi-rs/) generates. It is the same core
the iPhone and iPad app uses.

| Part | Where | What it is |
|---|---|---|
| Flows | `FlowView.kt` | One renderer: it draws the steps and words the core gives |
| The picture | `session/VideoDecoder.kt`, `session/StreamView.kt`, `session/Presenter.kt` | `MediaCodec` in low-latency mode, straight onto the view at one to one and through the sharp filter (OpenGL ES 3) at another size, with one transform for drawing and touch |
| Sound | `session/AudioPlayer.kt` | The core's decoded sound into a low-latency `AudioTrack` |
| Typing | `session/Keyboard.kt`, `session/KeyRow.kt` | An `InputConnection` that reports each keyboard change to the core |
| Folds | `Posture.kt`, `session/Deck.kt` | The fold's pose, from Jetpack WindowManager and the hinge's angle sensor |
| Keys | `Keys.kt` | The Keystore, and the fleet key behind `BiometricPrompt` |
| Quick open | `QuickOpen.kt` | Shortcuts and the widget |
| Controllers | `session/Controllers.kt` | `InputDevice` controllers in the wire's layout, and rumble through their vibrators |
| External display | `session/ExternalDisplay.kt` | A `Presentation` on the display, which the decoder draws onto |
| Windows | `MainActivity.kt` | `PaceWindow`, the main window and `ComputerActivity`, each with what it has open |

The app prefers a hardware decoder, and offers AV1 and HEVC first only where the
hardware decodes them, and HEVC 4:4:4 where one test frame decodes. AV1 that
only Android's software decoder (dav1d) takes is offered last, outside the
hardware list, so a host sends it only when nothing else is in common or when
Video Codec is set to AV1. Every codec it decodes is offered whatever Video
Codec says; that one is asked for apart, and a computer that cannot send it,
or shares its picture with a device that does not decode it, sends another
and says why, in a notice and in the statistics line. Where a device has none
for H.264 (the emulator) it
asks for HEVC first, because Android's software H.264 decoder shows a
picture only once two more have come, and its software HEVC decoder shows
each as it is decoded. Every library it links is Apache-2.0.

The decoder is asked to run as fast as it can (`KEY_OPERATING_RATE`), and
started again without that on a device whose decoder refuses it or stops
before its first picture. Where it changes its picture's size in place
(adaptive playback), it is kept when the host steps the picture down or
up for the network, so a step shows no gap; a new codec or a new surface
starts another. H.264 and HEVC frames reach it as the host sent them
(Annex B), with no conversion on the way, and it never holds the decoder's
lock while it waits for an input buffer, so a rotation or a fold never
waits on the decoder. `adb logcat -s pace` says every five seconds how
long frames took from the decoder's input to the screen, and how much the
app allocated meanwhile; the line a decoder starts with names it and says
whether it has a low latency mode (`KEY_LOW_LATENCY`, asked of every
decoder), the mode in which a picture never waits for a later one.

**The picture at another size.** At one stream pixel on one screen pixel
the decoder draws straight onto the view's surface, which the system
composes with no pass through the app. A picture shown larger or smaller
than the stream (fitted to a screen of another shape, pinched, in a tile,
on an external display) goes through the filter every viewer uses
([architecture.md](architecture.md#scaling-and-display-density), "The
picture at another size"):
Catmull-Rom, widened when smaller, each result held between the stream
pixels nearest it so text gets no halo. Then the decoder draws onto a
`SurfaceTexture` of the session's presenter (`session/Presenter.kt`), which
draws each picture the moment it comes, on a thread of its own, through the
filter into the view's surface at exactly the size shown; the view's
surface then covers the whole view, so the system composes it one to one
and scales nothing. The sampler gives RGB, a 4:2:0 picture's chroma
filtered, and every channel goes through the filter.

The view says whether the picture is at another size, and the decoder
moves between the two paths (`MediaCodec.setOutputSurface`) with the next
picture after a pinch, a turn, a new fit or a move to the external display
crosses one to one: the decoder keeps running and no keyframe is asked for,
and until that picture the path it was on keeps showing the last one where
it should be, so a still screen never goes blank. The view's surface is laid
out for the path in use: on the picture for the decoder, over the whole
view for the presenter. A new surface (a tile, the external display) takes
the decoder there too; through the presenter it draws the last picture
into it at once, and straight from the decoder, which has nothing to show
it until the next picture, a keyframe is asked for.

Nothing waits in a queue: while the presenter draws one picture the
decoder keeps only its newest for it, so a GPU slower than the stream
costs frames, never delay, and the view's surface is in the system's async
mode (swap interval 0), so a picture drawn replaces one not yet shown.
Where the GPU cannot run the presenter (no OpenGL ES 3, or a surface it
cannot draw into), the decoder always draws straight onto the view and the
system scales the picture with bilinear filtering, as it did before; a
debug build is told to do that with `--es PaceScaler linear`, for pictures
to compare. `adb logcat -s pace` says which path the picture takes each
time it changes, and every five seconds while the presenter draws how long
a picture waited in it and, where the driver has timer queries, the GPU's
time for it.

## Trying It in the Emulator

The app can be tried against the stand-in fleet on one computer
([Trying a Change](development.md#trying-a-change)), with no phone and no
tailnet:

```sh
scripts/standin.sh up                       # a fleet: laptop, studio, server, tablet
scripts/build-android.sh emulator
scripts/android-emulator.sh up my_phone     # an AVD you made: x86_64, API 26 or later
```

The script runs a small relay so the app reaches the stand-in machines at the
addresses in its fleet's list. With `--guest-port N` it also carries the
first computer's guest port, so the app can
[join it as a guest](development.md#a-guest-on-the-stand-in-fleet). `status` prints the commands to use it,
`check` says whether the emulator's own network still carries UDP and TCP to
this machine and whether the first host's SSH answers through the relays (an
emulator's network has stopped for a while once, with nothing wrong in the
app or the relays), and `down` stops what `up` started. To join, give the emulator a screen lock,
start the app waiting where the relay can carry the call, and add it from the
stand-in laptop:

```sh
adb shell locksettings set-pin 1234
adb shell am start -n com.paceremote.app/.MainActivity --es PaceListenAt 127.0.0.1:47608
scripts/standin.sh as laptop pace add       # type the code the app shows
```

Debug builds read these launch extras: `PaceListenAt` (where to wait for the
device that adds this one), `PaceDataDir` (another data folder), `PaceOpen
studio,server` (open those screens at once), `PaceFoldPose true` (a
stand-in fold; `PaceFoldCrease` gives its height), `--ei PaceScreenCorner
44` (a stand-in for the display's rounded corner, which an emulator does not
report), `PaceScaler linear` (the system's bilinear scaling instead of the
sharp filter, for pictures to compare), `--ez PaceAllowShots true` (a
secret on screen does not block screenshots, for pictures of the layout),
`PaceSoundTap tap.raw` (a copy of every sample the sound hands the device,
in the app's cache folder, for `scripts/sound-quality.py`:
[performance](performance.md#sound)) and `--ez PaceGallery true` ([the
component gallery](development.md#the-component-gallery)). `adb shell setprop
debug.pace.keydays 3` stands in for the days until the built-in Tailscale's
key expires, to see the Fleet page's warning.

Android's own tools stand in for hardware the emulator lacks:

- **A second display:** `adb shell settings put global
  overlay_display_devices 1280x720/160` (`null` removes it).
- **Floating windows:** `adb shell settings put global
  enable_freeform_support 1`, restart the emulator, and start the app with
  `--windowingMode 5`.
- **A controller, mouse or keyboard:** `adb shell uinput -` reads a device's
  description as JSON. A host then makes a real virtual controller on its
  device, which that device's desktop sees too: on a computer you are
  using, run the host with `--no-gamepads`.

Two emulator problems that cost time once:

- **Its own video decoders can crash it** on a computer with an NVIDIA GPU, so
  the app never uses a decoder named `goldfish`.
- **The software renderer may not start** on a Linux computer whose SELinux
  policy forbids it. `--x-display :N` draws with the computer's GPU on a
  throwaway X display (`Xvnc :N`).

## What Has Been Run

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

## Limits

- Nothing has run on a real phone, tablet or foldable.
- A device with no hardware H.264 decoder (the emulator) opening a
  computer that encodes on its CPU shows each picture two pictures late:
  about a tenth of a second while the screen moves, and until the next
  change on a still one. Such a computer sends H.264 only, and Android's
  software decoder for it has no low latency mode.
- No real controller, mouse, external display or ChromeOS device has been
  used.
- There is no Play Store listing yet.

[The backlog](backlog.md) has the list, and
[verification.md](verification.md#a-real-android-phone-or-tablet) what to
check on a real device.
