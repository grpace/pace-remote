# iPhone and iPad App

Pace Remote for iPhone and iPad is a native SwiftUI app for iOS 17 and
later. It joins your fleet and opens any computer in it: its screen, a
terminal, and its files. It can be an admin device. A phone or tablet opens
computers and is never opened.

| | | |
|---|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/home-dark.png"><img alt="Home on the phone: studio leads with a picture of its screen, and macbook, media-pc, server and workshop follow, workshop asleep" src="images/apple/home-light.png" width="240"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/fleet-dark.png"><img alt="Fleet on the phone: every computer and device with its role and how it is doing, a search field and filters" src="images/apple/fleet-light.png" width="240"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/terminal-dark.png"><img alt="A terminal on studio from the phone, with the key row over the keyboard" src="images/apple/terminal-light.png" width="240"></picture> |
| Home | Fleet | A shell, kept running there |
| <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/files-dark.png"><img alt="studio's Documents folder on the phone, with a file just downloaded" src="images/apple/files-light.png" width="240"></picture> | <img alt="The phone's switcher between four open computers" src="images/apple/several-switcher-dark.png" width="240"> | |
| A computer's files | The switcher | |

| | |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/ipad-home-dark.png"><img alt="Home on an iPad, with the sidebar of computers beside it" src="images/apple/ipad-home-light.png" width="420"></picture> | <img alt="studio's screen filling an iPad beside the rail of computers' pictures" src="images/apple/ipad-rail-dark.png" width="420"> |
| Home, with the sidebar | A screen, with the rail |
| <img alt="Four computers side by side on an iPad: two desktops, a game and a terminal" src="images/apple/ipad-side-by-side-dark.png" width="420"> | <picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/ipad-terminal-dark.png"><img alt="A terminal on studio on an iPad, with its Screen, Terminal and Files in the row above" src="images/apple/ipad-terminal-light.png" width="420"></picture> |
| Side by side | A terminal, with the screen and files a tab away |

## Install

Get Pace Remote from the [App Store](https://apps.apple.com/app/pace-remote/id6847438042) on
the iPhone or iPad. The App Store keeps it up to date, so the app itself
never says a newer version is out.

To try builds before they reach the App Store, join the
[public beta on TestFlight](https://testflight.apple.com/join/tZ6TfWzc): it asks you to install
Apple's TestFlight app first, then choose **Accept** and **Install**.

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

From the **Fleet** page a phone can do what the desktop app does: **Add a
Device**, **Remove**, **Device Access**, groups, **Wake**, **Recent
Activity**, and **Use Recovery Code**. **Leave the Fleet…** is in its menu
([Your Fleet](using.md#your-fleet)).

## Your Computers

**Home** shows the computers you can open. The one you used last leads, with its
last picture large and its **Terminal** and **Files** beside its name; the others
follow by name. Tap a card to open its screen, or to wake a computer that is
asleep. Touch and hold it, or press **···**, for everything else: a second
screen, inviting a guest, its groups, its name and address, and **Open the
Terminal on Tap** for a server you never look at. Pull down to check them all
now. With more than six computers a search button joins the **+** at the top.

**Fleet** lists every device, phones and tablets too, with its role and how it is
doing. **Add a Device**, the lock on fleet changes, **Recovery Code** and
**Groups** are there.

The small pictures are what each computer's screen last showed. They stay on
this device, out of its backups, and none is kept of a guest's visit, a sign-in
or lock screen the computer reports, or while a password is typed. **Keep Last Pictures** in Settings,
Sessions turns them off and deletes them
([Last Pictures](security.md#last-pictures)).

## Using a Session

Tap a computer to open its screen. [Screens](using.md#screens) covers what
every device shares: the presets, full screen, added screens and the
monitors. This section is what is particular to an iPhone or iPad.

**Touch** starts in trackpad mode on an iPhone, where one finger steers a
drawn pointer, and in direct mode on an iPad, where a touch lands where it
is. The Trackpad button in the Session Bar switches, and the app remembers.
[Touch](using.md#screens) has every gesture. **Settings, Touch and
Trackpad** has Pointer ([Touch](using.md#screens)), Pointer Speed,
Natural Scrolling, Tap-and-Drag and Three-Finger Drag. iOS's three-finger undo, copy and paste gestures are
turned off over the picture. iPadOS keeps its four- and five-finger
gestures (the Home Screen and the app switcher) unless **Settings,
Multitasking & Gestures** turns them off.

- **The Session Bar** is a pill at the bottom: a lamp, the connection's
  quality and delay, and the Keyboard button. Tap it to unfold the rest.
  While the screen has the whole display it rests out of sight a few seconds
  after the last touch; a touch brings it back, and a tap where it rests
  unfolds it. It stays while VoiceOver or Switch Control is on.

  <img alt="The Session Bar unfolded over studio's screen on a phone held sideways: the connection, Keyboard, Trackpad, Picture, Monitors, Controller, Mute and Disconnect, then Typing, Share the Clipboard and Use My Microphone" src="images/apple/session-bar-dark.png" width="640">
- **Full Screen** on an iPad is at the right of the tabs, in a tab's menu and in the
  unfolded Session Bar. In Stage Manager it fills the window; the window's
  own controls make that the whole display. A phone's screen always has the
  whole display.
- **Typing** uses your own keyboard, with autocorrect, dictation and IMEs. A
  word corrected on the space bar reaches the computer corrected. The
  **typing preview** above the key row is a text field: tap or drag the
  caret (or the space bar), select, delete or type over a selection, and
  the computer's field follows. **Hide** at its end hides the text (for a
  password) and makes it secure entry: no suggestions, autocorrect,
  capitals or "." after two spaces, and the keyboard learns nothing of it,
  so every key arrives as pressed (dictation and other keyboards are off
  meanwhile, as in any password field); the key beside it puts the keyboard away. When the
  computer reports a focused text field, the keyboard comes up by itself.
- **The key row** adds Esc, Tab, Ctrl, the arrows, Alt, function keys and
  Paste; a chevron at an edge says it goes on, and scrolls it. **Terminal
  Keyboard**, remembered per computer, turns correction off and sends every
  key at once.
- **A hardware keyboard, mouse or trackpad** works as on a computer: every
  mouse button as a press and a release, a trackpad's scroll fine and coasting
  after a flick, every key as its physical key. On a Linux or Windows
  computer, ⌘ (a PC keyboard's Windows key) is the Windows key, so it opens
  the start menu; **Command Key** in Settings makes it Ctrl instead, or swaps
  Command and Control. **Lock the
  Mouse** gives relative motion for games. iPadOS keeps Cmd+Tab, Cmd+H,
  Cmd+Space, the Globe key's shortcuts and the media keys for itself, so those
  never reach the computer.
- **Monitors** and **Picture** open in the Session Bar's panel, scrolling
  under the bar's buttons where the screen is short (a phone held
  sideways). In All Monitors, a two-finger hold on a monitor shows that one
  alone. Picture's **Balanced** preset gets 120 frames a second on a
  ProMotion screen, and the screen runs at the rate the computer sends, so
  a preset changed mid-session (Games, say) reaches the screen at once.
- **Touch Controller,** in the Session Bar, draws a controller over the
  picture for a game without one. **Edit Controller Layout**, under
  Picture while it is up, moves and sizes each control, for each way the
  iPhone or iPad is held ([Game Controllers](using.md#game-controllers)).
- **Game controllers** connected to the device are passed to the computer.
  Hold Back and Start for a second to open the Session Bar. A DualSense's or
  DualShock 4's motion, touchpad and light reach a computer that presents
  them.
- **On cellular or Low Data Mode:** **Save Data** (the default) tells the
  computer to send less, or choose **Full Quality**.
- **Sound** plays through the app and mixes with other apps; the silent
  switch silences it. **Use My Microphone,** in the Session Bar of a session
  with a Linux computer or a Mac, carries this device's microphone there
  ([Sound](using.md#sound)).
- **Clipboard:** text and images, with iOS's paste control. **Share the
  Clipboard** in Settings turns it off.

**Added screens.** **Extra Screen Beside Monitors** and **Extra Screen as
Main**, in the Session Bar's **Monitors**, add a screen with this device's
pixels and display scale, the way up you hold it, so an iPad works in an
iPad-shaped desktop. **Use as a Second Screen**, on each computer's menu,
makes this device a monitor beside the computer you are sitting at
([Screens](using.md#screens)).

### Several Computers at Once

**On a phone** one thing shows at a time, and a switcher moves between open
computers, terminals and files. A swipe in from the left or right edge goes
to the one before or after.

**On an iPad** (a window at least 700 points wide) your computers stay in the
sidebar, each with its last picture and how it is doing, and the row above the
screen has a tab for each thing open on the computer in front: its Screen, its
terminals and its Files, with **+** for another. Press a computer in the
sidebar to go to it; what you last had in front there comes back. Then there
are:

- **Side by Side,** in the sidebar once two screens are open: all of them at
  once. Press a computer to see it alone again.
- **Terminal and Files Beside the Screen:** a side panel for the computer in
  front.
- **Open in New Window**, for Split View and Stage Manager.

The sidebar folds into a rail of your computers' pictures, with a green lamp
on each that is open. A narrower window has the rail to start with, and its
button lays the sidebar over the page until you choose something. Narrower
still, the app is laid out as on a phone.

Keys, the clipboard, sound and controllers follow the screen in front.

### The Laptop Pose

<picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/duo-laptop-screen-dark.png"><img alt="An iPhone that folds, stood up like a laptop: the computer's screen above the crease, a keyboard and trackpad below" src="images/apple/duo-laptop-screen-light.png" width="340"></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="images/apple/duo-laptop-terminal-dark.png"><img alt="The same pose with a terminal on studio above the crease" src="images/apple/duo-laptop-terminal-light.png" width="340"></picture>

An iPhone that folds, stood up half open with its crease across the screen,
becomes a small laptop. The picture takes the half above the crease, and
below it is a deck laid out as a MacBook's: a function row, five rows of
keys, and a trackpad. Command's key is named for the computer (Win on
Windows, Super on Linux). The picture sits in a bezel on the lid, and an
added screen (**Extra Screen as Main**) is made the lid's own size, so it
fills that bezel one pixel to a pixel. The key in Touch ID's place opens the
Session Bar above the crease, which leads with Monitors, Mute, Picture and
Guests; the lid is touched where a finger lands, as a touchscreen laptop's.
Attach a hardware keyboard and the keys go away, leaving the trackpad.

A terminal stood up the same way keeps its text above the crease and types
with the same deck below; its trackpad scrolls back through what the
terminal showed. Turning the phone, or folding and opening it, keeps the
session, the shell and the keys held down. Held open as a book, the Session
Bar, its panel and the dock at the foot of the pages move to one side
of the crease.

### An External Display

With a display plugged into an iPad, the screen in front is shown there,
whole, and the iPad becomes its trackpad and keyboard. The display button
brings the picture back (**Show Here**). An iPad that extends its desktop
with Stage Manager gets ordinary windows instead: drag one onto the display.

### Groups and Quick Open

Once your fleet has a group, **Home** and **Fleet** show each as a button above
the computers. **Open All** opens what is shown: side by side on an iPad, and
with the others a swipe away on a phone. Touch and hold a group to rename or
delete it.

The **Quick Open** widget puts your computers and groups on the Home Screen
or Lock Screen. Shortcuts and Siri know the same names: **Open studio in Pace
Remote**, **Open All Lab in Pace Remote**. The widget holds names only,
with no key or address.

## The Terminal

**Open Terminal**, in a computer's menu or the Session Bar, opens a shell over
SSH with no need to open its screen, so a server or a computer nobody is
signed in to works too. Each tab's terminal keeps running on the computer, and
the tab attaches again after the app leaves the front or the network drops.
**Running Terminals…** lists them on every computer, including terminals
opened on your other devices. A tab's menu has **Find** and **Rename…**, Settings has
the terminal's text size, scrollback and bell, and open tabs and file lists
come back after the app restarts ([The Terminal](using.md#the-terminal)).

## A Computer's Files

**Browse Files** shows a computer's folders over SFTP. Download with a row's
menu or a swipe, upload from the Files app or photos with **+**, and rename,
copy a path or delete (a folder goes with what it holds, after saying how
much). Transfers are docked at the bottom while any are listed.

**When the app leaves the screen.** On iOS 26 and later, a transfer that runs
more than a few seconds carries on as a system task, with its progress on the
Lock Screen. Before iOS 26 it has the half minute iOS gives any app that is
leaving, and what is left carries on from its partial file when you come back.

**Dropping files on a screen.** On an iPad with two windows showing, drag
files from Files or Photos onto a computer's screen. They go to that
computer's Downloads, as **Send Files** sends them.

**Dragging files out of a screen (iPad).** Carry a drag on the computer to
the edge of the picture and a chip appears with what is being dragged. Hold
it and drag it into another app: each file comes when that app asks for it.
iPadOS starts a drag between apps only from a touch it has watched from the
start, which is why it takes a second touch. An iPhone shows one app at a
time, so it has no chip.

**A large copy on the computer** comes to the pasteboard at once: an app in
the background cannot answer a paste, so a copy here cannot wait for one as
a desktop's does.

## A Guest Asking With the App Away

iOS lets an app that leaves the screen run for about half a minute. While
an invite that asks first waits, the app takes that time, and a guest
asking then is a notification with **Let In** (after the unlock) and
**Turn Away**; the app asks for notifications as you press **Make Invite
Link**, and while they are off the invite says so. After that the app hears
nothing until you open it again: the invite's connection to the computer
opens again by itself, and a guest still asking shows at once with a **Let
In** that works. The invite says so under its link. The computer's
connected sign asks all along ([Guests](using.md#guests)).

## Limits

- The app has run in the iOS simulator, and on a real iPhone only briefly:
  a real phone's secure hardware, a hinge and an external display are not
  yet proven.
- HEVC, HEVC 4:4:4 and AV1 have not been decoded by the app: the simulator
  decodes H.264 alone. AV1 needs an A17 Pro, M3 or newer.

[Platform Status](platform-status.md) says what has been run on real hardware.

## Build From Source

To build the app yourself, or run your own build on your own device, see
[Building the Phone Apps](phone-apps.md#iphone-and-ipad).
