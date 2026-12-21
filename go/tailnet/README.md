# The Built-In Tailscale Node

## For Humans

Before one of your devices can open another, the two have to find each
other, and most home computers cannot be reached from outside the home at
all. Tailscale solves that. It is a separate product, from another
company, that joins your devices into a private network of their own,
called a tailnet: a private road that only your devices are on, wherever
they are. Its service introduces your devices to each other; what they
then send travels between them, encrypted.

Pace Remote can travel that road in two ways. Where the Tailscale app is
installed and connected, it uses that. Where it is not, or where you
choose so in Settings, Pace Remote uses a small Tailscale of its own, and
this folder is that piece: you sign in once to your Tailscale account, and
Pace Remote, and nothing else on the machine, joins your tailnet. It
installs no VPN and changes nothing of the computer's network.

Tailscale is the recommended way to reach a computer and not the only one.
A computer can also answer on your local network, or to the internet
through a router you have set up for it. Whichever road a caller takes,
the lock on the door is the same: a key on the signed list of your
devices, your fleet.

---

`pace-tailnet` is the Tailscale node built into Pace Remote: a device of
its own on a person's tailnet that lives inside Pace Remote and carries
only Pace Remote's traffic.

It is [`tsnet`](https://pkg.go.dev/tailscale.com/tsnet), Tailscale's own
embeddable node (BSD-3-Clause), written in Go, with a small amount of code
around it. The approach is the one NomadVNC's `go-core` uses (Apache-2.0,
the same author). Nothing here decides who may connect: the device keys at
both ends of every connection do, as on every other way in
([docs/security.md](../../docs/security.md)).

| Path | What |
|---|---|
| `node/` | The node: its control port, its relays, and tsnet's own local API and proxy |
| `cmd/pace-tailnet/` | The program a desktop runs: one for a data folder, shared by the host, the app, a viewer window and the `pace` command, and gone when none of them holds it or an update replaces it |
| `mobile/` | The same node inside the iPhone, iPad and Android apps, through gomobile |

## What It Serves

A program finds a running node by `node.json` in the tailnet folder (the
control port's loopback address and a token; only its owner can read it),
and holds the node by keeping a connection to that port open. Each line it
sends is one JSON request:

| Request | What it does |
|---|---|
| `hello` | Proves the program could read `node.json`. Always first |
| `state` | Whether the node runs and whether it was ever signed in. Starts nothing |
| `up` | Brings the node onto the tailnet: as the identity it has, or as far as waiting for a sign-in. `control` names a control server other than Tailscale's (headscale); `authkey` signs in without a browser |
| `sign-in`, `sign-out`, `forget`, `down` | Ask for a sign-in page; sign out; delete the identity; stop the node |
| `udp` | Opens a UDP port on the node's tailnet address and relays it to the program's own loopback socket |
| `tcp` | Listens on a TCP port of the tailnet address and hands each connection to the program's own loopback listener |
| `close` | Closes one of those. All of a program's close when its connection does |
| `quit` | Stops the node and its program, so that its identity can move |

Status and `WhoIs` come from tsnet's own local API on a loopback port, the
same one the Tailscale app serves, so the Rust side asks either with the
same code (`crates/pace-network/src/tailscale.rs`). Outgoing TCP goes through
tsnet's SOCKS5 proxy on that port.

**A relayed datagram** crosses a loopback UDP socket with 26 bytes in
front: the relay's 8-byte token, the tailnet address of the other end (16
bytes, IPv4 mapped into IPv6) and its port. QUIC on the Rust side therefore
sees each caller's real tailnet address, and the host asks `WhoIs` about
it. Each end's loopback socket is connected to the other, so the kernel
drops a datagram from any other program.

**A relayed TCP connection** begins with one line, `PACE-RELAY <token>
<ip:port>`, naming the caller. The token is the program's own, so its
listener believes that line from this node only.

## On a Computer With a System Service

The service holds the computer's one node, and starts this program with a
door for the account it was installed for (`--door-socket` and `--door-uid`
on Linux and macOS, `--door-file` on Windows; `node/door.go`). The owner's
programs ask the door where the control port is, and get a token that opens
less than the node's own:

- The socket stays open until the caller hangs up, because macOS names the
  other end of a Unix socket only while that end is open, and the caller
  checks that the service answered.
- `state`, `up`, `sign-in`, `udp`, `tcp` and `close`, and nothing else.
- `up` keeps a node that has signed in on its tailnet, whatever it names.
- Its own local API, answering only status, `WhoIs` and two preferences, and
  a SOCKS5 proxy of its own, each with its own credential.

## What It Opens on the Computer

| Socket | Where | What |
|---|---|---|
| UDP, one IPv4 and one IPv6 | Every interface, a port chosen at start | WireGuard and Tailscale's path finding |
| UDP, short-lived | Every interface, a port chosen each time | Asking the router for a port mapping (NAT-PMP, PCP, UPnP) |
| TCP | Loopback | The control port |
| TCP | Loopback | tsnet's local API and SOCKS5 proxy |
| TCP, two more with a door | Loopback | The door's own local API and proxy |

Everything the node serves on its tailnet address (the relays above) lives
inside the process, in tsnet's own network stack.

**Tailscale's peer API is compiled out** (`ts_omit_peerapiserver`). It serves
Taildrop and similar features, which Pace Remote does not use, and tsnet would
open it as a real TCP port: on every interface on macOS and Windows, and on
loopback on Linux. `scripts/build-tailnet.sh` sets the tag for every platform,
and a node built without it refuses to come up.

## The Mark on Its Packets

What the node sends is marked as real-time video (DSCP CS4), so Wi-Fi
carries it ahead of bulk traffic. Pace Remote marks its own sockets on the
other ways in, but here the packet on the air is the node's. Everything in
the tunnel shares the mark, SSH too. `node/mark.go` says how, on each
system. On a network that drops marked packets, Tailscale finds the direct
path silent and uses its relay, over TCP, which is not marked.

## What It Does Not Do

- It sends Tailscale no logs (`TS_NO_LOGS_NO_SUPPORT`).
- It installs no VPN and changes nothing of the system's network: the
  node's address exists only inside this process.
- It opens no sign-in page by itself. The page's address is handed back,
  and a person opens it. Choosing the built-in Tailscale starts nothing: a
  node with no identity contacts a control server only when asked to sign in.
- Under `PACE_STANDIN_ONLY` it signs in only to a control server that was
  named, so a trial never reaches a person's own tailnet.

## Building

```sh
scripts/build-tailnet.sh            # this machine, into target/release
scripts/build-tailnet.sh windows    # cross-compiled for Windows
scripts/build-tailnet.sh android    # the library the Android app carries
scripts/build-tailnet.sh ios        # the framework the iPhone and iPad app carries (on a Mac)
scripts/build-tailnet.sh tools      # gomobile and gobind, which the phones need
```

It needs Go, at the version `go.mod` names, and for the phones `gomobile`
and `gobind`, which `go.mod` pins as tools: `scripts/build-tailnet.sh tools`
installs those versions into Go's own `bin` folder. Nothing is installed
system-wide. A build from source that skips this runs as before, with the
Tailscale app only: the programs look for `pace-tailnet` beside themselves
and say so when it is not there. A release build never skips it: with
`PACE_CHANNEL` set, as the release workflow sets it, `scripts/package.sh`,
`scripts/build-android.sh` and `scripts/build-apple.sh` stop when it cannot
be built ([packaging](../../packaging/README.md#what-is-built)).

A build by hand needs the same tag:

```sh
cd go/tailnet
go build -tags ts_omit_peerapiserver ./cmd/pace-tailnet
go vet -tags ts_omit_peerapiserver ./...
go test -tags ts_omit_peerapiserver ./...
```
