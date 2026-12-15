# How It Works

Pace Remote asks you to trust it with every computer you own. This page
shows, in about five minutes, who can reach your machines, who decides
which devices are yours, and what happens when a device is lost. Every
claim here is about what is built today unless it says **planned**;
[security.md](security.md) has the full detail, and the
names of the functions that make each decision.

Pace Remote is early software, and its security has not been reviewed by
anyone outside the project.

## No Server of Ours

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/how-it-works/network-dark.svg">
  <img alt="Inside your tailnet, phone and laptop each connect to desk. desk listens only on its tailnet address and checks two things: Tailscale says the caller is signed in as you, and the roster lists its key. Outside the tailnet, the internet finds no open port, and there is no server of Pace Remote's at all." src="images/how-it-works/network-light.svg" width="560">
</picture>

Your devices find each other through [Tailscale](https://tailscale.com),
which joins them into a private network of their own: your *tailnet*.
Pace Remote adds nothing in between. There is no account with us, no
relay, no cloud service and no port open to the internet. Pace Remote uses
the Tailscale app where it is installed, and carries a Tailscale of its own
that you can sign in to where it is not.

Tailscale is the recommended way, not the only one. You can also turn on
your local network for a computer, or open it to the internet through a port
you forward, and every connection still needs a key on your fleet's list
([what each way asks](security.md#what-each-way-in-asks)). The rest of this
page describes the default.

A computer you share (a *host*) listens only on its tailnet address. Every
caller passes two checks before it sees anything:

1. **Tailscale.** The host asks the Tailscale program on its own machine
   who owns the address calling. Only a device signed in as you gets
   further. (A machine you gave Tailscale tags has no owner, so your
   tailnet's access rules make this check instead.)
2. **The roster.** The caller proves it holds a device key that your
   fleet's roster lists. A key that is not listed is refused and learns
   nothing about your fleet.

The connection is encrypted twice: TLS 1.3 with both sides' keys checked,
inside Tailscale's WireGuard tunnel. Using Tailscale does mean trusting
it: its service decides which devices are on your tailnet
([Tailscale Checks](security.md#tailscale-checks)).

## The Roster: A Signed List Your Devices Pass Around

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/how-it-works/roster-dark.svg">
  <img alt="Five machines, phone, laptop, desk, studio and tablet, each keep a copy of the roster; three hold version 7 and two still hold version 6. When laptop (version 7) connects to studio (version 6), studio takes version 7, but only because the fleet's root key signed it and it is newer. The roster lists each member, its keys and whether it is an admin device, and the keys that were removed." src="images/how-it-works/roster-light.svg" width="560">
</picture>

Your machines together are your *fleet*. The *roster* is its member list:
each machine's name and keys, and the keys that were removed. It carries
a version number and a signature by the fleet's *root key* (the apps call
it the fleet key).

- **Every machine holds a copy.** There is no central copy to go down or
  be taken.
- **Whenever two members connect, they compare versions,** and the one
  holding the older copy takes the newer. A change made on one device
  reaches the rest as they talk to each other; nothing has to visit each
  machine.
- **A copy is taken only if the root key signed it** and it is newer than
  the one held. A forged or edited roster, or one signed by any other key,
  is ignored.

If you know Git: think of a repository where only one person may commit,
every commit is signed, and every clone pulls the newest signed version
and ignores anything else. Unlike Git, a machine keeps only the newest
roster, not its history.

### Why It Is Not a Blockchain

A blockchain exists so that strangers who do not trust each other can
agree on one history, by mining or voting. A fleet has one owner, so it
needs neither: authority is a signature, and the newest signed version
wins. Two parts of Pace Remote really are chains, though, because there
the order matters and no single key should be able to rewrite it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/how-it-works/audit-dark.svg">
  <img alt="studio's audit log as three lines, numbered 41 to 43: a viewing session from phone, then an SSH login from laptop and a kept shell it started. Each line holds the hash of the line before it and is signed by studio. As each line is written, studio hands it to desk and up to three more computers, which keep a copy they never change." src="images/how-it-works/audit-light.svg" width="560">
</picture>

- **The audit log.** Each computer records every device's viewing
  session, SSH login and kept shell, before it happens. Each
  line holds the SHA-256 hash of the line before it, and is signed with
  the computer's own key. As each line is written, the computer hands it
  to up to four of the fleet's other computers, its *witnesses*, which
  keep it and never change it. A program with a shell on that computer
  could rewrite the local file, but not the copies already elsewhere.
  This is the idea behind the witnesses of Certificate Transparency, the
  public logs of web certificates: a log cannot quietly take back what
  others already hold.
- **The recovery code's handovers,** below: each says which root key is
  the fleet's from now on, and each is signed by the one before it.

## Admin Devices

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/how-it-works/admin-dark.svg">
  <img alt="Left: phone and laptop, the devices you carry, hold the fleet's root key as admin devices. Right: desk, studio and server, which share their screens, never hold it. Below: with every admin device off, opening a computer, shells and files, SSH from every device, passing the roster on and audit copies still work; adding or removing a device, making an admin device and reading audit logs wait for an admin device." src="images/how-it-works/admin-light.svg" width="560">
</picture>

An *admin device* is a device that holds the fleet's root key, so it can
change the fleet: add and remove machines. Everything else in the fleet only
checks that key's signature.

The devices you carry (your phone, your laptop) join as admin devices by
default, so you can add or remove from whichever is in your hand. Turn Admin
Device off (`--no-admin`) for one that should only open your computers. The
computers that share their screen do not become admin devices when they join:
a computer you leave running, perhaps with an AI agent working on it, is the
machine most exposed to a bad program, so it should hold nothing that can
change who is in the fleet. Two exceptions: the device that created the fleet
is one, even if it shares its screen, and `pace admin add` makes any computer
one on purpose. More admin devices means more copies of the key, and a stolen
one keeps its copy until the recovery code replaces the key
([Admin Devices](security.md#admin-devices)).

The root key is kept in each system's own store and **asks for you before it
signs**, saying which change it is for: Face ID or a passcode on a phone, and a
passphrase on a computer
([The Person, Before the Root Key Signs](security.md#the-person-before-the-root-key-signs)).

**When every admin device is off,** the fleet keeps working: you can open
your computers and use shells and files. Only changing the fleet waits for an admin device.

## Removing a Device, Losing One, and the Recovery Code

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/how-it-works/recovery-dark.svg">
  <img alt="From top to bottom: the recovery code, kept on paper or in a password manager and on no device, names the fleet's root key. The root key, on admin devices only, signs the roster and requests to read audit logs. The roster lists each machine's device key, which is made on that machine and never leaves it. Below, the chain of handovers: link 1, signed by root key A, names the code; link 2, signed by the code, names root key B after a device was stolen." src="images/how-it-works/recovery-light.svg" width="560">
</picture>

- **Removing a device.** On an admin device, choose Remove (or run `pace
  remove`). The new roster lists its keys as removed, and each computer
  ends that device's sessions as soon as it has
  the new roster. A removed key is never let back in: the machine joins
  again with new keys.
- **Losing a device that is not an admin device.** Remove it, as above.
- **Losing an admin device.** Removing it is not enough: whoever has it
  holds a copy of the root key, and can sign anything you can. This is
  what the *recovery code* is for.

The **recovery code** stands above the root key. It is shown once, when
the fleet is created, and you keep it on paper or in a password manager:
no program keeps it on any device. It signs only one thing, a *handover*
that names the fleet's root key and the next code from now on, and every
machine keeps the chain of handovers it first saw and accepts it only
when it grows by a link the code signed. So a stolen root key cannot
replace itself, undo your replacement, or swap the code.

**Use Recovery Code** (`pace recover`) is the one way to use it. On an
admin device it replaces the root key, so a stolen one's copy signs
nothing that counts; on any other device it takes the fleet back when no
admin device is left. Either way a new root key is made, the code names
it and the next code, and as the new roster spreads, every machine
refuses everything the old key signed. With no code and no admin device,
each computer has to be added to a new fleet by hand.

[Lost or stolen devices](using.md#lost-or-stolen-devices)
walks through each case; [The Recovery Code](security.md#the-recovery-code)
has the rest, including what a thief can do before you use it.

## What Stays on Each Machine and What Travels

| | Where it is | Does it travel? |
|---|---|---|
| **Device key** | Made on each machine, in its secure store where it has one (TPM, Secure Enclave, Android Keystore), otherwise a file only its user can read | Never. The roster carries only its fingerprint |
| **Root key** | Admin devices only | Only when you make another admin device: to that one device, inside an authenticated connection |
| **Recovery code** | On no device | Never kept by any program |
| **Roster** | Every machine | Yes, on every connection between members |
| **Host settings** (SSH on by default) | That computer only, changed on that computer | No |
| **SSH client settings** (a `Host` block per computer, included from `~/.ssh/config`) | Each desktop device, rewritten from the roster whenever it changes | No: each device writes its own |
| **Audit log** | The computer it is about | Each line to up to four other computers, its witnesses |

## AI Agents

An AI agent is a program on one of your devices. It uses SSH like anything else
there, can do what you can do on your computers, and is recorded under the
device in each computer's audit log. It cannot change the fleet, because the
root key asks for you before it signs.

The diagrams are drawn by
[images/how-it-works/build.py](images/how-it-works/build.py) and the
machine names in them are examples.
