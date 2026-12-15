# iPhone and iPad App

Pace Remote for iPhone and iPad is a native SwiftUI app for iOS 17 and
later. It joins your fleet and opens any computer in it: its screen, a
terminal, and its files. It can be an admin device. A phone or tablet opens
computers and is never opened.

**It has run in the iOS simulator, and once on a real iPhone:** a debug
build joined one session as a guest from a cellular network. Nothing else has been walked on a device
([verification](verification.md#a-real-iphone-or-ipad)).

| | | |
|---|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/terminal-dark.png"><img alt="A terminal on studio from the phone, with the key row over the keyboard" src="images/apple/terminal-light.png" width="240"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/files-dark.png"><img alt="studio's Documents folder on the phone, and the Transfers strip" src="images/apple/files-light.png" width="240"></picture> | <img alt="The phone's switcher between several open computers" src="images/apple/several-switcher-dark.png" width="240"> |
| A shell, kept running there | A computer's files | The switcher |

| | |
|---|---|
| <img alt="An iPad showing several computers side by side" src="images/apple/ipad-side-by-side-light.png" width="420"> | <img alt="An iPad with a computer's screen and a side panel holding its terminal" src="images/apple/ipad-side-panel-light.png" width="420"> |
| Side by side on an iPad | The side panel |

<img alt="An iPhone that folds, stood up like a laptop: the computer's screen above the crease, a keyboard and trackpad below" src="images/apple/duo-laptop-screen-dark.png" width="420">

The app never says that a newer version is out, unlike the Android app
installed from an APK: updating it is left to the App Store, and a copy
built from source is updated by building it again.

## Build and Run

There is no App Store listing yet, so it is built from source on a Mac with
Xcode, rustup and XcodeGen (`brew install xcodegen`):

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

Until the App Store listing exists, this is how to put Pace Remote on your own
device. A free Apple account is enough: Xcode signs the app for devices you own,
and that signature lasts 7 days, after which you build and run it again (your
fleet and settings stay). A paid Apple Developer Program membership makes it
last a year.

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
without it opens invites from the page's **Open in Pace Remote** (`paceremote://guest/…`),
as before.

```sh
PACE_APP_LINKS=1 PACE_TEAM_ID=ABCDE12345 PACE_BUNDLE_ID=com.yourname.paceremote scripts/build-apple.sh device
```

## What It Needs

- **A way to your computers.** The Tailscale app, connected, or the
  Tailscale built into Pace Remote, signed in under **Settings**,
  **Tailscale**: a device of its own on your tailnet that carries only
  Pace Remote. With neither, computers on the same Wi-Fi that have
  **Local Network** on are found and opened; iOS asks once to let Pace
  Remote find devices on your local network
  ([How Your Devices Reach a Computer](using.md#how-your-devices-reach-a-computer)).
- **A passcode.** A device that can open your computers must not be usable
  by whoever picks it up, so without one the app shows no join code.

## Join Your Fleet

Choose **Join a Fleet**. The app shows a code and its QR code. On an admin
device, **Add a Device** takes it, typed or scanned. A phone or tablet becomes an
admin device when it joins, unless the one adding it says otherwise, and
keeps the fleet's key in its Keychain, for that device only, behind Face ID
or its passcode. It can also start a fleet of its own with **Start a New Fleet**.

From the Fleet screen a phone can do what the desktop app does: **Add a
Device**, **Remove**, **Make Admin Device**, **Remove Admin Access**, groups, **Wake**, **Recent
Activity**, and **Use Recovery Code**. **Leave the Fleet…** is in its menu.

## Using a Session

Tap a computer to open its screen.

Fingers work as on a laptop's trackpad, in two modes. In **direct touch** a
touch lands where it is. In **trackpad mode** one finger steers a drawn
pointer, for precise work on a small screen. The Trackpad button in the Session
Bar switches, and the app remembers. It starts in trackpad mode on an iPhone
and in direct touch on an iPad. [Touch](using.md#screens) has every
gesture: taps with one, two and three fingers, dragging, scrolling with
momentum, and pinch to zoom. **Settings, Touch and Trackpad** has Pointer
Speed, Natural Scrolling, Tap-and-Drag and Three-Finger Drag.

iOS's three-finger undo, copy and paste gestures are turned off over the
picture. iPadOS keeps its four- and five-finger gestures (the Home Screen and
the app switcher) unless **Settings, Multitasking & Gestures** turns them off.

- **The Session Bar** is a pill at the bottom: a lamp, the connection's
  quality and delay, and the Keyboard button. Tap it to unfold the rest.
  While the screen has the whole display it rests out of sight a few seconds
  after the last touch; a touch brings it back, and a tap where it rests
  unfolds it. It stays while VoiceOver or Switch Control is on.
- **Full Screen** on an iPad: the button in the strip of tabs, a tab's menu
  or the unfolded Session Bar gives the screen the whole display, with the
  strip, the side panel, the status bar and the home indicator gone.
  **Exit Full Screen** in the Session Bar brings them back. In Stage Manager
  it fills the window; the window's own controls make that the whole
  display. A phone's screen always has the whole display. An added screen
  (Use as a Second Screen) is the display's own shape, so in full screen it
  fills the glass edge to edge, under the home indicator, as a monitor's
  picture does.
- **Typing** uses your own keyboard, with autocorrect, dictation and IMEs. A
  word corrected on the space bar reaches the computer corrected. The
  **typing preview** above the key row is a text field: tap or drag the
  caret (or the space bar), select, delete or type over a selection, and
  the computer's field follows. **Hide** at its end hides the text (for a
  password), and the key beside it puts the keyboard away.
- **The key row** adds Esc, Tab, Ctrl, the arrows, Alt, function keys and
  Paste; a chevron at an edge says it goes on, and scrolls it. **Terminal Keyboard**, remembered per computer, turns correction off
  and sends every key at once.
- **The keyboard follows text fields.** When the computer reports a focused
  text field, the phone's keyboard comes up by itself.
- **A hardware keyboard, mouse or trackpad** works as on a computer: every
  mouse button as a press and a release, a trackpad's scroll fine and coasting
  after a flick, every key as its physical key. **Command Key** in Settings
  can swap Command and Control for a Linux or Windows computer. **Lock the
  Mouse** gives relative motion for games. iPadOS keeps Cmd+Tab, Cmd+H,
  Cmd+Space, the Globe key's shortcuts and the media keys for itself, so those
  never reach the computer.
- **Monitors:** opens in the Session Bar's panel, with a map, scrolling
  under the bar's buttons where the screen is short (a phone held
  sideways). In All Monitors, a two-finger hold on a monitor shows that one
  alone.
- **Picture,** in Settings: **Balanced** (as many frames as the screen
  shows, 120 on ProMotion, which a computer sends at 1080p), **Sharp Text**
  (60, at full size) or **Smooth Motion** (as many as the screen shows).
  While the picture shows, a display link asks a ProMotion screen for the
  rate the session asked for (`RefreshRate` in `StreamView.swift`): a
  picture shown at once on the display layer asks for no rate of its own,
  so the screen could otherwise sit at 60 and hold each frame for the next
  refresh. The Session Bar's
  **Picture** lists the [presets](using.md#screens) in its panel, each with
  what it does, and chooses one for this computer, which wins over
  Settings.
- **Touch Controller,** in the Session Bar, draws a controller over the
  picture for a game without one. **Edit Controller Layout**, under
  Picture while it is up, moves and sizes each control, for each way the
  iPhone or iPad is held ([Game Controllers](using.md#game-controllers)).
- **On cellular or Low Data Mode:** **Save Data** (the default) tells the
  computer to send less, or choose **Full Quality**.
- **Sound** plays through the app and mixes with other apps; the silent
  switch silences it.
- **Clipboard:** text and images, with iOS's paste control. **Share the
  Clipboard** in Settings turns it off.
- **Game controllers** connected to the device are passed to the computer.
  Hold Back and Start for a second to open the Session Bar. A DualSense's or
  DualShock 4's motion, touchpad and light reach a computer that presents
  them.
- **Use My Microphone,** in the Session Bar of a session with a Linux
  computer or a Mac (the kinds that take one), carries this device's
  microphone there ([Sound](using.md#sound)).

### Added Screens and Blanking the Monitors

A computer opens as plain remote desktop of **its own monitors**, exactly as
they are set up, and nothing changes on it. The Session Bar's **Monitors**
menu offers more: **Extra Screen Beside Monitors** and **Extra Screen as
Main** add a screen with this device's pixels and display scale, the way up
you hold it, so an iPad works in an iPad-shaped desktop; **Blank studio's Monitors** blanks the
computer's own. **Use as a Second Screen**, on each computer's menu, makes
this device a monitor beside the computer you are sitting at. [Using Pace
Remote](using.md#screens) says what each does and what the computer
remembers; a row the computer cannot do is muted, with its reason under it.

### Several Computers at Once

**On a phone** one thing shows at a time, and a switcher moves between open
computers, terminals and files. A swipe in from the left or right edge goes
to the one before or after.

**On an iPad** (a window at least 700 points wide), a strip of tabs stays at
the top, with:

- **Show All Side by Side** or **One at a Time**.
- **Terminal and Files Beside the Screen:** a side panel for the computer in
  front.
- **Open in New Window**, for Split View and Stage Manager.

Keys, the clipboard, sound and controllers follow the screen in front.

### The Laptop Pose

An iPhone that folds, stood up half open with its crease across the screen,
becomes a small laptop. The picture takes the half above the crease, and
below it is a deck laid out as a MacBook's: a function row, five rows of
keys, and a trackpad. Command's key is named for the computer (Win on
Windows, Super on Linux). The picture sits in a bezel on the lid, its top corners turning with the display's, and an added screen (**Extra Screen as Main**) is made the lid's own size, so it fills that bezel one pixel to a pixel. The key in Touch ID's place opens the Session Bar,
above the crease, which leads with Monitors, Mute, Picture and Guests: the
deck is the keyboard and the trackpad, so the bar offers neither, and the
lid is touched where a finger lands, as a touchscreen laptop's. Attach a hardware keyboard and the keys go away, leaving
the trackpad.

A terminal stood up the same way keeps its text above the crease and types
with the same deck below; its trackpad scrolls back through what the
terminal showed. Turning the phone, or folding and opening it, keeps the
session, the shell and the keys held down. Nothing a finger aims at sits on
the crease: held open as a book, the Session Bar, its panel and the dock at
the foot of the Fleet page move to one side of it.

### An External Display

With a display plugged into an iPad, the screen in front is shown there,
whole, and the iPad becomes its trackpad and keyboard. The display button
brings the picture back (**Show Here**). An iPad that extends its desktop
with Stage Manager gets ordinary windows instead: drag one onto the display.

### Groups and Quick Open

The Fleet screen has the same group filter as the desktop, and **Connect All**
opens a group: side by side on an iPad, and with the others a swipe away on a
phone.

The **Quick Open** widget puts your computers and groups on the Home Screen
or Lock Screen. Shortcuts and Siri know the same names: **Open studio in Pace
Remote**, **Connect All Lab in Pace Remote**. The widget holds names only,
with no key or address.

## The Terminal

**Open Terminal**, in a computer's menu or the Session Bar, opens a shell over
SSH with no need to open its screen, so a server or a computer nobody is
signed in to works too. Each tab's terminal keeps running on the computer, and
the tab attaches again after the app leaves the front or the network drops.
**Running Terminals…** lists them on every computer, including terminals
opened on your other devices. A tab's menu has **Find** and **Rename…**, Settings has
the terminal's text size, scrollback and bell, and open tabs and file lists
come back after the app restarts.

## A Computer's Files

**Browse Files** shows a computer's folders over SFTP. Download with a row's
menu or a swipe, upload from the Files app or photos with **+**, and rename,
copy a path or delete (a folder goes with what it holds, after saying how
much). Transfers are docked at the bottom while any are listed.

**When the app leaves the screen.** On iOS 26 and later, a transfer that runs
more than a few seconds carries on as a system task, with its progress on the
Lock Screen. Before iOS 26 it has the half minute iOS gives any app that is
leaving, and what is left carries on from its partial file when you come back.

**A guest asking to come in, with the app away.** iOS lets an app that
leaves the screen run for about half a minute. While an invite that asks
first waits, the app takes that time, and a guest asking then is a
notification with **Let In** (after the unlock) and **Turn Away**; the app
asks for notifications as you press **Make Invite Link**, and while they are
off the invite says so. After that the app hears nothing until you open it
again: the invite's connection to the computer opens again by itself, and a
guest still asking shows at once with a **Let In** that works. The invite
says so under its link. The computer's connected sign asks all along.

**Dropping files on a screen.** On an iPad with two windows showing, drag
files from Files or Photos onto a computer's screen. They go to that
computer's Downloads, as **Send Files** sends them.

**Dragging files out of a screen (iPad).** Carry a drag on the computer to
the edge of the picture and a chip appears with what is being dragged. Hold
it and drag it into another app: each file comes when that app asks for it.
UIKit starts a system drag only from a touch it has watched from the start,
which is why it takes a second touch. An iPhone shows one app at a time, so
it has no chip.

**A large copy on the computer** comes to the pasteboard at once. An app in
the background cannot answer a paste, and another app is in front whenever
something pastes, so a copy here cannot wait for one as a desktop's does.

## How It Works

The protocol, transport, device key and every flow come from the Rust crate
`crates/pace-client`, through Swift bindings UniFFI generates. The same core
serves the Android app.

- **One transform.** The view keeps one rectangle for the picture. The video
  is drawn in it, and every touch becomes a fraction of the stream through it,
  so a tap lands where it appears at any zoom.
- **Display.** `VTDecompressionSession` decodes in hardware, from a sample
  buffer over the frame's own bytes (no copy), and the picture goes to an
  `AVSampleBufferDisplayLayer` with no copy or queue. When a burst fills
  the layer's queue faster than the screen shows it, what waits is dropped
  for the newest picture, and the picture on screen stays. The log says
  every five seconds how long decoding took and how often a burst was
  dropped.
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
  nothing waits on the decode thread and the picture reaches the screen
  at the same refresh. Its layer keeps two drawables rather than three, so
  at most one picture waits for the screen behind the one shown. Until it has drawn, and whenever it cannot, the
  display layer's picture shows. The log says every five seconds what
  each draw cost the GPU and, on a device, how long a picture took from
  the decoder to the screen.
- **Video Codec.** A session offers every codec the device decodes, and
  Settings' Video Codec is asked for apart: a computer that cannot send it,
  or shares its picture with a device that does not decode it, sends
  another and says why, in a notice and in the statistics line.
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

## Measured

In the iOS simulator on an M1 Pro, which says nothing of a real phone's
display:

- **A trackpad tap,** from the finger lifting to the click being sent:
  12 ms at the median (7 to 23).
- **Sound delay,** by the app's own estimate: 130 to 150 ms with iOS's
  10 ms I/O buffer; 151 ms with the 2.7 ms buffer iOS gave a 5 ms ask,
  as a guest of a Linux host over the tailnet with the Mac loaded 20 to
  90, where what the buffer handed the device had no click in 112 s
  ([performance](performance.md#sound)).
- **Capture to the frame handed to the display layer,** from a Linux host
  over home Wi-Fi at 1080p60: 17 to 18 ms at the median, with decoding to
  the layer 6 to 7 ms. This is not glass to glass.

## Testing Aids

The simulator has no camera, so type the code in Add.

A debug build in the simulator gives its main thread half the stack an
iPhone gives it, so a view too deep for a device crashes in the simulator
first, in its `body`
([development.md](development.md#when-something-panics)).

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
| `-PaceMeteredPath YES` | Stands in for a metered path |
| `-PaceAudioIOBuffer 0.01` | Asks for another sound buffer, to compare |
| `-PaceSoundTap tap.raw` | Keeps a copy of every sample the sound hands the device in the app's temporary folder, for `scripts/sound-quality.py` ([performance](performance.md#sound)); it is copied before muting, so a muted app is measured too |
| `-PaceScaler linear` | Leaves the picture at another size to the compositor's bilinear scaling, as before the sharp filter, for pictures to compare (read in every build) |
| `-PaceKeyDays N` | Stands in for the days until the built-in Tailscale's key expires, to see the Fleet page's warning |
| `-PaceTouchTrace YES` | Writes a trace of trackpad steering to `Documents/touch-trace.txt` in the app's container: each finger sample, each step, where the pointer was drawn each display frame (from the shared core's path, `pointerDrawn`), the computer's word on its pointer, the monitors shown and each display frame. `scripts/touch-trace.py` reads it and reports cursor moves per frame, the pointer's step across the picture each frame and how evenly it goes, hops at a stroke's start, jumps between this device's place and the computer's, and stretches where the pointer stayed put while the finger moved (each with why: an outer edge, a gap between monitors, the computer's word). On a phone: `xcrun devicectl device process launch --device ID --terminate-existing BUNDLE -- -PaceTouchTrace YES`, then `xcrun devicectl device copy from --device ID --domain-type appDataContainer --domain-identifier BUNDLE --source Documents/touch-trace.txt --destination touch-trace.txt` (in the simulator, `simctl get_app_container` finds the file) |

A flow can be walked with no app at all, printing each screen:
`cargo run -p pace-client --example probe -- <data-dir> join <name> <address>`.
In a debug build, `notifyutil -p com.paceremote.debug.path-lost` and
`path-back` stand in for the phone losing its network.

## What Has Been Run

Once each, in the iOS 27 simulators (iPhone, iPad and the folding iPhone
Duo), against stand-in Linux computers and a Mac. On a real iPhone, one
guest's session only: the computer let it in from a cellular network
through a home router's opened port and sent it HEVC 4:4:4 for under a
minute, and the app crashed in the Session Bar (since fixed, and guarded
in the simulator). What the phone showed was not recorded.

| Area | What ran |
|---|---|
| First run and the fleet | Naming the device, joining by a code, creating a fleet, Add a Device, Remove, Make Admin Device, a recovery code with Face ID, Use Recovery Code, groups, Wake, Recent Activity, the lock chip, what a device that is not an admin device shows. Creating a fleet going on to Save Your Recovery Code with Share…, Later leaving a banner that can't be put away, a join code kept waiting through the app in the background, Add's QR code too, Leave the Fleet's words |
| A session | VideoToolbox decoding H.264, touch and trackpad, typing with correction, the Session Bar and key row, monitors, added screens, reconnecting, the clipboard, sound, a scripted controller, the touch controller, the largest text sizes |
| The decoder | Behind `pace-relay`: the picture stepped to 50% and back, rotation, a session hidden and shown, 5% loss, stalls; the H.264 recovery probe |
| Several devices | Joining a computer another device has open, Here Now, Disconnect Others; the 13-inch iPad's Use as a Second Screen while another device viewed Monitor 1 (a screen of its own, its Monitors menu muting Blank and One Screen with why), and against a computer with no room beside its monitors (No Picture From studio and why, nothing resized); One Screen muted up front, and not asked for, where a computer's monitors share one output |
| A session that can't start | "Couldn't reach studio" with Close and Try Again, Try Again connecting anew (against a Mac fleet whose computer never ran); Wake and the reconnecting banner's words not yet on iOS |
| Guests | Join as a Guest from an invite link, Let In, Keyboard and Mouse granted and taken back, Remove; the owner's bar with a guest watching |
| Which screens a guest sees | An iPhone as the guest of one monitor, let in from an Android tablet: This Screen Isn't Available while every monitor was shown, its monitor once it was |
| A session's labels in the core's words | The iPhone 18 Pro Max simulator against stand-in Linux computers through a UDP pipe: the Session Bar's buttons and switches, Share the Clipboard off for one session with its notice (Settings' value left on), Terminal and Files' menu, Files' rows with their dates and an empty folder, Running Terminals on studio and its End question |
| The typing preview as a text field | The iPhone 18 Pro Max simulator against a stand-in Linux computer through a UDP pipe, with a text editor there reporting its text and caret after each step, which matched the preview's each time: typing, a tap on a misspelled word and a spelling replacement picked, the key row's arrows then typing in the middle, a word selected and deleted, a word selected and typed over, Backspace in the middle and at the start (where the computer deleted the space before), an autocorrection on the space bar, the space bar's trackpad to the start and part way, three lines and the Session Bar's pill kept above them, Hide with typing going on unseen, a tap on the picture emptying it, and the Terminal still typing through the same field (Backspace with nothing typed reaching the shell). The simulator's hardware keyboard was turned off for it (Simulator's own menu does that; a headless one needed CoreSimulator's call) |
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

## Limits

- Almost nothing has run on a real iPhone or iPad, so its secure
  hardware, a real hinge and a real external display are unproven.
- HEVC 4:4:4 is offered where one test frame decodes in hardware. It has not
  run: the simulator has no such decoder.
- AV1 is decoded where the media engine has it (A17 Pro, M3 and newer). It
  has not run: neither the simulator's Mac (M1 Pro) nor any phone here has one.
- Release builds are signed by the publishing team and reach TestFlight;
  signed builds need the app group `group.com.paceremote.app`. The app
  declares `ITSAppUsesNonExemptEncryption` false: it carries its own TLS,
  SSH and WireGuard, all standard published encryption in a mass-market
  app, which is exempt, so App Store Connect does not ask each build.

[verification.md](verification.md) keeps the list of what to check.
