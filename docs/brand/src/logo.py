# Tetituts mark: a keyboard key (tuts) resting on a mouse (tetikus), together a letter T, in layered glass.
import math

def squircle(size=128, n=5.0, steps=120):
    c = size / 2
    pts = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        ct, st = math.cos(t), math.sin(t)
        x = c + c * (abs(ct) ** (2 / n)) * (1 if ct >= 0 else -1)
        y = c + c * (abs(st) ** (2 / n)) * (1 if st >= 0 else -1)
        pts.append(f"{x:.2f} {y:.2f}")
    return "M" + "L".join(pts) + "Z"

SQ = squircle()

# geometry on a 128 grid
KEY = dict(x=20, y=24, w=88, h=36, r=12)          # the key: wide, on top
FACE = dict(x=28, y=30, w=72, h=22, r=8)        # its pressed face
MOUSE = dict(x=44, y=44, w=40, h=64, r=20)        # the mouse: a capsule, hanging below
WHEEL = dict(x=62, y=68, w=4, h=12, r=2)      # scroll wheel

def rr(d, dx=0, dy=0, grow=0):
    return (f'x="{d["x"] + dx - grow}" y="{d["y"] + dy - grow}" width="{d["w"] + 2 * grow}" '
            f'height="{d["h"] + 2 * grow}" rx="{d["r"] + grow}"')

THEMES = {
    # tile gradient stops, shadow tint, glass tint, wheel colour
    "light": dict(tile=("#FFC857", "#F7692F", "#C7301F"), shade="#7A1206", glass="#FFFFFF", wheel="#D8431F", glow=.42),
    "dark": dict(tile=("#2A3550", "#131C30", "#070B14"), shade="#000000", glass="#FFB86B", wheel="#0B1220", glow=.16),
    "tinted": dict(tile=("#3A3F4A", "#20242C", "#101216"), shade="#000000", glass="#FF8A4C", wheel="#14171C", glow=.12),
    "clear": dict(tile=("#FFFFFF", "#F2F4F8", "#DDE2EA"), shade="#4A5670", glass="#FFFFFF", wheel="#9AA6BA", glow=.5),
}

def icon(size, theme="light", uid="a", tile=True, style="", parts=("tile", "mouse", "key")):
    t = THEMES[theme]
    p = f"tt{theme[0]}{uid}"
    a, b, c = t["tile"]
    g = t["glass"]
    clear = theme == "clear"
    k1, k2 = (.70, .40) if not clear else (.95, .55)
    m1, m2 = (.86, .56) if not clear else (1, .7)
    stroke_hi = "#FFFFFF" if theme in ("light", "clear") else g
    defs = f'''<defs>
<linearGradient id="{p}t" x1="0.1" y1="0" x2="0.9" y2="1"><stop offset="0" stop-color="{a}"/><stop offset=".52" stop-color="{b}"/><stop offset="1" stop-color="{c}"/></linearGradient>
<radialGradient id="{p}g" cx=".28" cy=".16" r=".8"><stop offset="0" stop-color="#fff" stop-opacity="{t["glow"]}"/><stop offset=".6" stop-color="#fff" stop-opacity="0"/></radialGradient>
<linearGradient id="{p}r" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="{.75 if theme in ("light", "clear") else .28}"/><stop offset=".5" stop-color="#fff" stop-opacity=".06"/><stop offset="1" stop-color="#000" stop-opacity="{.18 if not clear else .10}"/></linearGradient>
<linearGradient id="{p}k" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{g}" stop-opacity="{k1}"/><stop offset="1" stop-color="{g}" stop-opacity="{k2}"/></linearGradient>
<linearGradient id="{p}m" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{g}" stop-opacity="{m1}"/><stop offset="1" stop-color="{g}" stop-opacity="{m2}"/></linearGradient>
<linearGradient id="{p}s" x1="0" y1="0" x2="0.6" y2="1"><stop offset="0" stop-color="{stroke_hi}" stop-opacity=".98"/><stop offset=".55" stop-color="{stroke_hi}" stop-opacity=".25"/><stop offset="1" stop-color="{stroke_hi}" stop-opacity=".6"/></linearGradient>
<clipPath id="{p}c"><path d="{SQ}"/></clipPath>
</defs>'''
    tile_svg = (f'<path d="{SQ}" fill="url(#{p}t)"/><path d="{SQ}" fill="url(#{p}g)"/>'
                f'<path d="{SQ}" fill="none" stroke="url(#{p}r)" stroke-width="2.4" clip-path="url(#{p}c)"/>') if tile and "tile" in parts else ""
    sh = t["shade"]
    so = (.20, .13, .08) if not clear else (.14, .09, .05)
    LEV = ((2.5, 0, so[0]), (5, 1.2, so[1]), (8, 2.6, so[2]))
    body = ""
    if "mouse" in parts:
        body += "".join(f'<rect {rr(MOUSE, 0, dy, gr)} fill="{sh}" opacity="{o}"/>' for dy, gr, o in LEV)
        body += (f'<rect {rr(MOUSE)} fill="url(#{p}m)"/><rect {rr(MOUSE, grow=-.6)} fill="none" stroke="url(#{p}s)" stroke-width="1.3"/>'
                 f'<rect {rr(WHEEL)} fill="{t["wheel"]}" opacity=".9"/>')
    if "key" in parts:
        body += "".join(f'<rect {rr(KEY, 0, dy, gr)} fill="{sh}" opacity="{o * .8}"/>' for dy, gr, o in LEV)
        body += (f'<rect {rr(KEY)} fill="url(#{p}k)"/><rect {rr(KEY, grow=-.6)} fill="none" stroke="url(#{p}s)" stroke-width="1.3"/>'
                 f'<rect {rr(FACE)} fill="{g}" opacity="{.30 if not clear else .55}"/><rect {rr(FACE, grow=-.5)} fill="none" stroke="{stroke_hi}" stroke-opacity=".7" stroke-width="1"/>'
                 f'<path d="M{KEY["x"] + 15} {KEY["y"] + 2.6}h{KEY["w"] - 30}" stroke="#fff" stroke-opacity=".85" stroke-width="1.4" stroke-linecap="round" fill="none"/>')
    return (f'<svg width="{size}" height="{size}" viewBox="0 0 128 128" aria-hidden="true" style="{style}">'
            f'{defs}{tile_svg}{body}</svg>')

def flat(size, color="currentColor", style=""):
    """One-colour mark for the tray, favicons and print. The wheel and the key face are cut out."""
    d = (f'M{KEY["x"] + KEY["r"]} {KEY["y"]}h{KEY["w"] - 2 * KEY["r"]}a{KEY["r"]} {KEY["r"]} 0 0 1 {KEY["r"]} {KEY["r"]}'
         f'v{KEY["h"] - 2 * KEY["r"]}a{KEY["r"]} {KEY["r"]} 0 0 1 -{KEY["r"]} {KEY["r"]}'
         f'H{MOUSE["x"] + MOUSE["w"]}V{MOUSE["y"] + MOUSE["h"] - MOUSE["r"]}a{MOUSE["r"]} {MOUSE["r"]} 0 0 1 -{MOUSE["w"]} 0'
         f'V{KEY["y"] + KEY["h"]}H{KEY["x"] + KEY["r"]}a{KEY["r"]} {KEY["r"]} 0 0 1 -{KEY["r"]} -{KEY["r"]}'
         f'v-{KEY["h"] - 2 * KEY["r"]}a{KEY["r"]} {KEY["r"]} 0 0 1 {KEY["r"]} -{KEY["r"]}z')
    w = WHEEL
    hole = (f'M{w["x"] + w["r"]} {w["y"]}a{w["r"]} {w["r"]} 0 0 1 {w["r"]} {w["r"]}v{w["h"] - 2 * w["r"]}'
            f'a{w["r"]} {w["r"]} 0 0 1 -{2 * w["r"]} 0v-{w["h"] - 2 * w["r"]}a{w["r"]} {w["r"]} 0 0 1 {w["r"]} -{w["r"]}z')
    return (f'<svg width="{size}" height="{size}" viewBox="14 16 100 100" aria-hidden="true" style="{style}">'
            f'<path fill="{color}" fill-rule="evenodd" d="{d}{hole}"/></svg>')

if __name__ == "__main__":
    import sys
    from pathlib import Path
    rows = ""
    for bg in ("#EEF1F6", "#0B1422"):
        cells = "".join(icon(s, th, f"{th}{s}{bg[1]}") for th in THEMES for s in (200, 64, 32))
        cells += flat(120, "#F7692F") + flat(32, "#888") + flat(16, "#888")
        rows += f'<div style="background:{bg};padding:30px;display:flex;gap:22px;align-items:center;flex-wrap:wrap">{cells}</div>'
    Path(sys.argv[1]).write_text(f'<body style="margin:0">{rows}</body>', encoding="utf8")
