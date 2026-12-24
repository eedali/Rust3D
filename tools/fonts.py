"""Makes the fonts of the window from a release of Inter (SIL Open Font License, https://github.com/rsms/inter).

python -I tools/fonts.py <folder with Inter-4.1.zip's extras/ttf files and LICENSE.txt> crates/r3d-ui/assets/fonts

Keeps the letters of European languages, and gives every digit the same width, because the window has no way to ask for
that: numbers in fields and beside the playhead must not dance while they change.
"""
import os
import shutil
import sys

from fontTools import subset
from fontTools.ttLib import TTFont

KEEP = [(0x20, 0x7E), (0xA0, 0x24F), (0x2B0, 0x2FF), (0x370, 0x3FF), (0x400, 0x45F), (0x1E00, 0x1EFF), (0x2010, 0x2027), (0x2030, 0x203A), (0x2070, 0x209C), (0x20A0, 0x20BF), (0x2100, 0x2122), (0x2150, 0x215E), (0x2190, 0x21AA), (0x2200, 0x2265), (0x25A0, 0x25CF)]


def make(src, dst):
	f = TTFont(src)
	even = next(l for r in f["GSUB"].table.FeatureList.FeatureRecord if r.FeatureTag == "tnum" for l in r.Feature.LookupListIndex)
	table = {}
	for s in f["GSUB"].table.LookupList.Lookup[even].SubTable:
		s = getattr(s, "ExtSubTable", s)
		table.update(s.mapping)
	for t in f["cmap"].tables:
		for c in list(t.cmap):
			if chr(c) in "0123456789":
				t.cmap[c] = table.get(t.cmap[c], t.cmap[c])
	o = subset.Options()
	o.layout_features = ["kern", "mark", "ccmp"]
	o.hinting = False
	o.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
	s = subset.Subsetter(o)
	s.populate(unicodes=[c for a, b in KEEP for c in range(a, b + 1)])
	s.subset(f)
	f.save(dst)
	w = {f["hmtx"][f.getBestCmap()[ord(c)]][0] for c in "0123456789"}
	print(os.path.basename(dst), os.path.getsize(dst), "digits as wide as", w)


if __name__ == "__main__":
	a, b = sys.argv[1:3]
	os.makedirs(b, exist_ok=True)
	for n in ("Regular", "Medium", "SemiBold"):
		make(os.path.join(a, f"Inter-{n}.ttf"), os.path.join(b, f"Inter-{n}.ttf"))
	shutil.copy(os.path.join(a, "LICENSE.txt"), os.path.join(b, "OFL.txt"))
