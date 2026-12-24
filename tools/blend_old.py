"""Where version 4.x keeps the settings of compositor nodes: later versions have sockets for them.

Run with:  $REFERENCE -b --factory-startup -P tools/blend_old.py -- crates/r3d-io/data/blend_old.json

Measured from the outside like tools/blend_map.py: every property is set through the public Python API, and the field of the
self described structs that changes in memory is where it lives. Per node: property -> [place, value of a fresh node].
"""
import bpy, ctypes, json, os, struct, sys, tempfile

OUT = sys.argv[sys.argv.index("--") + 1]
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "blend_map.py")).read()
exec(src[src.index("# ---- the self description"):src.index("# ---- one of everything")])
IDS = {}
bpy.ops.wm.read_factory_settings(use_empty=True)
s = bpy.context.scene
s.use_nodes = True
tree = s.node_tree
kinds = []
for id in sorted(x for x in dir(bpy.types) if x.startswith("CompositorNode")):
    try:
        kinds.append(tree.nodes.new(id))
    except (RuntimeError, TypeError):
        pass
path = os.path.join(tempfile.gettempdir(), "r3d_blend_old.blend")
bpy.ops.wm.save_as_mainfile(filepath=path, compress=False, copy=True)
b = load(path)
os.remove(path)


def blocks(b):
    # the header before 5.0
    p = 12
    while p < len(b):
        ln, old, nr, n = struct.unpack_from("<iQii", b, p + 4)
        yield b[p:p + 4].rstrip(b"\0").decode(), old, nr, n, p + 24, ln
        if b[p:p + 4] == b"ENDB":
            return
        p += 24 + ln


all = list(blocks(b))
dna = Dna(b, next(x for x in all if x[0] == "DNA1")[4])
by = {x[1]: dna.list[x[2]] for x in all if x[0] == "DATA"}
at = next(l[0] for l in dna.of("bNode") if l[3] == "storage")
BASE = {p.identifier for p in bpy.types.Node.bl_rna.properties}


def plain(v):
    if isinstance(v, float):
        return round(v, 6)
    if isinstance(v, (bool, int, str)) or v is None:
        return v
    try:
        return [plain(x) for x in v]
    except TypeError:
        return None


res = {}
for n in kinds:
    p = struct.unpack("<Q", ctypes.string_at(n.as_pointer() + at, 8))[0]
    places = probe(n, Spot(dna, "bNode", n.as_pointer(), [("storage", by[p])] if p in by else []), BASE)
    # one property may write two fields: the one that is called like it is meant
    for k in places:
        if places[k][1] == "f" and any(l[3] == k + "[0]" for l in dna.of(by.get(p, "bNode"))):
            places[k][0] = f"storage>{k}[0]"
    # a range so narrow that the values tried there change nothing: the field that is called like the setting
    for q in n.bl_rna.properties:
        k = q.identifier
        if k not in BASE and k not in places and q.type in ("FLOAT", "INT") and not q.is_readonly and any(l[3] == k for l in dna.of(by.get(p, "bNode"))):
            places[k] = [f"storage>{k}", "f" if q.type == "FLOAT" else "i"]
            print("BY NAME", n.bl_idname, k)
    if places:
        v = {k: getattr(n, k) for k in places}
        res[n.bl_idname] = {k: [w, v[k].lower() if w[1] == "e" else plain(v[k])] for k, w in places.items()}
with open(OUT, "w", newline="") as f:
    f.write("{\n" + ",\n".join(json.dumps(k) + ":" + json.dumps(res[k], separators=(",", ":")) for k in sorted(res)) + "\n}\n")
print("NODES:", len(res), "settings:", sum(len(v) for v in res.values()))
