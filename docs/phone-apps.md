# Building the Phone Apps

## For Humans

This page is for contributors who build the iPhone, iPad and Android apps
from source, change them, or try them against a stand-in fleet. To use the
apps, install them instead: [iPhone and iPad](apple.md) from the App Store,
[Android](android.md) from the release page.

Both apps are thin native shells over one Rust core, `crates/pace-client`:
the protocol, transport, device key and every flow a person walks through
come from it, through bindings [UniFFI](https://mozilla.github.io/uniffi-rs/)
generates (Swift for iOS, Kotlin for Android). The apps draw what the core
gives and decode the picture with the system's own hardware decoder.
[Development](development.md) covers the rest of the project: the stand-in
fleet, the checks and the measurements.

## iPhone and iPad

### Build on a Mac

The app is built on a Mac with Xcode, rustup and XcodeGen
(`brew install xcodegen`):

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
scripts/build-apple.sh          # simulator and device; `sim` or `device` for one
xcrun simctl install booted \
  apps/apple/build/Build/Products/Debug-iphonesimulator/PaceRemote.app
```

The script builds `pace-client`, generates the Swift bindings and the Xcode
project, and builds the app. None of the generated files are committed. To
work in Xcode, run it once and open `apps/apple/PaceRemote.xcodeproj`; the
script makes the project again each time it runs, so change settings through
it, not in Xcode.

### On Your Own iPhone or iPad

To run your own build on your own device, a free Apple account is enough:
Xcode signs the app for devices you own, and that signature lasts 7 days,
after which you build and run it again (your fleet and settings stay). A paid
Apple Developer Program membership makes it last a year.

1. In Xcode, **Settings**, **Accounts**, add your Apple account. Its **Personal
   Team** appears with a team ID, ten letters and digits (also shown under
   **Membership details** at developer.apple.com/account for a paid team).
2. Pick identifiers of your own: a bundle ID is unique across all of Apple, and
   the project's is taken. Build with your team and them:

   ```sh
   PACE_TEAM_ID=ABCDE12345 PACE_BUNDLE_ID=com.yourname.paceremote scripts/build-apple.sh device
   ```

   The widget becomes `<bundle ID>.widgets` and the app group the two share
   `group.<bundle ID>` (`PACE_APP_GROUP` sets another).
3. Open `apps/apple/PaceRemote.xcodeproj`, connect the device, choose it as the
   run destination, and press **Run**. Xcode registers the two identifiers and
   the app group under your team the first time (a free account may register up
   to 10 identifiers a week, and keeps up to 3 apps on a device).
4. The first time, the device refuses to open an app from an unknown developer:
   on it, **Settings**, **General**, **VPN & Device Management**, your account,
   **Trust**. iOS 16 and later also ask for **Developer Mode** (**Settings**,
   **Privacy & Security**), which restarts the device.

### Invite Links

An invite link (`https://remote.greg.tech/guest#…`, or `https://greg.tech/remote/guest#…`
as links were written before) opens the app itself only where iOS has checked the
site's `/.well-known/apple-app-site-association` against the build: the claim on those
two domains (Associated Domains) is in the build with `PACE_APP_LINKS=1`, and the
site's file must name its team and bundle ID (`TEAMID.bundle.id`, path `/guest`). Only
a paid Apple Developer team can sign that claim, so it is left out by default: a build
without it opens invites from the page's **Open in Pace Remote** (`paceremote://guest/…`).

```sh
PACE_APP_LINKS=1 PACE_TEAM_ID=ABCDE12345 PACE_BUNDLE_ID=com.yourname.paceremote scripts/build-apple.sh device
```

### TestFlight Builds

Release builds are signed by the publishing team and reach TestFlight;
signed builds need the app group `group.com.paceremote.app`. The app
declares `ITSAppUsesNonExemptEncryption` false: it carries its own TLS,
SSH and WireGuard, all standard published encryption in a mass-market
app, which is exempt, so App Store Connect does not ask each build.

### How the iPhone and iPad App Works

The protocol, transport, device key and every flow come from
`crates/pace-client`, through Swift bindings UniFFI generates. The same core
serves the Android app.

- **One transform.** The view keeps one rectangle for the picture. The video
  is drawn in it, and every touch becomes a fraction of the stream through it,
  so a tap lands where it appears at any zoom.
- **Display.** `VTDecompressionSession` decodes in hardware, from a sample
  buffer over the frame's own bytes (no copy), and asynchronously: the
  frame thread hands a frame over and goes on to the next, with at most two
  in the decoder at once, so a frame waits behind one other at most and
  nothing queues. Each picture goes to one surface: an
  `AVSampleBufferDisplayLayer`, with no copy or queue, or the sharp filter
  (below), never both. When a burst fills the display layer's queue faster
  than the screen shows it, what waits is dropped for the newest picture,
  and the picture on screen stays. The log says every five seconds how long
  decoding took, how many pictures went to each surface, how often a frame
  waited for room in the decoder and how often a burst was dropped.
- **The frame rate.** While the picture shows, a display link asks a
  ProMotion screen for a rate (`RefreshRate` in `StreamView.swift`): a
  picture shown at once on the display layer asks for no rate of its own,
  so the screen could otherwise sit at 60 and drop every other frame of
  120. The rate is the shared core's (`SessionStats.panelFps`, the same on
  Android): what the computer sends now, so it follows a change of preset
  mid-session, never below 60, where the pointer drawn on the device keeps
  up. It rises at once and falls only after the lower rate has held for
  ten seconds, so a host stepping down and back up for its network never
  leaves the screen a step behind. At the screen's fastest nothing slower is
  allowed; a screen that runs slower all the same (Low Power Mode, heat, Limit
  Frame Rate) is measured, and the computer asked for only what it shows.
- **The picture at another size.** One stream pixel on one screen pixel,
  the display layer shows the picture as it is. Fitted to a screen of
  another size, pinch-zoomed or on an external display, the picture is
  drawn again over it through the sharp filter every viewer uses
  ([architecture](architecture.md#scaling-and-display-density)) instead of
  the compositor's bilinear scaling, which blurs text. `SharpPicture.swift`
  wraps the same surface as Metal textures (no copy) and draws the part in
  view with `crates/pace-viewer/shaders/picture.metal`, the Mac viewer's
  shader, which the app compiles the first time it needs it. It draws on
  a queue of its own, newest picture first, and presents at once, so
  nothing waits on the decoder and the picture reaches the screen at the
  same refresh. Its layer keeps two drawables rather than three, so at most
  one picture waits for the screen behind the one shown. Until it has
  drawn, the display layer is given each picture too and shows it; once it
  covers the display layer, the display layer is given none, so the
  compositor shows each picture once. When it stops covering (the picture
  comes to one to one), the newest picture goes to the display layer before
  the sharp layer hides. The log says every five seconds what each draw
  cost the GPU and, on a device, how long a picture took from the decoder
  to the screen.
- **Video Codec.** A session offers every codec the device decodes, and
  Settings' Video Codec is asked for apart: a computer that cannot send it,
  or shares its picture with a device that does not decode it, sends
  another and says why, in a notice and in the statistics line. HEVC 4:4:4
  is offered where one test frame decodes in hardware, and AV1 where the
  media engine has it (A17 Pro, M3 and newer).
- **Pages.** `HomeView.swift` and `FleetView.swift` draw what the shared core
  decides (`home_page`, `fleet_table`: the order, every word, what a press
  does). `WindowRoot` lays a window out by its room (`workspace_room`): with
  700 points across, the sidebar or its rail with what is open beside it
  (`Places.swift`), else the dock with what is open over the pages. A session
  keeps its view and its picture as a window moves between the two.
- **Last Pictures.** Once a second the session asks the core whether its
  picture is due (`Session.pictureDue`), and once more as it leaves the
  front. After a yes, `LastPictures.swift` holds the decoder's newest picture
  (a reference, no copy), and a queue of its own scales it and hands it to
  the core, which writes it. The frame path does nothing for it, and what the
  app draws over the picture is never in it. As the app goes away the
  pictures are taken while it may still use its graphics, and a background
  task waits until they are written.
  Where a computer has none, its card draws the shapes `coast` gives for its
  name, their outlines made once for a size.
- **Over the picture** all is dark in both themes (`overPicture` in
  `Theme.swift`): the Session Bar, its menus, notices and panels. The stream's
  own view, which brings the keyboard and its row of keys, and the laptop
  pose's deck keep the app's theme.
- **Keys.** The device key is made in the Secure Enclave, which signs with it
  and never gives it out.
- **Look.** Colors, type and spacing come from `Theme.swift`, which copies
  `brand/tokens.json`, and the kit's components are in `Components.swift`.
  `Kit.continuous` is the one rounded rectangle and `Kit.concentric` the one
  nested corner. What runs along the screen's edge (`EdgeFill`) turns about
  the screen's corner: through `ConcentricRectangle` on iOS 26 and later, and
  by the same math from `Kit.screenCorner` before that. Haptics are the kit's
  four words, in `Haptics.swift`.
- **Opaque bars.** The kit's bars are opaque, so the system's glass stays
  off. `UIDesignRequiresCompatibility` in `project.yml` asks for that on
  iOS 26. iOS 27 ignores the key in an app built with its SDK, so
  `Kit.opaqueBars` in `Theme.swift` also draws the app's own page bar and
  takes the glass from behind toolbar items. To adopt the system's bars, set
  that one constant to false and remove the key. Still the system's on iOS
  27: the Back button's circle, menus, alerts and switches.

### Measured in the Simulator

In the iOS simulator on an M1 Pro, which says nothing of a real phone's
display:

- **A trackpad tap,** from the finger lifting to the click being sent:
  12 ms at the median (7 to 23).
- **Sound delay,** by the app's own estimate: 130 to 150 ms with iOS's
  10 ms I/O buffer; 151 ms with the 2.7 ms buffer iOS gave a 5 ms ask,
  as a guest of a Linux host over a tailnet with the Mac loaded 20 to
  90, where what the buffer handed the device had no click in 112 s
  ([performance](performance.md#sound)).
- **Capture to the frame handed to the display layer,** from a Linux host
  over home Wi-Fi at 1080p60: 17 to 18 ms at the median, with decoding to
  the layer 6 to 7 ms. This is not glass to glass.

### Testing Aids

The simulator has no camera, so type the code in Add.

A debug build in the simulator gives its main thread half the stack an
iPhone gives it, so a view too deep for a device crashes in the simulator
first, in its `body`
([development.md](development.md#when-something-panics)).

### Checking Trackpad Motion

Compare the phone with the computer it controls. Try a steady sweep,
a quick flick and a stop over a small target. Repeat with the picture
zoomed in. Check that the pointer stops at the same place on both
screens. Use `-PaceTouchTrace YES` to separate touch delivery from the
position drawn on each refresh. The circle from `-PaceSteerTest YES`
exercises the drawing path only. Use a finger to check how a tap
becomes movement.

### Trying the Flows

Debug builds read these launch arguments:

| Argument | Does |
|---|---|
| `-PaceListenAt 127.0.0.1:50607` | Waits to join at that address instead of the tailnet's, for a simulator whose Mac's firewall turns callers away (a relay on the Mac carries them) |
| `-PaceDataDir demo` | Keeps a second, separate state |
| `-PaceOpen studio,server` | Opens those screens at launch |
| `-PaceNoControllers YES` | Passes none of the device's controllers on. The simulator always has a virtual gamepad |
| `-PaceControllerTest YES` | Shows **Play Test Sequence** in the Controllers menu |
| `-PaceFoldPose YES`, `-PaceFoldCrease 12` | Stands in for a phone stood up like a laptop, on a simulator without a hinge (the iPhone Duo's has one: `agent-device fold half-open`) |
| `-PaceDeckKeyboard YES` | Stands in for a hardware keyboard on the deck |
| `-PaceExternalDisplay YES` | Stands in for a plugged-in display |
| `-PaceInterfaceOrientation landscape`, `-PaceOrientationDelay 20` | Turns the app, after that many seconds if given (read in every build) |
| `-PaceNoTailnet YES` | Behaves as if Tailscale were off |
| `paceremote://debug/tailscale?press=sign-in` (a link, opened with `agent-device open com.paceremote.app URL`) | Opens Settings, Tailscale and presses that button two seconds later, for a rig that cannot tap |
| `paceremote://debug/page/fleet` (a link, as above; `home`, `settings` and `palette` too) | Goes to that page, or opens an iPad's palette |
| `-PaceGuestAs Sam` | Opens a `paceremote://guest/…` link at once as a guest named Sam, without the Join as a Guest form, for a rig that cannot type |
| `-PaceMeteredPath YES` | Stands in for a metered path |
| `-PaceSmoothPresent YES` or `NO` | Paces pictures to the display's refresh, or not, whatever the preset, to compare |
| `-PaceAudioIOBuffer 0.01` | Asks for another sound buffer, to compare |
| `-PaceSoundTap tap.raw` | Keeps a copy of every sample the sound hands the device in the app's temporary folder, for `scripts/sound-quality.py` ([performance](performance.md#sound)); it is copied before muting, so a muted app is measured too |
| `-PaceScaler linear` | Leaves the picture at another size to the compositor's bilinear scaling, as before the sharp filter, for pictures to compare (read in every build) |
| `-PaceKeyDays N` | Stands in for the days until the built-in Tailscale's key expires, to see the Fleet page's warning |
| `-PaceGallery YES` | Shows [the component gallery](development.md#the-component-gallery) |
| `-PaceTouchTrace YES` | Writes a trace of trackpad steering to `Documents/touch-trace.txt` in the app's container: each finger sample, each step, where the pointer was drawn each display frame (from the shared core's path, `pointerDrawn`), the computer's word on its pointer, the monitors shown and each display frame. `scripts/touch-trace.py` reads it and reports cursor moves per frame, the pointer's step across the picture each frame and how evenly it goes, hops at a stroke's start, jumps between this device's place and the computer's, and stretches where the pointer stayed put while the finger moved (each with why: an outer edge, a gap between monitors, the computer's word). On a phone: `xcrun devicectl device process launch --device ID --terminate-existing BUNDLE -- -PaceTouchTrace YES`, then `xcrun devicectl device copy from --device ID --domain-type appDataContainer --domain-identifier BUNDLE --source Documents/touch-trace.txt --destination touch-trace.txt` (in the simulator, `simctl get_app_container` finds the file) |
| `-PaceSteerTest YES` | Steers the pointer in circles as a finger would (samples every 8.3 ms, three seconds steering, one still), for a simulator that takes no synthetic touches; with `-PaceTouchTrace YES`, the trace shows how often the pointer was drawn |
| `-PacePanelFps 30` | Holds the screen at that rate whatever the computer sends, to see a slow stream on a fast screen where the simulator's screen is 60 Hz |
| `-PaceNoSteerBoost YES` | Keeps the stream's rate while a finger steers, to compare with the screen's full rate |

A flow can be walked with no app at all, printing each screen:
`cargo run -p pace-client --example probe -- <data-dir> join <name> <address>`.
In a debug build, `notifyutil -p com.paceremote.debug.path-lost` and
`path-back` stand in for the phone losing its network.

## Android

### Build and Run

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

### How the Android App Works

The protocol, transport, device key and every flow come from
`crates/pace-client`, through Kotlin bindings UniFFI generates. It is the
same core the iPhone and iPad app uses.

| Part | Where | What it is |
|---|---|---|
| Pages | `HomeScreen.kt`, `FleetScreen.kt`, `SettingsScreen.kt`, `Pages.kt` | Home, the Fleet table and Settings, drawn from what the core makes of the fleet (`home_page`, `fleet_table`) |
| Around the pages | `Dock.kt`, `Sidebar.kt`, `WorkspaceView.kt`, `Palette.kt` | A phone's dock; beside a tablet's pages the sidebar or its rail, the strip of the computer in front, and Find or Do Anything |
| Last pictures | `LastPictureView.kt`, `session/PictureCopier.kt` | A card's picture, and the copy it is made from |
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

**Last pictures.** The core says when a session's picture is due and whether
it may be kept (`Session.pictureDue`; [Last Pictures](security.md#last-pictures)).
The app then copies the surface the decoder draws onto with `PixelCopy`: the
view's own, or the presenter's input while the picture is shown at another
size. So the copy is the computer's whole screen however it is zoomed, holds
nothing the app draws, and is made by the system on the GPU, off the
decoder's thread and the presenter's. A copy is asked for once a second while
a screen is in front (the core says yes once a minute) and as it leaves:
another thing comes forward, the session ends, or the app is paused, which is
the last moment Android still has the surface. When the app leaves the screen
it waits, on a thread of its own, for what is under way to be written. Cards
read the pictures off the main thread, at the size they show.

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

The decoder runs asynchronously (`MediaCodec.Callback`): a frame waits only
for a free input buffer, and pictures are released to the screen as they
come. The surface the picture is shown on asks the panel for a rate
(`Surface.setFrameRate`, where the change is seamless): the shared core's
`SessionStats.panelFps`, as on the iPhone, so it follows the computer's
rate and a change of preset mid-session, never below 60, rising at once and
falling once the lower rate has held for ten seconds. The log says
`panel: asked for N fps` at each change.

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
system scales the picture with bilinear filtering; a
debug build is told to do that with `--es PaceScaler linear`, for pictures
to compare. `adb logcat -s pace` says which path the picture takes each
time it changes, and every five seconds while the presenter draws how long
a picture waited in it and, where the driver has timer queries, the GPU's
time for it.

### Trying It in the Emulator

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
sharp filter, for pictures to compare), `--ez PaceSmoothPresent true`
(pictures paced to the display's refresh, or `false` not, whatever the
preset), `--ez PaceAllowShots true` (a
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
