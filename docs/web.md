# A Guest in a Web Browser

A [guest](using.md#guests) with an invite link can watch the computer in an ordinary
web browser, with nothing installed. The invite page offers **Watch in This Browser**
beside **Open in Pace Remote**; the guest types a name, the owner is asked as for any
guest ("Sam (Chrome on Windows) wants to come in"), and once let in, the guest sees and
hears the computer, uses one game controller, and uses the keyboard and mouse if the
owner allows it. **Built**, on hosts for Linux, Windows and macOS.

The browser connects straight to the computer, on the same guest port an app guest uses
(47603), over [WebTransport](https://www.w3.org/TR/webtransport/), HTTP/3's way for a
page to use a QUIC connection. No server sits in between: the site only serves the page.

## What a Guest Gets

The same as a guest in the app, held to by the computer, not the page:

| | In the browser |
|---|---|
| The picture | H.264 decoded by WebCodecs (AV1 or H.265 where the browser decodes them and the computer offers them), with loss recovery as the apps do it. A change of size or codec (the window resized, the link slowed) costs no pause |
| Sound | Opus, with a buffer that grows and shrinks with the link; **Sound** turns it off and on |
| Keyboard and mouse | When the owner allows it: the pointer, or Pointer Lock for games; the wheel; keys by where they are on the keyboard, and in full screen the keys a browser keeps for itself; touch on a phone |
| One controller | The browser's first controller, with rumble where the browser can |
| Leaving, being removed | **Disconnect**, and the owner's words when the owner ends it ("Your Visit Ended") |
| A lost connection | "Reconnecting to studio…", and back without being asked again, for up to 90 seconds |
| Statistics | Delay, frame rate, codec, loss |

What it never gets is what no guest gets: the clipboard, files, the microphone, other
monitors, the terminal, the fleet.

The invite is the link's fragment (after `#`), which a browser never sends to the site.
The page takes it out of the address bar, so it stays out of the browser's history and
bookmarks, and closing the tab forgets it.

## Browsers

| Browser | What has been run |
|---|---|
| Chrome (156, Linux) | Run headless against stand-in hosts: picture, keyboard and mouse granted and taken back, a controller, removal by the owner, reconnecting after an outage, phone size, light and dark |
| Firefox (Linux) | Run headless against stand-in hosts: picture, sound, removal, reconnecting |
| Edge, Chrome on Android | Written for (Chromium), not run |
| Safari on a Mac, iPhone and iPad | Written for, including Safari's earlier WebTransport draft; not run |

A browser that lacks what the page needs (a secure page, WebTransport, WebCodecs) never
offers **Watch in This Browser**: the page says why, and offers the app.

**Chrome and the local network.** Chrome asks before a page from the internet reaches a
device on your local network. When an invite names only local addresses, the page says
so first ("studio is on your local network. Your browser asks whether this page may
reach devices there: choose Allow."), and if the answer was no, it says where to allow
it again. A computer reached over Tailscale or from elsewhere is not asked about.

[Development](development.md#the-guest-web-page) covers building, trying and publishing
the page.
