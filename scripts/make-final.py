"""Make the final hole's photo the game draws, from the original top-down photo.

    python3 scripts/make-final.py golf-client/assets/final.jpeg

Needs `cwebp` and `dwebp` (libwebp). Paints the ball and its shadow off the
tee mat, since the game draws its own, then writes golf-client/assets/
final.webp (browser) and final.png (native builds).

Geometry: 2 photo pixels = 1 world unit, from the photo's top-left corner.
Hole v5 in golf-core was measured from this photo in the same units.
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


def run(*args: str) -> None:
    subprocess.run(args, check=True)


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        run("cwebp", "-quiet", "-lossless", "-z", "0", sys.argv[1], "-o", str(tmp / "full.webp"))
        run("dwebp", "-quiet", str(tmp / "full.webp"), "-ppm", "-o", str(tmp / "full.ppm"))
        raw = (tmp / "full.ppm").read_bytes()
        magic, size, maxval, body = raw.split(b"\n", 3)
        assert magic == b"P6" and maxval == b"255", "expected 8-bit binary PPM"
        w = int(size.split()[0])
        src, data = body, bytearray(body)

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
                    data[i + k] = round(src[j + k] * a + src[i + k] * (1 - a))

        (tmp / "clean.ppm").write_bytes(b"\n".join([magic, size, maxval, bytes(data)]))
        webp = ASSETS / "final.webp"
        run("cwebp", "-quiet", "-q", str(QUALITY), "-m", "6", "-sharp_yuv",
            str(tmp / "clean.ppm"), "-o", str(webp))
        run("dwebp", "-quiet", str(webp), "-o", str(ASSETS / "final.png"))
    for f in ("final.webp", "final.png"):
        print(f"{f}: {(ASSETS / f).stat().st_size} bytes")


if __name__ == "__main__":
    main()
