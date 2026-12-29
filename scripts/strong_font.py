#!/usr/bin/env python3
# Makes assets/fonts/InterStrong-*.ttf (Settings → Accessibility → Bold text): scripts/strong_font.py assets/fonts assets/fonts
# Inter's SemiBold and Bold under a family of their own ("Inter Strong"), as its regular and bold.
import sys
from fontTools.ttLib import TTFont
src, out = sys.argv[1], sys.argv[2]
for file, style, weight in (("SemiBold", "Regular", 400), ("Bold", "Bold", 700)):
    f = TTFont(f"{src}/Inter-{file}.ttf")
    bold = weight == 700
    names = {1: "Inter Strong", 2: style, 3: f"InterStrong-{style}", 4: f"Inter Strong {style}", 6: f"InterStrong-{style}"}
    n = f["name"]
    n.names = [r for r in n.names if r.nameID not in (16, 17, 21, 22, 25)]
    for r in list(n.names):
        if r.nameID in names: n.setName(names[r.nameID], r.nameID, r.platformID, r.platEncID, r.langID)
    f["OS/2"].usWeightClass = weight
    f["OS/2"].fsSelection = (f["OS/2"].fsSelection & ~0x61) | (0x20 if bold else 0x40)
    f["head"].macStyle = 1 if bold else 0
    if "STAT" in f: del f["STAT"]
    f.save(f"{out}/InterStrong-{style}.ttf")
