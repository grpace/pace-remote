# A Guest in a Web Browser

A [guest](using.md#guests) with an invite link can watch the computer in an ordinary
web browser, with nothing installed. The invite page offers **Watch in This Browser**
beside **Open in Pace Remote**; the guest types a name, the owner is asked as for any
guest ("Sam (Chrome on Windows) wants to come in"), and once let in, the guest sees and
hears the computer, uses one game controller, and uses the keyboard and mouse if the
owner allows it. **Built**, on hosts for Linux, Windows and macOS.

The browser connects straight to the computer, on the same guest port an app guest uses
(47603), over [WebTransport](https://www.w3.org/TR/webtransport/): HTTP/3's way for a
page to use a QUIC connection's streams and datagrams. Nothing goes through a server of
ours; the page's site only serves the page.

| Page | |
|---|---|
| Where it lives | `apps/web`: the page, its scripts and styles, and the headers its site sends (`_headers`, one block for each path) |
| What it shares with the apps | `crates/pace-web`, Rust built for the browser: pace-protocol's messages, the proof, reassembly, receiver reports, input, the session's rules and the words a guest reads |
| How it is built | `scripts/build-web.sh`, into `target/web/` |
| What the computer runs for it | `pace_network::web` (choosing TLS by protocol, HTTP/3 and WebTransport) and `pace_network::guest` (the proof); see [protocol](protocol.md#a-guest-in-a-browser) and [security](security.md#a-guest-in-a-browser) |

## What a Guest Gets

The same as a guest in the app, held to by the computer, not the page:

| | In the browser |
|---|---|
| The picture | H.264 decoded by WebCodecs (AV1 or H.265 where the browser decodes them and the computer offers them), drawn on a canvas in a worker, with loss recovery as the apps do it. A change of the stream's codec or size (the window resized, the link slowed) is opened ahead in a second decoder when the computer says it is coming, so it costs no pause, and the page answers at once when it can't, so it never holds the change back |
| Sound | Opus, decoded by WebCodecs, played by an AudioWorklet with a buffer that grows and shrinks with the link; **Sound** turns it off and on |
| Keyboard and mouse | When the owner allows it: the pointer where it is on the picture, or moved by itself under Pointer Lock (games); the wheel; keys by where they are on the keyboard (`KeyboardEvent.code`), and with Keyboard Lock in full screen the keys a browser keeps for itself; touch on a phone |
| One controller | The Gamepad API's first controller, with its Guide button held back, and rumble where the browser can |
| Leaving, being removed | **Disconnect**, and the owner's words when the owner ends it ("Your Visit Ended") |
| A lost connection | "Reconnecting to studio…", and back without being asked again, for up to 90 seconds |
| Statistics | Delay, frame rate, codec, loss |

What it never gets is what no guest gets: the clipboard, files, the microphone, other
monitors, the terminal, the fleet.

## Browsers

| Browser | What has been run |
|---|---|
| Chrome (156, Linux) | Run headless against stand-in hosts: picture, keyboard and mouse refused, granted and taken back, a controller reaching the host, removal by the owner, reconnecting after an outage, phone size, light and dark. Its sound plays into the worklet; headless Chrome sends silence to the system, so what reaches the speakers was heard in Firefox only |
| Firefox (Linux) | Run headless against stand-in hosts: picture, sound (a tone arrived at a private PipeWire sink), removal, reconnecting |
| Edge, Chrome on Android | Written for (Chromium), not run |
| Safari on a Mac, iPhone and iPad | Written for: the computer handles Safari's earlier WebTransport draft. Not run. A Safari without WebTransport is told so, and offered the app |

A browser that lacks what the page needs (a secure page, WebTransport, WebCodecs) never
offers **Watch in This Browser**: the page says why, and offers the app.

**Chrome and the local network.** Chrome asks the person before a page from the
internet reaches a device on their local network. When an invite names only local
addresses, the page says so before Chrome asks ("studio is on your local network. Your
browser asks whether this page may reach devices there: choose Allow."), and if the
answer was no, it says where to allow it again. A computer reached over Tailscale or
from elsewhere is not on the local network, and is not asked about.

**What the computer does for particular browsers,** each found by running it:

- It never stops the browser's QPACK streams, though it reads nothing from them: Chrome
  ends the connection when they are stopped.
- It ends a session with WebTransport's close capsule and leaves the request stream
  open, then closes the connection half a second later: Chrome 156's page crashes when
  the stream is finished as the specification allows.
- It sends no settings of WebTransport's draft 14: Safari would then wait for flow
  control the computer does not send.

## Trying It Here

Build the page and serve it on this computer alone, with the headers its site sends:

```sh
rustup target add wasm32-unknown-unknown   # once
scripts/build-web.sh serve                  # http://localhost:8797/guest
```

A computer takes a session only from the project's page (`https://remote.greg.tech`) or one its
owner names. Name the local one on a stand-in host, give it a guest port of its own, and
make an invite:

```sh
scripts/standin.sh up --hosts 1
PACE_GUEST_WEB_ORIGIN=http://localhost:8797 scripts/standin.sh host studio restart --guest-port 47604
scripts/standin.sh as laptop pace guest invite studio
```

Open the invite with the page's address in front of `#` changed to the local one
(`http://localhost:8797/guest#…`) in a browser with a profile of its own, and
choose **Watch in This Browser**. `pace guest allow sam --on studio` lets the guest in,
and `--keyboard-mouse on` gives them the keyboard and mouse
([development](development.md#a-guest-on-the-stand-in-fleet)).

`scripts/build-web.sh check` lints the Rust half for WebAssembly; the full `scripts/ci.sh` runs it.

## Publishing

The page is published on the project's site, `https://remote.greg.tech`, at `/guest`.
The site is static files served by Caddy from a repository of its own; pushing its
`main` branch deploys it.

**Nothing on the page's origin may run any script but the page's own.** Everything the
page keeps (each invite's key, a certificate a computer named later, the invite in the
tab) is the origin's, and so is the Origin a computer checks: any other script there
could register a service worker over the page and use them. The site's marketing pages
run none: its Caddyfile sends them `script-src 'none'`. The origin is one constant,
`pace_protocol::guest::web::ORIGIN`, which hosts take browsers from and invite links
start with (`https://remote.greg.tech/guest#…`); `scripts/build-web.sh` reads it and
says where to publish. Links written before the site moved
(`https://greg.tech/remote/guest#…`) are still read by the apps, and that address sends
a browser on to `/guest` with the fragment kept.

`scripts/build-web.sh` makes what the site takes:

| Built here | In the site's repository |
|---|---|
| `target/web/site/guest.html` | `site/guest.html`: the page, at `/guest` |
| `target/web/site/guest-assets/` | `site/guest-assets/`: its scripts, WebAssembly, styles, fonts and pictures, apart from the site's own `/assets` |
| `target/web/Caddyfile.guest` | The lines for those two paths in `Caddyfile`, made from `apps/web/_headers` |

1. Run `scripts/build-web.sh` here. Its headers name the published origin; for a copy
   tried elsewhere, name that one: `PACE_WEB_ORIGIN=http://localhost:8798
   scripts/build-web.sh` (`serve` names its own).
2. Copy `target/web/site/` over the site's `site/` (`cp -r target/web/site/. SITE/site/`).
   It replaces `guest.html` and `guest-assets/` and touches nothing else.
3. In the site's `Caddyfile`, put the lines of `target/web/Caddyfile.guest` in place of
   the guest page's own block (`@guest_page` and `@guest_assets`, or the older `@guest`).
   The first time, two more lines change, so that the site's headers for every other
   path stay off these two:

   ```caddyfile
   @notguest not path /guest /guest-assets/*
   header @notguest Permissions-Policy "camera=(), microphone=(), geolocation=(), payment=(), usb=(), interest-cohort=()"
   ```

   The first in place of `@notguest not path /guest`, the second in place of the
   `Permissions-Policy` line in the site-wide `header` block. That block deletes a header
   (`-Server`), which has Caddy apply all of it after every other `header`, so a
   Permissions-Policy there would replace the page's.
4. Try it in the site's container before pushing, with a stand-in host naming that
   address:

   ```sh
   podman build -t pace-remote-site . && podman run --rm -p 127.0.0.1:8798:80 pace-remote-site
   PACE_GUEST_WEB_ORIGIN=http://localhost:8798 scripts/standin.sh host studio restart --guest-port 47604
   ```

   Open an invite at `http://localhost:8798/guest#…`, and check the headers:
   `curl -sI http://localhost:8798/guest` and `/guest-assets/worker.js` carry the page's,
   `/` and `/privacy` keep `script-src 'none'`.
5. Push the site's `main`, which deploys it.

The app-link files the site serves (`/.well-known/apple-app-site-association` and
`/.well-known/assetlinks.json`) say which builds of the apps may open `/guest` links
themselves ([apple.md](apple.md#invite-links), [android.md](android.md)); they belong to the
site's repository, not this build.

The page's headers, and why:

| Header | Why |
|---|---|
| `Content-Security-Policy: default-src 'none'; script-src https://remote.greg.tech/guest-assets/ 'wasm-unsafe-eval'; worker-src https://remote.greg.tech/guest-assets/; connect-src 'self' https:; style-src 'self'; font-src 'self'; img-src 'self' blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types pace-remote` | Only scripts in the page's own folder run (a CSP source can name a path only with its origin, so `apps/web/_headers` writes `{origin}`, which the build fills in), WebAssembly may be compiled, nothing loads from another site, and nothing may frame it. A script starts only from an address the page's Trusted Types policy made, which it makes for the page's own files (`watch.js`). `connect-src` names only the scheme, since the computer's address is in the invite: the page itself connects nowhere but the computer it names |
| `Referrer-Policy: no-referrer` | The page sends its address to nobody |
| `Permissions-Policy` | No camera, microphone, location, payment or USB; controllers, full screen and the local network for the page itself. Keyboard Lock is not a feature this header names: it works in full screen without it |
| `Cross-Origin-Opener-Policy` and `-Embedder-Policy` | Alone in its process, the page gets the precise clock receiver reports are measured by |
| `Cross-Origin-Resource-Policy: same-origin` (its files) | No other site can load the page's scripts or WebAssembly |
| `Cache-Control: no-cache` | A changed page or script is fetched at once, never mixed with an older one |

The invite is the link's fragment (after `#`), which a browser never sends to the site.
The page reads it once and takes it out of the address bar, so it stays out of the
browser's history, a bookmark and a shared screen; the tab keeps it (`sessionStorage`) so
a reload, and **Join Again** after one, still find it, and closing the tab forgets it. The
page sends it nowhere but to the computer the link names, over a certificate the link
names. A browser keeps one key for each invite, under the link's hash, and forgets it
and any certificate the computer named later when the visit is over for good.
