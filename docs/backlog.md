# Backlog

What is left to build for Pace Remote. Its other half is
[verification.md](verification.md): what is built and has not been run
yet. What is built is described in the guides.

It has three parts. [Next](#next) is what comes after 0.1.0, what a
person would notice first. [Ideas](#ideas) is everything else worth doing, later:
the stream's tuning, the protocol's next steps and ideas not yet committed
to. [Decided Against](#decided-against) is what was weighed and left out.

**Looking for something to do?** Start with
[Good First Changes](#good-first-changes). For anything bigger, open an
issue that names the line first, so two people do not build the same
thing. A line is built for every platform it names
([CONTRIBUTING.md](../CONTRIBUTING.md#rules-a-change-must-meet)): where
there is no machine here to run one, it is built to fall back safely and a
line goes into [verification.md](verification.md).

**Keeping it current.** When a line is done, take it out and make sure
the guides say what was built. A new finding goes in at its severity.

## Good First Changes

Each fits in an evening or two, touches one area, and is proved by
running the programs once ([CONTRIBUTING.md](../CONTRIBUTING.md#your-first-hour)
says how). Say in an issue which one you are taking.

- **Time the software encoder on your CPU.** Only an i5-12600K has been
  measured. Run `pace doctor bench --display :55 --encoder software` on a
  throwaway X display and add a row to
  [performance.md](performance.md#software-encoder).
- **Install the `.deb` on a Debian or Ubuntu desktop you use**, open the
  app from the launcher, take it to a session, and say what happened
  ([verification.md](verification.md#installing-and-removing)).
- **Run the GPU encoders on a GPU you have.** NVIDIA has run on Windows and
  Linux, both as a host and as a viewer drawing from the GPU. AMD and Intel
  wait: [verification.md](verification.md#windows) for a Windows PC,
  [verification.md](verification.md#vaapi) for Linux (VA-API).
- **Let an upload use more than the leftovers.** Subtract the host's
  reported `queue_ms` in `UploadBrake` (`crates/pace-network/src/share.rs`);
  prove it with `scripts/measure.sh --relay ... --send-file`. Needs Linux
  and an NVIDIA GPU.
- **Find why one probe click per measurement run takes about 170 ms**:
  `click_every_ms` in `crates/pace-viewer/src/window/measure.rs`, and
  `scripts/measure.sh --click-every`. Needs Linux and an NVIDIA GPU.

## Next

Most noticeable first. Each names the platforms it is for.

- **A second connection from a phone opens at the last picture's size** and
  changes a third of a second later (a kept picture, `Hub`): seen once on an
  iPhone, 1696x952 and then 1904x1072. Open at the size it says.

- **The stream measured after the decoder change** (every platform's
  host). A viewer now reports how far behind its decoder is and the host
  answers ([performance](performance.md#a-decoder-that-cant-keep-up)):
  the before and after `scripts/measure.sh` run on NVENC, and
  `scripts/versus.sh` beside Sunshine and Moonlight, are still owed.
- **Invite links that open the app by themselves** (iPhone, iPad,
  Android). A guest's link opens its page, and the page's button opens
  the app. The apps claim the links (on iOS in a build with
  `PACE_APP_LINKS=1`, [phone-apps.md](phone-apps.md#invite-links)); opening the app
  straight from the link needs the site's `.well-known` files to name the
  release builds: the Android release key's fingerprint and the release
  App ID.

- **The pointer's shape over a second screen made through the Linux system
  service** (Linux hosts). The service reads the pointer's image from the
  graphics card, and a made screen has none there, so the device keeps
  the last shape it saw (an arrow, not an I-beam over text); the owner's
  helper has the shape in its screencast and could send it.

- **Typing and clicking at a Mac's login window and lock screen** (macOS
  hosts). The system service shows them and a viewer says they are seen
  and not typed at: macOS drops what a program posts there. A virtual
  keyboard is written and waits on Apple's virtual HID entitlement
  ([macos.md](macos.md#the-system-service)); a pointer through it is not
  written.
- <a id="mac-yuv"></a>**A Mac's capture hands over YUV** (macOS hosts).
  ScreenCaptureKit gives BGRA, and VideoToolbox converts it before it
  encodes: about 4 of a frame's 12 ms at 1776x1152 on an M1 Pro. Handed
  `420v` made by hand, a frame took 7.7 to 8.8 ms and 120 a second had
  room. The capture can make it as it scales
  (`SCStreamConfiguration.pixelFormat`, `colorMatrix`), but it has not been
  run on a real screen: check the colors and the capture's own delay first.
- **A Mac host's game controllers** (macOS hosts): they wait on the same
  entitlement ([macos.md](macos.md#game-controllers)), and the monthly
  Screen Recording question on Apple's persistent content capture
  ([macos.md](macos.md#permissions)). Both are Apple's to grant.
- **GPU encoding on AMD and Intel run on real hardware** (Linux, Windows).
  VA-API, AMF and Quick Sync are on by default and have not run on those
  GPUs: one session on each, then HEVC through VA-API
  ([verification](verification.md#vaapi)).
- **Code signing on Windows** (Windows), so SmartScreen and the approval
  prompt name the publisher ([windows.md](windows.md#install)), then
  winget.
- **All Monitors composed on the GPU** (Linux and Windows desktop
  sessions): composing and scaling every monitor into one picture costs
  about 20 ms a frame on the CPU, which caps the frame rate. The Linux
  system service already draws every monitor on the GPU
  ([performance](performance.md#the-system-services-console-on-the-gpu)).
- <a id="tabs-on-the-gpu"></a>**Tabs that draw the decoder's own surface**
  (the desktop app on Linux, Windows and macOS). A tab uploads each
  picture's planes and a shader makes them RGB, but a hardware decoder's
  picture is read back into system memory first (2.0 to 2.9 ms a 1080p
  picture), copied and uploaded again, which leaves a tab 3 to 4 ms and
  13 to 23 points of a core behind the viewer's window
  ([performance](performance.md#the-apps-tabs)). Drawing the surface in
  egui's renderer takes sharing it across APIs: Vulkan Video's into OpenGL
  (`GL_EXT_memory_object_fd` and a semaphore), D3D11VA's into wgpu's
  Direct3D 12 (a shared handle), VideoToolbox's IOSurface into wgpu's
  Metal. Short of that, the frame thread could write the planes straight
  into a mapped upload buffer, which saves one copy.
- **A Mac app that draws itself every 8 ms while a game controller is
  connected** (macOS) and a screen has the controllers: SDL hears of
  controllers there through the main thread's run loop, where Linux and
  Windows read them on a thread of their own. Costs a laptop's battery.
- **AV1 decoded in software on the iPhone and iPad** (dav1d, BSD, built
  into the app), for chips whose VideoToolbox has no AV1 (before A17 Pro
  and M3), as the desktop viewers and Android already do. A host sends
  them another codec today, so nothing breaks.
- **A viewer's microphone that a recording keeps** (macOS hosts). When a
  device turns Use My Microphone off, the microphone goes, and a program
  recording from it stops hearing it even after the device turns it on
  again. It could stay, silent, while a program records from it.
- **Finding a computer before connecting** (every platform) took 1.2 s on
  a stand-in machine with no Tailscale to ask, and is most of a tab's
  start there. Measure it on a real tailnet.
- **The Homebrew cask** (`grpace/tap`) is live. It should
  carry the Intel Mac file too, which are built
  (`scripts/package.sh --arch`,
  [packaging](../packaging/README.md#other-processors)).
- **The last path to `ttf-parser`** (Linux), which RustSec marks
  unmaintained (`deny.toml` ignores RUSTSEC-2026-0192 for it): the app's
  title bar under Wayland, drawn by winit's `sctk-adwaita` through
  `ab_glyph`. Move to a maintained font stack when `sctk-adwaita` offers
  one, or draw the title another way, then drop the entry.
- **A computer on another build, said before it is opened** (every
  platform). A session whose two sides can't read each other ends with
  which one to update; a card could say so first.
- **Real hardware walks** (every platform): the iPhone and iPad app on a
  real phone through TestFlight ([A Real iPhone or
  iPad](verification.md#a-real-iphone-or-ipad)), a Linux desktop with an
  NVIDIA GPU and three monitors, the Windows PC and the Mac
  ([verification](verification.md#on-real-hardware)); two laptops on
  Wi-Fi and a cellular link, a real Android phone, a game controller on
  every platform, an Intel Mac and an ARM Linux computer, and tablets and
  foldables beyond the simulators.

## Ideas

Later, and not ranked within a section. The stream's tuning and the
protocol's next steps come first; the rest is worth doing and not
committed to.

### The First Release That Raises VERSION

- **The previous protocol version spoken too.** From 0.1.0 on, a release
  that raises `VERSION` (`crates/pace-protocol/src/lib.rs`) also speaks the
  previous stable one, so a half-updated fleet stays reachable
  ([protocol.md](protocol.md#13-compatibility)): its host answers a
  version 3 `hello` in version 3, and its viewer, turned away by an older
  host's `bye`, says hello again in the older version. Nothing is needed
  in 0.1.0 itself: its viewers do not check the host's version, and its
  update manifests ignore fields they do not know.

### Stream Tuning

The stream works and is acceptable; each of these is measured before and
after (`scripts/measure.sh`, `scripts/versus.sh`) when its turn comes,
from what a person would notice most to what only a measurement shows.

- A path whose rate falls sharply (5 to 1 Mb/s): 2 s with a 200 to
  290 ms queue, and a keyframe, in every build. What waits in the host
  then is at most two frames; the harm is the encoder sending 1.5 to 2
  times its target at 600 to 800 kb/s of 1080p motion while the frame
  rate steps down a rung a second, and the viewer's request reaching
  further back than NVENC's 16 frames. Cutting a report sooner from the
  trains, and dropping what waited, were built and measured no better.
- Typing that turns into full-screen 1080p motion on a 2 Mb/s path: in a
  third of the runs of every build a queue of 80 to 90 ms builds two to
  five seconds after the switch, the encoder sending 1.1 to 1.3 times its
  target at 30 frames a second.
  The first second after the switch is not affected.
- **Capture that stays on the GPU, the rest of it.** One monitor's
  Wayland screencast reaches NVENC and VA-API as DMA-BUFs (KDE Plasma,
  GNOME and the portal), and the system service draws the console on the
  GPU. Still through system memory: wlroots desktops (`wlr-screencopy`
  into buffers of the host's own), a KDE or GNOME desktop with several
  monitors on the no-dialog route, which streams every monitor and reads
  them from shared memory, and HEVC 4:4:4 through VA-API.
- A device that goes back from the second encode to the first starts its
  decoder at that keyframe (15 to 55 ms on a desktop, longer on a phone):
  only a change of the stream it rides, and its way to the second encode,
  are announced ahead. The first encoder's blank keyframe would have to be
  made when a second encode opens.
- On Hyprland a monitor that is off still hands over pictures (black, or
  the last one) rather than refusing them, so a host whose session starts
  with the monitors asleep shows that and never wakes them, as before
  `wlr-screencopy` had a thread of its own. Sway refuses, which is what the
  wake goes by.
- A monitor plugged in, unplugged or resized on a wlroots desktop restarts
  the encoder twice, once for its new place and once for its first
  picture.
- A host's own screen changing size still opens the encoder while nothing
  is sent (about 0.2 s with NVENC): the size is known only once the screen
  has it. Every CUDA context made for an encoder is made afresh; one kept
  for the process would take part of that away.
- KDE Plasma's pictures compared with the one kept, outside the damage
  KWin lists: about 1.8 ms a buffer, 3.5 ms for a 4K picture, paid because
  KWin's damage comes short on scaled and turned monitors
  ([performance.md](performance.md#findings), finding 9). Comparing one
  row in four missed changes; drop the compare when KWin's damage is
  whole.
- Pictures from VA-API (through EGL images) and NVDEC presented from the
  GPU, as Vulkan Video, VideoToolbox and D3D11VA already are.
- The full frame rate at a limit for content that uses a third of it,
  only with a step down within a frame or two when motion starts: a
  ladder that stepped by what is sent gave typing at 2 Mb/s its 60
  frames a second, but motion that followed went out at 60 for a third
  of a second and queued 140 ms, so it was not kept.
- A Mac host's step between 75% and 50% size settling on a 2 Mb/s path.
- A busy viewer reads its trains fast: one that decodes on the CPU reads
  its datagrams late and several at once, and a fifth to a half of its
  readings come out 5 to 35% over the link's rate. Take each datagram's
  arrival time from the socket (the kernel's receive timestamp) rather
  than from when the task read it, on every viewer platform.
- NVENC's 4:4:4 above 1440p at 60 frames a second still looks at each
  frame at quarter size and swings (frames from half their share to a
  third over it on steady motion): the full-size look that holds the
  share costs 3.8 ms a frame at 4K on an RTX 3070.
  Measure it on a faster GPU.
- OpenH264's frames on steady motion: the mean is its share, the spread
  0.23 to 0.28 of it, a fifth of the frames more than 15% over and the
  largest nearly twice the share, where NVENC's are within 8%. None of
  its rate control modes or adaptive quantization tightened it.
  The same spread was not measured for AMF, Media Foundation,
  VideoToolbox or VA-API.
- Frame pacing: a waitable swap chain on Windows, presentation timing on
  Linux; 120 Hz and variable refresh; each kept only if it measures
  better for delay and evenness. A display link on a Mac measured worse
  in both ways tried.
- A stream above 1920x1200 still waits for the GPU decoder's start (a
  4K keyframe decodes no sooner in software).
- The standalone Linux viewer's window is made only once the decoders'
  Vulkan device is open (its renderer draws with that device), 130 to 190
  ms after it, which is now the whole of its start: the stream itself is
  there 270 to 440 ms sooner. Make the window before
  the device, or draw the first pictures another way.
- **A Mac's picture through NVIDIA's Vulkan decoder** (the Linux viewer and
  app). HEVC with 16 reference pictures, which is what a Mac makes up to
  2.2 megapixels, comes out wrong from the seventeenth frame on (FFmpeg
  9.0.3, driver 620.85: `ffmpeg -hwaccel vulkan` against software on the
  encoder's own stream shows it), and its H.264 in a live session leaves
  small pieces of old pictures behind. Both are right through CUDA and in
  software. The viewer could decode a Mac's stream through CUDA there; until
  then `--decoder cuda` does, and the host sends H.264 (`scaled_hevc`).
- An optional one-frame buffer that smooths a bad link. On a Mac, 4 to 5
  pictures a second of a 60 fps stream over Wi-Fi are presented within
  3 ms of the next and never shown; only a queue keeps them. Built
  once for the desktop viewer (`--smooth`: a picture within a refresh of
  the last one waits for the next, with one more behind it) and not
  kept, because it could not be measured: the MacBook ran lid closed on
  macOS's placeholder display, which reports no presentation times, and
  Xvnc has no refresh to lose a picture to.
  Measure it on a Mac with its own display on, then build it for every
  viewer if it shows more pictures for little delay.
- The clean 5 Mb/s path in the lab that decodes on the CPU, beside
  Sunshine with Moonlight on a quiet machine (load under 5). Since a
  software rasterizer stopped filtering, the viewer reads p99 65 against
  Moonlight's 77 at loads of 6 to 28 and is level at 6 to 10 (52 and 55
  against 61 and 51); its late pictures are late in the network stage,
  not the present.
- Constrained Baseline for a viewer that decodes through OpenH264 costs
  bits on a slow link (no CABAC, no 8x8 transform); how many is not
  measured.
- The Linux viewer's present: 423 µs of CPU a picture inside SDL's
  present and the GPU driver, 2.5% of a core at 60 frames a second and
  the largest part of the viewer's CPU. Find whether a desktop's own
  display costs the same as the lab's Xwayland, and what Moonlight does
  there for less.
- The Linux viewer's wait for each picture's copy on the GPU
  (`present_vk.c`): about 1.3 ms of the present stage at 1080p, and
  124 µs of CPU with the copy. Waiting for the decode alone, before the
  copy is submitted, kept the pictures in order and gained nothing; a
  copy that waits for nothing would need the decode known to be done.
- Larger packets off the tailnet: QUIC's path MTU discovery found 1452
  bytes on a local link and 1230 through a 1280-byte one, safely, but its
  CPU saving was inside the runs' spread, and at 1440p two runs of three
  started at 5 to 6 Mb/s with an 80 to 100 ms queue for four seconds on a
  path with no limit. Find what holds the start back with it on (the
  first frames are cut at 1200 bytes and the next at 1400) before turning
  it on.
- The host's own recovery request after an outage that began while the
  send task waited for a frame (`QuietWatch` looks only while datagrams
  are sent), and QUIC's room for the present after a quiet spell kept
  as the spell's packets are declared lost, not let go at the first:
  built from a review, the first shown real (the request fired at 7 of 8
  outages on typing, against none), neither measured better, since the
  viewer's own early request answers every outage of the scenario.
  Measure on content that changes rarely, beside the cut's floor.
- What a device does while it connects still runs on its session's
  thread: looking the computer up (the tailnet's status, the local
  network's announcements), the fleet exchange with the roster's files
  and the SSH settings written after a newer roster, and a wake card's
  checks. A session has a thread of its own
  ([architecture.md](architecture.md#why-quic)), so this holds up only
  the session that is connecting, which has no picture yet; with nine
  sessions open on one device two share a thread, and then it would
  show in the other's picture. Move the lookup and the exchange's
  writes to a blocking thread if that ever matters.
- The second encode, for the devices on slower links, when the first changes
  size on a capture that draws at the size sent (the Linux system service's,
  a Mac's): it reads the same picture, so it closes and opens again beside
  the new first, and those devices get nothing until it has. Open both ahead
  and change them at the same frame.
- A Mac's capture at a new size: the capture thread waits for
  ScreenCaptureKit's first frame at it (`pace_sck_set_size`), up to three
  seconds on a still screen, where every other part of the change is made
  beside. Measure it, and go on with the old size until that frame comes.
- A host's callers past its threads (half the processors, four at most)
  share them, and are placed by how many connections a thread has, not
  by how much each sends. Measure a host with eight viewers at 1080p and
  120 frames a second on a laptop, and place by bitrate if one thread
  fills.
- Sound recorded once for every viewer, as video is; each has a recording
  and an encoder of its own today.
- OpenH264 2.7, once a session has been measured with it (2.6.0 is what
  every measurement used).
- The host's and the viewer's CPU measured in work done, not in seconds:
  `scripts/versus.sh` reads CPU time, which on a machine whose cores
  change speed with the load moves by a factor of two between runs of
  one build.
  The cores held at one speed for a run, or cycles counted instead.
- A relay option that feeds a competing loss-based flow into the same
  queue, and this stream's 10-second zero measured beside it.
- A stand-in hardware decoder behind a test switch, so the Windows
  viewer's decoders tried on the renderer's own device (and the move onto
  it, where that device decodes nothing) run in a virtual machine.

### Recover From a Frame the Viewer Has

<a id="rfi"></a>Built for NVENC (H.264, HEVC and AV1), VideoToolbox (H.264
and HEVC), OpenH264, AMF and Media Foundation: a viewer that gives up on a
frame asks for one that refers back to a frame it has
([protocol.md, 7.5](protocol.md#75-receiving-hold-back-give-up-and-recovery);
[performance.md](performance.md#findings) has what it gained). What is left:

- **Further back on NVENC.** A loss more than 15 frames before the request
  reaches the host still costs a keyframe. A 150 ms outage at 60 frames a
  second now ends 6 to 13 frames back, since the capture waits while the
  link is quiet, and one in 22 still reached 16; a longer one, or a
  faster frame rate, gets there.
  NVENC's long-term references (`ltrMarkFrame`, `ltrUseFrames`),
  acknowledged from the receiver reports' `decoded` as VideoToolbox's
  are, would reach back further.
- **The recovery frame's crossing after an outage.** After a 1 s outage
  the host now makes its recovery frame 3 ms after it hears the viewer,
  and the frame still takes about 48 ms to reach a viewer 20 ms away: QUIC's
  window and pacing just after the outage, not yet looked at. Letting
  keyframes and recovery frames skip the pacer's wait was built and
  measured, and not kept: on a link with no limit a frame
  after the outage (about 33 KB at 20 Mb/s) fits the pacer's burst and
  leaves at once anyway, and on a limited one the link sets its pace.
  The first frame after a 1 s outage took 24.6 ms from the host to a
  viewer 20 ms away at the median without it and 22.3 with it, five runs
  each, and the picture was back in 112 and 107 ms.
- **VA-API** recovers with a keyframe. Its streams' headers are written
  here, with one reference frame (the frame before); recovery would keep
  several reconstructed frames and write slice headers that refer back
  past a loss, as the driver is told.

### Exact Pixels for What Holds Still

<a id="still-text-slow-link"></a>Video codecs soften text and never quite
settle. On a 2 Mb/s link a typed page stays at the sharpness of its first
coding (PSNR 34.7 dB against 48.9 on a fast link, using 0.15 of the
1.9 Mb/s it may), because NVENC skips blocks whose source did not change.
The frame's share is not what holds it: typed frames use 4% of theirs
while NVENC keeps the quantizer at 22, and a buffer of four frames' worth
took it to 19 without moving PSNR or VMAF; the page's chroma settles at
42.5 dB on that link and 42.7 on loopback, 4:2:0's own limit on colored
text. A larger share for a frame after quiet ones, and NVENC's spatial
adaptive quantization, were measured and not kept.
A page that holds still does sharpen: the frames that encode it again
took its quantizer from 47 to 20 in about four seconds at 1 and 2 Mb/s.
An intra-refresh wave on demand (`forceIntraRefreshWithFrameCnt`, the
page rewritten from the screen in bands over a second once it held still
half a second and stayed coarse) was built for NVENC and measured, and
not kept. Each band is held to its frame's share, so at
1 Mb/s the wave rewrote a page already at quantizer 20 at 31 to 34: the
frames' median PSNR fell from 47.3 to 44.4 dB and VMAF from 92.5 to 88.0
and 91.3, for six times the bits (350 against 57 kb/s), and each wave
stood a queue on the link; at 2 Mb/s the page settled at the same SSIM
and median PSNR either way (`scripts/versus.sh --scene pauses --quality`,
two rounds a rate). What is left is the protocol's next step
([architecture.md](architecture.md#an-open-protocol-and-no-legacy-ones)):
regions that stopped changing refined with lossless tiles until the
picture is pixel-exact, and "this area moved there" for scrolls and
dragged windows instead of encoding them again. Measure with
`scripts/versus.sh --scene pauses --link "rate=2000 delay=20" --quality`
for a page that holds still, and `--scene typing` for one typed into.

### Release Machinery

- The Windows installer and the Mac app reproducible too, as the Linux
  packages are ([packaging](../packaging/README.md#reproducible-builds)):
  the same remapped paths and dates for the cross-compiled programs, NSIS's
  and `hdiutil`'s own dates, and a second build to compare with.
- A Microsoft Store listing, after Windows signing.
- A Google Play listing (Android). 0.1.0 ships as an APK on the release
  page, signed with the app's own key; handing that key to Play App
  Signing lets an install from either update the other.

### Hardware, Certificates and Decisions

- **AV1 on real hardware**: running it on a GPU that encodes AV1 (RTX 40,
  RDNA 3, Arc), and letting VA-API's AV1 be chosen without being named
  once it has been seen to work
  ([verification](verification.md#stream-and-protocol)).
- **A controller driver of our own on Windows**, in place of ViGEmBus. A
  controller driver runs in the kernel, so it needs Microsoft's signature
  (an EV certificate and a hardware developer account). The display driver
  does not: it is built and installed by the person
  ([windows.md](windows.md#add-screens-on-this-computer)). A Microsoft-signed
  build of it would remove the "not digitally signed" line in Device
  Manager and let it run under Smart App Control.
- **A microphone from the viewer to a Windows host.** It needs a kernel
  audio driver signed by Microsoft. Linux hosts have it, with a PipeWire
  source, and Mac hosts through an audio plug-in that needs no signature
  from Apple ([macos.md](macos.md#a-viewers-microphone)).
- **The root key on a hardware key (FIDO2)**, for a desktop: a touch in
  place of a passphrase. Needs a key to build against.
- **A root key for each admin device**, made in its chip and never read,
  in place of one key that every admin device holds a copy of: a change
  would then be signed inside the chip, one at a time, and handing the key
  on would become signing the next device's key in. It changes what the
  roster's signature means on every platform
  ([security](security.md#honest-limits)).

### Security and Agents

- **A Linux host on X11 without the system service says when it is locked**
  (`Control::Showing`), so no last picture is kept of its lock screen and a device is
  told what it sees. `awake::session_locked` already reads it from logind; a locker that
  tells logind nothing (i3lock, xscreensaver) stays unseen
  ([Last Pictures](security.md#last-pictures)).
- **A terminal opened before the app learns a computer's SSH port** keeps the old port
  when you press Reconnect: seen on an iPhone, with a port other than 47601.

<a id="security-and-control"></a>

- **A host's key made in hardware and never read.** Today it is sealed by
  the TPM, the Secure Enclave or Windows data protection and read by the
  host, because it moves between the owner and the system service, an SSH
  server holds its host key, and the stateless reset key is derived from
  it. Changing that needs an SSH server that serves with a certificate
  the device key signs, a reset secret of its own, and a way for the key
  to follow the host between accounts.
- A new recovery code for a fleet whose code is lost, after a wait every
  device counts and the old code can cancel.
- The recovery code split between two people or places.
- Pending pairings shown on every viewing device, not only where the
  code is typed.
- A host refusing a device's login when no other computer holds its
  entry, as an option.
- A witness's signed receipt for each audit line it takes.
- Each computer's copies of the others' audit entries unreadable by
  programs running as its user.
- What a device did after it logged in (commands over SSH, files
  moved), in the audit log.
- Alerts when a device joins or a session starts.
- An allowlist of tailnet nodes per host, for hosts with Tailscale tags.
- Copying to the clipboard from a program in the terminal (OSC 52), as a
  setting off by default, with a notice saying which computer set it.
- The device's own key signs what it asks a system service's host to
  do, so the owner's helper need not take the service's word.
- A Mac's system service under an account of its own, with only its two
  agents privileged.

### The Stream

- A quiet stream through a queue that outlasts its first cut: an undo of
  the cut. Not seen on a real path.
- Spend a frame's bits where the screen changed: NVENC's quantizer map,
  finer on the changed blocks.
- Tell the encoder a scroll is a scroll (NVENC's motion hints); measure
  first whether NVENC already finds the vector.
- A busy stream at a limit the trains cannot read, probed by raising
  parity for a few frames.
- Intel's own interface (VPL) for Quick Sync on Windows, for each frame's
  quantizer, a cap on a frame's size and intra refresh.
- An encoder or capture that fails or sticks replaced or reopened without
  a reconnect.
- Windows: the picture turned to NV12 by the GPU's video processor
  (`VideoProcessorBlt`) where its media engine does it, instead of the two
  shader passes a game's 3D engine shares, with the shaders kept for the
  rest. Measure on a game first: NVIDIA's processor runs on the 3D engine
  too, and drivers differ in how they keep BT.709's limited range.
- A Wayland monitor turned on again mid-session comes back without a
  reconnect.
- The system service's stream as fast as the desktop's own sharing, once
  it has been timed on a real GPU.
- Windows: frames to the service in shared memory, for a session that
  encodes in software.
- Surround sound.
- A bare-UDP media path, if measurements ever ask for it.
- <a id="input-redundancy"></a>**Keys and buttons that survive a lost
  packet.** A key, a mouse button or the wheel travels on the input
  stream, so one lost uplink packet holds it, and everything typed after
  it, until QUIC sends it again: a round trip, its variance and the 25 ms
  the host may hold an acknowledgment (a click took 146 ms for one in ten
  at 5% loss and a 40 ms round trip, where 80 without loss). A
  controller's buttons and relative motion already heal from the next
  datagram ([protocol.md, 6.2](protocol.md#62-input-datagrams)). The
  same for the stream: a datagram of a new kind carrying the stream's
  last bytes with their offset, whole events, sent with each key or
  button and twice more within 25 ms, to a host that lists it in
  `welcome`'s `takes`; the host takes whichever copy reaches it first by
  offset and skips those bytes when the stream brings them. Asking the
  host for a shorter acknowledgment delay (QUIC's ACK frequency
  extension, which quinn has) would take 20 ms off the same wait for
  less work, and nothing off its round trip; it was left out because a
  browser guest's QUIC answers that extension by its own draft.
- The Games preset's answer to a loss
  ([performance.md](performance.md#findings), finding 20) beside
  Sunshine and Moonlight: `scripts/versus.sh` cannot choose a preset yet
  (`pace-viewer connect --picture`, a testing flag, can).

### Devices, Installing and the Terminal

- Wake a computer whose network has no awake member, through a small
  always-on device.
- USB passthrough: a security key, drawing tablet, serial adapter or
  drive at the viewer used on the host.
- Admit other systems' packages of Cisco's OpenH264 (EPEL, Flatpak's
  extension) as each is verified.
- Session recording.
- Kept shells that outlive a sign-out (`loginctl enable-linger`) or a
  restart.
- Kept shells carried over an update that changes what the host and
  their holder say to each other.
- Typed keys shown at once in the phone's terminal, before the computer
  answers, as mosh does.
- Find with a regular expression, whole words, or case as typed.
- Remembered custom shortcuts in the phone's key row.

### The Apps

- **A Mac's viewer window closed within its first minute keeps no last
  picture of its own** (the viewer on macOS): what it shows stays on the
  GPU, where only its presenter draws it, so the last look the other
  systems take as the window closes (`last_picture.rs`) has nothing to read.
  The card keeps the picture from before.
- Edit a computer's file in place from a Files tab, saved back with a
  check that nobody changed it meanwhile.
- Rebindable viewer shortcuts, and a single release key in place of
  Ctrl+Alt+Shift chords.
- Launch settings per computer: full screen or a window, the decoder,
  which display to open.
- Full screen across every monitor here, the computer's All Monitors
  spread over them, as Windows' own remote desktop offers.
- Ctrl+Alt+Shift chords from a hardware keyboard on an iPad or an Android
  tablet beyond Next Monitor (N) and, on Android, Lock the Mouse (R): Full
  Screen and the Session Bar go to the computer there today.
- A jump between open sessions inside the viewer. (The tray's menu of
  computers is built: [the desktop app](using.md#the-app).)
- A host inspector panel: what the host runs, its settings, its log.
- File transfer progress in the viewer, and a list of recent transfers.
- **Copy for AI for a guest in a browser** ([web](web.md)). The page has
  no such button on its ended and failed views. Its words are
  `pace_cli::for_ai`'s, which read the system and Pace Remote's version and
  are not built for WebAssembly; and its advice (`pace doctor` on the
  computer with the problem) is for someone with Pace Remote installed,
  which a guest in a browser is not. Wanted: a guest's report (what the
  page knows: the browser, the codec, the delay and loss, the last words
  it showed), its words moved where both the apps and the page reach them.
- A richer laptop-pose deck on foldables (iPhone Duo, Android): the keys in
  a darker tray, a row of session buttons above them, and a microphone key,
  shared with the phone's key row. Today's deck works; this is polish.

### Agent Controls

The fleet's job is to make SSH and the screen
easy from every device, and an agent with SSH to a machine can do what
it needs. These extra layers are ideas, not queued work: the vault and
secret providers, a separate broker, SSH certificates, the machine's own
sshd, and a fleet repository of notes about each machine.

### Not Now

Decided by the maintainer, and not in the queue: a web viewer for the owner's own
devices (a guest has one, [web.md](web.md)), a self-hosted
account or sync service, Android sharing its own screen, and HDR.

## Decided Against

- **Taking the computer back at the desk.** The person at the computer and
  the devices connected to it share control by design: the computer's own
  monitors stay on, and its keyboard and mouse keep working, unless
  someone chooses the privacy screen or an added screen as the only one.
  So there is no key chord or sign-in that ends a session from the desk,
  as KDE's and Windows' remote desktops have; the connected sign's
  Disconnect does that while the monitors are on.
- **QUIC 0-RTT on a reconnect.** It would save one round trip of four,
  but a resumed TLS session skips the certificate exchange that decides
  which device is admitted, and what it would carry is not safe to
  replay.
- **A frame's slices sent as they are encoded.** The stream panel ranked
  it last: the decoder waits for the last slice, so it saves at most part
  of the encode time (about 1 ms).
- **A double-click on the picture for full screen.** A double-click on the
  picture is the computer's (it opens a file there), and a double tap is a
  double-click on a phone or tablet: full screen is one press from the
  bar, a tab and its menu instead.
