# Using Pace Remote

Everything after [Getting Started](getting-started.md): the app, screens,
the terminal, files, and the care of your fleet. Phones and tablets have
their own guides ([iPhone and iPad](apple.md), [Android](android.md)).

## The App

The desktop app is organized by your computers. Its **sidebar** is always
there: the search field, **Home**, **Fleet**, then each of your computers
with what its screen last showed, its name and how it stands, and at the
foot **This Computer** and **Settings**. A press on a computer opens it, or
brings back what was last in front there; its menu is under a secondary
click. The button at the top folds the sidebar into a rail of the pictures,
with a lamp on each that has something open; the mark at the rail's top
unfolds it. In a window narrower than 940 points it is always the rail.

The search field (**Ctrl+K** / **Cmd+K** on a page, **Ctrl+Shift+K** in a
terminal, **Ctrl+Alt+Shift+K** on a screen) opens the Command Palette, which
finds computers, open tabs and actions by any of their words: guest,
recovery, join, dark.

- **Home:** the computers you can open. The one you used last leads, large,
  with **Open Screen**, **Terminal** and **Files**; the others are cards. A
  press on a card opens the computer, wakes a sleeping one, or says why it
  can't be opened. **Open All** opens every one that is ready, side by side.
  Once your fleet has a group, a row of chips shows one group at a time. With
  more than six computers there is a search field; typing anywhere on the
  page searches too.
- **Fleet:** every device in one table, computers and phones alike, with its
  role and status. **Add a Device** (with
  bidirectional QR pairing, device-key fingerprint verification, inline
  name-clash resolution, and join code entry; a click on a join code, a QR
  code, a recovery code or the Fleet ID shows it in large print), the
  **Unlocked · X min Left** chip while unlocked (**Locked** once it ends),
  which explains itself when pressed and offers **Lock Now** there, and the
  fleet's menu (the recovery code, protecting the fleet's key, Running
  Terminals). Under the table, the recovery code and your groups. With more
  than six devices or a group, chips filter the table: **Computers**,
  **Phones and Tablets**, or a group.
- **Each device's menu**, on its card, its row and in the sidebar: open,
  terminal, files, wake, **Recent Activity…**, **Invite a Guest…**
  with native OS notifications when a guest asks to join, rename, remove,
  and under **More** a computer's address, **Device Access…**, its groups
  and the terminal from elsewhere.
- **This Computer:** one **Share This Computer** switch, **Keep Sharing at
  the Sign-In and Lock Screen** nested under it, the **Permissions** sharing
  still needs when one is off (the rows of Settings' Permissions page, with
  **All Permissions…**), and a calm **System
  Health** card that surfaces only actionable fixes inline with
  expandable diagnostics.
- **Settings:** theme and text size, **Keep Last Pictures**
  ([what is kept](security.md#last-pictures)), **When Closing the Window**
  (`Keep Running in System Tray` / `Keep Running in Menu Bar` or `Quit
  Pace Remote`), **Admin Unlock** duration, the terminal, touch and
  trackpad, the tray and the clipboard, **Fleet ID** (grouped in fours
  with Copy), **Tailscale** (with live status), **Permissions** (below),
  the video codec, and
  About with updates and Acknowledgements, the notices of the open source
  software it is built on.

**Permissions** (Settings, **Check…**) lists each permission Pace Remote
needs on this device right now, each as measured just now by the program
that holds it, never read from the system's settings: on a Mac, Screen &
System Audio Recording and Accessibility for the host (and for the system
service's copy when Keep Sharing at the Sign-In and Lock Screen is on), the
firewall, and the app's microphone; on Windows, the service, the firewall,
the ViGEmBus driver while game controllers are on, and the microphone; on
Linux, Wayland's screen-sharing consent and /dev/uinput for game
controllers; on an iPhone or iPad the camera, microphone and Local Network;
on Android the camera, microphone and notifications. Each row says
**Allowed**, **Needed**, **Not Asked Yet** or, on a Mac, **Not Counted**
(System Settings shows a switch on that belongs to a build an update
replaced), and has the one button that fixes it: the exact settings pane,
the system's own prompt on a phone, and on a Mac the program's path to add
with **Copy** and **Show in Finder**. First run opens it where something is
needed, by the same measure; while one is off Home and Fleet say so with
**Open Permissions**.

On an Android phone, **Home**, **Fleet** and **Settings** are the three
places of a dock at the foot of the screen, and **Add a Device** is the plus
at the top of the first two. On an Android tablet, or a foldable opened out,
they are in a sidebar with your computers, as on a desktop
([Android](android.md#home-and-fleet)).

Notices (a guest asking to come in, a transfer done) stack at the window's
bottom right; one that needs you carries the button that answers it.

Closing the window follows **When Closing the Window** (default: keeps the
app running in the tray, or the menu bar on a Mac, genuinely hiding the
Wayland toplevel on Linux instead of minimizing it). With computers open in
tabs it asks first, **Keep Open** being the default: "Hide Pace Remote? This
disconnects studio and server.", or "Quit Pace Remote?" where closing quits.
Hiding ends the screens' sessions on every system, since nobody sees them,
and keeps terminals and file transfers going except on Wayland, where the
window itself closes; quitting ends them all, and says so. The window leaves the
taskbar with it, and on a Mac the app leaves the Dock too, so nothing looks
open that isn't; the menu bar item stays. Opening Pace Remote again (from
the Finder, Launchpad or Spotlight on a Mac, the Start menu or launcher
elsewhere), the tray's **Open Pace Remote**, a link or a notification
brings the window back to the front, and on a Mac the Dock icon with it,
rather than starting a second copy. With **Show in the Tray** off, a Mac
keeps the Dock icon, the one way back. On a desktop with no
tray, closing quits, and Settings says so beside both choices. The tray menu offers
sharing status and a Start/Stop Sharing toggle (which runs headlessly
without forcing the window open), your fleet computers, **Add a Device…**,
**Invite a Guest…**, **Open Pace Remote**, **Settings**, **Quit**,
and—while another device has this computer open—who is connected. **Show
in the Tray** in Settings hides the icon. On Linux the tray needs a panel
that shows StatusNotifierItems: KDE Plasma does, and GNOME does with the
AppIndicator extension. Where no panel hosts one, closing the window quits.

A computer's status says how it is doing, the same on its card, in the
sidebar and in the Fleet table:

| Status | Meaning |
|---|---|
| Ready | Its host answered a moment ago. Click to open |
| Not Sharing | Tailscale sees it, but its host does not answer |
| Asleep | It does not answer, it said it can be woken, and something else in your fleet does answer. Press it to wake it |
| Offline | It does not answer, or Tailscale says it is off or disconnected |
| Not Answering | Its host does not answer and Tailscale has nothing to say |
| Not Admitted | It answered, and doesn't let this device in. Its card says what to do |
| Online | A viewing device Tailscale says is connected |
| Waking | You chose Wake, and it has not answered yet |
| Connecting, Open Now | A session from here is starting, or showing its picture |
| Open on laptop | Another of your devices has it open. Opening it joins that device there |
| Open on Guest Sam (Phone) | A guest you let in is watching it. Opening it joins them there |
| Reconnecting | A session from here dropped and is coming back |
| No Picture | A session is connected and the computer sends no picture |

A computer that stops answering keeps its card, with how long ago this
device last heard from it ("Seen 12 min ago"). What needs the computer is
disabled until it answers. When none of your computers answers, a banner
above them says so, and **Reconnect** checks them again.

**On an iPhone or iPad** the same words are on **Home**, where a tap also tries a
computer the last check found silent, since that check can be minutes old
([Your Computers](apple.md#your-computers)).

## Screens

What you open on a computer is a tab at the top of the window, after its
name: its screen, its terminals, its files. **+** after the last tab opens
another there. Tabs move by dragging. The strip shows one computer at a time:
press another in the sidebar and its own tabs take the row, the one you last
had there in front. The next and previous tab keys go through all of them,
one computer's after another's. With two screens or more open, **Side by
Side** at the top of the sidebar's computers shows them all at once; pressing
a computer shows it alone again.

Keys, Capture Keys, the clipboard, sound and game controllers follow the
screen you last clicked, which the grid outlines. Copy on one computer,
click another, and paste there.

**Pop Out** moves a screen to a window of its own, on the monitor the app
is on, with what its tab had on: muted or not, the clipboard choice, Capture
Keys, a second screen. A window of its own draws straight from the GPU where
it can, while a tab reads each picture back into memory first (a few
milliseconds, and some of a processor core), so pop out for a game or the
lowest delay. **Back to Pace Remote** in its **More** menu returns it to a
tab.

**Full Screen** gives the computer's screen the whole display, as if you
were sitting at it. It is one press from a screen's bar in a tab, the tab's
menu, the Session Bar of a window of its own, or Ctrl+Alt+Shift+F; a Mac's
green button and a desktop's own full-screen key or window menu do the same.

- **Every key goes to the computer,** Alt+Tab and the Super (Windows) keys
  included. Ctrl+Alt+Shift+F leaves, and resting the pointer on the top
  edge brings the Session Bar down (under the menu bar on a Mac). From a
  tab, the app's own window goes full screen with the sidebar and the tabs
  away, the same session going on, and leaving brings the tab back as it
  was.
- **Nothing but the picture.** The pointer hides when it rests, and only the
  first time on a device does a quiet notice say how to leave. Where the
  picture's shape is not the display's, the bars around it are the near-black
  of a monitor's bezel. The picture fades in as the switch settles, quicker
  with the system's reduced motion on.
- **A screen this size.** When the computer's screen is another shape than
  this display, or much larger or smaller, going full screen offers **Add a
  Screen This Size**, once for each computer: an added screen at this
  display's size, one of its pixels to each of the display's. The Monitors
  menu goes back to the computer's own.
- **Another monitor.** With more than one monitor here, **Move Window to Next
  Monitor** in the Session Bar's **More** menu moves the window, or the full
  screen, to the next.
- **On an iPad or an Android tablet**, **Full Screen** is in a tab's menu
  and the unfolded Session Bar: the sidebar, the strip, the side panel
  and the system's bars go, and **Exit Full Screen** in the Session Bar brings
  them back. A phone's screen always has the whole display. On both, the
  Session Bar's pill rests out of sight a few seconds after the last touch,
  and a touch brings it back (it stays while a screen reader is on).

**Keyboard Shortcuts** (F1 or `?` on a page, and in the Fleet page's menu and
the **+** menu) lists every key the app keeps for itself.

**Capture Keys** (the keyboard button over a screen, the tab's menu, or
Ctrl+Alt+Shift+G) sends every key to the computer, Alt+Tab and the Super
(Windows) keys included: a keyboard grab on X11, the shortcuts-inhibit
protocol on Wayland, a keyboard hook on Windows, and on a Mac an event tap
that needs the Accessibility permission for Cmd+Tab. **Lock the Mouse**, in
the tab's **More** menu or Ctrl+Alt+Shift+R, keeps the pointer in the picture
and sends how far the mouse moves, for games and 3D programs.

**Fit to Window** and **Actual Size**, under the Session Bar's **Picture**
button, decide how a computer's screen smaller than the space shows: as large as the
space allows, or one of its pixels on one of this screen's, sharpest, with a
border. Each is remembered for the computer, in the app and a window of its
own alike. They show only while the screen is
smaller than the space: a larger one is always fitted into it. Until you choose, full screen and a window of its own fill, and
a tab fills when the picture would grow by half or so (1.4 times).

**Picture**, a button on the Session Bar on every device, is remembered for each computer, a window of its own included,
and takes effect at once. Each preset says under its name what it is for, what it
keeps on a slow connection, and the numbers it asks for from this device.
Play a game controller on a computer with another preset, or lock the mouse
and let it go, and **Use Games** is offered, once for each computer. On a phone or tablet,
Settings' **Picture** is the preset for computers you have chosen none for:

| Preset | Frame rate | Ceiling | On a slow link |
|---|---|---|---|
| Balanced | This device's setting: 60 on a computer, all the screen shows on a phone or tablet (120 on a ProMotion iPhone) | What the picture needs: 20 Mb/s for 1080p at 60, 28 at 120, 40 for 4K at 60 | Frame rate first; size first above 60 |
| Work | 60 | 80 Mb/s | Frame rate first, so text stays sharp |
| Games | As fast as the screen shows | What the picture needs, as Balanced: 28 Mb/s for 1080p at 120. More would only make each frame later | Size first, so motion stays smooth |
| Save Data | 30 | 3 Mb/s | Frame rate first, and nothing sent only to test the network |

**The size follows the frame rate.** Above 60 frames a second the computer
sends a 1080p picture (about two million pixels, the screen's shape kept),
so Games aims at 1080p at 120; at 60 or fewer it sends as
much as your screen shows, so Work aims at 4K at 60. A
computer sends up to 120 frames a second unless its owner changes it (`pace
share set fps`).

A preset takes effect at once, without connecting again: the picture
changes at its next keyframe, and nobody else viewing the computer sees
you leave and come back.

These ceilings apply while the computer's owner has left `pace share set
bitrate` on `auto`. A bitrate the owner chose is the limit for everyone; on `auto` a guest is sent 20 Mb/s at most.

| Shortcut | What it does |
|---|---|
| Ctrl+Alt+Shift+F | Full screen on this monitor, or back to the tab or window it came from |
| Ctrl+Alt+Shift+G | Releases the keyboard and mouse when grabbed; otherwise turns on Capture Keys. This always gets you out |
| Ctrl+Alt+Shift+B | Pop Out, and in the window, Back to Pace Remote |
| Ctrl+Alt+Shift+A | Side by Side, or one at a time |
| Ctrl+Alt+Shift+Page Up, Page Down | The previous or next tab |
| Ctrl+Alt+Shift+R | Lock the Mouse, for games and 3D programs |
| Ctrl+Alt+Shift+M | Opens or closes the Session Bar from the keyboard |
| Ctrl+Alt+Shift+S | Mutes or unmutes the computer's sound |
| Ctrl+Alt+Shift+N | Shows the computer's next monitor, in their numbers (Monitor 1 is its main one, the rest left to right), then all of them. Also on an iPad's or Android tablet's keyboard |
| Ctrl+Alt+Shift and a click | With all monitors shown, shows the one clicked; otherwise goes back to all |
| Ctrl+Alt+End | Sends Ctrl+Alt+Del to the computer |
| Ctrl+Alt+Shift+Q | Disconnects |
| Hold Back and Start for a second | Opens the Session Bar from a game controller |
| Hold Back and the right shoulder for a second | The controller moves the pointer, for a game's menus: left stick to move, A to click, B to right-click, X for the middle button, right stick to scroll. The game sees it at rest until you hold them again |

None of these reach the computer: Ctrl, Alt and Shift wait on this device
while nothing else is held, and a shortcut takes them, so the window there
never sees them pressed (a lone Alt would open its menu). Pressed with
another key, a click or the wheel, they go at once, in order; while the
mouse is locked to the picture they go as they are pressed, as a game
needs.

**The Session Bar.** Rest the pointer on the top edge of a screen. It
shows a lamp (with the computer's name, in a window of its own), a four-bar
signal meter and the delay, then
Full Screen, Pop Out, keyboard grab, Sound, Monitors, Controllers (while one is
connected), Picture (the presets), Statistics
(what you get beside what you could, as "42 of 60 fps", then the delay, the
connection and how the picture is made, with **Keep in View** to leave one
line of it over the picture while you play, and **Path**—`LAN Direct`,
`Tailscale Direct`, `Tailscale Relay`, `Tailscale` (on phones or built-in
Tailscale without a local daemon API), `Direct`, or `Loopback`—codec,
bitrate, and delay, with [Copy for
AI](troubleshooting.md#asking-for-help) at their foot), More (Send Ctrl+Alt+Del, Invite a Guest…, Move Window to
Next Monitor, Lock the Mouse, Share the Clipboard, Use My Microphone, and Here
Now with Disconnect Others) and Disconnect. While
it is closed, a small handle at the top middle of the picture shows where it
is; click it to bring the bar down. Ctrl+Alt+Shift+M opens it from the
keyboard, its first button taking the keys (Tab walks them, Escape gives them
back to the picture). Each tile of Side by Side has a bar of its own.
Invite a Guest… in a
window of its own opens Invite a Guest in the app's window. With the mouse locked, the
computer's own pointer is drawn in the picture, for a game's menu that shows
none of its own.

**Touch.** On a phone, a tablet or a touchscreen laptop, fingers do what they
do on a laptop's trackpad, and every device behaves the same. A phone starts
in **trackpad mode**, where one finger steers a drawn pointer. A tablet or a
touchscreen laptop starts in **direct mode**, where a touch lands where it is,
and so does a folding phone's lid stood up like a laptop, whose deck is the
trackpad. On a phone or tablet, the Trackpad button in the Session Bar
switches; on a
touchscreen laptop, **Trackpad** in a screen's More menu (in the app's tab
or the screen's own window) does, for both.

| Gesture | Direct mode | Trackpad mode |
|---|---|---|
| Tap | Left click where you tap | Left click at the pointer |
| Double tap | Double click on the same pixel | Double click |
| Two-finger tap | Right click | Right click |
| Three-finger tap | Middle click | Middle click |
| One finger moving | Drags | Moves the pointer |
| Touch and hold | Right click, after a ring fills | Picks up a drag; move, then lift |
| Tap, then touch again within a quarter second and move | | Drags, from where you tapped |
| Three fingers moving | | Drags |
| Two fingers moving | Scrolls, coasting after a flick | The same |
| Pinch | Zooms this device's view (a desktop's touchscreen and trackpad too, in the app's tabs) | The same |
| Two fingers held still | Chooses a monitor of an all-monitors picture | The same |

In trackpad mode the pointer moves as far across as down for the same
stroke, whatever the shape of the screen shown, and speeds up the way a
Mac's trackpad does. Moving slowly, it goes a little less far than your
finger, so you can land on a single pixel; the quicker the stroke, the
farther it goes, smoothly, up to about six times as far on a quick flick,
so a wide desk of monitors is crossed in one. Pointer Speed scales all of
it. The pointer starts moving as soon as your finger does, and a tap that
slid a little is still a click, where the pointer was. Zoomed in, the view
follows the pointer as it nears an edge, easing in, so the pointer stays
toward the middle of what you see.

**Pointer** (Settings, Touch and Trackpad, on a phone or tablet) chooses
which pointer you see. **Computer's Pointer**, the default, is the
computer's own, drawn into the picture: exactly where it is and as it
looks, a moment behind your finger. **Drawn Here** is drawn by your phone
or tablet, at a pointer's usual size at any zoom, and moves the instant
your finger does. A computer that cannot draw its pointer into the
picture gets the one drawn here either way.

Showing one of the computer's monitors, the pointer stays on that
monitor: steered into an edge it stops there, and moves away the moment
your finger turns back, so a scroll bar or a window's close button at
the edge is easy to hit. To work on another monitor, pick it from the
Monitors menu (Ctrl+Alt+Shift+N on a keyboard), or choose All Monitors and
steer across them. With all the monitors shown, the pointer stays on
them, never in the empty space between monitors of different sizes: it
slides along the nearest monitor's edge instead.

With Tap-and-Drag on, a tap presses at
once and lets go a quarter second later, so a touch in that time carries
the same press on as a drag, as a laptop's trackpad does; off, a tap is a
whole click at once.

A drag in trackpad mode has two helpers. Lift your finger while it is still
moving and the button stays down for a moment, with a **Dragging** chip, so
you can put it back and carry on. A finger that stopped first lets go at once.
Hold a drag at the edge of the screen and the pointer keeps going that way,
as fast as it was moving, then faster.

On an iPhone or iPad, while a computer's screen fills the app, a finger
near the screen's edge goes to the picture at once: Notification Center,
Control Center and Home take a second swipe there.

When the keyboard comes up, the field you tapped stays where it is if the
keyboard leaves it in sight; otherwise the picture slides up just far
enough to show it above the keyboard, keeping its size. Put the keyboard
away and the view you had comes back.

**Settings, Touch and Trackpad** has Pointer Speed, Natural Scrolling,
Tap-and-Drag and Three-Finger Drag (and Pointer, above, on a phone or
tablet), on a phone, a tablet and a touchscreen
laptop; on a laptop it also has **Use as a Trackpad**. The laptop's group
shows once Pace Remote knows of its touchscreen (the system says so, or a
touch has arrived), and the app's tabs and the screen's own window share it.
A Mac with a touch display (macOS 27), or an iPad in Sidecar, takes touches
the same way. A computer being opened gets clicks and drags from them, a
Mac included: no system offers a public way to post a touch.

**Zooming.** A pinch zooms this device's view of the picture, up to eight
times, and what is under your fingers stays there; on a desktop, a pinch on
a touchscreen or on a Mac's trackpad does the same in the app's tabs and
tiles. Pinch back out to see it whole. Ctrl and the wheel go to the
computer, whose own programs zoom with them.

**A real mouse and keyboard.** A mouse or keyboard attached to the device
works as if it were plugged into the computer. Every mouse button goes as a
press and a release, side buttons included, so a held button stays held. A
wheel scrolls in notches and a trackpad scrolls finely, sideways too. The
computer's own pointer shape shows over the picture. Every key goes as its
physical key, with left and right modifiers apart and media keys included,
and the computer does the key repeat. On a phone or tablet, **Command Key**
(**Meta Key** on Android) in Settings says what ⌘ presses on a Linux or Windows
computer: the Windows key, as a PC keyboard's own key is there (the default), or
Ctrl. **Swap With Ctrl** exchanges Command and Control for an Apple
keyboard. A few system shortcuts never reach an app: the guides for
[iPhone and iPad](apple.md#using-a-session) and
[Android](android.md#using-a-session) name them.

**Plain remote desktop is the default.** A computer opens on its own
monitors, exactly as they are set up, and nothing changes on it. Whoever is
at the computer keeps working: its keyboard and mouse and your device
control it together, by design. With several
monitors you get all of them as one picture when your screen shows them at
three quarters of their size or better, and otherwise the primary monitor, so
a phone stays readable. An added screen is never the default: it comes back
only on a device that chose it there, and that device says so and offers
**Show Its Own Monitor**.

**The Monitors menu** groups its choices by what they do at the computer.
It grows with the text size, and on a phone or tablet at the largest text
sizes it opens as a sheet of its own, so every name and sentence reads whole.

**studio's Own Monitors** (with your computer's name). All Monitors, then
each monitor, with a map of them laid out as the computer's display
settings have them: portrait monitors stand tall, and each sits at its own
height. Monitor 1 is the computer's main monitor; the rest are numbered
left to right. You see and control what's there, and nothing changes on
the computer. On Wayland, the monitors offered are the
ones shared in the desktop's dialog.

**Add a Screen to studio.** For when you want more than the computer's own
monitors. It gets one more screen the shape of the device you are on, until
the last device leaves: a tablet gets a tablet-shaped desktop, a phone one
the way up you hold it, and a computer with no monitor has a screen to work
in. The map shows it with a dashed border, where it really sits, and All
Monitors includes it (on KDE and GNOME the desktop's sharing dialog gives one
picture at a time, so All Monitors there goes back to the computer's own).
While you are on one, **Added Screen** shows beside the computer's name.
Choose how it joins the desktop, and change it at any time:

- **Extra Screen Beside Monitors.** Like plugging in one more. It starts
  empty, nothing on the computer moves, and anyone at it keeps their screen.
- **Extra Screen as Main.** The taskbar (Windows), menu bar (macOS) or panel
  (Linux) and new windows move to it, which only you can see. On a Mac, open
  windows do too. If someone is using the computer, you are asked first, and
  they are told until they dismiss it.

The computer's sign tells whoever is at it what a device did. If a screen is
added with no word on how it joins, it is the main one only while nobody is
using the computer (no keyboard or mouse there for five minutes, or locked)
or its monitors are blanked, and otherwise beside them. Leaving puts
everything back as it was. A connection that drops keeps the screen
for 60 seconds, so you come back to your windows; the computer's own
monitors show again at once. Where a computer cannot add a screen the rows
are muted and say why
([Linux](linux.md#a-screen-the-viewers-size), [Windows](windows.md#a-screen-the-viewers-size),
[macOS](macos.md#a-screen-the-viewers-size)). From a terminal: `pace open
studio --my-size`.

**An added screen is never stood in for.** A device on an added screen, or
used as a second screen, only ever shows that screen. Turning the device
on its side turns the screen with it, and its windows stay. If the screen
cannot be made, or made again (when the device turns, or after the
computer sleeps), the device shows **No picture from studio** with the
computer's reason and **Try Again**, never one of the computer's own
monitors, and its taps and keys reach nothing until the screen is back.
Blanked monitors stay blank meanwhile.

**Use as a Second Screen.** On each computer's menu in every app, for when
you are sitting at that computer with a tablet, phone or laptop beside it:
it opens straight onto a screen added to the right of the main one, and
says so. The
computer's own monitors stay on, its keyboard and mouse keep working, and
touch lands where you touch. To move the screen, use the computer's display
settings. It is close to Apple's Sidecar and Windows' second-screen apps,
over any network and between any of your devices. A second screen is for
now: it changes nothing the computer remembers. It works while another of
your devices has the computer open too: a phone used as a laptop on
Monitor 1 and a tablet as its second monitor each show their own screen,
each at its own quality. Where the computer lists it among its monitors
(X11, Windows, macOS), the other devices see it in their Monitors menu as
**Added Screen (tablet)**; their One Screen and blanking leave it on
everywhere. A second screen plays no sound; the computer, or the device that
opened it, does. Where nothing can go beside the computer's monitors (a
virtual display server's one screen, Windows without the display driver),
the device says **studio can't add a second screen** and why, and nothing
on the computer changes. From a terminal: `pace open studio
--second-screen`.

**A Mac with no screen of its own lit** (a MacBook with its lid closed and
no monitor) has nothing to put a screen beside: macOS moves the menu bar,
the Dock and every window to the added screen, which becomes the Mac's
main and only one. So before it adds one beside the Mac's monitors, or as
a second screen, the device asks: **Use This Device as studio's Only
Screen?** **Use as the Only Screen** goes on, with the whole desktop on
the device until you disconnect; **Cancel** leaves the Mac as it is and
shows nothing of its desktop.

**Blank studio's Monitors.** A switch in the same menu blanks the computer's own
monitors, so nobody in the room reads along. Its keyboard and mouse still
work, as they always do alongside your device. The monitors show again when the last device leaves, when a connection drops,
and if the host stops for any reason. On a Wayland desktop this needs a
screen added for you, and moves open windows to it. From a terminal: `pace
open studio --privacy`.

**One Screen While Connected.** A switch in the same menu turns studio's
other monitors off while you're in, so every window gathers on the one you
see; **Sized to This Device** also switches that monitor to the mode
nearest your screen's shape, where it has one (a Mac's other displays
mirror the one you see instead, since macOS turns no display off). Pick
the monitor first, then turn it on. Someone at the computer keeps working
on the monitor left on, with its own keyboard and mouse. Everything comes
back exactly as it
was when you leave, when the connection drops (within half a minute), if
the host crashes (at once), and if the computer loses power with it on
(at the next start). Your device remembers it for each computer. Not at
the sign-in or lock screen, and not for guests or a second screen. Where
the computer can't (its monitors are parts of one screen, as on a virtual
display server) the switch is muted and says why. If it tries and fails,
your device says **Couldn't turn on One Screen on studio** and why, and
stops asking for it on that computer until you turn it on again.

**Your last choice follows you.** The computer keeps what you last chose
(the monitor or added screen, how it joins, whether its monitors are blanked) and the next
connection opens the same way from any of your devices, with a notice saying
so and a way back. An added screen is always the size of the device
connecting now. A remembered main screen never takes over a computer someone
is using: it opens as another screen and offers to make it main. If a
monitor or All Monitors you last used cannot be shown, it opens on the
primary monitor and says why; an added screen that cannot be made shows no
picture, as above. A guest's choices are its own and never become yours.

**Several of your devices at once.** Opening a computer that another of
your devices has open joins it: the laptop on the desk, the tablet on the
sofa and the phone in your hand all show the same screen and all control
it, up to eight devices. A second screen is the exception: it shows a
screen of its own (above). There are no turns: every key and click lands,
and the pointer goes where it was last moved. Each device is told when
another arrives or leaves, the Session Bar says who is **Here Now**, and
a device that is only watching sees the pointer move.

- **Disconnect Others** (in the Session Bar, under More or Here Now) ends
  every other device's session, for the one you left open in another
  room. Each says which device disconnected it and offers Open Again.
  From a terminal: `pace open studio --disconnect-others`.
- **The picture is the computer's.** Which monitor it shows, an added
  screen and blanked monitors are the same for every device: any of them
  changes it, and the last choice wins. A device that joins takes the
  picture as it finds it.
- **A slow connection keeps to itself.** A phone on a weak link, a
  device that cannot decode what the others can, or one whose decoder
  can't keep up, gets a second, smaller video of the same screen, and the
  picture on the desk stays as it was.
  The device moves back by itself when its connection recovers. A
  computer makes two videos at most, and only while a device needs the
  second; where its GPU has no encoder to spare, every device shares one
  video again, the slowest connection sets it, and the statistics say
  which device holds it down. A device that joins lowers the picture for
  a few seconds while its link is measured.

**When nothing arrives** from the computer for two seconds, the picture
stays as it was under a banner that says so, with **Disconnect**, and the
lamp turns amber. What you type or click meanwhile is dropped, never sent
late in one burst when the link comes back. **When the connection
drops**, the window keeps the last picture and reconnects by itself until
it gets back or you close it; the banner says since when nothing arrived,
and why. A drop of up to 30 seconds does not end the session at all.
Nothing typed while the link is down is sent later, and held keys are let
go on the computer. When nothing answers and your fleet knows how to wake
the computer, the banner offers **Wake** beside **Reconnect Now**; every
banner has **Disconnect**. A first connection waits up to 10 seconds for
the computer, and says it is still trying after three.

**When a session can't start or ends**, the window says what happened
and offers only what can help: **Try Again** where trying again may work,
**Open Again** after another device disconnected this one, **Disconnect
Others** when the computer is full, and **Wake** when it doesn't answer
and can be woken. A refusal, such as a removed device or a changed key, is
not retried: the window says why and what to do, with **Close** alone. Two
devices on versions of Pace Remote that can't talk to each other are told
which one to update. Every ending's words are in
[Journeys](journeys.md#when-it-fails).

**On a slow connection** the computer follows the network by itself,
lowering the bitrate before packets are lost, then the frame rate. A
small gauge beside the Session Bar's delay (on a phone's pill too, and at
the picture's top right corner on a desktop while the bar is away) marks
the picture as turned down for as long as it is, with "Lower Quality"
beside it for a few seconds as it begins; it never covers the picture. In
full screen on a desktop those few seconds are all of it. It shows once the
connection costs frames, size or enough bits to see, not for a picture a
little under its preset's ceiling.
Tap the bar open, or point at it on a desktop, for why: how much the
connection carries now, or whose connection sets the picture. The same
gauge shows when the computer itself is what can't keep up, encoding its
picture beside a game or other heavy work: it then makes fewer frames or a
smaller picture, and says so, rather than blaming your connection. The
statistics have the numbers. On a connection your
system marks as metered, or with `pace open --metered`, it starts at
2 Mb/s at most and sends no test bursts. The limits are the `bitrate`,
`min-bitrate` and `adaptive` [host settings](getting-started.md#host-settings).

**On a device that can't decode the picture as fast as it comes** (a
busy computer decoding in software, an older phone), the computer sends
it fewer frames a second, then a smaller picture, until it keeps up: the
Session Bar's gauge says it ("studio's picture is turned down so this
device keeps up."), and the statistics have
the numbers ("15 of 60 fps"). The connection isn't blamed: the Meter stays its grade. A
picture that has waited half a second to be decoded is skipped for the
present instead of showing what is old. If it still can't keep up, the
gauge's label reads "Can't Keep Up" ("This device can't keep up with
studio's picture"); the session goes on, and closing other apps may help. Once it keeps up for a few seconds, the
computer tries more again, until it sends the whole picture.

**The video codec** is chosen for you: the best one both devices handle
in hardware for the network you are on. AV1 or HEVC on a slow link, where
they save the most, and HEVC in 4:4:4 on a fast one, which keeps colored
text sharp. It can change during a session when the network changes a
lot, with one fresh picture. To use one codec, set **Video Codec** in
Settings on the device you are viewing from, or `pace open --codec av1`.
When the computer can't send it (it doesn't make that codec, or another
device watching at the same time doesn't decode it and the computer
can't make a second picture), it sends one your device decodes and says
why, in a notice and in Statistics. `pace share set codec av1` on the
computer is strict: a device that can't decode it is told so and not
let in.

**A screen shown at another size** than the computer's (a window smaller
than its screen, a zoomed-in tab, a reduced stream at full size) is drawn
through a sharp filter of Pace Remote's own, on the GPU, so small text
stays crisp instead of turning soft. One of the computer's pixels on one
of yours, the default where it fits, is drawn exactly as it is.
`pace open --scaler linear` (or `PACE_SCALER=linear` for the app) draws
with the GPU's usual smoothing instead. A window drawn by the processor in a
GPU's place (a virtual machine with no graphics driver, say) keeps that
smoothing, which costs it far less, in the viewer and the app's tabs alike;
`pace open --scaler sharp` (or `PACE_SCALER=sharp`) asks for the sharp
filter there too.

**Viewer options** for `pace open`: `--vsync` waits for the display's
refresh (`PACE_VSYNC=1` for the app's window, which otherwise shows a
picture as it arrives, as the viewer does); with Games or
Balanced above 60 frames a second it also paces pictures to the refresh,
so a jittery link's frames land one to a refresh, as the phone apps always
do, `--decoder` picks a video decoder, `--codec` asks for one codec, `--bitrate` asks for a lower cap, `--my-size` and `--privacy` ask for
a screen your size and the privacy screen, `--scaler` picks the filter for
a screen at another size, and `--no-audio`, `--no-clipboard` and
`--no-gamepads` keep those to this device.

## The Terminal

**Open Terminal** in a computer's menu (Shift+Enter on its card) opens a
shell in a tab, over the fleet's SSH. It is a full terminal: colors,
`vim`, `htop` and `tmux`, 10,000 lines of scrollback, mouse reports, and
find with Ctrl+Shift+F. For a server with no desktop, **Open the Terminal
on Click** (**on Tap** on a phone) in its menu (under **More** on a desktop) makes a click open
this instead of the screen. **Open in System Terminal**, beside it, runs
`pace ssh` in your own terminal program.

| Keys | What they do |
|---|---|
| Ctrl+Shift+C, Ctrl+Shift+V | Copy the selection, paste |
| Ctrl+Shift+T, Ctrl+Shift+W | A new terminal, close the tab (its shell keeps running) |
| Ctrl+Shift+F | Find in the scrollback |
| Ctrl+Shift+1 to 9 | Go to one of the computer's tabs, by its place in the strip |
| Ctrl+Page Up, Page Down, or Ctrl+Shift+Tab, Ctrl+Tab | The previous or next tab |
| Shift+Page Up, Page Down | Scroll |
| Ctrl+\` | Bring the tabs to the front, or the page back |

On a Mac these are Cmd's. Every other key goes to the program.

A paste carries only what can be typed, so text on your clipboard cannot
press keys of its own. Programs on the other computer cannot read or set
this one's clipboard.

### Shells That Keep Running

Each tab's terminal is a **running terminal**. It runs on the computer and
keeps running when the tab closes, the app quits, the connection drops, or
Pace Remote's host there restarts. The tab attaches again by itself, with
what was printed meanwhile.

- A terminal tab's menu has **Rename…**, which every device attached to
  the shell follows. When another device's size is in use on a shell, the
  tab says so, with **Use This Size**. Settings has the terminal's text
  size, scrollback and bell.
- **Running Terminals…**, on the **+** menu and the Fleet page's menu,
  lists each computer's terminals that keep running (the app calls them
  that; the `pace` command says kept shells), with **Open** and **End…**.
- **Another device can attach too.** Both see it and both can type.
- **From a terminal:** `pace ssh studio --keep NAME` starts or attaches,
  `--kept` lists, and `--end NAME` ends one.
- **What ends one:** its shell exiting, End, no device attached for 72
  hours, SSH turned off there, the device that opened it being removed,
  sharing being turned off, or the computer restarting or its user
  signing out.
- A computer keeps at most 10.

Plain `ssh studio` is unchanged: its shell ends with the connection.

## SSH

Each shared computer serves SSH and SFTP wherever it serves its screen, on
TCP port 47601, with the keys the fleet already has. It does not use or change the
system's own SSH server. Sessions run as the user the host runs as.

Pace Remote keeps its own `ssh/config` in the fleet's folder and adds one
`Include` line to `~/.ssh/config`. Any program that reads your ssh_config
takes a computer's name. `pace ssh --setup` writes that file by hand,
for scripts or a device run with `--data-dir`.

On Linux and macOS, commands to the same computer share one connection,
so after the first they start almost at once. It closes after five
minutes unused. Both need Pace Remote 0.2.1 or later. `ssh -S none studio` opens a separate one, and
`ssh -O exit studio` closes the shared one now, with everything running
over it. OpenSSH on Windows can't share a connection.

The private key never goes into `~/.ssh`. `ssh` gets signatures from a
small agent that holds only this device's key, starts on demand and signs
SSH logins and nothing else. A computer's key is checked against the
fleet's list at every connection, so there is never a first-connection
prompt. [Security](security.md#ssh-and-sftp) has the reasoning.

## Files

**Browse Files** opens a computer's files in a tab. **Files Here** on a
terminal tab's menu opens the folder its shell is in.

- **Looking:** sort by any column, type a path (Ctrl+Shift+L), filter
  (Ctrl+Shift+F), show hidden files, and preview text or images with
  **Quick Look** (Space).
- **Moving:** **Download** (Ctrl+Shift+D), **Upload…** (Ctrl+Shift+U), or
  drop files on the list. When a name clashes it asks: **Replace**,
  **Keep Both** or **Skip**.
- **Transfers** run on their own connection and carry on from where they
  stopped after a drop, checking first that the file has not changed.
- **Changing:** **Rename** (F2), **New Folder** (Ctrl+Shift+N) and
  **Delete**, which asks first. Deleted files skip the trash, because
  SFTP has none.

A name from the computer can never land outside the folder it is saved
in, and nothing downloaded is opened or run. On Windows and macOS a file
from another computer carries the system's mark, so the system warns
before it is opened, as it does for a download from the web.

## Who Is Connected

While another device has this computer open, the middle of the Pace Remote
icon's p glows green: in the tray on Linux, the notification area on
Windows, and the menu bar on a Mac. With the app running that is the app's
own icon, so the computer shows one. Without it, the host shows the same
icon by itself. Its menu names each device and what it
has open, a screen, terminals or files, and offers **Disconnect** for each,
and **Disconnect Everyone** when there is more than one. A [guest](#guests)
is named as one ("Guest: Sam · Controller"), with its Keyboard and Mouse and
**Remove Guest**, and a device asking to be let in with **Let In** and
**Turn Away**; Disconnect Everyone removes guests too.

The computer's own app says it too: a device's card reads **Viewing This
Computer** while it has the screen open. On Windows, where a new
notification-area icon may start behind the overflow arrow, a device that
opens the screen also gets a notification ("Sam's Tablet is viewing this
computer") with **Disconnect**, which goes away when it leaves.

A device asking to be let in also gets a system notification of its own,
with **Let In** and **Turn Away** on it, so nobody waits on an icon you
haven't looked at: a notification on Linux, a notification that stays on
screen until it is answered on Windows, and a notification under Pace
Remote's name on a Mac. It goes away once the device is answered, there,
in the menu or on another of your devices.

On a Linux desktop with no tray (GNOME without the AppIndicator extension),
the same list and buttons come as a notification. If you dismiss it, it
comes back when who is connected changes.

Disconnect ends that session, and the device says that someone at the
computer disconnected it. It does not reconnect by itself, and a running
terminal keeps running for when it comes back. Disconnect does not keep a device
out: to do that, [remove it from the fleet](#lost-or-stolen-devices).

To check the sign on your desktop, `pace-host sign --example` shows it for
20 seconds with a made-up device and a made-up guest asking to be let in,
and says where it appeared.

## Guests

A **guest** is someone outside your fleet: one device, let in to one of your
computers for as long as you let them stay, to see and hear it and use one
game controller there. A friend joins your game; a colleague watches a build. A guest is
never in your fleet. It gets no clipboard, no files, no shell and no other
computer, and it is gone when its invite ends.

**To invite someone,** choose **Invite a Guest** in the computer's menu on
your Fleet page (or **Guests** in the bar of its open screen), choose which
monitor they see under **Screens They See** (on a computer with more than
one, nothing is picked for you, and **Make Invite Link** waits until you
choose), and choose **Make Invite Link**. Each monitor is named as your
desktop names it, with where it stands and its size ("On the left, 2560 ×
1440."), and called the main monitor only where your desktop says it is
(the one it calls primary). From a terminal: `pace guest invite studio
--screen NAME` (or `--screen all`, or `--screen main` where the desktop
names a main monitor; with one monitor, leave it out). You get a link to
copy and send, and its QR code to scan, with Copy Link and Share. The
invite says first what the guest gets: they watch and hear the computer,
can use one game controller, and can't type or click unless you allow it.
The link itself is not shown in the app; from a terminal it looks like
this:

```text
https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345
```

It is a web page's address, so a guest without Pace Remote lands on a page
that says what it is and where to get the app. Everything after `#` is the
invite, and a browser never sends that part to a server: it goes only to
the app. Send it only to the person you mean. It lets in **one device**, and
only if it is used within 15 minutes.

**There is no timer once they're in.** A guest stays until they leave or you
remove them. If they leave or lose their connection, the invite waits 15
minutes for them to come back (the same link, **Join Again**), then ends.

**Your guest** opens the link on the phone, tablet or computer they will
watch from. With Pace Remote there, the page's **Open in Pace Remote** opens
**Join as a Guest** with the invite filled in (on Android it opens by
itself); without it, the page shows where to get it for that device, and
they come back to the page once it is installed. They need no fleet and no
account with you. In the app, **Join as a Guest** also takes the link
pasted or its QR code scanned; they type a name and choose **Join**. From a
terminal: `pace open --guest LINK --as Sam`.

**Or they watch in the browser,** with nothing installed: the page's
**Watch in This Browser**, then a name and **Join**. They see and hear the
computer, use one controller, and use the keyboard and mouse if you allow
it, the same as in the app; the computer holds them to the same seat and
screens. It works in current Chrome, Edge and Firefox on a computer or an
Android phone, and in Safari where it has WebTransport; a browser without
what the page needs is told so and offered the app. You see them as "Sam (Chrome on Windows)". Where
the computer is on their local network, Chrome asks whether the page may
reach it; the page says so first, and how to allow it if they said no.
Turn browsers off with `pace share set guest-web off`: the link then opens
the app only, and a guest watching in a browser is told the visit ended
(the invite still opens in the app) ([web.md](web.md)).

**You are asked first.** "Sam (iPhone) wants to come in" appears at the top
of the invite, with **Let In** and **Turn Away** side by side, and on the
computer's connected sign, with a notification there. With the invite
closed or the app out of sight, the device that made it says so in a
notification with **Let In** and **Turn Away** (letting in waits for the
phone's unlock), for as long as an invite that asks first is waiting:

- **Android** keeps listening until the invite is used or ends, with a
  quiet "Waiting for Your Guest" notification meanwhile.
- **iPhone and iPad** listen for about half a minute after you leave the
  app, which is all iOS allows; the invite says so under its link. Stay in
  Pace Remote until they are in, or come back when they say they are
  asking: the guest waits two minutes, then is told to let you know.
- **A computer** listens while the app runs.

Every other device of yours with Pace Remote running hears it too, within
ten seconds, as it checks your computers, with **Let In or Turn
Away…**. While a guest watches, your Session Bar for that
computer says **Guest Watching** beside its name (under it, on a phone), on
every device. The name is the guest's own word, so everything that shows it says
"Guest" first. Turning a device away leaves the invite open for the right
one. To skip the question for a link nobody else can see, turn **Ask Before
Letting In** off (`--no-ask`).

| A guest | At first | You change it |
|---|---|---|
| Sees the screen | The monitor you chose (the main one is the one your desktop calls primary, and only where it calls one so) | **Screens They See**: one monitor by name, or **All Screens** |
| Hears the sound | Yes | No: that is what a guest is |
| Uses one game controller, without its Guide button | Yes | The **Controller** switch |
| Uses the keyboard and the mouse | No | The **Keyboard and Mouse** switch |
| Clipboard, dropped files, monitors, the privacy screen, the terminal, files | Never | |

**A guest of one monitor sees that monitor and nothing else.** It starts
there, and while you show another monitor, every monitor at once or an
added screen, turn on One Screen (which gathers every window onto one
screen), or unplug that monitor, the guest's screen says **This Screen
Isn't Available** and nothing of theirs reaches the computer, until it
shows that monitor again. A monitor plugged in later is never theirs, and
they have no monitors to switch to. The computer enforces it, whatever
their app does. **You are told when it happens:** your Session Bar's chip
reads **Guest Sees Nothing**, and a notice says why, with the one button
that puts it right: **Show Monitor 1** (their monitor), **Turn Off One
Screen**, or, when their monitor is gone, **Choose What They See…**.
Invite a Guest says **Sees Nothing** under the guest, and `pace guest list`
"Here, Sees Nothing Now". With none of your devices watching, the computer
goes back to the guest's monitor by itself. Sound is the whole computer's: a guest of
one monitor still hears everything. You change it while they watch, at
once, under the guest in Invite a Guest or with
`pace guest allow sam --screen all` (or `main`, or a monitor's name). The
Session Bar's Here Now and the connected sign say which they see: "Guest:
Sam · Controller · Dell U2720Q (Left) Only".

**Keyboard and Mouse is your hands at that computer:** its files, a terminal,
and your other computers from it. Give it only to someone you would hand the
keyboard to. Taking it back stops the guest's next key at the computer
itself, whatever their app does. A controller is not a wall either: a game
with a browser in it, or Steam's desktop layout, reaches further than a game.

You change both, and **Remove Guest**, in three places: Invite a Guest on any
of your devices, the computer's connected sign, and `pace guest`:

```sh
pace guest list studio                       # who is asking, who is in
pace guest allow sam --on studio             # let Sam's device in
pace guest allow sam --on studio --keyboard-mouse on
pace guest allow sam --on studio --keyboard-mouse off
pace guest allow sam --on studio --screen all  # every monitor, or main, or one by name
pace guest end sam --on studio               # remove Sam: the link opens nothing again
```

Without `--on`, the commands mean the computer you run them on, so they
work over SSH for a computer nobody sits at; `pace guest invite --wait`
stays and asks in the terminal when a device uses the link.

Removing a device from your fleet ends every invite it made, and every invite
whose guest it let in or gave more to.

**When a visit ends,** the guest's app says **Your Visit Ended**, with
**Join Again** while the invite has time left (the computer still decides
whether it lets them in), never the setup of a fleet they did not ask for.
A device that has a fleet of its own says it in a notice, with the same
Join Again. A computer that restarts ends its invites; a guest it has not
let back in within a minute and a half is told so, and needs a new link.

**How the guest's device gets there.** The computer hears guests on a port
of its own (UDP 47603), open only while it holds an invite:

- **On the same network** as the computer (its Wi-Fi or a cable to the
  same router), nothing else is needed.
- **From elsewhere, through Tailscale:** share the computer's Tailscale
  device with your guest's Tailscale account, in Tailscale's own console.
  That shares the device, not only Pace Remote, so everything your tailnet's
  rules allow to it: share the Tailscale built into Pace Remote, which
  carries nothing else. Your guest signs in to Tailscale on their device.
- **From elsewhere, with no Tailscale:** turn on **For Someone Elsewhere**
  when you make the invite (`pace guest invite --elsewhere`). Pace Remote
  asks your router to open that one port (UPnP, PCP or NAT-PMP) and puts your
  public address in the link. Where the computer has a public IPv6 address,
  it asks the router's firewall for a pinhole too, and the link carries both
  addresses, so your guest's device uses whichever its network can reach.
  That also works when your provider shares one IPv4 address among its
  customers, for a guest who has IPv6. The port closes when the last such
  invite ends, and when the computer stops sharing. While it is open, anyone
  on the internet can knock on it; only the link gets in.

If your router cannot do it, the invite says why and what to do instead:

| What the invite says | What it means | What to do |
|---|---|---|
| Your router did not answer, or would not open the port | UPnP and NAT-PMP are off or refused | Turn one on, forward the port by hand, or use Tailscale |
| The computer didn't ask a router | It has no IPv4 network with a router (or it's a stand-in machine for development, which asks only the test router `PACE_TEST_GATEWAY` names) | Connect it to your home network and make a new invite, forward the port by hand, or use Tailscale |
| Your internet provider shares one public address | Carrier-grade NAT: nothing from the internet reaches your router | Use Tailscale, or ask your provider for a public address |
| Your router sits behind another router | A double NAT | Put the other one in bridge mode, or use Tailscale |
| Another device on your network already holds this port | The router has given UDP 47603 to another device | Free it on the router, or use Tailscale |
| The computer's firewall would drop callers | Windows: the rule for guests elsewhere is not there. Linux: firewalld or ufw does not let the guest port in. Mac: the firewall blocks every incoming connection, or pace-host | Windows, as administrator: `pace share firewall --add --guests-elsewhere`. Linux and Mac: `pace doctor` says what to allow (on Fedora, `sudo firewall-cmd --permanent --add-port=47603/udp` and `sudo firewall-cmd --reload`) |

Before asking the router, the computer reads its own firewall, so it never
opens a port on the router for callers it would drop: Windows Firewall's
rule; on Linux, firewalld (over D-Bus) or ufw (its files), as far as either
can be read without root; on a Mac, the application firewall. A firewall it
cannot read, such as nftables rules of your own, is not held against the
invite: `pace doctor` says so under **Firewall**, and `sudo pace doctor`
reads nftables.

**To forward the port by hand,** send UDP port 47603 on your router to this
computer, then tell Pace Remote your public address, and invites for someone
elsewhere use it without asking the router:

```sh
pace share set guest-public 203.0.113.7:47603
```

Pace Remote cannot test the port from outside, because that would take a
server of ours. If your guest gets no answer although the invite says the
port is open, your provider may be blocking it: use Tailscale. On IPv6, a
router that answers neither way of asking may still have a firewall: the
invite says **Open on Your Public IPv6 Address**, and if your guest gets no
answer, allow UDP port 47603 to this computer in the router's IPv6 firewall.

Up to three guests may be on a computer, among the eight devices it shows at
once. A guest sees the whole picture, your notifications included. While the
computer shows its sign-in screen, its lock screen or a permission prompt,
and the host can tell (a computer shared [from when it starts](#starting-by-itself)),
a guest gets no picture and no input. A guest never lowers your picture: one
on a slow connection, or whose device asks for the picture again and again,
gets the second, smaller video by itself.

## Clipboard

Copy on either side and paste on the other: text, and images up to
32 MiB. Only what you copy during a session is sent, and only while the
window has the focus. A copy too large to carry is reported rather than
dropped. **Share the Clipboard** in Settings is the default for each
session you open; the same switch in the Session Bar (under **More** on a
computer) turns it off or on for that session alone.

A copy over 256 KiB, such as a screenshot, crosses only when something
pastes it, so copying costs the connection nothing. Paste it while the
session is open: once it ends, a large copy that was never pasted is gone
from the other side's clipboard rather than left to paste nothing. On a phone
or tablet, and on GNOME on Wayland, a copy comes at once.

## Dropped Files

Drop files or folders on a screen to send them to that computer's
Downloads folder. A name already there gets " (1)", so nothing is
replaced, and a folder dropped twice merges. A link inside a folder is left
out, and the outcome says so. A computer takes files of up to 4 GiB (the
`file-drop-limit` setting), and refuses one that would leave less than
1 GiB free.

## Dragging Files Out

Drag a file or folder in a computer's screen past the edge of the window
and carry on: it becomes a drag on this device, to drop in a file manager
or any program that takes files. The drag on the computer is canceled, so
nothing moves there. The files start coming as soon as the drag leaves the
window, and the drop waits for them.

On a Linux device on Wayland the desktop drops the moment you let go, so
the program there is kept waiting for the files instead. Most programs read
what was dropped only then. A Qt program such as Dolphin looks while the
drag is over it, and waits there for the files before it takes the drop:
hold the drag over it until it does, or the drop is canceled.

It works from a computer running X11, Windows or macOS. A computer on
Wayland shows a drag only to the window under the pointer, so the screen
says it cannot tell what is being dragged: use the Files tab. On Windows, a
drag from a program running as administrator cannot be seen either. The
computer's `file-drop` [setting](getting-started.md#host-settings) covers
both directions.

On an iPad, or an Android tablet or foldable with another app beside this
one, carry the drag to the edge of the picture: a chip appears, and holding
it lifts the files into the other app. On Android a folder stays behind. A
phone shows one app at a time, so it has nowhere to drop.

## Sound

The viewer plays what the computer's speakers play, in full-band stereo,
about 45 ms behind in a loopback measurement. Its buffer starts as small
as the link allows and keeps as much as the link has shown it needs over
the last 30 seconds, so a Wi-Fi link that stalls now and then costs a
little delay instead of a click at each stall. Sound costs about 500
kb/s, because each packet also carries the one before it so that a lost
packet costs nothing. Mute
from the Session Bar. On the computer it is captured from the default
output: PipeWire or PulseAudio on Linux, WASAPI on Windows, and
ScreenCaptureKit on a Mac.

**Your microphone, the other way.** On a Linux computer or a Mac, **Use My
Microphone** in a session's menu (shown only in a session with one of those)
makes this device's microphone a microphone there called
**Pace Remote Microphone**, for a call or a recording. Pace Remote never
makes it the computer's default, so choose it in the program. It goes when
you turn it off or leave, one device has it at a time, and a guest never
does. `pace share set microphone off` on the computer refuses it. A Mac takes
it once an administrator has run `sudo pace share microphone on` there, and
says so until then ([macOS](macos.md#a-viewers-microphone)). Windows needs an audio driver
signed by Microsoft for this, so it says so.

## Game Controllers

A controller connected to your device is passed to the computer, and
rumble comes back. Up to four. On a phone or tablet with none connected,
**Touch Controller** in the Session Bar puts one on the screen. A computer
takes controllers while **Game Controllers** is on in its This Computer page
(`pace share set gamepads on`); while it is off, the bar's button says so. It has run with stand-in controllers so far;
real controllers and games are on the list still to try
([verification.md](verification.md)).

On a Linux computer a controller is presented as itself: an Xbox 360
controller, a DualShock 4 or a Switch Pro Controller, with the buttons,
axes and rumble of the kernel's own driver for it. On Windows every
controller is an Xbox 360 controller unless you run `pace share set
gamepads-as-themselves on`; a PlayStation controller is then a DualShock 4,
which games that read only XInput do not list.

A PlayStation controller presented as a DualShock 4 also brings its **motion
and touchpad**, read only while the computer presents them. On Windows they
reach games through the controller's own report, and the rumble and light
color a game sets come back to your controller. On Linux the kernel's own
driver makes the controller, so games see what they see with a real one
plugged in. Without access to `/dev/uhid` it falls back to a plainer device
that SDL's games, and so most Linux games, get no motion, touchpad or light
from, and `pace doctor` says which one is in use and how to fix it. A
Mac computer presents no virtual controllers yet. On Android, a controller's
touchpad reaches the game only while **Lock the Mouse** is on, because
Android otherwise keeps it for its own pointer.

With no controller to hand, **Touch Controller** on a phone or tablet draws
one over the picture, under the Session Bar's controller button. On a
touchscreen laptop it is in a screen's More menu, in the app's tab and the
screen's own window; a mouse and a real controller work beside it. Fingers on
its controls play the game, and any other finger still works the picture.
A real controller that connects takes its place. Held sideways, the picture
takes the whole height with the controls at its sides; held upright, the
shoulder buttons sit above the rest of the controls and the picture has the
room above them to itself. The Session Bar's pill moves to wherever the
controls leave room. A foldable stood up like a laptop gives the controller
the lower half and the picture the upper half, like a handheld console.

**Edit Layout**, in the same menu while the controller is up (on a phone or
tablet, **Edit Controller Layout** under the Session Bar's Picture), lets you put
each control where your thumbs want it. Drag a control to move it; pinch
it, or press **−** and **+**, to size it. A pinch sizes the control
between your two fingers, or the one your first finger is holding. The picture dims meanwhile and
nothing you touch reaches the computer. **Done** keeps the layout, and
**Reset Layout** goes back to the one the controller comes with. Each way
of holding the device has a layout of its own (upright, sideways, a
foldable opened flat either way up, and stood up like a laptop), kept on
that device across restarts and updates. On a laptop the mouse moves and
picks controls too, and the app's tabs and the screen's own window share one
layout.

| Computer | What it needs |
|---|---|
| Linux | Access to `/dev/uinput`, and to `/dev/uhid` for a DualShock 4's motion, touchpad and light. The system service has it; a host that isn't the service needs an administrator to run `sudo pace share controllers on` once ([Linux](linux.md#game-controllers)) |
| Windows | The [ViGEmBus](https://github.com/nefarius/ViGEmBus) driver, which Steam and many controller tools have already installed |
| Mac | An entitlement from Apple that no build has yet, so a Mac host says so and goes on without controllers |

When the computer takes no controllers, or no more of them, the desktop,
the phone and the tablet all say so as a controller connects, in the same
words, with the computer's reason: a Linux computer's names the command
that turns them on.

A controller is passed on while the window has the focus. Turn it off
with `pace share set gamepads off` on the computer, or `pace open
--no-gamepads` on the viewer.

## Waking a Computer

A sleeping computer is off the tailnet, and Tailscale cannot carry a
Wake-on-LAN packet. Another computer of your fleet that is awake on the
same network can send it, so Pace Remote asks that one to. A phone sends
none itself: with no other computer in your fleet, a phone offers no
**Wake** and says why.

**To make a computer wakeable,** once:

1. Connect it by cable. Most computers cannot wake over Wi-Fi.
2. Turn on Wake-on-LAN in its firmware.
3. Turn it on in the system:
   - **Linux:** `sudo ethtool -s enp5s0 wol g`, and to keep it,
     `nmcli connection modify <connection> 802-3-ethernet.wake-on-lan magic`.
   - **Windows:** in Device Manager, the network adapter's Properties: on
     Power Management, allow it to wake the computer with a magic packet;
     on Advanced, enable Wake on Magic Packet.
   - **macOS:** System Settings, Energy, Wake for Network Access.
4. Let it share while awake, and let another device check it once. That
   is when it says how to wake it.

`pace doctor`'s **Sleep** line then says whether it can be woken, and by
whom. **To wake it,** choose **Wake** on its card, or `pace wake studio`.
Opening a computer that doesn't answer offers **Wake** too, and opens it
once it answers; so does the banner of a session whose computer went to
sleep. A computer you have just asked to wake can be opened at once: the
session waits for it, up to 2 minutes, and says so.
Opening a computer that is on wakes its monitors and ends its screen
saver by itself, and keeps them so while you look. It never unlocks one.
A wake gives nobody any access. No computer has yet been put to sleep and
woken this way: only the request and its packet have been run.

## How Your Devices Reach a Computer

There are three ways, and every one asks for a device your fleet lists.
[Security](security.md#what-each-way-in-asks) says what each checks beside
that. `pace doctor` on a computer, and its This Computer page, say which
it listens on now. In the Fleet table, resting the pointer on what a computer
is says which way it was last reached, and an open screen's **Statistics**
says it as **Path**.

| Way | Turn it on | Reaches |
|---|---|---|
| Tailscale, through its app | Install the Tailscale app and sign in. Pace Remote uses it as it is | Anywhere |
| Tailscale, built into Pace Remote | **Settings**, **Tailscale**, **Set Up…**, **Sign In With Tailscale**, or `pace tailnet sign-in` | Anywhere |
| Local Network | By itself when a computer shares with no Tailscale in use. Or **This Computer**, **Local Network**, or `pace share set local-network on` | The same network |
| Open to the Internet | **This Computer**, **Open to the Internet**, or `pace share set open-to-internet on` | Wherever you forward the port |

### The Built-In Tailscale

For a device with no Tailscale app. Pace Remote carries a Tailscale of its
own: a device on your tailnet that lives inside Pace Remote, carries only
Pace Remote and changes nothing else on the computer.

1. Open **Settings**, choose **Set Up…** beside **Tailscale**, then
   **Sign In With Tailscale**. The device joins the tailnet under its name
   in your fleet.
2. Choose **Open the Sign-In Page**, and sign in to your tailnet there.
   The address is shown too, to open on another device.
3. The screen says **Connected** when it is. Your computers now reach this
   device, and it them, over your tailnet.

```sh
pace tailnet                   # how each Tailscale stands, and which is in use
pace tailnet sign-in           # prints the page to open, and waits
pace tailnet sign-out
pace tailnet use built-in      # or app, or auto (the default)
```

Where the Tailscale app is connected, Pace Remote uses that and leaves the
built-in one alone, unless you choose **The Built-In One**.

**Key expiry.** Tailscale signs a device out after 180 days unless key
expiry is off for it, and a computer nobody sits at then drops off the
tailnet. On a computer, the Tailscale sheet (and first run, once Tailscale
is connected on a computer that will be opened) shows **Key Expiry** with
**Open Tailscale Admin**, which opens the admin console at that computer:
choose **Disable Key Expiry** there. Once it is off the sheet says so
quietly. **Sign Out** leaves the device listed in Tailscale's admin
console; the sheet says so and offers **Open Tailscale Admin** to remove
it.

A computer nobody sits at signs in with an auth key from your tailnet's
admin console, kept in a file: `pace tailnet sign-in --auth-key-file
FILE`. Turn off key expiry for it there, as for any host. For a tailnet you
host yourself (headscale): `pace tailnet control https://your.server`
before signing in.

A computer with **Keep Sharing at the Sign-In and Lock Screen** on needs nothing more. Turning
that on moves its built-in Tailscale to the system service, the same device
under the same name, so it stays on your tailnet with nobody signed in and
after a restart. Your own programs on it keep working through the service.
Signing it in later works the same way, from **Settings**, **Tailscale**, or
`pace tailnet sign-in`, also over SSH. To sign it out, or to change it, use
an administrator: `sudo pace tailnet sign-out` (on Windows, `pace tailnet
sign-out` from a prompt run as administrator).

### Without Tailscale

On one network, nothing else is needed.

1. Set up each computer and share it. With no Tailscale in use, sharing
   turns **Local Network** on and says so. A choice you already made stays:
   if you turned it off, turn it on again on **This Computer**, or run
   `pace share set local-network on`.
2. Your devices on the same network find it by themselves and open its
   screen, terminal and files. Joining works the same: the code carries the
   address.

On Windows the switch also adds a firewall rule for your local network,
which asks for an administrator. From a terminal that is not elevated,
`pace share set` says the command to run.

A device that is away from that network does not reach the computer this
way. Nothing on a local network says whose device is calling, so the
device's key is the whole check.

### Open to the Internet

An advanced switch, off by default, for a computer you cannot reach another
way. It listens on every address of the computer, and you forward the ports
from your router yourself: UDP 47600 for the screen, and TCP 47601 for the
terminal and files. Then give your devices the computer's public address,
written out as numbers or as a name you own: on a phone or tablet, the
computer's menu, **Set Address…** (on a desktop, under **More**); for every device at once, join the
computer under that address (`pace join --share --host-address
home.example.net:47600`).

Anyone on the internet can knock on that port. Only a device your fleet
lists gets in, and that key is the only lock: Tailscale is not asked whose
device is calling. Turn it off when you no longer need it, and remove the
port forward. `pace doctor` flags it every time. It listens on IPv6 too,
where a forward is often a firewall rule on the router rather than a mapped
port.

```sh
pace share set port 47600      # the UDP port, on every way
pace share set open-to-internet on
```

On Windows the switch adds a firewall rule for any address, with an
administrator's approval, and removes it when turned off.

## Starting by Itself

A computer that joined from its own app already shares from each sign-in.
Otherwise, turn on **Share This Computer** or run `pace share on`; `pace
share off` undoes it.

**At the sign-in screen.** After a restart, a normal service has no
screen to share until someone signs in. **Keep Sharing at the Sign-In and Lock Screen**
(`sudo pace share on --system` on Linux, or from an administrator's prompt
on Windows) installs a system service that starts with the computer, so you
can type your password through the viewer and unlock a locked screen.
See [Linux](linux.md#the-system-service),
[Windows](windows.md#the-service) and
[macOS](macos.md#the-system-service).

## Your Fleet

| Command | What it does |
|---|---|
| `pace status` | The fleet, its devices and this device's role |
| `pace status --sync` | Passes the newest list between this device and every computer it can reach |
| `pace rename <name> <new name>` | Gives a device another name, keeping its keys and groups |
| `pace remove <name>` | Takes a device out |
| `pace door` | On an admin device: hands the fleet's list to a device added before the fleet had a computer. The app and a shared computer do this while they run |
| `pace rekey [name]` | Approves the new key of a computer whose system service took its key over; its old key is refused from then on. In the apps: **Approve New Key** on the Fleet page |
| `pace group` | Lists groups; `add`, `remove`, `rename` and `delete` change them |
| `pace activity` | Which devices opened each computer or logged in with SSH |
| `pace wake <name>` | Wakes a sleeping computer |
| `pace admin add <name>` | Makes a device an admin device |
| `pace admin remove <name>` | Stops a device being one |
| `pace admin protect` | Puts this device's copy of the fleet's key behind you |
| `pace recover` | Uses the recovery code |
| `pace update` | Updates this device ([updates](updates.md)) |
| `pace leave` | Sets this device's fleet files and keys aside, so it can join again |
| `pace keys` | Lists the keys Pace Remote keeps in this account's stores, with the folder that uses each; `--remove-unused` takes out those none does |

The list of members spreads by itself: whenever two members connect, the
older side takes the newer list. A computer that was off when a device
was removed learns of it the next time an up-to-date member connects.

**Before the fleet has a computer,** a new device has no computer to get the
list from, so it asks the admin device that added it, on UDP port 47604. The
app and a shared computer answer while they run, and `pace door` answers with
neither. It hands the list only to a device the list admits.

**Recent Activity,** in a computer's menu, shows who opened its screen,
logged in with SSH, used a running terminal, or invited, let in or removed a guest.
Each entry says what the computer decided: **Allowed** for a screen or a
sign-in let through, **Let In** for a guest, **Refused** or **Failed**
otherwise.

**Names.** A device keeps the name you typed ("Mom's iPhone", "Family PC"),
and every app shows it. Its address in the fleet is made from it
(`moms-iphone`, `family-pc`): what `ssh` and the `pace` commands take, shown
under **Technical Details** in Device Access. Renaming a device keeps the
address this device set for it (**Set Address…**).

**A name in use.** If the name a new device asks for is taken, Add says
so. Choose another (`pace add --name`), or, if it is that device
replaced, **Replace** it (`pace add --replace`), which refuses the old
device's keys from then on.

### Roles

A device's role is what it may do to the others: **Admin**, **Standard** or
**Host Only** ([what each means](getting-started.md)). The Fleet table has a
column for it (a phone's rows a badge for Admin and Host Only), and typing a
role in the Fleet page's search finds the devices that have it.

- **As you add it:** choose its **Role** (`pace add --no-admin` or
  `--host-only`). A computer that shares its screen joins as Standard or
  Host Only, never as Admin.
- **Later:** its menu, **More**, **Device Access…**. Picking a role there
  says what changes before you make it (`pace role NAME host-only`). Only an
  admin device changes roles, and the last admin keeps its own.

**A host-only computer** is opened by your devices and opens none of them:
for a family PC, a shop's counter or a machine other people use. What it has
open ends as it becomes one, and an admin made host only stops being an
admin. Back to Standard needs no new code.

On the computer itself the Fleet page still shows your fleet, and nothing in
it opens; `pace open`, `pace ssh`, `pace wake` and the computer-use commands
say why. It can still share its screen, stop sharing, invite guests to itself
and leave the fleet. [Security](security.md#host-only-computers) says what
this does not cover.

### Lost or Stolen Devices

- **A phone or laptop that held no fleet key:** **Remove** in its menu, or
  `pace remove phone`. Each computer refuses it once it has the new list.
- **A stolen admin device:** removing it is not enough, since it still
  holds the fleet's key. If it's on your tailnet, take it off in
  Tailscale's admin console; then **Use Recovery Code** (`pace recover
  --remove phone`), which replaces the key.
- **Every admin device gone:** on any device, **Use Recovery Code**, or
  `pace recover desk --name laptop --remove old-laptop`. The app finds
  your computers itself, on your tailnet and this network; only if none
  answers does it ask for one, by its name or address (the file the code
  was saved in lists them). **Who Stays** leaves unchecked every device
  that can open your computers: check the ones you still have, and the
  rest are removed. This device becomes the admin device.
- **No code and no admin device:** there is no way back. On each device,
  `pace leave`, then create a new fleet and add them again.
- **Replacing a laptop:** join the new one under the old name and choose
  **Replace** when adding it. If the old one was an admin device and still
  works, make another device an admin first.

After the key is replaced, the fleet has a new ID, and other admin devices
need to be made admin devices again. A computer that was off follows by
itself when it next reaches another computer of the fleet.

### Leaving the Fleet

**Leave the Fleet…**, in the Fleet page's More menu (on a phone or tablet,
the Fleet page's menu), stops this computer sharing and sets the fleet's
files and its keys aside, without deleting them, so it can start or join
another. It asks first, and says what leaving costs: on the only admin
device, the fleet's key goes with it. The other devices keep letting it in
until an admin device removes it. A fleet of this device alone (one
started by mistake) loses nothing, and setup offers the name you typed
again. From a terminal: `pace leave`.

### When This Device Was Removed

The app shows **Removed From Your Fleet**, what happened and when, and
offers **Join a Fleet** or **Leave the Fleet**. Joining again is a new
pairing with new keys, and a computer's Recent Activity starts over: the
old log is kept with the old keys. If it was not you, the fleet's key is in other
hands: **Use Recovery Code** takes the fleet back from this very device.
From a terminal: `pace leave`, then `pace join`.

## Where Things Are Kept

On Linux, in `~/.local/share/pace-remote` (or `$XDG_DATA_HOME`). On a Mac,
`~/Library/Application Support/pace-remote`. On Windows,
`%LOCALAPPDATA%\pace-remote`.

| Path | What |
|---|---|
| `host/device-key.json` | Where the host's key is kept. `device-key.pem` where the system has no store |
| `host/host-settings.json` | The host's settings |
| `host/audit.jsonl` | Who opened this computer or logged in with SSH |
| `host/wayland-portal-token` | On a Wayland desktop that goes through its portal, your screen-sharing consent. Delete it to be asked again |
| `viewer/device-key.json` | Where this device's key is kept |
| `fleet/roster.json`, `fleet/root.pub` | The signed list of devices, and the key that checks it |
| `fleet/root-key.json` | On admin devices only: where the fleet key is kept |
| `fleet/wake.json` | How to wake each computer |
| `fleet/ssh/` | The fleet's ssh_config |
| `fleet/ssh-shared.json` | Which computers can carry many SSH commands on one connection |
| `last-pictures/` | What each computer's screen last showed, for its card. **Keep Last Pictures** off deletes them ([security](security.md#last-pictures)) |
| `last-pictures.json` | That switch |
| `fleet-left-<fleet id>-<date>/` | A fleet this device left, set aside: its files, its keys, and the computer's audit log of that fleet (`host-audit.jsonl`) |
| `tailnet/` | The built-in Tailscale's identity, when signed in |
| `lib/` | Cisco's OpenH264, when downloaded |

With a system service, the host's files are in `/var/lib/pace-remote` on
Linux, `/Library/Application Support/Pace Remote/service` on a Mac and
`C:\ProgramData\Pace Remote` on Windows. Keys are kept in the
system's own store where it has one
([security](security.md#where-keys-live)), so deleting the `.json` file
beside one loses the key.
