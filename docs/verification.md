# Verification

What is built and has not been run, grouped by what running it needs: the
list the end-to-end walks work from. What *was* run is in the platform
guides ([Linux](platform-status.md#linux),
[Windows](platform-status.md#windows),
[macOS](platform-status.md#macos),
[iPhone and iPad](platform-status.md#iphone-and-ipad),
[Android](platform-status.md#android)) and
[performance.md](performance.md). What still needs building is in the
[backlog](backlog.md).

**Using it.** Pick a line you can run, run it, and take the line out in
the same change; a finding becomes a line in the [backlog](backlog.md).
When you skip verifying something in your own change, add one short line
here, under what it needs. What you did run belongs in the commit and the
platform's guide, not here.

| You have | Section |
|---|---|
| An iPhone, an iPad or a folding iPhone | [A Real iPhone or iPad](#a-real-iphone-or-ipad) |
| A Linux desktop: KDE Plasma on Wayland, an NVIDIA RTX 3070, three monitors | [On Real Hardware](#on-real-hardware) |
| A Windows PC with a GPU (the project's has an RTX 3080 and three monitors) | [A Windows PC With a GPU](#a-windows-pc-with-a-gpu) |
| A Mac: a person at it, its administrator's password, a signed build | [The Mac](#the-mac) |
| An Android phone, tablet or foldable | [A Real Android Phone or Tablet](#a-real-android-phone-or-tablet) |
| Two machines on real networks, Tailscale's own service, a home router, a cellular link | [A Real Network](#a-real-network) |
| A computer that really sleeps | [A Sleeping Computer](#a-sleeping-computer) |
| A published release | [A Published Release](#a-published-release) |
| A Linux PC with a monitor; AMD or Intel graphics; a TPM; controllers; ARM; an Intel Mac | [Other Hardware](#other-hardware) |
| A second machine, a camera or a slow link, for measuring | [Stream and Protocol](#stream-and-protocol) |
| An AI agent's app with a model signed in | [Computer Use for AI Agents](#computer-use-for-ai-agents) |
| A checkout and the project's rigs, nothing else | [On the Project's Own Rigs](#on-the-projects-own-rigs) |

## A Real iPhone or iPad

<a id="iphone-and-ipad"></a>The simulator has run the app. A debug build
has run on a device once, as a guest over a cellular network. A device
build needs an Apple developer account
([phone-apps.md](phone-apps.md#on-your-own-iphone-or-ipad)).

**The main paths, once each**

- The mark, the socket's service type and the session threads' class on a
  device: linted for iOS, not built into the app.
- The built-in Tailscale, signed in earlier, on cellular: Settings,
  Tailscale, **Sign In With Tailscale** either connects or, within 30
  seconds, says it is signed in but couldn't reach the control server,
  with the node's own words. Run in the simulator only, with the control
  server stopped and with one that takes connections and never answers;
  a phone's own network (socket reclaiming in the background, cellular
  interfaces) never.
- The touch trace (`-PaceTouchTrace YES`) on a ProMotion iPhone: launched with
  devicectl, the file copied back and read by `scripts/touch-trace.py`
  (run in the simulator only).

- First run, Join a Fleet by camera, a session in HEVC, the terminal,
  Files, Recent Activity, Fleet and Settings as tabs.
- A session opened with the phone held upright: the computer's log says
  the full size once (`streaming 1920x1080`, or 1904x1072 on a shape that
  fits so), with no second size a moment later. The core's side ran on
  Linux (`probe ... display=1260x2736 upright`), not a phone's; the same on
  an Android phone.
- Picture set to Balanced on a ProMotion iPhone: it asks
  for 120 and the computer sends 1920x1080, Statistics showing about 120
  fps, the Settings row saying "Up to 120 frames a second at 1080p, for
  motion."
- The screen held at the session's rate while a picture shows: 120 Hz on
  a ProMotion iPhone (Instruments' Display or the Core Animation FPS HUD), and
  the log's five-second line of decoder-to-screen time against a build
  without the display link, fitted and zoomed.
- Games at 120 on a ProMotion iPhone over Wi-Fi, three minutes, then the
  same launched with `-PaceSmoothPresent NO`: which feels better, and the
  log's `decode:` lines from each (decode to shown p50 and p95, between
  pictures p99). VideoToolbox is no longer told `_1xRealTimePlayback`, and
  a paced picture's time names the refresh after the one it is handed over
  by: both reasoned from Apple's documents, neither measured on a device.
- A game in Games at 120 on a phone over Wi-Fi, now at 28 Mb/s where 0.1.7
  sent up to 80: whether the picture is still good enough on its screen, and
  whether the delay is felt to be lower. Measured only through `pace-relay`.
- Games on a real path that loses over 1%: whether the host ever finds that
  sending less helps, which `PACE_RATE_TRACE=FILE` shows as `target=` at 70% of
  the ceiling for more than three seconds. Seen only through `pace-relay`.
- Low Power Mode turned on in a session at 120: "the screen runs at 60 Hz
  whatever it is asked" in Console within about four seconds, the computer
  sending 60, and 120 again once it is off.
- The app left for ten seconds and for two minutes in a session, and locked:
  how long until a moving picture is back, and whether the computer's log
  says "its picture is shown again" (the connection lived) or a new
  session (iOS had taken the socket; tried after a second).
- The screen following the rate mid-session on a ProMotion iPhone and iPad:
  Work to Games raising it to 120 Hz at once ("the screen is asked
  for 120 Hz" in the log), back to Work lowering it to 60 ten seconds
  later, and a host held at 60 (`pace share set fps 60`) doing the same.
- Trackpad steering at the screen's full rate on a ProMotion iPhone, against
  a host held at 60 (`pace share set fps 60`), a still desktop and moving
  content: `-PaceSteerTest YES -PaceTouchTrace YES`, the trace's display
  frames about 120 a second while steering with the pointer redrawn at
  each, back to 60 half a second after; `-PaceNoSteerBoost YES` for the
  60 to compare, and the same steered by hand (run in the simulator only,
  whose screen is 60 Hz: with `-PacePanelFps 30` it went from 30 redraws a
  second to 60).
- One surface per picture on a device: a fitted picture's decoder line
  saying all its pictures went "only through the sharp filter", Instruments'
  GPU and Core Animation tracks against the build that also fed the display
  layer, and no flash of an older picture when the picture comes to one to
  one (a made screen arriving at the device's own size).
- Asynchronous decoding at 120 fps on a device: the decoder line's
  "decode to shown" and "waited for the decoder" against the synchronous
  build, HEVC and AV1.
- A change of the stream announced ahead (`upcoming`): HEVC 4:2:0 to
  4:4:4 on an iPad that decodes 4:4:4, and the picture made smaller for
  the network, with no pause, and the old session let go (built for the
  simulator, never run).
- A guest's session start with the Session Bar unfolded, turned and its
  menus opened, in a debug build; the iPad's side by side, a terminal and
  files the same way.
- A stall with the keyboard up: the quiet banner after 2 s, "Not sent: …"
  on typing, Disconnect on the banner, and no spin of the main thread.
- Wake on the ended panel and the reconnecting banner, "Waking studio…".
- Invite a Guest: the notification prompt at Make Invite Link,
  "Notifications are off" and its banner going once they are allowed; a
  knock as a notification inside the half minute after leaving the app,
  Let In and Turn Away, and the knock heard again on coming back.
- A knock's notice inside a session going when another device answers it.
- A guest that sees nothing: the Session Bar's chip, notice and fix.
- Use Recovery Code finding the computers by itself; Share… of a recovery
  code reaching a password manager's share extension and Print.
- A join code typed while the app is away: Face ID asked in the
  background, and a socket the system took back while suspended.
- Playing on a phone: **Use Games** offered at a real controller's first
  button, once; Statistics' **Keep in View** through a match, held each way
  and on a folding phone.
- A decoder that can't keep up: a throttled iPhone behind the picture, the
  host lowering what it sends, the skip to the present, the mark beside
  the Meter.
- A panic in the core: its line in Console (`PaceRemote`, `pace-client:`).
- An invite link tapped in Messages or Mail; a guest's name offered from
  the device's own ("Sam's iPhone" offers Sam).

**Keys and the fleet**

- The root key in the Keychain: Face ID once per change and again after a
  lock mid-change; the prompt naming the change with Touch ID and the
  passcode; passcode off (the key is gone and the app says so); no
  passcode refuses to manage; taking a fleet over asking once.
- The device's key in the Secure Enclave: made at first launch, a session
  reopened after a restart and one unlock.
- An admin phone wiped, restored from a backup, moved to a new phone, or
  the app deleted and installed again.
- Admin devices between real phones: added by a desktop's code and by
  another phone's, changing a role in Device Access.

**The picture, touch and typing**

- HEVC 4:4:4 on an M-series iPad, 4:2:0 elsewhere; the log's "decode:
  H.264 recovery frames:" line; no copy per frame at 120 Hz (Instruments);
  Games at 120 frames a second; frames waiting while the decoder
  is remade or the app comes back.
- The sharp scaler: decoder-to-screen time against `-PaceScaler linear`, a
  pinch over small text, a real external display.
- Touch: haptics, the press under a finger (Reduce Motion too),
  tap-and-drag, drag lock, edge glide, the pill dragged, the key row's
  repeat, the system's multi-finger gestures left alone.
- Trackpad mode by a real finger at 120 Hz on a desk of monitors: as far
  across as down, smooth acceleration with no jitter, Tap-and-Drag picking
  up every time, and whether its quarter-second release on a plain tap is
  felt. The Mac-like curve (0.8 times at rest, nearing six times on a
  flick): precise enough to land on a pixel, quick enough to cross three
  monitors; a slow nudge starting at once; a tap that slid still clicking;
  a hold on a landing finger still picking up; zoomed in, the view
  following from a fifth of the way in with no jump; a finger starting at
  the top edge.
- Trackpad mode's drawn pointer on a real 120 Hz iPhone (the simulator
  runs at 60 Hz with synthetic strokes): the per-frame resampling
  (`trackpad.rs`), the sample-by-sample feed of coalesced touches, the
  first step, steady diagonal swipes, reversals and the distance still
  traveled after lift. Compare the phone and Linux display side by side
  at fit and zoom. Re-record with `-PaceTouchTrace YES` and compare
  `scripts/touch-trace.py`'s "On the picture" and "Stroke starts" with
  a simulator's trace. On the real desk of three monitors (system
  service, KDE): the pointer locked to one monitor shown with no
  lock-outs, and All Monitors steered across and into the gaps.
- The typing preview as a text field: dragging the caret and the space
  bar's trackpad by a real thumb, dictation, autocorrect, swipe typing and
  other input methods, the loupe, the edit menu's Paste going to the
  computer, and the computer's field following each, in a real editor and
  in a browser's field that wraps; an iPad's floating and split keyboards,
  where the preview rests on the keyboard's layout guide.
- Hidden typing as a password arrives as pressed, with no capital, "." or
  correction: a password field on the computer that hides typing by itself
  (a focus hint), and a third-party keyboard, which secure entry swaps for
  Apple's.
- A hardware keyboard: layout, modifiers, Cmd+C and Cmd+V, keys let go
  after Cmd+Tab, Next Monitor pressed quickly.
- A mouse or trackpad on an iPad: five buttons, the wheel, coasting, the
  host's pointer shape, Lock the Mouse in a game and refused in Split View.
- The camera: a join code and an invite scanned, the reticle, flashlight
  and haptic, and the camera-off sheet's Type the Code Instead.
- Sound: speaker, headphones, the silent switch, other apps' audio, a
  call, Siri, AirPods connecting, its delay, Use My Microphone. Music
  from a Linux computer's system service over home Wi-Fi with no
  crackle, and stereo on AirPods; the log's `sound:` line (underruns,
  buffer target) and the I/O buffer and rate it was given (48 kHz asked).
- Controllers: a real one, rumble, several, hot-plugging, Guide and Share,
  a DualSense's motion, touchpad and light; the touch controller in a
  game; Edit Layout by a real pinch.

**Layouts and the system**

- A real iPhone Duo: the hinge's region at its real size, the laptop pose
  read as the hinge moves, the deck under real fingers, the lid touched
  where a finger lands, the Session Bar's order there, a hardware keyboard
  putting the keys away, iOS's own sheets stood up like a laptop.
- Held sideways on a real iPhone (an Air, and the smallest, such as a
  17e): the Session Bar's Monitors and Picture opening in its panel and
  scrolling under the row by finger, the row coming to rest on whole
  buttons after a flick; a flow sheet's Join in the bar, its field kept in
  sight above the keyboard, and VoiceOver reaching it.
- An iPad: a display plugged in and out mid-session, Stage Manager, files
  dropped from Files or Photos, the drag-out chip in Split View, more tabs
  than fit, a real iPad turned while its added screen can't be remade.
- The terminal and files: a network change reattaching every tab, minutes
  suspended, `htop` and `vim` with the mouse, a long download in the
  background and while locked, a Download opened in Files.
- Networks: a carrier's network with Wi-Fi off, the Local Network question
  (once, explained), the built-in Tailscale in the background and after a
  suspension, the turned-down mark on the device's own radio.
- Accessibility: VoiceOver on the session, the Session Bar, the key row
  and the join code; Switch Control with the resting pill.
- The privacy cover over a recovery code in the app switcher; the screen
  kept on during a session and locking normally after.
- The Quick Open widget and Shortcuts on a signed build.
- iOS 17 to 26: the hand-worked screen corners and the older bars.
- An upload to App Store Connect: the privacy manifests accepted, the
  export compliance questions asked.
- Opening the app from an invite link itself (universal links): a build with
  `PACE_APP_LINKS=1` from a paid team, and that team's App ID in the site's
  `apple-app-site-association` (today it names a development team's). Both
  addresses: `remote.greg.tech/guest` and the old `greg.tech/remote/guest`.
- **A transfer as a system task.** Download something that takes a minute
  and leave the app: iOS shows its progress and lets it finish (the
  simulator has no background tasks to ask for).

## On Real Hardware

<a id="linux-host-on-wayland"></a>A Linux desktop's live KDE Plasma
session on Wayland: an NVIDIA RTX 3070, a 4K monitor at 150% and two
portrait monitors at 100%. Each line needs a person at it. What has
run there is in [Platform Status](platform-status.md#linux).

- Computer's Pointer through the system service on the desk's NVIDIA
  GPU: the iPhone in trackpad mode draws no pointer of its own, and the
  picture carries the real one (each shape, its size, a monitor turned
  upright, All Monitors), moving with no stale copy left behind. Only the
  stand-in screen on this GPU (`ConsoleCapture::test`, its moving pointer
  plane) was drawn with it, on the GPU and on the processor; the keeper's
  real pointer plane needs root and the desk. Drawing it costs nothing
  measurable on the GPU there and about 1 ms a read on the processor at
  1080p.
- Computer's Pointer on a real X11 desktop with a compositor and a
  scaled All Monitors picture: the pointer blended into each grab from
  XFIXES, its place asked every 4 ms while the picture carries it. Run
  only on Xvnc, one monitor (drawn where it was put, gone from where it
  was, gone when off).
- Computer's Pointer on a real KDE or GNOME desktop on Wayland, and
  through the system service's owner helper on one: the pointer blended
  from the stream's cursor metadata, at a display scale other than 100%
  and on a monitor turned upright. Only KWin's direct route in a private
  headless KWin was run, through the helper's capture job (the pointer
  shown where it was put, gone when off, no copy left behind as it
  moved); the portal and Mutter routes share the code and were not run.
- The pointer's shape through the system service, from the iPhone's
  trackpad: move over a link, text and a window's edge, pause on each,
  then move on; the drawn hand, I-beam and arrows sit on the real
  pointer's tip and keep their offset while moving (a shape seen first
  while moving waits for a pause, or a second). Only the learning rule's
  unit tests and a replay of a recorded phone trace with a simulated
  trailing pointer plane were run; the service's live path needs root
  and the desk.
- Trackpad mode from a phone on that desk, judged by hand: the pointer
  stays in sight along the edge between two monitors, and two fingers
  scroll smoothly and as far as they move in Qt, GTK 4, Firefox and
  Chromium programs. A private KWin with the same three monitors was run,
  with a Qt program and fingers played through the phone's own gestures;
  GTK 4 may still scroll less there than for a real wheel, as KWin does not
  say that a scroll is a wheel's.
- The viewer's Session Bar in full screen on the 4K at 150%, and on a
  portrait monitor: open More from the top edge, walk down across its
  dividers into Picture, scroll to Actual Size and check the bar stays
  until the menu closes.
- A tab opening the MacBook in Games, at 120 Hz here: the picture fills
  the tab, and clicks land where aimed (run only on a stand-in host the
  MacBook's size, on Xvnc at 120 Hz).
- The app's window dragged from the 4K at 150% to a portrait monitor at
  100%: each open computer hears the new display, scale and refresh rate
  (the host logs the new size), and a preset that asks for all the
  display shows asks again (run on no display here: Xvnc has one).
- The app minimized from the task bar or closed into the tray, and the
  viewer's window minimized and restored by KWin: the host logs `its
  picture is hidden` within 2 s and `shown again` at once, and the picture
  is back (the tab behind another page ran on Xvnc; minimizing and the
  tray need a window manager and a tray the stand-ins lack).
- No stale picture in ordinary use: the host with `PACE_DAMAGE_AUDIT=1`
  should log no `kept a stale picture`; note the `composed ... ms each`
  lines with the 4K busy.
- The portal's dialog: Deny, saved consent revoked in System Settings, and
  SIGTERM while the dialog waits.
- The host started at sign-in by its service, the Xwayland display found
  at run time.
- A locked screen: type the password from a viewer; decide whether the
  host should listen to `org.freedesktop.ScreenSaver`.
- The system service there: a viewer at the lock screen, clicks landing on
  the portrait monitors, the 4K with HDR on.
- `pace type` through the system service into a Firefox form there:
  run only in the KDE lab VM (exact under
  load, where the unpaced build garbled them).
- The monitors as the desk has them, through the system service: the map
  shows the portraits tall at their heights with the 4K between them as
  Monitor 1, checked when a new device opens; a tap on each of the three
  lands under the finger; the same a minute after a `dnf reinstall` of the
  package with the desktop signed in, and after unplugging and replugging
  a portrait monitor.
- All Monitors through the system service: an iPhone's All Monitors
  row ("6000 × 2654 at 46%"), a tap on each monitor landing under the
  finger, the picture following a video on one monitor while the others
  stay still, and the service's CPU with the 4K busy.
- The system service drawing the console on the GPU on the real outputs:
  `sudo pace doctor console` says "Drawn on the GPU … NVENC reads it there"
  for DP-3 and both portraits; a game on the 4K to an iPhone
  shows about 120 fps at 1080p in Statistics (Balanced or Games), and 60
  at 4K to a desktop viewer on Work; All Monitors with the game running;
  the sign-in and lock screens still shown; a framebuffer that does not
  flip (a text console, Ctrl+Alt+F3) still updating.
- One Screen While Connected from the Monitors menu, from a phone's rows,
  and from a device whose shape the 4K has a mode for.
- **The system service with the RTX 3070 nearly out of memory** (a game
  holding most of it, as when a guest sat at "Connecting…" for a minute):
  a guest and a device of the owner's opening the desk get a picture or,
  where nothing can read the NVIDIA framebuffers, "desk stopped the
  session" with the memory in words, within about 5 s; the NVENC line in
  the journal names `CUDA_ERROR_ALREADY_ACQUIRED` and the memory in use;
  `sudo pace doctor console` returns with the card full. Only the lab
  VM's stand-in (`PACE_TEST_GPU`) ran; whether NVIDIA's driver stalls in
  a call or fails it, and which call, was read from the journal, never
  reproduced on the real card. A call that stalls after the GPU opened
  (a frame's drawing or read-back) was built, never run: `PACE_TEST_GPU`
  only stalls the opening.
- A guest of one monitor with the primary not leftmost, as KDE calls it
  (priority 1): "main" and its badge in Screens They See.
- Screens They See right after the system service restarts, on NVIDIA with
  nobody having opened the desk: DP-1, DP-3 and DP-2, DP-3 the main; then
  again after a Second Screen and after One Screen. Run on the KDE lab
  machine's three virtual heads only.
- A second screen beside another device's session, with someone typing at
  the desk.
- **Use as a Second Screen** from the iPhone through the system service, at
  200%: touch and trackpad landing on the made screen, the three monitors
  where they were during and after (the desk's KWin remembers an older
  layout with the made screen in it), and the picture sized to the phone
  from its first frame. Run in the KDE lab VM with the desk's layout and
  the Android emulator, not on the desk or an iPhone.
- The made screen's picture through the system service on the desk's
  NVIDIA card, and its pointer: shown on the phone only while the desk's
  pointer is on the made screen, at its place there and the made screen's
  size, never on DP-1, DP-2 or DP-3. The helper's capture job ran on the
  RTX 3070 against a private KWin (picture and pointer news right); the
  service's side of it (taking the helper's pointer instead of the pointer
  plane's) was built and not run, since it needs the service as root.
  `pace doctor screen --size 1260x2736 --scale 200 --shot made.png` on the
  desk checks the picture in seconds.
- The same through the system service on GNOME, Sway and Hyprland, whose
  made screens the service also finds by name (only KDE was run), and
  with All Monitors holding the made screen.
- A resolution change, a rotation and a monitor plugged in mid-session;
  the pointer's image from cursor metadata.
- Latency on Wayland with a camera (`pace-beacon` reads X11 only).
- Sound through the system service and the owner's helper with the
  desk's own PipeWire: `pw-top` showing no ERR on `pace-remote-sound`,
  and the host's frames sent matching the session's length, while music
  and a game play with the machine busy.

## A Windows PC With a GPU

<a id="windows"></a>An NVIDIA RTX 3080 PC with three monitors has run the
host's encoders, capture and the viewer
([Platform Status](platform-status.md#windows)); the app's pages ran in a
virtual machine. With an AMD or Intel GPU, run what
[windows.md](windows.md#drawing-from-the-gpu) and
[windows.md](windows.md#encoding-on-the-gpu) give and paste the output
into an issue, whatever it says.

- Computer's Pointer on Windows: the pointer drawn into each grab on the
  processor, through Desktop Duplication, GDI and every monitor as one
  picture, from the service's helper too, and its shape as the cursor
  handle changes. A picture an NVIDIA encoder already reads on the GPU
  cannot carry it: its viewers draw their own, and an encoder opened
  after the ask is handed pixels. Only linted from Linux (`cargo xwin
  clippy`); not run.

**On the NVIDIA PC**

- The viewer's Session Bar in full screen: More's menu walked into across
  its dividers keeps the bar until it closes. Scroll to Actual Size in a
  short window with the Picture presets open.
- A preset changed mid-session (`preset`), a viewer window resized
  (`view`) and a tab hidden behind another (`stream_hidden`) against the
  Windows host: no reconnect, the picture refitted at a keyframe, and no
  frames while hidden. A switch between two of its monitors of one size
  still opens a new duplication and encoder (`retarget` is X11's only),
  as before.
- A screen in the app's tab drawn through wgpu on Direct3D 12: its planes
  and `picture.wgsl` (including the luma-only 4:2:0 sharp scaler and
  double-buffered plane textures), D3D11VA's packed 4:4:4, the present that
  does not wait for the refresh and the pacing of other drawings, and its
  delay against the viewer's window. Linted and Naga-checked; not yet run on
  Windows hardware.
- Windows frame-path optimizations: `timeBeginPeriod(1)` 1 ms timer
  resolution in the host, viewer and app; double-buffered D3D11 viewer
  textures and cached scaler SRV; D3D11 encode `Shrink`/`Nv12` targeted
  state unbinding; `AllCapture` short GDI sleep beside DXGI outputs; and
  standalone viewer `screen_fps` on a >60 Hz monitor (cross-linted with
  `cargo xwin`, not yet run on Windows hardware).

- The app on a real PC: the tray menu, When Closing the Window, the UAC
  prompt behind Keep Sharing at the Sign-In and Lock Screen, Admin Unlock,
  a guest's knock as a toast (taken back when answered elsewhere),
  Ctrl+Tab, Tab order in dialogs.
- The notification for a device that opens the screen, with Disconnect.
- A change of the stream through the service: the capture helper opening
  the new encoder beside the one in use (`OpenEncoder` with `beside`),
  HEVC 4:2:0 to 4:4:4 and a size for the network with no pause, and the
  same outside the service on NVENC, AMF and Quick Sync reading Desktop
  Duplication's texture in place (linted only).
- Share This Computer's Screen starting off on a laptop.
- Desktop Duplication that fails mid-session with the GPU out of memory or
  its driver reset (`E_OUTOFMEMORY`, `DXGI_ERROR_DEVICE_REMOVED`), moving
  to GDI and opening the encoder again, and the NVENC or AMF line in the
  log with the memory in use from NVML: built and linted, never run.
- Sound with its 250 ms WASAPI buffer, through the service's helper and
  with the PC busy: the host's log has no "sound was lost" line.
- The host or the service stopped mid-session (Stop Sharing, an update):
  devices told, the process gone within a second, or 8 s with a log line.
- The viewer's window closed and the app quit while D3D11VA decodes: gone
  within a few seconds; the viewer's exit after a failed connect.
- Session endings in the app and the viewer: "Couldn't reach studio" with
  Wake, the quiet banner, the reconnecting banner.
- A bug said: **Pace Remote Ran Into a Bug** at once and at the next
  start; The Window for … Stopped when the viewer crashes.
- A second screen with the display driver beside a device on Monitor 1:
  each its own picture and input, One Screen leaving the added monitor on;
  without the driver, told so with nothing resized.
- Three monitors: a guest of one monitor, monitors listed with nobody
  watching, two monitors of one model named "(Left)" and "(Right)".
- The service's list for a guest's screen, asked of a capture helper
  started for the question, right after the service starts and with
  nobody signed in (the log says why at info). Linted only.
- The service through a real sign-in screen and UAC prompt; Desktop
  Duplication of the sign-in desktop.
- What NVIDIA left: a resolution change mid-session, the decoder moved to
  SDL's device at a keyframe, live AV1 decoding, the first 4:4:4 pictures
  and the video processor's colors against `--present copy`, the low rung
  (`pace doctor` says whether a second encoder opens; then two devices,
  one on a slow link).
- What streaming costs a game: PresentMon alone and with a viewer at
  1080p60 and 1440p60, `nvidia-smi dmon` beside each, the same with
  Sunshine; `pace-host bench --encoder nvenc` on a still desktop.
- The display driver on a real GPU beside a real monitor, with Smart App
  Control on, across a Windows feature update, and on Windows 10 from
  2004; an added screen on a PC that sleeps.
- Alt+Tab, the Windows key and Lock the Mouse in a tab; a game holding the
  locked mouse; a real DualShock 4 through ViGEmBus in a game; sound
  through real speakers.
- The built-in Tailscale on a real network; Local Network and Open to the
  Internet at all.

**Hardware it lacks**

- AMD (AMF): `pace doctor bench --encoder amf`, with `--codec h264`,
  `hevc` and `av1`: it loads, takes the NV12 texture, returns each frame
  before the next, makes no keyframe unasked, takes a new bitrate; colors;
  one texture wrapper. The settings stated since (pre-analysis, VBAQ and
  the high-motion boost off; no frame skipped to hold the rate in AV1) are
  what its ultra-low-latency usage chooses or what H.264 and HEVC had: no
  `AMF runtime refused` line in the log at open, and `--encoder-preset p3`
  against `p1` (AMF's quality preset against its speed one) in the encode
  time.
- Intel (Quick Sync) and any GPU's Media Foundation encoder: `pace doctor
  bench --encoder qsv` and `--encoder mf`; a keyframe for a new viewer,
  HEVC 4:4:4 on Ice Lake and newer. The settings stated since (low
  latency by both of its names, real time, no frame dropped to hold the
  rate, a closed GOP): no `refused low-latency mode` warning at open, each
  frame back before the next is given, and `--encoder-preset p1` against
  `p3` (quality against speed 0 and 66; `auto` is 33, as it was) in the
  encode time.
- The viewer on AMD and Intel: D3D11VA, the sharp scaler, 120 frames a
  second, HEVC 4:4:4 offered.
- NVENC AV1 (RTX 40 and newer); recovery from a frame the viewer has
  through AMF, Quick Sync and the service's capture helper.
- A laptop that draws on one GPU and decodes on another; a GPU reset
  (`Win+Ctrl+Shift+B`); a GPU that goes away mid-session; a rotated screen
  through GDI; an N edition with no Media Feature Pack.
- The service with a domain account, Windows Hello, a Microsoft account,
  BitLocker with a startup PIN; the SSH helper's certificate renewed after
  a week; the fleet key's passphrase where a TPM seals the root key.
- A real touchscreen: the gestures, trackpad mode, the touch controller,
  Edit Layout.
- Trackpad mode on a touchscreen in the desktop app and viewer: the
  pointer drawn from the core's path each frame, held to the monitor
  shown and kept off the gaps with All Monitors (built and linted only,
  on every desktop).
- The privacy screen on Windows before 10 version 2004.

- **Ahead of a game** (`pace_network::frame_path`): what the GPU's high
  class for the host does for a stream of a game that fills the GPU, and
  costs the game; Wi-Fi's streaming mode on a PC with Wi-Fi, on during a
  session and off after it (`netsh wlan show interfaces`, and a ping's
  spikes with and without). In the virtual machine the class was taken, by
  an ordinary account, and there is no Wi-Fi there.
- The built-in Tailscale's mark on Windows (`go/tailnet/node/mark_windows.go`):
  vetted, not run.

## The Mac

<a id="macos"></a>An M1 Pro MacBook on macOS 27 has run most of this
platform ([Platform Status](platform-status.md#macos)). These need a person at
it, its administrator's password, a signed build, or hardware it lacks.

- Commands sharing one SSH connection from a Mac: `ssh studio true` twice,
  the second at once; `ssh -O check studio`; and after sleep on another
  network, the first command answers within 45 seconds. The Mac's ssh was
  only asked to read the settings. The host's half (the sign clears when a
  command ends, a command that reads nothing holds up no other) ran on
  Linux only, and on a Windows host was only linted.
- App Nap kept off a host and a viewer in the background for a whole
  session. (The mark, the socket's service type and the threads' class ran
  in a small program on the Mac; the host and viewer were built and linted
  there with them, and not run.)
- The media engine at its full speed on a real screen, and on another chip
  than the M1 Pro ([performance](performance.md#a-macs-media-engine)): run on
  a stand-in screen only. Open the Mac from a phone, steer the trackpad for a
  minute, and look for "encoder is behind" in its `host.log`: there should
  be none. And the hand-over to another session, which a session of some
  minutes reaches: with `RUST_LOG=pace_host=debug` the log says "another
  VideoToolbox session took over", and the picture should not blink.
- Computer's Pointer on a Mac: ScreenCaptureKit's `showsCursor`, turned
  on in the streams open and those opened later, alone and through the
  system service. Built and linted on the Mac; not run (a capture there
  reads its owner's screen).

### With a Person at It

- A Mac's display asleep, then a running screen saver, each ended by
  opening the Mac, by the host and by the system service, and at the login
  window; one that locks shows its lock screen. `pace doctor wake --after
  20` at the Mac says what it found. Only the hold has run (its power
  assertion seen with `pmset -g assertions`, and gone after `kill -9`).
- In a small window with Picture expanded, reach Actual Size by trackpad
  and keyboard in both a tab and the separate viewer.
- The viewer's Session Bar in full screen: More's menu walked into with
  the trackpad keeps the bar, under the menu bar macOS draws at the top.

- Permissions: a grant an unsigned update voided reading **Not Counted**;
  Needed for the host and for the service's copy; each Open … Settings
  button landing on its pane; the first ask for a new build answered
  Allow, and This Computer clearing Needs Fixing.
- Share This Computer's Screen starting off, and turning it on asking for
  Screen Recording and Accessibility.
- A change of the stream on a Mac host (VideoToolbox opened beside the one
  in use, reading ScreenCaptureKit's surfaces) and in the Mac viewer (its
  VideoToolbox session opened ahead): built and linted, never run.
- A preset changed mid-session, the viewer's window resized and
  minimized, and the app's tab hidden, against the Mac host and in the
  Mac app and viewer: what `preset`, `view` and `stream_hidden` do there
  (written for every platform, run on Linux stand-ins only).
- The updated wgpu tab shader (`picture.wgsl`, luma-only 4:2:0 sharp scaler
  and double-buffered textures) and standalone viewer `screen_fps` on a
  ProMotion Mac display (Naga-checked and linted; not yet run on macOS).
- The app's newest pages once each: session endings with Wake, the quiet
  and reconnecting banners, **Pace Remote Ran Into a Bug**, Save to
  Downloads for a recovery code, the Permissions page after the host has
  said, the menu bar's menu, Cmd+K, Tab order in dialogs.
- A host stopped mid-session, and the viewer or app quit while
  VideoToolbox decodes: each gone within seconds.
- A second screen beside another device's session (two made displays, or
  one beside the built-in display), One Screen's mirroring leaving the
  other device's display alone; One Screen from a viewer's menu.
- The owner's pasteboard: a paste on a Mac host, a large copy pasted into
  a real app, copy on one screen and paste on another, Paste from Other
  Apps (Ask and Always Deny).
- Files dragged out either way, a file and a folder; `xattr -p
  com.apple.quarantine FILE` should name Pace Remote.
- A made display as the main one while someone works at the Mac; a screen
  the viewer's size in real use; "Displays have separate Spaces" off.
- Pace Remote Microphone recorded from (QuickTime, a call) while a real
  device's voice plays into it.
- A real trackpad and mouse: Back or Forward held, a pinch zooming a tab,
  Cmd+Tab into a tab, Lock the Mouse.
- The viewer on the glass: V-Sync, tearing, 120 frames a second; sound
  played out loud and its delay; a scaled Retina mode.
- What capture costs: WindowServer at 30 against 60 fps (`powermetrics`),
  a Metal game's frame rate with a viewer connected.
- Local Network from another device on the Wi-Fi (macOS asks), a guest
  past the firewall, the packaged app signing in to its built-in
  Tailscale.
- Starting at login across a real log out and a restart.

### As Root

<a id="the-system-services-keys"></a>What ran as root is in
[Platform Status](platform-status.md#macos).

- Steps 3 and 5 of [What to Try](macos.md#the-system-service): the lock
  notice with a viewer connected, and the login window after `sudo
  fdesetup authrestart` before anyone has logged in.
- The viewer's notice that the login window is seen and not typed at.
- The Tailscale app before login: how a root daemon reaches its
  `tailscaled` with nobody logged in.
- Through the service's helper: the Monitors menu's question, a made
  screen, a large copy and a drag, the privacy screen, the connected sign,
  several devices, a second screen beside another device.
- Through the service's helper, All Monitors fitted to a phone on the GPU
  (the helper hears the device's screen size): "at N%" in the menu, and
  one display sent at its size after the switch back.
- A stop with a helper that does not answer (`kill -STOP`): time `sudo
  launchctl bootout system/com.paceremote.host`.
- `pace update` from the app's copy: one prompt, the daemon and both
  helpers on the new version, a declined prompt.
- Homebrew's OpenH264 refused as another account's (`sudo pace share
  openh264 status`).
- The built-in Tailscale as the service's: back after a restart with
  nobody logged in, `sudo pace tailnet sign-out`.
- Pace Remote Microphone through the service; guests kept from the login
  window and lock screen.
- The daemon's list for a guest's screen, asked of the helper that has the
  screen, right after it starts and at the login window; a display made
  for another device (vendor "PR") left out. Linted only.

### A Signed Build

- The release's app (signed with a Developer ID and notarized, and
  opening with no Gatekeeper dialog) updated in place in `/Applications`;
  then [uninstall.md](uninstall.md).
- Screen Recording and Accessibility granted once and kept across an
  update, the service's copy too; the login window's picture with them.
- Whether the bare copies in `/Library/Application Support/Pace
  Remote/bin` start once `pace` carries a Keychain group.
- The fleet's root key in the Keychain
  ([packaging](../packaging/README.md#signatures)): `pace create` keeping
  it there with one question, the dialog naming the change, the key
  refused over SSH, a copy built from source finding no item.
- Admin Unlock by Touch ID.
- System notifications from the app's bundle: the first ask, a knock
  under Pace Remote's name, taken back when another device answers.
- Open in System Terminal under the hardened runtime.
- A Mac host's controllers and typing at the login window, once Apple
  grants `com.apple.developer.hid.virtual.device`
  ([macos.md](macos.md#game-controllers)).

### Hardware the M1 Pro Lacks

- A second display: every display as one picture, choosing one, a guest
  of one monitor, the privacy screen on it, a window dragged between
  scales, Move Window to Next Monitor; turned to portrait in System
  Settings, listed upright and drawn on the map in points.
- A touch display (macOS 27) or an iPad in Sidecar: taps, two-finger
  scroll, trackpad mode, the touch controller, Edit Layout.
- A Mac with no display (a Mac mini) asked to add a screen.
- A Mac with no Secure Enclave: the keys in the Keychain, a host's a file.
- An M3 or later: AV1 through VideoToolbox. A Mac older than macOS 27.
- An Intel Mac: `--encoder-preset p1` and `p3`, the speed hint
  (`PrioritizeEncodingSpeedOverQuality`) that Apple silicon's encoder
  refuses, in `pace doctor bench --encoder videotoolbox`'s encode time.
- A real controller in the app's tabs.

## A Real Android Phone or Tablet

<a id="android"></a>Only the emulator has run the app
([Platform Status](platform-status.md#android)). The arm64 build compiles and
has never been installed.

- The mark on a phone's packets and its session threads' priority
  (`adb shell ps -T -o NI,CMD` during a session): linted for Android, not run.
- Picture set to Balanced on a 120 Hz phone: it asks for 120 (`asking 120
  fps` in its log) and the computer sends 1920x1080, Statistics showing
  about 120 fps; Work asks for 60.
- The panel following the rate mid-session on a 120 Hz phone: Work to
  Games logging `panel: asked for 120.0 fps` and the panel at 120 (Developer
  Options' refresh rate overlay), back to 60 ten seconds after Work
  (built for the emulator, never run).
- Trackpad steering on a 120 Hz phone against a host sending 60: the
  panel at 120 while a finger steers (`panel: asked for 120.0 fps`, the
  refresh rate overlay) and back to 60 half a second after it stops
  (built for the emulator, never run: the emulator's screen is 60 Hz).
- First run to a session on any hardware decoder: the log's first decoder
  line ending in "low latency", "queued to shown" near a frame's decode
  time, Qualcomm, Tensor, Exynos and MediaTek at 60 and 120 Hz, AV1 and
  HEVC 4:4:4 where the hardware has them.
- The Wi-Fi radio kept awake in a session (`dumpsys wifi | grep -A3
  "Low latency"`, "wifi: the radio stays awake for the session" in the
  log): pings to the phone from the computer, 50 a second, worst and p99
  with a session open against none.
- A picture shown at once now goes to its surface with the present time. It
  went with one that counts the phone's sleep, hours ahead, which Android
  documents as never dropping a late picture. On a phone that has slept,
  Work over a busy Wi-Fi link: `dumpsys SurfaceFlinger
  --latency` on the picture's layer, the wait from its third column to its
  second (the emulator showed the hour's error gone, its load hid the
  wait).
- The priorities of the threads a frame passes on Android 8 to 14 (`ps -T
  -p PID -o TID,NI,CMD`): `pace-decoder` and `pace-present` at -8, and the
  core's two, which Java names `Thread-N`, at -8 or less (run on Android 15
  in the emulator).
- Battery Saver turned on in a session on a 120 Hz phone: "panel: runs at
  60.0 Hz whatever it is asked" and the computer sending 60, then 120 once
  it is off.
- A decoder that can't keep up on an old or throttled phone.
- A change of the stream announced ahead: the log's "a decoder ahead of the
  change" and "the decoder started ahead takes over" on a size made smaller
  for the network, and on a phone that has room for one hardware decoder
  only, where none is started ahead and the change goes as before (built,
  never run).
- Sound on a real phone's speaker and Bluetooth headphones: the log's
  "the output ran dry" count at the end of a session.
- A knock with the phone out of sight: "Waiting for Your Guest" with the
  screen off and in Doze, Let In from the lock screen asking for the
  unlock.
- An invite link opening the app from the link itself, at
  `remote.greg.tech/guest` and the old `greg.tech/remote/guest`: `adb shell pm
  get-app-links com.paceremote.app` says `verified` once each site's
  `assetlinks.json` names the release key (today they name a development
  machine's debug key).
- Keys in real hardware: the trusted environment and StrongBox, the fall
  back when StrongBox refuses P-256, a fingerprint for the root key (the
  prompt over the app, and waiting for the app's return), the screen lock
  removed after joining, a restore onto another phone.
- Share… of a recovery code reaching a password manager.
- The Session Bar's Monitors and Picture opening in its panel on a tablet
  and a foldable, and the row coming to rest on whole buttons after a real
  flick.
- A real foldable: HALF_OPENED from WindowManager, a Pixel Fold and a
  Galaxy Z Fold stood up like a laptop, a clamshell in flex mode, TalkBack
  on the deck's keys, Gboard's height above the crease.
- The sharp scaler: `adb logcat -s pace`'s `present:` lines at 0.75x, 1.5x
  and 2x; the switch between the direct path and the presenter on a pinch;
  Games on a 90 or 120 Hz panel.
- The camera: a join code and an invite scanned, flashlight, haptic.
- Networks: a real tailnet; computers found on the local network and
  opened with no Tailscale; the built-in Tailscale across Wi-Fi and
  cellular; the turned-down mark on the phone's own radio.
- Touch and typing: haptics, pinch by real fingers, Predictive Back, swipe
  and voice typing, a real mouse and keyboard.
- Trackpad mode on a 90 or 120 Hz phone: smooth acceleration by the
  touches' own times, Tap-and-Drag picking up every time, the Mac-like
  curve and a zoomed view following, as on the iPhone above; touches
  dispatched as they come (`requestUnbufferedDispatch`) on a phone whose
  screen samples touches faster than it draws. The pointer drawn each
  Choreographer frame from the core's path, judged by eye (the emulator
  under load cannot time touches).
- The typing preview as a text field: a finger dragging the caret and the
  selection handles, Samsung's and SwiftKey's keyboards (each moves the
  caret its own way), voice typing replacing words, and its menu's Paste
  going to the computer.
- Hidden typing as a password on Samsung's keyboard and SwiftKey: no
  capital, suggestion or "." after two spaces, nothing learned.
- Controllers: a real one over Bluetooth, both motors, several, a
  DualSense's motion and touchpad; the touch controller in a game.
- Home, Fleet, the sidebar, the rail and the strip on a real phone, tablet and
  foldable: run in the emulator only (Android 15).
- A last picture from a hardware decoder: the system's copy of its surface
  (`PixelCopy`) has run on the emulator's software decoder only; also of an
  HEVC 4:4:4 and an AV1 stream, and on Android 8 to 13, where the copy as a
  screen is left holds the main thread while the GPU makes it.
- That no last picture is kept of a lock screen or a password field: decided and
  tested in the core, not seen from the Android app.
- The home-screen widget in its new look, and a group's shortcut and widget row
  ("Open All"): built, not placed on a home screen.
- TalkBack read aloud over Home, the Fleet table, the sidebar and the strip: the
  names it reads were checked in the accessibility tree, not heard.
- A guest's visit on a device with a fleet of its own: the card under Home's
  others that leads back to it.
- The external display's button in the strip, and Find or Do Anything by Ctrl+K
  on a hardware keyboard.
- Sound through the speaker, and Use My Microphone.
- Displays: HDMI or USB-C, casting, a desktop mode, a file dropped on a
  tablet.
- A transfer while locked: Doze, mobile data, a maker's battery saver.
- A recovery code kept out of screenshots and Recents; TalkBack on the
  session and the pages.
- Android below 15, down to 8.0 (8.0 itself has run in the emulator); a
  controller's color light on Android 12 and later, and none asked of one
  below it.

## A Real Network

Two or more real machines, over Wi-Fi and a cellular link. Add a device to
a person's own tailnet only when they ask.

- **Tailscale's own service** across two real networks and a relay it
  chose, on a phone, Windows and the Mac; the device registering under its
  typed name; Sign Out's "Still listed in Tailscale"; the Key Expiry row.
- **Use Recovery Code finding the computers** over a real tailnet and a
  real local network.
- **Local Network between two computers on one Wi-Fi:** found, opened,
  `ssh`; a device on another network kept out; a fleet with no Tailscale
  at either end; a phone's terminal and files over it; on Windows and
  macOS at all; over IPv6.
- **Open to the Internet** through a real router's port forward, from a
  cellular link, for the screen and `ssh`.
- **A first connection's 10 seconds** over a slow real path (a Tailscale
  relay, cellular, a lost WireGuard handshake): whether a computer that is
  there ever needs longer.
- **Reconnecting** after a Wi-Fi change and a new tailnet address, on
  every platform; a host that turns a way on while a viewer is connected
  on another.
- **A phone on cellular:** loss, a network change, a long suspension, Low
  Data Mode, a hotspot; a laptop moved to a phone's hotspot mid-session.
- A dozen terminal tabs opened in a few minutes over a direct and a
  relayed path; Connect All on a group; large files and a large clipboard
  copy over a slow or lossy link.
- **The mark on a real radio:** that marked packets leave in Wi-Fi's video
  class (a capture in monitor mode, or the access point's own counters),
  from Linux, Windows, a Mac and a phone, and what it does for the picture
  while another device downloads on the same Wi-Fi. That the mark itself
  crosses a home router from Wi-Fi to Wi-Fi was seen.
- Who is admitted across real machines: another Tailscale user's device, a
  tagged device, callers from several addresses against a host's limits.
- Two admin devices changing the fleet at once from different networks;
  the audit log's witnesses with a network between them; the recovery code
  taking a fleet over.

### Guests

- **From elsewhere,** the whole visit from a phone on mobile data (a home
  router's UPnP mapping has run once): PCP and NAT-PMP, a router with no
  leases, carrier-grade NAT, a mapping renewed at half its hour, a router
  restart, a public address that changes, IPv6 pinholes, Windows and the
  Mac as the host.
- **Through Tailscale sharing** from another person's account.
- **The invite's page live** once the site is deployed: the link sent
  through Messages, WhatsApp and Google Messages (kept whole, its
  preview), opened on a phone without the app and with it, and from a
  computer's browser with a package's URL scheme.
- A knock answered from its notice with the guest on another network; a
  desktop app on another computer hearing it at its next check.
- An invite with no timer while its guest is there, ending 15 minutes
  after they leave, on the phones' guest and owner screens.
- **In a web browser** ([web.md](web.md)), run so far only headless on
  Linux, in Chrome 156 and Firefox, against stand-in hosts on X11:
  - Safari on a Mac, iPhone and iPad (the computer's handling of its
    WebTransport draft has never met it), Edge, Chrome on Android, and
    Chrome and Firefox on Windows and macOS.
  - Windows and Mac hosts serving a browser, and a Wayland host.
  - Chrome's real Local Network Access question, its refusal and the page's
    words for it; a guest from elsewhere and over Tailscale in a browser.
  - Sound reaching speakers from Chrome (headless Chrome plays silence to
    the system; Firefox's was heard at a private sink), and the worklet's
    buffer on a lossy link.
  - Keyboard Lock and Pointer Lock in full screen with a person at the
    keys, touch on a real phone, a real controller's rumble arriving.
  - A change of the stream's size or codec with a hardware decoder (Chrome
    on Windows or a Mac), where the decoder opened ahead saves a decoder's
    start. Run only with headless Chrome's software decoder, whose own
    restart is as quick: the page answered in about 3 ms, the computer
    waited 17 to 25 ms for it instead of 800, and the frame at the change
    came 20 to 31 ms after the one before (18 ms usual).
  - A browser guest refused for a computer at its limit of 8 viewers
    (`CLOSE_FULL` after it was let in): the stand-in rig has 2 devices and
    takes 3 guests, so it never reaches 8. The page keeps its key there as
    it does for the busy close and `guest-web` turned off, which were run.
  - A visit longer than the certificate's handover (it is announced at 9
    days and shown after an hour; only the unit test has crossed it).
  - The page published on the site with its headers, and an old cached
    copy of the page beside the new scripts.

## A Sleeping Computer

A computer with Wake-on-LAN on a cable, and a laptop that really sleeps.
The rigs' "sleep" is a stopped host.

- Wake from a session's ended panel and its reconnecting banner, from the
  card's menu, `pace wake`, a phone and `computer_wake` in `pace mcp`; a
  session opened while a wake is under way.
- A computer that never answers; a network with no awake computer.
- Reconnecting after this device's real sleep ("This device was asleep
  for …"), and running terminals after it.
- An added screen through a sleep, on Linux, Windows and the Mac.
- The system service on a computer that slept; the Sleep and After a
  Restart checks with automatic login.
- A key in a TPM still signing after sleep or hibernation; the viewer's
  VideoToolbox session taken away by sleep.

## A Published Release

<a id="updates"></a>Use the [latest stable release](https://github.com/grpace/pace-remote/releases/latest)
for these checks.

- The Intel Mac app on Intel hardware.
- The packages it makes: their programs run, `packaging/linux/check.sh`
  on them, the Windows installer replacing a running copy.
- Updating from a published release: the AppImage by itself and by Update
  Now; Windows with the service and the sign-in task; over a running
  terminal, and its roll back; a power cut mid-swap.
- The apt and dnf repository (live): installs from it on Debian 13,
  Ubuntu 26.04 and Fedora 45. The Homebrew cask is live and not yet
  installed with `brew install` on a Mac.
- The APK installed from the release page, a newer one over it, and the
  update notice against a published manifest.
- The rest of the Mac app as the workflow signed and notarized it
  ([A Signed Build](#a-signed-build)).
- The README's clip and [how-it-works.md](how-it-works.md)'s diagrams seen
  on GitHub and in Safari.
- **Agent Setup** ([agent-setup.md](agent-setup.md)) against a real
  release: the raw link the page and Copy for AI give, `stable.json` and its checksum pipeline
  against a real release (run only against a manifest signed with the test
  key), the Windows installer's SHA-256 on its release page, and a fresh
  agent installing from each package. Its install, Mac, Windows, system
  service, guest and firewall steps are taken from the platform guides and
  were not run by an agent; a fresh agent ran its fleet setup and one
  diagnosis on Linux stand-ins only.

## Other Hardware

### A Linux PC With a Real GPU and Monitor

<a id="linux-host"></a>AMD and Intel graphics have a section of their own,
[below](#amd-and-intel-graphics-on-linux).

- The app's tabs on a real desktop: their delay against the viewer's
  window on a monitor, under KDE and GNOME on X11 and on Wayland (measured
  only on a rootful Xwayland, and on Wayland by the programs' own times
  in a headless KWin), and tearing on an X11 desktop with no compositor,
  which `PACE_VSYNC=1` stops.

- A real Sway or Hyprland desktop: `wlr-screencopy` read at the stream's
  pace from a 144 Hz monitor (asked a little later after each picture),
  the host's processor beside the build before, and a change of format
  with no pause there.
- The desktop app's tabs through a change of format: its decoder opened
  ahead as the viewer's is (only the viewer was run).
- The picture kept on the GPU on a real KDE or GNOME desktop: the log's
  `through PipeWire (DMA-BUFs, …)` line, a 144 Hz monitor, a laptop whose
  screen another GPU draws.
- What streaming costs a game: MangoHud alone and with a viewer at
  1080p60 and 1440p60, the same with Sunshine.
- X11 beside a real monitor: a spare output lit (`pace doctor screen
  --size 2420x1668`), the privacy screen black on the monitor and back
  after `kill -9`, two monitors turned or stacked.
- KDE, GNOME, Sway and Hyprland on real hardware: a made output at a
  tablet's size and 200%, monitors back in their layout after a crash, a
  panel powered off and back, a long session.
- A second screen beside another device's session on GNOME, wlroots, the
  portal and the system service; a device as a second screen with someone
  typing at the computer.
- The system service on a real GPU: `sudo pace doctor console --shot
  shot.png` says "by its graphics driver" with the picture right; the
  encoder reached from the service's account; LightDM; a disk that asks
  for a passphrase at startup; several real monitors; its key on a real
  TPM.
- The viewer: presenting from the GPU on AMD and Intel (Mesa's Vulkan
  Video), 120 frames a second, V-Sync, the sharp scaler's cost
  (`--scaler linear` against the default, `--stats-json`), `ffmpeg-free`
  with a GPU, a Mac host's H.264 through OpenH264.
- Real speakers, Bluetooth output and lip sync; Use My Microphone from a
  real microphone into a call app.
- Real controllers, wired and Bluetooth: rumble, several, a real game and
  Steam Input on the host, a DualSense's motion and touchpad, a guest's
  controller with Guide doing nothing.
- A real touchscreen laptop: the gestures beside the system's own, the
  touch controller, Edit Layout, a pinch; trackpad mode in the app's tabs,
  whose touches carry no time (egui), against the viewer's, which carry
  SDL's; the pointer drawn where the finger steered it, and a zoomed tab
  following it.
- A real TPM chip: `pace doctor` says `Key Storage: TPM`, the key made in
  the chip, its timing in a handshake.
- Share This Computer's Screen starting off on a real laptop.
- A screen reader on the app; the tray rows on KDE and GNOME; Close to
  tray under a real Wayland compositor.
- `pace share headless --install` on anything but Fedora.

<a id="installing-and-removing"></a>**Installing and removing:** the
`.deb` on a Debian 13 desktop someone uses (the launcher entry, a
controller's udev rule without a reboot); GNOME Software and KDE Discover
showing the package's metainfo; the AppImage's FFmpeg through VA-API.

### AMD and Intel Graphics on Linux

<a id="vaapi"></a>VA-API encodes on AMD and Intel GPUs, on by default, and
has never run on either: the development machine has an NVIDIA GPU only.
They are in the [backlog](backlog.md#next). The first check, on any
computer with such a GPU:

```sh
pace doctor bench --console-test 3840x2160 --encoder vaapi
```

- **VA-API's frames kept to recover from a loss with** (H.264 and HEVC,
  where the driver takes this program's headers and predicts from more
  than one frame; up to 8, or what the level holds): the headers were
  read back by ffmpeg, no driver has made a frame of such a stream.
  `RUST_LOG=pace_host=debug pace doctor bench --display :55 --encoder
  vaapi` says `VA-API: ... with N reference frame(s) kept` and no `the
  driver refused a frame`; then a session over a lossy link,
  `scripts/measure.sh --encoder vaapi --codec h264 --picture games
  --full-resolution --relay "delay=20 loss=5"` and the same with `--codec
  hevc`: the report's `recovered` above 0 with `keyframe_requests` at 0, a
  picture that stays whole (a recovery frame that predicts from the wrong
  picture shows as lasting smears, not as an error), on radeonsi and on
  Intel's iHD. From a checkout, `PACE_TEST_DUMP_RECOVERY=DIR cargo test -p
  pace-host --bin pace-host a_recovery_frame_refers_back` writes the
  stream a viewer that lost frames gets (`gpu-*.lossy`), for `ffmpeg -i`
  to decode without an error.
- **VA-API's quality level** (`--encoder-preset p1`, `p2`, `p3`; `auto`
  sends none, as before): `pace doctor bench --display :55 --encoder vaapi
  --encoder-preset p1` against `p3` in the encode time, and no `refused
  quality level` warning.
- **VA-API on AMD and Intel,** on by default and never run there:
  `vainfo`, `pace doctor`, `pace doctor bench` with a video playing, then
  a session (a bitrate change, the picture after an hour); HEVC on each; a
  screen size not a multiple of 16; the picture scaled by its video
  processor (`--fit 1280x720`); HEVC 4:4:4 on Intel Ice Lake and newer.
- **A change of the stream with VA-API,** the new encoder opened beside
  the one in use, reading DMA-BUFs lent to it on another thread
  (`dmabuf::Reader`, `beside`) before it reads the capture's own; and a
  change of size in the system service's picture, where there is none of
  the new size to read until then. `PACE_TEST_CONSOLE=2560x1440@120
  scripts/measure.sh --encoder vaapi --fps 120 --full-resolution
  --picture games --relay "rate=60000 delay=5" --relay-steps
  "6:rate=2200;13:rate=60000" --trace-dir DIR`: the host's log has no
  `opened in its place`, and `frames.trace` no wait of 100 ms where the
  picture's size changes.
- **VA-API reading a Wayland screencast's DMA-BUFs** on AMD and Intel (KDE
  and GNOME): the log's `through PipeWire (DMA-BUFs, read by the encoder on
  the GPU)`, colors against the same screen through memory
  (`PACE_DMABUF=0`), a picture scaled for a phone, and a driver that
  refuses the buffer going back to memory without a reconnect.
- **The system service drawing the console on an AMD or Intel GPU**
  (Mesa): `sudo pace doctor console` says "Drawn on the GPU" with the
  picture matching; `pace doctor bench --console-test 3840x2160 --encoder
  vaapi` (and `--fit 1920x1080`) says "which the encoder reads in place",
  with "converted on the GPU" as its upload stage, on radeonsi and on
  Intel's iHD, and a session's picture with the right colors (BT.709
  limited range from the video processor) and no shift.

### An ARM Linux Computer and an Intel Mac

<a id="other-processors"></a>The aarch64 Linux files ran under qemu-user
only ([packaging](../packaging/README.md#other-processors)).

- A real ARM computer (a Raspberry Pi 5, a Snapdragon laptop): a window, a
  session either way, GPU decoding and encoding, sound, the service.
- The ARM AppImage mounted with FUSE, and its update (`linux-aarch64`).
- The Intel Mac app (`scripts/package.sh macos --arch x86_64`): built, not
  run on an Intel Mac or under Rosetta.

## Stream and Protocol

<a id="fuzzing"></a><a id="measuring"></a>Numbers so far are from one
machine, a shaped link (`pace-relay`) and an X server's framebuffer.

- 120 frames a second from a wlroots desktop with a 120 Hz monitor or faster
  (Hyprland, Sway): its capture is now told the stream's rate, where it took
  every stream for 60 and waited 7 ms before asking for a picture. Not run
  since: `scripts/versus.sh --host-display hypr --fps 120 --scene motion
  --product pace`.
- A light screen's rate over a real radio (every host, a phone as viewer): the
  bursts that tell a radio's slots from a slow path
  ([protocol.md, 7.8](protocol.md#78-receiver-reports)) ran in the
  controller's model and through `pace-relay` only. On a phone over Wi-Fi and
  cellular, leave a still desktop open for a few minutes: the host's log should
  not say "reduced for the network" while the queue reads near 0.
- **NVENC's rate control said outright** (no lookahead or AQ,
  `lowDelayKeyFrameScale` 1, no filler data: what its ultra-low-latency
  tuning chooses anyway): written while this machine's NVIDIA driver
  could not be loaded, so nothing with NVENC ran. After a restart:
  `scripts/measure.sh` and `scripts/measure.sh --motion` (the report's
  `encoder_used` names NVENC, and the numbers stand beside
  [performance.md](performance.md#one-machine-over-loopback)'s table),
  `pace doctor bench --display :55 --encoder nvenc --codec h264` and
  `--codec hevc`. The Windows half has run: on an RTX 3080 (Windows 11,
  driver 610.88) NVENC H.264, HEVC and HEVC 4:4:4 and Media Foundation
  H.264 and HEVC opened with no refusal logged, encode times level with
  the earlier bench (NVENC HEVC 1440p p50 2.6 ms), and a live stream over
  a tailnet recovered from 5% loss without a keyframe on NVENC and Media
  Foundation (the desktop was in use, so the viewer was on Linux and
  measured no timecode; NVIDIA's encoder declines Media Foundation's
  real-time hint, at debug level, harmlessly). Still to run there: a
  visible viewer with `--vsync` on a 120 Hz monitor, and NVENC's open
  failures (session limit, driver) as worded.
- **Input repeats** (kind 12, `InputSplitter`, `InputMerge`) **and a
  small frame's parity sent 2 ms after it:** one run each through
  `pace-relay` with OpenH264 on a loaded machine
  ([performance.md](performance.md#input-and-small-frames-under-loss)).
  Not three runs, not with a GPU's encoder, not beside Sunshine and
  Moonlight, not on a real radio; the repeats from a phone, a tablet and
  a guest's browser (the same code) not at all; what a moving pointer's
  repeats cost only by the splitter on a test clock.
- **Games: 4:2:0 at every rate, the plain filter at another size, a
  tighter sound buffer:** built for every viewer and neither measured nor
  looked at. A tab and a viewer window in Games at another size than the
  stream, against Work, on each system; a phone's picture shown without
  the sharp pass; and the sound by ear on a real Wi-Fi link, where the
  buffer's simulator gives 11 to 16 underruns a minute against 3 to 5
  when the link stalls for 30 to 80 ms
  ([performance.md](performance.md#sound)).
- **The rate steer under loss** (`rate::LossTest`, `CUT_MOST`): run as
  simulated paths in its tests and through `pace-relay` with OpenH264
  (25% loss, 5% loss, a link stepping from 20 to 5 Mb/s). Not on a real
  lossy radio, a cellular link that drops what it will not carry, a GPU's
  encoder, or beside Sunshine and Moonlight (`scripts/versus.sh`); and
  [performance.md](performance.md) has no table for it yet.
- **Gentle pacing for a path that drops bursts** (`rate::Gentle`,
  `steer::Pacer`): run through `pace-relay`'s short queue (`rate=50000
  queue=6`) with OpenH264. Not over a tailnet's relay, a phone's Wi-Fi or
  a cellular link, where the maintainer saw 10 to 33% loss with a queue of
  a few milliseconds; nor with a GPU's encoder, three runs a row, or
  beside Sunshine and Moonlight. To check: the host's log says "pacing
  each frame gently", and `PACE_RATE_TRACE=FILE` shows `gentle=` each tick.
- **The present first after a loss** (`Reassembler::set_present_first`,
  the Games preset, Balanced at 120): run with the
  desktop viewer and OpenH264's recovery frames through `pace-relay`
  (`scripts/measure.sh --picture games --relay "rate=20000 delay=20
  loss=5"`). Not with NVENC's or VideoToolbox's recovery frames, a host
  that has only keyframes (VA-API, AMF, Media Foundation), the phone
  apps, or beside Sunshine and Moonlight (`scripts/versus.sh` runs the
  default preset).
- **An upload held to 15 ms of queue** (`share::UploadBrake`): run from
  the desktop viewer through `pace-relay` at 20 Mb/s, clean and with 5%
  loss. Not on a slow uplink (2 Mb/s, where a write is now a packet or
  two at a time), a real Wi-Fi or cellular uplink, or from the phone
  apps.
- **An encoder that can't keep up** (`rate::host`): run with OpenH264 on
  Linux, the host on four slow cores beside four busy loops. Not with a
  GPU's encoder beside a game on any system, nor on a Windows or a Mac
  host. To check: the host's log says "this computer's encoder is
  behind", and `PACE_RATE_TRACE=FILE` shows `busy=` and `host=` each tick.
- **A screen slower than the stream** (`frames::Cadence`): run on X11 with
  a 60 frames a second picture under a 120 frames a second stream. Not
  with a capture that is handed its pictures (PipeWire, Desktop
  Duplication, ScreenCaptureKit, the console's framebuffers), nor a real
  60 Hz monitor viewed from a 120 Hz device. To check:
  `PACE_FRAME_TRACE=FILE` lists each frame with whether the screen changed.
- **An encoder on the processor held to a 1080p picture**
  (`encode::software_pixels`) and told its bitrate for 60 frames a second:
  run on Linux only.
- **"Lower Quality" for the computer's own encoder** (`rate.encoder`): its
  words come from `pace-client`, and no app was looked at showing them.
- **A decoder that can't keep up, on the stream path:** the before and
  after `scripts/measure.sh` run on NVENC, and `scripts/versus.sh` beside
  Sunshine and Moonlight
  ([performance](performance.md#a-decoder-that-cant-keep-up)); a viewer
  behind with a GPU decoder, the app's tabs behind, and how soon the whole
  picture returns after a long starve.
- **The cruise that climbs toward 0.93 of the path's rate**
  (`Controller::adapt_cruise`, [performance](performance.md#findings),
  finding 15) with a viewer whose trains read true (`scripts/versus.sh
  --decode gpu --client-display gpu --scene motion --link "rate=20000
  delay=20"`), the tail at a quiet load, and beside Sunshine and
  Moonlight.
- Beside Sunshine and Moonlight between two machines, on a real monitor
  with a camera, over Ethernet and Wi-Fi; on AMD or Intel; every Windows
  number; the missing rows (three runs a row, the 5 s outage, a faster
  link, the quality scores).
- Loss recovery on a real lossy link and a direct tailnet connection;
  4:4:4 end to end to a second machine with a GPU.
- A real slow link, cellular and a train: rate and delay that move on
  their own, handovers, a real outage, the start probe, pacing.
- <a id="choosing-the-codec"></a>AV1 from a real GPU encoder (RTX 40, RDNA
  3, Arc) and decoded by D3D11VA, VideoToolbox, MediaCodec, NVDEC and
  VA-API; Constrained Baseline when a viewer asks, through VA-API, Media
  Foundation, AMF and NVENC on Windows.
- <a id="the-first-picture"></a><a id="the-low-rung"></a>NVENC's 14 HEVC
  reference frames decoded by D3D11VA, VA-API, Vulkan Video and phones;
  the H.264 recovery probe on VA-API; the low rung on VA-API and on a GPU
  with no encode session left; the No Picture panel against a real stall.
- Frame sizes on steady motion in AMF, Media Foundation and VA-API
  (`PACE_FRAME_TRACE`); NVENC's full-size first pass in 4:4:4 on another
  GPU; the software encoder on a slower CPU.
- `pace-conform viewer` with a real controller's rumble.

## Computer Use for AI Agents

`pace mcp` and its tools ([agents.md](agents.md)) have run on Linux
against stand-in machines, from Claude Code and from Antigravity with a
Claude model; the Windows virtual machine ran `pace look` and `pace mcp`
against its own host before the tools took their `computer_*` names.
Never against a real fleet.

- A Gemini model in Antigravity; `agy -p` without the `mcp(*)` allow rule,
  which denies the tools.
- A model run in Cursor CLI, Gemini CLI, Codex and OpenCode (each was
  configured and listed the tools, with no model signed in); whether Codex
  hands its model a picture beside `structuredContent` (read from its
  source, not seen).
- VS Code with Copilot, Devin Desktop (Windsurf), Zed and Claude Desktop:
  their setup is written from their docs.
- A model with other picture limits than Claude's.
- The sign-in, lock and permission-prompt hints, against a computer at
  each; `computer_monitor` switching between several monitors; a device
  the computer turns away.
- The current server on Windows (linted only) and the Mac (not built).
- `pace type` waiting for the computer to type (40 ms a character): a
  Windows or Mac computer typing text a command closed on, and the next
  command following at once. Typing into Firefox through the Wayland
  portal and KWin's own input route was not run (the system service's
  keyboard and X11 were).
- **The agent's mark on the computer's screen** (the outline, the
  agent's pointer and its chip with Stop): run on a Linux stand-in on X11
  (Xvnc, no compositing manager) and on a private KWin on Wayland, from
  `pace mcp` driven as Claude Code would; Stop ended the agent's session
  with the person's words, and the agent's own screenshots had no mark.
  Not run: an X11 desktop with a compositing manager (the blended
  windows), GNOME (through Xwayland), Sway or Hyprland, a fractional
  display scale, several monitors and All Monitors, the system service's
  helper drawing it, `pace look` from a shell that sets no name, the app
  carrying the connected sign. Windows: run in the virtual machine (one
  monitor at 100%, no GPU, a host run as the signed-in user): the mark
  showed, the agent's screenshots had none, and Stop ended the session;
  not run as the system service (its console session), at another display
  scale, on several monitors, or with Windows Graphics Capture. macOS
  (macOS 27, the built-in Retina display, a host run as the signed-in
  user, `pace mcp` and `pace look` on the same Mac over loopback): the
  outline, the pointer with its name and the chip showed, the chip made
  way when the agent pointed at it, Stop clicked on the chip ended the
  session with the person's words, and the agent's pictures had none of
  it, with the windows sharing nothing and again with a build whose
  windows could be shared (so the host's capture leaving them out by
  their number held on its own). Not run on a Mac: several monitors or
  All Monitors, a full screen app or another Space, the system service,
  macOS 15 or 26.

## On the Project's Own Rigs

<a id="release-walk"></a>Needs no person and no hardware the project
lacks: Linux stand-in machines on Xvnc
([development](development.md#trying-a-change)), stock Fedora and Ubuntu
desktops and a Windows 11 virtual machine with no GPU, the Mac in its
owner's session, the iOS simulator and the Android emulator.

### Linux Stand-Ins and the Lab's Virtual Machines

- **Waking a display:** MATE's, Xfce's and Cinnamon's screen savers and
  KDE on X11; DPMS on a real Xorg (Xvnc has none); Sway and Hyprland (labwc
  ran); KDE locked, its inhibitor against PowerDevil's own timer, and the
  system service on KDE Plasma (GNOME's ran, at the desktop, the lock screen
  and the sign-in screen).
- **Host Only** on a computer whose host is a system service (its own
  roster and the app's), on Windows and on a Mac. Run on Linux stand-ins,
  with 0.1.8 on either side.
- **Roles** on a real phone: the badge on its cards, the choice in Add a
  Device and in Device Access.
- **An added screen that changes size** on X11: once, going from a tab's size
  to a tablet's full screen (1524x1086 to 1920x1200, an Xorg with the dummy
  driver), the picture was torn into lines until something on it changed.
  Two more tries were whole. Where the torn picture came from is not known.

- The Session Bar's **Picture**, **Statistics** and **Keep in View** in the app
  and the viewer on a Mac and on Windows (run on Linux; on Windows linted
  only), and for a guest on any desktop; **Use Games** from a controller
  rather than a locked mouse; taps on the same in the iPhone and iPad
  panels, which were drawn in the simulator and not pressed.
- **The console's GPU not answering:** run in the KDE lab VM with
  `PACE_TEST_GPU=stall` through the system service: a device's probe and a
  guest's (with a user signed in) got the picture about
  3 s after the GPU's deadline, read by mapping; the next session went
  without the GPU at once; with `PACE_KMS_READ=driver` too, the device and
  the guest heard "desk stopped the session" with the reason and Try Again
  within 3 s; the build before it sat at "Connecting…" for all 45 s. Not
  run: the desktop app, the viewer and the phones drawing those words
  (the probe printed the panel the core gives every app), and the first
  picture owed from the session's start (the No Picture panel for a
  capture whose first look never finishes).

- **A guest's screens beside a screen KWin made, read from the console:**
  the system service's console picture listing `Virtual-pace-remote` while
  another device has a Second Screen, and Screens They See leaving it out.
  In the lab's run the computer's picture stayed on the owner's helper,
  whose list leaves it out already; GNOME's `Meta-` screen not run.
- **Turned and scaled monitors under the system service** on GNOME (the
  owner's desktop, and GDM's `monitors.xml` with a primary that is not
  leftmost), Sway and Hyprland. All Monitors through the system service on
  GNOME (desktop and GDM) and wlroots; a click at the sign-in screen's All
  Monitors checked against where it landed; the service's fallback to the
  owner's desktop (a console it cannot read) fitting All Monitors to the
  device.
- **A viewer's microphone under the system service:** a phone's Use My
  Microphone through an installed service into a call program in the
  owner's session; the microphone turned off and on again, and the
  session ending with it on; the owner's helper restarted mid-session; a
  computer nobody has signed in to. Only the helper's half was run (a
  trial root, a private PipeWire, a stand-in for the service sending a
  tone, recorded from the new source); the service's half was built.
- **One Screen** on Sway and Hyprland, and on X11 under a window manager
  that moves windows off a monitor that is turned off; Next Monitor
  pressed quickly in a tab.
- **Several devices and guests on Wayland** (KDE, GNOME, Sway, Hyprland)
  and under the system service; sound, the clipboard and controllers from
  two devices; eight devices and the ninth turned away; the connected
  sign's guest lines on KDE and GNOME.
- **Guests:** the take-back mid-drag; a guest at a sign-in or lock screen;
  an invite opened from a browser, a chat program and a file manager from
  each package; an invite ending by its clock; three guests and a fourth
  turned away; many wrong proofs at the guest port; a guest of one monitor
  while One Screen or an Added Screen is shown; a guest that sees nothing
  in the viewer's own window, on Wayland and with One Screen; monitors
  listed with nobody watching on a Wayland desktop.
- **Added and made screens:** a failed remake with the privacy screen on
  (GNOME, Sway, Hyprland); a made output a desktop removes mid-session;
  the service handing one to the owner's helper.
- **The host:** the firewall check on ufw, nftables and firewalld's rich
  rules; NVENC reading a scaled screencast texture with a second encode;
  river, labwc, Wayfire and niri; the user service through a sign-out; the
  no-dialog route with several viewers; the host listening again when
  Tailscale starts late or its key expires; no stale picture on Hyprland
  and GNOME's portal (`PACE_DAMAGE_AUDIT=1`).
- **Installing:** `sudo pace share controllers on` and `off`; an upgrade
  between package versions with a host running; the AppImage from a file
  manager and without FUSE; the `.rpm`'s note when OpenH264 is missing;
  `pace share headless --install` on Ubuntu.
- **The system service:** OpenH264 refused from another account's folder;
  a phone's keyboard at the sign-in screen; a large copy, a drag, sound,
  SFTP and a controller through the owner's helper; SDDM and a scaled
  sign-in screen; Switch User while a viewer types; Join a Fleet through
  polkit; the DualShock 4 through `/dev/uhid` from the `.deb` and the
  AppImage.
- **Drags and the clipboard:** Dolphin, Nautilus, Thunar and a GTK source
  on X11; a very large file dropped on Nautilus and Chromium; a large copy
  on a wlroots or GNOME host; the file dialogs; a file name that is not
  UTF-8.
- **The viewer and the app:** the window sleeping until something happens
  on Wayland; `--fullscreen` and `--at` on a second output; the title bar
  under other window managers and scales; a tab's sound, controller,
  image on the clipboard and several monitors on Wayland; the tray in
  each desktop's panel; input methods, dead keys and compose; the fleet
  key's passphrase from GNOME Keyring, KWallet and KeePassXC; `pace keys`
  on a real keyring; plain `ssh studio` and VS Code's Remote - SSH from a
  real account; `ffmpeg-free` with OpenH264 as its only H.264 decoder.
- **Screens built and not looked at:** Quick Look's height; the Command
  Palette's Text Size, Rename, Device Access and Send Ctrl+Alt+Del rows;
  the Files breadcrumb and rail tooltips in the narrowest window; a
  guest's notices from a key chord; the viewer's turned-down mark and its
  tooltip; the privacy screen's answer in the viewer's own window; the
  desktop app at Text Size Largest on every page; the Session Bar's row
  cue at the viewer's smallest window with a controller's focus past the
  edge.
- **The fleet checks:** a removed device losing its guest management; an
  unreadable roster ending a session; a computer refused for another
  host's key; a login the host ends while the client keeps its connection.
- **Session endings:** a terminal or Files tab whose SSH port refuses
  ("SSH is off" only where the computer said so); two builds that can't
  read each other mid-session (code 11 from a session, not the exchange).
- **The stream:** `pace-conform host` against a real `/dev/uinput`;
  several viewers (one 64 frames behind, more than three, different
  losses); several slow devices on the low rung; HEVC at 2 Mb/s of motion;
  resolutions other than 1080p and above 120 frames a second; nine or more
  sessions; `screens.json` written by two programs.
- **Rate control through `pace-relay`:** NVENC's 4:4:4 at 4K; a new
  bitrate held with no keyframe from 300 kb/s to 20 Mb/s; sound beside a
  reduced stream; a session of hours on a path that changes; a link at its
  limit in H.264, AV1 and software; NetworkManager marking a connection
  metered.
- **The first picture:** kept for a device that comes back (a portal
  session, the service's helpers, a guest); `Hello` against an older
  roster; the start probe behind a long round trip.

### The Windows Virtual Machine

- **Waking a display:** a whole session to a Windows computer whose
  display is off or whose screen saver runs. `pace doctor wake` ran both,
  and the service's helper lit and held a dark lock screen, with no viewer
  open. And a viewer's mouse on a screen saver somebody starts during a
  session, through the service: a thread on the saver's own desktop kept it
  on the screen after the saver ended, and the input helper follows onto it.
- **The look:** the viewer's window loop (input, a resize, full screen,
  the host restarted, Statistics); the app moved between two QXL monitors
  at different scales; the scaler on WARP (`--scaler sharp`).
- **The app's dialogs** past Add a Device's (Rename, Remove, Recovery
  Code, Invite a Guest); the Permissions page with the service declined and allowed; the microphone
  switched off in Privacy & Security.
- **What a session shows, decided in `pace-client`** (linted only on
  Windows): its labels, words and notices, the turned-down mark and its
  tooltip, the privacy screen's answer, in the app and the viewer.
- **Installing and the service:** `pace share on` and `off` for a standard
  account; Update Now with a viewer connected; the firewall rules for
  Local Network and Open to the Internet; uninstalling by another
  administrator; fast user switching and a Remote Desktop connection
  taking the console; a UAC prompt answered both ways; Leave the Fleet
  with the service; the service installed for a data folder whose path
  has a space and ends in a backslash, and its capture helper started
  from there (the one quoting both share now, linted only).
- **The window closed to the tray:** its taskbar button gone and the
  window back from the tray, the Start menu and a second launch (ran on
  Linux X11 only: the window unmapped, a second launch mapped it again).
  The sign-in task moving to another copy ran in the VM with a test task
  (`PACE_TEST_SERVICE`), a path with a space among them; the app's start
  doing it there was not run.
- **Sessions:** guests (let in, as the service, an invite link, its
  Ctrl+Alt+Del not passed on at the lock screen); two viewers and a
  Windows viewer joining; the service's second encode; a real drag out;
  ViGEmBus missing and before 1.17; AltGr and the keyboard grab; SSH and
  `git clone` for a real account; focus hints through UI Automation.
- **The display driver:** two viewers at once, above 60 Hz, a made screen
  kept across a drop and as Main through the service, the privacy screen
  over the sign-in screen and a UAC prompt; two devices with the driver,
  and every join ordering against it.
- **The stream:** OpenH264's recovery; AV1 in software without the AV1
  Video Extension; the fuzz targets with Windows' allocator.
- **A monitor turned to portrait** (a second QXL head turned in Settings):
  listed upright, shown through GDI and back to Desktop Duplication on a
  landscape one, in every monitor as one picture too, and a click on it
  landing where it was aimed; and which number Settings shows beside each
  monitor against Pace Remote's (Monitor 1 is the primary).
- **Copy for AI** in the app and the viewer on Windows and on a Mac, and
  `pace doctor --for-ai` there (their system's line and their checks'
  words): linted only (`cargo xwin clippy`, Mac clippy). On Linux the app's
  panel, Statistics and System Health, the viewer's panel, Statistics and
  first-window error, and `pace doctor --for-ai` ran on stand-ins; Android's
  ended panel in the emulator.

### The Mac, as Its Owner

- **A screen in the app's tab drawn through wgpu on Metal:** its planes
  made RGB by `picture.wgsl`, the present that does not wait for the
  refresh, and drawings without a new picture held to one a refresh.
  Linted on the Mac; the same code ran on Linux through Vulkan.

- **A change of size on a still screen:** ScreenCaptureKit may send nothing
  at the new size, and the capture then starts another stream, which the
  encoder opened beside now takes its frames from (`Encoder::follow`).
  Linted on the Mac, never run. A viewer's window made smaller
  while nothing moves on the Mac: the log's `the capture started again at`,
  and the picture goes on. How long the capture itself takes to change size
  (`pace_sck_set_size` waits for its first frame) was not measured.
- **VideoToolbox's power efficiency off and its pixel transfer marked
  real-time:** the builder that added them reports both taken on the M1
  Pro; not run again since, and no encode time before and after.
  `RUST_LOG=pace_host=debug pace doctor bench --encoder videotoolbox` has
  no `VideoToolbox refused optional latency properties` line.

- **The look:** full screen by the green button under the notch; motion
  at 120 Hz and with Reduce Motion; the title bar in full screen; the
  menu bar with a fleet's computers.
- **The window closed to the menu bar:** leaving the Dock and coming back
  ran on a test bundle (closed by its close button, opened again with
  `open` and by an AppleScript activate, quit by AppleScript); the menu
  bar item's **Open Pace Remote** and **Quit** clicked by hand, a
  notification clicked, and Launchpad and Spotlight did not run.
- **Reset Permissions** ran with a test bundle (`PACE_TEST_TCC_BUNDLES`),
  a test launch agent and a scratch home: restarts did not ask again, the
  reset cleared the entries and notes and the restarted host asked again.
  Not run: the button on the Permissions page and This Computer, the
  real bundles' entries cleared, and switching on what macOS then lists.
- **A launch agent from another copy** moved to the copy the app opens
  from ran with a test label and a scratch home (`PACE_TEST_SERVICE`);
  not run: the packaged app in Applications taking over from the disk
  image's copy, and the host's Screen Recording and Accessibility grants
  asked again for the new copy.
- **What a session shows, decided in `pace-client`:** its labels, words
  and notices, the turned-down mark and its tooltip, in the app and the
  viewer.
- **The host on an added screen:** its input; a screen that moves; the
  pointer on Retina and at 1x; VideoToolbox handed ScreenCaptureKit's
  frames (colors against every display as one picture, which is
  copied); recovery behind `pace-relay`;
  the low rung; an added screen with the lid closed and open; several
  devices with input from two; a guest's keyboard and the take-back.
- **The viewer and the app:** the GPU decoder's start timed; a host whose
  picture changes size; AV1 offered in software; ten sessions with sound
  ended; joining another device's session; groups; the sharp scaler in a
  tab; a 4:4:4 or 10-bit stream's colors.
- **The fleet:** `pace share on` and `pace open NAME` from Terminal;
  `ssh`, `scp` and `git clone` after joining (a scratch home); the
  ten-minute update trial on a copy of the app; `pace keys` on a Keychain
  (a Mac account of its own); a recovery code the root key cannot unpin.

### The iPhone and iPad Simulators

- **The rail's names under a pointer:** a finger's hold says them; no pointer
  was in the simulator to rest on one.
- **iOS 17:** the fades where the strip, the sidebar's list and the rail are
  cut, and a strip folded by what its tabs measured, need iOS 18 to follow the
  scroll; before it the row folds by its words' width alone.
- **Split View:** a window's corner was dragged with a session open, from the
  whole screen to a phone's width and between; two apps side by side and the
  divider between them were not.
- **Last Pictures on iOS:** none kept of a lock screen or a password field (a
  guest's visit ran, and kept none); a picture taken as the app leaves on a real device, where
  the system may refuse its graphics; from an HEVC, 4:4:4 or AV1 stream (the
  simulator decodes H.264 alone); a session on an external display.
- **Home's and the switcher's rarer states:** a card that can't be opened and
  says why, the Tailscale row at the sidebar's foot, a host-only computer in
  the menu's first line.
- **Reduce Motion** on the new pages: they ran with it on, and their fades were
  not watched. **The app on a device** with the new pages: compiled for one,
  unsigned, and not installed.
- **The palette:** Command K, from the sidebar and from the rail.
- **The widget and Shortcuts:** the medium widget was placed and a computer
  pressed in it, and Open Computer was run from Shortcuts; not the other
  sizes, the Lock Screen's, a widget's own choice of computer, Open All from
  either, or Siri.
- **VoiceOver itself** on the new pages: their labels were read from the
  accessibility tree; nobody listened to it, and the large content viewer on
  the dock and rail was not raised.
- **The typing preview:** the iPad, its docked, floating and split
  keyboards, with the field typed into kept in sight and the key row's
  Session Bar tab; a hardware keyboard's key row alone with the tab; a
  focus hint moving the focus to another field (the stand-in's X11 host
  sent none), which empties it; a hardware keyboard's key doing the same.
- **Trackpad mode on the iPad:** tap-and-drag, a double tap and drag lock,
  which agent-device cannot time.
- **The session on the iPad:** the turned-down mark's cue, the Session
  Bar's labels and Files, `Effect::Listen`, and the side by side, a
  terminal and files under the simulator's stack guard; the decoder cause
  of the turned-down mark on iOS; the privacy screen's answer.
- **A session on the iPhone:** a knock's notice going when answered
  elsewhere; a guest that sees nothing; Find, Rename This Shell and a
  terminal's banners; Copy Path of an odd name; a Files row's menu,
  Upload Files…, a name already there and Transfers with a real
  transfer; a Files tab idle as its device is removed; "Not sent: …" and
  dropped keys when typing into a stalled session; Wake not offered in a
  fleet of one computer; a decoder held behind.
- **The iPhone Duo:** a guest's screen stood up like a laptop; the deck's
  trackpad judged by hand; Edit Layout in each pose; the key names against
  a Mac or Windows computer; the external display stand-in; the laptop
  with the iPad as its second screen; the zoomed-in hint in the laptop
  pose.
- **The iPad:** notices at the bottom right, Escape stepping back, more
  tabs than fit, full screen in Stage Manager, the touch controller held
  upright, a status in Split View and Slide Over, a guest side by side;
  the 13-inch iPad's Monitors sheet at large text.
- **Screens built and not looked at:** a rename and Set Address across
  it; Groups' and Rename's name fields and Tailscale's control server held
  sideways; a banner stacked at the largest text; the Share text; End
  Terminal; the lock chip counting down; a pasted invite inside a message; One Screen's
  failure notice, and not asked again after a reconnect; an admin phone's typed-refusal words when adding; the
  hand-off from the recovery code to Permissions with Local Network not
  yet asked.
- **Guests:** the keyboard and trackpad once granted; Invite a Guest and
  Let In made on the device; a guest given up after a host restart.
- The built-in Tailscale signed in and used (the lab's headscale), and its
  warning for a key that expires within 30 days.
- Blanking a computer's monitors; an added screen remembered; three or
  more computers with the clipboard, sound and a controller following.
- The Permissions page: Allow… raising the camera, microphone and Local
  Network prompts, Local Network measured by a refused browse.
- **Copy for AI** on the iPhone and iPad: seen under a no-picture panel's
  words and not pressed; under an ended session's, beside the statistics line
  and on the Permissions page (`Effect::Copy`), not seen.

### The Android Emulator

- **Dark colors at one pixel to one:** in the emulator a picture shown at its
  own size, with nothing drawn over it, comes out lighter in its darks (30
  becomes 46), while the same picture through the sharp filter matches the
  computer. Compare the two on a real phone, whose decoder and display differ.
- **The typing preview:** a focus hint from a host moving the focus to
  another field (the stand-in's X11 host sent none), which empties it; a
  hardware keyboard's key doing the same; Android 8 (API 26), where the
  caret's color is the system's.
- **A session on the phone:** the session's labels (Find, Rename This
  Shell, a terminal's banners, Copy Path of an odd name, a Files row's
  menu, Upload Files…, a name already there and Transfers with a real
  transfer); "Typed it on studio"; a knock's notice going when answered
  elsewhere; a guest that sees nothing; "Not sent: …" and dropped keys
  when typing into a stalled session; a Files tab idle as its device is
  removed; One Screen's failure notice; an admin phone's typed-refusal
  words when adding.
- **The foldable:** a guest's screen stood up like a laptop; the deck's
  trackpad judged by hand; the lid bezel and an added screen the lid's
  size; opening or closing in full screen; the external display stand-in;
  the tablet and foldable turned, folded and ended in the background
  mid-session.
- **The flows drawn but not walked:** Start a New Fleet with the recovery
  code, Use Recovery Code, changing a role in Device Access, a group
  renamed and deleted, Wake, Removed From Your Fleet, Leave the Fleet.
- **A session's other parts:** the clipboard both ways, files and photos
  sent, All Monitors, a metered connection, rotation, the key row key by
  key, a keyboard other than Gboard; the terminal and files (a tab back
  after the background, a resumed transfer); three or more computers;
  Quick Open.
- **Screens built and not looked at:** a rename and Set Address across
  it; a card's status at large text; Technical Details' fingerprints;
  dark-mode segments; the Files dialogs; Back stepping back on a page; the
  camera-off sheet; a tablet's notices and tab strip; Remove Animations.
- **Guests:** an invite tapped in another app; typing and the trackpad
  with Keyboard and Mouse; Invite a Guest and Let In; a withdrawn notice.
- A 16 KB system image; Android 16 (API 36) edge to edge; AV1 offered
  last where only software decodes it; the built-in Tailscale's key
  warning; an added screen and the privacy screen from a scaled host; a
  computer in its own window on the foldable.
- **Android 8 (API 26), the app's minSdk:** a controller (that image has
  no `uinput` command to make one), so a pad arriving and its light with
  no Android 12 calls; Terminal; the touch controller turned, with the
  status bar shown; a keyboard shortcut list (Meta and /), which reaches
  the activity through the window's callback; Quick Open.

### On Every Platform

Each ran on Linux only unless it says otherwise.

- **Last Pictures** with a real computer: that none is kept of a lock screen, a
  sign-in screen, a permission prompt and a password field on each kind of
  host, that locking the computer within two seconds of leaving its session
  keeps none, and that turning the switch off while a screen shows in a
  window of its own keeps that program from writing one. The rules and the
  store have tests. The desktop app and the viewer's window handed theirs
  over on Linux, Windows and a Mac; not run: the viewer's on Windows while
  its pictures stay on a real GPU (D3D11VA), and in full screen for over a
  minute.
- **The desktop app by computers** (Home, the Fleet table, the sidebar and
  its rail, the strip): run on Linux under X11 with software drawing, at
  every Text Size's ends, from 760 to 1400 points wide; in the Windows
  virtual machine and on the MacBook ([Platform
  Status](platform-status.md#what-has-been-run)). Not run: Wayland, with its
  own buttons and the compositor's frame; Windows' rounded window corners and
  how smoothly the window resizes, which the virtual machine's software
  drawing cannot show; on a Mac, the window seen by a person (its pictures
  were the app's own frames and AppKit's drawing of the traffic lights),
  dragged and resized by hand, and on a display at 1x; a touchscreen's drag
  of a tab; a screen reader through the sidebar
  and the table; a guest's computer in the sidebar beside a fleet; the
  Tailscale row at the sidebar's foot (a real tailnet's key or outage).
- **The coast in a last picture's place:** run on Linux (software drawing,
  100% and 125%) and in a phone and a tablet emulator, in both themes, with
  ten computers never opened and with some opened; the same in the
  simulators of two iPhones, the Duo and an iPad. Not run: Windows and a
  Mac, whose textures go through wgpu; a 200% display; the fade from the
  coast into a computer's first picture, seen only as its two ends.
- **The desktop app at rest** (`src/clock.rs`): its checks run beside the
  window and wake it only with something new. Run on Linux under X11: a host
  that stopped showed so within one check with nobody touching the window,
  and a terminal left open rested. Not run: Windows, a Mac and Wayland; in
  the tray, where the menu must still follow a computer that comes or goes;
  sharing turned on or off by another program while This Computer shows; a
  link opened on a Mac while the app rests; an update found while Settings
  shows; a file that finishes uploading into a folder a Files tab shows.
- **The dark Session Bar in the light theme** on Android: the pill, the
  panel, Picture and the keyboard's row were looked at. Not looked at:
  Monitors, Statistics, Guests, a reconnecting banner, an ended session's
  panel, the touch controller, a real foldable stood up like a laptop.
- **A rail's names** on an Android tablet: by a long press in the emulator.
  Not by a real mouse's hover.
- **The store pictures** (`scripts/store-pictures`): every set was built
  and looked at with stand-in captures only. No real capture of the
  redesigned app is in `captures/` yet, so `build.py --final` has not
  passed, and no set has been uploaded to App Store Connect or the Play
  Console.
- **The session controls of the desktop viewing pass:** Full Screen from
  the app's tab in place (run on X11 under xfwm4 only: not a Mac's green
  button and Spaces, Windows, KDE or GNOME on Wayland, a monitor at
  another scale); the question before closing (Alt+F4 with no tray, and
  hiding with the tray icon off, run; a real tray on KDE, Windows' system
  tray and a Mac's menu bar item not run); Pop Out carrying mute and
  Capture Keys (the viewer's flags seen, its sound not heard:
  `PACE_NO_AUDIO`); the screen in front heard while another window has
  the keyboard (not heard, for the same reason); a viewer window the
  person resized keeping its size (X11 only); the drop target while a
  file is dragged over a tab (X11 only, not Wayland's own drag, Windows or
  a Mac); Reconnect Now on the phones' Waiting banner (the Android build
  checked, not pressed in the emulator; the iPhone app not built for it).
- **A computer that vanished:** the fresh handshake a silent session tries
  beside itself (`PROBE_AFTER`) reconnecting to a host whose old
  connection is dead while the host answers. On the stand-ins a killed
  host came back by its stateless reset, as before, before the probe was
  needed, and a host stopped for 6 s kept its session; a dead path with a
  live host (a router dropping the old flow) was not made.

- **The protocol:** the 0.1.0 baseline
  ([protocol.md](protocol.md#13-compatibility)) between each host and each
  viewer; `pace-conform host --changes` against a Mac host and `viewer`
  against every viewer.
- **What a session says, decided in `pace-client`:** the microphone's
  moments, the no-picture panel, a copy too large or one that didn't
  arrive, a paste that got nothing, a drag into or out of a screen, the
  touch controller and a refused controller, Asking for a screen this
  size, Showing and a monitor gone; files sent from a phone and the
  sending lines; the phones' transfer notification.
- **The fleet:** Approve New Key, Join a Fleet and Add drawn by the
  Windows and Mac apps and on an iPad; the recovery code taking a fleet
  back from a phone, the Mac and Windows; a name already taken at first
  run; replacing a device by name from Windows and an iPhone; Recent
  Activity of a computer that left and joined again.
- **The offline state:** the Fleet page's offline banner on Windows; a
  removed computer's tabs with no Reconnect; the words for a removed
  device on the phones.
- **A device set to one codec beside one that does not decode it:** the
  Mac, Windows and phone viewers asking it apart and showing the note.
- **A notice over the picture getting out of the way:** its close mark,
  a click or tap on it, and the shorter time ran in the Linux app and
  viewer, the iPhone simulator and the Android emulator, the swipe up on
  both phones; not run on Windows or the Mac, a hold by a finger on the
  phones, a swipe down on a desktop touch screen, a tap through the
  viewer's touch path, or an iPad.
- **The stream from the phones:** the low rung as an owner's device and a
  guest, under loss; the Meter reaching "troubled"; a change of format
  mid-session; the panels for frames that will not decode.
- **Windows and Mac hosts through `pace-relay`:** what waited dropped
  through an outage, receiver reports and trains, the start probe, a
  reconnect at a remembered lower rate, the picture kept for a device that
  comes back, the No Picture panel, at a scale other than 100% too.
- A still controller's motion sent again after a reconnect, from every
  viewer and to a Windows host.
- **The notice's one shape (centered words and close mark, the action as
  a Secondary button):** shot and measured in the component galleries of
  the Linux app, the Linux viewer (`PACE_GALLERY=1`), the iPhone Air
  simulator and the Android emulator, light and dark; not run on Windows,
  the Mac, an iPad, a foldable or a real phone, at a larger text size
  (Dynamic Type, Android font scale, the app's Text Size), or in a live
  session's own notice on the phones. The viewer's text, now sized by the
  em as every platform sizes it, was looked at in its notices, bar,
  tooltip and reconnecting banner on Linux only; its menus, panels and a
  controller's touch-pad labels were not.
- **Why NVENC would not open, by its status:** the session limit and a driver
  that cannot drive the GPU now read differently, and a Linux host whose
  NVIDIA driver was updated but not yet loaded says to restart. Seen in
  `pace-host doctor` on a Linux desktop with that mismatch; the Windows
  wording (same shim) and the message after a restart were not run.
- **Present pacing (pictures given their turn on the refresh, for the
  presets that favor motion):** the shared pacer, the viewer with
  `--vsync` (Linux, SDL's offscreen driver at a load of 21 to 33) and the
  iPhone app in the iPhone Air simulator (timed display-layer samples and
  `present(atTime:)`) were run; neither rig could show the spacing get
  more even, as the machine's load set it (docs/performance.md, "Present
  Pacing"). Built only: the app's tabs with `PACE_VSYNC=1` (Linux), the
  Android app (`scripts/build-android.sh lint`; Choreographer's frame
  timelines and `releaseOutputBuffer` with a time never run, in the
  emulator or on a phone), Windows and the Mac viewer and app (shared
  Rust, not built there). To walk: a real phone on Wi-Fi at 60 and 120 Hz
  with Games, `-PaceSmoothPresent NO` against `YES` (`--ez
  PaceSmoothPresent` on Android), judged by eye on a scrolling page and
  by the decode log's "between pictures"; a desktop with `--vsync` on a
  real monitor; a variable-refresh display, where pacing should stay off
  but is not detected.
