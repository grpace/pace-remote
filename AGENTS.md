# Pace Remote: Guide for AI Coding Agents

Read this before changing anything. `docs/architecture.md` is the design
and the source of truth for what is built versus planned. A person
contributing with an AI assistant points it here; the same rules for
people are in `CONTRIBUTING.md`.

## 1. Stack and Layout

- `crates/pace-protocol`: the wire format. No I/O. Every protocol change
  starts here, with a test.
- `crates/pace-network`: QUIC (`quinn`), device keys and where they are
  kept (`keystore`), key pinning, and the fleet: roster, root key, the
  fleet exchange, pairing, the recovery code, the audit log's witnesses.
  Also the ways a computer is reached and what each asks of a caller
  (`reach`), which Tailscale is in use (`tailnet`, `tailscale`, `node`),
  finding computers on a local network (`lan`), guests (`guest`), asking
  the router for a port (`portmap`) and waking a sleeping computer
  (`wake`).
- `crates/pace-cli`: the `pace` command (fleet setup and changes, in
  `src/bin/pace/`), and the `pace_cli` library of fleet operations it
  shares with the app and the viewer.
- `crates/pace-app`: the desktop app, `pace-remote` (egui). It shows
  screens, terminals and files as tabs in its own window (sessions on
  `pace-client`, decoded with `pace-viewer`'s library), and launches
  `pace-viewer` (a screen in a window of its own) and `pace-host` from
  beside itself.
- `crates/pace-ssh`: SSH and SFTP with device keys: the host's server
  (`server/`), the client's ssh-agent, which keys are admitted and
  trusted, kept shells (`kept/`) and the process that holds them
  (`hold/`). With its `session` feature, the terminal and file transfers
  every app shares.
- `crates/pace-host`: the host. Capture, encode, input injection, and
  the screens it makes and blanks for a viewer (`src/display/`). Each
  platform's pieces have a folder: `linux/` (which chooses `x11/` or
  `wayland/`), `windows/`, `macos/`, and `system/` for the Linux and Mac
  system service that shows the sign-in and lock screens (on Linux it
  reads the screens from the graphics card, `kms.rs`, and draws them on
  the GPU, `gpu.rs`).
- `crates/pace-viewer`: the desktop viewer (Linux, Windows, macOS): one
  computer's screen in a window of its own, drawn straight from the GPU
  where it can be. Also a library the app uses: the FFmpeg decoder,
  sound, controllers. And computer use for AI agents (`src/agent/`):
  `pace look`, `click`, `type` and the rest, and the MCP server `pace mcp`,
  which the `pace` command hands to it.
- `crates/pace-measure`: measuring. The beacon `scripts/measure.sh` reads,
  and what the comparisons use: `pace-relay` (a shaped path), `pace-scene`
  (test pictures) and `pace-scope` (reads a timecode off any viewer's
  screen).
- `crates/pace-conform`: a scripted peer for each role, which checks a
  host or a viewer against `docs/protocol.md` from outside.
- `crates/pace-update`: release manifests (signing, verification, the
  rules for offering an update) and the `pace-release` tool CI uses.
- `crates/pace-clipboard`: this machine's clipboard as a host and a viewer
  both hold it (X11, data-control, Windows, a Mac's keeper process), and a
  claim on it for a large copy that is fetched only when something pastes.
- `crates/pace-sound`: receiving the host's sound: the adaptive buffer,
  Opus decoding and the resampler that takes up clock drift, shared by
  the desktop viewer and `pace-client`.
- `crates/pace-openh264`: which OpenH264 library may be used, the rule the
  host and the viewer share.
- `crates/pace-sign`: the connected sign's shared parts: the tray's mark,
  its words, and the link that lets the app's icon carry the host's sign.
- `crates/pace-brand`: the brand kit's tokens (colors, sizes, timings),
  fonts and mark, carried to the app and the viewer.
- `crates/pace-client`: the client side of a session, one implementation
  for every client (connection, the fleet exchange, loss recovery,
  reconnecting, sharing, monitors, sound, controllers): the desktop app
  and viewer call it from Rust, the phone and tablet apps from Swift
  and Kotlin through UniFFI. Also the flows a person walks through to change their
  fleet (`src/flows/`: steps, rules and every word, which the apps only
  draw), what Home, the sidebar and the Fleet table show of each computer
  (`src/home.rs`, `src/status.rs`), the last picture kept of its screen
  (`src/pictures.rs`), what a phone's typing sends (`src/typing.rs`) and the touch
  gestures of every device (`src/touch.rs`); see
  docs/architecture.md, "Flows", before adding a screen.
- `apps/apple`: the iPhone and iPad app (SwiftUI, VideoToolbox). Built on a
  Mac with `scripts/build-apple.sh`; see `docs/phone-apps.md`.
- `apps/android`: the Android app for phones, tablets and foldables
  (Kotlin, Jetpack Compose, MediaCodec). Built anywhere with
  `scripts/build-android.sh`; see `docs/phone-apps.md`.
- `go/tailnet`: the Tailscale node built into Pace Remote, the only Go in
  the product: Tailscale's embeddable node (`tsnet`) as the program
  `pace-tailnet` on desktops, and inside the phone apps through gomobile.
  Its README says what it serves.
- `fuzz/`: cargo-fuzz targets for every parser of another machine's
  bytes, a workspace of its own so the normal build never compiles it
  (`docs/fuzzing.md`).
- `third_party/`: vendored headers, and one Rust crate carried with a
  change (`vte`, the terminal parser, which every build uses in place of
  the published one). Each directory has a README naming the source,
  version and license.
- `packaging/`: what turns the programs into one file to install on each
  platform (`packaging/README.md`); `scripts/package.sh` runs it.
- `brand/`: the brand kit, the law for everything visible
  (`brand/README.md`). `crates/pace-brand` carries its tokens, fonts
  (Host Grotesk, Martian Mono) and mark to the app and the viewer.
- Shared UI behavior (which look a group of actions takes, what a field
  takes, how long a notice stays, large print, the lock chip) is decided
  in `pace-client` (`flow.rs`, `kit.rs`) or `brand/tokens.json`; each
  platform's theme constants are generated from the tokens
  (`scripts/tokens.py`) and checked against them, and the shared
  components are listed with their per-platform names in
  `brand/README.md`, "Parity".

## 2. Toolchain

- Rust stable, pinned by `rust-toolchain.toml`. Edition 2024.
- Crate versions move fast: read the installed crate's docs or source in
  `~/.cargo/registry` before relying on memory of an API.
- System libraries: SDL3 and FFmpeg (`libavcodec`, `libavutil`) headers.
  NVIDIA's libraries and OpenH264 are loaded at run time, never linked.
  OpenH264 is only ever Cisco's prebuilt binary, which carries its patent
  license: never build it from source into the host.

## 3. Commands

| Task | Command |
|---|---|
| Build | `cargo build --release` |
| Test | `cargo test` |
| Lint (must be clean) | `cargo clippy --all-targets -- -D warnings` |
| Format | `cargo fmt` |
| Headers without root | `scripts/fetch-dev-deps.sh` |
| The built-in Tailscale node (needs Go; the programs run without it, with the Tailscale app only) | `scripts/build-tailnet.sh [desktop\|windows\|android\|ios]`; `check` and `update` before every new version |
| Measure latency | `scripts/measure.sh` (see `docs/performance.md`) |
| Compare with Sunshine and Moonlight, same instrument and path | `scripts/versus.sh` (see `docs/performance.md`) |
| Time capture and encode alone | `pace doctor bench --display :55 [--encoder nvenc\|software]` |
| Check a host or viewer against the protocol | `cargo run --release -p pace-conform -- host --at ADDR --key PEM` or `viewer --listen ADDR --key PEM` (see `docs/protocol.md`, "Checking an Implementation") |
| Check a host's setup | `pace doctor` (`--json` for scripts, `--for-ai` to paste into an assistant) |
| Wake this computer's display and hold it awake, as a session does | `pace doctor wake --display :55 [--after SECONDS] [--seconds N]` |
| Make a screen as a viewer of that size would get, for a few seconds, and blank the monitors meanwhile | `pace doctor screen --display :55 --size 2420x1668 [--scale 200] [--privacy] [--then 1668x2420]` (see `docs/linux.md`, "A Screen the Viewer's Size") |
| Check what a system service can read of a Linux computer's own screens (the sign-in and lock screens) | `sudo pace doctor console` (`--shot FILE`; see `docs/linux.md`, "The System Service") |
| A stand-in fleet to try a change on: hosts, devices, an agent, the app | `scripts/standin.sh up` (`--help`; `--stores` gives each machine a keyring or a software TPM of its own; see `docs/development.md`, "Trying a Change") |
| Every check, as CI would | `scripts/ci.sh` (`--quick`, `--smoke`) |
| Build what a person installs: `.rpm`, `.deb`, the AppImage, the Windows installer, the Mac app | `scripts/package.sh rpm\|deb\|appimage\|windows\|macos` (`--in IMAGE` for a container; `check FILE --in IMAGE` installs and removes one; see `packaging/README.md`) |
| The Windows display driver (needs clang-cl and cargo-xwin's SDK; fetches the WDK) | `scripts/build-windows-driver.sh` |
| Lint the Windows build from Linux | `cargo xwin clippy --target x86_64-pc-windows-msvc -p pace-host -p pace-viewer -p pace-cli -p pace-app -- -D warnings` |
| Fuzz a parser of another machine's bytes (needs nightly and cargo-fuzz) | `scripts/fuzz.sh run TARGET [SECONDS]` (`list`, `build`; see `docs/fuzzing.md`) |
| Check the docs alone | `python3 scripts/check-docs.py` |
| Regenerate `THIRD_PARTY_NOTICES.md` | `scripts/notices.sh` |
| Recompile the viewer's shaders after changing one (`crates/pace-viewer/shaders`) | `scripts/shaders.sh` |
| Make the store listings' pictures from captures of the apps (needs Chromium and Pillow) | `scripts/store-pictures/build.py` (`--list` for the captures to take; see `scripts/store-pictures/README.md`) |
| iPhone and iPad app (on the Mac) | `scripts/build-apple.sh [sim\|device]` |
| Android app (needs the Android SDK and NDK) | `scripts/build-android.sh [emulator\|device\|check]` |
| The Android app in an emulator, against the stand-in fleet | `scripts/android-emulator.sh up AVD` (see `docs/phone-apps.md`, "Trying It in the Emulator") |
| Keep a Mac's permissions across builds from source | `scripts/mac-dev-sign.sh` (after `cargo build --release`, on the Mac) |

## 4. Rules

- **This is a rapid development phase: build, run it once, move on.** The
  maintainer's rule. Verification is not dropped: it is saved
  for end-to-end verification walks as the product nears a release, and
  bugs are otherwise found by using the application as it grows.
  - **When you skip verifying something, write it down:** one line in
    `docs/verification.md`, the list the walks work from.
  - **Write a test only when it is a must-have:** it guards something a
    person would not notice by using the app, and getting it wrong is
    costly. Today that means the wire format and loss recovery, the
    security decisions (which key or caller is admitted, which update is
    trusted), and little else. No tests for layout arithmetic, option
    parsing, message wording or anything a screenshot shows.
  - **Prove a change by running the real programs once,** end to end, and
    looking at the result. Not with a matrix of cases.
  - **A test that gets in the way of a change is deleted,** not
    maintained, unless it is one of the must-haves above.
  - `scripts/ci.sh --quick` before a commit; the full run before a merge.
    A push runs the quick checks itself and stops if one fails
    (`.githooks/pre-push`).
- **Every feature on every platform.** Pace Remote is one product on
  Linux, Windows, macOS, the iPhone and iPad, and Android. A feature is built for
  each of them in the same piece of work, in every role the platform has
  (a computer that is opened, a device that opens one), and it is not
  done while one of them lacks it. Having no machine here to run a
  platform on is never a reason to leave it unbuilt: build it, let it
  fall back safely to what worked before, give `doctor` or one command a
  way to check it on real hardware, and list what was not run in
  `docs/verification.md`. The only gap allowed is one the system itself
  imposes (an API that does not exist there, a permission only its
  vendor grants); the README's status table then says so in that cell,
  with the reason. A brief for a feature names every platform it must
  reach. The maintainer's rule.
- **Performance is measured, quickly.** A change to capture, encode,
  transport, decode or present gets one `scripts/measure.sh` run before
  and after on the paths it affects, with the load average beside each
  number; keep what helps and move on. Repeat runs only when a result is
  borderline. The careful comparison beside Sunshine and Moonlight
  (`scripts/versus.sh`: same instrument, path and content, median and tail
  over three runs) is for a release or a number going into public docs.
  `docs/performance.md` records what moved, and says where the project
  loses as plainly as where it wins.
- **Clean up after yourself.** Stop every process you started, remove
  scratch copies and stand-in fleets (on the Mac too), shut down
  simulators and emulators you booted, and delete temporary binaries and
  measurement folders before you finish.
- **Nothing blocks the frame path.** No allocation per frame where a
  reused buffer works, no logging per frame, no lock held across I/O.
- **Unsafe code stays small and at the edges**: FFI shims and shared
  memory. Each `unsafe` block says why it is sound.
- **C shims are thin.** They wrap a vendor API in a handful of functions
  and hold no policy. Logic belongs in Rust.
- **Never copy or link GPL or AGPL code** (other game streamers and
  remote desktops, x264). Read them for ideas only. New dependencies must be permissively
  licensed. FFmpeg is linked dynamically and only its LGPL parts are
  used. Every package that carries it bundles an LGPL build
  (`packaging/README.md`); a build from source links the system's FFmpeg, which on many
  distributions is configured with GPL parts and, on Fedora's
  `ffmpeg-free`, cannot decode H.264 on the GPU.
- **Secrets** live in OS secure storage or a vault provider. Never in
  logs, command lines, config files or tests.
- **Scaling has five rules** (docs/architecture.md, "Scaling and Display
  Density"): sizes come from the captured pixels, not desktop metrics; the
  host works in physical pixels; pointer positions travel as fractions;
  one transform serves both drawing and input; one stream pixel lands on
  one screen pixel by default. A change to capture, input or the viewer's
  layout is checked against them, at a display scale other than 100%.
- **Honest errors.** Say what failed and what the user can do. A refused
  key is not "couldn't connect".
- **Say what was run.** Reports and docs distinguish measured, tested and
  only written.

## 5. Conventions

- US spelling. Title Case for headings, buttons and menu items; sentence
  case for body text.
- In the apps and the viewer, Title Case goes wherever text names
  something: window and page titles, section headings, buttons, menu
  items, tabs, sidebar entries, switches and their labels, field labels,
  status chips and badges ("Ready", "SSH Off", "You're Here"), capability
  names ("See the Screen", "Run Commands"), dialog titles. Sentence case
  stays for text that says something: descriptions, hints, placeholders,
  notices, errors and confirmations. The maintainer asked for this across
  every app.
- Docs in the repository are written for a public reader and a new
  contributor: someone deciding in
  thirty seconds whether the project is worth their time, and someone who
  wants to fix one thing and send it in. Explain a term at its first use,
  show the command, keep `docs/README.md` (the index) and the README's
  links current, and never put a real hostname, tailnet name, address or
  email in text or a screenshot. The maintainer's rule.
- Docs describe the present. Mark each feature as built or planned.
- Crates and programs are named `pace-` and their role (`pace-host`,
  `pace-viewer`, `pace-protocol`); the command people type is `pace`.
  "Fleet" is the product's word for a person's devices, never a program's.
- User-visible changes update `README.md` and the docs in the same commit.
- A change to a moment a person goes through updates its entry in
  `docs/journeys.md` in the same commit, and is judged against that page's
  questions, not against how a screen looks.

## 6. Git

- Conventional commits (`feat:`, `fix:`, `docs:`, `chore:`, optional
  scope). The body says why.
- No AI attribution and no Co-authored-by trailers.
- Commit on the branch you were given, or a new one for the change. Never
  force-push or rewrite history someone else may have.
- Push by name (`git push origin BRANCH`), never `--all` or `--mirror`: a
  checkout can hold tool refs and other agents' branches that must not
  reach a remote.
- A checkout may be shared with other agents: stage your own changes by
  path or hunk and check `git diff --cached` before you commit.

## 7. Ask First

Ask the person you work for before:

- Pushing, opening a pull request, or making anything public.
- Anything that touches a real account, tailnet or fleet: signing in,
  adding a device to their tailnet, changing their own Pace Remote data.
- Deploys, and spending money.
- `cargo clean`, or deleting `target/` as a whole: it may hold kept output
  (measurements, packages) besides the build.

And keep tests off what is live on the machine you work on:

- **Displays.** Your desktop's own displays are live sessions. Tests use
  throwaway displays (`:55` and up, Xvnc or Xvfb).
- **Wayland.** On a Wayland desktop the host picks Wayland when
  `WAYLAND_DISPLAY` is set and no display was named, which would open the
  live desktop's screen-sharing dialog. Every test run of `pace-host` names
  its display (`--display :55`) or passes `--backend x11`, with
  `WAYLAND_DISPLAY` unset. A test of the Wayland host uses a private
  compositor, portal and PipeWire.
- **Your own fleet.** The programs default to their user's own data
  folder, tailnet address and desktop. `scripts/standin.sh` runs them as
  stand-in machines that have none of those; a program run any other way
  has `PACE_STANDIN_ONLY=1` in its environment (`.claude/settings.json`
  sets it for Claude Code; `eval "$(scripts/standin.sh env)"` elsewhere),
  so a forgotten `--data-dir`, `--display` or `--listen` is refused instead
  of landing on the real fleet.
- **Tailscale and the network.** The built-in Tailscale node signs in to
  a real tailnet. A test of it uses a control server of its own (a
  headscale on loopback, as `docs/development.md`, "The Built-In
  Tailscale", shows) and throwaway keys, never a real account; under
  `PACE_STANDIN_ONLY` the node refuses to sign in anywhere that was not
  named. Local Network puts a port and an announcement on the machine's
  real network: give it a port of your own (`--port`), and keep the run
  short.
- **Sound.** Sound is on by default, and the machine's speakers are real.
  Every test run of `pace-host` or `pace-viewer` sets `PACE_NO_AUDIO=1`,
  so the host never records what the machine plays and the viewer never
  plays it back. A test of sound itself uses a private PipeWire instance
  with null sinks, never the live one.
- **Other people's processes.** Other agents and people may be running the
  same programs on the machine. Stop only processes you started, by the PID
  you recorded (`setsid … & echo $!` records setsid's, not the child's),
  never by name.

## 8. Deliberately Missing

- The release workflow builds nightlies, and a stable draft when a `v*`
  tag is pushed. The nightly signing key is the repository secret
  `PACE_NIGHTLY_KEY`, with a copy the maintainer keeps offline; the public
  half is in
  `pace_update::TRUSTED_KEYS`. The stable key's secret half stays on the
  maintainer's own machine, in a file only the maintainer's account can
  read, and is never given to the workflow; stable manifests are signed
  there.
- Keys are kept in each system's own store (`pace_network::keystore`,
  docs/security.md, "Where Keys Live"), with three gaps: a host's key is
  sealed by the TPM or the Secure Enclave and not made in it, the macOS
  system service's key is a file only root can read (the Linux service's is
  sealed by the TPM through systemd where there is one), and
  where a system has no store a key is a file readable only by its
  owner. Under `PACE_STANDIN_ONLY` every new key is a file unless
  `PACE_KEY_STORE=auto` says otherwise, so a test never touches the
  person's keyring or TPM.
- A Linux machine builds and runs Linux only. Windows can be
  cross-compiled and linted there (`cargo xwin`) and run in a virtual
  machine; macOS and iOS are built and run on a Mac; Android is built
  anywhere and run in an emulator. A report says which
  of written, built and run applies to each platform.
