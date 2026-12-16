#!/usr/bin/env python3
"""Draws the J-MOUNT sidebar symbol drafts as SF Symbol template SVGs (symbols/*.svg), from the same shapes as the
menu icon in make-icons.js (cloud = left/right lobe r175 at (297|727,607), top lobe r230 at (512,472), flat bottom y=782;
J = stroked hook, cx=472 r=70 top=418 mid=598). Design space 1024, y down. Usage: python3 make-symbols.py [outDir]"""
import math, sys, os
LC, TC, RC = (297, 607), (512, 472), (727, 607)   # lobe centres
RL, RT, BOT = 175, 230, 782

def cloud_path(shrink=0, ccw=False):
    """Outline of the cloud, every edge pulled inward by `shrink` (same centres, smaller radii, higher bottom)."""
    rl, rt, bot = RL - shrink, RT - shrink, BOT - shrink
    (x0, y0), (x1, y1) = LC, TC
    d = math.hypot(x1 - x0, y1 - y0); a = (rl * rl - rt * rt + d * d) / (2 * d); h = math.sqrt(rl * rl - a * a)
    mx, my = x0 + a * (x1 - x0) / d, y0 + a * (y1 - y0) / d
    ix, iy = mx + h * (y1 - y0) / d, my - h * (x1 - x0) / d      # upper-left intersection
    if iy > my + 1e-9 and False: pass
    cands = [(mx + s * h * (y1 - y0) / d, my - s * h * (x1 - x0) / d) for s in (1, -1)]
    ix, iy = min(cands, key=lambda p: p[1])
    f = lambda v: f"{v:.2f}".rstrip('0').rstrip('.')
    jx = 1024 - ix
    # left lobe: bottom tangent (297,bot) -> intersection; clockwise on screen. angle of ix,iy seen from LC:
    ang = math.degrees(math.atan2(iy - LC[1], ix - LC[0])) % 360     # bottom = 90, left = 180, top = 270
    large_l = 1 if (ang - 90) % 360 > 180 else 0
    angt = math.degrees(math.atan2(iy - TC[1], ix - TC[0])) % 360
    angt2 = math.degrees(math.atan2(iy - TC[1], jx - TC[0])) % 360
    large_t = 1 if (angt2 - angt) % 360 > 180 else 0
    angr = math.degrees(math.atan2(iy - RC[1], jx - RC[0])) % 360
    large_r = 1 if (90 - angr) % 360 > 180 else 0
    s = (f"M{f(LC[0])} {f(bot)} A{f(rl)} {f(rl)} 0 {large_l} 1 {f(ix)} {f(iy)} "
         f"A{f(rt)} {f(rt)} 0 {large_t} 1 {f(jx)} {f(iy)} "
         f"A{f(rl)} {f(rl)} 0 {large_r} 1 {f(RC[0])} {f(bot)} Z")
    return reverse(s) if ccw else s

def reverse(path):   # only for the closed paths above: re-emit them counter-clockwise
    import re
    toks = re.findall(r"[MAZ]|-?[\d.]+", path); i = 0; pts = []; arcs = []
    # M x y, A rx ry rot large sweep x y ...
    assert toks[0] == 'M'; cur = (toks[1], toks[2]); i = 3; start = cur
    segs = []
    while toks[i] == 'A':
        rx, ry, rot, lg, sw, x, y = toks[i + 1:i + 8]; segs.append((cur, (x, y), rx, ry, lg)); cur = (x, y); i += 8
    out = f"M{start[0]} {start[1]}"
    for (p0, p1, rx, ry, lg) in reversed(segs):
        out += f" A{rx} {ry} 0 {lg} 0 {p0[0]} {p0[1]}"
        # (the first segment starts at `start`, which is also where the last ends)
    # reversed walk begins at the end of the last segment == start, so path is consistent
    return out + " Z"

def j_path(w=76, ccw=False):
    """Outline of the J stroke (round caps), cx=472 r=70 top=418 mid=598, stroke width w."""
    cx, r, top, mid = 472, 70, 418, 598; o, i, h = r + w / 2, r - w / 2, w / 2
    f = lambda v: f"{v:.2f}".rstrip('0').rstrip('.')
    cw = (f"M{f(cx+o)} {top} L{f(cx+o)} {mid} A{f(o)} {f(o)} 0 0 1 {f(cx-o)} {mid} "
          f"A{f(h)} {f(h)} 0 0 1 {f(cx-i)} {mid} A{f(i)} {f(i)} 0 0 0 {f(cx+i)} {mid} L{f(cx+i)} {top} "
          f"A{f(h)} {f(h)} 0 0 1 {f(cx+o)} {top} Z")
    if not ccw: return cw
    return (f"M{f(cx+o)} {top} A{f(h)} {f(h)} 0 0 0 {f(cx+i)} {top} L{f(cx+i)} {mid} A{f(i)} {f(i)} 0 0 1 {f(cx-i)} {mid} "
            f"A{f(h)} {f(h)} 0 0 0 {f(cx-o)} {mid} A{f(o)} {f(o)} 0 0 0 {f(cx+o)} {mid} Z")

def bar(x0, x1, y, t):   # horizontal bar with round ends
    r = t / 2; f = lambda v: f"{v:.2f}".rstrip('0').rstrip('.')
    return f"M{f(x0+r)} {f(y-r)} L{f(x1-r)} {f(y-r)} A{f(r)} {f(r)} 0 0 1 {f(x1-r)} {f(y+r)} L{f(x0+r)} {f(y+r)} A{f(r)} {f(r)} 0 0 1 {f(x0+r)} {f(y-r)} Z"

W_OUT = 62     # outline weight (design units) of drafts A and C; J keeps the weight of the menu icon in B
DRAFTS = {
    # name: (list of path strings, y-extent (top, bottom) in design space, x extent)
    "A": ([cloud_path(0), cloud_path(W_OUT, ccw=True), j_path(W_OUT + 6)], (242, 782)),
    "B": ([cloud_path(0), j_path(76, ccw=True)], (242, 782)),
    # C: outline cloud, J, a short stem and a bar with round ends below (like the system drive symbol's line below)
    "C": ([cloud_path(0), cloud_path(W_OUT, ccw=True), j_path(W_OUT + 6), f"M{512-W_OUT/2} 782 L{512+W_OUT/2} 782 L{512+W_OUT/2} 852 L{512-W_OUT/2} 852 Z",
           bar(232, 792, 872, W_OUT)], (242, 903)),
}
NAMES = {"A": "jmount.cloud.outline", "B": "jmount.cloud.fill", "C": "jmount.cloud.base"}

def svg(key):
    paths, (top, bot) = DRAFTS[key]
    # Template 3.0 layout: rows S/M/L (baselines 696/1126/1556), columns by weight; only Regular is drawn here.
    # Glyph scale: a Regular-M cloud ~ 90 units wide... S/L are about 0.83x / 1.2x of M.
    base, cx, X = 0.165, 512, 1406
    rows = {"S": (696, 0.83), "M": (1126, 1.0), "L": (1556, 1.2)}
    guides = ""; groups = ""
    for sz, (y, k) in rows.items():
        sc = base * k; tx = -cx * sc
        minx, maxx = 122 * sc + tx, 902 * sc + tx          # cloud extent (the base of draft C is narrower)
        groups += (f'  <g id="Regular-{sz}" transform="matrix(1 0 0 1 {X} {y})">\n'
                   f'   <path transform="translate({tx:.2f} {-bot*sc:.2f}) scale({sc:.5f})" d="{" ".join(paths)}"/>\n  </g>\n')
        guides += (f' <line id="Baseline-{sz}" stroke="#27AAE1" stroke-width="0.5" x1="263" x2="3036" y1="{y}" y2="{y}"/>\n'
                   f' <line id="Capline-{sz}" stroke="#27AAE1" stroke-width="0.5" x1="263" x2="3036" y1="{y-70.46}" y2="{y-70.46}"/>\n'
                   f' <line id="Left-margin-Regular-{sz}" stroke="#00AEEF" stroke-width="0.5" x1="{X+minx:.2f}" x2="{X+minx:.2f}" y1="{y-90}" y2="{y+10}"/>\n'
                   f' <line id="Right-margin-Regular-{sz}" stroke="#00AEEF" stroke-width="0.5" x1="{X+maxx:.2f}" x2="{X+maxx:.2f}" y1="{y-90}" y2="{y+10}"/>\n')
    return ('<?xml version="1.0" encoding="UTF-8"?>\n<!--Draft symbol %s for J-MOUNT, drawn by make-symbols.py from make-icons.js shapes.-->\n'
            '<svg version="1.1" xmlns="http://www.w3.org/2000/svg" width="3300" height="2200">\n'
            ' <g id="Notes"><rect height="2200" opacity="0" width="3300" x="0" y="0"/></g>\n'
            ' <g id="Guides">\n%s </g>\n <g id="Symbols">\n%s </g>\n</svg>\n') % (key, guides, groups)

if __name__ == "__main__":
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "symbols")
    os.makedirs(out, exist_ok=True)
    for k, n in NAMES.items():
        open(os.path.join(out, n + ".svg"), "w").write(svg(k))
    print("symbols written to", out)
