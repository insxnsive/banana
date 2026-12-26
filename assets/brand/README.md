# Banana logo pack

This repo keeps the SVG logos, the SVG and PNG app icons and the Windows `.ico` files.
`tools/macos/package.sh` makes the macOS `.icns` from the PNG app icons. The Linux hicolor icons,
web favicons and PNG logo exports from the designer's full pack are not checked in; add them when
packaging for those targets.

The Waveform mark: a banana drawn as equalizer bars.

## Three cuts, one logo

| Cut    | Use it at        | What changes                     |
|--------|------------------|----------------------------------|
| full   | 64 px and up     | Nine bars plus the stem          |
| medium | 33 to 63 px      | Seven wider bars, no stem        |
| small  | 32 px and below  | Five chunky bars, no stem        |

The app icon files already pick the right cut for each size.

## Colors

| Name   | Hex       | Used for                          |
|--------|-----------|-----------------------------------|
| Banana | `#FFD23F` | Bars, main icon tile              |
| Ink    | `#1A1813` | Bars on the yellow tile, dark tile |
| Cream  | `#FFF4D2` | Stem on dark backgrounds          |

Yellow is too light to read on white. On light backgrounds use the black mark, the badge, or the app icon.

## What's inside

- `logo/svg/` and `logo/png/<cut>/`: the mark on a transparent background in
  - `yellow`: original colors, for dark backgrounds
  - `white`: one color, for dark backgrounds and photos
  - `black`: one color, for light backgrounds
  - `badge` (SVG only): yellow mark on the ink tile, works anywhere
  - PNGs come 256, 512, 1024 and 2048 px wide.
- `app-icons/png/yellow` and `app-icons/png/dark`: square icons from 16 to 1024 px. Yellow is the main icon, dark is an alternative for dark themes.
- `app-icons/png/yellow/icon-yellow-small-square-256.png`: the small cut at 256 px, with square corners. Released builds use it as Discord's corner picture, so it stays. Made from `app-icons/svg/icon-yellow-small.svg` without the rounded corners.
- `app-icons/png/dark/icon-dark-discord-small-256.png`: Discord's corner picture, the yellow wave on the ink background, small enough that Discord's circle clips no bar. Made from `app-icons/svg/icon-dark-discord-small.svg`.
- `app-icons/png/dark/icon-dark-discord-cover-512.png`: Discord's large picture for a song without a cover, the same wave at the size of the card preview's tile. Made from `app-icons/svg/icon-dark-discord-cover.svg`.
- `app-icons/windows/icon-*.ico`: 16 to 256 px in one file. `icon-yellow.ico` uses the small cut up to 48 px, because the taskbar
  draws it at 24 to 48 px, depending on the screen's scaling.
- `app-icons/macos/icon-*.icns`: uses Apple's padded icon layout (the tile sits inside a margin).
- `app-icons/linux/hicolor/`: drop into `/usr/share/icons/hicolor/` or your package's icon folder, named `banana`.
- `web/`: `favicon.ico`, `favicon.svg`, `favicon-32.png`, `apple-touch-icon.png` (180 px, square, iOS rounds it), `icon-192.png`, `icon-512.png`.

## If you use Tauri

`cargo tauri icon app-icons/png/yellow/icon-yellow-1024.png` builds its icon set from the 1024 px file. That uses one cut for every size, so for the sharpest small sizes, swap in the `.ico`, `.icns` and small PNGs from this pack afterwards.
