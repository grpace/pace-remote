# Pictures

The pictures the guides, the README and the website use. Every one is a
real screenshot of the programs, taken on stand-in machines with example
names (`studio`, `server`, `media-pc`, `laptop`, `tablet`, `macbook`): no
real hostname, address, path, disk or account appears in any of them.
`scripts/standin.sh` (docs/development.md, "Trying a Change") makes the
machines; `scripts/standin.sh shot` saves the desktop app's window.

## For the Website and the Stores

Taken for the landing page and the store listings. Not all of them are
used in the docs yet.

The stores' own pictures (a headline, a drawn device, the exact sizes each
store asks for) are made from captures by
[scripts/store-pictures](../../scripts/store-pictures/README.md), which lists
the captures it needs and the scene to stage for each.

| Picture | Size | What it shows |
|---|---|---|
| `app/hero-light.png`, `app/hero-dark.png` | 2560×1311 | The desktop app at 125% with five tabs (three screens, a terminal, files) and studio's 2458×1244 screen filling the tab, one of its pixels to each of the window's, the Session Bar open over it. studio shows the picture desktop: a browser on a trip plan, photos in the file manager and a garden plan in the text editor. Light and dark themes |
| `app/moment-light.png`, `app/moment-dark.png` | 2230×1125 | One moment on three devices, the laptop's part: the desktop app with studio's 2128×1060 screen while a tablet and a phone have it open too. Its twins are `android/tablet-*.png` and `android/session*.png`, all showing 9:41. Light and dark themes |
| `android/tablet-light.png`, `android/tablet-dark.png` | 1600×2560 | The same moment on an Android tablet held upright: studio's screen filling the tab, the Session Bar's pill under it |
| `android/session-light.png`, `android/session.png` (dark) | 1080×2400 | The same moment on an Android phone, with the phone's status bar over the picture and the Session Bar's pill under it |
| `app/tabs-dark.png` | 1400×950 | The dark twin of `app/tabs-light.png`: studio's screen in a tab, the Session Bar open, the same five tabs |
| `app/files-light.png`, `app/files-dark.png` | 1400×950 | A Files tab on studio in the desktop app: its home folder (seven folders, an archive and two text files), with Download and Upload. Light and dark themes |
| `app/terminal-light.png`, `app/terminal-dark.png` | 1400×950 | A Terminal tab on studio in the desktop app: a listing, a small project's Git log and status, and a script that builds its pages. Light and dark themes |
| `app/fleet-roles-light.png`, `app/fleet-roles-dark.png` | 1400×950 | The Fleet page with roles: media-pc is Host Only, the laptop is Admin, the rest are Standard. `standin.sh up --hosts 3`, then `pace role` on the laptop. Light and dark themes |
| `app/add-and-open-first-light.png` | 1400×950 | The Fleet page as the clip `app/add-and-open.webp` begins (server, laptop and tablet, before studio joins), in the light theme; the clip itself is dark |
| `macos/app-light.png`, `macos/app-dark.png` | 2400×1210 | The desktop app's own window on a Mac (a Retina display, so twice the points): studio's 2196×1106 screen filling the tab, a second tab on server, the window's close, minimize and zoom buttons in the app's own top bar. Light and dark themes |
| `apple/ipad-moment-light.png`, `apple/ipad-moment-dark.png` | 1668×2420 | The hero's moment on an 11-inch iPad held upright: studio's screen filling the tab at the same minute as `android/session*.png`, the Session Bar's pill under it. Light and dark themes |
| `windows/app.png`, `windows/app-fleet.png` | 1752×881 | The desktop app's own window on Windows 11, in the light theme: studio's screen in a tab, and the Fleet page, where this device reads Windows Laptop |
| `apple/duo-laptop-screen-light.png`, `apple/duo-laptop-screen-dark.png` | 2007×2853 | The iPhone Duo stood up like a laptop (the simulator's own hinge, half open): studio's picture desktop on a screen the lid's own size (**Extra Screen as Main**), filling the lid's bezel, and the deck below (function row, keys, the session key's lamp, the trackpad). Light and dark themes |
| `apple/duo-laptop-terminal-light.png`, `apple/duo-laptop-terminal-dark.png` | 2007×2853 | The same pose with a terminal on studio above the crease (typed on the deck's keys: a project's Git log and status, and its build) and the deck below |
| `apple/duo-laptop-render-light.webp`, `apple/duo-laptop-render-dark.webp` | 2000×1376 | Not a screenshot: the website's CSS drawing of a folding phone stood up like a little laptop, seen from three quarters, with `apple/duo-laptop-screen-*.png` cut at the crease onto its two halves |
| `apple/duo-laptop-card.png` | 1200×630 | A link preview: the wordmark and "Your phone becomes a little laptop for any computer" beside the dark render |
| `apple/ipad-second-screen-full-light.png`, `apple/ipad-second-screen-full-dark.png` | 2752×2064 | A 13-inch iPad held sideways as studio's added screen (**Extra Screen Beside Monitors**) in full screen, the picture filling the glass: the file manager of photos, dragged across from studio's own monitor |
| `android/laptop-pose-light.png`, `android/laptop-pose.png` (dark) | 2208×1768 | A foldable stood up like a laptop: studio's screen above the crease, the keyboard and trackpad below |
| `android/side-by-side.png` (light), `android/side-by-side-dark.png` | 2560×1600 | An Android tablet held sideways with studio's desktop and a terminal on server side by side |
| `app/game-light.png`, `app/game-dark.png` | 2230×1125 | A game in the desktop app: SuperTux on studio, Tux mid-jump, the Session Bar open over it. Light and dark themes |
| `apple/game-touch-controller.png` | 2868×1320 | An iPhone 18 Pro Max (6.9", the App Store's largest phone size) held sideways, playing SuperTux on studio with the Touch Controller over the picture |
| `android/game-touch-controller.png` | 2400×1080 | An Android phone (the emulator's 1080×2400 phone) held sideways, playing SuperTux on studio with the Touch Controller over the picture; the Session Bar's pill has rested out of sight |
| `apple/ipad-side-by-side-dark.png` | 834×1210 | The dark twin of `apple/ipad-side-by-side-light.png`: studio's desktop and server's terminal side by side on an 11-inch iPad |
| `apple/ipad-mac-added-screen.png` | 2420×1668 | An 11-inch iPad held sideways opening a Mac (`macbook`) with **Use as a Second Screen**: the tab says Added Screen, and the screen the Mac made for the iPad shows a TextEdit note full screen |
| `apple/ipad-added-screen-light.png` | 2420×1668 | Its light twin, on a Linux computer: an 11-inch iPad held sideways as studio's added screen (**Extra Screen as Main**, a screen the iPad's size), the tab saying Added Screen and a note in the text editor filling it |

How they were taken:

- **studio's screen** in every picture that shows it is the picture desktop
  (`scripts/picture-desktop.sh`, docs/development.md, "A Desktop for
  Pictures"): Xfce in a container with no network, made-up files and drawn
  photos, sized to the tab or the device it is shown on. The README's clip
  (`app/add-and-open.webp`) was recorded with `scripts/picture-clip.py`:
  studio joins with a code typed into Add, opens in a tab, and a line is
  typed into its text editor.

- **The desktop app** ran on a throwaway X display at scale 1.25. For the
  hero, moment and game pictures the window was sized so the picture area
  is exactly the size of studio's screen (2458×1244 for the hero, on a
  display given a mode that large, since a host never sends more pixels
  than the viewer's screen has; 2128×1060 for the others). The terminal
  ran real commands in an example project in studio's home folder, which
  holds the same made-up files the picture desktop shows.
- **One moment on three devices** (`app/moment-*`, `android/tablet-*`,
  `android/session*`): the app, a tablet emulator and a phone emulator
  had studio's screen open, and all three show the same time, 9:41
  (the desktop picture was retaken later, after the app's tab layout changed). The desktop's clock was given this machine's time zone
  (`PICTURE_DESKTOP_TZ`), and the emulators' status bars their demo mode
  with the clock set to the minute, so all three read the same time. A
  phone hides its status bar during a session: a swipe down from the top
  shows it for a moment, which also brings the pill back. The delays the
  emulators show (about 110 to 120 ms) are their software decoders', not
  a phone's.
- **The phones and tablets** were the iOS simulators, in a throwaway fleet
  made with the `pace` command, against stand-in hosts on Linux reached
  over loopback. The iPhone's controller passed into a host whose
  `/dev/uinput` was a stand-in, so no virtual controller reached a real
  machine.
- **The Android phone, tablet and foldable** were Android 15 emulators on this machine's GPU, joined to
  the stand-in fleet as viewing devices. A host on the software encoder
  sends H.264, which the emulator cannot decode, so every host an
  emulator opened used the GPU encoder. studio's screen was 1280×720 for
  the game, so the emulator, which decodes on the CPU, kept up, and its
  controller passed into a host whose `/dev/uinput` was a stand-in.
- **The app on Windows** ran in a Windows 11 virtual machine with no
  Tailscale and no fleet of its own: a copy of the stand-in laptop's data
  folder, and a `--demo-tailnet` file that names each stand-in host's
  address as this machine's loopback, which the virtual machine reaches.
  Only the app's window was kept from the capture.
- **The Mac** ran a host from a throwaway data folder with the clipboard
  and SSH off, listening on loopback, opened as a second screen. Only the
  screen it made for the iPad was ever sent; a full-screen app hides the
  menu bar, which would show the Mac's own apps.

## The Game

The game is **SuperTux** 0.6.3 (<https://www.supertux.org>), run only as
content on a stand-in host: nothing of it is in Pace Remote. Its code is
under the GNU GPL 3.0 or later and most of its art under Creative Commons
Attribution-ShareAlike, as the game's `README.md` and `LICENSE.txt` say.
Its Tux is the game's own drawing of the Linux mascot, which anyone may
use; nothing shown is a third party's character or logo. The level is
"Like a Leaf in the Wind" by Carsten Wirtz, from the game's second world.
It ran full screen on the stand-in's display with `--renderer opengl`, on
Mesa's software renderer.
