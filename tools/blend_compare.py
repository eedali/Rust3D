"""Checks what our reader made of the file of tools/blend_sample.py: kinds, settings, values, links, one by one.

    python tools/blend_compare.py theirs.json ours.json [-v]

theirs.json is written by blend_sample.py, ours.json by `cargo test -p r3d-io --test blend_nodes -- --ignored dump_file`.
Names that are not the same on both sides are listed, so that a person can read whether they mean the same.
"""
import json, re, sys

T, O = (json.load(open(p, encoding="utf-8")) for p in sys.argv[1:3])
SHOW = "-v" in sys.argv
norm = lambda s: re.sub(r"[^a-z0-9]", "", str(s).lower())
trees, notes = O["trees"], O["notes"]
bad, renamed, silent, words, implicit, lost, kinds = [], {}, {}, {}, set(), {}, {}
told = "\n".join(notes)
count = dict(nodes=0, values=0, links=0, settings=0, lists=0, ramps=0, curves=0, zones=0, hidden=0, interface=0, modifier=0)
RULES = open(__file__.replace("\\", "/").rsplit("/", 2)[0] + "/crates/r3d-io/data/nodes.txt", encoding="utf-8").read()
# what the table passes over on purpose: settings and inputs that change no result
skipped = {}
for line in RULES.splitlines():
    if not line or line[0] in "#*":
        continue
    who, *rest = line.split(";")
    for x in rest:
        w, _, v = x.strip().partition(" ")
        if w in ("skip", "none"):
            skipped.setdefault(who.split("=")[0].strip().split("/")[0], set()).update(v.split() if w == "skip" else [v])
KIND = {"VALUE": "float", "FLOAT": "float", "INT": "int", "INT8": "int", "BOOLEAN": "bool", "VECTOR": "vector", "FLOAT_VECTOR": "vector", "INT_VECTOR": "vector", "RGBA": "color", "FLOAT_COLOR": "color", "ROTATION": "rotation", "QUATERNION": "rotation", "MATRIX": "matrix", "FLOAT4X4": "matrix"}
kind = lambda k: KIND.get(k, str(k).lower())
LISTS = {"capture_items": "items", "enum_items": "items", "repeat_items": "items", "state_items": "items", "bake_items": "items", "viewer_items": "items", "input_items": "inputs", "output_items": "outputs", "main_items": "items", "generation_items": "generated", "bundle_items": "items", "format_items": "items", "list_items": "items", "grid_items": "items"}


def same(a, b):
    if isinstance(a, dict) and "ref" in a:
        return isinstance(b, dict) and any(a["ref"] == str(v).split("/")[-1] for v in b.values()) or str(b).split("/")[-1] == a["ref"]
    if isinstance(b, dict) and len(b) == 1:
        b = next(iter(b.values()))
    if isinstance(a, bool) or isinstance(b, bool):
        return bool(a) == bool(b)
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return abs(a - b) <= 2e-4 * max(1, abs(a))
    if isinstance(a, list) and isinstance(b, list):
        if len(a) == 2 and len(b) == 3:
            a = a + [0]
        # vectors of four numbers lose the last one
        return len(a) >= len(b) >= min(3, len(a)) and all(same(x, y) for x, y in zip(a, b))
    if a is None and b in (None, "", "None"):
        return True
    return a == b or isinstance(a, str) and norm(a) == norm(b)


def word(ty, p):
    """is this setting named in a note that speaks of this node, or passed over on purpose?"""
    if p in skipped.get(ty, ()):
        return "skipped"
    place = [l for l in notes if ty in l.split(":")[0]]
    return "told" if any(norm(p) in norm(l) for l in place) else "SILENT"

for name, t in T.items():
    if not isinstance(t, dict) or "nodes" not in t:
        continue
    o = trees.get(name)
    if o is None:
        bad.append(f"tree {name} is missing")
        continue
    ours = {}
    for a, x, b, y in o["links"]:
        ours.setdefault((a, b), []).append((x, y))
    # ---- which socket is which: from the reroutes round every wired node
    socket = {}
    for a, x, b, y, muted in t["links"]:
        count["links"] += 1
        l = ours.get((a, b), [])
        if muted:
            continue
        if a.startswith("i|") and l:
            socket[(b, 0, y)] = l[0][1]
        elif b.startswith("o|") and l:
            socket[(a, 1, x)] = l[0][0]
        elif not l:
            n = t["nodes"][b if a.startswith("i|") else a]
            lost.setdefault((n["type"], a.split("|")[-1] if a.startswith("i|") else "> " + b.split("|")[-1]), []).append(b if a.startswith("i|") else a)
    start = o["nodes"].get("start")
    for n, x in t["nodes"].items():
        if n[:2] in ("i|", "o|"):
            continue
        count["nodes"] += 1
        y = o["nodes"].get(n)
        ty = x["type"]
        if y is None:
            bad.append(f"{name}: node {n} is missing")
            continue
        kinds.setdefault(ty, set()).add(y["kind"])
        if y["kind"] == "missing":
            continue
        if x["mute"] != y["mute"] or x["hide"] != y["hide"] or (x["frame"] or "") != y["frame"] or x["label"] != y["label"] or not same(x["at"], y["at"]):
            bad.append(f"{name}: {n} lies or looks different: {x['at']} {y['at']} {x['frame']} {y['frame']}")
        # ---- lists of sockets, ramps, curves, zones, groups
        q = y["params"]
        for l, v in (x.get("lists") or {}).items():
            if l not in LISTS or LISTS[l] not in q and not v:
                continue
            count["lists"] += 1
            o1 = [[a, None] if isinstance(a, str) else a for a in q.get(LISTS[l]) or []]
            t1 = [[a, None if k is None else kind(k)] for a, k in v]
            if l == "generation_items" and t1 and t1[0][1] == "geometry":
                t1 = t1[1:]
            if l in ("bake_items", "viewer_items"):
                # the first geometry has a socket of its own here
                g = next((i for i, a in enumerate(t1) if a[1] == "geometry"), None)
                t1 = [a for i, a in enumerate(t1) if i != g]
            if [k for _, k in o1] != [k for _, k in t1] or [a for a, b in zip(o1, t1) if a[0] != b[0] and not re.fullmatch(re.escape(b[0] or "Item") + r"(\.\d{3})?", a[0])]:
                bad.append(f"{name}: {n}: {l}: {t1} became {o1}")
        if "ramp" in x and "stops" in q:
            count["ramps"] += 1
            w = x["ramp"]
            if not same(sorted(w["stops"]), sorted(q["stops"])) or [norm(w[k]) for k in ("mode", "ipo", "hue")] != [norm(q[k]) for k in ("mode", "interpolation", "hue")]:
                bad.append(f"{name}: {n}: ramp {w} became {[q.get(k) for k in ('stops', 'mode', 'interpolation', 'hue')]}")
        if "curves" in x:
            count["curves"] += 1
            w = x["curves"]
            names = {"rgb_curves": ("red", "green", "blue", "combined"), "vector_curves": "xyz", "float_curve": ("curve",)}.get(y["kind"], ())
            for k, l in zip(names, w["points"]):
                l = [[a, b] + ([{"AUTO": 2, "VECTOR": 1, "AUTO_CLAMPED": 3}[h]] if len(l) > 2 else []) for a, b, h in l]
                if not same(l, q.get(k)):
                    bad.append(f"{name}: {n}: curve {k} {l} became {q.get(k)}")
            if (w["extend"] == "EXTRAPOLATED" and y["kind"] != "float_curve") != bool(q.get("extend")):
                bad.append(f"{name}: {n}: extend {w['extend']}")
        if x.get("pair"):
            count["zones"] += 1
            if q.get("zone") != o["nodes"][x["pair"]]["params"].get("zone") or not q.get("zone"):
                bad.append(f"{name}: {n}: belongs to {x['pair']}, not {q.get('zone')}")
        if x.get("group") and y.get("group") != x["group"]:
            bad.append(f"{name}: {n}: group {x['group']} became {y.get('group')}")
        # ---- values
        wired = n.endswith(" +")
        for s in x["in"]:
            if not s["on"]:
                continue
            k = socket.get((n if wired else n + " +", 0, s["id"]))
            if k is None:
                continue
            if norm(k) != norm(s["name"]):
                renamed.setdefault((ty, y["kind"], f"{s['name']} ({s['id']})", k), n)
            count["hidden"] += 1
            if s["hide"] != (k in y["hidden"]):
                bad.append(f"{name}: {n}: {k} hidden {s['hide']}")
            if wired:
                continue
            free = {i[0]: i[2] for i in y["in"]}
            if free.get(k):
                if s["bare"] or s["value"] is None:
                    continue
                if k not in y["inputs"]:
                    implicit.add((ty, s["name"], k, str(s["value"])))
                    continue
            if s["type"] in ("GEOMETRY", "SHADER", "BUNDLE", "CLOSURE", "MATRIX"):
                continue
            v = y["inputs"].get(k, y["params"].get(k))
            count["values"] += 1
            if s["value"] in (None, "") and v is None:
                continue
            if not same(s["value"], v):
                words.setdefault((ty, y["kind"], k, str(s["value"]), str(v)), n)
        for s in x["out"]:
            k = socket.get((n if wired else n + " +", 1, s["id"]))
            if k is not None and norm(k) != norm(s["name"]):
                renamed.setdefault((ty, y["kind"], f"> {s['name']} ({s['id']})", k), n)
        # ---- settings: what changes here when one is changed there
        if start and n != "start" and not wired and "start" in t["nodes"]:
            was, old = t["nodes"]["start"], start
            here = {k: v for k, v in y["params"].items() if old["params"].get(k) != v}
            for p, v in x["props"].items():
                if v == was["props"].get(p) or v is None:
                    continue
                count["settings"] += 1
                hit = [k for k, w in here.items() if same(v, w)]
                if hit and any(norm(k) in norm(p) or norm(p) in norm(k) for k in hit):
                    continue
                if n == "changed" or not here:
                    if not hit and y["kind"] == start["kind"]:
                        silent.setdefault((ty, y["kind"], p), str(v)[:60])
                    elif hit:
                        words.setdefault((ty, y["kind"], p, str(v)[:40], str({k: here[k] for k in hit})[:80]), n)
                else:
                    words.setdefault((ty, y["kind"], p, str(v)[:40], str({k: here[k] for k in here if k in here and not isinstance(here[k], list)})[:120]), n)

# ---- interfaces
def panel(x):
    return x["panel"]
for name, t in T.items():
    if isinstance(t, dict) and "interface" in t:
        l = trees[name]["interface"]
        if len(l) != len(t["interface"]):
            bad.append(f"{name}: {len(t['interface'])} sockets became {len(l)}")
        used = {False: set(), True: set()}
        for a, b in zip(t["interface"], l):
            count["interface"] += 1
            k = a["type"].replace("NodeSocket", "").lower()
            k = {"intvector": "vector"}.get(k, k)
            want = {"kind": k, "out": a["out"], "desc": a["desc"], "attribute": a["attribute"]}
            for q, v in want.items():
                if b[q] != v:
                    bad.append(f"{name}: socket {a['name']}: {q} {v!r} became {b[q]!r}")
            # a name that two panels have is told apart by the panel
            if a["name"] not in b["name"] or b["name"] in used[a["out"]]:
                bad.append(f"{name}: socket {a['name']} became {b['name']}")
            used[a["out"]].add(b["name"])
            if a["panel"].split("/")[-1] != b["panel"].split("/")[-1]:
                bad.append(f"{name}: socket {a['name']}: panel {a['panel']} became {b['panel']}")
            if a["implicit"] != "VALUE" and norm(a["implicit"]) not in norm(b["implicit"]) and not b["implicit"]:
                bad.append(f"{name}: socket {a['name']}: {a['implicit']} became {b['implicit']!r}")
            if k not in ("geometry", "matrix", "bundle", "closure", "font") and not a["out"] and a["implicit"] == "VALUE" and not same(a["default"], b["default"]):
                bad.append(f"{name}: socket {a['name']}: default {a['default']} became {b['default']}")
            if a["min"] is not None and not a["out"] and k in ("int", "float") and abs(a["min"]) < 1e6 and not (same(a["min"], b["min"]) and same(a["max"], b["max"])):
                bad.append(f"{name}: socket {a['name']}: range {a['min']} {a['max']} became {b['min']} {b['max']}")
# ---- the modifier
if "modifier" in T:
    q = O["modifiers"]["Thing/Nodes"]
    names = {a["id"]: (b["name"], a) for a, b in zip(T["Face"]["interface"], trees["Face"]["interface"])}
    for k, v in T["modifier"].items():
        count["modifier"] += 1
        name, a = names[k]
        if isinstance(v, dict) and "attribute" in v:
            got = q.get(("out." if a["out"] else "attr.") + name, q.get(name))
            if (got.get("attribute") if isinstance(got, dict) else got) != v["attribute"]:
                bad.append(f"modifier: {name}: attribute {v['attribute']} became {got}")
        elif v not in (None, "") and not same(v, q.get("in." + name, q.get(name))):
            bad.append(f"modifier: {name}: {v} became {q.get('in.' + name, q.get(name))}")
# ---- many links at one socket: the lines have 2, 3, 4 and 5 points, one above the other
if "join" in T:
    order = [int(a.split()[-1]) + 2 for a, _, b, _ in trees["Layout"]["links"] if b == "join"]
    want, i = [], 0
    while i < len(T["join"]):
        j = i + 1
        while j < len(T["join"]) and T["join"][j] > T["join"][j - 1]:
            j += 1
        want.append(j - i)
        i = j
    if order != want:
        bad.append(f"Layout: join takes {want}, here {order}")
miss = sorted(k for k, v in kinds.items() if "missing" in v)
print("checked:", count)
print(f"\n==== nodes without a kind here: {len(miss)} of {len(kinds)}\n" + " ".join(miss))
print("\n==== wrong:", len(bad))
print("\n".join(bad[:200]))
print("\n==== links that are gone (their node, socket)")
for (ty, s), l in sorted(lost.items()):
    # notes speak of sockets by their names
    name = next((x["name"] for t in T.values() if isinstance(t, dict) and "nodes" in t for n in t["nodes"].values() if n["type"] == ty for x in n["in"] + n["out"] if x["id"] == s.lstrip("> ")), "")
    told = word(ty, s.lstrip("> "))
    print(f"  {word(ty, name) if told == 'SILENT' and name else told:8} {ty:45} {s:32} {l[0]}")
print("\n==== settings without an effect")
for (ty, k, p), v in sorted(silent.items()):
    print(f"  {word(ty, p):8} {ty:42} {k:26} {p} = {v}")
print("\n==== a value here, a visible one there")
for x in sorted(implicit):
    print("  ", *x)
if SHOW:
    print("\n==== sockets with another name")
    for k in sorted(renamed):
        print(f"  {k[0]:42} {k[1]:26} {k[2]:36} -> {k[3]}")
    print("\n==== words and values that differ")
    for k in sorted(words):
        print("  ", " | ".join(k))
    print("\n==== notes")
    print("\n".join(notes))
