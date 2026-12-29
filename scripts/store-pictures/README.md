# Store Pictures

Makes the pictures a store listing shows, from captures of the apps: a
headline on each, the capture in a drawn device, and one made-up evening
coast running behind the whole set.

```sh
scripts/store-pictures/build.py            # every set, into target/store-pictures/
scripts/store-pictures/build.py --list     # the captures to take, and which exist
scripts/store-pictures/build.py --final    # refuse a missing or stand-in capture
```

Each set comes out as `target/store-pictures/<set>/NN-name.png` at the
store's exact size, with `alt-text.md` beside them (Google Play asks for
alt text) and a contact sheet, `target/store-pictures/<set>.png`, which
also shows the first three pictures at the size of a search result. It
needs Chromium and Pillow (`python3-pillow`).

| File | What it holds |
|---|---|
| [sets.json](sets.json) | Everything a person decides: each capture (device, size, theme, the scene to stage), each set's size, and each panel's words and where its captures sit |
| [build.py](build.py) | Lays a set out as one wide strip, renders it with headless Chromium and cuts it into panels |
| [landscape.py](landscape.py) | Draws the coast as one SVG the width of the set, so the land runs on from panel to panel |
| [panel.css](panel.css) | The type, the drawn device and the plain screen |
| [captures/](captures/) | The real captures, named as `sets.json` names them |

## The Sets

| Set | Size | Why that size |
|---|---|---|
| `app-store-iphone` | 1320×2868 | The largest iPhone size; App Store Connect scales it down for the others |
| `app-store-ipad` | 2752×2064 | The 13-inch iPad, required for an app that runs on iPad |
| `google-play-phone` | 1440×2560 | 9:16, over the 1080 a listing needs to be promoted |
| `google-play-tablet-7`, `google-play-tablet-10` | 1920×1080, 2560×1440 | 16:9, the shape Google Play asks of large screens |
| `google-play-feature` | 1024×500 | The feature graphic |

The Mac app is not in the Mac App Store, so it has no set.

## Taking the Captures

`build.py --list` prints every capture with its device, size, theme and
scene. Take each at exactly that size and save it as
`captures/<name>.png`; nothing else changes. Every picture shows made-up
content only: the stand-in fleet (`scripts/standin.sh`) and the picture
desktop (`scripts/picture-desktop.sh`), as
[docs/images/README.md](../../docs/images/README.md) describes.

Until a capture exists, the build uses its `standin` in `sets.json` (a
capture already in `docs/images`), then a file of the same name under
`--standins` (default `target/store-pictures/standins/`), and otherwise
draws a labeled blank. It ends by listing what is not real yet.

## What the Stores Ask

Checked on the stores' own pages; check again before a submission.

- **App Store** ([screenshot specifications](https://developer.apple.com/help/app-store-connect/reference/app-information/screenshot-specifications),
  [App Review Guidelines](https://developer.apple.com/app-store/review/guidelines/) 2.3):
  one to ten pictures a device size, JPEG or PNG with no alpha channel.
  A picture shows the app in use and may carry words and overlays
  (2.3.3). It names and shows no other phone system or store (2.3.10),
  so these sets say neither, and their Fleet captures list no such
  device. Apple's [marketing guidelines](https://developer.apple.com/app-store/marketing/guidelines/)
  allow a drawn generic device only without what is unique to an Apple
  product (sensor housing, buttons, switches): the drawn devices here
  have none.
- **Google Play** ([preview assets](https://support.google.com/googleplay/android-developer/answer/9866151)):
  two to eight pictures a device type, JPEG or 24-bit PNG with no alpha;
  four or more of at least 1080 wide to be promoted. It asks for the
  app's own screens, taglines over no more than a fifth of the picture,
  and no device imagery, call to action, price, ranking or "Best",
  "New" and the like. So the Play sets set `"frames": false`: each
  capture is a plain screen with no device around it.

## Changing a Set

A panel in `sets.json` has its `headline` (one or two lines, sixteen
characters a line on a phone), a `note`, `alt`, and its `shots`. A shot
names a capture, its `kind` (`phone`, `tablet` or `computer`), its width
`w` and its center `x` in panel widths, and its `top` or `bottom` as a
share of the height. A shot with `"span": 2` lies across the next panel
too. `land` places the sea's line, the sun and the lighthouse. A set
with `like` is another set at its own size with its own captures.
