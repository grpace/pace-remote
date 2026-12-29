# Architecture

## For Humans

Pace Remote lets you use any computer you own from whatever device is in
your hand. This page is the blueprint: which pieces exist, what each does,
and why.

There are two roles, and a computer can play both. A computer you want to
reach runs a small program that shares it, the *host*: it films the
screen, sends its sound, takes your typing and clicks, and lets you run
commands and move files. The device you are holding runs the app, which
shows that screen and sends your typing and clicks back. One shared core
sits inside every app, so desktops and phones behave the same way.

Nothing of ours sits in the middle: Pace Remote has no accounts and no
servers. Your devices, which together are your *fleet*, talk to each other
like two walkie-talkies. They have to find each other first, and by
default Tailscale, a separate private-network service, introduces them.
The picture then travels between your devices, encrypted, directly
wherever the networks allow.

Each computer decides for itself who gets in, by checking one signed list
of your devices. The only other caller it admits is a guest you invited.

The page ends with what is built today and what is only planned, so you
can tell a design from a promise.

---

This document uses the technical words: the **root key** is what the apps
call the fleet key, the **roster** is your fleet's list, a **host** is a
computer being opened, and a **viewer** is the device opening it.

This is the design: a screen, a shell and files on every machine of a
fleet, for a person and, with the same access, for AI agents on their
devices. [Built and Planned](#12-built-and-planned) says what
exists, and [verification.md](verification.md) what has not been checked.
Related: [protocol.md](protocol.md), the wire format;
[security.md](security.md), the security model;
[performance.md](performance.md), measured numbers.

## 1. Principles

1. **Performance is a design input.** Native decode and present on every
   platform, frames kept on the GPU, no browser or JavaScript bridge in the
   media or input path, and latency measured on every change.
2. **Phones and tablets are a first-class way to do real work.** Native apps,
   native text input, fold and tablet layouts, at parity with the desktop.
3. **Security is enforced by the host, in code.** Who may connect lives in the
   signed roster, and every host checks it.
4. **Nothing of ours in the path.** No account, no cloud service and no relay.
5. **The fleet stays current by itself.** Signed updates, each machine updating
   itself, automatic rollback.
6. **One protocol, and it is ours to get right.** An open, specified stream
   protocol with hardware video for motion. No VNC or RDP listener to secure,
   and no compatibility mode to dilute it.

## 2. Components

```
                        ┌──────────────── your tailnet (WireGuard) ───────────────┐
 Client apps            │                                                          │   Host
 ┌──────────────────┐   │   QUIC  :47600/udp   control · input · video · audio     │  ┌──────────────────────┐
 │ native UI        │   │ ───────────────────────────────────────────────────────▶ │  │ pace-host           │
 │ core (Rust)      │───┤   SSH   :47601/tcp   shell · SFTP                        ├──│  auth · audit · SSH  │
 │ native viewer    │   │ ───────────────────────────────────────────────────────▶ │  │  capture · encode    │
 └──────────────────┘   │                                                          │  │  input · focus hints │
                        └──────────────────────────────────────────────────────────┘  └──────────────────────┘
```

| Component | What it is | Built with |
|---|---|---|
| Core crates | `pace-protocol` (wire format), `pace-network` (transport, keys, Tailscale, the fleet), `pace-ssh`, `pace-update`, `pace-sound`, and `pace-client`: the client side of a session and every flow a person walks through, shared by all the apps | Rust |
| Host | `pace-host`: one process in the user's session, kept running by a supervisor. As a service on Windows, or a system service on Linux and macOS, it also reaches the sign-in and lock screens (section 4) | Rust, with small C shims at vendor APIs |
| Desktop app | `pace-remote` (`crates/pace-app`) on Linux, Windows and macOS: a sidebar of your computers, four pages, and screens, terminals and files as each computer's tabs. `pace-viewer` is a screen in a window of its own (Pop Out) | Rust, egui (`eframe`) |
| Phone and tablet apps | `apps/apple` (iPhone, iPad) and `apps/android` (phones, tablets, foldables), on `pace-client` through UniFFI | SwiftUI and VideoToolbox; Kotlin, Compose and MediaCodec |
| `pace` | The same from a terminal (`crates/pace-cli`) | Rust |
| Shared desktop pieces | `pace-clipboard` (each system's clipboard, and a claim for a large copy), `pace-openh264` (which OpenH264 library may be used), `pace-sign` (the connected sign's mark, words and link to the app's icon), `pace-brand` (the brand kit's tokens, fonts and mark) | Rust |
| Checking and measuring | `pace-conform` (a scripted peer for each role, which checks a host or a viewer against [protocol.md](protocol.md)), `pace-measure` (the latency beacon, `pace-relay`, `pace-scene` and `pace-scope`) | Rust |
| Reaching a computer | The Tailscale app, or the Tailscale built into Pace Remote (`go/tailnet`, the program `pace-tailnet`); the local network; a port opened to the internet | Rust; Go (`tsnet`) for the built-in node |

## 3. Stream Protocol

One QUIC connection per session, on a UDP port of the host, reached any of
the ways in "Reaching a Computer" below. ALPN `paceremote/0`. The wire
format is implemented once, in the `pace-protocol` crate, because every
client embeds it. Up to eight devices may have a computer's screen open at
once ("Several Viewers of One Computer", section 4).

### Why QUIC

| Option | Verdict |
|---|---|
| **QUIC (chosen)** | Reliable streams for control, input, clipboard and files plus unreliable datagrams for media, on one connection. Mutual TLS gives app-level device identity on top of the tailnet. `quinn` lets us supply our own congestion controller, which is the part that matters on phones (below) |
| Raw UDP (as most game streamers do) | Lowest overhead, but we would rebuild reliability, multiplexing and key exchange. Kept as an escape hatch: video packets are framed so they can move to bare UDP without a format change |
| WebRTC | Solves NAT traversal and browser playback, which the tailnet already solves and we do not need. ICE, SDP, DTLS-SRTP and a conferencing-tuned jitter buffer are cost without benefit here. A guest in a browser gets the same QUIC instead, through WebTransport ([below](#a-guest-in-a-browser)) |
| TCP (VNC style) | Head-of-line blocking stalls video behind one lost packet |

The tailnet MTU is 1280, so QUIC packets are capped at 1200 bytes and path
MTU discovery is off. Video rides in datagrams of about 1150 bytes.

**A thread for a connection and its session, built.** A QUIC connection
and the streaming session over it run on the same thread
(`pace_network::QuicThread`), on the host and in every client. A stream
is a few thousand small packets a second, each batch passing from the
endpoint to the connection to the session; on a runtime with several
threads those three woke each other across threads for every batch,
which cost each end about two points of a core at 20 Mb/s
([performance.md](performance.md#findings)).

There are a few such threads. A host's listeners are on the first, and
so are its first four callers: viewers on one thread wake it for each
other, and four on one cost the host three points of a core less than
four on a thread each
([performance.md](performance.md#findings)).
The next four go to the next thread, up to half the processors and four
threads at most, and callers past that go where the fewest are. A
device that opens a computer takes a thread
for that session, and every connection the session makes is on it, a
reconnect too, for up to eight sessions at once: what one tab of the app
waits for while it connects (looking a name up, the fleet exchange, a
key in the device's hardware signing the handshake) holds up no other
tab's picture.

Nothing that runs on these threads may block, since everything else on
the thread waits with it: slow work goes to a blocking thread or stays
on the program's own runtime, as terminals, file transfers and the
fleet's changes do. What a session used to do there and no longer does:

- **Who is admitted.** A host judges a caller's key in the handshake,
  which runs on these threads, against the roster as a thread of its own
  last read it (`pace_network::fleet::Watched`): read again before the
  next decision whenever this process changed the fleet's folder, within
  half a second of another program changing it, and by the handshake
  itself if that thread has stopped looking. A roster that cannot be
  read admits nobody. A caller let through is judged again from the
  folder as it is then, before anything is opened for it.
- **Threads that are waited for.** The sound capture's, a viewer's
  microphone's and the game controllers' threads end on their own after
  a session; a blocking thread waits for them.
- **Files.** The last screen chosen (on the host and in each client) is
  kept in memory and written behind each change; the record of who ended
  whose session, the room left on a disk and the Downloads folder are
  asked on blocking threads; a big clipboard is looked through there
  too.
- **The log.** Lines logged on these threads go through a queue to a
  thread that writes them, and are dropped, and counted, when it is full
  (`pace_network::log`); every other thread writes its own lines, so
  what a program says before it exits is written.
- **Sound.** Packets are left in an inbox the audio device's thread
  empties (`pace_sound::Inbox`), so the network never waits for a
  decode.

### Channels

| Channel | Carrier | Notes |
|---|---|---|
| Control | The second bidirectional stream (the fleet exchange has the first), length-prefixed JSON | Hello, capabilities, mode changes, keyframe requests, stats, focus hints |
| Input | Viewer-to-host stream, fixed binary events | Ordered and reliable so key-up never passes key-down. Keys are USB HID usage codes (physical, layout-independent); a text event carries UTF-8 from phone keyboards and IMEs. Pointer is absolute or relative (games). Game controllers arrive and leave here, and their button changes travel here too (below). Touch and pen with pressure are planned |
| Fresh input | Viewer-to-host datagrams, to a host that takes them (built) | A controller's whole state and relative pointer motion: only worth having fresh, so a lost packet must not hold back the samples after it. Sequence numbers drop old ones; [protocol.md, 6.2](protocol.md#62-input-datagrams) |
| Video | Datagrams: 32-byte header + fragment | Frame number, fragment index and count, parity count, keyframe flag, capture timestamp. One encoded frame = k data fragments + m parity fragments |
| Resend requests | Viewer-to-host datagrams: 10-byte header + fragment indices | Which fragments of which frame to send again |
| Audio | Datagrams: 20-byte header + Opus frame + a copy of the previous frame | **Built** (see "Audio" below). Kind 3; sequence number and capture timestamp on the video frames' clock. Never resent |
| Cursor | Control messages for its shape, datagrams for its place | The shape is sent when it changes; the viewer wears it on its own pointer, which never waits for video. Its place goes, as a datagram (kind 9), to every viewer that is not the one moving it, so a device that is only watching sees the pointer ([protocol.md, 6.3](protocol.md#63-where-the-pointer-is)) |
| Clipboard, files | Bidirectional streams below control and input in priority: a sharing channel, then one stream per clipboard fetch or file | **Today:** text and PNG images both ways, files and folders dropped on the viewer saved in the host's Downloads, and files dragged out of the picture onto the viewing device. See "Clipboard and Files" below. The app's Files tab moves files both ways over SFTP (section 6) |

### Clipboard and Files

**Built** (`pace_protocol::share`, the host's `clipboard`, `files` and
`share` modules, the viewer's `clipboard`, `files` and `share`, and
`pace-clipboard` for each system's clipboard). None of it travels on the
control stream or near the video:

- **Streams of their own.** After `Welcome` the viewer opens a sharing
  channel and says hello; the host answers with what it allows. Each
  clipboard fetch and each file then gets a bidirectional stream of its
  own. Every sending half has quinn priority -10, below control and input
  at 0, and quinn writes video datagrams into each packet before any
  stream data, so a 2 GB file waits behind frames and keys, not the
  other way round. Files travel from the viewer to the host, the other
  direction from the video, so on a link with separate up and down queues
  (most cellular and home links) a transfer does not delay frames; it
  delays the viewer's input and ACKs. Two things follow: the host's rate
  controller steers by the one-way delay of its video, not the round trip
  (see "Loss, Pacing and Rate Control"); and the viewer meters an upload
  by the queue it causes, as LEDBAT meters a background transfer
  (`pace_network::share::UploadBrake`): it speeds up while the round trip
  is within 15 ms of its floor and slows down past that, by as much as it
  is off, so it settles where a key or a click waits about that long
  behind the file and no longer. (It held its rate up to 60 ms until
  2026-12-16, and over a 20 Mb/s uplink one click in ten then took 227 ms
  to show where it takes 96; [performance.md](performance.md#findings),
  finding 21.) The input stream itself is first among this device's
  streams, ahead of control.
- **Clipboard: announced, then fetched.** When one side's clipboard
  changes it sends a small offer on the channel (kinds and sizes: UTF-8
  text and PNG, each up to 32 MiB; what a copy held over that, or an
  image refused by its pixels, is said with `clipboard_not_carried`, so
  the viewing device can tell its user). An offer of up to 256 KiB is
  fetched at once on a new stream and put on the other side's clipboard: it
  costs less than a frame, a paste of it needs no round trip, and it stays
  after the session. Content
  that came from the other side is recognized by a digest and never
  offered back, and a fetch that finishes after a newer offer is thrown
  away. Each side offers only what is copied during the session, never
  what its clipboard held when the session started, so connecting hands
  nothing over and replaces nothing. The desktop viewer offers a change
  only while its window has the keyboard focus; something copied in
  another program is offered when the user comes back to the window. The
  phone offers its clipboard only when the user presses Paste.
- **A large copy is claimed, and crosses when something pastes**
  (`pace_clipboard`). The side that heard the offer takes its clipboard and
  lists the kinds offered, with no bytes behind them; the first program to
  paste a kind starts the fetch, and later pastes reuse it. Nothing a paste
  waits for runs on a window's thread. SDL serves a paste on the
  viewer's, and the desktop app reads and writes its clipboard through
  `arboard` on a thread of its own, so a program slow to hand over a copy
  never stops its window; neither holds a claim: another thread does, with X11
  selections, `ext-data-control` or `wlr-data-control`, or Windows' delayed
  rendering (marked to keep clipboard history from fetching it). AppKit
  asks for promised data only on a program's main thread, so a Mac's claim
  is held by a small *keeper* process, the same program started again,
  which asks its parent over a pipe. In a system service the helper in
  the person's session holds the claim and asks the service for the bytes
  (`ClipWanted`, `ClipData`). Where nothing but SDL can hold the clipboard
  (GNOME on Wayland), and on phones, whose app is in the background when
  another app pastes, a copy comes at once. A claim ends with its session,
  and the clipboard is then emptied rather than left holding a promise. A
  paste that cannot be served fails there and is said on the viewing
  device.
- **The host's clipboard** lives on one thread for the life of the
  process, so content a viewer sent stays pasteable after the session
  ends. On X11 it is the CLIPBOARD selection (PRIMARY is left alone),
  watched with XFIXES selection notices, read and served with INCR for
  anything over 1 MiB, as `UTF8_STRING`, `text/plain;charset=utf-8`,
  `TEXT`, `STRING` and `image/png`. On Windows it is `CF_UNICODETEXT`
  (line ends converted) and the registered "PNG" format, polled through
  the clipboard's sequence number, with a `CF_DIB` bitmap put beside an
  image for programs that paste only bitmaps, and a bitmap copied alone
  sent as PNG. On macOS it is the general pasteboard, polled through its
  change count, with text as UTF-8 and images as PNG (a TIFF copied
  alone is sent as PNG, and an image put on it goes as PNG and TIFF);
  since macOS 15.4 a program that reads it unasked is asked about, so
  the host reads only while allowed (macos.md, Clipboard).
- **The viewer's clipboard** is SDL's: text through its text calls, PNG
  as `image/png`, changes from `SDL_EVENT_CLIPBOARD_UPDATE`. SDL hears of a
  change on Windows only when the focus returns, so there the window also
  polls the clipboard's sequence number. On an X11 window a copy is read
  on a thread of its own with its own connection (`x11_clip`), so a large
  one does not stop the picture while its owner hands it over.
- **Files** come from SDL's drop events: each dropped file, and each file
  of a dropped folder with the folders it is in, is sent on its own stream
  (links inside a folder are left out), one batch at a time, with progress and then the outcome in
  the window ("3 files sent to desk's Downloads"). The host saves into its
  user's Downloads folder (`XDG_DOWNLOAD_DIR`, then the system's Downloads
  folder, then `~/Downloads`). The name the viewer sends is untrusted:
  only its last path component is kept, characters Windows refuses become
  `_`, names Windows reserves get a `_` in front, and an empty or
  dots-only name is refused, so the file always lands directly in
  Downloads. A taken name gets " (1)", " (2)" and so on, and the file is
  created only if it does not exist, so nothing is ever replaced. A file
  that does not arrive whole is deleted. A dropped folder arrives whole:
  each file names the folders it is in, held to the same rules, a link
  inside is left out, and a folder dropped twice merges.
- **Files dragged out of the picture** (`drag` on the host, `drag/` in
  the viewer). When the pointer leaves the window with the left button
  held, the viewer asks once what is being dragged. On X11 a program that
  drags takes the `XdndSelection`; one taken during this press means a
  drag, and its files are read the way a drop target reads them, from a
  window of a few pixels put under the pointer for a moment, because
  toolkits answer only with the timestamp of a position they sent. Windows
  has no call for it either, so a nearly invisible OLE drop target goes
  under the pointer the same way. A Mac's drag pasteboard says it through
  its change count. Wayland shows a drag only to the window under the
  pointer, so the viewer says so. The viewer then presses Escape on the
  host, which cancels the drag there on every desktop, lets go of the
  button, and starts a drag of its own system's kind: XDND,
  `wl_data_device.start_drag` (with a `wl_pointer` of its own for the
  press's serial, which SDL and winit keep to themselves), OLE's
  `DoDragDrop` on a thread of its own, or AppKit's file promises. The
  files start coming at once, and a drop waits for them. The host's names
  are held to the same rules as a dropped file's (one name, never `..`, a
  device or a bidirectional control), and only that safe name is used as a
  file name: a Mac's file promise names it, writes only to a plain name in
  the folder the drop chose, and never replaces what is there; one item
  brings at most 100,000 files and folders. Only a drag begun
  during this viewer's own press is offered, only the latest offer's
  files can be fetched, a guest gets none, the `file-drop` setting covers
  this direction too, and in a service the person's helper does the
  reading, with their rights. An iPad or Android tablet cannot start a
  system drag from a touch already under way, so a press carried to the
  picture's edge brings up a chip to lift into another app.
- **Switches on the host.** The `clipboard` and `file-drop` host settings
  (or `--no-clipboard` and `--no-file-drop` for one run) turn each off; the host's answer to the viewer's hello
  says so, and the viewer tells the user instead of failing silently.
  The clipboard setting is followed during a session: the share job
  attaches to the clipboard thread or lets go of it, and says `allowed`
  again.
- **Switch on the viewing device** (built). Share the Clipboard in
  Settings is the default for each new session (`pace open
  --no-clipboard` for one run); the Session Bar's switch, on every app,
  changes it for that session alone (`Session::share_clipboard_here`),
  and Settings changing later leaves open sessions as they are. It lives in
  `pace_network::share::ClipboardSwitch`, which each connection's sharing
  job follows: off, nothing is offered or taken, and the `hello` says so
  (again when it changes), so the host attaches to its clipboard only
  while both ends share it.

### Loss, Pacing and Rate Control

The viewer shows the newest complete frame at once, with no jitter buffer.

**Four layers of recovery, cheapest first:**

1. **Parity.** Each frame carries Reed-Solomon parity fragments (`reed-solomon-simd`,
   GF(2^16)), 15 percent by default. Any k of the k + m fragments rebuild it with no
   round trip.
2. **Resend.** What parity cannot rebuild, the viewer asks for in a small datagram, after
   a reorder window of an eighth of the round trip (at least 1 ms). A request unanswered
   after a round trip is made once more. The host keeps its last 64 frames (at most
   32 MiB).
3. **A frame the viewer has.** Frames after an incomplete one are held for about two round
   trips, then dropped, and the viewer says from which frame on it has nothing, in a
   datagram it repeats until answered. The host answers with a *recovery frame*: one that
   refers only to frames the viewer has, so the picture stays as sharp as the stream was.
   NVENC (H.264, HEVC and AV1) invalidates the lost frames and refers back to an older one
   of the 16 it keeps (8 for AV1); VideoToolbox (H.264 and HEVC) and OpenH264 refer to a
   long-term reference every viewer said it decoded, as their receiver reports name the
   newest frame each handed its decoder. An H.264 recovery frame skips frame numbers, which
   only some decoders take: each viewer decodes a probe stream with a loss in it, says in
   `hello` whether its decoder took it, and a viewer whose decoder did not is answered with
   a keyframe. A viewer that lost several frames whole, as in an outage, asks at its first
   resend round too, ahead of the resends. So does a viewer whose picture preset puts
   motion first (Games, Balanced on a screen that shows 120), for any loss
   parity cannot mend, where a resend would take more than two frames to come, and that
   round is its only one (`Reassembler::set_present_first`): a frame sent again a round
   trip later is a picture shown late, and a second round another round trip, where the
   recovery frame is the present. At a 40 ms round trip with 5% loss the worst frame took
   57 ms to cross against 107 to 111
   ([performance.md](performance.md#findings), finding 20). From the request until the answer is queued, the
   host sends that viewer nothing the answer skips: what waits for it is dropped, the frame
   being sent stops, and skipped frames are not sent again. One recovery frame answers every
   viewer that asked ([protocol.md, 7.5](protocol.md#75-receiving-hold-back-give-up-and-recovery)).
4. **Keyframe**, where a recovery frame cannot be had: VA-API, AMF and Media Foundation,
   an H.264 decoder that does not take one, and a loss further back than the encoder
   keeps. The viewer also asks for one
   before its first, when its decoder fails, and after a second without an answer. The host
   answers at most every 250 ms, unless one is already on its way.

**Parity follows the loss.** The rate controller raises it (5 plus three times the loss
percentage, up to 50) on a path whose queue is empty, which is a lossy radio link, and
halves it while the path itself is the limit. A target held down for loss alone (below) is
on a path that is not full, so parity follows the loss there too.

**Rate control is delay-based** (`pace-host`'s `rate` and `steer`, `pace_network`'s `pace`).
Loss-based controllers fill a cellular link's queue before they back off. The controller
owns one number, the target for everything the session sends, between `min-bitrate`
(300 kb/s) and the cap. The cap is the owner's `bitrate` where they chose one. On `auto`, the
default, it is what full-screen motion needs at the picture's full size and frame rate
(`session::Motion::enough_kbps`, [measured](performance.md#bits-for-motion)), worked out again
when either changes; a preset may ask for more (Work does), up to 100 Mb/s, and a guest gets 20 Mb/s at
most.

- **What it reads**, ten times a second: the viewer's receiver reports
  ([protocol.md, 7.8](protocol.md#78-receiver-reports)), QUIC's round trip and losses, and
  how long frames waited in the host. The queue is the one-way delay over its 10-second
  minimum, so the clocks need not agree.
- **What it decides.** A queue lowers the target only when it persists: two samples past
  15 ms with the latest past 40 ms (20 ms at a limit the path has shown). The cut puts what
  the host sends (the target, with parity, headers and what an encoder adds on a busy picture)
  at 0.85 of what the viewer received, and no lower than 0.85 of what agreeing trains read
  (below). A
  cut is undone if the queue clears while the screen sent less than the lowered target,
  because then the queue was not this stream's. Nothing is cut while the link is quiet (an
  outage or a stall beginning): what the viewer received then stopped short.
- **How far one cut goes.** What the viewer received is the path's word only when the stream
  used its target and was sent clearly more than arrived (1.2 times, in each of the last two
  ticks), or frames' trains agree. A screen that sent little received what it was sent: its
  first cut goes to what the path proved in the last two minutes, any later one takes at most
  half (`CUT_MOST`), and no limit is learned from either, so the target is back as soon as the
  queue is gone.
- **Loss alone** lowers nothing unless it passes a fifth of the packets, counted over every
  packet sent since the last report, on a stream that uses its target. Then one cut asks
  whether the rate is what loses them (`rate::LossTest`), and it is read a second later: loss
  fallen to under three quarters of what it was means a link that drops what it cannot carry
  without queueing it, and what got through is the path's limit. Loss that stayed as it was is
  the radio's own: the target goes back where it was, and that loss is parity's business until
  it ends (under a tenth). A cut for loss is never undone as a queue's cut is.
- **Said once.** A stream said to be reduced is said to be at full quality again only after
  two seconds of being so (`rate::Reduced`), in the log and to the viewer; the pacer's word
  that the network is the limit (below) holds the same way.
- A queue under 12 ms lets it climb, the time since its last growth at
  a time, so a late report does not slow it. Without reports for a second it holds the
  target, then relearns the path. A viewer that never reports, or stops reporting while it
  still acknowledges what it is sent, is steered by QUIC's round trip over its 10-second
  minimum instead.
- **Trains: every frame measures the path.** The host sends a frame's datagrams as a burst,
  so a slower link spreads them and they arrive at the link's rate. The viewer reports that
  rate (`train`, for frames of four datagrams or more). Readings that agree and sit under 1.5
  times the target are the path's rate. Then what the host sends **cruises under the limit**
  instead of climbing past it: at 0.85 of it, climbing 0.02 a second toward 0.93 while the
  queue stays empty (under 5 ms), nothing is lost and the readings agree within 15%, and
  straight back to 0.85 at the first queue or loss (`Controller::adapt_cruise`). The reserve is
  for a viewer that reads its datagrams late, whose trains read fast, and a frame larger than
  the rest ([performance.md](performance.md#findings), finding 15). The start never passes a
  reading, and three readings of 1.25 times the limit mean the path got faster. Readings that disagree (jitter, a radio's stall)
  decide nothing, and neither do those of a light screen, whose frames are a few datagrams
  that a radio's slots spread out: what the host sends has to come near a reading, or a
  **burst** of 40 ms at that rate has to agree (`Controller::burst`). Bursts also ask again
  about a limit that was found, after 1 s, 2 s and so on, so one that was a moment's does not
  hold a screen that sends too little to disprove it, and raise the proof (below) for a screen
  that sends too much to be probed and too little to prove more.
- **Proof.** The target never exceeds 1.5 times the most the viewer received in a report over
  the last two minutes, so the first scroll after an idle stretch cannot send a burst the path
  never carried.
- **Probes.** While the screen is idle, the host proves more with 200 ms of datagrams at the
  bound, about once a second, until the cap. Two probes that get under 70% through have found
  the limit. A metered viewer gets no probes. A proof that would be forgotten is refreshed at
  most every 100 s.
- **The start.** 4 Mb/s (2 for a metered viewer), climbing sixteenfold a second while the
  queue is empty. A reconnect within five minutes starts at its last rate when that was lower.
  For a device the host knows nothing of, while the picture opens, a probe of what 50 ms at the
  start rate comes to crosses the path as one burst, a train, with QUIC's window already at the
  start rate so that the whole probe leaves at once; a path that reads under three quarters of
  the start starts at 0.85 of its reading, first keyframe included, rather than at a rate it has
  to queue ([protocol.md, 7.8](protocol.md#78-receiver-reports)). The proof binds two reports
  after the first video arrives: the probe and the first keyframe's start prove nothing either
  way.
- **How the target is spent** (`rate::Ladder`): sound, then parity, then the encoder's bitrate,
  changed live with no keyframe. Parity is 15% of a frame's datagrams, rounded up; on a path
  that is the limit and has lost nothing for 3 s it is 10% (a frame of seven datagrams then
  carries one more, not two), and the full share again at the first loss. Below 0.015 bits per pixel the frame rate halves (60, 30, 15).
  Last, the picture shrinks to 75%, then 50%. Each step waits a second to go down and three to
  come up; a session that starts at a rate measured for its path (the start probe's, or its last
  session's) starts on the step that rate affords.
- **An encoder that can't keep up** (`rate::host`). The capture thread times each frame of a
  changing screen, from the grab to the cut into datagrams, and each viewer's steering reads
  it ten times a second. Frames that take 95% of their slot or more, one after another with
  no rest between, for a second of motion, mean this computer makes fewer than it is asked,
  each late by the one before: the ladder then asks for 0.85 of the frames a second it does
  make, with at most 0.2 bits a pixel, and the viewer is told the picture is lower for the
  computer's encoder, not for its connection (`rate.encoder`,
  [protocol.md, 5.2](protocol.md#52-session-messages)). Frames with time to spare between them
  say nothing, however long each takes: a GPU's encoder clocks down when it has little to do.
  After 5 seconds of motion every frame is asked for again, to see, then after 10, up to 80.
  A Mac's media engine, which no game shares, is asked for all it makes, and only once that is
  under 60 a second. By frame rate alone, whatever the viewer would give up first: a frame
  fewer is that much less work for any encoder, a smaller picture took OpenH264 as long, and a
  new frame rate needs no keyframe. When frames show room for 1.25 times the limit it is
  raised. This is every encoder's, on every system: a GPU's beside a game that takes the GPU,
  as much as OpenH264 beside one that takes the processor.
- **The bitrate is for the frames really made.** An encoder gives each frame the bitrate's
  share of one slot, so it is told the frame rate frames come at (`Encoder::set_rate`): the
  one the links call for, or fewer when the computer makes fewer, or when the screen's own
  pictures come less often than the stream's slots (a 60 Hz monitor or a 60 frames a second
  game under a stream of 120). There the capture also keeps the screen's pace: it waits for
  the next picture when one is due rather than encode the last one again in the slot between
  (`frames::Cadence`), which was half the encoder's work. OpenH264's own rate control counts
  on 60 frames a second at most, so above that it is told proportionally less.
- **An encoder on the processor** is opened for a 1080p picture's pixels at most (a 720p one's
  on four processors or fewer), at whatever frame rate the viewer asks: a 4K frame takes
  OpenH264 28 to 37 ms on an i5-12600K (`encode::software_pixels`).
- **Pacing** (`steer::Pacer`). A frame's first datagrams leave at once, 16 KiB at most
  (thirteen datagrams), and the rest at eight times the target, so a frame of average size
  is out within an eighth of its interval and a keyframe does not fill the path's queue.
  **Gently**, at twice the target, in two cases. The network is the limit (the path showed
  one, or the frame rate or size is lower for the bitrate's sake): more at once would only
  queue. Not when a decoder or this computer's encoder is what holds the picture down, over
  a path with room. Or the path loses more than 1% of what it is sent (`rate::Gentle`): a
  path can be fast and still hold little (a tunnel's relay, a phone's radio, a router with
  a short queue), and then drops the rest of a frame that arrives at once, with no delay to
  show for it and nothing a cut of the rate would mend. Gentle pacing lasts 30 s past the
  last such loss, and twice as long each time the loss is back within 10 s of its end (up
  to 16 minutes), so a path that drops bursts is tried loosely ever less often, while a
  radio's own loss costs the largest frames a few milliseconds
  ([performance.md](performance.md#findings), finding 19). A viewer in Games
  (`Hello::delay_first`) that still loses is then sent 70% of its ceiling to
  see whether that is what the path drops: kept where it halves the loss, given
  back within three seconds where it does not, and tried again a minute later
  (`rate::SendsLess`). Resends take their turn in the
  same bucket, ahead of the frame being sent. What QUIC holds unsent is kept to about
  30 ms, and QUIC's own window follows the target.

**No picture.** The capture thread counts grabs and encodes until a frame goes out. After 3 s
a watchdog says which stage is producing nothing, in the log and in `host_stats`'s
`no_picture`, and the viewer shows "No picture from <host>" with what to do.

**Outages and reconnects** (`pace_network::reconnect`):

- The idle timeout is 30 seconds, so a shorter drop does not end the session. A first
  connection waits up to 10 seconds for an answer, with a fresh handshake every 3.3
  (`pace_client::net::first_connect`), so a blackout of a few seconds at the start (a
  tunnel's own handshake retried after 5 s) does not read as a computer that is off.
- **A host that restarted says so at once,** through stateless resets derived from its device
  key.
- **A silent session tries a fresh handshake beside it.** After 3 s with nothing from the host
  (pings go twice a second), the viewer tries a new handshake to the same address every 2 s,
  keeping the old connection (`pace_client::net`, `PROBE_AFTER`). A host that answers it while
  the session still hears nothing has restarted where its resets do not reach, or its old path is
  dead: the session is given up at once and a new one opened, instead of waiting out the idle
  timeout. A host that answers nothing either (asleep, off, or this device's network out) is
  waited for as before, and a host that stalled and came back (6 s stopped, on the stand-in fleet)
  keeps its session. A guest's session does not try: a guest door takes a connection that proves
  no invite for a stranger's.
- **What waited through the outage is dropped.** Video sent 500 ms ago with nothing acknowledged
  marks the outage: the host stops, drops what it captured, and the next frame is a keyframe.
- **A short outage costs one recovery frame.** Nothing acknowledged for a round trip and a
  quarter plus 35 ms makes the link *quiet*: QUIC lets out a probe every 10 ms past its full
  window, the host keeps at most four packets waiting in QUIC behind it, and the capture waits
  (`Viewer::link_quiet`). The first probe across after the link returns shows the viewer the gap;
  it asks for a recovery frame, and the host drops what it holds that the answer skips and
  captures the screen as it is then; where the viewer has nothing to ask, the host asks its own
  encoder when a quiet spell of 30 ms or more ends. Hearing the viewer after 150 ms of silence
  ends the quiet at once, so the capture starts again then, not at QUIC's next probe, and its
  first frame is that recovery frame: after a 1 s outage on H.264 the picture is back in 86 ms. The rate reads neither loss nor delay for
  two round trips and 300 ms after a silence of 150 ms or more: they are the outage's. With a
  150 ms outage every 3 s on a 40 ms round trip, screen-to-screen delay is 114 ms at the 99th
  percentile against Sunshine with Moonlight's 142.
- **The link's return is heard from the first packet.** The host probes with small datagrams,
  the viewer sends empty reports when it hears nothing, and QUIC's window opens at the first
  word. A fresh picture comes 55 ms after a 1 s outage, on a 40 ms round trip.
- **A silent viewer's keys are let go** after a second.
- **Attempts.** One that hears nothing in a second starts afresh a quarter of a second later;
  after a minute of no answer they come every 5 s. Waking from sleep, a network change, or a key
  press cuts a wait short.
- **A picture nobody sees is sent nothing.** A tab behind another, the app's window minimized
  or hidden in the tray, and a viewer window minimized say so (`stream_hidden`): the host sends
  that viewer no video and, if nobody else views, grabs and encodes nothing, while the session
  and its sound, clipboard and input stay. Shown again, it is sent a keyframe of the screen as it
  is then: the host hears of it 9 ms after the click on the tab, and the first frame arrives
  21 to 26 ms after the word on loopback. The phone apps have said so in the background since
  they were made.
- **A new picture preset changes the stream, not the connection** (`preset`): the host steers
  that viewer to the new frame rate, cap and order of what gives way from its next tick, and
  where the picture's size changes with them (above 60 frames a second it is held to a
  1080p-class size) opens an encoder for it beside the one in use and changes at a keyframe.
  Until 2026-12-15 a preset connected again: 70 to 85 ms without a frame on loopback, about
  240 ms over an 80 ms round trip, and every other device saw the device leave and come back.
  `preset` and `view` go only to a host whose `welcome` lists them (`takes`, protocol section
  13): a host of 0.1.0 gets a reconnect for a preset, as before, and a window's size only in the
  next `hello`, which it ignores.
- **The picture waits a moment for its device.** When the last viewer leaves, the screen and the
  encoder stay open five seconds for that device to come back to, grabbing and encoding nothing:
  a reconnect then finds them open rather than spending 100 to 400 ms opening them. The privacy screen ends at once unless the device said it was connecting
  again at once (`viewer reconnecting`); a made screen stays only for a device that did not
  choose to leave. Any other device opens a picture of its own.
- **Hello beside the exchange.** A reconnect to a host pinned by its key, while this device holds
  what both held when they last compared rosters, finishes its side of the fleet exchange at
  once and says `Hello` beside it: one round trip fewer.
- **Left alone on purpose.** QUIC migration (the tailnet address does not change) and 0-RTT (a
  resumed session would skip the certificate exchange that decides who is admitted).

### Ahead of Other Traffic and Other Programs

Two things delay a packet or a frame that are neither the network's rate
nor the codec's work: a queue it waits in behind a download, and a
processor busy with something else.

**The mark.** Every packet of a connection is marked as real-time video
(DSCP CS4), which Wi-Fi carries in its video class, ahead of bulk traffic,
at this computer's radio and at an access point that passes it on. Video,
sound, input and a file dropped on the session share one connection and
often one packet, so they share the mark: marked differently they would
overtake each other, and QUIC takes an overtaken packet for a lost one.
Inside the connection a file goes last. The terminal and SFTP are SSH, on
sockets of their own, and are not marked. `pace_network::mark` says how each
system is told, and why it is this value.

| Path | What Wi-Fi and the network see |
|---|---|
| Local Network, or open to the internet | The mark. Most internet providers clear it at their edge, which harms nothing |
| The built-in Tailscale | The mark: the node sets it on its own packets, SSH included, since one tunnel carries both |
| The Tailscale app | No mark. The packet on the air is Tailscale's, which it sends unmarked, and Pace Remote's is encrypted inside it |

A network that drops marked packets does not break a connection. The
handshake goes unmarked, and an end that hears nothing acknowledged for a
second goes on without the mark: two or three seconds in all, once, as each
end finds out in turn.

**The threads** a picture, a key press or a sound passes through, on both
ends, ask to run soon after they wake, and not for a larger share of the
processor: a host shares the computer with the game it streams. None takes a
real-time class, in which a fault can hang the machine, and a host that
encodes in software asks for no priority over the game at all.
`pace_network::frame_path` says what each system is asked for.

### Reaching a Computer

#### For Humans

A computer can be reached three ways, and its owner chooses which are on.
Tailscale, the default, is a private network of only your devices, so the
computer is invisible to everyone else. It works through the Tailscale app
or, where there is none, through a Tailscale built into Pace Remote that
you sign in to. Local Network lets devices on the same Wi-Fi or cable find
the computer. Open to the Internet is for a computer whose router you have
set to pass connections in from outside, and it sits behind a warning.

Think of them as three roads to one house. The roads differ in who can
walk up to the door, and the Tailscale road also checks that a caller is
one of your own devices. But the door has the same lock on every road:
only a device on the signed list of your devices, your fleet, or a guest
you invited, has a key.

---

There are three ways to a computer, and each ends in the same handshake: mutually
authenticated TLS in which the caller proves a device key the fleet's signed roster
lists. That is the lock on every one of them (`pace_network::reach`).

| Way | When | What else the host asks |
|---|---|---|
| **Tailscale** (recommended, the default) | The Tailscale app is connected on the machine, or its person signed in to the Tailscale built into Pace Remote | Tailscale, whether the caller is a device of the same user (`WhoIs`) |
| **Local Network** | Its owner turned it on for that computer (`local-network`) | That the caller's address is a local one |
| **Open to the Internet** | Its owner turned it on, past a warning (`open-to-internet`), and forwards the port | Nothing |

A host opens one listener for each way that is on, all with the same key policy;
a session arrives with the way it came, which decides what else is asked
(`pace_network::reach::Listeners`, `Way::asks`). SSH is served the same ways
(`pace_ssh::server`). A change to the ways (a setting, Tailscale connecting, an
address that moved) is noticed within five seconds. Only what changed is closed and
opened, so a session on another way carries on. Local Network and Open to the
Internet hear IPv6 on one `::` socket beside their IPv4 ones; a caller to the local
network's must be in a range or an IPv6 subnet of this machine (`reach::is_nearby`).
[security.md](security.md#what-each-way-in-asks) is the threat model of each.

**Tailscale, through either.** One type, `pace_network::tailscale::LocalApi`, asks the
Tailscale in use for this device's tailnet addresses, the tailnet's devices and
`WhoIs` for a caller. Which one is in use is the data folder's choice
(`pace_network::tailnet`; `pace tailnet`, and Tailscale in the apps' Settings):

| | When | How |
|---|---|---|
| **The Tailscale app** (preferred) | Installed and connected on the machine | Ordinary sockets bound to the machine's tailnet address; `WhoIs` and status from the Tailscale daemon's local API. No second node, no extra key to expire, and the kernel's network path |
| **The built-in node** | No Tailscale app (once its person signed the node in), or chosen in Settings | `pace-tailnet`: Tailscale's embeddable node, `tsnet`, in a small Go program ([go/tailnet](../go/tailnet/README.md)). Its tailnet address exists only inside that program, so sockets on it are relayed to the Rust programs over loopback, each datagram with the caller's tailnet address in front; `WhoIs` and status come from the node's own local API, the same one the app serves |

On a desktop one `pace-tailnet` runs for a data folder, started by whichever
program needs it first and shared by the host, the app, a viewer window and the
`pace` command, each of which holds it by a connection to its control port. On a
phone the same Go code runs inside the app (gomobile), and the Rust core reaches it
the same way. The node signs in on Tailscale's own page (the address is handed back
and never opened by itself) or with an auth key, can use a control server other than
Tailscale's (headscale), and sends Tailscale no logs. `tsnet` is Go because
Tailscale's own Rust port (`tailscale-rs`) is still a preview with no compatibility
guarantees and no phone support.

**With a system service, the node is the service's.** A computer's host that starts
before anyone signs in (Linux and macOS system service, Windows service) has to be on
the tailnet with nobody there, so the service holds the computer's one node:

| Question | Answer, and why |
|---|---|
| Which identity? | **The owner's node moves to the service**, as the host's key does, and moves back when the service is turned off. A second node would be a second device under another name, and the fleet knows this computer by the first. Moving it keeps the device, name and address, needs no browser, and never has two copies running |
| Signed in how? | Already, when the owner had signed it in. Otherwise the owner signs it in through the door, on Tailscale's page opened on any device or with an auth key from a file (`pace tailnet sign-in`), which also works over SSH on a headless computer |
| Where does it live? | `tailnet` in the service's own folder: `/var/lib/pace-remote/tailnet` (the `pace-remote` account alone), `/Library/Application Support/Pace Remote/service/tailnet` (root), `%ProgramData%\Pace Remote\service\tailnet` (SYSTEM and administrators) |
| Reboot and update? | The service starts the node with the computer and brings it back from that folder. A node whose program an update replaced leaves within 30 seconds and its holders start the new one, so Tailscale's fixes arrive with Pace Remote's |

**The door.** The owner's own programs (the app, a viewer, `pace`, the helper that serves
their SSH) still need the tailnet, and may not hold the identity. They reach the service's
node through a door that can use the tailnet as this device (open a port, connect out, read
status, ask `WhoIs`) and cannot read the identity, sign the node out, or move a signed-in node
to another tailnet. On Linux and macOS the door is a Unix socket where the kernel names the
caller and only the owner's account is answered; on Windows it is a file in `service`, which
only that account, the system and administrators can read. An administrator changes the node
itself with `sudo pace tailnet` (Windows: an administrator's prompt).

**The local network.** A host listens on each of its local network addresses and
says it is there with DNS-SD (the service `_paceremote._udp`, over multicast DNS):
its port, and a tag made of its fleet and its host key that only a member can work
out (`pace_network::lan`). A desktop looks with its own multicast DNS (`mdns-sd`); a
phone asks its system (Bonjour, `NsdManager`), which needs no permission to send
multicast. What is found is only where to try.

**Finding a computer** (`pace_client::ways`, and `pace_cli::resolve` for the
command): its name among the tailnet's devices first, so a machine of the same name
elsewhere cannot stand in for one; then ordinary DNS, held to tailnet and local
addresses; then where it says it is on the local network. With more than one place
to try, each is knocked on at once and the first to answer with the roster's key is
used, the tailnet's when both do. A device goes to a public address only when its
person wrote that address out for that computer. The host's pinned key is checked
whichever address is used. The local network is listened to from the moment the app
or a viewer starts, beside opening the decoder; a session that has a place already
gives the local network a glance of 0.3 s, and waits up to 1.2 s only when it has
nowhere else to go. Until 2026-12-15 it waited 1.2 s whenever its program had only
just begun listening, which every viewer window opened from the app had: about 1.25 s
of every open before connecting at all.

**Joining** works the same on each: the join code carries the address the new
machine waits on, which is its tailnet address or, with no tailnet, its address on
the local network.

**A computer with no tailnet.** One that is set up, joins or starts sharing with no
tailnet in use would be reachable from nowhere, so Local Network is turned on then
and the flow says so (`pace-host settings without-tailnet`, which `pace join
--share`, `pace share on` and the apps' flows run). A value its owner set is kept,
off included, and so is a computer already open to the internet.

**Through the system's firewall.** Windows Firewall has rules for each way, for the
stream and for SSH: tailnet addresses, `LocalSubnet`, or any address. A way's switch
writes and removes its rules, with an administrator's approval, and `pace doctor`
checks the ones in use. The macOS application firewall goes by program, not address,
so one answer covers every way, and `pace doctor` says who a block keeps out.

**A host must not fall off the tailnet.** Two things are checked at
setup, shown in the app, and reported by `pace doctor`:

- **Key expiry is off for the host.** A device whose Tailscale key
  expires leaves the tailnet until someone signs in again at the machine,
  which defeats a machine nobody sits at. `pace doctor` (and This
  Computer in the app, which runs it) flags a key that expires, with how
  to turn expiry off, and the desktop app marks any computer of the fleet
  whose key expires within 30 days. Neither stops setup; the phone does
  not show it yet.
- **Tailscale keeps itself updated.** With the Tailscale app that means
  its auto-update setting is on. With the built-in node, Tailscale's code
  is part of this app, so its security fixes arrive through this app's
  own updates, which is one more reason those are automatic (section 9).

### An Open Protocol, and No Legacy Ones

The protocol is meant to stand on its own, usable by programs other than
ours. Its wire format lives in one crate (`pace-protocol`) that knows
nothing about Tailscale or the apps, and it is licensed Apache-2.0 with
the rest.

Planned, in order:

1. **A written specification** (**built:** [protocol.md](protocol.md)),
   versioned, describing exactly what the code does, with test vectors so
   another implementation can be checked against it.
2. **Exact pixels for what holds still.** Video codecs are right for
   motion and wrong for text: they soften it and never quite settle. For
   regions that have stopped changing, the host follows the video with
   lossless tiles until the picture is pixel-exact, and it sends "this
   area moved there" for scrolling and dragged windows instead of
   re-encoding them. This is what pixel-based protocols such as VNC do
   well, combined with what they cannot do.
3. **A conformance runner.** `pace-conform` is built: an independent
   implementation can run its scripted host and viewer against the whole
   protocol, from the handshake to sound, monitors, controllers, transfers,
   guests and the fleet's changes
   ([protocol](protocol.md#checking-an-implementation)).

Deliberately not planned: speaking VNC (RFB), RDP or any other existing
remote desktop protocol, as a host or as a viewer. A second protocol is a
second attack surface and a second, weaker security model (VNC's own
authentication is an eight-character password), and it would blur what
this project is.

## 4. Media Pipeline

Goal: a frame is never copied through system memory when the platform
allows it. Hardware codecs first; the OS or GPU vendor then covers codec
patent licensing.

### Host: Capture and Encode

| OS | Capture | Encode | Software fallback |
|---|---|---|---|
| Windows x64 | DXGI Desktop Duplication of one monitor or every output composed, with GDI as the fallback. As a service, from a helper in the console's session | **Built, never run on a GPU:** NVENC, AMF, and Quick Sync through Media Foundation; H.264, HEVC, AV1 where the GPU has it, and HEVC 4:4:4 from NVENC; fed the Direct3D 11 texture the capture keeps | OpenH264 |
| macOS (Apple silicon) | ScreenCaptureKit of one display or a stream per display composed, IOSurface frames read in place | VideoToolbox, H.264 and HEVC | OpenH264, when Cisco's library is installed |
| Linux x64 | X11 MIT-SHM on XDamage events; on GNOME and KDE Plasma the compositor's own screencast with PipeWire, or the ScreenCast portal as the fallback; on wlroots desktops `wlr-screencopy`, read on a thread of its own; as the system service, the kernel's framebuffers through KMS, drawn on the GPU | NVENC (H.264, HEVC, 4:4:4). **Built, never run on a GPU:** NVENC's AV1, and VA-API for AMD and Intel | OpenH264 |

Encoder settings, the same for every codec: no B-frames, one frame in and one
out, infinite GOP with keyframes on request and parameter sets in front of each,
CBR with a one-frame VBV buffer, and BT.709 limited-range color tags. NVENC
looks at each frame at a quarter of its size before coding it, as its
low-latency presets do, and in 4:4:4 at full size, up to 1440p at 60 frames a
second: the quarter-size look misjudges a 4:4:4 frame's cost, and the encoder
then drifts between half its share and a third over it
([performance.md](performance.md#findings)).

**One way of choosing the encoder** (`crates/pace-host/src/encode/select.rs`).
The platform lists its candidates in order:

| System | Candidates |
|---|---|
| Linux | NVENC; VA-API on each AMD or Intel GPU; OpenH264 |
| Windows | For each GPU, the one showing the screen first: its maker's interface (NVENC, AMF), then Media Foundation's transform; OpenH264 |
| macOS | VideoToolbox; OpenH264 |

- **Tried before it is trusted.** Real frames go through a GPU encoder at the
  session's size. The first must come out at once as a keyframe carrying its
  parameter sets, a new bitrate must be taken with no keyframe, and a keyframe must
  come when asked. One that passes is remembered for the life of the process.
- **Passed over, with the reason.** A failure is remembered for ten minutes, twice as
  long after each repeat, up to a day. An encoder that will not start at a size fitted
  to the viewers' screens is not counted as failed: it is started at the screen's own
  size instead, which the viewers scale down, and only a refusal of that counts.
- **Watched afterwards.** If it fails in a session (an error, sixty frames in a row
  with nothing returned, or thirty keyframe requests unanswered), the host closes the
  connection with code 0 and the reason. The viewer reconnects and negotiates among the
  encoders that still work. No protocol message was added for it.
- **Said.** Each session logs the encoder in use and why each before it was passed
  over. `pace doctor` tries them all, and `pace doctor bench` times them.

`--encoder` or the `encoder` setting names one (`nvenc`, `software`, `vaapi`, `amf`,
`qsv`, `mf`, `videotoolbox`), and nothing stands in for it.

**NVENC's preset is P1, the fastest.** Against P3 it puts a frame on screen 1.2 to
4.4 ms sooner and keeps NVENC busy half as long, with the same text scores. It costs
about three VMAF points on full-screen motion at 20 Mb/s, and more bits on a fast link
([performance](performance.md)). `encoder-preset` chooses another, and the other
GPU encoders follow `p1` to `p3` with the nearest setting of their own (AMF's quality
preset, Media Foundation's quality against speed, VA-API's quality level,
VideoToolbox's speed hint), none of it measured on their hardware; `auto` leaves each
of them as it runs without the choice.

**A still picture is sharpened until the encoder says it is sharp.** After the screen
stops changing, the same picture is encoded again. An encoder that reports its quantizer
stops at 20, or after 180 frames; one that does not gets eight frames. **A change never
waits behind such a frame:** the capture thread captures it at once.

**Software encoding.** OpenH264 is Cisco's prebuilt library, opened at run time, never
built in. The host keeps the picture as I420 and converts only the changed rectangle.
Settings: real-time camera usage with scene-change detection off (screen-content mode
turns every change into a keyframe), no B-frames, four threads and four slices per
thread.

**VA-API** (`encode/vaapi.rs`, `shim/vaapi.c`; built, never run on a GPU). `libva` is
opened at run time, one display per render node. Headers are written by `encode/bits.rs`
from the same values the driver's parameters are filled from, and parsed back with
FFmpeg's `trace_headers`. A screen kept on the GPU (`Link::Dmabuf`) is imported as a
surface of the driver's (`VADRMPRIMESurfaceDescriptor`, once per buffer of the set) and
converted to NV12, scaled when the picture sent is smaller, by the video processor
before each encode, as KPipeWire does it with FFmpeg's `hwmap` and `scale_vaapi`; only
linear buffers are asked for, as KPipeWire learned that radeonsi refuses AMD's compressed
layouts and Intel's iHD reads others as linear. **HEVC is not offered by itself:** its headers must match the
hardware exactly, and a mismatch decodes as garbage no trial can see, so `codec hevc`
turns it on.

### Several Viewers of One Computer

Every device of a person's fleet may have a computer open at once, up to eight, and all
of them control it. The screen is the computer's, not a session's
(`crates/pace-host/src/picture.rs`): the first device opens the **picture**, one
capture, one encoder, one input thread and one pointer watcher, and every other device
joins it. The picture closes with its last viewer. A host that is stopping tells its
devices first, then closes every picture and waits, five seconds at most, for their
threads to let go: a process that ended with a thread still in an NVENC call would never
end (NVENC's exit handler waits for it). One that outlasts the wait is not waited for,
and the process ends without its exit handlers (`main.rs`, `end`). NVIDIA's libraries
stay loaded once opened, so no close runs their finalizers.

**One encode, fanned out.** A frame is captured and encoded once, cut into datagrams
once with its parity computed once, and the same bytes go to every viewer's own queue,
counted by reference and never copied. What depends on a link stays each viewer's own:

| Each viewer's own | Shared by every viewer on a rung |
|---|---|
| Pacing, QUIC's window, probes, receiver reports, its steering | The codec and chroma: the best its riders decode |
| Its share of a frame's parity: the last of the parity fragments, as many as its link calls for | The size: fitted to the largest screen any viewer has, less on the low rung when its links call for it |
| Resends, from its rung's store of 64 sent frames | The frame rate and bitrate: the lowest any of its riders' links calls for |
| Its queue of frames | Keyframes: one serves all who asked, at most one each 250 ms |

**A second encode when the devices are too unlike: the low rung**
(`picture/rungs.rs`). One encode serves everyone while they are alike. When they are
not, the picture is encoded twice, and each device rides one of the two **rungs**:

| Rides the main rung | Rides the low rung |
|---|---|
| An owner's device whose link holds at least half the best one's rate | An owner's device whose link has shown a limit under half the best one's rate, until it holds seven tenths of it again at the main rung's frame rate and size |
| A device whose decoder keeps up, or the only device leading the main rung | A device whose decoder does not, while another's does, until it shows the main rung's frame rate and size again |
| A guest that keeps up with what the owner's devices are sent | A guest that does not, whose decoder does not, or that asked for a keyframe in the last half minute |
| Whoever decodes the main rung's format, in the codec its Video Codec setting asks for when it asks for one | Whoever does not |

- **Each rung is what its slowest rider would get alone.** The low rung takes the
  bitrate, frame rate and size its riders' own steering calls for, in the best format
  they all decode, so a phone on a weak link gets what it got before and the desk keeps
  its picture. The main rung's format is chosen for the devices on it, so a device that
  decodes less no longer changes it for the others.
- **A guest never lowers the owner's picture.** While one of the owner's devices views,
  a guest has no say in a rung that device rides: not in its bitrate, frame rate, size
  or format. A keyframe a guest needs is made on the low rung, where the guest then
  rides; on a low rung it shares with one of the owner's devices, a guest gets one
  every two seconds at most.
- **Two encodes at most, and the second only while a device needs it.** It opens when
  the first device is to ride it and closes ten seconds after the last one left. It is
  the same kind of encoder as the first, on the same GPU, handed every change the first
  is (the same upload, or the same picture where the capture keeps it), and encodes
  after the main rung's frame has left, when one of its riders has room: a slow link
  gets fewer frames, each of the screen as it is then, and holds nobody up. On the CPU
  (OpenH264) it is a quarter of the pixels at most. Trouble with the second encoder
  never ends the picture: one that will not make a keyframe it is asked for
  (VideoToolbox, short of bits, drops it) is opened again, which starts with one.
- **Where a second encoder will not start** (a GPU with no encode session left for it,
  an encoder that would have to take the picture another way), every device shares the
  one picture as before: the slowest link sets it, each viewer is told which device
  holds it down (`host_stats.held_by`), and the host tries again a minute later, and
  less often each time it is refused again.
  `pace doctor` says whether a second opens beside the first.
- **A device set to one codec** (its Video Codec setting, `Hello::codec_asked`)
  offers every codec it decodes and names that one apart. A rung is made in
  it when everyone on the rung decodes it (the device here longest wins
  between two settings; a guest's counts only with none of the owner's
  devices on the rung), and a device whose rung is in another codec rides
  the low rung in its own. Where that cannot be had (the host does not
  make the codec, no second encoder will start, or the first encoder's kind
  does not make it), it shares a picture in a codec everyone on it decodes,
  and `host_stats.codec_note` tells it why in words ("AV1 is not used while
  iPhone watches: it takes only H.264"), which the viewer, the app's tab
  and the phone apps show as a notice once and in their statistics while
  it lasts. A guest is told "while others watch", never who. Once the
  device that needed the other codec leaves, the picture goes back to the
  one asked for five seconds later.
- **A device moves at a keyframe** of the rung it is to ride, after its link has called
  for that rung for a second (down) or three (up), and no more often than every five.
  It comes back once its link has shown the rate again, which takes a screen that is
  sending: a still screen proves nothing about a path, and the second encode costs
  little there.
  On the wire the low rung is a second stream with frame numbers of its own
  ([protocol](protocol.md#71-the-video-datagram)): the viewer follows the keyframe it is
  moved at, and nothing is asked for again or given up. The pointer's shape goes to each
  viewer at its rung's scale.

- **Nothing a viewer does waits on another.** The capture goes on as soon as one viewer
  whose link works has room for the next frame (two frames, as with one viewer). It
  waits for that room before it grabs the screen, not after it encoded a frame, so the
  frame that goes when there is room is of the screen as it is then; the low rung takes
  its turns meanwhile. A slower viewer's queue grows instead; past 64 frames it loses
  that queue and starts again at the next keyframe. No lock is held across a send.
- **The slowest link on a rung sets that rung's picture.** After each viewer's steering
  tick the picture looks at who rides which rung and puts each rung's riders' knobs
  together: its encoder gets the lowest bitrate, frame rate and size any of their
  working links calls for, and a viewer is told which device holds its rung down
  (`host_stats.held_by`). A viewer whose link is out has no say until it is back.
- **A join costs a keyframe, and sometimes a restart of the encoder:** when the device's
  screen is larger than the picture, or it does not decode the format in use and no
  second encode can be had. The
  format and size settle back five seconds after the device that needed them leaves,
  so a reconnect does not restart the encoder twice.
- **Input meets at one injector** (`picture/hands.rs`). What each viewer holds down is
  tracked apart: a viewer that leaves or goes quiet lets go of its own keys and
  buttons, and a key two viewers hold stays down until both let go. The pointer goes
  where the last mover put it. Controllers are each viewer's own and share the
  computer's four places.
- **What the picture shows is the computer's.** The monitor, an added screen and the
  privacy screen are one choice for everyone: any viewer changes it, the last choice
  wins, and a device that joins takes the picture as it is.
- **Sound** is each viewer's own: a viewer that asks for it gets a recording and an Opus
  stream of its own, as before. One recording for all of them is planned. **The
  clipboard** of each viewing device reaches the computer and every other viewing device.

Opening a computer joins whoever has it open; **Disconnect Others** ends the other
sessions, as it joins (`take_over`) or from the Session Bar (`remove_viewer`). Each
viewer hears who else is there (`viewers`), and the connected sign lists them all.

The pointer's place comes from the system: an X server, Windows, macOS, the cursor
metadata of a portal's stream on Wayland, and for a system service its helper or the
screen's pointer plane. Where none says (a wlroots desktop read directly, which draws the
pointer into the picture), it is where a viewer last put it.

### Guests

A guest is one device outside the fleet, let in to one computer by an invite
([protocol](protocol.md#1010-guests), [security](security.md#guests)). It is built as a
viewer with less in it, not as a second kind of session.

- **The invite** lives in the host's memory (`pace_network::guest::Invites`), which decides
  with no I/O who it lets in: one device, used within 15 minutes, until its end, asked
  first, three guests. The host's part (`crates/pace-host/src/guests.rs`) is what
  happens around a decision: the audit line, the session that ends with its invite, the
  connected sign, and the stream one of the owner's devices looks after guests on
  (purpose `invite`).
- **The guest port** is a listener of its own beside the others, opened by the host's
  loop when the first invite is made and closed a moment after the last ends. Any key
  finishes the handshake there, and only a guest's exchange is heard. It listens where
  the host does and on every local network address; a stand-in machine only where it
  was told to listen.
- **A guest from elsewhere** is one task beside the host's loop
  (`crates/pace-host/src/router.rs`), since a router can take seconds to answer. It holds
  a mapping of the guest port (`pace_network::portmap`: UPnP, then PCP, then NAT-PMP) only
  while an invite for someone elsewhere lives, renews it, and lets go at the end, at the
  host's stop, and after a crash at the next start, from a record written before asking.
  A gate on the local listener (`DoorGate`) hears callers from beyond the local network
  only while the mapping stands.
- **A guest's session** joins the picture beside the owner's devices and counts among
  the eight. `session.rs` leaves out what a guest never has (the sharing channel, focus
  hints, any say in what the picture shows), and a guest's list of who is here names the
  other guests and "the owner", never the owner's devices.
- **The seat** is two flags the invite holds and the owner sets (`SeatFlags`). The
  injector reads them for every event of a guest's (`picture/hands.rs`), so a grant
  taken back stops the next event, queued ones included, and the session lets go of
  what the guest held. A guest's controller thread holds one controller, masks its
  Guide button, and unplugs it the moment the seat loses it (`gamepad.rs`).
- **The screens** a guest may see are the invite's too, beside the seat: its main
  monitor by default, one monitor by its `id`, or all of them (`GuestScreens`). The
  picture stays one for every viewer, so the rule is who is sent it: before it hands out
  each frame of something new, the capture thread judges every guest against the
  monitor list it just told (`pace_network::guest::sees`, `Picture::judge_guests`), and a
  guest that may not see what is shown (another monitor, all of them, a made screen, One
  Screen on, its own monitor gone) gets no frame, pointer or cursor, and its input and
  controller stop as at a sign-in screen (`Viewer::shut_out`). Its monitor list names
  that monitor alone (`guest::told`). With only guests viewing, the picture goes to a
  guest's monitor. The host keeps the list it last told (`guests::saw`) for the owner's
  choice, and names "main" as a monitor the first time it has one, so it never moves.
- **The invite's end is the session's.** Removing a guest, ending the invite and
  Disconnect Everyone all close the session with code 10 (an invite has no timer while
  its guest is there; it ends 15 minutes after the guest left), which a
  guest's app treats as final.
- **Both ends of the walk are flows** (`pace-client/src/flows/guests.rs`): Invite a
  Guest keeps the stream to the computer open and draws what it says, so a device
  asking to come in shows the moment it asks; Join as a Guest proves the link, waits to
  be let in, and hands the app `Effect::OpenGuest`, which opens the session with
  `Device::connect_guest`. A guest needs no fleet.

#### A Guest in a Browser

**Built.** A guest without the app watches in a web browser, from the invite page
([web.md](web.md)). It is one more way through the same front door, not a second kind
of guest: the host's session, seat, screens and end are a guest's in the app, unchanged.

- **One port, two protocols.** The guest port's listener reads each ClientHello's
  protocol list before choosing a TLS setup (`pace_network::web::hello`, `web::tls`): the
  app's `paceremote/0` gets the mutual TLS it always had; HTTP/3 gets a certificate made
  in memory for browsers (`web::Certificate`, P-256, 12 days, the next made after 9 and
  shown after an hour), and only on the guest port while an invite lives and
  `guest-web` is on. Every other listener has no browser setup at all.
- **WebTransport, written here and small** (`web::h3`, `web::session`): the settings, one
  CONNECT request read with QPACK's static table only, the session's streams and
  datagrams, and its close. A browser's connection is then a `pace_network::Conn`, the
  one type the host's session uses for every viewer: an app's is quinn's connection as
  it is, a browser's strips and adds the session's marks on streams and datagrams. The
  frame path is the app's, plus a copy of each datagram into a reused arena for a
  browser only.
- **The proof** is a guest's SPAKE2 with labels of its own, bound to the pinned
  certificate's hash and the browser's own key in place of TLS's exporter, which
  browsers don't give a page (`pace_network::guest::web_binding`).
- **The page** is plain ES modules in `apps/web`: a worker connects, proves, decodes
  with WebCodecs and draws on an OffscreenCanvas; sound goes to an AudioWorklet; the
  main thread takes pointer, keys, touch and one controller. What it shares with the
  apps is Rust built for the browser (`crates/pace-web`): pace-protocol's messages,
  reassembly, reports, input, the session's rules and the words a guest reads
  (`pace_protocol::guest::words`, which the apps use too).

A guest's link never counts in what the owner's devices are sent: a guest that does
not keep up, decodes less or asks for keyframes rides the low rung
([above](#several-viewers-of-one-computer)). Only where a second encoder will not
start does a guest's slow link lower the one picture, as any device's does then.

### Linux Host on Wayland

The host chooses its display server at run time: Wayland when `WAYLAND_DISPLAY` is set
and no `--display` was given (`crates/pace-host/src/linux/` chooses between `x11/` and
`wayland/`).

- **One sharing session** (`wayland::sharing`), by one of three routes, with the pointer
  as metadata. It closes when the last viewer leaves.
  - **GNOME:** Mutter's `ScreenCast` and `RemoteDesktop` on the session bus (`mutter`).
  - **KDE Plasma:** KWin's `zkde_screencast_unstable_v1` and `org_kde_kwin_fake_input`
    (`kwin`), described in `crates/pace-host/protocols/kwin-private.xml`.
  - **The desktop portal** (`portal`), when those are missing or refuse, or with
    `PACE_WAYLAND_CAPTURE=portal`. Both direct routes are private to their desktops, so
    this is what a version that changes them lands on.
- **wlroots desktops** (Sway, Hyprland and others) skip the portal: `wayland::direct` reads
  every output with `wlr-screencopy`, `virtual_input` types and points through virtual
  devices, and `wlr-data-control` holds the clipboard (`pace_clipboard::wlr`). Their
  portals share one output, chosen at the screen, so they are the fallback, with the same
  virtual devices for input.
- **Every monitor.** Each is a PipeWire stream. The host places them on one grid of
  physical pixels and composes them (`crate::composite`), copying only damaged
  rectangles. A compositor's damage counts from the buffer it sent before, so a
  buffer PipeWire never handed over (a reader that falls behind gets the newest) leaves the
  next one copied whole; the buffers' sequence numbers tell. KWin's damage is not
  exact (short at the edges of what moved, and after a resize at a fractional
  scale), so on KDE the rest of each picture is compared with the one kept and
  what changed there is copied too. A picture whose damage lists nothing is copied
  whole (GNOME's Mutter sent one now and then for a change it did not say). Input
  names the stream, in the coordinates its route takes.
- **Consent.** Turning sharing on is the consent on the direct routes, and nothing asks.
  Through the portal it is asked once: the portal persists the session and returns a
  restore token, kept as `wayland-portal-token` (0600). Without one, the first viewer brings
  up the desktop's dialog and is told after 10 seconds that the desk is waiting for its owner.
- **All Monitors with an added screen.** On a direct route the session that made the screen
  also streams the computer's own monitors, read only while All Monitors is shown. The
  portal shares one or the other.
- **Frames.** PipeWire is read through a thin C shim opened at run time, with damage
  metadata feeding the dirty-rectangle path. **One monitor's picture stays on the GPU**
  where the encoder is NVENC: the stream offers DMA-BUFs in the layouts the NVIDIA GPU
  imports (EGL's format modifiers), and the compositor hands each picture over without
  reading it back. The capture keeps the newest buffer and what changed
  (`encode::dmabuf::Slot`); NVENC imports each buffer once through EGL as an OpenGL
  texture, and before each encode copies the changed rectangle on the GPU into a
  texture of its own, which the encoder reads where it is (as a CUDA array; a picture
  scaled first is copied once more, into the frame the scaling kernel reads). The
  OpenGL context stays current on the capture's thread between frames: making it
  current and letting it go each frame cost more than the copy. VA-API imports each buffer as
  a surface and its video processor converts it to NV12 for the encoder. Several monitors
  composed into one picture, HEVC 4:4:4 through VA-API and the software encoder take
  shared memory, as does a stream
  whose buffers an encoder could not import: the stream is asked for shared memory
  again and the encoder reopens, with no reconnect.
- **Clipboard.** On GNOME, the sharing session's clipboard (`portal_clipboard`): Mutter's
  own on the direct route, the portal's Clipboard interface otherwise, asked for as the
  session starts and followed from whichever session is open, holding no reference that
  would keep it open. What a viewer put there lasts as
  long as that session. On KDE Plasma it goes through KWin's `ext-data-control`, as on
  wlroots (`pace_clipboard::wlr`); a Plasma without it falls back to XWayland's
  selections, which see a Wayland program's copy only while an X11 window has the focus.

### Windows Host

In `crates/pace-host/src/windows/`. The session reaches each platform through three
traits in `platform.rs` (`ScreenCapture`, `InputInjector`, `PointerWatcher`).

- **Capture.** Desktop Duplication. Each frame's dirty and move rectangles are joined
  into one box and copied into a mirror of the screen. Lost access restarts duplication
  on whichever desktop has the keyboard. Where it is unavailable, GDI `BitBlt` takes over,
  and so it does mid-session when the GPU gives out under it (out of memory, its driver
  reset), with the encoder opened again for the copy.
- **Input.** `SendInput`: keys as scan codes, the pointer in absolute virtual-desktop
  coordinates, text through the host's layout and as Unicode for what it lacks. Text is
  paced at about 33 characters a second, because Windows programs read the state of
  Shift late and garble faster input.
- **Pointer shape.** The global cursor, polled. Inverting pixels are drawn black with a
  white outline.

### Windows: Encoding on the GPU

**Built and cross-compiled, and never run on a GPU** (`encode/d3d.rs`, `nvenc_d3d.rs`,
`amf.rs`, `mf.rs`).

**The picture stays on the GPU.** When the session's encoder is on the GPU that shows
the screen, the capture's mirror is a texture there, and the encoder reads it in place.
Otherwise the changed rectangle is uploaded from system memory.

| GPU | Way in |
|---|---|
| NVIDIA | NVENC's own interface, reading BGRA, with the Linux host's settings |
| AMD | AMF's own interface, in its ultra-low-latency usage |
| Intel | Media Foundation's hardware transform for Quick Sync |
| Any | Media Foundation's transform, when NVENC or AMF will not start |

For AMF and Media Foundation, BGRA is converted to NV12 on the GPU by two small shaders.
**Nothing is linked:** each library is opened from System32 at run time.

**As a service, the encoder lives in the capture helper.** The screen can be read only
in the console's session, so the service asks the helper to open the encoder beside the
capture. Only coded frames cross to the service. The helper decides nothing: the service
names the encoder, runs its trial over the pipe, and falls back.

### Windows: The Service and Its Helpers

Windows draws the sign-in screen, lock screen and UAC prompts on a separate desktop only
SYSTEM may read or type into. So the host can be a service (one administrator's approval)
or, as the lesser mode, a scheduled task in the user's session.

| Process | Runs as | Does | Never does |
|---|---|---|---|
| The service, `pace-host run --as-service` | SYSTEM, session 0 | The listener, device key, roster, transport, choosing the encoder, software encoding, the audit log, Ctrl+Alt+Del | Starts a shell, opens a file a caller named, reads the clipboard |
| A desktop helper (`capture`, `input`, `pointer`) | SYSTEM, in the console's session | Reads the screen, encodes on the GPU, injects input, watches the pointer | Touches the network or reads a file |
| A user helper (`clipboard`, `sound`, `files`, `ssh`) | The signed-in user (`ssh`: the service's owner, in their session), unelevated | The clipboard, sound, dropped files, and the whole SSH server | Exists while nobody is signed in, or holds the device key |

Which identity each job gets is a plain function in `windows/policy.rs`, tested as one
table.

- **How they talk.** Anonymous pipes as the helper's standard input and output, with an
  explicit handle list. Each message is two lengths, a JSON header and raw bytes
  (`windows/wire.rs`). The traits in `platform.rs` have a second implementation
  (`windows/remote.rs`) that forwards to a helper, so the session code does not know.
- **Following the console.** Each helper thread asks `OpenInputDesktop` which desktop has
  the keyboard before it captures or injects. When a session ends, the service starts a
  helper in the new console session. It compares sessions every half second to catch
  fast user switching. After 20 seconds with no helper, the session ends with the reason.
- **Telling the viewer.** The `showing` message says `desktop`, `sign_in`, `locked` or
  `prompt` ([protocol.md](protocol.md#52-session-messages)).
- **Ctrl+Alt+Del** cannot be injected, so the service watches for it and calls `SendSAS`,
  after setting the `SoftwareSASGeneration` policy (which `pace share off` puts back).
- **Where data lives.** `%ProgramData%\Pace Remote`, with `host` and `fleet` the owner's
  to manage, and `service` holding what only the host writes: its log, the device key
  (`service\key`, for SYSTEM and administrators alone) and the roster it pinned
  (`service\fleet`), which takes a newer one only if its root key signed it. Any account can make a
  folder there, so one is used only if it is exactly what the install made
  (`pace_network::machine::judge`). An install **moves** the key and fleet there, following
  no link (`windows::nofollow`), and uninstall moves them back. RedirectionGuard refuses
  junctions a non-administrator made.
- **The built-in Tailscale** is the service's too, in `service\tailnet`, which only SYSTEM
  and administrators read (section 3, "Reaching a Computer").
- **SSH.** While the owner is signed in, in any session, their helper serves SSH with a
  key of its own, and the service signs it an SSH host certificate, as on Linux. Otherwise
  the service answers the port itself with the reason, reading nothing of a caller before
  Tailscale names it as the owner's.

[security.md](security.md#windows-what-runs-as-whom) has the boundaries.

### Linux and macOS: The System Service

A computer that was restarted, or whose screen locked, must still open from your other
devices. A login screen belongs to the display manager, and on Wayland no user's program
can read it. So `pace share on --system` installs the host a second way. It is off until
turned on, and turning it off puts everything back. **Run on Linux in virtual machines. On
a Mac the daemon, the owner's helper and the built-in Tailscale have run as root; the login
window and the lock screen have not.**

| Process | Runs as | Does | Never does |
|---|---|---|---|
| The service, `pace-host run --system` | `pace-remote`, in no group but `render` (on a Mac, root) | The device key, pinned roster, listener, admission, session, encoding and audit log | Opens a home folder, starts a program for anyone, holds a capability |
| The keeper, `pace-host keeper` (Linux) | root, with no network and one capability | Hands the service the first seat's framebuffers, and keeps the keyboards, pointers and controllers the service makes on `/dev/uinput` and `/dev/uhid` | Reads anything but one of its few fixed requests, hands a device to the service, opens a path a caller named, holds a key |
| The owner's helper, `pace-host helper` | The owner, in their service manager | SSH and its shells, clipboard, sound, a viewer's microphone, dropped files | Holds the device key |

**The console, not a desktop.** The service shows what the monitor shows by reading the
kernel's display driver:

- **The picture.** The keeper reads only the cards on the first seat (`seat0`, by the
  device manager's `ID_SEAT`), the one seat the login manager is asked about. It asks
  which framebuffer each lit screen scans out
  (`DRM_IOCTL_MODE_GETFB2`), turns each into a read-only file, and passes it over a socket.
  On a GPU the service draws each framebuffer, through EGL and OpenGL ES
  (`shim/kms_egl.c`, `system/gpu.rs`), into a picture of the GPU's own at the size
  sent, turned and placed, which NVENC imports as a DMA-BUF and reads where it is; for
  another encoder that picture is read back. Where the GPU will not, the service maps a
  linear buffer or asks the driver to read it back whole. No graphics driver is loaded
  into the root process.
- **What changed.** The service looks every few milliseconds for a flip. On the GPU a
  flip is a change where that screen is drawn, and a screen that did not flip is
  compared there, a tile at a time; on the processor each picture is compared as it is
  copied. With every monitor as one picture, each monitor is read
  when it flips (each at its own refresh rate) and drawn, upright, at its place on the
  grid of pixels the viewer is told of, through the same composite every other host's
  picture of them all uses (`composite.rs`, scaled down to fit there).
- **Input.** Three kernel devices: a keyboard, an absolute pointer and a relative mouse.
  Keys travel by position. The keeper keeps each device, and the service holds a socket
  to it (`system/relay.rs`): it writes events there, and sends the few ioctls that set a
  device up, each of the size its own number carries. Controllers are made the same way.
- **A dark display** is woken by a one-step mouse move.

**Whose screen it is** (`system/policy.rs`, one table of tests):

| The screen is | A viewer | The clipboard |
|---|---|---|
| The login screen, or nobody's | Shown, told `sign_in` | Not shared |
| The owner's session, locked | Shown, told `locked` | Not shared |
| The owner's desktop | Shown, told `desktop` | Shared |
| Another account's session | Not shown or typed at; the session ends | Not shared |
| Not known | Not shown | Not shared |

Reading a picture and typing a key **ask at the moment** (`seat.rs`, `held`): first the
kernel's active console, which changes before the login manager hears, then the session
the login manager records for it. The answer is kept only while those record files are
the very ones it was read from, which costs about 5 microseconds. The keeper asks before
and after reading a picture, and withholds for up to a second a framebuffer already on
screen when the console changed. The service asks before every key, and gives up its
input devices the moment the answer is no. The keeper asks again before it writes each
event on, and at least every half second while nothing is written, and closes the
devices when the answer is no: a service that skipped its own question still could not
type at another account's session.

- **The owner's things.** The service asks the owner's helper over a socket in a folder
  the owner owns, after the kernel names who is at the other end (`SO_PEERCRED`). The
  helper reads the owner's SSH switch itself. Since it starts with the computer, **shells
  and files work before anyone signs in.**
- **SSH without the device key.** The helper serves SSH with a key of its own, and the
  service signs it an SSH host certificate for fourteen days, renewed weekly
  (`pace_ssh::key::sign_host_certificate`).
- **The roster, pinned** in the service's own folder, taken only when its root key
  vouches for it. Joining another fleet takes an administrator's approval, which the service's
  key turns into a vouch for the owner's viewing key (protocol section 10.11).
- **A new key at takeover.** The service makes one and answers with the old one until an
  admin device approves the new one (Approve New Key, or `pace rekey`), then starts again with it
  (`crates/pace-host/src/hostkey.rs`).
- **Where data lives.** `/etc/pace-remote/system.json` (whose computer it is),
  `/var/lib/pace-remote/{host,fleet,tailnet}` (the service's account only),
  `/run/pace-remote/status.json`, `/run/pace-remote-keeper.sock` and
  `/run/pace-remote-owner/`.
- **Install and uninstall** run as root but open nothing in a home folder: a process that
  became the owner does that. The program must be root's alone, so an AppImage is refused.
- **Encoding** works as on every host, with the `render` group for the GPU. The picture
  always reaches the encoder from system memory.

**On a Mac** the same jobs are three launchd jobs: a daemon (root, since the login window's
agent must be and macOS has no package-made accounts), an agent loaded into the login
window, and an agent in the owner's session, which also reads the owner's screen. While
locked, macOS lets no program read the screen, so the viewer shows black, and what is typed
still reaches the lock screen. Where the owner's agent cannot read the screen at all (its copy
of `pace-host` lacks Screen Recording), the session stays open on a black picture and every
viewer is told why and which switch to turn on (`showing`'s `unreadable`); the agent asks
again every few seconds without raising macOS's dialog each time.

[security.md](security.md#linux-and-macos-what-runs-as-whom) has the boundaries.

### macOS Host

In `crates/pace-host/src/macos/`, with Objective-C in `shim/macos.m`, behind the same
traits.

- **Capture.** ScreenCaptureKit at the display's pixel size, without the pointer, the
  changed rectangles joined, the newest frame read in place. Several displays are a stream
  each, scaled by one factor and placed at their positions (not yet run).
- **Encode.** VideoToolbox with low-latency rate control, handed ScreenCaptureKit's own
  IOSurface frames with nothing copied (run on a Mac host), and scaling them itself for
  the second, smaller encode (not yet run). Its rate control drops the frames after a
  keyframe until it has paid for it, so a keyframe asked for is asked for again with each
  frame until it comes, in the encoder's trial as in a session. Every display as one
  picture copies the changed rectangle into the encoder's IOSurface instead. The screen is read at
  most twice the stream's frame rate. The media engine is told of a faster video than it is
  given, or it settles at half its speed ([performance](performance.md#a-macs-media-engine)).
  The encode, about 25 ms at 3456x2234, limits the frame rate.
- **Input.** CGEvent at the HID tap: keys by position, modifier flags on every event, text as
  Unicode. Without Accessibility the host is view-only.
- **Game controllers.** A virtual HID pad through IOKit, which needs Apple's restricted
  `com.apple.developer.hid.virtual.device` entitlement. No build has it, so the host says so.

### Keeping the Display Awake

A computer nobody touches turns its monitors off or starts a screen saver, and a viewer that
opens it would see black until its person moved the mouse. An AI agent's look sends no input at
all. So the host (`crates/pace-host/src/awake/`) wakes the display when a viewer starts to want
pictures (its session opens, or a hidden stream is shown again), before the capture opens or
the stream starts, and holds it awake until the last one stops. Each picture has a thread for
it, off the frame path.

| System | Woken by | Held by |
|---|---|---|
| X11 | DPMS on, the server's screen saver reset, a pointer motion of nothing, XScreenSaver's own message, the desktop's screen saver told someone is here | The screen saver extension's suspend, and the desktop's inhibitors |
| KDE Plasma on Wayland | Its screen saver service told someone is here, and KWin's outputs lit | Its screen saver service's inhibitor |
| GNOME on Wayland | The monitors' power on, and a kernel mouse moved a step and back where the host may make one | The session manager's idle inhibitor |
| Sway, Hyprland and others | The outputs lit, a virtual pointer moved a pixel and back | The virtual pointer moved by nothing every 20 seconds |
| The Linux system service | Your helper, by the rows above, then the keeper's mouse where no screen is lit | Your helper; a sign-in or lock screen that goes dark is lit again within 5 seconds |
| Windows | A mouse motion of a pixel and back; a running screen saver's windows asked to close | `SetThreadExecutionState`, in the console session's helper under the service |
| macOS | A declared user activity; a pointer motion of a point and back ends a screen saver | A power assertion against the display's idle sleep |

- **A lock stays a lock.** Each of these is what moving the mouse does, or less. GNOME's
  `SetActive(false)` would light a blank desktop, and end its lock with no password as well, so
  it is never called: a GNOME host that is not the system service and may not open
  `/dev/uinput` says the screen is blank instead.
- **Asleep means every monitor.** One that is lit means the others are off on purpose, and while
  the privacy screen or One Screen is on, in any picture, nothing is woken.
- **Let go with the process.** Every hold is a connection or a request the system drops when the
  process ends, a crash included.
- **The idle counter** a wake starts again is read first, so a made screen still knows whether
  anyone is at the computer (`display::join`).
- **The first picture** waits for the monitors to be lit, the saver's fade to end and the desktop
  to draw: 4 seconds at most. A display that was awake costs a few milliseconds.

`pace doctor wake` does it on this computer and says what it found.

### Codecs

The choice is automatic, made per session and made again when the network changes a lot.

| | Host encodes | Viewer decodes |
|---|---|---|
| H.264 4:2:0 | NVENC, VA-API, AMF, Media Foundation, VideoToolbox, OpenH264 | Every backend |
| HEVC 4:2:0 | NVENC, AMF, Media Foundation, VideoToolbox; VA-API when named | Where the probe finds it |
| HEVC 4:4:4 | NVENC | Where the probe finds it |
| AV1 4:2:0 | NVENC (RTX 40 and newer), AMF, Quick Sync and Media Foundation; VA-API when named. No Mac encodes AV1 | Vulkan Video, NVDEC, VA-API, D3D11VA, VideoToolbox (M3, A17 Pro and newer), MediaCodec. In software through dav1d (BSD): built into the FFmpeg the AppImage, the Mac app and the Windows installer carry, the system FFmpeg's in the `.rpm` and `.deb` where it has dav1d, and Android's own. Where a GPU decodes no AV1, AV1 in software is offered last and left out of `codecs_hw` |

**Negotiation.** Before connecting, the viewer decodes a small keyframe of each codec, and
lists in `Hello` only those that came out right (`codecs`, `codecs_444`), and which of them it
decodes on its GPU or media engine (`codecs_hw`).

**The choice** (`crates/pace-host/src/encode/policy.rs`):

1. A path that is hardware at both ends beats any path that is not. With software at one end,
   the viewer's own order stands: it lists what is cheapest for it to decode first, which on
   the CPU is H.264.
2. On a link with bits to spare (0.10 bits per pixel and up, 12 Mb/s at 1080p60), 4:4:4 where
   both ends have it, for sharp colored text. Not for a viewer whose preset puts motion first
   (Games, Balanced on a screen that shows more than 60 frames a second): its
   picture stays in 4:2:0 at every rate.
3. On any other link, or one losing 5% of its packets, or a metered one: the codec that saves
   the most bits, AV1, then HEVC, then H.264, in 4:2:0.
4. The owner's `codec` and `chroma` settings narrow all of this and are never overruled: a
   viewer that cannot decode the owner's codec is turned away, saying so. A viewer's Video
   Codec setting narrows it too wherever the host makes that codec; where the host does not,
   or a device sharing the picture does not decode it and no second encode can be had, the
   viewer gets another codec it decodes and is told why ("Several Viewers of One Computer").

**Changing during a session.** The rate controller's reading of the path goes to a `Switcher`.
A reading in the other band for 5 seconds, at least 20 seconds after the last change, changes
the format at a keyframe. Every video datagram says its own codec and chroma
(`docs/protocol.md`, section 7.1), so there is no message to race the picture. A format that
will not open leaves the session on the one it had, and is not asked for again.

**No change stops the picture** (`crates/pace-host/src/picture/frames/beside.rs`). Opening an
encoder takes a GPU 200 ms and more, and a decoder tens of milliseconds, so both are opened
while the stream goes on as it is:

| Step | Where |
|---|---|
| The new encoder is opened and tried beside the one in use | A thread of its own in the host (in the Windows service, one in the capture's helper) |
| The viewers are told, with a keyframe of a black picture made in the stream to come (`upcoming`), and open a decoder on it beside theirs | The viewer's frame thread hands it to another; the phones' apps likewise |
| Once they have answered, or after 800 ms, the new encoder takes the old one's place between two frames, and the next frame is its keyframe | The capture thread |
| The old encoder closes | The host's thread again |

It covers every change the host can wait with: format and codec, H.264's profile, the size for
the network and for a viewer's screen, and the second encode, which opens, reopens and closes
without holding the first. What the capture makes of a new size is worked out ahead
(`ScreenCapture::sized_for`); a wrong guess costs the encoder opened for it and nothing else.
A capture that keeps its picture on the GPU and draws it at the size sent (the Linux system
service's) has no picture of the new size until the change: the encoder opened beside leaves
the ones of the old size alone, and has everything else it needs made and tried by then.
The black picture never comes from an encoder that reads the screen in place, since a guest may
not be allowed to see what is on it. Three things still stop the picture: the host's screen
itself changing size, which leaves nothing to send meanwhile; an encoder that would not open
beside another (a GPU out of sessions or memory), which is then opened in its place, as
everything was before; and a change only for finer color is not made at all there.

AV1 through VA-API writes its own headers, as HEVC does there, so it is used only when the
owner names the codec, until someone has seen it work on the hardware.

### Viewer: Decode and Present

| Platform | Decode | Present |
|---|---|---|
| iPhone, iPad | `VTDecompressionSession` | `AVSampleBufferDisplayLayer`, no copy |
| Android | `MediaCodec`, low latency | `SurfaceView`, no copy |
| macOS | `VTDecompressionSession` of the viewer's own, as on the phones; FFmpeg's wrapper for a codec it will not take | SDL's Metal renderer, drawn from the decoder's surface |
| Linux | FFmpeg: Vulkan Video or NVDEC | SDL window, from the GPU with Vulkan Video |
| Windows | FFmpeg: D3D11VA (never run on a GPU) | SDL window, from the GPU with D3D11VA |

**On a phone or tablet** what a game streamer needs of the system is asked for while a session
is on screen, and given back after:

- The threads a frame passes (the session's, the one that feeds the decoder, on Android the
  decoder's and the presenter's) run at the priority of what a person is looking at
  (`pace_network::frame_path`: the user-interactive QoS class, `THREAD_PRIORITY_URGENT_DISPLAY`).
- Android keeps the Wi-Fi radio listening (`WIFI_MODE_FULL_LOW_LATENCY`, or the high
  performance lock before Android 10; `ScreenAwake`). iOS has no such thing to ask.
- A 120 Hz screen is asked for 120 and nothing less while 120 frames come. Where the screen runs
  slower anyway (Low Power Mode, Battery Saver, a hot phone, a setting), the app tells the core
  what it measures once a second; when more pictures have come than it shows for three of
  them, the computer is asked for no more than that, until what held it changes (`Session::screen_runs_at`, `screen_let_go`).
- With the app out of sight the computer sends no video, as for a session open behind another
  (`Session::set_away`). Back, the picture starts from a keyframe, and a connection nothing is
  heard on within a second is made again rather than waited for.

**A decoder that falls behind** (`pace-client`'s `keeping_up`, `pace-host`'s
`rate::decoder`). A decoder slower than the frames that arrive is no fault of the network,
and only the viewer sees it, so the viewer measures it in one place for every app: each frame
handed toward the decoder waits until the decoder finishes it or a later one (the desktop's
decoders finish a frame as they are called; the phones say so as each picture is shown), and
each receiver report carries how many it finished and how long frames have waited past the two
a decoder may hold (protocol section 7.8). The host reads what a decoder that stays behind
finishes as the most it shows, in pixels a second, and its ladder sends that viewer 0.8 of it,
by frame rate before size (or size first for a viewer that gives up size first), with the
picture's state saying so ([journeys](journeys.md#a-device-that-cant-keep-up)). After a few seconds of keeping up it tries
twice as much, waiting longer after each try that fails. Meanwhile the viewer never asks for a
keyframe because it is behind: once a frame has waited half a second for the decoder to take it,
it drops what waits and asks for a frame that skips it, as after a loss, and once it is still behind with the picture
reduced for it, a notice says so once. On Android at most four frames wait inside MediaCodec, so
the rest wait where the viewer can see them and skip them. Before this, an Android guest
decoding in software showed a frozen picture with nothing said: each input buffer wait of a
quarter second asked for a keyframe, about three a second, and the host kept sending 60 frames
a second.

**Decoded pictures straight from the GPU.** The copying path reads each picture back into
system memory and uploads it again, which is most of a viewer's CPU. Each platform avoids it
in the way its decoder and SDL's renderer allow:

| | Decoder | Whose device | What reaches the renderer | Copies |
|---|---|---|---|---|
| Linux | Vulkan Video | The decoder's: SDL's renderer is made on it | Two pictures the presenter owns | One, on the GPU |
| Windows | D3D11VA | The renderer's: the decoders are tried on SDL's device | One texture of SDL's | One, on the GPU |
| macOS | VideoToolbox | Neither's: IOSurfaces any GPU program can read | The decoder's own surface | None |

- **Linux** (`shim/present_vk.c`, `decode::VulkanPresenter`). Each picture is copied once on
  the GPU into one of two presenter-owned pictures, so the decoder's is handed straight back
  and no lifetimes are shared. A compute shader (`shaders/yuv444.wgsl`) turns 4:4:4 into RGBA.
- **macOS** (`shim/present_mtl.m`, `decode::MetalPresenter`). The surface's planes are wrapped
  as Metal textures, and a shader of the viewer's draws one quad inside SDL's render pass. 4:2:0
  and 4:4:4 take the same path. The presenter keeps the frame it draws and the one before it.
  The decoder is a VideoToolbox session of the viewer's own (`shim/decode_vt.c`,
  `decode/vt.rs`): each frame, turned into what the session takes by the phones' converter
  (`pace_client::nal`), is decoded before the call returns, which takes half the time FFmpeg's
  wrapper did ([performance](performance.md#findings)). Its pictures reach
  the presenter as the same kind of frame FFmpeg's did.
- **Windows** (`shim/present_d3d11.c`). The window and its renderer are made before the
  decoders are tried, and they are tried on the renderer's own device, so the decoder that
  starts is the one the window draws from. Where that device decodes nothing, the decoders are
  found as elsewhere and one on the renderer's device takes over at a keyframe the viewer asks
  for. Each picture is copied once on the GPU, and 4:4:4 is converted by the GPU's video
  processor.

**The copying path stays** wherever this is unavailable, and is taken by itself on any
failure: the log says why, the host is asked for a keyframe, and pictures come through system
memory. The Session Bar's Statistics says Through Memory beside Decoder, and `--stats-json` counts each way.

**A GPU decoder's start, bridged in software** (`pace-viewer`'s `pipeline`, the desktop viewer and
the app's tabs on Linux, Windows and macOS). Decoders are opened and tried before connecting,
but a GPU decoder still makes its decoding session at a stream's first keyframe, for that
stream's own parameters: 15 to 17 ms with Vulkan Video and 55 ms with NVDEC at 1024x576,
against 1 to 2 ms a picture after it. A probe picture of the same size and other parameters
costs the same, so only the stream itself can warm it. For a stream of up to 1920x1200 the
first pictures are decoded in software (4 to 9 ms for a 1080p keyframe) while the GPU decoder is
handed the same frames on a thread of its own, and it takes over at the first frame after it
has caught up. A reconnect to the same stream needs none of this: its decoder has already made
its session.

**The GPU's device opened beside the connection** (`pipeline::probe_ahead`). Opening the
device is most of trying the decoders (290 to 420 ms for Vulkan Video), so what was found is
kept in `decoders.json` beside the device's key, with a line that names the machine it was
found on: this build, FFmpeg, the GPUs and their drivers, and the settings that steer the
choice. A run that finds the line unchanged offers the host the same at once and tries the
decoders on a thread of its own while it connects; the file is written again if they turn out
otherwise. A stream of up to 1920x1200 that starts first is decoded in software, its frames
since the last keyframe kept, and the GPU decoder starts on those when it is found and takes
over as above. A larger one waits for it. A decoder named by hand is tried first, as before,
so that it fails before anything else happens, and so is everything where FFmpeg decodes H.264
through OpenH264, whose library is examined each run. The standalone viewer's window draws
with the decoder's device, so it is made when the device is open; the app's tabs wait for
nothing. On Windows the standalone viewer tries the decoders on its window's device, as
below, and only the app's tabs take this road.

**Closing with the GPU's decoder** (`pace-viewer`'s `end`, the desktop viewer and the app on
Linux, Windows and macOS). A window that closes, or an app that quits, ends its sessions and
waits a moment for each decoder to close on the thread that ran it (2 s, then 4 s, in the
viewer; 0.8 s a tab in the app). A process that exited with a decode still in flight crashed
on its way out: NVIDIA's exit handlers tear the CUDA or Vulkan context down under that
thread (about 3 exits in 4 in a harness of FFmpeg's NVDEC and Vulkan Video decoders; none hung,
as NVENC's does). One that outlasts the wait is not waited for: while a GPU decoder is open,
opening or closing, the process ends without its exit handlers (`_exit`, or
`TerminateProcess` on Windows). A device left open with nothing on it ends with the process
as before.

**Opening the window** (`pace-viewer`'s `window::Opening` and `window::Shell`). SDL is
started once, and the display it opens on is what the viewer tells the host in `Hello`. The
decoders are tried before connecting, and the window is made, hidden, with its renderer while
the host answers; at the welcome it takes the stream's size and name and is shown, so it is
ready when the first pictures arrive. On Windows the window comes before the decoders, as
above.

**The window's loop** sleeps until it has something to do: SDL's wait returns at the next
input or window event, and a decoded picture, something the session says, and the app's word
each post an event of the viewer's own to wake it at once (`pace-viewer`'s `wake`). Its own
deadlines (an animation's next frame, a notice's end, the once-a-second reads of the host's
lists) bound the wait, and what it only polls is seen within 100 ms. SDL's offscreen and dummy
drivers, which cannot sleep on events, wait on a condition variable the same posts ring.

**Presenting.** A picture is presented the moment it is decoded, V-Sync off by default, and a
picture that arrives while another waits replaces it. `--vsync` waits for the refresh. On a
Mac, pacing to a display link was measured in two ways (at most one new picture a refresh, and
presenting only on the refresh) and both put pictures on the screen later and fewer of them,
so neither was kept.

**Present pacing (built).** Where the picture is shown on a known refresh (the phones always;
the viewer with `--vsync`, the app's tabs with `PACE_VSYNC=1`) and the preset favors motion
(Games, Balanced above 60 frames a second), each decoded picture is given a time
by one pacer in `pace-client` (`pacing.rs`, `Pacer`, `PresentPacer` for the phones). It goes by
when the host captured each picture: how much later than the quickest of the last 64 a picture
comes is the link's jitter, and a picture is held until three in four would have come, at most
half a frame (so nothing on a clean link). Each goes on the refresh as many after the last one's
as they were captured apart; where most would have made the refresh before theirs, one is
dropped and the rest come a refresh sooner, since at the screen's own rate a delay once taken
would otherwise never leave. Pictures a stall held up are late by their capture times: each is
shown at once, so the newest is on the glass as soon as it is decoded and the backlog is not
played out. The pacer steps aside while pictures come faster than the refresh. Each platform
hands the picture over with that time: the viewer and the app's tabs keep up to three decoded
pictures and draw each half a refresh before its turn; Android releases it with a timestamp
(`releaseOutputBuffer`, the refresh from Choreographer's frame timelines on Android 13 and
later) and `eglPresentationTimeANDROID` for the sharp filter; iOS times the display layer's
sample on the host's clock and the sharp filter's `present(atTime:)`, with the display link
giving the refresh. Work, and a window that does not wait for the refresh, show
each picture at once. `PACE_SMOOTH_PRESENT=0` or `1` (on the phones, a launch argument) says so
instead of the preset.

### Screens Inside the App

The desktop app shows screens in its own window, as tabs or side by side
(`crates/pace-app/src/screen.rs`, `workspace.rs`, `input.rs`).

- **One client core.** Every session, on every client, is `pace_client`'s. The phone apps
  reach it through UniFFI, and the desktop calls it from Rust (`pace_client::native`), which
  adds 4:4:4, whole frames for FFmpeg, the desktop clipboard and remembered monitors.
- **One decoder.** `pace-viewer` is also a library: the FFmpeg decoder, sound and controllers.
  Each screen has a session, a decoder and a sound stream of its own.
- **Drawing.** Each picture's planes (Y, then the color, as the decoder left them) are copied off
  the decoder on the session's frame thread, go up to the GPU as they are, and are made RGB by a
  shader of the app's own as egui draws the window (`screen/picture.rs`: OpenGL on Linux, wgpu on
  Windows and macOS): one to one, through the sharp scaler at another size, or bilinear where the
  GPU draws on the CPU and, on every device, in Games, which skips the sharp pass unless it was
  asked for by name (`PACE_SCALER=sharp`, `--scaler sharp`). A tab nobody sees copies and uploads nothing, and its decoder leaves its
  pictures on the GPU. Where the GPU can't take planes (OpenGL before 3.1, or a shader that would
  not build), each picture is converted to RGBA on the window's thread and egui draws it. A
  hardware decoder's picture is still read back into system memory first, which the viewer's
  window does not do (2.0 to 2.9 ms a 1080p picture on an RTX 3070): Pop Out moves a screen there
  ([performance](performance.md#the-apps-tabs)).
- **Presenting.** As in the viewer's window, a picture is drawn as soon as it arrives and shown
  without waiting for the display's refresh (V-Sync off; `PACE_VSYNC=1` waits). A drawing that
  brings no new picture (an animation, the pointer moving over the app) waits until a refresh
  interval has passed since the last one, so the window still draws no more often than the
  display shows (`pacing.rs`). On Wayland, where eframe has each drawing wait for the
  compositor's frame callback, a new picture is drawn without that wait. A picture counts as
  shown, for the delay the Session Bar, Statistics and Copy for AI say, once the window has
  presented it, as the viewer counts it.
- **Input.** After each frame, the app says where each picture was drawn and which has the
  keyboard. Keys and pointer events go to the session as they arrive. Keys, the clipboard, sound
  and controllers go to the screen last clicked. What the app draws over a picture (the Session
  Bar, its handle, the picture state's chip, a notice) is listed with it, and a click there never
  reaches the computer.
- **Full Screen** is the app's own window: `ViewportCommand::Fullscreen` with that screen alone in
  it, the sidebar and the strip away, its session untouched (`Workspace::full`). It ends with what
  it shows: the tab closed or put behind another, or the system's own way out.

### The Viewer Window

`crates/pace-viewer`, a screen in a window of its own, opened by Pop Out and `pace open`.

- **Reconnect.** The network task classifies how each connection ended. A lost link is retried.
  Anything that is a decision (a refused key, the host declining, a computer that is full,
  another device's Disconnect Others) ends the session ([protocol.md, 4.5](protocol.md#45-ending-a-session)). Input
  queued while down is discarded.
- **Silence before loss.** The host answers a ping every half second and sends its picture
  between. After two seconds with nothing from it (`pace_client::QUIET_AFTER`), every client
  says it is waiting (`quiet_banner`) and the core drops presses, moves and text rather than
  send them late; releases still go.
- **Text and shapes.** The brand's fonts read by `skrifa` and filled in by `ab_glyph_rasterizer`,
  with no system font library, and
  the kit's shapes rasterized in Rust (`kit.rs`).
- **The Session Bar** (`session_bar.rs`). Overlays never move the picture, so the one placement
  that draws the stream also maps the pointer. Events over the bar never reach the host.
- **Full screen and the keyboard grab** use SDL. The window tracks every key it pressed on the
  host and releases only those.

### Input and Focus Hints

| OS | Inject | Focus hint source |
|---|---|---|
| Windows | `SendInput`, on whichever desktop has the keyboard; Ctrl+Alt+Del through `SendSAS`; controllers through ViGEmBus | UI Automation (never run) |
| macOS | `CGEventPost` at the HID tap | The Accessibility API, four times a second |
| Linux | XTest; on Wayland Mutter's RemoteDesktop, KWin's fake input, virtual devices on wlroots, or the RemoteDesktop portal; `/dev/uinput` as the system service and for controllers | AT-SPI |

**Wayland input.** Positions go to the session's route in the coordinates it takes, from the
compositor's logical layout followed through `xdg-output`: a stream's own pixels for a monitor
of Mutter's, global logical pixels for KWin. Typed text goes by the desk's own layout, read with libxkbcommon,
because KWin applies a keysym's Shift one character late. A character no key makes goes by
keysym, which KWin types and Mutter drops; on wlroots it is typed on a second virtual keyboard
whose keymap has a key for it. Each D-Bus call waits for its reply, since a burst through the portal otherwise arrives out of order.

**Relative motion** travels as a running total in datagrams, so whatever is lost, the next
datagram brings it, and a click names the total it follows (protocol.md, 6.2).

**A focus hint** is a control message, `{editable, password, field, rect}`, sent only to a viewer
that asked, and never carrying what a field holds. The host waits 150 ms before saying focus left
a field. The core decides what the keyboard does (`pace_client::KeyboardFollow`): up when a field
gets focus, down when it leaves, and never against the person. On Linux, the host turns on the
desktop's accessibility switch for the sessions that asked. On Wayland, hints carry no `rect`.

### Scaling and Display Density

Display scaling is where remote desktops quietly go wrong: a picture that wraps or blurs, a
pointer that lands beside where it was aimed, a window that opens larger than the screen. Five
rules:

1. **Sizes come from the pixels, never from the desktop's metrics.** The host takes the frame's
   size from the captured image itself. Metrics such as "screen width" are in units that depend on
   the process's DPI state and stop matching the image when the display's scale changes.
2. **The host works in physical pixels.** On Windows it declares itself per-monitor DPI aware
   before touching the screen, so capture, pointer images and injected coordinates are all in the
   same unit.
3. **Pointer positions travel as fractions of the stream**, not pixels, so no resolution or scale
   on either end can shift them.
4. **One transform, used for both drawing and input.** The viewer computes where the stream sits in
   its window once, and both the picture and the pointer mapping use that. Nothing is scaled by a
   second mechanism the input path does not know about.
5. **One stream pixel on one screen pixel by default.** The viewer asks for a full-resolution window
   on dense displays and sizes it in physical pixels, so text is not resampled unless the user
   resizes the window. The rule keeps a picture that is already the screen's size sharp; it never
   shrinks one the host sent smaller on purpose. A picture smaller than the host's screen (a preset
   that favors motion holds it to about 1080p, a slow link takes a lower rung, all monitors at once
   are fitted to the encoder) stands for that screen (`pace_client::monitors::stands_for`, from the
   size the monitor list gives what is shown): a tab or full screen draws it as large as that screen
   would be, keeping its shape, and a window keeps that screen's size, so choosing Games does not
   leave a small picture in a black tab, and a rung taken mid-session changes nothing on screen
   but the detail. A picture the host's size, or a screen made for this device, stays one to one.
   A screen smaller than the space it is shown in is the one exception the person decides:
   **Fit to Window** draws it as large as the space allows, keeping its shape, and **Actual Size**
   one to one with a border, a choice remembered for each computer in the device's
   `screens.json` (`monitors::Asked::size`) and shared by the app and the viewer. Until it is
   made, `monitors::fills` decides: a space made for the picture (full screen, the viewer's own
   window, sized for it) is filled, and a tab only when filling would make the picture at least
   1.4 times as large (`FILL_FROM`), a 1280x720 screen in a 2200x1300 tab, where one to one leaves
   a small picture in a large dark area. Either way the picture is placed once and that rectangle
   serves the pointer too (rule 4), and a picture shown larger goes through the sharp filter
   below.

   **A picture sized for its window or tab** fits this rule rather than bending it. Each viewer
   tells the host how large it draws the picture now (`Hello.view`, then `view` once a new size
   has held still for half a second: `Session::set_view`): an app's tab its area (times its zoom),
   a viewer window that keeps its size (maximized, full screen, sized by hand) its own size, and a
   plain window, which follows the picture, the most it grows to, nine tenths of the screen. The
   host sends no more than fits in that and the display both, widened by the steps its picture
   sizes take (16 pixels across, 8 down), so a window that follows the picture and says its size
   back never shrinks it a step at a time. A screen made for this device is still made the
   display's size. The picture then stands for the host's screen as above, and laid out in the
   tab or window it comes back to its own size within a step: drawn one to one, or within a few
   pixels of it, where before a 4K screen in a 2304-pixel window was sent at the display's 2560
   and shrunk once more on the way to the screen.

**A host whose resolution changes.** The capture notices, holds the change until the capture thread
has dropped the encoder, then takes the new size from the pixels. The encoder reopens, the input
mapping moves, and a keyframe goes out. The viewer's window takes the new size.

**Several monitors** ([protocol.md, 5.6](protocol.md#56-monitors)). A host lists its monitors in
physical pixels, and shows one or all as one picture.

- A switch is a change of size like any other, with no reconnect. All monitors as one picture is
  scaled down when larger than the encoders take (4096 pixels a side) or the viewer's screen, and
  the monitor list says so (`all_size`).
- A switch to another monitor of the same size keeps the encoder where the capture reads the new
  monitor into the same memory (`ScreenCapture::retarget`: X11, which reads each monitor as a part
  of one root window): the next frame is a keyframe of it, 30 to 40 ms after the choice where
  reopening NVENC left the picture still for 160 to 220 ms on this machine, and up to 760 ms
  under load. Where a new monitor is a new stream (a Wayland portal's, the console's planes, a
  Windows output's duplication, a Mac's display stream), the encoder is opened again as before.
- Wayland and macOS place monitors in logical units, each with its own scale. Their hosts keep each
  monitor's own pixels and place it where those that come before it end (`composite::place`), so a
  2x monitor beside a 1x one shows each at its own detail, touching as on the desk.
- Every host lists its monitors with the primary first and the rest in screen order (left to
  right, top to bottom), and names monitors of one model by where they are ("Left", "Right"):
  `picture::order`. Where the system lays its desktop out in other units than pixels (a scaled
  Wayland desktop, a Mac), each monitor also carries its place in those units (`arranged`), and the
  viewers' map of the monitors is drawn from that, as the person's display settings draw it.
- The Linux system service reads each screen from the kernel, which knows nothing of where the
  desktop put it or how it turned it: it asks the owner's desktop through their helper
  (`system::arrange`), keeps the last arrangement it read for as long as the same screen is shown,
  and reads it once before a session opens, so the first list a viewer hears is the desk's.
- Every position goes through one mapping (`pointer_to_desktop`, then `pointer_to_piece`). A click
  in a black gap lands on the nearest monitor's edge.
- Only what changed on each monitor is copied or scaled, so a still monitor costs nothing.

**The stream fitted to the viewer.** `Hello` carries the viewer's display in physical pixels, and
the host sends no more than fits: the largest size that is a multiple of 16 wide and 8 high
(`platform::fit_within`), never larger than the screen captured on either side and never under
16 pixels on either side. A viewer's screen is taken to be at least 64 pixels each way. On macOS, ScreenCaptureKit scales on the GPU. On Linux and Windows the
encoder is opened with the capture's size as its source, and every scaler uses one box filter
(`encode/shrink.rs`), so text keeps its weight: NVENC on Linux with a CUDA kernel (`shim/scale.cu`),
VA-API with the GPU's video processor, Windows with a shader, and OpenH264 on the CPU.

**The picture at another size.** At one stream pixel on one screen pixel nothing is resampled.
When a window, a tab or a zoom shows the picture larger or smaller (a reduced stream shown at full
size, a 4K screen in a smaller window), every viewer draws it through one filter of its own instead
of the GPU's bilinear one, which blurs text when it enlarges and drops detail when it shrinks:

- **Catmull-Rom** (the cubic with B = 0, C = 1/2): sharp, and it passes through the stream's pixels.
  Each screen pixel's center `c`, in stream pixels where pixel `i`'s center is `i`, is
  `(p + 0.5) / k - 0.5` for screen pixel `p` and `k` screen pixels per stream pixel, on each axis.
- **Widened when smaller.** The kernel is stretched by `1 / s`, `s = min(k, 1)` (no less than 1/4),
  so a smaller picture averages every stream pixel under it rather than skipping some: four taps a
  side when larger, about `4 / s` when smaller, each weighted `w((i - c) * s)` and the sum divided by
  the weights' total.
- **No halo.** Each result is held between the least and greatest of the stream pixels under the
  kernel's positive part (`|i - c| * s < 1` on both axes; the 2 by 2 nearest when larger), so an
  edge stays as sharp as Catmull-Rom makes it without the light and dark fringe its negative lobes
  put beside text.
- **Chroma.** A 4:2:0 picture filtered before its colors are converted takes luma through the
  filter and its half-size chroma bilinear; RGB and 4:4:4 take every channel through it.

`--scaler linear` (`PACE_SCALER=linear` for the app, the launch argument `-PaceScaler linear`
on the iPhone and iPad, the extra `--es PaceScaler linear` on Android) draws with the GPU's
bilinear filtering instead, as every viewer did before. `pace_viewer::scale` holds the desktop's
choice; the shaders are `crates/pace-viewer/shaders/scale.wgsl` (Vulkan), `scale.frag` (OpenGL)
and one in each other viewer's own language.

**A window drawn in software.** Where the CPU does the GPU's work (Mesa's llvmpipe or softpipe,
SwiftShader, Windows' WARP, SDL's own software renderer), the viewer's window samples a picture
shown one to one without filtering, as the app's tabs always do, which halves the viewer's CPU
there ([performance](performance.md#findings)). A picture at
another size is drawn bilinear there, in the window and the app's tabs alike, since the sharp
filter costs a software rasterizer about 15 ms a frame at 1920x1080; `PACE_SCALER=sharp` asks for
it anyway. The viewer's log says `drawn in software` when this applies.

**A screen made for the viewer** ([protocol.md, 5.6](protocol.md#56-monitors)). A viewer that
adds a screen gets a screen the host makes for the session, with the viewer's pixels
(`Hello`'s `display`, kept to what the encoders take) and its display scale, so rule 5 holds with
nothing scaled: an iPad works in an iPad-shaped desktop, and a computer with no monitor has a
screen at all. `display::plan` decides the size. The scale is the viewer's, lowered in quarter
steps until the desktop is at least 600 by 800 points, since a phone at 300% would leave 430. Where
the system has no scale per screen (X11, Windows), the screen is made smaller by the whole part of
the scale instead and the viewer shows it larger.

- The made screen is one more monitor to the capture, which shows it like any other, so input,
  the pointer and resizing work as for a monitor (`crates/pace-host/src/display/`).
- **Never stood in for** (`display/withhold.rs`): every platform's capture is wrapped in one
  guard, and its `verdict` is the one place the host decides what leaves the computer. A session
  that chose a made screen is sent it only while the capture shows it and says it could make it;
  otherwise a black picture the viewer's size, `withheld` in the monitor list, and no injected
  input, whatever the capture underneath fell back to. A capture changes what it reads only in its
  own `resize`, which the guard wraps and judges straight after, so no grab of a real monitor
  slips in between. A new `display` size or a `choose_monitor` of `"fitted"` tries again.
- **How it joins the desktop** (`display/join.rs`): as the main screen or beside the monitors. A
  viewer's word wins; with none the host decides once, when it makes the screen: main only while
  nobody is using the computer or the privacy screen is on. Every system's idle counter also counts
  what the host injects, so the host notes its own input and a reading older than that says
  nothing; the reading from before the viewer's first input stands in. A system that cannot say
  counts as in use. Main because of the privacy screen goes back when that goes off.
- **The last choice** (`display/last.rs`) is kept with the computer rather than the device, so it
  follows the person across their devices with no sync. A guest's choices are never kept, nor is
  a second screen's. A remembered main gives way to a computer in use. A second device joins the
  picture as it is, and the screen stays as it is until the last device leaves.
- **A second screen** is a `hello` with `opens: "second_screen"`: a made screen beside the
  monitors, nothing blanked, nothing remembered. It is a picture of its own (`picture/hub.rs`):
  its own capture, encoder, input and pointer, which no other device joins and which joins no
  other device's, so a device opened as a second screen while another views a monitor gets a
  screen of its own rather than that monitor. Asked firmly beside, it is never made the main
  screen or the computer's one screen at another size in its place (`Joins::refused`): where
  there is no room beside the monitors the picture is withheld with why. Each picture's capture
  says which screen it made (`ScreenCapture::made_id`); `display/made.rs` keeps the list, so
  another picture's One Screen and privacy screen leave a device's screen alone and its Monitors
  list names it for that device. On Wayland each picture's input and pointer follow the sharing
  session its own capture reads (`sharing::Lane`), not the newest one.
- **A dropped connection:** when the last viewer's connection is lost, rather than the viewer
  choosing to leave, the whole capture waits 60 seconds for that device (`display/kept.rs`). No
  other device takes it, and a guest's is never kept.
- **X11:** RandR. A virtual server's one output takes a new mode; a server with nothing lit has
  its screen sized and a monitor defined over it; beside real monitors a spare output is lit.
- **Wayland:** KDE Plasma and GNOME make a virtual output for a session that asks for one, on
  their direct route or through the portal. Sway and Hyprland make a headless output by their own command, read directly.
- **macOS:** a `CGVirtualDisplay`, Retina for a viewer at 150% or more, turned or resized in place
  (`applySettings`). CoreGraphics tells a process of a display that appears only through an
  application's events, so on a Mac every command that makes one runs AppKit's event loop on its
  main thread and its work on another (`macos::with_display_events`).
- **Windows:** Pace Remote's own indirect display driver, added only when a person turns it on
  (`packaging/windows/driver/`), adds a monitor of the viewer's size that goes when its handle
  closes. Without it, the monitor of another virtual display driver takes a mode of that size.
- **The Linux system service** hands over to the owner's helper to make one or to blank the
  monitors, on the signed-in desktop only.

**The privacy screen** blanks the computer's own monitors while a viewer has it open. The
computer's keyboard and mouse keep working, as they do in every session: the person at the desk
and the devices share control by design. On X11 and
macOS their brightness tables go to black, which the capture does not pass through. On Windows a
black window covers each monitor and is left out of the capture. On Wayland the outputs are turned
off while the session works in a screen made for it, since a monitor that is off sends no picture.
Whatever was changed is put back when the session ends. On Linux a watcher process does it if the
host dies first, and the host changes nothing unless the watcher is running; on macOS and Windows
the system undoes it with the process.

**One Screen** (`display/one.rs`) keeps just the screen shown while a device that asked is in:
the computer's other monitors off (RandR CRTCs on X11, `kscreen-doctor`, Mutter's temporary
`ApplyMonitorsConfig`, `swaymsg` and `hyprctl` on Wayland, `SetDisplayConfig` not saved on
Windows), mirrored onto it on a Mac, and with "sized" the kept monitor in its mode nearest the
viewer's shape (`one::nearest_mode`). Every change is guarded as the privacy screen's are, and
also written down in the host's folder (`screens-undo/`) until it is put back, so a computer
that lost power with it on is put back by the next host to start (`guard::replay_left`); KDE
keeps its layout across a restart and would otherwise come back changed. Windows puts back its
own recorded layout (`SDC_USE_DATABASE_CURRENT`), which One Screen never saves over; a Mac's
change is for the host process alone. A direct Wayland route opens new streams of the monitors
that come back, and of the kept one when its mode changes (GNOME pauses its stream then, KWin
goes on at the old size); through the portal they come with the next connection, and a monitor
shared through the portal is not sized, since its stream cannot be opened again.

**A picture made smaller for the network keeps the window.** Every datagram of a reduced picture
says so (the `reduced` flag, [protocol.md, 7.1](protocol.md#71-the-video-datagram)), and the viewer
draws it scaled up, so a slow network never shrinks the window.

**A phone in portrait** asks for one screen's worth of pixels, long side across, in both
orientations: one to one in landscape, and magnified about two times in portrait. That is the
deliberate exception to rule 5, because the literal version would send a picture twice as wide as
the phone is tall.

### Audio

What the host's speakers play, to the viewer's speakers, and on a Linux or Mac host a viewer's
microphone the other way.

- **Negotiation.** `Hello` says `audio: true`, and `Welcome` answers `"on"` or `{"off": reason}`.
- **Capture** (`platform::SoundCapture`). Linux: the default output through a PipeWire stream of its own, whose class keeps it off the
  list of programs recording that lights GNOME's microphone icon, or else its monitor through PulseAudio's
  simple API, opened with `dlopen`. Windows: WASAPI loopback. macOS: ScreenCaptureKit. Each keeps up to
  250 ms for a reader that is late (PipeWire's data thread hands each buffer over and back at once, the
  Mac's callback queues, WASAPI's own buffer is that long), so a busy machine, or the system service
  asking the owner's helper for each frame, delays the sound rather than losing some of it: a loss is
  a click.
- **Encode and send.** Opus at 48 kHz stereo in 5 ms frames, 192 kb/s by default, each leaving at
  once as its own datagram, never behind video.
- **Loss.** No resends. Every datagram also carries the previous frame, so one lost datagram is
  rebuilt exactly from the next, and two in a row fall to Opus's FEC or concealment.
- **Playback** (`pace-sound`, one implementation for every app). An adaptive buffer keeps as much
  slack as the spread of the frames' travel times over the last 30 s, plus 5 ms, between 10 and 150
  ms; before the first sound it watches 100 ms of packets for it. An underrun the spread did not
  foresee (a device asking unevenly) raises a floor of its own, 20 ms the first time and 10 after,
  given back an eighth at a time each calm 10 s; one the device causes as it starts, filling its own
  buffer, does not. The buffer plays up to 0.5% faster or slower to follow the host's clock and
  give back delay, through a 16-tap windowed sinc whose speed glides over half a second; more than
  60 ms too much is cut by a 5 ms crossfade where the sound before and after match best, and
  playback after silence fades in. Every player (SDL, AVAudioEngine, `AudioTrack`) plays what it is
  handed as it is.
- **Lip sync.** Audio trails the picture and is never ahead: about 43 ms from the host's speakers
  to the viewer's on a clean link, its buffer included
  ([performance](performance.md#findings)).
- **A viewer's microphone** (`microphone.rs`). Use My Microphone sends the device's microphone as
  Opus datagrams once the host agrees, one device at a time. A Linux host plays it into a PipeWire
  source that exists only while it is on, at the lowest priority, so it never becomes the default
  over a microphone the computer has; under the system service, which has no PipeWire of its own,
  the owner's helper makes that source in the owner's session (`helper-job microphone`) and the
  service writes it each datagram as it comes, from a thread of its own that lets one go rather
  than hold up the session. A guest is refused. A Mac host plays it into Pace Remote
  Microphone, an audio server plug-in (`shim/microphone_driver.c`) an administrator adds with
  `pace share microphone on`: a hidden feed device only a host that showed its account's key may
  play into, and a microphone on the same clock that exists while one does
  ([macos.md](macos.md#a-viewers-microphone)). Windows
  can add a microphone only with a kernel audio driver Microsoft has signed, so it answers with
  that reason.

### Game Controllers

A controller at the viewer plays games on the host as if it were plugged in, with rumble, and with
its motion, touch surface and light on a controller presented as a DualShock 4. Planned: a Windows
driver of our own.

On a Mac host every controller is written as a virtual DualShock 4 (`macos/gamepad.rs`), in the
USB reports `dualshock4.rs` makes for the Linux host's `/dev/uhid` road too, with rumble and, as
itself, motion, touchpad and light. macOS makes such a device only for a program Apple entitled
(`com.apple.developer.hid.virtual.device`), root included, so it has never run
([macos.md](macos.md#game-controllers)).

- **Negotiation.** `Hello` offers `gamepads`, and `Welcome` answers `on` with slots or `off` with a
  reason.
- **On the wire.** Slots 0 to 3. Arrived and left are input events. State is the whole controller,
  never a change, so nothing can stay held. Each state is a datagram with a sequence number, and each
  button change also goes on the stream, numbered. The host takes a change from whichever path brings
  it first (`pace_protocol::gamepad::PadMerge`).
- **Motion, touch and lights.** After a controller arrives the host says what it presents of it
  (`pad_features`), and only then does the viewer turn on its sensors. Readings go as datagrams of
  their own, whole, at most 125 a second, and a controller lying still sends four a second
  (`pace_protocol::gamepad::SensorPacer`). A finger touching or lifting goes at once and is repeated.
  A reconnect keeps a controller's last motion reading and sends it again as soon as the new
  connection's host asks for motion, so the host's new controller has its motion even while the
  controller lies still.
  On Linux the DualShock 4 is made through `/dev/uhid`, so the kernel's `hid-playstation` driver makes
  the controller, its motion sensors and its touchpad under one `uniq` id, which is what SDL pairs them
  by, and a `hidraw` node, through which SDL reads the touchpad and sets the light. A game's rumble and
  light come back as the controller's output report (`pad_light`). Without `/dev/uhid` or the driver it
  falls back to uinput devices named and scaled the same, which SDL does not pair. On Windows the
  DualShock 4's extended report through ViGEmBus, which also brings back rumble and the lightbar
  (`pad_light`). A host hearing nothing for a second lifts every finger and stops any turning.
- **Pacing** (`pace_protocol::gamepad::Pacer`). On change, a stick's at most 250 a second and a button's
  at once, then every 10 ms for 100 ms. A host rests a controller after a second of silence.
- **Host** (`platform::VirtualGamepads`). One thread per session owns the virtual controllers. Linux:
  `/dev/uhid` for a DualShock 4 (`uhid.rs`), and otherwise `/dev/uinput`, copying the kernel's driver
  for each kind so games recognize it: `xpad`'s Xbox 360, `hid-playstation`'s DualShock 4,
  `hid-nintendo`'s Switch Pro. Windows: ViGEmBus, when installed, an
  Xbox 360 controller, or a DualShock 4 with the setting `gamepads-as-themselves`.
- **Touch controller** (`pace-client` `touch_pad.rs`). The layout, what each control sends and the
  fingers are the library's; the phone apps draw it in a view beside the stream view, which takes a
  finger only on a control, so the gesture recognizer never sees one. So are the layouts a person
  makes: where each control was put and how large, for each way the device is held, in
  `touch-controller.json` in the device's data folder, and the edit itself (which control a finger
  picks, moves and sizes), during which the pad sends the host nothing. The apps draw the edit's bar.
  On a touchscreen laptop, `pace-viewer`'s `touch_pad_view.rs` holds one over a picture for the
  app's tabs and the viewer's window alike: the fingers it holds, and what to draw as shapes each
  paints its own way. Both keep the layouts in the viewer's data folder, so they share one.
- **Releasing.** When the session ends, the viewer loses focus or the link drops, every controller is
  put at rest and removed.
- **Viewer** (`pace-viewer` `gamepad.rs`). SDL3's gamepad layer, with no dead zone. Every button,
  Guide included, reaches the game as pressed. Holding Back and Start for a second opens the Session
  Bar, and holding Back and the right shoulder hands the controller to the pointer.

## 5. Client Apps and the Mobile Experience

The UI is native on each platform and thin: state and logic live in the
Rust core and reach Swift and Kotlin as generated bindings (UniFFI). Video
and input never cross a bridge.

| Platform | UI | Why |
|---|---|---|
| iPhone, iPad | One SwiftUI app | One codebase covers both, with VideoToolbox and Metal. Full access to hinge and posture APIs, pointer and hardware keyboard, Face ID, widgets, Shortcuts |
| Android | Kotlin + Jetpack Compose | Jetpack WindowManager for folds and postures, desktop windowing on tablets and ChromeOS |
| Linux, Windows, macOS | egui (`eframe`) app + native Rust viewer window | One small native program on three systems, the Rust core in-process with no bindings, and no web view to build or ship. The app shows screens in its own window, as tabs or side by side; the viewer window is the path with no copy ("Screens Inside the App") |

What "work from your phone" needs, beyond a fast stream:

- **Layouts by posture.** Flat phone: full-screen stream with an overlay
  toolbar. Laptop pose (iPhone Duo, Android foldables half-open): stream or
  terminal on the upper half, keyboard and trackpad deck on the lower half,
  one thing at a time. Book pose (half open, the crease down the middle):
  the picture crosses it, every control floating over it moves to one
  side (`clear_of_crease`). A foldable opened out has a tablet's room
  (`workspace_room`). Tablet:
  stream plus an optional side panel (terminal, files),
  with multiple windows and external-display support. Built in the
  iPhone and iPad app ([apple.md](apple.md#several-computers-at-once)).
- **Several computers at once.** What a phone or tablet has open is one
  set, as the desktop app's strip of tabs: screens, terminals and file
  lists. The set and its rules are in the core
  (`crates/pace-client/src/open.rs`, `OpenSet`): the order, which one
  is in front, where keys, the clipboard, sound and controllers go,
  side by side and the side panel where a window has the room, and
  where a fold splits a session (`laptop_split`) and how the deck under
  the crease is laid out (`laptop_deck`). Each app keeps the
  live things by the ids the set gives them and draws what it says.
- **Text input that feels local.** Focus hints raise the keyboard. The
  native text system handles autocorrect, dictation and IMEs and sends
  text events. An accessory row adds Esc, Tab, Ctrl, Alt, Cmd and arrows.
  A hardware keyboard or mouse goes straight through: every key as its
  physical key, every button as a press and a release, fine scrolling,
  and relative motion when the mouse is locked.
- **Two touch modes, one recognizer.** Direct (tap where you look) and
  trackpad (the screen is a touchpad), with pinch zoom that keeps pointer
  coordinates exact. `pace-client`'s `touch.rs` turns raw touches into what
  to send, draw and buzz, for the phone apps, the desktop viewer and the
  app's screen tabs alike, and holds every timing, the trackpad's
  acceleration (`trackpad_gain`) and how far a zoomed view follows a
  steered pointer (`follow_pointer`). `trackpad.rs` decides where the
  steered pointer is drawn at each display frame (the path resampled at
  the frame's time, `Session::pointer_drawn`) and where a step takes it:
  held to the one monitor shown, or with All Monitors onto the nearest
  monitor, never into a gap. It never changes what is shown. A desktop's
  touch settings
  (`pace-viewer`'s `touch_prefs.rs`, `touch.json` in the viewer's data
  folder) are shared by the app and the viewer. A Mac hands a window's
  touches only to gesture recognizers, so each program puts one of its own
  on its view (`mac_touch.rs`) and feeds what it sees to the same paths.
- **A display that fits.** The stream is fitted to the device's screen, or
  the computer makes a screen of the device's own size and scale (section
  4, "Scaling and Display Density").
- **Networks that change.** Delay-based rate control, a low-data mode, and
  sub-second resume.

### What a Computer Last Said

**Built** for the desktop app, the iPhone and iPad app and the Android app.
Each answer a computer gives this device is kept in `last-seen.json`, beside
the fleet's files (`crates/pace-client/src/last_seen.rs`): when it answered,
how it was reached, its version and its SSH port. A card keeps that once the
computer stops answering, with its age, across a restart of the app. The
words ("Seen 12 min ago", the banner over a fleet where nothing answers) are
the core's, so every app says the same.

A message's first letter is capitalized in one place,
`pace_protocol::text::sentence_start`, which leaves alone a name the program
has read from the fleet's list or been told, and any first word that is not
plain lowercase (a command, a path, `macOS`).

### Home, the Sidebar and the Fleet Table

**Built** in the core and the desktop app; each other app draws them in place of its own fleet page
([the brand kit](../brand/README.md#lead-card) has their look, and its
parity table says which apps do).

The app is organized by the person's computers, and what each page shows of
them is decided once (`crates/pace-client/src/home.rs`): which computer
leads Home, the order of the rest, the group chips and Open All, what a
press on a card does and which buttons it has, the sidebar's computers, the
Fleet table's rows and filters, when search shows, and every word. An app
draws the answer and does what a `CardAct` says.

It is made of two lists, both the app's to gather:

- **Who the devices are** (`FleetDevice`), from `Device::fleet_devices`:
  the fleet's list with what this device remembers of each (its role, kind,
  groups, last answer, last picture, when it was last opened). It reads
  files, so an app reads it when the fleet, a check or a picture changed.
- **How each stands now** (`DeviceNow`): the last check, the session or tab
  open on it, a wake under way, and on a desktop what Tailscale says.

`crates/pace-client/src/status.rs` turns those into one status for each
device, its lamp and word, the line of what it is, and why it can't be
opened. Everything here is a plain function of its arguments, with no I/O,
so an app may call it at every redraw.

A computer that doesn't answer is **Asleep** where it said it can be woken
and something else in the fleet does answer; otherwise it is Offline: with
nothing answering, it is more likely this device that is cut off.

Order never follows a check, so nothing moves under a finger: cards and
rows stand by name, and only opening a computer changes the lead. What is
open on the computer in front is the title row's strip (`OpenSet::strip`),
which every tablet and phone keeps in the core and the desktop app keeps in
its own tabs (`crates/pace-app/src/workspace.rs`).

The desktop app draws the pictures in `crates/pace-app/src/pictures.rs`: each
place asks for its picture at the size it is drawn, in the window's pixels,
and one thread reads, cuts and scales it, so the interface never waits and no
picture is stretched, a window being resized included.

### Last Pictures

**Built** in the core, the desktop app and the viewer's window; an app that draws cards hands it
pictures.

`crates/pace-client/src/pictures.rs` holds the rules and the store;
[security.md](security.md#last-pictures) says what is kept and what never
is. A session knows what its computer said of its screen (`showing`), of
the focus (`focus_hint`) and of its monitors, and answers
`Session::picture_due` from that: the app asks about once a second while the
session is in front, and once as it leaves the front or ends. After a yes
the app takes the picture it shows, off its frame path, as pixels or as a
JPEG, and calls `Session::keep_picture`, which returns at once. One thread
of the library's makes it small, waits two seconds, asks the rules again,
and writes the file beside the old one before it takes its place. Nothing
runs per frame, and nothing is sent to the computer for it. A tab in the desktop app has its
picture in memory already. The viewer's window draws its once more, small, into a texture of its
own after it has presented, and reads that back; where only the system's own presenter can draw
the decoder's picture (a Mac), it has the decoder hand over one through system memory.

Files are named by the computer's key, so a rename keeps the picture.
Deleting is `pace_cli::pictures`, which the `pace` command shares. The
switch is a file beside the pictures (`last-pictures.json`), not one of the
app's settings, so a screen popped out to a window of its own, and the next
version, read the same answer.

### Flows: One Walk, Drawn by Every App

**Read this before adding a screen.** A *flow* is something a person
walks through to change their fleet: create it, join it, add a machine,
remove one, use the recovery code. Each flow is written once, in the core
(`crates/pace-client/src/flows/`), and the apps only draw it. An app
holds none of a flow's steps, rules or words, so the desktop app, the
iPhone and iPad app and the Android app behave and read the same, and a
new step needs no change in any of them. **Built** for the desktop app,
the iPhone and iPad app and the Android app.

How it works (`crates/pace-client/src/flow.rs`):

- `Device::start_flow(kind)` returns a `Flow`. At any moment it has a
  `Screen`: a title, **blocks** to draw from top to bottom, and buttons.
- The blocks are a small vocabulary that every app draws once, with its
  own kit: text, a heading, a numbered step, a field, a check box or a
  switch, a radio group (`Block::RadioGroup`), a segmented tab bar
  (`Block::Segmented`), a live QR pairing card with ticking countdown
  (`Block::QrPair`), a collapsible disclosure (`Block::Disclosure`), a
  code (a join code with its QR code, a secret shown once, a command), a
  banner (with no button, one, or an answer and its other way), a status
  row, a spinner, a group of actions (`Block::Actions`), a change (before
  and after), an activity row, a divider.
- **The model says how, so no app guesses.** A field says what it takes
  (`FieldKind`: a name, a code, an address, a secret) and whether the
  person types in it now (`focus`); a group of actions says its look
  (`ActionsLook`: choice rows, a stack of buttons, or a Quiet action
  beside the heading or step above); a code says what it opens in large
  print (`LargeCode`, its lines set by `pace_client::kit`); a page says
  what the system's Back presses (`Screen::back`). A notice carries how
  long it stays and a key a later effect can take it back by
  (`KitNotice`, `Effect::Withdraw`). What every app draws the same way
  outside a flow (a notice's time, the Fleet ID's large print, the admin
  lock chip) is in `crates/pace-client/src/kit.rs`; what a session says
  and offers while it connects, reconnects or has ended (the panel's
  heading, words and buttons, and which is the main one) is in
  `crates/pace-client/src/ended.rs`, carried on the session's states;
  what it says at each moment while it is open (the sound, the
  microphone, the clipboard, files and drags, a monitor, Paste, its
  switches) is `crates/pace-client/src/said.rs`, a `Moment` each app names
  and `says` puts in words. brand/README.md, "Parity", names the code that
  draws each on every platform.
- **Copy for AI**, the description of a problem a person pastes into an
  assistant or a bug report, is written in one place,
  `crates/pace-cli/src/for_ai.rs`, which the host's `pace doctor --for-ai`
  and every app share (`crates/pace-client/src/for_ai.rs` gathers what a
  session and a flow know). Its `Report` has no `String` in it, only
  numbers and the program's own words, so a name, an address or an
  error's text has nowhere to go. What another computer said is
  recognized against a list, and left out when it isn't on it. A new kind
  of failure gets a `Trouble` and its words there; a new `pace doctor`
  check, a line in its `CHECKS`.
- The app tells the flow what the person did (`set_text`, `set_on`,
  `press`) and draws again when the flow's listener says it changed. A
  flow goes on while the app is in the background: what it waits with (a
  join code, an offer of the fleet key) ends by its own clock, said on
  screen.
  Slow work (signing, reaching a computer, waiting to be added) runs on
  the core's threads, never the UI's.
- What the app must do itself arrives as **effects**: say this in a
  notice, read the fleet again, open this computer, open a group's
  computers, start another flow, open a link, show a group by its new
  name, open a computer as a guest, open the share sheet with a recovery
  code (a phone's; a desktop's flow saves the file itself), keep a flow
  listening with no sheet (a guest's knock a check heard).
- The ways in are data too. `member_menu`, `fleet_menu`, `group_menu`
  and `fleet_notices` give each menu row and banner its label, whether
  it is enabled and why not, and the flow it starts.

Each app has one renderer and nothing per flow:
`crates/pace-app/src/flow.rs` (egui, as a dialog or a page) and
`apps/apple/PaceRemote/FlowView.swift` (SwiftUI, as a sheet or part of a
page), and `apps/android/.../FlowView.kt` (Compose, the same shape, over
the Kotlin bindings UniFFI generates from the same types).

To add a step or a flow, write it in `flows/`, as a type that implements
`Steps` (its state, `screen()` and `press()`), and add its `FlowKind`.
Use the blocks there are: a new kind of block is a change to every app's
renderer, so it needs a reason the existing ones cannot serve. To change
a word, change it in `flows/`, the only place it is written (what a
computer answers, and what `pace-cli` says of a failure, pass through
as they are). To see a flow without an app, the `probe` example walks
one and prints each screen (`crates/pace-client/examples/probe.rs`).

What a flow needs of the device it runs on comes through two seams. A
phone or tablet gives its Keychain (`RootKeyStore`). A desktop gives a
`Desk` (`pace_client::native`): the folders the `pace` command uses,
its Tailscale, and its host program for This Computer. Not everything is
a flow: a session, the terminal, a computer's files and each platform's
own navigation stay native, because they are what the platform is for.
[Screens and Flows](#screens-and-flows) lists which are which.

**Typing on a phone is shared the same way** (`pace_client::typing`).
The typing preview is the text field the system types into, so the
system's autocorrect, dictation and input methods work and a finger
moves its caret and selection, and the core says what each change of its
text or selection means for the computer (Left and Right to where it
changed, backspaces for what went, then the new text), when it can no
longer stand for the computer's text and empties, what it shows in its
place, what a latched key does and what the Terminal Keyboard changes.
Only the hookup is native: the field and its traits, where it is drawn,
the key row's drawing, hardware keyboards.

**The desktop app, built.** `pace-remote` (`crates/pace-app`) is the
way in on Windows, Linux and macOS. It calls the same fleet code as the `pace`
command (the `pace_cli` library), runs its sessions in its own process
on `pace_client` ("Screens Inside the App"), launches the `pace-viewer`
program installed next to it for a screen in a window of its own, and
asks `pace-host doctor --json` about this computer. Slow work (Tailscale, hosts, programs) runs
on a background runtime; the window never waits on it.

- First run (a full-bleed 3-step flow, hiding the sidebar and bottom bar,
  with Join as a Guest above the steps for someone who only has an invite):
  **1. Name This Device** (saving the chosen name into `tailnet::Settings`
  before Tailscale starts), **2. Connect Your Devices** (auto-skipping
  when Tailscale is already connected, otherwise offering the built-in
  Tailscale or the Tailscale app, with Set Up Later for the local network
  alone), and
  **3. Start or Join a Fleet**, which asks whether this is the first
  device set up with Pace Remote: **Start a New Fleet** and **Join a
  Fleet** look alike (Start listed first on a desktop, Join on a phone).
  Share This Computer's Screen starts on for a desktop and off for a
  laptop (`pace_network::wake::local::chassis`). With it on, the one
  pairing makes the machine a computer the fleet can open that can open
  the others too. The name typed at step 1 is kept beside the fleet
  (`Device::chosen_name`), so leaving or Use Recovery Code offers it
  again.
- Home, the sidebar and the Fleet table ("Home, the Sidebar and the Fleet
  Table"), from the fleet's list, a check of each computer's host every ten
  seconds and what Tailscale says. Click or Enter opens a ready computer,
  Shift+Enter a terminal on it; typing searches; **Ctrl+K**
  (**Cmd+K** on macOS; **Ctrl+Shift+K** in a terminal; **Ctrl+Alt+Shift+K**
  on a screen) opens the Command Palette.
- Add (bidirectional PAKE pairing via `Purpose::PairInvite`: an admin
  device defaults to **Show Join Code** with a 5-minute single-use QR
  code and fingerprint verification, plus an **Enter Join Code** tab
  for headless computers and servers; `pace_cli::add`), **Device Access**
  (`FlowKind::Permissions`: the member's role, `FleetRole`, as one choice
  that says what changing it does, and collapsed Technical Details), Remove,
  Rename, the recovery code, groups and a computer's Recent Activity: each
  a flow (above), drawn as a dialog or content-sized mobile sheet.
- Sessions: a computer open from here shows it on its card (Open Now,
  Connecting, Reconnecting), whose click shows its tab and whose menu
  has Disconnect. A screen in a window of its own (Pop Out) is listed
  on Home, In Their Own Windows, with Bring Back, Focus and
  Disconnect (on Linux and macOS Disconnect asks the viewer to close; on
  Windows it stops the viewer's process); the last ending of one that
  was not by choice is read from the viewer's exit status and last
  line.
- Four pages: Home, Fleet, This Computer and Settings, with no tabs inside
  them. What opens on a computer (its screen, a terminal, its files) is a
  tab in that computer's strip in the title row
  (`crates/pace-app/src/workspace.rs`); a tab in front takes the page's
  place, and the sidebar brings the page back ("Screens Inside the
  App").
- Groups (built): names for computers opened together, in the roster
  (`Roster::groups`, a name and its computers by host key), so every
  device shows them and only an admin device changes them. Home and the
  Fleet table have a chip for each group, whose menu has Rename and Delete;
  a computer's menu has Groups. Open All
  opens each ready computer in a tab, shown side by side
  (`App::open_computers`).
- This Computer: one **Share This Computer** switch (an admin device signs
  its own host key into the roster; any other member waits with a join code,
  as a machine at first run does, and takes the roster it receives only if
  its fleet's root key signed it; then `pace-host service install`, or
  `uninstall` when it is turned off; with `--demo-tailnet`, a `pace-host
  run` child of the app instead), **Keep Sharing at the Sign-In and Lock
  Screen** nested under it (elevating natively with a collapsed **Manual
  Command** disclosure fallback), **Permissions** (including **Ask for
  Consent Now** on Linux Wayland), and a calm **System Health** summary
  card that surfaces only actionable warnings inline and collapses full
  `pace doctor` details behind **View System Health Details** with
  copyable diagnostics.
- Recent Activity, in a computer's menu: that computer's audit log. This
  computer's own is read directly from the active user or system-service
  audit log (separating operational/permission failures from cryptographic
  tampering alarms); another's on an admin device through
  `pace_cli::activity`, the same code as `pace activity`, with who else
  keeps each entry.
- The tray (`crates/pace-app/src/tray.rs`, the `tray-icon` crate; on
  Linux its StatusNotifierItem backend over D-Bus, with no GTK): controlled
  by **When Closing the Window** (`Keep Running in System Tray` or `Quit
  Pace Remote`). On Linux Wayland, closing to tray exits the eframe loop
  so the Wayland toplevel is genuinely destroyed while the tray loop stays
  alive and recreates the window on activation; on X11, Windows, and
  macOS the window hides. Its menu shows sharing status with a quick
  Start/Stop Sharing toggle, fleet computers, Add a Device, Invite a
  Guest, Open Pace Remote, Settings, and Quit. A second launch from the
  same data folder asks the running app, over a loopback port named in
  `app/window.port`, to show its window, and exits. The file also holds a
  random token, readable only by the account, which the request must
  carry, so another account on the computer cannot ask.
- The connected sign is the host's, so it shows whether or not the app
  is running. `crates/pace-host/src/connected.rs` keeps one list of who
  is connected (the screen session and every SSH login, by the roster's
  name). `crates/pace-host/src/sign.rs` draws it in a process of its
  own, `pace-host sign`, in the session of the person at the computer,
  started when someone connects and told the list as lines of JSON. A
  StatusNotifierItem or a notification on Linux (both D-Bus, so X11 and
  Wayland alike), the notification area on Windows, the menu bar on a
  Mac. A system service's sign is started by the owner's helper on Linux
  and macOS, and in the console session on Windows. Where the app's tray
  icon is showing, it carries the sign, so a computer has one icon:
  `pace-host sign` hands it the list over `pace_sign::link`, a Unix
  socket or named pipe that admits only the same account, and takes its
  own icon down once the app confirms it. Every change must be confirmed
  within 3 seconds; if the app quits, hangs or hides its icon, the sign
  shows its own again. The icon is the brand's p, its counter lit while
  someone is connected (`pace_sign::mark`, drawn by `brand/build.py`).
  Disconnect closes a
  screen session with code 9 and an SSH login with
  `pace_ssh::DISCONNECTED_HERE`; both are final for the client.
- A terminal on a computer, in a tab of the open strip
  (`crates/pace-app/src/workspace.rs`, `shell.rs`). Each
  tab's session runs on the app's background runtime:
  `pace_cli::reach::reach` connects to the host's SSH port (the same
  code as `pace ssh-proxy`, with the same errors), and
  `pace_ssh::client::open_shell` speaks SSH in-process with `russh`,
  asking for a kept shell (section 6) and attaching to it again when the
  connection drops or the app restarts (the tabs are kept in the app's
  settings), logging in with the device key and trusting the host's key only when
  the roster gives that host that key (`key::host_key_trusted`, as
  `pace ssh-known-hosts` does for OpenSSH). Output is parsed by
  `alacritty_terminal` into a grid behind a fair lock; the interface
  thread only locks it to draw, and sends keys, pastes and sizes down a
  channel, so a flood of output never waits on drawing. A host that ends
  a session with a reason (SSH turned off, a device refused) has its
  words shown; a closed port is told apart from a host that is not
  running by the fleet's last check of that computer. Open in System
  Terminal still runs `pace ssh <name>` in the system's terminal program
  (`TERMINAL`, else the first common one on the `PATH`; Windows Terminal
  or a console; Terminal on macOS). Cards learn whether SSH is on, and
  its port, from the host's fleet welcome during the sync the app
  already runs every ten seconds: no extra round trip.
- A computer's files, in a Files tab of the same strip
  (`crates/pace-app/src/files.rs`, `files_view.rs`, `transfers.rs`).
  `pace_ssh::files::Files::open` logs in as the terminal does and asks
  for the `sftp` subsystem; requests run as tasks on the background
  runtime, each writing what it learns into the tab's shared state, which
  the interface locks only to read: a listing arrives in pieces and the
  list sorts its order once per change, drawing only the rows in view. A
  tab reconnects as a terminal tab does and lists its folder again.
  Transfers run on a worker per computer with an SFTP connection of its
  own, one at a time, reading and writing 32 requests of 128 KiB ahead,
  through a partial file beside the target that is moved into place when
  whole; after a drop the worker reconnects and carries on from the
  partial file if the source's size and modified time are unchanged.
  Files and the folders a transfer makes keep their original's modified
  time; a folder that was already there and was merged into does not.
  What a host sends is held to what this side asked for, and every name
  it gives is made a plain name inside the folder chosen
  (`pace_ssh::files::local`).
- Settings: theme, text size, the tray, and About with updates (from
  `pace-host update --check --json`).

### Screens and Flows

A **flow** lives in the shared core, and each app only draws it. A **native
screen** is drawn by each app itself, because it is what that platform is for.

| Screen or flow | Where it lives |
|---|---|
| First run: Name This Device, Connect Your Devices, Start or Join a Fleet | Flow |
| The recovery code, shown once | Flow |
| Add: bidirectional QR pairing (Show Join Code / Enter Join Code) | Flow |
| Device Access (its role, Technical Details), Remove, Rename, Approve New Key | Flow |
| Use Recovery Code | Flow |
| Groups: New Group, Rename, Delete, Open All | Flow |
| A computer's Recent Activity, and Wake | Flow |
| Invite a Guest (the link, who is asking, each guest's switches, Remove) and Join as a Guest | Flow |
| This Computer: Share, Keep Sharing at the Sign-In and Lock Screen, System Health (desktop only) | Flow |
| Tailscale in Settings: which one this device uses, and signing in to the one built in | Flow |
| Fleet page notices and each menu's rows | Core, as data |
| Typing that feels local | Core (`pace_client::typing`) |
| The Fleet page's list | Native |
| A session: the picture, Session Bar, monitors, sound, controllers; a guest's, with what a guest has | Native, over `pace-client`; its connecting, reconnecting and ended words and buttons are the core's (`ended.rs`), and what it says while open (`said.rs`) |
| The terminal and a computer's files | Native, over the shared SSH and SFTP |
| Removed From Your Fleet, Leave the Fleet, Settings | Native |

What each has been run on is in the platform guides.

### Host Settings

 What a host serves and how it streams lives in
`host-settings.json` in the host's data directory, not only in flags, so
a host the service starts at sign-in can be changed by the app or a
script. `pace share` prints each setting with its source (flag,
file, default); `pace share set` checks a value against the setting's
kind and writes the file mode 600. A flag to `pace share now` wins for
that run. Each
setting is one entry in a table (`crates/pace-host/src/settings.rs`):
SSH and its port, the stream's and guests' ports, the ways in beside
Tailscale, codec, chroma, encoder and its preset, frame rate,
bitrate and its floor, `adaptive`, FEC, clipboard, file drop and its
limit, sound and its bitrate, game controllers. The running host polls
the file every two seconds: SSH starts or stops at once (stopping ends
open SSH sessions, telling each client why); the rest apply from the
next session. A settings file another user owns or could write is
refused, because it decides who may log in. Hosts report SSH (with its
port) in the `services` field of the fleet welcome.

**The phone and tablet apps** are on `pace-client`: connection, the fleet
exchange, codec negotiation, loss recovery, reconnecting, managing the fleet, and
the terminal and transfer engines shared with the desktop app (`pace-ssh`). The
root key is kept in the Keychain or Android Keystore and read for each change
([security.md](security.md#the-root-key-on-a-phone)). See [apple.md](apple.md) and
[android.md](android.md).

## 6. SSH and SFTP

On by default: a computer that shares itself serves SSH to the fleet's
devices unless its `ssh` setting is off (`pace share`, or
`pace share set ssh off`), host by host, while the host runs. A
setting the owner never changed takes the default; one turned off stays
off.

**Built** (`crates/pace-ssh`):

- The host embeds an SSH server (`russh`, with `russh-sftp` and
  `portable-pty`). It does not use or configure the system's OpenSSH. It
  listens wherever the screen is served (section 3, "Reaching a Computer"),
  on TCP 47601 by default (`--ssh-port`; 22 needs privileges and is
  usually taken). A host told to `--listen` on a loopback address serves
  SSH beside it instead, so several stand-in hosts on one machine each
  serve SSH. A host in no fleet refuses to start SSH.
- **No new secrets.** Device keys are P-256, which SSH calls
  `ecdsa-sha2-nistp256`. The host key is the host's device key, and a
  client is admitted when the key it proves is a viewing device in the
  current roster: the stream's rule, read at every login. A removed
  device is refused at its next login and its open sessions end within
  five seconds of the host taking the new roster. There is no
  `authorized_keys`, no password and no keyboard-interactive login. A
  caller that came over the tailnet is also checked with Tailscale
  (`WhoIs`), as the stream's are.
- Refusals say why, because a failed SSH login carries no message: a
  device key the roster refuses is allowed through the signature check
  and the connection is then ended with the reason (`this device (…) is
  not in desk's fleet`) before anything else is served. OpenSSH shows
  nobody that reason once its connection is shared, so there the reason
  comes as the error output of what was asked for, which is not run; a
  login that ends early says why on each open command the same way. A
  Tailscale refusal is the login banner.
- A session runs as the user `pace-host` runs as, whatever user name the
  client sends: an interactive shell in a pseudo-terminal (window size
  changes, colors, Ctrl+C), `exec` requests with separate stdout and
  stderr and the exit status (so `scp -O`, `rsync` and Git work), and the
  SFTP subsystem (`sftp`, and `scp`, which speaks SFTP by default). No
  port forwarding, agent forwarding or X11.
- **File names that are not UTF-8** (`pace_ssh::names`). On Unix a name
  is any bytes; the SFTP library on both sides holds names as UTF-8
  text. So the host sends each byte that is not part of valid UTF-8 as
  one private-use character (U+EF80 to U+EFFF for the bytes 0x80 to
  0xFF), reads those characters back as the bytes in every path a
  client names, and writes a name that really holds one of those
  characters byte by byte too, so each string names exactly one file,
  and such a file can be listed and opened. An upload keeps such a name
  the same way. A Windows name is UTF-16 and may hold a surrogate with no
  partner, which travels as its three WTF-8 bytes, each as one of the same
  characters, and comes back as that surrogate. Bytes that mean nothing
  where they land (a Latin-1 name uploaded to Windows or a Mac) become the
  Latin-1 characters they spell.
- **Files from another computer carry the system's mark**
  (`pace_ssh::mark`): a download, a file an app uploaded, a file
  dropped on a screen and a file dragged out of one get the Mark of the
  Web on Windows
  (`Zone.Identifier`, Internet zone) and `com.apple.quarantine` on a Mac,
  so the system warns before opening one. A file copied with `scp` or
  `rsync` is not marked, as those tools do not mark what they write.
- **Kept shells** (`pace_ssh::kept`, `kept::host`, `hold`; the request
  is in [protocol.md](protocol.md#16-kept-shells-over-ssh)): the app's
  terminal tabs, and `pace ssh --keep NAME`, ask with the subsystem
  `kept-shell@pace-remote` for a shell that the computer keeps when the
  connection ends, **and when the host itself ends**: an update, its
  service starting again, a crash.
  - *Two processes.* A kept shell is a pseudo-terminal, the processes
    in it and a mirror of its screen (`vt100`, plus the scrollback as
    one line of text per line the program wrote, whole, so a device of
    another width wraps it at its own, and the main screen as it was when a
    program took the alternate one). Those are held by **the holder**,
    `pace-host shells --at PLACE` (`pace_ssh::hold::shells`): a reader
    thread per shell feeds the mirror and passes output to each attached
    connection through a bounded queue, letting one that falls behind
    go rather than blocking the shell; attaching sends the mirror as
    escape sequences, then the live output; the last device to attach,
    resize or type sets the terminal's size. **The host**
    (`kept::host`) keeps every decision: the roster is read at every
    request and every five seconds, the audit entry is written before a
    request is passed on, and it ends the shells whose device or fleet
    went away, including the ones it finds held when it starts.
  - *What they say to each other* (`hold`): one connection per question
    (list, start, end, why a shell is gone, the hours an unattached
    shell may live) and one per attached device, which then carries the
    shell's output one way and keys and sizes the other. Messages are a
    length, a kind and bytes: JSON for words, the terminal's bytes as
    they are. A greeting carries a version; a host that meets a holder
    speaking another has it end its shells and exit, and starts its own.
  - *Where the holder listens,* and who may be at either end, is the
    account's own business and nobody else's: a Unix socket in the
    user's runtime directory on Linux (beside the fleet's folder on a
    Mac), named for the fleet folder so two hosts on one computer never
    share one, or a Windows named pipe with an access list of one
    account; each side checks the other's account before a byte passes
    ([security.md](security.md#ssh-and-sftp)).
  - *How it outlives the host* differs by what would otherwise end it
    (`hold::os::Launch`). On Linux a service manager stops a service by
    ending every process in it, so the holder is a transient unit of
    its own in the user's manager (`systemd-run --user`,
    `pace-remote-shells-….service`), as the updater is; where there is
    no user manager, and on macOS (whose launchd ends a job's process
    group, not its descendants), a process in a session of its own.
    On Windows a process that leaves the job the service runs its
    helpers in; and where leaving is refused, as Task Scheduler refuses
    it to the host started at sign-in (ending that task ends its whole
    job, which is how an update restarts the host), a scheduled task of
    the holder's own with no trigger, `pace-host-shells-…`, which the
    host creates and runs and the holder removes as it exits. The
    command is the host's own
    program as it still works after this run (inside an AppImage, the
    AppImage file, which mounts itself again), and an update that
    renames a new program over the old one leaves the running holder
    its old file.
  - *Wherever SSH is served,* the same code runs: in the host itself,
    in the Windows service's user helper, in the system service's
    owner's helper. Each is the account the shells belong to, so each
    reaches that account's holder. Turning SSH off travels the same
    way: the service tells its helper, and the helper tells the holder.
    Whether SSH is off when a host starts is asked where the answer is
    known: a host that is the owner reads its own settings and ends the
    shells it finds held; under the Linux and macOS system service the
    owner's helper reads the owner's switch itself, since the service
    learns the owner's settings only after it has started (it once took
    SSH for off and ended a shell it should have kept; seen in a
    virtual machine). Taking over from the owner's own service, the
    system service's install leaves the shells running: sharing goes
    on, and the helper finds the same holder.
  - *Without a holder* (it could not be started: a job that lets
    nothing leave it, a program that is gone) the host holds the shells
    itself, with the same code behind a pipe in memory in place of the
    socket, and they end with it as they always did. The list a device
    asks for says which (`outlive_host`), and `pace doctor`
    says why.
  - *What a shell runs,* for the lists: the foreground process group's
    command line, and before that the line entered at the shell's
    prompt, read off the mirror at the moment its echo reaches the end
    of the line, from where the cursor stood when typing began. So a
    loop typed at the prompt is listed as the loop, not as the `sleep`
    it is in, and nothing a program reads without showing is kept.
  Nothing is written to disk. A kept shell ends when its shell exits,
  when a device ends it, after 72 hours with no device attached, when its device or the computer leaves the fleet, when SSH
  is turned off, when sharing is stopped or removed, and when the
  computer restarts or its user signs out (the holder is in the user's
  session). The host keeps at most 10.
- **The client side is the system's own `ssh`**, set up by `pace`. The
  private key never leaves the fleet's files: `pace ssh-agent` is an
  ssh-agent that holds only the device key and answers only the list and
  sign requests, signing only SSH `publickey` login requests for that key
  (the key also signs QUIC handshakes and pairing proofs) (a Unix socket in the user's runtime directory, a named
  pipe on Windows; started on demand, exits after 30 minutes unused). A
  host's key is checked at every connection by `pace ssh-known-hosts`,
  an OpenSSH `KnownHostsCommand` that vouches for the key the roster gives
  that host and nothing else, so there is no trust-on-first-use prompt
  and no known_hosts file to go stale. (The roster holds key fingerprints,
  not keys, so a static known_hosts file could not be written from it
  without contacting every host.) A host installed as a system service
  on Linux or macOS shows a host certificate signed by that key instead
  of the key itself (section 4, "Linux and macOS: the System Service");
  the same command vouches for it as `@cert-authority`, on the same
  rule. `pace ssh-proxy`, the
  `ProxyCommand`, finds the host through Tailscale as `pace-viewer` does
  and turns connection failures into "desk has SSH turned off" or "not
  reachable on your tailnet".
- `pace ssh desk [command]` runs `ssh` with those settings.
- **One connection serves many commands.** On Linux and macOS those
  settings have ssh share its connection (`ControlMaster`) to a computer
  that says it can (`ssh_shared` in its `fleet_welcome`, kept in the
  fleet's folder as `ssh-shared.json`; 0.2.0 and earlier can't): the first
  command opens it, the next ones use it, and it closes after five minutes
  unused. A new command then skips the connection, the key exchange and the
  login, and a script that runs forty at once needs one login, not forty.
  - The socket is beside the key agent's, in a folder only the account can
    open, and is named by the computer's key, so a computer added again
    under an old name is never reached over the old one's connection.
  - On the host each command is a channel, and nothing is counted by the
    connection: the connected sign shows a device while it runs something,
    a command ends when its own channel closes, and one that takes no input
    holds back its own channel and no other (`russh` gives back a channel's
    window only as it is read).
  - `pace ssh-proxy`, which carries the connection, runs in a session of
    its own, so Ctrl+C on the first command leaves the others running.
  - ssh asks the host for a sign of life every 15 seconds and gives up
    after three, so a connection that died with a change of network holds
    up the next command for 45 seconds at most.
  - Killing a command that has left more than about 2 MB of input unread
    does not end it on the host until the connection closes: OpenSSH does
    not pass the closing on while input is waiting.
  - OpenSSH on Windows cannot share a connection, so there each command
    opens its own.
- **Each device's SSH client follows the fleet** (`pace_cli::ssh_setup`).
  A desktop device writes those settings as an ssh_config the fleet owns
  (`ssh/config` in the fleet's folder) and adds one `Include` of it at the
  top of the person's `~/.ssh/config`, so `ssh`, `scp`, `rsync`, Git and
  editor remotes reach every computer by its fleet name. `FleetDir`
  runs a hook each time it takes a roster (`pace_network::fleet::
  on_roster_written`); `pace`, the app and a host running as its person
  set it, so the file is rewritten whenever a computer joins, is renamed
  or leaves, and the app's reading of the fleet catches a roster another
  program took. Leaving the fleet takes the `Include` out. Only for the
  default folders and the user the programs run as: a `--data-dir`
  machine runs `pace ssh --setup` by hand, and a system service never
  touches a person's files. On Windows, a gitconfig of the fleet's,
  included at the end of `~/.gitconfig`, gives remotes on the fleet's
  computers Windows' own ssh, since Git for Windows' own cannot reach the
  ssh-agent's named pipe. With no port in the config, `pace ssh-proxy`
  asks a computer that refuses 47601 which port it serves (its
  `fleet_welcome`'s `services.ssh`).

**Planned:**

- Choosing the OS user at setup instead of the user the host runs as, and
  elevation as a separate per-host switch.
- Optionally configuring an existing OpenSSH server to trust the fleet,
  instead of the embedded server.

The phone app's terminal and files are built, on the desktop app's own
code (`pace_ssh::terminal` and `pace_ssh::transfers`, reached through
`pace-client`): see [apple.md](apple.md#the-terminal).

## 7. AI Agents and the Audit Log

An AI agent is a program on one of your devices, and uses that device's access like
anything else there: SSH for shells and files, and the screens through computer use
([agents.md](agents.md)). It can do what that device's person can do on your computers,
but cannot change the fleet: the root key asks for the person before it signs
([security.md](security.md#the-person-before-the-root-key-signs)). What a computer
does differently for an agent is show it to the person there, with a way to stop it
(the agent's mark, below); what it admits is the same.

**Computer use** (`crates/pace-viewer/src/agent`) is `pace mcp`, an MCP server over
standard input and output, and `pace look`, `click`, `move`, `drag`, `scroll`, `type`
and `key` for scripts, which `pace` hands to `pace-viewer`. It opens a computer as the
viewer does, on `pace-client`, with the device's key: the computer admits it by the
roster, shows the device in its connected sign and records the session.

- **One session per computer,** kept between calls and closed after five idle minutes.
  Its picture is hidden between screenshots (`Session::set_stream_hidden`), so the
  computer encodes and sends nothing for it; a screenshot shows it again, which starts
  with a keyframe.
- **A screenshot waits for the screen to settle:** after input, for the first change
  (or 0.7 s of none), then for 250 ms without a change past a thousandth of the
  picture and 100 ms without a frame, so the frames that sharpen a still picture are
  in; four seconds at most.
- **It is sent at the size the model reads without resizing it** (Claude's limits:
  1568 pixels and 1568 picture tokens, or 2576 and 4784), so the model's coordinates are
  in pixels of the picture it was given. A point maps to the computer's pixel under its
  middle, sent as the wire's pointer fraction (section 6 of the protocol), which every
  host maps back the same way (`pace_protocol::input::wire_to_pixel`), through the
  monitor shown or every monitor as one picture.
- **The MCP server's tools are one table** (`agent/mcp.rs`): each tool's words, its
  schema, and what it does to a computer, from which its MCP annotations follow, so a
  tool marked read-only never sends input. A call's arguments are checked against the
  schema before any computer is opened. A screenshot's answer is a line of text and the
  picture, never `structuredContent`: Claude Code and Codex hand their model only the
  structured part of an answer that has one. `computer_list`, which has no picture, has
  both, with an output schema.
- **The screen it says it has is twice the screenshot's size each way,** so the
  picture it shares with other devices (section 4, "Several Viewers of One Computer")
  is no larger for them than they asked; one that took any size would make the
  computer send its full size to everyone.

**The agent's mark** (`crates/pace-host/src/agents.rs`, `src/overlay/`). An agent's
`Hello` says it is one, with the name its MCP client gives, and each screenshot says
which part of the picture it looks at (`looking`). The host follows those and the
agent's pointer and clicks, as fractions of its monitors, and hands them to the
connected sign's process with the agent's line (`sign::AgentMark`). That process
draws an outline, the agent's pointer and a chip with Stop, in windows of its own
above everything, on a thread of its own (the main thread on a Mac), with the same
pixels on every system (`overlay/art.rs`, CPU-drawn), sized by each monitor's scale.
They must never be in a picture: Windows leaves them out of every capture
(`WDA_EXCLUDEFROMCAPTURE`), KWin through its Exclude From Capture (a KWin script the
sign loads), a Mac's ScreenCaptureKit streams by their window numbers
(`pace_sck_exclude_marks`), and on X11 the sign copies what lies under each piece
into a pixmap first, lists them on the root window, and the host's capture puts
those pixels back over every grab. Other Wayland compositors and the Linux system
service's reads of the graphics card can't leave them out. Stop, from the chip or
the sign's menu, closes the agent's sessions with close code 12 and turns away that
device's agents for two minutes. The sign says back where the chips are
(`Said::Chips`); an agent's click within reach of one waits for it to move, since
the agent can't see it.

**The audit log.** Every host keeps an append-only, hash-chained log (`audit.jsonl`)
of every screen session, take-over, SSH login and kept shell, under the device's
roster name. Each line is signed with the host's device key and handed to the fleet's
other hosts as it is written (`pace_network::witness`). `pace activity --here` prints a
computer's log and checks the chain, and `pace activity` on an admin device reads
every computer's beside the copies and shows where they differ.

## 8. Security and Where Data Lives

[security.md](security.md) is the security model. The design in brief:

| Layer | Rule |
|---|---|
| Network | Hosts listen on tailnet addresses by default, and on the local network or every address only where their owner turned that on. No relay of ours |
| Tailscale identity | The host calls `WhoIs` on every connection that came over the tailnet and requires a node of the same tailnet user |
| Device identity | A P-256 key made on each device and kept in its system's store (`pace_network::keystore`). QUIC uses mutual TLS with both keys pinned |
| Fleet roster | The list of device and host keys, signed by a **root key** that exists only on admin devices. A recovery code kept on no device is the only thing that can replace it |
| Updates | Signed manifests, pinned keys, no downgrades (section 9) |

**The fleet** (`pace_network::fleet`, `pace-cli`):

- `pace create` makes the root key on the first device, sealed in its store and
  asking for its person before it signs. `root.pub` and `roster.json` sit beside it,
  read by the machine's host and viewer (`FleetDir`).
- The **recovery code** (`pace_network::recovery`) is a key of its own, above the root
  key, made from 144 bits the owner keeps off every device. It signs only successions:
  which root key and which next code are the fleet's from now on. The chain rides inside
  the roster and every device pins it.
- The **roster** is JSON, kept exactly as signed: members, removed keys, groups and a
  version that only goes up.
- Every connection opens with the **fleet exchange** on its first bidirectional stream
  (`FleetHello`, `FleetWelcome`, `Roster`, `FleetDone`): each side passes on what the other
  lacks. Two admin devices can sign at the same moment, so a roster says what it was made
  from; a device holds rosters signed apart side by side and acts on what they say together,
  a key either removed staying removed, until an admin device signs one roster from them
  ([protocol](protocol.md#102-the-roster)).
- `pace join` and `pace add` bring in any machine with a **join code** (its address and
  a 23-bit secret) through SPAKE2, bound to the TLS exporter, with three tries per code
  ([security.md](security.md#joining-a-fleet)).

**Where a key is kept.** A key that never moves (a viewing device's) is *held*: made
inside the TPM, Secure Enclave or Windows' key store. A key its holder must read (a
host's, the root key) is *sealed*. Everything that signs goes through one signer
(`Identity`). [security.md](security.md#where-keys-live) has the table of stores.

## 9. Updates and Releases

[updates.md](updates.md) is the guide.

- **Channels:** `nightly` (built from `main`) and `stable` (tagged). A machine follows
  the channel its build came from. The stable key never reaches CI: it
  signs stable manifests on the maintainer's machine.
- **Pipeline:** CI builds every platform, then writes one **manifest** per channel:
  version, commit, and each platform's URL, size and SHA-256, signed with Ed25519. The
  nightly key lives in CI as a repository secret.
- **Trust:** only keys compiled into the running program (`TRUSTED_KEYS`). Downloads use
  `ureq` with rustls. A `test-keys` build says so in its version line, and the release
  workflow refuses to package one.
- **Applying one:** check the archive's size and SHA-256, unpack into
  `.pace-remote-staging`, keep the current files in `.pace-remote-previous`, and swap
  all four programs and `pace-tailnet` where the copy has it (on Unix a rename over the
  old file; on Windows the old `.exe` is renamed aside first). Then restart the service through its supervisor and wait up to a
  minute for the new version to report in with its host up for 10 seconds. If it does
  not, the previous files go back. `--rollback` restores the replaced version once.
- **Each machine updates itself.** Nothing on the wire tells a host to update.
- **Until there is a release,** a protocol change needs every host and viewer updated
  together.

## 10. Permissions and Setup

**Everything is optional:** a permission that is refused turns off one feature, not
the app. **The app shows its own state:** This Computer lists what is not in place,
with its fix, and `pace doctor` prints the same as text or JSON.

| Platform | Needed for | Permission or step |
|---|---|---|
| macOS host | The screen and system audio | Screen Recording |
| macOS host | Mouse, keyboard and focus hints | Accessibility |
| macOS host | Devices reaching it, by any way in | The firewall's prompt, when it is on |
| macOS host | Running at login, and before it | A launch agent; for before login, an administrator's password once |
| Windows host | Sign-in screen and UAC prompts | Service install (one administrator approval) |
| Windows host | Listening | A firewall rule for each way that is on: tailnet addresses, the local subnet, or any address |
| Linux host (X11) | Capture and input | None beyond access to the session |
| Linux host (KDE Plasma, GNOME) | Capture and input | None on their direct route: turning sharing on is the consent. Through the portal, the desktop's prompt, kept with a restore token |
| Linux host (Sway, Hyprland, other wlroots) | Capture and input | None: turning sharing on is the consent |
| Linux host | Game controllers | Access to `/dev/uinput`, and `/dev/uhid` for a DualShock 4 through the kernel's driver |
| Linux host | The sign-in and lock screens | The system service: one administrator's password, from the `.rpm` or `.deb` |
| Any host | Staying reachable | Tailscale key expiry off; Tailscale auto-update on |
| iPhone, iPad, Android | Scanning a join code | Camera, asked when first needed |

### Running Unattended

A host is a machine nobody sits at. `pace share on`, `pace share off` and `pace
share` manage it.

- **Linux:** a systemd user service that restarts on failure. With an administrator's
  password, the system service instead (section 4, "Linux and macOS: the System
  Service").
- **Windows:** from an administrator's prompt, the service `PaceRemoteHost`, which
  reaches the screen through helpers in the console's session (section 4, "Windows: the
  Service and Its Helpers"). Without administrator rights, a scheduled task at sign-in.
- **macOS:** a launch agent, or with an administrator's password the system service
  (section 4).
- Each names the copy of the programs that installed it. When the app starts, and on
  `pace share`, one that names another copy (moved, replaced, or opened from somewhere
  else first) is installed again from this copy with the options it had, unless this
  copy can't stay where it is (a Mac's disk image or translocated copy) or is a build
  from source while the other is still there; `pace doctor` names it then. The system
  services and the Windows service run from a copy in a fixed place.
- All three start `pace-host service run`, a supervisor that restarts `pace-host run`
  when it exits and records what it ran. On Linux, with no `--display`, it reads the
  desktop's display from the service manager and restarts the host when it changes.
- The host survives trouble that passes. A display that goes away ends only the
  session, and the host keeps listening. A host that picked its own address checks
  every five seconds that it still holds, and listens again when Tailscale connects,
  changes address or restarts.
- **Sleep and waking.** Each host signs a **wake card** (its adapters' hardware
  addresses, networks and whether each wakes on a magic packet) and offers it in every
  fleet exchange, outside the roster because these are the host's own facts. To wake one,
  a member asks the hosts awake on its network to send the packet
  ([protocol.md](protocol.md#55-wake-requests),
  [security.md](security.md#waking-a-sleeping-computer)).

## 11. Stack Choices

| Choice | Why | Rejected |
|---|---|---|
| Rust for the core, host, viewer and CLI | Typed, maintained bindings for OS media APIs (`windows-rs`, `objc2`, `x11rb`, `pipewire`), `quinn` with a pluggable congestion controller, `russh`, UniFFI, and no garbage collector in the per-frame path | Go: COM and Objective-C are hand-written glue. C++: no memory safety |
| Go only for the built-in Tailscale node | `tsnet` is the production embeddable Tailscale | Requiring the Tailscale app on every machine |
| Native mobile UI (SwiftUI, Compose) | Posture, keyboard, pointer, biometrics and widgets are platform APIs. The shared Rust core keeps the two UIs thin | React Native, Flutter, Compose Multiplatform |
| egui (`eframe`) for the desktop app | One small native program on three systems, with the Rust core in-process | Tauri: a web view to ship and patch. Electron: a second runtime |
| OpenH264 for software encoding | BSD-licensed, built for real time, and Cisco pays the H.264 royalties for its own binaries | x264: GPL |
| FFmpeg as the desktop decode layer, bundled as an LGPL build | One interface over D3D11VA, VA-API, NVDEC and Vulkan Video, with software fallback | WebCodecs: one to two frames of compositor latency |
| Apache-2.0 | Patent grant, and permissive for anyone who builds on the protocol | GPL and AGPL code (game streamers, remote desktops, x264) is studied, never copied or linked |

## 12. Built and Planned

**Built** means written, and run at least once somewhere. What Works Today in the
[README](../README.md#what-works-today) grades each feature per platform.

**Built:**

- The stream: QUIC, hardware and software encoding, delay-based rate control, parity and
  resends, sound, clipboard, file drop, monitors, game controllers with rumble, 120 fps
  and 4:4:4.
- One join code (typed or scanned), SSH on by default and set up by joining, kept shells,
  the Files tab, an audit log per computer, and recovery as one flow.
- The sign-in and lock screens through system services, wake through another computer,
  and self-update with rollback.
- A screen made at the viewer's size and the privacy screen (section 4, "Scaling and Display
  Density").
- Several of a person's devices on one computer at once: one encode fanned out, input from
  all of them, Here Now and Disconnect Others, and a second, smaller encode for a device
  that cannot keep up (section 4, "Several Viewers of One Computer").
- Guests: one device outside the fleet, let in to one computer by an invite, on the same
  network, through Tailscale sharing, or through a port the router opens for the invite
  (section 4, "Guests").
- The codec chosen per session from both ends' hardware and the link, AV1 included
  (section 4, "Codecs").
- Linux hosts on X11, KDE Plasma, GNOME, and Sway, Hyprland and other wlroots desktops, and a
  desktop for a server with none (`pace share headless`).
- One set of touch gestures on every device, and attached mice and keyboards that act as if
  plugged in. A touch controller, picture presets per computer, every key to a tab with Capture
  Keys, and controllers presented as themselves.
- A viewer's microphone on a Linux or Mac host.
- `pace-conform`, a scripted peer that checks a host or a viewer against the protocol.
- Computer use for AI agents on a device of the fleet: `pace mcp` and `pace look`,
  `click`, `type` and `key`, on the same sessions as a viewer's (section 7).
- The connected sign on the computer being viewed, with Disconnect.
- The desktop app: Home, the Fleet table and the sidebar of computers with their last pictures,
  tabs by computer, Side by Side, Pop Out, its own title bar and a tray. Groups and Open All.
- iPhone, iPad and Android apps on the shared core, with a phone switcher, tablet side
  panel, foldable laptop pose, focus hints, an accessory key row, and quick open.
- Keys in each system's secure store, with the root key behind you.
- Three ways to a computer: Tailscale through its app or through the node built into
  Pace Remote, the local network, and a port opened to the internet behind a warning
  (section 3, "Reaching a Computer"). The built-in node also serves a system service, so a
  computer with no Tailscale app is on the tailnet before anyone signs in.

**Planned, in the product's direction:**

| Feature | Note |
|---|---|
| A signed Windows installer | Needs a Windows code-signing certificate. The Mac app is already signed with a Developer ID and notarized |
| Lossless refinement of still regions | Video for motion, exact pixels for what holds still |

**Not planned for now:** a web viewer for the owner's own devices (a guest has one), a self-hosted account or sync service, HDR, and Android
sharing its own screen.
