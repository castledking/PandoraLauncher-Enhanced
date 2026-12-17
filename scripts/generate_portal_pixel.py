# /// script
# requires-python = ">=3.10"
# dependencies = ["fonttools==4.61.1"]
# ///
"""Build the optional launcher font from Pandora's original Quickplay glyphs.

Regenerate with `uv run scripts/generate_portal_pixel.py`.
The Rust table remains the source for Quickplay's nameplate glyphs.
"""

import re
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.misc.timeTools import timestampSinceEpoch
from fontTools.pens.ttGlyphPen import TTGlyphPen

ROOT = Path(__file__).resolve().parents[1]
BITMAPS = ROOT / "crates/frontend/src/pixel_font.rs"
OUTPUT = ROOT / "assets/fonts/PortalPixel-Regular.ttf"
FAMILY = "Portal Pixel"
CELL = 100

# Additional glyphs for settings and other launcher text.
PUNCTUATION = {
    "!": "# # # # # . # .",
    '"': "#.# #.# #.# ... ... ... ... ...",
    "#": ".#.#. .#.#. ##### .#.#. ##### .#.#. .#.#. .....",
    "$": "..#.. .#### #.#.. .###. ..#.# ####. ..#.. .....",
    "%": "##..# ##..# ...#. ..#.. .#... #..## #..## .....",
    "&": ".##.. #..#. #.#.. .#... #.#.# #..#. .##.# .....",
    "'": "# # # . . . . .",
    "(": "..# .#. .#. #.. .#. .#. ..# ...",
    ")": "#.. .#. .#. ..# .#. .#. #.. ...",
    "+": "..... ..#.. ..#.. ##### ..#.. ..#.. ..... .....",
    ",": ".. .. .. .. .. .. .# #.",
    "/": "....# ....# ...#. ..#.. .#... #.... #.... .....",
    ":": ". . # . . # . .",
    ";": ".. .. .# .. .. .. .# #.",
    "<": ".... ...# ..#. .#.. ..#. ...# .... ....",
    "=": "..... ..... ##### ..... ##### ..... ..... .....",
    ">": ".... #... .#.. ..#. .#.. #... .... ....",
    "@": ".####. #....# #.##.# #.#.## #.#### #..... .####. ......",
    "[": "### #.. #.. #.. #.. #.. ### ...",
    "\\": "#.... #.... .#... ..#.. ...#. ....# ....# .....",
    "]": "### ..# ..# ..# ..# ..# ### ...",
    "^": "..#.. .#.#. #...# ..... ..... ..... ..... .....",
    "`": "#.. .#. ... ... ... ... ... ...",
    "{": "..## .#.. .#.. #... .#.. .#.. ..## ....",
    "|": "# # # # # # # #",
    "}": "##.. ..#. ..#. ...# ..#. ..#. ##.. ....",
    "~": "..... ..... .##.. #..## ..... ..... ..... .....",
    "•": "... ... .#. ### .#. ... ... ...",
    "…": "..... ..... ..... ..... ..... ..... #.#.# .....",
    "—": "....... ....... ....... ####### ....... ....... ....... .......",
}
ALIASES = {"\N{NO-BREAK SPACE}": " ", "‘": "'", "’": "'", "“": '"', "”": '"', "–": "-", "−": "-"}


def load_patterns():
    patterns = {}
    source = BITMAPS.read_text(encoding="utf-8").split("const GLYPHS:", 1)[1].split("\n];", 1)[0]
    for char, row_data in re.findall(r"\('([^']+)', \[([^\]]+)\]\)", source):
        patterns[char] = re.findall(r'"([.#]+)"', row_data)
    patterns.update({char: rows.split() for char, rows in PUNCTUATION.items()})
    missing = {chr(code) for code in range(32, 127)} - patterns.keys()
    if missing:
        raise ValueError(f"Missing printable ASCII glyphs: {sorted(missing)!r}")
    return patterns


def outline(rows):
    if len(rows) != 8 or any(len(row) != len(rows[0]) for row in rows):
        raise ValueError(f"Glyph must have eight equally wide pixel rows: {rows!r}")
    pen = TTGlyphPen(None)
    left = None
    for row, pixels in enumerate(rows):
        bottom = (6 - row) * CELL
        for run in re.finditer(r"#+", pixels):
            x0 = run.start() * CELL + CELL // 2
            x1 = run.end() * CELL + CELL // 2
            left = x0 if left is None else min(left, x0)
            pen.moveTo((x0, bottom))
            pen.lineTo((x0, bottom + CELL))
            pen.lineTo((x1, bottom + CELL))
            pen.lineTo((x1, bottom))
            pen.closePath()
    return pen.glyph(), ((len(rows[0]) + 1) * CELL, left or 0)


def build_font():
    cmap = {}
    glyphs = {}
    metrics = {}
    for char, rows in sorted(load_patterns().items()):
        name = f"uni{ord(char):04X}"
        cmap[ord(char)] = name
        glyphs[name], metrics[name] = outline(rows)
    for char, base in ALIASES.items():
        cmap[ord(char)] = cmap[ord(base)]
    glyphs[".notdef"] = TTGlyphPen(None).glyph()
    metrics[".notdef"] = (600, 0)

    font = FontBuilder(unitsPerEm=1000, isTTF=True)
    font.setupGlyphOrder([".notdef", *sorted(set(cmap.values()))])
    font.setupCharacterMap(cmap)
    font.setupGlyf(glyphs)
    font.setupHorizontalMetrics(metrics)
    font.setupHorizontalHeader(ascent=800, descent=-200)
    font.setupNameTable({
        "familyName": FAMILY,
        "styleName": "Regular",
        "uniqueFontIdentifier": "PandoraEnhanced:PortalPixel-Regular:1.0",
        "fullName": "Portal Pixel Regular",
        "psName": "PortalPixel-Regular",
        "version": "Version 1.000",
    })
    font.setupOS2(
        sTypoAscender=800, sTypoDescender=-200, sTypoLineGap=0,
        usWinAscent=800, usWinDescent=200, sCapHeight=700, sxHeight=500,
    )
    font.setupPost()

    # Keep generation deterministic so the binary reflects glyph or metric changes.
    font.font.recalcTimestamp = False
    font.font["head"].created = timestampSinceEpoch(0)
    font.font["head"].modified = timestampSinceEpoch(0)
    font.save(OUTPUT)


if __name__ == "__main__":
    build_font()
