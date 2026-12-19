# Brand sources

Edit the sources here to regenerate the app icons, README images and brand guide.
The desktop bundle and sidebar share the 128×128 icon at `desktop/ui/tetituts.png`.

| File | What it holds |
|---|---|
| `logo.py` | The mark's geometry and its four appearances (light, dark, tinted, clear), plus the flat mark. |
| `guide.py`, `guide.css` | Content and styling of the brand guide. |
| `icons.py` | App icons (PNG, ICO, ICNS), the sidebar icon, the tray icon states, and the SVGs in `docs/brand/logo`. |
| `shoot.cjs` | Drives Chrome to rasterize elements and to print the guide to PDF. |
| `readme.html` | Light and dark README banners using the app icon. |
| `workspace.cjs` | Workspace screenshots of the desktop UI with sample devices from the IPC fixtures. |

## Requirements

- Python 3.10 or newer with Pillow.
- Node.js with `playwright` (or set `PLAYWRIGHT_PATH` to an existing install).
- Chrome or Edge. Set `CHROME_PATH` to use an installed browser instead of Playwright's own.

## Regenerate

Run from the repository root. `WORK` is any scratch folder for intermediate files.
The brand guide commands create the HTML and PDF locally in `docs/brand`.

The README banners use the tracked `tetituts-icon.svg`. The first command below also
generates `tetituts-icon-small.svg` and `tetituts-mark.svg` as local exports in
`docs/brand/logo`. The [original GitHub social preview](https://github.com/rutofui/Tetituts/blob/v0.1.33-alpha/docs/brand/social-preview.png)
is available from the `v0.1.33-alpha` tag.

```sh
WORK=/tmp/tetituts-brand

# Icons: app icon, sidebar icon, tray states, logo SVGs
python docs/brand/src/icons.py "$WORK" . --html
node docs/brand/src/shoot.cjs elements "$WORK/icons.html" "$WORK/iconpng"
python docs/brand/src/icons.py "$WORK" .

# GitHub README
node docs/brand/src/shoot.cjs elements docs/brand/src/readme.html docs/brand
node docs/brand/src/workspace.cjs

# Brand guide: wallpapers first, then the HTML, then the PDF
python docs/brand/src/guide.py "$WORK" . --walls
node docs/brand/src/shoot.cjs elements "$WORK/walls.html" "$WORK"
python docs/brand/src/guide.py "$WORK" .
node docs/brand/src/shoot.cjs pdf "docs/brand/Tetituts Brand Guide.html" "docs/brand/Tetituts Brand Guide.pdf"
```

`shoot.cjs pdf` exits with code 2 and names the page if any page's content no longer fits.

## Where the brand lives in the app

- `desktop/ui/style/base.css` holds the tokens (colors, glass, shadows, wallpaper) and the shell.
- The panel stylesheets beside it only use those tokens.
- `desktop/src/tray.rs` picks the tray icon state (`TrayGlyph`) and embeds `desktop/icons/tray/*.png`.

The guide's glass effect is drawn with a blurred copy of the background rather than
`backdrop-filter`, because Chrome drops `backdrop-filter` when it prints to PDF. The app itself
uses real `backdrop-filter`.
