# Journeys

Every moment a person has with Pace Remote, end to end, as the code does
it today: what they are trying to get done, what they get if they choose
nothing, what they see while it works and when it fails, and what real
conditions break it. Reviews and changes are judged against it. A screen
can look right in a gallery and still hand a guest the wrong monitor, end
a visit on a timer nobody asked for, or blame a router that was never
asked: each of those passed a review of screenshots.

**Reviewing**, walk a journey on the real programs against
[the questions](#the-questions-every-moment-answers), under the
[real conditions](#real-conditions-the-rigs-miss) it meets. **Changing a
moment**, change its entry here in the same commit. Each entry cites the
file that decides it; a flow's words live there
([Flows](architecture.md#flows-one-walk-drawn-by-every-app)), not here.
Where the code and this page disagree, the code is what happens.

**Desktop** is the app on Linux, Windows and macOS; **phones** are the
iPhone and iPad app and the Android app; **CLI** is the `pace` command.
studio is an example computer, laptop an example device.

## The Questions Every Moment Answers

1. **Goal.** What is the person trying to get done, in their words?
2. **Way in.** Where they start it on the desktop, the phones and the CLI,
   under one name.
3. **Default.** What happens if they choose nothing, and why that serves
   *them*, not the code. A choice no default serves (which monitor a guest
   sees) is asked, not guessed.
4. **Waiting.** What they see while it works, for how long at most, and
   the way out.
5. **Failure.** Every way it fails, the words shown (one of the
   [message shapes](../brand/README.md#one-shape-for-each-message)), and
   the next step on the same screen. The words say what really happened.
6. **Interruption.** The app goes to the background, the phone locks,
   turns or folds, the network drops or changes, the computer sleeps or
   restarts, another device or the person at the computer acts meanwhile.
7. **Undo.** Can it be taken back, where, and what is lost for good?
8. **Reach.** Text at 200%, the smallest phone, several monitors with the
   primary not leftmost and mixed scales, the keyboard alone, a screen
   reader ([Accessibility](../brand/README.md#accessibility)).
9. **The same everywhere.** One behavior on every platform, decided once:
   a flow or `kit.rs` in `pace-client`, or `brand/tokens.json`
   ([Parity](../brand/README.md#parity)). What stays native says why.
10. **Real conditions.** Which conditions the rigs miss it meets, and which
    were run on real hardware.
11. **The other person.** Who else sees it happen (the person at the
    computer, a guest, another of their devices) and what they are told.

## Getting Started

### Install

- **Today:** each package is on the latest release, Android's as an APK,
  and the iPhone and iPad app is on the App Store
  ([Install](getting-started.md#install)).
  Installing shares nothing. Without an NVIDIA GPU a computer may need
  **Get OpenH264 From Cisco** on This Computer.
- **Breaks under:** Windows' unsigned installer
  ([Windows](windows.md#install)); a Mac app built from source, signed ad
  hoc, loses its permissions at every update.

### First Run

- **Goal:** from nothing to "my devices can open this computer", or to
  watching someone's computer with only an invite.
- **Way in:** the app opens on it in a device with no fleet; CLI `pace
  create`, `pace join`.
- **Today** ([flows/setup]): **Join as a Guest** above three steps, so an
  invite needs no setup. **1. Name This Device**, saved as the built-in
  Tailscale's name before step 2, and kept as typed: leaving a fleet,
  starting over or Use Recovery Code offers it again. **2. Connect Your
  Devices**, skipped when Tailscale is connected; else **Sign In to
  Tailscale Here**, **Use the Tailscale App** or **Set Up Later** (the local
  network alone). **3. Start or Join a Fleet** asks "Is this the first
  device you've set up with Pace Remote?": **Start a New Fleet** ("Yes, it's
  my first") and **Join a Fleet** ("No, I set up another device already")
  look alike, Start listed first on a computer and Join on a phone, so a
  second computer isn't led into a fleet of its own. On a desktop **Share
  This Computer's Screen** starts on, and on a laptop (as its firmware
  says) off, with the reason under it: a laptop is mostly what you connect
  from, and on a Mac sharing asks macOS for Screen Recording and
  Accessibility. Creating goes on to [the recovery code](#the-recovery-code),
  then Permissions only where something is needed now: on a computer that
  shares, what its host measures as needed (the Fleet page's own test); on
  an iPhone, Local Network ([flows/permissions]). A phone's camera,
  microphone and notifications are asked for where they are used
  (notifications as an invite is made).
- **Fails:** "Couldn't create the fleet" with the cause; a phone with no
  passcode can't keep the fleet key, so it makes no fleet.
- **Waiting:** a device's own join code works for 15 minutes, as `pace
  join`'s does, counted down beside it, and until three wrong codes. Run
  out: "That join code ran out", with **Show a New Join Code**
  ([flows/setup], and This Computer's code in [flows/share]).
- **Interrupted:** a phone waiting with its code keeps waiting while the
  app is in the background (Messages, a password manager, the phone locked
  on the way to the computer); a suspended iPhone app answers once it's
  back. A code typed on the admin device meanwhile joins, and Android's
  question to keep the fleet key waits for the person to come back to the
  app. A code typed from an admin device stays typed.
- **Breaks under:** a real Tailscale account (run against Tailscale's own service on two stand-in
  machines only; every other run used headscale).

### Add a Device

- **Goal:** a new phone, laptop or headless server in the fleet, known to
  work.
- **Way in:** **Add a Device** in the head of Home and the Fleet page (a
  plus on a phone), beside the sidebar's Computers and in
  the tray (admin devices; others see why not); CLI `pace add CODE`.
- **Today** ([flows/add]): **Show Join Code** first, a QR code and code
  that work once for 5 minutes, counting down, which a phone's Join a
  Fleet scans or types, and a computer types under **Enter Join Code
  Instead** (its Join a Fleet shows its own code first). **Enter Join
  Code** takes the code a computer shows at once, or a phone under **Show a
  Join Code Instead**. Those instructions are one set of words
  ([flows/words]), the same on every platform. The admin device approves
  the new one on a card with its fingerprint, under the name it was given
  as typed ("Sam's Tablet"). A computer that shares is added as one to
  open, never an admin. **Role** starts at Standard: Host Only or, for a
  device that shares no screen, Admin beside it on the approval card, all
  three under **Enter Join Code**, where what the code belongs to isn't
  known yet. A Host Only that turns out not to share is refused, with what
  to turn on there. The new computer's own welcome says it is host only.
  **Its Screen** then waits up to 60 s for the computer to share, and says
  "Not Answering Yet" with **Check Again**. Every name a person reads is
  as it was typed; the fleet's own name (`sams-tablet`) is only where a
  machine needs it (`ssh`, an address).
- **Fails**, both ways, by the refusal's typed reason (`join_refused` in
  the protocol), never a sentence matched; the words for each are in one
  place ([flows/words], `join_failed`). A code that doesn't work, or
  didn't match (with the code the other device shows now: an old code is
  a wrong one); a device that stopped taking it after three, with the
  button that makes a new one; a code that reached a device that isn't
  joining or adding; an admin device that didn't add it (Cancel there) or
  couldn't (its fleet key wasn't unlocked); a fleet key not kept;
  "Nothing answered at that code", naming Tailscale or the same network
  by the address the code holds; someone else's device; a name already
  taken, with **Replace Studio**, asked first. A device waiting with its
  code says when a wrong one was typed for it, and how many tries are
  left.
- **Interrupted:** the QR code runs its 5 minutes while the admin app is
  in the background, since nothing joins until the person approves it on
  the card; a suspended iPhone app can't answer meanwhile, so a scan then
  fails and works on its return. Run out: "That join code ran out" with
  **Make a New Join Code**. The new device keeps waiting.
- **Undo:** [Remove](#remove-a-device-or-a-lost-one).

### Permissions

- **Goal:** allow only what this device needs, once, knowing why.
- **Way in:** first run, where wanted ([First Run](#first-run)); the Fleet
  page's "Pace Remote needs a permission" with **Open Permissions**;
  Settings, **Permissions**. Windows' service and firewall are put in place
  by sharing itself (the administrator prompt); first run shows them only
  when that was declined or failed.
- **Today** ([permissions.rs], [flows/permissions]): each row is measured
  just now by the program that holds it, never read from settings, and
  says **Allowed**, **Needed**, **Not Asked Yet**, **Off** or **Not
  Counted** (a Mac build an update replaced), with the one button that
  fixes it. The rows per platform are in [The App](using.md#the-app). A
  phone asks for its camera and microphone where they are first used, and
  for notifications as an invite is made. One that only adds something
  (notifications, the microphone, the camera) and was declined reads
  **Off**, says what it would add, and raises no banner: the Fleet page's
  banner is for a permission Pace Remote needs. First run's page shows only
  what is needed now. While one is off, **Copy for AI** under the rows
  copies which, to ask someone about. On a Mac whose host lacks Screen Recording
  or Accessibility, **Reset Permissions** under the rows clears Pace
  Remote's own entries (switches another build left look on and count for
  nothing), forgets that this build asked, and restarts sharing so macOS
  asks again; CLI `pace doctor reset-permissions`.
- **Breaks under:** a Wayland desktop with nobody at it to answer the
  dialog; a Mac build replaced by an update.

### Share This Computer

- **Goal:** let my devices open this computer, now and after a restart.
- **Way in:** desktop This Computer, **Share This Computer**; the tray;
  CLI `pace share on|off`.
- **Today** ([flows/share]): an admin device signs its own key in; any
  other waits with a join code, as at first run. With no Tailscale in use,
  sharing turns **Local Network** on and says so. **Keep Sharing at the
  Sign-In and Lock Screen** installs the system service through the
  system's administrator prompt (**Manual Command** when none opens).
  **System Health** shows only what needs fixing, with **Copy for AI**
  beside it while something does. A running host reads its
  settings every 2 s ([host/settings]). A service that starts another copy
  of Pace Remote (the app opened from the disk image first, then from
  Applications; an AppImage moved; a copy replaced) is moved to the copy
  the app opens from, with its options, as the app starts and on `pace
  share` ([service.rs]); `pace doctor` names one it can't move.
- **Fails:** "Couldn't turn on sharing" with "Administrator approval was
  canceled." or the program's words. On Wayland a viewer is told the
  computer "is waiting for its owner to allow screen sharing".

## Connecting

### Open a Computer

- **Goal:** my computer's screen, quickly, wherever I am.
- **Way in:** a **Ready** card (click, tap, Enter); the Command Palette;
  a phone's widget or shortcut ([quick.rs]); CLI `pace open NAME`.
- **Finding it** ([home.rs], [status.rs]): the computer used last leads, an
  open one before any other, and the rest stand by name, so a card never
  moves because of a check. A press does the one thing that helps: opens the
  screen, shows the one that is open, opens a terminal where the person
  chose that, wakes one that is **Asleep**, and otherwise says why it can't
  ("studio isn't answering. Check that it's on."). On a phone a press still
  tries one the last check found silent: that check can be minutes old.
  **Open All** opens a group's, or all of them, once two can be opened. A
  host-only computer lists none, and says why.
- **By its picture** ([pictures.rs]): a card can show what the computer's
  screen last looked like ([Last Pictures](security.md#last-pictures)). One
  never opened from here, or a device that keeps none, shows a quiet gray
  piece of coast with the computer's kind drawn in it ([coast.rs]): its own,
  the same on every device, so ten new computers are told apart before their
  names are read, and nobody takes it for the computer's screen. That is the
  whole first Home after an update from a version that kept no pictures.
  The iPhone and iPad draw the computer's kind alone there for now (the coast
  is planned). On them the picture is taken from the decoder as the screen
  leaves the front and as the app goes away, before iOS suspends it, so the
  card already shows it on the way back ([LastPictures.swift]).
- **On an iPhone** the lead card is the whole width and a press anywhere on
  it opens the computer, with Terminal and Files under the same thumb; the
  rest are two to a row. Search joins the head once there are more than six.
  **On an iPad** the sidebar keeps every computer one press away from any page
  or screen, and brings back what was last in front there ([HomeView.swift],
  [Places.swift]).
- **Going between them:** on a desktop the sidebar has every computer with
  its picture, in an order that never changes, so the one you want is always
  where it was. A press opens it, or brings back what was last in front
  there: its screen, a terminal, its files. The strip in the title row is
  that computer's alone, so a tab says what it is and never whose. **Side by
  Side** shows every open screen at once ([sidebar.rs], [workspace.rs]).
- **Today:** cards are asked every 10 s ([reach.rs]), in the words of
  [The App](using.md#the-app). One that stops answering keeps its card with
  "Seen 12 min ago" ([last_seen.rs]). On a desktop the asking runs beside
  the window ([clock.rs]), which draws again only when an answer changed. The way is chosen per computer: the
  local network where found, then the tailnet, then a set address
  ([ways.rs]).
- **Waiting:** "Connecting to studio…", then how it is reached ("Over
  Tailscale.", "On the local network."), never its address and port,
  with **Cancel** under it; Escape is Cancel too, since the keys are not
  the computer's until there is a picture. The line under the words keeps
  its place while it is empty, so nothing moves when it comes. A first
  connection waits up to 10 s for the computer to answer, starting a fresh
  handshake every 3.3 s (and again after a second when the computer says
  it is busy), and after 3 s says "Still trying. A slow or busy network
  can take a few seconds more." ([net/mod.rs] `first_connect`), so a
  tunnel's lost first handshake (WireGuard repeats it after 5 s) doesn't
  read as a computer that is off. A first connection that never worked is not retried, except while
  this device is waking it (a Wake from any of its programs, or `pace
  wake`): then it is tried again until the computer answers or the wake
  gives up, up to 2 min, saying "Waiting for studio to wake…" and how
  long ago it was asked ([running.rs], [waking.rs]).
- **How long:** the app and the viewer listen to the local network from
  their start, and the decoder opens while the computer answers, so the
  click is followed by the connection at once. A tab or window says its
  size in the session's first word, and the computer sends a picture that
  size from the first frame; a phone or tablet says its screen long side
  across however it is held, so a picture opened with it upright does not
  start small and jump. On the stand-in fleet a new viewer window had
  its first picture 0.45 s after it started: it does not wait for the
  local network's answer when it has a place to go without one ([ways.rs]).
- **Fails:** [When It Fails](#when-it-fails).

### Nearby, Over Tailscale, and Away

| Way | On by | What to know |
|---|---|---|
| Local Network | Sharing with no Tailscale in use | Found by a tag only the fleet can work out; an iPhone needs Local Network; the key is the whole check |
| Tailscale, the app or built in | Settings, **Tailscale**, **Set Up…** ([flows/tailnet]) | Anywhere. A computer drops off after 180 days unless key expiry is off: **Key Expiry** with **Open Tailscale Admin** |
| Open to the Internet | This Computer, off by default | The person forwards UDP 47600 and TCP 47601 and sets the address (**Set Address…**); `pace doctor` flags it |

- **Breaks under:** a local-network fleet used from away: nothing reaches
  it. The words say where this device looked (only the local network,
  while it isn't on a tailnet) and point at Tailscale in Settings
  ([ways.rs]); a computer reached at its internet address is told apart
  by its port.

### The Computer Is Asleep

- **Way in:** a press on its card, or **Wake** on it, and in its menu;
  **Wake** on the panel of a
  session that couldn't reach it, and on the banner of one whose computer
  stopped answering; CLI `pace wake NAME`, which `pace open` names when a
  computer it can wake doesn't answer.
- **Default:** offered only where the fleet holds the computer's wake card,
  the card says an adapter wakes it, and someone could send the packet:
  another computer of the fleet, or this device when it is a computer
  ([pace-cli wake.rs] `can_wake`). Only once nothing answers. A phone in a
  fleet with no other computer is not offered Wake: where nothing answers
  it is told "If it's asleep, this device can't wake it: a phone can't send
  the wake packet, and your fleet has no other computer to send it on
  studio's network.", and the card's menu says the same beside Wake.
- **Today** ([flows/wake], [waking.rs]): awake computers of the fleet on
  its network send the magic packet; a phone never can. From the menu,
  one notice moves from "Waking studio" to "studio is awake" or "studio
  didn't wake" and what to check. From a session, the panel says "Waking
  studio…" and who was asked, and the session opens as soon as the
  computer answers; mid-session the banner says so in place of
  reconnecting, and Reconnect Now stops waiting. A session opened while a
  wake is under way waits for it (Open a Computer).
- **Fails:** "studio didn't wake" with what to check and **Try Again**;
  "Couldn't wake studio" with why (no computer of the fleet is awake on
  its network) and Close.
- **Breaks under:** a really sleeping computer, never woken this way yet.

### Sign-In and Lock Screens

- **Goal:** type my password through the viewer after a restart, or unlock
  a locked screen.
- **Today:** only with **Keep Sharing at the Sign-In and Lock Screen**
  ([Linux](linux.md#the-system-service), [Windows](windows.md#the-service),
  [macOS](macos.md#the-system-service)); without it a restarted computer
  shows nothing until someone signs in. Ctrl+Alt+End sends Ctrl+Alt+Del. A
  guest gets no picture or input at these screens or a permission prompt.
- **Breaks under:** a locked Mac's login window; Windows' secure desktop.

## In a Session

### The Picture Appears

- **Goal:** the computer as if sitting at it, readable on this screen.
- **Default** ([monitor.rs], `standard`): its own monitors as they are,
  nothing changed on it: all as one picture when this screen shows them at
  three quarters of their size or better (its scale counted), else the
  primary, else the first. The last choice any of the person's devices made
  wins, with a notice and a way back; one that can't be shown falls back to
  the primary and says why.
- **Waiting:** "Connecting…", then the picture fades in. The computer
  owes the first picture from the moment the session starts, so a capture
  that never finishes its first look is said after 3 s like one that
  stops later. With nothing to
  show: "No picture from studio", the reason, **Try Again** where asking
  again can help; its title, words and buttons are the core's for every
  app ([session.rs] `no_picture`).
- **Breaks under:** a primary that isn't leftmost; a desktop with no
  primary (Sway, Hyprland), where "first" is leftmost (as a picture's
  fallback only: nothing calls it main, and **Show Its Main Monitor**
  reads **Show Monitor 1** there); Wayland, where only monitors chosen in
  the portal's dialog exist.
- **In a tab** the picture is drawn and shown as it arrives, as in a
  window of its own, 3 to 4 ms behind that window on an RTX 3070, which
  still draws the decoder's own surface ([performance](performance.md#the-apps-tabs));
  the delay a tab's bar says is the presented picture's, as the window's
  is. Measured on a GPU-backed Xwayland and a headless KWin, not yet on a
  monitor.
- **Interruption, on a phone:** the app out of sight, the computer sends
  no picture (on Android its sound goes on); back, the last picture is there and a
  new one comes a round trip later, or once the session has connected
  again, tried after a second of hearing nothing.
- **A radio that goes silent** for a moment shows the last picture, then
  the newest at once, never the ones between played out ([pacing.rs]).

### A Device That Can't Keep Up

- **Goal:** a picture that moves and is current, on a device slower than
  the picture: a phone decoding in software, a laptop busy elsewhere.
- **Default** ([keeping_up.rs], `pace-host`'s `rate/decoder.rs`): nothing
  to choose. The device measures how far behind its decoder is and says
  so in every receiver report; the computer sends it fewer frames a
  second, then a smaller picture, within about a second, and tries more
  again after a few seconds of keeping up. A device beside others that
  keep up gets the second, smaller video, so the picture on the desk stays
  as it was. It never asks for keyframes because it is behind.
- **Waiting:** none. While it catches up, a picture half a second old is
  dropped for the present (a jump, not a freeze). It is a state, never a
  notice over the picture ([picture_state.rs], `Session::picture_state`):
  the gauge beside the Session Bar's delay, on the phones' pill too, with
  "Lower Quality" beside it for five seconds as it begins (once for each
  computer and cause while the app runs, a resting pill brought back
  meanwhile), and on a desktop a chip at the picture's top right while
  the bar is away. A tap (the open bar) or the pointer says why: "studio's
  picture is turned down so this iPhone keeps up." / "This iPhone
  couldn't show every frame, so it gets 15 fps at 75% size. More comes
  back once it keeps up." The Meter stays the connection's grade: the
  connection is not the cause, so it is not lowered. Statistics has
  the numbers ("15 of 60 fps").
- **Failure:** still behind with the picture reduced for it: the mark's
  label becomes "Can't Keep Up", "This iPhone can't keep up with studio's
  picture." / "It skips ahead to stay current. Closing other apps may
  help.", for as long as it skips. The session stays usable; nothing
  ends.
- **The computer is the slow one** (`pace-host`'s `rate/host.rs`): its
  encoder beside a game that takes the processor or the GPU makes fewer
  frames than it is asked, each late by the one before. It times its own
  frames and within about a second makes what it keeps up with, fewer
  frames or a smaller picture as the device's picture preset chose, and
  takes more back as it has room. The same gauge and "Lower Quality", with
  "studio's picture is turned down so studio keeps up." / "studio couldn't
  encode every frame in time, so it makes 34 fps. More comes back once it
  keeps up."; the Meter is not lowered for it, and Statistics has the
  numbers.
- **Interruption:** the device freed (another app closed) gets the whole
  picture back in a few tries; one still slow is tried less often, up to
  once a minute.
- **Same everywhere:** the measuring, the skip, the words and when they
  are said are `pace-client`'s, for the desktop app and viewer, iPhone,
  iPad and Android; the reduction is the host's, on every platform.
- **The other person:** another device held down by this one's decoder
  reads "studio's picture is turned down so tablet keeps up." under its
  gauge, only where
  there is no second encode to be had.

### Monitors, Added Screens and One Screen

- **Way in:** the Monitors menu ([monitors.rs], `screen_menu`):
  **studio's Own Monitors**, **Add a Screen to studio** (**Extra Screen
  Beside Monitors**, **Extra Screen as Main**), **Blank studio's
  Monitors**, **One Screen While Connected**; Ctrl+Alt+Shift+N.
- **The map and the numbers:** the computer's monitors as its own display
  settings arrange them: turned ones tall, each at its height, at the
  size its settings give it (a 4K monitor at 150% no bigger than its 2560
  logical pixels), the one shown checked ([monitors.rs], `map`). Monitor 1
  is the main monitor, the rest numbered left to right, the same in every
  app, in `pace guest` and in Next Monitor (`picture/order.rs`). The
  system service reads where the desktop put each monitor from the
  owner's desktop, and keeps the last arrangement read while it cannot
  ask again; one it never could read is left to right in the kernel's
  order (`system/arrange.rs`).
- **Switching:** another monitor of the same size changes the picture in
  about two frames (30 to 40 ms on the stand-in fleet) where the computer
  reads both into the same memory (X11); elsewhere, and between monitors of
  different sizes, its encoder opens again, a pause of 0.15 to 0.8 s.
- **All Monitors:** offered wherever more than one monitor is lit, by
  every host, the system service included at the sign-in and lock screens
  (`system/console.rs`): the monitors at their places on one grid of
  pixels, turned ones upright, the gaps between them black. A picture
  wider than the encoders take or than the device's screen is sent
  smaller, and the row says so ("6000 × 2654 at 46%"), never hidden.
- **Pointing:** a click or a touch on the picture lands where it is on the
  monitor under it, turned, offset or scaled, on every host: the picture and
  the pointer share one place for the monitor (protocol section 5.6).
- **Today:** the picture is the computer's: every device of the person's
  sees the same choice, the last one wins (a second screen apart: it has a
  picture of its own, listed to the others as "Added Screen (tablet)"
  where the system lists it, and left on by their One Screen and
  blanking). As Main asks first when someone
  is using the computer. Whoever is at the computer keeps its keyboard and
  mouse, shared with the devices by design; blanking and One Screen change
  only what its monitors show, and nothing at the desk ends a session. An added screen is never stood in for: when it
  can't be made (a turn, after sleep), "No picture from studio" and **Try
  Again**; after a drop it is kept 60 s. A Mac with no screen lit asks
  **Use This Device as studio's Only Screen?**
- **One Screen fails:** a computer that can't (monitors that are parts of
  one screen, as a virtual X server's are) mutes the switch with why, and
  no device asks for it there. One that tries and fails tells the device
  that asked, once: "Couldn't turn on One Screen on studio" and why
  ([monitors.rs], `one_screen_failed`; the host's words in
  `display/one.rs`); the switch stays off and can be tried again, and the
  device forgets it for that computer, so no reconnect asks again.
- **Undo:** leaving restores everything. One Screen comes back on a drop
  (within 30 s), a host crash, and after a power loss; it is never used at
  the sign-in or lock screen, for guests or for a second screen.
- **Reach:** the menu's sentences are long, so it grows with the text: the
  desktop's widens with Text Size; on a phone or tablet it opens in the
  Session Bar's panel, as wide as the panel, under the bar's buttons (the
  Monitors button stays in view, lit), and scrolls there where it is
  taller than the room, as on a phone held sideways, with a fade and a
  hairline at each edge with more past it. A name is never cut: its size
  goes under it where both don't fit, and at the largest sizes (an
  accessibility size; a font scale of 1.3 or more) always.
- **The other person:** a guest of one monitor sees nothing while the
  picture shows another, all of them, an added screen or One Screen. The
  owner is told where they look: the Session Bar's chip reads **Guest Sees
  Nothing** and a notice says why with the one fix (**Show Monitor 1**,
  **Turn Off One Screen**, or **Choose What They See…** when the monitor
  is gone) (`Session::take_guest_blank`); Invite a Guest says **Sees
  Nothing** under the guest; `pace guest list` says "Here, Sees Nothing
  Now". The computer says why in the invite's state (`unseen`).

### Full Screen, Resizing and Several Monitors Here

- **Today:** **Full Screen** (Ctrl+Alt+Shift+F, the bar, a tab's menu, a
  Mac's green button) fills the monitor the window is on, every key going
  to the computer; the top edge brings the Session Bar, and the first time
  a notice says how to leave. From the app's tab it is the app's own
  window that goes full screen, the sidebar and the strip away, the same
  session going on: no new connection and no other window, in and out at
  once, and back in the tab as it was (Capture Keys as before). **Pop Out** (Ctrl+Alt+Shift+B)
  is the viewer's own window, still a new session, which keeps what the
  tab had on: muted, the clipboard choice, Capture Keys, a second screen.
  **Add a Screen This Size** is offered once
  per computer when the shapes differ. **Move Window to Next Monitor** is
  under More. A tablet's Full Screen hides the strip until **Exit Full
  Screen**; a phone is always full.
- **Resizing and turning:** a picture at another size is drawn through
  the sharp filter, one pixel on one pixel where it fits. A viewer window
  the person resized keeps that size when the computer shows another
  monitor or all of them; one the viewer sized follows the picture. The computer
  sends no more than the tab or window draws: half a second after a
  resize settles, the picture is made that size (an encoder opened beside
  the one in use, so the picture does not stop), and a plain window that
  follows the picture asks for the most it grows to. Moving the app's
  window to another display tells its computers that display's size,
  scale and refresh rate, as the viewer's window does. An added screen
  is this device's size; turning the device turns it, windows kept.
- **A smaller screen than the space:** a 1280x720 computer in a large tab
  is drawn as large as the tab when it would grow by 1.4 times or more,
  and in full screen and the viewer's window always; otherwise one to one,
  sharpest, with a border. **Fit to Window** and **Actual Size**, under the
  Session Bar's Picture, choose for each computer, in the app and the viewer
  alike ([monitors.rs] `fills`).
- **Out of sight:** a tab behind another, the app minimized or hidden in
  the tray, and a minimized viewer window are sent no picture: the
  computer stops capturing and encoding for them, and the session, its
  sound and clipboard stay. Coming back shows the last picture for a
  frame or two, then a fresh one (the computer hears of it 9 ms after the
  click, and its keyframe is there about 25 ms later on the stand-in
  fleet).
- **A smaller picture on purpose:** Games (about 1080p above 60 frames a
  second), a lower rung on a slow link, or all monitors fitted to the
  encoder send a picture smaller than the computer's screen. A step from one
  size to the next, down on a link that slows and up again after, takes one
  frame's time and never stops the picture, the Linux system service's
  included. It is drawn
  as large as that screen in the tab, full screen and the viewer's window,
  so a preset changes the detail and never the size.
- **Breaks under:** monitors at mixed scales here; the
  [scaling rules](architecture.md#scaling-and-display-density) at a scale
  other than 100%.

### The Session Bar

- **Today:** desktop: the top edge, the handle at the top middle,
  Ctrl+Alt+Shift+M, or a controller's Back and Start held; its rows are in
  [Screens](using.md#screens). Phones: a pill that rests out of sight a
  few seconds after the last touch, and stays while a screen reader is on.
  In the app, Ctrl+Alt+Shift+M gives the bar's first button the keyboard
  (Tab walks the rest, Escape gives the keys back to the picture). A click on the handle or on the picture
  state's chip (Lower Quality) opens the bar and never reaches the
  computer. The
  handle hides while a banner says something there. Where the bar stood
  calls it back for 3 s after it went, not for good, so work along the top
  of the computer's screen doesn't keep calling it. A viewer window opens
  it from a band 6 units deep at its top, since the title bar above takes
  a pointer that overshoots the last row. Each tile of Show All Side by
  Side has its own bar.
- **While a menu is open** (More, Monitors, Picture, Statistics), the
  desktop bar stays wherever the pointer goes, so the way into the menu
  can cross its dividers and padding; it leaves once the menu closes
  (Escape, a pick, a click on the picture) and the pointer is away. In
  the viewer the open menu takes Escape, and the arrows give the bar the
  keyboard.
- **Picture is a button on the bar** of the app and the viewer, as on the
  phones: the goal is Games before a match starts. Each preset says
  what it is for, what it keeps on a slow connection and the numbers it asks
  for on this device ([preset.rs] `says`); then Fit to Window and Actual
  Size, only while the picture is smaller than the space. A long menu takes
  the window's height before it scrolls. The wheel stays in the menu and
  keyboard focus brings the selected row into view. The viewer's Monitors
  map numbers its tiles as its rows name them.
- **The keyboard goes back to the computer** once the pointer is done with
  the bar, whichever button it pressed: what is typed next reaches it.
- **Playing on another preset**, the person is offered Games once for each
  computer, at the first button of a controller or as a locked mouse is
  let go (a locked one can press nothing)
  ([session.rs] `take_games_offer`): "Playing a game?", **Use Games**.
- **How it goes while playing**: Statistics' **Keep in View** leaves one line
  over the picture, remembered for the computer ([statistics.rs]). The delay
  it and the bar say is the picture's, "– ms" until one has moved, never the
  round trip in its place.
- **While updating devices one at a time**, changing Picture keeps the
  session open when the computer supports it. With a 0.1.0 computer, a
  preset change reconnects automatically. Resizing the window never
  forces a reconnect.
- **Which buttons, in what order** ([bar.rs], `session_bar`): the core
  decides for every phone and tablet, and a controller's focus walks the
  same order. Held in the hand, Keyboard and Trackpad
  lead, then Picture and Monitors: upright, a phone shows four before the
  row scrolls. Stood up like a
  laptop, the deck is both, so neither is offered, and the bar leads with
  what the deck can't do: Monitors, Mute, Picture, Guests, Statistics. At
  the largest text sizes only the first four or five fit before the row
  scrolls, which is why the order matters. A row that scrolls shows whole
  buttons only, spaced to fill the room between its two chevrons, and
  comes to rest on a whole button ([bar.rs] `bar_row`): a button cut in
  half beside a chevron read as broken. The open panel takes the
  screen's width, a side band the system keeps clear only for a camera
  and clock at its top included (the iPhone Duo's cover screen), below
  them, and never grows past its room.
- **Choices in the panel:** Monitors and Picture open under the row, in
  the panel itself, the button that opened them lit and a second tap
  closing them; one taller than the room scrolls there with the row in
  view. Picture lists the core's presets ([preset.rs] `Session::picture_presets`)
  with each one's whole sentence, under "studio's Picture" and "Kept for
  studio on this device." ([labels.rs] `session_words`), so a person reads
  what Work or Games gives up before choosing, and what each aims at: the
  presets for motion 120 frames a second at 1080p, those for reading 60 at
  up to 4K (the host holds a picture above 60 to 1080p). A pick folds the bar and a
  notice names it; another pick undoes it. It takes effect without
  connecting again: the computer steers to it and changes its encoder at
  the next keyframe where the size changes, and the other devices see no
  one leave and come back. A computer still on 0.1.0 is connected to again
  instead, so the pick works there too.
- **What it tells, in three kinds** ([kit.rs], brand/README.md, "Notice
  and Banner"): a **state** that needs nothing (the picture turned down,
  Guest Watching, an added screen) is a mark or chip on the bar and never
  covers the picture; a **confirmation** of what the person did is a
  notice for as long as its words take to read; what **needs them** is a
  notice with its action, or for a frozen or missing picture the banner
  or the panel. A first-time hint (Drag to see the rest) waits its turn
  (`WaitingNotice`): never over a notice being read.
- **The picture turned down** ([picture_state.rs], `Session::picture_state`):
  the gauge beside the delay, "Lower Quality" for five seconds as it begins
  (on a desktop in the corner's chip, so the bar's buttons never move under
  the pointer; in full screen that is all of it), once for each computer and
  cause while the app runs (a
  link that flaps, a reconnect or a fold don't cue it again; the mark
  stays five seconds past the cause, so it doesn't flash). A connection's
  limit shows once it costs frames, size, or over half the bits asked and
  enough to see (`shows`): the host says "reduced" of any rate a tenth under
  the ceiling, so Work on Wi-Fi that carries 50 of its 80 Mb/s would wear
  the mark for good. Its words, in the open bar on the phones and under the pointer on a desktop, name the
  real cause: what the connection carries ("turned down to fit the
  connection" / "The connection carries about 9.9 Mb/s, so the picture is
  less sharp."), never "slow", since the delay beside it may be low;
  another device's connection; a decoder; or the computer's own encoder
  ("studio's picture is turned down so studio keeps up."), which neither
  the connection nor the device can change. Statistics keeps the
  numbers.
- **A notice gets out of the way** ([kit.rs] `picture_notice_ms`): it hugs
  its words, at most 400 points wide, at the top on a phone or a tablet and
  at the foot of a desktop window, with a close mark (an X) at its end. A
  tap or a click anywhere on it puts it away, on a touch screen so does a
  swipe toward its edge, and a finger or a pointer on it holds it. Untouched,
  it goes after a second to see it and three words a second, never under
  four seconds: "Sound on" is gone in four, not six. What lands on it never
  reaches the computer.
- **Breaks under, notices that stay:** a notice the width of a phone sat
  over the top of the picture for six seconds or more, and nothing on it
  said it could be put away: a tap went through it to the computer. Hence
  the close mark, the tap and swipe that take it, and the shorter time.
- **Breaks under, notices:** a card over the picture covers what is being
  typed into on a phone, and "slow" misleads beside a low delay: a
  connection that carries 10 Mb/s of a 20 Mb/s picture with no queue is a
  bandwidth limit, not a slow link. Hence a mark, and words that say what
  the connection carries.
- **Words:** its switches (Typing, Terminal Keyboard, Paste Presses, Share
  the Clipboard, Use My Microphone) and the statistics line say the same on
  every phone and tablet ([said.rs] `switch_words`), and
  every button's and menu row's name is the core's on the desktop too
  ([labels.rs] `session_words`). Share the Clipboard is for this session
  alone on every app; Settings keep the default for the next
  (`Session::share_clipboard_here`).
- **Breaks under:** a real iPhone's 1 MB main-thread stack, which the bar,
  drawn three ways (as it fits, scrolling, at accessibility sizes), can
  overrun ([SessionScreen.swift]); a debug build in the simulator fences
  its main thread at half a device's stack, so such a body fails there
  first. A phone held sideways, where a popover or a system menu would run
  off the screen and cut each preset's sentence: Monitors and Picture open
  in the panel, and the row rests on whole buttons.

### Typing, Touch and the Mouse

- **Typing on a phone** ([typing.rs]): the goal is to type into the
  computer's field as into one of the phone's own, fixing a word a few
  back without retyping the rest. The typing preview over the key row is
  the text field the system types into, so autocorrect, dictation and
  input methods work, and a finger does what it does in any text field:
  tap or drag the caret, the space bar as a trackpad, touch and hold to
  select, delete or type over a selection, and the field's menu (Cut,
  Copy, Paste, Select All; its Paste is the key row's). It grows to three
  lines, then scrolls. The computer's field follows: the core turns each
  change of the field's text or selection into Left and Right to where it
  changed, Backspace for what went, then the new text, so a word
  corrected on the space bar or a selection typed over reaches the
  computer as the phone shows it. Before anything is typed it says "What
  you type shows here", in two lines where one won't hold it, never cut;
  **Hide** or **Show** at its end, a password field's words, hides the
  text and its caret, and the keyboard's suggestions, autocorrect and
  capitals with them, so a password arrives exactly as pressed; beside it a key puts the keyboard away. A key row
  under it adds Esc, Tab, Ctrl, Alt, Cmd and the arrows, whose ← and →
  move the field's caret with the computer's while it is in the text; a
  chevron at each edge it goes on past says so and scrolls it. The row's
  and the preview's words grow with the system's text up to the largest
  standard size and stop, so the cover screen of a folding phone keeps
  them whole. A hardware keyboard sends physical keys (**Command Key**,
  **Swap With Ctrl** in Settings).
- **What is typed into stays in sight** ([touch.rs] `keep_field_in_view`,
  the same on every phone and tablet): when the keyboard and the typing
  preview come up, the field stays where it is on the screen if they
  leave it in sight; otherwise the picture moves the least that puts it
  28 points above them. The field is the one the computer says has the
  focus, where its focus hints say where (AT-SPI on Linux, the
  Accessibility API on a Mac, UI Automation on Windows); without one, the
  pointer stands for it, since the tap or click that chose the field
  landed there, in trackpad and direct mode alike. A picture fitted whole
  keeps its size and is raised only as far as that needs, never shrunk
  into the room above the keyboard; a zoomed one keeps its zoom. Steering the pointer meanwhile,
  the view follows it as when zoomed in. The person moving the view
  makes it theirs until the keyboard goes down or the focus moves; when
  the keyboard goes down, the view from before comes back, unless they
  moved it.
  **While the keyboard is up** the folded Session Bar is not a pill over
  the picture but a tab at the key row's start ([bar.rs] `pill_place`):
  the lamp, and the picture state's gauge while there is one. A tap puts
  the keyboard away and unfolds the bar, Keyboard first in its row to
  bring it back. Held sideways, the keyboard, the key row and the preview
  leave a strip about as tall as the pill (96 points on an iPhone, 48 dp
  on an Android phone), so the whole strip is the picture's, held either
  way, on every phone and tablet.
- **Where the computer's caret can't follow** (the core decides each):
  it moves only by Left and Right, one per character, which cross a line
  the computer's field wraps like any other character, where Up, Down,
  Home and End would land wherever its wrapping puts them. While text is
  selected on the phone the computer's caret waits; Backspace or new
  text takes the selection there. Nothing is deleted forward: Delete
  removes a file where the computer's focus is not in text. Backspace
  with the caret at the field's start deletes what comes before the
  typed text on the computer, and the field keeps its own. The field
  empties, and typing goes on wherever the computer's caret is, whenever
  it can no longer stand for the computer's text: a tap or click on the
  picture, the computer saying its focus moved to another field, a key
  the field can't follow (Up, Down, Home, End, Tab, Esc, a combination, a
  hardware keyboard's key, ← or → past the typed text), a new line, a
  paste, another monitor, a reconnect, the keyboard put away, or past 500
  characters, which would be that many arrows to cross. Nothing says so
  but the empty field: the computer's own field shows where its caret is.
  The person at the computer sees the caret move and the edits land.
- **Touch** ([touch.rs]): a phone starts in trackpad mode, a finger
  steering a pointer; a tablet, a touchscreen laptop and a folding phone's
  lid stood up like a laptop (its deck is the trackpad) in direct mode
  ([gestures](using.md#screens)). A pinch zooms this device's view.
- **Trackpad mode** ([touch.rs], [session.rs] `trackpad_move`): a stroke
  moves the pointer as far across as down, measured against the picture as
  drawn, so a desk of monitors, one turned upright or a picture the
  computer sends smaller all feel the same. It accelerates on one smooth
  curve modeled on a Mac's trackpad (`trackpad_gain`): 0.8 times as far as
  the picture shows for a finger barely moving, so a pixel can be reached
  on a picture drawn small; one to one at about 200 points a second; twice
  at 500; nearing six times on a quick flick, with no corner where a
  quicker stroke stops counting. The speed is read from the touches' own
  times, smoothed over 40 ms, and Pointer Speed scales the whole curve. A
  finger that has settled (60 ms) steers once it moves 3 points, so a slow
  nudge starts at once; one that slid a little and lifted within a quarter
  second was a tap, and clicks where the pointer was. Zoomed in, the view
  follows a pointer steered toward its edge (`follow_pointer`, the same
  in every app): from a fifth of the way in at twice the size, three
  tenths at four times, taking up more of the movement the nearer the
  pointer gets, so the pan eases in, in the same frame as the pointer,
  and the pointer stays at least half that margin from the edge. A drag
  held at the edge glides on at the pointer's own speed, then faster.
  **Pointer** ([pointer_choice.rs], a phone's or tablet's Settings): with
  Computer's Pointer, the default, the computer draws its own pointer into
  the picture (`draw_pointer`), so the one seen is the real one, where it
  is and as it looks, a round trip behind the finger, and this device
  draws none once the computer says it does (`pointer_drawn_here`); a
  computer that cannot draw it gets this device's own. With Drawn Here the
  pointer is this device's, drawn at a pointer's usual size at any zoom
  (`pointer_points_per_pixel`). The
  pointer this device draws moves with the finger, never waiting for the
  computer, on the desktop app and viewer too: from the first move of a
  stroke, the pointer drawn is this device's own (`pointer_drawn`). It is
  drawn once per display frame along the path of the actual touches.
  The core measures how old the newest touch is, including refreshes
  between deliveries, and adjusts the drawing delay gradually. A steady
  swipe should move evenly even when two refreshes share a sample.
  The first step starts partway through the movement already received,
  so a quick flick has less distance to travel after the finger lifts.
  The cursor stops at the last point sent to the computer. A zoomed view
  follows the drawn pointer in the same frame. While a finger steers, the
  screen runs at its fastest even with a slower stream. Half a second
  after the finger stops, it returns to the stream's rate. Input goes to
  the computer immediately. The phones feed the core every sample the
  system gathered (240 a second on
  a 120 Hz iPhone), each at its own time, and a stroke's speed counts from
  its first move. It starts from where the computer last said its pointer
  is, when someone else moved it. On one monitor the pointer is locked to
  that monitor ([trackpad.rs]): it moves freely up to the edges and stops
  there, and moves off an edge the moment the finger turns back, never
  held, and the picture never switches to another monitor by itself. To
  work on another monitor a person picks it from the Monitors menu or
  Next Monitor, or shows All Monitors. There it stays on the monitors, never in the gaps between
  monitors of different sizes: pushed into a gap it slides along the
  nearest monitor's edge, and steered along an edge onto a monitor
  beside it, it goes straight on.
  **Tap-and-Drag**: a tap presses at once and lets go 250 ms later; a touch
  anywhere in that time carries the same press on as a drag (moving, or
  resting 400 ms), or, lifted at once, makes a double click. Its cost: a
  button that acts on release does so 250 ms after the tap; off in
  Settings, a tap is a whole click at once.
- **Breaks under:** the desktop app's touchscreen, whose touches come with
  no time of their own (egui), so its speed is read by arrival, smoothed,
  and its zoomed view follows each step as it comes rather than the drawn
  pointer; a stroke's first 3 points move nothing. On an iPhone or iPad a
  screen in front takes every edge, so a finger steering there is not held back by
  iOS: Notification Center, Control Center and Home take a second swipe.
- **Mouse and keys:** every button as a press and a release; **Lock the
  Mouse** (Ctrl+Alt+Shift+R); **Capture Keys**, which Ctrl+Alt+Shift+G
  always leaves. Ctrl, Alt and Shift wait here while nothing else is held
  ([held_back.rs]).
- **Interrupted:** held keys are let go on the computer when the link drops
  or the window goes away; nothing typed offline is sent later. Once
  nothing has arrived from the computer for 2 s (the picture frozen, the
  link not yet lost), every app says so (see
  [When It Fails](#when-it-fails)) and the core drops what is typed,
  clicked or tapped meanwhile, rather than deliver it in one burst when
  the link returns (a blind Return would run late); releases still go, so
  nothing stays held ([reconnecting.rs] `dropped_while_quiet`). Typing
  then says "Not sent: nothing is arriving from studio." once.
- **Breaks under:** a computer's field that changes what is typed on its
  own (an editor that closes a bracket, an address bar that completes,
  a field with a length limit) holds more or less than the phone shows,
  and a caret moved on the phone lands off by that much; a tap on that
  field starts over. Dictation, the space bar's trackpad and swipe typing
  were run on simulators and emulators only
  ([verification.md](verification.md)).

### Game Controllers

- **Today** ([gamepad.rs]): up to four, while the window has the focus;
  **Game Controllers** is on by default. Linux presents each as itself;
  Windows needs ViGEmBus; a Mac computer takes none (an Apple entitlement
  no build has). As a controller connects, every app says in the same
  words why the computer won't take it. **Touch Controller**, with **Edit
  Layout** per way of holding, on phones and touchscreen laptops
  ([touch_pad.rs]).
- **Breaks under:** real controllers and games, not yet run.

### Sound and the Microphone

- **Today:** the computer's sound plays here by default, in full-band
  stereo, about 45 ms behind on a clean link ([sound.rs]); mute in the bar
  or Ctrl+Alt+Shift+S. **Use My Microphone** (More) makes this device's
  microphone one on a Linux or Mac computer, never its default, one
  device at a time, never a guest's, and a computer running the system
  service too, made by its owner's helper in their session
  ([microphone.rs]); a Mac needs `sudo pace share microphone on` once, and
  Windows says it needs a signed driver. In the app the screen in front is
  heard while its window shows, whichever window has the keyboard, as in
  the viewer: a call or a video there goes on while another program is
  used here. One behind another tab or a page, or in a window minimized
  or hidden, is not. In 0.1.0 the app went quiet whenever another window
  took the keyboard.
- **Same everywhere:** what mute, the microphone and a computer with no
  sound say, and when the microphone starts and stops recording, are the
  core's for every app ([said.rs] `Moment`, [microphone.rs]
  `MicrophoneStep`): "Your microphone is on for studio.", "Couldn't open
  this device's microphone" and why, "No sound: …". How sound rides out
  a bad link is decided once, in `pace-sound`, for every app: no player
  changes its own speed.
- **Breaks under:** a link that stalls (Wi-Fi) costs delay rather than
  clicks: after the first stall the sound stays as far behind as the
  longest stall of the last 30 seconds (at most 150 ms), so lip sync
  slips there before it comes back. A desktop viewer on a machine too
  busy to run its sound thread on time runs dry, heard as gaps. Not yet
  run: a real phone over Wi-Fi or a cellular link
  ([verification](verification.md)).

### Clipboard, Files and Drags

- **Today:** the clipboard goes both ways during a session, while the
  window has the focus: text, and images up to 32 MiB; a copy over 256 KiB
  crosses only when pasted, and is gone after the session ([share.rs]).
  Files over SFTP in a tab or panel ([remote_files.rs]); a drop on a
  screen lands in its Downloads, and in the app a file dragged over the
  picture outlines it with "Drop to send to studio's Downloads"; a drag
  past the edge becomes one here.
  Transfers carry on after a drop; Delete asks, and skips the trash. A
  canceled transfer removes the file it was on: **Try Again** sends what
  didn't arrive, starting that file over.
- **Same everywhere:** what the clipboard, a drop on a screen and a drag
  say (sharing off here or there and how to turn it on, too large, didn't
  arrive, sending, sent), and a transfer's line in the Files drawer and in
  the phones' notification, are the core's ([said.rs] `Moment`,
  `files_progress_lines`, `files_outcome_lines`; [pace-ssh transfers.rs]
  `Progress::line`). A phone's Paste says what it pressed, offers **Paste
  as Typing** for one line, and a second paste within 5 s asks "Nothing
  pasted?" ([session.rs] `paste`). The Files browser's labels, its empty
  folder, a row's line, Delete's question and a name already there are
  the core's on every app ([labels.rs] `files_words`, `folder_empty`,
  `delete_question`, `clash_words`).
- **Breaks under:** a drag from a Wayland computer (it says it can't
  tell); a Windows program run as administrator.

### The Terminal

- **Today:** **Open Terminal** (Shift+Enter on a card) opens a running
  terminal ([shell.rs]): it outlives the tab, the app, a drop and a host
  restart, and ends on its shell's exit, **End…**, 72 hours unattached, SSH
  off, its device removed, sharing off, or the computer restarting; ten
  per computer. "SSH is off on studio" only where the computer said so at
  its last check; a port that refuses a computer that said SSH is on says
  "studio's SSH port turned this device away", with a restart or a
  firewall as the likely cause, and one that hasn't said either way says
  both ([pace-ssh words.rs] `port_refused`). Each is told apart from a host
  that isn't running.

### Who Else Is There

- **The person's other devices:** opening a computer another of theirs has
  open joins it, up to eight; **Here Now** says who ([here.rs]). A slow
  device gets a second, smaller video. **Disconnect Others** ends the rest
  ("Disconnecting laptop and tablet…", naming only the person's own
  devices: a guest stays), each told who did it and offered **Open Again**. A second screen joins
  nobody's picture and nobody joins its own: it is not in Here Now, and
  the others see its screen in their Monitors menu instead (not on
  Wayland, whose session shares the monitors it started with).
- **The person at the computer:** its sign (the p in the tray,
  notification area or menu bar, lit while someone is connected) names
  each device, with **Disconnect** and **Disconnect Everyone**, each guest
  with **Remove Guest**, and a device asking in with **Let In** and **Turn
  Away**, also as a system notification
  ([Who Is Connected](using.md#who-is-connected)). The computer's own app
  says it too: the device's card reads **Viewing This Computer** while the
  app's icon carries the sign. On Windows, where 11 may keep a new icon
  behind the overflow arrow until it is promoted, a device that opens the
  screen is also said in a notification, "Sam's Tablet is viewing this
  computer", with **Disconnect**, taken down when it leaves. A device
  disconnected there does not reconnect by itself.
- **Their other devices, from the fleet page:** a computer's card says who
  has it open, guests named as guests ("Open on laptop and Guest Sam
  (Phone)", `open_on_label`, from `HostServices::viewers` and `guests`),
  as of its last check: every 10 s while the page shows, on every
  platform (`kit::check_every_ms`).

## Guests

### Invite a Guest

- **Goal:** let one person outside my fleet watch, and maybe play on, one
  computer, for as long as I want, without handing them anything else.
- **Way in:** a computer's menu, **Invite a Guest…**; **Guests** in its
  screen's bar; the tray; CLI `pace guest invite NAME --screen
  main|all|MONITOR [--elsewhere] [--no-ask]`.
- **Default** ([flows/guests], [host/guests]): the computer lists its
  monitors before it first answers, even with nobody watching it
  ([display/mod.rs], `list_monitors`), so the choice is never made blind
  ("Asking studio…" meanwhile). A system service lists them as it would
  for a picture: Linux's from the kernel and the desktop's arrangement,
  Windows' and the Mac's through the helper in the person's session. Only
  the computer's own monitors are offered: never a screen made for a
  viewer (Second Screen, a screen the viewer's size), nor the one monitor
  One Screen left on. **Screens They See** needs no answer with
  one monitor; with more, nothing is chosen and **Make Invite Link** waits,
  since a wrong guess shows a stranger what they were never meant to see.
  Each monitor reads as the desktop names it, with where it stands and its
  size ("On the left, 2560 × 1440."); "The main monitor" only where the
  desktop calls it primary (KDE's priority 1 and GNOME's primary on
  Wayland, [desk.rs]; RandR's on X11; Windows' and the Mac's main
  display). With several and none primary (Sway, Hyprland), none is called
  main, and `--screen main` is refused. A computer that can't list them
  (nobody signed in on a Windows service, its monitors dark) offers **All
  Screens** alone and says to open it once, and its log says why. **Ask
  Before Letting In** on, **For Someone Elsewhere** off. A guest sees and
  hears, may use one controller, and can't type or click until given
  **Keyboard and Mouse**, asked first.
- **Lasts:** an unused link 15 minutes; no timer while the guest is there;
  15 minutes after they leave, to come back. Three guests among eight
  devices.
- **Waiting:** "Asking studio…"; "Asking Your Router…" for someone
  elsewhere.
- **Fails:** "Couldn't reach studio" with **Try Again**; on this computer
  with sharing off, **Turn On Sharing and Create Invite**; "That didn't
  happen" with the computer's reason.
- **A knock reaches the owner** ([client/guest], `knock_notice`): the
  invite's banner while it shows; the computer's connected sign and a
  system notification there, always; with the sheet closed or the app out
  of sight, a notice and a system notification with **Let In** and **Turn
  Away** (Let In waits for the phone's unlock). Android keeps an invite
  that asks first listening as a foreground service with a quiet "Waiting
  for Your Guest" notification until it is used or ends; iOS only for the
  half minute it lets an app run after it leaves, which the invite says
  under its link; a desktop while the app runs. Every other running
  device of the owner's hears it at its next check of the computers,
  every 10 s while its fleet page shows (`kit::check_every_ms`,
  `HostServices::asking`, [reach.rs]), and from then listens to that
  computer itself until the knock is over (`Effect::Listen`), so the
  notification's Let In works there too. A phone coming back to the app
  hears one still waiting. Answered anywhere, or given up, a knock's
  notice goes at once from every app and from the system's notifications
  (`Device::knocks_gone`). On a Mac that holds for the app run from its
  bundle; one run outside it, or allowed no notifications, falls back to
  `osascript`, whose notifications stay in Notification Center.
- **Notifications:** **Make Invite Link** with **Ask Before Letting In**
  on asks a phone's system for notifications first, where it never has:
  the prompt comes before there is a link to send and a phone to put
  away. While they are off, the invite says "Notifications are off" with
  **Open Settings** (**Allow Notifications…** where never asked).
- **Interrupted:** the invite's connection to the computer opens again by
  itself when it drops (the network changed, a phone's app was
  suspended), at once as the sheet or the app comes back. Meanwhile it
  says "Reconnecting to studio…" and its buttons wait; one that fails says
  why, with **Try Again**, and keeps trying. A Let In pressed on a
  notification meanwhile is sent once it opens. A quit app, or an iPhone
  suspended, hears nothing until it is opened again; the computer's sign
  still asks. The guest waits 2 minutes, then is told the owner didn't
  answer and may not have seen it, to let them know and ask again; an
  owner's device reconnecting changes nothing they're told, since nothing
  changes for them.
- **Undo:** **End Invite**; **Remove Guest…**, asked first; `pace guest
  end`. Removing the device that made an invite ends it.

### The Router, for Someone Elsewhere

- **Today** ([host/network], `open_door`; [cli/guests], `elsewhere_words`):
  the computer reads its own firewall, then asks the router (PCP, NAT-PMP,
  UPnP) and, with a public IPv6 address, the router's firewall. The link
  names the local network, the tailnet, then the public addresses. A
  banner says what came of it: **Open Through Your Router**, **Open on IPv4
  and IPv6**, **Open on Your Public IPv6 Address**, **Open Through Your
  Forwarded Port**, or **This Link Won't Reach Someone Elsewhere** with the
  reason and what to do ([Guests](using.md#guests)). No router asked is
  said as that. The port closes 3 s after the last invite ends.
- **Breaks under:** CGNAT, a double NAT, a provider blocking the port, a
  router's IPv6 firewall, a public address that changes mid-visit.

### The Guest's Side

- **The link** is the page `https://remote.greg.tech/guest#…`, the invite
  in its fragment, which no browser sends to a server
  ([protocol](protocol.md#1010-guests)); every app reads it pasted,
  scanned or opened, as it reads `paceremote://guest/…`. Share sends "You're
  invited to watch studio with Pace Remote. Open this link on your phone,
  tablet or computer: …" (`invite_share_text`).
- **With the app:** the page's **Open in Pace Remote** (tried at once on
  Android) opens **Join as a Guest** filled in, with their last name, or
  the owner's from the device's name ("Sam" from "Sam's iPhone")
  ([client/guest]). On a device in no fleet it is the only thing on
  screen, over neither first-run setup nor the last **Your Visit Ended**,
  which Cancel comes back to. Android and iOS open the app from the link itself once
  the site's files name a build's signing key (Android claims both link
  addresses; an iOS build does with `PACE_APP_LINKS=1`, from a paid team; not
  yet run: [verification](verification.md#guests)).
  Each address in the link gets 3 s. "Waiting for studio's owner to let you
  in. If nobody answers, let them know you're waiting." lasts up to 120 s
  ([network/guest]). The bar says "Guest · Controller"; while their
  monitor isn't shown, **This Screen Isn't Available** and why.
- **Held sideways** (or above a laptop pose's crease), **Join** is in the
  sheet's bar and the step scrolls under it, so **Your Name** stays in
  sight above the keyboard, where a button at the sheet's foot would ride
  up on the keyboard and leave the field no room. Every flow sheet with a
  field does the same (Join a Fleet's code, recovery, Add a Device), on
  the iPhone and Android.
- **Without the app:** the page says in one line what this is, and shows
  where to get the app for the device it is on (Android's APK, Google
  Play coming soon; the iPhone and iPad's App Store listing; the
  desktops' downloads), then to come
  back to it and choose **Open in Pace Remote**; **Copy Invite Link** for
  another device. Android without the app comes back to the page told so.
- **In the browser** ([web.md](web.md); `apps/web`, [network/web]): where the
  link names certificates (`web=`) and the browser has WebTransport and
  WebCodecs, the page's first button is **Watch in This Browser**, then
  **Your Name** and **Join**, then the same waiting words as the apps
  (`pace_protocol::guest::words`). The owner is asked about "Sam (Chrome on
  Windows)". The picture fills the page with a bar of **Sound**, **Full
  Screen**, **Statistics** and **Disconnect**; the bar says what the seat
  allows as it changes. Where the computer is on a local network, the page
  says before Chrome asks that it will ask, and what to do if it was
  refused. A browser without what it needs says so in one line and offers
  the app.
- **Fails:** "That isn't an invite"; "That invite link is incomplete" (the
  page says it too, before any app is asked); "The computer didn't answer";
  "That computer isn't taking guests there"; "You weren't let in", with
  why ("its owner didn't answer in 2 minutes and may not have seen you
  ask…").
- **The picture:** a guest picks a preset as the owner's devices do, on
  every app: the friend with the controller is who wants Games. It lasts
  for the visit, and its bitrate stays within the computer's own.
- **Drops and rejoins:** it reconnects by itself for 90 s, then says the
  computer hasn't let it back in. **Your Visit Ended** (a notice on a
  device with its own fleet) offers **Join Again** for 15 minutes, never
  after the owner removed them.

## Devices and Form Factors

### A Phone Stood Up Like a Laptop

- **Way in:** half-fold an iPhone Duo or an Android foldable in a session
  ([apple](apple.md#the-laptop-pose), [android](android.md#the-laptop-pose)).
- **Today** ([open.rs], `laptop_split`; [deck.rs]): the screen or terminal
  above the crease, a MacBook-shaped keyboard and trackpad below; the key
  in Touch ID's place opens the session's controls (under a terminal, the
  function row). Those lead with Monitors, Mute, Picture and Guests, with
  no Keyboard or Trackpad, which the deck is ([bar.rs]); the lid is touched
  where a finger lands. No side by side. Book pose: the picture crosses the
  crease and every control moves clear of it (`clear_of_crease`).
- **Breaks under:** a real hinge (the simulator's is 40 points); an
  emulator's posture, which can be wrong.

### Tablets, Second Screens and External Displays

- **Way in:** **Use as a Second Screen** on a computer's menu, every app;
  CLI `pace open NAME --second-screen`.
- **Today:** an added screen right of the main one, said so; the
  computer's monitors stay on, its keyboard and mouse work, touch lands
  where it touches, and nothing the computer remembers changes. It has a
  picture, encoder and input of its own (`picture/hub.rs`), so it works
  while another device has the computer open: a phone used as a laptop on
  Monitor 1 and a tablet as its second monitor each show their own, and
  neither holds the other's quality down. It plays no sound (the computer
  or the other device does), so its bar has no Mute, and it offers no
  blanking or One Screen; its Monitors menu says the screen goes when this
  device disconnects (`screen_menu`), not with the last device. Either
  can leave without the other noticing more than the screen's coming or
  going in the Monitors menu. No device is ever let in to another's
  second screen, nor a second screen to the computer's own picture
  (`picture::admits`); a second screen that reconnects comes back to its
  own screen, fitted to the device as it is now. A tab whose session
  ended opens again as asked: **Use as a Second Screen** on it opens a
  second screen, a plain **Open** the computer's own monitors. Under the
  Linux system service the same holds: the touch lands on the made screen
  at any scale (the service finds it in the desktop's arrangement by
  name), and KDE's habit of bringing back the layout it last had with a
  made screen is undone, so the computer's monitors stay where the person
  put them.
- **Failure:** where nothing can go beside the monitors (a virtual X
  server's one screen; Windows without the display driver), "studio can't
  add a second screen" and why, with nothing on the computer resized or
  replaced; a Mac with no screen lit asks first, as above.
- **Room:** a tablet, or a foldable opened out, shows screens side by side
  and a side panel (`workspace_room`, [open.rs]), beside the computers'
  sidebar, which folds into a rail of their pictures and is one in a window
  under 900 wide; in a narrower window it is a phone, with the dock; a phone's external
  display shows the picture ([apple](apple.md#an-external-display),
  [android](android.md#an-external-display)).
- **Breaks under:** Windows without the display driver (**Add Screens on
  This Computer**); KDE and GNOME through the portal, whose dialog gives
  one picture at a time (their direct routes ask nothing); the system
  service, whose helper makes the screen on the signed-in desktop only.

## AI Agents

### An Agent at the Screen

- **Goal:** "do this on studio": an agent on one of my devices sees a
  computer's screen and clicks, types and presses keys there, as I would.
- **Way in:** the agent's MCP client starts `pace mcp` (`claude mcp add
  pace -- pace mcp`; Codex, Antigravity, Gemini CLI, Cursor, VS Code,
  OpenCode, Devin Desktop and Zed each a command or a settings entry); CLI `pace look`, `click`, `move`, `drag`, `scroll`,
  `type` and `key` ([AI Agents](agents.md)). The apps are where the person
  watches; phones run no agents. The server's instructions teach the
  model the loop once: list, look, act, check the screenshot the action
  returned.
- **Default:** the screen as the computer shows it now: nothing switched,
  blanked or remembered unless the agent names a monitor. A screenshot at
  the size the model reads without resizing it (1568 pixels; 2576 with
  `--large-pictures`), JPEG from the server and PNG from `pace look`. No
  sound and no clipboard; a session closes after five idle minutes.
- **Today** ([agent/mod.rs], [agent/computer.rs], [agent/mcp.rs]):
  twelve `computer_*` tools. `computer_list` lists each computer, whether
  it answers and who has it open, as lines and as data. The first
  screenshot opens a session as the viewer does; every action returns a
  screenshot once the screen settles, its line saying what was done.
  Coordinates are the screenshot's pixels, landing on the monitor under
  them. Showing another monitor and waking a computer are tools of their
  own (`computer_monitor`, `computer_wake`), so the tools that only look
  are marked read-only and an app may run them without asking; those that
  send input are marked as reaching another computer, and an app asks.
  An action on a computer that shows something else since the last
  screenshot (another monitor) sends nothing and says so, until the agent
  looks again.
- **Waiting:** a screenshot waits for the screen's answer and then for it
  to stop changing, four seconds at most, and says so when it was still
  changing. A computer has 20 s to answer (130 s while it is woken or its
  owner is asked to allow sharing); a session that dropped, 8 s. An app
  that asks hears how a long wait goes, about once a second.
- **A display asleep:** the computer lights its monitors and ends its
  screen saver before it sends the first picture, and keeps them so while
  the agent looks; a locked one shows its lock screen. A picture black all
  over still comes, with what it may be and what to try.
- **Fails:** the session's own words, as a tool error the model reads,
  with the next step: a computer not in the fleet names the fleet's
  computers; one asleep points to `computer_wake`; one that doesn't answer
  says it may be off; one that turns the device away says why; a dropped
  session says it keeps trying; an unknown key lists the key names; a
  point outside the screenshot gives its size; an argument the tool
  doesn't take names what it does. Arguments are checked before the
  computer is opened. A sign-in, lock or permission screen comes with
  "Next: ask the user"
  ([What the Agent Can Be Told](agents.md#what-the-agent-can-be-told)).
- **Interruption:** the person opens the same computer meanwhile: both see
  one screen, and a monitor either chooses is chosen for both. The
  computer restarting or sleeping: the session reconnects by itself, and
  a call meanwhile says so.
- **Undo:** none for what was typed or clicked. Removing the device ends
  its sessions everywhere.
- **The other person:** at the computer, the agent's mark shows while it
  works ([An Agent Using Your Computer](#an-agent-using-your-computer)),
  the connected sign names it and the device it runs on, and Recent
  Activity lists its sessions under the device.
- **Breaks under:** a model that resizes pictures to smaller limits than
  Claude's standard ones, whose coordinates are then off by its scale;
  `--large-pictures` with a model that reads only 1568 pixels.

### An Agent Using Your Computer

- **Goal:** "what is that agent doing on my computer, and how do I make it
  stop": the person at a computer an agent is using sees what it looks at
  and where it acts, and ends it at once.
- **Way in:** nothing to start: the mark appears on the computer's own
  screen when an agent's session connects (`Hello.agent`, sent by `pace
  mcp` and `pace look` and the other words). The setting is the desktop
  app's This Computer, Show What Agents Do, or `pace share set agent-marks
  off`; phones are never the computer opened.
- **Default:** on. An outline in the lamp's green around what the agent
  looks at (its monitor, or the part a closer look names), moving as it
  looks elsewhere; a green ring with the agent's name where it last
  pointed, sending a ring out once on each click and fading four seconds
  after it last acted; and at the outline's top, a chip: the lamp,
  "Claude Code is using this computer" (the name its MCP client gives, or
  "An AI agent"), and **Stop**. Off, the outline and ring go and the chip
  stays: who is using the computer, and the way to end it, always show.
- **Today** ([agents.rs], [overlay/mod.rs], [connected.rs]): the host
  follows the agent's `Looking` messages and its pointer and clicks, and
  hands the mark to the connected sign's process, which draws it on every
  system the host runs on. The mark is never in any device's picture:
  Windows and KDE Plasma leave its windows out of every capture, a Mac's
  capture leaves them out by their number, and on X11 the host puts back
  what lies under them in every grab. GNOME, Sway, Hyprland and the Linux
  system service can't leave a window out, and the mark shows in the
  picture there ([AI Agents](agents.md#on-the-computers-screen)). The
  chip moves to the outline's foot while the agent points at it, and a
  click of the agent's there waits for it to move, so the agent never
  presses Stop it can't see. The agent's line on the connected sign offers
  Stop too, and Disconnect Everyone includes it.
- **Waiting:** none: Stop ends the agent's session at once.
- **Fails:** the agent's next call reads "The person at studio stopped
  this agent: They chose Stop on studio's screen. Don't try again unless
  your user asks you to. studio turns away agents from this device for 2
  more minutes." For two minutes the computer turns away that device's
  agents with the same words; a person's own sessions from it are not
  touched. A desktop with no way to draw the mark (no X11, no layer shell)
  says so in the host's log; the connected sign still names the agent
  with Stop.
- **Interruption:** an agent using the `pace` command opens a session for
  each step; its mark stays put for four seconds between them, so it does
  not blink. The person's own pointer and the agent's are the same
  pointer: the ring marks where the agent last put it.
- **Undo:** after a Stop, the agent can be asked again once the two
  minutes are over. The setting turns back on in the same place.
- **The other person:** the agent's user reads the person's words in the
  agent's answer.
- **Breaks under:** on X11, what lies under the chip or the ring is as it
  was when they appeared, so the agent may read a title under the chip
  that changed since; a full screen game that takes the display (the mark
  is a window above others, and such a game may draw over it).

## Keeping a Fleet

### Rename, Groups and Recent Activity

- **Today:** **Rename…** keeps keys and groups ([flows/members]). Groups
  are in the fleet's signed list, so every device shows them and admin
  devices change them; **Open All** opens each ready computer side by
  side ([flows/groups]). **Recent Activity…** lists who opened, logged in,
  or invited, let in or removed a guest, with what the computer decided
  ([flows/activity]).

### Remove a Device, or a Lost One

- **Today** ([flows/members]): "Remove studio?" says what it costs, that
  computers online are told at once and the rest when a device next
  connects, and that a removed key never works again; after, "Until every
  computer hears, some still let studio in" when one was missed.
- **Lost or stolen:** an admin device still holds the fleet key, so
  removing it is not enough: take it off your tailnet if it's on one, then
  **Use Recovery Code**, which replaces the key
  ([Lost or Stolen Devices](using.md#lost-or-stolen-devices)).
- **What it leaves:** each device deletes its last picture of the computer
  once it has the new list.
- **Undo:** none for the key; add the device again with a new code.

### The Recovery Code

- **Goal:** a way back in that doesn't depend on the device in my hand.
- **Today** ([flows/recovery]): creating a fleet goes straight on to
  **Save Your Recovery Code**, shown once, while nothing can be lost yet.
  Copy; **Share…** on a phone (a password manager, Notes, Files, Print);
  **Save to Downloads** on a desktop (a new file only the person can
  read); its last four characters typed back before **I've Saved It**
  makes it the fleet's, since only that code can make the next. **Later**
  throws it away: the Fleet page's "Your fleet has no recovery code" then
  asks, and can't be put away while this is the only admin device
  ([flows/mod], `standing_notices`); with two, it can. CLI: `pace create`
  shows it the same way. The saved file also lists each computer and what
  to type for it, should Pace Remote ever ask. **Use Recovery Code** walks
  four steps and makes the next code, saved the same ways. On a device in
  no fleet it finds the computers itself, asking each of the person's own
  devices on Tailscale and each computer announced on the local network,
  and takes the newest list the code vouches for; only when none answers
  does it ask for one, by its name as the fleet shows it, its Tailscale
  name or its address. **Who Stays** starts with this device and each
  computer that only shares checked, and every device that can open the
  computers unchecked: using the code is what a person does after losing
  one, and a lost device left checked keeps opening them, which the step
  says (`stays_unasked`, the same in `pace recover`). Done says what
  changed in words, without fleet IDs. A taken-back device keeps its name
  as typed.
- **Interrupted:** switching to a password manager and back keeps the code
  and what was typed (the app switcher's picture covers it); a quit app
  throws it away, and the banner asks again.
- **Breaks under:** two admin devices, one lost; a computer that was off
  when the key was replaced.

### Change a Device's Role

- **Goal:** see who may do what, and change it: an admin on the tablet too,
  or a computer other people use that can't reach the rest.
- **Way in:** the badge on each Admin's and Host Only computer's card says
  who is what; **Device Access…** in a device's menu; `pace role NAME ROLE`.
  As it is added: [Add a Device](#add-a-device).
- **Today** ([flows/members], [role.rs]): one choice of Admin, Standard and
  Host Only, each with what it means and the one it has marked Current.
  Picking another says what changes (what ends, what key is given or
  deleted, and when that isn't enough) over the button that does it. Admin
  goes on to offer the fleet key. A device that shares no screen has no Host
  Only. On a host-only computer, the Fleet page says so once (it can be put
  away), the cards don't open, and each row that would open something says
  why.
- **Fails:** the only admin can't stop being one, a device can't make itself
  host only, and a device that isn't an admin can change none: each says so
  under the choice. A list signed meanwhile by an older release loses the
  key that opens computers, and Standard then says to add the computer again
  with its code.

### The Fleet Key on This Device

- **Today** ([kit.rs], `admin_lock_chip`): with **Admin Unlock** set to
  stay unlocked, an admin device shows **Unlocked · 12 min Left**, which
  explains itself and offers **Lock Now**; removing a device or making a
  recovery code always asks. A phone unlocks with Face ID, a fingerprint
  or its passcode, and locks when the app goes to the background. The
  **Admin** role offers the key for 10 minutes to that device's key alone,
  and keeps offering while the app is in the background. A computer whose
  service made its own key waits for **Approve New Key** ([flows/rekey]).

### Updates

- **Today:** desktop: Settings, About, **Update Now**, or `pace update`;
  packages through the package manager; Windows asks for an administrator
  ([Updates](updates.md)). Android installed by hand: a notice with a link
  to the release ([update.rs]). The iPhone: nothing yet. A refused update
  says which check failed ([What Is Checked](updates.md#what-is-checked)).
- **Breaks under:** a release's first update; devices on different
  builds, with no backward compatibility yet: a session whose two sides
  can't read each other ends "studio needs an update" or "This device
  needs an update", by the two versions ([ending.rs], `other_build`), but
  nothing says so before it is opened.

### Leaving, and Being Removed

- **Closing the app's window:** with screens open in tabs, closing the
  window (its button, Alt+F4 meant for the computer, Cmd+W) asks first,
  with **Keep Open** the default: "Quit Pace Remote? This disconnects
  studio and server." where closing quits (no tray, or Settings says
  Quit), "Hide Pace Remote?" where it goes to the tray. Hiding ends the
  screens' sessions on every system, since nobody sees them; terminals and
  file transfers go on, except on Wayland, where hiding closes the window
  and the question says so. Quitting asks about terminals and transfers
  too. The tray's own Quit asks nothing. In 0.1.0 closing quit with no
  question where there was no tray, and a hidden window kept every
  screen streaming except on Wayland.
- **Today:** **Leave the Fleet…** asks first ([flows/mod], `leave_ask`),
  stops sharing and sets the fleet's files and keys aside, and deletes the
  last pictures of its computers; on the only
  admin device the fleet key goes with it. A fleet of this device alone
  (one started by mistake on a second computer) says nothing else is lost,
  isn't drawn as danger, and goes back to setup with the name as typed. A
  removed device shows **Removed From Your Fleet**, with **Join a Fleet**,
  **Leave the Fleet** and **Use Recovery Code**
  ([When This Device Was Removed](using.md#when-this-device-was-removed)).

## When It Fails

Every ending is one decision in the core: [ending.rs] has its words,
[ended.rs] makes the panel of them, and every app draws that panel (the
desktop app, the desktop viewer, the phones): the heading, what happened
and what to do, and Close first with the one step that can help last, as
the main one. Where nothing on the panel helps, Close is alone and the
words say what to do elsewhere. Where the computer answered and said why
(it turned this device away, or its screen failed), a phone also offers
Open Terminal first, when SSH is on there; never where nothing answered.
`pace open` prints the same words on one line, with the command for that
step (`command_line`). An ending nobody chose also has **Copy for AI** under its
words, a quiet Copy that reads Copied for two seconds: what happened and the
facts, with no names or addresses, to paste into an assistant or a bug
report ([for_ai.rs]; [Asking for Help](troubleshooting.md#asking-for-help)).
A picture that doesn't come has it too. Each way nothing
answers names the way this device tried: over Tailscale, on the local
network, or at the address set for it ([ways.rs]).

| What happened | Heading, and what it says | Buttons |
|---|---|---|
| Nothing answers | "Couldn't reach studio": "It isn't answering over Tailscale. Check that it's on and sharing, and that both are connected to Tailscale." (on the local network: "…that this device is on the same network"; at a set address: "…that its router still forwards its port") | Close, **Try Again** |
| Nothing answers, and the fleet can wake it | As above: "…and may be asleep: Wake starts it." | Close, **Wake**: "Waking studio…", then it opens |
| Found by no way this device uses | "Couldn't reach studio": "Couldn't find studio on your tailnet or this local network…"; with no tailnet here, "…the only place this device looks while it isn't on a tailnet… set up Tailscale in Settings." | Close, **Try Again** (or **Wake**) |
| It was woken and didn't answer | "studio didn't wake", and what to check | Close, **Try Again** |
| Nobody could send the wake | "Couldn't wake studio", and why | Close |
| This device isn't in its list yet | "studio doesn't admit this device yet": once an admin device added it, sync there | Close, **Try Again** |
| This device is in no fleet | "This device isn't in a fleet yet" | Close |
| Another computer answers with the wrong key | "Couldn't confirm it's studio" (asked again once, after a sync) | Close |
| This device was removed | "This device was removed from your fleet": join again as a new device. Said too when the computer ends a session because of it (close code 6), and every other tab of that computer (Files) ends with the same words | Close, never Open Terminal |
| The computer no longer admits this device (not in its list) | "studio turned this device away", its reason, and that an admin device can add it | Close, never Open Terminal |
| That computer was removed | "studio was removed from your fleet" | Close |
| The two run builds that can't read each other | "studio needs an update" or "This device needs an update", with both versions; "…need the same build" when they say the same version | Close |
| Eight devices have it open | "studio is open on laptop, tablet and 6 more" | Close, **Disconnect Others** |
| Another of theirs disconnected this one | "laptop disconnected this device" | Close, **Open Again** |
| Someone at the computer disconnected it | "Someone at studio disconnected this device": it doesn't reconnect by itself | Close, Open Again (neither the main one) |
| The computer turned it away | "studio turned this device away", with its reason | Close |
| This device opened it again, in another window or program (close code 2) | "studio is open in another window": "This device opened it again, so the session moved there. Open Again brings it back here." An idle lamp, never a failure's, and no Copy for AI | Close, **Open Again** |
| The session failed on the computer (capture, the encoder), or its picture could not open (a GPU that did not answer within seconds: the reason says it is nearly out of memory and what frees it) | "studio stopped the session", with its reason, for a guest as for a member, never "Connecting…" left waiting | Close, **Try Again** |
| A bug | "The session with studio stopped": "A bug in Pace Remote stopped it…" | Close, **Open Again** |

**While nothing arrives** from a session that is up, after 2 s, the last
picture stays under the core's quiet banner ([ended.rs] `quiet_banner`):
**Waiting for studio…**, "Nothing has arrived from it for 4 s. Until it
answers, what you type or press is dropped, never sent late.",
**Disconnect** and **Reconnect Now**, which lets go of the connection
nothing arrives on and connects again at once (`Session::reconnect_now`):
a computer that restarted or crashed and came back is open again in a
moment instead of after the connection's 30 s timeout, and one still gone
shows Reconnecting. The picture under the banner is dimmed, in the tab and
the viewer alike. The Session Bar's lamp turns amber with "No Answer" in
place of the Meter and the delay, which would be stale; so does a tab's
lamp. From 3 s the device also tries a fresh connection to the computer
every 2 s, keeping the old one: if the computer answers it while the
session still hears nothing, the session reconnects at once ([net/mod.rs]
`PROBE_AFTER`); a computer that stalled and came back keeps its session.
At 30 s the session counts as lost and reconnects.

**While a session that worked is down**, the last picture stays under a
banner the core makes ([reconnecting.rs], [ended.rs] `reconnecting_banner`):
**Reconnecting to studio…**, since when nothing arrived (not since the
banner appeared, 30 s later) and why, then **Disconnect**, **Wake** where it
helps, and **Reconnect Now**, which says "Connecting…" while an attempt
runs. Every app draws those buttons on the banner, so leaving is beside the
words even on a small screen with its keyboard up and the Session Bar
squeezed to its header. A drop under 30 s never ends the session; a wake,
a network change, a touch or the app's return tries at once.

| What happened | The banner says |
|---|---|
| The link dropped, or the network changed | "Since 22:25:31. The connection to studio was lost: nothing arrived for 30 seconds.", the time being when it went quiet |
| The computer restarted, is updating, or stopped sharing | "studio stopped. It may be restarting or updating." |
| The computer went to sleep | As a lost link; once attempts go unanswered and the fleet can wake it, **Wake** beside Reconnect Now, and then **Waking studio…** with who was asked |
| This device slept | "This device was asleep for 95 seconds, longer than studio waits.", and it tries at once |

A computer that is stopping (an update, a restart, the service manager)
tells its devices first, then lets go of its screens and encoders before
it ends: within a second, and 8 s at most when an encoder does not close
([host/serve], [picture/hub]), so the restart is never held up for good.
The same holds for this device's side: closing the viewer's window or
quitting the app says goodbye, waits for each GPU decoder to close, and
is gone within a second or two; one that does not close is waited for
6 s at most ([viewer end]). No process is left behind, and none crashes
on its way out.

## Real Conditions the Rigs Miss

What a person's setup has and the rigs ([verification](verification.md),
[development](development.md#trying-a-change)) don't, by default: how to
get each here, or that it needs real hardware. A walk names the
conditions it ran under.

| Condition | What it breaks | On the rigs here | Needs |
|---|---|---|---|
| A real phone's main thread: 1 MB on an iPhone; a debug build keeps a SwiftUI body's nested types on the stack | The Session Bar crashed on a real iPhone as a guest session started | Nothing: a simulator's main thread is larger. Keep bodies shallow (type-erase repeated parts); build Release too | A real iPhone (`scripts/build-apple.sh device`, with an Apple developer account's signing); a real Android phone with a [release build](phone-apps.md#release-builds) |
| Several monitors, the primary not leftmost | A guest invited to "main" was shown the leftmost | `scripts/standin.sh up --monitors 3`, then `scripts/standin.sh as studio xrandr --delmonitor DP-2` and `scripts/standin.sh as studio xrandr --setmonitor '*DP-2' 1920/508x1080/286+1920+0 none` (the asterisk makes it primary; setting a monitor that is there already is refused). Wayland: a private KWin with `kscreen-doctor`, or the lab machines (`scripts/linux-lab.sh`) | A three-monitor KDE desktop; a three-monitor Windows PC |
| Mixed display scales | The [scaling rules](architecture.md#scaling-and-display-density); a window moved between monitors | X11 and Xvnc have one scale; the lab machines and a private KWin set one per output; the Windows VM per monitor | A Mac's built-in panel beside an external monitor; Windows at 150% beside 100% |
| CGNAT, a phone on 5G, IPv6 only | Guests from elsewhere; a phone reaching a fleet | `scripts/router-lab.sh up cgnat` (only IPv6 reaches), `double`, `v6open`, `ipv4-only` ([A Guest From Elsewhere](development.md#a-guest-from-elsewhere)) | A phone on a carrier network; Tailscale's own relays |
| A router with or without UPnP | What an invite says, and whether it reaches | `router-lab.sh up upnp`, `pmp`, `refuse`, `off`; a stand-in asks only the router `PACE_TEST_GATEWAY` names | A real home router ([Guests](verification.md#guests)) |
| A computer that sleeps | Wake; opening it; reconnecting after this device sleeps | `PACE_WAKE_TEST` on a test-seams build ([Waking Stand-In Machines](development.md#waking-stand-in-machines)); nothing really sleeps | A computer with Wake-on-LAN on a cable |
| Wayland's portal | The consent dialog nobody is there to answer; which monitors exist | A private headless KWin with the real KDE portal; the GNOME and KDE lab machines | A real session, locked or unattended |
| A locked Mac and its login window | The system service's picture and input | A MacBook over SSH, with root walks a person at it runs ([As Root](verification.md#as-root)) | An administrator's password at the Mac |
| A slow decoder: software decoding on a busy computer, an old or throttled phone | A device that can't keep up ([A Device That Can't Keep Up](#a-device-that-cant-keep-up)) | The desktop viewer in a CPU-limited systemd scope (`systemd-run --user --scope -p CPUQuota=10%`) with `--decoder software`; an Android emulator with two cores in a CPU-limited scope, decoding in software | A real old phone, a laptop on battery saver |
| A slow or lossy link | The picture's rate, a second video, transfers, reconnects | `scripts/standin.sh link HOST rate=2000 delay=20` (or `up --link`); `scripts/measure.sh`; a phone emulator behind the same relay | A real cellular link and a Wi-Fi change mid-session |
| Large text and the smallest phone | Rows cut off; the Session Bar at accessibility sizes, drawn a third way | Desktop Settings, Text Size; the simulator's and emulator's text size and their smallest devices | A real small phone at the largest text |
| A phone put away mid-moment | A join code that can't answer while its app is suspended, or whose socket the system took back; a knock unheard; a session suspended | Home and lock on the simulator and the emulator | A real phone's suspension, Low Power Mode, a call coming in |
| Installed as a person installs it | Permissions lost at an update (Mac); firewall prompts (Windows); the URL scheme for invites | `scripts/package.sh FORMAT`, `check FILE --in IMAGE`; the Windows VM; the lab machines | The published release |
| A real finger on a 120 Hz phone | Trackpad mode's feel: the acceleration, a stroke's start, a zoomed view following, touches near the edges | Strokes replayed through the recognizer at a phone's touch rate; the simulator's and emulator's touches are synthetic and the emulator's arrive late under load | A ProMotion iPhone and an Android phone |
| Real controllers, speakers and microphones | Rumble, delay, a microphone chosen in a call app | Virtual controllers (uinput, ViGEm in the VM); a private PipeWire with null sinks | Real controllers and a real call |

<!-- The files each entry cites. -->

[cli/guests]: ../crates/pace-cli/src/guests.rs
[client/guest]: ../crates/pace-client/src/guest.rs
[agent/computer.rs]: ../crates/pace-viewer/src/agent/computer.rs
[agents.rs]: ../crates/pace-host/src/agents.rs
[connected.rs]: ../crates/pace-host/src/connected.rs
[overlay/mod.rs]: ../crates/pace-host/src/overlay/mod.rs
[agent/mcp.rs]: ../crates/pace-viewer/src/agent/mcp.rs
[agent/mod.rs]: ../crates/pace-viewer/src/agent/mod.rs
[bar.rs]: ../crates/pace-client/src/bar.rs
[deck.rs]: ../crates/pace-client/src/deck.rs
[desk.rs]: ../crates/pace-host/src/display/desk.rs
[display/mod.rs]: ../crates/pace-host/src/display/mod.rs
[ended.rs]: ../crates/pace-client/src/ended.rs
[for_ai.rs]: ../crates/pace-cli/src/for_ai.rs
[ending.rs]: ../crates/pace-client/src/net/ending.rs
[flows/activity]: ../crates/pace-client/src/flows/activity.rs
[flows/add]: ../crates/pace-client/src/flows/add.rs
[flows/words]: ../crates/pace-client/src/flows/words.rs
[flows/groups]: ../crates/pace-client/src/flows/groups.rs
[flows/guests]: ../crates/pace-client/src/flows/guests.rs
[flows/members]: ../crates/pace-client/src/flows/members.rs
[role.rs]: ../crates/pace-client/src/role.rs
[flows/mod]: ../crates/pace-client/src/flows/mod.rs
[flows/permissions]: ../crates/pace-client/src/flows/permissions.rs
[flows/recovery]: ../crates/pace-client/src/flows/recovery.rs
[flows/rekey]: ../crates/pace-client/src/flows/rekey.rs
[flows/setup]: ../crates/pace-client/src/flows/setup.rs
[flows/share]: ../crates/pace-client/src/flows/share.rs
[flows/tailnet]: ../crates/pace-client/src/flows/tailnet.rs
[flows/wake]: ../crates/pace-client/src/flows/wake.rs
[gamepad.rs]: ../crates/pace-client/src/gamepad.rs
[held_back.rs]: ../crates/pace-client/src/held_back.rs
[here.rs]: ../crates/pace-client/src/here.rs
[host/guests]: ../crates/pace-host/src/guests.rs
[host/network]: ../crates/pace-host/src/host/network.rs
[host/serve]: ../crates/pace-host/src/host/serve.rs
[host/settings]: ../crates/pace-host/src/settings.rs
[service.rs]: ../crates/pace-host/src/service.rs
[keeping_up.rs]: ../crates/pace-client/src/keeping_up.rs
[kit.rs]: ../crates/pace-client/src/kit.rs
[last_seen.rs]: ../crates/pace-client/src/last_seen.rs
[microphone.rs]: ../crates/pace-client/src/microphone.rs
[monitor.rs]: ../crates/pace-protocol/src/monitor.rs
[monitors.rs]: ../crates/pace-client/src/monitors.rs
[network/guest]: ../crates/pace-network/src/guest.rs
[network/web]: ../crates/pace-network/src/web.rs
[open.rs]: ../crates/pace-client/src/open.rs
[net/mod.rs]: ../crates/pace-client/src/net/mod.rs
[pacing.rs]: ../crates/pace-client/src/pacing.rs
[pace-cli wake.rs]: ../crates/pace-cli/src/wake.rs
[pace-ssh words.rs]: ../crates/pace-ssh/src/words.rs
[pace-ssh transfers.rs]: ../crates/pace-ssh/src/transfers.rs
[permissions.rs]: ../crates/pace-client/src/permissions.rs
[preset.rs]: ../crates/pace-client/src/preset.rs
[picture/hub]: ../crates/pace-host/src/picture/hub.rs
[picture_state.rs]: ../crates/pace-client/src/picture_state.rs
[quick.rs]: ../crates/pace-client/src/quick.rs
[reach.rs]: ../crates/pace-client/src/reach.rs
[reconnecting.rs]: ../crates/pace-client/src/reconnecting.rs
[remote_files.rs]: ../crates/pace-client/src/remote_files.rs
[running.rs]: ../crates/pace-client/src/running.rs
[said.rs]: ../crates/pace-client/src/said.rs
[labels.rs]: ../crates/pace-client/src/labels.rs
[home.rs]: ../crates/pace-client/src/home.rs
[coast.rs]: ../crates/pace-client/src/coast.rs
[clock.rs]: ../crates/pace-app/src/clock.rs
[status.rs]: ../crates/pace-client/src/status.rs
[pictures.rs]: ../crates/pace-client/src/pictures.rs
[sidebar.rs]: ../crates/pace-app/src/sidebar.rs
[workspace.rs]: ../crates/pace-app/src/workspace.rs
[statistics.rs]: ../crates/pace-client/src/statistics.rs
[session.rs]: ../crates/pace-client/src/session.rs
[SessionScreen.swift]: ../apps/apple/PaceRemote/SessionScreen.swift
[HomeView.swift]: ../apps/apple/PaceRemote/HomeView.swift
[Places.swift]: ../apps/apple/PaceRemote/Places.swift
[LastPictures.swift]: ../apps/apple/PaceRemote/LastPictures.swift
[share.rs]: ../crates/pace-client/src/share.rs
[shell.rs]: ../crates/pace-client/src/shell.rs
[sound.rs]: ../crates/pace-client/src/sound.rs
[touch.rs]: ../crates/pace-client/src/touch.rs
[trackpad.rs]: ../crates/pace-client/src/trackpad.rs
[pointer_choice.rs]: ../crates/pace-client/src/pointer_choice.rs
[touch_pad.rs]: ../crates/pace-client/src/touch_pad.rs
[typing.rs]: ../crates/pace-client/src/typing.rs
[viewer end]: ../crates/pace-viewer/src/lib.rs
[waking.rs]: ../crates/pace-client/src/waking.rs
[ways.rs]: ../crates/pace-client/src/ways.rs
