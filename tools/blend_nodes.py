"""What the nodes of .blend files are like before anybody touches them: values of settings and sockets, and the numbers behind the
words of menus, so that the reader of .blend files can tell what was changed and say what it cannot carry.

Run with:  $REFERENCE -b --factory-startup -P tools/blend_nodes.py -- crates/r3d-io/data/blend_nodes.json

Everything comes from the public Python API; numbers of menus are looked up in memory like tools/blend_map.py does.
"""
import bpy, ctypes, json, os, re, struct, sys, tempfile

OUT = sys.argv[sys.argv.index("--") + 1]
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "blend_map.py")).read()
exec(src[src.index("# ---- the self description"):src.index("# ---- one of everything")])

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.context.preferences.filepaths.use_file_compression = False
trees = {"geometry": bpy.data.node_groups.new("GN", "GeometryNodeTree"), "shader": bpy.data.node_groups.new("SN", "ShaderNodeTree"), "compositor": bpy.data.node_groups.new("CN", "CompositorNodeTree")}
for x in ("Input", "Output"):
    trees["geometry"].nodes.new("GeometryNodeSimulation" + x)
path = os.path.join(tempfile.gettempdir(), "r3d_blend_nodes.blend")
bpy.ops.wm.save_as_mainfile(filepath=path, compress=False, copy=True)
b = load(path)
os.remove(path)
o = next(x for x in blocks(b) if x[0] == "DNA1")
dna = Dna(b, o[4])
OFF = next(l[0] for l in dna.of("bNodeSocket") if l[3] == "default_value")
VAL = next(l[0] for l in dna.of("bNodeSocketValueMenu") if l[3] == "value")
BASE = {p.identifier for p in bpy.types.Node.bl_rna.properties}


# where sockets, links and the interface of a group keep their switches; same table as in blend_props.json
IDS = {}
g = trees["geometry"]
faces = {}
for i, t in enumerate(("Float", "Int", "Bool", "Vector", "Color", "Rotation", "Matrix", "String", "Menu", "Object", "Image", "Collection", "Material", "Geometry", "Bundle", "Closure")):
    x = g.interface.new_socket(t, in_out="INPUT", socket_type="NodeSocket" + t)
    faces["NodeSocket" + t] = probe(x, Spot(dna, "bNodeTreeInterfaceSocket", x.as_pointer(), [("socket_data", "bNodeSocketValue" + {"Bool": "Boolean", "Color": "RGBA"}.get(t, t))]))
    # the choices depend on the kind of socket, so the table of the type does not have them
    if hasattr(x, "subtype"):
        spot, sub = Spot(dna, "bNodeTreeInterfaceSocket", x.as_pointer(), [("socket_data", "bNodeSocketValue" + {"Bool": "Boolean", "Color": "RGBA"}.get(t, t))]), {}
        for w in ("NONE", "PERCENTAGE", "FACTOR", "ANGLE", "TIME", "TIME_ABSOLUTE", "DISTANCE", "WAVELENGTH", "COLOR_TEMPERATURE", "FREQUENCY", "MASS", "PIXEL", "TRANSLATION", "DIRECTION", "VELOCITY", "ACCELERATION", "EULER", "XYZ", "FILE_PATH"):
            try:
                x.subtype = w
            except TypeError:
                continue
            sub[w.lower()] = spot.find(spot.snap(), "socket_data>subtype")
        faces["NodeSocket" + t]["subtype"] = ["socket_data>subtype", "e", sub]
# one table for all kinds: what differs are only the words that are offered
one = {}
for f in faces.values():
    for k, v in f.items():
        if k == "default_value":
            continue
        if k in one and v[1] == "e":
            one[k][2].update(v[2])
        else:
            one.setdefault(k, v)
box = g.interface.new_panel("Box")
a_, b_ = g.nodes.new("ShaderNodeValue"), g.nodes.new("ShaderNodeMath")
l_ = g.links.new(a_.outputs[0], b_.inputs[0])
places = {
    "NodeSocket": probe(b_.inputs[1], Spot(dna, "bNodeSocket", b_.inputs[1].as_pointer())),
    "NodeLink": probe(l_, Spot(dna, "bNodeLink", l_.as_pointer())),
    "NodeTreeInterfaceSocket": one,
    "NodeTreeInterfacePanel": probe(box, Spot(dna, "bNodeTreeInterfacePanel", box.as_pointer())),
}


def plain(v):
    if isinstance(v, float):
        return round(v, 6)
    if isinstance(v, (bool, int, str)) or v is None:
        return v
    try:
        return [plain(x) for x in v]
    except TypeError:
        return None


def menu(s):
    """number of every word of a menu"""
    old = s.default_value
    try:
        s.default_value = "?!"
        return {}
    except TypeError as e:
        words = re.findall(r"'([^']*)'", str(e).split("not found in")[1])
    out = {}
    for w in words:
        s.default_value = w
        v = struct.unpack("<Q", ctypes.string_at(s.as_pointer() + OFF, 8))[0]
        out[str(struct.unpack("<i", ctypes.string_at(v + VAL, 4))[0])] = w
    s.default_value = old
    return out


res = {}
for name in ("shader", "geometry", "compositor"):
    for id in sorted(x for x in dir(bpy.types) if x.startswith(("ShaderNode", "GeometryNode", "FunctionNode", "CompositorNode", "Node"))):
        if id in res:
            continue
        try:
            n = trees[name].nodes.new(id)
        except (RuntimeError, TypeError):
            continue
        props = {}
        for p in n.bl_rna.properties:
            if p.identifier in BASE or p.type in ("POINTER", "COLLECTION"):
                continue
            v = getattr(n, p.identifier)
            props[p.identifier] = sorted(x.lower() for x in v) if p.type == "ENUM" and p.is_enum_flag else v.lower() if p.type == "ENUM" else plain(v)
        t = {"label": n.bl_label, "props": props, "in": {}}
        for s in n.inputs:
            if hasattr(s, "default_value"):
                t["in"][s.identifier] = plain(s.default_value) if s.type not in ("OBJECT", "IMAGE", "COLLECTION", "MATERIAL", "TEXTURE", "FONT", "SOUND", "SCENE", "TEXT", "MASK") else None
            if s.type == "MENU":
                m = menu(s)
                if m:
                    t.setdefault("menus", {})[s.identifier] = m
        res[id] = t
for k, v in places.items():
    res["@" + k] = {"places": v}
with open(OUT, "w", newline="") as f:
    f.write("{\n" + ",\n".join(json.dumps(k) + ":" + json.dumps(res[k], separators=(",", ":"), sort_keys=True) for k in sorted(res)) + "\n}\n")
print("NODES:", len(res), "with menus:", sum("menus" in v for v in res.values()))
