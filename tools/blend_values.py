"""What the nodes of the reference give, against what ours give after the import.

    $REFERENCE -b --factory-startup -P tools/blend_values.py -- make <folder>      writes values.blend and values.json
    R3D_BLEND=<folder>/values.blend R3D_OUT=<folder>/ours.json cargo test -p r3d-io --test blend_nodes -- --ignored run_file
    python tools/blend_values.py compare <folder> [-v] [part of a name]

One object per node and choice. Values are written into the positions of the points of a small mesh or curve, geometry is
kept as it is. Inputs are fed with random attributes, so that every point asks another question. What differs for a reason
(KNOWN) is told apart from the rest.
"""
import json, math, os, random, sys

WORDS = 24  # choices of one setting at most
# not the same by nature
NOISE = ("ImportText",)
SKIP = ("Viewer", "Group", "Frame", "Reroute", "Simulation", "Repeat", "Foreach", "Closure", "Bundle", "Import", "SelfObject", "ActiveCamera", "3DCursor", "Tool", "SceneTime", "ViewportTransform", "Mouse", "EvaluateClosure", "Warning", "CameraInfo", "GreasePencil", "NamedLayer", "XPBD", "XpbdSolver")
# inputs that stay at one value, because the node means nothing with others
STILL = {("ShaderNodeRadialTiling", "Sides"): 5.3}
FONT = "C:/Windows/Fonts/arial.ttf"
# (part of the question, part of the answer or "", why it is not the same)
KNOWN = (
    ("QUATERNION", "there [0.0, 0.0, 0.0]", "where nothing is found there is a rotation that squeezes everything to nothing; ours leaves things as they are"),
    ("GeometryNodeIndexSwitch STRING", "", "a text is the same for all elements here"),
    ("GeometryNodeInputMeshEdgeAngle > Signed", "", "strongly bent quads: the sign of the angle depends on how they are cut"),
    ("GeometryNodeSampleNearest", "", "several edges or corners are equally near"),
    ("GeometryNodeIndexOfNearest", "", "several corners are equally near"),
    ("GeometryNodeMeshBoolean", "", "another solver: the same body, cut into other faces"),
    ("GeometryNodeMeshBevel", "", "another bevel, see the notes"),
    ("GeometryNodeFillCurve", "", "another triangulation where curves cross"),
    ("GeometryNodeSubdivisionSurface", "", "creases are weighted in another way"),
    ("GeometryNodeTagFilter", "", "a filter that is not empty finds nothing there"),
    ("GeometryNodePointsToVolume", "", "too few voxels: ours are not there, theirs stay points"),
    ("GeometryNodeSetCurveNormal Free", "", "free normals are not made as long as 1 between the points there"),
    ("GeometryNodeUVTangent", "", "the map is random here, so that neighbours do not fit; on real maps they are equal"),
    ("AccumulateField TRANSFORM", "", "means of turns: one of nearly 180 degrees goes round the other way"),
    ("GeometryNodeFieldOnDomain FLOAT4X4", "", "means of turns: one of nearly 180 degrees goes round the other way"),
    ("GeometryNodeFieldOnDomain FACE FLOAT4X4", "", "means of turns: one of nearly 180 degrees goes round the other way"),
    ("GeometryNodeFieldOnDomain EDGE FLOAT4X4", "", "means of turns: one of nearly 180 degrees goes round the other way"),
    ("ShaderNodeBlackbody", "", "below 800 K"),
    ("ShaderNodeRadialTiling", "", "the coordinates in the round part of a corner"),
    ("GeometryNodeTrimCurve = Curve 1 GeometryNodeInputTangent", "", "the direction of a curve that was cut down to one point"),
)


def make(folder):
    import bpy

    bpy.ops.wm.read_factory_settings(use_empty=True)
    sc = bpy.context.scene
    rnd = random.Random(7)
    KINDS = {"f": "FLOAT", "u": "FLOAT", "v": "FLOAT_VECTOR", "c": "FLOAT_COLOR", "i": "INT", "j": "INT", "b": "BOOLEAN"}

    def value(k):
        if k == "f":
            return rnd.uniform(-2, 2)
        if k == "u":
            return rnd.uniform(0, 1)
        if k == "v":
            return [rnd.uniform(-2, 2) for _ in range(3)]
        if k == "c":
            return [rnd.uniform(0, 1) for _ in range(3)] + [1]
        return {"i": rnd.randint(-6, 9), "j": rnd.randint(0, 6), "b": rnd.random() < 0.5}[k]

    def fill(data, n):
        for k, t in KINDS.items():
            for i in range(4):
                a = data.attributes.new(f"{k}{i}", t, "POINT")
                for x in range(n):
                    setattr(a.data[x], {"v": "vector", "c": "color"}.get(k, "value"), value(k))

    bpy.ops.mesh.primitive_grid_add(x_subdivisions=7, y_subdivisions=5, size=2)
    mesh = bpy.context.object.data
    for v in mesh.vertices:
        v.co += __import__("mathutils").Vector([rnd.uniform(-0.12, 0.12) for _ in range(3)])
    fill(mesh, len(mesh.vertices))
    curve = bpy.data.curves.new("Base Curves", "CURVE")
    curve.dimensions, curve.resolution_u = "3D", 6
    for k, (kind, n) in enumerate((("BEZIER", 4), ("POLY", 5), ("NURBS", 6))):
        p = curve.splines.new(kind)
        (p.bezier_points if kind == "BEZIER" else p.points).add(n - 1)
        p.use_cyclic_u, p.resolution_u, p.order_u = kind == "POLY", 6, 4
        for i in range(n):
            at = [i * 0.5 - 1 + rnd.uniform(-0.1, 0.1), k * 0.8 - 1 + math.sin(i * 2) * 0.3, rnd.uniform(-0.3, 0.3)]
            if kind == "BEZIER":
                q = p.bezier_points[i]
                q.co, q.handle_left_type, q.handle_right_type = at, "FREE", "FREE"
                q.handle_left, q.handle_right = [at[0] - 0.2, at[1] - 0.1, at[2]], [at[0] + 0.15, at[1] + 0.2, at[2] + 0.1]
            else:
                q = p.points[i]
                q.co = at + [1]
            q.radius, q.tilt = rnd.uniform(0.5, 1.5), rnd.uniform(-1, 1)
    bpy.data.objects.remove(bpy.context.object)
    other = bpy.data.meshes.new("Other")
    other.from_pydata([(-1, -1, -0.5), (1, -1.2, -0.4), (0.9, 1, -0.6), (-1.1, 1, -0.5), (0, 0.1, 1.2)], [], [(3, 2, 1, 0), (0, 1, 4), (1, 2, 4), (2, 3, 4), (3, 0, 4)])
    ocorner = bpy.data.objects.new("Other", other)
    ocorner.location, ocorner.rotation_euler, ocorner.scale = (0.3, 0.2, 0.1), (0.2, 0.3, 0.4), (1.1, 0.9, 1.2)
    sc.collection.objects.link(ocorner)
    material = bpy.data.materials.new("Stuff")
    image = bpy.data.images.new("Picture", 16, 16)
    image.pixels = [x for y in range(16) for x_ in range(16) for x in (x_ / 15, y / 15, ((x_ ^ y) & 3) / 3, 1)]
    image.pack()

    # what cannot be seen in the positions of the result: this field takes their place
    tangent = ("GeometryNodeInputTangent", {}, 0)
    SEE = {
        "GeometryNodeSetCurveRadius": [("GeometryNodeInputRadius", {}, 0)],
        "GeometryNodeSetPointRadius": [("GeometryNodeInputRadius", {}, 0)],
        "GeometryNodeSetCurveTilt": [("GeometryNodeInputCurveTilt", {}, 0), ("GeometryNodeInputNormal", {}, 0)],
        "GeometryNodeSetCurveNormal": [("GeometryNodeInputNormal", {}, 0)],
        "GeometryNodeSetID": [("GeometryNodeInputID", {}, 0)],
        "GeometryNodeSetShadeSmooth": [("GeometryNodeInputShadeSmooth", {}, 0)],
        "GeometryNodeSetMaterialIndex": [("GeometryNodeInputMaterialIndex", {}, 0)],
        "GeometryNodeSetMaterial": [("GeometryNodeInputMaterialIndex", {}, 0)],
        "GeometryNodeSetSplineCyclic": [("GeometryNodeInputSplineCyclic", {}, 0)],
        "GeometryNodeSetSplineResolution": [("GeometryNodeInputSplineResolution", {}, 0)],
        "GeometryNodeStoreNamedAttribute": [("GeometryNodeInputNamedAttribute", {}, 0)],
        "GeometryNodeCurveSplineType": [tangent, ("GeometryNodeInputNormal", {}, 0)],
        "GeometryNodeSubdivideCurve": [tangent, ("GeometryNodeInputRadius", {}, 0)],
        "GeometryNodeResampleCurve": [tangent, ("GeometryNodeInputRadius", {}, 0), ("GeometryNodeInputCurveTilt", {}, 0)],
        "GeometryNodeTrimCurve": [tangent, ("GeometryNodeInputRadius", {}, 0)],
        "GeometryNodeExtrudeMesh": [("GeometryNodeInputMeshFaceArea", {}, 0)],
    }

    probe = bpy.data.node_groups.new("Probe", "GeometryNodeTree")
    ids = sorted(t for t in dir(bpy.types) if t.startswith(("GeometryNode", "FunctionNode", "ShaderNode")) and not any(s in t for s in SKIP))
    says, left = {}, []

    def on(s):
        return s.enabled and not s.is_unavailable and not s.hide

    class Build:
        def __init__(self, id, start, name):
            t = self.t = bpy.data.node_groups.new(name, "GeometryNodeTree")
            t.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
            t.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
            self.i, self.o = t.nodes.new("NodeGroupInput"), t.nodes.new("NodeGroupOutput")
            self.n = t.nodes.new(id)
            self.count = {}
            self.start = start

        def node(self, id, **k):
            n = self.t.nodes.new(id)
            for a, b in k.items():
                setattr(n, a, b)
            return n

        def field(self, k):
            i = self.count.get(k, 0)
            self.count[k] = i + 1
            if self.start == curve:
                return self.wave(k, i)
            n = self.node("GeometryNodeInputNamedAttribute", data_type=KINDS[k])
            n.inputs["Name"].default_value = f"{k}{i % 4}"
            return n.outputs[0]

        def wave(self, k, i):
            """curve objects have no attributes of their own: numbers made from the position"""
            if k in "vc":
                n = self.node("ShaderNodeCombineXYZ")
                for x in range(3):
                    self.link(self.wave("f" if k == "v" else "u", i * 3 + x), n.inputs[x])
                return n.outputs[0]
            d = self.node("ShaderNodeVectorMath", operation="DOT_PRODUCT")
            self.link(self.node("GeometryNodeInputPosition").outputs[0], d.inputs[0])
            d.inputs[1].default_value = [1.3 + i * 0.7, 2.1 - i * 0.4, 0.9 + i * 0.3]
            m = self.node("ShaderNodeMath", operation="SINE")
            self.link(d.outputs["Value"], m.inputs[0])
            n = self.node("ShaderNodeMath", operation="MULTIPLY_ADD")
            self.link(m.outputs[0], n.inputs[0])
            n.inputs[1].default_value, n.inputs[2].default_value = {"f": (2, 0), "u": (0.5, 0.5), "i": (6, 1), "j": (3, 3), "b": (1, 0)}[k]
            return n.outputs[0]

        def points(self, s):
            """curves as the points they are drawn with"""
            c, j = self.node("GeometryNodeSeparateComponents"), self.node("GeometryNodeJoinGeometry")
            self.link(s, c.inputs[0])
            p = self.node("GeometryNodeCurveToPoints", mode="EVALUATED")
            self.link(next(x for x in c.outputs if x.name == "Curve"), p.inputs[0])
            for x in [p.outputs[0]] + [x for x in c.outputs if x.name in ("Mesh", "Point Cloud")]:
                self.link(x, j.inputs[0])
            return j.outputs[0]

        def link(self, a, b):
            self.t.links.new(a, b)

        def rotation(self):
            n = self.node("FunctionNodeAxisAngleToRotation")
            self.link(self.field("v"), n.inputs[0])
            self.link(self.field("f"), n.inputs[1])
            return n.outputs[0]

        def feed(self, s):
            """something else for every point"""
            if s.type == "VALUE":
                p = s.bl_rna.properties["default_value"]
                # fewer octaves than none give nothing or no number at all
                self.link(self.field("u" if p.hard_min >= 0 or p.subtype == "FACTOR" or s.name in ("Detail", "Exponent") else "f"), s)
            elif s.type in ("INT", "BOOLEAN", "VECTOR", "RGBA"):
                p = s.bl_rna.properties["default_value"]
                self.link(self.field({"INT": "j" if s.type == "INT" and p.hard_min >= 0 else "i", "BOOLEAN": "b", "VECTOR": "v", "RGBA": "c"}[s.type]), s)
            elif s.type == "ROTATION":
                self.link(self.rotation(), s)
            elif s.type == "MATRIX":
                n = self.node("FunctionNodeCombineTransform")
                self.link(self.field("v"), n.inputs[0])
                self.link(self.rotation(), n.inputs[1])
                self.link(self.field("v"), n.inputs[2])
                self.link(n.outputs[0], s)

        def shape(self, s):
            """a geometry other than the one that asks"""
            if "Curve" in s.name:
                n = self.node("GeometryNodeCurvePrimitiveCircle")
                n.inputs["Resolution"].default_value = 9
            elif s.name in ("Points", "Point Cloud"):
                m = self.node("GeometryNodeMeshIcoSphere")
                n = self.node("GeometryNodeMeshToPoints")
                self.link(m.outputs[0], n.inputs[0])
            else:
                n = self.node("GeometryNodeMeshIcoSphere")
                n.inputs["Subdivisions"].default_value = 2
            self.link(n.outputs[0], s)

        def vector(self, s):
            """an output as three numbers"""
            if s.type == "ROTATION":
                n = self.node("FunctionNodeRotateVector")
                n.inputs[0].default_value = (1, 2, 3)
                self.link(s, n.inputs[1])
                return n.outputs[0]
            if s.type == "MATRIX":
                n = self.node("FunctionNodeTransformPoint")
                n.inputs[0].default_value = (1, 2, 3)
                self.link(s, n.inputs[1])
                return n.outputs[0]
            if s.type == "STRING":
                n = self.node("FunctionNodeStringLength")
                self.link(s, n.inputs[0])
                return n.outputs[0]
            return s

        def keep(self, s, where=None):
            """the value as positions, of the points or of one point per edge, face or corner"""
            n = self.node("GeometryNodeMeshToPoints", mode=where) if where else self.node("GeometryNodeSetPosition")
            self.link(self.i.outputs[0], n.inputs[0])
            if self.n.bl_idname in ("FunctionNodeAlignEulerToVector", "FunctionNodeRotateEuler"):
                # the same turn has more than one set of angles
                e = self.node("FunctionNodeEulerToRotation")
                self.link(s, e.inputs[0])
                s = e.outputs[0]
            self.link(self.vector(s), n.inputs["Position"])
            self.link(self.points(n.outputs[0]) if self.start == curve else n.outputs[0], self.o.inputs[0])

        def finish(self, name):
            o = bpy.data.objects.new(name, self.start)
            sc.collection.objects.link(o)
            o.modifiers.new("N", "NODES").node_group = self.t
            return o

    def result(o):
        g = o.evaluated_geometry()
        parts = {}
        r = lambda l: [[round(x, 5) if math.isfinite(x) else 0 for x in v] for v in l[:3000]]
        if g.mesh:
            parts["mesh"] = {"n": len(g.mesh.vertices), "edge": len(g.mesh.edges), "face": len(g.mesh.polygons), "corner": len(g.mesh.loops), "p": r([v.co for v in g.mesh.vertices])}
        if g.curves:
            parts["curves"] = {"n": len(g.curves.points), "curve": len(g.curves.curves), "p": r([p.position for p in g.curves.points])}
        if g.pointcloud:
            parts["points"] = {"n": len(g.pointcloud.points), "p": r([p.co for p in g.pointcloud.points])}
        if g.instances_pointcloud():
            q = g.instances_pointcloud()
            parts["instances"] = {"n": len(q.points)}
        return {k: v for k, v in parts.items() if v["n"]}, [w.message for w in o.modifiers[0].node_warnings]

    def choices(id):
        """settings of a node, one changed at a time; for some all pairs"""
        n = probe.nodes.new(id)
        base = {p.identifier for p in bpy.types.Node.bl_rna.properties}
        l = []
        for p in n.bl_rna.properties:
            if p.identifier in base or p.is_readonly or p.identifier.startswith("active_"):
                continue
            if p.type == "ENUM" and not p.is_enum_flag:
                try:
                    setattr(n, p.identifier, "?")
                except TypeError as e:
                    import re

                    w = re.findall(r"'([^']+)'", str(e).split(" not found in ")[-1])
                l.append((p.identifier, w[:WORDS * 4]))
            elif p.type == "BOOLEAN":
                l.append((p.identifier, [False, True]))
        menus = [(s.identifier, s) for s in n.inputs if s.type == "MENU"]
        for ident, s in menus:
            try:
                s.default_value = "?"
            except TypeError as e:
                import re

                w = re.findall(r"'([^']+)'", str(e).split(" not found in ")[-1])
                l.append(("in:" + ident, w))
        out = [{}]
        l = [(a, [w for w in words if str(w) not in ("LAYER", "GREASEPENCIL", "Grease Pencil")]) for a, words in l]
        first = [x for x in l if x[0] in ("data_type", "input_type", "domain")]
        for a, words in l:
            out += [{a: w} for w in words]
        for a, words in first:
            for b, more in l:
                if b != a:
                    out += [{a: w, b: x} for w in words for x in more]
        good, seen = [], set()
        for c in out:
            m = probe.nodes.new(id)
            try:
                put(m, c)
            except (TypeError, AttributeError):
                probe.nodes.remove(m)
                continue
            # what is really set, so that the same thing is not asked twice
            k = json.dumps([[str(getattr(m, a)) for a, _ in l if not a.startswith("in:")], [str(getattr(s, "default_value", "")) for s in m.inputs if s.type == "MENU"]])
            if k not in seen:
                seen.add(k)
                good.append(c)
            probe.nodes.remove(m)
        probe.nodes.clear()
        return good

    def put(n, c):
        for a, w in c.items():
            if a.startswith("in:"):
                next(s for s in n.inputs if s.identifier == a[3:]).default_value = w
            else:
                setattr(n, a, w)

    def refs(n):
        for a, d in (("image", image), ("material", material)):
            if hasattr(n, a):
                setattr(n, a, d)
        for s in n.inputs:
            if s.type == "OBJECT":
                s.default_value = ocorner
            elif s.type == "IMAGE":
                s.default_value = image
            elif s.type == "MATERIAL":
                s.default_value = material
            elif s.type == "FONT" and font:
                s.default_value = font
            elif s.type == "STRING" and on(s):
                s.default_value = ("Ab" if "ToCurves" in n.bl_idname else "Some words") if s.name in ("String", "Text") else "f0" if s.name in ("Name", "Attribute") else "wo"

    font = bpy.data.fonts.load(FONT) if os.path.exists(FONT) else None
    numbers = random.Random(3)

    def number(s, how):
        """values that are not the usual ones, but do not blow anything up"""
        p = s.bl_rna.properties["default_value"]
        if s.type == "VALUE":
            lo, hi = max(p.hard_min, -2), min(p.hard_max, 2)
            s.default_value = numbers.uniform(max(lo, 0.05), hi) if how else s.default_value
        elif s.type == "INT":
            s.default_value = numbers.randint(max(p.hard_min, 2), max(min(p.hard_max, 5), 2))
        elif s.type == "VECTOR":
            s.default_value = [numbers.uniform(0.1, 1.5) for _ in s.default_value]
        elif s.type == "ROTATION":
            s.default_value = [numbers.uniform(-1, 1) for _ in range(3)]

    def ask(id, c, start, tag, what, call):
        if len(sc.collection.objects) % 500 == 0:
            print("##", len(sc.collection.objects), id, flush=True)
        name = f"{id} {' '.join(str(w) for w in c.values())} {tag}".replace("  ", " ")[:120]
        b = Build(id, start, name)
        try:
            put(b.n, c)
            refs(b.n)
            if not call(b):
                return
        except (TypeError, AttributeError, StopIteration, RuntimeError, ValueError) as e:
            left.append(f"{name}: {e}")
            return
        o = b.finish(name)
        if any(not l.is_valid for l in b.t.links):
            left.append(f"{name}: a link that cannot be")
            bpy.data.objects.remove(o)
            return
        o["what"] = what
        o["id"] = id

    for id in ids:
        try:
            n = probe.nodes.new(id)
        except RuntimeError:
            continue
        has_geometry = any(s.type == "GEOMETRY" and on(s) for s in n.outputs)
        probe.nodes.clear()
        for c in choices(id):
            m = probe.nodes.new(id)
            put(m, c)
            outs = [(i, s.name) for i, s in enumerate(m.outputs) if on(s) and s.type in ("VALUE", "INT", "BOOLEAN", "VECTOR", "RGBA", "ROTATION", "MATRIX", "STRING")]
            geo = [(i, s.name) for i, s in enumerate(m.outputs) if on(s) and s.type == "GEOMETRY"]
            probe.nodes.clear()
            for start in (mesh, curve) if "Curve" in id or "Spline" in id or "Handle" in id else (mesh,):
                tag = "" if start == mesh else "on curves"
                if not geo:
                    for i, name, where in [(*o, None) for o in outs] + [(*o, w) for o in outs for w in ("EDGES", "FACES", "CORNERS") if start == mesh and id.startswith("GeometryNode") and len(c) < 2]:
                        text = "String" in id and "Switch" not in id

                        def call(b):
                            for s in b.n.inputs:
                                if on(s) and s.type == "GEOMETRY":
                                    b.shape(s)
                                elif on(s) and text:
                                    # texts are the same for all points here
                                    number(s, 1) if s.type in ("VALUE", "INT", "VECTOR") else None
                                elif (id, s.name) in STILL:
                                    s.default_value = STILL[id, s.name]
                                elif on(s):
                                    b.feed(s)
                            b.keep(b.n.outputs[i], where)
                            return True

                        ask(id, c, start, f"> {name} {tag}{'of ' + where if where else ''}", "values", call)
                    continue
                for how, see in [(0, None), (1, None)] + [(1, x) for x in SEE.get(id, ())]:
                    for i, name in geo:

                        def call(b):
                            inputs = [s for s in b.n.inputs if on(s)]
                            shapes = [s for s in inputs if s.type == "GEOMETRY"]
                            for k, s in enumerate(shapes):
                                b.link(b.i.outputs[0], s) if k == 0 and s.name not in ("Points", "Profile Curve") else b.shape(s)
                            for s in inputs:
                                if s.type in ("VALUE", "INT", "VECTOR", "ROTATION") and how:
                                    number(s, how)
                            n = b.node("GeometryNodeRealizeInstances")
                            b.link(b.n.outputs[i], n.inputs[0])
                            n = n.outputs[0]
                            if see:
                                m = b.node("GeometryNodeSetPosition")
                                b.link(n, m.inputs[0])
                                b.link(b.node(see[0], **see[1]).outputs[see[2]], m.inputs["Position"])
                                n = m.outputs[0]
                            b.link(b.points(n), b.o.inputs[0])
                            return True

                        ask(id, c, start, f"= {name} {how} {see[0] if see else ''} {tag}", "geometry", call)
    print("##", len(sc.collection.objects), "questions,", len(ids), "nodes", flush=True)
    save(bpy, folder, "values", {})
    # all at once: asking after every one would go through all the others again
    depsgraph = bpy.context.evaluated_depsgraph_get()
    print("## evaluated", flush=True)
    for o in sc.collection.objects:
        if o.modifiers:
            p, w = result(o.evaluated_get(depsgraph))
            says[o.name] = {"id": o["id"], "what": o["what"], "parts": p, "warn": w}
    json.dump(says, open(os.path.join(folder, "values.json"), "w"))
    for l in left:
        print("## left out:", l)


def save(bpy, folder, name, says):
    os.makedirs(folder, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=os.path.join(folder, name + ".blend"), compress=True)
    json.dump(says, open(os.path.join(folder, name + ".json"), "w"))


def compare(folder, *more):
    name = "assets" if os.path.exists(f"{folder}/assets.json") else "values"
    loud = "-v" in more
    only = [m for m in more if m != "-v"]
    want, got = json.load(open(f"{folder}/{name}.json")), json.load(open(f"{folder}/ours.json"))
    good, bad, noisy, turned, known = 0, {}, 0, {}, {}
    for k, w in want.items():
        if only and not any(o in k for o in only):
            continue
        g = got["objects"].get(k)
        noise = w.get("random") or any(x in w.get("id", "") for x in NOISE)
        why = None
        if g is None:
            why = "not there"
        elif g["error"] and w["parts"]:
            why = g["error"]
        else:
            for part in sorted(set(w["parts"]) | set(g["parts"]) - {"instances"}):
                a, b = w["parts"].get(part), g["parts"].get(part)
                if not a or not b or not b["n"]:
                    if (a or b) and (a or b)["n"]:
                        why = f"{part}: there {a and a['n']}, here {b and b['n']}"
                    continue
                for d in ("n", "edge", "face", "corner", "curve"):
                    if d in a and a[d] != b.get(d) and not (noise and d != "n"):
                        why = f"{part}: {d} there {a[d]}, here {b.get(d)}"
                        break
                if why:
                    break
                if "p" not in a or noise:
                    continue
                p, q = a["p"], b["p"]
                size = max((abs(x) for v in p for x in v), default=1) or 1
                far = lambda p, q: max((abs(x - y) for v, w_ in zip(p, q) for x, y in zip(v, w_)), default=0)
                d = far(p, q)
                if d > 2e-3 * max(size, 1) and w.get("what") != "values":
                    # another order is told apart
                    key = lambda v: [round(x, 2) for x in v]
                    d2 = far(sorted(p, key=key), sorted(q, key=key))
                    if d2 < d:
                        d = d2
                    if d > 2e-3 * max(size, 1):
                        near = [min(max(abs(x - y) for x, y in zip(v, u)) for u in q) for v in p[:400]]
                        d = min(d, max(near, default=0))
                    if d <= 2e-3 * max(size, 1):
                        turned.setdefault(w.get("id", k), []).append(k)
                if d > 2e-3 * max(size, 1):
                    i = max(range(min(len(p), len(q))), key=lambda i: max(abs(x - y) for x, y in zip(p[i], q[i])))
                    share = sum(max(abs(x - y) for x, y in zip(v, u)) > 2e-3 * max(size, 1) for v, u in zip(p, q)) / max(len(p), 1)
                    why = f"{part}: {share:.0%} differ, by {d:.4g}: there {p[i]}, here {[round(x, 4) for x in q[i]]}"
        reason = why and next((r for a, b, r in KNOWN if a in k and b in why), None)
        if reason:
            known.setdefault(reason, []).append((k, why))
        elif why:
            bad[k] = why
        elif noise:
            noisy += 1
        else:
            good += 1
    nodes = {}
    for k, w in bad.items():
        nodes.setdefault(want[k].get("id", k), []).append((k, w))
    for id, l in sorted(nodes.items()):
        print(f"{id}: {len(l)}")
        for k, w in l if loud else l[:2]:
            print("   ", k[len(id):] if k.startswith(id) else k, "|", w[:230], "| warned" if want[k]["warn"] else "")
    for why, l in known.items():
        print(f"known, {len(l)}: {why}")
        for k, w in l if loud else ():
            print("   ", k, "|", w[:230])
    if turned:
        print("numbered in another order:", ", ".join(f"{k} ({len(v)})" for k, v in sorted(turned.items())))
    print(f"{good} the same, {noisy} random ones of the same size, {sum(map(len, known.values()))} known ones, {len(bad)} different")
    for n in got["notes"][: 200 if loud else 0]:
        print("note:", n)


if __name__ == "__main__":
    a = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else sys.argv[1:]
    {"make": make, "compare": compare}[a[0]](*a[1:])
