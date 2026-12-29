# Security

## For Humans

Pace Remote hands your computers' screens, keyboards and files to your
other devices, so the question that matters is who else could get them.
This page answers it in full, including what is not protected yet.

Think of each computer as a house on a private road. The recommended road
is Tailscale, a private network of only your devices, so a stranger finds
no door to knock on. At the door, the computer checks a list of the
household: your devices, together your fleet. The list is signed with a
key that stays on the devices you manage the fleet from, and asks for your
fingerprint, face or passphrase each time it signs.

A device on the list gets everything, as if you sat at the computer. A
device that is not on it gets nothing, whichever road it came by, unless
it is a guest: one device you invite to one computer, for as long as you let it stay.

If a device is lost, you strike it from the list, and each computer stops
admitting it once the new list reaches it. If the signing key is stolen, a
recovery code you keep on paper replaces it. Each computer keeps a record
of who came, with copies on your other computers.

No outside expert has reviewed any of this yet.

---

In order: what a computer exposes and to whom, what a device in your fleet can
do, where keys are kept, and what is not protected yet.
[How It Works](how-it-works.md) is the five-minute version.

This document uses the technical words: the **root key** is what the apps
call the fleet key, the **roster** is your fleet's list, a **host** is a
computer being opened, and a **viewer** is the device opening it.

Pace Remote is early software. **Its security has not been reviewed or audited
by anyone outside the project.** To report a vulnerability, see
[SECURITY.md](../SECURITY.md).

## In Short

| | Built today | Planned |
|---|---|---|
| Who can reach a computer | Devices on your tailnet, through the Tailscale app or the Tailscale built into Pace Remote. Where its owner turns them on: devices on its local network, and anyone who can reach a port its owner opened to the internet; while an invite lives, guests at their own port. Each over IPv4 and IPv6 | |
| Who is let in | Only devices your fleet's signed roster lists, whichever way they came. Over the tailnet they must also be the same Tailscale user's. A computer in no fleet admits nobody. A [guest](#guests) is one device you let in to one computer by an invite, until you remove it or it leaves | |
| What a device can do | See the screen, hear its sound, use its mouse and keyboard, share its clipboard, drop files, and over SSH run anything as the computer's user. A guest sees the monitor you chose (or all of them), hears and uses one controller; the keyboard and mouse only while you give them | |
| Where keys live | In the system's own store: TPM, Secure Enclave, Android Keystore, keyring or Windows data protection, and a file only your user can read where there is none | A host's key made in hardware |
| Who can change the fleet | Admin devices, whose root key asks for you before it signs. A recovery code, kept on no device, can replace that key | |
| Encryption | QUIC with TLS 1.3, both sides authenticated by pinned keys; inside WireGuard too on a tailnet | The same |
| What a device keeps of the screens it opened | One small picture a computer, its last, on that device alone; never a guest's, nor of a sign-in screen, a lock screen or a password field the computer reports. **Keep Last Pictures** turns it off and deletes them ([Last Pictures](#last-pictures)) | |
| Updates | Signed manifests checked against keys built into the programs, a nightly key and a stable one, with automatic rollback | |
| Record of who came | A hash-chained audit log on each computer, with copies kept by up to four others | |

## What Is Exposed, and to Whom

A host opens one UDP port, 47600 by default, and unless SSH is off, TCP 47601.
Where it listens decides who can reach it, and its owner decides where:

- **On its tailnet address**, where Tailscale is connected: the Tailscale app's, with
  the socket tied to the Tailscale interface, or the address of the Tailscale built
  into Pace Remote, which exists only inside that program. Only devices your
  tailnet's access rules allow can send it a packet. This is the default, and the
  only way on unless you turn on another.
- **On its local network's addresses**, when Local Network is on (`pace share set
  local-network on`). Off by default, with one exception: a computer that starts
  sharing with no tailnet in use would be reachable by nobody, so sharing turns it on
  and says so. A value its owner already set, off included, is kept.
- **On every address**, when Open to the Internet is on (`pace share set
  open-to-internet on`). Off by default, and the app asks you to read what it means
  before it turns on.
- **On loopback** with none of those: only programs on the same machine.
- **With `--listen`**, where you say, for trying a change on one machine.

`pace doctor` and This Computer say which of these a computer listens on now.

Nothing else listens on the network except a machine waiting to join (UDP 47602,
while it shows its code), an admin device offering the root key to one device (the
same port, for ten minutes), an admin device's roster door (UDP 47604, while one of its
programs runs, [below](#honest-limits)) and the guest port (UDP 47603, only while
an [invite](#guests) lives). Two things listen locally, each reachable only
by its user: the client's ssh-agent and the process holding kept shells. The
built-in Tailscale adds its WireGuard UDP ports on the network, and a control port
and its relays on loopback ([below](#the-built-in-tailscale)). There is no web interface, no relay or server of
ours, and no account.

**Every caller must prove its device key.** The connection is mutually authenticated
TLS 1.3. The caller must prove it holds a viewer key the roster lists and has not
removed. The roster is read at every connection, and an open session is put to it
again every five seconds and whenever a newer one arrives. A roster that cannot be read
admits nobody: it refuses new callers and ends open sessions, saying why. An unknown
key is refused in the handshake, unless the fleet has a recovery code: then it finishes the handshake and
gets nothing but the chance to prove the code. A removed key and another computer of
the fleet also finish it, each for one narrow purpose described below.

This check is the same code on every way in, and no way skips it: a listener cannot
be made without the policy that judges keys (`pace_network::Listener`), and a host gives
every listener it opens the same one. `crates/pace-network/tests/ways.rs` knocks on each
way with a key the fleet does not list.

## What Each Way In Asks

Beside the key, a host asks what the way a caller came by lets it know
(`pace_network::reach`).

| The way in | Who can send the host a packet | What is asked beside the key | What a stolen device key needs |
|---|---|---|---|
| **Tailscale**, the app or built in | Devices your tailnet's rules allow | Tailscale, whether the caller is a device of the same user (`WhoIs`) | To be used from one of your own tailnet devices |
| **Local Network** | Anything on the same network | That the caller's address is a local one | To be on your network |
| **Open to the Internet** | Anyone, wherever the port is forwarded | Nothing | Nothing more |

**Tailscale.** The host asks its Tailscale who owns the calling address. A device of
the same user is let in. On a host with Tailscale tags, which belongs to the tailnet
rather than a person, the tailnet's access rules decide, and `pace doctor` warns. A
device of another user, an address that is not a tailnet device, or a Tailscale that
does not answer means no. A service asks this before reading anything of the caller's
handshake. So a stolen viewer key must also be used from one of your own tailnet
devices, and signing in to your tailnet is not enough without a key your roster lists.
The check is the same through the Tailscale app and the built-in one: both answer the
same question over the same local API.

**Local Network.** Nothing on a local network says whose device is calling, so the
key is the whole check. What you add by turning it on:

- Anyone on the network can reach the port: a guest on your Wi-Fi, a device there
  that was taken over. They are refused in the handshake without a key, and it costs
  the host one handshake each, bounded as before.
- A stolen viewer key works from your network, not only from your own tailnet
  devices.
- The host says it is there. It announces a service, `_paceremote._udp`, with a tag:
  a hash of the fleet and the host's key, which a member can work out for each
  computer in its roster. An onlooker learns that a Pace Remote host is on the
  network and sees the same tag each time, not the computer's name, its key or its
  fleet (`pace_network::lan`).
- A caller from an address that is not a local one (10/8, 172.16/12, 192.168/16,
  link-local, IPv6 unique local, or an IPv6 subnet this computer is on) is turned
  away before its handshake is read, so a network that routes the port in from
  outside does not make this Open to the Internet by accident. IPv6 is heard on one
  socket for the machine, because its addresses change, and this check is what keeps
  that to the local network.

A device looking for a computer believes no announcement. What it finds is only
where to try: the computer there must prove the host key the roster lists, so a false
announcement costs an attempt and gains nothing. Only local addresses are kept from
one, and only a bounded number.

**Open to the Internet.** The host listens on every address of the machine, and you
forward the port from your router. Read this before turning it on:

- **Anyone can knock.** The port will be found and probed. The device key is the only
  lock. The handshake bounds below, and [the bar on an address that keeps
  failing](#an-address-that-keeps-failing), are what stand between the host and a
  flood.
- **Tailscale is not asked who is calling**, on this port or any other of the
  system's: one port cannot be bound twice, so the open listener takes the place of
  the Tailscale app's. A caller on your tailnet is then checked by its key alone too.
  (The built-in Tailscale's address is not the system's, and keeps its check.)
- **A stolen viewer key works from anywhere** until you remove that device.
- **SSH is open too**, on TCP 47601, unless SSH is off: a shell as you, behind the
  same keys. Only public-key logins by a roster key exist; there is no password to
  guess.
- **A flaw in the handshake code is reachable by anyone**, not only by your tailnet
  or your network. That code is `rustls`, `quinn` and `russh`.
- **Your address is not hidden** from whoever you give it to, and the host answers a
  stranger's handshake with its public key, as any TLS server does.

Use it for a computer you cannot reach another way, and turn it off when you can.
`pace doctor` flags it every time it runs.

**A device finding a computer** tries the tailnet first, then where the computer says
it is on the local network. It goes to a public address only when its person wrote
that address out for that computer: a name's answer cannot send a device's attempts
out to a stranger (`pace_network::reach::may_dial`).

### An Address That Keeps Failing

Every host keeps a count of failed proofs by address, on every way in and on SSH
(`pace_network::knocks`). A failed proof is a key the fleet does not list, a wrong
recovery code or a wrong invite, or an SSH connection from off the tailnet that ended
without proving a key, whether it held its place for the whole ten seconds it has to log
in, left before then, or offered a key and never signed with it. At the guest port it is
also a caller that proved no invite in time, one that is over or was another device's,
or nothing a guest speaks, and a browser that asked for no session the computer gives
([A Guest in a Browser](#a-guest-in-a-browser)). Eight within ten minutes
bar the address for a minute, and each further bar is twice as long, up to an hour. A barred address is
turned away before its handshake is read.

Three rules keep a stranger from using this against you:

- **A handshake that never finished is not counted.** Anyone can put your address on
  a first packet. A failed proof comes after the caller answered this host's own
  packets (TCP's handshake, for SSH), so the address is really the caller's.
- **A barred address still gets one try every 15 seconds,** after proving the address
  is its own. Several people can share one address behind a router, so your device
  gets in at its next try, and that clears the address.
- **An address one of your devices just came from is not counted for an hour.**

IPv6 is counted by /64, since one machine usually holds a whole one, here and in
every other count a host keeps by address (handshakes, SSH connections not yet logged
in, short answers). This machine's own loopback is never barred. The count is memory,
and a restart clears it.

### The Built-In Tailscale

For a machine with no Tailscale app, Pace Remote carries a Tailscale node of its own:
`pace-tailnet`, which is Tailscale's embeddable node (`tsnet`) with a little around
it ([go/tailnet](../go/tailnet/README.md)). Where the Tailscale app is installed and
connected, that is used and this is never started.

- **It is a device of its own on your tailnet,** signed in on Tailscale's page like
  any other. Pace Remote opens that page only when you press the button, and never
  sees your password. A computer nobody sits at signs in with an auth key from your
  tailnet's admin console, read from a file (`pace tailnet sign-in --auth-key-file`).
- **It carries only Pace Remote.** It installs no VPN and changes nothing of the
  system's network. Its tailnet address exists only inside the program.
- **What it opens on the computer:**
  - On the network, only UDP: one IPv4 and one IPv6 WireGuard port, on a port chosen
    at start. Traffic to the node's tailnet address is sealed with WireGuard keys.
    While it looks for a port mapping, a short-lived UDP socket asks the router, and
    the router may then forward the WireGuard port.
  - On loopback, TCP: the control port, and one port for Tailscale's local API and
    SOCKS5 proxy. A node held by a system service adds a second local API and proxy
    for the owner's programs.
  - No TCP port on the network. Tailscale's peer API (Taildrop and similar features,
    none of which Pace Remote uses) would otherwise listen on every interface on
    macOS and Windows, so it is left out when the node is built, and a build that
    still has it refuses to start.
- **It sends Tailscale no logs.** As with the app, Tailscale's coordination service
  still decides which devices are on your tailnet.
- **When no direct path exists, Tailscale's relays carry the traffic,** with the app
  or this node alike. A relay passes along WireGuard packets it cannot open, and the
  caller inside them still has to prove a device key the roster lists. The stream is
  then slower, since it takes the longer way.
- **Its identity is a file,** in the tailnet folder beside your fleet's, readable by
  your account only. A program running as you can copy it and be that device on your
  tailnet, as it could copy a device key kept in a file. It is not the fleet's lock:
  a copy gets nobody into a computer without a device key the roster lists.
- **The programs share it over loopback.** One runs for a data folder, and the host,
  the app and the `pace` command reach it through a control port whose token is in a
  file only your account can read. Datagrams cross a loopback socket that the kernel
  ties to the two programs, each with the caller's tailnet address in front and a
  token. Another account on the same computer cannot use it. A program running as you
  can, as it can use everything else of yours.
- **Its security fixes come with Pace Remote's updates,** not Tailscale's.
- **Key expiry applies to it** as to any tailnet device. Turn expiry off for a host.

**With a system service, the service holds the node.** Turning the service on moves the
identity out of your folder into the service's, as it does the host's key, and turning it
off moves it back. There is one copy, so no two processes are ever the same device.

- **Who can read the identity:** the service's account (`pace-remote` on Linux, root on a
  Mac, SYSTEM on Windows) and an administrator. Your own account no longer can, so a
  program running as you cannot copy it.
- **What your own programs get:** a door to the node. They can use the tailnet as this
  device, read its status and ask who a caller is. They cannot read the identity, sign the
  node out, delete it, or move a node that is signed in to another tailnet. Only its local
  API's status, `WhoIs` and two of its preferences are answered.
- **Who the door answers:** on Linux and macOS the kernel names the caller of a Unix socket
  in the service's own folder, and only the account the service was installed for is
  answered; the caller checks in turn that the socket is the service's. On Windows the door
  is a file in a folder only that account, the system and administrators can read.
- **What the door still allows:** a program running as you can listen on a port of this
  device's tailnet address, as any program can where the Tailscale app is installed. It
  cannot be this computer to your other devices, because they check its key. While a node
  still waits to be signed in, a program running as you could sign it in to a tailnet of
  its choosing; nobody on that tailnet gets in without a device key the roster lists.
- **No secret crosses a command line.** An auth key is read from a file and travels over
  the node's control connection; the identity moves between accounts over a pipe.

**Several of your devices at once.** Every device the roster admits may have a computer
open at the same time, up to eight, and each controls it: they are one person's devices,
and the roster is still the only thing that admits them. Each is told who else is there,
and the connected sign at the computer lists every one. A device may end the others'
sessions, only after its person chose Disconnect Others: each device whose session ended
is told which one did it, and the audit log records it. Before it is let in, a caller can learn the host's public key,
as with any TLS server.

## What a Viewer's Key Can Do

An admitted device can see everything on the shared display and send mouse and
keyboard input, as the user who runs the host. That is the same as sitting at the
keyboard. There is no view-only mode. It sees every monitor, except where a KDE Plasma
or GNOME host has to use the desktop's portal: there, the monitors the owner allowed in
its dialog. The same key logs in over SSH and SFTP.

**A screen made for a device is all that device sees.** A device that asked for an
added screen, or opened the computer as a second screen, is sent that screen or a black
picture, never one of the computer's own monitors: the screen may fail to appear at the
start, when the device turns and it is made again, after a sleep, or because something
else removed it, and the capture underneath may then be reading a real monitor. One
check decides what leaves the computer (`pace_host::display::withhold::verdict`, with
tests). While it withholds, the device is told why, can ask again, and its keyboard and
mouse reach nothing: a tap would land on a monitor it cannot see. The same holds under
the system services, whose helpers make the screen. A failure never lights blanked
monitors: on X11 and macOS they stay blanked as made screens come and go, on Windows a
new cover goes up before the old one comes down, and on Wayland desktops the monitors
are turned back on only once the new screen is there.

**Sound:** whatever the host's default output plays, unless `audio` is off.

**A microphone, the other way:** on a Linux host, and on a Mac whose
administrator added Pace Remote Microphone, a fleet device that turned on Use
My Microphone appears as a microphone programs there can record, unless
`microphone` is off. Nothing is recorded on a device until the person turns it
on, and a guest's is never carried. On a Mac the microphone is a plug-in in
the system's own sound server, which every account's programs can reach, so
the plug-in decides who may play into it: only a process that shows it a key,
and the keys are files that only the accounts an administrator turned it on
for can read (the account's own, and root's for the system service). The
plug-in holds their SHA-256 hashes and no key. Another account on the Mac, or
a sandboxed app, has no key and is refused. macOS lets any program join a
device that is already playing without asking the plug-in again, and mixes
what they all play, so the plug-in also looks at each program's sound before
that mix and keeps only the host's: one that joins while a host plays is
heard as silence ([macOS](macos.md#a-viewers-microphone)). Such a key lets a program on that
Mac speak as the microphone and nothing else: it opens no connection and
names no device.

**The clipboard**, unless `clipboard` is off at either end:

- Only what is copied during a session is sent, and only while the viewer's window
  has the focus. A phone sends its clipboard only when you press Paste. So a host
  learns nothing from a viewer's clipboard just by being connected to.
- A copy that is too large is reported, never silently dropped. The receiving side
  clears its clipboard only if it still holds what came from that same peer, so a
  host can at most remove what it put there itself.
- **An image is judged by the picture it declares.** `pace_protocol::share::png_refusal`
  reads the PNG header without decoding it, and refuses more than 40 million pixels
  before any platform code sees it.
- **What an offer starts is bounded** (`pace_network::share`): one fetch at a time, with
  a time limit, held to what was offered, and memory that grows with the bytes that
  arrive rather than the size announced.

**What is typed on a phone** shows in clear in the typing preview until the preview
empties. **Hide** at its end hides it, and the keyboard's suggestions with it. It is
never stored.

**Files**, unless `file-drop` is off: a viewer can write new files into the
Downloads folder of the host's user. Only the name's last component is kept, an
existing file is never replaced, and a planted link is not followed. Files over
`file-drop-limit` (4 GiB), or that would leave less than 1 GiB free, are refused.
Nothing dropped is opened or run.

The host runs as your user, not as root. The exceptions are the system services.

## Guests

A guest is someone outside your fleet, let in to one computer until you remove them or
they leave ([Using](using.md#guests)). The invite is not a membership: it never enters the roster,
and a guest's device holds no fleet key and is told nothing of your fleet.

**The invite** is a link: where to try, a number, an 80-bit secret and how long it waits
to be used. It is the address of a page on the project's site
(`https://remote.greg.tech/guest#…`), so a guest without the app learns what it is and
where to get it, but the invite itself is the address's fragment, after `#`: a browser
never sends a fragment to a server, so the site's server, its logs and its CDN never
see the secret, and the page sends no Referer. The page's own script reads it and hands
it only to the app (`paceremote://guest/…`). A message app that previews the link fetches
the page, not the invite; where a messenger keeps the whole link, the invite is as safe
as the conversation it was sent in, as it was before. The
computer that made it keeps it in memory only, so restarting the host ends every
invite. Its rules are decided in one place with no I/O (`pace_network::guest::Invites`):

- **One device.** The invite is bound to the key of the first device you let in. Any
  other device with the same link is refused from then on.
- **Fifteen minutes to use it.** Once its guest is in, it has no timer: a visit with a
  friend never ends by surprise. It ends when you remove the guest or end the invite
  (on any of your devices, the connected sign or `pace guest end`), or 15 minutes after
  the guest's last session closed, time enough to come back after a dropped connection.
  The guest is in plain view meanwhile: Guest Watching on every Session Bar and on the
  computer's connected sign.
- **Asked first,** unless you made it otherwise: the name a device gives is its own
  word, and you see it, with where it calls from, before it sees anything.
- **Three guests** on a computer at most.
- **Only while the devices behind it are yours.** An invite records the device that made
  it, and any device that let its guest in or gave that guest more. When the roster stops
  admitting one of them, the invite ends, with its guest's session and, if it was the last
  for someone elsewhere, the router's port.

**How the secret is proved.** It is never sent. The guest's device and the computer run
SPAKE2 with it, as a machine joining a fleet does with its join code
([protocol](protocol.md#1010-guests)), and each proves the result to the other with a MAC
bound to this TLS connection and both device keys, under labels of their own. So the
computer learns the caller holds the link, the guest learns the computer answering made
it, and neither proof passes on another connection or for joining a fleet.

**The guest port.** Guests are heard on a UDP port of their own (47603), open only while
the computer holds an invite and closed with the last. Any key completes the handshake
there, bounded as every handshake is, and one thing is heard: a guest's exchange. The
fleet's own port is unchanged: it refuses a guest's key as it refuses any key the roster
does not list, and so does every other computer of yours, and SSH.

**A guest from elsewhere.** Only when you choose For Someone Elsewhere does the computer
ask its router (UPnP, PCP or NAT-PMP) to open anything, and then only the guest port, for
UDP, to this computer. No request can name another port. The mapping lives while such an
invite lives: it is removed a few seconds after the last one ends and when the host stops.
What was opened is written down before the router is asked, so a host that crashes
removes it at its next start, and an hour's lease means most routers forget it anyway. A
caller from beyond the local network is heard at the guest port only while the mapping
stands, and only on the address it leads to. A forward someone else made on the router is
never changed or removed: UPnP is asked first because only it can read whose a mapping
is. An answer on the network cannot send the computer's requests anywhere but its default
gateway.

On IPv6 the same rules hold for a pinhole in the router's firewall: only UDP, only the
guest port, only this computer's own address, for an hour at a time, and taken away the
same ways. PCP is asked first there, since its nonce means nobody but the host that made a
pinhole can remove it. The link names the address the computer's traffic already leaves
from, which is a temporary one on systems that keep them, so an invite does not hand out
a long-lived address. A public IPv6 address has no NAT in front of it, so the computer
listens there with its own gate: a caller from beyond the local network has nothing of
its handshake read unless an invite for someone elsewhere is alive and names that very
address. A port forwarded by hand on IPv4 opens nothing on IPv6.

| Threat | What stands against it |
|---|---|
| The link is seen by someone else | One device only, 15 minutes to use it, you are shown who asks, and the connected sign names who is in. The site that serves the link's page never receives the invite: it is the address's fragment |
| Guessing the secret | 80 bits. SPAKE2 lets nobody test a guess offline, so each guess is a whole connection; no count locks an invite, since a stranger could trip it. Twenty wrong proofs are written in the audit log once |
| A machine in the middle, or something answering in the computer's place | Both proofs are bound to the TLS connection and to both keys |
| Input beyond the seat | A guest's events are dropped where the host injects input (`picture/hands.rs`), by what you allowed, read for every event. Taking it back stops the next one and lets go of what was held. The guest's app decides nothing |
| Screens beyond the invite | A guest of one monitor (the one you chose; "main" only where the system calls a monitor primary, or has one: with several and none primary, an invite to the main monitor is refused rather than given the leftmost) is sent a frame only while the picture shows that monitor alone: never another monitor, every monitor at once, an added screen, a monitor plugged in later, or its own once unplugged, and not while One Screen has gathered every window onto one screen. The host decides it (`pace_network::guest::sees`) before it hands out each frame of something new, and drops the guest's pointer, cursor, keyboard, mouse and controller with it. Its own requests for another monitor are not heard, and it is told of no other monitor. A monitor is the output its system names (`DP-1`, a Mac's display number): another monitor plugged into that same port is that screen |
| A sign-in screen, lock screen or permission prompt | A guest gets no picture, sound, pointer or input there, wherever the host can tell: a host that starts with the computer. Its gate (`picture/gate.rs`) is shut until the host has read that the screen is the desktop, and shuts again when the screen changes or cannot be named. What a guest holds down is let go the moment it shuts. On Windows the input helper also reads which desktop has the keyboard as it injects, and puts nothing of a guest's on any but the user's own; a guest's Ctrl+Alt+Del is not passed on |
| Reaching the rest of the fleet | The guest's key is in no roster. Other computers, SSH, files and the clipboard are not on the guest port; streams a guest opens for them are refused |
| One of your own devices, taken over, makes invites | It already had the whole computer, and the invite is in the audit log. Removing that device cuts its connection for looking after guests and ends every invite it made or vouched for |

**Honest limits.** Keyboard and Mouse is your hands at that computer: its files, a
terminal, and your other computers from it. A controller is not a sandbox (Steam's
desktop layout, a game with a browser). Every device looking after guests is shown each
invite's link, so a device you later remove may still hold the link of an unused invite
another device made. That invite lives on for up to its fifteen minutes, and asks you
first unless it was made not to: end the invites you did not make when you remove a
stolen device. A guest sees the whole of each screen it may see, notifications included, and hears all of the computer's sound. Its name is its own word, and its key the fact. While an invite lives, the
handshake code is reachable from wherever the guest port is: the computer's local
networks, its tailnet address (which Tailscale shows only to devices the tailnet admits
or the device was shared with), and, for an invite to someone elsewhere, the whole
internet. Your public address is in that link. A router that keeps no leases holds the
mapping until it is removed, so one that crashes and never runs again leaves it open, with
nothing listening behind it. A host cannot tell a lock screen from the desktop
unless it is the system service, so a guest of a computer shared only while you are
signed in sees your lock screen as it sees everything else.

### A Guest in a Browser

A guest without the app may watch in a web browser instead
([web.md](web.md), [protocol](protocol.md#a-guest-in-a-browser)). The rule for it is
that **a guest in a browser gets nothing a guest in the app does not get**, and the
computer, not the page, holds to it: it is the same invite, the same seat and screens,
the same session code, and the same proofs in kind. What is new is a second way through
the guest port's front door, so this is the argument for that door.

- **Who reaches it.** The same guest port, at the same addresses, with the same gates
  (local network, tailnet, the router's mapping for someone elsewhere). A browser is
  answered only there, only while an invite lives and `guest-web` is on (on by default).
  The fleet's own port, every other listener and a computer with no invite give `h3` the
  handshake's refusal, and the test suite checks both
  (`only_a_guest_port_with_an_invite_answers_a_browser`). Turning `guest-web` off ends
  every visit in a browser at once (with the words "this computer's owner stopped visits
  in a web browser"), turns away one still proving its invite, and takes the certificates out of
  every invite's link; the invites stay, for the app. A system service's gate on its
  listeners is asked before anything is made for a caller, a browser's TLS included.
- **Which TLS it gets.** The ClientHello's protocol list picks it before any TLS is set
  up. The reader takes at most 8 KiB, keeps nothing, and only picks; each TLS setup then
  reads the whole hello itself and accepts its own protocol alone, so naming one and
  speaking the other fails the handshake. Naming the app's protocol gets the app's
  mutual TLS, as ever. Naming HTTP/3 gets a certificate made in memory for browsers alone:
  never the computer's device key, which a browser can't be asked to check anyway. It is
  fuzzed (`web`).
- **What it can make the computer hold before it proves anything.** The handshake limits
  every caller has (four at once from an address, 64 in all, five seconds), then for the
  HTTP/3 before the session: settings of 4 KiB, a request of 8 KiB and 64 fields, no
  compression table, one session, 8 streams each way, windows of 256 KiB a stream and
  768 KiB in all, 256 KiB of datagrams, and five seconds more. What it says that this
  computer reads past (field compression's streams, frames and capsules of unknown kinds)
  is capped in count and bytes until it has proved an invite (a guest's visit may be
  long, and its browser's control streams are its own business from then on), a stream
  of a kind HTTP/3 has none of is stopped, and past any cap, or 16 refused streams, the
  connection is closed ([protocol](protocol.md#a-guest-in-a-browser)). A guest's messages before its proof
  are 4 KiB at most, for an app's guest too. **Every connection whose session doesn't
  open is closed**, and every task reading one of its streams ends with it: a connection
  holds nothing past its handshake that is not a session or on its way to one
  (`a_browser_that_opens_no_session_is_closed`). A computer holds 16 browsers past their
  handshake at once, 4 from one address; one past that is told the computer is full, in
  words its page shows (`a_browser_past_the_count_is_told_the_computer_is_full`). A
  place is not held for nothing: a caller has two seconds from its session to name a
  live invite (`a_browser_that_names_no_invite_is_let_go`), so holding one takes the
  link. Each failure that needs no invite to commit (HTTP/3 no browser speaks, a page
  that isn't the project's, no session within five seconds, no invite named in time, an
  invite that is over or another device's, garbage) is a strike in **the guest port's
  own count** (`knocks::guest_port`), which bars an address from the guest port alone:
  a stranger at the same café or behind the same carrier's NAT as a guest can't get
  that address barred from the fleet's port. A wrong proof, which takes the link, counts
  where the fleet's own port reads it, as an app guest's always has. Neither counts an
  address the owner's devices just came from ([An Address That Keeps
  Failing](#an-address-that-keeps-failing)). Chrome's Local Network Access asks its
  question before the connection is made, as Chrome describes it, so a guest who takes
  a while to answer holds no session open and is not struck for it (not run: headless
  Chrome never asks; [verification](verification.md#guests)). The guest port's handshakes run on a
  QUIC thread the owner's own streams don't start on, where there is more than one.
- **The page it came from.** The computer takes a session only from the project's page
  (`pace_protocol::guest::web::ORIGIN`, which invite links start with too) or one its
  owner named for trying a copy (`PACE_GUEST_WEB_ORIGIN`). A browser says truthfully which
  page asks, so another site can't have a visitor's browser knock here; a program that
  is not a browser can say anything, and still has the invite to prove. **Nothing on the
  page's origin may run a script but the page's own:** any other could register a
  service worker over it, use the keys it keeps and pass this check
  ([development.md](development.md#publishing-the-guest-page)). The origin is the project's site,
  `https://remote.greg.tech`, whose other pages are sent `script-src 'none'` and load
  nothing from another site.
- **Its proof.** Browsers give a page no TLS exporter, so the proofs are bound to what the
  browser itself held the computer to: the certificate's hash from the link, the
  browser's own P-256 key, and this exchange's two SPAKE2 messages. A machine in the
  middle would have to show another certificate, which changes the proof; the
  computer's half is new each time, so nothing recorded can be replayed. The browser
  signs the exchange with its key (made by WebCrypto, never readable by the page, kept
  by the browser, one for each invite so no two computers are shown the same key), and
  the invite binds to that key as it binds to an app's. A reconnect proves the invite
  again from the start: the page believes a `welcome` only after the computer's own
  proof on that connection. Every label
  differs from an app's and a joining machine's: neither proof passes as the other or as
  joining a fleet (`guest_web_proofs`, `a_browser_proves_its_invite_and_its_key`).
- **What it gets.** From then on it is a guest: the seat and screens the owner sets,
  enforced where input is injected and frames are handed out, no clipboard, no files,
  no microphone, nothing of the fleet. Streams it opens beyond its control and input
  streams are refused as an app's are. The page has no extra message to ask with:
  every control message it can send is one an app guest can, and is heard or ignored the
  same way.
- **What the page sends where.** The invite is the link's fragment, which the browser
  never sends to the page's site; the page reads it, takes it out of the address bar
  (it stays out of history and off a shared screen; the tab keeps it for a reload), and
  sends it nowhere but to the computer the link names, over a certificate the link
  names first. One the computer names later is taken only if it is a certificate's
  hash, kept under the link's own hash (nothing else finds it), and tried after the
  link's. The key and that certificate are deleted when the invite is over for this
  browser (it ended, the guest was removed, another device holds it, the link is
  wrong) and kept through every passing refusal (a full computer, visits in a browser
  turned off for a while), since the invite is bound to that key and only it lets the
  guest back in. Its Content-Security-Policy loads nothing from
  another site, its scripts are its own and start only through its Trusted Types
  policy, and it sends no Referer ([development.md](development.md#publishing-the-guest-page)).
- **What a computer can do to the page.** A host is believed about the picture, not
  about the guest's browser: the page decodes no more than 32 frames behind (a keyframe
  starts it again), draws nothing larger than 8,192 pixels a side, takes one `welcome`,
  opens sound only where it said it could, keeps 25 sound frames waiting at most, draws
  a pointer shape of 256 pixels a side at most and no more often than every 50 ms, and
  shows a computer's words as the apps do (no control or invisible characters, cut
  between characters).

| Threat | What stands against it |
|---|---|
| A stranger's bytes reach new code before any proof | One reader picks the TLS setup and keeps nothing; the HTTP/3 before the session is bounded in bytes, fields, streams and time, and fuzzed |
| A caller names one protocol and speaks the other | Each TLS setup accepts its own protocol alone: the handshake fails |
| The page is a copy that sends the invite elsewhere | Only the project's page is taken as the Origin; a link opened on another page is that page's doing, and it still can't prove the invite to anyone but the computer that made it without the secret, which the person gave it |
| A machine in the middle with a certificate of its own | The proofs are bound to the certificate's hash, which the link names and the browser checks |
| A browser's key is copied | WebCrypto keeps it unreadable to the page; another device with the link and no key is a new device, which the invite refuses once used |
| A caller opens connections and never a session, to hold the computer's memory | Each is closed when its session doesn't open, its stream tasks with it; 16 browsers at once, 4 from one address; each failure a strike |
| A caller floods the streams the computer reads past | Bytes, frames and refused streams are capped per connection; past a cap it is closed |
| A reconnect is let in without the computer proving itself | The proof is per connection: no `welcome` is believed before the computer's proof on that one |
| A computer tells the page a certificate to use later | Only a hash is taken, kept under the link's hash, tried after the link's own, and deleted when the invite is over for this browser |
| A stranger holds every place for browsers | Two seconds to name a live invite, which takes the link; a strike for each that doesn't, in the guest port's own count |
| A stranger behind a guest's public address gets it barred | What needs no invite to do is struck at the guest port alone, never at the fleet's |
| A computer floods the guest's tab | Decoder queues, picture size, sound, pointer shapes and repeated welcomes are bounded on the page |
| Another script on the page's origin | The page must be served from an origin of its own; its scripts start only through its Trusted Types policy |

**Honest limits.** The page is fetched from a web server and runs in the guest's
browser: whoever controls that site, or the guest's browser, controls what the page
does with the link the guest opened, as they would with any page. A certificate for
browsers lasts twelve days and the next is made three days before, so a link copied out
of a visit long after it began can name one that is gone; the visit itself is told the
new one. Chrome asks before a page from the internet reaches a device on a local
network; a guest who says no is told how to allow it. **The browser's history keeps the
link as it was opened, invite included:** Chrome 156 and Firefox both record the
address with its fragment before the page can take it out of the address bar, and no
page can remove a history entry. Anyone who reads that browser's history later holds
the link: an invite already used lets in only the device it was bound to, and one not
yet used lets in whoever uses it first, so a guest on a shared computer opens it in a
private window or clears it from history afterward.

The audit log records each invite (who made it, until when, where it is heard, which
screens its guest sees), each arrival (the key, the name given, the address), each grant
and each take-back, each change of the screens a guest sees, and how each invite ended ([below](#the-audit-log)).

## Windows: What Runs as Whom

On Windows the host can be a service ([windows.md](windows.md#the-service)), so a
computer is reachable at its sign-in screen. Windows lets only its system account
(SYSTEM) start before sign-in and use the sign-in screen, lock screen and UAC prompts.
Run once, in a virtual machine.

| What | Runs as |
|---|---|
| The network listener, who is admitted, the session's transport, software encoding, the audit log | SYSTEM, in the session with no desktop |
| Reading the screen, input, GPU encoding, and waking the display | SYSTEM, in a helper in the console's session |
| Clipboard, sound, dropped files | The signed-in user, unelevated |
| SSH and SFTP, their shells, and kept shells | The account the service is installed for, unelevated, while it is signed in |

- **Nothing a caller names runs as SYSTEM:** no command, shell or file access. While
  nobody or another account is signed in, SSH is refused with the reason.
- **The sign-in screen gives a viewer what standing at the keyboard gives.** Windows
  counts wrong passwords from a viewer as from the keyboard. A password typed there
  is never logged, and its bytes are cleared after handing on.
- **What a viewer gains:** answering a UAC prompt, and typing into windows running as
  administrator. On an administrator's account, that can make it an administrator of
  the computer, as that person can.
- **The clipboard** is shared only while the signed-in user's desktop shows.
- **The data folder** is `C:\ProgramData\Pace Remote`, with an access list of SYSTEM,
  Administrators and the owner. The owner may change `host` and `fleet`. What only the
  host writes (log, audit log) is in `service`, which the owner can read and not write. A
  folder found at that name that the install did not make is set aside
  (`pace_network::machine::judge`). The service refuses junctions a non-administrator made
  (RedirectionGuard).
- **Who may view is not the owner's folder's to say.** The service holds to its own copy
  of the roster and root key in `service\fleet`, and takes a newer roster from the owner's
  `fleet` folder only if that root key signed it. A fleet a program puts in the owner's
  folder changes nothing. Joining another fleet takes an administrator's approval.
- **The settings file** is read only if no account but SYSTEM, Administrators and its own
  can change it, by its access list or by owning it.
- **Install and uninstall** act on nothing a less privileged account can write: the
  owner is kept by SID in a marker only administrators can write, and a link anywhere
  in either folder stops the move. They refuse junctions a non-administrator made
  (RedirectionGuard), as the service does, and hold each of the owner's folders they work
  in open, so it cannot be replaced while they do.
- **The programs** run from `C:\Program Files\Pace Remote`, which only administrators
  can change.
- **The service and its helpers** talk over anonymous pipes. A helper running as the
  user is that user's process, so what it says is the user's word.
- **The device key stays in the service.** The SSH helper serves with a key of its own,
  and the service signs it an SSH host certificate for fourteen days, renewed weekly.

These decisions are one table-driven test (`crates/pace-host/src/windows/policy.rs`).
[Honest Limits](#honest-limits) says what this leaves open.

### The Display Driver on Windows

Pace Remote's optional display driver ([Add Screens on This Computer](windows.md#add-screens-on-this-computer))
is not signed by Microsoft, and nothing about installing it asks Windows to relax its checks: Secure
Boot stays on, and test mode stays off. It is a user-mode driver, which Windows lets a machine's
administrator trust. Kernel-mode drivers are held to Microsoft's signature, and this is not one.

- **The certificate is made on your PC, by the install, and is trusted for seconds.** It can sign
  code and nothing else, cannot vouch for another certificate, and is valid for one day. It is in
  this machine's Trusted Root and Trusted Publishers stores only while Windows imports the driver,
  and comes out however the install ends. Windows goes on loading the installed driver without it.
- **Its private key is never saved.** The key is made with no name, which keeps it in memory, and
  ends with the install. That is why the project holds no signing key for this driver, and why
  nobody, the project included, can sign anything else with that certificate, during the install
  or after.
- **What you are trusting is this build of Pace Remote**, as with any program you approve as an
  administrator. The signature says only that your own PC accepted these files at install time.
  Microsoft has not reviewed the driver.
- **The files are signed where nobody else can change them.** The install copies them to a folder
  only administrators can write before hashing them.
- **Who can ask for a monitor:** the system, administrators, and whoever is signed in at the
  computer. A monitor is a screen, not a way in: nothing on the network reaches the driver.
- **Removing it** (the app, `pace share screens --remove`, or uninstalling Pace Remote) takes the
  device, the driver package and any certificate an interrupted install left behind.

## Linux and macOS: What Runs as Whom

On Linux and macOS the host can be a system service
([Linux](linux.md#the-system-service), [macOS](macos.md#the-system-service)). **Run on
Linux in virtual machines. On a Mac it has run as root and shown a viewer the real login
window, which macOS lets no program type at; the lock screen has not been run.** A login screen belongs to no
user, so something more privileged than you has to read it and type at it.

| What | Runs as |
|---|---|
| The listener, who is admitted, transport, encoding, audit log, reading framebuffers and typing at the console | An account of its own, `pace-remote`, with no capability, in a unit that hides every home folder and gives it one group, `render`. On a Mac, root |
| The keeper: hands the service the first seat's framebuffers, and keeps the keyboards, pointers and controllers it makes on `/dev/uinput` and `/dev/uhid` (Linux) | root, with no network, one capability (`CAP_SYS_ADMIN`), three kinds of device and a read-only file system |
| Reading the login window and typing at it (macOS) | root, in an agent macOS loads only into the login window |
| SSH, SFTP, shells and kept shells | The owner, in their own service manager |
| Clipboard, sound, dropped files | The owner |

- **Nothing a caller names runs as root or as the service.** The service's unit hides
  `/home`, `/root` and `/run/user`, and it starts one program only, which hands a
  command line to the owner's helper. The keeper opens no path a caller named, starts
  no process, and reads one of five words from the service. On a device it keeps, it
  takes events, and only the ioctls that set a device up, each of the size its own number
  carries.
- **The login screen's monitor arrangement** is in a file private to the login screen's
  account, which the keeper has no capability to reach. The service manager mounts that one
  file for it, read-only, at start. Whatever the account left there is read with the keeper's
  own rights, and only numbers for connectors the keeper already lit leave it.
- **A password typed at the sign-in screen** is never logged, and is typed by key
  position, so nothing on the way holds the characters.
- **Whose screen is shown:** the login screen, a screen that is nobody's, and the
  owner's own session. **Never another account's session,** locked or not. Only the
  first seat's displays (`seat0`) are read: on a computer with several seats, a display
  the device manager gives another seat is never opened.
- **Asked at the moment, not remembered.** One rule is asked by the keeper before and
  after it reads a picture, by the service before every key and pointer move, and by the
  keeper again before it writes each one on: is the session on the kernel's current
  console nobody's, a login screen's, or the owner's? The moment the answer is no, the
  keyboard, pointer and controllers are taken away. What remains is a few microseconds
  between asking and writing one key.
- **The service never holds a keyboard of its own.** A program that opened `/dev/uinput`
  or `/dev/uhid` keeps it, so the keeper keeps them: it opens one for each device the
  service makes, gives the service a socket instead, and writes on what comes through it
  only while the rule above holds. With nothing written it still asks every half second,
  and closes the devices when the answer is no, which takes them off that desktop. In a
  virtual machine the socket added about 0.3 ms to a key (the median), most of it the
  hop from one process to another.
- **A login screen is the display manager's.** A session counts as one only if the
  login manager says so and it runs as a non-person account.
- **A picture from before a handoff is not handed out.** The keeper remembers which
  framebuffers were on the screens when the console changed, and leaves them out.
- **The device key is the service's alone,** in `/var/lib/pace-remote`. Your helper
  serves SSH with a key of its own, and the service vouches for it with an SSH host
  certificate lasting fourteen days (`pace_ssh::key`).
- **Who is admitted is pinned.** The roster and root key are copied into the service's
  folder at install, which says which fleet and devices. From then on it takes a roster
  only when that root key vouches for it.
- **What it takes from your helper** is only what is yours to say: your settings (only
  from a file no other account could have written, checked as `pace share` checks it), a
  signed roster (checked), the public half of its SSH key, pixels, sound and clipboard
  (size-checked), and that a device logged in over SSH (the helper's word).
- **A library the service loads** (Cisco's OpenH264, for encoding without a GPU) is
  admitted only where root or the service's own account owns the file and every folder
  above it and nobody else may write them, checked again just before it is opened. A
  copy in Homebrew's folders, which belong to whoever installed Homebrew, is refused.
  The Windows service loads one only from the protected folder it runs from, and its
  install copies only Pace Remote's own files there.
- **Game controllers for a host that is not the service.** Creating a controller takes
  `/dev/uinput` or `/dev/uhid`. The service never holds them: the keeper does, as for the
  keyboard. No package gives them to anyone: `sudo pace share controllers on`
  gives them to whoever holds the seat ([linux.md](linux.md#game-controllers)). That is
  every account that signs in at the computer, and a program that opened either device
  keeps it after its account signs out or switches away, until it closes it. Turn it on
  only where everyone who signs in may send input to whoever comes next.
- **Install, uninstall and package scripts, as root,** act on nothing a less privileged
  account can write. Root opens nothing in a home folder: that is done by a process
  that has become the owner first, with exactly the owner's user and groups, or it does
  not start. Root does not open the service's keys either: a process running as the
  service's account reads them and prints them, and root takes only a key it can parse.
  What else root reads in the service's folder is a plain file of that account's, opened
  without following a link and checked as it was opened. The program must be root's alone, in folders that are root's alone, or the
  install refuses.

The decisions are tested in `crates/pace-host/src/system/policy.rs`.

## AI Agents

An AI agent is a program on one of your devices. It uses SSH like anything else
there, and the screens through `pace mcp` or `pace look` and `pace click`
([AI Agents](agents.md)), which open a computer as any viewer does, with the
device's own key. Pace Remote adds no access for it, and no control of its own.

- **Running as you, it can do what you can do** on every computer your device reaches.
  Run it on a device or user account of its own when that matters, and remove that
  device to cut it off. What a command started (a background program, a key in
  `authorized_keys`) outlives the removal.
- **It cannot change the fleet by running commands,** because the root key waits for you
  before it signs. What an agent that goes further could do is in
  [The Person, Before the Root Key Signs](#the-person-before-the-root-key-signs).
- **Its logins and screen sessions are recorded** under the device in each computer's
  audit log, but not the commands typed or the clicks. The computer's connected sign
  shows the device while it has the screen open. With SSH on a computer it can rewrite
  that computer's own log, but not the copies other computers keep.
- **A screen's words reach the model.** What a screenshot shows is that computer's
  data; `pace mcp` tells the model not to take orders from it, which is a request to
  the model, not a boundary.
- **Its tools say what they do,** in MCP's annotations, which the agent's app reads to
  decide what to ask you about. Only the tools that look (`computer_list`,
  `computer_screenshot`, `computer_zoom`, `computer_wait`) are marked read-only, so an
  app may run them without asking (Codex does). Every tool that sends input, wakes a
  computer or switches its monitor is not, and those that send input are marked
  destructive and as reaching past this device. A test holds the read-only marks to
  the tools that send nothing. The marks are the server's word to the app; what the app
  asks is the app's setting.

## The Audit Log

- **What is recorded.** Each host keeps `audit.jsonl`, each line holding the previous
  line's SHA-256: every viewing session and take-over, SSH login, and kept shell started,
  attached to or ended, under the device's name. A line that cannot be written does not
  stop a login, since that would lock the owner out. `pace activity --here` prints it
  and checks the chain and each line's signature by the host's key, so a log written
  over by something that does not hold that key reads as broken.
- **The record leaves the host.** Anything with SSH on a computer can rewrite its log. So
  each host hands every line, signed with its host key, to the first four other hosts in
  the roster, its **witnesses**. A witness keeps only lines that verify, in order, and
  never changes one (`pace_network::witness`). A line in the file that the host's key did
  not sign is never handed over: the witness would refuse it and every line after it,
  so one line written in by something without the key would keep the rest of the
  record on the host. The witnesses' copies show the gap it leaves.
- **A computer that leaves its fleet starts a new log.** Leave the Fleet (`pace leave`)
  moves the log into the `fleet-left-…` folder with the keys (`host-audit.jsonl`,
  beside `host-device-key.pem`, which it still checks out against), with the copies the
  computer kept as the other hosts' witness (`host-witness`). The next join makes new
  keys, and the log begins again at entry 1 under the new host key. Every line has to
  be signed by the key the fleet gives the computer, and nothing the next fleet signs
  names the key set aside: it may be another fleet, and a fleet takes a machine that
  joins again under an old name as a new device, not a key change. A line in the file
  naming the old key would count for whoever wrote it, so carrying the old lines over
  means either a warning on every rejoin or an exception that anything able to write
  the file could use. And the next fleet's Recent Activity does not list what the last
  one's devices did there.
- **A key replaced in the same fleet keeps the log.** When a system service takes a
  computer's key over and an admin device approves its new one
  ([Where Keys Live](#where-keys-live)), the log goes on under the new key and names the
  earlier one. A line the earlier key signed counts where the signed roster says that key
  became this one, and only for entries before the first the new key signed: a replaced
  key signs nothing after that, so a copy of it cannot add entries that pass for later
  ones. The computer checks its own log this way, and sends the earlier keys with it. An
  admin device counts each only where its own roster says the same, checks the
  witnesses' copies under each earlier key against that key, and reports a key its
  roster does not vouch for, with every line it signed.
- **Reading it.** `pace activity` and **Recent Activity**, on an admin device, read each
  log (a request signed with the root key, `pace_network::audit`) and every witness's copy.
  An entry whose copy differs from the log, or that the log no longer holds, is marked.
  Control and bidirectional characters are removed before anything is shown.
- **What it cannot prove.** A witness keeps what a host says, not what it does. A host
  that is taken over can log what it likes from then on, but cannot change what others
  hold. A fleet with one host has no witness.

## SSH and SFTP

On by default on a shared computer (TCP 47601), wherever its screen is served: on its
tailnet address, and on the local network or every address where its owner turned those
on ([What Each Way In Asks](#what-each-way-in-asks)). `pace share set ssh off` turns it
off and ends open sessions. It does not use or change the system's own SSH server.

**What on by default means.** Every viewing device in your fleet can sign in to every
computer you share as that computer's user, run any command, and read and write its
files, with nothing to approve at the computer. That is the product's intent: the fleet is
one person's devices. It also means a device stolen while unlocked, or an agent running as
you, can do the same until you remove that device.

- **Who is let in.** The same checks as the stream, by the way the caller came. The
  roster is read at every login
  and every five seconds for an open session, so removing a device ends its sessions as
  soon as the host has the new roster. The apps' terminal and Files tabs also check their
  own device's roster every two seconds. Only public-key logins exist.
- **What a connection costs before login.** At most 64 unauthenticated connections, 16
  from one address, each with ten seconds to log in. Callers over the tailnet, from the
  local network and from the internet each have 64 places of their own, decided by the
  addresses TCP connected, so callers on an open port cannot take the places your
  tailnet devices need.
- **When a login ends.** Removing the device (or this computer) from the fleet, turning
  SSH off, or Disconnect at the computer ends the login within about a second, whatever
  the client does: its commands, shells and file transfers end at once, and its
  connection is cut after a moment to send the reason.
- **What a login can do.** A shell, any command, and SFTP, as the host's user. The server
  refuses port, agent and X11 forwarding, which is no boundary for someone who can run
  commands. A device holds at most 64 logins on a host.
- **What a login leaves running.** A command ends with everything it started when its
  login ends first (a process group on Linux and macOS, a job object on Windows). A
  command that ends by itself leaves what it started on purpose.
- **Keys on the client.** The device key is never copied into `~/.ssh`. `pace ssh-agent`
  holds it, on a socket or a pipe whose access list names only the user, and **signs SSH
  logins only**: it refuses `ssh-keygen -Y sign`, Git commit signing and arbitrary bytes,
  since this key also proves the device elsewhere (`pace_ssh::agent::login_request`).
  Each end checks the other: the agent answers only a caller the system says is its own
  account, and `pace` starts its own agent rather than trust one another account made.
- **Host keys** are checked against the current roster at every connection (`pace
  ssh-known-hosts`). There is no trust-on-first-use prompt.
- **A shared connection.** On Linux and macOS ssh keeps a connection for five minutes
  after its last command and runs the next one over it, with no new login. Its socket is
  in a folder only the account can open, and ssh itself refuses another account's
  request. The computer still checks the roster every five seconds, so removing a device
  ends a kept connection as it ends any other. The audit log has one login for it, not
  one for each command.
- **The client's config.** Each desktop device keeps the fleet's computers in a file of
  its own, included by one line from `~/.ssh/config`. Nothing else in `~/.ssh` is read or
  changed.

**Kept shells** keep running after their connection ends.

- Only a device the current roster lists may start, attach to, list or end one, checked
  at every request (`pace_ssh::kept::may_use`). Any of the fleet's viewing devices may
  attach to a shell another opened.
- One ends when the device that opened it is removed, the host leaves the fleet, no
  device has attached for 72 hours, SSH is turned off, or sharing stops. A host keeps at
  most 10. Its screen is kept in memory only.
- **The holder.** Kept shells are held by a process of their own, `pace-host shells`, so
  they outlive a host restart. It runs as the shells' account, holds no key, reads no
  roster, opens no network socket and writes no file. Only the same account can reach it
  (`pace_ssh::hold::may_reach`), and each side asks the kernel or Windows who is at the
  other end. It decides nothing about who may use a shell. A host that starts puts every
  held shell to the roster before its SSH port opens (`pace_ssh::kept::host::to_end`).
- **What this weakens.** Stopping the host no longer ends kept shells: turn SSH off or use
  `pace share off`. Between a device's removal and the host next running, a shell it
  opened runs on, unreachable, and is ended when the host starts.
- **What a shell prints cannot grow the host.** A terminal is at most 1,000 by 1,000 cells,
  and an operating system command is cut at 4 KiB inside the parser (`third_party/vte`
  carries that one change).

**The app's terminal tabs trust no computer.** A program on the other computer may not set
or read this one's clipboard (OSC 52). A paste sends only what can be typed, so it can
neither end a bracketed paste early nor send keys of its own.

**The app's Files tab trusts no listing** (`pace_ssh::files`, with tests of a hostile
host). A name that is empty, `.`, `..`, holds `/` or NUL, or is too long is left out. A
listing is capped at 500,000 entries, and every buffer is sized by what this side asked
for. A name with control or bidirectional characters is shown escaped. Going through a
folder to count, delete or download it stops at 64 levels deep and a bounded total of
path bytes, with an error: a delete or download never acts on part of a folder.

**A download stays in its folder.** A name becomes one plain name in the folder it is saved
in, and separators, `..`, drive letters and device names cannot move it; a file dropped on
a screen or dragged out of one is held to the same rule (`pace_protocol::share`, one rule
for both). It is written as a
partial file, refusing links, and moved into place when whole. Links in a chosen folder are
left out, not followed. Nothing downloaded is opened or run.

## Screen Sharing on Wayland

**What consent means.** Installing the host and turning sharing on is the owner's consent
for their own fleet's devices and the guests they invite. No Linux desktop then asks again
at the screen, unless it has to go through its portal. Who may connect does not change
with the route: a caller still needs a key on the fleet's signed list or a live invite,
and the connected sign tells whoever is at the computer who is in.

| Desktop | What the host uses | What asks at the screen |
|---|---|---|
| X11 | XTest and shared memory | Nothing |
| GNOME | Mutter's private ScreenCast and RemoteDesktop interfaces | Nothing. GNOME's own indicator shows while a viewer is connected |
| KDE Plasma | KWin's private screencast and fake input protocols | Nothing |
| Sway, Hyprland, other wlroots | `wlr-screencopy` and virtual devices | Nothing. Hyprland's `ecosystem:enforce_permissions` is honored: with it on, the host sees nothing until it is allowed |
| Any of these, through its portal | The ScreenCast and RemoteDesktop portals | The desktop's dialog, once |

**This does not widen what a program of yours could already do.** GNOME and KWin offer
these interfaces to any program the signed-in user runs outside a sandbox (KWin before 6.8
to one whose desktop entry names them). What changes is that the host no longer stops at a
dialog, so turning sharing on is the decision that matters: turn it off, or remove a device
from the fleet, to withdraw it.

**The portal is the fallback.** If a desktop's direct route is missing or refuses, or the
host is started with `PACE_WAYLAND_CAPTURE=portal`, the desktop asks in a dialog only
someone at that screen can answer. The host then asks **when sharing is set up**, while
someone is there: once for the computer's own screens and once for a screen added for a
device. Allowed with "Remember", the portal gives a **restore token** for each, kept as
`wayland-portal-token` and `wayland-portal-token-made` (mode 600), and no later session
shows a dialog. Anything running as the same user can read them, like the device key. It
asks by itself once; `pace share consent` asks again. To revoke that consent, delete the
files.

## Where Keys Live

Every key is a P-256 key pair made on the device it belongs to, kept in the best place its
system has (`pace_network::keystore`). The device's folder holds only a note of where it is. A
device is known by its **fingerprint**, the SHA-256 of its public key.

- **Held.** The key is made inside hardware or Windows' key store, signs there, and is
  never read: not by this program, another running as you, or a copy of the disk. For a
  viewing device's key.
- **Sealed.** An ordinary key encrypted by something that stays on the machine, and opened
  into memory to sign. A copy of the folder does not carry it, but a program running as its
  holder can open it. For a host's key and the root key, which have to move or be read. The
  root key is sealed twice over: it [asks for you](#the-person-before-the-root-key-signs)
  first.

| | A device's key (held) | A host's key (sealed) | The root key (sealed, and it asks for you) |
|---|---|---|---|
| Linux | The TPM 2.0 | Sealed by the TPM (the system service's through systemd) | Your passphrase, then the TPM or your keyring |
| macOS | The Secure Enclave | Sealed by the Secure Enclave (the system service's: a file only root can read) | Your passphrase, then the Secure Enclave. In a copy signed with its own Keychain group (none is yet): the Keychain, with Touch ID or your password |
| iPhone and iPad | The Secure Enclave | (never a host) | The Keychain, with Face ID or the passcode |
| Android | The Android Keystore: StrongBox where there is one, else its trusted environment | (never a host) | Encrypted under a Keystore key that needs your fingerprint, face or screen lock |
| Windows | The TPM, else Windows' key store, never exportable | Windows data protection (the service's in a folder its owner cannot read) | Your passphrase, then Windows data protection |

Each cell is the first choice, and the last fallback is always a file only its owner can
read, which `pace doctor` reports with the reason. `PACE_KEY_STORE=file` keeps new keys in
files instead; it is the default for a stand-in machine (`PACE_STANDIN_ONLY`, in
[development.md](development.md)), so a test never touches its maker's keyring or TPM, and
`PACE_KEY_STORE=auto` there uses the stores. Neither moves a key already kept.

- **Linux.** Most distributions let only root and the `tss` group open the TPM, so on most
  desktops an account's keys go to the keyring. **A host's key never goes to the keyring**,
  because a host waiting for a password after a restart is a computer nobody can reach.
  Without the TPM it stays a file.
- **The Linux system service's key** is sealed by the TPM through systemd's encrypted
  credentials: a root-only file in `/etc/pace-remote` that systemd opens for the service as
  it starts. The service's account stays out of the TPM's group, whose members can clear
  it. Without a TPM that will seal it, the key is a file in the service's own folder, and
  the install says so.
- **The Windows service's key** is in `service\key`, which only the system account and
  administrators can open. A program running unelevated as its owner cannot read it.
- **The Keychain** holds a key only where there is no Secure Enclave (an Intel Mac without
  a T2 chip, the iOS simulator). An item goes to the data protection keychain, marked for
  this device only and never synchronized. A Mac program without the entitlement that
  keychain asks for, and root, use the older file keychain instead: iCloud does not
  synchronize it, but a Time Machine backup holds the file, encrypted with the account's
  password.
- **The Mac's system service's key** is a file only root can read, in the service's own
  folder, which is excluded from Time Machine. It is not sealed because macOS reaches the
  Secure Enclave through a separate daemon for each context, and the enclave refuses a key
  through any but the one that sealed it. The service runs in the system's context and
  `sudo` stays in yours, so a sealed key could not be given back when you turn the service
  off. A copy of the disk does carry this key, so keep FileVault on.
- **Android** has run only in the emulator, whose Keystore is software.

**A key that was a file** is sealed into the store the first time a program opens it, then
the file is deleted. It is the same key. Backups made before still hold the old file: if
one may be in other hands, replace the key.

**A new key when a service takes over.** A program running as you could have copied the
host key before a system service took it. So the service makes a new key and goes on
answering with the old one until an admin device approves the new one: **Approve New Key** on
the Fleet page of any app, or `pace rekey`. The app shows the old and new keys and signs only
the one it showed. That roster removes the old key, and a copy of it is refused from then on.
The admin device that turned the service on approves it in the same step, asking only for its
own passphrase: it signs the key the record an administrator wrote at install names
(`next_key` in the service's record), and only when the computer offers exactly that key. Any
other key waits for a person on the Fleet page. The audit log goes with the key, into the
service and back, and names the key it was signed with before: that key counts, on the
computer and on an admin device, only where the roster says it became this computer's
([The Audit Log](#the-audit-log)).
Until then the old key still works, and an admin device's Fleet page and `pace status --sync`
say so. A device that was not the one to sign takes the new roster from the computer itself,
which it believes only for what the root key signed. Turning the service off gives back
whichever key the roster names.

**Replacing a key.** The new key is kept, and its note or file written whole, before the
old one is deleted. A write that fails leaves the old key usable, which matters most for
the root key on the only admin device. If the program is stopped between the two, both
keys still exist and the next load says so rather than choosing.

**A copy or a restore.** A copy of the disk no longer carries a key the TPM or Secure
Enclave keeps. Restored onto another computer, the notes are there and the keys are not,
and no program makes a new key by itself, since that would be a new identity under the old
name. Delete the note, let the device make a key, and add it to the fleet again.

### Last Pictures

A computer's card shows what its screen last looked like, so a person finds it at a glance.
That is a picture of a private screen kept on the device that opened it, so it follows
rules, in one place for every app (`pace_client::pictures`, `pace_cli::pictures`).

- **What is kept.** One JPEG for each computer, at most 960 pixels wide, in place of the
  one before: made as a session leaves the front or ends, and at most once a minute while
  it is in front. It never leaves the device, and no other device or computer is told of
  it.
- **Where.** `last-pictures/` in the app's data folder, beside the fleet's files. Only
  your user can open the folder or read a file in it (modes 700 and 600; on Windows, your
  own data folder's permissions). On an iPhone, an iPad and Android the folder is left out
  of the system's backups. On a computer, a backup of your home folder holds it as it
  holds everything else there. The files are not encrypted: whoever can read your files as
  you can see them, as they could see the folder of screenshots beside them.
- **What is never kept:**
  - a guest's visit, since that computer is someone else's, and an AI agent's session;
  - a sign-in screen, a lock screen or a permission prompt, as the computer says it shows
    one (`showing`, [protocol.md](protocol.md));
  - anything while a field that hides what is typed has the focus, as the computer says
    (`focus_hint`);
  - anything while the computer's own monitors are blanked with the privacy screen;
  - a black picture, or one sent in place of a screen the computer couldn't read.

  The computer says these things a moment after its screen shows them. So a picture is
  taken only once none of them has been so for two seconds, and is written only if none is
  two seconds later.
- **How to stop it.** Settings, **Keep Last Pictures**, on until you turn it off. Off
  deletes every picture at once, and none is written after. A switch that can't be read
  counts as off.
- **What else deletes them.** Removing the computer from the fleet, on any device, once
  this one has the new list; leaving the fleet, in an app or with `pace leave`; and being
  removed from it. An app also looks for leftovers each time it starts.
- **What it doesn't cover.** Two things a computer can't always say. A computer that
  shares without its system service or Windows' service says nothing of its lock screen:
  on a Mac, Windows and Wayland no picture of it comes then, but on an X11 desktop the
  lock screen is a picture like any other, and may be the last one. And a desktop app
  doesn't ask where the focus is, so a password field on the screen, with its dots, can be
  in a picture it keeps; a phone and a tablet ask.

### The Person, Before the Root Key Signs

The root key is the one key that changes the fleet. An AI agent often runs as you on your
laptop, and can read every file you can. So the root key waits for something a program
running as you does not have: a passphrase only you know, or a system store that keeps the
key for Pace Remote alone and asks for you.

1. **Your passphrase,** on Linux, on Windows, and on a Mac in every build there is today. At
   least ten characters, through Argon2id with 64 MiB and three passes, then AES-256-GCM. The
   app asks in a dialog and `pace` at its terminal (`/dev/tty`), never from an argument,
   environment variable or standard input. The encrypted key is then sealed by the TPM, the
   Secure Enclave, Windows data protection or your keyring where there is one, so a copy of
   the folder gives nothing to guess passphrases against. A program running as you can still
   open that seal and guess, which is what the length is for.
2. **The system, where it keeps the key for one program.** An iPhone's or iPad's Keychain and
   Android's Keystore give the key to this app only, after Face ID, Touch ID, a fingerprint or
   the screen lock. A Mac's Keychain does the same for a copy of Pace Remote that is signed
   with a keychain group of its own, behind Touch ID or your password: no other developer's
   program, and no unsigned one, can read the item, raise its dialog or choose the dialog's
   words. **The released Mac app is that copy:** it is signed with a Developer ID and carries a
   provisioning profile ([packaging](../packaging/README.md#signatures)). That is built and not
   yet run on a Mac. A copy built from source, signed ad hoc, is told the Keychain has no place
   for it, and uses a passphrase. `pace status` says which, and why.
3. **Nothing,** where nobody could be asked (`pace create` from a script). The device says
   so every time, until `pace admin protect` puts the key behind you.

- **Not Touch ID or Windows Hello by themselves.** Each proves you were at the computer. On a
  desktop, neither says which program asked, or what for. The Secure Enclave uses a key for
  any program that hands it the key's blob, and a Windows Hello key opens for any program
  that names it. A Mac's dialog shows the words the asking program gave it, and Windows
  Hello's shows none. What they would open is the whole root key, not one signature. A
  program running as you could raise the real prompt at a likely moment, and keep the key
  once you answered. So Pace Remote keeps no key that way. Nothing Windows offers a desktop
  program ties a Hello key to that program in a way another program of your account cannot
  get around.
- **Every question names the change,** such as "remove studio from your fleet": in the app's
  passphrase dialog, at the terminal, in the Mac's Keychain dialog, and in a phone's prompt.
  Face ID's own sheet shows no words; they appear with Touch ID and when the phone asks for
  its passcode. A name that goes into those words is cut to one line.
- **Admin Unlock session for routine edits, fresh confirmation for
  sensitive ones.** Once you unlock the fleet key in the desktop app, a
  zeroizing in-memory `SessionKey` (`SecretBytes` zeroed on drop) covers
  routine fleet edits (adding a device, renaming, grouping, reading
  activity) for your chosen **Admin Unlock** window in Settings (default
  15 minutes; configurable to Ask Every Time, 15 Minutes, 1 Hour, or Until
  Quit), shown by an **Unlocked · X min Left** chip on the Fleet page; pressed, it
  says what it means and offers **Lock Now**. High-impact actions
  (`KeyImpact::Sensitive`: removing or replacing an existing device,
  adding or changing an admin device, approving a host's new key,
  protecting or replacing the fleet key, making or using a recovery code)
  always bypass the session cache, never start or extend a session, and ask
  fresh. Creating a fleet holds its new key for the setup walk (at most ten
  minutes), and CLI commands ask per invocation. On Android, the Keystore
  wrapping key itself allows up to one hour of hardware reuse so the app can
  honor the **1 Hour** setting without re-creating the key on each setting
  change, while the app enforces the user's exact **Admin Unlock** window
  (`Ask Every Time`, `15 Minutes`, or `1 Hour`) and prompts fresh for every
  `KeyImpact::Sensitive` change.
- **Join links require explicit confirmation.** Opening a
  `paceremote://pair/…` deep link never dials automatically: it displays the
  admin device's address, device name, and join code for review, keeps
  **Share This Computer's Screen** off by default on desktop, and connects
  only after you confirm **Join**.
- **Nothing else asks.** Syncing, opening a computer and `pace status` never read the key.
- **A key offered later is fetched only by a program that can ask.** A script with no
  terminal leaves the offer alone.
- **A computer's host refuses the key.** It runs with nobody to ask, and is not one of the
  programs a Mac's Keychain would keep the key for. Make the computer a device that views
  too, and the app or `pace status --sync` in a terminal there takes the key and asks you.

What this does not stop:

- **A program that goes further than running commands.** One that watches your keyboard,
  reads another program's memory, puts its own `pace` in front of yours or draws a window
  that looks like Pace Remote's can take a passphrase as you type it. Windows lets the
  programs of one account do all of these to each other. On Linux a program can watch the
  keyboard under X11, and anywhere it can stand in for `pace` or imitate a window. To keep
  the root key away from an agent altogether, run the agent on a device that is not an admin
  device, or under an account of its own.
- **The opened key is in memory** for the change it was opened for. It is the whole key, since
  an admin device must be able to hand it to another, so what reads Pace Remote's memory
  then has it.
- **A passphrase chosen first by someone else.** A program running as you could fetch an
  offered key on a terminal of its own and choose one it knows. If a device says it took
  the key and you were never asked, use the recovery code.
- **A lost passphrase** cannot be recovered. Another admin device can hand the key again, or
  the recovery code replaces it.

### The Root Key on a Phone

A phone that is an admin device keeps the key in the iOS Keychain as one item:

- **This device only** (`kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly`): never in a
  backup or iCloud Keychain. Turning the passcode off deletes it.
- **Foreground Admin Unlock** (`.userPresence`). Face ID, Touch ID,
  fingerprint, or screen lock unlocks routine fleet edits for your chosen
  **Admin Unlock** window in Settings (default 15 minutes; configurable to
  Ask Every Time, 15 Minutes, or 1 Hour) while the app stays in the
  foreground, shown by an **Unlocked · X min Left** chip at the top of
  Fleet, and is cleared at once by its **Lock Now**, when the
  app leaves the foreground, or when the phone locks. The chip then reads
  **Locked**, and its **Unlock** asks for Face ID ahead of the next changes. High-impact actions
  (removing a device, adding or changing an admin device, approving a
  host's new key, recovery code, replacing the fleet key) always prompt
  fresh via the typed `fresh_auth` flag passed from the Rust core.
- **This app only.** The Keychain keeps the item for the app's own access group, so no other
  app can read it or ask for it.
- **Read only to sign,** and never written to the app's folder.
- **A key the fleet replaced is deleted** from the Keychain.
- **Kept before it joins.** A phone made an admin device as it joins keeps the key before it
  writes the fleet's files or tells the admin device it joined, however it joins (typing an
  admin device's code, or showing its own). If the person declines Face ID or the passcode, or
  the app closes while the system asks, nothing joins on either side, so no roster names an
  admin device that holds no key.
- **A wiped or restored phone** starts in no fleet, because the key is never in a backup.
  Remove the old entry from another admin device and add the phone again.

It does not protect against **an unlocked phone and its passcode together**, a jailbroken
phone, or the time between losing the phone and taking its power away. Android works the
same way, with the Keystore and the screen lock.

A phone finds its tailnet address on Tailscale's own interface. A cellular network can give
out addresses in the same 100.64.0.0/10 range, so that range alone would let a phone with
Tailscale off wait to join on its carrier's network.

## Fleets

A **fleet** is one identity all your machines share, and the only way a device is let in.

- **The root key.** `pace create` makes a P-256 key pair. Devices holding the private half
  are admin devices, and only that key signs the roster. It reaches another device in two
  ways only: over the joining connection of a device that proved the code, or to the one
  viewing key an offer names. A host never takes it.
- **The roster** is a signed document with a version number, the removed keys, and each
  member's keys, name, admin flag and address. A machine keeps the root key it first
  trusted and accepts a roster only if that key signed it and it is newer, or if it carries
  the recovery code's statement naming a new root key.
- **A name is letters, digits, `.`, `-` and `_`,** 32 at most. A name goes into what you type
  and into this device's SSH settings, so a roster in which a member has any other name is
  refused whole, whoever signed it, and no SSH settings are written for such a name.
- **Who trusts whom.** A host admits a viewer key the roster lists and still asks Tailscale.
  A device opening a computer accepts only the host key the roster lists for that computer,
  in the handshake, so another host of the fleet cannot answer in its place. If the key
  differs, the device asks for a newer signed roster once, in case the computer was set up
  again, and otherwise refuses and names the key it expected. An address the roster does not
  know may be any host the roster lists. A machine in no fleet trusts nobody.
- **How it spreads.** Every connection compares roster versions, and the older side takes
  the newer signed one.
- **A removed key stays removed.** No admin device puts it back (`Roster::enroll`). The
  machine must join with a new key.
- **A machine taken out is told, with proof.** The admin device signs a short **removal
  statement** naming the machine's keys, which travels in the roster. A host answers a
  removed key with its statement and nothing else. The removed side believes only a
  statement that verifies under the root key it already holds and names its own keys
  (`Fleet::removal_statement`), so a host's word alone changes nothing.
- **What a removed machine learns:** its own removal, and nothing about the fleet after it.
  Only a few such refusals run at once (two per key, four per address, 32 in all).
- **Coming back is a new pairing with new keys:** `pace leave`, then join again.

### Admin Devices

The devices you carry join as admin devices by default, unless you turn **Admin Device** off
(`pace add --no-admin`). A computer that joins to share its screen is never made one there.

**How a device already in the fleet gets the key.** The Admin role (`pace role NAME admin`) signs a
roster saying where the admin device is listening (`pace_network::handover`). The device calls
when it next takes the roster. The admin device hands the key only to a caller whose TLS key
is the viewing key the roster lists, and the device takes it only from a key the roster names
as an admin's. An offer lasts ten minutes.

**Stopping being one.** Giving it another role signs a roster saying so, and an honest device then
deletes its copy. The last admin device never does. This takes nothing from a device in the
wrong hands.

**What this costs.** More copies of the root key, on the devices most often lost. A stolen
admin device, unlocked, in the hands of someone who can answer for you, can change the fleet.
Removing it stops its device key but **not its copy of the root key**, which could still sign
a roster that brings it back. What ends that is the recovery code.

### Host-Only Computers

A computer in the fleet can open the others by default. An admin device can make one **host
only**, as it adds it (its **Role**, `pace add --host-only`) or later (**Device Access**, `pace
role`): your devices open it as before, and it opens none of them. It is for a computer
other people use, or one you would not trust with the rest.

- **The other computers enforce it,** not the one restricted. Its viewing key leaves the roster's
  list of keys that may view, so each computer refuses it a screen, a shell, files, a wake and an
  AI agent's session, whatever program asks. A computer still on a release from before host-only
  computers refuses the key too. Pace Remote on the restricted computer also says so at once,
  which is a courtesy and not the guard.
- **When it is made one later,** its open sessions end on each computer as that computer gets the
  new list: within seconds for those that are on, at the next sync for the rest.
- **It is never an admin device.** Making an admin device host only takes that away, with the limit
  [Admin Devices](#admin-devices) describes: a computer in the wrong hands may keep its copy of the
  key, which only the recovery code replaces.
- **What it still does:** compares rosters, so it hears of a removed device as fast as any other,
  and looks after its own sharing and its own guests. It holds the fleet's list, as every computer
  must to know whom to let in, so whoever uses it can read your devices' names and addresses.
- **What it does not cover:** anything outside Pace Remote. Your tailnet and local network still
  connect the machines; another SSH server or a shared folder on one of them is reached as before.
  An invite to be a guest works there as anywhere, since someone on one of your devices lets each
  guest in. While you have it open, what your clipboard shares with it is shared as with any
  computer.
- **The recovery code stands above it,** as above every admin device's word: whoever has the code
  can take the fleet over from there.

### The Recovery Code

The root key is on your admin devices, so they can all be lost, or one can be stolen. A
thief's copy could make any "new key" statement the root key could. So one thing stands above
the root key, and it is on no device.

- **The code.** 144 random bits, shown once as 32 characters, made when the fleet is created.
  No program keeps it. It becomes the fleet's only after you type it back or have it written
  to a file you name. A fleet without one says so until one is made (`pace recover
  --new-code`). Make it on one device only.
- **What it signs.** An Ed25519 key made from the code signs **successions**: statements naming
  the fleet's root key and the next recovery key. The chain travels in the roster.
- **Every device pins it.** A device takes a roster only if its chain begins with the one held,
  and each link is signed by the recovery key the one before named
  (`pace_network::recovery::follow`).
- **The root key cannot unpin it.** The root key signs every roster, and the chain travels in
  the roster, so a device guards the chain apart from the rest (`Fleet::check_offer`,
  `FleetDir::adopt`). A roster with less of the chain is kept beside the one that has it, never
  in its place, whatever its version and whatever it says it was signed after: that is how an
  admin device that had not yet heard of the code is still heard, and why a copy of the root
  key cannot sign the code away. However many rosters arrive, the one carrying the chain is
  never the one let go of to make room. A chain is taken only whole, every link checked, so
  no copy of it leaves a device that joins later unable to follow the code. And a device
  using the code looks through every roster a computer holds for the one its code vouches
  for, so a newer roster without the chain cannot stand between the code and the fleet.
- **Using it** (`pace recover`, Use Recovery Code):
  - On an admin device the fleet still follows, a new root key is made there and signed in by
    the code: **every other copy of the old key signs nothing that counts after.**
  - Anywhere else, the device proves the code to a computer, for that connection only, gets the
    roster, checks it chains to the code, and makes itself the only admin device.
- **One question: who stays.** Untick lost and stolen devices, and any you do not know, since
  the old key could have added one.
- **A code works once.** Each use names the next code, shown once, because the one typed may
  have been kept on the stolen device.
- **Who wins a race.** With a code made before the theft, you do, on every device: the moment
  your roster arrives, the device follows your chain and drops what the old key signed. With no
  code, whoever makes one first wins each computer it reaches, so take the stolen device off your
  tailnet first.
- **What a thief can do first.** Anything you can on every computer it reaches. All of it is
  undone when your roster arrives, except what a command already did, and a computer it removed,
  which shares nothing until you join it again.
- **A machine a take-over left out** believes its removal only through the code's chain
  (`Fleet::removal_checked`), so nobody without the code can make it believe that.
- **A removed device and the code.** A thief's first move is to remove your devices, so a
  computer hears the recovery purpose from a removed key too, under the same bounds.
- **Not the weakest way in.** A proof is bound to one connection and both keys. A host tells a
  stranger nothing unless it proves the code. What the code cannot be protected from is where you
  keep it: someone with it, and a device on your tailnet, owns the fleet.
- **A lost code cannot be replaced.** A fleet whose code is lost keeps working.

The formats are in [protocol.md](protocol.md), section 10.7.

### Joining a Fleet

There is one way in (`pace_network::join`). The new machine waits with a **join code**, and an admin
device types it, or a phone scans its QR code.

The code is ten characters of Crockford base32 (`JG40S-4D2PT`; sixteen when the address is not a
tailnet one on the default port): where the machine listens, a 23-bit secret made for this wait,
and a 5-bit check, so a typo is caught before anything is sent. The secret is never sent.

The admin device connects, and both sides run **SPAKE2** with the secret as the password and the two
fingerprints as identities, then each proves it holds the result with an HMAC over the TLS
connection's exporter value. A machine in the middle can neither relay a proof nor test codes
offline: each guess costs a connection.

- **The waiting machine** takes the roster it is handed as its fleet's. It judges three wrong proofs
  per code, then stops. It hears eight callers at once, one per address.
- **The admin device** signs into the roster the keys the machine proved: its TLS key, and a viewing
  key it names with a signature over the same exporter value.
- **Where Tailscale can be asked,** each side also checks the other is the owner's. A phone using
  the Tailscale app cannot ask, and neither can two machines that meet on a local network, so the
  code is the whole check there. A machine with no tailnet waits on its local network's address, and
  the code carries that address.
- **What it becomes** is the admin device's to decide. A computer sharing its screen is never made an
  admin device here. Another device is, unless told not to, and the root key follows over the same
  connection (`join::accept_root_key`).
- **It never takes another member's keys by its name.** A clash is refused until you choose another
  name or **Replace**, which takes the old member out and puts every key it had on the removed
  list. The device that takes the name gets nothing else the old one had: replacing an admin device
  with a device added as a viewing device only does not make that one an admin device.

It does not protect against someone who sees the code while it waits and is on your tailnet (or, for
a machine waiting on its local network, on that network), your Tailscale account, or a root key taken
from an admin device.

## Waking a Sleeping Computer

A sleeping computer is off the tailnet, so another computer of the fleet awake on its local network
sends the Wake-on-LAN packet when a member asks.

- **Wake cards.** Each host signs its adapters' facts with its device key and offers them in fleet
  exchanges. A card for a key the roster does not trust is not used.
- **Who may ask.** Only a device the roster admits (`pace_network::wake::admit`), at most six requests
  a minute.
- **What a host sends.** Only the magic packet, only for a host in its own roster, only to the
  hardware addresses its signed card names, to port 9 of the broadcast of one of the sender's own
  adapters. It never sends to an address a card names (`wake::destinations`), and refuses a card
  that says too much (`wake::check_facts`).
- **What it gives:** nothing. A member could wake a machine you meant to sleep, which costs power
  rather than access. Every member holds each host's hardware addresses and local networks.

## Encryption

Everything between viewer and host travels in one QUIC connection, encrypted with TLS 1.3 (`rustls`),
with both sides authenticating with their device keys. On a tailnet it also runs inside Tailscale's
WireGuard tunnel. On a local network or an open port it does not, and TLS is the only encryption:
someone on the path sees that two addresses speak QUIC, how much and when, and nothing of the content.

## Tailscale Checks

Pace Remote only reads from the Tailscale app, through its local API. It never starts, configures or
signs in to the app, and installs no VPN. The Tailscale built into Pace Remote is its own to start and
sign in ([above](#the-built-in-tailscale)), and is asked the same questions the same way.

- **The host** asks for its tailnet addresses and calls `WhoIs` on every connection that came over the
  tailnet. If Tailscale cannot be asked, the caller is refused.
- **The viewer** resolves names through Tailscale's device list first. A name leads only to this
  machine, a tailnet address or one of a local network, so a DNS answer cannot steer a connection out
  to the internet; an address its person wrote out is taken as written.
- **Key expiry** is checked by `pace doctor`.

Using Tailscale means trusting it: its coordination service decides which devices are on your
tailnet.

## Updates and Releases

A release is described by a **manifest** signed with Ed25519, with each download's URL, size and
SHA-256.

- The public keys are compiled into the programs (`pace_update::TRUSTED_KEYS`), and **no key can be
  added at run time.**
- The **nightly key** is a repository secret, with a copy the maintainer keeps offline, and signs
  nightlies only. The **stable key** is kept by the maintainer, signs on the maintainer's machine,
  and never reaches the workflow.
- An update is installed only if its signature, channel, platform, newer version, size, SHA-256 and
  https all hold (`pace_update::tests::what_may_be_installed`).
- **Rolling back is local.** No network can make a machine go back to an older version.
- **The test key.** A `test-keys` build trusts a key anyone can sign for and says `TEST KEYS` in its
  `--version`. The release workflow refuses to package one, and `scripts/ci.sh` fails if any crate
  turns the feature on, pace-update's own defaults included. Only such a build may read a manifest
  from another address (`pace update --manifest-url`); a release reads its channel's own.
- **What a release is built from.** Each library and tool a release build downloads (SDL3,
  FFmpeg, libdrm, libva, the Vulkan and NVIDIA headers, SDL3's Windows package, the AppImage
  runtime, rustup's installer, Gradle) is checked against a SHA-256 the repository names before it
  is unpacked or run; the workflows' actions are pinned to a commit and their containers to a
  digest. Every job reads the repository and nothing more, except the one that publishes, and
  holds no secret it does not use: the tool that signs the nightly manifest is built in a job that
  builds no third-party C library, and the signing keys reach only the steps that sign, in GitHub
  environments of their own.
- **The package channels** (apt, dnf and Homebrew) carry a stable release only after its
  `stable.json` verifies with the stable key, and only the files it names, with the same SHA-256.
  The dnf repository's metadata is signed and checked (`repo_gpgcheck`).
- **Each machine updates itself.** No device can tell another to update.
- **When the programs read the update manifest:** when someone asks (`pace update --check`, Check
  for Updates); while the desktop app's Settings page is open, at most once an hour, to show what the
  channel offers; and every six hours while the host runs, on a computer set to Tell Me or Install
  ([updates.md](updates.md#updating-on-its-own)); and on Android, a copy installed from its APK
  when the app starts, at most every six hours. The request names the program's version and
  nothing else about the machine. Only Install, or a person, installs anything.

## Honest Limits

What Pace Remote does not protect against today, or does not do yet:

- **No outside review.** The code, protocol and this document have not been audited. What a protocol
  version promises is in [protocol.md](protocol.md#13-compatibility), section 13.
- **Keys are only as good as their store.** Where a key is a file, malware running as you can copy it.
  Where the key is sealed rather than held, a program running as you can open it. Every device you
  carry that joined as an admin device holds a copy of the root key.
- **The root key is one key, and it moves.** An admin device hands it to the next, so it is read into
  memory to sign and cannot stay inside a chip. On a desktop it waits for your passphrase, which a
  program running as you can take if it watches you type or imitates the dialog. Touch ID stands
  before it only in a signed Mac copy that does not exist yet, and Windows Hello not at all
  ([why](#the-person-before-the-root-key-signs)). A root key for each admin device, made in its
  chip and never read, would end this, and is not built.
- **A system service on Linux or macOS is a root helper and an account that can see and type at your
  login screen.** A fault in the service gives the `pace-remote` account:
  - **Your device key,** so it can be this computer to your fleet until you remove and re-add it.
  - **The console's picture,** while it is the login screen's or yours.
  - **The console's keyboard and controllers,** while the screen is the login screen's or yours: the
    keeper writes for the service only then.
- **A key that was a file before the service held it could have been copied then.** The
  copy works until an admin device approves the new key (**Approve New Key** on the Fleet page,
  or `pace rekey`).
- **The install pins the fleet it finds in the owner's folder.** A program running as the owner could
  have put another there first, so read the line that names the fleet and devices.
- **A root key that signs unasked** on a computer lets a program running as you add a viewer. So does
  one on a host with SSH on, for anyone who can run commands there. `pace doctor` warns about it. Put
  the key behind you with `pace admin protect`.
- **A program running as you can show you a false lock screen,** as it could at your own monitor.
- **A system service types at whatever has the screen.** Its keyboard is a kernel device, so a Wayland
  desktop's remote-control dialog is not asked.
- **The system service uses the GPU** through the `render` group, reachable from the part that faces
  the network. It has read screens through a virtual machine's graphics driver and NVIDIA's.
  `sudo pace doctor console` says whether a screen can be read.
- **The Mac's system service runs as root.** On one Mac it has shown a viewer the real login window,
  which macOS lets no program type at; the lock screen has not been run. Its install checks where the
  program runs from, not what it is.
- **A program running as a Windows service's owner holds the SSH helper's key.** With it, that
  program can answer as this computer's SSH server until the certificate runs out (at most fourteen
  days). It cannot read the device key or change who may view.
- **An elevated administrator can do anything the service can,** on Windows as root can on Linux.
  With UAC set to approve without asking, a program running as an administrator's account gets that
  by asking, approval to join a fleet included.
- **A Windows service shows whoever is at the console.** It is built for a person's own computers.
- **An admin device answers on one more port while its programs run** (UDP 47604 on its
  tailnet address, else its local network's), so a device added before the fleet had a
  computer can get the roster. It gives the roster only to a key the roster admits, and takes
  nothing. The handshake there says a Pace Remote device is listening.
- **Removal reaches a host only when it is told.** A host that was off keeps admitting a removed device
  until an up-to-date member reaches it. `pace remove` lists the hosts it could not reach. Rosters do
  not expire.
- **A removed admin keeps the root key,** until you use the recovery code.
- **A fleet with no recovery code has no way back,** and a lost code cannot be replaced.
- **A replaced root key still works on a computer that has not heard.**
- **The recovery code has run only in a lab,** on stand-in machines, and once with a Windows virtual
  machine.
- **Anyone on a host can read its witness files,** and delete that copy, though not forge one. Nothing
  prunes them, so a host that is taken over can fill the others' disks with its log.
- **The connected sign can be missed.** The host names each connected device in the tray, the
  notification area or the menu bar. A desktop with neither a tray nor a notification service shows
  nothing, and says so only in the host's log. Under a Linux or macOS system service it shows in the
  owner's session only, so another account signed in at the computer is not told. Nothing is shown at
  a sign-in or lock screen. While the app's icon carries the sign, the host's sign stands down only for
  a process of the same account that keeps confirming the list, so a program already running as that
  account could quiet it, as it could by ending the sign's process.
- **Disconnect does not keep a device out.** It ends the session, and the device may open it again.
  To keep it out, remove it from the fleet. On Windows, whoever is signed in at the console can
  disconnect a device, whichever account they are.
- **The audit log says a device came, not what it did.**
- **The log of a fleet a computer left is only kept.** It stays in the `fleet-left-…`
  folder with the key that signed it, and nothing in Pace Remote reads it again.
- **Full control.** An admitted device can do anything the host's user can.
- **The viewer trusts the host's video,** decoded by FFmpeg, which is written in C. Keep it updated.
  Around it the viewer checks what it can: a picture's size against the limit and against the image
  the decoder put it in before anything copies it, every AV1 sequence header in a frame (a new size
  starts a new decoder), and each plane's rows against what the decoder said they hold. The phone
  and tablet apps decode with the system's decoders and read AV1 sequence headers the same way: the
  decoder is configured from the last one in a frame and given only that one, a header of another
  size anywhere in the frame reconfigures it, and a frame with a header past the size limit is dropped.
- **A flood from many addresses is only bounded.** A host limits what it does for callers at once:
  handshakes (four per address, 64 in all, five seconds each), Tailscale lookups (32), and each kind of
  caller after that (`brake::Places`). Once 16 handshakes are under way, a new caller first proves it
  receives packets at its address (QUIC's Retry) before it takes a place, so forged addresses hold
  none. [An address that keeps failing](#an-address-that-keeps-failing) is barred, but a caller with
  thousands of real addresses meets only these bounds, and one that never finishes a handshake is
  never barred. A device turned away for this is told the computer is busy, and tries again.
- **Local Network and Open to the Internet take away Tailscale's second check.** There a device key
  alone gets a caller in, so a key copied from a device where it is a file is enough from that network,
  or from anywhere.
- **The built-in Tailscale is young.** It has run against a private control server, on stand-in
  machines and in virtual machines, and on one Mac, as a person's node and as a system service's; and
  against Tailscale's own service on two stand-in machines.
- **Host names are shared.** Every member holds the roster's names, keys and addresses, and each host's
  wake card.
- **Administrators win.** Someone with root on the host, or on a viewer during a session, is outside
  what Pace Remote can defend against.
- **Only the Linux builds are reproducible.** The `.rpm`, the `.deb`s and the AppImage build to the
  same bytes from the same commit, and anyone can check a nightly with `scripts/reproduce.sh`
  ([packaging](../packaging/README.md#reproducible-builds)). The Windows installer and the Mac app
  come from GitHub Actions, so for those the repository's workflows and administrators are part of
  what you trust.

The project's code is checked with `scripts/ci.sh`, including RustSec's advisory database for every Rust
dependency ([development.md](development.md#local-ci)).
