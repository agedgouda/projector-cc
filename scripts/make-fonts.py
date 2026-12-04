"""Make the small game fonts from the Playfair Display source font.

Writes static Regular (400) and Bold (700) instances, cut down to printable
ASCII with no hinting, to golf-client/assets/fonts/. Needs fonttools:

    python3 -m venv .venv && .venv/bin/pip install fonttools
    .venv/bin/python scripts/make-fonts.py

License: Playfair Display is under the SIL Open Font License 1.1 with the
Reserved Font Name "Playfair Display". A subset is a modified version, so the
output fonts are renamed and must not use that name. OFL.txt ships alongside.
"""

from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

FONTS = Path(__file__).resolve().parent.parent / "golf-client" / "assets" / "fonts"
SOURCE = FONTS / "PlayfairDisplay.ttf"
FAMILY = "Golf Serif"
STYLES = {"Regular": 400, "Bold": 700}

# Names that carry the family name; everything else (copyright, license) is kept.
FAMILY_NAME_IDS = {1, 2, 3, 4, 6, 16, 17, 21, 22, 25}


def rename(font: TTFont, style: str) -> None:
    name = font["name"]
    name.names = [n for n in name.names if n.nameID not in FAMILY_NAME_IDS]
    ps = f"{FAMILY.replace(' ', '')}-{style}"
    for name_id, text in {
        1: FAMILY,
        2: style,
        3: f"{ps};subset",
        4: f"{FAMILY} {style}",
        6: ps,
    }.items():
        name.setName(text, name_id, 3, 1, 0x409)  # Windows, Unicode BMP, en-US
        name.setName(text, name_id, 1, 0, 0)  # Mac, Roman, English


def main() -> None:
    for style, weight in STYLES.items():
        font = TTFont(SOURCE)
        font = instancer.instantiateVariableFont(font, {"wght": weight})
        if "DSIG" in font:
            del font["DSIG"]

        options = subset.Options()
        options.hinting = False
        options.desubroutinize = True
        options.layout_features = ["kern"]
        options.name_IDs = ["*"]
        options.notdef_outline = True
        subsetter = subset.Subsetter(options)
        subsetter.populate(unicodes=range(0x20, 0x7F))
        subsetter.subset(font)

        rename(font, style)
        out = FONTS / f"GolfSerif-{style}.ttf"
        font.save(out)
        print(f"{out.name}: {out.stat().st_size} bytes")


if __name__ == "__main__":
    main()
