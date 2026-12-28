#!/usr/bin/env python3
"""Makes the Launcher theme's fonts, assets/fonts/launcher/*.ttf, from the
variable ones of Google Fonts.

    python3 -m venv venv && venv/bin/pip install fonttools==4.69.1 skia-pathops==0.9.2
    venv/bin/python scripts/make-launcher-fonts.py "NotoSans[wdth,wght].ttf" \
        "Tiny5[BLED,JITT,ROND,wdth,wght].ttf" assets/fonts/launcher

The sources are ofl/notosans and ofl/tiny5 of https://github.com/google/fonts
as of 2026-12-28; the same sources give the same bytes. Both are under the
SIL Open Font License 1.1, without a Reserved Font Name. Their SHA-256:
    NotoSans  bfb7bb691513f12e734dc346c03a03f784912432d7e3fa8e56efcf906fe86b3d
    Tiny5     588626f2c1b164f55927c0d8123f4bc134651aad7d257da68fc19b0824b0d8fa
"""
import sys
from pathlib import Path

from fontTools import subset
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.ttLib.removeOverlaps import removeOverlaps
from fontTools.varLib import instancer

# Latin with Extended-A and what European languages use beyond it, Greek, all
# of Cyrillic, combining marks, punctuation, currencies and a little maths.
UNICODES = (
    "0020-007E,00A0-017F,018F,0192,01C4-01CC,01E6,01E7,01FA-01FF,0218-021B,0237,0259,"
    "02B9-02BC,02C6,02C7,02C9,02D8-02DD,0300-030C,030F,0311-0315,031B,0323-0328,0338,"
    "0370-03FF,0400-052F,1E80-1E85,1E9E,1EF2,1EF3,2007-2015,2017-2026,202F,2030,2032,"
    "2033,2039,203A,203D,2044,2070-208E,20A0-20C0,2116,2117,2122,2126,2190-2193,2212,"
    "2215,2219,221E,2248,2260,2264,2265,25A0,25CC,25CF,2713,FFFD"
)
FEATURES = "ccmp,locl,kern,mark,mkmk,liga,calt,tnum,lnum,pnum,case,frac,numr,dnom,sups,subs,ordn"


def instance(source, **axes):
    # Without this the time of the run goes into the file.
    font = TTFont(source, recalcTimestamp=False)
    return instancer.instantiateVariableFont(font, axes)


def cut(font):
    options = subset.Options(notdef_outline=True, layout_features=FEATURES.split(","))
    options.name_IDs = ["*"]
    options.drop_tables += ["meta", "STAT"]
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=subset.parse_unicodes(UNICODES))
    subsetter.subset(font)


def rename(font, family, style, weight, about):
    """Sets a family name of our own, so that a copy of the original that the
    user has installed never mixes its faces with these."""
    name = font["name"]
    postscript = f"{family.replace(' ', '')}-{style}"
    ribbi = style in ("Regular", "Bold")
    values = {
        1: family if ribbi else f"{family} {style}",
        2: style if ribbi else "Regular",
        3: f"{name.getDebugName(5)};{postscript}",
        4: f"{family} {style}",
        6: postscript,
        10: about,
        16: None if ribbi else family,
        17: None if ribbi else style,
        25: None,
    }
    for id, value in values.items():
        name.removeNames(nameID=id)
        if value:
            name.setName(value, id, 3, 1, 0x409)
    os2 = font["OS/2"]
    os2.usWeightClass = weight
    bold = style == "Bold"
    os2.fsSelection = os2.fsSelection & ~0b1100001 | (0x20 if bold else 0x40)
    font["head"].macStyle = 1 if bold else 0


def decompose(font):
    glyphs, glyf = font.getGlyphSet(), font["glyf"]
    flat = {}
    for glyph in font.getGlyphOrder():
        if glyf[glyph].isComposite():
            pen, out = DecomposingRecordingPen(glyphs), TTGlyphPen(None)
            glyphs[glyph].draw(pen)
            pen.replay(out)
            flat[glyph] = out.glyph()
    for glyph, outline in flat.items():
        glyf[glyph] = outline


def shift_right(font, units):
    glyf, metrics = font["glyf"], font["hmtx"].metrics
    for glyph in font.getGlyphOrder():
        outline = glyf[glyph]
        if outline.numberOfContours > 0:
            outline.coordinates.translate((units, 0))
            outline.recalcBounds(glyf)
            metrics[glyph] = (metrics[glyph][0], outline.xMin)


def noto(source, out):
    for style, weight in (("Regular", 400), ("Medium", 500), ("Bold", 700)):
        font = instance(source, wght=weight, wdth=100)
        cut(font)
        removeOverlaps(font)
        rename(font, "Quadrant Noto Sans", style, weight,
               f"Noto Sans at wght={weight} wdth=100, cut to European scripts and renamed.")
        font.save(out / f"QuadrantNotoSans-{style}.ttf")


def tiny5(source, out):
    # At 760 every 128 unit pixel grows by 35 units a side, which reads as
    # heavy as the launcher's headings and keeps counters open from 18px up.
    # 845 grows by 43, exactly one device pixel at 24px, but fills in at
    # other sizes.
    font = instance(source, wght=760, wdth=100, ROND=0, BLED=0, JITT=0)
    cut(font)
    # The source draws each pixel as its own square, which would leave seams.
    decompose(font)
    removeOverlaps(font)
    # The growth went left of the origin, where a clipped label would lose it.
    shift_right(font, 35)
    rename(font, "Quadrant Tiny5", "Regular", 900,
           "Tiny5 at wght=760, overlaps merged, moved right by 35 units, cut to "
           "European scripts and renamed. It has one weight, marked as Black.")
    font.save(out / "QuadrantTiny5-Regular.ttf")


if __name__ == "__main__":
    noto_source, tiny5_source, out = sys.argv[1:]
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    noto(noto_source, out)
    tiny5(tiny5_source, out)
