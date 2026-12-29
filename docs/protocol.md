# The Pace Remote Protocol

## For Humans

A protocol is the language two devices agree to speak. This one is
everything your phone and your computer say to each other while the phone
uses the computer: the picture, sound, typing and clicks, the clipboard
and files, all on one encrypted connection. This page is its full grammar,
written for engineers.

**Fast.** When the screen changes, the computer compresses the new picture
into a video frame and sends it at once. Frames travel like postcards, not
like a registered parcel: nobody waits long for one that went missing.
Typing, clicks and files must all arrive, so those go in order and are
sent again if lost.

**On a bad connection.** Every frame carries spare pieces, so the phone
rebuilds a lost piece without asking. If a frame is still missing after a
second try, the computer sends one that skips ahead to the present. On a
slow connection the computer sends less: less detail first, then fewer
pictures a second, then a smaller picture.

**Only who you allow.** Each device makes a key that never leaves it. Your
fleet, the devices that are yours, keeps one signed list of those keys,
and a computer checks every caller against it before it shows anything.
The one exception is a guest you invite to one computer, for as long as you let them stay.

---

Protocol version 3 (`pace_protocol::VERSION`), as implemented in this
repository. This document describes what the code does,
for someone who knows QUIC and TLS 1.3 and has never seen the code. Where
this document and the code disagree, the code is right and this document
has a bug.

This document uses the technical words: the **root key** is what the apps
call the fleet key, the **roster** is your fleet's list, a **host** is a
computer being opened, and a **viewer** is the device opening it.

**From 0.1.0 on, a version number is a promise.** Version 3 is the
protocol of 0.1.0, the first release. Within a version a change only adds
what an older peer ignores or never receives, and a stable release that
raises the version still speaks the previous stable release's. Section 13
says what that does and does not protect, and the one place where this
version has broken it.

## 1. Conventions

- **Byte order.** Every binary integer is little-endian. `u8`, `u16`,
  `u32`, `u64` are unsigned; `i16` is two's complement.
- **Hex.** Examples are bytes in hex, grouped by field with spaces. The
  spaces are not part of the bytes.
- **Must and may.** "Must" is a requirement for interoperating with this
  implementation; "may" is allowed. Text marked *non-normative* describes
  what this implementation happens to do where a peer cannot tell, or
  advice; another implementation can do otherwise.
- **Roles.** The *host* shares its screen and listens. The *client*
  connects: a *viewer* (`pace-viewer`, the apps), an admin tool (`pace`),
  or another host. A *device key* is a machine's long-lived key
  pair (section 3).
- **Time.** Every timestamp on the wire is microseconds since the Unix
  epoch, UTC, as a `u64`, on the sender's own clock. The two clocks are
  not assumed to agree (section 7.6). Times inside signed documents are
  seconds since the Unix epoch.
- **JSON** means UTF-8 JSON as `serde_json` writes it. Sections 5.1 and 13
  say what a reader must accept.
- **Base64** is the standard alphabet with padding (RFC 4648 section 4),
  except where *base64url* is named (no padding; section 10.5).
- **Test vectors.** Every byte layout has a worked example. The same
  bytes are checked by tests, both ways: encoding the values gives these
  bytes, and decoding them gives the values. Section 14 lists them.

## 2. Transport

One QUIC version 1 connection (RFC 9000) carries everything between a
client and a host: control, input, video, sound, clipboard, files.

| Item | Value |
|---|---|
| ALPN | `paceremote/0` (12 bytes). It has not changed with the protocol version; section 13 |
| TLS | 1.3 only, mutual authentication (section 3) |
| Server name sent by clients | `paceremote`. The host ignores it |
| Host's stream port | UDP 47600 (`pace_protocol::DEFAULT_PORT`), or the port its owner set. The same on each way a host is reached: its tailnet address, its local network (section 10.9), or every address |
| Host's SSH port | TCP 47601 (`pace_ssh::DEFAULT_PORT`). SSH is a separate protocol, out of scope here except kept shells (section 16); the host announces its port (section 4.2) |
| Joining port | UDP 47602 (`pace_network::join::DEFAULT_PORT`), on a machine waiting to join a fleet (section 10.4) and on an admin device offering the root key (section 10.8), not on a host |
| Guest port | UDP 47603 (`pace_protocol::guest::DEFAULT_PORT`), or the port its owner set, open only while the host holds an invite (section 10.10) |
| Packet size | 1200 bytes, fixed: initial and minimum MTU 1200, path MTU discovery off |
| Idle timeout | 30 seconds (`max_idle_timeout`): long enough to ride out a handover between networks or a tunnel. QUIC takes the lower of the two ends' values |
| Keep-alive | A QUIC PING every second while nothing else is sent |
| Stateless reset | A host makes its reset tokens with a key derived from its device key, and its connection IDs are 8 random bytes, so a host that restarted still resets a connection of its last process (RFC 9000, section 10.3) |
| Datagrams | Required (RFC 9221): video, sound, resend requests and receiver reports are datagrams, and so is input that is only worth having fresh |

**Why the fixed packet size.** The tailnet's MTU is 1280 bytes; after the
IPv6 and UDP headers that leaves 1232 bytes for a QUIC packet, so QUIC's
minimum of 1200 always fits and probing could only win a few bytes, at
the cost of lost probes. A 1200-byte
packet leaves about 1150 bytes for one datagram's payload; a sender must
size its datagrams to what its QUIC stack reports as the largest datagram
that currently fits (`max_datagram_size`), and a receiver must accept any
size up to its own advertised limit.

**Streams and datagrams.** Reliable, ordered things travel on streams:
the fleet exchange, control messages, input, the sharing channel, every
clipboard fetch and file. Things that are useless
when late travel as datagrams: video fragments, resend requests, sound,
receiver reports, and, to a host that takes them, a game controller's
state and relative pointer motion. Datagrams are told apart by their
first byte (section 13).

| First byte | Datagram | Direction | Section |
|---|---|---|---|
| 1 | Video fragment | Host to viewer | 7.1 |
| 2 | Resend request | Viewer to host | 7.4 |
| 3 | Audio frame | Host to viewer; viewer to host for its microphone | 8 |
| 4 | Receiver report | Viewer to host | 7.8 |
| 7 | Pointer motion total | Viewer to host | 6.2 |
| 8 | Controller state with its earlier button changes | Viewer to host | 6.2 |
| 9 | Where the pointer is | Host to viewer | 6.3 |
| 10 | A controller's motion and touch | Viewer to host | 6.4 |
| 11 | Recovery request | Viewer to host | 7.5 |
| 12 | Input-stream tail repeat | Viewer to host | 6.2 |

*Non-normative:* this implementation uses quinn. On a host's viewing
session, QUIC's congestion window follows the host's own delay-based rate
controller (section 7.8): about one and a half round trips at the target
rate plus 70 ms, at least 6 packets, and an outage does not collapse it.
Every other connection, and every client, keeps quinn's Cubic controller
with its default initial window. On every connection, once data has gone
unacknowledged for longer than a round trip and a half plus 75 ms, the
window grows by one packet every 10 ms beyond what is in flight (every
100 ms after 10 s), so a silent link is probed at a steady pace instead
of at QUIC's doubling probe timeout, and when the peer is heard again
the window has room for as much as it normally holds on top of what was
sent into the silence. This changes nothing on the wire but timing; a
peer needs nothing to take part.

## 3. Identity and Trust

### 3.1 Device Keys and Fingerprints

Every device has a key pair made on the device: ECDSA over P-256
(secp256r1). It travels in TLS inside a self-signed X.509 certificate.
The certificate is only a container: its subject, serial number, validity
dates and names carry no meaning, and no peer checks them or any chain.
(This implementation's certificates name `rcgen self signed cert`, the
subject alternative name `paceremote`, and are valid from 1975 to 4096.)

A device is known by its **fingerprint**: the SHA-256 of the DER encoding
of the certificate's SubjectPublicKeyInfo, the whole structure (algorithm
identifier and key), not only the key's bit string. As text it is
`sha256:` followed by 64 lowercase hex digits. Fingerprints are what a
roster lists, what a host authorizes, what is pinned and what is logged.
A certificate whose SubjectPublicKeyInfo is not one whole DER structure
(the length it declares, written the shortest way, is exactly what its
algorithm identifier and key take up) has no fingerprint and fails the handshake: a parser that read the
key from the front and passed over the rest would pin other bytes than
the handshake signature is checked against.

Example (`device_fingerprint`): a P-256 SubjectPublicKeyInfo of 91 bytes

```text
3059301306072a8648ce3d020106082a8648ce3d03010703420004
5d0dbab837fce0b1908391e58129a7517423f2ac3f8e360abee81a100eed0e9d
223ff6aa805f5a7c4bbd9b27c3a2f40a85d06ebc2384fb1195049a9273efe317
```

has the fingerprint

```text
sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5
```

The whole certificate it came from is in `crates/pace-network/tests/vectors.rs`
(`CERT`; the SubjectPublicKeyInfo starts at byte 0x97).

The same key also signs for this device in SSH (its host key, and the
client's key through the fleet's ssh-agent); that is outside this
document.

### 3.2 Mutual TLS With Pinned Keys

Both sides present a certificate. Neither walks a chain; each computes
the peer's fingerprint and decides from that alone. The TLS handshake
signature (CertificateVerify) is still checked, so a peer proves it holds
the private key of the certificate it shows. Only TLS 1.3 is offered.
This implementation verifies handshake signatures with any TLS 1.3 scheme
`ring` supports, but only ever makes P-256 keys; another implementation
must use ECDSA P-256 with SHA-256 (`ecdsa_secp256r1_sha256`) for its own
device key.

**The host** decides during the handshake whether the client's key may
connect at all:

| Host state | Keys admitted |
|---|---|
| In a fleet | Keys the roster admits as viewers (section 10.2); keys on its `removed` list, which get through only to be told so (section 10.3); the keys of the roster's other hosts, which compare rosters and hand over audit entries and nothing else (section 11.3) |
| In a fleet with a recovery code | Additionally any key: it is told nothing unless it proves the code (section 10.7) |
| Not in a fleet | None |
| A machine waiting to join a fleet (`pace join`) | Any key: the join code decides (section 10.4) |
| At its guest port, open only while it holds an invite | Any key: the invite decides, and nothing but purpose `guest` is heard there (section 10.10). A browser's HTTP/3 is answered there too, and nowhere else ("A Guest in a Browser") |

A refused key fails the handshake with a TLS alert, which QUIC carries as
a transport error code from 0x100 to 0x1ff. In TLS 1.3 the client
finishes its side of the handshake before the server has judged the
client's certificate, so a client learns of the refusal as a connection
close just after the handshake. A client must report that as "this
device's key was refused", not as a lost connection.

**Handshakes are bounded.** A handshake is work a host does for a caller
that has shown no key, so an implementation must not let one caller's
handshake delay another's, or the host's own work. *Non-normative:* this
host reads each handshake on its own, gives it five seconds to finish and
drops it after that, and reads at most four at once from one address (an
IPv4 address, or an IPv6 address's /64) and 64 in all; past those it
answers one packet (QUIC's own refusal, which costs the caller a round
trip and the host nothing) and parses nothing. Once 16 are in flight, a
new caller first answers QUIC's Retry, proving it receives packets at
its address, before it takes a place.
Before this, one Initial from a caller that then went quiet held a host's
whole listener until QUIC gave up, about three quarters of a minute.

**The client** decides which host keys to accept:

| Client state | Host keys accepted in the handshake | Decided |
|---|---|---|
| Pinned (opening a computer the roster lists, or a reconnect) | Exactly that fingerprint | In the handshake: anything else fails it. A client whose pin came from the roster may ask for a newer signed roster once, and pins what that lists |
| In a fleet, at an address the roster does not list, or only comparing rosters | Any key | After the fleet exchange's welcome: the roster must list the key as a host (section 4.2) |
| Adding a machine by its join code | Any key | By the code's secret (section 10.4) |

A client in a fleet sends its `FleetHello` (its fleet ID and roster
version, nothing secret) before it has checked the host's key, and checks
it on the host's answer. A viewer that reconnects pins the key of the
host it was just connected to, whatever admitted it the first time.

### 3.3 The Tailnet, Outside the Protocol

The protocol runs on any UDP path and does not depend on Tailscale.
This implementation adds a check that is not part of the protocol: on a
connection that came over the tailnet, the host asks its Tailscale (the
app's daemon, or the node built into Pace Remote) who it comes from
(`WhoIs`). A caller that is not a device of the host's own Tailscale user
(or a tagged device the tailnet's rules let through) is closed with code 3
and the reason (section 4.5). A host also listens on its local network or
on every address where its owner turned that on, and no such check applies
there. The device key is checked on every way in. A viewer resolves host
names through Tailscale's device list first.

## 4. A Connection's Life

### 4.1 Streams in Order

All streams below are opened by the client unless noted. QUIC delivers
new streams to the peer in the order of their IDs, and the roles here
follow from that order.

| Order | Stream | Opened by | Carries |
|---|---|---|---|
| 1 | First bidirectional stream (ID 0) | Client | The fleet exchange (section 4.2) |
| 2 | Second bidirectional stream (ID 4) | Client | Control, for a viewing session (section 5) |
| 3 | First unidirectional stream (ID 2) | Viewer, after `Welcome` | Input events (section 6) |
| 4 | Next bidirectional stream | Viewer, after `Welcome` | The sharing channel (section 9.1) |
| later | Further bidirectional streams | Either side | One per clipboard fetch (either side) or file (viewer) |

Other purposes use the streams after the exchange differently: a wake
request (section 5.5) takes the second
bidirectional stream, and so does looking after a computer's guests
(section 5.7). A guest's connection (section 10.10) has the same streams
as any viewer's, less the sharing channel, which the host refuses. The host opens only
bidirectional streams, and only for clipboard fetches.

### 4.2 The Fleet Exchange

Every connection opens with the fleet exchange on the first
bidirectional stream: it says what the connection is for and brings the
older side's roster up to date, either way. The messages are control
messages (framing in section 5.1, fields in section 5.3).

The client starts with `FleetHello`:

| Field | Type | Meaning |
|---|---|---|
| `version` | u16 | The protocol version, 3. A host refuses any other: `Bye`, then a close with code 11 (section 4.5) |
| `purpose` | string | What the connection is for, below |
| `fleet` | object, optional | `{"id", "roster_version", "digest"}`: the fleet the client is in, the highest roster version it holds, and `digest`, 32 hex characters naming every roster it holds (section 10.2). Absent outside a fleet |
| `invite` | u32, optional | With purpose `guest` only: the number of the invite the caller holds (section 10.10) |

| Purpose | What follows the exchange |
|---|---|
| `view` | A viewing session on the next stream. A computer other devices have open is joined: they stay (section 4.4) |
| `take_over` | A viewing session on the next stream, as with `view`, and the host first ends every other device's session with code 8 (section 4.5): Disconnect Others, for a session left open in another room. A client sends it only after its person chose that, on the first connection of a session, never on a reconnect. Only a key the host admits as a viewer may: another host's key is refused, as for `view` |
| `sync` | Nothing: compare rosters, pass the newer on, close |
| `promote` | Nothing: a host answers `Bye`. An earlier release's admin device handed a host the root key with it; a device is offered the key now (section 10.8) |
| `wake` | A wake request on the next stream (section 5.5). Every host takes one |
| `audit` | Audit reads on the streams after it, one each (section 11.2) |
| `recover` | From any key, listed or not: proof of the fleet's recovery code on this stream, then the roster (section 10.7) |
| `witness` | From another host of the fleet: lines of its audit log, for this host to keep (section 11.3) |
| `join` | Adding a machine that is waiting to join a fleet with its join code (section 10.4) |
| `pair_invite` | A joining device dialing a manager that is showing a single-use pairing QR/code (`paceremote://pair/...`): SPAKE2 proves the secret, the manager approves explicitly, and the signed roster follows |
| `hand_over` | A viewing device taking the root key from an admin device that offers it (section 10.8) |
| `guest` | From any key, at the host's guest port and only while an invite lives: proof of an invite's secret on this stream, then, once the device is let in, a viewing session on the next (section 10.10) |
| `invite` | From a device the roster admits as a viewer: looking after this computer's guests on the next stream (section 5.7) |

**At a host in normal operation** (`view`, `take_over`, `sync`,
`wake`),
with a client key the roster admits as a viewer:

1. Client to host: `FleetHello`.
2. Host to client: `FleetWelcome`, or `Bye` with a reason when it
   refuses: another protocol version, purpose `join` or `pair_invite` (not waiting to join), a
   roster it cannot read. A
   client whose key is on the roster's `removed` list gets `Removed`
   instead, or `Bye` when its hello names no fleet or another one (section
   10.3).

   | Field | Type | Meaning |
   |---|---|---|
   | `fleet` | object, optional | The host's fleet and roster version. Absent when the host is in no fleet |
   | `roster` | string, optional | The host's newest signed roster (section 10.2), exactly as signed. Sent when the client holds no roster, holds the same fleet's roster at a lower version or with another `digest`, or names a fleet ID this fleet had under a root key since replaced (section 10.7) |
   | `rivals` | array of strings, optional | Sent with `roster`: the other rosters the host holds, each signed apart from it by another admin device (section 10.2). Absent means none |
   | `services` | object, optional | What the host serves besides its screen: `ssh` (u16, its SSH port; absent when SSH is off), `version` (string, required: the host's software version such as `0.1.0` or `0.1.0-nightly.20261124.1`), `viewers` (array of strings, the roster's names for the devices that have the host's screen open as it answers, in the order they joined; a device the roster does not list is left out, and the key is absent while nobody has it open), `guests` (array of strings, the names the guests that have the screen open gave themselves, in the order their invites were made, so every device of the fleet that checks on the computer can say a stranger is watching; absent while no guest has it open), `asking` (array, the devices asking now to be let in as guests with any invite, each `{id, name, from}` as in section 5.7's `asking`, so every device of the fleet that checks on the computer hears a knock; absent while nobody asks), `ssh_shared` (bool, true when its SSH carries many commands on one connection with none holding up another; absent, as from a host before 0.2.1, a device opens a connection for each command). Sent to a viewing device; absent for another host of the fleet (section 11.3) and for a device that proved the recovery code (section 10.7) |
   | `wake` | array of wake cards, optional | The host's own wake card first, then the newest it holds of its fleet's other hosts (section 5.5). Sent only to a viewing member; absent means none |
   | `key_change` | object, optional | A new key this host made and no roster names yet, and that key's proof (section 10.11). Sent only to a viewing member |

3. The client takes each offered roster under the rule of section 10.2:
   its own root key signed it and nothing it holds was made from it, or
   it carries successions that name a new root key, which signed it
   (section 10.7). A client in no
   fleet takes none here: it joins with a code (section 10.4). After step 4, a client in a
   fleet keeps each offered wake card that its roster's hosts signed and
   that is newer than the one it holds (section 5.5).
4. The client checks the host's key against its roster, the new one if it
   just took one. A key the roster does not list as a host ends the
   connection: the client closes it with code 4, `not a member of this
   device's fleet`. Before that, if the key is on the client's `removed`
   list, the host's welcome named the same fleet, and the client's roster
   holds a removal statement for that key, the client sends `Removed`
   with the statement (never its roster) and finishes its side, so the
   removed host learns it (section 10.3). A client in no fleet skips
   this; its own pinning (section 3.2) applies.
5. If both are in the same fleet and the host's roster version is lower
   or its `digest` differs from the client's as it stands after step 3, or
   the host's welcome named a fleet ID this fleet had under a root key
   since replaced, the client sends one `Roster` for each roster it holds. Then it finishes its
   sending side of the stream.
6. The host takes a `Roster` under the same rule as step 3 (a roster it
   refuses is logged and ignored), and a `Removed` only if it is a
   removal statement for its own key that it can check (section 10.3). Any
   other message gets `Bye` (`unexpected message in the fleet exchange`).
7. Once the client has finished its side, the host checks that the
   roster it now holds still admits the client (a roster the client
   brought can remove the client itself) and answers `Bye` (`this device
   was removed from the fleet`) if not. Otherwise it sends `FleetDone`
   with the roster version it now holds (0 outside a fleet) and the ID of
   the fleet it is of (`fleet`, absent outside one), and finishes its
   side. A client that passed on a roster with a new root key reads there
   whether the host followed: a host that did not still names the old ID.

A viewing client (`view`) does not wait for `FleetDone`: it opens the
control stream right after finishing its side of the exchange, and the
host reads that stream after the exchange is over.

**A viewing client that has nothing to pass on** may finish its side at
once, right after its `FleetHello`, and send its `Hello` (section 4.3)
on the control stream beside it, without waiting for `FleetWelcome`: the
host's answer to the exchange and its `Welcome` then come together, a
round trip sooner. *Non-normative:* this implementation does so only on
a reconnect whose handshake pinned the key of the host it last compared
rosters with in this session, while it holds what both held then. Its
steps 3 and 4 run as above on the `FleetWelcome`, before it reads the
`Welcome`: a host key the roster no longer lists still ends the
connection, though without the `Removed` of step 4, since its side is
finished. A host that turns out to hold an older roster after all is
passed this device's rosters by a `sync` connection right after. `sync` and
`wake` clients wait for `FleetDone`; `sync` then closes the
connection (code 0, `done`). A host closes a connection whose exchange
fails, or takes longer than 5 seconds, with code 5 and the reason.

**Another host's exchange.** A key a member lists as `host` (not this
host's own) gets through the handshake too, and the host runs the
exchange above with these differences: any purpose but `sync` and
`witness` gets `Bye` with "this is a host's key: a host compares rosters
with another and hands it its audit entries to keep, and nothing
else…"; the welcome carries no `services` and no wake cards; and step 7 checks that the roster still lists the key as a
host. Rosters are compared and passed on as for any member, which is how a host that was off while the fleet changed
learns of it with no device visiting: *non-normative:* this host
connects to each other host of its roster when it starts and keeps the
connection (section 11.3). After a `witness` exchange the caller's audit
entries follow.

**A host-only computer's key.** A key a member has as `host_only` gets
through the handshake, and `sync` is served as for a viewing device. At that member's own host `invite` is served
too: a host-only computer looks after its own guests. Any other purpose
gets `Bye` with "this computer is host only…".

**A key the roster does not list.** It reaches the host only when the
fleet has a recovery code (section 3.2). A `FleetHello` with purpose
`recover` is answered as section 10.7 says; anything else gets `Bye`.
A hello with purpose `guest` gets `Bye` there too, from every host and
whatever key sent it: guests are heard at a port of their own, which is
closed unless that computer has an invite (section 10.10).

Example (`control_messages`), a viewer's `FleetHello` and a host's
`FleetWelcome` that offers no roster; then a viewer that asks to take a
session over, a welcome saying `laptop` and `tablet` have the screen
open, and one saying `laptop` and a guest, Sam, have it open:

```text
68000000 {"type":"fleet_hello","version":3,"purpose":"view","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}
8b000000 {"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"ssh":47601,"version":"0.0.2-nightly.20261118.1"}}
6d000000 {"type":"fleet_hello","version":3,"purpose":"take_over","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}
a9000000 {"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"ssh":47601,"version":"0.0.2-nightly.20261118.1","viewers":["laptop","tablet"]}}
ae000000 {"type":"fleet_welcome","fleet":{"id":"f5800109e1a21ae5","roster_version":3},"services":{"version":"0.0.2-nightly.20261118.1","viewers":["laptop"],"guests":["Sam (iPhone)"]}}
```

### 4.3 Hello and Welcome

A viewing session opens on the second bidirectional stream, the control
stream. The viewer sends `Hello`; the host answers `Welcome` or `Bye`.
A host that cannot answer yet because its owner is being asked to allow
screen sharing, in a dialog on its screen, first sends `asking_owner`
(section 5.2), and the viewer waits for up to two minutes more.

**Hello**, viewer to host:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `version` | u16 | yes | 3. A host answers `Bye` to any other |
| `name` | string | yes | The viewer's name, for the host's log |
| `codecs` | array of codec | yes | Codecs the viewer decodes in 4:2:0, in its order of preference: `h264`, `hevc`, `av1` |
| `codecs_444` | array of codec | no | The subset it also decodes in 4:4:4. Absent means none |
| `codecs_hw` | array of codec | no | The subset it decodes on its GPU or media engine rather than its CPU. Absent means none |
| `codec_asked` | codec | no | The one codec the person set this device to (a Video Codec setting), one of `codecs`. `codecs` still lists every codec the device decodes, so that the host can fall back to another where it cannot send this one. Absent means the host chooses |
| `max_fps` | u32 | yes | The most frames per second the viewer wants. The host may send fewer |
| `bitrate_kbps` | u32 | yes | Requested video bitrate in kilobits per second; 0 lets the host choose. A viewer of 0.1.6 or 0.1.7 set to Games says `80000` with `gives_up` `"size"`, and a host reads those two together as `0` with `delay_first`: Games is sent what its picture needs. A viewer whose person named that very bitrate says `79999` |
| `display` | `[u32, u32]` | no | `[width, height]` in physical pixels: the largest picture the viewer shows at one stream pixel per screen pixel. Absent means no limit: the host sends its own size. A viewer whose screen changes size later sends `display` (section 5.2) |
| `scale` | u32 | no | The viewer's display scale in percent: how many of its physical pixels make one of the points its system lays text out in, times 100 (`200` on a display that doubles everything). A host that makes a screen for this viewer (section 5.6, `"fitted"`) gives it this scale where its system can. Absent means 100 |
| `view` | `[u32, u32]` | no | `[width, height]` in physical pixels: the largest the viewer draws the picture now, the window or tab it is shown in, where that is smaller than `display`. A host that scales sends no more than fits in it either, so a picture is not made large only to be drawn smaller; a screen it makes for this viewer (`"fitted"`) is still `display`'s size. Absent means all of `display`. A viewer whose window or tab changes size later sends `view` (section 5.2) to a host whose `welcome` lists it in `takes`. A host of 0.1.0 ignores this field, as it does any field it does not know |
| `audio` | bool | no | Whether the viewer wants the host's sound. Absent means false |
| `gamepads` | object | no | `{"rumble": bool}`: the viewer can send game controller events (section 6.1), and plays rumble if `rumble`. Absent means it sends none |
| `scaled_hevc` | bool | no | Whether HEVC from a host that scales its picture shows on the viewer's decoder. Absent means false. A host that scales may put H.264 first for a viewer that leaves it false (below) |
| `h264_recovery` | bool | no | Whether the viewer's decoder takes an H.264 recovery frame: one that refers back past frames the viewer never had, so that the stream's `frame_num` skips them (section 7.5). Absent means false: the host answers this viewer's lost H.264 frames with a keyframe. This viewer learns it by decoding a probe stream as a device that lost 14 frames gets it (`pace_client::recovery_probes`) and comparing its last pictures with those the stream that lost nothing decodes to |
| `h264_baseline` | bool | no | Whether the viewer's H.264 decoder shows only a Constrained Baseline picture at once: OpenH264's, which holds a picture of any other profile until the next one arrives. Absent means false. A host sends H.264 to a picture such a viewer is on in Constrained Baseline (`profile_idc` 66), for every device on that picture, while the viewer is there. This viewer learns it by decoding one High and one Constrained Baseline picture before it connects, and sets it whenever its H.264 decoder is OpenH264's, which also decodes another encoder's High profile stream inexactly (VideoToolbox's drifts until the next keyframe) |
| `show` | shown | no | What the viewer would like the picture to show from the start, usually the choice it remembers for this host: `"all"`, `{"monitor": "<id>"}`, or `"fitted"` for a screen the host makes at the viewer's size (section 5.6). Absent means the host's choice |
| `privacy` | bool | no | Whether the viewer wants the host's own monitors blanked while the session lasts (section 5.6, "The privacy screen"), as it remembers for this host. Absent means false |
| `join` | string | no | How a screen made for this viewer should join the host's desktop, as it remembers for this host: `"main"` or `"beside"` (section 5.6, "How a made screen joins the desktop"). Absent means the host decides when it makes one |
| `upright` | bool | no | The device is held upright now: `display` is its long side across, and a screen made for it (`"fitted"`) is made the other way round. Absent means false |
| `opens` | string | no | What `show`, `join` and `privacy` are: `"remembered"` (what this device last used here, which the host's own memory comes before), `"chosen"` (what the person asked for just now) or `"second_screen"` (a made screen beside the monitors for someone sitting at the computer, or the main one when `join` says `"main"`; nothing is blanked or remembered). Absent means `"remembered"` (section 5.6, "The last choice") |
| `metered` | bool | no | Whether the viewer's link costs money by the byte: a phone on cellular or a personal hotspot, iOS's Low Data Mode, a connection the system marks as metered. Absent means false. A host that hears it should send nothing only to learn the network (no probes) and start lower (below). A viewer whose link changes later sends `metered` (section 5.2) |
| `draw_pointer` | bool | no | Whether the viewer wants the host's pointer drawn into the picture (`draw_pointer`, section 5.2): the pointer seen is then the computer's own, a round trip behind. The host answers with `pointer_drawn`. Absent means false: the viewer draws the pointer itself from `cursor` |
| `focus_hints` | bool | no | Whether the viewer wants `focus_hint` messages: a phone or tablet, whose keyboard follows the computer's text fields. A host watches the focus only for a viewer that asked. Absent means false |
| `gives_up` | string | no | What the viewer would have the host give up first when the link cannot carry the picture: `"frame_rate"`, which keeps text sharp, or `"size"`, which scales the picture down before lowering the frame rate. Absent means `"frame_rate"` |
| `delay_first` | bool | no | Whether the viewer would rather have each frame sooner than all of its detail (the Games preset): where the path loses what it is sent and loses less of a smaller stream, the host sends it less. Absent means false. A host of 0.1.7 or before ignores it |
| `agent` | string | no | The session is an AI agent's, using the computer through this device (`pace mcp`, `pace look`): its name as its MCP client gives it (`"Claude Code"`), or empty when it gives none. The host marks what the agent looks at and where it points on its own screen while it is connected, with a Stop for the person there (`looking`, close code 12), and never in any picture. A peer's word, shown as plain text. Absent means a person's viewer |

**Welcome**, host to viewer:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `version` | u16 | yes | 3. Viewers do not check it |
| `name` | string | yes | The host's own name for itself. A viewer in a fleet shows the roster's name instead |
| `codec` | codec | yes | The codec of the video that follows. Must be one the viewer listed in `codecs` |
| `chroma` | `"420"` or `"444"` | yes | Its chroma sampling. `"444"` only for a codec the viewer listed in `codecs_444` |
| `width`, `height` | u32 | yes | The stream's size in pixels when the session starts |
| `fps` | u32 | yes | The frame rate the host aims at |
| `bitrate_kbps` | u32 | yes | The bitrate the host aims at |
| `encoder` | string | yes | The encoder, in words for a person (`NVIDIA NVENC`, `Intel Quick Sync on UHD Graphics 770`, `software, OpenH264 2.6.0, 4 threads`). A viewer shows it in its statistics |
| `audio` | sound state | no | The answer to `Hello.audio`: `"on"`, sound datagrams follow; or `{"off": "<why, for the user>"}`. Absent when the viewer did not ask |
| `os` | string | yes | The host's operating system as Rust names it: `linux`, `windows`, `macos` |
| `gamepads` | controller answer | no | The answer to `Hello.gamepads`: `{"on": {"slots": u8, "rumble": bool}}`, controller events are welcome in slots below `slots` (4 from this host) and `rumble` messages follow if `rumble`; or `{"off": "<why, for the user>"}`. Absent when the viewer did not offer. A viewer must send no controller event unless it is `on` (section 6.1) |
| `monitors` | monitor list | yes | The host's monitors and what the picture shows (section 5.6). The host takes `choose_monitor` |
| `takes` | array of string | no | The viewer-to-host messages this host takes that came after version 3's first release (0.1.0): `"preset"` and `"view"` (section 5.2). A viewer sends either only to a host that lists it; absent means none, as from a host of 0.1.0, which would end the session on a message it does not know (section 13). A viewer skips names it does not know |

A viewer must end the session if `Welcome` names a codec and chroma it
did not offer. Video datagrams may start as soon as `Welcome` is sent;
before it, a host may send the start probe (section 7.8, "Probes"), which
a viewer reads and reports from the moment it has sent `Hello`.

**What this host decides** (*non-normative* policy, but visible to a
viewer):

- **Codec.** It keeps each format the viewer offered and its encoder
  makes. A format that is hardware at both ends (`codecs_hw`, and a GPU
  encoder here) goes ahead of any that is not. Among those, a link with
  bits to spare gets 4:4:4, and any other link the codec that saves the
  most bits: AV1, then HEVC, then H.264. With software at one end the
  viewer's own order stands. Its owner's `codec` and `chroma` settings
  narrow the list. It opens the first that starts. A viewer's
  `codec_asked` narrows it too, while the host makes that codec; where it
  does not, the viewer gets another of its `codecs` and `host_stats.codec_note`
  says why.
  A Mac host that scales its picture to fit the viewer, or whose picture
  has no more than 2,228,224 pixels, puts H.264 first for a viewer whose
  `scaled_hevc` is not true: its HEVC at those sizes has 16 reference
  pictures, which NVIDIA's Vulkan decoder on the Linux viewer shows in
  pieces or as a blank green picture.
  Every other viewer keeps its own order.
  With nothing in common it answers `Bye`, naming what each side has.
- **A metered link.** For a viewer whose `metered` is true the session
  starts at 2 Mb/s at most (4 Mb/s otherwise) and the host sends no
  probes, the short bursts that otherwise prove a fast path while the
  screen is idle (`docs/architecture.md`, "Probes"). A busy screen still
  raises the rate as it proves the path; an idle one costs only what it
  sends.
- **Frame rate** is `max_fps` limited to between 1 and the host's own
  limit. **Bitrate** is the host's setting when `bitrate_kbps` is 0, and
  otherwise the smaller of the two. A host whose owner set none works it
  out from the picture's size and frame rate, and may raise or lower it when
  they change.
- **Size.** A host sends no more pixels than fit in `display`: it
  scales its screen down to the widest width, in steps of 16, whose
  height at the same shape (to the nearest 8) fits. Sizes are even.
  Without `display` it sends its screen's own size. Every host scales (a
  Mac in its capture, Linux and Windows in the encoder); every monitor as
  one picture is also fitted (section 5.6, `all_size`). This fitted size
  is the picture's *full size*.
- **The format can change.** When the network changes a lot and for
  long enough, the host opens an encoder for another format the viewer
  offered and starts it with a keyframe. Each frame's `flags` say its
  format (section 7.1). A viewer takes a new format only from a keyframe,
  and only one it offered; until then it asks for a keyframe.
- **The size can change.** When the host's screen changes size during a
  session, the host restarts its encoder at the new size and sends a
  keyframe; there is no control message for it. So does a host when a
  `display` message (section 5.2) gives the viewer's new screen size and
  the fit comes out different, and when its rate control takes the
  picture to 75% or 50% of the full size for a slow network and back
  (`HostStats.rate.scale_percent`). A picture made smaller for the
  network carries the `reduced` flag in every video datagram (section
  7.1), so a viewer can keep its window as it was rather than shrink it
  under the person. A viewer must take the picture's size from the
  decoded video, not from `Welcome`.

Example (`control_messages`):

```text
b8000000 {"type":"hello","version":3,"name":"laptop","codecs":["hevc","h264"],"codecs_444":["hevc"],"codecs_hw":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"display":[2560,1440],"audio":true}
3d010000 {"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"444","width":2560,"height":1440,"fps":60,"bitrate_kbps":20000,"encoder":"NVIDIA NVENC","audio":"on","os":"linux","monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":{"monitor":"DP-1"}}}
```

### 4.4 The Steady State

After `Welcome`:

- **Video** datagrams flow host to viewer (section 7); the viewer sends
  resend-request datagrams back, and a receiver report about every
  100 ms (section 7.8).
- **Sound** datagrams flow host to viewer if `Welcome.audio` was `"on"`
  (section 8).
- **Input.** The viewer opens one unidirectional stream and writes input
  events on it for the rest of the session (section 6). Controller
  states and relative pointer motion go as datagrams instead (section
  6.2).
- **Game controllers**, when `Welcome.gamepads` was on, arrive and leave
  as input events on that stream, their states go on it or as datagrams,
  and `rumble` comes back on control (section 6.1).
- **Control**, both ways on the control stream (section 5.2): the viewer
  sends `Ping` every 500 ms and `RequestKeyframe` when it needs one; the
  host answers each `Ping` with `Pong`, sends `HostStats` about once a
  second while frames flow, and `Cursor` whenever the pointer's shape
  changes.
- **Sharing.** The viewer opens the sharing channel (section 9).

**Several devices at once.** Every device the roster admits may have
the host's screen open at the same time, up to eight. A device that
completes the exchange with purpose `view` while others are viewing joins
them: it gets its own `Welcome`, the same picture, and its input reaches
the host beside theirs (section 6). With purpose `take_over` the host
first closes every other session with code 8, its reason the roster's
name for the device that asked. The same device connecting again, with
either purpose, is a reconnect: its old connection is closed with code 2
and the new one takes its place, and it does not count as one more. A
ninth device is closed with code 1, its reason naming who has the screen.

The picture is the host's, not a session's: one capture serves every
viewer, and one encoder while the viewers are alike. When they are not, a
host may encode the picture a second time, smaller, for the devices that
cannot keep up with the first, as a second **stream** (section 7.1).

| Each viewer's own | Shared by every viewer of a stream |
|---|---|
| Pacing, QUIC's congestion window, probes, receiver reports (section 7.8) | The codec and chroma: the best its viewers decode |
| How much of each frame's parity it is sent (section 7.3) | The picture's size: fitted to the largest `display` any viewer said, or the host's own when one said none; less on the second stream when its links call for it |
| Resends (section 7.4), keyframe requests | The frame rate and the bitrate: the lowest any of its viewers' links calls for |
| Sound, controllers, the clipboard, files | What the picture shows and the privacy screen, which are every viewer's: any viewer changes them, and the last word wins |

A session opened as `"second_screen"` (`hello.opens`) is the exception: it
joins no picture and no other session joins its own. Its screen is made
beside the host's monitors for it alone, with its own capture, encoder
and input, whoever else is viewing; the other viewers see that screen as
one more monitor of the host's (a host names it for the device it was made
for), which their One Screen and privacy screen leave as it is. A host
that cannot add a screen beside its monitors says why in `withheld`
rather than making one in their place.

A viewer that joins takes the picture as it is: its `Hello`'s `show` and
`privacy` are taken only from the device that opens the screen. The
format may change at the keyframe that follows a join (a device that
does not decode the format in use, where the host has no second stream to
give it) and the size may grow (a larger screen); both shrink back a few
seconds after the device that needed them leaves. Frame numbers are the
host's, the same for every viewer of a stream: a viewer that joins sees
them start wherever the stream is.

*Non-normative:* this host makes the second stream only while a device
needs it, and never a third. The main stream is made for the owner's
devices whose links hold at least half the best one's rate; a device
whose link has shown a limit under that, a device that does not decode
the main stream's format, and a guest that does not keep up with what the
owner's devices are sent get the second, at the rate, frame rate and size
their own links call for. A guest never changes what the owner's devices
are sent: it has no say in a stream one of them is on, and a keyframe it
asks for is made on the second stream, where it is then moved. Where a
second encoder will not start, every viewer shares one stream, the
slowest link sets it, and `host_stats.held_by` says whose that is.
A viewer whose `codec_asked` the main stream is not in gets the second
stream in that codec when this host makes it; where it cannot (no second
encoder, or one that does not make that codec), it shares a stream in a
codec every viewer on it decodes, and `host_stats.codec_note` says why.
A viewer is never sent a stream in a codec it did not list in `codecs`.

**Guests** (section 10.10) view beside the owner's devices and count
among the eight; at most three are let in. A guest's `Hello` chooses
nothing: its `show` and `privacy` are ignored, as are `display`,
`privacy`, `one_screen`, `choose_monitor` and `remove_viewer` from it, and it
gets no `focus_hint`. What it may send as input is its **seat**, which
the host enforces where input is injected (section 6).

Each viewer is told who else is there in `Viewers`, sent after `Welcome`
and whenever a device joins or leaves, and where the host's pointer is
while another device moves it (section 6.3). A viewer ends another's
session with `RemoveViewer`. Who has the screen open is also in every
`FleetWelcome`'s `services.viewers`, and its guests in
`services.guests`, so a device's list can say a computer is open
elsewhere, or that a guest is watching it, without opening it.

### 4.5 Ending a Session

Either side may send `Bye` with a reason on the control stream before
closing on purpose; the reason is for a person. Then the connection is
closed with an application error code (QUIC `CONNECTION_CLOSE` of type
0x1d) and a reason phrase, which this implementation also writes for a
person.

| Code | Sent by | Meaning |
|---|---|---|
| 0 | Either | A normal end: the viewer closing (`viewer closed`), or closing to connect again at once (`viewer reconnecting`), the host ending a session (`session over`), a tool finishing (`done`), the host stopping (`host stopping`). Also a connection dropped without an explicit close, and a host whose GPU encoder stopped in mid-session (`its video encoder (…) stopped: …`): it sends no `Bye`, so the viewer connects again, and the new session is negotiated among the encoders that still work, which may change the codec |
| 1 | Host | As many devices have the screen open as may at once (eight). The reason names them, as the end of a sentence (`laptop, tablet and 6 more`), so the viewer can say who has it and offer to disconnect them (purpose `take_over`) |
| 2 | Host | Replaced by a new connection from the same device |
| 3 | Host | The tailnet check refused the caller (section 3.3); the reason says why |
| 4 | Host | The session failed on the host: capture, encoding or input stopped, or the display went away; the reason says what. Also `this device was removed from the fleet`, after telling a removed client (section 10.3); and `this computer was removed from fleet …`, from a host its own roster removed |
| 4 | Client | The host's key is not in the client's fleet roster |
| 5 | Host, joining machine | The fleet exchange failed or took too long; a machine waiting to join gave up on the caller, or is hearing another from its address |
| 6 | Host | A viewing session's device is no longer admitted: removed from the fleet (`this device was removed from the fleet`), no longer in the roster, or the host is no longer in a fleet. Sent as soon as the host holds the roster saying so (section 10.3) |
| 8 | Host | Another of the person's devices disconnected this one: Disconnect Others, chosen as it joined (purpose `take_over`) or while viewing (`RemoveViewer`). The reason is the roster's name for that device. Final: the viewer does not reconnect, and says who did it; opening the computer again joins it |
| 9 | Host | The person at the computer chose Disconnect on its connected sign. Final: the viewer does not reconnect, and says so |
| 10 | Host | A guest's invite ended: nobody used it in time, its guest stayed away too long, or the owner removed the guest or ended the invite; the reason says which. Final: the link opens nothing again (section 10.10) |
| 11 | Host | The host couldn't read what the client sent: another protocol version, or a message or value it doesn't know (another build, most often). The reason is the host's software version (`0.1.0-nightly.20261124.1`), so the client can say which of the two to update. A `Bye` with the details comes first where the control stream is open. Final (section 13) |
| 12 | Host | An AI agent's session (`Hello.agent`) ended because the person at the computer chose Stop on the agent's mark or on the connected sign; for a while after (two minutes in this host) the host turns away agent sessions from the same device with this code too. The reason is how many seconds are left of that, in digits. Final: the agent does not reconnect, and says the person at the computer stopped it |

A viewer treats code 0 as a dropped link: it reconnects if the session
had worked, pinned to the same host key, with a growing pause between
tries. *Non-normative:* what this host keeps for a viewer that leaves
depends on its reason. After `viewer closed` the privacy screen ends and a
screen made for the viewer goes at once; after `viewer reconnecting` both
stay for it; any other end of a viewing connection is a dropped link, and
a screen made for it waits a minute for it while the privacy screen ends.
And unless a made screen went, the last viewer's picture (its capture and
encoder) is kept open five seconds for that same device to come back to,
grabbing and encoding nothing meanwhile. A host that is stopped (Ctrl+C, or SIGTERM on Unix) sends code 0
with `host stopping` before it exits, which viewers show as a host that
may be restarting; one that restarted answers a packet of an old
connection with a stateless reset. A host that is stopping or starting
refuses a new connection with QUIC's `CONNECTION_REFUSED` (0x2), which a
viewer tries again as soon as an attempt that got no answer. Any other code is a decision and ends the session for good. A TLS
alert code (0x100 to 0x1ff) means a refused key (section 3.2). The host
clips the reasons it writes for a failed session to 400 bytes.

A host that refuses a `Hello` (no codec in common, a screen it cannot
open) answers `Bye` on the control stream and then drops the connection
without an explicit close, which the viewer sees as code 0 after the
`Bye`; the `Bye` is what tells it why. One of another version, or one it
can't read, gets `Bye` and then code 11 (another build).

## 5. Control Messages

### 5.1 Framing

Control messages and the messages of sharing (section 9) are framed the same way: a 4-byte little-endian length,
then that many bytes of JSON.

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 4 | `length` | u32: bytes of JSON that follow |
| 4 | `length` | `body` | One JSON object |

| Stream | Largest `length` accepted |
|---|---|
| Control and fleet exchange | 1 MiB (1,048,576) |
| Sharing | 64 KiB (65,536), not counting raw bytes that follow a message |

A reader that gets a larger length must treat the stream as broken. A
stream finished cleanly between two messages is a clean end; finished in
the middle of one is an error.

Every control message is a JSON object whose `type` names it, in
snake_case. Its other fields follow in the same object. Binary fields are
base64 strings. Optional fields are left out when absent (and, for some,
when they hold their default); a reader must treat a missing optional
field as its default and must ignore fields it does not know.

Example (`control_messages`): the `Hello` of section 4.3 is 184 bytes of
JSON, so it travels as `b8000000` followed by those bytes.

### 5.2 Session Messages

On the control stream of a viewing session.

| `type` | Direction | Fields | Meaning |
|---|---|---|---|
| `hello` | Viewer to host | Section 4.3 | First message on the control stream |
| `welcome` | Host to viewer | Section 4.3 | Answer to `hello` |
| `follow_pointer` | Viewer to host | `on` bool | Send this viewer the pointer's position (section 6.3) even while it is the one moving it. A viewer with the mouse locked sets it, having no pointer of its own to draw, and sends it again after a reconnect |
| `draw_pointer` | Viewer to host | `on` bool | Draw the pointer into the picture for this viewer from now on, or stop (`hello`'s `draw_pointer`, changed mid-session). The picture is shared, so it carries the pointer while any of its viewers asks. The host answers with `pointer_drawn` |
| `pointer_drawn` | Host to viewer | `drawn` bool | Whether the picture carries the pointer now: sent to a viewer that asked (`draw_pointer`), and again whenever it changes. False where the host cannot draw it there; the viewer then draws the pointer itself from `cursor` |
| `microphone` | Viewer to host | `on` bool | Carry this device's microphone from now on, or stop. Sent only because the person turned it on, and again after a reconnect while it stays on. Audio datagrams follow once the host answers (section 8) |
| `microphone_state` | Host to viewer | `on` bool, `why` string (optional) | The answer to `microphone`: whether the host now plays what arrives into a microphone of its own, and if not, why (a host with no virtual microphone, one already in use, a guest, a setting) |
| `asking_owner` | Host to viewer | `reason` string | Between `hello` and `welcome`: the host's owner is being asked, in a dialog on its screen, to allow screen sharing. `reason` says so for a person. The viewer keeps waiting for `welcome` or `bye`. A host sends it at most once a session, and gives up after two minutes with `bye` |
| `display` | Viewer to host | `width` u32, `height` u32, `scale` u32 (optional) | The viewer's screen changed size mid-session (a phone turned, a tablet moved to an external display): the new `Hello.display`, in physical pixels, and the new `Hello.scale` (absent means 100). A host that scales fits its picture within it, restarting its encoder with a keyframe if the size changes (section 4.3); one that does not keeps its size. A host showing a screen it made for this viewer (`"fitted"`, section 5.6) makes it this size. Sent only when the size or the scale changed |
| `view` | Viewer to host | `width` u32, `height` u32 | The window or tab the picture is drawn in changed size: the new `Hello.view`, in physical pixels. A host that scales fits its picture within it and `display` both from now on, changing its encoder at the next keyframe if the size changes. Sent only to a host whose `welcome` lists `"view"` in `takes`, once the size has held still a moment (half a second in this viewer), never at each step of a drag, and only when it changed. This host fits within it widened by the steps its picture sizes take (16 pixels across, 8 down), so a window that follows the picture's size and says it back does not shrink the picture a step at a time |
| `privacy` | Viewer to host | `on` bool | Blank the host's own monitors from now on, or show them again (section 5.6, "The privacy screen"). The host answers with `monitors` |
| `one_screen` | Viewer to host | `on` bool, `sized` bool (absent: false) | One Screen on or off: the host's desktop keeps just the screen shown, and with `sized` switches it to the mode nearest the viewer's shape (section 5.6, "One Screen"). The host answers with `monitors` |
| `join` | Viewer to host | `how` string: `main` or `beside` | A screen made for this viewer joins the host's desktop this way from now on, at once if there is one (section 5.6, "How a made screen joins the desktop"). The host answers with `monitors` |
| `metered` | Viewer to host | `metered` bool | The viewer's link started or stopped costing money by the byte (a phone that moved from Wi-Fi to cellular): the new `Hello.metered`. Sent only when it changed |
| `preset` | Viewer to host | `max_fps` u32, `bitrate_kbps` u32, `gives_up` string (optional), `delay_first` bool (optional) | The person chose another picture preset: the new `Hello.max_fps`, `Hello.bitrate_kbps`, `Hello.gives_up` (absent means `frame_rate`) and `Hello.delay_first` (absent means false), in force from now on. The session goes on: the host steers this viewer to them as if it had said them in `hello`, and where the picture's size or frame rate changes with them (above 60 frames a second the picture is held to a 1080p-class size), it changes its encoder at the next keyframe, as for `display`. A preset that saves data says so with `metered` beside it. Sent only to a host whose `welcome` lists `"preset"` in `takes`; to another (a host of 0.1.0) the viewer closes the connection as `viewer reconnecting` and connects again at once with the new `hello`, as 0.1.0 did for every preset |
| `choose_monitor` | Viewer to host | `show` shown | Show this from now on: one monitor, all of them, or a screen made at the viewer's size (section 5.6) |
| `looking` | Viewer to host | `part` `[u16; 4]` or null | From an agent's session (`Hello.agent`) only, with each screenshot: the part of the picture the agent is looking at, as `[x0, y0, x1, y1]`, each a fraction from 0 to 65535 as pointer positions travel, or null for all of it. The host outlines that part on its own screen. A host ignores it from a person's viewer |
| `stream_hidden` | Viewer to host | `hidden` bool | The viewer's picture went off its screen (a screen open behind another) or came back. Hidden, it is sent no video and neither holds the capture nor counts in what the encoder is set to; shown again, it starts from a keyframe of the screen as it is then |
| `restored` | Host to viewer | `wanted` shown, `why_not` string (optional) | Just before `welcome`, to the device that opened the picture from what the host remembers: what that was, and why it could not be shown if it could not (section 5.6, "The last choice") |
| `ask_at_computer` | Viewer to host | | Is someone using the computer now? A viewer asks before making a screen the main one, which takes the panel from them. The host answers with `at_computer` |
| `at_computer` | Host to viewer | `someone` bool | Whether someone is using the computer, by its own keyboard and mouse. A system that cannot say answers true |
| `monitors` | Host to viewer | A monitor list (section 5.6): `monitors`, `shown`, `all`, `chosen_on_host`, `all_size`, `added`, `fitted`, `join`, `privacy`, `one_screen`, `withheld`, `only_screen` | The host's monitors or what the picture shows changed, a made screen joined the desktop another way, the privacy screen or One Screen went on or off, or the picture went black for want of a made screen, or came back |
| `showing` | Host to viewer | `screen` string: `desktop`, `sign_in`, `locked` or `prompt`; `shells` boolean, absent meaning false; `unreadable` string (optional); `untypeable` string (optional) | What the computer's own screen shows, from a host that can show more than the signed-in user's desktop: its sign-in screen (nobody is signed in), its lock screen, or a permission prompt on a desktop of the system's own (Windows' User Account Control). Sent when a session starts and at every change; a host that only ever shows the desktop sends none, and a viewer that has heard none assumes `desktop`. The host shares its clipboard only on `desktop`. `shells` says whether shells and files work whoever is signed in, and so while nobody is: a host that runs them as the computer's owner through a helper that starts with the computer sets it; without it they wait for a sign-in. `unreadable`, in words for the person, says why the host cannot read the screen it names while it sends a black picture in its place (a Mac whose system service macOS has not given the Screen Recording permission); it is sent again without it once the screen is read. `untypeable`, in words for the person, says why what the viewer types and clicks cannot reach that screen while its picture still comes (a Mac's sign-in and lock screens, where macOS drops every key and click a program posts, for a copy without Apple's virtual keyboard entitlement); a viewer says so rather than let keys vanish. A viewer ignores a `screen` it does not know. **Sent by a host installed as a service: Windows' service (never `shells`), and the system service on Linux and macOS, which never sends `prompt`** |
| `request_keyframe` | Viewer to host | none | The viewer cannot decode until a keyframe: send one soon. A viewer sends at most one every 250 ms (*non-normative*) |
| `upcoming` | Host to viewer | `id` u32, `codec` string, `chroma` string, `width` u32, `height` u32, `start` base64 | The video changes soon, at a keyframe, to this codec, chroma sampling and size, and the host's encoder for it is ready (section 7.1, "A change announced"). `id` is higher than the last one's. `start` is a keyframe of a black picture made as the stream to come is, with the parameter sets its keyframes carry, at most 65,536 bytes decoded; empty when the host has none. Sent only to viewers that offered the format |
| `upcoming_ready` | Viewer to host | `id` u32 | Ready for the `upcoming` of this `id`: a decoder is open for it, or none is needed |
| `ping` | Viewer to host | `t_us` u64 | A clock probe stamped with the viewer's clock |
| `pong` | Host to viewer | `t_us` u64, `peer_us` u64 | Answer to `ping`: `t_us` echoed, `peer_us` the host's clock when it answered |
| `focus_hint` | Host to viewer | `editable` bool, `password` bool, `field` u32, `rect` `[u16; 4]` or null | Whether a text field has keyboard focus, sent only to a viewer whose `Hello.focus_hints` was true: once at the start, saying how things stand (a viewer raises nothing for that one), then when the focus moves and when the caret does, so a touch client can raise and lower its keyboard. `password` says the field hides what is typed. `field` changes when the focus moves to another field. `rect` is the caret or field as `[x, y, width, height]`, each a fraction of the picture from 0 to 65535 as pointer positions travel, null when unknown or on a monitor the picture does not show. A host that cannot tell sends none |
| `cursor` | Host to viewer | `width` u16, `height` u16, `hot_x` u16, `hot_y` u16, `rgba` base64 | The pointer's new shape (section 7.7) |
| `rumble` | Host to viewer | `slot` u8, `low` u16, `high` u16, `ms` u16 | Run the motors of the controller in `slot` (section 6.1): `low` the heavy, low-frequency one, `high` the light one, 0 to 65535, for `ms` milliseconds; `ms` 0 stops them. Sent only to a viewer whose `Hello.gamepads.rumble` was true, and only for a slot it announced |
| `pad_features` | Host to viewer | `slot` u8, `motion` bool, `touchpad` bool | What the host presents of the controller in `slot` (section 6.4), sent after that controller arrives. A viewer sends motion or touch for it only while the matching field is true |
| `pad_light` | Host to viewer | `slot` u8, `red` u8, `green` u8, `blue` u8 | A game set the light of the controller in `slot` (section 6.4). A viewer whose controller has a light shows it, and ignores this otherwise |
| `host_stats` | Host to viewer | `fps` f32, `capture_ms` f32, `encode_ms` f32, `send_ms` f32, `bitrate_kbps` u32, `rate` object, `no_picture` object (optional), `held_by` string (optional), `codec_note` string (optional) | About once a second, over the last second: frames sent per second, mean milliseconds per frame spent capturing, encoding and sending, and the bitrate actually sent. `rate` says where the host's rate controller stands (below). `no_picture` says what is producing nothing while the host sends no picture (below). `held_by` is the roster's name for another device viewing the same computer whose slower link is what holds the bitrate, frame rate or size down for everyone; `rate` then says what that link allows, with `reduced` true. Absent while this viewer's own link is the limit, or nothing is. `codec_note` is present while the picture is not in the viewer's `codec_asked`: why, in words for the person (another device on the stream does not decode it, this computer does not make it). Absent otherwise |
| `viewers` | Host to viewer | `viewers` array of `{id, name, you, guest, seat, screens, unseen}` | Every device that has the screen open now, this session among them, in the order they joined. `id` (u32) is the host's number for the session: it stays the same while the session lasts, and no two open at once share one. `name` is the roster's name for the device, empty when the roster does not list it. `you` (bool, absent meaning false) marks the entry for the session the message is sent on. `guest` (bool, absent meaning false) marks a guest, whose `name` is the one it gave itself; `seat` (`{controller, keyboard_mouse}`, both bool and absent meaning false) is what that guest may do and `screens` which screens it sees (section 5.7), and `unseen`, present while the guest is sent nothing of the picture, says why (`gone`, `elsewhere` or `one_screen`, as for an invite in section 5.7), all sent only to the owner's devices. **A guest is sent another list:** the guests as they are, without `seat`, `screens` or `unseen`, and the owner's devices as one entry with `id` 0 and an empty `name`, however many there are and only while one is there. Sent after `welcome` and whenever a device joins or leaves, a guest's seat changes, or a guest starts or stops being sent the picture (section 4.4) |
| `remove_viewer` | Viewer to host | `id` u32 | End the session numbered `id` in `viewers`: one of the person's devices disconnecting another. The host closes that session with code 8, its reason this device's name (section 4.5). Disconnect Others is one for each other entry. A number that is no session's, or this session's own, does nothing. Naming a guest, it ends that guest's session and its invite (code 10) |
| `guest_certificate` | Host to a guest in a browser | `sha256` string | Another certificate takes the place of the one the guest's link names within a few hours: its SHA-256, base64url without padding. The guest holds the computer to it when it reconnects. Sent only on a session from a browser (section 10.10, "A guest in a browser"), as soon as the next certificate exists and again after a reconnect |
| `seat` | Host to guest | `controller` bool, `keyboard_mouse` bool, both absent meaning false | What the guest may send as input changed: one game controller, and the keyboard and mouse (section 10.10). Sent when an owner's device or the person at the computer changes it. The host enforces it whatever the guest's app does; the message is so the app can say so |
| `bye` | Either | `reason` string | The sender is ending this on purpose; the reason is for a person |
| `join_refused` | Either | `why` string, `detail` string (optional) | In place of `bye` in a join (section 10.4), when one side turns the code away for a reason the person acts on. `why` is `wrong_code` (the proof was made with another code: mistyped, or an older one), `code_spent` (three wrong codes: this one works no more), `not_waiting` (nothing here waits for this kind of join), `declined` (the person at the admin device chose Cancel), `key_locked` (the admin device couldn't use its fleet key; the same code still works) or `key_not_kept` (the joining device couldn't keep the fleet key it was given, and `detail` is the system's words for why; it joined nothing, and the same code still works). Each app words it for the side it is on, with the next step |

The `rate` object of `host_stats`:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `target_kbps` | u32 | yes | The bitrate everything the session sends aims at now: video, its parity and sound |
| `fps` | u32 | yes | The frame rate the host captures at now |
| `reduced` | bool | yes | Whether the stream has been reduced: the target below the agreed cap because the path showed a limit, or the frame rate or size below what was agreed, for the network, for the viewer's decoder or for the host's own encoder |
| `decoder` | bool | no (absent: false) | The frame rate or size is lower because the viewer's decoder kept up with no more (section 7.8, `behind_ms`). With `held_by`, the decoder of the device named there |
| `encoder` | bool | no (absent: false) | The frame rate or size is lower because the host's own encoder made no more: a frame took longer to capture and encode than its slot. Nothing the viewer or its connection can change. With `held_by`, what the device named there is sent |
| `queue_ms` | f32 | yes | The queue in front of the viewer, in milliseconds, as the host's controller estimates it |
| `loss_percent` | f32 | yes | Share of packets lost lately, percent |
| `scale_percent` | u8 | yes | The picture's size, percent of the size agreed (each side): 100 unless the host scaled it down for the network |

A viewer says what was turned down and for whom (the connection, or with
`decoder` the device, or with `encoder` the computer itself), and may leave
out a `reduced` that costs neither frames nor size nor enough bits to see:
it is said of any target held a tenth under its ceiling. It may grade the connection from `queue_ms` and `loss_percent`:
a reduction with `decoder` or `encoder`, or one `held_by` names another
device for, says nothing of this viewer's connection.
The stream's real size still comes from the decoded video.

Example (`host_stats`):

```text
ce000000 {"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":30,"reduced":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100}}
```

The same report to a viewer held down by another device's link:

```text
e1000000 {"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":30,"reduced":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100},"held_by":"tablet"}
```

The same report to a viewer whose decoder kept up with no more than 12
frames a second at three quarters of the size:

```text
dc000000 {"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":12,"reduced":true,"decoder":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":75}}
```

The same report from a host whose own encoder made no more than 34
frames a second:

```text
dd000000 {"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":34,"reduced":true,"encoder":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100}}
```

The same report to a viewer set to AV1 while a phone that decodes only
H.264 shares its stream:

```text
17010000 {"type":"host_stats","fps":30.0,"capture_ms":0.5,"encode_ms":2.5,"send_ms":0.25,"bitrate_kbps":1950,"rate":{"target_kbps":2100,"fps":30,"reduced":true,"queue_ms":8.5,"loss_percent":0.5,"scale_percent":100},"codec_note":"AV1 is not used while iPhone watches: it takes only H.264"}
```

Example (`viewers_message`): who has the screen open, as the tablet is
told it, and the tablet disconnecting the laptop:

```text
5b000000 {"type":"viewers","viewers":[{"id":1,"name":"laptop"},{"id":4,"name":"tablet","you":true}]}
1f000000 {"type":"remove_viewer","id":1}
```

The `no_picture` object of `host_stats`, present while the host owes the
viewer a picture (since the session started, a keyframe was asked for or
its encoder restarted) and has sent none for a few seconds (3 in this
host). A host with nothing to send sends `host_stats` with it about once
a second, with `fps` and the timings 0; the first `host_stats` without it,
or the next frame, means the picture flows again:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `stage` | string | yes | `capture` (the screen capture delivered no picture) or `encoder` (it was given pictures and returned nothing, or never finished one). A viewer reads a stage it does not know as `other` |
| `owed_ms` | u32 | yes | How long the picture has been owed, milliseconds |
| `reason` | string | yes | What is producing nothing, for a person, without a capital or a full stop, so a viewer can write "<host> is connected, but <reason>." |

A viewer shows it in place of the picture, with what the
person can do; from a host that does not send it, a viewer may say the
same after a few seconds with no picture since connecting.

Example (`host_stats_without_a_picture`):

```text
64010000 {"type":"host_stats","fps":0.0,"capture_ms":0.0,"encode_ms":0.0,"send_ms":0.0,"bitrate_kbps":0,"rate":{"target_kbps":20000,"fps":60,"reduced":false,"queue_ms":0.0,"loss_percent":0.0,"scale_percent":100},"no_picture":{"stage":"encoder","owed_ms":3500,"reason":"its encoder (Apple VideoToolbox) returned nothing for all 210 frames it was given at 1366x768"}}
```

The protocol states `ping` and `pong` symmetrically ("the sender stamps,
the peer echoes"), but in this implementation only viewers send `ping`
and only hosts answer. A viewer estimates the round trip as its clock at
the `pong` less `t_us`, and the host's clock offset as `peer_us` less
(`t_us` + round trip / 2), keeping the estimate from the probe with the
shortest round trip.

Examples:

```text
{"type":"request_keyframe"}
{"type":"display","width":1179,"height":2556}
{"type":"view","width":1600,"height":900}
{"type":"preset","max_fps":120,"bitrate_kbps":0,"gives_up":"size","delay_first":true}
{"type":"ping","t_us":1763456789000000}
{"type":"pong","t_us":1763456789000000,"peer_us":1763456789012000}
{"type":"cursor","width":2,"height":1,"hot_x":1,"hot_y":0,"rgba":"/wAA/wAAAAA="}
{"type":"bye","reason":"the host's display went away"}
```

### 5.3 Fleet Messages

On the fleet exchange stream (section 4.2) and in pairing (sections 10.4
and 10.5).

| `type` | Direction | Fields | Meaning |
|---|---|---|---|
| `fleet_hello` | Client to host | `version` u16, `purpose` string, `fleet` object (optional), `invite` u32 (optional) | Section 4.2 |
| `fleet_welcome` | Host to client | `fleet`, `roster`, `rivals`, `services`, `wake`, `key_change`, all optional | Section 4.2. `key_change` (to a viewing member) is the new key a system service made, as `key` and `proof`: section 10.11 |
| `roster` | Either | `signed` string | A signed roster, exactly as signed (section 10.2), from a side holding one the other may lack. One message for each roster held |
| `root_key` | Admin to a joining machine, or to the device it offered the key | `pkcs8` base64 | The fleet's root signing key: a P-256 private key, PKCS#8 DER. Sent to a joining machine its roster makes an admin device (section 10.4), and to the viewing key an offer names (section 10.8). A host takes it in no exchange |
| `pair_start` | Both | `name` string, `spake` base64, `host` string (optional), `label` string (optional), `key` base64 (optional) | A SPAKE2 message (section 10.4). `name` is the joining machine's asked-for name, empty from the admin. `host`, from a joining machine that shares its screen, is where its host is found. `label` is what the person called the joining machine, as typed ("Mom's iPhone"), when it says more than `name`: the roster keeps it as the member's `label`. `key` comes from a guest in a browser alone: the public key it keeps, a SubjectPublicKeyInfo (section 10.10, "A guest in a browser"); a joining exchange, and an app guest's, refuse a `pair_start` that has one |
| `pair_confirm` | Both | `mac` base64, `viewer` object (optional), `vouch` object (optional) | Proof of the shared key, bound to this TLS connection. A joining machine that shares its screen carries `viewer`: its viewing key and proof it holds it (section 10.4). One whose host is a system service carries `vouch` instead, as `key`, `until` and `proof`: section 10.11. A guest in a browser carries `viewer` too: the key its `pair_start` named and that key's signature over its exchange (section 10.10, "A guest in a browser") |
| `fleet_done` | Host to client; joining machine to admin device | `roster_version` u64, `fleet` string (optional) | The exchange is over; the roster version the sender holds now and the ID of the fleet it is of (absent outside a fleet) |
| `recover` | Client to host | `proof` base64 | After a `fleet_hello` with purpose `recover`: proof for this connection that the caller holds the fleet's recovery key (section 10.7) |
| `witness` | Host to host | `lines` array of strings (optional) | On the stream after a `witness` exchange: lines of the sender's audit log, exactly as written (section 11.3) |
| `witnessed` | Host to host | `seq` u64, `line` string (optional) | Answer to `witness`: the number of the sender's newest entry the receiver holds, 0 for none, and that entry's `line` as it was handed over, which the sender checks its own signature on before it believes the number (section 11.3) |
| `guest_waiting` | Host to guest | none | After a guest's proofs (section 10.10): the people who can let it in are being asked. `guest_welcome` or `bye` follows |
| `guest_welcome` | Host to guest | `name` string, `seat` object | The guest is let in: the computer's own name for itself and what the guest may do, `{controller, keyboard_mouse}` as in `seat` (section 5.2). A viewing session follows on the next stream. Nothing of the fleet is in it |
| `removed` | Either | `signed` string | The other side's key was removed: `signed` is the root key's removal statement for that key (section 10.3), as JSON text. From a host, instead of `fleet_welcome`; from a client, to a host it found removed (section 4.2, step 4) |

The `fleet` object is `{"id": <fleet ID, 16 hex digits>, "roster_version": <u64>, "digest": <32 hex digits>}`, `digest` optional (section 4.2).
The `viewer` object is `{"key": <base64>, "proof": <base64>}` (section
10.4).

Example (`control_messages`), a host telling a removed client, with a
placeholder for the removal statement:

```text
31000000 {"type":"removed","signed":"<removal statement>"}
```

Example (`control_messages`), a host's proof naming its viewing key, with
placeholder bytes:

```text
{"type":"pair_confirm","mac":"ERERERERERERERERERERERERERERERERERERERERERE=","viewer":{"key":"MDAwMA==","proof":"IiIiIg=="}}
```

### 5.4 Audit Messages

Audit reads (section 11.2) take the stream after an `audit` exchange:

| `type` | Direction | Fields | Meaning |
|---|---|---|---|
| `audit_read` | Admin to host | `before` u64 (optional), `limit` u32, `proof` base64, `of` fingerprint (optional) | Section 11.2 |
| `audit_entries` | Host to admin | `entries` array, `total` u64, `intact` bool, `problems` array of strings (optional), `signer` string (optional), `earlier` array of strings (optional) | Section 11.2 |

### 5.5 Wake Requests

A sleeping computer is off the tailnet, and Wake-on-LAN's magic packet
is a broadcast on its own local network, which Tailscale does not carry.
So a host says, while awake, what waking it needs, and another host on
its network sends the packet when a member asks.

**The wake card.** Each host reads its network adapters (the
facts, below), signs them with its own device key, and offers the result
in every `fleet_welcome` to a viewing member, with the newest cards it
holds of its fleet's other hosts. Every member keeps the newest card of
each host, so it has a sleeping host's card. The card is not part of the
roster: the roster changes only where the root key is, while a host's
adapters are its own facts and change without an admin. It is signed by
the key the roster lists for that host, so a member or host that relays
it cannot change it.

| Field | Type | Meaning |
|---|---|---|
| `card` | string | The facts document, as JSON text: the exact bytes signed |
| `key` | base64 | The signing key's SubjectPublicKeyInfo, DER (a P-256 key) |
| `signature` | base64 | ECDSA P-256 with SHA-256, as r and s of 32 bytes each, over the context `paceremote wake card v1\0` (24 bytes) followed by the bytes of `card` |

A reader takes a card only if the signature verifies under `key`, the
SHA-256 of `key` is the fingerprint the facts name in `host`, its roster
trusts that fingerprint as a host (section 10.2), and the facts describe
a machine: at most 8 adapters; each with a `name` of 1 to 64 characters
and no control character, line or paragraph separator, bidirectional
mark or character that draws nothing (a Unicode format character, such
as a zero-width space or a tag character, or a variation selector); a
`mac` that is a hardware address (not all zero); a `gateway`, when
present, that is one; a `network`, when present, in `a.b.c.d/prefix` form
with no host bits set; and a `broadcast` only with a `network`, equal to
that network's broadcast address. `os` is at most 16 such
characters. A card that fails any of these is refused whole, by hosts
and members alike. Of two cards for one host a reader keeps the one with
the larger `made`.

The facts:

| Field | Type | Meaning |
|---|---|---|
| `host` | fingerprint | The host's device key, `sha256:` and 64 hex digits |
| `made` | u64 | When the host read these facts, seconds since the Unix epoch |
| `os` | string | `linux`, `windows`, `macos` |
| `adapters` | array | Its network adapters that have a hardware address; Tailscale's, loopback and virtual ones are left out. Empty when it has none |
| `chassis` | string, optional | `desktop`, `laptop` or `server`, from the machine's firmware. A reader takes a value it does not know, or none, as not knowing |

An adapter:

| Field | Type | Meaning |
|---|---|---|
| `name` | string | The system's name for it (`enp5s0`, `Ethernet`, `en0`) |
| `mac` | string | Its hardware address, six hex pairs with colons |
| `kind` | string | `wired`, `wireless` or `other`. A reader takes a value it does not know as `other` |
| `network` | string, optional | Its IPv4 network, `192.168.1.0/24`. Absent without an IPv4 address |
| `broadcast` | string, optional | That network's broadcast address |
| `gateway` | string, optional | The hardware address of that network's gateway, when known |
| `wake` | string | `on`, `off`, `unsupported`, or `unknown` (the setting cannot be read without administrator rights). A reader takes a value it does not know as `unknown` |

Two adapters **share a network** when their `network` is the same and,
when both name a `gateway`, their gateways are the same: two houses can
both use `192.168.1.0/24`, but not with the same router.

**The request.** A member that wants a host woken:

1. Syncs with the fleet's hosts (section 4.2) to learn which are awake;
   each also brings its newest cards.
2. Picks the awake hosts whose card shares a network with an adapter of
   the sleeping host's card that can wake it (`wake` `on` or `unknown`).
   If none, it asks every awake host to try.
3. Opens a connection to each with purpose `wake`, waits for
   `fleet_done`, opens the next bidirectional stream and sends
   `wake_request`, then finishes its side.

| `type` | Direction | Fields | Meaning |
|---|---|---|---|
| `wake_request` | Member to host | `card` wake card | Send the magic packet for the host this card describes |
| `wake_report` | Host to member | `sent` array, `same_network` bool | Where it sent the packet: each `{"mac", "to" ("address:port"), "via" (its adapter, optional)}`. `same_network` false: it shares no network with that host, and tried every broadcast address it has |

The host answers `bye` instead, and sends nothing, when: it is in no
fleet; the caller's key is not a viewer its roster admits; the card does
not verify or its roster does not trust the card's host; the card is its
own; or the caller asked more than 6 times in the last minute
(*non-normative:* this host's limit). It sends the packet only to the
hardware addresses in the card, and to the newest card it holds for that
host if that is newer than the one sent.

**The packet** is the Wake-on-LAN magic packet: 6 bytes of `ff`, then the
6-byte hardware address 16 times, 102 bytes, in a UDP datagram to port 9.
A host never sends to an address the card names. For each adapter of
the sleeping host whose `wake` is `on` or `unknown`, it sends the packet
from each of its own adapters on the same network to that adapter's own
broadcast address; when none of its adapters is on that network, from
each of its adapters that has an address to `255.255.255.255`.
*Non-normative:* this host sends each packet three times. Before this
rule a host sent to the card's `broadcast` address, and from an unbound
socket when it shared no network; a card that a newer host refuses was
taken by an older one.

Example (`wake_messages`): the exchange, a request with a card whose key
and signature are placeholder bytes, and a report.

```text
68000000 {"type":"fleet_hello","version":3,"purpose":"wake","fleet":{"id":"f5800109e1a21ae5","roster_version":3}}
94010000 {"type":"wake_request","card":{"card":"{\"host\":\"sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5\",\"made\":1763456789,\"os\":\"linux\",\"adapters\":[{\"name\":\"enp5s0\",\"mac\":\"00:11:22:33:44:55\",\"kind\":\"wired\",\"network\":\"192.168.1.0/24\",\"broadcast\":\"192.168.1.255\",\"gateway\":\"00:11:22:33:44:01\",\"wake\":\"on\"}]}","key":"MDAwMA==","signature":"IiIiIg=="}}
75000000 {"type":"wake_report","sent":[{"mac":"00:11:22:33:44:55","to":"192.168.1.255:9","via":"enp3s0"}],"same_network":true}
```

The magic packet for `00:11:22:33:44:55`:

```text
ffffffffffff 001122334455 (16 times)
```

### 5.6 Monitors

A host with several monitors shows one of them, or all of them as one
picture, and the viewer chooses which. The choice changes what the host
captures in the same session: the host restarts its encoder at the new
size and sends a keyframe, as it does when its screen changes size
(section 4.3), so the viewer takes the new size from the video. Pointer
positions (section 6) are fractions of what the picture shows.

**Every monitor as one picture** shows the smallest rectangle of the
host's desktop that holds every listed monitor, each at its `x` and `y`.
What no monitor covers (beside a shorter monitor, or between monitors
that do not touch) is black. A host may send that picture smaller than
the desktop, when it is larger than its encoder takes or than the
viewer's `hello.display`; it says so in `all_size`. Pointer positions are
fractions of the whole rectangle, at either size.

**A monitor list**, in `welcome.monitors` and as the `monitors` message:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `monitors` | array of monitor | yes | Every monitor the host can show, in its system's order (a Mac host lists the main display first) |
| `shown` | shown | yes | What the picture shows now |
| `all` | bool | no | Whether the host can show every monitor as one picture. Absent means false |
| `chosen_on_host` | bool | no | Whether what is shown was chosen on the host, in its system's own screen-sharing dialog, so a viewer cannot change it. Absent means false |
| `all_size` | [u32, u32] | no | The width and height every monitor as one picture is sent at, when the host sends it smaller than the desktop (to fit its encoder, the viewer's screen or the network). Absent means full size, or that the host cannot show every monitor |
| `added` | object | no | Where the screen made for this viewer sits on the host's desktop, `{"x", "y", "width", "height"}` in the same coordinates as `monitors`, while there is one that is not among them. A viewer draws it at this place on its map, and every monitor as one picture holds it, so `all_size` and the desktop's rectangle count it. Absent otherwise, and where the host cannot tell |
| `fitted` | offer | no | Whether the host can make a screen the viewer's size (below). Absent means it cannot, and does not say why |
| `join` | object | no | How a made screen joins the desktop (below): `{"now": "main" or "beside", "main": offer, "beside": offer, "held": bool}`. `now` says how it joins, or with no made screen how the viewer asked it to; absent while there is neither. `held` says a remembered `"main"` was not applied because someone is using the computer. Absent from a host that makes none |
| `privacy` | object | no | The privacy screen (below): `{"on": bool, "can": offer}`, where `on` says whether the host's own monitors are blanked now and `can` whether the host can blank them. Absent from a host that cannot say |
| `one_screen` | object | no | One Screen (below): `{"on": bool, "sized": bool, "sized_note": string, "can": offer, "failed": string}`. `on` says whether the desktop has one screen now, `sized` whether the kept monitor took a mode of the viewer's shape, `sized_note` what came of asking for one (`"2560 × 1600"`, or why none was taken; absent when not asked), `can` whether the host can, and `failed` why the last ask to turn it on did not (absent once it is on or asked off, and when the last ask worked). Absent from a host that cannot say |
| `withheld` | string | no | Why the picture is black: what `shown` names cannot be shown now (a made screen that is not there), and the host sends a black picture rather than anything else (below, "A made screen is never stood in for"). A sentence without a full stop, which a viewer shows over the picture with a way to try again. Absent while the picture shows what was chosen |
| `only_screen` | bool | no | The host has no monitor of its own lit, so a made screen is its main and only screen however it joins, and one asked for beside its monitors is withheld until the viewer asks for the main one (below, "A computer with no monitor of its own lit"). Absent means false |

**An offer** is `"yes"`, or `{"no": "<why, for the user>"}`: a sentence
without a full stop that a viewer shows beside the choice it turns off.

**A monitor:**

| Field | Type | Required | Meaning |
|---|---|---|---|
| `id` | string | yes | What a viewer asks for and remembers. Stable while the monitor stays plugged in and, as far as the host's system allows, across sessions |
| `name` | string | yes | Its name for a person, the one every viewer, sign and guest invite shows: the system's own name for the monitor (`Dell U2720Q`), with its place among others of its model (`Dell U2720Q (Left)`); for a system that names only the port (`DP-2`), "Monitor" and its place in screen order (`Monitor 2`), or "Built-in Display" for a laptop's panel (*non-normative*: a viewer reads a port's name the same way, for a host that sends one) |
| `x`, `y` | i32 | yes | Its top left corner on the host's desktop, in physical pixels. Either can be negative |
| `width`, `height` | u32 | yes | Its size in physical pixels |
| `primary` | bool | no | Whether the system calls it the primary (main) monitor. Absent means false |
| `arranged` | object | no | Where the host's own display settings put it, `{"x", "y", "width", "height"}` in their units, where those are not its pixels: logical pixels on a scaled Wayland desktop, points on macOS, its size upright. Every monitor of a list has one, or none does. A viewer draws its map of the monitors from these, so the map looks as the person arranged the desk; the picture and the pointer use `x`, `y`, `width` and `height`. Absent where the system lays its desktop out in pixels |

**Shown** is `"all"` (every monitor, as one picture),
`{"monitor": "<id>"}`, or `"fitted"` (a screen made for this viewer).

**A screen the viewer's size.** A viewer that asks for `"fitted"` gets a
screen the host makes for the session, as large as the viewer's own
(`hello.display`, and `display` when that changes) and at the viewer's
`scale` where the host's system has display scales. A tablet then works
in a tablet-shaped desktop instead of a letterboxed one, and a computer
with no monitor has a screen to share. The screen is one more monitor of
the host's desktop while it lasts, and is gone when the session ends or
the viewer chooses one of the host's own monitors. It is not in
`monitors`, which lists the host's own; `shown` says `"fitted"` while
the picture shows it. A host that cannot make one says why in `fitted`.

**A made screen is never stood in for.** A viewer that asked for
`"fitted"` is sent that screen or a black picture, never one of the
host's monitors, whatever happens to the screen: it cannot be made, it
cannot be made again at a new `display` size, or it goes away. While the
picture is black, the host keeps `shown` as `"fitted"`, says why in
`withheld`, sends the black picture at the viewer's size, and injects
none of that viewer's input. A `choose_monitor` asking for `"fitted"`
again (a viewer's Try Again) makes the host try again; a `display` with a
new size does too. Choosing one of the host's monitors ends it.

**How a made screen joins the desktop.** A made screen is either the
host's **main** screen (`"main"`: the menu bar, Dock or taskbar come to it,
and windows follow where the system moves them) or **beside** its monitors
(`"beside"`: one more monitor; nothing moves, and a person drags windows
onto it). A viewer that says neither, in `hello.join` or `join`, leaves it
to the host, which decides once, when it makes the screen: main while
nobody is using the computer (no input there for a while, or it is locked)
or the privacy screen is on, and beside otherwise. A `join` changes it at
any time, and the screen stays as it is until one does. A way the host
cannot do is `{"no": "<why>"}` in `join.main` or `join.beside`; asked for
it anyway, the host keeps the other. Everything goes back as it was when
the screen goes.

**A computer with no monitor of its own lit.** Some computers show their
desktop where nobody sees it: a laptop with its lid closed and no monitor
runs on a placeholder the system makes, and gives it up when another
screen appears. A made screen is then the computer's main and only screen
however it was asked to join, with everything on the desktop on it. Such a
host says so with `only_screen`, and does not make a screen that would
join beside its monitors: the picture is black with `withheld`, as for any
made screen that is not there. A viewer puts it to its person, and on a
yes sends `join` with `"main"` and asks for `"fitted"` again; a session
opened as `"second_screen"` says `"main"` in the `hello` of a reconnect
too. A screen asked for as the main one is made without that step. Only a
macOS host reports it today.

**The last choice.** A host remembers what its owner's devices last chose
(what the picture shows, how a made screen joins, the privacy screen) and
opens the next session on it, from whichever device connects, so a choice
follows the person rather than the device. A `hello` with `opens` absent
offers only that device's own memory, which counts when the host has none.
A guest's choices are never remembered, nor is a session opened as
`"second_screen"`. The size of a made screen always comes from the device
connecting now. A remembered `"main"` is not applied over a computer
someone is using: the screen joins beside its monitors, with `join.held`
set. The host says what it restored with `restored`, and why not when it
could not, showing its primary monitor instead; a made screen it cannot
make is never stood in for, and the picture is black with `withheld`.

**The privacy screen.** A viewer that sends `privacy` with `on` true (or
`hello.privacy`) asks the host to blank its own monitors, so nobody in
the room reads along; the picture goes on as before. The host answers
with `monitors`, whose `privacy.on` says whether they are blanked, and
shows them again when the session ends, whatever was last asked. A host
that cannot blank them says why in `privacy.can`.

**One Screen.** A viewer that sends `one_screen` with `on` true asks the
host's desktop to keep just one screen while the session lasts: the one
shown (a monitor, the screen made for the viewer, or with every monitor
shown the primary one), every other monitor turned off so every window is
on it, and with `sized` that monitor in the mode of its own nearest the
viewer's shape (within 3%, no larger than it is). The host answers with
`monitors`, listing only the screen kept, under the name it had among
them all: "Monitor 2" for a port's name, as a viewer would read it in
the whole list, and a place a host adds to tell monitors of one model
apart ("(Left)") stays. Everything goes back when the
session ends for any reason, and a host makes no change until something
outside it can put it back if the host stops (*non-normative*: a watcher
process and a record in its own folder that the next start replays; a Mac
makes the change for the host process alone, which macOS undoes). A Mac,
which turns no display off for a program, mirrors the others onto the one
kept. A viewer sends it again as each connection opens, from what it
remembers for the host, unless `can` says the host cannot. `can` is what
the host's monitors allow at all (*non-normative*: monitors that are parts
of one output, as a virtual X server's are, cannot be turned off one at a
time); an ask that fails all the same leaves `can` as it was and says why
in `failed`, which the viewer that asked tells its person, forgetting the
wish so it does not ask again by itself. A guest's is ignored, and so is
one from a session opened as `"second_screen"`, which leaves the
computer's own monitors as they are.

**The rules:**

- A host lists its monitors in `welcome` whenever it can, even when it
  has only one; one monitor, or `chosen_on_host`, leaves a viewer nothing
  to choose.
- A host sends `monitors` after a monitor is plugged in, unplugged,
  turned or resized, and in answer to every `choose_monitor`, even one
  that changed nothing.
- A host shows what `choose_monitor` (or `hello.show`) asks for when it
  has it. A monitor it does not have, or `"all"` from a host that cannot,
  leaves the picture as it is (or, in `hello.show`, gives the primary
  monitor). `"fitted"` from a host that cannot make a screen gives the
  primary monitor.
- `chosen_on_host` is about the host's own monitors: a host that offers
  `"fitted"` makes that screen whoever chose the monitors.
- When the monitor shown goes away, the host shows its primary monitor
  (*non-normative*: this host keeps showing that one if the other comes
  back) and says so with `monitors`.
- The host's pointer may be on a monitor the picture does not show. The
  pointer's shape still follows it (section 7.7); the viewer, which draws
  its own pointer, shows it where the person's pointer is, and the host's
  pointer moves onto the monitor shown at the next absolute position.
- An absolute position in a black gap of every monitor as one picture
  moves the host's pointer to the nearest pixel of the nearest monitor,
  where the host's own mouse would stop; a click there lands on that
  edge.

**What this host decides** (*non-normative*):

- **What it shows first.** `hello.show` when it names a monitor this host
  has (or is `"all"` and this host can show every monitor); otherwise its
  primary monitor.
- **How small every monitor is sent.** Within 4096 pixels a side and
  4096 x 2304 pixels in all (H.264 level 5.2, which every encoder here
  takes), and within the viewer's `display`, keeping the desktop's shape;
  a multiple of 16 wide and 8 high when scaled. One monitor is sent at
  its own size, as before.
- **The list's order and names.** The primary monitor first, then the
  rest left to right and top to bottom, whatever order the system keeps:
  "Monitor 1" is the main one, as KDE Plasma's priorities and Windows' and
  macOS's own lists have it. Monitors that share a model name (or
  differ only by a serial number, or macOS's "(2)") are named by where they
  are among themselves: "(Left)" and "(Right)", "(Left)", "(Center)" and
  "(Right)", "(Top)" and "(Bottom)", or numbered past three. IDs stay the
  system's.
- **Linux, X11.** Each RandR 1.5 monitor (`xrandr --listmonitors`), named
  and identified by its RandR name (an output's, such as `DP-1`, or the
  one `xrandr --setmonitor` gave it), and every monitor as one picture,
  read from the root window in one piece with what lies outside every
  monitor blackened (`all` is true). A server without RandR 1.5 lists one
  monitor, `screen`.
- **Linux, Wayland.** The monitors the owner shared, each a stream of the
  desktop portal, identified by the output's name (`DP-1`, as the portal's
  `mapping_id` and `xdg-output` give it) and named by its description;
  each at its own pixel size, turned as the desktop turned it, placed so
  that monitors touching on the desktop touch in the picture
  (`composite::place`), with the desktop's own places as `arranged` on a
  scaled desktop. The primary is KDE Plasma's output of priority 1 or
  GNOME's primary monitor. More than one gives `all`.
  One shared monitor alone keeps `chosen_on_host`, and is named "Chosen on
  the Computer" with the ID `portal` when the compositor does not say
  which output it is.
- **Windows.** Each DXGI output on the desktop, identified by its device
  name (such as `\\.\DISPLAY1`) and named as Settings names the monitor,
  at its desktop coordinates in physical pixels (turned as Settings turned
  it), the one at the desktop's origin primary; every monitor as one
  picture where there is more than one. A monitor turned to portrait is
  copied by GDI, which Desktop Duplication does not do upright.
- **macOS.** Each active display, identified by its display ID and named
  as System Settings names it. Its size is its own pixels, upright as
  System Settings turned it, placed as on Wayland, so displays of
  different scales sit side by side without a gap or an overlap, with its
  place in points as `arranged`; the main display (the menu bar's) is
  primary; every display as one picture where there is more than one.
- **Linux, the system service.** Each lit screen the kernel shows, read
  from its framebuffer and identified by its connector (`DP-1`). Where the
  desktop put it, how it is turned and which is primary come from the
  owner's desktop while it is theirs (KDE Plasma's or GNOME's own word,
  read by their helper), from the display manager's configuration at a
  sign-in screen, and from the framebuffer on X11; placed in pixels as on
  Wayland, with `arranged`. Where nobody can say, left to right in the
  kernel's order, the first primary.
- **A screen the viewer's size** (`"fitted"`). As many pixels as the
  viewer's `display`, kept within what the encoders take, at the viewer's
  `scale` lowered in quarter steps until the desktop is at least 600 by
  800 points. Where the host's system has no scale per screen (X11,
  Windows) the screen is made smaller by the whole part of the scale
  instead: a viewer of 2880 by 1800 at 200 gets 1440 by 900. On X11 it is
  made through RandR; on Wayland by the desktop (KDE Plasma and GNOME make
  a virtual output for a portal session, Sway and Hyprland a headless
  output); on macOS it is a virtual display, Retina for a `scale` of 150
  or more; on Windows the monitor of a virtual display driver takes a
  mode of that size, and without one `fitted` says why not. A system
  service at the sign-in or lock screen offers none.
- **How a made screen joins** (`join`). *Nobody is using the computer*
  means five minutes without local input (the viewer's own input does not
  count), or a locked session; a system that cannot say counts as in use,
  so nothing moves. On macOS the main display is the one at the desktop's
  origin. On X11 it is the RandR primary output; a server whose only
  screen is the made one has nothing to put it beside. KDE Plasma orders
  its outputs by priority and GNOME marks a primary monitor; Sway and
  Hyprland have no main output, so `join.main` says why not. On Windows
  it is the primary display, in a layout applied and not saved, which a
  watcher process puts back if the host stops.
- **The privacy screen.** On X11 and macOS the host sets its monitors'
  brightness tables to black; on Windows it covers them with windows left
  out of the capture; on Wayland it turns them off, which it can only
  while the picture shows a screen made for the viewer (`privacy.can`
  says so otherwise). A screen made for the viewer is never blanked.

Example (`monitor_messages`):

```text
78000000 {"type":"hello","version":3,"name":"laptop","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"show":{"monitor":"HDMI-1"}}
{"type":"choose_monitor","show":"all"}
{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"HDMI-1","name":"HDMI-1","x":2560,"y":360,"width":1920,"height":1080}],"shown":"all","all":true}
{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"HDMI-1","name":"HDMI-1","x":2560,"y":360,"width":1920,"height":1080}],"shown":"all","all":true,"all_size":[2240,720]}
{"type":"monitors","monitors":[{"id":"portal","name":"Chosen on the Computer","x":0,"y":0,"width":2880,"height":1800}],"shown":{"monitor":"portal"},"chosen_on_host":true}
```

Example (`fitted_screen_and_privacy_messages`): a tablet that asks for a
screen its own size with the host's monitors blanked; the same asked
mid-session; the tablet turned upright; and a host that did both, then
one that can do neither, which sends a black picture and says why.

```text
9d000000 {"type":"hello","version":3,"name":"tablet","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"display":[2420,1668],"scale":200,"show":"fitted","privacy":true}
{"type":"choose_monitor","show":"fitted"}
{"type":"display","width":1668,"height":2420,"scale":200}
{"type":"privacy","on":true}
{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":"fitted","fitted":"yes","privacy":{"on":true,"can":"yes"}}
{"type":"monitors","monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"primary":true}],"shown":"fitted","fitted":{"no":"Windows needs a display driver that is not installed"},"privacy":{"on":false,"can":{"no":"it has no monitor of its own to blank"}},"withheld":"Windows needs a display driver that is not installed"}
{"type":"monitors","monitors":[],"shown":"fitted","fitted":{"no":"it has no screen of its own lit, so an added screen would be its main and only screen"},"withheld":"it has no screen of its own lit, so an added screen would be its main and only screen","only_screen":true}
```

Example (`made_screen_join_messages`): a tablet that remembers wanting its
screen beside the monitors, then asks for it to be the main one, and a
host whose only screen is the made one.

```text
9e000000 {"type":"hello","version":3,"name":"tablet","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"display":[2420,1668],"scale":200,"show":"fitted","join":"beside"}
{"type":"join","how":"main"}
{"type":"monitors","monitors":[],"shown":"fitted","added":{"x":1920,"y":0,"width":1210,"height":834},"fitted":"yes","join":{"now":"main","main":"yes","beside":{"no":"it has no monitor of its own"}}}
```

Example (`showing_messages`): a host at its sign-in screen, then showing
a permission prompt, then the desktop; a host at its sign-in screen
whose shells and files already work; and a desktop the host cannot read.

```text
25000000 {"type":"showing","screen":"sign_in"}
{"type":"showing","screen":"prompt"}
{"type":"showing","screen":"desktop"}
{"type":"showing","screen":"sign_in","shells":true}
{"type":"showing","screen":"desktop","shells":true,"unreadable":"the Screen Recording permission is off"}
```

### 5.7 Guest Messages

One of the owner's devices looks after a computer's guests on the stream
after a fleet exchange with purpose `invite` (section 4.2), for which it
waits for `FleetDone`. Any device the roster admits as a viewer may: such
a device already has the whole computer. The device opens the stream
with a request, and keeps it open for as long as it wants to hear of
changes: the host sends `guests` after each request and, from the first,
whenever an invite changes. A `guests` from the device, with nothing in
it, asks only how the invites stand.

| `type` | Direction | Fields | Meaning |
|---|---|---|---|
| `guest_invite` | Owner's device to host | `ask` bool, `elsewhere` bool (absent means false), `screens` screens (absent means `"main"`) | Make an invite. It has no length: once used, it lasts while its guest is there (section 10.10). `ask` false lets the first device that proves the link in without anyone being asked. `elsewhere` says the guest is elsewhere on the internet: the host asks its router to open the guest port for as long as such an invite lives (section 10.10). `screens` says which of the computer's screens its guest may see (below). The next `guests` carries its number in `made`, or `refused` |
| `guest_answer` | Owner's device to host | `invite` u32, `asker` u32, `let_in` bool | Let the device numbered `asker` among those asking with `invite` in, or turn it away. Turned away, the invite stays open |
| `guest_grant` | Owner's device to host | `invite` u32, `controller` bool (optional), `keyboard_mouse` bool (optional), `screens` screens (optional) | What that invite's guest may do and see from now on, whether or not it is viewing now; a field left out stays as it is. Taking something back stops that guest's next event and lets go of what it held; new `screens` are in force from the next frame. The host answers every viewer with `viewers`, and the guest with `seat` and, for new `screens`, `monitors` |
| `guest_end` | Owner's device to host | `invite` u32 | End the invite now, and its guest's session with it (code 10) |
| `guests` | Host to owner's device; owner's device to host, empty | `invites` array of invites (optional), `made` u32 (optional), `refused` string (optional), `monitors` array of monitor (optional) | Every invite the computer holds. `made` is the number of the invite the request before made; `refused` says, for a person, why the request before was not done. `monitors` is the computer's monitors as it last listed them for its viewers (section 5.6: in screen order, with the names they see), for choosing a guest's `screens`; absent while it has listed none since it started. From the device, with no fields: a request for the list |

An invite, in `guests`:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `invite` | u32 | yes | Its number, which requests name it by |
| `link` | string | yes | The link to hand to the guest (section 10.10) |
| `ends` | u64 | no | When it ends unless something changes, seconds since the Unix epoch: while nobody has used it, when its link stops working; once a guest is let in, 15 minutes after that guest left. Absent while its guest is there: it then has no end but its owner's |
| `ask` | bool | no | Whether someone is asked before a device is let in. Absent means false |
| `guest` | string | no | The name the device it was used by gave itself. Absent while nobody has been let in |
| `here` | bool | no | Whether that guest has the screen open now. Absent means false |
| `unseen` | string | no | Present while its guest is here and sent nothing of the picture, and why: `gone` (the monitor it may see isn't connected), `elsewhere` (the picture shows another monitor, every monitor, or a screen made for an owner's device) or `one_screen` (One Screen is on). What the owner's devices show decides what a guest of one monitor sees, so they say this to the owner |
| `seat` | object | yes | What its guest may do: `{controller, keyboard_mouse}`, each absent meaning false |
| `screens` | screens | no | Which of the computer's screens its guest may see. Absent means `"main"` |
| `asking` | array | no | The devices asking to be let in with it now, each an object: `id` (u32, the host's number for it, which `guest_answer` names as `asker`), `name` (the name it gave itself) and `from` (the address it calls from) |
| `elsewhere` | object | no | For an invite made for someone elsewhere, how the way in from the internet stands. `state` is `asking`; `open`, with `at` (the public address and port, which the link then names first), `by` (`pcp`, `nat_pmp`, `upnp`, `by_hand`, or `direct` for a public IPv6 address nothing was asked about), optionally `also` (a second way in on the other IP version, with its own `at` and `by`, named next) and `no_ipv4` (open on IPv6 alone: why IPv4 is not, one of the `why` values); or `blocked`, with `why` (`no_router`, `not_asked` (this computer asked no router: it has no IPv4 network with one where the guest port is open, or is a stand-in machine), `refused`, `carrier_nat`, `double_nat`, `taken`, `firewall` or `lost`) |

**Screens**, which of the computer's screens a guest may see:
`"main"`, its main monitor alone (the one its system calls primary, or
its only monitor), which the host names as `{"monitor": "<id>"}`
as soon as it knows its monitors, so the guest's screen never moves to
another monitor that becomes main later; a computer with several
monitors and none primary has no main monitor and refuses `"main"`, so a
guess never shows a guest a monitor nobody chose; `"all"`, every screen,
whichever the picture shows; or `{"monitor": "<id>"}`, that monitor alone
(an `id` of section 5.6). What a guest of one monitor is sent is in
section 10.10.

Example (`guest_messages`): making an invite for one monitor, the host's
answer while a device asks with it, letting that device in, giving it the
keyboard and mouse, and showing it the main monitor alone:

```text
3f000000 {"type":"guest_invite","ask":true,"screens":{"monitor":"DP-1"}}
{"type":"guests","invites":[{"invite":305419896,"link":"https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345&name=Family%20PC","ends":1795298845,"ask":true,"seat":{"controller":true},"screens":{"monitor":"DP-1"},"asking":[{"id":2,"name":"Sam (iPhone)","from":"192.168.1.30"}]}],"made":305419896,"monitors":[{"id":"DP-1","name":"Dell U2720Q (Left)","x":0,"y":0,"width":2560,"height":1440,"primary":true},{"id":"DP-2","name":"Dell U2720Q (Right)","x":2560,"y":0,"width":2560,"height":1440}]}
42000000 {"type":"guest_answer","invite":305419896,"asker":2,"let_in":true}
40000000 {"type":"guest_grant","invite":305419896,"keyboard_mouse":false}
3a000000 {"type":"guest_grant","invite":305419896,"screens":"main"}
27000000 {"type":"guest_end","invite":305419896}
```

## 6. Input

Input travels viewer to host on one unidirectional stream that the
viewer opens after `Welcome` and keeps for the session (and, to a host
that takes them, partly as datagrams: section 6.2). The stream is
reliable and ordered, so a key's release never overtakes its press. It
carries events back to back with no framing beyond each event's own
length: one type byte, then its fields.

| Type | Event | Size | Layout after the type byte |
|---|---|---|---|
| 1 | Pointer, absolute | 5 | `x` u16, `y` u16 |
| 2 | Pointer, relative | 5 | `dx` i16, `dy` i16 |
| 3 | Button | 3 | `button` u8, `down` u8 |
| 4 | Wheel | 5 | `dx` i16, `dy` i16 |
| 5 | Key | 4 | `usage` u16, `down` u8 |
| 6 | Text | 3 + `len` | `len` u16, then `len` bytes of UTF-8 |
| 7 | Controller arrived | 5 | `slot` u8, `kind` u8, `caps` u16 (section 6.1) |
| 8 | Controller left | 2 | `slot` u8 |
| 9 | Controller state | 18 | `slot` u8, `buttons` u32, `left_x` i16, `left_y` i16, `right_x` i16, `right_y` i16, `left_trigger` u16, `right_trigger` u16 |
| 10 | Controller buttons | 8 | `slot` u8, `edges` u16, `buttons` u32 (section 6.2) |
| 11 | Motion mark | 13 | `seq` u32, `x` i32, `y` i32 (section 6.2) |

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `type` | 1 to 6, as above |
| 0 | 1 | `type` | Or 7 to 10, game controllers (sections 6.1 and 6.2), or 11, the motion mark (section 6.2) |
| 1 | 2 | `x` | **Type 1.** Position across the video as a fraction: 0 is the left edge of the leftmost pixel, 65535 the right edge |
| 3 | 2 | `y` | **Type 1.** The same, top (0) to bottom (65535) |
| 1 | 2 | `dx` | **Type 2.** Motion right, in host pixels, for games that capture the pointer |
| 3 | 2 | `dy` | **Type 2.** Motion down, in host pixels |
| 1 | 1 | `button` | **Type 3.** 1 left, 2 middle, 3 right, 4 back, 5 forward. A host ignores other numbers |
| 2 | 1 | `down` | **Type 3.** 1 pressed, 0 released (any non-zero is pressed) |
| 1 | 2 | `dx` | **Type 4.** Horizontal scroll in 1/120ths of a wheel notch; positive scrolls right |
| 3 | 2 | `dy` | **Type 4.** Vertical scroll in 1/120ths of a notch; positive scrolls up |
| 1 | 2 | `usage` | **Type 5.** A physical key: a USB HID usage ID from the Keyboard/Keypad page (0x07), such as 0x04 for the key labeled A on a US keyboard and 0xE0 to 0xE7 for the modifiers. The page ends there, so 0xE8 to 0xEB carry the media keys: Play/Pause, Stop, Previous and Next |
| 3 | 1 | `down` | **Type 5.** 1 pressed, 0 released (any non-zero is pressed) |
| 1 | 2 | `len` | **Type 6.** Bytes of text, at most 4096 |
| 3 | `len` | `text` | **Type 6.** UTF-8, typed as-is: from an on-screen keyboard or input method |

- **Pointer positions are fractions of the stream**, so they do not
  depend on either side's resolution or scale. The stream is the monitor
  shown, or the whole desktop when every monitor is (section 5.6), so a
  position lands on that monitor and never on its neighbor. A viewer maps its pointer
  to the video it shows and sends `round(fraction × 65535)`. *Non-normative:*
  this host maps a value back to pixel `min(round(v × size / 65535), size − 1)`
  of its captured screen.
- **Keys are physical and layout-independent**: the host's own keyboard
  layout decides what a key types. Modifiers are ordinary key events with
  their own usages; there is no modifier field. Text that should arrive
  as written (phone keyboards, input methods) uses type 6 instead.
- **Wheel** units follow the Windows convention of 120 per notch; a host
  that scrolls in whole notches carries the remainder to the next event.
- A host must close the session on an unknown type, a text length over
  4096 or text that is not UTF-8: the stream is corrupt, and skipping is
  impossible without knowing an event's length.
- A host releases every key and button still held when the session ends.
  A viewer must not replay input typed while it was disconnected.
- A viewer that finishes or resets its input stream has no more input for
  this session, and is still watching: the host lets go of what it held and
  goes on serving it. Only `Bye` or closing the connection ends a session
  (section 4.5). A host keeps reading the stream for the whole session: a
  viewer takes `STOP_SENDING` on it as the end of the session.
- A host also puts every controller at rest and removes it when the
  session ends (section 6.1).

Example (`input_events`), one event of each type:

```text
01 0080 0040          pointer at x = 0x8000, y = 0x4000 (about the middle, a quarter down)
02 fdff 0500          relative motion dx = -3, dy = 5
03 01 01              left button pressed
04 0000 88ff          wheel dy = -120: one notch down
05 0400 01            key 0x04 (A) pressed
06 0600 68c3a9e29c93  text "hé✓", 6 bytes
```

### 6.1 Game Controllers

A game controller at the viewer plays games on the host. Controllers sit
in numbered **slots**, 0 to 3. Their events are input events (types 7 to
9) on the input stream, and rumble comes back as `rumble` control
messages (section 5.2).

**Negotiation.** A viewer offers controllers in `Hello.gamepads` and must
send no event of types 7 to 10, and no controller state datagram, unless
`Welcome.gamepads` is `on`, and then only for slots below its `slots`. A host sends `rumble` only to a viewer
that said `"rumble": true`, and only for a slot that viewer announced.

**The stream, or datagrams.** Arrivals and departures always travel on
the input stream, which is reliable and ordered. A state is always the
**whole controller**, never a change: whatever is lost, the next state
says everything, and nothing stays pressed because one event went
missing. States travel as datagrams, so a lost one costs only itself,
and each change of the buttons also goes on the stream, numbered
(section 6.2).

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 1 | 1 | `slot` | **Types 7 to 9.** The controller's slot, 0 to 3. A host ignores events for a slot it did not offer, and states for a slot with no controller |
| 2 | 1 | `kind` | **Type 7.** What it is, so a host that can present a matching controller does: 0 generic, 1 Xbox-style, 2 PlayStation-style, 3 Nintendo-style. A host reads any other value as generic |
| 3 | 2 | `caps` | **Type 7.** Capability bits: bit 0, it has rumble motors; bit 1, a gyroscope and accelerometer; bit 2, a touch surface; bit 3, a light a host may set. Other bits are zero; a host ignores those it does not know |
| 2 | 4 | `buttons` | **Type 9.** One bit per button, below |
| 6 | 2 | `left_x` | **Type 9.** Left stick, -32768 to 32767, positive right |
| 8 | 2 | `left_y` | **Type 9.** Left stick, positive down |
| 10 | 2 | `right_x` | **Type 9.** Right stick, positive right |
| 12 | 2 | `right_y` | **Type 9.** Right stick, positive down |
| 14 | 2 | `left_trigger` | **Type 9.** 0 released to 65535 fully pulled |
| 16 | 2 | `right_trigger` | **Type 9.** The same |

Buttons are named by **position**, not label: south is A on an Xbox
controller, cross on a PlayStation one and B on a Nintendo one. The order
is SDL3's `SDL_GamepadButton`.

| Bit | Button | Bit | Button | Bit | Button |
|---|---|---|---|---|---|
| 0 | South (A) | 7 | Left stick press | 14 | D-pad right |
| 1 | East (B) | 8 | Right stick press | 15 | Share, capture or microphone |
| 2 | West (X) | 9 | Left shoulder | 16 | Right paddle 1 |
| 3 | North (Y) | 10 | Right shoulder | 17 | Left paddle 1 |
| 4 | Back (View, Select, Share on PlayStation 4) | 11 | D-pad up | 18 | Right paddle 2 |
| 5 | Guide (Xbox, PS, Home) | 12 | D-pad down | 19 | Left paddle 2 |
| 6 | Start (Menu, Options, +) | 13 | D-pad left | 20 | Touchpad press |

Bits 21 to 31 are zero; a host ignores them.

- **A controller's life.** Arrived, then states, then left. A new arrival
  for an occupied slot replaces the controller there. A controller that
  arrives starts at rest (nothing pressed, sticks centered, triggers
  released) until its first state.
- **When states are sent** (*non-normative*, what every viewer here does,
  `pace_protocol::gamepad::Pacer`): on change, at most one every 4 ms (250
  a second) per controller, the latest at that moment; again every 10 ms
  for 100 ms after a change, so a lost datagram never leaves a stick
  where it was a moment ago; and every 250 ms while any control is away
  from rest. Sticks are sent as read, with no dead zone: the game applies
  its own.
- **A silent viewer.** A host must put a controller back at rest when it
  has been away from rest for 1 s without a state from the viewer
  (*non-normative:* this host checks every 5 ms). The repeats above keep a
  held control held.
- **Letting go.** A viewer sends a state at rest and then left for each
  controller when its window loses the focus or before it closes, and
  arrives again when the focus returns. When a session ends for any
  reason, the host puts every controller at rest and removes it. After a
  reconnect the host knows of no controller: the viewer announces each
  again.
- **Rumble** (section 5.2) is the strength of the two motors and how long
  to run them. A newer `rumble` for a slot replaces the one playing. A
  host that gets a request with no length from a game (one that runs until
  stopped) sends `ms` 65535 and a stop when the game stops it.

*Non-normative:* this host presents a controller as a wired Xbox 360
controller (on Linux through uinput as vendor 045e, product 028e, version
0x0114; on Windows through ViGEmBus), with triggers scaled to that
controller's 0 to 255, unless its owner's `gamepads-as-themselves`
setting (on by default except on Windows) presents it as its `kind`: on
Linux a PlayStation controller as a DualShock 4 and a Nintendo one as a
Switch Pro Controller, on Windows a PlayStation one as a DualShock 4. On
macOS every controller is a DualShock 4, a virtual HID device that macOS
makes only for a program Apple has granted its virtual HID entitlement;
without it the host offers no controllers and says why in
`welcome.gamepads`. Its Linux devices carry the `phys`
string `paceremote/virtual-gamepad` (a controller made through uhid has it
on its HID device); on Windows the host holds named events (in
`Global\`, or its session's `Local\`) for each ViGEmBus controller it
plugs in: `PaceRemote.VirtualController.ViGEm.<serial>` by its serial
number on the bus, and for an Xbox controller
`PaceRemote.VirtualController.XInput.<slot>` by its XInput slot, with
`PaceRemote.VirtualController.XInput.Coming` held while that slot is not
yet known; on macOS each virtual HID device carries the
property `PaceRemoteVirtualController`. By these a viewer on the same
machine recognizes them and does not send them back, while another
program's virtual controller is still taken as the person's.

Example (`gamepad_events`): a controller arrives in slot 0, Xbox-style
with rumble; is held with A and D-pad up down, the left stick fully right
and half up, and the right trigger half pulled; and leaves:

```text
07 00 01 0100                                    arrived: slot 0, Xbox-style, rumble
09 00 01080000 ff7f 00c0 0000 0000 0000 0080     state: buttons 0x801, left (32767, -16384), right trigger 32768
08 00                                            left: slot 0
```

Example (`gamepad_messages`), framed as in section 5.1: the offer, the two
answers and a rumble:

```text
77000000 {"type":"hello","version":3,"name":"laptop","codecs":["h264"],"max_fps":60,"bitrate_kbps":0,"gamepads":{"rumble":true}}
50010000 {"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"on":{"slots":4,"rumble":true}},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}
52010000 {"type":"welcome","version":3,"name":"desk","codec":"h264","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"off":"no access to /dev/uinput"},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}
3c000000 {"type":"rumble","slot":0,"low":65535,"high":16384,"ms":200}
```

### 6.2 Input Datagrams

A lost packet on the input stream holds back everything after it until
QUIC sends it again, about a round trip later. That is right for a key,
which must arrive and in order, and wrong for a stick, whose next sample
makes the late one worthless. So a viewer splits its input:

| As datagrams | On the input stream |
|---|---|
| Each controller's whole state (kind 8) | Keys, mouse buttons, the wheel, text |
| Relative pointer motion, as a running total (kind 7) | Absolute pointer positions |
| Recent input-stream tail repeats (kind 12) | A motion mark before an event that follows motion (type 11) |
| | Controllers arriving and leaving (types 7, 8) |
| | Every change of a controller's buttons (type 10) |

Absolute positions stay on the stream because a click must land where
the pointer was when it was made, and the viewer draws the pointer
itself, so their delay is not what a person sees. A viewer must not send
type 9 states on the stream; a host that gets one anyway takes it as the
whole state. Each datagram carries what came before it, so the next one
that arrives heals any loss before it.

**Controller state datagram**, viewer to host, 36 bytes:

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 8 |
| 1 | 1 | `slot` | The controller's slot, 0 to 3 |
| 2 | 2 | `edges` | How many times its buttons have changed since it arrived, wrapping: the `edges` of the last type 10 event sent for it |
| 4 | 4 | `seq` | One more for each state datagram of this slot, wrapping. Not reset when a controller arrives again in the slot |
| 8 | 16 | `state` | As in type 9 after its `slot`: `buttons`, the four stick axes, the two triggers |
| 24 | 12 | `earlier` | Three u32: the `buttons` after change `edges − 1`, `edges − 2` and `edges − 3`, newest first; 0 for a change before the controller's first |

**Controller buttons**, input type 10 on the stream: `slot` u8, `edges`
u16, `buttons` u32. Sent, besides the state datagram, each time a state
is sent whose `buttons` differ from the one before; `edges` is one more
than the last (1 for the first change after the controller arrived).

**Pointer motion total datagram**, viewer to host, 16 bytes:

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 7 |
| 1 | 1 | `flags` | Zero. Ignored |
| 2 | 2 | reserved | Zero. Ignored |
| 4 | 4 | `seq` | One more for each new total, wrapping; a repeat of the last total keeps its number |
| 8 | 4 | `x` | i32: all the motion right the viewer has sent on this connection, in host pixels, wrapping |
| 12 | 4 | `y` | i32: all the motion down, wrapping |

**Motion mark**, input type 11 on the stream: `seq` u32, `x` i32, `y`
i32, the `seq` and totals of the last kind 7 datagram sent. A viewer
sends one before a button, key or wheel event when it has sent motion
since its last mark, so the event lands where that motion took the
pointer.

**Input-stream tail repeat datagram**, viewer to host, 12 + `len` bytes:

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 12 |
| 1 | 1 | `flags` | Zero. Ignored |
| 2 | 2 | `len` | Bytes of stream tail that follow, 1 to 512 |
| 4 | 8 | `offset` | u64: byte offset of `bytes[0]` in the input stream |
| 12 | `len` | `bytes` | Whole encoded input events from the input stream starting at `offset` |

A viewer keeps the newest bytes of its input stream (512 at most; a
single event larger than that, such as a large text paste, stays on the
stream alone) and repeats them as a kind 12 datagram 3 ms after new
bytes leave, spaced so QUIC does not put the repeat in the same UDP
packet as the stream frame, and again 12 ms after the last of them. An
event rides in every repeat sent until it is 12 ms old, two at least: a
pointer moving on the stream repeats a few of its newest positions each
time, never a quarter second of them. The host merges the
stream's bytes and kind 12 datagrams by byte offset
(`pace_protocol::input::InputMerge`): whichever path brings an event
first has it carried out, the other copy is passed over, and every event
is carried out once, in the stream's order. A host drops a datagram that
starts past what it has carried out (the stream fills the gap), one
whose bytes are not whole events, and one that begins otherwise than the
bytes the stream has brought of the next event.

Example (`input_repeat_datagram`): a left-button press (`03 01 01`) at
stream offset 16:

```text
0c 00 0300 1000000000000000 030101
```

A host must drop a datagram of kinds 7 and 8 whose length is not exactly
16 or 36 bytes, a state for a slot with no controller, and
anything from a viewer it did not offer them to. **Order:** a datagram
whose `seq` is not newer than the newest the host has taken from that
slot (or of motion) is dropped, comparing with wrapping (newer means
ahead by less than 2³¹); it is out of date. **What heals a loss:**

- **Sticks and triggers.** The newest state replaces everything before
  it. The viewer repeats a state for 100 ms after it changes (section
  6.1), so a lost last sample is replaced within about 10 ms and a stick
  let go is seen centered. A host still lets go of a controller after
  1 s with no state at all (section 6.1).
- **Buttons.** A button change must reach the game exactly once and in
  order, so a host counts them: it takes a state's `buttons` from a
  datagram only when the datagram's `edges` is exactly one more than the
  last change it took (or equal to it), and takes type 10 events from the
  stream the same way; a change is taken from whichever path brings it
  first, and its other copy is ignored. A lost press is healed by the
  next repeat a few milliseconds later. A datagram whose `edges`
  is up to four ahead of the last change taken brings the changes it
  skipped from `earlier`, in order, then its own: a quick tap whose press
  and release were both lost is healed by the next datagram, about 10 ms
  later. A datagram more than four ahead moves the sticks only, and its buttons wait until the stream brings the changes
  in order, a round trip late.
- **Relative motion, as totals (kind 7).** A host keeps the newest
  total it has taken (zero, numbered 0, when the session starts) and
  applies the difference from it to each newer total, from a datagram or
  a mark, computed with wrapping. Each difference is cut to 65,536
  pixels on each axis (`MAX_MOTION_TAKE`), so a total chosen to jump
  cannot make a host play out 2^31 pixels of movement. So any datagram
  that arrives brings
  every loss before it, and the pointer ends where the viewer's hand
  did. A reordered or very late datagram is older than one taken and is
  dropped: its motion is already part of the total applied. The viewer
  repeats its last total 15 and 30 ms after motion stops, since the last
  datagram of a movement has none behind it to heal its loss. A mark
  arriving before the datagram it names applies that motion before the
  click; if a datagram sent after the click arrives before the click's
  mark, the click lands after that motion too (it cannot be taken back).

*Non-normative:* this host (`pace_protocol::gamepad::PadMerge`) shows
button changes as they arrive, so a tap keeps the length the viewer gave
it. Changes it learns of together (from one datagram's `earlier`, or the
stream catching up) are spaced: each is shown at least 20 ms before the
same buttons change back, so the tap still reaches a game that reads the
controller once a frame. Its controller thread takes everything that has
arrived before it writes the virtual controller, and wakes when a spaced
change is due. Its input thread sums the relative motion that has
arrived, from datagrams and the stream, into one movement before the
next event that is not motion. A viewer here
(`pace_protocol::input::InputSplitter`) sums relative motion and sends it
before the next event that is not motion; its controllers
(`pace_protocol::gamepad::Pacer`) send a change of the buttons at once and
every change of them, so a press and release shorter than the 4 ms
between stick samples are both sent.

Example (`input_history_and_metered`), framed as in section 5.1: a phone
on a metered link; the host's answer;
the phone's link no longer metered; a motion mark naming total (−3, 5)
of datagram 7 and the left click after it; that total as a datagram; and
a controller datagram (slot 0, change 2, seq 43, at rest) carrying the
press of a tap (A and D-pad up) whose own datagrams were lost:

```text
8c000000 {"type":"hello","version":3,"name":"phone","codecs":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"gamepads":{"rumble":true},"metered":true}
50010000 {"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"on":{"slots":4,"rumble":true}},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}
22000000 {"type":"metered","metered":false}
0b 07000000 fdffffff 05000000                                motion mark: seq 7, total (-3, 5)
03 01 01                                                     left button pressed
07 00 0000 07000000 fdffffff 05000000                        motion total datagram: seq 7, (-3, 5)
08 00 0200 2b000000 00000000 0000 0000 0000 0000 0000 0000 01080000 00000000 00000000
                                                             state datagram: change 2 at rest, change 1 was 0x801
```

Example (`input_datagrams`): a phone whose decoder shows scaled HEVC,
the host's answer, and a button change on the stream (A and D-pad up,
the first change):

```text
90000000 {"type":"hello","version":3,"name":"phone","codecs":["hevc","h264"],"max_fps":60,"bitrate_kbps":0,"gamepads":{"rumble":true},"scaled_hevc":true}
50010000 {"type":"welcome","version":3,"name":"desk","codec":"hevc","chroma":"420","width":1920,"height":1080,"fps":60,"bitrate_kbps":20000,"encoder":"","os":"linux","gamepads":{"on":{"slots":4,"rumble":true}},"monitors":{"monitors":[{"id":"DP-1","name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"primary":true}],"shown":{"monitor":"DP-1"}}}
0a 00 0100 01080000                                          buttons: slot 0, change 1, 0x801
```

### 6.3 Where the Pointer Is

A viewer draws its own pointer where its own mouse or finger is, with the
shape the host sends (section 7.7), so the pointer never waits for the
network; the pointer is not in the picture. That leaves a device that is
only watching with no pointer, and every viewer blind to a mouse moved at
the computer itself. So the host says where its pointer is, in a datagram,
to every viewer that is not the one moving it:

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 9: pointer position |
| 1 | 1 | `flags` | Bit 0: the pointer is in the picture and to be drawn. Clear: it is not (it left the monitor the picture shows) |
| 2 | 2 | `seq` | Counts up by one per datagram to this viewer, wrapping. A viewer drops a datagram that is not newer than the last it took (ahead of it by 1 to 32766, modulo 65536) |
| 4 | 2 | `x` | 0 at the picture's left edge to 65535 at its right, as a viewer's own positions travel (section 6) |
| 6 | 2 | `y` | 0 at its top edge to 65535 at its bottom |

A viewer draws the host's pointer shape at the last position it was
told, from the moment a datagram arrives until it next sends pointer
input of its own; from then its own pointer is the only one, until the
next datagram. A viewer that sent `follow_pointer` (section 5.2) has the
mouse locked and draws only the host's, so it is told even while it moves
the pointer itself.

*Non-normative:* this host reads its pointer's place about sixty times a
second while there is a viewer to tell, sends a datagram only when the
place changed (and once more about 120 ms after it stops, in case the
last was lost), and counts a viewer as the one moving the pointer for
300 ms after its last pointer input. Where a system does not say where
its pointer is (a Wayland desktop shared through the portal; a host
running as a system service), the position sent is the last absolute
position another viewer sent, so viewers still follow each other.

Example (`pointer_datagrams`): the pointer at the middle of the picture's
width and a quarter of its height, and then gone from the picture:

```text
09 01 0201 0080 0040    seq 258, shown, x 32768, y 16384
09 00 0301 0000 0000    seq 259, not in the picture
```

### 6.4 Motion, Touch and Lights

A controller with a gyroscope, an accelerometer, a touch surface or a
light says so in its `caps` when it arrives (section 6.1). The host
answers with `pad_features` for that slot: what it presents to games
there. A viewer turns a controller's sensors on, and sends them, only
for what that message says is true; it stops when the controller leaves
or the session ends. A host that presents neither sends both as false,
or nothing.

**Sensor datagram**, viewer to host, 34 bytes. Whole, like a state: the
next one replaces it.

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 10 |
| 1 | 1 | `slot` | The controller's slot, 0 to 3 |
| 2 | 1 | `flags` | Bit 0: `time_us`, `gyro` and `accel` hold a reading. Bit 1: finger 0 is down. Bit 2: finger 1 is down. Other bits are zero and ignored |
| 3 | 1 | reserved | Zero. Ignored |
| 4 | 4 | `seq` | One more for each sensor datagram of this slot, wrapping. A host drops one that is not newer than the newest it took from that slot, as in section 6.2 |
| 8 | 4 | `time_us` | When the motion was read, on the viewer's clock, in microseconds, wrapping |
| 12 | 6 | `gyro` | Three i16, x, y, z: turning about each axis, in 1/16 of a degree a second |
| 18 | 6 | `accel` | Three i16, x, y, z: acceleration, gravity included, in 1/8192 g |
| 24 | 5 | finger 0 | `id` u8, the same while this finger stays down; `x` u16, 0 at the surface's left edge to 65535 at its right; `y` u16, 0 at its top to 65535 at its bottom |
| 29 | 5 | finger 1 | The same |

**Axes** are those of a controller held in front of you: +x to the right,
+y up, +z toward you. The gyroscope turns about each by the right-hand
rule. At rest and level, `accel` reads about (0, 8192, 0). A host must
drop a datagram of kind 10 that is not exactly 34 bytes, for a slot with
no controller, or for a slot whose `pad_features` said neither.

**When they are sent** (*non-normative*, what every viewer here does,
`pace_protocol::gamepad::SensorPacer`): a finger touching or lifting at
once, and again every 10 ms for 100 ms, so a lost datagram leaves no
finger down; anything else that moved at most every 8 ms (125 a second);
and the latest every 250 ms while motion is on or a finger is down.
Readings within a sensor's noise of the last one sent (3 units of
gyroscope, 16 of accelerometer) count as unchanged, so a controller lying
still costs four datagrams a second.

**A silent viewer.** A host must lift every finger and stop any rotation
when it has heard no sensor datagram for a slot in 1 s while a finger was
down or motion was on. Acceleration stays as it was.

**Lights.** `pad_light` (section 5.2) carries the color a game set. It
holds until the next one. A viewer whose controller has no light (bit 3
of `caps` clear) ignores it.

*Non-normative:* this host presents motion and touch only on a controller
it presents as a PlayStation one (the `gamepads-as-themselves` setting).
On Linux the controller is made through `/dev/uhid`: motion and touch go
in its USB input report, the kernel's `hid-playstation` driver makes the
devices games read, and the rumble and light a game sets come back as its
output report. Without uhid or the driver they are two further uinput
devices, named as that driver names them, with its axes, ranges and
resolutions: one with `INPUT_PROP_ACCELEROMETER` for motion, one multitouch
`BUTTONPAD` for the touchpad, whose press is the wire's touchpad button; a
host then has no way to learn a light a game sets, and sends none. On
Windows they go in the DualShock 4's extended input report through
ViGEmBus, and the rumble and light a game writes come back from it. On
macOS, where it can make controllers at all (section 6.1), they go in the
virtual DualShock 4's input report, and the light a game sets comes back.

Example (`gamepad_sensors_and_lights`), one sensor datagram with motion
and one finger down, then the two messages framed as in section 5.1:

```text
0a 00 03 00  01000000  e8030000  a000 f0ff 0000  0000 0020 0000  01 0080 0040  00 0000 0000
3e000000 {"type":"pad_features","slot":0,"motion":true,"touchpad":true}
3b000000 {"type":"pad_light","slot":0,"red":255,"green":32,"blue":0}
```

## 7. Video

### 7.1 The Video Datagram

Each encoded frame is cut into *data fragments*, followed by *parity
fragments*; each fragment is one datagram with a 36-byte header. The
header describes the whole frame in every fragment, so any fragment that
arrives first tells the receiver how to rebuild it, and the same packets
could ride bare UDP.

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 1: video |
| 1 | 1 | `flags` | Bit 0: this frame is a keyframe. Bit 1: the host made this picture smaller than its full size because the network is slow (section 4.3, "The size can change"); a viewer draws it scaled up to where the full-size picture would be and keeps its window as it was, and follows a new size only in a picture without this bit. Bits 2 and 3: the frame's codec (0 H.264, 1 HEVC, 2 AV1; a datagram with 3 is dropped as malformed). Bit 4: the frame is 4:4:4, else 4:2:0. Bit 5: a *recovery frame* (section 7.5, `recovers_from`). Other bits are zero and ignored |
| 2 | 2 | `stream` | Which of the host's encodes of the screen this frame is of: 0 the main one, 1 a second, smaller one for devices that cannot keep up with it (below). A host with one encode sends only 0 |
| 4 | 4 | `frame` | Frame number: 0 for a session's first frame, one more for each frame, wrapping after 2³²−1 |
| 8 | 2 | `index` | This fragment's index: below `count` a data fragment, from `count` to `count + parity − 1` a parity fragment |
| 10 | 2 | `count` | Data fragments in this frame (k), at least 1 |
| 12 | 4 | `frame_len` | Bytes in the whole encoded frame, at most 16 MiB |
| 16 | 8 | `capture_us` | Host clock when capture of this frame began, Unix microseconds |
| 24 | 4 | `host_us` | Microseconds from `capture_us` until the host began sending the frame: capture, encode and queueing |
| 28 | 2 | `chunk` | Payload bytes in every fragment except the last data fragment |
| 30 | 2 | `parity` | Parity fragments after the data (m) |
| 32 | 4 | `recovers_from` | In a recovery frame (flag bit 5): the first of the frames before it that neither it nor any later frame refers to. Zero in every other frame |
| 36 | rest | `payload` | `chunk` bytes, or for the last data fragment (`index = count − 1`) `frame_len − index × chunk` bytes |

The frame itself is the encoder's output for one picture: for H.264 and
HEVC an access unit in Annex B byte-stream form (NAL units after start
codes), with the parameter sets repeated in every keyframe; for AV1 a
temporal unit of low-overhead OBUs, each with its size, with a sequence
header in every keyframe. A keyframe carries everything a decoder needs to
start from it.

**Streams.** A host may encode the same screen twice (section 4.4) and
send each viewer one of the two, moving it from one to the other as its
link changes. Each encode is a stream: `stream` says which, and each
numbers its frames by itself, so a frame number means nothing across the
two. A host:

- moves a viewer only at a keyframe of the stream it moves it to, in a
  format the viewer offered, and sends it nothing more of the stream it
  left;
- gives that keyframe a `capture_us` later than that of every frame it
  sent the viewer before, and never sends a viewer two frames with the
  same `capture_us`.

A viewer follows one stream at a time, 0 until it is sent another. A
video datagram of another stream whose `capture_us` is later than that of
every frame it has seen of the stream it follows means the host moved it:
it drops what it holds of the old stream, follows the new one, and starts
its chain again at that stream's keyframe (asking for one, section 7.5,
if what arrived first is not one). Any other datagram of a stream it does
not follow is a late one of the stream it left, or a probe (section 7.8),
and is ignored. The picture's size and format may differ between the two
streams, as they may from one keyframe to the next within one, and the
`flags` say so in the same way.

**A change announced.** A decoder that has to start afresh for another
format or size takes tens to hundreds of milliseconds over it. A host that
has an encoder ready for a change it can wait with says so first, with
`upcoming` (section 5.2), and goes on sending the stream as it is. A viewer
whose decoder would have to start afresh opens a second one, gives it
`start` to decode, shows nothing of it, and answers `upcoming_ready`; a
viewer that needs none answers at once. The host makes the change when
every viewer of the stream has answered or a moment has passed (*this
host: 800 ms*), and the keyframe that makes it is the stream's next frame.
The announcement promises nothing: the change may never come, and one the
host cannot wait with (the host's screen itself changed size) comes
unannounced. The keyframe's `flags` and parameter sets are what a viewer
goes by: the decoder opened ahead is the right one when the keyframe's
parameter sets are those of `start`.

Example (`video_second_stream`): a viewer that was sent frame 900 of
stream 0, captured at 1,763,456,789,000,000 µs, and is then moved to
stream 1 at its frame 7, a keyframe captured 16,667 µs later that the
host made smaller. A fragment of stream 0's frame 901 that arrives after
it is not the viewer's anymore:

```text
kind flags stream frame    index count frame_len capture_us       host_us  chunk parity recovers_from payload
01   01    0000   84030000 0000  0100  02000000  402f7cc7da430600 c4090000 0200  0000   00000000      6b30  frame 900, stream 0
01   03    0100   07000000 0000  0100  02000000  5b707cc7da430600 c4090000 0200  0000   00000000      6b31  frame 7, stream 1: followed
01   00    0000   85030000 0000  0100  02000000  412f7cc7da430600 c4090000 0200  0000   00000000      6430  frame 901, stream 0: ignored
```

### 7.2 Fragmenting and Reassembly

A sender:

- picks `chunk` as the largest even number that fits a datagram after the
  header (`max_datagram − 36`, rounded down to even), but no larger than
  the frame itself rounded up to even, and at least 2;
- sets `count = max(1, ceil(frame_len / chunk))`; a frame of 0 bytes is
  one empty data fragment;
- sends the data fragments in index order, then the parity fragments;
- numbers a stream's frames consecutively with no gaps: a receiver reads
  a gap as frames lost whole.

A receiver must drop, as malformed, any video datagram where `count` or
`chunk` is 0, `frame_len` is over 16 MiB, `max(1, ceil(frame_len /
chunk))` is not `count`, `parity` is greater than `count`, `index` is not
below `count + parity`, `parity` is non-zero and `chunk` is odd or the
shape is one the parity code does not support (section 7.3), or the
payload length is not as the table says, or flag bits 0 and 5 are both
set, or a recovery frame's `recovers_from` is after its own `frame`
(allowing for the wrap). It must also drop a fragment whose `count`,
`parity`, `chunk`, `frame_len` or `recovers_from` differ from the first
fragment it kept of the same frame, and duplicates. The frame is whole
when every data fragment is in, or when any `count` of the `count +
parity` fragments are in and the parity code rebuilds the rest. The
frame's bytes are the data fragments' payloads in index order.

Example (`video_keyframe_with_one_parity_fragment`): the 11-byte frame
`Pace Remote` as frame 7, a keyframe, captured at 1,763,456,789,000,000 µs,
sent 2,500 µs later, cut for 40-byte datagrams (so `chunk` = 4) with 15%
parity (so 1 parity fragment):

```text
kind flags stream frame    index count frame_len capture_us       host_us  chunk parity recovers_from payload
01   01    0000   07000000 0000  0300  0b000000  402f7cc7da430600 c4090000 0400  0100   00000000      50616365  "Pace"
01   01    0000   07000000 0100  0300  0b000000  402f7cc7da430600 c4090000 0400  0100   00000000      2052656d  " Rem"
01   01    0000   07000000 0200  0300  0b000000  402f7cc7da430600 c4090000 0400  0100   00000000      6f7465    "ote"
01   01    0000   07000000 0300  0300  0b000000  402f7cc7da430600 c4090000 0400  0100   00000000      1f476308  parity
```

Losing any one of the four datagrams, the frame still comes back whole.

### 7.3 Parity

The parity fragments are a Reed-Solomon erasure code over GF(2¹⁶), the
Leopard construction (Lin, Han and Chung's FFT-based code, as in
Christopher Taylor's Leopard-RS), exactly as the `reed-solomon-simd` crate
version 3.1 computes it with its default rate selection. The `count` data
fragments are the code's original shards, each `chunk` bytes, the last
one padded with zero bytes to `chunk`; the parity fragments are its
recovery shards in order, recovery shard *j* traveling as fragment
`count + j`. Any `count` of the `count + parity` shards rebuild the rest,
with no round trip. A shape is supported when `count` and `parity` are
each between 1 and 65535 and the smaller of the two, rounded up to a
power of two, plus the larger is at most 65536.

**Shards must be even**, so `chunk` is even whenever `parity` is not 0.

**With one parity fragment the code is XOR**: the parity shard is the
byte-wise XOR of the padded data shards, as the example above shows
(`50 61 63 65` ⊕ `20 52 65 6d` ⊕ `6f 74 65 00` = `1f 47 63 08`). The
vectors check this; at the default rate it covers every frame of up to
six data fragments. With more than one parity fragment, an
implementation must reproduce `reed-solomon-simd`'s arithmetic, which
this document does not restate: the second vector pins it.

**How much parity.** *Non-normative:* this host adds `ceil(count × p /
100)` parity fragments, at least 1, for a percentage `p` that is 15 by
default (`pace share now --fec`), and none when `p` is 0. A receiver must
accept any `parity` up to `count`; a host must not send more parity than
data, since receivers drop it as malformed.

**A share of the parity.** A host sending one frame to several viewers
cuts it once: `parity` in the header is what it computed, for the viewer
whose link needs the most. A viewer whose link needs less is sent every
data fragment and only some of the parity fragments. Any `count` of the
fragments that arrive rebuild the frame, so a receiver needs nothing new
for this: parity it was not sent is parity it did not get. *Non-normative:*
this host sends each viewer the last of a frame's parity fragments, as
many as that viewer's own percentage gives, so that the last fragment a
viewer receives is the frame's last (which is how a receiver knows at
once that the rest was lost, section 7.5).

Example (`a_share_of_the_parity_recovers_as_all_of_it_does`): a frame of
ten data fragments cut with four of parity. A viewer sent the last two
of them rebuilds two lost data fragments; one sent only the last, with
two data fragments lost, asks again for one.

Example (`video_frame_with_two_parity_fragments`): the 14-byte frame
`Pace Remote 26` as frame 8 (not a keyframe), captured at
1,763,456,789,016,667 µs, cut for 38-byte datagrams (`chunk` = 2):
seven data fragments and, at 15%, two parity fragments. Each datagram is
the header below with its own `index` (00 to 08), then the payload:

```text
01 00 0000 08000000 {index}00 0700 0e000000 5b707cc7da430600 c4090000 0200 0200 00000000 {payload}

index  0    1    2    3    4    5    6    7 (parity)  8 (parity)
       5061 6365 2052 656d 6f74 6520 3236 2a57        640e
```

Losing data fragments 0 and 5, the two parity fragments rebuild them.

### 7.4 Resend Requests

What parity cannot rebuild, a viewer asks for again in a datagram, not on
the control stream (an ordered stream can wait behind a cursor image or
its own retransmission).

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 2: resend request |
| 1 | 1 | `flags` | Zero |
| 2 | 2 | `stream` | As in the video header |
| 4 | 4 | `frame` | The frame number |
| 8 | 2 | `n` | Fragment indices that follow, at most 256. 0 asks for every data fragment of the frame |
| 10 | 2 × `n` | `index` | Fragment indices, u16 each |

A host ignores a request whose `n` is over 256 or whose length is not
exactly 10 + 2 × `n`. It answers by sending again, unchanged, each
datagram asked for that it still remembers: any index it sent, data or
parity; with `n` = 0, the frame's data fragments. Indices it never sent
are ignored, and a frame it no longer remembers is ignored silently. It
sends resends ahead of the rest of the frame it is sending, since the
viewer holds every later frame until they land.

*Non-normative:* this host remembers the last 64 frames of each stream,
and at most 32 MiB of them (always the newest), once for every viewer: a
resend is the datagram that was sent, to whichever viewer asks. It
answers a viewer only for frames of the stream that viewer is on, sent to
it since it last started at a keyframe (it joined, was moved to the
stream, fell too far behind the others, or its link came back from an
outage): a request for an earlier frame is for one the viewer was never
sent. Its encoder for a request with more
than 256 indices sends only the first 256; the reference viewer never
makes one, asking for the whole frame instead.

Example (`resend_requests`):

```text
02 00 0000 07000000 0100 0100   frame 7, fragment 1
02 00 0000 07000000 0000        frame 7, every data fragment
```

### 7.5 Receiving: Hold-Back, Give-Up and Recovery

These are the reference viewer's rules (`pace_protocol::video::Reassembler`,
shared by the desktop viewer and `pace-client`). They are not required
of a viewer, but a host is built for a viewer that behaves like this.

- **One stream at a time.** A viewer follows the stream the host last
  moved it to (section 7.1), and everything below is about that stream's
  frames. When it is moved, what it holds of the stream it left is
  dropped, nothing of it is asked for again or counted as given up, and
  the new stream starts as a session does: at its keyframe.
- **In order, at once.** Frames go to the decoder strictly in frame
  order, each the moment its last missing data fragment arrives or is
  rebuilt. Without loss nothing is held, and parity that arrives after
  the data is not waited for.
- **Before the first keyframe** nothing is delivered. Every new
  non-keyframe frame seen then is a reason to ask for a keyframe.
- **Noticing a loss.** A frame is incomplete once its sending is over:
  a later frame arrived, or its last parity fragment did (index `count +
  parity − 1`) without enough to rebuild, or nothing more came for it
  for a whole frame interval (1 / `Welcome.fps`), or for twice the
  longest pause between its own fragments so far if that is longer (up
  to one round trip). A large frame on a slow path arrives over many
  frame intervals, paced in bursts, and a pause like the ones it already
  showed is not the end of it. Only pauses before its sending is over
  count: a fragment sent again arrives a round trip after it was asked
  for, which is no pause of the host's. Frames missing whole are known
  from the gap in frame numbers, and are asked for on the stream being
  followed.
- **Asking again.** After noticing, the viewer waits a *reorder window*
  of one eighth of the round-trip time, at least 1 ms (as QUIC's own loss
  detection does, RFC 9002 section 6.1.2), then asks for the missing data
  fragments, lowest index first, but only as many as parity cannot cover:
  `count − (data fragments held + parity fragments held)`. For a frame it
  knows nothing about, or when more than 256 are needed, it asks for the
  whole frame (`n` = 0). A request unanswered after one round trip plus
  the reorder window is made once more.
- **Holding later frames.** Frames after an incomplete one are held, since
  they depend on it. A complete keyframe after it ends the wait at once,
  and so does a complete recovery frame whose `recovers_from` is at or
  before the first frame not yet delivered (below).
- **A decoder that takes no H.264 recovery frame.** A viewer that did not
  say `h264_recovery` in `hello` takes no H.264 recovery frame in place of
  the frames it lacks, here or below: only a keyframe starts its chain
  again. It sends no recovery request flagged resending for an H.264
  stream, since its host would answer it with nothing. HEVC and AV1
  recovery frames it takes as any viewer does.
- **Several frames lost whole.** When the first request round for a loss
  finds at least two frames missing whole (known only from the gap in
  frame numbers: an outage, or a long burst), the viewer also sends one
  recovery request flagged *resending*, from the first frame not yet
  delivered, ahead of that round's resend requests, so that a host that
  will answer it learns so before it starts resending. Sending again
  every frame of an outage over a link that is catching up takes longer
  than one frame that skips them.
- **The present first.** A viewer whose person would rather see the
  present than every frame (a game: here, a picture preset that gives up
  the picture's size before its frame rate) does more where a resend
  takes more than two frame intervals to come (a round trip and its
  reorder window): its first request round for any loss, not only for
  frames lost whole, sends the recovery request flagged *resending*
  ahead of its resend requests, and that round is its only one. A host
  that can make a recovery frame then sends the present in place of the
  frames asked for, about a round trip and a frame after the loss, and
  nothing is shown late; a host that cannot goes on resending, and a
  round that brings nothing ends as giving up does (below), in a
  keyframe. On a shorter path, and for a decoder that takes no recovery
  frame of the stream's codec, nothing changes: a resend is back before
  the picture is seen to stop.
- **Still arriving.** When a request's time is up and pieces of the
  frame arrived since it was made, while its sending may not be over (no
  later frame and not its last fragment arrived), the frame is still
  coming: its rounds start over, from the next time it goes quiet. A
  keyframe of 40 KB takes half a second to cross a 600 kb/s path, longer
  than the two rounds below, and is not given up on while it arrives.
  Once its sending is over, what arrived was sent again: a round that
  brought back part of what it asked for is a round spent, and the next
  asks for the rest when its time is up.
- **Giving up.** When the second request is unanswered after another
  round trip plus reorder window (about two round trips and a frame
  interval after the loss), the viewer drops the frame, everything before
  it, and everything after it up to the next frame it holds that can
  start the chain again: a keyframe, or a recovery frame whose
  `recovers_from` is at or before the first frame not yet delivered.
  With none held, it drops all and sends a recovery request (below) from
  that first frame not yet delivered. It also gives up when more than 64
  frames are held at once, or a frame number jumps more than 64 ahead.
- **A decoder that falls behind** never holds up the rest: datagrams,
  receiver reports, resends and sound go on. It is not a loss, and a
  viewer does not ask for keyframes for it: its receiver reports say how
  far behind it is (section 7.8, `behind_ms`), and a host sends it fewer
  pixels a second. Once a frame has waited half a second for its decoder
  to take it, the viewer skips to the present: it drops that frame and
  what waits behind it, hands its decoder nothing until a frame that
  answers a recovery request from the first frame dropped, and makes that
  request as it would after giving up (below). It skips at most once a
  second, and never at a keyframe.
  *Non-normative:* this viewer keeps up to 16 frames waiting for its
  decoder; a frame with no room is not handed over, and is treated as
  given up on, from that frame. Its Android decoder holds at most four
  frames inside MediaCodec, so the rest wait where the viewer sees them,
  and it starts a decoder again (at a keyframe) only when it took and
  gave nothing for 3 s.
- **Recovery requests.** A viewer that gave up has every frame it needs
  before the first one it did not deliver, and nothing from there on. It
  says so in a datagram, not on the control stream, which can wait behind
  a retransmission:

  | Offset | Size | Name | Meaning |
  |---|---|---|---|
  | 0 | 1 | `kind` | 11: recovery request |
  | 1 | 1 | `flags` | Bit 0: *resending*: the viewer is still asking for the frames again, so the host answers only with a recovery frame, and with nothing when it cannot make one. Other bits zero |
  | 2 | 2 | `stream` | As in the video header |
  | 4 | 4 | `from` | The first frame the viewer has nothing of |

  A host ignores a request that is not exactly 8 bytes. Until a frame
  that answers it arrives, the viewer sends the request again every
  quarter of a round trip, and at least 10 ms apart, so that the first
  copy across a link that comes back is how the host learns of the loss.
  After a second without an answer it also sends `request_keyframe`, in
  case the host never answers. A request flagged resending is sent once.
- **What answers a request.** Any frame of the stream numbered `from` or
  later that is a keyframe, or a recovery frame whose `recovers_from` is
  `from` or earlier: such a frame refers to no frame from `recovers_from`
  on, nor does any frame after it, so the viewer decodes on from it with
  the pictures it has. It starts the chain again even before it is whole,
  as a keyframe does. A recovery frame with a later `recovers_from`
  answered another viewer of the same stream, which lost less, and is
  not taken. Without loss, a recovery frame is an ordinary frame,
  delivered in its turn.
- **The host's answer.** A host answers a recovery request with a
  recovery frame for every viewer that asked, skipping from the earliest
  `from` asked for, or, for a request not flagged resending, with a
  keyframe when its encoder cannot. As with keyframes, a copy of a
  request that an answer on its way already covers is let go: a frame
  answering it is queued for the viewer, or was sent less than one and a
  half round trips (and 50 ms) ago. While an answer is on its way, the
  host does not resend the frames it skips. A request from before the
  frames the host sent the viewer since it last started at a keyframe is
  answered with a keyframe. So is an H.264 request from a viewer that did
  not say `h264_recovery`, and one of those flagged resending is not
  answered at all.
  *Non-normative:* from the moment this host takes a request its encoder
  is expected to answer with a recovery frame (it made one the last time
  it was asked) until that answer is queued for the viewer, it sends the
  viewer nothing the answer skips: frames waiting for that viewer are
  dropped, the frame being sent stops part way, later frames other than
  the answer are not queued, and resends of skipped frames are not sent.
  Sent, they would cross ahead of the answer only to be skipped. If the
  encoder cannot answer after all, and the request was flagged
  resending, resends go again from the viewer's next request round. It
  also makes a recovery frame unasked, in the same way, when its link
  comes back from a quiet spell (nothing acknowledged for a round trip
  and a quarter and 35 ms, then 30 ms more; hearing the viewer after
  150 ms of silence ends the quiet at once, and the capture, which waits
  through it, makes this frame first): it skips from the frame
  that was being sent a round trip before the last acknowledgment ahead
  of the spell, so a viewer that lost nothing whole, and has nothing to
  ask, gets the present instead of what waited through the outage. The
  frames it then drops are among those the recovery frame skips, so the
  viewer takes it as it takes any answer (above). It does neither for a
  viewer sent H.264 that did not say `h264_recovery`.
  *Non-normative:* an H.264 recovery frame skips `frame_num`s, so this
  host's H.264 SPS allows gaps in them (`gaps_in_frame_num_value_allowed_flag`),
  says no picture is reordered (`bitstream_restriction_flag` with
  `max_num_reorder_frames` 0; FFmpeg's decoder otherwise reads the jump in
  picture order as reordering and holds every later picture back a frame),
  and NVENC's has a level whose decoded picture buffer holds its 16
  reference frames (5.1 at 1080p), at most 5.2.
  *Non-normative:* this host's encoders, and what they need of a
  viewer's receiver reports (section 7.8, `decoded`):

  | Encoder | Codec | How it recovers |
  |---|---|---|
  | NVENC (Linux, Windows) | H.264, HEVC, AV1 | Invalidates the lost frames (`nvEncInvalidateRefFrames`) and refers back to an older one, from 16 reference frames kept (HEVC: 14, AV1: 8) while predicting from one, as before. A loss more than 15 frames back (HEVC: 13, AV1: 7) costs a keyframe |
  | VideoToolbox (macOS) | H.264, HEVC | Refers to a long-term reference every viewer has said it decoded (`decoded`, acknowledged to the encoder) |
  | OpenH264 | H.264 | Marks a long-term reference about every quarter of a second, is told which every viewer decoded (`decoded`), and refers back to one of those (`ENCODER_LTR_RECOVERY_REQUEST`); the host reads its slice headers for which frames it marked and which one a recovery frame refers to |
  | VA-API, AMF, Media Foundation | All | A keyframe |
- **Late and stray datagrams.** Fragments of frames already delivered or
  given up on, and datagrams that fail section 7.2's checks, are ignored.
  The session survives garbage, since QUIC authenticates every datagram.
- **Keyframe requests** are limited to one every 250 ms, since a keyframe
  is many times a normal frame's size. A viewer asks before its first
  keyframe and when its decoder fails on a frame or starts again, never
  because it is behind. A host answers `request_keyframe` with a
  keyframe as soon as it can, unless one is already on its way: encoded
  and not yet sent, or sent less than one and a half round trips (and
  50 ms) ago. Such a request was made before the viewer could have that
  keyframe, and on a slow path, where a keyframe takes longer to arrive
  than the viewer waits between requests, answering each one would fill
  the path with keyframes that are each lost behind the next. A viewer
  whose keyframe went missing keeps asking, and the first request after
  that time is answered.

Example (`video_recovery`): a viewer decoded frames 10 and 11 of an
HEVC stream and gave up on frame 12. It asks from frame 12 on (first
line; the second is the same request sent early, beside resends); the
host answers with frame 20, a recovery frame (flags `24`: bit 5, HEVC)
that skips from frame 12, and the viewer decodes on from it:

```text
0b 00 0000 0c000000   recovery request: stream 0, nothing from frame 12 on
0b 01 0000 0c000000   the same, flagged resending

kind flags stream frame    index count frame_len capture_us       host_us  chunk parity recovers_from payload
01   24    0000   14000000 0000  0100  02000000  4bba7ec7da430600 c4090000 0200  0000   0c000000      7231
```

### 7.6 Timing Fields

`capture_us` is the host's clock when it began capturing the frame, and
`host_us` how long the frame took to start leaving. A viewer that knows
the host's clock offset (section 5.2) can compute a frame's age on its own
clock and so measure the whole path from capture to display; sound frames
are stamped on the same clock (section 8), so a viewer can line the two
up. Neither field drives decoding.

### 7.7 Cursor Shapes

The host sends the pointer's shape on the control stream (`cursor`,
section 5.2) whenever it changes, and the viewer shows it as its own
pointer, so the pointer moves with no network delay and still looks like
the remote one. `rgba` is `width × height` pixels, rows top to bottom,
four bytes each: straight (not premultiplied) red, green, blue, alpha.
`hot_x`, `hot_y` is the pixel that sits on the pointer's position. The
shape follows the host's pointer on whichever monitor it is, shown or
not (section 5.6). A
host must not send a side over 256 pixels, and sends one image with one
hot spot: the hot spot belongs to the image, not to where the pointer is.
A viewer must ignore a shape whose sides are not 1 to 256 or whose `rgba`
is not exactly `4 × width × height` bytes, moves a hot spot outside the
image to its nearest edge, and draws an image whose pixels equal the
previous shape's with the previous hot spot (`SteadyCursor` in
`pace-protocol`). The pointer's position
travels separately (section 6.3).

### 7.8 Receiver Reports

About every 100 ms a viewer tells the host what video reached it, in a
datagram of its own. A host cannot learn these things by itself, and
steers its rate by them:

- **The delay in one direction.** A round trip cannot tell a queue on the
  way to the viewer from one on the way back (a file the viewer is
  sending), and only the first slows the video.
- **How fast each frame's own datagrams arrived** (a *train*): the rate
  of the path itself, read off the video with no extra traffic.
- **That the viewer is there**, including through a silence: the first
  report across a link that just came back is how a host learns of it.
- **What it decoded:** an encoder that recovers from a loss by referring
  back to a frame every viewer has (section 7.5) learns which from here.
- **Whether its decoder keeps up:** a decoder slower than the stream
  (software decoding on a busy computer, an old or throttled phone) is no
  fault of the path, and only the viewer sees it.

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 4: receiver report |
| 1 | 1 | `flags` | Bit 0: `decoded` holds a frame. Other bits zero |
| 2 | 2 | `stream` | The stream `decoded` is of |
| 4 | 4 | `seq` | One more for each report, wrapping |
| 8 | 4 | `interval_us` | Microseconds the report covers, since the one before |
| 12 | 4 | `bytes` | Video datagram bytes received in it, headers and parity included |
| 16 | 4 | `packets` | Video datagrams received in it |
| 20 | 2 | `samples` | Frames whose first datagram arrived in it |
| 22 | 2 | `train` | How fast frames' own datagrams arrived, in units of 16 kbit/s (below). 0: unknown |
| 24 | 8 | `delay_us` | i64: the smallest, over those frames, of the first datagram's arrival on the viewer's clock less `capture_us + host_us` from its header (Unix microseconds). Meaningless when `samples` is 0 |
| 32 | 4 | `decoded` | The newest frame the viewer's decoder took: it has every frame it needs up to this one. A frame delivered and then skipped (the decoder waits for a keyframe, or refused it) is not named. With flag bit 0 clear (nothing decoded yet), zero |
| 36 | 2 | `finished` | Frames the decoder finished in the interval: their pictures shown, or passed over for a later one |
| 38 | 2 | `behind_ms` | How long, as the report is taken, frames have waited for the decoder past what it holds (below), in milliseconds, 65535 for longer. 0 while it keeps up |

A host must ignore a report whose length is not exactly 40 bytes, and
must take one that covers more or less than 100 ms like any other.

**The viewer's side.**

- **From `Hello` on.** A viewer reads datagrams and reports from the
  moment it has sent `Hello`, not only once `Welcome` came: a host may
  probe the path while it opens the picture (below).
- **When.** One report about every 100 ms (this implementation's timer
  fires every 100 ms and a report goes when at least 90 ms have passed
  since the last, so a timer a moment early does not make every third
  report cover 200 ms). `interval_us` is the time actually covered, so
  rates stay exact. Reports keep coming when nothing arrives (`samples`
  0, `bytes` 0), so a host can tell a still screen from a broken link.
- **Which datagram is a delay sample.** The first one seen of a frame
  numbered above every frame seen before, and never one with a
  `capture_us` of 0 (a probe). Later fragments of a frame also
  carry the time the frame took to leave, and resends are late on
  purpose. `delay_us` is the smallest sample of the interval: a frame a
  radio held back does not read as a queue when the frames beside it came
  on time.
- **The clocks need not agree.** `delay_us` carries the offset between
  the two clocks; a host reads only how it changes, against the smallest
  it saw in the last few seconds.
- **A train.** For the newest frame, a viewer notes when its first
  datagram arrived, when each later one did, and the bytes of the later
  ones (the whole datagram: header, data or parity). When a datagram of a
  frame numbered above it arrives, the train is over. It gives a reading
  if at least 4 of its datagrams arrived:

  ```text
  reading, kbit/s = bytes after the first datagram × 8000
                    ÷ microseconds from the first arrival to the last
  ```

  with a span of less than a microsecond counted as one (datagrams read
  in a single batch arrive "at once": at least as fast as the field can
  say). Datagrams of older frames (resends, late copies, probes) belong
  to no train and stretch none, with one exception: datagrams with a
  `capture_us` of 0 and a `count` of 4 or more, the *start probe* and the
  *bursts* later on, make a train of their own, which ends at its last
  data fragment (`index` one less than `count`), and a viewer sends a
  report at once when one ends. Once the session has shown a frame that
  report's `train` is the burst's alone. One whose end is lost is dropped
  after 100 ms (before the first frame, the next report takes what it has
  shown). Viewers up to 0.1.6 read only the start probe. A viewer the host moved to its other
  stream (section 7.1) reports on that one from the keyframe it was moved
  at: frames are "newer" and "older" within the stream it follows, and
  datagrams of the stream it left are counted in `bytes` and `packets`
  and sample nothing. `train` is the **median** of the readings
  of the trains that ended in the interval (the lower of the middle two;
  at most 16 are kept), divided by 16 and rounded up, 65535 for anything
  faster, and 0 when no train gave a reading. The median, so that one
  frame read late in a batch (too fast) or held by a radio (too slow)
  does not decide the report.
- **How the decoder keeps up.** A frame handed toward the decoder (queued
  for it, or inside it) waits until the decoder finishes it or a later
  frame: decoders work in order, so a picture shown finishes every frame
  before it, and one a decoder did not take, or the viewer dropped, waits
  no more. A decoder may hold up to two frames until later ones come
  (Android's software H.264 decoder does), and on a still screen the last
  frame waits for the next, which is no decoder behind: `behind_ms` is the
  time since the third-oldest waiting frame arrived, and 0 while two or
  fewer wait. `finished` counts what was finished in the interval. Empty
  reports carry 0 in both.
- **Empty reports in a silence.** While a viewer hears nothing from its
  host at all (nothing it sent has been acknowledged for 300 ms, though
  its reports go ten times a second), it should send an empty report
  (`bytes`, `packets`, `samples` and `train` 0, `interval_us` the time
  since its last report of either kind) every 10 ms, for up to 10 s, and
  stop with the first datagram it receives: the regular report covers
  what arrives. The first empty report to cross tells the host the link
  is back, half a round trip sooner than an acknowledgment of anything
  the host sent could. A host learns nothing else from an empty report.
  They cost a viewer about 8 kB a second while they last.

**The host's side.**

- **Stamp frames as section 7.6 says:** `capture_us + host_us` is the
  moment the frame's first datagram was handed to the network, which is
  what `delay_us` is measured from.
- **Send a frame's datagrams as one burst,** back to back or paced at no
  less than twice the stream's average rate. This is what makes a train a
  measurement: a path slower than the burst spreads the datagrams, and
  they arrive at the path's own rate, whatever the stream's average is. A
  host that paces a frame evenly over its frame interval gets its own
  rate read back to it. (A burst of one frame does not build a queue: on
  a path that carries the stream at all, a frame has left the path before
  the next one comes.) **But not all of a large frame back to back:** a
  path can carry far more than the stream and still hold only a few dozen
  packets, and it drops the rest of a frame that arrives at once.
  *Non-normative:* this host lets at most 16 KiB of a frame (thirteen
  datagrams) leave at once and paces the rest at eight times its target,
  or at twice the target while the path is the limit or loses more than
  1% of what it is sent; resends are paced with the frames.
- **Read a train for what it is.** A reading far above the stream's rate
  says only that the path carries at least that. Readings that agree with
  each other, report after report, and sit near the stream's rate are the
  path's rate: a link at its limit reads the same to within a percent or
  two every tenth of a second. Readings that scatter decide nothing:
  jitter stretches and squeezes trains, a radio that stalls releases a
  frame at once, a viewer busy elsewhere reads a frame in one batch, and
  a limiter that lets bursts through (a token bucket with a deep bucket)
  never spreads a train at all. A host must keep another signal (the
  delay, loss) for those paths, and a frame of fewer than 4 datagrams
  (typing, a pointer) gives no reading.
- **In a silence, keep something crossing.** A host that sends nothing
  while nothing is acknowledged learns of the link's return only from the
  viewer. This implementation lets a small datagram out every 10 ms
  (section 2), and takes the first acknowledgment or the first report
  heard as the link's return: it then sends the screen as it is now, as a
  keyframe, and nothing that waited (which the viewer could only show
  late), and no longer answers resend requests for frames sent before.

*Non-normative:* what this host does with the reports (`pace-host`'s
`rate` and `steer` modules; `docs/architecture.md`, "Loss, Pacing and
Rate Control", has the reasons and the measurements). It owns one number,
the target for everything the session sends, and every 100 ms it takes
the reports, QUIC's round trip and lost packets, and what it sent.

- **The queue** in front of the viewer is `delay_us` over its 10-second
  minimum. The target is lowered so that what the host sends (the
  target, and what parity, headers and an encoder past its bitrate add
  to it) is 0.85 times what the viewer received
  (or what the trains agree the path carries, if more) when the queue
  passes 40 ms twice running (three times while the screen
  sends well under the target; 20 ms, or two packets' time
  on a very slow path, at a limit the path has shown twice or one the
  trains show), or passes
  15 ms while growing by more than 60 ms a second, or when over a fifth
  of the packets sent since the last report are lost; further (down to
  half) when a long queue has to drain. Nothing is cut while nothing has
  been acknowledged for longer than a live path leaves it (an outage
  beginning): the report then stopped short. A cut that changed nothing
  that was sent is undone when the queue clears.
- **Climbing.** With the queue under 12 ms: at the start of a session
  sixteenfold a second while the queue is under 5 ms (doubling a second
  above it), no further than 1.5 times what the viewer last received
  while the screen uses the target; later, quickly back to 0.8 times the
  last limit, by 5% of it a second near it, and by 10% a second rising to
  50% the longer the path stays clear.
- **Proof.** The target never exceeds 1.5 times the most the viewer has
  received in one report over the last two minutes, so a screen that has
  sent little (an idle desktop) waits near what it used, or at a limit
  the path has shown, and its first busy frames cannot burst past what
  the path has shown it carries. Only reports from the first video on
  count, and the bound holds from 200 ms after it: before, the viewer
  has received only the start probe.
- **Trains.** When the last three `train` readings, none older than a
  second, are within 1.3 times of each other and under 1.5 times the
  target, they are the path's rate: the host takes their median as the
  path's limit and holds what it sends under it, without climbing past
  it to find it again, and after a cut there returns to that as soon as
  the queue is gone. It holds 0.85 of the limit, and climbs 0.02 a
  second toward 0.93 while the reported queue stays under 5 ms, nothing
  is lost and the last readings are within 1.15 times of each other; a
  queue or a loss takes it straight back to 0.85. (The reserve is for a
  frame larger than the rest, and for a viewer that reads its datagrams
  late, whose trains read fast, which shows as a queue.) A climb at the start never
  passes 0.85 of the newest reading, so a path slower than the starting rate is found from
  the first keyframe. Three readings in a row of 1.25 times the limit or
  more, whether the trains or a cut found it, mean the path got faster:
  the limit is forgotten and the target climbs as at the start. If the
  cut that follows finds the old limit again within 5 s, the readings
  were wrong, and no limit is released on their word for a minute.
- **Probes.** While the screen sends less than half the target and the
  path is clear, 200 ms of datagrams at the proof's bound, every second
  or so, each proving the path carries half again as much, until the cap;
  two in a row that get less than 70% of their rate through mark the
  path's limit. A probe is video datagrams of a frame of the stream the
  viewer is on, numbered 2³⁰ behind the newest, with a `capture_us` of 0:
  a receiver takes no datagram with no capture time as part of a frame,
  section 7.1's rule never takes it for a move to another stream, and its
  reports count it, so no viewer needs to know about probes.
- **Bursts.** A train is as fine as the radio lets it be: a light
  screen's frame at 120 a second is five datagrams, and a few milliseconds
  between two of them read as 5 to 10 Mb/s on a path that carries
  hundreds. So a train's reading is taken as the path's rate only where it
  is under 1.3 times what the host is sending, or where a burst agrees
  with it: what 40 ms at the rate in question fill (8 to 32 datagrams, as
  a frame's are, of the probes' frame number), sent at once, whose reading
  stands for 30 s. A burst also asks whether a limit still stands: a
  second after it was found, then after 2 s, 4 s and so on up to 32, and
  two readings of 1.25 times the limit let go of it; not while the stream
  fills what its trains read, which measure the path themselves. And one
  asks for more where the proof holds the target (below 1.5 times what the
  viewer received): a screen that uses more than half its target gets no
  probe, and would stay there. Its reading, times 0.85 and at most four
  times the target, counts as proven; one under 1.25 times the target is
  not asked again for a second, then two, and so on. A viewer that never
  answers one, or whose link is metered, is not asked: on a light screen
  the limit is let go of after 4 s, then 8, and so on.
- **The start probe.** For a device it knows nothing of the path to (no
  session of its in the last five minutes) and whose link is not
  metered, while the picture opens: one frame's worth of such datagrams,
  as many as 50 ms at the start rate fill (4 Mb/s: about 20), numbered
  2³⁰ behind frame 0 and sent as one burst, as a frame's are, with the
  connection's congestion window already sized for the start rate. A
  picture being opened for the device waits for the report of its train
  up to 250 ms after the probe began. A reading under 0.75 of the start rate
  is the path's own: the session starts at 0.85 of it, as at a limit the
  trains show, and so does its first keyframe, instead of at a rate the
  path has to queue. A higher reading changes nothing.
- **Silence.** Without reports for a second it holds the target (an
  outage, not a slow path), and afterwards relearns the path's delay and
  forgets what it had proven and the limit it had found; the first
  reports after, which hold only the datagrams of section 2's probing,
  prove nothing either way. A report that covers no interval (the one
  sent at once for the start probe, the empty ones of a silence) says
  the viewer is there and is not read as a rate.
- **A viewer that does not report.** One that has sent no report half a
  second into a session is steered by QUIC's round trip over its own
  10-second minimum, in place of the delay, and climbs at the start by
  doubling a second. So is one whose reports stopped two seconds ago
  while it went on acknowledging what it was sent (in ten of the
  controller's ticks since): its link carries, so that is no outage. The
  next report is read as the first after an outage.
- **A decoder behind.** Over the reports of the last two seconds (at
  least a second and a half of them), when half or more say `behind_ms`
  of 150 or more and the decoder finished some frames but fewer than nine
  in ten of those that arrived (`samples`), what it finished a second, at
  the size this host sends that viewer, is what it shows: the most pixels
  a second it is sent from then on, 0.8 of that so what waits drains. A
  pause that catches up finishes as many as arrived, and is not counted;
  nor are a stream's first three frames, which say how fast a decoder
  starts (a viewer moved to the other stream starts one). The ladder
  below keeps the size of the first rung from the one in use whose frames
  fit, and as many frames a second as fit at it (at least 2), with no more
  than 0.2 bits a pixel; `rate.decoder` says so to the viewer. It is
  measured again 2 s after each change and only ever lowered by that;
  once 6 s have passed with nothing lowered, twice as much is tried; a
  try that is lowered again within 10 s doubles the wait, up to a minute,
  and one that holds brings it back to 6 s. With a second encode to be had, a device whose decoder has a
  limit rides the low rung while another device's decoder keeps up with
  the main one (`docs/architecture.md`, "Several Viewers of One
  Computer").
- **Spending the target:** sound, then parity (the host's setting, 15%;
  10% on a path that is the limit and has lost nothing for 3 s, back at
  the first loss; half while a queue is being cut; 5% and three times
  the loss above 1% of it), then video, and the frame
  rate halves (60, 30, 15) when a frame would get fewer than 0.015 bits
  per pixel, coming back at 0.022; not while the target is held near what
  an idle screen uses. A session that starts at a measured rate (the
  start probe's reading, or the device's last session) starts at the frame
  rate that rate affords.

Example (`receiver_report`): report 7, covering 100,250 µs, 26,000 bytes
in 23 datagrams, 6 frames sampled, their datagrams arriving at
4752 kbit/s (297 units), smallest delay −1,234,567 µs, frame 1201 of
stream 0 the newest decoded, 4 frames finished and the decoder not
behind:

```text
04 01 0000 07000000 9a870100 90650000 17000000 0600 2901 7929edffffffffff b1040000 0400 0000
```

## 8. Audio

When the viewer asked for sound and `Welcome.audio` is `"on"`, the host
sends what its speakers play as Opus, one frame per datagram, each also
carrying the frame before it.

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `kind` | 3: audio |
| 1 | 1 | `flags` | Zero. Ignored |
| 2 | 2 | `frame_samples` | Samples per channel in every frame; 240 is 5 ms, the host's default |
| 4 | 4 | `seq` | The frame's number, one more for each frame sent, wrapping |
| 8 | 8 | `capture_us` | Host clock when the first sample this frame decodes to was captured, Unix microseconds, on the video's clock. It allows for the encoder's lookahead |
| 16 | 2 | `len` | Bytes of this frame's Opus packet, at least 1 |
| 18 | 2 | `prev_len` | Bytes of the previous frame's (`seq − 1`) Opus packet; 0 when it is not carried |
| 20 | `len` | `frame` | This frame's Opus packet |
| 20 + `len` | `prev_len` | `prev` | The previous frame's Opus packet |

- **Codec.** Always Opus (RFC 6716), 48 kHz, stereo, interleaved left
  then right. *Non-normative:* this host encodes at 192 kb/s by default,
  in the "audio" application mode, with in-band FEC enabled and a 5%
  expected loss.
- **The redundancy copy.** A sender carries the previous frame unless the
  two would not fit one datagram, or nothing was playing before this
  frame. The previous frame's capture time is `capture_us` less one frame.
- **Gaps.** A host sends nothing while nothing plays, and `seq` does not
  advance during the silence; the first frame after it carries no copy.
- **No resends.** Audio is never asked for again; it would arrive too
  late to play.
- A receiver must drop a datagram whose `frame_samples` or `len` is 0,
  or whose length is not exactly 20 + `len` + `prev_len`.

**What a receiver does with loss** (*non-normative*, the reference
player in `pace-sound`): it files frames by `seq` (extended past 32
bits), plays them in order through a small adaptive buffer, and never
waits for a missing one. The buffer starts at the spread in travel time
of a session's first 100 ms of frames plus 5 ms, at least 10 ms. A frame missing while a later one is here is
rebuilt from the copy the next datagram carries, or from Opus's in-band
FEC in the next frame, or concealed by Opus. A frame missing with nothing
after it is concealed for one frame, and the buffer grows; after 100 ms
of nothing, playback stops and starts afresh when sound returns.

**A viewer's microphone.** Once the host has answered `microphone` with
`microphone_state` `on` true (section 5.2), the viewer sends its
microphone the other way in the same datagram, under the same rules:
`capture_us` is on the viewer's own clock, and the frames are mono Opus
at 48 kHz, which a stereo decoder plays to both channels. The host plays
them into a microphone of its own, and drops audio datagrams from a
viewer it is not taking a microphone from. *Non-normative:* this viewer
sends frames of 480 samples (10 ms) at 48 kb/s, in Opus's VoIP mode with
in-band FEC, each carrying the frame before it.

Example (`audio_datagram`): frame 41 of 240 samples, captured at
1,763,456,789,000,000 µs, a 3-byte packet carrying a 2-byte previous one:

```text
03 00 f000 29000000 402f7cc7da430600 0300 0200 fc0102 fcaa
```

## 9. Sharing

Clipboard and files travel on streams of their own, never on the control
stream. Every message is framed as in section 5.1 (length and JSON, at
most 64 KiB), tagged by `type`; raw bytes follow the messages that
announce them.

| `type` | Direction | Fields | Meaning |
|---|---|---|---|
| `hello` | Viewer to host | `clipboard` bool | First message of the sharing channel, and again on it when the viewer's clipboard switch changes. False: this device neither offers its clipboard nor takes the host's |
| `allowed` | Host to viewer | `clipboard` bool, `files` bool | What this host takes, and again when its clipboard setting changes during the session. Either can be off (the `clipboard` and `file-drop` settings) |
| `clipboard_offer` | Either, on the channel | `serial` u64, `items` array of `{"kind", "size"}` | The sender's clipboard changed and now holds these items |
| `clipboard_fetch` | First message of a fetch stream | `serial` u64, `kinds` array | Send these kinds of offer `serial` |
| `clipboard_data` | Answer on a fetch stream | `kind`, `size` u64 | `size` raw bytes of this kind follow |
| `clipboard_gone` | Answer on a fetch stream | none | That offer is no longer the clipboard's content, or sharing it is not allowed |
| `clipboard_set` | Host to viewer, on the channel | `serial` u64, `in_place` bool | The viewer's offer `serial` is on the host's clipboard (`in_place`), or could not be put there. A paste pressed for the viewer waits for this. After a true, a false says a paste could not fetch what the host had claimed |
| `clipboard_not_carried` | Either, on the channel | `why` (`too_large` with `kind` and `size` u64, 0 when only known to be over the limit; `too_many_pixels` with `width` and `height` u32; `not_png`), `alone` bool | The sender's clipboard changed and this was not carried (an offer before it carries the rest, if any). `alone`: nothing of the copy was carried |
| `file` | First message of a file stream | `name` string, `size` u64, `folder` array of strings (absent: none) | `size` raw bytes of a file follow. `folder`: the folders it is in, the outermost first, when it came with a dropped folder |
| `folder` | First message of a stream | `folder` array of strings | Make this folder of a dropped folder, one with no file to carry it there. Answered as a file is |
| `file_saved` | Host to viewer, on the file stream | `name` string | Saved, under this name |
| `file_refused` | Host to viewer, on the file stream | `reason` string | Not saved, and why, for the user. Nothing of it is left on the host. Also the answer to a `drag_fetch` the host will not serve |
| `drag_ask` | Viewer to host, on the channel | `serial` u64 | A button is held and the pointer left the picture: what is being dragged on the host's desktop? |
| `drag_offer` | Host to viewer, on the channel | `serial` u64, `items` array of `{"name", "size", "folder"}`, `gap` (absent, `wayland`, `off` or `no_desktop`) | The answer to `drag_ask`: at most 200 files and folders. Empty when nothing is being dragged; `gap` then says when the host has no way to tell |
| `drag_fetch` | First message of a stream, viewer to host | `serial` u64, `index` u32 | Send this item of that offer, as `file` and `folder` messages, and finish |

A clipboard `kind` is `text` (UTF-8) or `png` (a PNG image).

### 9.1 The Sharing Channel

After `Welcome`, the viewer opens a bidirectional stream and sends
`hello`. The host answers `allowed`, and from then on either side sends
`clipboard_offer` on it whenever its clipboard changes. Until the host
answers, a viewer must take it as "allows nothing".

Either side says its part again on the channel when it changes during
the session: the viewer a new `hello` when its own clipboard switch
changes, the host a new `allowed` when its `clipboard` setting does. A
host offers its clipboard only while the viewer's latest `hello` said
`clipboard` true, and takes offers only while its own setting is on; a
viewer takes offers only while both are true, and drops a fetch that
completes after its switch went off. Each side opens further bidirectional streams for its fetches,
and the viewer one for each file; the host tells the viewer's streams
apart by their first message.

### 9.2 Clipboard Offers and Fetches

- Each side numbers its own offers with `serial`, from 1 up. An offer
  lists the kinds held and their sizes in bytes.
- A side that receives an offer, and may take it (a viewer only when
  the last `allowed.clipboard` was true and its own switch is on; a host
  only with its clipboard setting on), fetches it when it chooses: at
  once, or when something on its side pastes. To fetch it opens a new
  bidirectional stream, sends `clipboard_fetch` with
  the kinds it wants, and finishes its side. It asks only for items of 1
  byte to 32 MiB, and for each kind once: of an offer that lists a kind
  twice, the first.
- The owner answers, if `serial` is still its latest offer, with
  `clipboard_data` and the bytes for each kind asked for that it holds,
  each kind once however often the fetch names it, then finishes;
  otherwise `clipboard_gone`. The fetcher must refuse data of a kind it
  did not ask for, a kind sent a second time, and data larger than the
  offer said that kind was (so never over 32 MiB); it drops text that is
  not UTF-8, and drops an image whose PNG header (the `IHDR` chunk,
  first after the signature) is missing or declares 0 pixels on a side
  or more than 40,000,000 pixels in all, without decoding it.
- A side has one fetch in progress at a time: an offer that arrives
  while it is fetching an older one ends that fetch (it resets its
  streams), since the older content would be thrown away.
- A fetch that takes longer than 10 seconds and one second more for
  every 128 KiB the offer named (266 seconds for one 32 MiB item) is given
  up the same way. A `size` is only the sender's word: a fetcher keeps
  memory for the bytes that have arrived, not for the size announced.
- Once a host has put a viewer's offer on its clipboard, it says
  `clipboard_set` with that offer's `serial` and `in_place` true, at the
  point a program there that pastes gets the new content; `in_place`
  false when it could not be put there. A viewer that asked to paste
  presses the host's paste shortcut on `in_place` true for its latest
  offer, and on nothing else, so a paste never gives what the host held
  before. A viewer waits for it no longer than the fetch's time limit.
- A host that waits for a paste says `clipboard_set` with `in_place` true
  as soon as its clipboard is claimed for the offer, since a program that
  pastes is then served it. If a paste then cannot fetch the content, it
  says `clipboard_set` for that `serial` again with `in_place` false, and
  the viewing device tells its user.
- *Non-normative:* a desktop on either side fetches an offer of up to
  256 KiB at once, and claims its clipboard for a larger one and fetches
  each kind when something pastes it. A claim ends with the session: what
  it promised can no longer come, so the clipboard is emptied rather than
  left holding a promise. Phones fetch at once.
- A copy that holds something a side will not send (over 32 MiB, an
  image refused by its header as above, or bytes under `png` that are no
  PNG) is said with `clipboard_not_carried`, after the offer of what
  was carried, if anything was. The viewing device shows it to its user,
  whichever side the copy was made on. A side that receives it with
  `alone` true clears its own clipboard when it still holds content that
  came from the sender, so a paste there gives nothing rather than an
  older copy; content its user copied there is never cleared.
  *Non-normative:* the desktop viewer on an X11 desktop puts at most
  16 MiB less 64 KiB of one kind on its clipboard (SDL serves a paste
  there in one X request) and says so for a larger copy, as for one not
  carried.
- *Non-normative:* each side recognizes content that came from the other
  side and does not offer it back. Neither side offers what its clipboard
  held when the session started: only what is copied during it. The
  desktop viewer offers only while its window has the keyboard focus (a
  change made in another program waits until the window is focused
  again), and the phone app only when its user presses Paste.

Example (`share_message`), an offer of 12 bytes of text:

```text
49000000 {"type":"clipboard_offer","serial":1,"items":[{"kind":"text","size":12}]}
```

### 9.3 Files

The viewer opens a bidirectional stream per file, sends `file` with its
name and size, then exactly `size` bytes, then finishes its side. The
host answers `file_saved` or `file_refused` and finishes. A host refusing
a file sends STOP_SENDING with application code 1 so the viewer stops at
once; one that gets fewer or more bytes than `size` refuses it.

The name is untrusted. *Non-normative:* this host keeps only the last
path component (`/` and `\` both separate, a drive prefix such as `C:` is
dropped), replaces control characters and `< > : " | ? *` with `_`, drops
trailing dots and spaces and leading spaces, prefixes Windows device
names (`CON`, `NUL`, `COM1`, ...) with `_`, refuses an empty or dots-only
name, shortens names over 200 bytes keeping a short extension, and saves
into its user's Downloads folder, numbering a taken name (`report
(1).pdf`) rather than replacing anything.

A file of a dropped folder names the folders it is in, the outermost
first, at most 32 deep. Each is as untrusted as the name and held to the
same rules. *Non-normative:* this host makes them under Downloads, goes
into one already there, and refuses a link in the way rather than
following it, so a folder dropped twice merges and its files get numbers.

### 9.4 Dragging Files Out

A viewer lets its user drag a file out of the picture and onto its own
desktop:

1. While a button is held and the pointer leaves the picture, the viewer
   sends `drag_ask`, once per press, with a `serial` of its own.
2. The host answers `drag_offer` with the same `serial`. It must list only
   what is being dragged on its desktop now, by a drag that began during a
   press this viewer is still holding, and nothing for any other viewer's
   press. A host that cannot tell sends no items and a `gap`:
   `wayland` (a Wayland desktop shows a drag to the window under the
   pointer and to no other program), `off` (its `file-drop` setting is off,
   which covers both directions) or `no_desktop`.
3. A viewer that got items takes the drag over: it presses Escape on the
   host, which every desktop takes as "cancel this drag", lets go of the
   button, and starts a drag of its own system's kind.
4. For each item the drop needs, the viewer opens a bidirectional stream
   and sends `drag_fetch`. The host answers on it with a `file` message and
   exactly `size` bytes for each file, and a `folder` message for each
   folder with nothing in it, then finishes; or with `file_refused`. Only
   the items of its latest `drag_offer` are served. A folder's links are
   left out, never followed.

Names and folders in those answers are untrusted, as in 9.3: a viewer holds
them to the same rules, and writes only inside a folder of its own.

### 9.5 Limits and Priorities

| Limit | Value |
|---|---|
| Sharing message, without its raw bytes | 64 KiB |
| Clipboard item, per kind | 32 MiB |
| Clipboard fetches in progress, per side of a session | 1 |
| A clipboard fetch | 10 seconds, and 1 second for every 128 KiB offered |
| Clipboard image, as its PNG header declares it | 40,000,000 pixels |
| File | No protocol limit. *Non-normative:* this host refuses a file over its `file-drop-limit` setting (4 GiB by default) or one that would leave its Downloads volume with under 1 GiB free, with `file_refused` saying which, before reading any of it |

*Non-normative:* every sharing stream's sending half has priority −10 in
this implementation, below control at 0 and a viewer's input stream at
10, and quinn writes datagrams into each packet ahead of stream data, so
a large file waits behind frames and keys. QUIC priorities are local
scheduling; nothing about them is on the wire. Priority cannot reach a
queue in the network, so the viewers also meter a file upload by the
round trip it causes (`pace_network::share::UploadBrake`): faster while
the round trip is within 15 ms of its floor, slower past that, so keys
sent during one wait about that long behind it at most.

## 10. The Fleet

### For Humans

A fleet is your own devices under one list. The list, which this page
calls the roster, names each device's key and is signed by one master key,
the root key. Only the devices you manage the fleet from, your admin
devices, hold that key. Every device keeps a copy. When two of them meet
they compare copies, and both leave with the newest that is signed right,
so a change made on your phone reaches every computer without a visit to
each one. Changes made on two admin devices apart are combined, and a
removal always wins: a removed key is never let back.

Pairing is how a new device gets on the list. It shows a short code, which
you type or scan on an admin device. The code lets each side prove to the
other that it knows the code without ever sending it, so someone listening
in learns nothing. After three wrong guesses the code stops working.

Above the root key sits a recovery code, kept on paper. If an admin device
is stolen, the code makes a new root key, and the thief's copy stops
counting on each device as the new list reaches it.

A guest is the one caller not on the list: one device, invited to one
computer for as long as its owner lets it stay.

---

A fleet is one identity all of a person's machines share: a root
signing key, and a signed list of members.

### 10.1 Root Keys and Fleet IDs

The **root key** is an ECDSA P-256 key pair made on the first device and
held only by admins, as PKCS#8 DER (and as PEM on disk). Its public half
travels as the uncompressed point (65 bytes, starting 0x04), base64.

The **fleet ID** is the first 8 bytes of the SHA-256 of that 65-byte
point, as 16 lowercase hex digits. It is for people, logs and the
`fleet` object of the exchange. Trust always uses the whole key.

**Signatures** by the root key are ECDSA P-256 with SHA-256 in the fixed
form: 64 bytes, r then s, each 32 bytes big-endian (not DER). Each kind
of signed thing has its own context string, prefixed to the signed bytes,
so a signature over one kind can never pass for another:

| Signed thing | Context (bytes, including the trailing NUL) |
|---|---|
| Roster | `paceremote roster v1\0` (21 bytes) |
| Audit read | `paceremote audit read v1\0` (25 bytes) |
| Removal statement (section 10.3) | `paceremote removal v1\0` (22 bytes) |
| The first succession of a chain (section 10.7) | `paceremote recovery set v1\0` (27 bytes) |

The recovery key (section 10.7) is not the root key: it is Ed25519, and
its signatures have contexts of their own, `paceremote succession v1\0`
(25 bytes) and `paceremote recover v1\0` (22 bytes).

ECDSA signing is randomized, so the vectors store signatures made once
and check them; they cannot be reproduced.

Example (`fleet_id`): the test fleet's root key

```text
BPiuYGrCv93vWzNngXup0Iux77GT7Sb32w5LNj+96YWfLZo7D9fEoxPmFBQZ1MjfjLCzMG6ugXFBD7wjz+1sFGc=
```

is the point `04f8ae606ac2bfddef5b3367817ba9d08bb1efb193ed26f7db0e4b363fbde9859f2d9a3b0fd7c4a313e6141419d4c8df8cb0b3306eae8171410fbc23cfed6c1467`,
and its fleet ID is `f5800109e1a21ae5`.

### 10.2 The Roster

The roster lists every member's keys and the keys that were removed,
with a version that only goes up. It travels and is stored as a signed
**envelope**, a JSON object of two strings:

| Field | Meaning |
|---|---|
| `roster` | The roster document, as JSON text: the exact bytes that were signed |
| `signature` | Base64 of the root key's signature over the context `paceremote roster v1\0` followed by the UTF-8 bytes of `roster` |

Keeping the signed text as a string means checking it never depends on
how a reader would re-serialize JSON: a verifier must check the
signature over the string's bytes as they are, and only then parse it.

The roster document:

| Field | Type | Meaning |
|---|---|---|
| `fleet` | string | The fleet ID. Set by the signer; receivers do not check it |
| `root` | string | The root public key, base64 of the 65-byte point. Must equal the verifying root key's base64 exactly |
| `version` | u64 | Only goes up: each roster is numbered past every roster it was made from |
| `clock` | object, optional | What it was made from: for each admin device that signed, the first 16 hex characters of its viewing key's fingerprint, and the newest version it signed that this roster takes in. Absent on a fleet's first roster, which counts as `{"": version}` |
| `members` | array | Below |
| `removed` | array of fingerprints | Keys refused from now on, even if a member entry still lists them. Absent means none |
| `removals` | array of removal statements | The root key's statement for each key in `removed` (section 10.3), each signed on its own. Absent means none |
| `succession` | array of successions | The chain of the recovery key's statements of which root key is the fleet's, oldest first (section 10.7), each signed on its own. Absent means the fleet has no recovery code |
| `groups` | array of groups | The groups a person named, below. Absent means none |
| `groups_changed` | u64, optional | The version that last changed `groups`. Absent means 0 |
| `rekeyed` | array, optional | Host keys replaced by the same computer (`pace rekey`), each `{"old", "new"}` fingerprints. `old` is also in `removed`. Used to merge rosters signed apart, and to count the audit entries an earlier key signed (section 11.2). Absent means none |

A member:

| Field | Type | Meaning |
|---|---|---|
| `name` | string | 1 to 32 bytes of ASCII letters, digits, `.`, `-`, `_`. Unique ignoring case. A device refuses a roster in which any member has another kind of name |
| `label` | string, optional | What a person called it, as typed ("Mom's iPhone"): the name every app shows. 1 to 48 characters, without control characters, marks that move text or a leading or trailing space; a device refuses a roster with any other. Absent means the app shows `name`. Changed and merged with `name` (its `name` stamp) |
| `host` | fingerprint, optional | The key its host shows |
| `viewer` | fingerprint, optional | The key it views with |
| `host_only` | fingerprint, optional | On a host-only computer (one with `host` and no `viewer`): the key it would view with, held back by an admin device. No host admits it to view, and `viewer` is where it goes when the computer may open the others again. A device that does not know the field sees a member with no viewing key, and refuses the key all the same; one that signs a roster drops it, and the computer then has to be paired again to view |
| `address` | string, optional | Where its host is reached, as the admin wrote it: a tailnet name or address, and port |
| `tailnet` | string, optional | Its tailnet IP address, as the admin saw it: its own when it created the fleet, the address its join code named, when Tailscale vouched for it. Only for finding the device in Tailscale's device list; nothing trusts it |
| `admin` | bool | Whether it was given the root key. For people, and for the device itself: one this calls no admin device deletes a copy of the key it holds. Nothing trusts it. Absent means false |
| `key_offer` | string, optional | Where an admin device is offering this member the root key, `address:port`, while it waits (section 10.8). A hint for finding it; the caller still checks the key that answers. Absent when there is no offer |
| `door` | string, optional | On an admin device: `address:port` where it gives the fleet's rosters to the fleet's devices while one of its programs runs (below). A hint: what it gives is checked as any roster is |
| `added` | u64 | When it joined, seconds since the Unix epoch |
| `stamps` | object, optional | The version that last changed each field: `name`, `host`, `viewer`, `address`, `tailnet`, `admin`, `key_offer`, `door`, each a u64, absent meaning 0. `viewer` is for `viewer` and `host_only` together. Used only to merge rosters signed apart |

A group:

| Field | Type | Meaning |
|---|---|---|
| `name` | string | 1 to 32 characters of letters, digits, spaces and `.-_'&+`, beginning and ending with a letter or digit. Unique ignoring case |
| `computers` | array of fingerprints | Its computers, by the host key each shows. Never empty: a group whose last computer leaves is gone |

A group is a name for opening several computers at once (Connect All)
and for finding them. It admits nothing and trusts nothing; it is in the
roster so that every device of the fleet shows the same groups, and only
an admin device can change them. When a computer's host key is replaced
it keeps its groups; when it is removed it leaves them.

**What a roster admits.** A host admits a viewer key when some member's
`viewer` is that key, no member's `host_only` is, and `removed` does not list
it. A viewer trusts a
host key when some member's `host` is that key and `removed` does not
list it. The two roles never stand in for each other: a host key cannot
view, and a viewer key is not trusted as a host.

**Taking a roster.** A device takes a roster only if (1) its `succession`
begins with the chain the device holds and every statement after that
follows by the rule of section 10.7, which gives the root key the roster
must be signed by: the one the device already holds unless a succession
named another; (2) the signature verifies under that key, the
document's `root` is that key, and every member's `name` is one a member
can have; and (3) no roster it holds covers this one (below), or a
succession just named another root key, in which case
it is taken whatever it says and every roster held before is let go of:
everything the replaced key signed is behind anything its successor
signs. The device then holds that root key and that chain. A device with
no fleet takes a roster only by joining
(section 10.4) or with the recovery code (section 10.7), and only if its `succession`
is a whole chain that ends at the roster's root key.

Two more rules keep the chain a device holds out of the root key's
reach, since the root key signs every roster and the chain is the
recovery key's alone:

- **A shorter chain is only ever taken beside the longer one.** One
  exception to (1): a chain that is a strict beginning of the one held is
  taken if the root key held signed the roster, since an admin device
  that had not yet heard of the fleet's recovery code, or of its newest,
  signs such a roster. Under any other key it is refused. It never takes
  the place of a roster with more of the chain, whatever its `clock` and
  `version` say: covering (below) asks for the chain as well as the
  clock, so the two are held together as rosters signed apart and the
  chain in force stays the longer. An admin device signs from the merge
  of what it holds, so one that had the longer chain signs with it; a
  clock that says otherwise is that of a device restored from an old
  backup, or of a copy of the root key in the hands of someone without
  the recovery code. For the same reason a roster with more of the chain
  than any held is taken whatever its clock says.
- **The whole chain is checked every time.** The `succession` of a roster
  taken must be a whole chain on its own, as a device with no fleet
  checks it (section 10.7, step 3 for its first statement), though this
  device compared its beginning with the chain it holds and found it the
  same. The device passes the roster on, and one that has pinned nothing
  checks every link: a copy of the first succession without a
  `root_signature` it can verify would leave such a device, and any that
  joins later, unable to follow the recovery code.

**Two admin devices at once.** Admin devices sign without asking one
another, so two can each make the next roster from the same one. Roster
A **covers** roster B when every entry of B's `clock` is at or below A's
for that device, the two clocks differ or their documents are
identical, and A's `succession` begins with B's (compared as in section
10.7, step 1). A roster that covers another was made knowing all it says. A
device keeps every roster it holds that no other held roster covers: the
newest (highest `version`, then the greatest document text) and its
**rivals**. It lets go of those a roster it takes covers, and holds at
most 16: the first 16 in that order, except that a roster carrying the
longest `succession` held is always one of them, in place of the last.
So a device never lets go of the chain it holds: not for a roster with a
later clock, and not to make room.

While it holds more than one, the roster in force is their **merge**,
taken in that order, two at a time:

- `removed` and `removals` are the union: a key either removed is
  removed. `rekeyed` is the union too. A key that a roster has in `removed`
  and not as an `old` of its own `rekeyed` was taken out, and every key
  `rekeyed` says it became, however many steps on, is removed with it: a
  computer removed on one admin device stays removed though another signed
  in its new key.
- Before members and groups are compared, each host key is read as the key
  `rekeyed` says it became, so a computer is the same computer on both sides.
- `clock` is the highest entry of each; `version` the highest;
  `succession` the longer chain.
- Members are matched by a key they share that is not removed, after
  dropping any whose keys are all removed. For a matched pair each field
  is the one with the higher stamp, a tie going to the greater value as
  text; a removed key never wins, and `added` is the earlier. `viewer` and
  `host_only` are one field: the later says whether the computer is host
  only, a tie makes it so, and a host-only member has neither `admin` nor
  `key_offer`.
- A member only one side lists stays. A key left on two members stays on
  the first. A name left on two members stays on the first, and the other
  takes the first of `-2`, `-3`... after it that is free, inside 32 bytes.
- `groups` is the list with the higher `groups_changed`, as one value,
  then keeps only computers still listed.

The next roster an admin device signs starts from this merge, with a
`clock` that adds its own entry at the new version, so it covers every
rival and they are let go of everywhere it reaches. An admin device whose
root key signs without asking its person does this at its next sync. One
that has to ask leaves them in force until its next change.

**Asking an admin device.** A device learns a roster from a computer of
the fleet, so one added before the fleet had any computer has nobody to
ask. An admin device writes its `door` beside its own name in the roster
it signs when it adds a machine: by default its tailnet address, else its
first local network address, port 47604. While one of its programs runs (the
app, a host, or `pace door`) it listens there. A device whose roster names
no computer but itself connects to each `door`, accepting any key, and
sends `fleet_hello` with purpose `sync`. The admin device answers
`fleet_welcome` with `fleet`, `roster` and `rivals` if the roster it holds
now admits the caller's key as a viewer or has it as a member's
`host_only`, and otherwise `bye`. It takes
nothing from the caller. The caller takes what it is given by the rule
above, so whoever holds that address can withhold a roster and can forge
none.

`digest` is the SHA-256, cut to 16 bytes and written in hex, of each
roster held, as signed, sorted by those bytes, each followed by a zero
byte.

A device reading its own files applies one more rule, for a step stopped
half way: a stored roster that does not verify under the stored root key
is kept if its chain is whole, names the stored root key on the way, and
ends at the key that signed it; the device then stores that key.

Example (`signed_roster`), version 3 of the test fleet's roster, with a
host `desk` (the key of section 3.1), a viewer `laptop` and one removed
key, signed by the key of section 10.1:

```json
{
  "roster": "{\n  \"fleet\": \"f5800109e1a21ae5\",\n  \"root\": \"BPiuYGrCv93vWzNngXup0Iux77GT7Sb32w5LNj+96YWfLZo7D9fEoxPmFBQZ1MjfjLCzMG6ugXFBD7wjz+1sFGc=\",\n  \"version\": 3,\n  \"members\": [\n    {\n      \"name\": \"desk\",\n      \"host\": \"sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5\",\n      \"address\": \"desk:47600\",\n      \"admin\": false,\n      \"added\": 1763456789\n    },\n    {\n      \"name\": \"laptop\",\n      \"viewer\": \"sha256:2222222222222222222222222222222222222222222222222222222222222222\",\n      \"admin\": false,\n      \"added\": 1763456789\n    }\n  ],\n  \"removed\": [\n    \"sha256:3333333333333333333333333333333333333333333333333333333333333333\"\n  ]\n}",
  "signature": "OPXowYHhdCi9ml9TsL8M9m7MLMlgFdXQbxV+viiFRX8FU2ZO3FH+ZBxc8BkffjFQwj6wNfy00qg7JEkY47tLsw=="
}
```

The signed bytes are `7061636572656d6f746520726f7374657220763100` (the
context) followed by the decoded `roster` string. Changing any one byte
of it (`"version": 4`, port 47601) or of the signature fails.

### 10.3 Removal

Removing a member moves its keys to `removed`; giving a member a new key
moves its old key there. A key never leaves `removed`: an admin refuses
to enroll a key on it, as a host or a viewer, by joining or any other
change, so a machine that comes back does so with new keys, and
nothing made for an old key can come back with it. Removal takes effect on each device when the new roster reaches it, by the fleet
exchange of any connection; a host checks the roster at every handshake
(*non-normative:* this host's handshake goes by the roster as it last
read it, which is read again at once when the host itself took a newer
one and within half a second of another program on the computer doing
so, and it checks the caller again from the roster on disk before it
opens anything for it),
so a removed viewer cannot connect once the host holds the new roster,
and a viewer that brings the roster removing itself is turned away at the
end of that exchange (section 4.2). A session already open is checked
again: *non-normative:* this host checks every open viewing session's key
against the roster every 5 seconds, and at once after any fleet exchange,
and closes a session whose key is no longer admitted with code 6 (section
4.5). The same goes for a connection looking after guests (section 5.7),
which is also checked before each request is served. A roster that cannot
be read admits nobody, in these checks as in the handshake.

**The removal statement.** When an admin signs a roster, it signs, for
the keys in `removed` that `removals` has no statement for yet, a
statement of their removal, and adds it to `removals`: one for the keys
of each member taken out together (a machine's host and viewing keys),
one for each other key. It
travels as an envelope like the roster's, a JSON object of two strings:

| Field | Meaning |
|---|---|
| `statement` | The statement, as JSON text: the exact bytes that were signed |
| `signature` | Base64 of the root key's signature over the context `paceremote removal v1\0` (22 bytes) followed by the UTF-8 bytes of `statement` |
| `succession` | Array of successions (section 10.7), optional. Only on a statement sent to a machine whose hello named a fleet ID this fleet had under a root key since replaced: the fleet's whole chain, by which that machine reaches the key that signed. Never in a roster's `removals`, and outside the signed bytes: each link is checked on its own |

The statement:

| Field | Type | Meaning |
|---|---|---|
| `fleet` | string | The fleet ID. Must be the verifying root key's |
| `keys` | array of fingerprints | The keys removed: those one member held, taken out together |
| `version` | u64 | The roster version that removed it. For a key an older admin removed without a statement, the version of the first roster that gave it one |
| `replaced` | bool, optional | Another member took its member's name. Absent means false |
| `clock` | object, optional | The `clock` of the roster that removed it (section 10.2). A device whose roster covers this clock and still lists the key refuses the statement as older; one holding a roster signed apart from it believes it. Absent counts as `{"": version}` |

Example (`removal_statement`), a statement that the key
`sha256:3333…3333`, a member's only key, was removed at version 3, signed by a throwaway root
key `BIJ8feKtQ+1bkNFhE1arWnl9Duj0IXkWp8ez6tRL7mJ+hQRAYwjFyYQXvGMPoZHTj6Ml699Ho1ReCHJYlMPhXKA=` (fleet ID `877889a456704e06`) whose private half was not kept:

```json
{"statement":"{\"fleet\":\"877889a456704e06\",\"keys\":[\"sha256:3333333333333333333333333333333333333333333333333333333333333333\"],\"version\":3,\"replaced\":false}","signature":"PdobC3FZCTBbcE3iN+eq6haQHIkGkQgGgM1vXDrGb9kTJGKDB7PReyberbHu2Y+8XiE+gy3/Uekxaqnqcy8Cwg=="}
```

The signed bytes are `7061636572656d6f74652072656d6f76616c20763100` (the
context) followed by the decoded `statement` string. Changing any one
byte of it (`"version":4`) or of the signature fails, and the roster's
context does not verify it.

**Telling the removed machine.** Every member turns a removed key away,
so the machine itself is told with the one thing that proves it and
nothing more, its key's removal statement:

- A host admits a key on its `removed` list through the handshake
  (section 3.2), applies its other checks (*non-normative:* this host asks
  Tailscale whether the caller is one of its owner's devices) and reads
  the client's `fleet_hello`. A hello with purpose `recover` is heard
  first: a removed key that then proves the fleet's recovery code is
  served as any caller that proves it (section 10.7), since a removal is
  the root key's word and the code stands above it; one that does not is
  answered as below. The host answers `removed` with the statement from
  `removals` that names the client's key if the hello's `fleet.id` is
  this fleet's, or one this fleet had under a root key since replaced
  (then with the fleet's chain in `succession`); otherwise,
  or when `removals` holds no statement for the key, `bye` (`this device
  was removed from the fleet`). Either way it then closes the connection
  with code 4 and that reason. It never sends its roster to a removed
  key, and never a statement to a key that is not on its `removed` list.
  *Non-normative:* this host tells at most two connections of one
  removed key at once, four from one address, and 32 in all; past that
  it closes the connection at once with code 4.
- A client takes the statement in `removed` only if it verifies under the
  root key it holds, or, when it carries `succession`, under a root key
  that chain passes through after the one the client holds (the chain
  must begin with the client's own and follow by section 10.7's rule,
  so only the recovery code can make a client believe a take-over left
  it out), names its fleet and the client's own key among `keys`, and its `version` is not lower than the client's roster's while
  that roster still admits the key. It keeps the statement, counts every
  key in it as removed from then on (its roster itself is unchanged), and reports that this
  device was removed. Anything else, and any `bye`, is the host's word
  only and changes nothing on the client. A statement never turns false,
  since its key never leaves `removed`, so replaying one to a member
  proves nothing: it names keys that are not the member's, or ones that
  were removed.
- A client that finds the host's key on its own `removed` list passes the
  statement naming that key on before closing (section 4.2, step 4). The host takes
  it under the same rule.
- A key in `removed` with no statement in `removals` is told in words
  only (`bye`), until an admin signs a roster that gives it one.
- *Non-normative:* a host whose own key its roster removes closes every
  connection after the handshake with code 4 and the reason (`this
  computer was removed from fleet <id> (roster version <n>)`), and ends
  open sessions the same way (code 6), whatever purpose the caller's
  `fleet_hello` names, `recover` included.

There is no other revocation message.

### 10.4 Joining With a Code

A machine joins a fleet one way, whatever it is: it waits with a **join
code** (section 10.5), an admin device types or scans the code, and the
two meet directly. The waiting machine is the server, on its joining
port; the admin device is the client. The code's secret is never sent.

The exchange, on the first bidirectional stream:

1. Admin to joiner: `fleet_hello` with purpose `join` and its fleet.
2. Admin to joiner: `pair_start` with an empty `name` and the admin's
   SPAKE2 message (side A). It does not wait for an answer to step 1.
3. Joiner to admin: `pair_start` with the name it asks for, its SPAKE2
   message (side B), and, when it shares its screen, `host`: where its
   host is found (`desk:47600`). With `host`, its TLS key is a host key;
   without it, its TLS key is its viewing key.
4. Admin to joiner: `pair_confirm` with the admin's proof.
5. Joiner to admin: `pair_confirm` with its proof, if the admin's was
   right; otherwise `join_refused` (`wrong_code`). A joiner that shares its
   screen adds `viewer`: the key its machine views with and proof it
   holds it (below).
6. Admin to joiner: `roster`: the fleet's roster, its version one higher,
   signed, with the joiner enrolled as section 10.6 says. Then, when that
   roster marks the joiner's viewing key `admin`, `root_key`. Then the
   admin finishes its side. A `viewer` whose proof does not check ends
   the exchange with an error and adds nothing. Instead of the roster,
   the admin may send `bye` with its reason and add nothing: the name is
   its own member's, a key is on the `removed` list, or (unless the
   person chose to replace it) another member already has the name with a
   different `host` key, or with a different `viewer` key that the
   offered one would replace (a viewing key the roster already admits
   replaces nothing). The joiner keeps waiting with the same code; this
   costs it no attempt.
7. Joiner to admin: `fleet_done` with the new version. The joiner takes
   the roster if it verifies under the root key it names and lists the
   joiner: its host key as a host (when it sent `host`), or its viewing
   key as `viewer`. That root key is now its fleet's
   (a joiner already in a fleet, starting to share its screen, takes it
   only from that fleet's root key). Where `root_key` came, it keeps the
   key only if its public half is that root key and the roster marks its
   viewing key `admin`. Otherwise `bye`. A joiner that keeps the root key
   somewhere that asks its person (a phone's Keychain) keeps it before it
   writes the roster or sends `fleet_done`, and answers `join_refused`
   (`key_not_kept`) when it could not; the admin device then adopts
   nothing, so no roster calls a device an admin device that holds no
   key.

A machine waiting to join answers any other purpose with `join_refused`
(`not_waiting`); a running host answers a `join` hello with `bye`. Either
refusing another protocol version says so with `bye`. The joiner judges
three wrong proofs for one code, whoever sends them, counted at the
moment each is judged, then answers every caller `join_refused`
(`code_spent`) and stops.

The other way (purpose `pair_invite`, a device dialing an admin device
that shows a code) runs the same steps with the sides' roles in SPAKE2
kept, and refuses the same way: `wrong_code` and `code_spent` for the
admin device's code, `not_waiting` from a device that isn't showing one,
`declined` when its person chose Cancel, and `key_locked` when it
couldn't use the fleet key.
*Non-normative:* it hears up to 8 callers at once, one per address,
each for 15 seconds at most (longer while its system asks its person to
keep the root key); where Tailscale can be asked it admits only
the owner's own devices (or, without Tailscale, only this machine; a
phone, which cannot ask, any caller on a tailnet address).

**The viewing key.** A machine that shares its screen has two device
keys (section 3.1). Its host key is proved in TLS; the other travels in
the joiner's `pair_confirm` as `viewer`:

| Field | Value |
|---|---|
| `key` | The viewing key's SubjectPublicKeyInfo, DER (91 bytes for P-256); its SHA-256 is the key's fingerprint |
| `proof` | ECDSA P-256 with SHA-256, as r and s of 32 bytes each, by the viewing key, over `paceremote pair viewer v1` and a zero byte (26 bytes) followed by this connection's pairing exporter value (the one the proofs below use) |

The admin accepts only a P-256 key (the SubjectPublicKeyInfo prefix
`3059301306072a8648ce3d020106082a8648ce3d030107034200` and a 65-byte
uncompressed point) whose signature verifies.

Example (`pairing_viewer_proof`): over the exporter value of 32 bytes of
`5a`, the viewing key

```text
3059301306072a8648ce3d020106082a8648ce3d03010703420004
1a93d66328fff83524fdd2dbd161bdfd05afa26c56c8614cf47d082a028ab62e
a9f22f73aca235222ec5630c9c6389f9647b657f20de45e534fd0bab03c66a10
```

(fingerprint
`sha256:8c24c171cd5edf29fa4b78f34749460fe73c80a597db44a897b5b852e1a32523`)
made the proof

```text
d5b0055f83eb8af21ac6bad796353954cdd9e462dd686024253e31c08fa67fe2
11a0763cae71341b315d8acae47c8710ddeb9a10d3a3c290a0ec5201cb9f4072
```

ECDSA is randomized: a new proof over the same bytes differs, and both
verify.

**SPAKE2.** The parameters are those of the `spake2` crate version 0.4,
the same as python-spake2 and magic-wormhole: the Ed25519 group, with
side A blinding by M and side B by N, where

```text
M = 15cfd18e385952982b6a8f8c7854963b58e34388c8e6dae891db756481a02312
N = f04f2e7eb734b2a8f8b472eaf9c3c632576ac64aea650b496a8a20ff00e583c3
```

are compressed Edwards points. The password scalar is HKDF-SHA256 of the
password (empty salt, info `SPAKE2 pw`, 48 bytes of output read as a
big-endian integer) reduced modulo the group order.

| Input | Value |
|---|---|
| Password | `paceremote join v1` and a zero byte (19 bytes), then the code's 23-bit secret as 4 bytes, big-endian |
| Identity A | The admin's device key fingerprint: 32 raw bytes |
| Identity B | The joiner's device key fingerprint (the key it proved in TLS): 32 raw bytes |

A message (`pair_start.spake`) is 33 bytes:

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 1 | `side` | 0x41 (`A`) or 0x42 (`B`) |
| 1 | 32 | `element` | The blinded element X (side A) or Y (side B), a compressed Edwards point |

The shared key is SHA-256 of 192 bytes: SHA-256(password),
SHA-256(identity A), SHA-256(identity B), X, Y, and the shared element K.

**The proofs** are HMAC-SHA256 under the shared key, over the side's
label followed by this connection's TLS exporter value (RFC 8446 section
7.5) of 32 bytes, with label `EXPORTER-paceremote-pair` and an empty
context:

| Side | Proof message |
|---|---|
| Admin (A) | `paceremote pair admin` (21 bytes) followed by the exporter value |
| Joiner (B) | `paceremote pair host` (20 bytes) followed by the exporter value |

The exporter binds the proof to this one TLS connection: a machine in
the middle runs two connections with different exporters and cannot pass
a proof from one to the other. Each side checks the other's proof in
constant time. A wrong code costs the guesser one connection: nothing
seen in an exchange allows testing other codes offline.

Test (`pairing_proofs`): this implementation's joining side, run against
an independent SPAKE2 run as the admin, produces and accepts exactly the
proofs above. SPAKE2 is randomized, so its messages have no fixed
vector.

### 10.5 Join Codes

A join code says where the machine waits and holds the secret. It is
written in Crockford's base32 (the alphabet
`0123456789ABCDEFGHJKMNPQRSTVWXYZ`, five bits a character, most
significant first) and comes in two lengths, told apart by length:

| Form | Characters | Bits, in order |
|---|---|---|
| Short: an IPv4 address in 100.64.0.0/10 on port 47602 | 10, shown `XXXXX-XXXXX` | the address's low 22 bits, the 23-bit secret, a 5-bit check |
| Long: any other IPv4 address and port | 16, shown `XXXX-XXXX-XXXX-XXXX` | the 32-bit address, the 16-bit port, the 23-bit secret, 4 zero bits, a 5-bit check |

The check is the top 5 bits of the first byte of SHA-256 over
`paceremote join code` and a zero byte (21 bytes), the length in
characters as one byte, and the payload (every bit but the check, right
aligned) as 16 bytes, big-endian. A reader ignores case, spaces and
dashes, reads `I` and `L` as `1` and `O` as `0`, and refuses a code with
another length, another character, nonzero padding or a wrong check, so
a typo spends no try. The secret is drawn uniformly. The QR code a
machine shows carries the same text. A machine waits on its tailnet's
IPv4 address, and with no tailnet on its local network's, which the long
form carries.

Example (`join_code`): secret `0x123456` at 100.101.2.3, port 47602, is
`JG40S-4D2PT`; at 127.0.4.9, port 49602, `FW00-82E1-R8J6-HB0J`.

### 10.6 What the Joining Machine Becomes

The admin device enrolls the joiner by what it offered and what the
person chose; nothing the joiner says decides a role it did not offer.

- **It shares its screen** (`host` sent): its TLS key as `host`, with
  `address` set to `host`'s value, and its proven viewing key as
  `viewer`, under one name (`Roster::pair`). It is not marked `admin`.
  Where the person chose Host Only (`pace add --host-only`), its viewing key
  goes in `host_only` instead.
- **It only views:** its TLS key as `viewer`, marked `admin` unless the
  person said not to (`pace add --no-admin`).
- **It replaces a member** (the person chose to, section 10.4 step 6):
  that member is taken out first, every key it had goes on the `removed`
  list, a host key included, and the joiner is enrolled as a new member
  under the name. Nothing the old member was passes to it: not `admin`,
  `address`, `door` or its groups.
- **Its name** is the one the person gave, or the one it asked for. Its
  `tailnet` is the address its code named, when Tailscale vouched for it.

### 10.7 The Recovery Code and Successions

The root key lives on the admin devices, so it can be
lost with them or stolen with one, and a key that can sign everything
cannot be told from a copy of itself. One thing stands above it: the
**recovery code**, a secret shown to the owner once and kept on no
device. Its key signs **successions**, statements naming the fleet's root
key from now on. Every device pins the recovery key the first time a
roster it takes carries one, and after that only the recovery key names a
new root key or a new recovery key. The root key can do neither, so
whoever holds a copy of it cannot replace it first, undo a replacement
or swap the code.

**The code.** 18 random bytes (144 bits) and a 2-byte check, the first
two bytes of SHA-256 over `paceremote recovery code\0` (25 bytes) and the
18. The 20 bytes are written in Crockford's base32 (the alphabet
`0123456789abcdefghjkmnpqrstvwxyz`, most significant bits first, as a
join code is in section 10.5, lower case here): 32 characters, shown in eight groups of
four with hyphens. A reader ignores case, hyphens and spaces, reads `o`
as `0` and `i` or `l` as `1`, and refuses a code whose check does not
match.

**The recovery key** is the Ed25519 key pair whose 32-byte seed is
SHA-256 over `paceremote recovery key v1\0` (27 bytes) and the code's 18
bytes. Its public half travels as base64 of its 32 bytes. Nothing stores
the code or the seed: a program makes the key each time the code is
typed.

**A succession** travels as an envelope, a JSON object of strings:

| Field | Meaning |
|---|---|
| `statement` | The succession, as JSON text: the exact bytes that were signed |
| `signature` | Base64 of an Ed25519 signature over the context `paceremote succession v1\0` (25 bytes) followed by the UTF-8 bytes of `statement`. By the recovery key the succession before it named; for the first of a chain, by the recovery key it names itself |
| `root_signature` | On the first succession of a chain only: base64 of the signature of the root key it names (ECDSA, as in section 10.1) over the context `paceremote recovery set v1\0` followed by the bytes of `statement`. Absent on every other |

The succession:

| Field | Type | Meaning |
|---|---|---|
| `seq` | u64 | Its place in the chain, from 1 |
| `root` | string | The fleet's root public key from now on, base64 of the 65-byte point |
| `recovery` | string | The fleet's recovery public key from now on, base64 of its 32 bytes: the one that signs the next succession |
| `time` | u64 | When it was signed, seconds since the Unix epoch. For people |

**Following a chain.** A device holds a root key and a chain (empty
until it pins a recovery key). Offered a roster whose `succession` is
*C′*, it checks, in this order:

1. *C′* begins with the chain it holds, succession for succession, two
   being the same when their `statement` and `signature` are the same
   bytes. `root_signature` is **not** compared: it is an ECDSA signature,
   which is randomized, so one statement signed twice gives two envelopes
   that say the same thing, and a device must follow its chain whichever
   copy reaches it. (Comparing whole envelopes would let a holder of a
   root key mint a second copy of the owner's own first succession, give
   it to a computer that has pinned no chain yet, and leave that computer
   refusing every roster the owner's code signs afterwards.) A chain that
   is shorter, and a beginning of the one held, comes from before a
   succession this device followed: refused. Any other difference is
   another recovery key's chain: refused.
2. Each succession after that has `seq` one more than the one before it
   (1 for the first of a chain), and its `signature` verifies under the
   `recovery` key of the one before it.
3. The first succession of a chain has no predecessor, so: its `root`
   must be the root key the device holds, its `root_signature` must
   verify under that key, and its `signature` must verify under the
   `recovery` key it names. This is the only moment the root key has a
   say: it may give a fleet that has no recovery key its first one.

The root key the device holds afterwards is the `root` of the last
succession, and the roster must be signed by it (section 10.2). Nothing
here reads a clock.

**What follows from the rule.**

- *Making the code.* An admin device with no chain makes a
  code, signs succession 1 (naming the root key in use and the code's
  key) with both keys, and signs the next roster with it in `succession`.
  Each device pins the recovery key as that roster reaches it.
- *Replacing the root key.* With the code, a device makes a new root
  key, signs the next succession naming it, and signs the roster with
  the new key. The fleet ID (section 10.1) changes with the key. A
  device that takes the roster holds the new key from then on, whatever
  roster version the old key had signed in the meantime.
- *Replacing the code.* A succession may name a new `recovery` key, with
  the same root key or a new one. The old code signs nothing after it.
  *Non-normative:* every use of the code names a new one.
- *A copy of the old root key* can sign rosters, which a device that has
  not yet taken the succession still accepts, and no succession: a
  roster from it carries a shorter chain (step 1) once a device has
  followed. It cannot drop or change the chain on a device that pinned
  it (step 1), nor add to it (step 2). It can sign a second copy of the
  fleet's own first succession, which says the same thing and is taken
  for the same statement (step 1), so it cannot fork a chain it did not
  make either.
- *The root key in use* is in the same place. It signs rosters, and a
  roster carries the chain, so the rules for taking a roster (section
  10.2) keep the chain out of its hands: a roster with less of the
  chain is kept only beside the one with more, never in its place,
  whatever its clock and version say; a device that holds more rosters
  than it keeps never lets go of the one carrying the chain; and a
  chain is taken only whole, each link checked. Once a device has
  pinned a recovery key, the next recovery key and the next root key
  are named by that key or by nobody.
- *A fleet with no code* has nothing its root key's copy lacks: whoever
  holds the key can make a first succession (step 3), and a device pins
  the first it is shown. A device that pinned another chain than the
  owner's refuses the owner's, and has to join again.
- *Two codes* fork a fleet: two admin devices with no chain
  can each make a code while out of touch, and each computer then pins
  whichever first reaches it, refusing the other's rosters for ever.
  Make the code on one device, and let the roster carry it to the rest
  before the other device makes one.
- *A lost code* cannot be replaced: anything that could, from a device,
  would give the same power to a copy of that device.

**Passing it on.** Successions travel only inside rosters, so every path
a roster takes carries them. In the fleet exchange (section 4.2) a side
that holds a longer chain is ahead of a peer that names a fleet ID this
fleet had under an earlier root key (the fleet ID of any `root` in its
chain other than the last), and passes its roster on; the `fleet` of
`FleetDone` says whether the host followed.

**What ends with the old key.** Everything it signed and a device checks
against its fleet's root key: audit reads (section 11.2). *Non-normative:*
a device that held the old root key keeps the file and stops using it,
saying so. Removal statements
(section 10.3) stay in the roster as they were signed: a machine removed
before the key changed holds the old key, checks its statement under it,
and is sent it when its hello names a fleet ID from before. A member
taken out in the same step as the key is given a statement under the old
key when the device replacing the key holds it.

**Recovering with the code.** A device whose key the roster does not
admit (every admin device is gone, or a copy of the root
key was used to remove the owner's devices, section 10.3) reaches a host
like this:

1. The host admits any client key through the handshake while its fleet
   has a recovery code, and applies its other checks as for anyone
   (*non-normative:* this host asks Tailscale whether the caller is one
   of its owner's devices). The client sends `FleetHello` with purpose
   `recover` and no `fleet`, then `Recover` with `proof`: an Ed25519
   signature by the recovery key over the 118 bytes below.

   | Offset | Size | Name | Meaning |
   |---|---|---|---|
   | 0 | 22 | `context` | `paceremote recover v1\0` |
   | 22 | 32 | `exporter` | This connection's TLS exporter value with label `EXPORTER-paceremote-recover` and an empty context |
   | 54 | 32 | `host` | The host's device key fingerprint, raw |
   | 86 | 32 | `caller` | The client's device key fingerprint, raw |

2. The host checks the proof under the recovery key its chain ends at.
   A proof that does not verify, no proof, a fleet with no recovery
   code and a host in no fleet all get the same `Bye` ("this device's key
   is not in the host's fleet roster, and it did not prove the fleet's
   recovery code"), so a caller without the code learns nothing, not
   even whether the fleet has one. Otherwise the host answers
   `FleetWelcome` with `fleet`, its signed `roster` and its `rivals`. Any caller may try this purpose, in the roster
   or not: proving the code is above every other way in.
3. The client believes a roster only if its `succession` is a whole
   chain that ends at the recovery key the client's code gives, and the
   root key that chain ends at signed it. It looks for one in `roster`
   and then in each of `rivals`, in order, and goes by the first: the
   newest roster a host holds may be one signed apart from the fleet's
   chain, by an admin device that had not heard of the code or by a copy
   of the root key (section 10.2), and that must not come between the
   code and the fleet. With none, the host's fleet is not this code's.
   The client may then send `Roster`,
   which the host takes or refuses by section 10.2's rule exactly as
   from any member, and the host ends with `FleetDone`.

A client that takes the fleet over signs a succession to a root key it
just made and a roster that lists its own key, and passes it to each
host this way; from then on it is a member and connects like one.
*Non-normative:* this host serves at most two such callers of one key at
once, four of one address, and 32 in all, counted with the removed keys
it tells (section 10.3).

Example (`recovery_code_and_succession`): the code whose 18 bytes are
all 0x07 is

```text
0w3g-e1r7-0w3g-e1r7-0w3g-e1r7-0w3g-eeyh
```

and its recovery public key is
`p1hd+AFXKoiEt2EpIVueM/hOb+cFBkyGryIsjfjGga4=`. It was made the recovery
key of a fleet with a throwaway root key
`BEdqnpV3bZ22DBppTNJO7IG4geIQdVtmhpbCneyihETMc6Ucdu+vsQPCiQd2mlyxwG3AKkCF7wBJXahKvo8WCCU=`
(fleet ID `4909052aa6d58336`; its private half was not kept), and then
named the test fleet's root key of section 10.1:

```json
{"statement":"{\"seq\":1,\"root\":\"BEdqnpV3bZ22DBppTNJO7IG4geIQdVtmhpbCneyihETMc6Ucdu+vsQPCiQd2mlyxwG3AKkCF7wBJXahKvo8WCCU=\",\"recovery\":\"p1hd+AFXKoiEt2EpIVueM/hOb+cFBkyGryIsjfjGga4=\",\"time\":1763456789}","signature":"SvoxcKgAFlwaCJIxehosO/2qlDgZ9kjWOHALr/P/ArbSyQivyAXX5nPu46cLvLTpmMtkRp+ibgvOOkvg8pTrDw==","root_signature":"5qATE/FKmOIk2nmK1+kCBqmCl6iko1fzdWtKqCIJSmy+lovwTmasvMpRR7MANM/08FiD+CHIYkbjkNFQhke0pA=="}
{"statement":"{\"seq\":2,\"root\":\"BPiuYGrCv93vWzNngXup0Iux77GT7Sb32w5LNj+96YWfLZo7D9fEoxPmFBQZ1MjfjLCzMG6ugXFBD7wjz+1sFGc=\",\"recovery\":\"p1hd+AFXKoiEt2EpIVueM/hOb+cFBkyGryIsjfjGga4=\",\"time\":1763460389}","signature":"LgsS4LcpyCfBM0hAZun8OawyMK5d7s9qux8OhG4kcK+wRikruV7JF97+2jinWxjJKZ7yGigbCg5iJNwAjN8KAw=="}
```

A device holding the throwaway root key and no chain follows both to the
test fleet's root key. Ed25519 signatures are not randomized, so the
recovery key's two signatures can be reproduced; the root key's on the
first is checked. With 32 bytes of 0x05 as the exporter value, the host
`desk` of section 3.1 and a caller whose key is 32 bytes of 0x22, the
proof of step 1 is
`mDNytGRAjgNA6+Ghy9E0WZtKpZErbcaMJskUBy72vQd7dfrbSDulj7VmS/31C1V8sV98ykPzBQDFdzH2Um5NCA==`.

### 10.8 Handing Over the Root Key

An admin device hands the root key to a viewing device already in the
roster (Make Admin, `pace admin add`) by
offering it, and the device comes for it. Neither side proves a secret:
both keys are in the roster, and TLS proves each side holds its own.

1. The admin device listens on its joining port (section 2) and
   signs a roster whose member entry for the device carries `key_offer`,
   the `address:port` it listens on, and passes it on as any roster.
2. The device, holding a roster that gives it a `key_offer` and holding
   no root key, connects there. It goes on only if the key that answered
   is the `viewer` key of a member marked `admin` in its roster, and not
   removed.
3. Device: `fleet_hello` with purpose `hand_over` and no `fleet`.
4. Admin device: `bye` unless the caller's TLS key is the very viewing key
   it offered to, a member's `viewer` key that is not removed. A host key
   is never offered to. Otherwise `roster`:
   the roster one version higher, the member marked `admin` and its
   `key_offer` gone; then `root_key`; then it finishes its side.
5. Device: takes the roster if it verifies under its root key and is
   newer; keeps the key only if its public half is the fleet's root key
   and that roster marks this device `admin`. Then `fleet_done`, or
   `bye` with why it refused.

The caller has 15 seconds for each of its steps. *Non-normative:* an
offer lasts 10 minutes; one nobody came for is taken out of the roster
again where that asks nobody (a root key that signs unasked). A device
calls only from a program that can keep the key behind its person, and
after they have said how ([security.md](security.md#the-person-before-the-root-key-signs));
a program that cannot ask anyone leaves the offer standing. A device whose
roster entry no longer says `admin`, while another member does, deletes
the root key it holds (`pace_cli::settle_root_key`): the flag tells an
honest device to let go, and takes nothing from one in the wrong hands,
which only a new root key does (section 10.7).

### 10.9 Finding a Host on a Local Network

A host that listens on a local network (its owner turned that on) says so
there with DNS-SD over multicast DNS (RFC 6763, RFC 6762), so that devices
of its fleet on the same network find it without a tailnet. Nothing found
this way is trusted: it is only an address to try, and the host there
must prove the key the roster lists, as on any connection (section 3).

| Item | Value |
|---|---|
| Service type | `_paceremote._udp`, in `local.` |
| Instance name | The host's **tag**, 24 lowercase hexadecimal characters |
| Port | The host's stream port on that network |
| Host name | `pace-<tag>.local.`, with the host's local IPv4 addresses |
| TXT record | Empty |

The tag is the first 12 bytes of SHA-256 over `paceremote lan v1` and a
zero byte (18 bytes), the fleet's ID as text (section 10.1), a zero byte,
and the 32 bytes of the host key's fingerprint (section 3.1). A member
works it out for each host in its roster and looks for those instances;
to anyone else it says neither the computer's name, nor its key, nor its
fleet. It is the same every time, so it does say that the same host is
there again. A device keeps only announced addresses that are local
(10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, link-local, IPv6 unique
local), and a bounded number of them. The host's SSH port is not
announced: the host says it in the fleet exchange (section 4.2).

Example (`lan_tag`): the fleet `0011223344556677` and a host key whose
fingerprint is 32 bytes of `0x11` give `78062b499c02fafb7a056b7f`.

### 10.10 Guests

A **guest** is one device outside the fleet, let in to one computer for
an **invite**, for as long as its owner lets it stay. The invite never enters the roster: the
guest holds no fleet key and is told nothing of the fleet, every other
host refuses its key as it refuses any key its roster does not list, and
SSH never hears of it.

**The invite** is made by the host when one of the owner's devices asks
(section 5.7) and lives only in that host's memory: a host that restarts
has none. It has a number (32 bits, drawn at random, never 0), a secret
(80 bits, drawn uniformly), and no length of its own. Its rules:

| Rule | Value |
|---|---|
| One device | It is bound to the key of the first device let in with it. From then, any other key that proves its secret is refused |
| Unused | A device must be let in within 15 minutes of its making, or it is dead |
| Used | While its guest has a session open it has no end: it ends when an owner's device or the person at the computer ends it or removes its guest. When the guest's last session closes, it waits 15 minutes for the guest to come back (a dropped connection reconnects), then ends. A guest let in waits for its first session the same way |
| Asked | Unless it was made with `ask` false, a device that proves it is let in only when a person says so: at the computer, or on a device looking after its guests. Turned away, the invite stays open for the right device |
| Vouched for | The host records the key of the owner's device that made it, and of any that let its guest in or gave that guest more. When its roster no longer admits one of them, the invite ends, with its guest's session and any router mapping held for it |
| How many | A host keeps at most 8 invites, and lets at most 3 devices in at once |

**The link** hands the invite over, as text and as a QR code of the same
text. It is a web page's address, so a guest without the app lands on a
page that says what it is and where to get it, and opens the app for one
that has it:

```text
https://remote.greg.tech/guest#<number>-<secret>?at=<address>[,<address>…]&end=<seconds>[&name=<name>]
```

Everything after `#` is the page's fragment, which a browser keeps to
itself and never sends to the server, the secret included. The page
opens the app with the same text after `paceremote://guest/`, and a
reader takes either form, in any case, and links as they were written
before the project's site moved (`https://greg.tech/remote/guest#…`), which
were sent and still work: that address sends a browser on to the page,
the fragment kept.

`number` is the invite's number as 7 characters of Crockford's base32
(section 10.5's alphabet) and `secret` its 80 bits as 16, both most
significant bit first, the number's 3 unused top bits zero. `at` lists up
to 8 socket addresses where the host hears guests (`192.168.1.20:47603`,
`%5Bfd7a:115c:a1e0::1%5D:47603`), in the order to try them, each
percent-encoded as `name` is (a writer escapes `[`, `]` and `%`, so a
message app's link finder keeps the whole link; a reader also takes them
as typed), and `end` is
when the link stops working if nobody uses it, in seconds since the Unix
epoch. `name` is the computer's
name as its owner's fleet shows it, at most 40 characters, percent-encoded
as UTF-8 (`%20` for a space; a writer escapes everything but ASCII letters,
digits and `-._~`), so the guest's device can say whose screen it is
before anything connects; a reader refuses a bad escape, text that is not
UTF-8 or a name over 40 characters, and shows it only with control,
direction and invisible characters taken out (`pace_protocol::text::shown`),
as every name from another machine is shown. A reader ignores case in the two codes and parts of the query
it does not know, and refuses anything else that is not whole. Nothing in
a link is the fleet's: the name is what the guest is told, never what
anything is checked against.

Example (`guest_messages`): invite `0x12345678` with the secret
`0123456789abcdef1032`, heard at 192.168.1.20 port 47603 and ending at
1795312345, on the computer named Family PC, is

```text
https://remote.greg.tech/guest#0938NKR-04HMASW9NF6YY41J?at=192.168.1.20:47603&end=1795312345&name=Family%20PC
```

**The guest port.** A host hears guests on a UDP port of its own, 47603
unless its owner set another, on each address it has: its tailnet
address (which reaches a guest whose Tailscale account the computer was
shared with) and its local networks' (which reach a guest on the same
network; callers from other addresses are not answered there). The port
is opened when the host makes its first invite and closed with the last.
Any key completes the TLS handshake there (section 3.2), bounded as every
handshake is, and one purpose is heard: `guest`. Any other gets `bye`.
The host's own port (47600) is as it was: there, `guest` gets `bye`.

**A guest elsewhere on the internet.** For an invite made with
`elsewhere`, the host asks the default gateway to map one UDP port to the
guest port on its address towards that gateway: UPnP's Internet Gateway
Device, then PCP (RFC 6887), then NAT-PMP (RFC 6886). UPnP is first because
only it can read what the router already holds and whose it is, so a
forward someone made is never taken over and removed. The lease is one
hour, renewed at half of that. The public address and port go first in
the link's `at`. The mapping exists only while such an invite lives: it
is removed a few seconds after the last one ends and when the host stops,
and a host that crashed removes it at its next start, from a record
written before the router was asked. A mapping the router already holds
to this port under another name is someone's own forward: it is used and
never removed. While the router holds the port, and only then, the
listener on that local address hears callers from beyond the local
network. A router whose own outside address is private or in 100.64.0.0/10
cannot be reached from the internet: the host says so (`double_nat`,
`carrier_nat`) and leaves nothing mapped. The setting `guest-public` names
a port the owner forwarded by hand; the router is then not asked.

On IPv6 there is no NAT, so the host asks for a pinhole in the router's
firewall instead, beside the IPv4 mapping and independently of it: UDP to
the guest port on the public address its traffic leaves by, for an hour,
renewed at half of that. PCP is asked first, since its nonce means only the
host that made a pinhole can remove it, then UPnP's
`WANIPv6FirewallControl`, called from that same address. The gateway is the
default IPv6 route's. A router that answers neither may have no firewall,
so the address is named as `direct`; one that answers and refuses is
believed, and the address is not named. Either way the host listens there
and hears a caller from beyond the local network only while such an invite
lives. A pinhole the router holds goes first in the link, ahead of the IPv4
mapping; a `direct` address goes after it. A pinhole is removed like a
mapping, and from a record of its own after a crash. A plain invite names no
public IPv6 address unless the computer has no other address at all.

**The exchange**, on the first bidirectional stream of a connection to
the guest port. The guest is the client:

1. Guest to host: `fleet_hello` with purpose `guest`, no `fleet`, and
   `invite`.
2. Guest to host: `pair_start` with the name it gives itself in `name`
   (a person's word for the device, such as `Sam (iPhone)`) and its
   SPAKE2 message, side A. It does not wait for an answer to step 1.
3. Host to guest: `pair_start` with an empty `name` and its SPAKE2
   message, side B; or `bye` when it holds no such invite, the invite is
   over, or it would be the host's fourth guest.
4. Guest to host: `pair_confirm` with its proof.
5. Host to guest: `pair_confirm` with its proof, if the guest's was
   right; otherwise `bye`.
6. Host to guest: `guest_waiting` when a person must say so first, then
   `guest_welcome`; or `guest_welcome` at once, for the key the invite is
   bound to and for an invite made with `ask` false; or `bye`: the invite
   is bound to another key, the device was turned away, or nobody
   answered (this host waits two minutes).
7. The guest opens the control stream and says `hello`, as any viewer
   (section 4.3).

Every connection runs the whole exchange, a reconnect included: the
bound key proves the secret again each time, and is let in without
anyone being asked.

SPAKE2 is section 10.4's, with these inputs:

| Input | Value |
|---|---|
| Password | `paceremote guest v1` and a zero byte (20 bytes), the invite's number as 4 bytes, big-endian, then the secret's 10 bytes |
| Identity A | The guest's device key fingerprint: 32 raw bytes |
| Identity B | The host's device key fingerprint (the key it proved in TLS): 32 raw bytes |

and the proofs are HMAC-SHA256 under the shared key over the side's
label followed by this connection's TLS exporter value of 32 bytes, with
label `EXPORTER-paceremote-guest` and an empty context:

| Side | Proof message |
|---|---|
| Guest (A) | `paceremote guest device` (23 bytes) followed by the exporter value |
| Host (B) | `paceremote guest host` (21 bytes) followed by the exporter value |

So a guest that gets `pair_confirm` knows the host holds the invite, and
is the host whose key this connection showed; a machine in the middle
runs two connections and can pass neither proof on. Nothing seen in an
exchange lets anyone test other secrets offline: each guess is one
connection. No count locks an invite, since a stranger could trip it;
*non-normative:* this host writes one line in its audit log when an
invite passes 20 wrong proofs.

**What a guest gets** is the picture, the sound and its **seat**: what
it may send as input, which the owner changes at any moment
(`guest_grant`) and the host enforces where input is injected.

| A guest | By default | Changed by |
|---|---|---|
| Sees the picture | Of the screens the invite says (`screens`, section 5.7): the main monitor alone unless the owner chose otherwise | The owner, per guest: `screens` |
| Hears the sound | Yes | Nobody |
| Uses one game controller, the Guide button withheld (`gamepads` answers `on` with `slots` 1) | Yes | The owner, per guest: `controller` |
| Uses the keyboard and the mouse | No | The owner, per guest: `keyboard_mouse` |
| Clipboard, files, what the picture shows, the privacy screen, other viewers | Never | Nobody |

A guest's input events that its seat does not allow are dropped at the
host, and what it held when something is taken back is let go. A
controller it announces while `controller` is off is plugged in when
`controller` comes on. Streams a guest opens beyond its control and
input streams (the sharing channel, a file) are refused: stopped with
code 1. While the host can tell that the computer shows its sign-in
screen, its lock screen or a permission prompt (`showing`, section 5.2),
a guest is sent no picture and its input is dropped.

**A guest of one monitor** is sent the picture only while it shows that
monitor alone. The picture is one for every viewer, so while it shows
anything else (another monitor one of the owner's devices chose, every
monitor as one picture, a screen made for a viewer), while One Screen is
on (it moved every window onto one screen), and while that monitor is not
there (unplugged, or turned off), the guest is sent no frame, no pointer
and no cursor, its input and controller are dropped as they are at a
sign-in screen, and what it holds is let go. A monitor plugged in later
is never its, and its own `choose_monitor` is not heard. The host judges
this before it hands out each frame of something new, so no frame of
another screen reaches the guest. Its `monitors` (in `welcome` and as
the message) list that monitor alone, so it has nothing to switch to,
with none of the owner's choices (`fitted`, `join`, `privacy`,
`one_screen`), and `withheld` saying why while it is sent nothing. With
none of the owner's devices viewing and no guest seeing the picture, the
host shows the monitor of the guest here longest, when it is there. A
system service follows the same rule. Sound is the computer's and is not
held back.

When an invite ends, its guest's session is closed with code 10 and the
binding is forgotten: the link opens nothing again.

Test (`guest_proofs`): both sides accept each other's proofs with the
invite's secret; a wrong secret, another invite's number, another
connection's exporter value and a proof made in a joining exchange
(section 10.4) are each refused.

#### A Guest in a Browser

A guest without the app may watch in a web browser, with nothing
installed: the link's page (`apps/web`, docs/web.md) connects to the
computer itself over WebTransport (HTTP/3, RFC 9114, with the WebTransport
drafts browsers ship), on the guest port above. No relay, no other server,
and nothing of the invite reaches the page's own site: it is in the link's
fragment, which a browser never sends.

**One port, two protocols.** The TLS ClientHello's ALPN list decides,
before any TLS is set up: one that names `paceremote/0` is an app's,
whatever else it names, and gets the mutual TLS of section 3.2 as ever;
one that names `h3` and not `paceremote/0` is a browser's. The host reads
at most 8 KiB of the ClientHello for this and keeps nothing of it. Each
TLS setup then reads the same message from the start and accepts its own
protocol alone, so a caller that names one and speaks the other fails its
handshake. What a caller may do next is decided by the kind of connection
it then has, not by what it named. Only the guest port has the browser's
setup, and only while an invite lives and the owner's `guest-web` setting
is on (on unless turned off); anywhere else, and with no invite, `h3` gets
the handshake's `no_application_protocol` alert.

**The certificate.** A browser checks no device key, and can't be asked
to: it holds the computer to a certificate by its SHA-256 instead
(WebTransport's `serverCertificateHashes`). The host makes one for this
alone: ECDSA P-256, self-signed, in memory, from a key of its own that
signs nothing else, good from a day before it was made to twelve days
after (browsers take thirteen days at most). The link names it:

| Part | Value |
|---|---|
| `web` | The certificate's SHA-256, base64url without padding; two, joined by `,`, while the next one is about to take its place. Absent from a computer that takes guests in the app alone |

A reader ignores `web` as it ignores any part it does not know, so links
read as before in every app. Nine days after a certificate was made the
next is made, named in the links of invites from then on, and said to
every browser that is there (`guest_certificate`); an hour later it is the
one shown. An invite nobody used lasts a quarter of an hour, and a guest
that left comes back within as long or its invite is over, so no link that
still opens anything names only a certificate that is gone. With no invite
out, a certificate a day old is made again.

**The session.** The host sends its HTTP/3 settings (SETTINGS frame with
`SETTINGS_ENABLE_CONNECT_PROTOCOL`, `H3_DATAGRAM`, WebTransport's draft-2
and draft-7 settings, and no QPACK table) and answers one extended
CONNECT: `:protocol` `webtransport`, `:path` `/paceremote/guest`, and an
`origin` that is the project's page (`https://remote.greg.tech`) or one its owner
named. Anything else is answered 400, 403 or 404 and the connection
closed. Draft 14's settings are not sent: Safari then waits for flow
control capsules a computer need not send. Every limit holds before the
proof: a field section of 8 KiB, settings of 4 KiB, 64 fields, 8 streams
each way, a stream's window of 256 KiB and the connection's of 768 KiB, a
datagram buffer of 256 KiB. Before a stream's first frame, at most 16
frames of unknown kinds and as many bytes as that frame may have; on a
stream read past (QPACK's, the control stream after its settings), 64 KiB
in all (until the guest proved its invite, after which these two are not
counted); on the CONNECT stream after the answer, 64 KiB passed over and
1,024 frames and capsules. Past any of these the connection is closed with
`H3_EXCESSIVE_LOAD`. A unidirectional stream of a kind other than control,
QPACK or WebTransport is stopped with `H3_STREAM_CREATION_ERROR`, and a
connection with more than 16 refused streams is closed. The connection
carries one session; a second CONNECT is rejected. A computer holds 16
browsers past their handshake at once, 4 from one address (an IPv6 /64
counted as one), and closes every connection whose session does not open.
One past those counts is answered 200 and its session ended at once with
`CLOSE_WEBTRANSPORT_SESSION` carrying code 1 (`CLOSE_FULL`, section 4.5),
which a page can read where it can't read a status. Once a session is
open, the caller has two seconds to name a live invite in its `hello` and
`pair_start` (`guest::INVITE_NAMED_WITHIN`), inside the proofs' five. A
`bye` that refuses a guest carries the words of `guest::words::refused`;
a page keeps what it holds for an invite unless they say the invite is
over for it (over, wrong, another device's).

Inside it everything of this document is as it is on an app's
connection: the first WebTransport bidirectional stream is the exchange's,
the second the control stream, the first unidirectional stream the input
stream, in that order. Datagrams start with the session's quarter stream
ID (one byte, 0), so a host's are that much smaller than an app's:
`max_datagram − 1`, and fragments are cut to fit (section 7.2). The end of
a session is the WebTransport capsule `CLOSE_WEBTRANSPORT_SESSION` on the
CONNECT stream, with the code and reason section 4.5 gives, and the QUIC
connection closes after it. A browser says nothing of a stream until it
writes to it, so the page starts its input stream with a motion mark
naming no motion (type 11, all zeros), which moves nothing.

**The exchange.** As above, with these differences, so that no proof of
one kind is ever one of another:

| Input | An app guest | A guest in a browser |
|---|---|---|
| Password | `paceremote guest v1` and a zero byte, the number, the secret | `paceremote guest web v1` and a zero byte (24 bytes), the number, the secret |
| Identity A | The guest's device key fingerprint | The SHA-256 of the browser's public key, which `pair_start`'s `key` carries: P-256, made with WebCrypto, never readable by the page, kept by the browser so that the guest comes back as the same device |
| Identity B | The host's device key fingerprint | The SHA-256 of the certificate the browser pinned |
| Bound to | The TLS exporter value | The *binding*: SHA-256 of `paceremote guest web binding v1` and a zero byte, the certificate's SHA-256, the browser key's SHA-256, the browser's SPAKE2 message (33 bytes) and the host's (33 bytes) |
| Guest's proof | HMAC over `paceremote guest device` and the exporter value | HMAC over `paceremote guest web device` and the binding |
| Host's proof | HMAC over `paceremote guest host` and the exporter value | HMAC over `paceremote guest web host` and the binding |

The browser's `pair_confirm` also carries `viewer`: its key again, and its
signature (ECDSA P-256 with SHA-256, r and s, 64 bytes) over `paceremote
guest web key v1`, a zero byte and the binding. The host takes the proof
only when the MAC is right and the key is the one `pair_start` named and
signed. From then the guest is known by that key's fingerprint, and the
invite binds to it as it binds to an app's: the same rules, the same seat,
the same session.

Why this holds without an exporter: the browser finishes TLS only with
the holder of the certificate its link names, so a machine in the middle
would have to show another certificate, and then Identity B and the
binding differ and neither proof passes. The host's half of SPAKE2 is new
for every exchange, so a proof or signature recorded from one is worth
nothing in another. The browser's key signs only messages that start with
this context. A guess at the secret still costs one connection, and wrong
proofs count against the invite as an app's do.

Test (`guest_web_proofs`): the page's own code and the host's accept each
other's proofs; an app's labels, a joining machine's, another invite's
secret, and a browser that pinned another certificate are each refused.
Test (`a_browser_proves_its_invite_and_its_key`, over QUIC): the same,
and a signature by another key than the one named. Test
(`only_a_guest_port_with_an_invite_answers_a_browser`): the ALPN choice,
`h3` refused at the fleet's port and with no invite, and the Origin.

### 10.11 A System Service's Keys

A host installed as a system service holds its key where its owner's
programs cannot read it. Two statements let such a host use a key no
roster names yet.

**A key change.** A program running as the owner could have copied the
key before the service took it, so the service makes a new one and goes
on answering with the old one. It shows the new key in `fleet_welcome` as
`key_change`:

| Field | Value |
|---|---|
| `key` | The new key's SubjectPublicKeyInfo, DER |
| `proof` | ECDSA P-256 with SHA-256, as r and s of 32 bytes each, by the new key, over `paceremote host key change v1` and a zero byte, followed by the 32 bytes of the old key's fingerprint |

A client believes it only on a connection that proved the old key, and
changes nothing by itself. When its person asks (`pace rekey`), an admin
device signs a roster that gives the member the new key and puts the old
one on `removed`. It sends that roster to the host first, in a `sync`
exchange on a connection to the old key, because once it holds the roster
itself it no longer trusts that key. The host then starts again with the
new key.

**A vouch.** A service's owner joins a fleet with the viewing key they
hold, which is the joiner's TLS key, and the service's key stays with the
service. The joiner's `pair_confirm` carries `vouch` in place of `viewer`:

| Field | Value |
|---|---|
| `key` | The service's host key: its SubjectPublicKeyInfo, DER |
| `until` | Seconds since 1970 until which it stands |
| `proof` | ECDSA P-256 with SHA-256, as r and s of 32 bytes each, by that key, over `paceremote host vouch v1` and a zero byte, followed by the 32 bytes of the viewing key's fingerprint and `until` as a big-endian u64 |

The service makes a vouch only on an administrator's approval, for ten
minutes. An admin device accepts one whose signature verifies, that names
the key the joiner proved in TLS, and whose `until` is in the future and
at most an hour away. It then enrolls the vouching key as the member's
`host` and the TLS key as its `viewer`.

## 11. The Audit Log

### 11.1 Entries

A host's audit log records what each device did there: every viewing
session, take-over, SSH login and kept shell. It is a file on the host (`audit.jsonl` in its data folder), not
part of the wire, but someone checking a host needs its format.

The file is on the host, so anything running as the host's user (an SSH
login included) can rewrite it. Section 11.3 is what stands against
that: the fleet's other hosts keep each line as it is written.

Each line is one JSON object with these fields, in this order: `seq`
(u64, from 1, one more per line), `time` (UTC, `2026-11-18T14:03:09Z`),
`device` (the device's member name, or its key's fingerprint when the
roster does not list it), `node` (the caller's tailnet node, or its
address), `action`, `summary`, `result` (`ok`), `prev`, then, when
present, `key` (the fingerprint the caller proved in TLS), `step` and
`of` (optional; this host writes neither), and last `hash`.

`action` is `view` (a viewing session opened), `take_over` (a device
ended other devices' viewing sessions, Disconnect Others, with their
names as `summary`), `ssh_login` (once per SSH connection), `kept_new`,
`kept_attach` or `kept_end` (a kept shell of section 16 started,
attached to, or ended, with its name as `summary`), or one of the guest
actions (section 10.10): `guest_invite` (an owner's device made an
invite; `summary` says its number, its end, whether it asks and which
screens its guest sees),
`guest_join` (a device was let in; `device` is `Guest: ` and the name it
gave itself, `key` its key and `node` its address), `guest_grant` and
`guest_revoke` (what a guest may do changed; `summary` names the guest
and what), `guest_screens` (which screens a guest sees changed;
`summary` names the guest, what it sees now and what it saw), `guest_end` (an invite ended; `summary` says how: it expired,
it was ended, its guest removed and by whom, or a device behind it left
the fleet) and `guest_refused` (an
invite passed 20 wrong proofs, written once for it). Where a person at
the computer acted, `device` is `this computer`. Each line is written
before what it records happens. What the device then types or runs is
not logged, and a line that cannot be written stops nothing.

**Every field is capped before the line is hashed**, so that no line is
too long for the message that hands it to a witness (section 11.3): a
whole `summary` or `result` up to 64 KiB, and past that its first 64 KiB
followed by `… [<n> bytes in all, sha256 <hex>]`; `device`, `node`,
`action`, `key` and `step` the same way at 1 KiB. A line is at most
256 KiB; a longer one is never handed to a witness.

- `hash` is the lowercase hex SHA-256 of the line's other fields
  serialized as compact JSON in the order above, leaving out `key`,
  `step` and `of` when absent (as `serde_json` writes it: no spaces,
  non-ASCII characters as UTF-8, `"` and `\` escaped, control characters
  as `\n`, `\t`, `\r`, `\b`, `\f` or `\u00xx` with lowercase hex). It is
  computed over that re-serialization, not over the line's bytes, so a
  verifier must reproduce it exactly.
- `prev` is the previous line's `hash`; the first line's `prev` is 64
  zeros.

A line changed, removed or inserted breaks the chain from there on.
Lines removed from the end leave no trace in the file itself. The
file is created readable and writable by its owner only.
*Non-normative:* a host that leaves its fleet sets its log aside with
its keys, and the log it keeps in the next fleet begins again at `seq`
1 under its new key.

**Every line is signed by the host whose log it is.** `signature` is
base64 of that host's device key signature (ECDSA P-256 with SHA-256, as
in section 10.1) over the context `paceremote audit line v1\0` (25
bytes), the entry's `seq` as a u64 little-endian, and the lowercase hex
of `hash` as 64 ASCII bytes. The key is the one the roster gives that
host, so a copy of a line kept anywhere else is evidence of what that
host wrote: another computer of the fleet cannot invent an entry of this
host's log, move one to another number, or change a field of one. The
signature is outside the hashed bytes, so it does not change the chain.

Example (`audit_entry`), the first line of a log, `laptop` starting a
kept shell called `build`. The hashed bytes are the line without its `hash` and
`signature`; ECDSA is randomized, so the signature is shown as a
placeholder:

```json
{"seq":1,"time":"2026-11-19T16:21:35Z","device":"laptop","node":"laptop","action":"kept_new","summary":"build","result":"ok","prev":"0000000000000000000000000000000000000000000000000000000000000000","key":"sha256:4444444444444444444444444444444444444444444444444444444444444444","hash":"6d2c599125655003ed8dcb2f0576d5f220a7be869dfe90295f87a7f27e78565a","signature":"<base64>"}
```

### 11.2 Reading the Audit Log

A device holding the fleet's root key can read a host's audit log
(section 11.1) over the network. The roster cannot tell an admin from
any other viewer, so the request is signed with the root key.

1. A fleet exchange with purpose `audit`, the client waiting for
   `fleet_done` (section 4.2).
2. The admin opens the next bidirectional stream and sends
   `audit_read`, then finishes its side. It may send more, each on a
   stream of its own, until it closes the connection.

   | Field | Type | Meaning |
   |---|---|---|
   | `before` | u64, optional | Only entries whose `seq` is below this. Absent: the newest |
   | `limit` | u32 | How many entries, at most 200 |
   | `proof` | base64 | The root key's signature over the bytes below |
   | `of` | fingerprint, optional | Whose log. Absent: the answering host's own. Another host's device key: the copy of that host's log this one keeps as its witness (section 11.3) |

3. The host answers `audit_entries`, or `bye` (a host in no fleet, a
   proof that does not verify under its fleet's root key).

   | Field | Type | Meaning |
   |---|---|---|
   | `entries` | array | Up to `limit` entries before `before`, oldest first |
   | `total` | u64 | How many entries the log, or the copy, holds |
   | `intact` | bool | Whether the log's hash chain (section 11.1) is intact and the host's key signed every line; for a copy, whether everything it was handed fit what it held |
   | `problems` | array of strings, optional | What is wrong, in words, at most 20: where the chain breaks, or what a host handed its witness that did not fit. Absent means none |
   | `signer` | string, optional | In a witness's copy: base64 of the SubjectPublicKeyInfo of the host whose log it is (below) |
   | `earlier` | array of strings, optional | In a host's own log: base64 of the SubjectPublicKeyInfo of each key the host signed lines with before its current one, at most 16, each one its roster says became its current key (`rekeyed`, section 10.2). Absent means none |

Each entry has the keys `seq`, `time`, `device`, `node`, `action`,
`summary`, `result`, `step` (optional), `of` (optional), `prev`, `key`
(optional), `hash`, `signature` (optional) and `received` (optional):
as in section 11.1, with `summary` and `result` cut to 512 characters,
followed by `…` when cut. `received` (u64, seconds since the Unix epoch
by the witness's clock) is set in a witness's copy only: when the line
arrived.
`signer` on the message is base64 of the SubjectPublicKeyInfo of the
host whose log it is, as the answering host wrote it down from the
connection that handed the lines over; it is sent with a witness's copy
and left out of a host's own log, which the reader is already being told
over a connection pinned to that host's key.

**What a reader checks.** `prev`, `key`, `hash` and `signature` travel,
so the reader can hash the entry itself and verify that the host whose
log it is signed that `seq` and that `hash` (section 11.1). A copy whose
`signer` is not the key the roster gives that host, and any line in a
copy that host did not sign, is no evidence and is left out, named in
the reader's own words.

**A host whose key was replaced.** A system service that takes a host's
key over replaces it, and the roster records the change in `rekeyed`
(section 10.2); the log goes on under the new key. A line of the host's
own log signed by a key in `earlier` counts as the host's only where the
reader's own roster says that key became the host's current one, through
one change or several, and only for an entry numbered below the first
entry in the answer that the current key signed: a replaced key signs
nothing after its successor began. A key in `earlier` the reader's
roster does not vouch for counts for nothing, and the lines it signed are
reported as not the host's. A witness keeps what a host handed it under
the key that signed it (section 11.3), so a reader also asks each
witness for its copy `of` each earlier key its roster gives the host,
and checks that copy against that key. Where `summary` or `result` was cut the entry
will not hash to its `hash`: the reader then has proof that the host
wrote an entry with that number and hash, and the words shown are the
answering computer's rendering of it, so the reader prefers a copy whose
words do hash (the host's own log, usually) and never calls the
difference a change.

The signed bytes, 133 in all:

| Offset | Size | Name | Meaning |
|---|---|---|---|
| 0 | 25 | `context` | `paceremote audit read v1\0` |
| 25 | 32 | `exporter` | This connection's TLS exporter value with label `EXPORTER-paceremote-audit-read` and an empty context |
| 57 | 32 | `host` | The host's device key fingerprint, raw |
| 89 | 8 | `before` | u64 little-endian, all ones when absent |
| 97 | 4 | `limit` | u32 little-endian, as sent |
| 101 | 32 | `of` | The fingerprint of `of`, raw; 32 zero bytes when absent |

*Non-normative:* this host reads the file through once per request,
holding at most `limit` entries, one request at a time.

**Comparing.** *Non-normative:* an admin device reads each host's own
log and what every other host keeps of it, and keeps what each host's
own log said the first time it read each entry (a file a host, with the
time it was read). It shows each entry from the copy furthest from the
host it is about, a witness's first, then its own, then the host's, and
says so; an entry whose copy differs from the host's own log now, or
that the host's log no longer holds, is reported as changed or gone,
and shown from the copy. Only entries no older than the oldest the host
sent are compared.

### 11.3 Witnesses

A host's audit log is that host's word. So each host hands every line it
writes to the fleet's other hosts, its **witnesses**, which are awake
when the admin devices are not.

1. The sender connects to another host of its roster with its host key
   and runs a fleet exchange with purpose `witness` (section 4.2,
   "Another host's exchange"), waiting for `fleet_done`.
2. On each bidirectional stream it then opens, it sends `witness` and
   finishes its side; the witness answers `witnessed`, or `bye` with a
   reason.

   | Message | Field | Type | Meaning |
   |---|---|---|---|
   | `witness` | `lines` | array of strings, optional | Lines of the sender's log (section 11.1), each exactly as written, oldest first, at most 64, each at most 256 KiB (a longer one is refused, with every line after it). Absent: only asks what the witness holds |
   | `witnessed` | `seq` | u64 | The `seq` of the sender's newest entry the witness holds now, 0 for none |
   | `witnessed` | `line` | string, optional | That entry's line, exactly as it was handed over. The proof of the number: the sender checks that it is a line it signed itself at that `seq`, and ignores a number that comes without one. A witness is another computer, which may be the one that was taken over; unproved, it could claim any number at all and leave the sender numbering from nothing |

**What a witness keeps.** A file per sender, named by the sender's key,
of records in the order they came: the line, when it arrived by the
witness's clock, and what did not fit; and beside
it, in a file of its own, the sender's public key as the handshake gave
it, which every line in the file was checked against and which a reader
is sent as `signer` (section 11.2). Records are only ever added:

- A line that is not an entry whose `hash` is the hash of its other
  fields (section 11.1), or that the sender did not sign (its
  `signature` must verify under the key the sender proved in the
  handshake, over that entry's `seq` and `hash`), is refused with `bye`,
  with every line after it in the message. A witness keeps only what the
  host it is keeping for signed, so what it holds is evidence about that
  host and about nothing else: it cannot invent an entry of another
  host's log, move one of that host's entries to another number, or
  change a field of one.
- An entry numbered above the newest held is kept. If it does not follow
  that one (its `seq` skips, or its `prev` is not the held entry's
  `hash`) it is kept with that said beside it: entries never came, or
  the log before it was rewritten. The first entry a witness ever takes
  from a sender may have any number.
- An entry numbered at or below the newest held is the sender going
  back. The same line again is ignored; any other is kept beside the
  first as what the sender said later. What was held first is never
  replaced, and is what a reader is sent (section 11.2).

**What the sender does.** *Non-normative:* this host treats every other
host of its roster that has an address as a witness (the first four),
keeps a connection open to each that answers, tries one that does not
every 20 seconds, and reads its roster for them every 5. On a new
connection it asks what the witness holds and sends what its log has
after that, so a witness that was away is brought up to date. It leaves
out every line its own key did not sign, which the witness would refuse
with every line after it: a line written into the file by something
without the key, or one an earlier key of this host signed, which the
witness kept under that key when it was the host's. The witness's copy
shows the gap. If the witness holds a higher number than the
sender's log ends at, the log went backwards (its end was cut, or the
file replaced): the sender numbers its next entry after the witness's
newest, so a new entry is never taken for one already held; the witness
keeps it as an entry that does not follow, and the sender's own chain
shows the hole.

**What it does not do.** A host that is taken over can stop logging, or
log what it likes, from then on: witnesses keep what a host says, not
what it does. What it said before stays said. A program with a shell on a
host and on every one of its witnesses can rewrite every copy the hosts
hold; what an admin device already read stays with it. A fleet with one
host has no witness: only the admin device's own reading stands
beside the log.

## 12. Updates

Nothing on the wire updates a machine: each reads its own channel's
signed manifest and updates itself ([updates.md](updates.md)). A host
says the version it runs in `fleet_welcome`, so a device can show that a
computer is behind.

## 13. Compatibility

**The version number.** `version` in `fleet_hello` and `hello` must be
exactly 3. A host answers any other with `bye`, naming both versions, then
closes with code 11 and its software version (section 4.5), and also
answers with `bye` a `hello` that arrives on the first stream, where the
fleet exchange belongs. Viewers do not check the
host's `version`. The ALPN, `paceremote/0`, has not changed with the
version, so two incompatible peers still complete the QUIC handshake and
learn of the mismatch from the `bye`.

Version 3 is the first released version. Every field and message in this
document is part of it, and a peer that speaks it takes them all; a field
marked optional is one a peer may leave out.

**The 0.1.0 baseline.** A field is optional only where a peer of this
version leaves it out on purpose: a capability it lacks (`h264_recovery`,
`gamepads`), a state that does not hold (`no_picture`, `held_by`), an
empty list, or a value equal to its stated default (`scale`, `gives_up`).
Every other field is required, and a message without one is malformed.
Among them:

- `welcome`: `chroma`, `encoder`, `os`.
- `host_stats`: `rate`, and in it `reduced`, `queue_ms`, `loss_percent`
  and `scale_percent`.
- `fleet_welcome`'s `services`: `version`. It has no `wake` flag: every
  host takes wake requests.
- `pair_start`: `name` (empty from the admin).
- `wake_report`: `same_network`.
- An invite's state in `guests`: `seat`.
- `hello`'s `gamepads`: `rumble`.
- A wake card's facts: `os` and `adapters`, and each adapter's `kind` and
  `wake`.

**What a peer must ignore**, and does:

- Unknown fields in any JSON object.
- Missing optional fields: each takes the default its table gives.
- Datagrams with an unknown first byte, and the unused flag bits.
- Control messages it knows but has no use for in a viewing session: a
  host acts only on what section 5.2 sends viewer to host (and, from a
  guest, less: section 4.4), and a viewer only on what section 5.2 has it
  receive. The fleet exchange is the exception: there, a message out of
  place is answered with `bye`.

**What breaks a session today.** The JSON decoders are strict about
names they know:

- An unknown control message `type` is a malformed message: the stream's
  reader fails and the session ends (the host says the decoder's error in
  a `bye` and closes with code 11 and its software version; a viewer that
  can't read the host's message closes, and compares the version the
  host gave in `fleet_welcome`). The same holds for unknown values of a known field:
  a new `purpose`, `chroma`, sound state, clipboard `kind`,
  `action` or `state`. The one exception is the codec lists of `hello`:
  a host must skip names it does not know in `codecs`, `codecs_444` and
  `codecs_hw`,
  so a viewer may offer a newer codec beside the ones every host knows.
- An unknown input event type ends the session (section 6).
- That is why controller events (input types 7 to 10) go only to a host
  that accepted them in `welcome` (section 6.1).
- On a sharing stream, an unknown message ends that stream or the
  sharing channel, not the session.

So a new message or a new value of an enumerated field needs a new
protocol version, or a negotiation that keeps it from reaching a peer
that predates it (as `codecs_444` keeps 4:4:4 from a viewer that did not
list it). A new optional field does not.

**Updating one device at a time.** A host lists the messages it accepts
in `welcome.takes`. A viewer sends `preset` and `view` only if listed.
A host running 0.1.0 omits the list. The viewer then reconnects for a
preset change and waits for the next `hello` to report a window resize.
Viewers ignore names they don't recognize. A host that doesn't recognize
the kind 12 datagram (section 6.2) drops it and gets the same input over
the reliable stream.

**What a version says:**

- **Within a version**, a change only adds what the rules above let an
  older peer ignore or never receive: an optional field, or a message or
  value negotiated so that it reaches only a peer that asked for it.
  Anything an older peer would misread raises `VERSION`.
- **Across stable releases**, a release that raises `VERSION` also
  speaks the version of the stable release before it, so a fleet whose
  machines update one at a time stays reachable. 0.1.0 is the first
  stable release and speaks version 3 only; the second protocol a host
  answers in is built when a release first needs one.
- **Nightlies** keep the rules within a version, but two nightlies may
  differ in `VERSION`, and one nightly need not speak another's.
- The ALPN, `paceremote/0`, stays the same, so a mismatch is always
  learned from the `bye` described above rather than a failed handshake.

## 14. Test Vectors

The examples above are checked by these tests, which run with
`cargo test` (and `scripts/ci.sh`):

| Section | Vector | Test |
|---|---|---|
| 3.1 | Device fingerprint | `crates/pace-network/tests/vectors.rs`: `device_fingerprint` |
| 10.9 | A host's tag on a local network | `crates/pace-network/tests/vectors.rs`: `lan_tag` |
| 4.2, 4.3, 5 | `hello`, `welcome`, `fleet_hello`, `fleet_welcome` | `crates/pace-protocol/tests/vectors.rs`: `control_messages` |
| 6 | One input event of each type | `crates/pace-protocol/tests/vectors.rs`: `input_events` |
| 6.1 | A controller arriving, held and leaving | `crates/pace-protocol/tests/vectors.rs`: `gamepad_events` |
| 4.3, 6.1 | `hello` offering controllers, both `welcome` answers, `rumble` | `crates/pace-protocol/tests/vectors.rs`: `gamepad_messages` |
| 4.3, 6.2 | `hello` with `scaled_hevc`, the host's `welcome`, a button change | `crates/pace-protocol/tests/vectors.rs`: `input_datagrams` |
| 4.3, 5.2, 6.2 | `hello` on a metered link, the host's `welcome`, `metered`, a motion mark, a motion total datagram, a controller datagram with its earlier changes | `crates/pace-protocol/tests/vectors.rs`: `input_history_and_metered` |
| 6.2 | An input-stream tail repeat datagram (kind 12) | `crates/pace-protocol/tests/vectors.rs`: `input_repeat_datagram` |
| 5.2 | `showing`: the sign-in screen, a permission prompt, the desktop, a sign-in screen with shells behind it, and a desktop the host cannot read | `crates/pace-protocol/tests/vectors.rs`: `showing_messages` |
| 4.3, 5.2 | `welcome` from a host that scales, `display` | `crates/pace-protocol/tests/vectors.rs`: `display_messages` |
| 4.3, 5.6 | `hello` asking for a monitor, `welcome` listing two monitors, `choose_monitor`, `monitors` from X11 and from a Wayland portal, and a reader passing over a field it does not know | `crates/pace-protocol/tests/vectors.rs`: `monitor_messages` |
| 7.1 to 7.3 | A keyframe of 3 data fragments and 1 parity (XOR), each loss rebuilt | `crates/pace-protocol/tests/vectors.rs`: `video_keyframe_with_one_parity_fragment` |
| 7.3 | A frame of 7 data fragments and 2 parity, two losses rebuilt | `crates/pace-protocol/tests/vectors.rs`: `video_frame_with_two_parity_fragments` |
| 7.3, 7.5 | A viewer sent a share of a frame's parity: rebuilt, and the rest asked for | `crates/pace-protocol/tests/vectors.rs`: `a_share_of_the_parity_recovers_as_all_of_it_does` |
| 7.1 | A viewer moved to the host's second stream at a keyframe, and a late datagram of the first | `crates/pace-protocol/tests/vectors.rs`: `video_second_stream` |
| 7.1, 7.5, 7.8 | Following a move with nothing given up, a move whose keyframe was lost, a probe that moves nothing, and reports that go on sampling | `crates/pace-protocol/src/video/tests.rs`: `a_viewer_follows_the_host_to_its_other_stream_at_a_keyframe`, `a_move_whose_keyframe_was_lost_asks_for_another`; `crates/pace-protocol/src/report.rs`: `the_builder_follows_a_viewer_to_the_hosts_other_stream` |
| 4.4 | Which viewers get the second stream: a slow link, a format not decoded, and a guest that never changes what the owner's devices are sent | `crates/pace-host/src/picture/rungs.rs`: `a_guest_never_moves_the_owners_devices`, `a_device_rides_low_while_its_link_holds_under_half_the_best` |
| 7.4 | Resend requests | `crates/pace-protocol/tests/vectors.rs`: `resend_requests` |
| 7.1, 7.5 | A recovery request, given up and resending, and the HEVC recovery frame that answers it, decoded on from | `crates/pace-protocol/tests/vectors.rs`: `video_recovery` |
| 7.5 | Recovery: asked again until answered, then backed by a keyframe request; asked early beside resends when frames are lost whole; another viewer's recovery frame not taken; a whole recovery frame ending a wait it covers | `crates/pace-protocol/src/video/tests.rs`: `a_resend_that_never_comes_is_asked_again_then_given_up_for_a_recovery_frame`, `a_keyframe_answers_a_recovery_request_and_a_long_wait_asks_for_one`, `an_outage_asks_for_a_recovery_frame_beside_the_resends`, `a_whole_recovery_frame_ends_a_wait_it_covers` |
| 5.2 | `viewers`, `remove_viewer`, and an entry from a later host | `crates/pace-protocol/tests/vectors.rs`: `viewers_message` |
| 6.3 | The pointer's position, shown and gone | `crates/pace-protocol/tests/vectors.rs`: `pointer_datagrams` |
| 6.4 | A sensor datagram, `pad_features` and `pad_light` | `crates/pace-protocol/tests/vectors.rs`: `gamepad_sensors_and_lights` |
| 6.4 | When sensors are sent: a finger lifting at once and repeated, motion at its rate, a still controller quiet | `crates/pace-protocol/src/gamepad.rs`: `a_finger_lifting_goes_at_once_and_is_repeated`, `motion_is_held_to_its_rate_and_a_still_controller_goes_quiet` |
| 4.2, 5.2, 5.7, 10.10 | A guest's `fleet_hello`, `guest_waiting`, `guest_welcome`, `seat`, the messages an owner's device looks after guests with, `viewers` as an owner's device and as a guest are told it, and an invite link | `crates/pace-protocol/tests/vectors.rs`: `guest_messages` |
| 10.10 | An invite link written, read back, and refused when it is not whole | `crates/pace-protocol/src/guest.rs`: `a_link_reads_back_as_it_was_written`, `anything_that_is_not_a_whole_link_is_refused` |
| 10.10 | A guest's proofs, and what is refused in their place | `crates/pace-network/tests/vectors.rs`: `guest_proofs` |
| 10.10 | A guest in a browser: its proofs, made with the page's own code, and what is refused in their place | `crates/pace-network/tests/vectors.rs`: `guest_web_proofs`; `crates/pace-network/tests/web.rs`: `a_browser_proves_its_invite_and_its_key` |
| 10.10 | Which TLS a caller at the guest port gets, `h3` refused at the fleet's port and with no invite, and the page a session may come from | `crates/pace-network/tests/web.rs`: `only_a_guest_port_with_an_invite_answers_a_browser`; `crates/pace-network/src/web/hello.rs`: `the_protocol_offered_picks_the_path` |
| 10.10 | An invite link that names the computer's certificate | `crates/pace-protocol/tests/vectors.rs`: `guest_messages` |
| 10.10 | Which device an invite lets in: each refusal, an invite unused too long, used by another device or ended, three guests, twenty wrong proofs | `crates/pace-network/src/guest.rs`: `an_invite_opens_for_one_device_while_it_stays` and its neighbors |
| 10.10 | A guest's seat at the injector: what is dropped, and a grant taken back before the next event | `crates/pace-host/src/picture/hands.rs`: `a_guests_seat_is_enforced_where_input_is_injected` |
| 4.4 | Who views beside whom, who takes its own place, who is turned away at eight | `crates/pace-host/src/viewing.rs`: `a_full_screen_turns_away_all_but_a_device_already_there` and its neighbors |
| 7.3, 7.4 | Each viewer's share of a frame's parity, and the one store every viewer's resends come from | `crates/pace-host/src/picture/tests.rs`: `a_viewer_is_sent_its_own_share_of_the_parity`, `the_store_serves_resends_until_a_frame_is_too_old` |
| 5.2 | Host stats with the rate controller's state, and without | `crates/pace-protocol/tests/vectors.rs`: `host_stats` |
| 5.2 | Host stats from a host sending no picture; an unknown stage and an unknown field | `crates/pace-protocol/tests/vectors.rs`: `host_stats_without_a_picture` |
| 7.8 | Receiver report | `crates/pace-protocol/tests/vectors.rs`: `receiver_report` |
| 8 | Audio datagram | `crates/pace-protocol/tests/vectors.rs`: `audio_datagram` |
| 9.2 | Clipboard offer | `crates/pace-protocol/tests/vectors.rs`: `share_message` |
| 10.1 | Fleet ID | `crates/pace-network/tests/vectors.rs`: `fleet_id` |
| 10.2 | Signed roster, checked and tampered | `crates/pace-network/tests/vectors.rs`: `signed_roster` |
| 10.4 | Pairing proofs against an independent SPAKE2 run | `crates/pace-network/tests/vectors.rs`: `pairing_proofs` |
| 10.4 | A joining machine's proof of its viewing key, checked and changed | `crates/pace-network/tests/vectors.rs`: `pairing_viewer_proof` |
| 5.3 | `pair_confirm`, with and without `viewer` | `crates/pace-protocol/tests/vectors.rs`: `control_messages` |
| 10.5 | Join code, both forms | `crates/pace-network/tests/vectors.rs`: `join_code` |
| 10.2 | Which device may log in with SSH | `crates/pace-ssh/src/key.rs`: `only_listed_viewing_devices_may_log_in` |
| 11.2 | Who may read a host's audit log: the root key, over this connection and host, for this request | `crates/pace-network/src/audit.rs`: `only_the_root_key_over_this_connection_and_host_reads_the_audit_log` |
| 5.5 | `fleet_hello` with purpose `wake`, `wake_request`, `wake_report`, the magic packet, a newer host's card | `crates/pace-protocol/tests/vectors.rs`: `wake_messages` |
| 5.5 | A wake card signed, checked, changed and swapped; who may ask; the per-caller limit | `crates/pace-network/src/wake/mod.rs`: `who_may_ask_for_a_wake` |
| 5.5 | A card with too many adapters, a foreign broadcast address, a name with escapes; where a packet goes | `crates/pace-network/src/wake/mod.rs`: `a_card_is_refused_unless_it_describes_a_host`, `a_wake_packet_goes_only_to_a_local_broadcast` |
| 10.3 | Removal statement, checked and tampered | `crates/pace-network/tests/vectors.rs`: `removal_statement` |
| 10.7 | The recovery code, its key, two successions followed and tampered, a recovery proof | `crates/pace-network/tests/vectors.rs`: `recovery_code_and_succession` |
| 10.7 | Who may name a new root key or a new recovery key, and in what order | `crates/pace-network/src/recovery.rs`: `only_the_recovery_key_names_a_new_root_key` |
| 10.2, 10.7 | A theft and a loss without the network: which roster each device takes | `crates/pace-cli/src/recovery.rs`: `the_code_decides_who_holds_the_fleet_whatever_the_order`, `a_new_device_takes_the_fleet_over_with_the_code` |
| 4.2, 10.7, 11.3 | A key no roster lists with and without the code; another host's key | `crates/pace-network/tests/loopback.rs`: `a_stranger_needs_the_recovery_code_and_a_host_only_witnesses` |
| 5.3, 11.2, 11.3 | `fleet_hello` with purpose `recover` and `witness`, `recover`, `fleet_done` naming the fleet, `witness`, `witnessed`, `audit_read` of a witness's copy | `crates/pace-protocol/tests/vectors.rs`: `recovery_and_witness_messages` |
| 11.2 | `audit_entries` of a host's own log naming an earlier key, and of a witness's copy naming its `signer` | `crates/pace-protocol/tests/vectors.rs`: `an_audit_answer_names_the_keys_a_log_was_signed_with` |
| 11.2 | Which earlier keys an admin device counts: one its own roster says became the host's, before the current key began; not one the host names alone | `crates/pace-cli/src/activity.rs`: `an_earlier_key_counts_only_where_this_devices_roster_says_so` |
| 11.1 | One audit entry and its hash | `crates/pace-network/tests/vectors.rs`: `audit_entry` |
| 11.3 | What a witness keeps when a host sends its log again with other contents | `crates/pace-network/src/witness.rs`: `a_witness_keeps_what_came_first` |
| 11.2 | Which copy of an entry an admin device shows, and what it reports | `crates/pace-cli/src/activity.rs`: `a_copy_elsewhere_outlives_the_hosts_own_log` |
| 10.3 | What a host tells a removed key, and what that key may believe | `crates/pace-network/src/fleet/tests.rs`: `only_the_root_keys_statement_tells_a_device_it_was_removed` |

The test fleet's root key exists only for these vectors; its private
half was not kept. Nor was that of the throwaway key that signed the
removal statement of section 10.3.

### Checking an Implementation

`pace-conform` is a scripted peer for each role. It builds its messages
from this document's JSON and reads the video and sound headers by their
offsets, prints one line a step, and exits non-zero if any failed. A step
with nothing to check on that peer (no sound playing, no controller
offered) says `skip` and why.

```sh
# Plays a viewer against your host. The key is a device key its roster admits.
cargo run --release -p pace-conform -- host --at 127.0.0.1:47600 --key device-key.pem

# Plays a host for your viewer to open. The key is the one the viewer expects.
cargo run --release -p pace-conform -- viewer --listen 127.0.0.1:47600 --key device-key.pem

# Plays a computer that invited your viewer, and prints the link to open.
cargo run --release -p pace-conform -- viewer --guest --listen 127.0.0.1:47603 --key any-key.pem
```

A plain run against a host changes nothing there. **`--added-screen`** opens it
on a screen the host adds, turns it on its side and back (the screen made
again at each size, or a black picture and the reason), and stops if the
host shows one of its own monitors, for a computer whose real screens must
not be sent anywhere; with **`--privacy`** it also blanks the host's own
monitors and checks they stay blank through the turn. **`--hevc`** offers HEVC before H.264, to check a
host's HEVC recovery frames; it says `h264_recovery` either way, so an
H.264 host that makes recovery frames answers with one. **`--changes`** adds the
steps that do, so use it only on a computer you mean to test: it puts text
on the clipboard, saves small files named `pace-conform-*` in Downloads,
moves the picture between monitors, blanks them for a moment and makes an
invite. `--copy-on-host COMMAND` (a command that copies `$CONFORM_TEXT` to
the host's clipboard) adds what the host offers, and `--admin-fleet DIR` (an
admin device's fleet folder) signs a throwaway member in and removes it.
On either side, `--keep DIR` keeps what the peer sent, a file each, as
seeds for the fuzz targets ([fuzzing.md](fuzzing.md)).

| Covers | Against a host | Against a viewer |
|---|---|---|
| Connection | Handshake, another version refused, the exchange, `hello` and `welcome` | The exchange, `hello`, `welcome` |
| Video and recovery | A whole keyframe, a keyframe request, a resend, a recovery request answered by a recovery frame or a keyframe (it says which), a receiver report | A withheld fragment asked for, one rebuilt from parity, a gap that asks for a recovery frame or a keyframe, receiver reports |
| Control and input | Pings, the input stream, and that finishing it leaves the session up | Pings, the input stream (press a key during the run, or it says `skip`) |
| Sound | The answer in `welcome`, and datagrams as section 8 lays them out | Frames, and ones it must drop, leave the session up |
| Monitors | A well-formed list and an answer to every choice; with `--changes`, a monitor it lacks, each monitor, all of them, the privacy screen | A list that changes in the session |
| Controllers | The answer in `welcome`; a controller's life and what a host must ignore, or a state dropped when it offers none | Rumble for a slot it did not announce |
| Clipboard | With `--changes`, an offer fetched and put in place, the host's own offer, a stale fetch | An offer fetched and, with `--read-clipboard COMMAND`, on its clipboard |
| Files | With `--changes`, saved, a path in the name, too few and too many bytes, past the limit, an empty folder | With `--expect-files` and a viewer started with `--send-files A B`, one taken whole and one refused |
| Guests | With `--changes`, an invite, a wrong secret, the seat, the refused sharing channel, code 10, the dead link | With `--guest`, the proofs, the session, a refused channel, code 10 as final |
| The fleet | A device behind brought up to date, a forged and an altered roster refused; with `--admin-fleet`, a member added, removed (code 6), told by the root key's statement, and an older roster that undoes nothing | A forged roster not taken, read from what it says when it reconnects |

## 15. Known Gaps in This Version

Found while this document was written, and left as they are so the
document describes the code. Each is a candidate for the next protocol
version.

- **New names end a session.** Apart from the codec lists of `hello`
  (section 13), a message type or an enumerated value a peer does not
  know is a decoding error. New messages therefore need a version bump
  or a negotiation that keeps them from older peers.
- **The version is learned late.** The ALPN string does not carry the
  protocol version, so a mismatch is learned from a `bye` after the
  handshake, and a viewer does not check `welcome.version`.
- **A refused `hello` closes without a code.** The host sends `bye` and
  drops the connection, so the viewer sees close code 0 and relies on
  having read the `bye`.
- **A client describes its fleet before it has checked the host.** In a
  fleet, `fleet_hello` (the fleet's id and roster version) is sent before
  the host's key is checked against the roster.
- **A roster's `fleet` field is not checked.** Its `root` is, so this is
  an inconsistency, not a hole.
- **A resend request carries at most 256 indices,** and the encoder drops
  the rest silently. Receivers ask for the whole frame before reaching
  that, so nothing sends such a request today.
- **The audit log's hash covers a re-serialization of each entry,** not
  the line's bytes, so a verifier in another language must reproduce the
  serializer's exact output; and lines removed from the end leave no
  trace in the log itself (a witness still holds them, section 11.3).
- **A reader cannot check the words of a long entry,** only its number
  and hash: `summary` and `result` are cut to 512 characters on the way,
  so such an entry does not hash to its `hash` and the words shown are
  the answering computer's rendering of an entry it has proved exists.
  The reader prefers a copy whose words do hash and never calls the
  difference a change (section 11.2).
- **A witness's answer carries no signature of its own.** `witnessed`
  proves what the *sender* wrote, since the sender checks its own
  signature on the `line` it names, but nothing in it is the witness's
  word about having taken a line, so nothing a sender holds proves to a
  third party that a witness kept one. An admin device asks the
  witness itself.
- **Nothing prunes a witness's files.** A host of the fleet can hand
  over as many lines as it likes, and they are only ever added to.
- **Successions carry no fleet name.** Two fleets given the same
  recovery code could have each other's statements replayed; codes are
  made at random, one a fleet.
- **A device that follows a succession keeps no record of when.** The
  succession's own `time` is the signer's.

## 16. Kept Shells, Over SSH

SSH itself is outside this protocol (section 2): the host's SSH server
is a standard one, with device keys as SSH keys. One thing on it is
Pace Remote's own, and a second client (the phone app, say) needs it to
offer what the desktop app's terminal does: **kept shells**, which keep
running on the host when their connection ends, and which a device
attaches to again, getting the screen back. The host's code is
`pace_ssh::kept` (the request and the rule for who may) and
`pace_ssh::kept::host`; a client's is `pace_ssh::client::open_shell`,
which the desktop app and the phone app both use through
`pace_ssh::terminal`.

**The request.** On a session channel, a client sends `subsystem` (RFC
4254 section 6.5) with want-reply set, and a name of the form

```text
kept-shell@pace-remote <verb> [<name> [<new name>]]
```

words separated by one space. A `<name>` is 1 to 64 ASCII letters,
digits, `.`, `-` or `_`, chosen by the client (the desktop app uses
`tab-` and six hex digits). The verbs:

| Verb | Needs `pty-req` first | Does |
|---|---|---|
| `new <name>` | Yes | Starts a kept shell called `<name>` in the user's shell and attaches to it. Exit status 6 when the name is taken |
| `attach <name>` | Yes | Attaches to the kept shell `<name>`. Exit status 4 when there is none |
| `open <name>` | Yes | `attach`, or `new` when there is none (what `pace ssh --keep` sends) |
| `list` | No | Writes one line of JSON (below) and exits with status 0 |
| `end <name>` | No | Ends the kept shell `<name>` and exits with status 0 |
| `rename <name> <new name>` | No | Calls the kept shell `<name>` by `<new name>` from now on and exits with status 0. Status 4 when there is none, 6 when the new name is taken. Each attached client is told (a `Renamed` note, below) |

A host answers the subsystem request with success and then answers on
the channel, so the request's own outcome is on the channel:

- **Refused:** no data, a line `kept-shell: <why>` on the extended data
  stream (type 1, stderr), an exit status, EOF and close. The statuses:
  2 the request is not understood, 3 this device may not use kept shells
  here, 4 no kept shell of that name (it ended, or the computer
  restarted: the line says which when the host knows), 5 the host keeps
  as many as its settings allow (or none), 6 the name is taken, 7 a
  `pty-req` was needed, 8 the shell could not be started, or the host
  could not reach what holds its shells: try again.
- **Attached:** data. The first data is the screen as the host keeps
  it, written so a terminal that starts from nothing draws it: the
  scrollback (up to 10,000 lines) as lines that scroll up off the
  screen, each line the program wrote kept whole (up to 64 KiB), so a
  client of another width wraps it at its own; the main screen, then, when a program is on the alternate
  screen, `CSI ? 1049 h` and that screen, then the input modes the
  program set (application cursor and keypad, bracketed paste, mouse
  reporting) and the cursor. A client that already showed this shell
  must start from an empty terminal before drawing it. Then the shell's
  output as it comes; the client's data, `window-change` and pty size go
  to the shell as for any shell.
- **The shell ended:** an exit status, EOF and close, like any shell's.
  When the shell was ended rather than exiting (End from a device, idle
  for too long, SSH turned off, the device that opened it removed), a
  line `kept-shell: <why>` on the extended data stream comes first.
- **Let go:** the channel closes with no exit status when the client
  falls too far behind (256 chunks of output waiting), or when the host
  ends the connection (a removed device, SSH turned off: with an SSH
  disconnect message). The kept shell carries on; a client attaches
  again.

Closing the channel or the connection detaches; it never ends the
shell. Two clients may be attached to one shell; both get its output and
both may send data. The shell's terminal takes the size of the client
that most recently attached, sent `window-change`, or sent data, and the
size of the last one left when another detaches.

**Notes.** A host tells an attached client about the shell on SSH
extended data of type 2, one JSON object to a message, apart from what
the shell prints, so nothing the shell prints can pass for one. A client
ignores a note it does not know:

| Note | Fields | Says |
|---|---|---|
| `{"Size":{...}}` | `by` (string or null), `cols`, `rows` | The shell's size now, and the device whose it is when that is not this client's (`null`: this client's size is in use) |
| `{"Renamed":{...}}` | `name` | The shell is called this from now on: a client attaches by this name |

**What a shell is running.** The `job` field of `list` is the line the
person entered. A shell that prints prompt marks (OSC 133, as fish does
and bash or zsh can) is read at them: `B` where the input starts, `C`
where the command runs. Without marks the host follows the keys typed at
the prompt and reads the line off the screen. Text at the right margin
after a gap of three or more blank cells is taken for a right-hand prompt
and left out. A shell's folder (`cwd`) is what the system says of its
process; on Windows, a shell's own OSC 7 or OSC 9;9 comes first, since
PowerShell moves without changing its process's folder.

**Who may.** A request is refused (status 3) unless the session logged
in with a device key the host's current roster lists as a viewing device
and has not removed, read again at the request, and, for an existing shell, the shell was opened in the
fleet the host is in now. A kept shell ends
when the device that opened it is removed from the roster, or the host
leaves the fleet or joins another.

**A kept shell outlives the host's process.** The host hands its kept
shells to a process of their own on the same computer and asks it for
them ([architecture.md](architecture.md), "Kept shells"), so a client
whose connection dropped because the host restarted (an update, a
crash) attaches again when the host is back and gets the screen, with
what was printed meanwhile. Nothing of this is on the wire: the request
and its answers are the same. The `list` reply says whether it holds
(`outlive_host`). Where no such process can be started the host holds
the shells itself, and they end when it stops. A host that starts again
ends, before its SSH port opens, the kept shells whose device was removed
or whose fleet it left while it was down.

**The `list` reply,** one line of JSON:

| Field | Type | Meaning |
|---|---|---|
| `shells` | array | One object per kept shell of the host's current fleet, as below |
| `max` | integer | At most this many at once (10) |
| `hours` | integer | Hours a shell with no device attached lives (72) |
| `outlive_host` | boolean, optional | Whether the shells are held apart from the host's process and so outlive its restarts. Absent or false: they end when the host stops |

Each shell:

| Field | Type | Meaning |
|---|---|---|
| `name` | string | Its name |
| `opened_by` | string | The member name of the device that opened it |
| `opened` | integer | When, seconds since the Unix epoch |
| `attached` | integer | How many clients are attached now |
| `detached` | integer, optional | Since when none has been, seconds since the Unix epoch |
| `ends` | integer, optional | When it ends unless a client attaches first, seconds since the Unix epoch |
| `running` | string, optional | The program in the terminal's foreground: its command line (`make -j8 test`) on Linux and macOS, its program's name (`ping.exe`) on Windows; absent while the shell is at its prompt |
| `cwd` | string, optional | The shell's current folder, as the system keeps it for its process (on Windows a shell's own OSC 7 or OSC 9;9 first, above); absent where it cannot be read: what a client's file browser opens beside the shell |
| `job` | string, optional | The line entered at the shell's prompt that started what runs now, as the screen showed it (`while true; do make; sleep 60; done`, where `running` says `sleep 60`), at most 200 bytes; absent at the prompt and when the line could not be read. A client shows this in place of `running` when it is there |
| `cols`, `rows` | integer | Its terminal's size |

A reader ignores fields it does not know.
