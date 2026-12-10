"""Make the windmill hole's pictures from two top-down photos of it: one
without sails and one with them, otherwise the same pixel for pixel.

    python3 scripts/make-hole2.py "golf-client/assets/no sail.jpeg" "golf-client/assets/hole 2.jpeg"

Needs `cwebp` and `dwebp` (libwebp). Writes to golf-client/assets/:
- hole2.webp (browser) and hole2.png (native builds): the photo without
  sails, with the ball painted off the tee mat, since the game draws its own.
- sail.webp and sail.png: the game's turning sails, cut from the photo with
  them. Left, one sail turned to point straight down from the hub, which is
  at (SAIL_HUB_U, 0); the game draws it four times, a quarter turn apart.
  Right, the round hub cap, centred in a HUB_SIZE square, drawn over them.

Geometry: 2 photo pixels = 1 world unit, from the photo's top-left corner.
Hole v3 in golf-core was measured from this photo in the same units.
"""

import math
import subprocess
import sys
import tempfile
from pathlib import Path

ASSETS = Path(__file__).resolve().parent.parent / "golf-client" / "assets"
QUALITY = 80

# Ball plus its shadow on the tee mat, in photo pixels.
BALL_CENTER = (906, 1874)
BALL_COVER = 30  # fully replaced inside this radius
BALL_FEATHER = 4  # then blended out over this many pixels
# Plain rows of the mat above the ball, repeated to fill.
MAT_STRIP_TOP, MAT_STRIP_ROWS = 1818, 24

# The sails' hub, and the sail used: the one pointing down and right, whose
# stock runs at this angle from straight down toward +x.
HUB = (972.0, 1005.0)
SAIL_ANGLE = math.radians(31.3)
# The sail's box, across its stock (u, along (cos a, -sin a)) and along it
# (v, from the hub): the sprite is SAIL_W by SAIL_H.
SAIL_U = (-40, 30)
SAIL_H = 305
# The lattice frame lies inside these, and the stock, from the hub to the
# frame, inside STOCK_U. The frame's u range must match golf-core's hole v3
# blade_offset and blade_half_width (in world units, half these).
FRAME_U, FRAME_V = (-35, 25), (40, 300)
STOCK_U = (-7, 5)
# The hub cap: opaque out to HUB_R, then fading over HUB_FEATHER.
HUB_SIZE, HUB_R, HUB_FEATHER = 48, 19, 2.5


def run(*args: str) -> None:
    subprocess.run(args, check=True)


def read_ppm(path: Path) -> tuple[int, int, bytes]:
    data = path.read_bytes()
    magic, size, maxval, body = data.split(b"\n", 3)
    assert magic == b"P6" and maxval == b"255", "expected 8-bit binary PPM"
    w, h = map(int, size.split())
    return w, h, body


def decode(src: Path, tmp: Path, name: str) -> tuple[int, int, bytes]:
    run("cwebp", "-quiet", "-lossless", "-z", "0", str(src), "-o", str(tmp / f"{name}.webp"))
    run("dwebp", "-quiet", str(tmp / f"{name}.webp"), "-ppm", "-o", str(tmp / f"{name}.ppm"))
    return read_ppm(tmp / f"{name}.ppm")


def remove_ball(w: int, data: bytearray) -> None:
    src = bytes(data)
    cx, cy = BALL_CENTER
    outer = BALL_COVER + BALL_FEATHER
    for y in range(cy - outer, cy + outer + 1):
        for x in range(cx - outer, cx + outer + 1):
            d = math.hypot(x - cx, y - cy)
            if d > outer:
                continue
            a = 1.0 if d < BALL_COVER else (outer - d) / BALL_FEATHER
            sy = MAT_STRIP_TOP + (y - cy) % MAT_STRIP_ROWS
            i = (y * w + x) * 3
            j = (sy * w + x) * 3
            for k in range(3):
                data[i + k] = round(src[j + k] * a + src[i + k] * (1 - a))


def sample(img: bytes, w: int, x: float, y: float) -> list[float]:
    """Bilinear sample of an RGB image."""
    x0, y0 = int(x), int(y)
    fx, fy = x - x0, y - y0
    out = []
    for k in range(3):
        p = lambda xx, yy: img[(yy * w + xx) * 3 + k]
        out.append(
            p(x0, y0) * (1 - fx) * (1 - fy)
            + p(x0 + 1, y0) * fx * (1 - fy)
            + p(x0, y0 + 1) * (1 - fx) * fy
            + p(x0 + 1, y0 + 1) * fx * fy
        )
    return out


def sail_alpha(u: int, v: int, rgb: list[float], plain: list[float]) -> float:
    """How much of a sail pixel is sail: the stock from the hub to the frame,
    and in the frame's box the light, colorless lattice that differs from the
    photo without sails (so the gaps, and the sails' shadows, are left out)."""
    if STOCK_U[0] <= u <= STOCK_U[1] and v < FRAME_V[0]:
        return 1.0
    if not (FRAME_U[0] <= u <= FRAME_U[1] and FRAME_V[0] <= v <= FRAME_V[1]):
        return 0.0
    diff = sum(abs(rgb[k] - plain[k]) for k in range(3))
    lum = 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]
    sat = max(rgb) - min(rgb)
    clamp = lambda t: min(1.0, max(0.0, t))
    return clamp((diff - 60) / 80) * clamp((lum - 120) / 50) * clamp(1 - (sat - 40) / 40)


def sail_atlas(w: int, sails: bytes, plain: bytes) -> tuple[int, int, bytearray]:
    sw = SAIL_U[1] - SAIL_U[0]
    aw, ah = sw + HUB_SIZE, SAIL_H
    out = bytearray(aw * ah * 4)
    hx, hy = HUB
    d = (math.sin(SAIL_ANGLE), math.cos(SAIL_ANGLE))
    n = (math.cos(SAIL_ANGLE), -math.sin(SAIL_ANGLE))
    for v in range(SAIL_H):
        for col in range(sw):
            u = col + SAIL_U[0]
            x, y = hx + v * d[0] + u * n[0], hy + v * d[1] + u * n[1]
            rgb = sample(sails, w, x, y)
            a = sail_alpha(u, v, rgb, sample(plain, w, x, y))
            i = (v * aw + col) * 4
            out[i : i + 4] = bytes([*(round(c) for c in rgb), round(a * 255)])
    c = HUB_SIZE / 2
    for y in range(HUB_SIZE):
        for x in range(HUB_SIZE):
            r = math.hypot(x + 0.5 - c, y + 0.5 - c)
            a = min(1.0, max(0.0, (HUB_R + HUB_FEATHER - r) / HUB_FEATHER))
            rgb = sample(sails, w, hx - c + x + 0.5, hy - c + y + 0.5)
            i = (y * aw + sw + x) * 4
            out[i : i + 4] = bytes([*(round(k) for k in rgb), round(a * 255)])
    return aw, ah, out


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    plain_src, sails_src = Path(sys.argv[1]), Path(sys.argv[2])
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        w, h, plain = decode(plain_src, tmp, "plain")
        sw, sh, sails = decode(sails_src, tmp, "sails")
        assert (w, h) == (sw, sh), "the two photos must be the same size"

        clean = bytearray(plain)
        remove_ball(w, clean)
        (tmp / "clean.ppm").write_bytes(b"P6\n%d %d\n255\n" % (w, h) + clean)
        webp = ASSETS / "hole2.webp"
        run("cwebp", "-quiet", "-q", str(QUALITY), "-m", "6", "-sharp_yuv",
            str(tmp / "clean.ppm"), "-o", str(webp))
        run("dwebp", "-quiet", str(webp), "-o", str(ASSETS / "hole2.png"))

        aw, ah, atlas = sail_atlas(w, sails, plain)
        pam = tmp / "sail.pam"
        pam.write_bytes(
            b"P7\nWIDTH %d\nHEIGHT %d\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n"
            % (aw, ah) + atlas
        )
        run("cwebp", "-quiet", "-lossless", "-exact", str(pam), "-o", str(ASSETS / "sail.webp"))
        run("dwebp", "-quiet", str(ASSETS / "sail.webp"), "-o", str(ASSETS / "sail.png"))
    for f in ("hole2.webp", "hole2.png", "sail.webp", "sail.png"):
        print(f"{f}: {(ASSETS / f).stat().st_size} bytes")


if __name__ == "__main__":
    main()
