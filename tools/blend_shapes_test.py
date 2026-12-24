"""Makes crates/r3d-io/tests/data/shapes.blend and shapes.json: a lattice, hair, drawings, points, metaballs, a surface.

$REFERENCE -b --factory-startup --python tools/blend_shapes_test.py -- OUT_FOLDER
Written against the public Python API; the numbers in the JSON are what the reference itself evaluates.
"""
import bpy, json, math, os, sys
from mathutils import Matrix, Vector

out = sys.argv[sys.argv.index("--") + 1]
for o in list(bpy.data.objects):
    bpy.data.objects.remove(o)
sc = bpy.context.scene
link = sc.collection.objects.link
want = {}


def obj(name, data, at=(0, 0, 0)):
    o = bpy.data.objects.new(name, data)
    o.location = at
    link(o)
    return o


# ---- a lattice that bends a cube
for kind in ("KEY_LINEAR", "KEY_CARDINAL", "KEY_CATMULL_ROM", "KEY_BSPLINE"):
    l = bpy.data.lattices.new("Cage " + kind)
    l.points_u, l.points_v, l.points_w = 3, 2, 4
    l.interpolation_type_u = l.interpolation_type_v = l.interpolation_type_w = kind
    for i, p in enumerate(l.points):
        p.co_deform = Vector(p.co_deform) + Vector((math.sin(i * 1.3) * 0.2, math.cos(i * 2.1) * 0.15, math.sin(i * 0.7) * 0.1))
    lo = obj("Cage " + kind, l, (1, 0, 0))
    lo.scale = (3, 3, 3)
    me = bpy.data.meshes.new("Box " + kind)
    co = [(x, y, z) for x in (-1, 0, 1) for y in (-1, 0, 1) for z in (-1, 0, 1)]
    me.from_pydata(co, [], [])
    b = obj("Box " + kind, me, (1, 0.2, 0))
    m = b.modifiers.new("Lattice", "LATTICE")
    m.object, m.strength = lo, 0.75

# ---- hair
skin = bpy.data.materials.new("Brown")
ground = bpy.data.meshes.new("Ground")
ground.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)], [], [(0, 1, 2, 3)])
go = obj("Ground", ground)
h = bpy.data.hair_curves.new("Fur")
h.add_curves([4, 3, 5])
h.set_types(type="POLY")
for i, p in enumerate(h.points):
    p.position = (i * 0.1, math.sin(i), i % 4)
    p.radius = 0.01 + 0.001 * i
h.attributes.new("surface_uv_coordinate", "FLOAT2", "CURVE").data.foreach_set("vector", [0.1, 0.2, 0.3, 0.4, 0.5, 0.6])
h.materials.append(skin)
h.surface = go
obj("Fur", h, (0, 0, 1))
want["hair"] = [[list(p.position), p.radius] for p in h.points]

# ---- points
pc = bpy.data.pointclouds.new("Dust")
pc.resize(6) if hasattr(pc, "resize") else None
if len(pc.points):
    for i, p in enumerate(pc.points):
        p.co = (i, i * i * 0.1, 0)
        p.radius = 0.05 + 0.01 * i
obj("Dust", pc)

# ---- metaballs: two objects of one family and a cube element
mb = bpy.data.metaballs.new("Blob")
mb.resolution, mb.render_resolution, mb.threshold = 0.2, 0.1, 0.6
e = mb.elements.new(type="BALL")
e.co, e.radius, e.stiffness = (0, 0, 0), 1.5, 2.0
e = mb.elements.new(type="BALL")
e.co, e.radius, e.stiffness, e.use_negative = (0.9, 0, 0.5), 1.0, 2.0, True
e = mb.elements.new(type="CAPSULE")
e.co, e.radius, e.size_x = (0, 2, 0), 1.0, 1.0
e = mb.elements.new(type="ELLIPSOID")
e.co, e.radius, e.size_x, e.size_y, e.size_z = (0, -2, 0), 1.0, 1.0, 0.6, 0.4
e = mb.elements.new(type="CUBE")
e.co, e.radius, e.size_x, e.size_y, e.size_z = (4, 0, 0), 0.8, 1.0, 0.5, 0.7
e = mb.elements.new(type="PLANE")
e.co, e.radius, e.size_x, e.size_y = (4, 4, 0), 0.8, 1.0, 0.5
obj("Blob", mb, (0, 10, 0))
m2 = bpy.data.metaballs.new("Blob.001")
e = m2.elements.new(type="BALL")
e.radius = 1.2
obj("Blob.001", m2, (0, 10, 1.6))
one = bpy.data.metaballs.new("Solo")
one.resolution = one.render_resolution = 0.05
e = one.elements.new(type="BALL")
e.radius, e.stiffness = 2.0, 2.0
obj("Solo", one, (20, 0, 0))

# ---- a surface
su = bpy.data.curves.new("Sheet", "SURFACE")
su.dimensions = "3D"
su.resolution_u = su.resolution_v = 5
so = obj("Sheet", su, (0, -10, 0))
bpy.context.view_layer.objects.active = so
bpy.ops.object.select_all(action="DESELECT")
bpy.ops.surface.primitive_nurbs_surface_surface_add(location=(5, -10, 0))
wave = bpy.context.object
wave.name = "Wave"
for i, p in enumerate(wave.data.splines[0].points):
    x, y, z, w = p.co
    p.co = (x, y, z + 0.3 * math.sin(i * 1.7), 1.0 + 0.5 * (i % 3))
bpy.ops.surface.primitive_nurbs_surface_torus_add(location=(-5, -10, 0))
bpy.context.object.name = "Ring"
bpy.data.objects.remove(so)

# ---- drawings
gp = bpy.data.grease_pencils.new("Sketch")
ink = bpy.data.materials.new("Ink")
bpy.data.materials.create_gpencil_data(ink)
ink.grease_pencil.color = (0.8, 0.1, 0.2, 0.9)
ink.grease_pencil.show_stroke, ink.grease_pencil.show_fill = True, False
fill = bpy.data.materials.new("Fill")
bpy.data.materials.create_gpencil_data(fill)
fill.grease_pencil.show_stroke = False
fill.grease_pencil.show_fill = True
fill.grease_pencil.fill_color = (0.1, 0.3, 0.9, 1.0)
gp.materials.append(ink)
gp.materials.append(fill)
a = gp.layers.new("Lines")
a.opacity, a.tint_color, a.tint_factor = 0.8, (1, 0.5, 0), 0.25
a.translation, a.rotation, a.scale = (0, 0, 1), (0, 0.3, 0), (1, 1, 2)
g = gp.layer_groups.new("Folder")
b = gp.layers.new("Areas", layer_group=g)
b.blend_mode, b.use_lights, b.hide = "MULTIPLY", False, False
b.parent = go
for f, k in ((1, 1.0), (10, 2.0)):
    d = a.frames.new(f).drawing
    d.add_strokes([4, 3])
    for s in d.strokes:
        for i, p in enumerate(s.points):
            p.position = (i * 0.5, 0, k * math.sin(i))
            p.radius = 0.02 + 0.01 * i
            p.opacity = 1.0 - 0.1 * i
    d.strokes[1].cyclic = True
    d.strokes[0].points[1].vertex_color = (0, 1, 0, 0.5)
d = b.frames.new(1).drawing
d.add_strokes([5])
s = d.strokes[0]
s.cyclic, s.material_index = True, 1
for i, p in enumerate(s.points):
    p.position = (math.cos(i * 1.2566), 0, math.sin(i * 1.2566))
s.fill_color = (1, 1, 0, 0.3)
s.fill_opacity = 0.7
s.hide_stroke, s.fill_id = True, 1
gob = obj("Sketch", gp, (0, 0, 3))
gob.modifiers.new("Noise", "GREASE_PENCIL_NOISE")

bpy.context.view_layer.update()
dg = bpy.context.evaluated_depsgraph_get()
for o in sc.objects:
    if o.name.startswith("Box "):
        m = o.evaluated_get(dg).to_mesh()
        want[o.name] = [list(v.co) for v in m.vertices]
    if o.type in {"META", "SURFACE"}:
        m = o.evaluated_get(dg).to_mesh()
        if m is None or not len(m.vertices):
            want[o.name] = None
            continue
        co = [v.co for v in m.vertices]
        m.calc_loop_triangles()
        vol = sum(co[t.vertices[0]].dot(co[t.vertices[1]].cross(co[t.vertices[2]])) for t in m.loop_triangles) / 6
        area = sum(t.area for t in m.loop_triangles)
        want[o.name] = {"count": len(co), "faces": len(m.polygons), "low": [min(c[i] for c in co) for i in range(3)], "high": [max(c[i] for c in co) for i in range(3)], "volume": vol, "area": area, "points": [list(c) for c in co[:400]] if o.type == "SURFACE" else []}
sc.frame_set(1)
bpy.ops.wm.save_as_mainfile(filepath=os.path.join(out, "shapes.blend"), compress=True)
json.dump(want, open(os.path.join(out, "shapes.json"), "w"))
print("made", {k: (len(v) if isinstance(v, list) else v and {x: v[x] for x in v if x != "points"}) for k, v in want.items()})
