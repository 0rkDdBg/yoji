#!/usr/bin/env python3
"""Draws yoji's icon and writes it to app/src-tauri/icons/: icon.icns for
macOS, icon.ico and icon.png for Windows, and drag.png, the image under the
pointer while an attachment is dragged out.

    python3 scripts/icons.py [--svg DIR]

The icon is a postage stamp with a y on it, on postal green. The 16 and 32 px
sizes draw the y heavier. The macOS icon follows Apple's grid (an 824 px body
in 1024, leaving room for the shadow). Windows draws no shape around an icon,
so there the body fills it.

Renders with headless Chromium: Playwright's, or the one in YOJI_CHROME.
--svg also keeps the SVG drawings in DIR.
"""
import math
import os
import struct
import subprocess
import sys
import tempfile
from glob import glob
from pathlib import Path

GREEN_TOP, GREEN_BOT = '#1B8B5E', '#0B6142'
PAPER = '#F5F2E8'
TINT = '#E2EDE4'
INK = '#0B6142'


def squircle(cx=512, cy=512, a=412, n=5, steps=240):
    pts = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        c, s = math.cos(t), math.sin(t)
        x = cx + a * math.copysign(abs(c) ** (2 / n), c)
        y = cy + a * math.copysign(abs(s) ** (2 / n), s)
        pts.append(f'{x:.1f},{y:.1f}')
    return 'M' + ' L'.join(pts) + 'Z'


def perforation(w, h, r, gap):
    # Half-circle bites every `gap` along the stamp's edges.
    holes = []
    nx, ny = round(w / gap), round(h / gap)
    for i in range(nx + 1):
        x = -w / 2 + i * w / nx
        holes += [(x, -h / 2), (x, h / 2)]
    for j in range(1, ny):
        y = -h / 2 + j * h / ny
        holes += [(-w / 2, y), (w / 2, y)]
    return ''.join(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r}" fill="#000"/>' for x, y in holes)


def stamp(small):
    w, h = 500, 580
    width = 84 if small else 58
    # The y's outline, caps included, spans from -118 - width / 2 to
    # 196 + width / 2, so its middle sits (196 - 118) / 2 below the stamp's
    # centre. Lift it by that much to centre it.
    scale = 1.1
    lift = (196 - 118) / 2 * scale
    glyph = (f'stroke="{INK}" stroke-width="{width}" stroke-linecap="round" '
             'stroke-linejoin="round" fill="none"')
    return f'''
<defs><mask id="perf" maskUnits="userSpaceOnUse" x="-400" y="-400" width="800" height="800">
  <rect x="{-w / 2}" y="{-h / 2}" width="{w}" height="{h}" fill="#fff"/>{perforation(w, h, 17, 50)}
</mask></defs>
<g transform="translate(512 512)">
  <g filter="url(#drop)"><rect x="{-w / 2}" y="{-h / 2}" width="{w}" height="{h}" fill="{PAPER}" mask="url(#perf)"/></g>
  <rect x="{-w / 2 + 46}" y="{-h / 2 + 46}" width="{w - 92}" height="{h - 92}" fill="{TINT}"/>
  <path transform="translate(0 {-lift:.1f}) scale({scale})"
        d="M-112,-118 L4,58 M112,-118 L-30,152 Q-52,196 -112,196" {glyph}/>
</g>
'''


def svg(small, full):
    body = squircle()
    grow = 'transform="translate(512 512) scale(1.226) translate(-512 -512)"' if full else ''
    shadow = '' if full else 'filter="url(#drop)"'
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">
<defs>
  <linearGradient id="ground" x1="0" y1="100" x2="0" y2="924" gradientUnits="userSpaceOnUse">
    <stop offset="0" stop-color="{GREEN_TOP}"/><stop offset="1" stop-color="{GREEN_BOT}"/>
  </linearGradient>
  <filter id="drop" x="-10%" y="-10%" width="120%" height="125%">
    <feDropShadow dx="0" dy="10" stdDeviation="12" flood-color="#000" flood-opacity="0.28"/>
  </filter>
  <clipPath id="body"><path d="{body}"/></clipPath>
</defs>
<g {grow}>
<path d="{body}" fill="url(#ground)" {shadow}/>
<g clip-path="url(#body)">{stamp(small)}</g>
</g>
</svg>
'''


def chrome():
    if os.environ.get('YOJI_CHROME'):
        return os.environ['YOJI_CHROME']
    found = sorted(
        path
        for cache in ('~/Library/Caches/ms-playwright', '~/.cache/ms-playwright')
        for path in glob(os.path.expanduser(cache + '/chromium_headless_shell-*/*/chrome-headless-shell'))
    )
    if not found:
        sys.exit('no headless Chromium: install Playwright\'s, or set YOJI_CHROME')
    return found[-1]


def render(drawing: Path, size: int, work: Path) -> bytes:
    page = work / f'{drawing.stem}-{size}.html'
    out = work / f'{drawing.stem}-{size}.png'
    page.write_text(f'<body style="margin:0"><img src="{drawing.name}" width="{size}" height="{size}" '
                    'style="display:block"></body>')
    subprocess.run(
        [chrome(), '--headless', '--disable-gpu', '--hide-scrollbars', '--default-background-color=00000000',
         f'--window-size={size},{size}', f'--screenshot={out}', page.as_uri()],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return out.read_bytes()


def icns(entries):
    # Each entry is a type code and a PNG.
    body = b''.join(kind + struct.pack('>I', 8 + len(png)) + png for kind, png in entries)
    return b'icns' + struct.pack('>I', 8 + len(body)) + body


def ico(pngs):
    # Takes (size, PNG) pairs. Windows has read PNG entries at every size
    # since Vista.
    head = struct.pack('<HHH', 0, 1, len(pngs))
    offset = len(head) + 16 * len(pngs)
    table, data = b'', b''
    for size, png in pngs:
        side = 0 if size >= 256 else size
        table += struct.pack('<BBBBHHII', side, side, 0, 0, 1, 32, len(png), offset + len(data))
        data += png
    return head + table + data


def main():
    out = Path(__file__).resolve().parent.parent / 'app/src-tauri/icons'
    keep = Path(sys.argv[sys.argv.index('--svg') + 1]) if '--svg' in sys.argv else None
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        drawings = {}
        for name, small, full in [('mac', False, False), ('mac-small', True, False),
                                  ('win', False, True), ('win-small', True, True)]:
            drawings[name] = work / f'{name}.svg'
            drawings[name].write_text(svg(small, full))
            if keep:
                keep.mkdir(parents=True, exist_ok=True)
                (keep / f'{name}.svg').write_text(svg(small, full))
        mac = lambda size: render(drawings['mac' if size > 64 else 'mac-small'], size, work)
        win = lambda size: render(drawings['win' if size > 32 else 'win-small'], size, work)
        # Omit 1x 16 and 32. macOS expects those as raw ARGB (ic04, ic05) and
        # renders PNG there as noise. It scales the 2x ones down instead.
        (out / 'icon.icns').write_bytes(icns([
            (b'ic11', mac(32)), (b'ic12', mac(64)),
            (b'ic07', mac(128)), (b'ic13', mac(256)), (b'ic08', mac(256)), (b'ic14', mac(512)),
            (b'ic09', mac(512)), (b'ic10', mac(1024)),
        ]))
        (out / 'icon.ico').write_bytes(ico([(s, win(s)) for s in (16, 24, 32, 48, 64, 128, 256)]))
        (out / 'icon.png').write_bytes(win(512))
        (out / 'drag.png').write_bytes(mac(48))
    print(f'wrote {out}/icon.icns, icon.ico, icon.png, drag.png')


if __name__ == '__main__':
    main()
