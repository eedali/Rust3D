"""Measures where .blend files keep their properties, so that they can be read.

Run with:  $REFERENCE -b --factory-startup -P tools/blend_map.py -- out.json

A .blend file describes its own structs (DNA), but not what the fields mean. This script finds it out from the
outside: it sets every property through the public Python API and looks which field of the described structs changed in
memory. No source code of the program is involved. Result per type: property -> [field, kind, ...].
"""
import bpy, ctypes, json, os, struct, sys, tempfile

OUT = sys.argv[sys.argv.index("--") + 1]


# ---- the self description of a file
def load(path):
    b = open(path, "rb").read()
    if b[:4] == b"\x28\xb5\x2f\xfd":
        raise SystemExit("save the file without compression")
    return b


def blocks(b):
    p = int(b[7:9]) if b[7:9].isdigit() else 12
    while p < len(b):
        nr, old, ln, n = struct.unpack_from("<iQqq", b, p + 4)
        yield b[p:p + 4].rstrip(b"\0").decode(), old, nr, n, p + 32, ln
        if b[p:p + 4] == b"ENDB":
            return
        p += 32 + ln


class Dna:
    def __init__(self, b, o):
        def names(p):
            n = struct.unpack_from("<i", b, p + 4)[0]
            p += 8
            out = []
            for _ in range(n):
                e = b.index(0, p)
                out.append(b[p:e].decode())
                p = e + 1
            return out, o + ((p - o + 3) & ~3)
        N, p = names(o + 4)
        T, p = names(p)
        L = struct.unpack_from("<%dH" % len(T), b, p + 4)
        p += 4 + 2 * len(T)
        p = o + ((p - o + 3) & ~3)
        n = struct.unpack_from("<i", b, p + 4)[0]
        p += 8
        self.size = dict(zip(T, L))
        self.structs, self.list = {}, []
        for _ in range(n):
            t, k = struct.unpack_from("<HH", b, p)
            p += 4
            f = []
            for _ in range(k):
                a, c = struct.unpack_from("<HH", b, p)
                p += 4
                f.append((T[a], N[c]))
            self.structs[T[t]] = f
            self.list.append(T[t])
        self.flat = {}

    def leaves(self, s, base=0, pre=""):
        """(offset, size, type, name) of every plain value in a struct."""
        out = []
        for t, n in self.structs[s]:
            dims = [int(x[:-1]) for x in n.split("[")[1:]]
            name = n.split("[")[0]
            count = 1
            for d in dims:
                count *= d
            ptr = name.startswith("*") or name.startswith("(")
            size = 8 if ptr else self.size[t]
            name = name.strip("(*)")
            for i in range(count):
                q = pre + name + (("[%d]" % i) if dims else "")
                if ptr:
                    out.append((base, 8, "*", q))
                elif t in self.structs:
                    out += self.leaves(t, base, q + ".")
                else:
                    out.append((base, size, t, q))
                base += size
        return out

    def of(self, s):
        if s not in self.flat:
            self.flat[s] = self.leaves(s)
        return self.flat[s]


FMT = {"char": "b", "int8_t": "b", "uchar": "B", "short": "h", "ushort": "H", "int": "i", "float": "f", "double": "d", "int64_t": "q", "uint64_t": "Q", "*": "Q", "bool": "B"}


# ---- what a type looks like in memory
class Spot:
    """One struct in memory, and the ones it points to."""

    def __init__(self, dna, name, ptr, subs=()):
        self.parts = [(name, ptr, "")]
        for field, sub in subs:
            off = next((l[0] for l in dna.of(name) if l[3] == field), None)
            if off is None:
                continue
            p = struct.unpack("<Q", ctypes.string_at(ptr + off, 8))[0]
            if p and sub in dna.structs:
                self.parts.append((sub, p, field + ">"))
        self.dna = dna

    def snap(self):
        return [ctypes.string_at(p, self.dna.size[n]) for n, p, _ in self.parts]

    def changed(self, a, b):
        out = []
        for (n, _, pre), x, y in zip(self.parts, a, b):
            if x == y:
                continue
            for o, s, t, f in self.dna.of(n):
                if x[o:o + s] != y[o:o + s] and t in FMT:
                    out.append((pre + f, t, struct.unpack("<" + FMT[t], x[o:o + s])[0], struct.unpack("<" + FMT[t], y[o:o + s])[0]))
        return out

    def find(self, s, name):
        for (n, _, pre), x in zip(self.parts, s):
            if name.startswith(pre):
                for o, z, t, f in self.dna.of(n):
                    if pre + f == name:
                        return struct.unpack("<" + FMT[t], x[o:o + z])[0]


def probe(x, spot, skip=()):
    """property -> where it lives"""
    out = {}
    for p in x.bl_rna.properties:
        n = p.identifier
        if n in skip or n in ("rna_type", "name", "use_pin_to_last", "is_active", "is_runtime_data", "tag", "use_extra_user", "use_fake_user", "warning_propagation", "show_texture", "location_absolute", "co_ui") or p.is_readonly or n.startswith(("show_expanded", "ui_")):
            continue
        try:
            old = getattr(x, n)
            if p.type == "BOOLEAN" and not p.is_array:
                setattr(x, n, False)
                a = spot.snap()
                setattr(x, n, True)
                b = spot.snap()
                c = spot.changed(a, b)
                setattr(x, n, old)
                c = [q for q in c if q[1] not in ("float", "*") and bin((q[2] ^ q[3]) & 0xFFFFFFFF).count("1") == 1]
                if c:
                    f, _, u, v = c[0]
                    bit = (u ^ v) & 0xFFFFFFFF
                    out[n] = [f, "b", bit, 1 if u & bit else 0]
            elif p.type == "BOOLEAN":
                r = []
                for i in range(p.array_length):
                    v = [False] * p.array_length
                    setattr(x, n, v)
                    a = spot.snap()
                    v[i] = True
                    setattr(x, n, v)
                    c = [q for q in spot.changed(a, spot.snap()) if q[1] not in ("float", "*")]
                    if c:
                        r.append([c[0][0], (c[0][2] ^ c[0][3]) & 0xFFFFFFFF, 1 if c[0][2] & (c[0][2] ^ c[0][3]) else 0])
                setattr(x, n, old)
                if len(r) == p.array_length:
                    out[n] = [r[0][0], "B", r]
            elif p.type == "ENUM" and p.is_enum_flag:
                r = {}
                for e in p.enum_items:
                    setattr(x, n, set())
                    a = spot.snap()
                    try:
                        setattr(x, n, {e.identifier})
                    except TypeError:
                        continue
                    c = [q for q in spot.changed(a, spot.snap()) if q[1] not in ("float", "*")]
                    if c:
                        r[e.identifier.lower()] = (c[0][2] ^ c[0][3]) & 0xFFFFFFFF
                        f = c[0][0]
                setattr(x, n, old)
                if r:
                    out[n] = [f, "s", r]
            elif p.type == "ENUM":
                items = [e.identifier for e in p.enum_items]
                got = []
                for e in items:
                    try:
                        setattr(x, n, e)
                        if getattr(x, n) == e:
                            got.append((e, spot.snap()))
                    except TypeError:
                        pass
                try:
                    setattr(x, n, old)
                except TypeError:
                    pass
                if len(got) > 1:
                    cand = {}
                    for i, (e, s) in enumerate(got[1:]):
                        for f, t, _, _ in spot.changed(got[0][1], s):
                            if t not in ("float", "*", "double"):
                                cand[f] = cand.get(f, 0) + 1
                    best = None
                    for f in cand:
                        v = [spot.find(s, f) & 0xFFFFFFFF for _, s in got]
                        mask = 0
                        for w in v:
                            mask |= w ^ v[0]
                        if len({w & mask for w in v}) == len(v):
                            # the value the item is said to have decides between several fields
                            said = sum((p.enum_items[e].value & 0xFFFFFFFF) == w for (e, _), w in zip(got, v))
                            if best is None or said > best[0]:
                                best = (said, f, 0, {e.lower(): (w if w < 1 << 31 else w - (1 << 32)) for (e, _), w in zip(got, v)}) if said == len(v) else (said, f, mask, {e.lower(): w & mask for (e, _), w in zip(got, v)})
                    if best and best[0] == len(got):
                        # choices that this very thing refuses (another kind of tree, another data type) go by their number
                        for e in p.enum_items:
                            best[3].setdefault(e.identifier.lower(), e.value)
                    if best:
                        out[n] = [best[1], "e", best[3]] + ([best[2]] if best[2] else [])
            elif p.type in ("INT", "FLOAT"):
                k = p.array_length if p.is_array else 1
                lo, hi = p.hard_min, p.hard_max
                def fit(v):
                    v = min(max(v, lo), hi)
                    return int(v) if p.type == "INT" else v
                va = [fit(max(lo, 0) + (0.311 if p.type == "FLOAT" else 2) + i * (0.0625 if p.type == "FLOAT" else 1)) for i in range(k)]
                vb = [fit(max(lo, 0) + (0.437 if p.type == "FLOAT" else 3) + i * (0.0625 if p.type == "FLOAT" else 1)) for i in range(k)]
                put = lambda v: setattr(x, n, v if p.is_array else v[0])
                keep = list(old) if p.is_array and not hasattr(old, "row") else old
                if hasattr(old, "row"):
                    continue
                put(va)
                a = spot.snap()
                ra = list(getattr(x, n)) if p.is_array else [getattr(x, n)]
                put(vb)
                b = spot.snap()
                rb = list(getattr(x, n)) if p.is_array else [getattr(x, n)]
                c = spot.changed(a, b)
                setattr(x, n, keep)
                near = lambda u, v: abs(u - v) <= 1e-5 * max(1, abs(v))
                hit = [q for q in c if near(q[2], ra[0]) and near(q[3], rb[0]) and q[1] != "*"]
                if hit:
                    out[n] = [hit[0][0], "i" if p.type == "INT" else "f"] + ([k] if k > 1 else [])
                else:
                    # kept in another unit
                    d = [q for q in c if q[1] == "float" and rb[0] != ra[0]]
                    for q in d:
                        m = (q[3] - q[2]) / (rb[0] - ra[0])
                        if m and near(q[2] - ra[0] * m, 0) and near(q[3] - rb[0] * m, 0):
                            out[n] = [q[0], "x", 1 / m]
                            break
            elif p.type == "STRING":
                a = spot.snap()
                setattr(x, n, "Qz")
                c = spot.changed(a, spot.snap())
                setattr(x, n, old)
                c = [q for q in c if q[0].endswith("[0]") and q[3] == ord("Q")]
                if c:
                    out[n] = [c[0][0][:-3], "t"]
            elif p.type == "POINTER":
                t = p.fixed_type.identifier
                if t in IDS:
                    v = IDS[t]
                    setattr(x, n, None)
                    a = spot.snap()
                    setattr(x, n, v)
                    c = [q for q in spot.changed(a, spot.snap()) if q[1] == "*" and q[3] == v.as_pointer()]
                    setattr(x, n, old)
                    if c:
                        out[n] = [c[0][0], "p"]
        except (AttributeError, TypeError, RuntimeError, ValueError, OverflowError) as e:
            pass
    return out


# ---- one of everything
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.context.preferences.filepaths.use_file_compression = False
sc = bpy.context.scene
link = lambda n, d: (lambda o: (sc.collection.objects.link(o), o)[1])(bpy.data.objects.new(n, d))
me = bpy.data.meshes.new("M")
me.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1)], [], [(0, 1, 2, 3), (0, 1, 4)])
ob, other = link("O", me), link("Other", me.copy())
cu = bpy.data.curves.new("C", "CURVE")
s = cu.splines.new("BEZIER"); s.bezier_points.add(1)
s2 = cu.splines.new("NURBS"); s2.points.add(3)
curve = link("Curve", cu)
txt = link("Text", bpy.data.curves.new("T", "FONT"))
lat = link("Lattice", bpy.data.lattices.new("L"))
arm = link("Arm", bpy.data.armatures.new("A"))
bpy.context.view_layer.objects.active = arm
bpy.ops.object.mode_set(mode="EDIT")
e1 = arm.data.edit_bones.new("B1"); e1.tail = (0, 0, 1)
e2 = arm.data.edit_bones.new("B2"); e2.head = (0, 0, 1); e2.tail = (0, 0, 2); e2.parent = e1
bpy.ops.object.mode_set(mode="OBJECT")
bpy.ops.object.mode_set(mode="POSE"); bpy.ops.object.mode_set(mode="OBJECT")
img = bpy.data.images.new("I", 4, 4)
ma = bpy.data.materials.new("Ma"); ma.use_nodes = True
wo = bpy.data.worlds.new("W"); sc.world = wo
co = bpy.data.collections.new("Co"); sc.collection.children.link(co)
vg = ob.vertex_groups.new(name="G")
sk = other.shape_key_add(name="Basis"); sk = other.shape_key_add(name="K")
tex = bpy.data.textures.new("Te", "CLOUDS")
IDS = {"Object": other, "Collection": co, "Image": img, "Material": ma, "Mesh": me, "Curve": cu, "World": wo, "Texture": tex, "Armature": arm.data, "Action": None}
cam = link("Cam", bpy.data.cameras.new("Cam"))
lights = {t: link("L" + t, bpy.data.lights.new("L" + t, t)) for t in ("POINT", "SUN", "SPOT", "AREA")}

cases = []  # (key, instance, pointers inside that count as part of it)
fails = []
# key, instance, the same thing in a file ("OB:O/modifiers.3": block, then pointers and list places), pointers that count as part of it
P = lambda k, x, where, *subs: cases.append((k, x, where, subs)) if x is not None else fails.append(k + " (nothing)")
for host in (ob, curve):
    for t in [e.identifier for e in bpy.types.Modifier.bl_rna.properties["type"].enum_items]:
        if any(c[0] == t for c in cases):
            continue
        try:
            m = host.modifiers.new(t.title(), t)
        except (RuntimeError, TypeError):
            m = None
        if m:
            P(t, m, "OB:%s/modifiers.?" % host.name)
for t in [e.identifier for e in bpy.types.Constraint.bl_rna.properties["type"].enum_items]:
    for host in (ob, arm.pose.bones[1]):
        try:
            c = host.constraints.new(t)
        except (RuntimeError, TypeError):
            continue
        P(t + "_CON", c, "OB:O/constraints.?" if host == ob else "OB:Arm/pose/chanbase.1/constraints.?", "data")
        break
P("Object", ob, "OB:O"); P("Mesh", me, "ME:M"); P("Curve", cu, "CU:C"); P("TextCurve", txt.data, "CU:T")
P("Spline", s, "CU:C/nurb.0"); P("BezierSplinePoint", s.bezier_points[0], "CU:C/nurb.0/bezt"); P("SplinePoint", s2.points[0], "CU:C/nurb.1/bp")
P("Lattice", lat.data, "LT:L"); P("Armature", arm.data, "AR:A"); P("Bone", arm.data.bones[1], "AR:A/bonebase.0/childbase.0"); P("PoseBone", arm.pose.bones[1], "OB:Arm/pose/chanbase.1")
P("Camera", cam.data, "CA:Cam"); P("Material", ma, "MA:Ma"); P("World", wo, "WO:W"); P("Image", img, "IM:I"); P("Collection", co, "GR:Co"); P("Scene", sc, "SC:" + sc.name)
for t, l in lights.items():
    P("Light" + t, l.data, "LA:L" + t)
act = bpy.data.actions.new("Act")
ad = ob.animation_data_create()
ad.action = act
ob.keyframe_insert("location", frame=1)
ob.keyframe_insert("location", frame=10)
fc = act.layers[0].strips[0].channelbags[0].fcurves[0]
FC = "AC:Act/strip_keyframe_data_array>0/channelbag_array>0/fcurve_array>0"
P("FCurve", fc, FC); P("Keyframe", fc.keyframe_points[0], FC + "/bezt"); P("AnimData", ad, "OB:O/adt"); P("Action", act, "AC:Act")
for t in [e.identifier for e in bpy.types.FModifier.bl_rna.properties["type"].enum_items]:
    try:
        P("FM_" + t, fc.modifiers.new(t), FC + "/modifiers.%d" % (len(fc.modifiers) - 1), "data")
    except (RuntimeError, TypeError):
        pass
d = ob.driver_add("scale", 0)
v = d.driver.variables.new()
DR = "OB:O/adt/drivers.0/driver"
P("Driver", d.driver, DR); P("DriverVariable", v, DR + "/variables.0")
tr = ad.nla_tracks.new()
st = tr.strips.new("S", 1, act)
P("NlaTrack", tr, "OB:O/adt/nla_tracks.0"); P("NlaStrip", st, "OB:O/adt/nla_tracks.0/strips.0")
P("ShapeKey", sk, "KE:*/block.1"); P("TimelineMarker", sc.timeline_markers.new("X", frame=4), "SC:%s/markers.0" % sc.name)
P("LayerCollection", bpy.context.view_layer.layer_collection.children[0], "SC:%s/view_layers.0/layer_collections.0/layer_collections.0" % sc.name)
P("ViewLayer", bpy.context.view_layer, "SC:%s/view_layers.0" % sc.name)
trees = {"ShaderNodeTree": ma.node_tree, "GeometryNodeTree": bpy.data.node_groups.new("GN", "GeometryNodeTree"), "CompositorNodeTree": bpy.data.node_groups.new("CN", "CompositorNodeTree")}
WHERE = {"ShaderNodeTree": "MA:Ma/nodetree", "GeometryNodeTree": "NT:GN", "CompositorNodeTree": "NT:CN"}
nodes = []
for tn, tree in trees.items():
    for base in ("ShaderNode", "GeometryNode", "FunctionNode", "CompositorNode", "Node"):
        for id in sorted(x for x in dir(bpy.types) if x.startswith(base)):
            if any(n[0] == id for n in nodes) or id.endswith("CustomGroup"):
                continue
            try:
                n = tree.nodes.new(id)
            except (RuntimeError, TypeError):
                continue
            nodes.append((id, n))
            P(id, n, WHERE[tn] + "/nodes.?", "storage")

ma.use_fake_user = img.use_fake_user = True
for t in trees.values():
    if t.library is None and hasattr(t, "use_fake_user") and t.name in bpy.data.node_groups:
        t.use_fake_user = True
path = os.path.join(tempfile.gettempdir(), "r3d_blend_map.blend")
bpy.ops.wm.save_as_mainfile(filepath=path, compress=False, copy=True)
b = load(path)
os.remove(path)
B = list(blocks(b))
o = next(x for x in B if x[0] == "DNA1")
dna = Dna(b, o[4])
at = {x[1]: x for x in B}


class Spots:
    """The same things in the file, where every block says what struct it is."""

    def field(k, f):
        return next(l for l in dna.of(dna.list[k[2]]) if l[3] == f)

    def ptr(k, f, at_=0):
        o = Spots.field(k, f)[0]
        return at.get(struct.unpack_from("<Q", b, k[4] + o + at_)[0])

    def go(where):
        code, _, rest = where.partition(":")
        name, *path = rest.split("/")
        k = next(x for x in B if x[0] == code and (name == "*" or b[x[4] + Spots.field(x, "id.name[0]")[0] + 2:].split(b"\0", 1)[0].decode() == name))
        for p in path:
            if "." in p:
                f, n = p.split(".")
                k = Spots.ptr(k, f + ".first")
                for _ in range(int(n)):
                    k = at.get(struct.unpack_from("<Q", b, k[4])[0])  # every list element starts with the next one
            elif ">" in p:
                f, n = p.split(">")
                l = Spots.ptr(k, f)
                k = at[struct.unpack_from("<Q", b, l[4] + 8 * int(n))[0]]
            else:
                k = Spots.ptr(k, p)
        return k


# all places first: setting properties can change the order
places = []
for key, x, where, subs in cases:
    if where.endswith("?"):
        # the place in the list, which is not the order they were made in
        up = x.path_from_id().rsplit("[", 1)[0]
        l = x.id_data.path_resolve(up)
        where = where[:-1] + str(next(i for i, y in enumerate(l) if y.as_pointer() == x.as_pointer()))
    places.append((key, x, where, subs))
res = {}
for key, x, where, subs in places:
    try:
        k = Spots.go(where)
        name = dna.list[k[2]]
        sub = [(f, dna.list[q[2]]) for f in subs for q in [Spots.ptr(k, f)] if q]
    except (StopIteration, KeyError, TypeError) as e:
        fails.append(key + " (not in the file: %s)" % where)
        continue
    res[key] = {"dna": sub[0][1] if key.endswith("_CON") and sub else name, "props": probe(x, Spot(dna, name, x.as_pointer(), sub))}

# structs inside structs: found by the address of the part
def inner(key, x, host, hname):
    base, ptr = host.as_pointer(), x.as_pointer()
    if 0 <= ptr - base < dna.size[hname]:
        res[key] = {"dna": hname, "props": probe(x, Spot(dna, hname, base))}
    else:
        fails.append(key + " (outside)")
inner("CameraDOFSettings", cam.data.dof, cam.data, "Camera")
inner("RenderSettings", sc.render, sc, "Scene")
inner("ColorManagedViewSettings", sc.view_settings, sc, "Scene")
inner("UnitSettings", sc.unit_settings, sc, "Scene")
inner("ImageFormatSettings", sc.render.image_settings, sc, "Scene")
inner("SceneEEVEE", sc.eevee, sc, "Scene")
inner("DriverTarget", v.targets[0], v, "DriverVar")
# kinds of objects and parents: enums that cannot be set freely
kinds = {o.type.lower(): o for o in bpy.data.objects}
for t, make in {"meta": bpy.data.metaballs, "curves": bpy.data.hair_curves, "pointcloud": bpy.data.pointclouds, "volume": bpy.data.volumes, "speaker": bpy.data.speakers, "greasepencil": bpy.data.grease_pencils, "light_probe": bpy.data.lightprobes}.items():
    try:
        d_ = make.new(t, "SPHERE") if t == "light_probe" else make.new(t)
        o_ = bpy.data.objects.new(t, d_)
        kinds[o_.type.lower()] = o_
    except (RuntimeError, TypeError) as e:
        fails.append(t + " " + str(e))
kinds["surface"] = bpy.data.objects.new("s", bpy.data.curves.new("s", "SURFACE"))
kinds["empty"] = bpy.data.objects.new("e", None)
number = lambda o, f: Spot(dna, "Object", o.as_pointer()).find(Spot(dna, "Object", o.as_pointer()).snap(), f)
res["Object"]["props"]["type"] = ["type", "e", {k: number(o, "type") for k, o in kinds.items()}]
parents = {}
child = kinds["empty"]
for t, p in (("OBJECT", other), ("BONE", arm), ("ARMATURE", arm), ("VERTEX", other), ("VERTEX_3", other), ("LATTICE", lat)):
    child.parent = p
    if t == "BONE":
        child.parent_bone = "B1"
    child.parent_type = t
    parents[t.lower()] = number(child, "partype")
res["Object"]["props"]["parent_type"] = ["partype", "e", parents]
k = Spots.go("SC:%s/toolsettings" % sc.name)
res["ToolSettings"] = {"dna": "ToolSettings", "props": probe(sc.tool_settings, Spot(dna, "ToolSettings", sc.tool_settings.as_pointer()))}

# words that carry the name of the program get one that says what they do
stem = os.path.splitext(os.path.basename(bpy.app.binary_path))[0].lower()
open(OUT, "w").write(json.dumps(res, separators=(",", ":"), sort_keys=True).replace(f'"{stem}_', '"flipped_'))
print("BLEND MAP:", len(res), "types,", sum(len(r.get("props", {})) for r in res.values()), "properties; without:", fails)
