#!/usr/bin/env -S uv run --quiet
# /// script
# requires-python = ">=3.11"
# dependencies = ["shapely==2.1.2"]
# ///
"""Draw the supadog mark from the golden ratio.

Every radius, and the gap between ear and head, is a power of phi. Neighbours in the series
18, 11, 7, 4 are phi apart:

    skull  phi^6 = 17.9
    ear    phi^5 = 11.1   also the curve of the brow and of the throat
    nose   phi^4 =  6.9
    gap    phi^3 =  4.2   also the top of the ear and the chin

Positions are sums of the same powers. The mark comes in two parts, because the ear moves.

    uv run scripts/make-logo.py          write the SVG files, the PNG and the macOS icon
    uv run scripts/make-logo.py --guide  also write logo-guide.svg, with the circles drawn in
"""

import math
import pathlib
import shutil
import subprocess
import sys
import tempfile

from shapely import affinity
from shapely.geometry import Point, Polygon
from shapely.ops import unary_union

OUT = pathlib.Path(__file__).parent.parent / "crates/supadog-ui/assets/logo"
SIZE = 96
MARGIN = 3
QUARTER = 64  # Points per quarter circle, before arcs are found again.
PHI = (1 + math.sqrt(5)) / 2
R1, R2, R3, R4, R5, R6, R7 = (PHI**n for n in range(1, 8))

# (x, y, radius), with the middle of the skull at zero and y pointing down.
SKULL = (0, 0, R6)
SNOUT = (0, R3, R5)
NOSE = (R7, R3, R4)
CHIN = (R7 - R2, R5, R3)
EAR_TOP = (-R4 - R2, -R5 - R1, R3)
EAR_END = (-R6, R5, R5)
GAP = R3
NECK = [(-R5, 0), (R5, 0), (R5 + R2, R7 + R5), (-R5 - R2, R7 + R5)]


def circle(c):
    return Point(c[0], c[1]).buffer(c[2], quad_segs=QUARTER)


def hull(*circles):
    return unary_union([circle(c) for c in circles]).convex_hull


def grow(shape, by):
    return shape.buffer(by, quad_segs=QUARTER)


def build():
    dog = unary_union([circle(SKULL), hull(SNOUT, NOSE, CHIN), Polygon(NECK)])
    dog = grow(grow(dog, R5), -R5)  # Inner corners: brow and throat.
    dog = grow(grow(dog, -R2), R2)  # Outer corners: the base of the neck.
    ear = hull(EAR_TOP, EAR_END)
    head = grow(grow(dog.difference(grow(ear, GAP)), -R1), R1)
    if hasattr(head, "geoms"):
        head = max(head.geoms, key=lambda g: g.area)
    return head, ear


def around(a, b, c):
    """Middle and radius of the circle through three points."""
    d = 2 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]))
    if abs(d) < 1e-9:
        return None
    sq = [p[0] ** 2 + p[1] ** 2 for p in (a, b, c)]
    x = (sq[0] * (b[1] - c[1]) + sq[1] * (c[1] - a[1]) + sq[2] * (a[1] - b[1])) / d
    y = (sq[0] * (c[0] - b[0]) + sq[1] * (a[0] - c[0]) + sq[2] * (b[0] - a[0])) / d
    return x, y, math.hypot(a[0] - x, a[1] - y)


def outline(shape):
    """SVG path of straight lines and true arcs."""
    points = []
    for p in shape.exterior.coords[:-1]:
        if not points or math.dist(p, points[-1]) > 0.02:
            points.append(p)
    # Start after the longest straight line, so that no arc is cut in two.
    longest = max(range(len(points)), key=lambda i: math.dist(points[i - 1], points[i]))
    points = points[longest:] + points[:longest]
    text = lambda p: f"{p[0]:.2f} {p[1]:.2f}"
    path, i = "M" + text(points[0]), 0
    while i < len(points) - 1:
        end = next((e for e in range(len(points) - 1, i + 3, -1) if is_arc(points[i : e + 1])), None)
        if end is None:
            i += 1
            path += "L" + text(points[i])
            continue
        a, b, c = points[i], points[(i + end) // 2], points[end]
        _, _, r = around(a, b, c)
        turn = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        steps = (math.dist(points[k], points[k + 1]) for k in range(i, end))
        swept = sum(2 * math.asin(min(1, step / 2 / r)) for step in steps)
        path += f"A{r:.2f} {r:.2f} 0 {int(swept > math.pi)} {int(turn > 0)} {text(c)}"
        i = end
    return path + "Z"


def is_arc(points):
    """Whether close-set points lie on one circle, to a twentieth of a unit."""
    ring = around(points[0], points[len(points) // 2], points[-1])
    return (
        ring is not None
        and ring[2] < SIZE
        and all(abs(math.dist(p, ring[:2]) - ring[2]) < 0.05 for p in points)
        and all(math.dist(p, q) < ring[2] * 0.1 for p, q in zip(points, points[1:]))
    )


def svg(title, body, size=SIZE):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
        f'viewBox="0 0 {size} {size}"><title>{title}</title>{body}</svg>\n'
    )


def main():
    head, ear = build()
    x0, y0, x1, y1 = unary_union([head, ear]).bounds
    scale = (SIZE - 2 * MARGIN) / max(x1 - x0, y1 - y0)
    middle = ((x0 + x1) / 2, (y0 + y1) / 2)
    place = lambda p: tuple(SIZE / 2 + (v - m) * scale for v, m in zip(p, middle))

    def fit(shape):
        shape = affinity.scale(shape, scale, scale, origin=middle)
        return affinity.translate(shape, SIZE / 2 - middle[0], SIZE / 2 - middle[1])

    paths = {"head": outline(fit(head)), "ear": outline(fit(ear))}
    both = "".join(f'<path id="{name}" d="{d}"/>' for name, d in paths.items())
    (OUT / "supadog.svg").write_text(svg("supadog", both))
    for name, d in paths.items():
        (OUT / f"supadog-{name}.svg").write_text(svg(f"supadog {name}", f'<path d="{d}"/>'))

    # The mark is as wide as the plate divided by phi.
    plate, wide = 824, 824 / PHI
    zoom = wide / (SIZE - 2 * MARGIN)
    corner = 512 - SIZE / 2 * zoom
    icon = (
        f'<rect x="100" y="100" width="{plate}" height="{plate}" rx="186" fill="#242424"/>'
        f'<g transform="translate({corner:.2f} {corner:.2f}) scale({zoom:.4f})" fill="#f5f0e8">{both}</g>'
    )
    (OUT / "app-icon.svg").write_text(svg("supadog app icon", icon, 1024))
    raster()

    hinge = place(EAR_TOP)
    print(f"ear turns around {hinge[0] / SIZE:.4f}, {hinge[1] / SIZE:.4f} of the mark")

    if "--guide" in sys.argv:
        rings = [SKULL, SNOUT, NOSE, CHIN, EAR_TOP, EAR_END, (*EAR_END[:2], EAR_END[2] + GAP)]
        lines = "".join(
            '<circle cx="{:.2f}" cy="{:.2f}" r="{:.2f}"/>'.format(*place(c), c[2] * scale) for c in rings
        )
        guide = f'<g fill-opacity=".16">{both}</g><g fill="none" stroke="#8a5a12" stroke-width=".4">{lines}</g>'
        pathlib.Path("logo-guide.svg").write_text(svg("supadog construction", guide))


def raster():
    """PNG and macOS icon, where the tools for them exist."""
    if not (shutil.which("magick") and shutil.which("iconutil")):
        return print("PNG and icon left as they are: they need ImageMagick on macOS")
    png = OUT / "app-icon.png"
    subprocess.run(["magick", "-background", "none", OUT / "app-icon.svg", "-strip", png], check=True)
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder) / "supadog.iconset"
        folder.mkdir()
        for edge in (16, 32, 128, 256, 512):
            for factor, name in ((1, ""), (2, "@2x")):
                side = str(edge * factor)
                out = folder / f"icon_{edge}x{edge}{name}.png"
                subprocess.run(["sips", "-z", side, side, png, "--out", out], check=True, capture_output=True)
        subprocess.run(["iconutil", "-c", "icns", folder, "-o", OUT / "supadog.icns"], check=True)


if __name__ == "__main__":
    main()
