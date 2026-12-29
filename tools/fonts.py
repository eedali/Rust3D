"""Makes the fonts of the window from a release of Inter (https://github.com/rsms/inter) and from Noto Sans for Chinese,
Japanese and Korean (https://github.com/notofonts/noto-cjk, Sans/SubsetOTF), both under the SIL Open Font License.

python -I tools/fonts.py <folder with Inter-4.1.zip's extras/ttf files and LICENSE.txt> crates/r3d-ui/assets/fonts
python -I tools/fonts.py --noto <folder with NotoSansSC-, JP- and KR-Regular.otf and LICENSE.txt> crates/r3d-ui/assets/fonts

Inter keeps the letters of European languages and of Vietnamese, and gives every digit the same width, because the window
has no way to ask for that: numbers in fields and beside the playhead must not dance while they change. Of Noto stay the
signs of the common character sets: GB 2312, JIS X 0208, and all Korean syllables.
"""
import os
import shutil
import sys

from fontTools import subset
from fontTools.ttLib import TTFont

KEEP = [(0x20, 0x7E), (0xA0, 0x24F), (0x2B0, 0x2FF), (0x370, 0x3FF), (0x400, 0x45F), (0x490, 0x491), (0x1E00, 0x1EFF), (0x2010, 0x2027), (0x2030, 0x203A), (0x2070, 0x209C), (0x20A0, 0x20BF), (0x2100, 0x2122), (0x2150, 0x215E), (0x2190, 0x21AA), (0x2200, 0x2265), (0x25A0, 0x25CF)]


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


def common(encoding, rows):
	"""the signs in rows of a character set of 94 x 94"""
	out = set()
	for row in rows:
		for cell in range(1, 95):
			try:
				out.add(ord(bytes([row + 0xA0, cell + 0xA0]).decode(encoding)))
			except UnicodeDecodeError:
				pass
	return out


NOTO = {
	"SC": lambda: common("gb2312", range(1, 88)),
	# Windows writes some of its signs with other numbers: ～ － ∥
	"JP": lambda: common("euc_jp", range(1, 85)) | {0xFF5E, 0xFF0D, 0x2225, 0xFFE0, 0xFFE1, 0xFFE2},
	"KR": lambda: common("euc_kr", range(1, 13)) | set(range(0xAC00, 0xD7A4)),
}


def noto(src, dst, chars):
	f = TTFont(src)
	o = subset.Options()
	o.layout_features = []
	o.hinting = False
	o.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
	s = subset.Subsetter(o)
	s.populate(unicodes=chars)
	s.subset(f)
	f.save(dst)
	print(os.path.basename(dst), os.path.getsize(dst), len(f.getBestCmap()), "signs")


if __name__ == "__main__":
	east = sys.argv[1] == "--noto"
	a, b = sys.argv[1 + east : 3 + east]
	os.makedirs(b, exist_ok=True)
	if east:
		for n, chars in NOTO.items():
			noto(os.path.join(a, f"NotoSans{n}-Regular.otf"), os.path.join(b, f"NotoSans{n}-Regular.otf"), chars())
		shutil.copy(os.path.join(a, "LICENSE.txt"), os.path.join(b, "OFL-Noto.txt"))
	else:
		for n in ("Regular", "Medium", "SemiBold"):
			make(os.path.join(a, f"Inter-{n}.ttf"), os.path.join(b, f"Inter-{n}.ttf"))
		shutil.copy(os.path.join(a, "LICENSE.txt"), os.path.join(b, "OFL.txt"))
