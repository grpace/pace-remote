# Performance

## For Humans

Remote desktop feels good or bad because of delay: how long after
something changes on the computer you see it on the device in your hand.
This page is the record of that delay, and of what streaming costs the
computer, measured, with the method beside each number. How to read the
numbers:

- **Milliseconds (ms)** are thousandths of a second. A typical screen
  shows 60 pictures a second, one every 17 ms, so a delay under that is
  less than one picture behind.
- **The median (p50)** is the typical case: half of all pictures arrived
  faster.
- **The 99th percentile (p99)** is the bad moment: only 1 picture in 100
  was slower. This is the stutter you notice.
- **Frames a second (fps)** say how smooth motion is, and **megabits a
  second (Mb/s)**, the unit of an internet plan, how much of your
  connection the stream uses.

The same tests are run on Sunshine and Moonlight, a well-known pair of
streaming programs, as a yardstick. Where Pace Remote is slower, the page
says so as plainly as where it is faster. Most runs were on one computer
with an imitated network, which the page marks every time. No number
includes a monitor's own delay, and a real cellular connection has not
been measured. Below the line, [Where It Stands](#where-it-stands) says
in plain words where it wins and where it loses, and
[Beside Sunshine and Moonlight](#beside-sunshine-and-moonlight) has the
tables.

---

For whoever changes the stream: rerun `scripts/measure.sh` before and
after any change to capture, encode, transport, decode or present, with
the two builds in turn, and judge the stream beside Sunshine and Moonlight
with `scripts/versus.sh` ([development.md](development.md#measure)). When
a number here moves, change it here, and say a loss as plainly as a win.
This page holds what stands today; the record of each experiment, kept
or not, is in the repository's history.

Every number is from one Linux development machine (Intel i5-12600K,
NVIDIA RTX 3070) unless it says otherwise, a median over the runs named
beside it. Other work shared the machine, so runs were taken in turn,
build against build or product against product, and only compared
within a round.

## Where It Stands

**Where it wins.**

- **A change on a still screen.** A typed character reaches the client's
  screen in 5 ms at the median against Sunshine with Moonlight's 21 to
  31 ms, because the host captures when the screen changes instead of on
  a 60 Hz clock.
- **Every clean link.** Scrolling 9.6 against 19.6 ms, full-screen motion
  10.1 against 14.2 ms at 1080p60, 8.0 against 14.6 at 120 frames a
  second and 12.7 against 18.3 at 1440p, with p95 and p99 lower as well.
  Its host uses half of Sunshine's CPU or less.
- **The first picture** comes in 0.76 to 0.89 s against 2.3 to 2.5 s.
- **Imperfect paths.** With 1% and 5% loss, 15 ms of jitter, a 20 Mb/s
  link at its limit and an 8 Mb/s link, it is 3 to 6 ms ahead at the
  median and at p95. On the 20 Mb/s link at its limit, 99% of pictures
  show within 48 ms against 93.
- **After an outage.** After a 1 s outage the picture is back in 54 ms
  against 87. With a 150 ms outage every 3 s on a 5 Mb/s link, 99% of
  pictures show within 74 ms against 117, at the same frame rate (55
  pictures a second against 56).
- **A link that drops under it.** From 20 to 5 Mb/s mid-run it kept 59
  frames a second; Sunshine, holding the 20 Mb/s it was asked for, fell
  to 20 in one run and stopped altogether in three others.
- **What streaming costs a game.** With a GPU-heavy game on the host
  (X11, 1080p60), streaming took about 5% of the game's frames where
  Sunshine took 41%; at 1440p both took about 3%, this project with a
  third of Sunshine's host CPU
  ([What Streaming Costs a Game](#what-streaming-costs-a-game)).
- **The computer's own screen through the system service.** Drawn on the
  GPU and read there by NVENC, a 4K screen holds 60 frames a second sent
  to a phone, 120 at 1080p, and 60 at 4K, with a GPU-heavy game running,
  where reading it back held 27 to 32
  ([The System Service's Console on the GPU](#the-system-services-console-on-the-gpu)).
- **Between real machines.** Over home Wi-Fi to a MacBook Pro,
  full-screen motion is on the Mac's screen 17 ms after capture, and a
  click shows in 34 ms. Its 99th percentile, about 107 ms, is the
  Wi-Fi's ([Between Real Machines](#between-real-machines)).

**Where it loses.**

- **A screen in the app's tab** against the same screen in the viewer's
  window: 11.6 against 8.9 ms on a still desktop and 16.1 against 11.9
  on full-screen motion, with 19 to 31% of a core against 5 to 8%. Each
  picture is read back from the GPU and drawn with the rest of the app's
  window ([The App's Tabs](#the-apps-tabs)); it was 52 and 56 ms before
  the app's window stopped waiting for the refresh.
- **The viewer's CPU.** 7 to 13% of a core against Moonlight's 4 to 5%
  across the clean and lossy rows, and 10.2% against 4.4% on full-screen
  motion. The largest part left is the window's present, inside the GPU
  driver. The Mac viewer uses 18 to 26%.
- **Typing over a 2 Mb/s link, at the tail.** 99% of pictures within
  82 ms against 63: the slow link holds the stream to 30 frames a
  second, so a change that follows another waits a frame. Scrolling
  there shows 30 pictures a second against Moonlight's 60.
- **The worst frame at 5% loss.** 79 and 122 ms against 40 and 54 ms in
  two runs on a 20 Mb/s link, with the median and p95 ahead. On a 5 Mb/s
  link the worst frame is level (135 against 138 ms) and p99 ahead (109
  against 125). That is the default preset, which asks for a lost frame
  again; the Games preset now asks for the present instead
  ([finding 20](#findings)), not yet run beside Moonlight.
- **The tail on a clean 5 Mb/s link**, where both clients decode on the
  CPU: 99% of pictures within 63 ms against 58. Drawn in software it is
  level at a light load and ahead under a heavy one.
- **Still text on a slow link** is softer than the link allows: on the
  2 Mb/s link a typed page scores 34.7 dB while using 0.2 Mb/s of the
  1.9 it could. It is ahead of Sunshine with Moonlight there, and behind
  what it could be ([backlog](backlog.md#still-text-slow-link)).
- **The first pictures of a session.** A GPU decoder makes its session
  at the first keyframe (15 to 55 ms); a stream's first pictures are
  decoded in software meanwhile, up to 1920x1200.
- **The Mac viewer's decode**, 2.5 to 3.0 ms at the median at 1080p with
  a 99th percentile of 15 to 17 ms, where the Linux viewer's Vulkan
  decode takes 0.3 ms.
- **A game at 120 frames a second through the system service** loses
  about a fifth of its own frames on the RTX 3070 (a tenth or less at 60),
  the encoder and the drawing taking turns with it on the GPU.
- **What this machine cannot show.** The comparison is one computer with
  an imitated network and no monitor
  ([What It Cannot See](#what-it-cannot-see)).

## Beside Sunshine and Moonlight

Sunshine (a host) with Moonlight (a client) is the open-source standard
for low-latency streaming of your own computer, and good software: it is
what anyone will compare this project to. This section measures both the
same way, on one machine. It is a comparison with an imitated network,
not a verdict: no monitor and no second computer were involved
([What It Cannot See](#what-it-cannot-see)).

**The method, in a paragraph.** Both products stream the same host
display (a throwaway `Xvnc`, 1920x1080 unless said) showing the same
reproducible content (`pace-scene`: text typed into a still page, a page
scrolling at 240 pixels a second, or a detailed picture panning so every
pixel changes every frame), with `pace-beacon`'s timecode in its corner,
redrawn four times a frame (20 times a second on the typing page, so the
desktop stays still). The host and the client each run in a network
namespace of their own, joined only by `pace-relay --between`, which
carries every packet of either product (TCP, UDP and ICMP alike) through
the same shaped link. The client draws on its own display, and
`pace-scope` reads the timecode off that display from outside the
viewer, about every half millisecond: latency is the moment a timecode
appeared on the client's display less the moment it was drawn on the
host's, both on this machine's one clock. The two products run
alternately, three times each, 20 seconds each, the window opening three
seconds after the first picture; each number below is the median of the
three runs, with their range in brackets where they differed. Everything
is reproducible with `scripts/versus.sh`
([development.md](development.md#beside-sunshine-and-moonlight)).

**Other work shared the machine,** so every run waited for a quiet moment
(a load average under 4.5), a pair of runs that met a load spike anyway
(over 6 at its start or end) was run again, and the load average is
beside every number: no run kept here saw more than 5.7. Load hurts
Sunshine with Moonlight more than this project (their 5 Mb/s median read
53 ms under a load of 20 and 44.6 ms without), which is why a loaded run
is not kept.

**The client's display** is GPU-backed: a rootful Xwayland on a private,
headless KWin, drawn by the RTX 3070, so each client takes its own
hardware path to the screen (Moonlight's default on an NVIDIA GPU, VDPAU,
presents nothing on a virtual X server with no GPU behind it). The
instrument reads Xwayland's own picture, before KWin composites it to its
output; KWin's output refreshes at 60 Hz, or 120 Hz for the 120 fps runs.

**The instrument's resolution and error.** Grabs came every 0.56 ms at
the median in every run (the p99 gap was 0.6 to 3.1 ms; the worst single
gaps, 26 to 73 ms, were the machine not scheduling it), so a picture is
seen up to one grab late, and a frame's own timecode is up to a quarter
frame old when the host captures it (the same for both). The timecode
has millisecond resolution. Through the link with no shaping, a ping
crossed in 0.15 ms and a UDP probe's one-way p99 was 3.9 ms at 50 Mb/s:
the link's own scheduling, the same for both. The shaping was checked
with a plain probe before it was trusted: 5 and 20 Mb/s limits delivered
5.0 and 20.0 Mb/s at the IP level, 20 ms each way read 20.2 ms, 5% loss
read 5.8%. **The link's return after an outage** is timed from
the relay's own log line.

### Versions and Settings

| | Sunshine and Moonlight | This project |
|---|---|---|
| Version | Sunshine 2026.914.233613 (`Sunshine_2026.914.233613_x86_64.AppImage`, SHA-256 `6f80297a…6846`, from the project's GitHub releases); Moonlight 6.2.0 (`Moonlight-6.2.0-x86_64.AppImage`, SHA-256 `787b0dcb…2437`). Both unpacked for one user, never installed (`scripts/versus-get.sh`) | `pace-host` and `pace-viewer` built from source in November 2026; [Later Comparisons](#later-comparisons) are from newer builds |
| Capture | X11 (`capture = x11`; KMS capture needs `cap_sys_admin`) | X11 MIT-SHM, the changed region |
| Encoder | NVENC, HEVC, Sunshine's defaults: preset P1, two-pass at quarter resolution, no spatial AQ, single-frame VBV, CBR at what Moonlight asks for | NVENC, HEVC, preset P1, two-pass at quarter resolution as the preset has it (at full resolution in 4:4:4), ultra-low-latency tuning, single-frame VBV, CBR; the rate controller adapts below the 20 Mb/s cap |
| Loss recovery | Sunshine's default 20% FEC; reference-frame invalidation | 15% parity (the controller moves it), resends, keyframe as a last resort |
| Encryption | Sunshine's default on a local network (`lan_encryption_mode = 0`): video and audio not encrypted. The lab's private addresses count as local. Its fastest setting | Every stream encrypted (QUIC, TLS 1.3), always |
| Client | `moonlight stream … --resolution 1920x1080 --fps 60 --bitrate 20000 --video-codec HEVC --video-decoder auto --no-vsync --no-frame-pacing --display-mode borderless --no-game-optimization --no-hdr --no-yuv444` (full screen needs a window manager the lab lacks; borderless fills the display the same). It decoded and presented with VDPAU on the NVIDIA GPU | `pace open … --fps 60 --bitrate 20000 --window 1920x1080 --decoder auto`: Vulkan Video decode, drawn by SDL's Vulkan renderer on the decoder's device without leaving the GPU, V-Sync off |
| On slow links | `--bitrate 4000` on the 5 Mb/s link and `--bitrate 1600` on the 2 Mb/s link: Sunshine holds what it is asked for, so an informed user sets it under the link's rate. Left at 20000 where the link drops during the run, as an uninformed one would | The same settings on every link: the rate controller finds the link |
| Sound, input | Off. Input stayed off because Sunshine's virtual devices (`/dev/uinput`) would have reached the live desktop, so Moonlight has no click number | Off, and clicks through the viewer for the click number |
| Network exposure | Bound to the lab's address inside its own network namespace; UPnP off; mDNS impossible (no D-Bus in the lab); a random web login nobody is told. Checked from outside the lab while Sunshine ran: nothing listening on its ports, its address not reachable | The same namespace |

### The Table

Two runs each for the clean and lossy rows, one for the slow-link rows;
the outage, changing-link and quality tables below are three runs each.

| Scenario | | Load | Screen to screen p50 | p95 | p99 | Worst | Pictures a second | First picture, s | Mb/s | Host CPU % | Client CPU % |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Typing on a still page, 1080p60, clean (clicks on) | This project | 1.4 (1.1 to 1.7) | 5.3 | 9.8 (6.6 to 13.1) | 21.8 (21.4 to 22.1) | 28 | 30.6 (30.4 to 30.9) | 0.8 | 3.5 (3.5 to 3.6) | 7 | 9 (8 to 9) |
|  | Sunshine + Moonlight | 1.2 (1.0 to 1.5) | 26.2 (21.0 to 31.4) | 33.3 (27.9 to 38.7) | 33.8 (28.3 to 39.2) | 42 (30 to 55) | 25.2 (25.0 to 25.5) | 2.4 (2.3 to 2.5) | 4.1 | 24 (23 to 24) | 4 (3 to 4) |
| Scrolling text, 1080p60, clean | This project | 1.2 (1.0 to 1.5) | 9.6 (9.5 to 9.6) | 11.8 (11.7 to 11.8) | 12.4 (12.3 to 12.4) | 22 (21 to 24) | 60.0 | 0.8 | 2.5 | 10 | 10 |
|  | Sunshine + Moonlight | 1.4 (1.3 to 1.4) | 19.6 (13.8 to 25.3) | 22.2 (16.1 to 28.3) | 23.2 (17.4 to 29.0) | 27 (24 to 30) | 60.0 | 2.5 (2.5 to 2.6) | 2.8 | 26 (25 to 26) | 4 |
| Full-screen motion, 1080p60, clean | This project | 1.7 | 10.1 (9.8 to 10.3) | 12.5 (12.4 to 12.6) | 12.9 (12.8 to 13.1) | 20 (16 to 25) | 60.0 | 0.8 | 20.3 | 13 (12 to 13) | 13 (12 to 14) |
|  | Sunshine + Moonlight | 1.8 (1.7 to 1.9) | 14.2 (14.2 to 14.3) | 21.3 (16.5 to 26.1) | 23.0 (17.3 to 28.6) | 30 (29 to 30) | 60.0 | 2.5 (2.4 to 2.5) | 19.1 | 25 | 5 |
| Full-screen motion, 1080p120, clean | This project | 1.5 (1.4 to 1.6) | 8.0 (7.9 to 8.1) | 9.9 (9.8 to 9.9) | 10.8 (10.7 to 10.8) | 22 (20 to 24) | 119.9 | 0.8 | 20.9 | 18 (17 to 19) | 17 (16 to 19) |
|  | Sunshine + Moonlight | 1.8 (1.7 to 1.9) | 14.6 (13.7 to 15.4) | 18.4 (18.2 to 18.5) | 19.5 (19.4 to 19.6) | 30 (29 to 31) | 119.8 | 2.5 | 19.8 | 42 (40 to 43) | 7 |
| Full-screen motion, 1440p60, clean | This project | 1.4 (1.4 to 1.5) | 12.7 (12.4 to 12.9) | 15.5 | 16.5 | 31 (29 to 33) | 59.9 | 0.9 (0.8 to 0.9) | 19.5 | 12 | 11 |
|  | Sunshine + Moonlight | 1.6 (1.3 to 1.8) | 18.3 (18.1 to 18.5) | 22.9 (22.0 to 23.8) | 25.0 (24.1 to 25.8) | 42 (34 to 50) | 59.9 | 2.5 (2.4 to 2.6) | 17.9 | 33 (32 to 34) | 5 (4 to 5) |
| Motion, 40 ms round trip, 1% loss | This project | 1.6 (1.6 to 1.7) | 30.2 (30.0 to 30.4) | 32.8 (32.6 to 32.9) | 33.6 | 46 (41 to 52) | 60.0 | 1.0 | 20.0 | 13 (12 to 13) | 15 (14 to 15) |
|  | Sunshine + Moonlight | 1.6 (1.5 to 1.6) | 33.8 | 37.0 (36.8 to 37.1) | 38.3 (38.0 to 38.6) | 43 (40 to 45) | 60.0 | 3.8 (3.6 to 4.0) | 18.9 | 23 | 4 |
| Motion, 40 ms round trip, 5% loss | This project | 1.5 (1.5 to 1.6) | 30.4 (29.9 to 31.0) | 33.4 (33.2 to 33.5) | 38.1 (34.9 to 41.4) | 100 (79 to 122) | 60.0 | 1.0 | 19.1 | 12 (10 to 13) | 16 (13 to 18) |
|  | Sunshine + Moonlight | 1.4 (1.3 to 1.4) | 34.1 (34.0 to 34.2) | 36.8 (36.8 to 36.9) | 37.5 (37.5 to 37.6) | 47 (40 to 54) | 59.7 (59.6 to 59.8) | 5.0 (4.2 to 5.9) | 18.2 | 24 | 5 |
| Motion, 40 ms round trip, 15 ms jitter | This project | 1.3 (1.1 to 1.4) | 44.5 (44.1 to 44.8) | 47.5 (47.4 to 47.7) | 49.0 (48.8 to 49.1) | 66 (59 to 72) | 60.0 | 1.0 | 20.3 | 13 (12 to 14) | 14 (13 to 15) |
|  | Sunshine + Moonlight | 1.5 (1.4 to 1.6) | 47.1 (45.3 to 49.0) | 49.5 (47.4 to 51.7) | 50.8 (48.1 to 53.4) | 61 (58 to 65) | 60.0 | 4.1 (4.1 to 4.2) | 19.1 | 21 (14 to 27) | 4 (2 to 5) |
| Motion, 20 Mb/s, 40 ms round trip | This project | 2.3 (1.5 to 3.1) | 42.0 (41.1 to 42.8) | 44.0 (43.1 to 45.0) | 44.6 (43.6 to 45.6) | 57 (54 to 60) | 60.0 | 1.0 | 18.6 | 14 (10 to 18) | 17 (12 to 22) |
|  | Sunshine + Moonlight | 3.3 (1.9 to 4.7) | 45.6 (43.9 to 47.3) | 48.0 (46.1 to 49.9) | 49.0 (46.9 to 51.0) | 51 (49 to 54) | 60.0 | 3.5 (3.5 to 3.6) | 19.1 | 20 (14 to 26) | 6 (4 to 7) |
| Motion, 5 Mb/s, 40 ms round trip (Moonlight at 4 Mb/s), one run | This project | 2.2 | 42.0 | 47.5 | 54.5 | 59 | 60.0 | 0.9 | 4.7 | 13 | 14 |
|  | Sunshine + Moonlight | 2.0 | 44.4 | 47.2 | 49.0 | 71 | 60.0 | 3.6 | 4.1 | 26 | 5 |
| Scrolling text, 8 Mb/s, 30 ms round trip (Moonlight at 7 Mb/s), one run | This project | 1.7 | 25.7 | 28.8 | 29.9 | 34 | 60.0 | 1.0 | 1.3 | 9 | 10 |
|  | Sunshine + Moonlight | 1.7 | 31.2 | 33.9 | 35.2 | 44 | 60.0 | 3.3 | 2.0 | 25 | 4 |
| Typing, 2 Mb/s, 40 ms round trip (Moonlight at 1.6 Mb/s), one run | This project | 2.2 | 34.2 | 56.1 | 59.2 | 76 | 23.3 | 1.0 | 0.2 | 3 | 5 |
|  | Sunshine + Moonlight | 1.7 | 43.1 | 52.0 | 53.0 | 54 | 24.5 | 3.5 | 1.5 | 24 | 4 |
| Scrolling text, 2 Mb/s, 40 ms round trip (Moonlight at 1.6 Mb/s), one run | This project | 1.4 | 35.8 | 42.7 | 44.7 | 48 | 30.0 | 1.0 | 0.6 | 5 | 7 |
|  | Sunshine + Moonlight | 1.3 | 39.1 | 44.6 | 45.7 | 48 | 60.0 | 3.6 | 1.7 | 25 | 4 |

*Load* is the load average when the client started. *Screen to screen* is from the timecode drawn on the host's display to the same timecode on the client's, in milliseconds; *Pictures a second* counts new pictures on the client's display (on the typing page the screen changes 20 to 30 times a second). *First picture* is from starting the client to its first picture, pairing done before. *Mb/s* is what crossed the link toward the client, headers included.

**After an outage** (40 ms round trip): the time from the link's return,
by the relay's own log, to the first picture drawn after it on the
client's display.

| Outage | | Load | Back after the link returned, ms | Screen to screen p50 outside the outage |
|---|---|---|---|---|
| 1 s | This project | 1.4 (1.2 to 1.6) | 63 (58 to 65) | 30.0 (29.9 to 30.1) |
|  | Sunshine + Moonlight | 1.3 (1.3 to 1.5) | 88 (79 to 94) | 34.4 (34.1 to 34.5) |
| 5 s | This project | 1.5 (1.5 to 1.9) | 67 (56 to 67) | 29.6 (29.5 to 30.0) |
|  | Sunshine + Moonlight | 1.6 (1.4 to 1.6) | 82 (81 to 86) | 34.5 (34.3 to 34.7) |

**A link that changes during the run** (full-screen motion, 40 ms round
trip, 30 s, both products left at their 20 Mb/s setting, as someone who
does not know the link is about to change would have them):

| The link | | Load | Before the change, p50 / p95 | From 2 s after it to the end: p50 / p95 | Pictures a second then | Worst picture after the change |
|---|---|---|---|---|---|---|
| 20 Mb/s, then 5 Mb/s from the tenth second | This project | 2.9 (2.1 to 4.1) | 43.1 / 45.5 ms | 42.1 / 47.3 ms | 60.0 | 225 ms (224 to 306) |
|  | Sunshine + Moonlight | 2.4 (1.8 to 4.2) | 47.8 / 51.4 ms | no new picture | 0 | 220 ms (219 to 233), then none |
| 5 Mb/s, then 20 Mb/s from the twelfth second | This project | 2.0 (1.8 to 2.0) | 42.0 / 45.6 ms over the whole run | the new rate in use 1.3 s after the change (1.25 to 1.31) | 60.0 | |

Sunshine goes on sending the 20 Mb/s Moonlight asked for into the 5 Mb/s
link, three quarters of it is lost, and no frame can be rebuilt: the
picture on the client's display stopped changing within two seconds in
all three runs and stayed so for the 18 s that were left. Moonlight's
remedy is its bitrate setting, which the person has to lower; whether the
picture returns if the link does was not run. This project's worst
picture after the drop was 225 ms late, while the queue that had built at
the old rate drained, and from two seconds on it ran at 60 pictures a
second and 42 ms. The second row was run with this project only:
Sunshine's bitrate does not change, so there is nothing to time.

**Picture quality** (frames grabbed off the client's display every 400 ms
and scored against the exact frame the host showed, the two strips at
the top left out; SSIM, PSNR and VMAF with ffmpeg's `ssim`, `psnr` and
`libvmaf`):

| Content and link | | Load | Mb/s on the wire | SSIM | PSNR, dB | VMAF |
|---|---|---|---|---|---|---|
| Full-screen motion, clean, both at 20 Mb/s | This project | 3.0 (2.4 to 3.9) | 20.2 | 0.857 (0.852 to 0.859) | 28.2 (27.8 to 28.2) | 93.5 (91.5 to 93.6) |
|  | Sunshine + Moonlight | 2.1 (2.0 to 2.7) | 19.1 | 0.862 (0.861 to 0.862) | 28.2 | 93.1 (92.9 to 93.3) |
| Full-screen motion, 5 Mb/s, 40 ms (Moonlight at 4 Mb/s) | This project | 3.0 (2.4 to 4.0) | 4.7 | 0.749 | 24.3 | 69.7 (69.6 to 69.9) |
|  | Sunshine + Moonlight | 3.0 (2.1 to 3.5) | 4.1 | 0.722 | 23.6 | 61.0 |
| Typing, clean | This project | 3.0 (2.0 to 5.4) | 3.5 | 0.997 | 49.0 | 98.3 |
|  | Sunshine + Moonlight | 2.8 (2.4 to 4.2) | 4.1 | 0.997 | 29.9 | 88.5 |
| Typing, 2 Mb/s, 40 ms (Moonlight at 1.6 Mb/s) | This project | 1.6 (1.2 to 1.9) | 0.2 | 0.994 | 34.7 (34.5 to 34.7) | 95.3 (95.1 to 95.6) |
|  | Sunshine + Moonlight | 1.4 (1.1 to 1.5) | 1.5 | 0.988 | 29.6 | 78.9 (78.8 to 79.4) |
| Scrolling text, 2 Mb/s, 40 ms (Moonlight at 1.6 Mb/s) | This project | 1.8 (1.2 to 1.8) | 0.6 | 0.994 | 34.4 | 98.2 (98.1 to 98.6) |
|  | Sunshine + Moonlight | 1.7 (1.4 to 2.6) | 1.7 | 0.990 | 29.7 | 88.8 (88.6 to 89.0) |

On full-screen motion at 20 Mb/s the two are level on VMAF and PSNR, and
Sunshine with Moonlight's SSIM is a little higher (0.862 against 0.857);
both encode at NVENC's preset P1, for which this project gave up about
three VMAF points against P3 ([finding 3](#findings)). On the 5 Mb/s
link this project's picture scores higher, but it also sends 15% more: its rate controller found 4.7 Mb/s where Moonlight was
set to 4. **A caution about the typing page on a clean link:** the two
score the same SSIM (0.997), which measures structure, yet Moonlight's
PSNR is 30 dB against 49. On a still page with equal SSIM that points to
a uniform difference in level or color in how Moonlight's VDPAU path
puts the picture on this display, not to soft text; it was not chased,
and its 30 dB on the other pages may hold the same offset. On the
2 Mb/s link the SSIM differs as well (0.994 against 0.988 and 0.990), at
a tenth and a third of the bits.

**Clicks** (this project only): a click injected at the client's
display (XTest) to the first picture showing the beacon's reaction:
6.0 ms at the median and 16.6 ms (9.5 to 17.8) at p95, on the typing
page.

**Cost.** Moonlight's client used 4 to 7% of a core and this project's 5
to 20%, most on a link at its limit; the decoder was busy 3 to 6% of the
GPU for this project and 13 to 25% for Moonlight (`nvidia-smi pmon`).
Sunshine's host used 24 to 42% of a core and this project's 3 to 20%.
NVENC was busy the same for both (7 to 9% at 1080p60, 15% at 1440p, 18%
at 120 fps); on the 2 Mb/s typing page this project's was busy half as
long (3.6 against 7.5%), since it encodes when the screen changes and
Sunshine 60 times a second.

**After a 1 s outage**, run again later (40 ms round trip, one run each,
load 1.9): a fresh picture 54 ms after the link returned (by the relay's
log) against 87 ms; 29.7 against 34.5 ms at the median outside the
outage.

**A link that drops from 20 to 5 Mb/s ten seconds in**, run again later
(30 s, both left at 20 Mb/s, one run each, load 1.5 and 1.7): this project showed 58.9
pictures a second over the run, its worst picture 222 ms late while the
old queue drained (p99 107 ms); Sunshine with Moonlight showed 20.4
pictures a second over the run, its worst 228 ms, its median 47.9 ms
against 42.0. In the three runs of the table above its picture stopped
altogether; in this one it went on at a third of the rate.

**Drawing straight from the GPU, the viewer's own report** (the same
clean runs, this project only; capture to presented, which stops at the
present call, so it is shorter than screen to screen above by the wait
for capture): typing 4.2 ms, scrolling 7.6, motion 8.3 (7.8 to 8.9) at
1080p60, 6.6 at 120 frames a second and 10.4 at 1440p. Decode 0.3 to
0.4 ms and present 1.1 to 1.6 ms in every run, every picture drawn from
the GPU (`frames_from_gpu` equal to the frames presented).

### Later Comparisons

Sets after the tables above, each run the same way with the two products
in turn. On the 5 Mb/s rows both clients decode on the CPU and draw on
Xvnc; the others decode and draw on the GPU.

| Scenario | This project | Sunshine + Moonlight |
|---|---|---|
| The first picture, from starting the client | 0.76 to 0.89 s | 2.3 to 2.5 s |
| A 150 ms outage every 3 s, 5 Mb/s: p99; pictures a second | 74 ms; 55 | 117 ms; 56 |
| After a 1 s outage in H.264: the picture back | 86 ms | 80 to 95 ms |
| 5% loss, 5 Mb/s: p99; worst frame | 109 ms; 135 ms | 125 ms; 138 ms |
| Motion on a 20 Mb/s link at its limit: p99 | 48 ms | 93 ms |
| Typing, 2 Mb/s: p99 | 82 ms | 63 ms |
| Motion on a clean 5 Mb/s link: p99 | 63 ms | 58 ms |
| The same, the viewer drawn in software, under a heavy load: p99; client CPU | 65 ms; 1.9 cores | 77 ms; 1.5 to 3.4 cores |
| The same at a light load: p99; client CPU | 52 and 55 ms; 1.5 to 1.6 cores | 61 and 51 ms; 1.4 cores |
| The viewer's CPU, H.264, typing; motion; 5% loss (% of a core) | 7.3; 11.1; 12.6 | 4.2; 4.4; 3.8 |
| The viewer's CPU on full-screen motion, HEVC (% of a core) | 10.2 | 4.4 |

### What Streaming Costs a Game

A GPU-heavy game's own frame rate and frame times, alone and while it is
streamed, with Sunshine streaming the same game to Moonlight on the same
path (`scripts/versus.sh --scene game`). The game is Unigine Heaven 4.0
at High quality, 1920x1080 with 2x anti-aliasing, as many frames as the
GPU makes. Both products read the screen with MIT-SHM from the same X
server and encode HEVC with NVENC. Three rounds at loads of 10 to 26;
the median, with the range in brackets:

| | Game alone | This project | Sunshine + Moonlight |
|---|---|---|---|
| Game frames a second | 175.6 (169.7 to 189.0) | 161.5 (97.6 to 185.9), -4.8% | 112.0 (85.4 to 134.1), -40.7% |
| Frame time p50 / p99, ms | 5.23 / 13.61 | 5.58 / 15.71 | 8.21 / 22.13 |
| Worst frame, ms | 26.0 | 30.6 | 42.8 |
| 1% low, frames a second | 63.7 | 55.7 | 38.2 |
| Host CPU, % of a core | | 8 | 25 (24 to 25) |
| X server's CPU | 9 | 22 | 24 |
| GPU's 3D engine busy | 100% | 97% | 67% |
| PCIe into / out of the GPU, MB/s | 628 / 83 | 978 / 643 | 1040 / 694 |
| NVENC busy | 0% | 11% | 10% |
| Host's GPU memory, MB | | 256 | 232 |
| Screen to screen p50 / p99, ms | | 56.8 / 108.7 | 80.2 / 129.1 |

Round by round against the game alone, this project took 4.8%, 44.4%
(a round that shared the machine with another build) and 1.6% of the
game's frames, and Sunshine 21.0%, 51.4% and 40.7%. At 1440p both took
about 3%, this project with a third of Sunshine's host CPU. On KDE
Plasma's Wayland the picture stays on the GPU from KWin to the encoder
(DMA-BUFs), which took 1.1 GB/s of PCIe traffic and 8 points of the
host's CPU away; the game's own frame rate did not move with it. Not
measured: 120 frames a second, a game held at a frame rate, a CPU-bound
game, and a viewer on another machine.

### What It Cannot See

- **A real monitor.** Both numbers stop where the client's picture lands
  in an X server's framebuffer. A monitor adds its refresh wait (both
  clients ran with V-Sync off) and its panel's response, the same for
  both, and a real NVIDIA X server presents differently from Xwayland.
- **A second machine and a real network.** One computer runs both ends,
  so the host's and the client's work compete for the same CPU and GPU,
  and the network is `pace-relay`'s model: its jitter keeps packets in
  order, as a real link usually but not always does, and its rate limit
  serves packets strictly one after another, which is the kindest link
  there is for reading a path's rate off a frame's packets.
- **Other GPUs and capture methods.** NVIDIA only; Sunshine's KMS and
  NvFBC capture, faster than X11 capture where they work, were not
  available without root. AMD and Intel viewers would decode through
  VA-API or Mesa's Vulkan Video, neither measured.
- **Moonlight's click to display**, and sound on either side.
- **Other platforms.** Windows and Mac hosts and viewers and the phone
  apps speak the same protocol and share the controller, but none was
  part of this measurement.

## Trackpad Motion

The cursor is drawn on the viewing device. A smooth video stream can
still have uneven pointer movement. To isolate that effect, replay the
touch and display times of a [phone trace](phone-apps.md#checking-trackpad-motion)
through `TouchGestures` and `trackpad::Path`, with no network or monitor
edges. A trace records the last location in each delivery.

In a replay of 18 swipes from a 120 Hz iPhone, the median time from
finger down to the first frame with movement fell from 67 to 59 ms
between 0.1.5 and the 0.1.6 beta. The mean distance between the drawn
cursor and the last position sent during motion fell from 5.6 to 4.0
points. Both builds reached the endpoint a median 30 ms after the last
sample and emitted identical input actions.

For a steady swipe, keep those delivery times and substitute motion at
250 points per second. Split at gaps over 19 ms and skip the first
140 ms of each stretch so the finger is up to speed. Of 1,568 frame
intervals, 39 in 0.1.5 and 5 in the beta moved over 25% faster or slower
than expected. The tradeoff in that steady motion was about 1 ms more
delay behind the newest sample. These are calculated frames. A phone
beside its host is still needed to judge what reaches the screen.

A separate six-second software loopback smoke run presented 330 frames
at load 14.67 and 332 at load 21.63 respectively. It checks the stream
and does not measure the local pointer.

## Between Real Machines

Every figure here crossed a real network between two computers: a Linux
desktop (Intel i5-12600K, NVIDIA RTX 3070) and a 14-inch MacBook Pro (M1
Pro), both on home Wi-Fi. No run yet on a wired network between two
machines, or on cellular.

| Run | Capture to presented p50 / p99 | Other |
|---|---|---|
| Linux host (NVENC HEVC, 1080p, a panning picture) to the Mac viewer, by the local network's addresses, 20 s, the median of three runs with both machines busy | 13.5 ms to presented; on screen 17.4 / 107 ms, 54.6 pictures a second shown | Decode 3.0 ms (p99 15.0); a typed page on screen 17.1 / 103 ms |
| The same pair through the tailnet, the viewer reading the beacon off each picture, one run per page | Motion 20.9 / 119 ms; typing 19.5 / 107 ms | Screen to presented 23 / 122 ms and 20 / 112 ms; a click shown 33.5 and 28.1 ms later |
| Mac host (full 3456x2234) to the Linux viewer, the Mac's desktop and typing, 120 s | 61.8 / 189 ms at 34.1 fps | The Mac's encoder is most of it (host p50 24.8 ms) |
| Mac host fitted to a 1920x1080 viewer, a moving window, 25 s | p50 35 to 46 ms, at 46 to 52 fps | |

## One Machine Over Loopback

A baseline, not the experience: the host and the viewer on the same
computer over loopback, the viewer drawing off screen. It shows what
capture, encode, decode and presenting cost, and is what
`scripts/measure.sh` checks a change against. NVENC HEVC 4:2:0 at preset
P1, the viewer copying each picture into system memory; three runs of
15 s a row, the median with the range in brackets, in milliseconds:

| Scenario | Load | Rate | Capture to presented, p50 | p99 | Max | Screen to presented (beacon), p50 / p99 | Click to display, p50 | Host / network / decode / present, p50 |
|---|---|---|---|---|---|---|---|---|
| Desktop changing constantly, 60 fps cap | 3.9 (3.1 to 4.1) | 59.6 fps | 5.7 (5.4 to 5.8) | 7.6 (7.4 to 7.7) | 8.9 (8.6 to 10.4) | 8 / 10 | 12.4 (12.3 to 13.1) | 2.0 / 0.3 / 2.5 / 0.7 |
| Desktop changing constantly, 120 fps cap | 2.9 (2.5 to 3.4) | 119.3 fps | 5.4 (5.4 to 5.5) | 7.5 (7.5 to 7.8) | 9.3 (9.0 to 9.9) | 7 / 10 | 11.2 (8.9 to 11.9) | 2.0 / 0.3 / 2.4 / 0.7 |
| Idle desktop, one change every 500 ms | 2.4 (2.2 to 2.6) | 10.5 fps | 6.0 (5.9 to 6.5) | 7.7 (7.5 to 8.9) | 9.5 (8.9 to 9.6) | 7 / 9 | 7.4 (7.2 to 7.8) | 2.1 / 0.3 / 2.7 / 0.8 |
| Full-screen 60 fps motion, 60 fps cap | 2.0 (1.9 to 4.8) | 59.5 fps, 13.9 Mb/s | 9.8 (7.9 to 10.1) | 20.4 (19.3 to 20.5) | 24.9 (24.1 to 25.6) | 12 / 23 | 22.8 (16.3 to 23.7) | 4.1 / 1.1 / 3.3 / 1.0 |

Drawing straight from the GPU, as the viewer does for a person where its
decoder allows, capture to presented is 4.2 ms on a typed page, 7.6 on
scrolling text, 8.3 on full-screen motion at 1080p60, 6.6 at 120 frames
a second and 10.4 at 1440p, with decode at 0.3 to 0.4 ms.

### A Mac's Media Engine

VideoToolbox, a Mac's hardware encoder, does not run as fast as it can. It
sets its speed by what it is told of the video, and not by how busy it is.
On an M1 Pro (macOS 27.0.1), HEVC with low-latency rate control, 1776x1152,
one frame at a time:

- For as many frames as three seconds of the expected frame rate have, a
  frame takes 12 ms. From the next one on it takes 23, for good: told to
  expect 60 frames a second it slows down at frame 181, 120 at 361, 240 at
  721. The expected rate, the bitrate and the real-time hint set again
  change nothing; only another session does.
- With the frames' time stamps under some 40 a second it takes 20 to 24 ms
  from the start. Stamped closer together than they come, the same frames
  take 12.
- At 3456x2234 a frame takes 28 ms either way.

So a Mac host made 43 frames a second at most a few seconds into every
session, and its steering, which took a resting engine's 23 ms for all it
could do, asked it for 37 and then had no reason to ask for more. For HEVC of
up to 2.2 megapixels the encoder is now told to expect 6,000 frames a second,
its stamps run twice as fast as real time with the bitrate to match, and
another session takes over before the first slows down
(`encode/videotoolbox.rs`); and the steering counts only frames that follow
each other closely (`rate/host.rs`).

The real host on a stand-in screen (`PACE_TEST_CONSOLE`), HEVC at 1776x1152
and 120 frames a second asked, a pointer moved in strokes, 9 s, 0.1.7 and
this in turn, the Mac at a load of 2 to 4:

| Round | Encode p50 / p90, 0.1.7 | Now | Frame rate asked at the end, 0.1.7 | Now |
|---|---|---|---|---|
| 1 | 24.4 / 25.2 ms | 12.7 / 14.2 ms | 36 | 120 |
| 2 | 13.6 / 14.7 ms | 13.4 / 14.5 ms | 52 | 120 |
| 3 | 24.4 / 25.1 ms | 13.2 / 14.2 ms | 37 | 120 |

A picture changing 60 times a second came at 55 frames a second against 43
to 47 (two rounds of 11 s), and one changing 120 times at 75 against 43 to
48. H.264 keeps the engine's own pace: its levels leave room for a few
seconds more, no longer. None of this was read off a real screen: this
computer's Screen Recording permission was not given to the programs that
ran it.

**Tried and not kept.**

- *Stamps eight times as fast*, which holds the engine up longer by itself.
  The rate control saves up what a still screen leaves for a second of the
  time it is told: when the screen began to move it sent 8.5 Mb/s of a
  4 Mb/s target for 1.4 s, and took over 1.5 s to follow a cut from 20 to
  4 Mb/s, against 0.2. At twice it does neither.
- *Encoding the still picture again to keep the engine awake.* It is not
  work that wakes it.
- *Two frames in the encoder at once.* 119 frames a second, each 5 ms later.

Apple's decoder has no such habit: 2.3 to 2.8 ms a 1080p frame at 60 and 120
a second whatever the stamps, 4.3 to 5.0 at 20. Nor has NVENC: 2.2 ms with the
screen changing 15, 30 or 120 times a second.

**What is left** is the conversion to YUV, about 4 of the 12 ms, which the
capture could do as it scales ([backlog](backlog.md#mac-yuv)).

### Changing the Stream Mid-Session

What a change costs the picture, on the stand-in fleet (X11 on Xvnc, NVENC
HEVC, loopback), each build in turn against the same host and display
(the build before these changes, `88711afa`, against this one, 2026-12-15,
load 13 to 34 from other work on the machine). The longest wait for a frame is read from the
viewer's own frame trace or the probe's arrivals, against a screen that
changes 60 times a second:

| Change | Before | Now | How |
|---|---|---|---|
| A picture preset (Work and Sharp Text in turn), longest wait for a frame | 67 to 84 ms, a reconnect: the computer saw the device leave and come back | 26 to 35 ms, no reconnect: the frame interval's own jitter | 8 changes each, `pace-client`'s probe example |
| Another monitor of the same size, longest wait for a frame | 160 to 216 ms (median 172), NVENC opened again | 28 to 39 ms (median 34), the encoder goes on | 6 switches each, `pace open` with `PACE_VIEW_FRAME_TRACE` |
| The system service's picture at another size for the network, longest wait between two frames of the host's | 271 to 1097 ms (6 changes), NVENC opened again in place | 11 to 58 ms (8 changes), opened beside | 2026-12-21, load 37 to 75; `PACE_TEST_CONSOLE=2560x1440@120`, `scripts/measure.sh --fps 120 --picture games`, a link stepped from 60 to 2.2 Mb/s and back. Opening beside took 548 to 801 ms, the stream going on; the change itself 2 to 4 |
| A tab hidden behind the Fleet page: app / host CPU, % of a core | 220 / 4 with it in front; the stream went on behind | 9 / 0 hidden, sent nothing | the app at 1300x885 on llvmpipe |
| The hidden tab shown again: the host told / first frame | (never stopped) | 9 ms after the click / 21 to 26 ms after the word | host log, probe |
| A viewer window started to its first picture | 1.70 to 3.43 s (1.67 to 3.20 before connecting) | 0.45 to 1.41 s (0.43 to 1.36 before connecting) | 3 opens each, `pace open studio` |
| A click on a card to the tab's first picture | 2.04 to 2.19 s | 0.04 to 1.61 s, as the decoder, the host's kept picture and the load allowed | 3 to 6 opens each |

Where the time went in a first open: every program that had only just
begun listening to the local network waited up to 1.2 s for an answer
from it, even with the computer's address in hand (`pace_client`'s
`ways`). Now the app and the viewer listen from their start and a session
with a place to go waits 0.3 s at most.

The steady stream did not change: `scripts/measure.sh --motion` in three
pairs at load 22 to 31 gave capture to presented 10.2 ms at the median
of the runs' medians (7.7 to 11.5) against 9.3 (8.0 to 13.0) before, and
p99 41 (27 to 46) against 81 (32 to 144), both within what the load moves
them by. No `scripts/versus.sh` comparison was run for this: nothing on
the path a frame takes changed.

### Bits for Motion

What the ceiling on the bitrate is worked out from (`Motion::enough_kbps`),
measured 2026-12-21 on an RTX 3070 at the settings the host opens NVENC
with (P1, ultra-low latency, CBR, one frame's VBV, a quarter-size first
pass), through FFmpeg so that every row encodes the same frames. The
pictures are a game's own: Unigine Heaven, recorded without loss in the lab
at 1080p (240 frames taken as 120 a second, every other one of them as 60)
and at 4K60 (150 frames, the smaller sizes scaled from it). VMAF is the
mean over every sixth frame, with its 4K model for 4K; the second number is
what 95% of frames score at least.

| Picture, HEVC | 14 Mb/s | 20 Mb/s | 28 Mb/s | 40 to 45 Mb/s | 56 to 60 Mb/s | 80 Mb/s |
|---|---|---|---|---|---|---|
| 1080p, 60 fps | 92.2 / 87.3 | **93.9 / 90.5** | 95.0 / 92.5 | | | |
| 1080p, 120 fps | | 92.8 / 88.7 | **94.1 / 91.7** | 95.4 / 93.6 | 96.0 / 94.3 | |
| 720p60, from the 4K recording | **93.5 / 92.8** | | | | | |
| 1080p60, from the 4K recording | 90.7 / 88.0 | **92.6 / 91.3** | | | | |
| 1440p60, from the 4K recording | | 91.6 / 88.7 | **93.2 / 91.5** | | | |
| 4K60 | | 91.4 / 86.6 | | **95.0 / 93.2** | 96.3 / 95.3 | 97.4 / 96.9 |

In bold, about where the ceiling is: 20 Mb/s times the square root of the
pixels a second, against 1080p at 60. Twice the frames take 1.33 times the
bits for the same score, not twice; four times the pixels take twice. One
20 Mb/s for everything left 1080p at 120 behind 1080p at 60, and 4K behind
every smaller picture. On a harder picture, a detailed still panned at 840
pixels a second, 20 Mb/s scored 86.2 at 60 frames a second, and at 120 a
second 85.6 where 28 scored 88.6.

**H.264 needs no more than HEVC here.** At 28 Mb/s the two scored 94.3 and
94.1 on the game at 120 frames a second, 89.3 and 88.6 on the pan. HEVC's
gain is at the low bitrates of a slow link ([finding 4](#findings)), below
any ceiling, so the ceiling is the same for every codec. AV1, which this GPU
does not make, was not measured.

**What the bits cost the encoder:** 28 Mb/s in place of 20 took a 1080p
frame at 120 a second 2.4 and 2.6 ms against 2.3 and 2.4 (two runs of each
in turn, load 37). At 1440p60 the ceiling is now high enough for a link that
carries it to count as having bits to spare for 4:4:4 (`encode/policy.rs`),
where 20 Mb/s never was: 6.9 ms a frame against 3.6 in 4:2:0.

**No other NVENC setting earns its place at 120 frames a second.** The game
at 28 Mb/s, against 94.1 / 91.7 as it is:

| Setting | VMAF |
|---|---|
| Preset P2; P3 | 94.1 / 91.9; 94.2 / 92.1 |
| Spatial AQ, at its own strength; at 4 | 93.4 / 90.7; 93.8 / 91.5 |
| Temporal AQ | 94.2 / 92.0 |
| Weighted prediction | 94.1 / 92.0 |
| First pass at full size; none | 94.2 / 92.2; 93.3 / 88.9 |
| VBV of one frame and a half; of two | 93.9 / 91.4; 94.4 / 92.4 |

P3 costs a 1080p frame 2.4 ms ([finding 3](#findings)) of the 8.3 it has. A
VBV of two frames is the most any of them gave, 0.3, and lets one frame
come out at twice its share, which then queues on the network. On the pan none
moved the score by more than 0.4 for the better or the worse but spatial AQ,
0.9 worse.

### Games: Less Detail for Less Delay

Games takes the same ceiling as Balanced, from the picture's size and frame
rate: 28 Mb/s for 1080p at 120 frames a second, where 0.1.7 asked for 80.
Measured 2026-12-22 on an RTX 3070, 0.1.7 and this build in turn, ten
seconds a run: `scripts/measure.sh --fps 120 --bitrate auto --full-resolution
--picture games --motion --encoder nvenc`, with the path set by `--relay`.
Medians of the runs, in milliseconds; load average 4 to 20, as other work
was on the machine:

| Path | Build | Runs | End to end p50 / p90 / p99 | Network p50 / p90 | Mb/s sent |
|---|---|---|---|---|---|
| 90 Mb/s, 4 ms and 3 of jitter, random stalls of 30 to 90 ms | 0.1.7 | 6 | 19.7 / 27.1 / 41.3 | 12.6 / 16.4 | 44 |
| | Now | 6 | 17.4 / 25.0 / 65.4 | 10.6 / 13.8 | 24 |
| The same, four stalls of 60 ms at the same moments in every run | 0.1.7 | 4 | 18.6 / 25.6 / 80.3 | 11.9 / 15.4 | 43 |
| | Now | 4 | 17.1 / 25.8 / 80.2 | 10.3 / 14.1 | 25 |
| The same path, 1.5% loss, no stalls | 0.1.7 | 6 | 18.1 / 22.6 / 28.9 | 12.0 / 15.0 | 45 |
| | Now | 6 | 17.3 / 23.2 / 29.7 | 10.4 / 13.2 | 25 |
| No relay, loopback | 0.1.7 | 4 | 6.9 / 12.8 / 19.1 | 0.5 / 1.7 | 48 |
| | Now | 4 | 7.1 / 12.7 / 18.6 | 0.4 / 1.6 | 24 |
| A small window moving, on a path that falls to 3 Mb/s for a second | 0.1.7 | 7 | 11.6 / 36.3 / 145 | 8.1 / 10.5 | 3 |
| | Now | 7 | 11.7 / 38.8 / 136 | 8.2 / 14.6 | 3 |

The network's median was lower in every round on all three relayed paths, by
0.3 to 4 ms, and the whole delay's in 15 rounds of 16. The slowest hundredth
did not improve: on a path that stalls it is the stall itself, and the
random ones happened to be longer in this build's runs, which is why the same
stalls were then given to both. A cable gains nothing and loses nothing, nor
does a light screen, whose runs differ more from each other than the builds
do.

What the detail costs is in the table above. The ceiling covers parity and
headers too, which leaves 22 or 23 Mb/s of video: a score between the 92.8 of
20 Mb/s and the 94.1 of 28, against 96.0 at 60. The worst case is far worse:
`pace-scene`'s pan over a fractal of fine grain scores 76 at 22 Mb/s and 100
at 60. Looked at side by side, the grain is softer and the shapes and their
edges are the same.

**On a path that loses, Games tries sending less.** A path that loses over 1%
is paced gently, at twice the target ([architecture](architecture.md),
"Gently"). Games then also tries 70% of its ceiling for three seconds, and
stays there if the loss fell by half (`rate::SendsLess`). Through a path of
50 Mb/s with a queue of 3 ms, about sixteen packets, which drops the end of a
frame however it is paced (the build with the lower ceiling alone and this
one in turn, three rounds of 20 s, load 13 to 19):

| Games there | Loss | End to end p50 / p90 / p99 | Network p50 / p90 | Mb/s sent |
|---|---|---|---|---|
| At its ceiling | 14.5% | 15.4 / 23.2 / 39.6 ms | 9.1 / 13.0 ms | 26 |
| Sending less where it helps | 3.7% | 14.9 / 21.7 / 36.0 ms | 8.6 / 11.4 ms | 19 |

The loss, the 90th and the 99th were lower in every round.

**Tried and dropped,** on the 90 Mb/s path with 1.5% loss, which a radio
loses at any rate:

- Sending 70% always while the path loses: a lower median in 8 rounds of 12
  against the ceiling, and higher in 4 (0.9 ms lower at the middle of the
  twelve). That does not repeat, and it costs detail for as long as the loss
  lasts.
- Pacing at eight times the target in place of twice: 17.2 / 23.6 / 31.4 ms
  against 17.0 / 23.6 / 30.6 in three rounds. A frame of 28 Mb/s at 120 is
  about 29 KB, over half of which leaves at once whatever the pace, and the
  link takes longer over the rest than the pace does. On a queue of 4 ms, one
  run each, it lost 6.4% where the gentle pace lost 0.8.
- A lower ceiling still. At 15 Mb/s the median and the 90th were another 0.3
  to 1.8 ms lower on the paths above (two runs, 2026-12-21), for a picture
  that scores under 92.8.
- A picture three quarters as wide as soon as the path holds Games under
  about 10 Mb/s of video at 1080p and 120, where it now waits for 3.7. Four
  rounds each, by the beacon, which times the picture itself:

  | Path | Mean, as it is; smaller sooner | p90, as it is; smaller sooner |
  |---|---|---|
  | 8 Mb/s throughout | 26.0; 23.8 ms, lower in 4 rounds of 4 | 32; 29 ms |
  | 60 Mb/s, falling to 8 for four seconds | 29.1; 30.0 ms, lower in 2 of 4 | 34; 54 ms |

  It does not keep a queue away: the bitrate makes the queue, and that is
  the same at either size (1.5 ms of queue against 1.4 on the steady path).
  What it saves is 0.5 ms of encoding and 1.6 of decoding, and each change of
  size costs a keyframe just as the link has slowed. On a pan over two
  detailed pictures at 5 to 10 Mb/s it scored 9 to 14 points of VMAF lower;
  only over the fractal at 7 Mb/s did it score higher.

### Frame-Path and Client Receive Trim

Measured on the same development machine (Intel i5-12600K, NVIDIA RTX 3070,
2026-12-15) against the build before (`4176a51b`), three alternating rounds
per row:

| Scenario | Build | Load | Screen to screen p50 | p95 | p99 | Worst | Pictures a second | Gap p99 | Late | Host CPU % | Client CPU % |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Motion, 1080p60, H.264, GPU Vulkan decode (`--encoder software`, `--client-display gpu`) | Before | 5.0 to 8.7 | 14.3 (14.2 to 15.4) | 19.2 (17.8 to 20.8) | 62.9 (45.6 to 65.2) | 125.7 (80.2 to 129.4) | 60.6 (60.5 to 61.3) | 20.85 (20.52 to 27.75) | 1 (0 to 43) | 72.9 (71.0 to 78.5) | 6.4 (5.7 to 6.6) |
| | Now | 5.7 to 10.7 | 13.9 (13.6 to 14.1) | 18.3 (17.2 to 18.4) | 62.2 (61.3 to 63.6) | 66.3 (65.6 to 67.5) | 61.2 (61.2 to 61.3) | 20.69 (19.96 to 20.69) | 0 (0 to 0) | 75.3 (68.7 to 82.1) | 6.5 (6.1 to 7.1) |
| Motion, 1080p60, H.264, NVENC host, CPU decode on Xvnc | Before | 3.2 to 5.0 | 16.0 (15.7 to 16.2) | 18.6 (18.4 to 18.7) | 19.9 (19.8 to 20.1) | 22.7 (21.1 to 23.7) | 60.0 | 19.92 (19.50 to 19.94) | 0 | 7.9 (7.5 to 8.4) | 176.5 (173.5 to 179.9) |
| | Now | 3.6 to 4.0 | 15.9 (15.3 to 16.4) | 18.3 (18.2 to 19.4) | 19.5 (19.2 to 21.6) | 24.3 (21.1 to 26.8) | 60.0 | 19.47 (19.37 to 19.96) | 1 (0 to 1) | 8.4 (7.9 to 9.4) | 169.0 (164.7 to 170.2) |
| | Sunshine + Moonlight | 3.7 to 5.9 | 16.4 (16.2 to 16.6) | 20.0 (20.0 to 21.1) | 22.1 (21.5 to 23.1) | 23.5 (23.2 to 32.3) | 60.0 | 20.88 (20.20 to 21.17) | 0 (0 to 1) | 18.7 (17.9 to 18.8) | 171.0 (170.7 to 173.9) |
| Motion, 1080p120, H.264, NVENC host, CPU decode on Xvnc | Before | 5.6 to 6.3 | 14.2 (13.6 to 16.7) | 18.5 (16.9 to 23.0) | 20.8 (19.8 to 28.4) | 28.7 (23.4 to 33.4) | 120.0 (119.9 to 120.0) | 12.07 (11.82 to 12.57) | 9 (8 to 16) | 14.5 (13.8 to 20.9) | 406.9 (327.8 to 432.9) |
| | Now | 3.8 to 7.2 | 16.2 (14.0 to 16.6) | 19.2 (17.6 to 20.9) | 21.5 (19.8 to 24.7) | 25.9 (24.3 to 29.9) | 120.0 | 11.81 (11.40 to 12.10) | 6 (6 to 8) | 19.3 (15.2 to 19.7) | 315.6 (312.4 to 375.7) |
| | Sunshine + Moonlight (1 of 3 completed) | 6.3 | 18.9 | 26.5 | 29.5 | 31.9 | 120.0 | 11.41 | 7 | 42.2 | 442.7 |

What changed: the client receive loop (`pace-client`) no longer scans recovery
timers or resets the Tokio timer wheel on every datagram, uses a lock-free
atomic for the remote pointer, and skips redundant zero-fills in the
reassembler; the viewer reuses a padded `AVPacket` buffer, skips redundant
swapchain clears when an opaque picture covers the window, bounds its periodic
two-second stats log to a recent window, reports the display's real refresh
rate (`screen_fps`) for high-refresh presets, and tightens Vulkan presenter
barriers and scaler descriptor updates (dropping the GPU presenter's fence wait
entirely was tried and reverted: presenting before decode+copy finishes lets
Xwayland flip a stale swapchain image first); the desktop app's tab sharp
scaler filters luma alone for 4:2:0 and runs YUV-to-RGB once per output pixel
on OpenGL and wgpu, double-buffers tab textures, and skips per-frame fleet
matching, display queries, and tab-list clones; the built-in Tailscale relay
socket batches vectored receives and drops its `WouldBlock` heap allocation;
and Windows sets a 1 ms timer resolution (`timeBeginPeriod(1)`), caches the
D3D11 scaler SRV, double-buffers D3D11 direct textures, avoids double
`ClearState` wipes in encode shaders, and caps GDI sleep alongside DXGI
monitors.

On loopback (`scripts/measure.sh --motion --full-resolution --fps 60`, software
encoder as GPU memory on the machine was mostly occupied, three pairs at load
9.4 to 12.8): capture to presented p50 11.77 ms (11.63 to 11.95) against 11.80
(11.57 to 12.02) before, p99 17.84 ms (17.49 to 18.20) against 17.98 (16.79 to
19.71). NVENC + GPU Vulkan decode together on the same card could not run in
this pass because other work occupied ~7.5 of 8 GiB VRAM.

### Input and Small Frames Under Loss

Two changes for a path that loses packets, each checked once, the build
before against the build after, through `pace-relay` at 20 ms each way
(a 40 ms round trip) with OpenH264, the viewer clicking on a still
desktop at 1080p. Another project's work kept eleven of this machine's
sixteen threads busy (load 16 to 21), which slows the viewer's CPU
decoder: capture to presented read 42 to 44 ms at the median where a
quiet machine reads 25, so the pairs say more than the numbers do. The
builder's own runs, on the machine at load 2 to 9, are beside them.

| Path | Build | Click to display, p50 / p90 / p99 (ms) | Frames rebuilt from parity; given up | Rate |
|---|---|---|---|---|
| 5% loss on the way up only, a click every 140 ms | Before | 76.9 / 96.8 / 144.8 | 0; 0 | 57.8 fps |
| | After | 73.6 / 87.0 / 104.3 | 0; 0 | 58.4 fps |
| | The builder's: before, after | p99 175.4, 65.1 | | |
| 5% loss both ways, Games, a click every 250 ms | Before | 80.2 / 171.4 / 817.3, 2 clicks unanswered | 3; 55 | 44.2 fps |
| | After | 75.5 / 99.3 / 131.5 | 78; 3 | 56.9 fps |
| | The builder's: before, after | p99 628.2, 80.6 | 2; 56, then 84; 3 | 45.8, 59.1 fps |

- **A click lost on the way up no longer waits for QUIC.** The viewer
  sends the newest bytes of its input stream again as datagrams, 3 ms and
  12 ms after them ([protocol](protocol.md#62-input-datagrams)), and the
  host takes whichever copy comes first. What it costs the way up, by the
  splitter run on a test clock: a click or a key, two datagrams of about
  20 bytes; a pointer moving on the stream, 2.0, 3.4 and 22.9 kB/s of
  repeats at 60, 125 and 1000 positions a second, beside 0.3, 0.6 and
  5 kB/s of stream. (As first built every repeat carried a quarter
  second of positions: 9.9, 19.7 and 127 kB/s.)
- **A small frame's parity fragment leaves 2 ms after its data.** Sent
  together, QUIC put a frame of one or two fragments and its parity in
  one UDP packet, and one loss took both: of the frames that lost a
  fragment, 3 were rebuilt and 55 given up. Apart, 78 and 3. A frame of
  more fragments is sent as before, and a frame that arrives whole is
  shown on its data alone, 2 ms before its parity comes.

The worst frame did not move in these runs (139 and 149 ms, both under
the machine's load; the builder's were 93 and 48). Over loopback with
no loss, the same two builds were alike: a desktop changing constantly,
two runs each in turn, 54.6 and 55.7 fps before against 55.7 and 55.4
after, capture to presented 19.3 and 19.3 ms against 17.7 and 19.4 at
the median and 51 to 54 ms at p99 for all four. Neither held 60, nor 120
on full-screen motion (55.8 and 54.5 fps), on a machine with no cores
left for a CPU encoder and decoder; the builder's runs on the quieter
machine gave 120.8 and 122.5 fps at 9.1 and 7.3 ms. Three runs a row, a
GPU's encoder and the same paths beside Sunshine and Moonlight are in
[verification.md](verification.md#stream-and-protocol).

### Software Encoder

<a id="software-encoder"></a>OpenH264 2.6.0 (Cisco's binary) on the same
machine, four threads and 16 slices, beside NVENC, 15 seconds each.
Only this CPU has been measured: a row for another is welcome.

| Scenario | Encoder | Load | Rate | Capture to presented, p50 / p99 / max | Host, p50 / p99 | Beacon, p50 / p99 | Click to display, p50 |
|---|---|---|---|---|---|---|---|
| Desktop changing constantly | Software | 7.5 | 59.4 fps | 9.6 / 11.7 / 12.5 | 4.7 / 6.0 | 12 / 15 | 14.7 |
| Desktop changing constantly | NVENC | 12.0 | 59.0 fps | 7.3 / 15.8 / 22.1 | 2.8 / 7.4 | 10 / 17 | 13.6 |
| Full-screen 60 fps motion | Software | 6.7 | 59.1 fps, 18.9 Mb/s | 12.0 / 33.8 / 38.8 | 7.1 / 29.4 | 14 / 37 | 25.7 |
| Full-screen 60 fps motion | NVENC | 9.5 | 58.2 fps, 16.2 Mb/s | 10.2 / 29.4 / 35.0 | 4.5 / 20.7 | 12 / 31 | 20.8 |

On this CPU software keeps up with NVENC: full-screen motion encodes in
about 2.3 ms a frame and desktop changes in about 1 ms, and its picture
matches NVENC's to within one code value.

### A Decoder That Can't Keep Up

<a id="a-decoder-that-cant-keep-up"></a>A viewer whose decoder is slower
than the stream, held there on purpose: the frames waiting for it are
measured, the host sends it what it shows, and it skips to the present
rather than fall behind ([architecture](architecture.md#viewer-decode-and-present)).
Measured on the development machine while other builds ran (load
averages 20 to 100), so each row is compared only with the row beside
it, run in turn. "Before" is the build without the viewer's report.

**Not measured yet:** `scripts/measure.sh` on NVENC with and without the
change (every run below used the software encoder), and
`scripts/versus.sh` beside Sunshine and Moonlight. Until they are run,
nothing here says what the change costs a viewer that keeps up on the
GPU path ([verification](verification.md#stream-and-protocol)).

**The desktop viewer**, decoding H.264 in software, its process in a
systemd scope held to 10% of one core from 10 s to 30 s of a 45 s
`scripts/measure.sh --motion --full-resolution --encoder software` run
(the end-to-end delay each second, `view.trace`):

| Build | Load | Starved: pictures a second | Starved: delay, median | 5 s into it: median / max | Frames given up | Keyframes asked | The host's picture |
|---|---|---|---|---|---|---|---|
| Before | 21 | 12 | 1454 ms | 1454 / 1744 ms | 66 | 0 | 60 fps, full size throughout |
| Before | 92 | 15 | 266 ms | 582 / 1356 ms | 16 | 0 | 60 fps, full size throughout |
| After | 95 | 13 | 144 ms | 151 / 402 ms | 2 | 0 | 25 fps at 75% once it fell behind, then 28 fps at full size |
| Before | 92 | 14 | 1050 ms | 1234 / 1573 ms | 20 | 0 | 60 fps, full size throughout |
| After | 93 | 12 | 133 ms | 140 / 598 ms | 5 | 0 | 23 fps at 75% once it fell behind, then 26 fps at full size |
| After | 58 | 19 | 117 ms | 98 / 341 ms | 7 | 0 | 21 fps at 75%, then 25 fps at 50%; still 16 fps 15 s after the quota ended |
| Before | 62 | 11 | 1414 ms | 1474 / 1688 ms | 62 | 0 | 60 fps, full size throughout |

With no quota at all, at loads of 95 to 99 the viewer fell behind by
itself: before, 15 and 22 pictures a second, end to end p50 101 and 47
ms, p99 1575 and 1491 ms, 35 and 37 frames given up; after, 14 and 17
pictures a second (the host sent fewer), p50 86 and 79 ms, p99 564 and
679 ms, 4 and 7 given up. By design, a decoder that keeps up reports
nothing behind and nothing changes but four bytes a report; that is what
the runs above would confirm.

At these loads the host itself made 10 to 30 frames a second, which the
starved viewer sometimes kept up with: it is lowered only once it falls
behind (in one run at load 77, 1.5 s after the quota began). In a fourth pair at load 60 to 75 the host made under 20 frames a
second all along, the starved viewer kept up, and neither build lowered
anything (delay medians 152 and 138 ms). Coming back took long: in the
third pair each try at more during the quota had failed and doubled the
wait, so the picture was still at 16 frames a second 15 s after the quota
ended. A try that holds now brings the wait back to 6 s, and the longest
is a minute; how soon the whole picture returns after a long starve was
not measured again. What is left of the delay is the quota's: a tenth of
a core is 10 ms in each 100, so a picture that takes 20 ms of decoding takes 200 ms to come
out. A slow decoder on a real computer takes its own decoding time.

**The Android app as a guest** on `pace_remote_decode` (an emulator of two
cores in a systemd scope held to one or two of this machine's), H.264 in
software (`c2.android.avc.decoder`) from the host's software encoder,
while the owner's laptop views the same computer; 75 s each, from the
app's own decode meter (`adb logcat -s pace`):

| Build | Cores | Pictures a second | Queued to shown, p50 | Keyframes asked a second | Frames dropped for no input buffer | What the host sent it |
|---|---|---|---|---|---|---|
| Before | 1 | 1.2 | 4.5 s | 0.80 | 46 | 60, 30 and 15 fps, "reduced for the network" |
| After | 1 | 1.6 | 1.9 s | 0.03 | 0 | 2 fps at 944x528 within 6 s |
| After, final | 1 | 1.9 | 1.5 to 2.0 s | 0.05 | 0 | 2 fps at 944x528 within 8 s; "studio's picture is turned down so this device can keep up.", then "This device can't keep up with studio's picture." |
| Before | 2 | 2.6 | 2.0 s | 0.57 | 92 | 60 fps, the guest moved to the second encode for each keyframe it asked for |
| After | 2 | 2.0 to 3.0 | 1.2 s | 0.00 | 0 | 2 to 6 fps at 944x528, trying more every 6 to 24 s |

The emulator's decoder holds two frames until later ones come, so at 2
frames a second a second of the delay is its own. Before, the phone asked
for a keyframe whenever its decoder had no room for a quarter second, the
host took the decoder's slowness for the network's, and the picture
stayed seconds behind; after, it asks for none, and the host sends what
the decoder shows.

### The iPhone and iPad App's Frame Path

The iPhone and iPad app decodes asynchronously with at most two frames in
the decoder, puts each picture on one surface (the display layer, or the
sharp filter's layer over it when the picture is shown at another size,
never both), and asks the screen for the rate the computer sends
([phone-apps](phone-apps.md#how-the-iphone-and-ipad-app-works)). Before,
it decoded on the frame thread, gave every picture to the display layer
and drew it again through the sharp filter, and asked a ProMotion screen
once, at the start, for the rate the session first asked.

Measured in the iOS simulator on an M1 Pro (a 60 Hz screen there), a
debug build, as a guest of a stand-in Linux host over home Wi-Fi: H.264
from OpenH264 at 1920x1080 and 60 frames a second, of `pace-scene
--scene motion`, fitted to the screen so the sharp filter draws it. Runs of
30 to 35 s, before and after in turn, from the app's own five-second log
lines:

| Simulator | Build | Runs | Pictures to the display layer | Decode to shown, p50 / p95 | Frame waited for the decoder | App CPU in 30 s |
|---|---|---|---|---|---|---|
| iPhone Air | Before | 3 | every one, each also drawn by the sharp filter | 3.1 to 3.2 / 5.2 to 5.5 ms | (decoded on the frame thread) | 12.2, 12.6 s |
| iPhone Air | After | 4 | 1 to 33 at the start, then none; about 2,000 a run through the sharp filter only | 3.4 to 3.6 / 5.6 to 6.0 ms | 0 | 11.9, 12.2, 12.2 s |
| iPad Pro 13-inch | Before | 2 | every one, each also drawn by the sharp filter | 2.6 to 2.8 / 3.9 to 4.5 ms | (decoded on the frame thread) | 10.9, 10.0 s |
| iPad Pro 13-inch | After | 2 | 1 to 9 at the start, then none; about 2,100 a run through the sharp filter only | 2.7 to 3.0 / 4.1 to 5.1 ms | 0 | 10.4, 9.3 s |

"Decode to shown" is not quite the same span in the two builds: before, it
ran from the synchronous decode call to the picture's hand-off, all of it
on the frame thread; after, from the frame's hand-off to the decoder to its
picture's, with the frame thread free from the hand-off on. The few tenths
of a millisecond more are the hop to the decoder's thread. The simulator
composes on the Mac, so the work saved by not giving the display layer
each picture as well does not show in its CPU; nor can a 60 Hz simulator
show the screen's rate following the stream. Three of the ten sessions on
the stand-in started with the host's rate controller falling to 15 frames
a second and then sending nothing, in both builds: the host's, not the
app's. Not measured: a real iPhone or iPad, ProMotion, and Instruments'
GPU and Core Animation tracks ([verification](verification.md#a-real-iphone-or-ipad)).

### Present Pacing

Pictures paced to the refresh ([architecture](architecture.md), "Present
pacing"). The pacer's decisions on their own, in a simulation: pictures
captured evenly, 8 ms and an exponential jitter on the way, 2.5 to 3 ms to
decode, a screen that shows the newest picture at each refresh, 30 s at each
of eight phases between the two clocks. "Age" is from the capture to the
glass, averaged over every refresh; "uneven" counts the pictures shown more
than 0.6 of a refresh from as far apart as they were captured. "Before" is the
pacer of 0.1.6, which went by the arrivals alone:

| Stream and path | At once | Before | Now |
|---|---|---|---|
| 120 on 120 Hz, 1 ms of jitter: age / shown / uneven | 15.9 ms / 94% / 5% | 21.4 ms / 100% / 0% | 17.9 ms / 99% / 2% |
| 120 on 120 Hz, 2 ms | 17.0 ms / 88% / 10% | 22.8 ms / 99% / 1% | 20.6 ms / 98% / 4% |
| 120 on 120 Hz, 1.5 ms and a silence of 50 to 150 ms every 2 s | 20.7 ms / 87% / 10% | 25.7 ms / 94% / 4% | 23.5 ms / 94% / 6% |
| 60 on 60 Hz, the same silences | 23.5 ms / 92% / 4% | 36.3 ms / 96% / 2% | 27.6 ms / 96% / 3% |
| 60 on 120 Hz, 2 ms | 21.1 ms / 100% / 24% | 31.7 ms / 100% / 1% | 24.7 ms / 100% / 5% |

The real programs, on one Linux machine with other work running (load 14 to
25), NVENC and `scripts/measure.sh --vsync --picture games --relay "delay=4
jitter=6 spikes=1 spike_min=50 spike_max=150"`, 16 s each, before and now,
then now and before. SDL's offscreen driver imitates the refresh with a
timer:

| Run | End to end p50 / p90 / p99 (ms) | Decoded to presented p50 / p90 (ms) | Pictures shown |
|---|---|---|---|
| Before | 17.7 / 37.4 / 119.5 | 2.3 / 20.4 | 754 |
| Now | 16.4 / 30.4 / 125.1 | 1.8 / 8.2 | 853 |
| Now | 13.0 / 21.7 / 111.1 | 0.3 / 7.6 | 856 |
| Before | 13.9 / 32.0 / 91.9 | 2.0 / 19.4 | 849 |

The old pacer kept a delay it had once taken, a refresh or more, for as long
as the stream ran at the screen's rate, and played out what a silence had
held up. Neither table says what a real phone does: nobody has measured one
([verification](verification.md#a-real-iphone-or-ipad)).

**VideoToolbox's "1x real time" hint**, on an M1 Pro (load 58, HEVC
1920x1080, 22 KB a frame, three runs of each in turn): a frame decoded in
2.0 to 2.2 ms at the median with it and 1.6 to 1.8 ms without, and 18 frames
handed over together, as after 150 ms of silence at 120 a second, took 16 to
21 ms with it and 13 to 16 ms without. The iPhone and iPad app no longer
gives it.

## The App's Tabs

<a id="the-apps-tabs"></a>A computer opened from the desktop app's Fleet
page shows in a tab of the app's window; Pop Out and `pace open` show it
in the viewer's window of its own. Both on one machine: the stand-in
studio host (NVENC HEVC 4:2:0, 1920x1080 at 60 frames a second) and the
app or `pace open studio` as laptop, on a GPU-backed display (a rootful
Xwayland on a private headless KWin, RTX 3070), each picture shown one to
one. `pace-beacon` draws the time on the host's screen 240 times a second
and `pace-scope` reads it off the client's display, so the delay is from
the host's screen changing to the picture being in the client's X server,
read before KWin composites it. Three rounds of 15 s, the builds and the
viewer in turn; the median of the runs' medians, with their range; client
CPU in % of one core.

| Content | Client | Screen to display, p50 | p95 | Pictures a second seen | Client CPU | Load |
|---|---|---|---|---|---|---|
| Still desktop, the beacon changing | The viewer's window | 8.9 (8.7 to 9.1) | 11.9 | 60 | 5.4% (4.0 to 6.7) | 3.7 to 6.7 |
| | A tab, before | 51.6 (49.1 to 54.8) | 57.2 | 58 to 60 | 31% (24 to 41) | 4.4 to 7.7 |
| | A tab, its swap no longer waiting for the refresh | 13.3 (12.3 to 14.9) | 18.6 | 60 | 28% (27 to 47) | 4.1 to 6.5 |
| | A tab now | 11.6 (11.5 to 15.0) | 15.4 | 60 | 19% (18 to 37) | 3.8 to 5.2 |
| Full-screen 60 fps motion | The viewer's window | 11.9 (11.4 to 14.9) | 18.6 | 58 to 60 | 7.5% (7.1 to 8.1) | 11.3 to 22.7 |
| | A tab, before | 55.9 (54.4 to 57.2) | 62.8 | 52 to 56 | 40% (34 to 40) | 8.7 to 19.4 |
| | A tab, its swap no longer waiting for the refresh | 18.8 (17.6 to 18.8) | 29.0 | 59 to 60 | 40% (37 to 42) | 14.4 to 18.6 |
| | A tab now | 16.1 (16.1 to 17.7) | 27.3 | 60 | 31% (26 to 31) | 14.0 to 17.6 |

What changed, and what each part was worth:

- **The window's swap waited for the display's refresh** (eframe's
  default). Under KWin that held each picture about 38 ms after the app
  had drawn it, three refreshes; it was most of the difference from the
  viewer, whose window never waited. The app's window now shows a
  picture as soon as it is drawn and draws as soon as one arrives, and
  everything else it draws (animations, the pointer over its controls)
  waits until a refresh interval has passed since its last drawing
  ([architecture](architecture.md#screens-inside-the-app)).
- **Each picture was made RGBA on the processor** (3.6 to 4.9 ms a 1080p
  picture under these loads) and uploaded whole, 8 MB a 1080p picture.
  Now its planes are copied as the decoder left them (0.3 to 1.2 ms) and
  uploaded as they are (3 MB at 4:2:0, about 0.9 ms of the window's
  thread), and a shader makes them RGB as the window is drawn.
- **A tab nobody sees** copied nothing before and now reads nothing back
  either: with studio's tab behind server's, studio's pictures stayed on
  the GPU (0.0 ms read back, against 2.1 to 2.3 ms), and the app used 3%
  of a core against 6% (one run each, a still desktop).
- **The same drawing through wgpu**, which the app uses on Windows and
  the Mac, ran here on Vulkan in a build made for it: 11.8 and 11.2 ms
  against 11.8 and 12.2 through OpenGL, in turn (load 9 to 14).
- **On Wayland** eframe holds each drawing until the compositor's frame
  callback. With the app as a Wayland window of the same private KWin,
  a picture was presented 23 to 24 ms after capture, where the viewer's
  window presents in 5.3 ms; a new picture is now drawn at once there,
  and it takes 8 to 10 ms (the programs' own times, one run each: the
  scope reads only an X display).

**Where a tab still loses** to the viewer's window: 2.7 ms at the median
on the still desktop and 4.2 on motion, and 13 to 23 points of a core.
Each picture from a hardware decoder is read back into system memory
(2.0 to 2.9 ms a 1080p picture, most of it waiting on the GPU), copied and
uploaded again, where the viewer draws the decoder's own surface; and egui
lays out and draws the whole window for each picture, about 1.5 ms of the
2.4 ms the window's thread spends on one. Pop Out is the way to the
viewer's numbers; the [backlog](backlog.md#tabs-on-the-gpu) has drawing
the decoder's surface in a tab.

**The delay a tab says** (its Session Bar, Statistics and Copy for AI)
was taken when the picture was handed to egui, before it was drawn and
shown: in two runs it said 9.5 and 16.6 ms where the scope read 45.0 and
52.2. It is now taken once the window has presented the picture, as the
viewer's is: 8.6 and 9 to 11 ms where the scope read 11.2 and 12.6, about
3 ms under it, as the viewer's 5.6 ms is under the scope's 9.3 (the wait
between the beacon drawing and the host capturing, and the X server's
copy, which no time taken inside the programs sees). The Statistics menu
now shows the delay the bar shows instead of a median over a longer
window.

## The App at Rest

What the desktop app costs while its window stands open on Home and nobody
touches it, over a fleet of four computers that answer, on a display drawn by
the CPU (Xvnc, 2200x1300, the window at 125%). CPU time of the app's process
over 40 s, in percent of one core, one run each (the ten computers: 30 s, the
window 1400x900 at 100%):

| Version | App | Display server | Load average |
|---|---|---|---|
| 0.1.9 | 10.5% | 0.35% | 17 |
| Now | 0.9% | 0.00% | 13 |
| 0.1.9, ten computers, six of them silent | 11.9% | 0.30% | 10 |
| Now, the same ten | 1.9% | 0.00% | 10 |

0.1.9 painted a whole frame every half second to run its timers, and one for
each check that came back. The checks now run beside the window
(`crates/pace-app/src/clock.rs`) and wake it only when an answer is not what
the app already shows; one frame a minute follows the words that count time.
What is left is the checks themselves: the fleet's files every 3 s, Tailscale's
list every 5, each computer every 10. On a computer whose GPU draws the
window the old frames cost less CPU than here; that was not measured.

## A wlroots Desktop

Hyprland 0.57 in a private headless session (nested in a headless labwc,
`scripts/versus.sh --host-display hypr`), one 1920x1080 output at 60 Hz,
the client decoding and drawing on the GPU, this machine's RTX 3070 for
both. Each scenario ran the build before the change and the one after in
turn, three to five rounds, at a load of 2 to 7. "New pictures" counts
each new timecode on the client's screen once, so a picture encoded twice
counts once.

| Scenario | After: new pictures a second; p50; worst gap | Before |
|---|---|---|
| Full-screen motion, clean link (5 rounds) | 59.4 to 60.0; 27.3 to 28.0 ms; 28 to 58 ms | 26.2 to 29.6; 28.5 to 30.3 ms; 279 to 403 ms |
| The same over a 240 ms round trip | 59.9 to 60.0; 151.7 to 153.4 ms; 29 to 39 ms | 29.5; 152.8 to 154.8 ms; 284 to 303 ms |
| A 20 Mb/s link at its limit | 59.7 to 60.0; 60.4 to 61.7 ms; 53 to 58 ms | 27.4 to 29.5; 63.4 to 63.9 ms; 265 to 320 ms |
| 1% loss, 20 ms each way | 59.7 to 59.9; 47.5 to 48.5 ms; 56 to 67 ms | 29.4 to 29.6; 48.4 to 50.4 ms; 279 to 293 ms |
| Typing (p95 in place of the rate) | p95 27 to 35 ms; p50 10.7 to 15.8 ms; 68 to 77 ms | p95 37 to 44 ms; 10.6 to 14.6 ms; 257 to 331 ms |
| A click to its effect, p50 | 28.3 and 28.7 ms | 36.9 ms |
| Motion asked for at 120 frames a second | 60.8 to 78.4; 15.7 to 19.6 ms | 40.0 to 60.0; 17.1 to 18.7 ms |

The client's screen skipped 5 to 115 of the scene's 910 pictures a run
after, 459 to 528 before. Every run changed from HEVC 4:2:0 to 4:4:4 a few
seconds in: the worst gaps before are that change, and after it no longer
shows. The host's processor rose from 13 to 17% of a core to 15 to 20%: it
reads the screen twice as often. The lab's Hyprland finishes about 60
pictures a second however fast its output is set, so 120 frames a second
was not reached there; the host took every picture it finished, within
0.1 to 0.7 ms on average.

The same change of format on KDE Plasma's screencast (KWin's, with
DMA-BUFs read by NVENC on the GPU), three rounds: 60.0 new pictures a
second against 58.0 to 58.4, p50 23.4 to 24.7 ms against 24.0 to 27.3,
and a worst gap of 50 to 52 ms against 462 to 523. On X11
(`scripts/measure.sh`, three pairs in turn at a load of 2 to 8), where the
pacing changed with it: full-screen motion end to end p50 7.5 to 8.3 ms
against 7.4 to 7.7 and p99 12.9 to 15.9 against 13.8 to 20.1, at 59.3 to
59.5 frames a second against 58.0 to 58.3; an idle screen p50 4.4 to 5.1
against 4.5 to 4.7.

## The System Service's Console on the GPU

The system service reads the computer's own screen from the kernel's
framebuffers (KMS). It used to read each one back to the processor's
memory through the graphics driver, compare it row by row, and upload it to
the GPU again for NVENC. On an NVIDIA GPU with a game running that held a
4K screen sent to an iPhone Air at 12 frames a second. Each framebuffer is
now drawn on the GPU into a picture of the size sent, which NVENC reads
where it is ([linux.md](linux.md#the-system-service)).

Measured with `pace-host bench --console-test 3840x2160`: the
service's own capture (`ConsoleCapture`) reading a stand-in screen painted
on the RTX 3070 and flipping at 60 or 120 Hz, as a desktop does, and
encoding HEVC 4:2:0 with NVENC; nobody's monitor was read.
`PACE_KMS_GPU=0` is the old path. Milliseconds a frame at the median, CPU
in % of one core for the capture and encode thread:

| GPU idle, 4K sent at 2224x1248 | Old path | On the GPU |
|---|---|---|
| Reading the screen | 21.4 | 0.32 |
| Upload, or copy on the GPU | 6.8 | 0.05 |
| Encode | 2.8 | 2.7 |
| Frames a second (the screen flips 60) | 31.8 | 60.1 |
| CPU | 86% | 3 to 5% |

With Unigine Heaven at 4K and High quality on the same GPU
(about 54 frames a second alone, ranging 48 to 59), three rounds of each,
taken in turn within each round:

| Under the game | Frames a second | Read | Copy | Encode | CPU | The game's frames a second |
|---|---|---|---|---|---|---|
| Old path, 2224x1248 | 26.6, 30.0, 31.7 | 19 to 23 | 6.7 to 8.4 | 4.1 | 81 to 83% | 49.6, 52.1, 52.5 |
| GPU, 2224x1248 at 60 | 60.0, 60.0, 60.0 | 1.1 to 1.3 | 0.05 | 4.0 to 5.5 | 9 to 10%, 3.6% with the fence | 55.7, 59.3, 59.4 |
| GPU, 4K unscaled at 60 | 60.0, 60.0, 60.0 | 1.2 to 1.3 | 0.05 | 8.2 to 9.7 | 10% | 50.8, 53.4, 52.7 |
| GPU, 1920x1080 at 120 | 114.8, 117.7, 117.2 | 1.4 to 2.6 | 0.07 | 3.4 to 5.3 | 24 to 35%, 6.5% with the fence | 43.4 to 51.6 |

What it costs the game is within its own spread at 60 frames a second in
one batch, and about a tenth in another, measured against the stand-in
screen alone flipping at the same rate (game 56.5 and 57.5 alone with the
screen, 50.7 and 52.0 with it read and encoded). At 120 the same control
gives 62.6 and 63.9 against 50.1 and 51.6: about a fifth of the game's
frames, the encoder's conversion and the drawing taking turns with the game
on the GPU twice as often. The compositor's context asks the driver for a
high priority; with the usual one the game lost more (46.0 and 47.4).
Waiting for the GPU on a fence's file rather than `glFinish`, which
NVIDIA's driver spins in, took the thread from 9 to 10% of a core to 3.6%
at 60, and from 24 to 35% to 6.5% at 120. Ten-bit (AR30, XB30, AB30) and
half-float (AB4H, XB4H) framebuffers held 60 frames a second the same way.
The picture matched the old path's, turned upright a quarter turn either
way included, at its corners and with no shift.

`scripts/measure.sh` (X11, whose path this does not change), three pairs
in turn at loads of 23 to 29: end to end p50 8.1, 9.0 and 10.3 ms before,
8.6, 9.2 and 7.0 after, about 57 frames a second both.

Not measured: the service's real path through the keeper on a
real desktop's monitors (the stand-in has no KMS; `sudo pace doctor
console` checks a real one), and the whole stream to a phone. Nor AMD and
Intel (Mesa): their picture is now drawn in a linear layout that VA-API's
video processor converts in place for the encoder, as KDE's remote desktop
reads a screencast, where it used to be read back and converted on the
processor; no such GPU was at hand, and `pace doctor bench --console-test
3840x2160 --encoder vaapi` is the check. The NVENC path did not move with
that change (4K sent at 1920x1080, 120 Hz, at a load of 14 to 16, taken
in turn): 117.3, 120.0 and 119.9 frames a second and an
encode of 2.08, 1.95 and 2.01 ms at the median before, 120.0 and 120.0
frames and 1.99 and 1.90 ms after. `scripts/measure.sh` (X11, NVENC,
three pairs in turn at a load of 5.6 falling to 1.8): end to end p50 3.3,
7.4 and 3.6 ms before, 4.0, 3.4 and 3.4 after, 59 frames a second
both.

**The GPU on a thread of its own.** Every call into the console's
graphics driver now goes to a thread that keeps its context, and the
capture waits for the answer with a deadline
([linux.md](linux.md#the-system-service), "When the GPU does not
answer"). The bench as above, before and after taken in turn, at a load
of about 9 with the GPU otherwise idle: 4K sent whole by NVENC, the read
0.50 and 0.55 ms at the median after against 0.45 and 0.35 before, the
copy on the GPU 0.02 against 0.05 to 0.08, 60 frames a second both, the
capture thread 2.6 to 2.8% of a core after against 3.8 to 5.0% before,
the whole process 6.8 to 6.9% against 6.6 to 7.9%. Sent at 1920x1080 and
read back for OpenH264: the read 1.29 and 1.28 ms against 1.19 and 1.22,
59.2 to 60 frames a second both. So the hand-over costs about a tenth of
a millisecond a frame, and takes the GPU's waiting off the capture's
thread. Not measured under a game.

**Why not the desktop's own screencast while someone is signed in.** KWin's
screencast through the owner's helper would have to pass DMA-BUFs from the
helper's process to the service, which is not built, and costs KWin a
render of each frame into the screencast's buffer, a copy the console path
does not make: it reads the buffer the monitor itself shows. The
screencast also loses buffers to a reader that falls behind and needs its
damage checked on KDE ([finding 9](#findings)). The console on the GPU
reads a frame in about a millisecond with a game running and no
measurable copy, the same way at the sign-in screen, the lock screen and
the desktop, so a session does not change paths when the screen changes
hands. The service keeps one path.

## The System Service's All Monitors

The system service reads each monitor's framebuffer whole and compares it
row by row with the last picture of it (a framebuffer says nothing of what
changed). With every monitor as one picture, each monitor is read only when
it flips, and drawn into the shared composite. On a GPU every monitor is
drawn into the picture there
([above](#the-system-services-console-on-the-gpu)); this is the path of a
computer without one. What drawing costs a frame on the processor,
measured on the development machine (i5-12600K, load average about 22) on
pictures in memory, the read from the graphics card left out:

| What changed | One 4K monitor |
|---|---|
| Every pixel | 6.3 ms |
| Nothing (a flip to the same picture) | 4.7 ms |
| A 400 × 20 block | 4.4 ms |
| A portrait monitor KWin turns, every pixel | 4.9 ms |

| A three-monitor desk as one picture (6000 × 2654) | Sent at 4080 × 1808, the encoders' limit | Sent at 2736 × 1208, an iPhone Air |
|---|---|---|
| Every pixel of all three monitors | 46 ms | 35 ms |
| The 4K flipped, a 400 × 20 block changed | 4.4 ms | 4.4 ms |
| The 4K flipped, nothing changed | 4.6 ms | 5.0 ms |

A monitor that changes costs what it would alone, and the others nothing.
Where it loses: all three changing at once (a video across the desk)
costs 35 to 46 ms, most of it scaling 12.4 million pixels down on the
CPU, which holds such a picture under 30 frames a second. In the KDE lab
machine (three displays, no GPU, the framebuffers read from uncached
memory, the software encoder), All Monitors took 8.5 and 11.9 ms of the
service's CPU a frame at 44 and 29 frames a second, 1264 × 560 sent.

## Sound

What the viewer plays, measured from the sound itself. A private
PipeWire with null sinks stands in for both machines' sound (never the
desktop's own): a test signal plays into the sink the host captures as
its default output, through the PipeWire stream a real host uses, and
the viewer plays into another, which is recorded. `PACE_SOUND_TAP`
also keeps what the viewer's buffer handed the device, before the
device: the two apart say whether a fault is Pace Remote's or the
player's. `scripts/sound-quality.py` reads both: a steady 750 Hz tone,
where any gap, skip or bad concealment shows as a spike once the tone is
taken away (a click) or a dip in its level (a dropout); and white noise,
independent in each channel, for how high the sound reaches and how
wide its stereo stays. Each run 40 s (30 for the noise) over loopback,
with `pace-relay` for the shaped links, on a machine loaded 17 to 30
(16 threads) by other work.

| Link | Host's capture | Buffer: underruns, frames concealed while late, target | Handed to the device (tap) | Played (null sink) |
|---|---|---|---|---|
| Clean | none lost | 1 to 2, 1 to 8, 10 to 44 ms | 0 clicks; 1 dropout, the first frame | 37 to 79 clicks and 19 to 35 dropouts a minute |
| Wi-Fi: `delay=4 jitter=6 spikes=3` | none lost | 3 to 5, all in the first 10 s; 3 to 10; 89 to 90 ms | 0 clicks, 0 to 1 dropouts | 17 to 160 clicks a minute |
| Loss: `delay=10 jitter=8 loss=2 burst=2` | none lost | 0, 6, 39 ms; 82 frames rebuilt from the copy, 77 lost | 0 clicks, 7.7 dropouts a minute (two losses in a row, concealed) | 128 clicks and 59 dropouts a minute |

- **What Pace Remote hands the device is clean** on every link: the
  clicks in the last column are the player's, below.
- **The host must lose no sound.** When the PipeWire capture was read on
  the encoder's thread, between frames, a buffer not given back by the
  next cycle left the graph nowhere to write, and it was dropped
  (`pw-top`'s ERR column): 2.3% of the sound never left the host, and the
  viewer's buffer underran two or three times a second (91 to 182
  underruns in 40 s on the clean link, its target at its 150 ms ceiling),
  each a concealed frame: a steady crackle. Each buffer is handed over on
  PipeWire's own data thread now, and none is lost.
- **The players click on their own.** This machine could not run SDL's
  sound thread on time under its load (it gets no realtime priority), and
  each time it ran dry the sink played a gap. A desktop viewer on a
  machine that busy still does. The buffer changes its speed itself,
  gliding, and every player plays at 48 kHz as it is handed, so a speed
  change makes no click.
- **The tone.** Opus at 5 ms frames needs more bits than at its usual
  20. At 128 kb/s it reached 20.2 kHz but folded everything above about
  16 kHz into mono: the side (L-R) of independent noise came out 20.6 dB
  under the middle there. At 192 kb/s, the rate used, both channels reach
  20.2 kHz (the side within 0.3 dB of the middle in every band).
  Offline, on a synthetic mix of chords, a hi-hat and a kick, the coding
  noise at 17 kHz fell from about the signal's own level to 11 dB under
  it. The link pays about 130 kb/s more, sound and its copy of the
  previous frame.
- **The phones,** with the same buffer and decoder (`pace-sound`),
  their taps read the same way. The iPhone simulator (iOS 27, a guest
  of a Linux stand-in host through a relay over the tailnet, the tone at
  -70 dBFS since its sound reaches the Mac's speaker, the Mac loaded 20
  to 90): 112 s with no click and two dropouts, 8 underruns; iOS gave
  it a 2.7 ms I/O buffer at 48 kHz. The Android emulator (API 35,
  decoding the 1080p picture in software at 2 to 3 pictures a second,
  its round trip swinging 4 to 288 ms): 64 s with no click and 34
  dropouts a minute, each an underrun concealed, and its own output,
  which plays nowhere (`-no-audio`), ran dry 519 times in 7 minutes. No
  real phone has run this.
- **Delay.** Over a clean link the buffer keeps 10 ms of slack when
  nothing disturbs it; a link that stalls keeps as much as its longest
  stall of the last 30 s, 89 to 90 ms on the Wi-Fi link above. Measured
  end to end with `scripts/sound-delay.py` here, the median was 88.1 ms
  (53.6 ms in the first five seconds), raised by SDL's gaps: each leaves
  that much more waiting, given back by playing faster or cut once 60 ms
  too much waits. An empty buffer that conceals instead read 40.7 ms,
  with 7 of 124 bursts never heard.

**Games keeps less sound waiting,** and it has not been measured from
the sound. In Games the buffer's target stops at 50 ms where it may
otherwise reach 150, a stall is forgotten after 10 s instead of 30, and
what waits more than 25 ms past the target is cut (60 otherwise). By the
buffer's own simulator (`pace-sound`'s tests: a host's 5 ms frames over
a link that stalls now and then), a minute each:

| Stalls | Target, as before; in Games | Times the sound ran dry, as before; in Games |
|---|---|---|
| 30 to 80 ms, about once a second | 82 ms; 48 ms | 3; 11 |
| 30 to 80 ms, about three a second | 82 ms; 49 ms | 5; 16 |
| 20 to 45 ms, once and three times a second | 44 and 49 ms; 44 ms | 1 and 3; 1 and 3 |

So on a link that stalls for longer than 50 ms, Games gives about 34 ms
less delay for three to four times the gaps; on a steadier one it costs
nothing. Whether that is the right trade is for an ear on a real Wi-Fi
link ([verification.md](verification.md#stream-and-protocol)).

## A Guest in a Browser

<a id="a-guest-in-a-browser"></a>One guest at a time watching the stand-in host
on X11 (H.264 from NVENC) through `pace-relay` at 10 Mb/s, 20 ms each way and
1% loss, beside the app's viewer as a guest on the same link. The delay is
what each shows in Statistics, read every three seconds, so a few readings a
run; the app's runs from capture to its window's present on Xvnc, the page's
to the frame drawn on its canvas, each on the host's clock by the same offset
estimate. Headless browsers, one run each, so a first look, not a comparison
to quote.

| Guest | Readings | Delay, median / max (ms) |
|---|---|---|
| The app (`pace open --guest`) | 14 | 59 / 130 (another run: 61) |
| Chrome 156, headless | 9 | 35 / 44 (another run: 36) |
| Firefox, headless | 9 | 47 / 52 |

The page draws as soon as a frame decodes and has no present to wait for; the
app's figure includes presenting on Xvnc through software OpenGL. A browser's
figure on a real display adds its compositor's frame.

**A change of size while a browser watches.** The page's window resized
twice during 60 fps motion (NVENC, H.264): the computer opens an encoder
for the new size beside the one in use and says so (`upcoming`), and the
page opens a second decoder for it. With the page answering, the computer
waited 17 to 25 ms for it, and the frame at the change came 20 to 31 ms
after the one before; with a copy of the page that did not answer, it
waited the most it waits, 800 ms, each time, the stream changing that much
later. Headless Chrome, software decoding, three runs.

**The app's own stream, before and after.** Serving browsers put one type in
front of quinn's connection on the host (`pace_network::Conn`), which for an
app's connection passes every datagram straight through: no allocation, no
copy. `scripts/measure.sh --motion` (NVENC, loopback), six runs of each build
interleaved, half with the new build first, load average 7 to 17 and rising:
end-to-end median of the runs' medians 8.56 ms before and 9.01 ms after,
host 5.52 and 5.66, decode 1.55 and 1.59. The viewer's code did not change, so
most of that difference is the machine's own drift; the host's 0.15 ms is
inside the spread of the baseline's own runs (5.2 to 5.5). Not judged with
`versus.sh`: nothing in capture, encode or the frame path changed.

## What Each Number Means

- **Capture to presented** uses timestamps inside the pipeline: from the
  moment the host starts grabbing a frame to the moment the viewer's
  present call returns for it.
- **Screen to presented** is read from the picture. `pace-beacon` draws
  the time on the host's screen as a strip of cells, and the viewer reads
  the strip back from each frame it presents. It includes what internal
  timestamps cannot see: the wait between an application drawing and the
  host capturing. It has 1 ms resolution, and each drawing is counted once.
- **On screen** (a Mac only) is from the host's capture to the moment
  macOS reports the picture put on the display, which is past what the
  compositor adds; a picture replaced within a refresh is counted as never
  shown. It is in `--stats-json` as `glass_ms`, with `glass_jitter_ms`
  (how much that delay changed from one shown picture to the next) and
  `frames_never_shown`.
- **Click to display** is the time from the viewer sending a mouse click
  to it presenting the frame in which the beacon reacted. With a frame
  rate cap it includes the wait for the next frame slot, so the idle row
  is the clean reading. One click per run takes about 170 ms and is not
  yet explained; it is in the maximum, not in the medians above.
- The first 500 ms of each session are left out.

## What Is Not Included

**Never measured:**

- **A real cellular link**, or a train: rates and delays that move on
  their own, deep buffers in the radio network, handovers between cells
  and between Wi-Fi and cellular. Every slow-link figure here is
  `pace-relay` on one machine.
- **Sound on during a rate test.** Every rate run had sound off, so
  sound's own datagrams sharing a slow path with video were never seen.
- **A real monitor's glass-to-glass delay**: from a change on the host's
  screen to light from the viewer's panel, with a camera or a
  photodiode. Every figure stops at the viewer's present call, except a
  Mac's on-screen time, which stops where macOS hands the picture to the
  panel.


**Left out of the numbers above:**

- **The monitor.** In the baseline and the simulated-network runs the
  viewer presented through SDL's offscreen driver: the GPU does the work,
  but nothing reaches a display. In the comparison with Sunshine and
  Moonlight it drew on a GPU-backed Xwayland, read before KWin
  composites it to its output, or, where both clients decode on the CPU,
  on Xvnc through Mesa's software OpenGL. A real display adds up to one
  refresh interval with vsync on, plus the panel's own response.
- **The network, in the baseline.** The baseline is loopback, with no
  loss, no jitter and no WireGuard; the slow-network runs are loopback
  through `pace-relay`, which imitates a link (a rate limit, a delay,
  loss, jitter and Wi-Fi's stalls). The real paths so far are home Wi-Fi
  between two machines.
- **A real GPU-driven X server.** Xvnc keeps its framebuffer in system
  memory. Reading back from a GPU-driven Xorg may cost more or less.
- **Other machines and resolutions.** The Linux numbers are from one
  machine, at 1080p unless a row says otherwise (`scripts/measure.sh`
  streams 1024x576 without `--full-resolution`). Windows GPU numbers
  are in [Platform Status](platform-status.md#windows).

## Findings

What the measurements taught, each with the number that showed it. The
design that follows from each is in
[architecture.md](architecture.md).

**Capture and encode**

1. **Capturing on change works.** On an idle desktop a change is on the
   viewer 8 ms after it is drawn and a click shows its effect in 9 ms:
   the pipeline time, with no wait for a frame slot.
2. **Copies were most of the host.** Keeping the frame on the GPU and
   uploading only the damaged rectangle took the host from 7.4 ms to
   2.6 ms on desktop content.
3. **NVENC's preset P1 is the default.** It costs about three VMAF
   points on full-screen motion and saves 2.4 ms at 1080p and 3.5 ms at
   1440p at the median; `pace share now --encoder-preset p3` takes the
   points back. Its look at each frame at a quarter of its size before
   coding it stays: without it (one pass) a 1080p
   frame of full-screen motion took 2.07 ms to encode against 2.46 at
   the median, but came out 30% under its share at the same bitrate,
   and over a clean link the stream carried 18.2 and 19.0 Mb/s against
   20.2 with VMAF 94.4 and 93.2 against 96.1 and 94.7: 1.5 points for
   0.4 ms, where P1 gave three for 2.4.
4. **HEVC is worth 2 to 3 dB of luma at low bitrates** (45.9 against
   43.1 at 4 Mb/s, 37.8 against 35.5 at 2 Mb/s) for about 0.8 ms more
   encode time. **4:4:4 fixes colored text where bits allow it:** chroma
   PSNR rises from 45 to 59 dB at 20 Mb/s and from 45 to 50 at 8 Mb/s,
   and buys almost nothing at 2 Mb/s.
5. **NVENC's 4:4:4 needs its first pass at full size.** At quarter size
   its frames swing on steady motion; the full-size look holds each
   frame to its share, up to 1440p at 60 frames a second, and costs
   3.8 ms a frame at 4K on an RTX 3070.
6. **Scaling before the encoder is nearly free on the GPU** (0.06 to
   0.09 ms, and 1.3 to 2.1 ms off NVENC's encode) and just pays for
   itself on the CPU.
7. **A second, smaller encode for slow devices leaves the fast one its
   picture,** and one viewer alone gets what it got before several
   could watch.
8. **The host's send path holds no easy savings.** One copy fewer of
   each frame, a wake when QUIC has room and one clock reading a frame
   each left the host's CPU where it was.
9. **A screencast's damage needs checking on KDE, and costs a few
   milliseconds there.** Measured on a private KWin 6.8.4
   laid out as a three-monitor desk (a 4K monitor at 150% and two
   portrait 1080p monitors), windows moving and resizing, the host's
   `PACE_DAMAGE_AUDIT` on: 81 pictures a minute kept part of an old
   window before, none after. Two causes. PipeWire hands a reader that
   falls behind only the newest buffer, so about 5% of buffers never
   arrived and their damage went with them: the buffers' sequence numbers
   now show it and the next picture is copied whole. And KWin's damage
   is short (by 1 to 4 pixels at the edges of what moved at 150%, by a
   third after a resize there, and by a corner pixel at 100%), so on KDE
   the rest of each shared-memory picture is compared with the one kept.
   The cost, before and after taken in turn at a load of 2 to 4:
   composing took 0.33 to 0.39 ms a buffer before and 1.62 to 2.04 ms
   after, averaged over the three monitors' buffers, which is about 3.5
   ms of the capture thread for a 4K picture with little damage and
   about 0.5 ms for a 1080p one, on the capture's path before the
   encoder. A full-screen change (a game, a video) is not compared, as
   its damage already covers it. A DMA-BUF is handed to the encoder
   whole, a copy on the GPU. Beside Sunshine and Moonlight with KWin's
   screencast (`scripts/versus.sh --host-display gpu --host-capture
   kwin`, 1080p at 100%, three rounds of typing and of motion, the
   machine at a load of 3 to 22 from other work) the stream did not move
   beyond the lab's own spread: on typing, p99 of 27, 104 and 44 ms after
   against 109, 93 and 86 before (Sunshine 106, 39, 109), and with
   shared memory in place of DMA-BUFs (`PACE_DMABUF=0`, so each picture
   was compared) 108, 170 and 47 after against 30, 134 and 86; on motion both
   builds split between runs near 30 ms and runs past 200 ms, with the
   client drawing in software on Xvnc, and a fourth round of each alone
   (`--product none`) did the same. `scripts/measure.sh` (X11, which the
   change does not touch), three pairs in turn at a load of 15 to 22:
   end to end p50 4.3, 4.2 and 4.9 ms before, 3.6, 4.3 and 5.7 after.

   **Comparing less brought the ghost back.** Tried on the same rig: all of the picture within 32 pixels (or half the damage's
   size) of the damage, and elsewhere one row in four, the next picture
   the next rows, comparing all of it only when a swept row differed.
   Composing went from 1.70 to 2.06 ms a buffer to 1.08 to 1.50 ms (two
   rounds of each in turn, windows moving and resizing, load 1.7 to 2.3),
   but the audit found 29 stale pictures in a minute, against none with
   the whole compare: KWin's damage for a moved window can lie far from
   the window (a popover's corner, or no rectangle at all) while the
   window's one-pixel edge and corners change, and a row in four misses
   those until a later picture, which never comes on a still screen. A
   comparison over several threads gains little, as it is bound by
   memory: comparing two 4K pictures took 3.0 to 3.3 ms on one thread and
   1.9 to 2.5 ms on four or eight (this machine's i5-12600K). So the
   whole compare stays. **GNOME and wlroots, audited the same way:**
   GNOME Shell 51 in a lab virtual machine at 150% (busy windows,
   popovers, a window maximized and back, another shown and hidden): one
   stale picture in a minute, from a buffer whose damage listed nothing
   at all; such a picture is now copied whole (nine in 90 s there,
   none with the pointer moving alone), and the audit found none in two
   and a half minutes after. Sway 1.12 headless at 150%
   (`wlr-screencopy`, windows moving and resizing): none in two minutes,
   so its damage is trusted.

10. **A wlroots compositor's screen is read as fast as it refreshes.**
    `wlr-screencopy` is a handshake: the host asks for a frame, the
    compositor says what buffer it needs, and only then copies into one,
    at its next refresh. Answered by the thread that encodes, after the
    frame and the wait for the next slot, the copy missed a refresh, and
    the screen was read at half its rate: 28 to 30 new pictures a second at
    60 on Hyprland. A thread of its own answers at once and always has a
    request out, and the encoder takes the newest picture: 59.4 to 60.0
    ([A wlroots Desktop](#a-wlroots-desktop)). Answering at once alone, on
    the encoder's thread, held 40 to 45 in some sessions: half the frames
    were the last picture encoded again, in the slots where the new one
    had not come yet. In motion the encoder now waits for the change
    instead, and a frame follows its picture as soon as it comes, the
    slots starting again from it: pictures were taken 0.1 to 2 ms after
    they arrived, where on the slots they waited 3 to 12 ms. The other
    captures are handed their pictures without being asked (PipeWire,
    Desktop Duplication, ScreenCaptureKit) or read them when they look (X11,
    the console's framebuffers, every 3 ms), and miss no refresh this way.
11. **A change of format costs no pause.** At HEVC 4:2:0 to 4:4:4 the
    picture stopped for 255 to 325 ms: about 230 ms opening and trying the
    new NVENC session while nothing was sent, the viewer's software decoder
    bridging its GPU decoder's start (34 ms for the first 4:4:4 picture),
    and over a long round trip more. With the encoder opened beside the old
    one and the viewer's decoder opened ahead on a blank keyframe, the
    host's keyframe left 21 ms after the frame before it. Three costs on
    the viewer had to go too: closing the old Vulkan Video decoder took
    48 ms on the frame thread; the presenter, which waits for the whole GPU
    before it makes its pictures for a new format, then waited for that
    decoder closing on another thread (a first picture 93 ms late); and a
    decoder closing beside a moving stream held one picture 27 ms. The old
    decoder now closes once the stream has held still for a quarter second,
    or at most 30 s later: the worst gap in a run with the change went from
    279 to 403 ms to 28 to 58 ms, as in runs with none.

**Not adopted:** forcing NVENC to split a frame between two encoders
(`NV_ENC_SPLIT_AUTO_FORCED_MODE`, for HEVC and AV1 from 1080p at 120
frames a second up). It was written and taken out unmeasured: it does
nothing on a GPU with one encoder, which is what the development machine
has, so neither its encode time nor what it costs the picture could be
read. The driver's own mode stays, which splits the frames it judges
worth it. Worth a measurement on an RTX 4080 or newer.

**Not adopted either:** the system service's capture following the screen as
X11's does (a frame as its picture comes, looked for every millisecond), for
a screen at the stream's rate or slower. Three pairs in turn each with
`PACE_TEST_CONSOLE` at 97, 120 and 240 Hz, streamed at 120, load 14 to 40: no
better at the median or p99 in any, and one pair of single runs before them
had read as p99 84 against 26 ms.

**Transport**

12. **One thread for a connection.** A stream is about 1,800 packets a
   second; with QUIC's endpoint, its connection and the session on
   different threads, a quarter of the network threads' time was waking
   and waiting for each other. A connection and its session now share
   one of a few threads.
13. **Parity carries ordinary loss.** Up to 5% uniform loss needs a few
    resends and no keyframe, and 10% leaves 57.5 frames a second. Bursts
    are its weak spot: a desktop frame is one packet and one parity
    packet, and a run of losses takes both.
14. **A frame rebuilt from one the viewer has beats a keyframe.** After
    a loss the host sends a frame that refers back past it, in HEVC,
    AV1 and H.264; after a 1 s outage in H.264 the picture is back in
    86 ms where a keyframe took 240 to 260.
15. **Every frame measures the path.** The viewer reports how fast each
    frame's datagrams arrived, and a busy stream holds 0.85 to 0.93 of
    the path's rate instead of climbing past it and backing off: on a
    20 Mb/s link p95 went from 86 to 50 ms, and a link that got faster
    is in use 1.4 s later instead of 7.8. It starts at 0.85 and climbs toward 0.93 only while the queue stays empty and the
    last readings agree within 15%, dropping back at the first queue or
    loss (`Controller::adapt_cruise`). Beside the build before it, with
    a viewer decoding on the CPU (whose trains read late) and the machine
    at a load of 21 to 29, full-screen motion on a 20 Mb/s link at its
    limit carried 15.7 to 16.2 Mb/s against 15.3 (SSIM 0.865 to 0.871
    against 0.852 to 0.861, VMAF 92.8 to 95.9 against 91.5 to 93.0, three
    runs each); p99 was 102, 99 and 106 ms against 110, 100 and 101, no
    rate tick read a queue over 15 ms, and the relay's queue averaged
    4.4 to 5.5 ms against 4.5 to 5.6. On a 5 Mb/s link an earlier
    version of the climb carried 3.95 and 3.96 Mb/s against 3.86 and 3.92.
16. **Wi-Fi's jitter is not a queue.** One late reading used to cut an
    idle stream from 20 Mb/s to under 500 kb/s; a queue now counts only
    when it persists.
17. **A link's return is heard from its first packet.** Both ends probe
    a silent link every 10 ms: the first fresh picture after a 1 s
    outage went from 287 to 55 ms.
18. **A session starts just under its path's rate.** A burst of
    datagrams before the first frame reads the path, so a 2 Mb/s path's
    first keyframe fits it.

19. **A fast path can still hold little.** A path that was not the limit
    used to be handed a frame whole, 64 KiB at once at least. Through a
    50 Mb/s path that holds 32 packets (`pace-relay`, `rate=50000 queue=6
    delay=5`), full-screen motion at 20 Mb/s then lost 9 to 11% of its
    datagrams with a queue of a millisecond, was cut for it to as little
    as 7.7 Mb/s, and asked for resends 194 times in 25 s. At most 16 KiB
    now leaves at once, and a path that loses more than 1% is paced at
    twice the target instead of eight times: nothing lost after the first
    second, 5 resend requests, and 99% of frames across the path in 27 ms
    against 49. A clean link reads as it did (14.4 and 12.9 ms at the
    median against 15.6 and 16.5, 9.4 against 9.9 at 120 frames a
    second), and so do 5% loss at a 40 ms round trip and a link that drops
    from 20 to 5 Mb/s. One run each in turn, OpenH264, the machine at a
    load of 9 to 18. Pacing every frame at three times the target,
    whatever the path lost, mended the short queue as well and made each
    frame of a clean link 4 to 6 ms later, so it was not kept. Not run on
    a real relay or a phone's radio.

20. **For a game, the present beats the frame that was lost.** A frame
    parity cannot rebuild is asked for again, and the frames after it
    wait: one round trip when the resend comes, two when it or its
    request is lost too. At a 40 ms round trip with 5% loss (`pace-relay`,
    `rate=20000 delay=20 loss=5`, full-screen motion, 30 s) the worst
    frame of a run took 107 and 111 ms to cross the path and was shown
    141 and 133 ms after its capture. With the Games preset the viewer
    asks for a recovery frame beside its first and only round of resends
    wherever a resend takes more than two frames to come: the worst frame
    crossed in 57 ms both times and was shown after 107 and 110, which is
    where 1% of that path's frames are without any loss beyond parity (90
    to 98 ms). Five and six recovery frames in 30 s, no keyframe. Two runs
    of each in turn, OpenH264, load 8 to 18; the Work preset keeps its two
    rounds. Not run beside Sunshine and Moonlight, whose comparison runs
    the default preset.

21. **An upload must be held to the queue it makes.** A file sent to the
    computer shares the uplink's queue with every key and click. The
    viewer metered it by the round trip, but held its rate with up to
    60 ms of queue: over a 20 Mb/s uplink at a 40 ms round trip
    (`pace-relay`, `rate=20000 delay=20`, a 100 MB file,
    `scripts/measure.sh --click-every 250 --full-resolution`) a click
    showed its effect in 94 to 135 ms at the median and one in ten took
    227 to 245, where it takes 66 and 80 with no upload. Held to 15 ms of
    queue, slowing by as much as it is over: 63 ms at the median and 96
    for one in ten, and the file went no slower (17.0 Mb/s against 15.8).
    One run each, load 4 to 9. With 5% loss on the path QUIC's own
    controller holds the upload near 1.2 Mb/s either way, and a click's
    lost packet still costs it a round trip and more (83 ms at the median,
    146 for one in ten, 265 for one in a hundred): see the
    [backlog](backlog.md#input-redundancy).

    **A light screen is most of a desktop, and was held at a slow link's
    rate on a fast one.** At 120 frames a second its frames are about five
    datagrams, and a few milliseconds of a radio's slots between them read
    as 5 to 10 Mb/s; and a screen that used 50 to 67% of its target was
    neither probed nor proved more. A burst of 40 ms settles both. 0.1.6
    against this build, 2026-12-21, medians of three runs each in turn, 10 s
    a run, NVENC, load 4 to 15:

    | Path and screen | Rate, Mb/s | End to end p50 / p90 / p99, ms |
    |---|---|---|
    | No limit, 3 ms of jitter, a small window moving at 120 | 3.2, then 20.0 | 11.0 / 13.1 / 17.1, then 11.3 / 14.3 / 20.9 |
    | 60 Mb/s that drops to 5, full-screen motion at 60 | 6.7, then 6.8 | 30.7 / 87.8 / 220.6, then 31.0 / 46.0 / 132.6 |
    | 5 Mb/s throughout, the same | 4.0, then 4.1 | 43.3 / 50.2 / 55.5, then 43.8 / 50.7 / 60.9 |
    | No limit, the same | 20.0 both | 13.6 / 24.5 / 33.5, then 13.4 / 24.0 / 31.3 |
    | 40 to 120 ms stalls, the same | 20.0 both | 24.3 / 38.4 / 78.0, then 25.4 / 40.3 / 98.8 |

    The last two did not move: a stream that ran well runs as it did.

**Viewer**

22. **Readback was most of the viewer.** The GPU decodes a frame in well
    under 2 ms, then 2 to 3 ms went to copying the picture back and
    again for display. Drawn straight from the GPU that decoded it, the
    decode stage is 0.3 ms and the viewer's CPU fell from 25% of a core
    to 11%.
23. **The window sleeps between pictures.** It used to look for input
    and pictures a thousand times a second; now a picture or the
    session's word wakes it.
24. **A viewer drawn in software must not filter.** Mesa's llvmpipe
    spent 83 to 89% of the viewer's CPU in its fragment shader; a
    picture shown pixel for pixel is now drawn without filtering, at
    half the CPU.
25. **A picture at another size goes through a sharp filter** for 0.06
    to 0.24 ms a picture on an RTX 3070 and 0.3 to 1.1 ms on an M1 Pro.
    On a processor drawing in a GPU's place it would cost about 15 ms,
    so a window drawn in software keeps bilinear filtering.
26. **OpenH264's decoder holds back every picture that is not
    Baseline.** A viewer whose only H.264 decoder it is (Fedora's
    `ffmpeg-free`) asks for Constrained Baseline and shows each picture
    at once.
27. **The Mac viewer decodes in a VideoToolbox session of its own:**
    2.5 to 3.0 ms at the median where FFmpeg's wrapper took 5.5 to 6.6.
28. **A controller connected costs nothing on a still screen.** The
    desktop app drew its whole window every 8 ms while one was
    connected; on Linux and Windows a thread of its own reads them now.

29. **A decoder that can't keep up is no network's fault.** A phone
    decoding 1.2 pictures a second asked for 0.8 keyframes a second and
    showed a picture 4.5 s old, while the host sent 60 frames a second;
    measured from the viewer's own reports and sent what it shows, it
    asked for none and the delay fell to what its decoder holds
    ([A Decoder That Can't Keep Up](#a-decoder-that-cant-keep-up)).

**Sound and files**

30. **Sound is only as clean as its capture.** A host that let 2% of
    the sound go, a little at a time, made the viewer conceal two or
    three frames a second: a crackle no buffer could hide
    ([Sound](#sound)). With none lost, what the buffer hands the device
    has no click over a clean link, a Wi-Fi-like one or a lossy one.
31. **A file transfer does not touch the stream on loopback:** 2.5 GB
    went at about 650 MB/s with no packet lost or resent. On a real link
    it shares QUIC's window with the video, which that run does not
    show.

**Measuring**

32. **CPU clock state changes the result.** This machine idles its
    cores near 1.1 GHz, so work done once a frame runs at that speed:
    a desktop frame takes OpenH264 4.5 ms in a session against 1 ms
    back to back.
33. **Load moves everything.** Runs of one build an hour apart differ
    by one to three milliseconds, so builds and products are only
    compared within alternating runs, with the load average beside
    them.
34. **A busy computer delays the threads, not the work.** Host and viewer
    on eight processors, 1080p motion at 60 frames a second, before and
    after the frame path's threads asked to run soon after they wake
    (a 0.5 ms slice and nice -5;
    [architecture](architecture.md#ahead-of-other-traffic-and-other-programs)),
    in alternating pairs. With eight busy loops on the same processors, four
    pairs at loads of 43 to 63: end to end p50 14.9 to 10.3 ms, p90 61 to
    34, p99 149 to 71, the later build ahead in all four. Without them,
    three pairs at loads of 53 to 67 that other programs made: p50 14.8 to
    9.7, p90 81 to 26, p99 184 to 73, ahead in two of three. The busy loops
    got as much done beside either build (10% more in one pair, 2% less in
    the other): the host's threads use about 6% of a processor, and only
    start sooner. **With processors to spare it is worth little:** fourteen
    busy loops on all sixteen, 0.1.6 against 0.1.7 in three pairs at a load
    of 27, gave p50 11.7 to 13.1 ms, p90 34.0 to 30.5, p99 59.7 to 58.7, and
    57.3 to 59.2 pictures a second.
