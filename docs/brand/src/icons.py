# Builds every icon the app ships from the logo geometry in logo.py. See README.md in this folder.
#   icons.py <work dir> <repo dir> --html   writes <work>/icons.html and the SVG sources in docs/brand/logo
#   (rasterize icons.html with shoot.cjs into <work>/iconpng)
#   icons.py <work dir> <repo dir>          assembles desktop/icons and desktop/ui/tetituts.png
import io
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sp, repo = Path(sys.argv[1]), Path(sys.argv[2])
sp.mkdir(parents=True, exist_ok=True)
sys.path.insert(0, str(HERE))
from logo import icon, flat, SQ

XMLNS = 'xmlns="http://www.w3.org/2000/svg"'
standalone = lambda svg: svg.replace("<svg ", f"<svg {XMLNS} ", 1).replace(' aria-hidden="true" style=""', "")
full = standalone(icon(1024, "light", uid="x"))
mark_svg = standalone(flat(1024, "#101A2B"))
mark = lambda color: flat(128, color).split(">", 1)[1].rsplit("</svg>", 1)[0]

def tile(size, uid, stops=("#FFC857", "#F7692F", "#C7301F"), badge="", scale=.94):
    """Small-size icon: below 24 px the glass layers turn to mush, so the tile carries the flat mark."""
    a, b, c = stops
    return (f'<svg {XMLNS} width="{size}" height="{size}" viewBox="0 0 128 128"><defs><linearGradient id="{uid}" x1=".1" y1="0" x2=".9" y2="1">'
            f'<stop offset="0" stop-color="{a}"/><stop offset=".52" stop-color="{b}"/><stop offset="1" stop-color="{c}"/></linearGradient></defs>'
            f'<path d="{SQ}" fill="url(#{uid})"/><g transform="translate(64 64) scale({scale}) translate(-64 -66)">{mark("#fff")}{badge}</g></svg>')

# Tray states: a shape beside the mouse, never a change of hue (brand guide, "In the background").
BADGE = {
    "idle": "",
    "connected": "",
    "controlling": '<circle cx="101.5" cy="92" r="11.5" fill="{c}"/>',
    "paused": '<rect x="91.5" y="78" width="8" height="28" rx="2.5" fill="{c}"/><rect x="103.5" y="78" width="8" height="28" rx="2.5" fill="{c}"/>',
}

def tray_template(state, size):
    """macOS menu bar: black plus alpha, drawn by the system as a template image."""
    return (f'<svg {XMLNS} width="{size}" height="{size}" viewBox="14 16 100 100"><g opacity="{".45" if state == "idle" else "1"}">'
            f'{mark("#000")}{BADGE[state].format(c="#000")}</g></svg>')

def tray_color(state, size):
    """Windows and Linux trays have no template images, so they get the small tile."""
    stops = ("#9AA3B5", "#737C90", "#525A6C") if state == "idle" else ("#FFC857", "#F7692F", "#C7301F")
    return tile(size, f"tray{state}", stops, BADGE[state].format(c="#fff"), scale=.9)

SIZES = [16, 24, 32, 48, 64, 128, 256, 512, 1024]
MAC = 824 / 1024          # macOS icon grid: artwork sits inside a 1024 canvas with a transparent margin

if "--html" in sys.argv:
    def cell(name, svg, size):
        return f'<div id="{name}" style="width:{size}px;height:{size}px;display:grid;place-items:center">{svg}</div>'
    def app(size, uid, scale):
        inner = round(size * scale, 2)
        if size < 32:
            return tile(inner, f"s{uid}")
        # each inline SVG needs its own gradient ids, or later copies resolve to the first one
        return full.replace("ttlx", uid).replace('width="1024" height="1024"', f'width="{inner}" height="{inner}"', 1)
    cells = []
    for s in SIZES:
        cells.append(cell(f"win-{s}", app(s, f"w{s}", 1.0), s))
        cells.append(cell(f"mac-{s}", app(s, f"m{s}", MAC), s))
    for st in BADGE:
        cells.append(cell(f"template-{st}", tray_template(st, 44), 44))
        cells.append(cell(f"color-{st}", tray_color(st, 32), 32))
    (sp / "icons.html").write_text('<body style="margin:0;background:transparent">' + "".join(cells) + "</body>", encoding="utf8")
    logo_dir = repo / "docs" / "brand" / "logo"
    logo_dir.mkdir(parents=True, exist_ok=True)
    (logo_dir / "tetituts-icon.svg").write_text(full, encoding="utf8")
    (logo_dir / "tetituts-icon-small.svg").write_text(tile(1024, "s"), encoding="utf8")
    (logo_dir / "tetituts-mark.svg").write_text(mark_svg, encoding="utf8")
    sys.exit(0)

from PIL import Image

png = lambda name: Image.open(sp / "iconpng" / f"{name}.png").convert("RGBA")
icons = repo / "desktop" / "icons"
png("win-32").save(icons / "32x32.png")
png("win-32").save(icons / "icon.png")
png("win-128").save(icons / "128x128.png")
png("win-256").save(icons / "128x128@2x.png")
png("win-128").save(repo / "desktop" / "ui" / "tetituts.png")

# icon.ico: BMP layers below 256 px and PNG only for 256, which is what Windows resource compilers expect.
def ico_layer(size, fmt):
    buf = io.BytesIO()
    png(f"win-{size}").save(buf, "ICO", sizes=[(size, size)], bitmap_format=fmt)
    d = buf.getvalue()
    w, h, colors, res, _planes, _bpp, n, off = struct.unpack("<BBBBHHII", d[6:22])
    return (w, h, colors, res, 1, 32), d[off:off + n]
layers = [ico_layer(s, "bmp") for s in (16, 24, 32, 48, 64, 128)] + [ico_layer(256, "png")]
head, body = struct.pack("<HHH", 0, 1, len(layers)), b""
for meta, data in layers:
    head += struct.pack("<BBBBHHII", *meta, len(data), 6 + 16 * len(layers) + len(body))
    body += data
(icons / "icon.ico").write_bytes(head + body)

mac = [16, 32, 64, 128, 256, 512, 1024]
png("mac-1024").save(icons / "icon.icns", append_images=[png(f"mac-{s}") for s in mac[:-1]])

(icons / "tray").mkdir(exist_ok=True)
for st in BADGE:
    for kind in ("template", "color"):
        png(f"{kind}-{st}").save(icons / "tray" / f"{kind}-{st}.png")
for f in sorted(p for p in icons.rglob("*") if p.is_file()):
    print(f.relative_to(icons).as_posix(), f.stat().st_size)
