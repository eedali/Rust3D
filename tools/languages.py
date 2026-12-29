"""What the tables of languages in crates/r3d-ui/lang lack, compared with the Turkish one, which a test keeps complete.

python tools/languages.py [code ...]          counts, and the English of every line that is missing when codes are named
python tools/languages.py --tidy [code ...]   puts tables into the order of the Turkish one and drops lines nobody asks for

A missing line is no mistake, the text is shown in English. To translate: write the lines at the end of the table, then
tidy. The head of each table names the terms to keep to.
"""
import os
import re
import sys

LANG = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "r3d-ui", "lang")


def read(code):
	"""head, and the lines as (English, translation) or (None, heading)"""
	with open(os.path.join(LANG, code + ".txt"), encoding="utf-8") as f:
		head, _, rest = f.read().partition("\n\n")
	lines = []
	for x in rest.split("\n"):
		if x.startswith("#"):
			lines.append((None, x))
		elif " = " in x:
			a, b = x.split(" = ", 1)
			lines.append((a.strip(), b.strip()))
	return head, lines


def word(a):
	"""`Volume` of `@strips Volume`"""
	return re.sub(r"^@\S+ ", "", a)


def loose(a):
	return a.lower() if a.isascii() else a


def ordered(model, lines):
	"""the lines in the order of the Turkish table, under its headings"""
	own, places, keys = {}, {}, []
	for a, b in lines:
		if a is None:
			continue
		if a.startswith("@key "):
			keys.append((a, b))
		elif a.startswith("@"):
			places.setdefault(word(a), []).append((a, b))
		else:
			own.setdefault(a, b)
	out = ["# Keys"] + [f"{a} = {b}" for a, b in keys] if keys else []
	had = {loose(a) for a in own}
	for a, b in model:
		if a is None:
			out += ([""] if out else []) + [b]
		elif not a.startswith("@"):
			if a in own:
				out.append(f"{a} = {own.pop(a)}")
			out += [f"{x} = {y}" for x, y in places.pop(a, [])]
	missing = [a for a, _ in model if a and not a.startswith("@") and loose(a) not in had]
	return out, missing, list(own)


def main():
	tidy, codes = "--tidy" in sys.argv, [a for a in sys.argv[1:] if not a.startswith("-")]
	_, model = read("tr")
	for f in sorted(os.listdir(LANG)):
		code = f.removesuffix(".txt")
		if code == "tr" or codes and code not in codes:
			continue
		head, lines = read(code)
		out, missing, stale = ordered(model, lines)
		print(f"{code}: {len(missing)} lines missing, {len(stale)} that nobody asks for")
		if codes and not tidy:
			print("\n".join(f"{a} = " for a in missing))
		if tidy:
			with open(os.path.join(LANG, f), "w", encoding="utf-8", newline="\n") as o:
				o.write(head + "\n\n" + "\n".join(out) + "\n")


if __name__ == "__main__":
	sys.stdout.reconfigure(encoding="utf-8")
	main()
