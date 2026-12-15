# Security Policy

Pace Remote gives remote control of a computer, so security reports matter
more than most. Thank you for taking the time.

## Reporting a Vulnerability

Report it privately through GitHub: open the
[repository's](https://github.com/grpace/pace-remote) **Security** tab and
choose **Report a vulnerability**
([or go straight there](https://github.com/grpace/pace-remote/security/advisories/new)).
That opens a private advisory that only you and the maintainers can see.
Without a GitHub account, email remote@greg.tech with "Security" in the
subject. Do not open a public issue, pull request or discussion about it.

Include what you can of:

- **What an attacker gains,** in one sentence: "a viewer outside the
  list sees the host's screen", not a class of bug.
- **From where:** the tailnet, the local network, the internet (a port
  opened by its owner, or the guest port), the same device, a malicious
  host, viewer or guest, an AI agent on one of your devices.
- **How to reproduce it,** step by step, with versions
  (`pace-host --version`, `pace-viewer --version`, or the commit) and the
  platform of each device involved.
- **Any proof of concept,** logs (with your own tailnet name, addresses
  and login replaced), or a suggested fix.

You will get an answer in the advisory, where the fix is discussed with
you. Once a fix is ready, the advisory is published with credit to you,
unless you would rather not be named.

## Supported Versions

Only the newest release, stable or nightly, gets fixes. They go to
`main`, and from there into the next release; an older one is not
patched.

## Scope

In scope:

- Seeing or controlling a host, or logging in to it over SSH, without a
  key your fleet lists, or a guest getting more than its invite
  allows.
- Getting past the Tailscale `WhoIs` check (the host asking Tailscale who
  a caller is) on a connection that came over the tailnet.
- Reading or forging a device key or the fleet key.
- Forging or replaying a list, a join code exchange, or a
  recovery code's statement naming a new fleet key.
- An AI agent changing the fleet without the person, or a login that
  leaves no audit entry.
- Forging, replaying or downgrading a release manifest.
- A file dropped on the viewer landing outside the host's Downloads
  folder, or a file downloaded in the app's Files tab landing outside
  the folder it is saved in.
- Memory-safety bugs reachable from the network, including in the C
  shims.
- Secrets reaching logs, command lines or files.

Out of scope: an attacker who already has administrator rights on a
host, or on one of your devices while it is unlocked with a session open
([security.md](docs/security.md#honest-limits) says the design does not
defend against these); and someone holding your
fleet key, which by design can add devices, or its recovery
code, which by design can replace that key.

The model, and the limits it already admits to, are in
[docs/security.md](docs/security.md#honest-limits). A report that one of
those limits is worse than the document says is welcome. Problems in
Tailscale, FFmpeg, SDL or the NVIDIA driver belong with those projects,
though a note to us helps if Pace Remote makes one worse.
