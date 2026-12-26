#!/usr/bin/env python3
"""Writes the three SVG fixtures: icon.svg, illustration.svg, large.svg (a small icon, a busy illustration, a 2 MB drawing), for tests and screenshots (#105).

Deterministic: a fixed seed, so every run writes the same bytes."""
import math
import random
import sys
from pathlib import Path

out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parent


def color(r):
    return "#%02x%02x%02x" % (r.randrange(256), r.randrange(256), r.randrange(256))


def blob(r, w, h):
    cx, cy = r.uniform(0, w), r.uniform(0, h)
    n = r.randrange(5, 9)
    rad = r.uniform(8, 60)
    pts = []
    for i in range(n):
        a = 2 * math.pi * i / n
        d = rad * r.uniform(0.6, 1.2)
        pts.append((cx + d * math.cos(a), cy + d * math.sin(a)))
    d = "M%.2f %.2f" % pts[0]
    for i in range(n):
        p1, p2 = pts[i], pts[(i + 1) % n]
        c1 = (p1[0] + r.uniform(-20, 20), p1[1] + r.uniform(-20, 20))
        c2 = (p2[0] + r.uniform(-20, 20), p2[1] + r.uniform(-20, 20))
        d += "C%.2f %.2f %.2f %.2f %.2f %.2f" % (*c1, *c2, *p2)
    return d + "Z"


def scene(path, paths, w, h, seed):
    r = random.Random(seed)
    body = [f'<rect width="{w}" height="{h}" fill="#f4f1ea"/>']
    for _ in range(paths):
        body.append(
            f'<path d="{blob(r, w, h)}" fill="{color(r)}" fill-opacity="{r.uniform(0.3, 1):.2f}" '
            f'stroke="{color(r)}" stroke-width="{r.uniform(0.5, 3):.1f}"/>'
        )
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">\n' + "\n".join(body) + "\n</svg>\n"
    (out / path).write_text(svg)
    print(path, len(svg.encode()), "bytes,", paths, "paths")


icon = (
    '<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">\n'
    '<circle cx="32" cy="32" r="28" fill="#2b63c6"/>\n'
    '<path d="M18 34l10 10 18-22" fill="none" stroke="#fff" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/>\n'
    "</svg>\n"
)
(out / "icon.svg").write_text(icon)
print("icon.svg", len(icon.encode()), "bytes")
scene("illustration.svg", 520, 1200, 800, 2)
scene("large.svg", 5400, 4000, 3000, 3)
