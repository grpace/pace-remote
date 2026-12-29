# Pictures

The pictures the guides, the README and the website use. Every one is a
real screenshot of the programs, taken on stand-in machines with example
names (`studio`, `macbook`, `media-pc`, `server`, `workshop`, `laptop`,
`phone`, `tablet`): no
real hostname, address, path, disk or account appears in any of them.
`scripts/standin.sh` (docs/development.md, "Trying a Change") makes the
machines; `scripts/standin.sh shot` saves the desktop app's window.

## For the Website and the Stores

Taken for the docs, the landing page and the store listings.

The stores' own pictures (a headline, a drawn device, the exact sizes each
store asks for) are made from captures by
[scripts/store-pictures](../../scripts/store-pictures/README.md), which lists
the captures it needs and the scene to stage for each.

| Picture | Size | What it shows |
|---|---|---|
| `app/hero-light.png`, `app/hero-dark.png` | 2560×1147 | studio's screen open with the sidebar beside it: the window is sized so studio's 2672×1330 screen fills its place, one of its pixels to each of the window's, the Session Bar open over it, a terminal and Files in the strip. Light and dark themes |
| `app/home-light.png`, `app/home-dark.png` | 2560×1200 | Home with five computers: studio leads, then macbook, media-pc and server, each with the last picture the app itself kept of it, and workshop, asleep, with **Wake**. Light and dark themes |
| `app/rail-light.png`, `app/rail-dark.png` | 2230×1150 | studio's 3048×1546 screen with the sidebar folded to its rail. Light and dark themes |
| `app/fleet-roles-light.png`, `app/fleet-roles-dark.png` | 1400×900 | The Fleet page: seven devices with their roles. macbook and studio are Standard, media-pc, server and workshop Host Only, the laptop and the tablet Admin. Light and dark themes |
| `app/files-light.png`, `app/files-dark.png` | 1400×900 | studio's Documents (three folders and five files), with Download and Upload Files. Light and dark themes |
| `app/terminal-light.png`, `app/terminal-dark.png` | 1400×900 | A terminal on studio: a small project's Git log and status, and a script that builds its pages. Light and dark themes |
| `app/game-light.png`, `app/game-dark.png` | 2230×984 | A game in the desktop app: SuperTux on media-pc, Tux mid-jump, the Session Bar open over it. Light and dark themes |
| `app/join-code-dark.png` | 1400×950 | Join a Fleet on a new computer: the code to type on an admin device, and its QR code |
| `app/add-and-open.webp` | 1400×950 | The README's clip: studio joins with a code typed into Add a Device, appears on Home and opens, and a line is typed into its text editor |
| `android/home-light.png`, `android/home-dark.png` | 1080×2400 | Home on a phone with the same five computers. Light and dark themes |
| `android/fleet-light.png`, `android/fleet-dark.png` | 1080×2400 | Fleet on a phone, with its search and filters. Light and dark themes |
| `android/session.png` | 2400×1080 | studio's screen filling a phone held sideways, the Session Bar's pill resting out of sight |
| `android/terminal.png` | 1080×2400 | A terminal on studio on a phone, the keyboard put away and the key row showing |
| `android/laptop-pose-light.png`, `android/laptop-pose.png` (dark) | 2208×1768 | A foldable stood up like a laptop: studio's screen above the crease, the keyboard and trackpad below |
| `android/side-by-side.png` | 2560×1600 | An Android tablet held sideways with studio's desktop and server's terminal side by side |
| `apple/home-light.png`, `apple/home-dark.png` | 660×1434 | Home on an iPhone with the five computers: studio leads with its last picture. Light and dark themes |
| `apple/fleet-light.png`, `apple/fleet-dark.png` | 660×1434 | Fleet on an iPhone: eight devices with their roles, studio open on the tablet. Light and dark themes |
| `apple/terminal-light.png`, `apple/terminal-dark.png` | 660×1434 | A terminal on studio, typed on the phone: a small project's Git log and status, and its build, with the key row over the keyboard. Light and dark themes |
| `apple/files-light.png`, `apple/files-dark.png` | 660×1434 | studio's Documents on an iPhone, a file just downloaded and listed under Transfers. Light and dark themes |
| `apple/several-switcher-dark.png` | 660×1434 | The switcher over macbook's screen, with four computers open |
| `apple/session-bar-dark.png` | 1434×660 | studio's screen filling an iPhone held sideways, the Session Bar unfolded over it |
| `apple/game-touch-controller.png` | 2868×1320 | An iPhone 18 Pro Max held sideways, playing SuperTux on media-pc with the Touch Controller over the picture, the Session Bar resting |
| `apple/ipad-home-light.png`, `apple/ipad-home-dark.png` | 1376×1032 | Home on a 13-inch iPad with the sidebar open. Light and dark themes |
| `apple/ipad-rail-dark.png` | 1376×1032 | studio's 2600×1846 screen filling its tab on the iPad, the sidebar folded to its rail |
| `apple/ipad-side-by-side-dark.png` | 1376×1032 | Side by Side with four computers, each screen the size of its tile: studio, macbook, media-pc and server |
| `apple/ipad-terminal-light.png`, `apple/ipad-terminal-dark.png` | 1376×1032 | A terminal on studio on the iPad, with studio's Screen and Files in the row above it. Light and dark themes |
| `apple/ipad-second-screen-full-light.png`, `apple/ipad-second-screen-full-dark.png` | 2752×2064 | A 13-inch iPad held sideways as studio's added screen (**Use as a Second Screen**) in full screen, the picture filling the glass: the file manager of photos, moved across from studio's own monitor |
| `apple/duo-laptop-screen-light.png`, `apple/duo-laptop-screen-dark.png` | 2007×2853 | The iPhone Duo stood up like a laptop (the simulator's own hinge, half open): studio's screen, the lid's own size, filling its bezel, and the deck below (function row, keys, the session key's lamp, the trackpad). Light and dark themes |
| `apple/duo-laptop-terminal-light.png`, `apple/duo-laptop-terminal-dark.png` | 2007×2853 | The same pose with a terminal on studio above the crease. Light and dark themes |
| `apple/duo-laptop-render-light.webp`, `apple/duo-laptop-render-dark.webp` | 2000×1376 | Not a screenshot: the website's CSS drawing of a folding phone stood up like a little laptop, seen from three quarters, with `apple/duo-laptop-screen-*.png` cut at the crease onto its two halves |
| `apple/duo-laptop-card.png` | 1200×630 | A link preview: the wordmark and "Your phone becomes a little laptop for any computer" beside the dark render |

How they were taken:

- **Each computer's screen** is its own. studio shows the picture desktop
  (`scripts/picture-desktop.sh`, docs/development.md, "A Desktop for
  Pictures"): Xfce in a container with no network, made-up files and drawn
  photos, sized to the place it is shown in, so nothing is scaled and no bar
  shows around it. macbook shows its photos layout, media-pc the game, and
  server a terminal after `du -h backups/*`, `./check.sh` and the end of a
  log. workshop is only a name in the fleet that said it can be woken and
  answers nothing. The clocks read 9:41 (`PICTURE_DESKTOP_CLOCK`, and an
  emulator's status bar in demo mode).
- **The pictures on Home** are the app's own last pictures: each computer was
  opened once, and left.
- **The desktop app** ran at scale 2 on a throwaway display drawn by the GPU
  (a rootful Xwayland on a private, virtual KWin), so its delay is what a
  computer with a graphics card shows. The terminal ran real commands in an
  example project in studio's home folder.
- **What each computer says it is** (a Mac laptop, a Windows desktop) was set
  in a build made for the pictures: every host was a stand-in on one Linux
  machine.
- **The Android phone, tablet and foldable** were Android 15 emulators, joined
  to the stand-in fleet as viewing devices, on the same kind of display. An
  emulator decodes on the CPU, so its delay follows the machine's load: a
  picture was taken when the figure was an ordinary one, with every host on
  the GPU encoder. The tablet's added screen in the store pictures is one
  studio made for it (**Extra Screen Beside Monitors**, on an Xorg with the
  dummy driver).
- **The iPhones and iPads** were the iOS simulators, in a throwaway fleet
  made with the `pace` command, against stand-in hosts on Linux reached
  over loopback. The iPhone's controller passed into a host whose
  `/dev/uinput` was a stand-in, so no virtual controller reached a real
  machine. Each computer's screen was set to the pixels of the place it is
  shown in: 2868×1320 for the phone held sideways, 1958×1342 for the Duo's
  lid. The iPad's added screen is one studio made for it, on an Xorg with
  the dummy driver.

## The Game

The game is **SuperTux** 0.6.3 (<https://www.supertux.org>), run only as
content on a stand-in host: nothing of it is in Pace Remote. Its code is
under the GNU GPL 3.0 or later and most of its art under Creative Commons
Attribution-ShareAlike, as the game's `README.md` and `LICENSE.txt` say.
Its Tux is the game's own drawing of the Linux mascot, which anyone may
use; nothing shown is a third party's character or logo. The level is
"Like a Leaf in the Wind" by Carsten Wirtz, from the game's second world.
It ran full screen on the stand-in's display with `--renderer opengl`, on
Mesa's software renderer, stopped with Tux in the air while a picture was
taken.
