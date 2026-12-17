# Fuzzing

## For Humans

Any program that listens to a network has to read whatever arrives,
including data that is damaged or written on purpose to break it. Fuzzing
is how you find out what happens then, before someone else does.

A fuzzer is a tireless prankster. It feeds one part of Pace Remote
thousands to millions of garbled messages a minute, each a small twist on
the last, and watches for a crash, a hang or runaway memory use. A message
that causes one is kept as a test once the fault is fixed, so the same
mistake cannot come back.

Pace Remote has one of these for every part of its own that reads another
machine's data: video, the messages that run a session, the signed list of
your devices, the notice of an update, even what a router answers. It
matters because a computer you share is only as safe as the code that
reads what others send it.

This page says how to run them, what each one covers and what none of them
covers yet.

---

Each of them is a fuzz target: a small program around one parser, which
stops at the first input that makes it crash, hang or use too much memory.
The targets are in [`fuzz/`](../fuzz), built with
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) and libFuzzer, and
kept apart from the workspace so the normal build, clippy and tests never
compile them.

A peer here is anything across a network: a host or a viewer of your own
fleet, a guest, an admin device, the router on the local network, the
server an update comes from, the shell on a computer you opened. Some of
them are trusted to be who they say, but none is trusted to send only
well-formed bytes, and a crash in a host ends every session it holds.

## Running the Targets

You need a nightly Rust toolchain (libFuzzer's instrumentation is
nightly-only) and cargo-fuzz:

```sh
rustup toolchain install nightly
cargo install cargo-fuzz --locked
```

Then, from anywhere in the checkout:

```sh
scripts/fuzz.sh missing              # what this machine lacks to build them, if anything
scripts/fuzz.sh list                 # every target
scripts/fuzz.sh build                # build them all
scripts/fuzz.sh check                # type-check them all, as scripts/ci.sh does
scripts/fuzz.sh run control 600      # fuzz one target for 10 minutes
scripts/fuzz.sh run video 600 -jobs=2 -workers=2
```

`run` starts from the target's seeds (`fuzz/seeds/TARGET`) and from what
earlier runs kept (`fuzz/corpus/TARGET`), gives libFuzzer a 2 GB memory
limit and a 60-second limit per input (`PACE_FUZZ_TIMEOUT` sets another),
and uses the target's dictionary (`fuzz/dicts/TARGET.dict`) where there is
one. Anything after the seconds goes to libFuzzer as it is.
`PACE_FUZZ_TOOLCHAIN` picks the toolchain; without it the newest nightly
installed is used.

The same with cargo-fuzz directly, from `fuzz/`:

```sh
cargo +nightly fuzz run -O control corpus/control seeds/control -- -max_total_time=600
```

A target that finds a problem stops and writes the input to
`fuzz/artifacts/TARGET/`. To see it again, shrink it, and print it:

```sh
cd fuzz
cargo +nightly fuzz run -O control artifacts/control/crash-...    # once more
cargo +nightly fuzz tmin -O control artifacts/control/crash-...   # smallest input that still fails
cargo +nightly fuzz fmt -O reassembler artifacts/reassembler/crash-...   # a structured input, readable
```

A `slow-unit-...` file is a note, not a failure: libFuzzer writes one for
any input that took over 10 seconds by the clock on the wall. Every input
here runs in milliseconds, so run the file once more by itself. If it is
quick, the clock ran while the fuzzer did not: the machine was busy, or the
process was stopped and continued (a stopped fuzzer's time counts against
the input it was on, so to make room on a busy machine run short rounds and
wait between them, rather than stopping one).

Every crash found is fixed in the crate that owns the parser, with the
smallest input as a test there: these are wire-format and security cases,
which [CONTRIBUTING.md](../CONTRIBUTING.md#how-a-change-is-proven) counts
among the tests worth keeping. `fuzz/corpus/` and `fuzz/artifacts/` stay
out of git.

The local CI (`scripts/ci.sh`, without `--quick`) builds every target
without running it, so a change to a parser's API that breaks its target
fails there. It says `skipped`, and why, on a machine without a nightly
toolchain or cargo-fuzz.

## The Targets

Raw targets take the fuzzer's bytes as a peer would send them.
Structure-aware ones read the input as steps or documents and build the
bytes themselves, signing them with keys of their own where a signature
would otherwise stop everything at the door, so the code behind the check
is reached. Each one also checks what the code promises, not only that it
does not crash: what decodes encodes back the same, a name that passes
stays inside its folder, nothing signed by the wrong key is believed.

| Target | Kind | What it reads | What it checks beyond not crashing |
|---|---|---|---|
| `control` | raw | The control channel: length-prefixed JSON messages, the fleet exchange, `hello` and `welcome` included ([protocol](protocol.md#5-control-messages), sections 4 and 5), and everything a viewer works out from a host's monitors | A message decoded encodes and decodes to the same bytes |
| `share` | raw | The sharing channel: clipboard offers and fetches, files and drags (section 9), and a clipboard image judged from its header | The same round trip; every file name and folder a viewer sends comes out as one plain name ([below](#names-and-folders)) |
| `input` | raw | The input stream, cut anywhere by the network (section 6), a controller's button changes merged as the host merges them, and the same stream beside repeats of its own bytes (section 6.2), early, late and twice, through the host's merge of the two | Each event encodes back to its bytes; motion taken at once is capped; the merge hands out every event once, in the stream's order |
| `datagrams` | raw | Controller, sensor and motion datagrams, repeats of the input stream's tail beside pieces of a stream (which may say anything, or not be one) into the host's merge of the two, the pointer, receiver reports, resend and recovery requests, audio (sections 6 to 8), and the host's answer to a resend from its memory of sent frames | Each parses back from its own encoding; the merge holds less than one event however much is sent, and counts every byte of what it hands out once |
| `video` | raw | Any sequence of video datagrams, with time passing, into the viewer's reassembler and its receiver reports (section 7) | Polling ends; no frame is larger than the limit |
| `reassembler` | structure-aware | Real frames cut by the host's packetizer, then lost, reordered, repeated, corrupted and delayed, beside arbitrary datagrams, with the decoder refusing frames and the timing changing | A frame handed over is exactly the frame sent, header and contents |
| `av1` | raw | AV1 temporal units: their OBUs and sequence header | OBUs lie inside the buffer, in order |
| `nal` | raw | The phone and tablet apps' converter (`pace_client::nal`) of H.264, HEVC and AV1 frames, one after another | Every length prefix it writes covers what follows it |
| `sound` | raw | Audio datagrams in any order into the adaptive buffer, played out through the Opus decoder (`pace-sound`) | The playback speed is a number |
| `names` | raw | A file name or folder from a viewer, text made safe to show, an invite link, a guest's name, a hardware address | A safe name is one component, never `.` or `..`, nothing Windows would change; shown text holds nothing that moves a cursor; an invite link writes back the same |
| `roster` | raw | A signed roster, removal statement and offer as they arrive, before any signature is believed (sections 10.2, 10.3), and a roster's every question once read | (none: the signatures fail) |
| `roster_signed` | structure-aware | Rosters the fuzzer writes, signed with the fleet's root key, taken by a device's fleet folder one after another: checked, kept beside one signed apart, merged, written and read back | What the root key signed it takes; a roster adopted was one its check accepted; the folder always reads back |
| `codes` | raw | Join codes, recovery codes, fingerprints and the base64 keys a roster names (sections 3.1, 10.1, 10.5, 10.7) | Each reads back from what it writes |
| `pairing` | structure-aware | Joining with a code (SPAKE2 and the proofs), a joining host's viewing key, a host's new key and a service's vouch, a recovery proof, a chain of successions, and a host's wake card signed by the target's key (sections 5.3, 5.5, 10.4, 10.7, 10.11) | A pairing proof checks exactly when both sides used the same code; an opened wake card is the signer's and its facts pass |
| `certificates` | raw | The certificate a peer shows in the TLS handshake (section 3.2) | The fingerprint pinned (of the key `x509-parser` reads) is the fingerprint of the key the handshake signature is checked against (read by `webpki`) |
| `witness` | structure-aware | A host's audit log lines as a witness keeps them, read back as an admin device is sent them (section 11), with entries signed by the target as the host would | A witness keeps only lines its host signed; a reader proves only what the witness would take |
| `router` | raw | PCP and NAT-PMP replies, an SSDP answer, a UPnP description and its HTTP replies ([architecture](architecture.md#guests)), which anyone on a local network can send | A description never sends this computer's requests away from its gateway |
| `web` | raw | A browser's first TLS message at the guest port, read for its protocols before a TLS setup is chosen; its HTTP/3 settings, the request that opens its WebTransport session, and the capsules after it ([protocol](protocol.md#1010-guests)), which anyone who reaches the port sends | Nothing panics; a message is held to its limit before it is kept, and a ClientHello still arriving is never longer than one may be |
| `manifest` | raw and signed | A release manifest as downloaded, against the keys this build trusts, then the same manifest signed by the target's own key and decided on ([updates](updates.md)) | An update installs only for its channel, never from a nightly key on stable, never replayed, expired or older than what runs |
| `ssh_agent` | structure-aware | The ssh-agent's requests, built around the fuzzer's fields, and host certificates signed by the device key with the fuzzer's names and times, then changed ([architecture](architecture.md#6-ssh-and-sftp)) | The agent signs nothing but a login with its own key; an unchanged certificate is trusted exactly when it names the host and is in its time |
| `bitmap` | raw | A clipboard image from a peer as a Windows host or viewer puts it on its clipboard: a PNG turned into a bitmap, a bitmap into a PNG (`pace_protocol::bitmap`, built on every system for this target alone) | A bitmap it made reads back as a picture of the same size |
| `sftp` | raw | An SFTP packet as both ends read it (the `russh-sftp` decoder), file names carried as text and back, a kept shell's request and list | A name's bytes, Unix or Windows, come back the same |
| `terminal` | raw | A shell's output, read by the terminal parser both terminals use (`third_party/vte`), the host's copy of a kept shell's screen (`vt100`) and the app's terminal (`alacritty_terminal`) | No command is kept past `OSC_MAX` bytes ([why](../third_party/vte/README.md)) |

A few functions only the targets need are public only when cargo-fuzz
builds them (`#[cfg(fuzzing)]`): what a router answers in
`pace_network::portmap` (`pcp`, and `upnp::fuzzing`), and the Windows
clipboard's bitmaps in `pace_protocol::bitmap`, otherwise built on Windows
only.

### Names and Folders

`names` and `share` hold `safe_file_name` and `safe_folder` to more than
not crashing, since what they let through is joined to the host's
Downloads folder: the result is one plain path component, not empty, not
only dots, with no separator, drive, control code or character Windows
refuses, no leading space, no trailing space or dot, and at most 200
bytes.

## Seeds

Each target starts from real examples, in `fuzz/seeds/TARGET/`:

- the JSON and hex test vectors of [protocol.md](protocol.md#14-test-vectors)
  and the crates' `tests/vectors.rs`;
- what the real encoders, packetizer and signers make, and the sample
  streams in `crates/pace-viewer/probe`;
- what a stand-in session sent, kept by `pace-conform --keep`.

`fuzz/examples/seeds.rs` writes them all again:

```sh
scripts/fuzz.sh seeds                     # from the vectors and encoders alone
scripts/fuzz.sh seeds CAPTURED_DIR        # and what a session sent
```

To capture a session, start a stand-in fleet and run `pace-conform` against
its host, then as a host for a real viewer, each with `--keep`, which
writes every datagram, control message, sharing message and the input
stream the peer sent ([Trying a Change](development.md#trying-a-change)):

```sh
scripts/standin.sh up --hosts 1
L=target/standin/laptop/home/.local/share/pace-remote
scripts/standin.sh as laptop target/release/pace-conform host --at STUDIO:47600 \
  --key $L/viewer/device-key.pem --changes --admin-fleet $L/fleet --keep captured/host
scripts/standin.sh host studio stop
S=target/standin/studio/home/.local/share/pace-remote
scripts/standin.sh as studio target/release/pace-conform viewer --listen STUDIO:47600 \
  --key $S/host/device-key.pem --keep captured/viewer &
scripts/standin.sh view studio        # then press keys and click in its window
scripts/fuzz.sh seeds "$PWD/captured"
```

`STUDIO` is the host's address `scripts/standin.sh up` prints.

## What Is Not Covered

- **QUIC and TLS themselves** (`quinn`, `rustls`) are not fuzzed here:
  they read every packet before Pace Remote does, and their projects fuzz
  them. What Pace Remote adds to the handshake, pinning a key from the
  certificate, is (`certificates`).
- **Video decoding** is FFmpeg's or the platform's (VideoToolbox,
  MediaCodec), on frames the reassembler has put together. What reads a
  frame before a decoder does is covered (`av1`, `nal`).
- **Update archives** are checked against the signed manifest's SHA-256
  before anything opens them, so only a release the maintainer signed is
  ever unpacked; the manifest itself is covered (`manifest`).
- **The local network's announcements** go through the system's own
  mDNS (Avahi, Bonjour, Windows' DNS-SD); what Pace Remote reads of them,
  a tag, is a fixed shape checked whole.

## What Has Been Run

On Linux only, with one nightly toolchain; [verification.md](verification.md#fuzzing)
lists what is left for a person.

- **Every target for 10 minutes** (five 2-minute rounds each,
  four targets at a time on a busy machine, from the seeds and the corpus
  of the first campaign): no crash, no hang, no input slower than a
  second. Between 166 thousand runs (`reassembler`, which cuts and loses
  whole frames each time) and 55 million (`codes`) per target.
- **The first campaign** (15 minutes a target) found two
  things, both fixed with the input as a test in the owning crate:
  - `names`: a long file name was cut to its 200 bytes after it was
    trimmed and checked, so the cut could leave a trailing space or dot,
    or a name Windows keeps for a device (`pace-protocol`,
    `safe_file_name`).
  - `certificates`: a certificate whose key structure held bytes after
    the key was pinned by the part one parser read, while the handshake
    signature is checked against the whole. Nothing was let in by it (the
    handshake fails on such a key), but the fingerprint is now taken only
    from a whole structure
    ([protocol](protocol.md#31-device-keys-and-fingerprints)).

  It also left a dozen `slow-unit` files, of 20 to 60 seconds. Each runs
  in under 15 ms alone: the fuzzers had been stopped and continued to
  make room for other work, and the files match those pauses.
- **The seeds' session**: `pace-conform host --changes` against a
  stand-in Linux host (45 steps passed) and `pace-conform viewer` for the
  Linux viewer (14 passed), each with `--keep`.
