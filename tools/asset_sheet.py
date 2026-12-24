"""Pictures of the materials and node groups that come with the program, side by side in one file.

    python tools/asset_sheet.py            all of them
    python tools/asset_sheet.py Materials  one source
    python tools/asset_sheet.py --new      only those that have no picture yet

Run it after changing presets.json or library.json, then build again."""
import json, math, subprocess, sys, tempfile
from pathlib import Path
from PIL import Image

HERE = Path(__file__).resolve().parent.parent
SHEETS = {"Materials": HERE / "crates/r3d-nodes/src/commands/presets_sheet", "Geometry Nodes": HERE / "crates/r3d-geonodes/src/library_sheet"}
SIZE, ACROSS = 128, 12


def program():
	l = [p for p in (HERE / "target/fast/r3d.exe", HERE / "target/release/r3d.exe") if p.is_file()]
	return max(l, key=lambda p: p.stat().st_mtime)


def main():
	only = [a for a in sys.argv[1:] if a in SHEETS]
	new = "--new" in sys.argv
	exe = str(program())
	for source, to in SHEETS.items():
		if only and source not in only:
			continue
		out = subprocess.run([exe, "run", "asset.list", json.dumps({"within": source + "/", "limit": 5000})], capture_output=True, encoding="utf-8", check=True).stdout
		ids = [a["id"] for a in json.loads(out)["assets"]]
		names = [i.split("/", 2)[2] for i in ids]
		have = {}
		if new and to.with_suffix(".txt").read_text(encoding="utf-8").strip():
			sheet = Image.open(to.with_suffix(".jpg")).convert("RGB")
			for i, n in enumerate(to.with_suffix(".txt").read_text(encoding="utf-8").splitlines()):
				x, y = i % ACROSS * SIZE, i // ACROSS * SIZE
				have[n] = sheet.crop((x, y, x + SIZE, y + SIZE))
		with tempfile.TemporaryDirectory(prefix="r3d-sheet-") as d:
			todo = [(i, n) for i, n in zip(ids, names) if n not in have]
			batch = Path(d) / "batch.json"
			while todo:
				batch.write_text(json.dumps([{"id": "asset.picture", "params": {"asset": i, "path": f"{d}/{k}.png", "size": 256, "samples": 128}} for k, (i, _) in enumerate(todo)]), encoding="utf-8")
				r = subprocess.run([exe, "run", "--batch", str(batch)], capture_output=True, encoding="utf-8")
				done = 0
				while done < len(todo) and (p := Path(d) / f"{done}.png").is_file():
					have[todo[done][1]] = Image.open(p).convert("RGB").resize((SIZE, SIZE), Image.LANCZOS)
					p.unlink()
					done += 1
				if done < len(todo):
					# a batch ends at the first error; the rest goes on without that one
					print("no picture:", todo[done][0], (r.stderr or r.stdout)[-600:])
				todo = todo[done + 1:]
		l = [n for n in names if n in have]
		sheet = Image.new("RGB", (ACROSS * SIZE, max(1, math.ceil(len(l) / ACROSS)) * SIZE))
		for i, n in enumerate(l):
			sheet.paste(have[n], (i % ACROSS * SIZE, i // ACROSS * SIZE))
		sheet.save(to.with_suffix(".jpg"), quality=88, optimize=True)
		to.with_suffix(".txt").write_text("".join(n + "\n" for n in l), encoding="utf-8", newline="\n")
		print(source, len(l), "pictures", to.with_suffix(".jpg").stat().st_size // 1024, "KB")


main()
