"""Make the final hole's photo the game draws, from the original top-down photo.

    python3 scripts/make-final.py golf-client/assets/final.jpeg
    python3 scripts/make-final.py --small-logo golf-client/assets/final.jpeg

Needs `cwebp` and `dwebp` (libwebp). Paints the ball and its shadow off the
tee mat, since the game draws its own, then writes golf-client/assets/
final.webp (browser) and final.png (native builds).

With --small-logo, also shrinks the logo in the cage to LOGO_SCALE of its
size about LOGO_CENTER, fills where it was with the turf around it, and
writes final2.webp and final2.png instead. Hole v5 plays on final.webp; hole
v8, with the troughs scaled the same way, on final2.webp.

Geometry: 2 photo pixels = 1 world unit, from the photo's top-left corner.
Holes v5 and v8 in golf-core were measured from this photo in the same units.
"""

import math
import subprocess
import sys
import tempfile
from pathlib import Path

ASSETS = Path(__file__).resolve().parent.parent / "golf-client" / "assets"
QUALITY = 80

# Ball plus its shadow on the tee mat, in photo pixels.
BALL_CENTER = (1028, 1864)
BALL_COVER = 26  # fully replaced inside this radius
BALL_FEATHER = 4  # then blended out over this many pixels
# Plain rows of the mat above the ball, repeated to fill.
MAT_STRIP_TOP, MAT_STRIP_ROWS = 1814, 24

# The logo, in photo pixels. Must match LOGO_SCALE and LOGO_CENTER in
# golf-core's hole v8 (the centre there is in world units: half these).
LOGO_SCALE = 0.7
LOGO_CENTER = (1022, 540)
# Where the logo and its shadow are: inside the cage floor, down to the
# cage's front bar (rows BAR_TOP to BAR_BOTTOM), and the end of the arrow's
# stem just below it.
LOGO_AREA = (850, 375, 1215, 745)  # x0, y0, x1, y1
BAR_TOP, BAR_BOTTOM = 709, 721
# The turf's shading (the cage's netting) repeats every this many pixels
# across, so turf copied along a row from a multiple of it lines up.
TURF_PERIOD = 16.4
# The logo's shadow falls up to this far down and right of it; the small
# logo gets one half as long, scaled.
SHADOW_OFFSET = (14, 14)
SHADOW_DARKEN = 0.7
# Copied turf is matched in colour to this many pixels either side of it,
# and the match evened out over this many rows above and below.
BLEND = 8
SMOOTH = 8
# Joins between copied pieces are faded over this many pixels either side.
JOIN = 4


def run(*args: str) -> None:
    subprocess.run(args, check=True)


class Image:
    def __init__(self, w: int, h: int, data: bytearray) -> None:
        self.w, self.h, self.data = w, h, data

    def get(self, x: int, y: int) -> tuple[int, int, int]:
        i = (y * self.w + x) * 3
        return self.data[i], self.data[i + 1], self.data[i + 2]

    def set(self, x: int, y: int, c) -> None:
        i = (y * self.w + x) * 3
        self.data[i : i + 3] = bytes(max(0, min(255, round(v))) for v in c)

    def bilinear(self, x: float, y: float) -> tuple[float, float, float]:
        x0, y0 = int(x), int(y)
        fx, fy = x - x0, y - y0
        out = [0.0, 0.0, 0.0]
        for dx, dy, wgt in ((0, 0, (1 - fx) * (1 - fy)), (1, 0, fx * (1 - fy)),
                            (0, 1, (1 - fx) * fy), (1, 1, fx * fy)):
            c = self.get(x0 + dx, y0 + dy)
            for k in range(3):
                out[k] += c[k] * wgt
        return out[0], out[1], out[2]


def remove_ball(img: Image, src: bytes) -> None:
    w = img.w
    cx, cy = BALL_CENTER
    outer = BALL_COVER + BALL_FEATHER
    for y in range(cy - outer, cy + outer + 1):
        for x in range(cx - outer, cx + outer + 1):
            d = math.hypot(x - cx, y - cy)
            if d > outer:
                continue
            a = 1.0 if d < BALL_COVER else (outer - d) / BALL_FEATHER
            sy = MAT_STRIP_TOP + (y - cy) % MAT_STRIP_ROWS
            i, j = (y * w + x) * 3, (sy * w + x) * 3
            for k in range(3):
                img.data[i + k] = round(src[j + k] * a + src[i + k] * (1 - a))


def is_logo(c) -> bool:
    r, g, b = c
    red = r > g + 40 and r > b + 30
    white = min(r, g, b) > 165 and max(r, g, b) - min(r, g, b) < 45
    return red or white


def is_turf(c) -> bool:
    r, g, b = c
    return g > r + 12 and g > b + 12


def dilate(mask: set, r: int) -> set:
    out = set()
    for x, y in mask:
        for dy in range(-r, r + 1):
            for dx in range(-r, r + 1):
                out.add((x + dx, y + dy))
    return out


def shrink_logo(img: Image) -> None:
    x0, y0, x1, y1 = LOGO_AREA
    in_area = lambda x, y: x0 <= x < x1 and y0 <= y < y1 and not BAR_TOP <= y <= BAR_BOTTOM
    orig = Image(img.w, img.h, bytearray(img.data))
    core = {(x, y) for y in range(y0, y1) for x in range(x0, x1)
            if in_area(x, y) and is_logo(orig.get(x, y))}
    # The small logo is cut from above the bar only, so the bit of stem
    # showing below it doesn't come along.
    above_bar = {(x, y) for x, y in core if y < BAR_TOP}
    # The red and white, plus their rims and shading: anything not turf
    # next to them.
    logo = core | {(x, y) for x, y in dilate(core, 6)
                   if in_area(x, y) and not is_turf(orig.get(x, y))}
    # Then its shadow, down and right of it.
    sx, sy = SHADOW_OFFSET
    shadow = set()
    for k in range(0, sx + 1, 2):
        shadow |= {(x + k, y + round(k * sy / sx)) for x, y in logo}
    covered = dilate(shadow, 4)

    # Fill where the logo was with turf from the same row, a whole number of
    # turf repeats away, so the netting's shade carries on across it.
    def clean(x, y):
        return (x, y) not in covered and in_area(x, y) and is_turf(orig.get(x, y))

    def fillable(x, y):
        if (x, y) not in covered or not in_area(x, y):
            return False
        # Below the bar, leave the cage's post alone.
        c = orig.get(x, y)
        return y < BAR_TOP or is_logo(c) or is_turf(c)

    # Each run of the row is copied in as few pieces as it can be, each
    # from one shift, keeping the shift of the row above where that works,
    # so there are few joins; joins are faded over JOIN pixels. From the left
    # first: the netting's shadow is strongest by the cage's right side.
    shifts = [-round(k * TURF_PERIOD) for k in range(1, 30)] + [
        round(k * TURF_PERIOD) for k in range(1, 30)
    ]
    shift_at = {}

    def reach(d, y, a, b):
        x = a
        while x < b and clean(x + d, y):
            x += 1
        return x

    def fill_run(y, a, b):
        pieces = []
        x = a
        while x < b:
            best, end = None, x
            for d in shifts:
                e = reach(d, y, x, b)
                if e > end:
                    best, end = d, e
            above = shift_at.get((x, y - 1))
            if above is not None and best is not None:
                e = reach(above, y, x, b)
                if e > x and e - x >= 0.8 * (end - x):
                    best, end = above, e
            if best is None:
                x += 1  # nothing clean to copy: left as it was
                continue
            pieces.append((x, end, best))
            x = end
        for s0, e0, d in pieces:
            for x in range(s0, e0):
                img.set(x, y, orig.get(x + d, y))
                shift_at[(x, y)] = d
        for (_, e1, d1), (s2, e2, d2) in zip(pieces, pieces[1:]):
            if e1 != s2:
                continue
            lo, hi = e1 - JOIN, e1 + JOIN
            for x in range(max(a, lo), min(b, hi)):
                if clean(x + d1, y) and clean(x + d2, y):
                    t = (x - lo + 0.5) / (hi - lo)
                    c1, c2 = orig.get(x + d1, y), orig.get(x + d2, y)
                    img.set(x, y, [c1[k] * (1 - t) + c2[k] * t for k in range(3)])

    runs = []
    for y in range(y0, y1):
        x = x0
        while x < x1:
            if not fillable(x, y):
                x += 1
                continue
            a = x
            while x < x1 and fillable(x, y):
                x += 1
            fill_run(y, a, x)
            runs.append((y, a, x))

    # The copied turf was lit as it was where it came from. Shift each run's
    # colour so it meets the turf at both its ends, evened out over nearby
    # rows, so no patch shows as lighter or darker.
    def mean(y, xs):
        cs = [img.get(x, y) for x in xs if is_turf(orig.get(x, y))]
        if not cs:
            return None
        return [sum(c[k] for c in cs) / len(cs) for k in range(3)]

    fix = {}
    for y, a, b in runs:
        w = min(BLEND, max(1, (b - a) // 3))
        ends = []
        for out, inn in ((range(a - BLEND, a), range(a, a + w)), (range(b, b + BLEND), range(b - w, b))):
            o, i = mean(y, out), mean(y, inn)
            ends.append(None if o is None or i is None else [o[k] - i[k] for k in range(3)])
        left, right = ends
        left = left or right or [0.0, 0.0, 0.0]
        right = right or left
        for x in range(a, b):
            t = (x - a + 0.5) / (b - a)
            fix[(x, y)] = [left[k] + (right[k] - left[k]) * t for k in range(3)]
    for (x, y), f in fix.items():
        rows = [fix[(x, yy)] for yy in range(y - SMOOTH, y + SMOOTH + 1) if (x, yy) in fix]
        avg = [sum(r[k] for r in rows) / len(rows) for k in range(3)]
        c = img.get(x, y)
        img.set(x, y, [c[k] + avg[k] for k in range(3)])
    # Fade each run's ends into the turf beside it.
    for y, a, b in runs:
        for x in list(range(a, min(b, a + JOIN))) + list(range(max(a, b - JOIN), b)):
            if not is_turf(orig.get(x, y)):
                continue
            t = (min(x - a, b - 1 - x) + 0.5) / JOIN
            c, o = img.get(x, y), orig.get(x, y)
            img.set(x, y, [c[k] * t + o[k] * (1 - t) for k in range(3)])

    # The logo again, smaller, with its shadow.
    near_top = dilate(above_bar, 6)
    logo = {(x, y) for x, y in logo if y < BAR_TOP and (x, y) in near_top}
    soft = dilate(logo, 1)
    cx, cy = LOGO_CENTER
    s = LOGO_SCALE
    back = lambda x, y: (cx + (x - cx) / s, cy + (y - cy) / s)
    nx0, ny0 = int(cx + (x0 - cx) * s) - 2, int(cy + (y0 - cy) * s) - 2
    nx1, ny1 = int(cx + (x1 - cx) * s) + 2, int(cy + (y1 - cy) * s) + 2
    drop = (round(sx * s / 2), round(sy * s / 2))
    for y in range(ny0, ny1):
        for x in range(nx0, nx1):
            qx, qy = back(x - drop[0], y - drop[1])
            if (round(qx), round(qy)) in logo:
                img.set(x, y, [v * SHADOW_DARKEN for v in img.get(x, y)])
    for y in range(ny0, ny1):
        for x in range(nx0, nx1):
            qx, qy = back(x, y)
            # Covered by the logo: how many of the 4 source pixels around.
            near = [(int(qx) + dx, int(qy) + dy) for dx in (0, 1) for dy in (0, 1)]
            a = sum(p in soft for p in near) / 4
            if a == 0:
                continue
            logo_c = orig.bilinear(qx, qy)
            here = img.get(x, y)
            img.set(x, y, [logo_c[k] * a + here[k] * (1 - a) for k in range(3)])


def main() -> None:
    args = sys.argv[1:]
    small = "--small-logo" in args
    args = [a for a in args if a != "--small-logo"]
    if len(args) != 1:
        sys.exit(__doc__)
    name = "final2" if small else "final"
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        run("cwebp", "-quiet", "-lossless", "-z", "0", args[0], "-o", str(tmp / "full.webp"))
        run("dwebp", "-quiet", str(tmp / "full.webp"), "-ppm", "-o", str(tmp / "full.ppm"))
        raw = (tmp / "full.ppm").read_bytes()
        magic, size, maxval, body = raw.split(b"\n", 3)
        assert magic == b"P6" and maxval == b"255", "expected 8-bit binary PPM"
        w, h = map(int, size.split())
        img = Image(w, h, bytearray(body))
        remove_ball(img, body)
        if small:
            shrink_logo(img)

        (tmp / "clean.ppm").write_bytes(b"\n".join([magic, size, maxval, bytes(img.data)]))
        webp = ASSETS / f"{name}.webp"
        run("cwebp", "-quiet", "-q", str(QUALITY), "-m", "6", "-sharp_yuv",
            str(tmp / "clean.ppm"), "-o", str(webp))
        run("dwebp", "-quiet", str(webp), "-o", str(ASSETS / f"{name}.png"))
    for f in (f"{name}.webp", f"{name}.png"):
        print(f"{f}: {(ASSETS / f).stat().st_size} bytes")


if __name__ == "__main__":
    main()
