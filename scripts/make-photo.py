"""Make the course photo the game draws, from the original top-down photo.

    python3 scripts/make-photo.py /path/to/hole.jpeg /path/to/logo.png

Needs `cwebp` and `dwebp` (libwebp). Steps:
1. Decode the photo to raw pixels.
2. Paint the ball and its shadow off the tee mat, using a plain strip of the
   mat, since the game draws its own ball.
3. Inlay the club logo in the turf of the cup's square, keeping the turf's
   own fibers and lighting so it reads as colored turf, not a sticker.
   Crop to the course and its surroundings.
4. Write golf-client/assets/hole.webp (browser) and hole.png (native builds).
5. Write golf-client/assets/logo.rgba, the small logo for the game's title
   bar (raw pixels, so the WASM build needs no PNG decoder).
6. Write golf-client/assets/og.png, the 1200x630 picture shown on link
   previews (PNG because not every app shows WebP previews).

Geometry: 2 photo pixels = 1 world unit. The crop's top-left corner is at
photo pixel (CROP_X, CROP_Y), which is world (CROP_X / 2, CROP_Y / 2). Hole v1
in golf-core was measured from this photo in the same units.
"""

import math
import subprocess
import sys
import tempfile
from pathlib import Path

ASSETS = Path(__file__).resolve().parent.parent / "golf-client" / "assets"
CROP_X, CROP_Y, CROP_W, CROP_H = 400, 0, 1520, 1856
QUALITY = 80
# Link preview: a 1200x630 band across the photo, through the turn and cup.
OG_CROP = (0, 300, 2304, 1210)
OG_SIZE = (1200, 630)

# Ball plus its shadow on the tee mat, in photo pixels.
BALL_CENTER = (953, 1652)
BALL_COVER = 32  # fully replaced inside this radius
BALL_FEATHER = 4  # then blended out over this many pixels
# Plain rows of the mat above the ball, repeated to fill.
MAT_STRIP_TOP, MAT_STRIP_ROWS = 1580, 28

# Turf logo: center and diameter in photo pixels, in the open turf of the
# cup's square (clear of the cup at (1376, 490) and the flag).
LOGO_CENTER = (1150, 540)
LOGO_SIZE = 330
# Title-bar logo size (must match golf-client's Fonts::load).
LOGO_ICON = 160


def run(*args: str) -> None:
    subprocess.run(args, check=True)


def read_ppm(path: Path) -> tuple[int, int, int, bytearray]:
    data = bytearray(path.read_bytes())
    magic, size, maxval, _ = data.split(b"\n", 3)
    assert magic == b"P6" and maxval == b"255", "expected 8-bit binary PPM"
    w, h = map(int, size.split())
    offset = len(magic) + len(size) + len(maxval) + 3
    return w, h, offset, data


def remove_ball(w: int, offset: int, data: bytearray) -> None:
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
            i = offset + (y * w + x) * 3
            j = offset + (sy * w + x) * 3
            for k in range(3):
                data[i + k] = round(src[j + k] * a + src[i + k] * (1 - a))


def read_pam(path: Path) -> tuple[int, int, bytes]:
    data = path.read_bytes()
    head, body = data.split(b"ENDHDR\n", 1)
    fields = dict(line.split(b" ", 1) for line in head.splitlines()[1:])
    assert fields[b"DEPTH"] == b"4", "expected RGBA"
    return int(fields[b"WIDTH"]), int(fields[b"HEIGHT"]), body


def scaled_logo(logo: Path, size: int, tmp: Path) -> bytes:
    webp = tmp / f"logo{size}.webp"
    run("cwebp", "-quiet", "-lossless", "-resize", str(size), str(size), str(logo), "-o", str(webp))
    run("dwebp", "-quiet", str(webp), "-pam", "-o", str(tmp / f"logo{size}.pam"))
    w, h, rgba = read_pam(tmp / f"logo{size}.pam")
    assert (w, h) == (size, size)
    return rgba


def inlay_logo(w: int, offset: int, data: bytearray, rgba: bytes) -> None:
    """Lay the logo into the turf as if cut from colored turf: each logo color
    is shaded by the turf's own fiber and light pattern under it."""
    n = LOGO_SIZE
    x0, y0 = LOGO_CENTER[0] - n // 2, LOGO_CENTER[1] - n // 2
    lum = [[0.0] * n for _ in range(n)]
    for y in range(n):
        for x in range(n):
            i = offset + ((y0 + y) * w + x0 + x) * 3
            r, g, b = data[i], data[i + 1], data[i + 2]
            lum[y][x] = 0.299 * r + 0.587 * g + 0.114 * b
    mean = sum(map(sum, lum)) / (n * n)
    for y in range(n):
        for x in range(n):
            j = (y * n + x) * 4
            a = rgba[j + 3] / 255
            if a == 0:
                continue
            # Turf texture: brightness relative to the area's average,
            # slightly exaggerated so the fibers show through dark colors.
            shade = 1 + 1.25 * (lum[y][x] / mean - 1)
            # Logo colors as dyed turf: lifted blacks, softened whites.
            logo = [24 + rgba[j + k] * 0.78 for k in range(3)]
            # A thin darker seam where the inlay meets the turf.
            seam = 0.8 if 0.15 < a < 0.85 else 1.0
            i = offset + ((y0 + y) * w + x0 + x) * 3
            for k in range(3):
                c = min(255.0, max(0.0, logo[k] * shade * seam))
                data[i + k] = round(c * a + data[i + k] * (1 - a))


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    source, logo = Path(sys.argv[1]), Path(sys.argv[2])
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        run("cwebp", "-quiet", "-lossless", "-z", "0", str(source), "-o", str(tmp / "full.webp"))
        run("dwebp", "-quiet", str(tmp / "full.webp"), "-ppm", "-o", str(tmp / "full.ppm"))
        w, h, offset, data = read_ppm(tmp / "full.ppm")
        remove_ball(w, offset, data)
        inlay_logo(w, offset, data, scaled_logo(logo, LOGO_SIZE, tmp))
        (ASSETS / "logo.rgba").write_bytes(scaled_logo(logo, LOGO_ICON, tmp))
        (tmp / "clean.ppm").write_bytes(data)

        crop = ["-crop", str(CROP_X), str(CROP_Y), str(CROP_W), str(CROP_H)]
        webp = ASSETS / "hole.webp"
        run("cwebp", "-quiet", "-q", str(QUALITY), "-m", "6", "-sharp_yuv",
            str(tmp / "clean.ppm"), *crop, "-o", str(webp))
        run("dwebp", "-quiet", str(webp), "-o", str(ASSETS / "hole.png"))

        og = tmp / "og.webp"
        run("cwebp", "-quiet", "-q", "90", str(tmp / "clean.ppm"),
            "-crop", *map(str, OG_CROP), "-resize", *map(str, OG_SIZE), "-o", str(og))
        run("dwebp", "-quiet", str(og), "-o", str(ASSETS / "og.png"))
    for f in ("hole.webp", "hole.png", "logo.rgba", "og.png"):
        print(f"{f}: {(ASSETS / f).stat().st_size} bytes")


if __name__ == "__main__":
    main()
