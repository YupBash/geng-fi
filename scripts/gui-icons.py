"""Builds crates/gengfi-gui/assets/fonts/icons.ttf: the desktop app's icons
from Microsoft's Fluent System Icons (MIT), at the code points of Windows'
Segoe Fluent Icons, so the same glyphs work where Segoe is missing
(macOS, Linux). Each glyph is centered on its ink in a square cell.

    pip install fonttools
    python scripts/gui-icons.py <dir with FluentSystemIcons-Regular.ttf/.json and -Filled.ttf/.json>
"""
import json
import sys
from pathlib import Path

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.fontBuilder import FontBuilder
from fontTools.ttLib import TTFont

# Segoe Fluent code point -> (Fluent System icon, filled?)
ICONS = {
    0xE768: ("play", False), 0xE893: ("next", False), 0xE892: ("previous", False),
    0xE8B1: ("arrow_shuffle", False), 0xE8EE: ("arrow_repeat_all", False), 0xE8ED: ("arrow_repeat_1", False),
    0xE767: ("speaker_2", False), 0xE74F: ("speaker_mute", False),
    0xEB51: ("heart", False), 0xEB52: ("heart", True),
    0xE80F: ("home", False), 0xE721: ("search", False), 0xE90B: ("music_note_2", False),
    0xE93C: ("album", False), 0xE77B: ("person", False), 0xE81C: ("history", False),
    0xE8FD: ("text_bullet_list_ltr", False), 0xE713: ("settings", False), 0xE9D9: ("wrench", False),
    0xEA86: ("puzzle_piece", False), 0xE72B: ("arrow_left", False), 0xE72A: ("arrow_right", False),
    0xE711: ("dismiss", False), 0xE710: ("add", False), 0xE70E: ("chevron_up", False),
    0xE70D: ("chevron_down", False), 0xEC05: ("live", False), 0xE72C: ("arrow_clockwise", False),
    0xE8C8: ("copy", False), 0xE73F: ("arrow_minimize", False), 0xE740: ("arrow_maximize", False),
    0xE718: ("pin", False), 0xE712: ("more_horizontal", False), 0xE8D6: ("music_note_1", False),
    0xE946: ("info", False), 0xE783: ("warning", False), 0xE73E: ("checkmark", False),
    0xE700: ("navigation", False), 0xE708: ("weather_moon", False), 0xE9D2: ("data_bar_vertical", False),
    0xE7FC: ("games", False), 0xE765: ("keyboard", False),
}
SIZE = 20
UPM = 1000
# Ink fills at most this much of the cell (Segoe's icons leave a similar margin).
INK = 1.0

src = Path(sys.argv[1])
fonts = {f: (TTFont(src / f"FluentSystemIcons-{n}.ttf"), json.load(open(src / f"FluentSystemIcons-{n}.json")))
         for f, n in [(False, "Regular"), (True, "Filled")]}

glyphs, cmap, metrics, order = {}, {}, {}, [".notdef"]
glyphs[".notdef"] = TTGlyphPen(None).glyph()
metrics[".notdef"] = (UPM, 0)
for cp, (name, filled) in ICONS.items():
    font, codes = fonts[filled]
    key = f"ic_fluent_{name}_{SIZE}_{'filled' if filled else 'regular'}"
    gname = font.getBestCmap()[codes[key]]
    gs = font.getGlyphSet()
    rec = DecomposingRecordingPen(gs)
    gs[gname].draw(rec)
    # Bounds of the ink, then scale and center it in the cell.
    from fontTools.pens.boundsPen import BoundsPen
    bp = BoundsPen(gs)
    rec.replay(bp)
    x0, y0, x1, y1 = bp.bounds
    grid = font["head"].unitsPerEm
    scale = UPM * INK / grid
    # Keep the icon's design size (its 20-unit grid), centered on the ink.
    cx, cy = (x0 + x1) / 2 * scale, (y0 + y1) / 2 * scale
    pen = TTGlyphPen(None)
    rec.replay(TransformPen(pen, (scale, 0, 0, scale, UPM / 2 - cx, UPM / 2 - cy)))
    out = f"u{cp:04X}"
    glyphs[out] = pen.glyph()
    metrics[out] = (UPM, 0)
    cmap[cp] = out
    order.append(out)

fb = FontBuilder(UPM, isTTF=True)
fb.setupGlyphOrder(order)
fb.setupCharacterMap(cmap)
fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics({g: (UPM, glyphs[g].xMin if hasattr(glyphs[g], "xMin") else 0) for g in order})
# Ascent and descent around the cell, so the ink sits in the line's middle.
fb.setupHorizontalHeader(ascent=UPM, descent=0)
fb.setupNameTable({"familyName": "Geng-fi Icons", "styleName": "Regular"})
fb.setupOS2(sTypoAscender=UPM, sTypoDescender=0, usWinAscent=UPM, usWinDescent=0)
fb.setupPost()
out = Path(__file__).resolve().parent.parent / "crates/gengfi-gui/assets/fonts/icons.ttf"
fb.save(out)
print(out, out.stat().st_size, "bytes,", len(cmap), "icons")
