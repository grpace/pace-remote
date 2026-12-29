# Pace Remote Brand Kit

Everything that makes a screen, a page or an icon recognizably Pace Remote:
the name, the logo, the colors, the type, and how every component looks and
behaves. The desktop app, the viewer's own window, the iPhone and iPad app,
the Android app and the pages on the web all follow this one kit.

| File | What it is |
|---|---|
| [guide.html](guide.html) | The kit shown: open it in a browser |
| [tokens.json](tokens.json) | Every color, size, radius and timing as data. Code takes its values from here |
| [logo/](logo/) | The mark and the wordmark, as SVG |
| [icon/](icon/) | The app icon as SVG, PNG from 16 to 1024, and `.ico` |
| [fonts/](fonts/) | Host Grotesk and Martian Mono, with their licenses; the terminal's fallbacks for symbols and emoji, with theirs |
| [build.py](build.py) | Draws the logo and icon files from their definition |

## Direction

- **Product.** Pace Remote makes every computer you own usable from
  whichever device you are holding, inside your own private network.
- **Character.** Exact, quiet, mechanical: a well-made instrument, not a
  web page.
- **World.** The equipment rack and the control desk. Matte black panels,
  engraved labels, one indicator lamp per machine.
- **Organized by your computers.** Home shows them, the sidebar lists
  them, and what is open belongs to one of them. A computer is recognized
  by what its screen last showed before its name is read.
- **Moments.** Two places carry color. The **lamp**: a small green light
  wherever something is live. And the **remote screens**: the one you
  opened, and each computer's last picture on its card and in the sidebar.
  They are the only pictures in the app; all around them is graphite and
  paper.
- **One sheet on the ground.** The window is the sunken graphite, and what
  stands around the work (the sidebar, the title row) lies on it. The page
  is one lifted sheet. Nothing else is boxed that does not have to be.
- **Signature.** The **screen shape**: the rounded rectangle that is the
  bowl of the p. Every letter of the wordmark is built from that shape,
  and it comes back as the device glyphs, the QR panel and the key cap.

## The Name

- **Pace Remote.** Two words, both capitalized, wherever the name is
  written. Never "PaceRemote", "Pace remote" or "PR". Only the logo is
  lowercase, and the logo is never typed.
- The first mention on a page is the full name. After that, "Pace Remote"
  again or "the app": not "Pace" alone, which is a person's name.
- A person's set of machines is their **fleet** ("Your Fleet", "Join a
  Fleet"). Fleet is a word in the product, not part of its name.
- Programs: the app is `pace-remote`. The command-line tools keep their own
  names (`pace`, `pace-host`, `pace-viewer`).
- Where a space cannot go: `paceremote` in an identifier or a wire
  string, `pace-remote` in a file or folder name.

## Voice

- Say what happens, in the order it happens, in words a person outside the
  project knows. "Your other devices can't open this computer yet", not
  "Host service inactive".
- A refusal says what was refused and what to do next.
- **Title Case** for anything that names something: titles, headings,
  buttons, menu items, tabs, switches, field labels, statuses ("Ready",
  "Not Sharing", "You're Here"), capability names. **Sentence case** for
  anything that says something: descriptions, hints, placeholders,
  notices, errors, confirmations.
- **A heading written as a sentence says something**, so it is sentence
  case: one with its own subject and verb, such as a card's headline
  ("Your other devices can open this computer"), an empty state's
  heading ("Computers you add will be here") or a banner's title ("SSH is
  off on studio"). A heading that names (a page, a section, a dialog, an
  action, a status) is Title Case, imperatives included ("Make a
  Recovery Code", "Type This Code There").
- A button says what it does ("Add", "Join a Fleet"), never "OK"
  or "Submit". A destructive button or menu row names the thing ("Remove
  studio", "Update studio"), never a role ("This Computer" is the device
  you are on), and ends in one ellipsis character only when a dialog
  follows ("Remove studio…").
- An instruction that names a button or a field names one that exists on
  the device it is about, in the words on it ("choose Join a
  Fleet", not a button that was renamed).
- No exclamation marks, greetings, emoji, or "please", "simply", "just".
- A short string has no period at its end. A claim has a number or it goes.
- Numbers carry their unit: 7 ms, 60 fps, 20 Mb/s.
- **Sizes** are in powers of 1000, as file managers show them: 812 B,
  14.2 KB, 3.1 GB, and 64 KB rather than 64.0 KB. A limit is a round
  number in that unit (Quick Look reads 64 KB), so a label never says
  65.5 KB. Bitrates are in bits (20 Mb/s), file transfer rates in bytes
  (48 MB/s).
- **Times** are the 24-hour clock everywhere, on every platform: 14:02,
  14:02:31 where seconds matter, "Nov 19, 14:02" in a sentence and
  "2026-11-19 14:02" in a column. The app cannot read every system's
  12- or 24-hour setting, and one clock reads the same in a picture, a
  log and a support message.

### Keep It Short

- **A message says what happened, then the next step.** One or two short
  sentences, about 20 words. When there is no next step, stop at what
  happened.
- **No internals.** Say what the person sees or can do, not how it works.
  No process, protocol or file names unless the person types them. A cause
  stays whenever it changes what they would do ("Its key changed").
- **Never drop an honest cause.** Short means fewer words around the
  cause and the fix, never leaving either out.
- **Don't repeat the heading.** The line under a heading starts with what
  the heading did not say.
- **A hint is one line**, about 60 characters. A description under a
  control is earned only when the label leaves a person unsure what
  happens, what it costs or who gets access. Otherwise there is none.
- **Explain once.** A concept is explained where it is set up, and is only
  named everywhere else. "Only a device your fleet lists gets in" belongs
  on one page, not on every row.
- **Cut filler.** "By itself", "now", "in order to", "at any moment", "for
  good" go when the sentence stands without them. Contractions are normal:
  can't, couldn't, isn't, it's.

### One Shape for Each Message

| Message | Shape | Example |
|---|---|---|
| Error | What failed, why, what to do | "Couldn't reach studio" / "It isn't answering. Check that it's on." |
| Refusal | Who refused, what to do | "studio doesn't admit this device" / "Add it from an admin device." |
| Confirmation | What is now true | "studio is in your fleet" |
| Question | The act as a question, what it costs, the verb on the button | "Remove studio?" / "Its keys stop working." / **Remove studio** |
| Progress | The verb in -ing, its object, an ellipsis | "Connecting to studio…" |
| Waiting | What it waits for, and a way out | "Waiting for the code…" / **Stop Waiting** |
| Empty state | What will be here, and the one button that puts it there | "Computers you add will be here" / **Add a Device** |
| Permission | What the system will ask, and what it allows | "macOS asks for Screen Recording, so your devices can see this Mac." |

- An error's first words name the act: "Couldn't remove studio", not
  "Error" or "Something went wrong".
- On the command line, errors are the same words in one line,
  lowercase after the program's name, with the fix after a colon or on
  the next line. Flags, commands and paths stay as typed.

## Words We Use

One word for each thing, in the apps, the viewer, the command line,
`pace doctor` and the docs. Protocol and architecture docs may also use
the technical word, once they have said which everyday word it means.

| Say | For | Not |
|---|---|---|
| **computer** | One you can open: its screen, terminal and files | host, server, PC, box |
| **device** | Anything in your fleet, and what you are holding | machine, member, peer, client, node |
| **this computer**, **this device** | The one you are on | local machine, here (as a noun) |
| **fleet** | Your computers and devices | network, group, team, account |
| **your fleet's list** | Who is in the fleet | roster, registry |
| **admin device** | A device that can add and remove others | root device, owner device |
| **fleet key** | What an admin device holds | root key, master key |
| **key** | What proves a device is yours | identity, credential, certificate |
| **recovery code** | Takes the fleet back if admin devices are lost | backup key, seed |
| **join code** | What a new device shows, to add it | pairing code, PIN, token |
| **screen** | What you see of a computer | display, desktop, stream, video |
| **monitor** | One of the computer's real screens | display, output, head |
| **added screen** | A screen Pace Remote made on the computer | virtual display, virtual monitor |
| **session** | One device's connection to a computer, while open | stream, link, connection (as a noun for it) |
| **terminal** | A shell in a tab | console, SSH session |
| **running terminal** | A terminal that runs on after you close its tab. The command line and the docs for it say kept shell | persistent session, tmux |
| **guest** | Someone you invited to one computer | visitor, temporary user |
| **invite**, **invite link** | What you send a guest | invitation |
| **clipboard** | Copy and paste between devices | pasteboard |
| **sign in**, **sign-in** (noun) | An account or a computer's lock screen | log in, login |
| **Tailscale**, **tailnet** | The private network, by its own name | VPN, mesh, overlay |
| **local network** | The same Wi-Fi or wired network | LAN, subnet |

| Verb | For | Not |
|---|---|---|
| **Open** | Start a session on a computer | Connect to, Launch, View |
| **Disconnect** | End your session | Leave, Quit, End Session |
| **Reconnect** | Get a dropped session back | Resume, Retry |
| **Disconnect Others** | End the other devices' sessions on a computer, and open it here | Take Over, Steal, Kick |
| **Share** | Let your devices open this computer | Host, Publish, Serve |
| **Add**, **Remove** | Put a device in the fleet, take it out | Enroll, Pair, Kick, Revoke |
| **Join**, **Leave** | This device enters or quits a fleet | Enroll, Unpair |
| **Delete** | Destroy something (a file, a group) | Remove, Erase |
| **Let In**, **Turn Away** | Answer a guest at the door | Accept, Deny, Reject |
| **Approve** | An admin device accepts a new key | Sign In, Authorize, Trust |
| **Allow** | Give a system permission | Grant, Enable |
| **Turn On**, **Turn Off** | A setting | Enable, Disable, Switch On |
| **Try Again** | Repeat what failed | Retry |
| **Cancel** | Back out, nothing changes | Abort, Dismiss |
| **Close** | Put away a window, sheet or tab | Dismiss, Exit |
| **Wake** | Start a sleeping computer over the network | Power On |

- **Leave** is only for a fleet. A session is disconnected.
- **A computer is also a device.** Say computer when it is the thing being
  opened, device when the role does not matter ("Add a device") or when
  it is the thing in your hand.
- **Host** remains the name of the program `pace-host` and of its flags.
  **Viewer** is the program `pace-viewer`. In a sentence for a person, say
  "the computer" and "its window".

## The Logo

The mark is a **p whose bowl is a screen.** One line, one color. The
wordmark, **pace remote**, is built from that same screen, letter by
letter. It is a construction, not a typeface: `build.py` holds every
number, and no font is involved.

- **One grid.** The line is 4 units. A thinner line, 3 units, crosses the
  middle of the a and the e. Every edge and every end is on a whole unit.
- **One height.** A letter is line, opening, thin line, opening, line:
  4 + 6 + 3 + 6 + 4 = 23 units.
- **One shape.** The screen is one stroke wider than it is tall, 27 by 23,
  with corners that turn on 6 outside and 2 inside about one center. It
  is a closed shape, so its opening has four round corners like a bezel.
- **Every letter is that screen.** o is the screen. p is the screen on a
  stem that drops 8. c is the screen open on the right. e is the screen
  opened at the lower right, with the thin line across. a is an arm over
  a closed bowl whose top is the thin line. r is the screen's top left
  (stem, top line, corner), and its arm stops on the thin line's top
  edge, where the a and the e divide. m is three stems and two counters
  of four strokes each (44 wide). t rises 6, is five strokes wide, and
  has a crossbar on the x-height and a foot.
- **Open ends** stop 1 unit short of the letter's edge.
- **Space is three numbers:** 5 between two closed sides, 4 where one
  side is half open (the a's arm, the e's lip), 3 where one is open (c,
  r, t), and 12, three strokes, between the words. They were set by
  measuring the white between each pair and rounding to the grid.
- **Lowercase, always.** The logo reads "pace remote". In a sentence the
  name is still written Pace Remote (see The Name): the logo is a drawing,
  not a spelling.
- **Heavy cuts at small sizes.** On the tile the mark is drawn at 1.25, so
  its line is 5 of the tile's 64 units; from 48 pixels up that is the
  icon. At 32 pixels and under that line would land on half pixels, so a
  heavier cut is used, its line an eighth of the tile and every edge of
  the letter on a whole pixel: `logo/mark-small.svg` on quarters of the
  tile for 16 and 32 pixels (also `icon/favicon.svg`, a tray or menu-bar
  icon), and `icon/app-icon-24.svg`, drawn on the 24-pixel icon's own
  pixels, where quarters would fall on half pixels. Each has a light
  tile too (`-light`), for a dark background.
- **The tile.** For app icons the mark sits on a plain tile: ink with a
  paper-white mark (the icon), or paper with an ink mark (where a system
  asks for a light one, and beside or above the wordmark on a dark
  background, so the tile does not vanish). The tile is shaded top to
  bottom inside one neutral, and has corners at 22.6% of its side. iOS
  and Android mask a square themselves: give them the `-square` files.
  macOS wants a margin around the tile: give it `icon/app-icon-macos.svg`.
- **The lockup** is the tile, then the wordmark, on one line: the tile is
  64 of the wordmark's units, centered on the letters' middle, 20 units
  before the p.

| File | Use it |
|---|---|
| `logo/lockup.svg`, `-on-dark` | The logo. First choice everywhere there is room |
| `logo/wordmark.svg`, `-on-dark` | Where the icon is already on the page, or there is one line of room: a title bar, an About page, the top of the app's sidebar. Its p is the mark: nothing goes beside it |
| `logo/mark.svg`, `-on-dark` | The bare p, where there is no room for the wordmark: a folded sidebar, a tab |
| `logo/stacked.svg`, `-on-dark` | Splash screens and covers |
| `logo/wordmark-mono.svg`, `logo/mark-mono.svg`, `logo/mark-small.svg` | They take `currentColor`: a toolbar, print, engraving |
| `icon/app-icon.svg`, `icon/png/`, `icon/pace-remote.ico` | The program's icon on every desktop |
| `icon/favicon.svg`, `icon/app-icon-24.svg`, each with `-light` | The heavy cuts: 32 and 16 pixels, and 24. The light ones on a dark background |
| `icon/app-icon-square.svg`, `-light`, `icon/png/apple-touch-icon-180.png` | iOS and Android |
| `icon/app-icon-macos.svg` | macOS: the tile with its margin |
| `icon/tray.svg`, `icon/tray-connected.svg`, `icon/tray/` | The tray and menu bar's mark, plain and connected, at each size a panel asks for (see The Connected Mark) |
| `logo/social-card.svg`, `.png` | The repository's cover, and a link preview where a page has none of its own, 1280 by 640: the wordmark alone, with no lamp, since a lamp needs its word. The site's pages have their own (The Site) |

Rules:

- **One color.** Ink on light, paper on dark. Never a gradient, an
  outline, a shadow or a glow, and never an accent color. The one
  exception is The Connected Mark, below.
- **Clear space:** the height of a letter (23 units) on every side of the
  wordmark, and a quarter of the tile around the tile.
- **Smallest sizes:** the tile at 16 px; the bare mark at 12 px tall; the
  wordmark with its letters 8 px tall.
- **Do not** stretch or slant it, set it on a busy photograph, redraw or
  respace a letter, capitalize it, set the name in a font beside the mark
  as if that were the logo, or put the mark inside a sentence.

### The Connected Mark

On a computer someone has open, the tray or menu bar's p says so: **its
counter, the screen inside the letter, lights up.** The mark's own screen
becomes the lamp, so it takes no badge and no second icon.

- **Only here.** This is the one place the mark takes a color or a glow,
  because here the color is the lamp and means what a lamp means: live.
  The logo, the app icon and every other use stay one color.
- **The light.** The counter is signal 400, rising to signal 300 at its
  middle, and its light falls softly on the tile around the letter. The
  letter stays paper. It is steady: it never pulses.
- **Plain means nobody.** With nobody connected it is the plain mark.
- **Linux and Windows** show the tile, which reads on a light or a dark
  panel. Each size is drawn on its own pixels (16, 20, 22, 24, and their
  doubles), so a panel that halves a double lands on the smaller drawing.
- **A Mac** shows the bare p as a template image, so the menu bar colors
  it. A template cannot hold a color, so the lit counter is a layer of its
  own over it (`icon/tray/menu-bar-lamp.png`), with the letter cut out: the
  p keeps following the bar, and only the green is fixed.
- `build.py` draws all of them from the mark's construction. Nothing is
  drawn by hand.

## Color

The app is **graphite and paper**: a warm neutral ramp from white to
near-black. Color means something, so there is very little of it.

- **Signal green is the lamp.** It means live: a computer that is ready,
  a session that is open. It appears as an 8-point dot beside a word,
  in the counter of The Connected Mark, and in the terminal's green (a
  program's own color). Nothing else is green: not the Meter, not a
  button, not a card.
- **Amber** warns that something will need attention. **Red** is for what
  failed or what destroys. Both are lamps and text, not backgrounds,
  except for the small well behind a banner's lamp.
- **The accent** fills the primary button, the switch that is on, the
  checkbox that is checked and the focus ring, and it colors the selected
  item: a selected sidebar row or tab has the surface color, with its
  icon and label in the accent's text color. It is **ink** (black on
  light, white on dark), so the whole app is black, white and one lamp.
- Color is never the only signal: a status has a word, an error has a
  sentence.
- No hue gradients, no gradient text, no colored shadows, no glows,
  except the light of The Connected Mark and its one other use, the
  outline of an agent's mark (below). Any other gradient may only
  move between two steps of one neutral.
  The evening coast of the store pictures and the site (The Site) is a
  picture, not a surface: nothing in an app takes its colors.
- In the dark theme, depth is a step of surface, not a shadow.

| Role | Light | Dark |
|---|---|---|
| Ground (the window: sidebar, rail, title row) | graphite 150 | graphite 950 |
| Ground hover (a row on it, under the pointer) | graphite 75 | graphite 900 |
| Ground quiet (what is set into it: the search field, a computer with no picture in a small place) | graphite 225 | graphite 800 |
| Background (the page) | graphite 25 | graphite 900 |
| Surface (cards, sheets) | white | graphite 850 |
| Sunken (tracks, code) | graphite 100 | graphite 950 |
| Border | graphite 200 | graphite 800 |
| Text | graphite 900 | graphite 50 |
| Muted text | graphite 600 | graphite 400 |
| Faint text | graphite 550 | graphite 450 |
| Live | signal 600 | signal 400 |
| Warning | amber 600 | amber 400 |
| Danger | red 600 | red 400 |

The page and the ground are told apart by their color alone, in both
themes: no line stands between them. On the quiet ground, words are the
text or the muted color, never the faint one. A **picture's edge** is a
1-point line inside it, at 10%, dark in the light theme and white in the
dark, so a white screen still ends on a white card.

**The terminal's colors** (`terminal` in `tokens.json`) follow the same
roles. Its ground is the page's in the light theme, a sheet as every page
is, and the sunken surface in the dark; its text is the text color. The
sixteen colors programs name are the graphite ramp for black, white and
the grays, signal for green, amber for yellow, red for red, and the
Cobalt, Violet and Cyan colors in the tokens for blue, magenta and
cyan. Bright is one step deeper than normal in the light
theme and one step lighter in the dark, so bold text gains contrast in
both. The selection is graphite 300 (light) or 700 (dark) behind the text.

| Color | Light | Dark |
|---|---|---|
| Ground, text | graphite 25, graphite 900 | graphite 950, graphite 50 |
| Black, bright black | graphite 900, graphite 550 | graphite 800, graphite 450 |
| Red, bright red | red 700, red 800 | red 400, `#F58A80` |
| Green, bright green | signal 800, signal 900 | signal 400, signal 300 |
| Yellow, bright yellow | amber 700, amber 800 | amber 400, amber 300 |
| Blue, bright blue | Cobalt `#3348D6`, `#2A3BB5` | Cobalt `#8496FF`, `#A0AEFF` |
| Magenta, bright magenta | Violet `#6941D9`, `#5733BC` | Violet `#A68DFF`, `#BBA8FF` |
| Cyan, bright cyan | Cyan `#0B6B8A`, `#095772` | Cyan `#58C4E8`, `#80D3EF` |
| White, bright white | graphite 300, white | graphite 300, white |

Every color a program writes text in reaches 4.5:1 on the terminal's
ground, except the one at the ground's own end of the ramp (white and
bright white on light, black on dark), which programs fill behind text.
Programs also pair the colors themselves (tmux's status line is black on
green), so the terminal keeps a floor as it draws: text closer than 3:1
to its background takes the terminal's text or ground color, whichever
reads.

Contrast, checked for every pair that meets, in both themes, by
`scripts/check-docs.py`: body text at least 7:1; muted text at least 4.5:1
on everything; faint text at least 4.5:1 on the ground, the page, a surface
and a sunken surface; text on an accent at least 4.5:1; a lamp and an accent
against what is behind them at least 3:1. Red as text uses the danger-text
color.

## Appearance: What a Person Can Change

Pace Remote is used for hours, on screens that differ. These are settings,
remembered per device, and every one keeps the rules above.

| Setting | Choices |
|---|---|
| Theme | System, Light, Dark |
| Text Size | Small, Default, Large, Larger, and on a desktop Largest (1.4 times, `text-scale` in the tokens). A phone also offers System, which follows the phone's own text size, as large as it goes |

## Type

Two families, both under the SIL Open Font License and shipped inside the
apps. The wordmark is the only wide thing in the brand, so the type
beside it is plain: **one family for everything a person reads, one for
everything a person copies.**

- **Host Grotesk** for names and sentences: SemiBold for a page's title,
  a dialog's title and a card's name, Medium for labels and buttons,
  Regular for sentences. Titles of 19 points and up are set 1 to 2% tighter.
  Its digits are all one width, so a number that changes in place does
  not move.
- **Martian Mono**, narrowed (width 87.5, or 75 for a long fingerprint),
  for everything a person copies or compares: codes, fingerprints,
  commands, addresses, and numbers that sit in a column.

| Style | Size / line | Face | For |
|---|---|---|---|
| Hero | 80 / 84 at 1440 wide and over, scaling with the window down to 40 / 42 | Host Grotesk SemiBold | The site's headline (never in the apps) |
| Lead | 34 / 42; 20 / 26 on a phone | Host Grotesk SemiBold | The name on Home's lead card |
| Display | 28 / 36; 32 / 40 on a phone and a tablet | Host Grotesk SemiBold | A page's title |
| Title | 19 / 26 | Host Grotesk SemiBold | A dialog's title, a section |
| Heading | 17 / 22 | Host Grotesk SemiBold | A card's name |
| Body | 15 / 22 | Host Grotesk Regular | Sentences |
| Label | 14 / 20 | Host Grotesk Medium | Buttons, tabs, field labels |
| Small | 13 / 18 | Host Grotesk Regular | Secondary lines, hints |
| Status | 13 / 16 | Host Grotesk Medium | The word beside a lamp |
| Caption | 12 / 16 | Host Grotesk Medium | The sidebar's statuses and headings |
| Dock | 11 / 14 | Host Grotesk Medium | A place's name in the dock |
| Code | 12 / 18 | Martian Mono 87.5 | Anything copied |
| Terminal | 12 / 16 | Martian Mono 87.5, bold in Medium | A terminal's grid |

- **Fallbacks, never a face of the app's own text:** Symbols Nerd Font
  Mono (MIT) for Powerline and Nerd Font symbols and Noto Emoji (SIL Open
  Font License, one color) for emoji, both carried in `fonts/`, then the
  system's font for Chinese, Japanese and Korean. They draw only the
  characters the kit's two faces lack, mostly what a program writes in
  the terminal.
- Three weights: 400, 500, 600. Nothing heavier. Hierarchy comes from
  size and color before weight.
- No italics, no capitals with wide tracking for labels, no tightened
  tracking on text under 19 points.
- No wide or condensed cut of the reading face, and no second sans.
- Sentences stay under about 70 characters to a line.
- On iPhone and iPad the same roles follow Dynamic Type.
- **Numbers that change** (the delay, a timer, a size in progress, a count
  going up) are tabular. Both faces already are: every digit of Host
  Grotesk and Martian Mono is 650 units wide, so no feature needs turning
  on. A system fallback takes `.monospacedDigit()` or `tnum`. What can still
  move is the *field*: 9 ms becoming 10 ms. So a changing number holds the
  width of its longest usual value (`000 ms`, `00:00:00`, `000.0 MB`),
  and its neighbors stay where they are. In a column it is right-aligned.

### On the Web

Two kinds of page are on the web. **A page that is used**, a guest's
invite, is the app in a browser: one sheet on the ground, laid out as
this section says. **The site**, the pages that present Pace Remote,
starts from this section's scale and departs from it as
[The Site](#the-site) says.

A page on the web is read in a wide window, further from the eye than an
app that is worked in, so there each style is a step larger. The faces,
weights, tracking and what each style is for stay as above. `tokens.json`
has these as `web`.

| Style | Size / line | At 1000 wide and under |
|---|---|---|
| Display | 36 / 44 | 28 / 36 |
| Title | 28 / 36 | 22 / 28 |
| Heading | 20 / 28 | 18 / 24 |
| Body | 18 / 28 | 16 / 24 |
| Label | 16 / 24 | 15 / 20 |
| Small | 15 / 22 | 14 / 20 |
| Status | 15 / 20 | 14 / 16 |
| Code | 14 / 22 | 13 / 20 |

- A page's title is Display. Hero, and a larger title for a section, are
  the site's alone.
- A page's content stops at 1280, with 40 at the sides (24 at 1000 wide
  and under, 16 on a phone). Sentences still stop at about 70 characters:
  a wide page is filled by pictures and columns, never by longer lines.
- Sections are 80 above and below a rule (56 at 1000 wide and under),
  the one gap off the list in Shape and Space. Everything else is on the
  4-point grid.
- A button is 44 tall with 20 at the sides, a small one 36. Corners,
  borders and colors are the app's.

## Shape and Space

- **Gaps are on a 4-point grid:** 4, 8, 12, 16, 20, 24, 32, 40 or 56, with
  2 allowed inside a small control (between key caps, around a lamp).
  Related things sit 8 apart, a group's parts 12 to 16, groups 24 to 32.
  A gap that is not on the grid is a mistake. Sizes of things (a lamp, an
  icon, a radius, the inset a picture keeps from its card's edge) are their
  own short lists in `tokens.json`.
- **Corners** (`radius` in the tokens):

  | Corner | Of |
  |---|---|
  | 4 | A key cap, a checkbox |
  | 10 | A control: a button, a field, a tab, a chip, a row in the sidebar |
  | 12 | A computer's row in the sidebar |
  | 14 | A panel: what floats or sits in a page and is no card (a menu, a notice, a banner, a code block, the QR panel) |
  | 16 | The page's sheet, where it meets the ground; the Session Bar |
  | 18 | A card |
  | 20 | The lead card, a dialog, a phone's sheet |
  | 22 | The dock |
  | Round | A lamp, a switch, a chip that only says something |

  Something inside something else has its parent's
  corner less the padding between them, and never under 4 (Concentric
  Corners, below). Every corner of 8 or more is continuous (Continuous
  Corners, below).
- **Edges, not shadows.** A card is a surface with a 1-point border. Only
  things that float over the page have a shadow, only in the light theme,
  and it is neutral. In the dark theme a floating thing is a surface with
  the strong border.
- **One exception to 44 under a finger: the laptop pose's keyboard
  deck.** On a phone stood up like a laptop, the deck is a whole Mac
  keyboard below the hinge, and a whole keyboard cannot fit at 44: its
  keys are about 41 by 39 on the iPhone Duo, never under 34 tall where the
  deck allows it (an Android foldable's), and its function row is two
  thirds of a key, as a MacBook's are smaller than its trackpad. A real
  keyboard's layout is the point there, so it keeps it. A key with two
  legends sets each at most a third of the cap's face, the shifted one
  centered at 30% of it and the plain one at 70%, so they never touch.
  Nothing else takes this exception.
- **A laptop's lid has a bezel.** On a phone stood up like a laptop the
  computer's picture sits 8 from the display's sides and top (the
  system's bar where that is taller) and rests on the hinge, as a
  laptop's screen does, so the display's corners never cut into it: its
  top corners are concentric with the display's, its bottom ones square
  on the crease. A screen the computer makes for the device (an added
  screen, a screen its size) is the lid's own shape there, so it fills
  the bezel one pixel to a pixel.
- **Nothing a finger aims at sits on a half-open crease.** A control
  floating over the window (the Session Bar's pill and panel, the page
  dock) moves wholly to one side of it, 8 from it, and narrows to that
  side when it is wider (`clear_of_crease`). On a phone stood up like a
  laptop a sheet that takes typing opens above the crease, with the
  keyboard below, and a dialog that only asks opens below it, under the
  fingers, as iOS lays out its own; held as a book, both open beside it
  (`dialog_room`). Scrolling content (a list, a picture) may cross it.
- **Sizes:** a control is 38 tall (44 under a finger, 46 for the lead
  card's main button, 24 for a small button inside a field or a code
  block), and never shorter than its label's line plus 4 above and below,
  so at a larger Text Size it grows instead of crowding its words; a row is
  36; an icon is 16 in a 32 button, and 18 in the sidebar, a page head, a
  computer's card and the Session Bar; the sidebar is 264 and the rail 76; the title row is 52;
  a menu is 248; a dialog is 520 (640 when it holds a code or a list); the
  content of Home and Fleet stops at 1280, any other page's at 920. A tab in
  front (a screen, a terminal, a computer's files) takes the page's whole
  place.

### Concentric Corners

A shape inside another turns about the same center, so the gap between
them stays even all the way round.

- **The rule:** `concentric(parent, inset) = max(parent - inset, 4)` —
  never reuse the same radius on both parent and child when the child
  sits inside the parent's curve. A menu (14) with 4 padding has rows of
  10. A card (18) with its picture 8 inside has a picture of 10, and so has
  the lead card (20) with 10. The Session Bar (16) with 5 around its buttons
  has buttons of 11. A track (10) with 4 padding has a chosen block of 6.
  The dock (22) with 5 padding has a chosen block of 17.
- **Where it binds:** where the child's corner lies inside the parent's
  curve, that is, where the inset (the larger one, if the two sides
  differ) is less than the parent's corner. A button 20 inside a card is
  past the curve and keeps its own 10.
- **Outward:** a focus ring is its control's corner plus its offset, so
  a control's 10 has a ring of 12.
- **A shape's own border is not a nesting.** Its inner edge is the corner
  less the border, even under 4: a key cap's face is 3.
- **Against the screen or the window:** what runs along an edge (a bar, a
  banner, the phone's pill, a screen's picture 4 from the window) takes
  `concentric(edge corner, its inset)` at the corners that reach that
  edge. Where the edge has no corner it keeps its own. A full-bleed
  picture is cut by the system's corner and rounds nothing itself.

One helper to a platform, and no corner worked out by hand beside it:

| Platform | A nested corner | The screen's or window's corner |
|---|---|---|
| Desktop app, viewer | `pace_brand::radius::concentric(parent, inset)` | `titlebar::window_corner(ctx)`: a Mac's, by system version; 0 on Linux and Windows |
| iPhone, iPad | `Kit.concentric(parent, inset)` | iOS 26 and up: `ConcentricRectangle` in a `containerShape`. iOS 17 to 25 publishes no radius (the private `_displayCornerRadius` is never read): the same math by hand from `Kit.screenCorner`, 44 on a Face ID iPhone, 18 on an iPad with round corners, 0 with a Home button |
| Android | `Kit.concentric(parent, inset)` | `Kit.screenCorner(insets)`: Android 12 and up, the display's `RoundedCorner` for that corner; before it, 0 |

### Continuous Corners

A corner of 8 or more eases into its edges instead of changing from a
straight line to a circle at one point: the difference between a machined
part and a rounded rectangle.

- **One curve,** in the box of side `e` at each corner:
  `|x/e|^n + |y/e|^n = 1`, with `e = 1.2 x radius` and `n = 2.48`. It
  crosses the diagonal where a circle of that radius would, so every
  radius here keeps its number and its visual weight. It stays within
  0.5% of the radius of Apple's continuous curve, so the platforms match.
- **Not for** a 4 corner or anything fully round (a lamp, a switch, a
  thumb): a circle is right there. A shape too short for `e` takes half
  its shorter side as `e`, and `n` falls to keep the diagonal point:
  `n = ln 2 / -ln(1 - 0.2929 x radius / e)`.
- **The cheap, correct way on each platform:**
  - **SwiftUI:** `style: .continuous` on every `RoundedRectangle` and
    `Capsule`, which is the system's own curve.
  - **Compose:** `Kit.continuous(radius)`, a `Shape` that builds this path.
    No library.
  - **egui:** `pace_brand::corner::outline`, applied in one pass over
    what a frame paints, so no call site changes and a corner costs a few
    more vertices.
  - **The viewer:** the same curve in the mask it rasterizes once per
    shape and caches.
  - **Web:** `border-radius` as the universal fallback, enhanced inside
    `@supports (corner-shape: squircle)` with `corner-shape: squircle`
    (or `superellipse(1.31)` matching `n = 2.48` where `superellipse()` is
    supported).

### Spacing

Every gap below is on the 4-point grid. A gap not listed follows the
rule at the top of this section: related 8, a group's parts 12 to 16,
groups 24 to 32.

**Screens**, in points, with the safe area added where a system has one:

| Screen | Sides | Top | Bottom | Content |
|---|---|---|---|---|
| Page, desktop | 40 | 28 | 40 | At most 920, centered; Home and Fleet at most 1280 |
| Setup, desktop | 32 | 32 | 32 | Its column, centered |
| Page, phone | 16 | 16 | 24 | The whole width; its head stands 4 further in, over the cards' pictures and not their corners |
| Page, tablet | 24 | 24 | 32 | At most 920, centered |
| Dialog | 24 | 24 | 24 | 520 or 640, at least 32 from the window |
| Sheet, phone | 16 | 16 | 16 | The whole width |
| Terminal or Files tab | 12 (a terminal on a phone: 4) | 12 (4) | 12 (4) | The whole tab; a phone's terminal keeps every column it can |
| Screen tab | 4 | 0 | 4 | The picture, centered |

**Down a page:**

| Between | Gap |
|---|---|
| A page's title and its sentence | 4 |
| The page head and what follows | 24 |
| A banner and what follows | 16 |
| One group and the next | 24 |
| A group's heading and its card or rows | 8 |
| The lead card and the cards, and cards in a grid, both ways | 16 (12 under a finger) |
| Rows in a settings card | 16 |

**Components**, inside and between their parts:

| Component | Inside | Between its parts |
|---|---|---|
| Button | 16 at the sides (8 at 24 tall) | Icon to label 8 |
| Field | 12 at the sides | Label to control 4, control to hint 4 |
| Select | 12 left, 8 right | Label to chevron 8 |
| Search field | 12 left, 4 right | Icon to text 8 |
| Card | 20 (16 touch) | Glyph to name 12, name to line 2, line to status 8 |
| Lead Card | 10 around the picture, 28 around the words | Status to name 14, name to line 2, buttons 8 apart |
| Picture Card | 8 around the picture; its words 8 further in, 12 under it | Name to status 2, icon buttons 4 apart |
| Chips | 14 at the sides | Chips 6 apart |
| Table | 6 around the rows, 14 inside a row | Picture to name 14, columns by the shares in `table.columns` |
| Settings Row | Its card's | Label to sentence 2, words to control at least 16 |
| Menu | 4 | Rows inset 8, icon to label 8, label to key caps at least 24, 4 either side of a divider |
| Tooltip | 8 by 4 | Name to key caps 8 |
| Key Cap | 4 at the sides, at least as wide as it is tall | Caps 4 apart |
| Notice | 16 by 12 (12 by 8 over a picture); the close mark's icon as far from its edge as the words are from theirs | Mark to words 12, title to line 2, action 8 under the words, words to close mark 8 (`tokens.json` "notice") |
| Banner | 16 by 12 | Lamp to words 12, title to line 2, words to button 12 |
| Dialog | 24 | Title to content 16, content's items 12, content to buttons 16, buttons 8 apart |
| Sidebar | 12 | Row inset 10, icon to label 12, rows 2 apart; a computer's row 6 around its picture, 12 to its name |
| Rail | 10 | Pictures 10 apart |
| Strip | 12 at a tab's sides | Icon to label 8, tabs 2 apart |
| Session Bar | 5 around | Lamp to Meter 8, Meter to delay 8, 12 either side of them, buttons 2 apart, a divider 5 either side |
| Dock | 5 around, 16 from the screen's sides | Icon to name 3 |
| Empty State | A card's | Heading to sentence 8, sentence to button 16 |
| Code Block | 16 | Copy at the top right, 8 from the text |

**Alignment lines.** A screen has few vertical lines, and things sit on
them:

- **One left edge to a page.** Title, sentence, headings, cards and
  banners all start on it. Nothing is indented to look nested.
- **One right edge.** A page head's buttons, a card's menu, a row's
  control and a dialog's buttons end on the same line as the content.
- **An icon column and a text column** in anything made of rows
  (Sidebar, Menu, Table, file list): a row without an icon keeps the
  column empty, so every label starts on one line.
- **Numbers** are right-aligned on their column's right edge; units sit
  in the number's own string.
- **Across a row,** text, icons and controls are centered on one line;
  a row of two lines centers its control on the row.

## Motion

Quick, clean and solid: motion says where something came from and where
it went, the way a well-made switch moves. It never decorates, and never
makes anyone wait. These are the rules of the apps and of a page that is
used; the site's pages, which are read once, move a little more
([The Site](#motion-on-the-site)).

- **One curve,** `cubic-bezier(0.2, 0.8, 0.2, 1)`: it leaves at once and
  settles. Nothing overshoots, bounces or springs.
- **Four durations:**

| Kind | ms | For |
|---|---|---|
| State | 120 | A color, a fill or a border: hover, a press let go, a lamp, a word changing in place |
| Move | 180 | Something going to a new place: a switch's thumb, the tab block, rows or tabs making room, a scroll the app makes |
| Enter | 220 | Something arriving: a menu, a dialog, a notice, a banner, a row, a tab, the first picture |
| Leave | 120 | Something floating going away by itself: a fade, nothing else |

- **Floating things arrive from their edge.** A menu, popover, tooltip,
  dialog, notice, the Session Bar or the banner over a picture fades in
  while traveling 4 points the way it opens: a menu down from its button
  (up from one below it), a notice up from the window's foot (down from
  a phone's top), the Session Bar down from the top edge, a dialog up
  into place over its backdrop, which fades with it.
- **What leaves by itself fades; what is closed is gone.** A notice whose
  time is up, a tooltip, the bar the pointer left, a panel folded away
  and a banner whose cause is gone leave with the Leave fade, in place.
  A menu or a dialog that is closed (a choice, a button, Escape, a click
  outside) is gone at once: the act is done, and what is under it is
  what matters now.
- **Things in a page make room.** A row, card, tab or banner that arrives
  fades in at its place in 220, and what was after it slides to its new
  place in 180 at the same time. One that leaves goes at once, and what
  was after it slides into its place in 180. Nothing in a page travels to
  arrive, and rows that arrive together arrive at once, never one after
  another.
- **A press is instant, its release eased.** The pressed fill shows on
  the next frame (Feedback) and eases back in 120 when let go. On a touch
  device a pressed button, icon button, key, row or card also **sinks**:
  it scales down until its longer side is 1 point in at each end (a
  44-point button to 42), at once, and comes back in 120. Under a pointer
  nothing moves: the fill step is the press. This is the kit's one scale,
  and it only goes down.
- **A word that changes in place crossfades** in 120: a status, Copy to
  Copied, a button's busy words. A lamp's color crossfades with it. A
  number that changes (a delay, a count) changes at once, so it can be
  read.
- **A change part-way starts from where it is.** Nothing jumps back to
  play again, and a reversal turns around in place.
- **Motion never holds anything back.** A button acts on release;
  something arriving takes a press from its first frame, something
  leaving takes none; a menu's choice acts as it is chosen, while the
  menu fades; the picture is drawn from its first frame.
- **Only color, opacity, position and that one scale move.** A size or a
  layout is never drawn at sizes in between, so text never reflows on
  its way.
- **Nothing loops but the spinner,** one turn a second, steady. Nothing
  pulses, bounces, grows, or follows the pointer by itself; a thing being
  dragged follows the pointer or the finger exactly, with no lag.
- **At rest nothing moves.** An animation draws frames only while it
  moves, and nothing animates to look alive.
- **With the system's Reduce Motion on,** nothing travels, slides or
  sinks: things are at their places at once, and what arrives, leaves or
  changes color fades in 100 ms. The spinner turns once in 3 seconds.
  The settings are GNOME's Animations, KDE Plasma's animation speed at
  instant, Windows' Animation Effects, a Mac's, iPhone's or iPad's Reduce
  Motion, and Android's Remove Animations (which also scales every
  duration to nothing, so there even the fades are instant).

### Moments

| Moment | How it moves |
|---|---|
| Hover | The fill or border changes in 120, in and out |
| Press | The pressed fill at once, back in 120; on touch, the sink |
| A lamp changing | Its color and its word crossfade in 120; nothing else moves |
| A computer added, removed, coming online | Its card arrives or goes as a row does; a card that changes places slides there in 180 |
| Copied | The label crossfades to the check and "Copied" in 120, and back after 2 seconds |
| Progress | A bar's fill moves to each new value in 180; at the end the bar or the spinner crossfades to the result in 120 |
| A switch | The thumb slides in 180, the track's color changes in 120 |
| Tabs, a view's | The chosen block slides to the tab picked in 180 |
| The strip | A new tab arrives as a row does, as the block slides to it; another computer's tabs are there at once; a closed tab goes at once and the tabs after it slide over; a dragged tab follows the pointer and the others slide aside in 180 |
| A last picture | A new one crossfades in the old one's place in 120. It never moves, and nothing plays |
| The sidebar folding | It and the page beside it are at their new widths at once: a layout is never drawn in between |
| Pages | A page chosen in the sidebar or the dock is there at once: it is a place, not something arriving. Going deeper and back is the system's own push and pop (Native Manners) |
| Menus and popovers | Arrive from their button in 220; gone at once when closed |
| Dialogs and sheets | A dialog rises into place over its fading backdrop in 220; gone at once when closed. A phone's sheet, menu and alert are the system's |
| Notices | The new one arrives from its edge in 220 while those already there slide aside in 180; one that leaves fades in 120 and the rest close up in 180 |
| Connecting | A card's click opens its tab (or the phone's session) at once, with Connecting on it |
| The first picture | Fades in over 220 from the picture's ground while the Connecting panel fades away in 120. Every later picture (a reconnect, another monitor) is at once |
| Full screen | The picture settles in from its ground in 220 after the switch, covering what the system shows mid-resize; the system's own window animation is left as it is. A resting pill leaves on the 120 fade and comes back as an arrival (Full Screen) |
| The Session Bar | Arrives from the top edge in 220 and leaves in 120. On a phone the panel arrives from the pill in its place (down from a pill in the top half, up from one below), and fades as it folds back |
| Drag and drop | The item follows the pointer exactly; a place that would take it lights in 120; what makes room slides in 180; a drop lands at once, and a canceled drag goes back in 180 |

One helper on each platform carries these, and no duration or curve is
written anywhere beside it. `scripts/check-docs.py` checks each against
`tokens.json`:

| Platform | The helper |
|---|---|
| Desktop app | `theme::animate` (in by its kind, out by Leave), `theme::glide` (Move), `theme::press`, `theme::changed` (a crossfade), over `pace_brand::motion` |
| Viewer | `pace_viewer::motion`: the same timings over `pace_brand::motion`, and the system's Reduce Motion for the app too |
| iPhone, iPad | `Motion` (`Theme.swift`): `animation(_:)`, `press`, `arrive(from:)`, `sink` |
| Android | `Kit.motion(kind)`, `KitPress` (the press) with `Modifier.sink(press)`, `Kit.arrive(from)` (`Theme.kt`) |

### Feedback

- **A press is answered within 100 ms.** The control shows its pressed or
  busy state on the next frame, before any network or disk answers. An
  action that has to wait for a computer shows that it started.
- **Anything over a second says what it is doing,** in words, on the
  thing that is working: "Updating…" on the button, "Listing… 4,000 so
  far" in the foot. A spinner alone is only ever in a lamp's place, beside
  its word.
- **A wait with a known end shows it** (a bar with a number). One that
  may not end has a way out (Cancel, Stop Waiting).

## Icons

- One set of outline icons on a 20-unit grid with a 1.5-unit stroke and
  round ends, in the color of the text beside them. On Apple platforms,
  SF Symbols in their outline form at the weight of the text; where SF
  Symbols has no outline form (its screens and pointer arrows are
  filled), the app draws the kit's own icon from the same points the
  desktop uses: the Computer glyph, Monitors and Statistics.
- Every icon in a row is the same size in the same box.
- No two things share a picture. Statistics is a pulse line, so it does
  not repeat the Meter's bars beside it; Download is an arrow down onto a
  line and Upload one up from it, while Update is the arrow into a tray; Monitors is two screens of different
  sizes, both wider than tall, standing on one desk line, not the
  Computer glyph's one screen.
- An icon alone is a button only with a tooltip and an accessibility
  label that name what it does.
- No icon is decoration. If removing it loses nothing, remove it.

## Components

One description for each, the same on every platform. Where a platform has
a native control that people expect (a switch on iOS, a menu on macOS), use
it, colored and sized by these rules.

### Button

- **Kinds:** Primary (accent fill), Secondary (surface, 1-point strong
  border), Quiet (no fill, text color), Danger (red fill, only as a
  confirmation's one action).
- **A destructive action before its confirmation** (End… in a list,
  Replace studio… beside Add as studio-2) is a Secondary or Quiet button
  with its label in the danger's text color, never a fill, and ends in an
  ellipsis: it steps into a confirmation that names what goes, whose one
  action is the Danger fill. A view never shows a Primary and a Danger
  fill side by side.
- 38 tall, 10 corner, Label's SemiBold, 16 padding each side; an icon, if any,
  goes before the label with an 8 gap. Touch is 44, and
  the small button inside a field or a code block is 24 with 8 padding.
- **States:** hover and press each move the fill one step (the hover
  color in the tokens, then the same step again); focus shows the ring;
  an icon button that is on (Mute, Capture Keys, Trackpad) has the
  accent-soft fill and the accent-text color; busy swaps the icon for a
  spinner, keeps the width and its full color (it is working, not
  unavailable), takes no press and says what is happening
  ("Updating…"); disabled is 45% opacity with the reason nearby.
- One Primary to a view. In a dialog the action is on the right, Cancel
  to its left, and the order never changes.
- **A Quiet button under the text it belongs to** lines its label up with
  that text: its 16 of padding reaches out into the margin, so the fill
  shows there under the pointer, and the words sit in the text's column.
  Quiet is for a bar of tools or a row's own action (Edit Name on a
  finished step's line, Change beside a heading). Standing alone in a
  flow, where bare words read as text (Stop Waiting, Use Recovery Code,
  Back), a button wears the Secondary's outline, on every platform.
- **Quiet at rest.** Under a pointer a Quiet button in a bar of tools has
  no fill until the pointer is on it. Under a finger nothing hovers, so it
  keeps the soft fill at rest (`theme.quiet`: the sunken color in the
  light theme, the row hover in the dark; `theme.quiet-press` while
  pressed), and reads as a button, not as text. A Beside action (Edit
  Name on a finished step's line, Change or Clear beside a heading) keeps
  that soft fill at rest on every platform, under a pointer too: beside
  words in the label type, bare words would read as more of them.

#### Button Groups and Choice Rows

A group of buttons shares its sizes, on every platform.

- **Choice rows.** Two or more alternatives, each with what it does (Start
  a New Fleet, Join a Fleet, Use Recovery Code, Join as a Guest; the
  network choices; Join Again and Leave the Fleet), are a vertical stack
  of full-width rows of one width, the content column's. Each row is one
  pressable surface at least **56** tall (`size.choice-row-min`, on every
  platform; it grows with its words), the control's 10 corner
  (concentric when nested): its name in Label type, Title Case, with its
  sentence-case description in Small under it, an optional leading icon,
  and a chevron (16) at the right. The one main choice has the accent fill and the on-accent words;
  the others the Secondary's surface and border; a destructive one its
  name in the danger's text color. A busy row swaps its chevron for the
  spinner and keeps its size. Never a button hugging its label with its
  description floating beside it.
- **Stacked buttons** in one group share one width: the column's on a
  flow page and on a phone, the group's widest in a desktop dialog.
- **Side-by-side buttons** (a dialog's footer, Let In and Turn Away, Cancel
  and Add) share one height. On a desktop they sit right-aligned, Cancel
  left of the action, each at least **96** wide (`size.button-min`) so a
  short label (Done, Copy) is never stubby; on a phone they share the
  row's width equally, or stack full width when their labels do not fit.
- **One height to a group:** no group mixes the button's size tiers.
- **The flow says which.** A flow's actions come as a group with its look
  (`ActionsLook` in `crates/pace-client/src/flow.rs`): Choices (choice
  rows), Stack (buttons of one width, each action's sentence under its
  button), Beside (a Quiet action at the right of the heading or the
  finished step above it) or Fix (what fixes the status line above it,
  Add to Launcher: on a desktop page side by side at the right, at the
  Settings Row's control width, the sentence under them; on a phone, a
  stack). A banner's answer and its other way (Let In,
  Turn Away) are the banner's own pair. No app decides from a button's
  role or words which of these to draw.

### Icon Button and Tooltip

- 32 square, 10 corner, a 16 icon. Hover gives it the hover surface.
- Every icon button has a **tooltip**: its name in Title Case and, when
  it has one, its shortcut as key caps. It appears after 500 ms of hover
  or at once on keyboard focus, 8 away from the control (from the bar's
  edge, for a button in a bar), on the side with room. It is the text
  color with the background color for its words (the one inverted thing
  in the app), 10 corner, 8 by 4 padding, at most 240 wide.
- A press puts the tooltip away until the pointer moves to another
  control, and no tooltip shows while a menu or panel its bar opened is
  open: they appear where the tooltip would cover them.

### Lamp and Status

- The **lamp** is an 8-point dot: signal green (live), graphite (idle),
  amber (needs attention), red (failed). It is steady. It never pulses.
- **Something working** (a computer Waking, a terminal Connecting) shows
  the spinner where its lamp goes, 12 across, in the muted color, with
  its word as usual: the kit's one moving thing marks the one thing that
  is moving.
- A **status** is a lamp and a word in Status type, in the text color,
  with nothing behind it. Ready, Open Now, Offline, Not Sharing, Update
  Available, Not Updated.
- One status to a card. More than that goes in the card's detail.
- **A lamp is for what is live or needs attention.** Something that
  passed and stays passed (a check In Place, an action Done, Up to Date)
  gets a quiet mark instead: the check icon and its word, both in the
  muted color. A list of ten passed checks is then quiet, and the one
  that is not stands out.

### Card

- Surface, 1-point border, 18 corner, 20 padding. It frames a group of
  settings rows, or one thing a page is about. A card you can open is a
  button: under the pointer its border becomes the strong border and its
  surface the hover surface; focus shows the ring.

### Last Picture

What a computer's screen last showed, wherever the computer is shown: its
card, its row in the sidebar and the Fleet table, its place in the rail.

- It is cut to its place from the bottom, never squeezed: the top of a
  screen is the part a person knows it by. It has the picture's edge.
- **Without one**, on a card, a piece of the coast the store pictures show:
  a plain sky, a sun low over the sea (the moon in the dark theme), hazy
  ridges, a headland and the near land, on some with the lighthouse. Flat
  shapes in the kit's grays (`coast` in `tokens.json`), nothing else in it.
  Each computer has its own piece, the same on every device and in both
  themes (`pace_client::coast`, from its name in the fleet). In the near
  land, at the left foot, stands the device's drawing by its kind (Device
  Glyph) in the muted color, 24 (36 on the lead card, 18 on a phone's small
  card), its lines in line with the card's words. So it is a picture and
  not a hole, and nobody takes it for the computer's screen.
- **In a small place** (the sidebar, the rail, the Fleet table) the drawing
  stands alone, muted, on the quiet fill: on the ground's quiet color in the
  sidebar and the rail. A landscape is mud at that size.
- That is how a computer looks that was never opened from here, that has no
  screen, or whose pictures are not kept. Its first picture fades in over it.
- It is a memory, not a window: it never plays, blurs or dims, and no play
  mark or "Preview" stands on it. What the computer does now is its status's
  to say.
- To a screen reader it is nothing: the card's words are the card.
- What may be kept, when and for how long is the core's
  (`pace_client::pictures`; [Last Pictures](../docs/security.md#last-pictures)),
  with the switch **Keep Last Pictures** in Settings.

### Lead Card

Home's first card: the computer used last, an open one before any other.

- 330 tall, 20 corner. At the left, 28 in: its status with the delay after
  it, its name in Lead, one line of what it is in Body, muted; at the foot
  the main button, 46 tall and the column's whole width with its arrow at
  the right end, and under it Terminal, Files and More, 38 tall, Quiet with
  the soft fill. At the right its last picture, 62% of the width, 10 inside
  the card's edge, and less where the words need the room (300, more at a
  larger Text Size).
- **In a narrow window and on a phone** the picture goes on top, 1.7 as wide
  as it is tall, and the words under it: on a phone the name (Lead's phone
  size) and the status in one column, Terminal and Files as 44 icon buttons
  at the right. The phone draws no main button: a press on the card is it.
- The main button is the core's (`ComputerCard::main`): Open Screen; Show
  Screen while it is open; Open Terminal for a computer whose press opens
  one; Wake for a sleeping one.
- With one computer the lead card is the whole page.

### Picture Card

Each other computer on Home, and all of them while one is searched for.

- 18 corner, its picture on top, 8 inside the edge, about twice as wide as
  it is tall (`card.aspect`; 1.7 on a phone). Under it the name in Heading
  and the status: the lamp, the word, and after a middle dot what the
  computer is, muted, in whole parts as far as they fit
  (`ComputerCard::line`). At the right Terminal and Files as icon buttons,
  then More. A phone's small card has the status alone and More.
- **A press anywhere on it** does the one thing the card is for
  (`ComputerCard::press`): opens the screen, shows the session that is open,
  opens a terminal where the person chose so, wakes a sleeping computer
  where one can be woken, and otherwise says why it can't. Nothing on the
  card says "Open": the pointer, the raised border and the press do.
- A sleeping computer that can be woken has Wake, a small button with its
  word, in place of the icon buttons; while it wakes, the spinner in it.
- As many columns as fit cards of 280, at most four; two on a phone, and
  one at the accessibility text sizes.
- **The order never follows a check.** Cards stand by name; only opening a
  computer moves one, to the lead.
- **Role.** A computer whose role is not Standard says so in the Fleet
  table and in its menu, not on Home, where every card is one you can open.

### Chips

- A filter's choices in one row that scrolls sideways when it is full: 34
  tall, 10 corner, 14 at the sides, 6 apart, in Label type. The chosen one
  has the accent's fill; the others the quiet fill and the muted color.
  Under a finger 36 tall in a target of 44.
- Home has one for each group, after All, and none while the fleet has no
  group. Fleet has All, Computers, Phones and Tablets and the groups, once
  there are more than six devices or a group. A group's chip has the group's
  menu (Rename, Delete) under a secondary click or a long press.
- **Open All** stands in Home's page head and opens what the chosen chip
  shows; it is there for two computers or more that can be opened.

### Dock

- A phone's three places, Home, Fleet and Settings, floating over the page:
  62 tall, 22 corner, 16 from the screen's sides, on the surface with the
  border, and the float's shadow in the light theme. Each is its icon (20)
  over its name in Dock type; the chosen one is a block of the quiet fill,
  17 corner, in the text color, the others muted.
- It holds places, never an action: Add a Device is a plus in the page
  head, and Search beside it once there are more than six computers.
- Every page behind it ends 86 above the screen's foot
  (`layout.dock-clearance`), so its last row clears it.

### Switch

- 36 by 20, fully round; off is the strong border color, on is the
  accent. The thumb is white when off and the on-accent color when on,
  and slides in 180 ms. While a change is being applied the thumb shows
  a spinner and the switch does not take another press; disabled is 45%
  opacity with the reason beside it. The label is to its left in Label
  type with one sentence under it saying what turning it on allows.

### Tabs

- Labels in a row on a sunken track, 10 corner, 4 padding, each tab as
  wide as its label plus 16 each side and never shorter than its label's
  line plus 4 above and below: at a larger Text Size the track grows. The
  selected tab is a surface-colored block that slides to the tab you
  pick, its label in the accent's text color. Arrow keys move it. Two to
  five views of one thing; more than that is a list.
- **A filter over a set that grows** (Activity's devices, one per device
  seen) is never Tabs, whatever its count: it is a Select after the word
  Show, its first choice Everyone, shown once there are two devices to
  choose between.

### Field

- Label above (Label type), control 38 tall with a 1-point strong border
  and 10 corner, hint or error below (Small). Focus shows the ring. An
  error turns the border red and says what to change.
- **What a field takes** is the flow's word (`FieldKind`), and every
  platform gives it the same keyboard and face: a **Name** in the text
  face, each word starting with a capital as it is typed; a **Code** (a
  join code, the end of a recovery code) in the code face, in capitals,
  which the flow keeps whatever was typed or pasted; an **Address** (a
  control server, a computer's address, an invite link) in the code face
  with the keyboard that has `.`, `/` and `:`, nothing changed as typed; a
  **Secret** as dots, never suggested or remembered by the keyboard, with
  Show and Hide (the eye) at its right edge on every platform; while it
  holds something, a phone or tablet keeps the screen out of screenshots
  and the app switcher, as it does a recovery code. None autocorrects. The flow also says which field the person types in now:
  it takes the keyboard as its step shows, except on a phone when the
  camera is the first way in (the field can be scanned).
- Codes and fingerprints are in Mono, grouped in fours, with a Copy
  button at the right edge of the field.
- A fingerprint (a key's) is compared, so it is shown whole, never cut
  short: its label above it, then the value in the narrow Mono cut (the
  Fingerprint style, width 75, Martian Mono Condensed on every
  platform) across the field's full width.

### Dialog and Sheet

- Centered over the backdrop, 520 wide, 20 corner, 24 padding. Content
  taller than the window scrolls between a fixed title and fixed
  buttons: the title and the buttons never scroll away (the Keyboard
  Shortcuts sheet, Quick Look). Title (Title type), one or two sentences, the content, then
  the buttons at the bottom right. Escape and Cancel close it without changing anything.
  On a phone it is a sheet from the bottom.
- **A sheet's bar** holds its title, Cancel at the left and Done at the
  right, as each system places them: the flow says which a button is
  (`ButtonRole::Close`, `ButtonRole::Done`), and Back, Escape or a tap
  outside presses the one the sheet has. A page (a flow drawn in the
  page, as Settings and the gallery are) has neither: Back steps where
  the flow says (`Screen::back`). Whether a sheet starts at half height
  is the flow's (`Screen::compact`), not the app's.
- **One header on every dialog and sheet:** the title names the act
  ("Invite a Guest", "Device Access", "Recent Activity"), and the line
  under it names whose it is ("studio", "studio · You're Here")
  (`Screen::subtitle`). On a phone both are in the sheet's bar; at the
  largest text sizes its buttons take a line of their own above them, so
  none is cut short.
- **A phone held sideways** (or the half above a laptop pose's crease)
  leaves a sheet little height, so a step whose one action is its main one
  (Join) puts it in the sheet's bar, where Done would be, and keeps the
  reason it is off in the content. A step's other buttons (Cancel while
  waiting) stay under the step, but scroll with it instead of staying
  pinned at the foot: pinned, they ride up on the keyboard and leave the
  field being typed in no room. First run's page does the same.
- A dialog someone types in (a flow's, Set Address) closes by Escape or
  Cancel alone: a click outside it never throws away what was typed.
- A dialog asks one thing.
- **No button moves or changes meaning while the dialog is open.** A
  button that cannot act yet is there from the start, disabled, with the
  reason in the dialog (Open studio, until studio answers). Cancel stays,
  disabled, while the action runs, and stays Cancel whatever was pasted
  or read: closing sends nothing anywhere, so it never becomes Refuse.
  When a dialog goes on to its next step, the button that closes it
  stays where Cancel was, and the action's place takes something
  harmless (Copy Entry). When that step's result is a code to carry (a
  recovery code), that Copy is its only Copy: the code
  block above it has none of its own.
- A dialog opens centered and is then held by its top, so content that
  grows (an error, a longer answer) extends it downward; a row whose
  answer changes keeps room for its longest answer.

### Menu

- A popover, 14 corner, 4 padding, rows 32 tall (10 corner, the row-hover
  color under the pointer) with an icon, a label and a shortcut at the
  right as key caps. Destructive rows are last,
  after a divider, in red.
- A menu that chooses one of several (the viewer's Monitors) marks the
  chosen row with the check icon in its icon place and its label in the
  accent's text color; the other rows leave the icon place empty, and a
  row may carry a value in Mono at the right instead of key caps. Rows
  that act rather than choose (Next Monitor) come after a divider.
- A row that turns one thing on and off (the viewer's Share the
  Clipboard) is **checkable**: while on it is marked as a chosen row is
  (the check in its icon place, its label in the accent's text color),
  and while off its icon place is empty; its label never changes. In a
  menu of rows that act (More), it comes last, after a divider.
- A menu whose rows are places (the viewer's Monitors) may open with a
  map of them above the rows: each a tile at its place, to scale as the
  computer's own display settings arrange them (a turned monitor tall, a
  scaled one at its logical size; `pace_client::monitors`), within
  the menu's width less 16 and at most 88 tall, centered, 8 above and
  below and a divider after. A tile is 4 corner (the key cap's), inset 1
  from its neighbors, filled with the row-hover color and bordered in the
  strong border; a chosen tile is filled with the accent's soft tint and
  bordered in the accent. A tile and its row light together: the row
  under the pointer or the keyboard's focus gets its hover fill, and the
  tile a 2 border in the accent's text color. Tiles carry no words; the
  rows name them, except a monitor's number (Small, centered, "1", "2"),
  which matches its row ("Monitor 1" where the system only gives a port
  such as DP-1; the core names it, `pace_client::monitors`). A click on a
  tile chooses it, as its row does.
  A screen Pace Remote added to the computer sits on the map at its real
  place with a **dashed** border, chosen or not, so it never reads as one
  of the computer's own monitors.
- A long menu keeps what acts now and puts the rest one row down, under
  **More** (a chevron at its right), a submenu that opens beside it as a
  system menu's does: a computer's card menu keeps Open, Second Screen,
  Terminal, Files, Recent Activity, Invite a Guest, Rename and Remove,
  and More holds its shell from elsewhere, its address, Device Access,
  its groups and what a click on its card does. A device's menu is short
  and keeps them all.
- 248 wide unless a row needs more.
- It opens 8 from what opened it, on the side with room: 8 from a
  button, or 8 from the bar's edge for a button in a bar (as a tooltip
  does), with its left edge on the button's, and moves left only as far
  as it must to stay 8 inside the window. On a phone it never covers the
  tab bar: it stays above the bar's top, and a menu taller than the room
  scrolls.
- A group of rows under a heading (the More menu's Here Now) starts its
  rows in the column the icons leave, as every other row's label does; a
  row that names a setting's value ("Picture", Balanced) shows the value
  as words in Small, never in Mono.

### Notice and Banner

- **What a session tells the person is one of three kinds**, each drawn
  one way on every platform (`pace_client::kit`):

  | Kind | What | How long | Where |
  |---|---|---|---|
  | **State** | Needs nothing and lasts as long as its cause: the picture turned down or not kept up with, guests watching, an added screen, keys captured | While it lasts | Never over the picture: a mark or chip on the Session Bar (the pill on a phone or tablet), and on a desktop a chip at the picture's top right while the bar is away. See Picture State |
  | **Confirmation** | What the person just did, or news that needs nothing: Sound muted, Showing Monitor 2, a file sent, a first-time hint | `picture_notice_ms`, from its words, or until put away | A notice over the picture, out of the way (below) |
  | **Needs you** | An answer or a fix: a guest at the door, Turn On, a picture gone or frozen | Until answered, put away or its cause is gone | A notice with its action; for a frozen picture the reconnecting banner, for none the panel |

- A **notice** says something finished: bottom right of the window on a
  desktop and of the screen on a tablet, at the top on a phone, a mark,
  one line in Label type and at most one more in Small, one optional
  action (a Secondary button under the words, in their column), and its
  **close mark** (the Close icon, "Dismiss", 24 square) at the end of its
  first line. It floats over the page and never moves it: the popover's
  fill, the float border and the popover's shadow, never a card's border.
  It is `notice.width` (400) wide where there is room, and a phone's
  width less its margins on a phone. Errors are not notices.
- **Its shape is one, on every app** (`tokens.json` "notice", placed by
  `pace_client::kit::notice_frame`, which the desktop app and the viewer
  call and the phone apps' `NoticeLayout` and `Notice` follow):
  - Each line's box is its style's line height with the glyphs in its
    middle. The kit's face centers its capitals in its em, so centering
    the line centers the capitals: that is the line's optical middle.
  - One line alone is centered in the notice: the words and the close
    mark have the same room above and below (14 over a picture, 18 on a
    page, from the capitals and from the X), and the close mark's middle
    is the line's.
  - Several lines are centered as a block, and the mark and the close
    mark sit on the first line's middle.
  - The mark's slot is the icon's width, then 12 to the words; the close
    mark's 24 box is 8 after the words, with its 16 icon as far from the
    edge as the words are from theirs.
  - An action is the kit's Secondary button at the platform's control
    height, 8 under the words in their column; the notice's padding is
    under it.
  - Over a picture it hugs its words; on a page it takes its width.
- **Over a session's picture a notice gets out of the way**
  (`pace_client::kit::picture_notice_ms`), the same on every app: it
  hugs its words in less padding (12 by 8), at most `notice.width`
  (400) wide, at the top on a phone or a tablet and at the bottom center
  of a desktop window; it stays a shorter time, one second to see it
  arrive, then three words a second, never under four seconds (a page's
  notice is never under six); a tap or a click anywhere on it but its
  action puts it away, and its close mark says so where it can be seen;
  on a touch screen a swipe of `notice.swipe` (24) toward the edge
  it came from puts it away too, the other way it gives a little and
  comes back. What lands on it is the app's: the computer never gets the
  press.
- **How long it stays** is the shared core's (`pace_client::kit`), the
  same on every platform: as long as its words take to read (two seconds
  to see it arrive, then three words a second) and never under six
  seconds. One that needs the person (a guest asking to come in) stays
  until it is answered, put away, or withdrawn once it is no longer so.
  A pointer on it, or a finger, holds it, and it has two seconds more
  once let go (`kit::notice_release_ms`). A click or a tap on it, or on
  its close mark, puts it away (a finger held past a long press only lets
  go); its action's button does its action and puts it away. It arrives from its edge and
  fades where it is as it leaves. A notice of work under way ("Waking
  studio…") carries the spinner in place of a mark, in the muted color,
  and stays until the notice with its key takes its place.
- **Several at once** stack, newest nearest the edge they float from, at
  most three: a fourth sends the oldest timed one on. Where one shows at a
  time (over a screen), a notice that waits its turn
  (`pace_client::kit::WaitingNotice`, a first-time hint) never takes the
  place of one being read. It shows once nothing else does, and again
  after one that covers it, until read through. A notice with a key
  takes the place of the one with its key ("Waking studio…", then
  "studio is awake").
- **A notice's mark is its tone**, in a slot the icon's width, so every
  notice's words start in one column. The green lamp only when something is
  live because of it (a device joined, a computer is awake, a shell keeps
  running); amber when it needs attention; otherwise the quiet check, in
  the muted color (Copied, Removed, Updated). The viewer's notices
  (Keyboard released, a monitor shown, Clipboard sharing is off) carry no
  mark: the bar's lamp already says whether the session is live.
- A **banner** stays until its cause is gone: at the top of the page it
  concerns, on the surface with the border, 14 corner, 12 padding. At its
  left its **mark**: the lamp (or the spinner while something runs) in a
  28 well, 10 corner, of its tone's soft color, the only color it carries.
  Then the title in Label type with what is wrong under it in Small,
  muted, and at the right one button that fixes it (Secondary; on a phone
  the mark, the title and Dismiss share the first line, and the words and
  the button take the banner's whole width under it), or an answer and its
  other way as a pair (Let In and Turn Away, the main one last) in a
  Button Row. One the person may put away has the close mark at its top
  right, an icon button named Dismiss. The whole banner is never tinted:
  a pink or amber block reads as an alarm and buries the words.
- A session reconnecting has a banner of its own, which also offers
  Disconnect: see Session Bar, "Reconnecting". The terminal's is under
  Terminal and File List.
- **A banner's ground is opaque.** Over a terminal, a file list or a
  picture it is the surface with the strong border and the float's
  shadow, so the text under it never shows through, in both themes. Its
  tone is the mark's: the spinner in an amber well while it reconnects
  or first connects, a red lamp when it failed, the idle lamp for a shell
  that ended as it should.

### Progress

- A **spinner** (18, 1.5-point stroke; 12 in a lamp's place) for
  something under a few seconds. One spinner, on the thing that is
  working: a busy button shows it, and nothing beside it does. A button
  that would start the same work again is disabled (Reconnect Now while
  an attempt runs) or simply asks sooner (Check Now), with no spinner of
  its own.
- A **bar** (4 tall) with a number when the amount is known.
- **Before an update**, the same rows say what it will end on each
  computer, as far as this device knows (its own session there, the kept
  shells the computer lists and what runs in them), and that a session
  another device has open ends too; the dialog asks, with Cancel and the
  update as the Danger fill. A computer already on the newest version is
  left as it is.
- A **list of rows**, each with its own status, when several machines
  are worked on at once: the name in Label type in a column of its own,
  then the status with one line of what it means under it in Small. The
  same row shows one machine's check, such as the one right after Add a
  Computer, where the dialog's title already names the machine and the
  row starts at its status.

### Empty State

- A Heading that says what will be here, one sentence, and the one
  button that puts something here, unless the page head right above
  already carries that button: then the sentence alone. No illustration.

### Code Block

- Mono on the sunken surface, 14 corner, 16 padding, with a small Copy
  button at the top right that reads "Copied" for two seconds (none in a
  dialog whose action is that Copy: see Dialog and Sheet). A command
  a person is meant to run is one line and has nothing else on it; it
  wraps beside Copy. A block of several lines (JSON, a file) is not
  wrapped, so each line keeps its indent: it has one item to a line, and
  a line still too long scrolls sideways.
- A command or a code inside a sentence is set in Mono too, a little
  smaller than the sentence ("there, `pace status --sync`"), including
  in words that came from another machine: a flag (`--second-screen`,
  whose hyphens the reading face would join into one dash), a command, a
  path or a file's name is copied as typed.

### Key Cap

- A key's name in 12-point Medium on the surface with a 1-point border
  and a 2-point bottom edge, 4 corner, 20 tall. The edge is one outline,
  thicker at the bottom, not a separate line under the cap. Under a
  finger it is a key of the phone's key row instead (On Each Platform),
  where a latched key has the accent-soft fill. Combinations are separate
  caps: Ctrl Alt Shift G. Alternatives are separate combinations with
  "or" between them in Small, muted (Ctrl PgUp or Ctrl PgDn), so two keys
  for two acts never read as one chord. Used in tooltips, menus and the
  shortcuts sheet.
- The backquote key is shown as its character, `` ` ``, on its own cap:
  Ctrl `` ` `` brings the tabs to the front, or the page back.

### Meter

- Four bars rising left to right (4, 8, 12 and 16 tall, each 2 wide, 2
  apart), for the connection's quality: four (excellent) and three
  (good) in the text color, two in amber (fair), one in red (poor);
  unlit bars are the strong border color, which stays visible on a bar's
  surface in both themes. It sits beside the lamp, so it is never green:
  one green light to a machine. The same on every platform. Always
  beside its word and the delay in milliseconds. A picture turned down
  so a decoder keeps up, or for another device's connection, never
  lowers it: it is this device's connection's grade
  (`pace_client::quality_level`).

### Picture State

- **The picture turned down, or not kept up with, is a state, not a
  notice:** it needs nothing of the person and lasts as long as its
  cause, so it never covers the picture. A card across the top of an
  iPhone's picture saying the connection was slow (beside a pill reading
  31 ms) covered the browser being typed in, and was the wrong cause.
- **The mark:** the Gauge icon (a dial's upper half on its base line,
  the needle low) in amber, 16, right after the delay in the Session
  Bar, on the folded pill too. A desktop bar keeps its place while there is
  no state: the bar is centered, and a mark that came would move every
  button under a pointer on its way to one. As the state begins, its label
  stands beside it (on a desktop in the corner's chip, never in the bar) in
  Status type for 5 seconds (`pace_client::state_cue_ms`),
  once for each computer and cause while the app runs, and a phone's
  resting pill comes back for as long; after that the mark alone, until
  the state ends and 5 seconds more, so a link that flaps does not flash
  it.
- **On a desktop,** while the bar is away, the mark stands in a chip at
  the top right of the picture's tab or window, 8 from the edges, on
  the bar's surface with the strong border, fully round, 24 tall (left of
  the Keys Captured pill when both show). In full screen it shows only with its label, for those 5 seconds, so
  nothing stays over a game.
- **Its words** show on a tap or under the pointer: the open bar of a
  phone or tablet shows them under the status row, the gauge beside the
  title in Small with the detail under it, muted; on a desktop they are
  the mark's tooltip. The core says them (`pace_client::PictureState`),
  naming the real cause:

  | Cause | Label | Title |
  |---|---|---|
  | This device's connection carries less than the picture | Lower Quality | "studio's picture is turned down to fit the connection." / "The connection carries about 9.9 Mb/s, so the picture is less sharp. It comes back as the connection carries more." |
  | Another device's connection | Lower Quality | "studio's picture is turned down to fit tablet's connection." |
  | This device's decoder | Lower Quality | "studio's picture is turned down so this iPhone keeps up." / "This iPhone couldn't show every frame, so it gets 12 fps at 75% size. More comes back once it keeps up." |
  | Another device's decoder | Lower Quality | "studio's picture is turned down so tablet keeps up." |
  | The computer's own encoder | Lower Quality | "studio's picture is turned down so studio keeps up." / "studio couldn't encode every frame in time, so it makes 34 fps. More comes back once it keeps up." |
  | Still behind, skipping ahead | Can't Keep Up | "This iPhone can't keep up with studio's picture." / "It skips ahead to stay current. Closing other apps may help." |

  A connection's limit is said as what it carries, never "slow": the
  delay beside the mark may be low.

### QR Panel

- The code is ink on a white panel in the screen shape, with a quiet
  zone of four squares, in both themes, each square a whole number of
  pixels. A 1-point border in the strong border color frames the panel,
  so it stays a panel on a white surface in the light theme.
- A code is drawn only when a camera reads it easily: at most 85 squares
  a side (QR version 17), so each square is at least three pixels at the
  panel's size (a join code's is far smaller). A longer code is text only,
  with Copy. The text is always there beside the panel, for a computer
  that has no camera.
- A code is drawn only where something can scan it. A join code is read
  by a phone adding the machine (Add, Scan the Code); on a computer it
  is typed, so the text is always beside it.

### Large Print

- A code opens in large print with a click or a tap: a join code and its
  QR code, a pairing card's QR code and code, a recovery code, an invite
  link's QR code, and the Fleet ID in Settings. A command and a
  fingerprint do not: a fingerprint is shown whole where it is compared.
- A sheet on a phone, a dialog on a desktop: the title, one sentence of
  what to do with it, then on the sunken surface (14 corner) the QR code
  where something can scan it, and the code in the Pairing Code style in
  lines of **whole groups**, at most 11 characters a line, a hyphen at the
  end of each line the code goes on from. A link, too long to read, shows
  its QR code alone. What holds for the code on the card it came from
  ("Works once, for 5 minutes from when it was made") stays under it in
  Small, muted (`LargeCode::note`). Over a dialog it shows alone: the
  page's own ground covers what is under it. Under them Copy. A recovery
  code's own screen has the system's way to keep it under the code
  (Share… on a phone, Save to Downloads on a desktop), so large print
  only shows it.
- The core sets the lines, the words and what Copy takes (`LargeCode`,
  `pace_client::kit::large_print`); no app groups a code itself.

### Invite Link

- An invite to hand over: its QR panel (a tap or a click shows it in
  large print), then Copy Link and, where the system has a share sheet,
  Share… side by side as a Button Row, both Secondary (the screen's one
  Primary is elsewhere). The link itself is never shown: it is a key to
  hand over, not words to read, and its address and expiry mean nothing
  to a person. Copy Link reads Copied for a while at the width it had.
- **The link names its computer** (`name=`, at most 40 characters,
  `docs/protocol.md`), so the guest's device can say whose it is before
  anything connects: Join as a Guest has the computer under its title
  ("Your invite to studio is filled in"), and the wait says who decides
  ("Waiting for studio's owner to let you in…").
- **Who comes in.** The invite says first what a guest gets: they watch
  and hear the computer on one device for as long as the owner lets them
  stay and may use one game controller; they can't type or click unless the owner allows it, and
  never get its clipboard, files or other computers. Someone asking to
  come in is a banner at the top of the invite with its own Let In and
  Turn Away; the dialog's footer keeps only Done. A new question, a
  request arriving at the top or Remove Guest's confirmation beside its
  guest, scrolls into view where it is, wherever the invite was. With
  the invite closed, the app keeps listening while an invite that asks
  first waits (`Flow::listens`) and says a request in a notice with Let
  In or Turn Away…, and with the app out of sight as the system's own
  notification with Let In and Turn Away (`KitNotice::answers`; Let In
  waits for the phone's unlock).
- **While a guest watches,** its owner's Session Bar says so on every
  platform: a status chip beside the computer's name, "Guest Watching" or
  "2 Guests Watching" (`pace_client::guest_chip`). On a phone, where the
  bar's first line has no room for it, it takes a line of its own under
  the name. While what the computer shows leaves a guest of one monitor
  with nothing, the chip reads "Guest Sees Nothing", and a notice says
  why once, with the one button that puts it right
  (`Session::take_guest_blank`).
- **The link is the site's page** (`https://remote.greg.tech/guest#…`):
  a guest without the app lands on words that say what it is and where to
  get it, never on a dead `paceremote:` link. Share sends a sentence
  that says where to open it, not a bare link.
- **When a visit ends** the guest's device says so ("Your Visit Ended",
  `pace_client::guest_visit_ended`), and why: a visit its owner ended (the
  guest removed, the invite ended) says so and offers no way back; one the
  computer stopped answering says what its session heard; one the guest
  left offers Join Again while the invite has time left. Set Up This
  Device is beside it; never first-run setup. A device with a fleet of its
  own goes on with its pages and says it in a notice
  (`pace_client::guest_visit_notice`): quiet when the guest left with time
  to come back, a warning when the owner ended it or it could not go on.
  A guest's session that ended closes
  onto these words at once: no Try Again on a door that is shut.
- **A guest that may only watch** has nothing to type or point with: no
  Keyboard, Trackpad, Capture Keys or Lock the Mouse until its owner gives
  it the keyboard and mouse. It is never told to change anything on the
  owner's computer ("studio isn't taking game controllers now").
- **A request** reaches its owner wherever they are, once: while the
  invite is open, its banner there is the only word of it; with the invite
  closed or the app out of sight, a notice over any page or session and
  the system's notification (closing the invite with a request still
  waiting raises it, opening the invite takes it back); on every other
  running device of the owner's at its next check of the computers
  (`Device::knocks_heard`), which then listens to that computer itself
  until the request is over; and always the computer's connected sign
  (`Flow::set_shown` tells the core which). Answered anywhere, or given
  up, it goes from every one of them at once, the system's notifications
  included. A phone says honestly how long it hears: Android while the
  invite waits, iOS for the half minute it lets an app run after it
  leaves. A phone asks the system for notifications as Make Invite Link
  is pressed with Ask Before Letting In on, where it never has, and while
  they are off the invite says so with the way to turn them on.
- **An invite whose connection drops** (a phone's app suspended, the
  network changed) keeps what it last showed under "Reconnecting to
  studio…", its buttons waiting, and opens again by itself, at once as
  it comes back in sight. Its buttons are never pressed into nothing.
  Share sends a sentence, not a bare link
  (`pace_client::invite_share_text`). Once a guest is in, the invite keeps
  Done; a new invite is behind Make Another Invite….

### Agent Mark

On a computer an AI agent is using, the computer's own screen shows it
(`crates/pace-host/src/overlay/art.rs` draws it, the same pixels on every
system the host runs on). It is the lamp again, since an agent's session
is a live one:

- **The outline:** a 2-point line of signal 400 with a 1-point signal 600
  edge outside it, so it reads on white and on black, and its light
  falling 11 points inward, fading. Square corners on a whole monitor, 8
  around a part of one.
- **The agent's pointer:** a ring of signal 400 (radius 11, 2.5 wide, a
  dark halo behind it) where the agent last pointed, with its name in a
  pill beside it (graphite 900, the strong border, Status type). A click
  sends one ring out to radius 24 and away on the kit's curve; nothing
  else moves, and nothing loops. It fades with the Leave fade four seconds
  after the agent last acted.
- **The chip:** a pill 40 tall, the dark theme's floating surface
  (graphite 900 with the strong border), on any desktop: the lamp, the
  words in Label type ("Claude Code is using this computer"), and Stop, a
  Secondary button 28 tall whose radius is the pill's less its padding.
  It sits 12 below the outline's top, centered, and makes way to its foot
  while the agent points there.

### Role Badge

What a device may do in the fleet, in a phone's Fleet rows, for the roles
that differ from most: Admin (the key) and Host Only (an arrow going in and none coming
out). Standard has none, so the others stand out.

- It leads the line under the name (the Fleet table has a column for it): the role's icon at 12 and its name in
  Small, both in the text color, on the sunken surface with the border at
  the key radius. What the device is follows it, muted, and gives way
  whole on a card too narrow for both: never a word cut short.
- It is no lamp and takes no color: a role is not a state.
- A screen reader hears it with the card's name and status.
- The names and what each means are `pace_client::role_words`, the same in
  Add a Device, Device Access and `pace role`.

### Lock Chip

- At the Fleet page's head on an admin device whose Admin Unlock keeps
  fleet changes unlocked for a while: a pill (fully round, the surface
  with the border, 36 tall under a finger; on a desktop a Secondary
  button's shape, as the button beside it) holding the padlock (16, muted; open while unlocked) and its
  words in Status type: "Unlocked · 14 min Left", "Locked". A press never
  acts at once: it opens what the chip means, as a Popover beside it (a
  Label title, "Fleet Changes Locked" or "Fleet Changes Unlocked", and a
  Small sentence in plain words: adding or renaming a device asks for you
  first, removing one always does), with its one Secondary button there:
  Lock Now, or Unlock where the device can ask for the person at once
  (Face ID, a fingerprint). A desktop asks at the next change instead, so
  its Locked chip's popover only explains. Settings' Security rows use the
  same words on every platform ("Stay Unlocked For", "Unlocked Now", "Locks
  in 12 min, or when you leave the app.", Lock Now). The core words both
  (`pace_client::kit::admin_lock_chip`, `admin_unlock_words`). It carries
  no lamp: nothing is wrong either way.

### Segmented

- A choice of a few (1 Hour, 4 Hours, 12 Hours; Enter Join Code, Show
  Join Code): one row on the sunken track with the border, 4 padding,
  each segment of one width in Label type. The chosen one takes the
  accent's fill with its words in the on-accent color, as a switch that
  is on does, so it is never mistaken for the one the keyboard is on: the
  focus ring is its own outline around that segment. The others are
  clear, their words muted (the text color on the desktop).

### Strip

What is open on the computer in front, in the title row beside the sidebar.

- **One computer at a time.** The computer's name (Heading's weight, Body's
  size), then a tab for each thing open on it: its Screen, its terminals,
  its Files; then a plus, which opens another there. The tabs say what they
  are, not whose: the name before them does. A terminal a person named has
  its name.
- Going to another computer (its row in the sidebar, the palette) brings
  back the tab last in front there. Next and previous tab go through
  everything that is open, one computer's tabs after another's.
- A tab is 34 tall, 10 corner, 12 at its sides: the kind's icon (16) and
  its label in Label type, with the lamp where there is something to say
  (not while it is simply live: the sidebar's row has that lamp). The chosen
  one is a block that slides to the tab picked: of the page's color in the
  light theme, and of the quiet ground in the dark, where the page is hardly
  told from the ground. The others are the label alone, muted.
- When there are more than fit, the row scrolls sideways (the wheel on a
  desktop, a drag under a finger); the edge that cuts a tab fades into the
  row (24); the plus stays right after the last tab in sight, never scrolled
  away; and All Tabs (a chevron icon button) comes beside it, listing every
  open tab of every computer. A tab newly put in front scrolls into sight.
- **On a phone** there is no All Tabs: the name opens every open tab. When
  the tabs do not all fit in words, all but the chosen one fold to their
  icons, 40 wide, with the lamp at the icon's corner. The row ends between
  two tabs and comes to rest on a whole one, so it never cuts an icon.
- On a page no computer is in front, and the row is empty but for the
  window's buttons.

### Device Glyph

- Each machine is drawn by kind (desktop, laptop, server, phone, tablet)
  as an outline in a 40 sunken square with a 10 corner, and on a computer's
  card, where it has no last picture, set in its coast (Last Picture). The device you
  are on says so in its status ("You're Here"), not by color.

### Terminal and File List

- **The tab in front** takes the page's place under the title row, out to
  the window's edges, with the page's 16 corner where it meets the sidebar:
  a terminal in Mono in the Terminal style, 12 padding, on its own ground:
  dark in the dark theme, and the page's color in the light one, a sheet as
  every page is there. The sidebar's places bring the pages back; the
  tabs stay. The plus in the strip opens a Menu for its computer: its Screen
  while none is open, a terminal (SSH off: disabled, saying so) and its
  Files, then Running Terminals….
- **At the title row's right**, before the window's buttons: Transfers, once
  anything was sent.
- **A screen** is a computer's picture on the terminal's dark ground in
  both themes (as the viewer's window is always dark), right under the
  row and out to the window's edges, with nothing between: the tab already
  says its name and state. The picture is centered, at one stream pixel
  per screen pixel when it fits and smaller when it does not, never
  larger. What the link has to say sits over the picture, which dims: a
  Banner at its top while it reconnects or waits (with Reconnect Now), a
  panel at its center once it ended (its title, one sentence, and Open
  Again or Disconnect Others, then Close), a Notice at its foot.
- **The screen's bar** is the Session Bar (below) over the picture, top
  center, 8 from its edge. It holds the lamp, the Meter and the delay in Mono (the
  state's word while there is no delay to show), then Full Screen, Pop Out, Capture Keys (on while it is), Mute,
  Monitors (when there is a choice) and More, each an icon button with
  its tooltip and key caps; then after a divider Reconnect (once the
  link dropped) and Disconnect. It shows for 3 seconds after the first
  picture, so it is seen once, then when the pointer rests 120 ms at
  the picture's top or is on it, and while a menu of its is open. It
  arrives from the top edge and leaves as the Session Bar does
  (Motion); a Banner moves below it while it shows.
- **Side by side** is an entry of its own at the top of the sidebar's
  Computers, there while two screens or more are open, chosen while they
  show. Every screen is a tile, as near a square of them as
  the count allows, 8 between them. The pictures of one row share a top,
  so their labels stand on one line. A tile's label sits right above its
  picture: the lamp and the name in Status type, and the state's word
  in Small, muted, while it is anything but live. Under the pointer the
  label's right end shows Show Alone, Reconnect (once the link dropped)
  and Disconnect, 24 square. The tile that has the keyboard wears a
  2-point accent outline around its picture, and the strip is its
  computer's.
- **A tab's lamp** says what is wrong or under way: the spinner while it
  connects or reconnects, amber while the computer is quiet or sends no
  picture, red when it ended by a failure, graphite when its shell
  exited or another device took it. Under the pointer the close button takes
  the lamp's place, and the tab's tooltip says the state in words. Closing a tab (its button, a middle click)
  leaves its shell running on the computer, a kept shell. The tab's
  context menu holds what the screen's bar does that a person reaches
  for by name: Pop Out, Full Screen, Show All Side by Side or One at a
  Time, Capture Keys (checkable), Reconnect (once the link dropped) and
  Disconnect; for a terminal, Files Here, Close and, after a divider,
  Close and End Terminal in red.
- **Running Terminals** (the kept shells of `pace-ssh`, named for a
  person) is a Dialog at the wide width: per computer a Heading,
  then a row per kept shell: a lamp (live while a device is attached,
  graphite when none is), its name in Label type (`evening-build`: what
  it was opened as, and what every device knows it by), then in Small
  what it runs, the line its owner entered set as code ("Running `make
  -j8 test`", or "At its prompt"), then muted which device opened it and
  when and whether it is attached or when it ends, then Open (Show
  for one open in a tab here) and End…, its words in red on a Secondary
  (Button). End asks first: the dialog's next step is titled with the
  shell's name ("End the Terminal evening-build on studio?"), says what it
  runs and that it stops, and has Cancel (back to the list) and End
  Shell, the Danger fill. Wherever else kept shells are listed for a
  decision (Update and Update All), each is the same three things in
  one line: its name, the device that opened it, what it runs.
- **The grid** is drawn by the app: each cell one advance of the Mono
  wide and one Terminal line tall. Bold is Medium (no heavier weight);
  italic is drawn upright (the kit has no italics); underline and
  strike are 1-point lines. Box drawing (light, heavy, double, dashed,
  rounded, diagonal), block and quadrant characters, Braille and
  Powerline's separators are drawn as shapes on whole pixels, so lines
  meet across cells and a prompt's segments join; they keep the color the
  program gave them. The cursor is a steady block (the program may ask
  for a bar or an underline), never blinking, hollow while the terminal
  does not hold the keyboard, and not drawn at all while the session is
  not live: nothing there would take a key. The selection is the terminal's
  selection color behind the text.
- **Find** floats at the terminal's top right, 8 from its edges: a
  search field, the count in Small ("2 of 6", "No results"), then
  Previous and Next (chevrons) and Close as icon buttons, on the surface
  with the strong border, 14 corner, 4 padding. Every match takes the
  terminal's find color behind it, the one shown its find-current color.
- **When a session is not live**, a banner floats over what the screen
  showed (which stays), across it, 8 from the terminal's edges, at its top, or at
  its bottom while the cursor is in the upper half, so it never covers
  the line being typed: the spinner and "Connecting to studio…" while it
  connects; the spinner, "Reconnecting to studio…", "Since 14:02:31." and
  the reason, and Reconnect Now while a kept shell's tab gets its
  connection back by itself; after, the lamp, a title that says what
  happened in sentence case ("SSH is off on studio", "studio doesn't
  admit this device", "The shell on studio is gone", "The shell ended"),
  then "Since 14:02:31." and what to do in Small, and Reconnect (Enter),
  or Start a New Shell when the shell is gone, or Close when nothing here
  can reach the computer (it was removed from the fleet, or the tab came
  from another fleet: "Can't open studio"). The lamp, the title with its
  sentence under it, and the button stand in one row on every device, so
  the sentence never runs under the button. Reconnecting attaches to
  the kept shell and draws its screen as the computer kept it.
- **Keys.** While the terminal holds the keyboard every key goes to the
  program (Ctrl+C, Ctrl+D, Esc, Tab, the function keys, Alt as Meta, and
  on a Mac Option as Meta when its setting is on) except the app's few,
  which take Shift: Ctrl+Shift+C and V
  (copy and paste), Ctrl+Shift+T (a new terminal here), Ctrl+Shift+W
  (close the tab), Ctrl+Shift+F (Find), Ctrl+Shift+1 to 9 (a tab),
  Ctrl+Page Up and Page Down (the tabs), Shift+Page Up and Page Down
  (the scrollback), and Ctrl+`` ` `` (the page back, which gives the
  keyboard back to the app). A screen keeps every key but the viewer's
  own chords (Ctrl+Alt+Shift with a letter, and Ctrl+Alt+End). Ctrl+C copies when text is selected and is
  the interrupt otherwise; Ctrl+V pastes. On a Mac the app's keys are
  Cmd's, which a terminal never uses. The Keyboard Shortcuts sheet lists
  them under In the Terminal. `?` and F1, which open that sheet
  from a page, go to the program here: the sheet is also on the New menu.
- **Keys in a Files tab.** The list holds the keyboard as one control:
  the arrows, Home, End, Page Up and Down (Shift extends the choice),
  Enter (a folder opens, a file gets Quick Look), Space (Quick Look),
  Backspace (up a folder), Alt+Left and Right (Back, Forward), F2
  (Rename), Delete, F5 (Refresh), F1 (the Keyboard Shortcuts sheet), and
  typing a name's first letters goes to it, `?` included. Its actions take the terminal's modifier, so muscle memory
  carries and no shell key is taken: Ctrl+Shift+D (Download), U (Upload),
  N (New Folder), F (Filter), L (Type a Path), H (Show Hidden Files), C
  (Copy Path) and T (Open in Terminal); K, W, 1 to 9 and Ctrl+Page Up and
  Down work as in a terminal tab. The Keyboard Shortcuts sheet lists them
  under In Files.
- **A Files tab** is one computer's files, in the strip beside its
  terminals and screens: a tab like a terminal's, the Folder icon its
  glyph. Its body is on the page, 12 padding, as the terminal's is: the bar, the column heads,
  the list, and a foot. A terminal tab's menu has Files Here (where its
  shell is, when the computer says), and a computer's card menu Browse
  Files.
- **The bar** is a control's height: Back, Forward and Up a Folder as
  icon buttons, 4 apart; then the path, its folders as quiet buttons 24
  tall with a chevron (12, faint) between each, the last in the text
  color and the rest muted, the home folder named Home; when the bar is
  narrow the first folders give way to "…". A click on the path's empty
  end or "…" makes it a Mono field to type a path in, Tab completing a
  folder's name, the folders that match listed under it in a popover. At
  the right, right to left: Upload… and Download, Secondary with their
  icons (Download disabled until something is chosen), then New Folder,
  Refresh, Show Hidden Files (on with the accent-soft fill), and Filter,
  which opens a search field 200 wide in its place.
- **The column heads** are Name, Size, Modified and Kind in Small,
  muted; the one sorted by is in the text color with a chevron (12)
  after it. A click sorts by it, a second reverses. Folders always come
  first, and names sort as they read (file2 before file10). Kind goes
  under 640 wide, Modified under 440. A divider under them.
- **Rows** are 32 tall (never shorter than the label's line and 4 above
  and below): the kind icon (Folder in the text
  color, File and Link muted), the name in Label type, the size
  right-aligned and the date ("2026-11-19 14:02") in Code, muted, then
  the kind in Small, muted ("Folder", "Text", "Link to Folder"). The row
  under the pointer has the row-hover fill; a chosen row has the accent's
  soft fill with its name in the accent's text color; the keyboard's row has
  the focus ring inside its edge. A name holding a control or
  bidirectional character shows each as an escape (`\n`, `\u{202E}`),
  so it can neither move the text nor reverse it; a byte of a name that
  is not UTF-8 is an escape too (`\xFF`). A file on its way shows
  a 4-point bar under its row, from the name to the right edge.
- **The foot** is one line in Small, muted: "1,204 items · 3 hidden · 2
  chosen, 18.2 MB", or the 12 spinner and "Listing… 4,000 so far" while a
  folder arrives, or "Deleting… 120 of 1,204".
- An empty folder, one that could not be read, or a filter that matches
  nothing says so in the list: a Heading and one sentence.
- Rename and New Folder type the name in place, in a field in the row (4
  corner, the strong border), the name chosen less its ending.
- **When a Files tab is not live** the terminal's banner floats over the
  list, which stays readable under it: Connecting, Reconnecting with
  Reconnect Now, or what happened with Reconnect (Close when nothing here
  can reach the computer, as a terminal's).
- **Files dragged over the window** while a Files tab shows: the list
  takes the accent-soft fill and a 2-point accent border inside its
  edge, and at its center "Drop to upload to /home/you/site" in Label
  type in the accent's text color.
- **Transfers** is an icon button at the title row's right (the
  Download icon), on while its strip shows. The strip docks at the
  bottom of the window, 8 under the tab, across its width: the terminal or the
  file list above it reflows to the room left, so the strip never covers
  a column, the drop target or a banner. It stays while tabs change. It
  is the surface with the border, 14 corner, 12 by 8 padding. Its head is
  one line, a control's height: Fold or Unfold (a chevron icon button),
  Transfers in Label type, then how things stand in Small ("2 under way ·
  1 failed · 3 done", in the danger's text color while any failed), and
  at the right Clear Finished (Quiet, 24) and Close. Folded, that line is
  the strip. Unfolded (by itself while anything moves or failed, and as
  the person leaves it), "Downloads go to ~/Downloads." with Change…
  (Quiet, 24), then a row for each transfer, the newest first, scrolling
  within at most about half the drawer: an icon (Download or Upload while
  it moves; the 12 spinner while it prepares, waits or reconnects; the
  check, muted, when done; a red lamp when it failed; an idle lamp when
  canceled), the name and where it goes in Label type, one line in
  Small ("1.2 GB of 2.1 GB · 3 of 120 files · 48 MB/s · 41 s left", in
  the danger's text color when it failed), the 4-point bar while it
  moves, any notes in Small, and at the right Cancel (an icon button),
  Try Again (Secondary, 24) or Show in Folder (Quiet, 24). When everything
  is done it folds to its one line.
- **A name that is already there** is a Dialog that says so in its
  title ("report.pdf is already in Downloads"), one sentence, a checkbox
  "Do the same for all 4 names that are already there" when more are,
  then Cancel (Quiet), Skip, Keep Both and Replace (Primary); Replace is
  disabled, saying why, where a folder meets a file.
- **Quick Look** is a Dialog at the wide width titled with the file's
  name: the start of a text file (64 KB) in Code on the sunken surface,
  14 corner, 16 padding, unwrapped, scrolling both ways; or an image
  fitted to the dialog with its size under it in Small; then the
  buttons, Close and, at the right, Download, the Primary.
- **On a phone** a tap on a file looks at it (Quick Look on iOS, the
  file opened on Android), and each file's row has a Download icon button
  in sight at its right, so nothing needs a long press. Where a folder is
  says it as a person does, in Small under the title: "Home › Documents ›
  Taxes" (`pace_client::shown_folder`, as the desktop's path bar names
  Home), never `~`. A saved download says it is on this device and where
  ("Invoice.pdf is saved on this phone", `saved_here_words`), never "in
  Downloads", which reads as the computer's own folder.
- **Delete** asks in a Dialog titled with what goes ("Delete notes.txt",
  "Delete 3 Items"): the names, that a folder goes with everything it
  holds and how much that is (counted first: Delete waits for the
  count), that a link goes as a link, and that it can't be undone; then
  Cancel and Delete (Danger).

### Sidebar

On a desktop, and on a tablet at a regular width.

- 264 wide on the window's ground, 12 padding, the window's full height;
  the title row and the page are beside it, never over it. No line parts
  them: the ground's color does.
- **From the top:** the wordmark in the title row, its letters 11 tall (9.5
  after a Mac's traffic lights; its p is the mark; the name is never typed
  beside a mark), with the button that folds the sidebar at the row's end.
  The **search field**, 36 tall in the ground's quiet color, "Find or Do
  Anything" with its keys in Mono, which opens the palette. Then the **places**,
  Home and Fleet, rows 36 tall with an 18 icon and a label in Label type.
- **Computers**, under its heading (Caption, faint) with a plus that adds a
  device: each a row 52 tall, 12 corner, with its last picture (58 by 38),
  its name in Label's SemiBold and its status in Caption. A press opens the
  computer, or shows what is open on it; its menu is under a secondary click
  or a long press. The one in front has the surface.
- **Their order is fixed**, by name, in the fleet's groups where it has some
  (each under its name; the rest under Other Computers), so none moves under
  the pointer. When there are more than fit, this list alone scrolls,
  between the places and the foot.
- **At the foot,** apart from what scrolls: Tailscale, only while it needs
  the person (Tailscale Off, a key expiring); This Computer, on a desktop,
  with Sharing or Not Sharing under its name; Settings.
- **A row** on the ground has no fill of its own; under the pointer it
  lightens toward the page (ground hover); the chosen one has the surface
  with the 1-point border, its icon and label in the accent's text color.
  The others are muted.

### Rail

The sidebar folded, by its button or because the window is narrow: 76 wide.

- The mark at its top, which turns into the unfolding button under the
  pointer (a Mac's traffic lights have its place, and the button is under
  them), Search, Home and Fleet as icons (20), then the computers' pictures
  alone, 54 by 38, 10 apart, with the plus after them, and the foot's icons.
  A short line stands between two groups.
- **Lamps for what is open.** A computer with something open here has its
  lamp at its picture's bottom right, 11 in a ring of the ground's color.
  The one in front wears a 2-point ring in the text color, 2 away.
- Every one has its tooltip at its right: the name and the status. Under a
  finger a long press on an icon shows it for a moment, and a computer's
  opens its menu, which its name heads.
- A person who folds it finds it folded next time. In Full Screen neither
  shows.

### Title Bar

- The app draws its window's top row itself, on every desktop: one row,
  52 tall, on the window's ground, that holds the strip, so nothing stands
  above the tabs. The row's empty parts and the
  sidebar's first row move the window; a double click maximizes it, and
  a secondary click opens the system's window menu where it has one.
- **Windows and Linux** have three buttons at the row's right, flush
  with the window's corner, each 40 wide and the row's height: Minimize,
  Maximize (Restore while maximized) and Close. Their icons are thin
  line drawings, 10 across, one screen pixel thick on whole pixels, in
  the muted color. Under the pointer the first two take the row-hover
  fill and the text color, and Close the danger's fill and the on-danger
  color. The window resizes from 4 along its edges and 12 around its
  corners; on Linux a 1-point line in the strong border marks where it
  ends, which nothing else draws there.
- **A Mac** keeps the system's traffic lights, inset 12 at the row's
  left and centered on it, over a full-size content view; the wordmark
  follows them.
- **A desktop that insists on its own frame** (a Wayland compositor
  that answers with server-side decorations, an X11 window manager that
  ignores the request) keeps it: the row then draws no buttons and no
  edges, so a window never has two sets.
- The viewer's window, a screen in a window of its own, keeps the
  system's frame.

### Select, Checkbox and Search

- A **select** is a Secondary button with a chevron at its right that
  opens a Menu with a check beside the chosen row. Its menu is the
  select's own width (wider only when a row needs it), not the Menu's
  248, with its left edge on the select's. The selects of one
  group share one width, the longest choice among them, so they line up.
- A **checkbox** is 16 square with a 4 corner: the strong border when
  off, the accent with a check in the on-accent color when on. A set of
  choices is checkboxes in rows, never chips. A sentence about it sits
  under its label, in the label's column, 2 away.
- A **search field** is a Field with a 16 search icon at its left and,
  once there is text, a clear button at its right.

### Settings Row

- Label (Label type) with one sentence under it (Small, muted) at the
  left, one control at the right, 16 between rows, a 1-point border
  between groups. A value that is only shown is Mono with a small Copy
  button; a fingerprint is a row of its own, shown whole (Field).
- **A group's heading** (Heading type) sits above its card, 4 over it,
  never inside the card, on every platform; the group's rows are the
  card's. Related single rows share one group rather than a card each.
- **The buttons of Settings' control column share one width** on a
  desktop: the widest of their labels, at least `size.button-min`, so
  Manage, Check Now, View and Quit line up.
- **Copy inside a field** or beside a shown value is the Quiet small
  button: the Copy icon and the word Copy, with no border or fill of its
  own until the pointer is on it, on every platform.

### Session Bar

- The viewer's bar, the one over a screen in the app, and the phone's: one
  row on the surface (opaque, as every bar is) with the strong border, 16
  corner, 5 around its buttons, 8 from the screen's edge. It holds, in this
  order: the lamp, the Meter and the delay (with the machine's name before
  them only in a window of its own and on a phone, where nothing else says
  it); then after a divider the
  icon buttons, each 38 square (44 under a finger), 11 corner, an 18 icon,
  with a tooltip and its key caps, and the accent-soft fill while on: Full Screen (desktop, and a tablet's window with room
  for tabs), Keyboard, Trackpad (phone),
  Send (phone), Sound, Monitors (only when the computer has more than
  one), Controllers (only while one is connected, with its count),
  Picture, Statistics, More (desktop); and Disconnect
  last, set apart by a divider.
  Over a screen it is dark in both themes on every platform, with its pill,
  its panel, its menus and all else said over the picture, as the picture's
  room is. A keyboard under the picture (the system's with our row of keys,
  a laptop pose's deck) is no part of it and has the app's theme.
  A phone's and a tablet's buttons, and their order, are the core's for
  how the device is held (`pace_client::session_bar`): in the hand, Keyboard and Trackpad
  lead, then Picture and Monitors, since a phone held upright shows four
  before the row scrolls; stood up like a laptop the deck is both, so
  neither is offered, and Monitors, Mute, Picture, Guests and Statistics
  lead, the first few being all that fit at the largest text sizes.
- **More buttons than fit** (a phone's or an iPad's open bar, the largest
  text sizes): the row of buttons scrolls sideways, Disconnect staying
  in view at its end, and it only ever shows whole buttons
  (`pace_client::bar_row`): as many as fit whole fill the room between
  two lanes of 24, spaced evenly, and the row comes to rest on a whole
  button, after a flick as after a chevron. A lane carries a chevron
  (12, muted) where the row goes on that way, which moves it a window's
  worth less one button, so the one at the edge stays in view. A button
  cut in half beside a chevron read as a broken bar, not as more to
  come. The chevrons are for the eye and the finger; a screen reader
  reaches every button in order. A desktop's window is never narrower
  than its bar (480 by 270 at the least), so there the row never
  scrolls. On every platform.
- **Beside the name** go its status chips: "Added Screen" (in its tab
  too), and for the
  computer's owner while guests watch, "Guest Watching" (Guests).
- **The delay** beside the Meter is the core's one number for every bar
  (`SessionStats::delay_ms`): the middle of the last three seconds'
  frames, leaving out a still screen's frame that a decoder held until the
  next one came; while nothing moves, what it was when the picture last
  did. The Meter's word, the delay and the round trip are its tooltip.
  The word is the core's (`pace_client::quality_level`), the same in every
  app: the path first, then the delay beside it caps it, so a picture
  150 ms behind is at best Fair and 400 ms behind Poor.
  Until the session's first second of numbers arrives, the slot reads
  "– ms": never a word or a button in its place.
- **Typing** on a phone's open bar is one row, "Typing" with how it types
  now, that opens Terminal Keyboard and Paste Presses under it; Share the
  Clipboard and Use My Microphone stay in view. At the largest text sizes
  the open bar scrolls inside the screen, the computer's name has its
  line to itself with the Meter and delay under it (the word left to the
  bars), and its button names widen with the text (up to half again)
  before they shrink; past the largest standard size they stop growing,
  as the Lock Chip does, so each reads whole.
- On the desktop it hides when the pointer leaves it and comes back at
  the top edge, or where it stood once the pointer rests there a moment.
  Disconnect leaves a notice, "Disconnected from studio", with Open Again.
  On a phone it folds to a pill (On Each Platform).
- **More** opens a Menu under it: Send Ctrl+Alt+Del with its key caps;
  Move Window to Next Monitor, only while this device has more than one;
  then a divider and Lock the Mouse (with its key caps) and Share the
  Clipboard, each checkable (Menu): a check while on, and a label that
  never changes. Share the Clipboard changes it for this session only and
  says so in a Notice.
- One thing opens under the bar at a time: More, Monitors, Picture or
  Statistics. After a press on the bar, or once what it opened closes, the
  keyboard is the computer's again; a bar opened from the keyboard keeps it.
  Each keeps 8 inside the window's edge, moving left when its button is
  near the right edge.
- **Monitors** opens a Menu under it, a choice of one (Menu): the map
  of the monitors at their places (the Menu's map; every tile chosen
  while All Monitors is shown), then a row for each monitor with the
  name the Menu gives it in Label type and its size in Mono at the right,
  muted ("1920 × 1080"); All Monitors where the computer can show
  every monitor as one picture, its size with the share it is sent at
  when smaller ("4800 × 1224 at 53%"); then a divider and Next Monitor
  with its key caps, Ctrl Alt Shift N (a keyboard's shortcut, so touch
  menus leave it out). Then the switches, each checkable with its hint
  under it (Menu), after a divider: the privacy screen ("Blank studio's
  Monitors"), then One Screen While Connected and, under it, Sized to This
  Device, which is muted until One Screen is on. A switch the computer
  cannot do is muted with the computer's reason as its hint; Sized to This
  Device's hint says what came of it ("Sized to 2560 × 1600.") once it is
  on. The words are the core's (`pace_client::monitors::ScreenMenu`).
  Keyboard focus starts on the row shown. While the picture is an added
  screen the button stays on.
- **Picture** opens a Menu under it: the presets, each checkable with what
  it is for and what it asks as its hint, pressed anywhere on either; then,
  after a divider, Fit to Window and Actual Size, only while the picture is
  smaller than the space.
- **Statistics** opens a small surface under its button, 8 from the
  bar, one fact to a line: the fact's name in Small, muted, at the left
  and its value at the right, numbers in Mono. The facts, their order and
  words are the core's (`Session::statistics`), what the person gets first
  (Preset, Size, Frame Rate, Bitrate), then how late it is, then how it is
  made. A value held under what it could be reads "42 of 60 fps". While the
  picture has a state, its title and detail stand under the facts. At the
  foot, **Keep in View**, checkable, then Copy for AI. On a phone or tablet
  it opens in the panel, under the row, as Picture does.
- **Keep in View** leaves one line of them over the picture at its top left,
  8 from the edges, in Code on the bar's surface at 85%, 6 corner: "58 fps ·
  14 ms · 12.4 Mb/s · 1920 × 1080", or "Idle" and the size while nothing
  moves. It takes no pointer, is remembered for the computer, and shows in
  full screen too: it is there because the person asked for it.
- **Keyboard Grabbed**: while the keyboard is grabbed and the bar is
  away, a small pill at the top right, 8 from the edges: the Keyboard
  icon and the words in Status type, on the bar's surface. Not in full
  screen, where every key going to the computer is what full screen is.
- A Notice in the viewer sits at the bottom center, away from the bar
  and what opens under it.
- **Not live.** While the session first connects, and when it has ended
  or cannot come back, a centered panel over the dimmed picture says
  what happened in Heading type, one sentence, and its buttons. An ended
  session's heading, words and buttons are the core's
  (`pace_client::ended`): Close first, then the one step that can help as
  the main one (Try Again, Open Again, Disconnect Others, Wake), or Close
  alone as the main one when nothing on the panel helps; after someone at
  the computer disconnected it, Open Again sits beside Close with neither
  filled. Where the computer answered and said why, a phone offers Open
  Terminal first (`EndedPanel::terminal`). While it connects, the heading
  and its line are the core's too ("Connecting to studio…", "Waking
  studio…").
- **Reconnecting.** A session that dropped keeps its picture: what was
  on the screen (a log being read) stays readable, undimmed, under a
  banner at the top, 8 from the edges, as slim as it can be: a spinner
  in the mark's amber well, "Reconnecting to studio…" in Label type (the
  bar's own size), then "Since 14:02:31." (when nothing last arrived) and
  the reason in Small; at the right, the core's buttons in its order
  (`SessionState::Reconnecting`'s banner): Disconnect (Quiet), Wake, once
  nothing answers and the fleet can wake the computer, then Reconnect Now.
  Every app draws Disconnect on the banner, so leaving is beside the words
  however little room the Session Bar has. While it wakes the
  computer, the banner says "Waking studio…" and who was asked. It floats
  over the picture, so it takes the strong border (and the light theme's
  shadow), on the surface. The Session Bar stays, its lamp
  amber; on the desktop the banner sits under the bar while the bar is
  open. One spinner: while an attempt runs it moves to Reconnect Now,
  which says "Connecting…" and takes no press, and the banner shows its
  amber lamp. A host gone quiet before the link is called lost (nothing
  heard for two seconds, `pace_client::quiet_banner`) gets the same
  banner, "Waiting for studio…" and how long, with Disconnect alone, on
  every app; the Session Bar's and a tab's lamp turn amber, with "No
  Answer" where the Meter and delay were.
  On a phone the reason is never cut off: it runs under the title row
  (spinner, title, then the buttons while they fit, else on a row of
  their own under the title, else one under another) across the banner's
  width, up to three lines; the Session Bar keeps clear of the banner.

### Full Screen

The computer's screen alone on the whole display, as if one sat at it.

- **The picture's ground.** Where the picture's shape is not the window's
  or the display's, the bars around it are graphite 950 in either theme
  (`picture.ground` in the tokens), like a monitor's bezel, so the picture
  is the only thing lit. The same ground is behind a picture in a tab, a
  tile and a phone's session.
- **An added screen fills the glass.** A picture with the display's own
  shape (an added screen, made for the device) is drawn over the whole
  display in full screen, under the system's bars and cut by its corners,
  as a monitor's picture fills its glass. Any other picture keeps the safe
  area.
- **The switch.** The system's own transition moves the window (a Mac's
  Space slides, a desktop resizes); the picture then settles in from the
  ground over the kit's arriving time, 220 on the curve, or the 100 fade
  with Reduce Motion, and covers whatever the system showed mid-resize.
  Nothing waits for it: input goes through at once.
- **Nothing but the picture.** The bar that held the button closes. The
  pointer hides when it has rested 2 seconds over the picture, and comes
  back with any movement; it stays while the bar, a menu or a question is
  up. On a phone or tablet the pill rests out of sight 4 seconds after the
  last touch (leaving on the 120 fade, coming back on the 220), and a touch
  brings it back; a tap where it rests at its home unfolds it. Where it
  rests a handle stays, 36 by 4 in the muted color at 60%, so a person
  knows where to touch. It never rests while VoiceOver, Switch Control or
  TalkBack is on (turned on mid-session too), or while a guest watches:
  then the folded pill carries an eye beside the delay, so its owner
  always sees someone is there. The handle is a control of its own to a
  screen reader ("Session Bar: studio", a button that unfolds the bar),
  and the picture is named ("studio's screen"), so every control of a
  session is reachable without sight.
- **Saying how to leave, once.** The first time on a device, a Notice says
  what changed and the way out ("Every key goes to studio now." /
  "Ctrl+Alt+Shift+F leaves full screen. Rest the pointer on the top edge
  for the Session Bar."). After that the bar's Exit Full Screen and its key
  caps say it.
- **A screen this size.** Once for each computer, when its screen is
  another shape than the display or more than a quarter larger or smaller,
  a Notice after the hint names both sizes ("1920 × 1080") and offers **Add
  a Screen This Size**.
- **A Mac.** On a display without a notch the menu bar slides over a
  full-screen window's top, so the Session Bar opens 8 under the menu bar,
  not 8 under the display's edge.

### Table

The Fleet page: every device, whatever it is, in one place, where devices are
added and their access changed. Home is where they are opened.

- One card, 6 around its rows. A head row, 36 tall, in Small, faint: Name,
  Device, Role, Status. Then a row for each device, 60 tall, a divider
  between them: its last picture or its drawing (58 by 38) and its name in
  Label's SemiBold; what it is ("Linux desktop", "iPhone"); its role; its
  status with when a Tailscale key expires ("Key Expires in 9 Days"); its
  menu. The row under the pointer has the hover surface. A press on a
  computer's row does what its card does; on any other device's it opens the
  menu.
- The computers first, then what only opens them, each by name. The device
  you are on says You're Here where its status would be.
- **In a window under 760 across** (the table's own width) the device and
  the role go under the name, the role as its badge, and Name and Status
  are the two columns.
- **On a phone** the same rows without the head: the picture or drawing, the
  name, the role's badge with what it is under it, the status and the menu
  at the right; at the accessibility text sizes the status goes under.
- **The page's head** has the lock chip, Add a Device (the Primary) and the
  fleet's own menu; above the table the chips, and a search field with more
  than six devices.
- **Under the table**, side by side where there is room: Recovery Code with
  when it was made, and Groups with their names (`Device::fleet_panels`). A
  press starts the one thing there is to do, or opens a menu of several.
- What needs the person (no way back, a key that is gone) is a Banner above
  the table (`Device::fleet_notices`).

### In Their Own Windows

- The screens this device has popped out to a window of their own, on
  Home, under the cards: one card, a row each with the machine's name and what the session itself last
  said, never a guess from whether its window exists: the spinner and
  "Connecting…" until its first picture; while the picture shows, a live
  lamp, the Meter as the session's bar shows it (its word and delay in
  Mono) and how long it has been open in Small; the spinner and
  "Reconnecting." with why; an amber lamp and "No picture from studio";
  a red lamp and "Ended." with why, while its window still says so. At
  the right, Bring Back, Focus (Secondary, with the focus icon, the word
  a card says for the same act) and Disconnect (Secondary), which reads
  Close for a session that ended.
- A session that never started (refused, or another device has it) or
  ended by itself is a banner above the cards with Open Again; one the
  person ended (its window closed, however it went away, or Disconnect)
  leaves nothing.

### Steps

- Setup is numbered steps in one column: the current step open with its
  one action, finished steps folded to a line with a lamp, later steps
  muted (their title only) until they are reached. Never more than one
  primary button on the screen.
- **One anatomy on every platform.** A step's mark is 24 across, in a
  column of its own: the current step's number (Code Medium) on the
  surface inside the strong border; a later step's, faint, inside the
  border alone; a finished step's, the green lamp in its place. The title
  is in Heading type, 12 from the mark, centered on the mark's line: the
  text color for the current step, muted once done, faint until reached.
  The current step's content starts 12 under the title, in the title's
  column, and everything in it (fields, buttons, choice rows) takes that
  column's whole width, so every edge lines up. Steps are 16 apart.
- A step that can be passed by (Tailscale, before it is installed) says
  so with a quiet button ("Set Up Without It"); until then the steps
  after it stay muted.
- A step that waits on another device (Type This Code There) is the
  current one, holding the code, the spinner and what waits, and Stop
  Waiting or Check Now; what follows is the next step, muted, until it
  happens. Two steps are never current at once.
- **Choices.** Where a step offers several ways on (Start a New Fleet,
  Join a Fleet, Use Recovery Code), they are choice rows (Button Groups
  and Choice Rows), the one Primary first. Each row's busy words are its
  own ("Getting a code…", "Joining…"). A way out that leaves something
  behind (Leave the Fleet) sits apart, under a divider, as a Secondary.
- **A finished step's way back** (Edit Name, Change) is a Quiet button at
  the right of its title's line.
- A setup screen (first run, Join Your Fleet, a
  machine removed from its fleet) has the lockup at its top, 32 tall,
  over the page title: there is no sidebar yet to carry the wordmark.

### Page Head

- A page starts with its title in Display and, on the title's line at
  the right, its buttons (the Primary rightmost). A sentence under them
  in Body, muted, runs under the buttons, so it never wraps early to
  make room for them.
- **At the largest text sizes** (a phone's accessibility sizes, or text
  past 130% on Android) the title has its line to itself and the buttons
  take the next, at the left: nothing on a page is ever wider than the
  screen. A card's status goes under its name there and may take a
  second line.
- **That sentence is there only when it says what the page below does
  not.** It never counts what the sections count or restates the title.
  Home and Fleet have none: each computer's status is right there. This
  Computer's gives the name the fleet knows it by.
- Nothing on a screen repeats what is drawn beside or under it: a card
  whose headline is its status carries the lamp before the headline
  and no status word under it, and a sentence above a button or a set
  of fields says what they do not.
- A button that has nothing to act on is not there (Update All when no
  computer is behind the newest version); a button that will act once
  something is done stays, disabled, with the reason.

### Divider and Scrollbar

- A divider is the border color, 1 point. A scrollbar is 8 wide, a
  fully round thumb in the strong border color, shown while scrolling or
  under the pointer. In a dialog whose content is taller than its room it
  stays shown, in a lane of its own 12 from the text, so a row cut off
  at the buttons reads as more to come. An edge with more past it has a
  hairline in the border color and a 24-point fade from the dialog's
  surface, at the top once it is scrolled and at the bottom until its
  end.

## States

Every screen, list and panel designs five states, with one anatomy on
every platform. A state stands **in the place of the content**, on the
content's left edge, never in a centered void of its own: a Heading that
says what is so, one sentence, one button that moves it on.

| State | What it shows |
|---|---|
| **Loading** | Nothing for the first second; then the 12 spinner and what it is doing, where the first row would be. Content that is being refreshed stays, and does not blink |
| **Empty** | The Empty State: what will be here, and the one button that puts it here |
| **Error** | What failed and what to do, the button that fixes it, and a red lamp. If what was there is still worth reading, it stays and the error is a Banner over it |
| **Offline** | What was last known stays, and says how old it is ("Seen 12 min ago" on a computer's card). A Banner above it says what is out of reach and offers Reconnect. Actions that need the computer are disabled with the reason |
| **Full** | The screen at its fullest: long names end in an ellipsis (a path in its middle, a fingerprint never), lists scroll with a fixed header, rows of buttons fold into More, and nothing pushes a control off its line |

## Touch

### Reach

- **On a phone or tablet the primary action is in the bottom half,** where
  a thumb is: a bar at the foot of the page, above the safe area, or a
  sheet's footer. Titles and what is read stay at the top.
- **On a desktop** it stays at the page head's right, or in a dialog's
  footer. A pointer has no thumb.
- A button that destroys is never where the primary was a moment ago.

### Haptics

One vocabulary, four words. Each means one thing, on both phones, and
none repeats while a finger is held. Nothing buzzes for a plain button
that already shows its press, or for a keystroke.

| Word | It means | iOS | Android |
|---|---|---|---|
| **Selection** | A choice moved: a tab, a Select, a Switch, a latched key, a gesture's tick | `.selection` | `CLOCK_TICK` |
| **Success** | Something waited on arrived: a device joined, a computer woke | `.success` | `CONFIRM` (30+), else `VIRTUAL_KEY` |
| **Warning** | It needs attention but goes on: a session reconnecting | `.warning` | `LONG_PRESS` |
| **Error** | It failed or was refused | `.error` | `REJECT` (30+), else `LONG_PRESS` |

## Native Manners

**Shared looks, native manners.** Tokens are the same everywhere: every
color, size, corner and timing here. What a hand already knows on that
system stays that system's:

- **Going back:** the edge swipe on iOS, predictive Back on Android,
  Escape and the mouse's Back on a desktop.
- **Menus:** a right click on a desktop, a long press on a phone, the
  system's menu bar on a Mac. Same rows, same order, in the kit's look.
- **Shortcuts:** Cmd on a Mac, Ctrl elsewhere, and the system's own
  (Cmd+Q, Alt+F4) are never taken.
- **System surfaces** (the share sheet, the file picker, the keyboard,
  permission prompts, text selection handles) are the system's own, and
  never redrawn.
- **Scrolling** has each system's physics.
- **The system's translucent glass** (iOS 26, macOS 26) is not adopted:
  the app's own bars, sheets and pages are the kit's opaque surfaces on
  every version (What We Do Not Do). Where iOS 27 draws its glass on its
  own controls (the Back button's circle, menus, alerts, switches) and no
  longer lets an app opt out, the system's look stays: it is not fought.

## On Each Platform

- **Desktop app and viewer (Rust).** Load the static font files in
  `fonts/static/` (the variable files are for design tools). Rounded
  shapes are drawn, never images.
- **iPhone and iPad.** System controls, tinted and sized by these rules.
  Where the kit was silent for a finger, the app does this:
  - **Page titles** on top-level pages (Home, Fleet, Settings) sit on the
    page in Display type at the left, with the page's buttons as bare 24
    icons on the title's line (Search, Add a Device), rather than in an
    opaque navigation bar. Pushed detail screens and sheets keep the opaque
    navigation bar in Title type.
  - **The dock** (Dock) floats above the bottom safe area; every scrollable
    view behind it carries bottom margins for its content and its scroll
    bar.
  - **A tablet** at a regular width has the sidebar and the title row's
    strip in place of the dock; at a compact width, and in the laptop pose,
    it is a phone.
  - **An icon button** is 44 square with a 20-point icon (16 in 32,
    grown with the button).
  - **The Session Bar** (the buttons are listed under Session Bar)
    folds to a pill: the lamp, the Meter and the
    delay in Code type (and the picture's state, Picture State, while it
    lasts), then a divider and the Keyboard button, the one
    reached for most, on the bar's surface with the strong border. While reconnecting, or
    hearing nothing, the lamp is amber and the banner's word (Reconnecting,
    Waking, No Answer, in Status type) stands where the Meter and delay
    were, being stale; Keyboard still works, and
    the keyboard stays up through a reconnect. The Meter's word is in
    the unfolded bar and in the pill's spoken label.
  - **Where the pill starts:** bottom center, 8 from the screen's edge
    (the session defers the home swipe), so a thumb reaches it with
    either hand. The home indicator's band is shorter than the pill, so
    while the pill is at the bottom the picture's room ends 8 above it
    wherever that costs the picture nothing (held upright, where a wide
    picture is narrower than its room): the picture's last line, where a
    terminal's prompt is, is never under it. Where it would make the
    picture smaller (held sideways), the picture takes the whole height
    and the pill floats over its foot, resting out of sight as in Full
    Screen; zoomed in, the last line can still be moved above it.
  - **While the keyboard is up** (the on-screen one, or a hardware
    keyboard's key row), held upright or sideways, the pill is not over
    the picture: it is a tab at the key row's start
    (`pace_client::pill_place`), a key cap's size on the surface with the
    strong border, holding the lamp and, while there is one, the picture
    state's gauge; it is named as the pill is ("Session Bar: studio, Good,
    Lower Quality"). A tap puts the keyboard away and unfolds the bar,
    whose row starts with Keyboard. Held sideways the keyboard leaves a
    strip about as tall as the pill, which covered the field typed into.
    Once dragged,
    it stays where it was put (as a share of the room it moves in, so a
    keyboard coming up keeps it in reach), on that device. It keeps
    clear of the reconnecting banner.
  - **With the touch controller up,** the pill keeps clear of its
    controls: at its home when the controls leave it room (held sideways,
    where Back and Start stand above it), else at the top center, beside
    the shoulder buttons or just under them. It stays there while the
    controller is up (a drag does not move it), and no band is kept under
    the picture. Held upright, the picture sits in the room between the
    top row and the lower controls, so none covers it; where that would
    make it smaller (held sideways, a foldable opened flat), it takes the
    whole view and the controls stand over its sides. A foldable stood up
    like a laptop gives the controller the deck's half, the pill with it,
    and the picture the half above the crease to itself, as on a handheld
    console.
  - **Editing the touch controller's layout** (Edit Layout, in the menu
    that turns the controller on): the picture dims under the backdrop
    (Enter, and Leave when done), because nothing touched reaches the
    computer, and the Session Bar's pill gives way to the edit's own bar
    on the bar's surface: a hint in Small, muted, then Reset Layout
    (Quiet), − and + as icon buttons for the control picked, and Done
    (Primary). A control follows the finger exactly; the one picked is
    lit as a pressed one is, with a whole white line (the accent is too
    dark over a picture). The bar fades while a control is held (Leave) and arrives
    where the controls leave it room (Enter). Done is gone at once.
  - **Unfolded**, a tap on the pill opens a panel from it (upward when
    the pill is in the lower half): the name with its lamp and status
    chips (a tap there lists the fleet's other computers, each with its
    glyph, name and status word), the Meter with its word and delay, what the picture's state means while there is one, then the
    one row of buttons, each with its name under it in Small, muted, so
    none is a puzzle, Disconnect last and apart (a row too wide for the
    phone scrolls in whole buttons, a chevron where it goes on, with
    Disconnect after a divider). How the session types and shares comes
    after the buttons, which lead: the Terminal Keyboard as a switch with
    what it does and which keys Paste presses, Share the Clipboard (this
    session alone, as on the desktop; Settings keep the default), Use My
    Microphone. A tap outside folds it. The panel never grows past its
    room, 8 inside the screen's edges.
  - **Monitors, Picture and Statistics open in the panel,** under the row, in place
    of the name and the switches: the button that opened it stays in the
    row, lit, and a second tap puts the panel back; a pick folds the bar.
    A choice taller than the room scrolls under the row, which stays in
    view, and says so: the hairline and the 24 fade from the bar's fill at
    each edge with more past it (at the bottom until its end, at the top
    once it is scrolled), and on the iPhone and iPad the scroll bar
    flashes as it opens. A popover or the system's menu there ran off a
    phone held sideways, covered half the bar and cut each preset's
    sentence short.
  - **Touch Controller** is a button of its own in that row wherever no
    real controller is connected. Where the computer takes no
    controllers it stays, at 45%, and a tap says why and how to turn them
    on (`Session::touch_controller_off`: "Game controllers are off on
    studio. Turn on Game Controllers in Pace Remote's This Computer page
    there."). Its layout's editing is under Picture while it is up.
    When the host is sending less to save data (the connection is
    metered and Settings says Save Data), a line in the panel says so in Small, muted: "Saving
    data on a metered connection, so the picture may be softer."
  - **From a controller**, Back and Start held for a second unfold the
    bar with the focus ring (2 points, 2 away, in the accent) on its
    first button; the D-pad moves the ring along the buttons that act
    with one press, A presses, B folds. The ring shows only while a
    controller works the bar.
  - **Reconnecting**, or hearing nothing, the folded pill keeps its amber
    lamp alone: the banner says the word and carries Disconnect.
  - **Monitors** in the panel: the map as the Menu has it (tiles a
    finger can tap, 16 from the panel's edges, clear of its corners), then
    rows 44 tall with the check in the icon place and the size in Mono at
    the right, All Monitors with the share it is sent at, and the ways to
    add a screen and the switches, each with its hint (no Next Monitor or
    key caps on a phone). A name is never cut: it wraps, and its size goes
    under it where both don't fit on one line (at the largest text sizes,
    an accessibility size or a font scale of 1.3 or more, always).
  - **Picture** in the panel: "studio's Picture" in Label type, "Kept for
    studio on this device." in Small, muted, then the core's presets
    (`pace_client::picture_presets`), each a row with its name in Label
    type and its whole sentence under it in Small, muted, wrapping, the
    chosen one checked. While the touch controller is up, Edit Controller
    Layout comes after a divider, with what it does under it. Six
    described options are read before one is tapped, so each says what it
    does; a system menu cut each sentence at three lines.
  - **Opening zoomed in.** A picture much wider than the phone held
    upright opens zoomed in so its words can be read, and the first time
    (until the person has once moved the picture themselves) a notice says
    so in its turn (a `WaitingNotice`): "Drag to see the rest of studio's screen." / "It
    opens zoomed in, so you can read it. Pinch to see all of it, or turn
    your phone sideways." (`pace_client::touch::zoomed_hint`); stood up
    like a laptop, which does not turn, it ends at "Pinch to see all of
    it." A guest gets it too.
  - **All Monitors** starts on one monitor, the one last shown alone or
    else the primary: in portrait its height fills the screen from its
    top-left corner, in landscape the whole monitor fits; the rest is a
    pan away. Two fingers held still on a monitor (half a second, a tick
    says so) show it alone, and on one monitor go back to All Monitors,
    as Ctrl+Alt+Shift and a click do on the desktop.
  - **The key row** above the on-screen keyboard is on the background
    color with a border along its top: one strip of key caps, 44 points
    tall and at least 44 wide (a finger's target), a word keeping 10
    beside it (Home, Shift, PgUp grow), 2 apart, the name in Label type
    (symbols in Mono), with Paste fixed at its right as a key cap of the
    same size. The strip is in the order a shell needs keys, so a
    390-point phone shows Esc, Tab, Ctrl and the four arrows without
    scrolling; then Alt, the symbols the phone keyboard hides or lacks,
    the rarer keys, and F1 to F12 last. An edge fades (24 points) while
    the strip goes on past it, under a chevron (12, muted) that scrolls it
    most of its width that way, as the Session Bar's row does, so a strip
    cut cleanly between two keys still says it goes on. Its words, and the
    typing preview's, grow with the system's text up to the largest
    standard size and stop there, so a folding phone's cover screen keeps
    them whole.
    Keys that move (arrows, Del, Page Up and Down) repeat while held,
    and a repeating key holds the strip still, so a finger that drifts
    does not stop it; every other key acts on release.
  - **The typing preview** sits above the key row, on the same ground,
    while the on-screen keyboard is up (never with a hardware keyboard):
    one row a finger's 44 tall holding a Field (36 tall, surface, strong
    border, 10 corner) across the width. The Field is the text field the
    keyboard types into, its text in Body type with the caret and the
    selection in the accent, taking a finger as any text field does; it
    grows with its text to three lines and then scrolls. While empty it
    says "What you type shows here" in the muted color, in two lines
    where one won't hold it (never cut), and the field is that tall
    whether or not anything is typed, so it never jumps. With the
    Terminal Keyboard on it shows the line typed since the last Enter in
    the text color, one line cut at its start, and takes no finger. At the field's
    right end, Hide in Label type, the accent's text color (a password
    field's word, at least 44 wide: an eye read as putting the keyboard
    away) hides the text, and reads Show while it is hidden: hidden, the
    field says "Typing hidden" in the muted color and shows nothing of the
    text, not even its length (`TypingPreview::toggle`). Beside the field,
    over Paste and the same key cap, Hide Keyboard puts the keyboard
    away. A latched
    modifier whose key the strip has scrolled out of view is named at
    the preview's left in Mono Medium, in the accent's text color; a
    latch in view needs no second mark.
  - **A sheet's bar** is the sheet's own ground (the background color),
    opaque, with the border under it, so the sheet is one piece.
  - **An idle lamp** is the faint text color, the graphite step that
    keeps 3:1 on a surface in both themes.
  - **Text Size** has System first, which follows the phone's setting;
    the four sizes map onto Dynamic Type (Small, Large, Extra Large,
    Extra Extra Large).
- **Web pages.** The fonts from `fonts/`, the tokens as CSS variables as
  in `guide.html`, and the larger type scale of On the Web (Type). The
  site's pages add what The Site says.

## The Site

The pages that present Pace Remote (its front page, Support, Privacy, and
the page for an address that leads nowhere) are not an app in a browser.
They are read once, from further away, by someone deciding whether to
install it, so they are larger and darker than the app, and built around
its pictures. The logo, the two faces, the three weights, the ink accent,
the one green lamp and the voice are the kit's. This section is what the
site alone does; `tokens.json` has it as `web.site`.

- **Grounds, not a sheet.** A page is full-width sections, each on one
  ground: **paper** (the page's background), **stone** (the window's
  ground: graphite 150, and graphite 850 in the dark theme), **ink**
  (graphite 950 in both themes, with graphite 900 as its surface) or
  **the coast** (below). The ground changes from one section to the
  next, and that change is the divider: no rule stands between
  sections. Paper and stone follow the reader's theme; ink and the coast
  are dark in both.
- **The bar** across the top is ink in both themes, 64 tall (56 on a
  phone, 640 wide and under), with the lockup for dark grounds. It is
  the color of the coast's sky at its top, so the logo never sits on the
  picture.
- **A section** has 104 above and below (80 at 1000 wide and under, 64
  on a phone) and 40 at its sides (24, and 20 on a phone), and its
  content stops at 1280. It is built around one large picture or one
  idea. Its title and one sentence share a row, the title on the left.
- **A tile** holds one idea: its name, one sentence and its picture, on
  a surface with a 1-point border and a 24 corner (20 at 1000 wide and
  under). The picture is the app's own window, with a 12 corner and the
  picture's edge, or a device, and it may run off the tile's edge. One
  tile among paper ones may be ink, with a dark picture in it.
- **Text belongs to something:** a picture, a tile, or a column with a
  ruled edge. Facts are a ruled list, never a row of icons with words
  under them, and no line repeats what the picture beside it shows.
- **A button** is 48 tall with 22 at its sides and a 12 corner; a small
  one is 40, with 16 and a 10 corner. Colors and borders are the app's.

| Style | Size / line | In a narrow window | For |
|---|---|---|---|
| Hero | 80 / 84 at 1440 wide and over | 40 / 42 at 720 and under | The headline, and the title of Support and Privacy |
| Section | 56 / 60 at 1440 wide and over | 32 / 34 at 820 and under | A section's title |
| Lede | 22 / 32 | 19 / 28 at 1000 and under | The sentence under a headline or beside a section's title, in Regular |
| Title | 28 / 36 | 22 / 28 at 1000 and under | A tile's name |
| Figure | 44 / 44 | 36 / 36 on a phone | A measured number, with its unit beside it in Body's size, Medium |

- Hero and Section scale with the window between their two sizes (5.556%
  and 3.9% of its width, the line 1.05 and 1.07 of the size), so a
  headline keeps its line breaks as the window narrows. Both are set 3%
  tighter, and a tile's name 2%.
- Every smaller style is On the Web's, but Code in a block on a phone
  (430 wide and under), which is 12 so that a command stays on one line.
- A word with a hyphen in it (Wi-Fi, sign-in, x86-64) is never broken at
  the hyphen.

**The coast** is the one picture in the brand that is not a screen: the
made-up evening coast of the store pictures
(`scripts/store-pictures/landscape.py`).

- It is a ground, and only in these places: behind the first screen,
  behind the title of Support, Privacy and the page that is not found,
  and in a link preview.
- The last section of the front page, Download, stands on the same coast
  after dark: no sun, a darker sky and sea, the lighthouse lit.
- Words over it stand in its sky. Where the sky is dark they take the
  dark theme's colors; where it has color they are graphite 50, at
  Lede's size or larger. They keep the kit's contrast floors against
  what is drawn behind them.
- The foot of every page is the coast's nearest headland (`#14111C`), so
  a page ends on the land. A surface that stands on the night coast is a
  dark of the coast's own (`#121114`, with `#2C2932` for its border),
  not a graphite.

**Devices and pictures.**

- Every picture is a real capture of the app with made-up content
  ([docs/images/README.md](../docs/images/README.md)), shown at half its
  size so a dense screen gets one pixel to a pixel.
- A device around a capture is drawn as the store pictures draw it: a
  graphite body, one hairline, the capture as its glass, and no maker's
  marks.
- One picture is the exception. A folding phone stood up like a laptop
  is shown in a rendering of the phone itself, because its shape is the
  point, and its capture fills the whole glass.
- **A link preview** is 1200 by 630: the lockup and the page's headline
  over the coast, the sun under the words, and beside them Home on a
  computer, running off the right edge, with Home on a phone in front.
  A feed shows it about 400 wide, so the headline is 64 (116 for a title
  of one or two words), and at most one line, at 32, stands under it.

### Motion on the Site

The site runs no script, so its motion is CSS, and a page is whole
without it.

- **The first screen arrives once.** The headline, the words under it
  and the picture rise 18 and fade in over 700 to 900 ms, 90 ms apart,
  on the kit's curve.
- **A tile rises into place as it is scrolled to:** 40, fading in, tied
  to the scrolling itself and not to a clock, where the browser can do
  that without script. The phone in front of the first picture drifts
  up 36 as the first screen is scrolled away.
- **Nothing loops,** nothing follows the pointer, and at rest nothing
  moves. Hover and press are the kit's 120 ms.
- With the system's Reduce Motion on, or in a browser that cannot tie
  motion to scrolling, everything is in its place at once.

## What We Do Not Do

Beside what Color, Type and Motion already rule out:

- Glass, grain, floating blobs.
- Emoji as icons or labels. Badges that say "New".
- A card for everything. A list is a list.
- A last picture that plays, blurs or stands in for a status.
- Words that could describe any product. If a sentence would fit another
  app unchanged, it says nothing: cut it or make it specific.

## Accessibility

- Everything works from the keyboard, in reading order, with a visible
  2-point focus ring 2 points away from the control.
- Every control has a name a screen reader says; a state change is
  announced ("studio, Ready").
- A target is at least 32 by 32 with a pointer and 44 by 44 under a
  finger.
- Text can grow to 200% without anything being cut off.

## Parity

Every component the apps share is decided once and drawn by one named
piece of code on each platform. A behavior (which look a group of actions
takes, what a field takes, how long a notice stays, how a code is set in
large print, what the lock chip says) is decided in `crates/pace-client`
and only drawn by the apps; a color or size comes from `tokens.json`
through the file `scripts/tokens.py` writes for each platform. This table
names where each lives; `scripts/check-docs.py` fails when a name in it is
missing from its platform, so a component cannot be renamed or dropped on
one platform alone. A name followed by (planned) is the one that platform
gives the component when it draws it; until then the core already decides
what it shows.

| Component | Decided in (`pace-client`) | Desktop (Rust, `crates/pace-app`) | iPhone and iPad (Swift) | Android (Kotlin) |
|---|---|---|---|---|
| Button | `ButtonRole` | `widgets::Button` | `KitButtonStyle` | `KitButton` |
| Button Row | `Block::Actions`, `ActionsLook` | `Walk::actions`, `widgets::button_row` | `ButtonRow`, `BesideActions` | `ButtonRow`, `ActionsBlock` |
| Choice Row | `ActionsLook::Choices` | `widgets::ChoiceRow` | `ChoiceRow` | `ChoiceRow` |
| Field | `Block::Field`, `FieldKind` | `widgets::Field` | `Field` | `Field` |
| Toggle | `Block::Toggle`, `ToggleLook` | `Walk::toggle_row`, `widgets::switch` | `KitToggleStyle` | `ToggleBlock`, `KitSwitch` |
| Radio Group | `Block::RadioGroup` | `Walk::radio_group` | `radioGroup` | `RadioGroupBlock` |
| Segmented | `Block::Segmented` | `Walk::segmented` | `segmented` | `SegmentedBlock` |
| Status Row | `Block::Status`, `LampKind` | `Walk::status_row` | `statusRow` | `StatusBlock` |
| Activity Row | `Block::Activity`, `ActivityRow` | `activity_row` | `ActivityRowView` | `ActivityRowView` |
| Permission Row | `Block::Permission`, `permissions::block` | `Walk::permission` | `permissionRow` | `PermissionBlock` |
| Disclosure | `Block::Disclosure` | `Walk::disclosure` | `DisclosureBlockView` | `DisclosureBlock` |
| Notice | `kit::notice_ms`, `kit::picture_notice_ms`, `kit::notice_release_ms`, `KitNotice`, `kit::WaitingNotice` | `App::show_notices`, `widgets::notice` | `NoticeStack` | `NoticeStack` |
| Notice Shape (one line, several, with an action; the viewer's `Painter::notice` too) | `kit::notice_frame`, `kit::NoticeParts`, `gallery_notices` | `widgets::notice_shape`, `widgets::paint_notice` | `Notice`, `NoticeLayout` | `Notice` |
| Home | `home_page`, `HomePage` | `App::home_page` | `HomeView` | `HomeScreen` |
| Lead Card | `HomePage`, `ComputerCard` | `widgets::lead_card` | `LeadCard` | `LeadCard` |
| Picture Card | `ComputerCard`, `CardAct`, `CardButton` | `widgets::picture_card` | `PictureCard` | `PictureCard` |
| Last Picture (and the coast in its place) | `LastPicture`, `coast`, `CoastShape`, `Session::picture_due`, `Session::keep_picture`, `Device::last_pictures` | `widgets::last_picture` | `LastPictureView` | `LastPictureView`, `CardPicture` |
| Chips | `GroupChip`, `FleetChip` | `widgets::chips` | `Chips` | `Chips` |
| Sidebar | `sidebar_list`, `SidebarRow`, `place_words`, `tailscale_row` | `App::sidebar` | `Sidebar` | `Sidebar` |
| Rail | `SidebarRow` | `App::rail` | `Rail` | `Rail` |
| Strip | `Strip`, `StripTab`, `strip_label` | `strip_panel` | `StripView` | `StripView` |
| Dock (phones) | `place_words` | A window has the sidebar | `Dock` | `Dock` |
| Fleet Table | `fleet_table`, `FleetTable`, `FleetRow`, `FleetFilter` | `App::fleet_table` | `FleetTableView` | `FleetTableView` |
| Fleet Panels | `FleetPanels`, `FleetPanel` | `App::fleet_panels` | `FleetPanelsView` | `FleetPanelsView` |
| Picture State | `PictureState`, `Session::picture_state`, `state_cue_ms` | `state_mark`, `state_chip` | `PictureStateMark`, `PictureStateWords` | `PictureStateMark`, `PictureStateWords` |
| Session Bar (phones and tablets) | `session_bar`, `BarShape` | `hover_bar` | `barTools` | `BarPanel` |
| Session Bar While Typing (phones and tablets) | `pill_place`, `PillPlace` | No on-screen keyboard: the bar is the window's | `sessionTab`, `showTab` | `SessionTab` |
| Banner | `Block::Banner` | `widgets::banner_with_button` | `KitBanner` | `KitBanner` |
| Ended Panel | `EndedPanel`, `ended::panel` | `screen::draw::panel` | `EndedView` | `EndedView` |
| Copy for AI (the kit's Quiet Copy under a panel's words and in Statistics, a Quiet button in a flow; the viewer's `Painter::copy_button` too) | `for_ai_words`, `EndedPanel`, `Effect::Copy` | `widgets::copy_for_ai` | `CopyButton` | `CopyForAi` |
| No-Picture Panel | `Session::no_picture`, `NoPicturePanel` | `screen::draw::panel` | `NotLivePanel` | `NotLivePanel` |
| Session Notice | `says`, `Moment`, `kit::picture_notice_ms`, `files_progress_lines`, `files_outcome_lines` | `Screen::say`, `draw::notice` | `SessionNotice`, `PictureNotice` | `noticeOf`, `PictureNotice` |
| Session Bar Row (phones and tablets) | `bar_row`, `BarRow` | Never scrolls: a window is never narrower than its bar | `BarButtons` | `BarButtons` |
| Session Bar Choices (phones and tablets) | `Session::picture_presets`, `Session::statistics`, `ScreenMenu` | `hover_bar` | `PictureMenu`, `StatisticsPanel`, `KeptStatistics`, `MonitorsMenu`, `ScrollMore` | `PictureMenu`, `StatisticsPanel`, `KeptStatistics`, `MonitorsMenu`, `ChoiceScroll` |
| Session Bar Switches (phones and tablets) | `switch_words`, `SessionSwitch` | `hover_bar` | `barTools` | `BarPanel` |
| Transfer Row | `TransferInfo`, `transfers_notice` | `transfers_strip` | `TransferRow` | `TransferRow` |
| Session Bar Words | `bar_words`, `switch_words` | `hover_bar`, `more_menu` | `barTools` | `BarPanel` |
| Files Words | `folder_empty`, `delete_row`, `delete_question`, `clash_words`, `transfers_summary` | `row_menu` | `FolderView` | `FolderView` |
| Terminal Words | `FindState`, `TerminalStatus` | `status_banner` | `TerminalBanner` | `TerminalBanner` |
| Running Terminals | `running_words`, `kept_list` | `kept_shells_dialog` | `KeptShellsView` | `KeptShellsSheet` |
| Reconnecting Banner | `ReconnectingBanner`, `reconnecting_banner`, `quiet_banner` | `reconnect_banner` | `ReconnectingBannerView` | `ReconnectingBannerView` |
| Lock Chip | `kit::admin_lock_chip` | `widgets::lock_chip` | `LockChipView` | `LockChipView` |
| Role Badge | `FleetRole`, `role_words` | `widgets::role_badge` | `RoleBadge` | `RoleBadge` |
| Guest Chip | `guest_chip` | `widgets::status_chip` | `GuestChip` | `GuestChip` |
| Large Print | `kit::large_print`, `LargeCode` | `widgets::Large` | `LargeCodeSheet` | `LargeCodeSheet` |
| Pairing Card | `Block::QrPair`, `kit::large_pairing` | `Walk::pairing_card` | `pairingCard` | `QrPairBlock` |
| Invite Link | `CodeLook::Link` | `Walk::invite_link` | `InviteLink` | `InviteLink` |
| Step | `Block::Step` | `widgets::step` | `Step` | `Step` |
| Code Block | `Block::Code`, `CodeLook` | `widgets::code_block` | `CodeBlock` | `CodeBlock` |
| QR Panel | `kit::large_for` | `widgets::qr_panel` | `QRPanel` | `QRPanel` |
| Component Gallery | `FlowKind::Gallery` | `App::gallery_page` | `GalleryView` | `GalleryScreen` |
| Tokens | `brand/tokens.json` | `pace_brand::tokens` | `Tokens` | `Tokens` |

What a session says is decided the same way: each moment (the sound, the
microphone, the clipboard, files sent to a screen, a drag, a monitor, a
reconnect, Paste) is a `Moment`, and `says` gives every app its lines; a
transfer's line is `pace_ssh::transfers::Progress::line`, on the desktop
and in `TransferInfo`. Only what a platform must say itself stays in its
app, because no other platform has it: why that system won't lock the
mouse (iPadOS only for an app filling the screen, Android only for the
window in front), handed to `Moment::MouseNotLocked`; the system's own
permission prompts and the Settings page they send a person to; where the
system keeps a download (the Files app's On My iPhone, Android's
Downloads); and its notification channel and menu bar names.

The session's own labels are decided the same way: the Session Bar's
buttons and menu rows (`session_words`), the Files browser's
(`files_words`, with each row's line under its name in
`RemoteEntry::details`), a terminal's (`terminal_words`, Find's count in
`FindState`, the banner's title and button in `TerminalStatus`) and
Running Terminals' (`running_words`, each shell's words from
`kept_list`). The kit's plain verbs from "Words We Use" (Cancel, Close,
Done, Try Again) are written where they are drawn. One label stays a
platform's because its act is: Android's Open, which hands a file to
another app where the iPhone and the desktop show it in Quick Look.

The component gallery shows every one of them in its states, for
side-by-side screenshots (docs/development.md, "The Component Gallery").

## Changing the Kit

Change `tokens.json` or `build.py`, then run `python3 scripts/tokens.py`,
which writes each platform's constants from the tokens
(`crates/pace-brand/src/tokens.rs`, `apps/apple/PaceRemote/Tokens.swift`,
`apps/android/app/src/main/kotlin/com/paceremote/app/Tokens.kt`); the
themes read them by the tokens' own names (`size.button-min` is
`size::BUTTON_MIN` in Rust and `Tokens.Size.buttonMin` in Swift and
Kotlin). A color or size that is not in the tokens does not go in an app:
`scripts/check-docs.py` fails on one written in a theme as a literal.
