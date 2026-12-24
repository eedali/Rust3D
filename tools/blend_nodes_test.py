# Runs inside the reference: objects made by node graphs with zones, groups, menus, closures and moving inputs, and where their
# points are in some frames.
#   $REFERENCE -b --factory-startup -P tools/blend_nodes_test.py -- crates/r3d-io/tests/data
import bpy, json, sys

OUT = sys.argv[sys.argv.index("--") + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.frame_start, sc.frame_end, sc.render.fps = 1, 20, 24


class T:
    def __init__(self, name, *faces):
        self.t = bpy.data.node_groups.new(name, "GeometryNodeTree")
        self.id = {}
        for n, k, way, v in faces:
            s = self.t.interface.new_socket(n, in_out=way, socket_type="NodeSocket" + k)
            if v is not None:
                s.default_value = v
            self.id[n, way] = s.identifier
        self.i = self.t.nodes.new("NodeGroupInput")
        self.o = self.t.nodes.new("NodeGroupOutput")

    def n(self, id, props=None, **sockets):
        n = self.t.nodes.new(id)
        for k, v in (props or {}).items():
            setattr(n, k, v)
        self.set(n, **sockets)
        return n

    def set(self, n, **sockets):
        for k, v in sockets.items():
            l = [i for i in n.inputs if i.enabled]
            s = l[int(k[1:])] if k[0] == "_" else next(i for i in l if i.name.replace(" ", "_") == k)
            if isinstance(v, bpy.types.Node):
                v = next(o for o in v.outputs if o.enabled)
            for v in v if isinstance(v, list) else [v]:
                if isinstance(v, bpy.types.NodeSocket):
                    self.t.links.new(v, s)
                else:
                    s.default_value = v


def out(n, name):
    return next(o for o in n.outputs if o.enabled and o.name == name)


GEO = [("Geometry", "Geometry", "INPUT", None), ("Geometry", "Geometry", "OUTPUT", None)]


def thing(name, tree, **inputs):
    me = bpy.data.meshes.new(name)
    me.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, .5), (.5, .5, 2)], [(0, 1), (1, 2), (2, 3), (3, 4)], [])
    a = me.attributes.new("push", "FLOAT_VECTOR", "POINT")
    for i, x in enumerate(a.data):
        x.vector = (.1 * i, 0, -.2 * i)
    ob = bpy.data.objects.new(name, me)
    sc.collection.objects.link(ob)
    m = ob.modifiers.new("Nodes", "NODES")
    m.node_group = tree.t
    bpy.context.view_layer.update()
    return ob, m, lambda n: getattr(m.properties.inputs, tree.id[n, "INPUT"])


def zone(t, a, b):
    a, b = t.t.nodes.new(a), t.t.nodes.new(b)
    a.pair_with_output(b)
    return a, b


def math(t, op, *v):
    return t.n("ShaderNodeMath", {"operation": op}, **{f"_{i}": x for i, x in enumerate(v)})


def vec(t, op, *v):
    return t.n("ShaderNodeVectorMath", {"operation": op}, **{f"_{i}": x for i, x in enumerate(v)})


# ---- a group in a group, with a menu, defaults and a socket that follows the position
inner = T("Inner", ("At", "Vector", "INPUT", None), ("How", "Menu", "INPUT", None), ("By", "Float", "INPUT", .25), ("At", "Vector", "OUTPUT", None))
next(s for s in inner.t.interface.items_tree if s.name == "At" and s.in_out == "INPUT").default_input = "POSITION"
sw = inner.t.nodes.new("GeometryNodeMenuSwitch")
sw.data_type = "VECTOR"
sw.enum_items.clear()
for n in ("Up", "Out", "Twist"):
    sw.enum_items.new(n)
at, by = out(inner.i, "At"), out(inner.i, "By")
inner.set(sw, Menu=out(inner.i, "How"), Up=vec(inner, "ADD", at, inner.n("ShaderNodeCombineXYZ", Z=by)), Out=vec(inner, "MULTIPLY", at, inner.n("ShaderNodeCombineXYZ", X=by, Y=by, Z=1.0)), Twist=inner.n("ShaderNodeVectorRotate", {"rotation_type": "Z_AXIS"}, Vector=at, Angle=by))
inner.set(inner.o, At=sw)

# ---- repeat, groups, a moving input, an attribute as input, a ramp whose colour moves
t = T("Rounds", *GEO, ("Lift", "Float", "INPUT", 1.0), ("Push", "Vector", "INPUT", (0, 0, 0)), ("Way", "Menu", "INPUT", None))
a, b = zone(t, "GeometryNodeRepeatInput", "GeometryNodeRepeatOutput")
b.repeat_items.new("FLOAT", "Sum")
t.set(a, Iterations=4, Geometry=out(t.i, "Geometry"), Sum=.5)
g = t.n("GeometryNodeGroup", {"node_tree": inner.t}, By=out(a, "Sum"), How=out(t.i, "Way"))
fixed = t.n("GeometryNodeGroup", {"node_tree": inner.t}, At=g, How="Up")
s = t.n("GeometryNodeSetPosition", Geometry=out(a, "Geometry"), Position=fixed)
t.set(b, Geometry=s, Sum=math(t, "MULTIPLY_ADD", out(a, "Sum"), .5, math(t, "MULTIPLY", out(a, "Iteration"), .01)))
xyz = t.n("ShaderNodeSeparateXYZ", Vector=t.n("GeometryNodeInputPosition"))
ramp = t.n("ShaderNodeValToRGB", Factor=out(xyz, "X"))
e = ramp.color_ramp.elements
e[0].position, e[0].color, e[1].color = .2, (.1, .2, .3, 1), (.9, 0, .4, 1)
curve = t.n("ShaderNodeFloatCurve", Value=out(xyz, "Y"))
curve.mapping.curves[0].points.new(.4, .8)
curve.mapping.update()
s = t.n("GeometryNodeSetPosition", Geometry=out(b, "Geometry"), Offset=vec(t, "ADD", ramp, out(t.i, "Push")))
s = t.n("GeometryNodeSetPosition", Geometry=s, Offset=t.n("ShaderNodeCombineXYZ", X=curve, Z=math(t, "ADD", out(t.i, "Lift"), out(b, "Sum"))))
t.set(t.o, Geometry=s)
ob, m, i = thing("Rounds", t)
i("Way").value = "Twist"
i("Push").type, i("Push").attribute_name = "ATTRIBUTE", "push"
i("Lift").value = 2
i("Lift").keyframe_insert("value", frame=1)
i("Lift").value = 5
i("Lift").keyframe_insert("value", frame=11)
e[1].keyframe_insert("color", frame=1)
e[1].color = (.2, .7, .1, 1)
e[1].keyframe_insert("color", frame=11)
e[0].keyframe_insert("position", frame=1)
e[0].position = .4
e[0].keyframe_insert("position", frame=11)

# ---- for every element, a closure in a bundle, captured values, join in its order
t = T("Elements", *GEO, ("Size", "Float", "INPUT", .1))
a, b = zone(t, "GeometryNodeForeachGeometryElementInput", "GeometryNodeForeachGeometryElementOutput")
a.inputs["Selection"].default_value = True
b.domain = "POINT"
b.input_items.new("VECTOR", "Place")
b.main_items.new("FLOAT", "Mark")
t.set(a, Geometry=out(t.i, "Geometry"), Place=t.n("GeometryNodeInputPosition"))
line = t.n("GeometryNodeMeshLine", Count=2, Start_Location=out(a, "Place"), Offset=t.n("ShaderNodeCombineXYZ", Y=math(t, "MULTIPLY", out(a, "Index"), out(t.i, "Size"))))
t.t.links.new(math(t, "MULTIPLY", out(a, "Index"), 3).outputs[0], b.inputs["Mark"])
gen = b.inputs[[x.identifier for x in b.inputs].index("Generation_0")] if "Generation_0" in [x.identifier for x in b.inputs] else next(x for x in b.inputs if x.type == "GEOMETRY")
t.t.links.new(line.outputs[0], gen)
ci, co = zone(t, "NodeClosureInput", "NodeClosureOutput")
co.input_items.new("VECTOR", "p")
co.output_items.new("VECTOR", "q")
t.t.links.new(vec(t, "MULTIPLY", ci.outputs["p"], (1, -1, .5)).outputs[0], co.inputs["q"])
cb = t.t.nodes.new("NodeCombineBundle")
cb.bundle_items.new("CLOSURE", "f")
cb.bundle_items.new("FLOAT", "w")
t.set(cb, f=co.outputs[0], w=.75)
sb = t.t.nodes.new("NodeSeparateBundle")
sb.bundle_items.new("FLOAT", "w")
sb.bundle_items.new("CLOSURE", "f")
t.t.links.new(cb.outputs[0], sb.inputs[0])
ev = t.t.nodes.new("NodeEvaluateClosure")
ev.input_items.new("VECTOR", "p")
ev.output_items.new("VECTOR", "q")
t.t.links.new(sb.outputs["f"], ev.inputs[0])
t.t.links.new(t.n("GeometryNodeInputPosition").outputs[0], ev.inputs["p"])
main, new = [o for o in b.outputs if o.type == "GEOMETRY" and o.enabled][:2]
cap = t.t.nodes.new("GeometryNodeCaptureAttribute")
cap.capture_items.new("FLOAT", "Mark")
t.t.links.new(main, cap.inputs[0])
t.t.links.new(b.outputs["Mark"], cap.inputs["Mark"])
s = t.n("GeometryNodeSetPosition", Geometry=cap.outputs[0], Position=ev.outputs["q"], Offset=t.n("ShaderNodeCombineXYZ", X=math(t, "MULTIPLY", cap.outputs["Mark"], sb.outputs["w"])))
j = t.t.nodes.new("GeometryNodeJoinGeometry")
for x in (new, s.outputs[0], t.n("GeometryNodeMeshLine", Count=3, Start_Location=(9, 9, 9)).outputs[0]):
    t.t.links.new(x, j.inputs[0])
t.set(t.o, Geometry=j)
thing("Elements", t)[2]("Size").value = .3

# ---- a simulation
t = T("Falling", *GEO)
a, b = zone(t, "GeometryNodeSimulationInput", "GeometryNodeSimulationOutput")
b.state_items.new("FLOAT", "Speed")
t.set(a, Geometry=out(t.i, "Geometry"))
v = math(t, "ADD", out(a, "Speed"), .1)
i = t.n("GeometryNodeInputIndex")
s = t.n("GeometryNodeSetPosition", Geometry=out(a, "Geometry"), Offset=t.n("ShaderNodeCombineXYZ", X=math(t, "MULTIPLY", i, .01), Z=math(t, "MULTIPLY", v, -1)))
t.set(b, Geometry=s, Speed=v)
t.set(t.o, Geometry=out(b, "Geometry"))
thing("Falling", t)

# ---- groups out of another file, called by the modifier and from a group of this one
deep = T("Deep", ("Up", "Float", "INPUT", 1.5), ("Offset", "Vector", "OUTPUT", None))
deep.set(deep.o, Offset=deep.n("ShaderNodeCombineXYZ", X=math(deep, "MULTIPLY", out(deep.i, "Up"), .5), Z=out(deep.i, "Up")))
lent = T("Lent", *GEO, ("Height", "Float", "INPUT", 2))
g = lent.n("GeometryNodeGroup", {"node_tree": deep.t}, Up=out(lent.i, "Height"))
lent.set(lent.o, Geometry=lent.n("GeometryNodeSetPosition", Geometry=out(lent.i, "Geometry"), Offset=g))
bpy.context.preferences.filepaths.save_version = 0
bpy.data.libraries.write(OUT + "/nodes_lib.blend", {lent.t}, compress=True)
bpy.data.node_groups.remove(lent.t)
bpy.data.node_groups.remove(deep.t)
bpy.ops.wm.save_as_mainfile(filepath=OUT + "/nodes.blend", compress=True)
with bpy.data.libraries.load(OUT + "/nodes_lib.blend", link=True, relative=True) as (there, here):
    here.node_groups = ["Lent"]
lent.t = here.node_groups[0]
assert lent.t.library.filepath == "//nodes_lib.blend"
thing("Lent", lent)[2]("Height").value = .5
t = T("Borrower", *GEO)
t.set(t.o, Geometry=t.n("GeometryNodeGroup", {"node_tree": lent.t}, Geometry=out(t.i, "Geometry"), Height=3))
thing("Borrower", t)

says = {}
for o in sc.objects:
    o.update_tag()
for f in range(1, 8):
    sc.frame_set(f)
    if f in (1, 4, 7):
        dg = bpy.context.evaluated_depsgraph_get()
        says[f] = {o.name: [[round(x, 5) for x in v.co] for v in o.evaluated_get(dg).to_mesh().vertices] for o in sc.objects}
sc.frame_set(1)
bpy.ops.wm.save_as_mainfile(filepath=OUT + "/nodes.blend", compress=True)
json.dump(says, open(OUT + "/nodes.json", "w"))
print("##", {k: {a: len(b) for a, b in v.items()} for k, v in says.items()})
print("##", says[4])
