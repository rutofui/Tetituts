# Builds docs/brand/Tetituts Brand Guide.html (self-contained). See README.md in this folder.
# Usage: guide.py <work dir> <repo dir> [--walls]
import base64, io, math, re, sys
from html import escape
from pathlib import Path

HERE = Path(__file__).resolve().parent
sp, repo = Path(sys.argv[1]), Path(sys.argv[2])       # sp = work dir for intermediate files
sp.mkdir(parents=True, exist_ok=True)
sys.path.insert(0, str(HERE))
from logo import icon as _icon, flat, KEY, MOUSE, FACE, WHEEL, SQ

out = repo / "docs" / "brand"
out.mkdir(parents=True, exist_ok=True)
VERSION, DATE = "3.0", "December 2026"

# ---------------------------------------------------------------- wallpapers (pure CSS gradients, so they stay vector in the PDF)
WALL = {
    "fog": ("#F4F5F9", [(.02, -.05, .62, "255,196,140", .50), (1.0, 1.05, .62, "140,172,245", .42), (.95, -.10, .40, "255,160,120", .22)]),
    "dawn": ("#FBEDE6", [(.85, .05, .60, "255,170,190", .70), (.10, .15, .55, "255,214,150", .80), (.50, 1.15, .75, "120,160,240", .75), (.50, .50, .30, "255,255,255", .50)]),
    "hour": ("#FCDDC4", [(.14, .10, .60, "255,206,100", .95), (.88, .14, .55, "247,105,47", .90), (.62, 1.10, .75, "47,107,224", .92), (.02, 1.0, .55, "132,96,210", .60), (.50, .52, .30, "255,244,230", .55)]),
    "dusk": ("#1B2140", [(.85, .10, .60, "247,105,47", .85), (.15, .05, .50, "255,190,90", .45), (.20, 1.0, .70, "47,90,210", .80), (.60, .60, .35, "150,70,150", .40)]),
    "night": ("#0A1120", [(.85, .08, .55, "247,105,47", .50), (.12, .95, .65, "38,84,200", .58), (.45, .30, .40, "140,70,150", .26), (.20, .05, .35, "255,190,90", .14)]),
}

def wall(kind, w, h, dx=0, dy=0):
    return f"background:var(--w-{kind}) {-dx}px {-dy}px/{w}px {h}px no-repeat"

def wall_css(kind, w, h, dx=0, dy=0):
    base, blobs = WALL[kind]
    m = max(w, h)
    layers = [f"radial-gradient(circle {r * m:.0f}px at {x * w - dx:.0f}px {y * h - dy:.0f}px,rgba({c},{a}) 0%,rgba({c},0) 100%)"
              for x, y, r, c, a in blobs]
    return "background:" + ",".join(layers) + f",{base}"

PAGE_WALL = {k: wall(k, 1200, 750) for k in WALL}

if "--walls" in sys.argv:        # step 1: write the gradients as a page, to be screenshotted into images
    (sp / "walls.html").write_text('<body style="margin:0">' + "".join(
        f'<div id="wall-{k}" style="width:1200px;height:750px;{wall_css(k, 1200, 750)}"></div>' for k in WALL) + "</body>", encoding="utf8")
    sys.exit(0)
from PIL import Image
def wall_uri(kind):
    buf = io.BytesIO()
    Image.open(sp / f"wall-{kind}.png").convert("RGB").resize((900, 562), Image.LANCZOS).save(buf, "JPEG", quality=93, subsampling=0)
    return "data:image/jpeg;base64," + base64.b64encode(buf.getvalue()).decode()

class Scene:
    """A block of wallpaper. Glass over sharp content re-draws that content blurred behind itself,
    because backdrop-filter does not survive PDF export."""
    def __init__(s, w, h, kind="hour", decor=""):
        s.w, s.h, s.kind, s.decor = w, h, kind, decor
    def frost(s, x, y, blur=18, pad=50):
        return (f'<i class="frost" style="inset:-{pad}px;filter:blur({blur}px) saturate(1.5)"><b style="left:{pad - x}px;top:{pad - y}px;'
                f'width:{s.w}px;height:{s.h}px;{wall(s.kind, s.w, s.h)}">{s.decor}</b></i>')
    def div(s, inner, style=""):
        return (f'<div class="scene" style="width:{s.w}px;height:{s.h}px;{wall(s.kind, s.w, s.h)};{style}">'
                f'{s.decor}{inner}</div>')

# ---------------------------------------------------------------- marks + icons
_n = [0]
def icon(size, theme="light", **kw):
    _n[0] += 1
    return _icon(size, theme, uid=str(_n[0]), **kw)

def lockup(size, theme="light", word="Tetituts", style=""):
    return (f'<span class="lock" style="gap:{size * .30:.1f}px;font-size:{size * .64:.1f}px;{style}">'
            f'{icon(size, theme)}<span>{word}</span></span>')

def stacked(size, theme="light"):
    return f'<span class="stack" style="gap:{size * .16:.0f}px;font-size:{size * .40:.1f}px">{icon(size, theme)}<span>Tetituts</span></span>'

ICONS = {
    "pc": '<rect x="3" y="4" width="18" height="12" rx="2.5"/><path d="M9 20h6M12 16v4"/>',
    "mouse": '<rect x="7" y="3" width="10" height="18" rx="5"/><path d="M12 7v3"/>',
    "keyboard": '<rect x="2" y="6" width="20" height="12" rx="3"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7.5 14h9"/>',
    "pair": '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
    "network": '<path d="M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0M8.5 16a5 5 0 0 1 7 0M12 19.5h.01"/>',
    "layout": '<rect x="2.5" y="5" width="8.5" height="6.5" rx="2"/><rect x="13" y="5" width="8.5" height="6.5" rx="2"/><rect x="7.75" y="13.5" width="8.5" height="6.5" rx="2"/>',
    "file": '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>',
    "broadcast": '<circle cx="12" cy="12" r="2"/><path d="M7.8 7.8a6 6 0 0 0 0 8.4M16.2 7.8a6 6 0 0 1 0 8.4M4.9 4.9a10 10 0 0 0 0 14.2M19.1 4.9a10 10 0 0 1 0 14.2"/>',
    "shield": '<path d="M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z"/><path d="M9 12l2 2 4-4"/>',
    "settings": '<path d="M4 7h8M18 7h2M4 17h2M12 17h8"/><circle cx="15" cy="7" r="2.5"/><circle cx="9" cy="17" r="2.5"/>',
    "pause": '<rect x="6.5" y="5" width="4" height="14" rx="1.5"/><rect x="13.5" y="5" width="4" height="14" rx="1.5"/>',
    "return": '<path d="M9 14L5 10l4-4"/><path d="M5 10h9a5 5 0 0 1 0 10h-3"/>',
    "feather": '<path d="M20 4c-7 0-12 4-12 11v1M4 20l4-4M8 16h5c4 0 7-4 7-12M11 13l5-5"/>',
    "bolt": '<path d="M13 2L4.5 13.5H12L11 22l8.5-11.5H12z"/>',
    "hand": '<path d="M4 12l5 5L20 6"/>',
    "plug": '<path d="M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4"/>',
    "moon": '<path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z"/>',
    "window": '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M3 9h18M7 6.5h.01M10 6.5h.01"/>',
}

def ic(name, size=24, sw=1.75):
    return (f'<svg width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" '
            f'stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{ICONS[name]}</svg>')

TICK = '<svg width="11" height="11" viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 6.4l2.3 2.3 4.7-5.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/></svg>'
CROSS = '<svg width="9" height="9" viewBox="0 0 10 10" aria-hidden="true"><path d="M2 2l6 6M8 2l-6 6" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>'
X = f'<i class="x">{CROSS}</i>'

# ---------------------------------------------------------------- helpers
label = lambda t, style="": f'<p class="h4" style="{style}">{t}</p>'
item = lambda t, b: f'<div class="item"><h3>{t}</h3><p>{b}</p></div>'
bul = lambda items, cls="": f'<ul class="bul {cls}">' + "".join(f"<li>{i}</li>" for i in items) + "</ul>"
G = lambda inner, cls="pad", style="": f'<div class="g {cls}" style="{style}">{inner}</div>'
head = lambda eyebrow, title, lead="": (f'<p class="eyebrow">{eyebrow}</p><h2>{title}</h2>' +
                                        (f'<p class="lead">{lead}</p>' if lead else ""))

def lum(hx):
    c = [int(hx[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    c = [v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4 for v in c]
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]

def ratio(a, b):
    la, lb = sorted((lum(a), lum(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)

rgb = lambda hx: " ".join(str(int(hx[i:i + 2], 16)) for i in (1, 3, 5))
TAG = 'One mouse and keyboard.<br>From PC to PC.'

pages = []
def add(group, title, body, kind="fog", chrome=True):
    pages.append(dict(group=group, title=title, body=body, kind=kind, chrome=chrome))

# ================================================================ 01 cover
cover = f'''<div class="g thick abs" style="left:64px;top:118px;width:540px;height:514px;padding:40px 44px;border-radius:36px">
{lockup(40)}<h1 style="max-width:340px">Brand&nbsp;&#8203;guide</h1>
<p class="sub">How Tetituts looks, sounds and behaves. For everyone who designs, builds or writes about it.</p>
<div class="meta"><span>Version {VERSION}</span><span>{DATE}</span></div></div>
<div class="shadow-e" style="left:760px;top:498px;width:320px;height:70px"></div>
<div class="abs" style="left:748px;top:150px">{icon(344)}</div>
<div class="g thin pill abs" style="left:734px;top:608px;width:372px;height:50px;display:grid;place-items:center;font-family:var(--display);font-size:17px;font-weight:600;letter-spacing:-.01em">One mouse and keyboard. From PC to PC.</div>'''
add("", "Cover", f'<div class="cover">{cover}</div>', kind="hour", chrome=False)

# ================================================================ 02 contents
add("", "Contents", "[[toc]]")

# ================================================================ 03 the idea
def tile(x, y, w, h, fill="#fff", op=.72):
    return (f'<rect x="{x}" y="{y + 3}" width="{w}" height="{h}" rx="12" fill="#101a2b" opacity=".07"/>'
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="12" fill="{fill}" fill-opacity="{op}" stroke="#fff" stroke-width="1.5"/>')
pcs = [("Studio PC", 6), ("Work laptop", 62), ("Media PC", 118)]
desk = f'''<svg viewBox="0 0 1036 170" width="1036" height="170" role="img" aria-label="A mouse and keyboard connect to Desk PC. Desk PC links to Studio PC, Work laptop and Media PC.">
<defs><linearGradient id="dsk" x1="0" y1="0" x2="0.6" y2="1"><stop offset="0" stop-color="#FFA35C"/><stop offset="1" stop-color="#F0591F"/></linearGradient></defs>
{tile(0, 34, 206, 92)}
<g fill="none" stroke="#101a2b" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
<rect x="22" y="60" width="104" height="40" rx="9"/><path d="M38 73h5m8 0h5m8 0h5m8 0h5m8 0h5m8 0h6M40 87h9m9 0h34m9 0h9"/>
<rect x="144" y="52" width="30" height="56" rx="15"/><path d="M159 62v10"/></g>
<path d="M214 80H380" fill="none" stroke="#F7692F" stroke-width="3" stroke-linecap="round" stroke-dasharray="1 9"/>
<rect x="392" y="29" width="178" height="108" rx="16" fill="#8f2a05" opacity=".14"/>
<rect x="392" y="24" width="178" height="108" rx="16" fill="url(#dsk)" stroke="#fff" stroke-opacity=".7" stroke-width="1.5"/>
<path d="M410 30h142" stroke="#fff" stroke-opacity=".6" stroke-width="1.5" stroke-linecap="round"/>
<g fill="none" stroke="#2F6BE0" stroke-width="3" stroke-linecap="round"><path d="M578 78H700"/><path d="M668 78V44q0-16 16-16h16M668 78v34q0 16 16 16h16"/></g>
<circle cx="668" cy="78" r="5.5" fill="#2F6BE0"/>
{"".join(tile(708, y, 96, 46) for _, y in pcs)}
<g fill="none" stroke="#101a2b" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{"".join(f'<rect x="743" y="{y + 11}" width="26" height="17" rx="3"/><path d="M756 {y + 28}v5m-6 0h12"/>' for _, y in pcs)}</g>
<g font-family="Segoe UI Variable Text,Segoe UI,sans-serif" fill="#101a2b">
<g font-size="15" font-weight="650"><text x="481" y="74" text-anchor="middle">Desk PC</text>{"".join(f'<text x="822" y="{y + 22}">{n}</text>' for n, y in pcs)}</g>
<g font-size="12.5"><text x="481" y="94" text-anchor="middle" fill="#3b1503">Your input lives here</text>
<g fill="#56607a"><text x="103" y="150" text-anchor="middle">One mouse, one keyboard</text><text x="481" y="158" text-anchor="middle">The PC they are connected to</text>{"".join(f'<text x="822" y="{y + 39}">Controlled from Desk PC</text>' for _, y in pcs)}</g>
<text x="297" y="68" text-anchor="middle" fill="#C2410C" font-weight="650">Connected as usual</text><text x="580" y="66" fill="#1D4FB0" font-weight="650">Tetituts link</text></g></g></svg>'''
fact = lambda i, t, b: G(f'<div class="fact"><div class="ic">{ic(i, 20)}</div><h3 style="margin-bottom:5px">{t}</h3><p class="body" style="font-size:14.5px">{b}</p></div>', "pad thin", "padding:20px 22px")
add("Foundation", "The idea", head("Foundation", "One mouse and keyboard. Every PC.",
    "A conventional mouse and keyboard connect to one PC only. Tetituts connects that PC to your other PCs and carries your input across, so one pair controls them all.") +
    G(desk, "pad", "margin-top:20px;padding:20px 26px 14px") + f'''
<div class="grid c3" style="margin-top:18px">
{fact("plug", "Nothing new to buy", "Keep the mouse and keyboard you have. They stay connected to one PC, exactly as they are today.")}
{fact("moon", "Runs in the background", "Once your PCs are connected, Tetituts stays out of sight. There is no window to keep open.")}
{fact("window", "One window to set it up", "Connections are configured in a single window that is pleasant to look at and quick to finish.")}
</div>''')

# ================================================================ 04 the name
add("Foundation", "The name", head("Foundation", "Two words, one name") + f'''
<div class="row" style="gap:40px;margin-top:10px;align-items:stretch">
<div style="flex:1;padding-top:6px">
<p class="words" style="font-size:92px"><b>Teti</b>kus</p>
<p class="cap" style="font-size:14px;margin:10px 0 22px">Indonesian for <i>mouse</i></p>
<p class="words" style="font-size:92px">Papan&nbsp;<b>tuts</b></p>
<p class="cap" style="font-size:14px;margin:16px 0 30px">Indonesian for <i>keyboard</i>. A <i>tuts</i> is a single key.</p>
<p class="words" style="font-size:156px;letter-spacing:-.055em"><span class="res">Tetituts</span></p>
</div>
<div style="width:404px;display:grid;gap:16px;align-content:start">
{G(f"""<p class="body">The name joins the mouse and the keyboard into one word, the same way the app joins them to every PC on the desk.</p>
<dl class="kv" style="margin-top:14px"><dt>Say it</dt><dd>teh-TEE-toots</dd><dt>Write it</dt><dd>Tetituts. One word, one capital T.</dd><dt>Never</dt><dd>TetiTuts, Teti Tuts, tetituts, TT</dd></dl>""")}
{G(f"""<div class="row" style="gap:18px;align-items:center">{icon(92)}<div><h3 style="margin-bottom:5px">The mark says it again</h3>
<p class="body" style="font-size:14px;line-height:1.45">A key resting on a mouse. Together they draw the first letter of the name.</p></div></div>""", "pad thin", "padding:20px 22px")}
</div></div>''')

# ================================================================ 05 values
def value(icn, name, definition, product, design, words, test):
    return G(f'<div class="value"><div class="fact"><div class="ic">{ic(icn, 20)}</div></div><h3>{name}</h3><p class="def">{definition}</p>'
             f'<dl><div><dt>In the product</dt><dd>{product}</dd></div><div><dt>In design</dt><dd>{design}</dd></div>'
             f'<div><dt>In words</dt><dd>{words}</dd></div></dl><p class="test">{test}</p></div>', "pad", "padding:22px 24px 20px")
add("Foundation", "Values", head("Foundation", "Easy, lightweight, fast",
    "Three values decide every question about the product, the interface and the words.") + f'''
<div class="grid c3" style="margin-top:20px;gap:18px">
{value("hand", "Easy", "Setup reads like a sentence, and nothing needs a manual.",
       "Pair two PCs by checking that a 6-digit code matches on both screens.",
       "One primary action per view. PCs carry the names their owners gave them.",
       "“Pair with Studio PC” says exactly which computer is being connected.",
       "Could someone pair two PCs without reading anything first?")}
{value("feather", "Lightweight", "Present when needed and out of the way otherwise.",
       "Runs in the background behind a single icon. The window is only for setup.",
       "Glass lets the desktop show through. Few colors, no decoration without a job.",
       "A healthy connection needs no message. Routine status stays in the menu.",
       "Would anyone notice that it is running?")}
{value("bolt", "Fast", "The next action is always within reach.",
       "Move to another PC by moving the pointer. Come back with one shortcut.",
       "Actions sit beside the PC they affect. Transitions finish within 200 ms.",
       "Labels are short and start with a verb: “Check connection”, “Take over”.",
       "Is the next step one click or one key away?")}
</div>''')

# ================================================================ 06 logo
key_i = '<svg width="34" height="34" viewBox="0 0 34 34"><rect x="3" y="9" width="28" height="16" rx="5.5" fill="#fff"/><rect x="7" y="12" width="20" height="8" rx="3" fill="none" stroke="#F7692F" stroke-width="1.6"/></svg>'
mouse_i = '<svg width="34" height="34" viewBox="0 0 34 34"><rect x="10" y="3" width="14" height="28" rx="7" fill="#fff"/><rect x="16" y="9" width="2" height="6" rx="1" fill="#F7692F"/></svg>'
add("Identity", "Logo", f'''<div class="shadow-e" style="left:36px;top:462px;width:330px;height:74px"></div>
<div class="abs" style="left:20px;top:96px">{icon(360)}</div>
<div class="g thick abs" style="left:440px;top:58px;width:648px;height:486px;padding:38px 42px;border-radius:36px">
{head("Identity", "A key on a mouse makes a T", "The mark is built from the two objects in the name, stacked as two pieces of glass.")}
<ul class="parts" style="margin-top:22px">
<li><div class="pi">{key_i}</div><div><h3>The key</h3><p><i>Tuts.</i> One wide key from the keyboard, with its pressed face showing. It forms the bar of the letter.</p></div></li>
<li><div class="pi">{mouse_i}</div><div><h3>The mouse</h3><p><i>Tetikus.</i> A mouse seen from above, with its scroll wheel. It forms the stem.</p></div></li>
<li><div class="pi">{flat(36, "#fff")}</div><div><h3>The T</h3><p>Where the two overlap, the glass doubles and brightens. That overlap is the connection Tetituts makes.</p></div></li>
</ul></div>''', kind="hour")

# ================================================================ 07 construction
U = 8.5
def bp_rect(d, **kw):
    return (f'<rect x="{d["x"] / 4 * U}" y="{d["y"] / 4 * U}" width="{d["w"] / 4 * U}" height="{d["h"] / 4 * U}" rx="{d["r"] / 4 * U}" '
            + " ".join(f'{k.replace("_", "-")}="{v}"' for k, v in kw.items()) + "/>")
def hbr(x1, x2, y, t, above=True):
    x1, x2, y = x1 * U, x2 * U, y * U
    return (f'<path d="M{x1} {y - 4}v8M{x2} {y - 4}v8M{x1} {y}H{x2}" stroke="#56607a" fill="none"/>'
            f'<text x="{(x1 + x2) / 2}" y="{y - 7 if above else y + 16}" text-anchor="middle">{t}</text>')
def vbr(y1, y2, x, t, left=True):
    y1, y2, x = y1 * U, y2 * U, x * U
    return (f'<path d="M{x - 4} {y1}h8M{x - 4} {y2}h8M{x} {y1}V{y2}" stroke="#56607a" fill="none"/>'
            f'<text x="{x - 8 if left else x + 8}" y="{(y1 + y2) / 2 + 4}" text-anchor="{"end" if left else "start"}">{t}</text>')
S = 32 * U
gridl = "".join(f'<path d="M{i * U} 0v{S}M0 {i * U}h{S}" stroke="#101a2b" stroke-opacity="{.16 if i % 4 == 0 else .06}" fill="none"/>' for i in range(1, 32))
blueprint = f'''<svg width="{S + 76:.0f}" height="{S + 62:.0f}" viewBox="-40 -32 {S + 76:.0f} {S + 62:.0f}" role="img" aria-label="The mark on a 32 by 32 unit grid">
<path d="{SQ}" transform="scale({S / 128})" fill="#fff" fill-opacity=".6" stroke="#101a2b" stroke-opacity=".35" stroke-width="{128 / S * 1.2:.2f}"/>{gridl}
{bp_rect(MOUSE, fill="#F7692F", fill_opacity=".30", stroke="#C2410C", stroke_width="1.6")}{bp_rect(WHEEL, fill="#C2410C")}
{bp_rect(KEY, fill="#F7692F", fill_opacity=".42", stroke="#C2410C", stroke_width="1.6")}{bp_rect(FACE, fill="none", stroke="#C2410C", stroke_width="1.2", stroke_dasharray="3 3")}
<g font-family="Cascadia Mono,Consolas,monospace" font-size="12" fill="#101a2b">
{hbr(5, 27, -1.4, "22")}{hbr(11, 21, 28.6, "10", above=False)}{vbr(6, 15, -1.4, "9")}{vbr(11, 27, 33.4, "16", left=False)}{vbr(11, 15, 29.2, "4", left=False)}
</g></svg>'''
iso = f'''<div class="iso" style="width:300px;height:350px">
<div class="ly" style="left:30px;top:176px">{icon(156, parts=("tile",))}</div>
<div class="ly" style="left:30px;top:96px">{icon(156, tile=False, parts=("mouse",))}</div>
<div class="ly" style="left:30px;top:16px">{icon(156, tile=False, parts=("key",))}</div>
<p class="tag" style="left:226px;top:44px"><b>Key</b>Front glass</p>
<p class="tag" style="left:226px;top:150px"><b>Mouse</b>Back glass</p>
<p class="tag" style="left:226px;top:292px"><b>Tile</b>Sunrise light</p></div>'''
add("Identity", "Construction", head("Identity", "Built in layers on a 32-unit grid") + f'''
<div class="row" style="gap:16px;margin-top:8px;align-items:stretch">
{G(blueprint + '<p class="cap" style="margin-top:4px">Units are 1/32 of the tile. The wheel is 1 × 3.</p>', "pad", "padding:18px 16px 14px 14px")}
{G(iso, "pad thin", "padding:10px 8px 0 14px;overflow:hidden")}
{G("""<table class="spec"><thead><tr><th>Part</th><th>Units</th><th>Note</th></tr></thead><tbody>
<tr><th>Tile</th><td class="mono">32 × 32</td><td>Continuous corners, the system icon shape.</td></tr>
<tr><th>Key</th><td class="mono">22 × 9</td><td>Radius 3. Starts 6 from the top.</td></tr>
<tr><th>Key face</th><td class="mono">18 × 5.5</td><td>Inset 2 at the sides, 1.5 on top.</td></tr>
<tr><th>Mouse</th><td class="mono">10 × 16</td><td>A full capsule, centered.</td></tr>
<tr><th>Overlap</th><td class="mono">4</td><td>Never less. It is the brightest area.</td></tr>
</tbody></table>""", "pad", "padding:20px 22px;flex:1")}
</div>
{G(f"""<div class="grid c3" style="gap:26px">{bul(["Light falls from the top left. Every edge facing it carries a white rim."])}{bul(["Glass is 40 to 86% white, lighter at the top of each piece."])}{bul(["Shadows are warm, short and soft. Nothing floats far above the tile."])}</div>""", "pad thin", "padding:16px 22px;margin-top:16px")}''')

# ================================================================ 08 appearances
def stage(kind, inner, w, h, tag="", cls=""):
    return (f'<div class="stage {cls}" style="width:100%;height:{h}px;{wall(kind, w, h)};box-shadow:0 10px 26px rgba(16,26,43,.14);border:1px solid rgba(255,255,255,.6)">'
            f'{inner}{f"<span class=tag>{tag}</span>" if tag else ""}</div>')
modes = [("fog", "light", "Default", "Sunrise tile, white glass. Use it wherever color is available.", ""),
         ("night", "dark", "Dark", "Night tile, amber glass. For dark appearance.", "nt"),
         ("dusk", "tinted", "Tinted", "Graphite tile. The glass takes one tint.", "nt"),
         ("hour", "clear", "Clear", "No color of its own. It borrows the wallpaper.", "")]
mode_html = "".join(f'<div class="mode">{stage(k, icon(112, th), 254, 168, cls=c)}<span><b>{n}</b>{d}</span></div>' for k, th, n, d, c in modes)
sizes = "".join(f'<div>{g}<span><b>{s} px</b><br>{t}</span></div>' for g, s, t in
                [(flat(16, "#101a2b"), 16, "Flat only"), (flat(22, "#101a2b"), 22, "Menu bar"), (icon(24), 24, "Smallest glass"),
                 (icon(48), 48, "Lists"), (icon(72), 72, "Dock, launcher")])
add("Identity", "Appearances", head("Identity", "One mark, four appearances") + f'''
<div class="grid c4" style="margin-top:8px;gap:16px">{mode_html}</div>
<div class="row" style="gap:16px;margin-top:20px;align-items:stretch">
{G(f"""{label("Lockups")}<div class="row" style="gap:34px;align-items:center;margin-top:16px">{lockup(54)}{stacked(58)}</div>
<p class="cap" style="margin-top:14px">Name at 0.64 of the tile height, bold, tracking −0.035 em. Gap 0.30.</p>""", "pad", "padding:20px 24px;width:420px")}
{G(f"""{label("Flat mark")}<div class="row" style="gap:14px;align-items:center;margin-top:12px">
<div class="stage" style="width:74px;height:74px;border-radius:18px;background:#fff">{flat(46, "#101a2b")}</div>
<div class="stage" style="width:74px;height:74px;border-radius:18px;background:#0b1422">{flat(46, "#fff")}</div>
<div class="stage" style="width:74px;height:74px;border-radius:18px;background:#f7692f">{flat(46, "#101a2b")}</div></div>
<p class="cap" style="margin-top:12px">One color, no tile. For the menu bar, favicons, print and engraving.</p>""", "pad thin", "padding:20px 22px;width:292px")}
{G(f"""{label("Sizes")}<div class="sizes" style="margin-top:14px">{sizes}</div>
<p class="cap" style="margin-top:12px">Below 24 px the glass detail is lost. Use the flat mark, or the tile with the mark in white.</p>""", "pad thin", "padding:20px 22px;flex:1")}
</div>''')

# ================================================================ 09 clear space + misuse
wrong = [
    (f'<span style="display:inline-block;transform:scaleX(1.4)">{icon(62)}</span>', "Don’t stretch or squeeze it."),
    (f'<span style="display:inline-block;transform:rotate(-14deg)">{icon(66)}</span>', "Don’t rotate or tilt it."),
    (f'<svg width="66" height="66" viewBox="0 0 128 128"><path d="{SQ}" fill="#2F6BE0"/><g transform="translate(64 64) scale(.78) translate(-64 -66)">{flat(128, "#fff").split(">", 1)[1].rsplit("</svg>", 1)[0]}</g></svg>', "Don’t recolor the tile."),
    (f'<span style="display:inline-block;transform:rotate(180deg)">{flat(60, "#101a2b")}</span>', "Don’t flip it. The key is always on top."),
    (f'<span class="lock" style="gap:10px;font-size:26px;font-family:Georgia,serif;font-style:italic;font-weight:400;letter-spacing:0">{icon(46)}<span>TetiTuts</span></span>', "Don’t respell or restyle the name."),
    (f'<span style="display:inline-flex;border-radius:26%;box-shadow:0 10px 16px rgba(0,0,0,.55),0 0 26px #2f6be0">{icon(62)}</span>', "Don’t add shadows, glows or outlines."),
]
add("Identity", "Clear space and misuse", head("Identity", "Give it room, keep it whole") + f'''
<div class="row" style="gap:20px;margin-top:8px;align-items:stretch">
<div style="width:420px;display:flex;flex-direction:column;gap:16px">
{G(f"""{label("Clear space")}<div style="margin-top:14px"><div class="clear">{lockup(52)}<span class="m t">½ tile</span><span class="m l">½ tile</span></div></div>
<p class="cap" style="margin-top:12px">Keep half a tile clear on every side. Nothing enters it: no text, no edge, no other logo.</p>""", "pad", "padding:22px 24px")}
{G(f"""{label("Backgrounds")}<div style="margin-top:10px">{bul([
    "On wallpaper, place the default icon directly. It carries its own tile.",
    "Set the name on glass or on a solid surface, never straight on a busy image.",
    "On Sunrise orange, use the flat mark in Ink."])}</div>""", "pad thin", "padding:20px 24px;flex:1")}
</div>
<div style="flex:1">{G(f"""{label("Misuse")}<div class="miss" style="margin-top:12px">{"".join(
    f'<figure><div class="stage">{w}</div><figcaption>{X}<span>{c}</span></figcaption></figure>' for w, c in wrong)}</div>""", "pad", "padding:22px 24px")}</div>
</div>''')

# ================================================================ 10 color
core = [("Sunrise", "#F7692F", "#101A2B", "The brand color. Primary buttons, the icon, where your input is."),
        ("Gold", "#FFC857", "#101A2B", "Light in the icon and the wallpaper. Never for text."),
        ("Gate", "#C2410C", "#FFFFFF", "Orange for text and small icons on light glass."),
        ("Bay", "#2F6BE0", "#FFFFFF", "A live link between two PCs. Cool light in the wallpaper."),
        ("Night", "#0B1422", "#FFFFFF", "The dark appearance, and the base of dark glass."),
        ("Fog", "#F3F4F8", "#101A2B", "The light appearance, and what shows through light glass.")]
sw = "".join(f'<div class="sw"><div class="chip" style="background:{c};color:{fg}">{n}</div><p class="hex">{c}</p>'
             f'<p class="rgb">RGB {rgb(c)}</p><p class="role">{r}</p></div>' for n, c, fg, r in core)
LIGHT = [("background", "#F3F4F8"), ("glass", "#FFFFFF · 44–78%"), ("ink", "#101A2B"), ("slate", "#56607A"),
         ("accent fill", "#F7692F"), ("accent text", "#C2410C"), ("link", "#1D4FB0"), ("danger", "#B42318")]
DARK = [("background", "#0B1422"), ("glass", "#28344E · 52–62%"), ("ink", "#F2F4F8"), ("slate", "#AAB4C8"),
        ("accent fill", "#FF9A62"), ("on accent", "#1A1008"), ("link", "#8FB4FF"), ("danger", "#FF8A7A")]
tok = lambda rows: "<ul>" + "".join(f'<li><i style="background:{c.split(" ")[0]}"></i><div>{n}<span>{c}</span></div></li>' for n, c in rows) + "</ul>"
add("Visual system", "Color", head("Visual system", "Golden hour over the bay",
    "The palette comes from one moment: warm light on the bridge, cool water under it, fog in between.") + f'''
<div class="swatches" style="margin-top:20px">{sw}</div>
<div class="grid c2" style="margin-top:20px;gap:16px">
{G(f'<div class="tokens">{label("Interface tokens, light")}{tok(LIGHT)}</div>', "pad", "padding:18px 22px")}
{G(f'<div class="tokens">{label("Interface tokens, dark")}{tok(DARK)}</div>', "pad dark", "padding:18px 22px;background:linear-gradient(160deg,#17223a,#0b1422)")}</div>''')

# ================================================================ 11 color in use
PAIRS = [("Ink", "#101A2B", "Fog", "#F3F4F8", "Body text"),
         ("Slate", "#56607A", "Fog", "#F3F4F8", "Secondary text"),
         ("Gate", "#C2410C", "Fog", "#F3F4F8", "Accent text, small icons"),
         ("Ink", "#101A2B", "Sunrise", "#F7692F", "Primary button label"),
         ("White", "#FFFFFF", "Sunrise", "#F7692F", "Do not use"),
         ("Link", "#1D4FB0", "Fog", "#F3F4F8", "Links, “Connected”"),
         ("Danger", "#B42318", "Fog", "#F3F4F8", "Errors"),
         ("Ink", "#F2F4F8", "Night", "#0B1422", "Body text, dark"),
         ("Sunrise light", "#FF9A62", "Night", "#0B1422", "Accent, dark")]
def grade(r):
    if r >= 7: return '<span class="grade">AAA</span>'
    if r >= 4.5: return '<span class="grade">AA</span>'
    if r >= 3: return '<span class="grade">AA large</span>'
    return '<span class="grade no">Fails</span>'
prow = "".join(f'<tr><td><span class="demo" style="background:{b};color:{f}">Aa 123</span></td><td><b>{fn}</b> on {bn}</td>'
               f'<td class="r">{math.floor(ratio(f, b) * 10) / 10:.1f} : 1</td><td>{grade(ratio(f, b))}</td><td style="color:#2b3548">{use}</td></tr>'
               for fn, f, bn, b, use in PAIRS)
PROP = [("Glass and fog", "#F3F4F8", "#101A2B", 64), ("Ink", "#101A2B", "#fff", 14), ("Wallpaper", "linear-gradient(90deg,#ffc857,#f7a05a,#8fa6e6)", "#101A2B", 13),
        ("Sunrise", "#F7692F", "#101A2B", 7), ("", "#2F6BE0", "#fff", 2)]
prop = "".join(f'<div style="flex:{w};background:{c};color:{fg}">{n}{"<br>" + str(w) + "%" if n else ""}</div>' for n, c, fg, w in PROP)
add("Visual system", "Color in use", head("Visual system", "Orange is your input. Blue is the link.") + f'''
<div class="row" style="gap:20px;margin-top:8px;align-items:stretch">
<div style="width:404px;display:flex;flex-direction:column;gap:16px">
{G(f"""{label("What color means")}<ul class="sem" style="margin-top:12px">
<li><i style="background:linear-gradient(180deg,#ff8748,#f7692f);color:#101a2b">{ic("mouse", 20)}</i><span><b>Sunrise</b> marks where your mouse and keyboard are, and the one action to take next.</span></li>
<li><i style="background:#2f6be0">{ic("pair", 20)}</i><span><b>Bay</b> marks a live link between two PCs. It never marks an action.</span></li>
<li><i style="background:#b42318">{ic("shield", 20)}</i><span><b>Danger</b> marks something that failed or cannot be undone. Always with words.</span></li></ul>""", "pad", "padding:22px 24px")}
{G(f"""{label("Rules")}<div style="margin-top:10px">{bul([
    "One Sunrise button per view.",
    "Labels on Sunrise are Ink, never white.",
    "Never signal a state with color alone. Add a word or an icon.",
    "Gold and the wallpaper colors stay out of text and controls."])}</div>""", "pad thin", "padding:20px 24px;flex:1")}
</div>
{G(f"""{label("Proportion in a window")}<div class="prop" style="margin:10px 0 16px">{prop}</div>
{label("Tested pairings")}<table class="pairs" style="margin-top:8px"><thead><tr><th>Sample</th><th>Pair</th><th>Contrast</th><th>WCAG 2</th><th>Use</th></tr></thead><tbody>{prow}</tbody></table>
<p class="cap" style="margin-top:10px">Glass changes with what is behind it. Check text against the lightest and the darkest part of the wallpaper.</p>""", "pad", "padding:22px 24px;flex:1")}
</div>''')

# ================================================================ 12 typography
SCALE = [("Display", '<span style="font-family:var(--display);font-size:52px;line-height:56px;font-weight:650;letter-spacing:-.045em">From PC to PC.</span>', "52 / 56 · Semibold<br>−0.045 em · marketing"),
         ("Title", '<span style="font-family:var(--display);font-size:28px;line-height:33px;font-weight:700;letter-spacing:-.035em">Connections</span>', "28 / 33 · Bold<br>−0.035 em"),
         ("Headline", '<span style="font-size:17px;line-height:22px;font-weight:650">Studio PC</span>', "17 / 22 · Semibold"),
         ("Body", '<span style="font-size:15px;line-height:22px">Open Tetituts on the other PC, or enter its address.</span>', "15 / 22 · Regular"),
         ("Control", '<span style="font-size:13px;line-height:18px;font-weight:600">Check connection</span>', "13 / 18 · Semibold"),
         ("Caption", '<span style="font-size:12px;line-height:16px;color:var(--slate)">This PC · Desk PC</span>', "12 / 16 · Regular · Slate"),
         ("Data", '<span style="font-size:15px;line-height:22px">192.168.1.10:24832</span>', "15 / 22 · Tabular figures")]
scale = "".join(f'<tr><td>{n}</td><td><div class="s">{s}</div></td><td>{m}</td></tr>' for n, s, m in SCALE)
add("Visual system", "Typography", head("Visual system", "The system’s own type") + f'''
<div class="row" style="gap:20px;margin-top:8px;align-items:stretch">
{G(f"""<p class="aa">Aa</p>
<p class="body" style="margin:16px 0 14px">Tetituts uses the interface typeface of the PC it runs on. It feels native on every desk, and there is nothing to load.</p>
<ul class="faces"><li><b>macOS</b><span>SF Pro</span></li><li><b>Windows</b><span>Segoe UI Variable</span></li><li><b>Linux</b><span>The desktop’s interface font</span></li>
<li><b>CSS</b><span><code>font-family: system-ui, sans-serif</code></span></li></ul>""", "pad", "padding:26px 26px;width:360px")}
{G(f"""<table class="scale"><tbody>{scale}</tbody></table>
<div class="grid c2" style="gap:6px 28px;margin-top:12px;border-top:1px solid var(--line);padding-top:14px">{bul([
    "Sentence case everywhere, including buttons.",
    "Two weights per view. Size and space do the rest."])}{bul([
    "Tabular figures for ports, addresses and codes.",
    "On glass, never lighter than Regular or smaller than 12 px."])}</div>""", "pad", "padding:24px 26px;flex:1")}
</div>''')

# ================================================================ 13 glass
decor13 = ('<p class="abs" style="left:60px;top:84px;font-family:var(--display);font-size:104px;line-height:1;font-weight:700;letter-spacing:-.05em;color:#d94a17;white-space:nowrap">From PC to PC.</p>'
           '<div class="abs" style="left:300px;top:150px;width:120px;height:120px;border-radius:50%;background:#101a2b"></div>'
           '<div class="abs" style="left:640px;top:-30px;width:150px;height:150px;border-radius:50%;background:#2f6be0"></div>'
           '<div class="abs" style="left:900px;top:130px;width:110px;height:110px;border-radius:30px;background:#ffc857"></div>')
s13 = Scene(1088, 204, "hour", decor13)
def sample(x, cls, blur, title, text):
    return (f'<div class="g {cls} gsample" style="left:{x}px;top:26px;width:316px;height:152px;overflow:hidden">{s13.frost(x, 26, blur)}'
            f'<div class="fz"><h3>{title}</h3><p>{text}</p></div></div>')
samples = (sample(40, "thin", 8, "Thin", "Capsule buttons, the control indicator, the menu bar. Tint 26–52%, blur 8.") +
           sample(386, "", 18, "Regular", "Sidebars, cards, popovers. Tint 44–78%, blur 18.") +
           sample(732, "thick", 30, "Thick", "Windows and anything that holds a form. Tint 66–90%, blur 30."))
add("Visual system", "Glass", head("Visual system", "Glass is the material",
    "Every Tetituts surface is a piece of glass with real thickness: it bends light at its edge, blurs what is behind it and casts a soft shadow.") +
    s13.div(samples, "border-radius:24px;margin-top:16px;box-shadow:0 12px 30px rgba(16,26,43,.16)") + f'''
<div class="row" style="gap:16px;margin-top:16px;align-items:stretch">
{G(f"""{label("Anatomy, back to front")}<ul class="layers" style="margin-top:10px">
<li><i>1</i><b>Shadow</b><span>Soft and wide. It grows with thickness.</span></li>
<li><i>2</i><b>Blur</b><span>8, 18 or 30 px, saturation 150%.</span></li>
<li><i>3</i><b>Tint</b><span>White, lighter toward the top left.</span></li>
<li><i>4</i><b>Rim</b><span>1 px bright edge, plus a highlight inside the top.</span></li></ul>""", "pad", "padding:20px 22px;width:400px")}
{G(f"""{label("Keep it readable")}<div style="margin-top:10px">{bul([
    "The more there is to read, the thicker the glass.",
    "Text on glass is Ink, 12 px or larger.",
    "Glass on glass is fine, two layers deep at most."])}</div>""", "pad thin", "padding:20px 22px;flex:1")}
{G(f"""{label("When glass is not possible")}<div style="margin-top:10px">{bul([
    "Reduced transparency: use solid Fog, or Night in dark.",
    "Increased contrast: add a 1 px Ink border at 30%.",
    "Print: white panels on a flat Fog page."])}</div>""", "pad thin", "padding:20px 22px;flex:1")}
</div>''')

# ================================================================ 14 depth, shape, icons
LEVELS = [("thin", "Wallpaper", "Level 0", "The desktop itself.", "0 0 0 transparent"),
          ("thick", "Window", "Level 1", "Thick glass, widest shadow.", "0 28px 60px rgba(16,26,43,.22)"),
          ("", "Card", "Level 2", "Regular glass inside a window.", "0 10px 24px rgba(16,26,43,.13)"),
          ("thin", "Control", "Level 3", "Capsules that sit on a card.", "0 4px 10px rgba(16,26,43,.12)")]
RAD = [(10, "10", "Fields, rows"), (18, "18", "Cards, sidebar"), (26, "26", "Windows, panels"), (29, "Capsule", "Buttons, indicator")]
radii = "".join(f'<div><i style="border-radius:{r}px"></i><b>{n}</b>{t}</div>' for r, n, t in RAD)
space = "".join(f'<div><i style="width:{s}px"></i><b>{s}</b></div>' for s in (4, 8, 12, 16, 24, 32, 48))
ICN = [("pc", "PC"), ("mouse", "Mouse"), ("keyboard", "Keyboard"), ("pair", "Pair"), ("network", "Network"), ("layout", "Layout"),
       ("file", "Files"), ("broadcast", "Broadcast"), ("shield", "Permissions"), ("settings", "Settings"), ("pause", "Pause sharing"), ("return", "Return")]
icons = "".join(f"<div>{ic(k, 24)}<span>{t}</span></div>" for k, t in ICN)
nest = ('<div style="width:150px;height:104px;border-radius:26px;padding:8px;background:linear-gradient(160deg,#fff,rgba(255,255,255,.55));border:1px solid #fff;box-shadow:0 10px 22px rgba(16,26,43,.14)">'
        '<div style="height:100%;border-radius:18px;padding:8px;background:rgba(16,26,43,.06)"><div style="height:100%;border-radius:10px;background:linear-gradient(180deg,#ff8748,#f7692f)"></div></div></div>')
add("Visual system", "Depth, shape and icons", head("Visual system", "Depth, shape and icons") + f'''
<div class="row" style="gap:16px;margin-top:8px;align-items:stretch">
{G(f"""{label("Corners nest")}<div class="row" style="gap:18px;align-items:center;margin-top:12px">{nest}
<p class="body" style="font-size:14px;line-height:1.45">An inner radius is the outer radius minus the gap between them: 26, then 18, then 10. Corners are continuous, like the icon.</p></div>
<div class="radii" style="margin-top:18px">{radii}</div>""", "pad", "padding:20px 22px;width:444px")}
{G(f"""{label("Four levels of depth")}<div class="grid c4" style="gap:12px;margin-top:12px">{"".join(
    f'<div style="font-size:12px;line-height:1.35;color:var(--slate)"><div class="g {c}" style="height:62px;border-radius:16px;margin-bottom:9px;box-shadow:inset 0 1px 0 #fff,{sh}"></div><b style="display:block;color:var(--ink);font-size:13.5px">{n}</b>{d}</div>'
    for c, n, lv, d, sh in LEVELS)}</div>
{label("Spacing, in px", "margin:18px 0 10px")}<div class="space">{space}</div>""", "pad", "padding:20px 22px;flex:1")}
</div>
{G(f"""<div class="row" style="gap:26px;align-items:center"><div style="flex:1"><div class="icons">{icons}</div></div>
<div style="width:260px">{label("Icons")}<div style="margin-top:10px">{bul([
    "24 px grid, 1.75 px stroke, round caps and joins.",
    "Outlines only, in one color.",
    "Always beside a word. Only the menu bar icon stands alone."])}</div></div></div>""", "pad thin", "padding:18px 22px;margin-top:16px")}''')

# ================================================================ 15 wallpapers
def wp(kind, name, sub, w=260, h=178, cls=""):
    return f'<div class="wp {cls}" style="height:{h}px;{wall(kind, w, h)}"><p class="n">{name}<small>{sub}</small></p></div>'
add("Visual system", "Wallpapers", head("Visual system", "Light, not pictures",
    "Tetituts has no illustrations and no photography. Behind the glass there is only light: the colors of the Golden Gate at four times of day.") + f'''
<div class="grid c4" style="margin-top:20px;gap:16px">
{wp("dawn", "Dawn", "Onboarding, empty states")}{wp("fog", "Fog", "Documents, long reading")}{wp("hour", "Golden hour", "The default. Marketing, the cover")}{wp("dusk", "Dusk", "Dark appearance", cls="nt")}
</div>
<div class="row" style="gap:16px;margin-top:18px;align-items:stretch">
{G(f"""{label("How a wallpaper is made")}<ul class="keyed" style="margin-top:12px">
<li><i>1</i><span><b>Three lights.</b> Gold from the top left, Sunrise from the right, Bay from below.</span></li>
<li><i>2</i><span><b>No edges.</b> Every color fades to nothing. There are no shapes, lines or grain.</span></li>
<li style="margin-bottom:0"><i>3</i><span><b>A quiet center.</b> The middle stays pale, because that is where the glass sits.</span></li></ul>""", "pad", "padding:22px 24px;flex:1")}
{G(f"""{label("Rules")}<div style="margin-top:10px">{bul([
    "The wallpaper never carries text. Words go on glass.",
    "One wallpaper per screen. Don’t tile or mirror it.",
    "No bridges, skylines or maps. The place is felt, not shown.",
    "In product screenshots, use Golden hour or Dusk only."])}</div>""", "pad thin", "padding:22px 24px;width:440px")}
</div>''')

# ================================================================ 16 motion
def curve(x1, y1, x2, y2):
    return (f'<svg width="70" height="70" viewBox="-6 -6 112 112"><rect x="0" y="0" width="100" height="100" rx="14" fill="#fff" fill-opacity=".7" stroke="#fff"/>'
            f'<path d="M0 100L100 0" stroke="#101a2b" stroke-opacity=".2" stroke-dasharray="3 5" fill="none"/>'
            f'<path d="M0 100C{x1 * 100} {100 - y1 * 100} {x2 * 100} {100 - y2 * 100} 100 0" fill="none" stroke="#F7692F" stroke-width="4.5" stroke-linecap="round"/>'
            f'<circle cx="0" cy="100" r="5" fill="#101a2b"/><circle cx="100" cy="0" r="5" fill="#101a2b"/></svg>')

def frame(px, py, pill, active):
    scr = lambda x, name, on: (f'<rect x="{x}" y="22" width="150" height="88" rx="12" fill="#fff" fill-opacity="{.95 if on else .6}" stroke="{"#F7692F" if on else "#fff"}" stroke-width="{2.5 if on else 1.5}"/>'
                               f'<text x="{x + 75}" y="128" text-anchor="middle" font-size="11" font-weight="{650 if on else 400}" fill="{"#101a2b" if on else "#56607a"}">{name}</text>')
    p = (f'<g opacity="{pill}"><rect x="204" y="31" width="118" height="21" rx="10.5" fill="#0b1422" fill-opacity=".86"/><circle cx="216" cy="41.5" r="3.4" fill="#f7692f"/>'
         f'<text x="224" y="45" font-size="8.5" font-weight="600" fill="#f2f4f8">Controlling Studio PC</text></g>') if pill else ""
    return (f'<svg viewBox="0 0 360 140" role="img"><defs><linearGradient id="fr" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ffe2b8"/><stop offset=".55" stop-color="#f9c4a6"/><stop offset="1" stop-color="#a9bdf0"/></linearGradient></defs>'
            f'<rect width="360" height="140" fill="url(#fr)"/>'
            f'<g font-family="Segoe UI Variable Text,Segoe UI,sans-serif">{scr(22, "Desk PC", active == 0)}{scr(188, "Studio PC", active == 1)}{p}</g>'
            f'<path transform="translate({px} {py})" d="M0 0v16l4.4-3.8 3 6.8 2.6-1.1-3-6.7H13z" fill="#101a2b" stroke="#fff" stroke-width="1.4" stroke-linejoin="round"/></svg>')

add("Visual system", "Motion", head("Visual system", "Movement that confirms",
    "Motion answers one question: where are my mouse and keyboard now?") + f'''
<div class="row" style="gap:16px;margin-top:18px;align-items:stretch">
{G("""<ul class="dur">
<li><b>Instant</b><code>0 ms</code><span>Pointer and key input, always. Every transition when reduced motion is on.</span></li>
<li><b>Quick</b><code>120 ms</code><span>Hover, press and focus. Anything leaving the screen.</span></li>
<li><b>Standard</b><code>200 ms</code><span>Selection, panels, and the control indicator arriving.</span></li>
<li><b>Gentle</b><code>320 ms</code><span>The window opening, steps in first-run setup. The upper limit.</span></li>
</ul>""", "pad", "padding:20px 24px;flex:1")}
{G(f"""<div style="display:grid;gap:14px">
<div class="ease">{curve(.2, 0, 0, 1)}<div><b>Enter</b><code>cubic-bezier(.2, 0, 0, 1)</code><br>Starts fast, then settles.</div></div>
<div class="ease">{curve(.4, 0, 1, 1)}<div><b>Exit</b><code>cubic-bezier(.4, 0, 1, 1)</code><br>Leaves without lingering.</div></div></div>""", "pad thin", "padding:20px 22px;width:400px")}
</div>
<p class="h4" style="margin:20px 0 10px">The handoff</p>
<div class="frames">
<figure>{frame(160, 62, 0, 0)}<b>The pointer reaches the edge.</b> Input moves to Studio PC at once. Nothing waits for an animation.</figure>
<figure>{frame(206, 64, .45, 1)}<b>The indicator fades in</b> over 200 ms. Glass may fade, scale by 4% and travel up to 8 px.</figure>
<figure>{frame(262, 78, 1, 1)}<b>The name stays</b> for as long as control lasts. Nothing loops, bounces or wobbles.</figure>
</div>''')

# ================================================================ 17 voice
SAY = [("Pair with Studio PC", "Initiate peer handshake"),
       ("Studio PC disconnected. Check its network connection, then try again.", "Error: peer unreachable (timeout)"),
       ("Controlling Studio PC", "Remote session active"),
       ("No PCs found yet.", "Oops! We couldn’t find any devices."),
       ("One mouse and keyboard for every PC on your desk.", "The ultimate next-gen input-sharing solution.")]
add("Voice", "Voice and tone", head("Voice", "How Tetituts speaks",
    "Sound like the person at the next desk who knows how this works. Short sentences, familiar words, no drama when something goes wrong.") + f'''
<div class="grid c4" style="margin-top:20px;gap:16px">
{G(item("Name the PC", "Use the name its owner gave it. “Studio PC” is clearer than “the remote device”."), "pad thin", "padding:18px 20px")}
{G(item("Say what happened", "State the fact first, in the present tense. No blame and no apology."), "pad thin", "padding:18px 20px")}
{G(item("Give one next step", "When someone has to act, offer a single action they can take right now."), "pad thin", "padding:18px 20px")}
{G(item("Stay quiet when all is well", "A healthy connection needs no message. Save words for changes."), "pad thin", "padding:18px 20px")}
</div>
{G(f"""<table class="say"><thead><tr><th>Say</th><th>Instead of</th></tr></thead><tbody>
{"".join(f"<tr><td>{a}</td><td>{b}</td></tr>" for a, b in SAY)}</tbody></table>""", "pad", "padding:20px 24px;margin-top:16px")}
<p class="cap" style="margin-top:14px;font-size:13.5px"><b style="color:var(--ink)">Tone by moment.</b> Setup is encouraging and specific. Everyday use is nearly silent. Errors are calm: the cause, then one step. Marketing is confident and concrete.</p>''')

# ================================================================ 18 copy library
COPY = [("Introduction", "Tetituts lets you control all your PCs with one mouse and keyboard."),
        ("Empty device list", "No PCs found yet. Open Tetituts on the other PC, or enter its address."),
        ("Pairing request", "Pair with Studio PC? Check that the 6-digit code matches on both screens."),
        ("Link status", "Connected &nbsp;·&nbsp; Not connected"),
        ("Active control", "Controlling Studio PC &nbsp;·&nbsp; Controlling 3 PCs"),
        ("Being controlled", "Controlled by Desk PC &nbsp;·&nbsp; <b>Take over</b> &nbsp;·&nbsp; Take-over shortcut: Ctrl+Alt+Shift+Esc"),
        ("Menu", "Show Tetituts &nbsp;·&nbsp; Return to this PC &nbsp;·&nbsp; Pause sharing &nbsp;·&nbsp; Quit"),
        ("Connection lost", "Studio PC disconnected. Check its network connection, then try again."),
        ("Invalid address", "That address isn’t valid. Enter an IP address or hostname, with a port if needed, for example 192.168.1.10:24832."),
        ("Running quietly", "Tetituts is running in the background. Open it from the menu bar or the system tray.")]
GLOSS = [("PC", "Any computer Tetituts connects, whether it runs Windows, macOS or Linux."),
         ("This PC", "The computer the mouse and keyboard are connected to."),
         ("Pair", "Introduce two PCs to each other, once, with a matching code."),
         ("Connected", "A link between two paired PCs is up."),
         ("Controlling", "That PC is receiving your mouse and keyboard."),
         ("Take over", "Reclaim input on the PC that is being controlled."),
         ("Layout", "How the screens of your PCs sit next to each other.")]
add("Voice", "Copy library", head("Voice", "Copy library") + f'''
<div class="row" style="gap:16px;margin-top:6px;align-items:stretch">
{G(f'<table class="copy"><tbody>{"".join(f"<tr><th scope=row>{a}</th><td>{b}</td></tr>" for a, b in COPY)}</tbody></table>', "pad", "padding:22px 24px;flex:1")}
<div style="width:372px;display:flex;flex-direction:column;gap:14px">
{G(f'{label("Glossary", "margin-bottom:10px")}<dl class="gloss">{"".join(f"<div><dt>{a}.</dt> <dd>{b}</dd></div>" for a, b in GLOSS)}</dl>', "pad", "padding:20px 22px")}
{G(f"""{label("Mechanics")}<div style="margin-top:9px">{bul([
    "No exclamation marks, no “please” on buttons.",
    "Join keys with a plus sign: Ctrl+Alt+Shift+Esc.",
    "“Tetituts” is never shortened or made possessive."])}</div>""", "pad thin", "padding:14px 22px;flex:1")}
</div></div>''')

# ================================================================ app window
NAV = [("pc", "Devices"), ("pair", "Connections"), ("layout", "Layout"), ("file", "Files"), ("broadcast", "Broadcast"), ("shield", "Permissions"), ("settings", "Settings")]

def window(x, y, w, h, main, sel="Connections", side=184, dark=False, this="Desk PC"):
    d = " dark" if dark else ""
    nav = "".join(f'<div class="nav{" sel" if n == sel else ""}{" gap" if n == "Permissions" else ""}">{ic(i, 15, 2)}{n}</div>' for i, n in NAV)
    return (f'<div class="win g thick{d}" style="left:{x}px;top:{y}px;width:{w}px;height:{h}px">'
            f'<div class="side g{d}" style="width:{side}px">{lockup(24, "dark" if dark else "light")}{nav}'
            f'<div class="local">This PC<strong>{this}</strong></div></div>'
            f'<div class="wmain" style="left:{side + 10}px">{main}</div></div>')

# ================================================================ 19 connections
conn = f'''<div class="row" style="justify-content:space-between;align-items:flex-start;gap:10px"><div><div class="wh">Connections</div><div class="wsub">Choose how Desk PC reaches your other PCs.</div></div>
<div class="seg"><span class="on">Local network</span><span>Tailscale</span><span>Bluetooth</span></div></div>
<div class="ws" style="margin-top:2px">PCs on your network</div>
<div class="dev"><span class="av">{ic("pc", 17, 2)}</span><div><b>Studio PC</b><br><small>192.168.1.20</small></div><span class="st">Connected</span></div>
<div class="dev"><span class="av">{ic("pc", 17, 2)}</span><div><b>Work laptop</b><br><small>192.168.1.34</small></div><span class="st off">Not paired</span><span class="btn" style="padding:4px 12px;font-size:12px">Pair</span></div>
<div class="ws">Add by address</div>
<div class="flds"><label>IP address or hostname<span class="inp focus">media-pc.local</span></label><label class="p">Port<span class="inp">24832</span></label></div>
<div class="btns"><span class="btn pri">Pair this PC</span><span class="btn">Check connection</span></div>'''
s19 = Scene(1088, 424, "hour")
WX, WY, WW, WH = 128, 24, 832, 376
dots = (f'<span class="dot" style="left:{WX + 182}px;top:{WY + 200}px">1</span><span class="dot" style="left:{WX + 786}px;top:{WY + 106}px">2</span>'
        f'<span class="dot" style="left:{WX + 560}px;top:{WY + 262}px">3</span><span class="dot" style="left:{WX + 478}px;top:{WY + 322}px">4</span>')
add("In use", "Connections window", head("In use", "The connections window") +
    s19.div(window(WX, WY, WW, WH, conn) + dots, "border-radius:26px;margin-top:4px;box-shadow:0 12px 30px rgba(16,26,43,.16)") + f'''
<ul class="keyed grid c4" style="margin-top:16px;gap:22px">
<li><i>1</i><span><b>Glass in glass.</b> The sidebar floats inside the window and always names this PC.</span></li>
<li><i>2</i><span><b>State in words.</b> Each PC shows a name and a written status. Blue means linked.</span></li>
<li><i>3</i><span><b>Clear focus.</b> A Sunrise border and a soft 3.5 px halo on the active field.</span></li>
<li><i>4</i><span><b>One next step.</b> A single Sunrise capsule. Everything else is plain glass.</span></li>
</ul>''')

# ================================================================ 20 layout, dark
lay = f'''<div class="row" style="justify-content:space-between;align-items:flex-start;gap:10px"><div><div class="wh">Layout</div><div class="wsub" style="color:var(--n-slate)">Drag your PCs to match the desk. The pointer crosses where screens touch.</div></div>
<span class="btn">Identify screens</span></div>
<div class="canvas" style="height:176px;background:rgba(255,255,255,.05);border-color:rgba(255,255,255,.18)">
<div class="scr" style="left:60px;top:58px;width:136px;height:82px">Studio PC<small>2560 × 1440</small></div>
<div class="scr me" style="left:200px;top:46px;width:168px;height:104px;color:#101a2b">Desk PC<small>This PC · 3440 × 1440</small></div>
<div class="scr" style="left:372px;top:74px;width:112px;height:68px">Work laptop<small>1920 × 1200</small></div>
<div class="scr" style="left:214px;top:8px;width:74px;height:34px;font-size:10.5px">Media PC</div>
</div>
<div class="row" style="gap:10px;margin-top:12px;align-items:center;font-size:12.5px;color:var(--n-slate)"><span class="btn pri">Apply layout</span><span class="btn">Reset</span><span style="margin-left:auto">4 PCs · 3 connected</span></div>'''
add("In use", "Layout in dark", f'''<div class="row" style="gap:28px;align-items:stretch;height:100%">
<div style="width:300px;display:flex;flex-direction:column">{head("In use", "Layout, in the dark", "The same glass, lit from the same side. Only the tint changes.")}
<div style="margin-top:auto">{G(bul([
    "Dark glass is Night at 52 to 62%, with a faint white rim.",
    "Sunrise lightens to <code>#FF9A62</code> so it still glows on Night.",
    "This PC is always the orange screen. Every other PC is neutral glass.",
    "The canvas is the only place screens are drawn. Keep them flat and to scale."]), "pad dark", "padding:20px 22px")}</div></div>
<div style="flex:1;position:relative">{window(0, 30, 760, 372, lay, sel="Layout", dark=True)}
<div class="g dark pill abs" style="left:150px;top:432px;height:44px;width:430px"><div class="ind ctl" style="inset:0">Controlling Studio PC<small>Return with Ctrl+Alt+Shift+Esc</small></div></div>
<p class="abs cap" style="left:0;right:0;top:500px;text-align:center;color:var(--n-slate)">The control indicator, thin dark glass. It appears on the PC you are controlling from.</p></div>
</div>''', kind="night")

# ================================================================ 21 background presence
s21 = Scene(1088, 300, "dusk")
tray_i = flat(17, "#f2f4f8")
desk21 = (f'<div class="bar"><span>Tue 1 Dec &nbsp;09:41</span>{tray_i}</div>'
          '<div class="g dark thick menu" style="left:814px;top:40px;width:250px"><div class="st">Controlling Studio PC</div><hr>'
          '<div>Show Tetituts</div><div class="hi">Return to this PC</div><div class="off">Take over</div><hr>'
          '<div>Pair a new PC…</div><div class="ck">Pause sharing</div><hr><div>Quit</div></div>'
          '<p class="abs" style="left:56px;top:62px;font-size:11.5px;font-weight:650;letter-spacing:.12em;text-transform:uppercase;color:rgba(255,255,255,.85)">On the PC you control from</p>'
          '<div class="g dark pill abs" style="left:54px;top:88px;height:42px;width:240px"><div class="ind ctl" style="inset:0">Controlling Studio PC</div></div>'
          '<p class="abs" style="left:56px;top:174px;font-size:11.5px;font-weight:650;letter-spacing:.12em;text-transform:uppercase;color:rgba(255,255,255,.85)">On the PC being controlled</p>'
          '<div class="g dark pill abs" style="left:54px;top:200px;height:46px;width:590px"><div class="ind" style="inset:0">Controlled by Desk PC<span class="btn pri">Take over</span><small>Take-over shortcut: Ctrl+Alt+Shift+Esc</small></div></div>')
def tray(extra="", op=1):
    base = flat(24, "#fff").replace('<path ', f'<path opacity="{op}" ', 1)
    return base.replace("</svg>", extra + "</svg>")
STATES = [(tray(op=.45), "Idle", "No PC connected."), (tray(), "Connected", "At least one link is up."),
          (tray('<circle cx="101.5" cy="92" r="11.5" fill="#fff"/>'), "Controlling", "Input is on another PC."),
          (tray('<rect x="91.5" y="78" width="8" height="28" rx="2.5" fill="#fff"/><rect x="103.5" y="78" width="8" height="28" rx="2.5" fill="#fff"/>'), "Paused", "Sharing is paused.")]
states = "".join(f"<div><i>{g}</i><span><b>{n}</b>{t}</span></div>" for g, n, t in STATES)
add("In use", "In the background", head("In use", "Mostly, you don’t see it",
    "Tetituts runs in the background. Day to day it is one icon in the menu bar or system tray, and one small capsule.") +
    s21.div(desk21, "border-radius:24px;margin-top:18px;box-shadow:0 12px 30px rgba(16,26,43,.2)") + f'''
<div class="row" style="gap:16px;margin-top:16px;align-items:stretch">
{G(f'{label("Menu bar icon states")}<div class="states" style="margin-top:12px">{states}</div>', "pad", "padding:18px 22px;flex:1")}
{G('<p class="body" style="font-size:14px;line-height:1.45"><b style="color:var(--ink)">Shape before color.</b> A state adds a shape beside the mark and never changes its hue. macOS draws the flat mark as a template; Windows and Linux use the small tile.</p>', "pad thin", "padding:18px 22px;width:330px")}
</div>''')

# ================================================================ 22 beyond the app
s22 = Scene(664, 356, "hour")
site = (f'<div class="g thin pill site-nav" style="left:18px;top:16px;width:628px;height:44px">{lockup(24)}<span class="sp">How it works</span><span>Docs</span><span class="btn pri">Download</span></div>'
        f'''<div class="g thick abs" style="left:18px;top:78px;width:330px;height:260px;padding:22px 24px">
<p style="font-family:var(--display);font-size:30px;line-height:1.06;font-weight:650;letter-spacing:-.04em">One mouse and keyboard.<br><span style="color:var(--gate)">From PC to PC.</span></p>
<p style="font-size:14px;line-height:1.45;margin-top:12px;color:#2b3548">Control every PC on your desk with the mouse and keyboard you already own.</p>
<div class="btns" style="margin-top:16px"><span class="btn pri">Download</span><span class="btn">See how it works</span></div></div>'''
        f'<div class="shadow-e" style="left:420px;top:262px;width:190px;height:44px"></div><div class="abs" style="left:412px;top:94px">{icon(204)}</div>')
dock = "".join(f'<div>{icon(s)}<span>{s}</span></div>' for s in (88, 64, 48, 32))
add("In use", "Beyond the app", head("In use", "Beyond the app") + f'''
<div class="row" style="gap:20px;margin-top:4px">
<div style="width:664px">{s22.div(site, "border-radius:24px;box-shadow:0 12px 30px rgba(16,26,43,.16)")}</div>
<div style="flex:1;display:grid;gap:16px;align-content:start">
<div class="social" style="{wall("hour", 404, 176)}">{lockup(28)}<span class="u">Share card</span><p class="q">{TAG}</p></div>
{G(f'{label("App icon")}<div class="dock" style="padding:12px 0 0">{dock}</div>', "pad thin", "padding:16px 20px")}
</div></div>
<div class="grid c3" style="margin-top:16px;gap:16px">
{G(item("Website and store pages", "Golden hour behind, glass in front, the icon large. Lead with the tagline and one plain sentence."), "pad thin", "padding:18px 20px")}
{G(item("Share cards and avatars", "Wallpaper with the lockup and the tagline. The icon alone is the avatar. Don’t put it in a circle."), "pad thin", "padding:18px 20px")}
{G(item("Release notes and docs", "Fog background, white panels, system type. Start with what changed for the person at the desk."), "pad thin", "padding:18px 20px")}
</div>''')

# ================================================================ 23 checklist
CHECKS = ["The name is written Tetituts: one word, one capital T.",
          "The icon is whole: key above mouse, on its tile, half a tile clear.",
          "One Sunrise action per view, labelled in Ink.",
          "Blue only ever means a live link between PCs.",
          "Every surface is glass, and thicker where there is more to read.",
          "Text uses a tested pairing from page [[pg:Color in use]].",
          "Behind the glass there is light only. No pictures.",
          "Copy names the PC, says what happened, gives one next step.",
          "Motion stays within 320 ms and respects reduced motion.",
          "It is easy, lightweight and fast. If not, it is not finished."]
add("In use", "Checklist", f'''<div class="g thick abs" style="left:100px;top:132px;width:1000px;height:486px;padding:40px 46px;border-radius:36px">
<p class="eyebrow">In use</p><h2 style="margin-bottom:24px">Before it ships</h2>
<ul class="checks">{"".join(f"<li><i>{TICK}</i><span>{c}</span></li>" for c in CHECKS)}</ul>
<div class="meta" style="left:46px;right:46px;bottom:34px;align-items:center"><span>{lockup(26, style="text-transform:none;color:var(--ink)")}</span><span>Brand guide {VERSION} · {DATE}</span></div></div>''',
    kind="hour", chrome=False)

# ================================================================ render
N = len(pages)
num = {p["title"]: i + 1 for i, p in enumerate(pages)}

def toc():
    def block(g):
        rows = "".join(f'<li><span>{escape(p["title"])}</span><span>{num[p["title"]]:02d}</span></li>' for p in pages if p["group"] == g)
        return f'<div class="tg"><p class="gname">{g}</p><ul>{rows}</ul></div>'
    brief = f'''<div class="brief"><dl>
<div>{label("In one line")}<dd>An app that lets one mouse and keyboard control many PCs.</dd></div>
<div>{label("Tagline")}<dd class="big">{TAG}</dd></div>
<div>{label("Values")}<dd>Easy · Lightweight · Fast</dd></div>
<div>{label("Look")}<dd>Layered glass over golden-hour light. Simple, modern, minimal.</dd></div>
<div>{label("Voice")}<dd>The person at the next desk who knows how this works.</dd></div>
</dl></div>'''
    return f'''{head(f"Brand guide {VERSION}", "Contents")}
<div class="row" style="gap:20px;margin-top:8px;align-items:stretch">
{G(f'<div class="toc"><div>{block("Foundation")}{block("Identity")}{block("Voice")}</div><div>{block("Visual system")}{block("In use")}</div></div>', "pad", "padding:26px 30px;flex:1")}
{G(brief, "pad tint", "padding:28px 30px;width:404px")}</div>
<p class="body" style="margin-top:18px;max-width:640px">Follow these rules for anything that carries the Tetituts name. Where the guide is silent, choose whatever is easier, lighter and faster for the person at the desk.</p>'''

html = []
for i, p in enumerate(pages):
    body = p["body"].replace("[[toc]]", toc()) if "[[toc]]" in p["body"] else p["body"]
    body = re.sub(r"\[\[pg:(.+?)\]\]", lambda m: f"{num[m.group(1)]:02d}", body)
    if p["chrome"]:
        th = "dark" if p["kind"] == "night" else "light"
        inner = (f'<header>{lockup(24, th)}<span>Brand guide {VERSION}</span></header><main>{body}</main>'
                 f'<footer><span>{escape(p["group"] or "Tetituts")} · {escape(p["title"])}</span><span>{i + 1:02d} / {N:02d}</span></footer>')
    else:
        inner = body
    html.append(f'<section class="page {p["kind"]}" aria-label="{escape(p["title"])}" style="{PAGE_WALL[p["kind"]]}">{inner}</section>')

css = (HERE / "guide.css").read_text(encoding="utf8")
css = re.sub(r"(?<![\w.#-])h4(?![\w-])", ".h4", css)
css += ":root{" + "".join(f'--w-{k}:url("{wall_uri(k)}");' for k in WALL) + "}\n"
doc = ('<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
       f'<title>Tetituts Brand Guide</title><style>{css}</style></head><body>' + "".join(html) +
       '<script>(function(){var f=function(){document.documentElement.style.setProperty("--z",Math.min(1,(window.innerWidth-32)/1200))};'
       'f();addEventListener("resize",f)})()</script></body></html>')
(out / "Tetituts Brand Guide.html").write_text(doc, encoding="utf-8")
print(N, "pages,", len(doc) // 1024, "KB")
for fn, f, bn, b, use in PAIRS:
    print(f"{fn} on {bn}: {ratio(f, b):.2f}")
