# Contributing

Thank you for looking. Pace Remote is early and changes quickly, which
makes small, careful contributions count: a fix, a measurement on hardware
nobody here has, a run of something only built so far, a clearer
sentence. For anything larger than a small fix, open an issue first and
say what you want to change and why: [docs/architecture.md](docs/architecture.md)
may already have a plan the change should fit.

Security problems go through [SECURITY.md](SECURITY.md), never a public
issue. Questions about using Pace Remote go to its
[support page](https://remote.greg.tech/support); issues are for bugs and
ideas.

## Your First Hour

1. **Build it.** `git clone https://github.com/grpace/pace-remote`. On
   Fedora, the packages
   and commands are in [docs/development.md](docs/development.md#set-up),
   with `Xvnc` and `xterm` for trying changes; other distributions, macOS
   and Windows are there too. The Linux and Windows programs build on
   Linux (Windows by cross-compiling); the Mac programs and the iPhone
   and iPad app need a Mac. The first `cargo build --release` takes
   several minutes.
2. **Run it on one computer.** `scripts/standin.sh up` starts a stand-in
   fleet on your computer in a few seconds: two hosts on throwaway
   screens, a device that manages them and a second device,
   with no second computer and no Tailscale account. Then
   `scripts/standin.sh view studio` opens a host's screen, and
   `scripts/standin.sh app` the desktop app
   ([A Stand-In Fleet](docs/development.md#a-stand-in-fleet)). It is also
   how you will try your change. To see the steps a person takes
   instead, follow [Trying It on One Computer](docs/getting-started.md#trying-it-on-one-computer).
3. **Find your way.** [Where to Make a Change](docs/development.md#where-to-make-a-change)
   says which crate to open for which kind of change, and how one session
   flows through them.
4. **Pick something.** [Good First Changes](docs/backlog.md#good-first-changes)
   lists small, bounded changes, each with the file to start in. Say in
   an issue which one you are taking.
5. **Prove it and send it.** Run the real programs once, as stand-in
   devices, and look at the result
   ([Trying a Change](docs/development.md#trying-a-change)), run
   `scripts/ci.sh --quick`, and open a pull request. The template asks
   what you ran, on which platform, and for a screenshot of anything
   visible.

## How a Change Is Proven

This is a rapid development phase. A change is proven by running the real
programs once, end to end, and looking at the result, not by a matrix of
test cases. Deeper checking waits for the verification walks before a
release, so:

- **Say what you ran.** In the pull request, name the commands, the
  platform and what you saw. If you skipped checking something, add one
  line to [docs/verification.md](docs/verification.md) so the walks pick
  it up.
- **Write a test only where a mistake would be invisible and costly.**
  Today that means three things: the wire format (every client embeds
  `pace-protocol`, and a mismatch breaks peers you cannot see), loss
  recovery (a bug there shows as a rare stall nobody can reproduce), and
  security decisions: which key or caller is admitted, and which update
  is trusted (a mistake there is silent until someone exploits it). No
  tests for layout, option parsing or wording: a screenshot shows those.
- **Parsers of another machine's bytes are fuzzed.** The targets are in
  `fuzz/`, and [docs/fuzzing.md](docs/fuzzing.md) says how to run them
  and what each covers. A crash one finds is fixed with the input that
  found it as a test in the crate it was in: it is a wire-format or
  security case.
- **Outside those three, a test is not a contract.** If one blocks a
  sound change, change or remove it in the same pull request and say so;
  nobody will ask you to keep a test of layout or wording alive.
- **Performance is measured.** A change to capture, encode, transport,
  decode or present gets a `scripts/measure.sh` run before and after
  (`--encoder software` on a computer with no GPU encoder; say in the pull
  request which GPU and encoder ran). One run each way is enough while
  you work. The careful comparison beside Sunshine and Moonlight
  (`scripts/versus.sh`, which measures both the same way, median and
  tail) is for a release or a number going into the docs. Record a number in
  [docs/performance.md](docs/performance.md) when it moved, say on what
  hardware, and say a loss as plainly as a win.
- **Say how far it got.** "Run" in a pull request or a doc means the real
  programs ran. Say whether that was on real hardware or with stand-ins
  (a throwaway display, loopback, a virtual machine, the simulator): the
  README's status tables grade every feature that way
  ([What Works Today](README.md#what-works-today)).

## Rules a Change Must Meet

Each rule has its reason; if one gets in your way, say so in the issue.

- **Anything visible follows the [brand kit](brand/README.md),** because
  one kit is what makes the desktop app, the viewer and the phone app
  read as one product. Take colors, sizes and fonts from it, never
  invent them.
- **Title Case names things, sentence case says things.** Window titles,
  headings, buttons, menu items, tabs, field labels and statuses ("Ready",
  "SSH Off") are Title Case; descriptions, hints, notices and errors are
  sentence case. One rule across every app keeps them consistent.
- **Every feature reaches every platform** (Linux, Windows, macOS, the
  iPhone and iPad, Android) in the same change, in every role the platform
  has. With no machine to run one on, build it to fall back safely to what
  worked before and add a line to
  [docs/verification.md](docs/verification.md). Pace Remote is one product
  everywhere, and a gap found later costs more than one built now.
- **Errors are honest.** Say what failed and what the person can do: a
  refused key is not "couldn't connect", because a vague error sends
  someone to fix the wrong thing.
- **No GPL or AGPL code.** Never copy from or link a GPL or AGPL project
  (other game streamers and remote desktops, x264); reading them for ideas
  is fine. Pace Remote is Apache-2.0 and must stay usable under it. New
  dependencies must be permissively licensed: `deny.toml` is the policy
  and `scripts/ci.sh` enforces it.
- **Docs are checked, so a docs-only change can fail.** `scripts/ci.sh`
  (and `--quick`) has a Docs step: closed code fences, links and anchors
  that resolve, no trace of the product's old name, the brand kit's
  motion timings in each app, and `docs/protocol.md` and the settings
  sample against the code. Each
  failure says the file, the line and what to fix
  ([development.md](docs/development.md#the-docs-step) lists them).
- **Docs change in the same commit as the behavior,** so the docs never
  describe a program that no longer exists. Docs describe the present and
  mark each feature built or planned; user-visible changes update
  `README.md` too.
- **Docs are written for a stranger.** Someone who has never seen the
  project should follow them: explain a term at its first use, show the
  command, and say what was run. Never put a real hostname, tailnet
  name, address, user name or email in text or a screenshot: use
  examples (`studio`, `laptop`, `you`).
- **Secrets never appear** in logs, command lines, config files or tests,
  because those are copied and shared without anyone thinking of them.
- **Nothing blocks the frame path.** No allocation per frame where a
  reused buffer works, no logging per frame, no lock held across I/O:
  the stream's delay is the product.
- **Unsafe code stays small and at the edges** (FFI and shared memory),
  each `unsafe` block with a `SAFETY:` comment saying why it is sound, so
  a reviewer can check every one. C shims wrap a vendor API in a handful
  of functions and hold no policy.
- **Every protocol change starts in `pace-protocol`, with a test,** and
  updates [docs/protocol.md](docs/protocol.md). `pace-conform` checks a
  host or a viewer against it from outside
  ([how](docs/protocol.md#checking-an-implementation)).
- **Commits follow [Conventional Commits](https://www.conventionalcommits.org/)**
  (`feat:`, `fix:`, `docs:`, `perf:`, `ci:`, `chore:`, with an optional
  scope such as `feat(viewer):`), and the body says why, so the history can
  be read and the changelog written from it.
- **US spelling.**

If you use an AI coding agent, point it at [AGENTS.md](AGENTS.md): the
same rules, written for an agent, with the ones that keep its test runs
off your own desktop, sound, tailnet and Pace Remote data. Claude Code
reads it through `CLAUDE.md`, and `.claude/settings.json` sets
`PACE_STANDIN_ONLY=1` for it. Its changes meet the same rules as yours.

## Reporting a Problem

Open an issue with the bug template. It asks for:

- what you ran and what happened, with the exact message;
- `pace --version`;
- your operating system (and on Linux, the distribution and whether the
  desktop is X11 or Wayland), GPU and driver version;
- what **Copy for AI** copies where it went wrong (under the message, in
  Statistics, or beside System Health), or `pace doctor --for-ai` on the
  computer with the problem: the facts, built with no names, addresses or
  accounts in them, so they are safe to paste as they are;
- if asked, the full `pace doctor` on the host. It shows your tailnet
  name, address and login: replace them before posting;
- for a crash or a stall, the log with `RUST_LOG=debug`.

## Testing on a Computer Someone Uses

The programs fall back to whatever belongs to the person running them:
their Pace Remote data, their tailnet address, the desktop they are
sitting at and its sound. A trial must use none of it.
`scripts/standin.sh` takes care of that: every stand-in machine has its
own home folder and its own throwaway display (numbered 55 and up), and
`scripts/measure.sh` starts its own too. When you run a program by hand
instead, set `PACE_STANDIN_ONLY=1` first, so it refuses to start
without a folder, a display and an address of its own, and
`PACE_NO_AUDIO=1`, so it never records or plays the computer's sound:
`eval "$(scripts/standin.sh env)"` does both.
[The Guard for Real Data](docs/development.md#the-guard-for-real-data)
has the details.

## License

Pace Remote is under the [Apache License 2.0](LICENSE). Unless you say
otherwise, what you contribute is under the same license, as section 5 of
the license describes. There is no contributor agreement to sign.
