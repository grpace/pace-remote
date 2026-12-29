# Android App

Pace Remote for Android is a native app (Kotlin and Jetpack Compose) for
Android 8.0 and later: phones, tablets and phones that fold. It joins your
fleet and opens any computer in it: its screen, a terminal, and its files.
It can be an admin device. Android is a viewer: it opens computers and is
never opened.

| | | | |
|---|---|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="images/android/home-dark.png"><img alt="Home on a phone: studio with a large picture of its screen, and macbook, media-pc, server and workshop two across below it" src="images/android/home-light.png" width="200"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="images/android/fleet-dark.png"><img alt="Fleet on a phone: seven devices with their pictures, roles and status, and the recovery code under them" src="images/android/fleet-light.png" width="200"></picture> | <img alt="A session on a phone: studio's desktop with a browser on a trip plan, the Session Bar folded to a pill at the bottom" src="images/android/session.png" width="200"> | <img alt="A terminal on studio: a project's Git log and status, and a script that builds six pages, with the key row at the bottom" src="images/android/terminal.png" width="200"> |
| Home | Fleet | studio's screen | A shell on studio |

| | |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="images/android/laptop-pose.png"><img alt="A foldable stood up like a laptop: studio's screen above the crease, a full keyboard and a trackpad below" src="images/android/laptop-pose-light.png" width="420"></picture> | <img alt="A tablet showing studio and server side by side, each tile with its name, delay and buttons" src="images/android/side-by-side.png" width="420"> |
| The laptop pose | Two computers side by side on a tablet |

## Install

Pace Remote for Android comes as an APK on the project's
[release page](https://github.com/grpace/pace-remote/releases/latest),
signed with the project's own key. Google Play distribution is planned.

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
Install the update over the current APK to keep your fleet. If Android
reports a signature conflict, check where both copies came from before
removing either.

A copy installed from an APK does not update itself. When its channel offers a
newer version, the Fleet page says so, with **Get It** to open the release
page. It reads the same signed list of releases the desktops read and trusts it
by the same rules ([updates](updates.md)); it downloads nothing and installs
nothing. A copy from Google Play never shows this: Play updates it.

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
scan a code, and confirm with the screen lock
([Your Fleet](using.md#your-fleet)).

## Home and Fleet

**Home** is your computers and nothing else. The one you used last leads,
large, with **Terminal** and **Files** beside its name; the rest follow by
name, two across. Each card shows what that computer's screen looked like
when you last had it open here ([Last Pictures](security.md#last-pictures)),
or a drawing of the kind of computer it is. Tap a card to open its screen;
touch and hold it, or tap its dots, for everything else. A sleeping computer
is woken by the same tap. If your fleet has groups, a row of chips above the
cards shows one at a time, and **Open All**, at the top, opens every computer
the chosen chip shows. With more than six computers a search button joins it.

**Keep Last Pictures**, in Settings under Sessions, is on until you turn it
off, which deletes the pictures at once. They stay on this device, in the
app's own storage, and are left out of its backups.

**Fleet** lists every device, computers and others, with its role and how it
stands; its menu has what an admin device can change. Under the list are the
recovery code and your groups, and at the top **Add a Device** (the plus) and
the lock chip.

**On a tablet, or a foldable opened out,** a sidebar stands in place of the
dock: **Find or Do Anything** (Ctrl+K on a hardware keyboard), Home, Fleet,
and each computer with its picture and status. Tap one to open it, or to go
back to what was last in front there. The button at its top folds it into a
rail of the pictures alone, where a green lamp marks what is open; a window
under 900 dp wide has the rail always. In split screen or a small window the
app is laid out as on a phone.

## Using a Session

Tap a computer to open its screen. [Screens](using.md#screens) covers what
every device shares: the presets, full screen, added screens and the
monitors. This section is what is particular to Android.

- **Touch** works as on a laptop's trackpad, in direct mode or trackpad
  mode; the Session Bar switches, and [Touch](using.md#screens) has every
  gesture. **Settings, Touch and Trackpad** has Pointer (below), Pointer
  Speed, Natural Scrolling, Tap-and-Drag and Three-Finger Drag. Some phones take a
  three-finger swipe for a screenshot: turn that off in the phone's own
  settings if it gets in the way of a three-finger drag.
- **The Session Bar** is a pill at the bottom: a lamp, the connection's
  quality and delay, and the Keyboard button. Tap it to unfold the name, a
  switcher, statistics and the session's switches. While the screen has the
  whole display it rests out of sight a few seconds after the last touch; a
  touch brings it back, and a tap where it rests unfolds it. It stays while
  TalkBack is on. **Picture** and **Monitors** open in its panel. A 90 or
  120 Hz screen runs at the frame rate the computer sends, so a preset
  changed in Picture reaches the screen at once.
- **Full Screen** on a tablet, a foldable opened out or ChromeOS is sticky
  immersive: a swipe from an edge shows the system's bars for a moment. The
  first time, Android says how its bars come back.
- **Typing** uses your own keyboard, with autocorrect, suggestions, swipe
  and voice, and a word corrected on the space bar reaches the computer
  corrected. The **key row** above it adds Esc, Tab, Ctrl, the arrows, Alt,
  function keys and Paste. The **typing preview** over it is a text field:
  tap or drag the caret (or swipe the space bar), select, delete or type
  over a selection, and the computer's field follows. **Hide** at its end
  hides the text (for a password) and asks the keyboard for a password
  field's: no suggestions, autocorrect or capitals, and nothing learned,
  so every key arrives as pressed. **Terminal Keyboard**, remembered per
  computer, turns correction off and sends every key at once.
- **A hardware keyboard or mouse** works as on a computer, whatever has the
  focus on screen: every mouse button, side buttons included, a wheel in
  fine steps, the computer's pointer shape on Android's own pointer, and
  every key as its physical key, media keys too. On a Linux or Windows computer the Meta
  (Windows) key is the Windows key, so it opens the start menu; **Meta Key**
  in Settings makes it Ctrl instead, or swaps Meta and Control. Android keeps
  its Meta shortcuts (Meta+C opens Contacts, for one), so those never reach
  the computer. With a mouse attached, the Session Bar has **Lock the
  Mouse**, for games and 3D programs; Ctrl+Alt+Shift+R locks and lets go.
- **Touch Controller,** in the Session Bar, draws a controller over the
  picture for a game without one; **Edit Controller Layout**, under
  Picture while it is up, moves and sizes each control
  ([Game Controllers](using.md#game-controllers)).
- **Use My Microphone,** in the Session Bar of a session with a Linux
  computer or a Mac, carries this device's microphone there
  ([Sound](using.md#sound)).
- **Reconnecting.** A dropped link shows a banner over the last picture, and
  the session comes back by itself.

**Added screens.** **Extra Screen Beside Monitors** and **Extra Screen as
Main**, in the Session Bar's **Monitors**, add a screen with this device's
pixels and display scale, the way up you hold it, so a tablet works in a
tablet-shaped desktop. **Use as a Second Screen**, on each computer's menu,
makes this device a monitor beside the computer you are sitting at
([Screens](using.md#screens)).

### Game Controllers

A controller connected to the device is passed to the computer, up to four,
with rumble back through its motors. The Session Bar shows how many. Hold
Back and Start for a second to open the bar from the controller: the D-pad
moves along it, A chooses, B folds it, and the game sees the controller at
rest meanwhile.

On Android 12 and later, a controller's motion sensors and light reach a
computer that presents them. Its touchpad does only while **Lock the Mouse**
is on: Android hands an app that surface's fingers only under pointer
capture.

### An External Display

Plug in or cast to a display and the computer's screen moves there, whole,
while this device becomes its trackpad and keyboard. **Show Here** in the
Session Bar or the strip of tabs brings it back, and the choice is
remembered.

### A Computer in Its Own Window

On a tablet, a foldable or ChromeOS, **Open in New Window** (in a computer's
menu or its tab's) gives that computer a window of its own, beside this one
in split screen or as another floating window. Keys, sound and controllers
follow the window last touched.

### Several Computers at Once

On a phone a switcher moves between open computers. A tablet (or any window
at least 700 dp wide) goes between them in its sidebar, and the strip at the
top has what is open on the one in front: its screen, its terminals and its
files, with a plus for another. It also offers:

- **Side by Side,** at the top of the sidebar's computers once two screens
  are open: every one as a tile, which zooms as a screen shown alone does.
- **The side panel:** a terminal or the files of the computer in front,
  beside its screen.

### The Laptop Pose

Stand a folding phone up like a laptop and the session splits at the crease:
the screen takes the half above it, and below is a keyboard and trackpad
laid out like a MacBook's deck. The picture sits in a bezel on the lid, and
an added screen (**Extra Screen as Main**) is made the lid's own size, so it
fills that bezel one pixel to a pixel. The key in Touch ID's place opens the
Session Bar, which leads with Monitors, Mute, Picture and Guests; the lid is
touched where a finger lands, as a touchscreen laptop's. Attach a hardware
keyboard and the keys go away, leaving the trackpad. TalkBack names each key
and presses it with a double tap.

A terminal stood up the same way keeps its text above the crease and types
with the same deck; its trackpad scrolls the scrollback. Turning the phone,
or folding and opening it, keeps the session and the shell. Held open as a
book, the Session Bar, its panel and the dock move to one side of the
crease. Stood up like a laptop there is one thing at a time (no side panel
or side by side): the half above the crease is too short for two.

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

**Dropping files on a screen.** On a tablet or foldable in split screen or
a desktop mode, drag files from another app onto a computer's screen. They
go to that computer's Downloads, as **Send Files** sends them.

**Dragging files out of a screen (tablets and foldables).** Carry a drag on
the computer to the edge of the picture and a chip appears while the files
come. Hold it and drag it into the app beside this one. A folder stays
behind, and the chip says so: Android carries only files between apps. A
phone shows one app at a time, so it has no chip.

**A large copy on the computer** comes to the clipboard at once: an app in
the background cannot answer a paste, so a copy here cannot wait for one as
a desktop's does.

### A Guest Asking With the App Away

While an invite that asks first waits to be used, the app keeps listening
for it after you leave it (to send the link in another app, or with the
phone locked), with a quiet **Waiting for Your Guest** notification. A
guest asking is a notification of its own with **Let In** (after the
phone's unlock) and **Turn Away**; tapping it opens Invite a Guest. On
Android 13 and later the app asks for notifications as you press **Make
Invite Link**, and while they are off the invite says so. Listening ends
when the invite is used, ended or runs out ([Guests](using.md#guests)).

## Where Keys Live

- **The device key** is a P-256 key made in the
  [Android Keystore](https://developer.android.com/privacy-and-security/keystore),
  which signs with it and never gives it out.
- **The fleet key**, on an admin device, is encrypted under a Keystore
  key that works only after you unlock with your fingerprint, face or screen
  lock. The app may use it for 60 seconds, and leaving the app ends that.

[Security](security.md#where-keys-live) has the whole picture.

## Limits

- The app has run in the Android emulator, not yet on a real phone, tablet
  or foldable, and no real controller, mouse, external display or ChromeOS
  device has been used with it.
- A device with no hardware H.264 decoder opening a computer that encodes
  on its CPU shows each picture two pictures late: about a tenth of a second
  while the screen moves.

[Platform Status](platform-status.md) says what has been run on real hardware.

## Build From Source

To build the app yourself, or try it in the emulator against a stand-in
fleet, see [Building the Phone Apps](phone-apps.md#android).
