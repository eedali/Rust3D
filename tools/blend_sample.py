"""A .blend file with every node there is, to check the reader against: every node type once per choice of every menu
and once with all numbers, switches and texts changed, with values in all sockets and with links at all sockets; lists of
sockets, zones, groups, frames, reroutes, a modifier. Beside it a JSON of what was set.

Run with:  $REFERENCE -b --factory-startup -P tools/blend_sample.py -- out.blend out.json
Then compare with tools/blend_compare.py.
"""
import bpy, json, random, sys

OUT, JOUT = sys.argv[sys.argv.index("--") + 1:][:2]
random.seed(7)
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
BASE = {p.identifier for p in bpy.types.Node.bl_rna.properties}
me = bpy.data.meshes.new("M")
me.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)], [], [(0, 1, 2, 3)])
ob = bpy.data.objects.new("Thing", me)
other = bpy.data.objects.new("Other", me.copy())
co = bpy.data.collections.new("Heap")
sc.collection.children.link(co)
sc.collection.objects.link(ob)
co.objects.link(other)
img = bpy.data.images.new("Picture", 4, 4)
img.pack()
ma = bpy.data.materials.new("Paint")
ma.asset_mark()
text = bpy.data.texts.new("Lamp.ies")
text.write("IESNA:LM-63\nTILT=NONE\n")
IDS = {"Object": other, "Collection": co, "Image": img, "Material": ma, "Text": text}
SOCK = {"OBJECT": other, "COLLECTION": co, "IMAGE": img, "MATERIAL": ma}
WORDS = ("alpha", "Beta 2", "gamma_x")
truth = {}


def plain(v):
    if isinstance(v, bpy.types.ID):
        return {"ref": v.name}
    if isinstance(v, (bool, int, float, str)) or v is None:
        return v
    if isinstance(v, set):
        return sorted(v)
    try:
        return [plain(x) for x in v]
    except TypeError:
        return None


def number(p, i=0):
    """a value that is not the one it starts with"""
    lo, hi = max(p.soft_min, -50), min(p.soft_max, 50)
    start = p.default_array[i] if p.is_array else p.default
    for _ in range(50):
        v = random.uniform(lo, hi)
        v = round(v) if p.type == "INT" else round(v, 3)
        if v != start:
            return v
    return start


def fill(s):
    """a random value for a socket"""
    if not hasattr(s, "default_value"):
        return
    t = s.type
    p = s.bl_rna.properties.get("default_value")
    try:
        if t == "MENU":
            old = s.default_value
            try:
                s.default_value = "?!"
            except TypeError as e:
                import re
                w = re.findall(r"'([^']*)'", str(e).split("not found in")[1])
                if w:
                    s.default_value = random.choice([x for x in w if x != old] or w)
        elif t in SOCK:
            s.default_value = SOCK[t]
        elif t == "BOOLEAN":
            s.default_value = not s.default_value
        elif t == "STRING":
            s.default_value = random.choice(WORDS)
        elif t in ("VALUE", "INT"):
            s.default_value = number(p)
        elif t in ("VECTOR", "RGBA", "ROTATION", "INT_VECTOR"):
            n = len(s.default_value)
            s.default_value = [round(random.uniform(0, 1), 3) if t != "INT_VECTOR" else random.randint(1, 9) for _ in range(n)]
    except (TypeError, AttributeError, ValueError) as e:
        print("SAMPLE fill", s.node.bl_idname, s.identifier, e)


def says(n):
    """everything the public API tells about a node"""
    props = {}
    for p in n.bl_rna.properties:
        if p.identifier in BASE or p.type == "COLLECTION":
            continue
        v = getattr(n, p.identifier)
        if p.type == "POINTER" and v is not None and not isinstance(v, bpy.types.ID):
            continue
        props[p.identifier] = plain(v)
    side = lambda l: [{"id": s.identifier, "name": s.name, "type": s.type, "on": s.enabled and not s.is_unavailable, "hide": s.hide, "bare": s.hide_value, "many": s.is_multi_input, "value": plain(getattr(s, "default_value", None))} for s in l if s.type != "CUSTOM"]
    o = {"type": n.bl_idname, "props": props, "in": side(n.inputs), "out": side(n.outputs), "at": [n.location_absolute.x, n.location_absolute.y], "label": n.label, "mute": n.mute, "hide": n.hide, "frame": n.parent.name if n.parent else None}
    for l in ("enum_items", "capture_items", "repeat_items", "state_items", "bake_items", "viewer_items", "input_items", "output_items", "main_items", "generation_items", "bundle_items", "format_items", "list_items", "grid_items", "sample_attribute_items"):
        if hasattr(n, l):
            o.setdefault("lists", {})[l] = [[i.name, getattr(i, "socket_type", getattr(i, "data_type", None))] for i in getattr(n, l)]
    if hasattr(n, "paired_output"):
        o["pair"] = n.paired_output.name if n.paired_output else None
    if getattr(n, "color_ramp", None):
        r = n.color_ramp
        o["ramp"] = {"mode": r.color_mode, "ipo": r.interpolation, "hue": r.hue_interpolation, "stops": [[e.position, *e.color] for e in r.elements]}
    if getattr(n, "mapping", None):
        o["curves"] = {"extend": n.mapping.extend, "points": [[[p.location.x, p.location.y, p.handle_type] for p in c.points] for c in n.mapping.curves]}
    if getattr(n, "node_tree", None):
        o["group"] = n.node_tree.name
    return o


def close(t, name):
    truth[name] = {"tree": t.bl_idname, "nodes": {n.name: says(n) for n in t.nodes}, "links": [[l.from_node.name, l.from_socket.identifier, l.to_node.name, l.to_socket.identifier, l.is_muted] for l in t.links]}


def tree(name, kind):
    t = bpy.data.node_groups.new(name, kind)
    t.asset_mark()
    return t


def wire(t, n):
    """a link at every socket, each from a reroute of its own, so that it can be told which is which"""
    for s in list(n.inputs):
        if s.enabled and not s.is_unavailable and s.type != "CUSTOM":
            r = t.nodes.new("NodeReroute")
            r.name = f"i|{n.name}|{s.identifier}"
            t.links.new(r.outputs[0], s, verify_limits=False)
    for s in list(n.outputs):
        if s.enabled and not s.is_unavailable and s.type != "CUSTOM":
            r = t.nodes.new("NodeReroute")
            r.name = f"o|{n.name}|{s.identifier}"
            t.links.new(s, r.inputs[0], verify_limits=False)


def curves(m):
    for c in m.curves:
        lo, hi = c.points[0].location.x, c.points[-1].location.x
        p = c.points.new(lo + (hi - lo) * round(random.uniform(0.2, 0.8), 3), round(random.uniform(0.1, 0.9), 3))
        p.handle_type = "VECTOR"
    m.extend = "HORIZONTAL"
    m.update()


ENUMS = ("ENUM",)
SKIP = {"NodeGroupInput", "NodeGroupOutput", "NodeReroute", "NodeFrame", "NodeUndefined", "NodeCustomGroup", "ShaderNodeGroup", "GeometryNodeGroup", "ShaderNodeCustomGroup", "GeometryNodeCustomGroup",
        "GeometryNodeRepeatInput", "GeometryNodeRepeatOutput", "GeometryNodeSimulationInput", "GeometryNodeSimulationOutput", "GeometryNodeForeachGeometryElementInput", "GeometryNodeForeachGeometryElementOutput", "NodeClosureInput", "NodeClosureOutput"}
seen = set()
host = {"ShaderNodeTree": ma.node_tree}
for kind in ("ShaderNodeTree", "GeometryNodeTree"):
    probe = bpy.data.node_groups.new("probe", kind)
    for id in sorted(x for x in dir(bpy.types) if x.startswith(("ShaderNode", "GeometryNode", "FunctionNode", "Node"))):
        if id in SKIP:
            continue
        where = probe
        try:
            n = probe.nodes.new(id)
        except (RuntimeError, TypeError):
            try:
                # outputs of materials cannot be in a group
                n = (host.get(kind) or probe).nodes.new(id)
                where = host[kind]
            except (RuntimeError, TypeError, KeyError):
                continue
        # shader nodes are looked at in both kinds of trees when both have them
        if id in seen and kind == "ShaderNodeTree":
            continue
        seen.add(id)
        name = f"{kind[:2]} {id}"
        props = [p for p in n.bl_rna.properties if p.identifier not in BASE and not p.is_readonly and p.identifier not in ("active_index", "active_item", "active_input_index", "active_output_index", "active_generation_index", "active_main_index", "inspection_index", "ui_shortcut", "bytecode", "bytecode_hash", "socket_idname")]
        cases = [("start", lambda n: None)]
        for p in props:
            if p.type == "ENUM" and not p.is_enum_flag:
                for e in p.enum_items:
                    cases.append((f"{p.identifier}={e.identifier}", lambda n, p=p, e=e: setattr(n, p.identifier, e.identifier)))

        def change(n):
            for p in props:
                try:
                    if p.type == "BOOLEAN":
                        v = getattr(n, p.identifier)
                        setattr(n, p.identifier, [not x for x in v] if p.is_array else not v)
                    elif p.type in ("INT", "FLOAT"):
                        setattr(n, p.identifier, [number(p, i) for i in range(len(getattr(n, p.identifier)))] if p.is_array else number(p))
                    elif p.type == "STRING":
                        setattr(n, p.identifier, random.choice(WORDS))
                    elif p.type == "ENUM" and p.is_enum_flag:
                        setattr(n, p.identifier, {p.enum_items[0].identifier})
                    elif p.type == "POINTER" and p.fixed_type.identifier in IDS:
                        setattr(n, p.identifier, IDS[p.fixed_type.identifier])
                except (TypeError, AttributeError, ValueError, RuntimeError) as e:
                    print("SAMPLE prop", n.bl_idname, p.identifier, e)
            if getattr(n, "color_ramp", None):
                r = n.color_ramp
                r.color_mode, r.hue_interpolation, r.interpolation = "HSV", "CW", "EASE"
                e = r.elements.new(0.3)
                e.color = (0.9, 0.2, 0.1, 0.5)
            if getattr(n, "mapping", None) and hasattr(n.mapping, "curves"):
                curves(n.mapping)
        cases.append(("changed", change))
        if where is probe:
            t = tree(name, kind)
        else:
            m = bpy.data.materials.new(name)
            m.asset_mark()
            t = m.node_tree
            t.nodes.clear()
        for c, f in cases:
            for wired in (False, True):
                n = t.nodes.new(id)
                try:
                    f(n)
                except TypeError:
                    # not offered in this tree
                    t.nodes.remove(n)
                    break
                n.name = f"{c}{' +' if wired else ''}"
                if wired:
                    wire(t, n)
                else:
                    for s in n.inputs:
                        fill(s)
                    if id in ("ShaderNodeValue", "ShaderNodeRGB", "ShaderNodeNormal"):
                        fill(n.outputs[0])
        close(t, name)

# ---- lists of sockets
KINDS = ("FLOAT", "INT", "BOOLEAN", "VECTOR", "RGBA", "ROTATION", "MATRIX", "STRING", "MENU", "OBJECT", "IMAGE", "GEOMETRY", "COLLECTION", "MATERIAL", "BUNDLE", "CLOSURE", "FONT", "SOUND", "INT_VECTOR")


def add(l, kinds=KINDS, prefix=""):
    for k in kinds:
        try:
            l.new(k, prefix + k.title())
        except (RuntimeError, TypeError) as e:
            pass
    # the same name again, and one a node has already
    for w in ("Float", "Geometry", ""):
        try:
            l.new("FLOAT", prefix + w)
        except (RuntimeError, TypeError):
            pass


def both(t, make):
    for wired in (False, True):
        n = make()
        n = n if isinstance(n, tuple) else (n,)
        for x in n:
            x.name = x.bl_idname + (" +" if wired else "")
            for s in x.inputs:
                fill(s)
            if wired:
                wire(t, x)


t = tree("Lists", "GeometryNodeTree")
N = t.nodes.new


def capture():
    n = N("GeometryNodeCaptureAttribute")
    add(n.capture_items, ("FLOAT", "INT", "BOOLEAN", "FLOAT_VECTOR", "FLOAT_COLOR", "QUATERNION", "FLOAT4X4", "VECTOR", "RGBA", "ROTATION", "MATRIX"))
    n.domain = "FACE"
    return n


def menu():
    n = N("GeometryNodeMenuSwitch")
    n.data_type = "STRING"
    for w in ("Third", "One More", "A"):
        n.enum_items.new(w)
    n.enum_items.remove(n.enum_items[0])
    return n


def index():
    n = N("GeometryNodeIndexSwitch")
    n.data_type = "MATERIAL"
    n.index_switch_items.new()
    n.index_switch_items.new()
    n.index_switch_items.remove(n.index_switch_items[1])
    return n


def listed(id, *lists):
    def f():
        n = N(id)
        for l in lists:
            add(getattr(n, l))
        return n
    return f


def zone(kind, *lists):
    def f():
        i, o = N(kind + "Input"), N(kind + "Output")
        i.pair_with_output(o)
        for l in lists:
            add(getattr(o, l))
        return i, o
    return f


for f in (capture, menu, index, listed("GeometryNodeBake", "bake_items"), listed("GeometryNodeViewer", "viewer_items"), listed("FunctionNodeFormatString", "format_items"),
          listed("NodeEvaluateClosure", "input_items", "output_items"), listed("NodeCombineBundle", "bundle_items"), listed("NodeSeparateBundle", "bundle_items"),
          listed("GeometryNodeFieldToList", "list_items"), listed("GeometryNodeClosureToList", "list_items"), listed("GeometryNodeFieldToGrid", "grid_items"),
          zone("GeometryNodeRepeat", "repeat_items"), zone("GeometryNodeSimulation", "state_items"), zone("GeometryNodeForeachGeometryElement", "input_items", "main_items", "generation_items"),
          zone("NodeClosure", "input_items", "output_items")):
    both(t, f)
close(t, "Lists")

# ---- groups: every kind of socket, panels, names that meet
FACE = ("Float", "Int", "Bool", "Vector", "Color", "Rotation", "Matrix", "String", "Menu", "Object", "Image", "Collection", "Material", "Geometry", "Bundle", "Closure", "Font")
g = tree("Face", "GeometryNodeTree")
box = g.interface.new_panel("Box", default_closed=True)
deep = g.interface.new_panel("Deep")
g.interface.move_to_parent(deep, box, 0)
faces = []
for k in FACE:
    for parent in (None, box, deep):
        s = g.interface.new_socket(k + (" too" if parent else ""), in_out="INPUT", socket_type="NodeSocket" + k, parent=parent)
        s.description = "says " + k
        faces.append(s)
    g.interface.new_socket(k, in_out="OUTPUT", socket_type="NodeSocket" + k)
for k, d in (("Int", "INDEX"), ("Int", "ID_OR_INDEX"), ("Vector", "POSITION"), ("Vector", "NORMAL"), ("Matrix", "INSTANCE_TRANSFORM"), ("Vector", "HANDLE_LEFT"), ("Vector", "HANDLE_RIGHT")):
    s = g.interface.new_socket("By " + d.title(), in_out="INPUT", socket_type="NodeSocket" + k)
    s.default_input = d
for sub in ("PERCENTAGE", "FACTOR", "ANGLE", "TIME", "DISTANCE"):
    s = g.interface.new_socket("As " + sub.title(), in_out="INPUT", socket_type="NodeSocketFloat")
    s.subtype, s.default_value, s.min_value, s.max_value = sub, 0.25, -1.5, 2.5
i, o = g.nodes.new("NodeGroupInput"), g.nodes.new("NodeGroupOutput")
sw = g.nodes.new("GeometryNodeMenuSwitch")
sw.data_type = "FLOAT"
for w in ("Third", "Fourth"):
    sw.enum_items.new(w)
r = g.nodes.new("NodeReroute")
g.links.new(i.outputs["Menu"], r.inputs[0])
g.links.new(r.outputs[0], sw.inputs["Menu"])
g.links.new(sw.outputs[0], o.inputs["Float"])
g.links.new(i.outputs["Geometry"], o.inputs["Geometry"])
faces[FACE.index("Menu") * 3].default_value = "Third"
for s in g.interface.items_tree:
    if s.item_type == "SOCKET" and s.in_out == "INPUT" and hasattr(s, "default_value") and s.socket_type in ("NodeSocketInt", "NodeSocketFloat") and not s.name.startswith("As"):
        s.min_value, s.max_value, s.default_value = -3, 9, 4
    if s.item_type == "SOCKET" and s.in_out == "OUTPUT" and s.socket_type in ("NodeSocketFloat", "NodeSocketVector"):
        s.default_attribute_name, s.attribute_domain = "made_" + s.name.lower(), "FACE"
close(g, "Face")
truth["Face"]["interface"] = [{"name": s.name, "out": s.in_out == "OUTPUT", "type": s.socket_type, "panel": s.parent.name if s.parent and s.parent.index != -1 else "", "default": plain(getattr(s, "default_value", None)), "min": getattr(s, "min_value", None), "max": getattr(s, "max_value", None), "implicit": getattr(s, "default_input", "VALUE"), "attribute": s.default_attribute_name if hasattr(s, "default_attribute_name") else "", "id": s.identifier, "desc": s.description} for s in g.interface.items_tree if s.item_type == "SOCKET"]
t = tree("Calls", "GeometryNodeTree")
for wired in (False, True):
    n = t.nodes.new("GeometryNodeGroup")
    n.node_tree = g
    n.name = "call" + (" +" if wired else "")
    for s in n.inputs:
        fill(s)
    if wired:
        wire(t, n)
close(t, "Calls")

# ---- layout: frames in frames, bends, switched off nodes and links, many links at one socket
t = tree("Layout", "GeometryNodeTree")
f1, f2 = t.nodes.new("NodeFrame"), t.nodes.new("NodeFrame")
f1.name, f2.name, f1.label, f2.label = "Outer", "Inner", "All of it", "A part"
f2.parent = f1
f1.location, f2.location = (100, 50), (20, -30)
a = t.nodes.new("ShaderNodeMath")
a.name, a.parent, a.location, a.operation, a.mute = "off", f2, (7, 9), "COSINE", True
b = t.nodes.new("ShaderNodeMath")
b.name, b.parent, b.location, b.hide, b.label = "small", f1, (300, 1), True, "Small one"
b.inputs[1].hide = True
r1, r2 = t.nodes.new("NodeReroute"), t.nodes.new("NodeReroute")
r1.name, r2.name = "bend", "bend 2"
t.links.new(a.outputs[0], r1.inputs[0])
t.links.new(r1.outputs[0], r2.inputs[0])
t.links.new(r2.outputs[0], b.inputs[0])
l = t.links.new(a.outputs[0], b.inputs[1])
l.is_muted = True
j = t.nodes.new("GeometryNodeJoinGeometry")
j.name = "join"
for k in range(4):
    c = t.nodes.new("GeometryNodeMeshLine")
    c.name = f"line {k}"
    c.inputs["Count"].default_value = k + 2
    t.links.new(c.outputs[0], j.inputs[0], verify_limits=False)
t.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
o = t.nodes.new("NodeGroupOutput")
o.name = "out"
t.links.new(j.outputs[0], o.inputs[0])
j.inputs[0].links[0].swap_multi_input_sort_id(j.inputs[0].links[2])
close(t, "Layout")

# ---- a modifier with inputs
m = ob.modifiers.new("Nodes", "NODES")
m.node_group = g
truth["modifier"] = {}
for s in g.interface.items_tree:
    if s.item_type != "SOCKET":
        continue
    x = getattr(m.properties.inputs if s.in_out == "INPUT" else m.properties.outputs, s.identifier, None)
    if x is None:
        continue
    k = s.socket_type
    if s.in_out == "OUTPUT":
        x.attribute_name = "to_" + s.name
        truth["modifier"][s.identifier] = {"attribute": "to_" + s.name}
    elif s.name == "Float too" and s.parent.name == "Deep":
        x.type, x.attribute_name = "ATTRIBUTE", "weight"
        truth["modifier"][s.identifier] = {"attribute": "weight"}
    elif hasattr(x, "value"):
        v = {"NodeSocketFloat": 2.5, "NodeSocketInt": 7, "NodeSocketBool": True, "NodeSocketVector": (1.0, 2.0, 3.0), "NodeSocketColor": (0.1, 0.2, 0.3, 0.4), "NodeSocketRotation": (0.1, 0.2, 0.3), "NodeSocketString": "words", "NodeSocketObject": other, "NodeSocketImage": img, "NodeSocketCollection": co, "NodeSocketMaterial": ma, "NodeSocketMenu": "Fourth"}.get(k)
        try:
            if v is not None:
                x.value = v
        except TypeError as e:
            print("SAMPLE modifier", s.name, s.parent.name, e)
        truth["modifier"][s.identifier] = plain(x.value)
o2 = bpy.data.objects.new("Join", bpy.data.meshes.new("Empty"))
sc.collection.objects.link(o2)
o2.modifiers.new("Nodes", "NODES").node_group = bpy.data.node_groups["Layout"]
dg = bpy.context.evaluated_depsgraph_get()
truth["join"] = [round(v.co.z, 3) for v in o2.evaluated_get(dg).data.vertices]

for x in ("probe", "probe.001"):
    if x in bpy.data.node_groups:
        bpy.data.node_groups.remove(bpy.data.node_groups[x])
with open(JOUT, "w") as f:
    json.dump(truth, f)
bpy.ops.wm.save_as_mainfile(filepath=OUT, compress=True)
print("SAMPLE:", len(truth), "trees,", sum(len(t["nodes"]) for t in truth.values() if isinstance(t, dict) and "nodes" in t), "nodes")
