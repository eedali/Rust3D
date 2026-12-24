# A ball in ever new materials, each as a .blend and as the reference sees it:
#   $REFERENCE -b --factory-startup -P tools/blend_looks.py -- FOLDER [name ...]
# then R3D_BLEND=FOLDER cargo test -p r3d-io --test blend_nodes -- --ignored render_folder
# and  $REFERENCE -b --factory-startup -P tools/blend_looks.py -- FOLDER compare
import bpy, math, os, sys
from mathutils import Vector

args = sys.argv[sys.argv.index("--") + 1:]
DIR, only = args[0], args[1:]
SIZE, SAMPLES = 160, int(os.environ.get("SPP", 64))
LOOKS = {}


def look(f):
    LOOKS[f.__name__] = f
    return f


class T:
    """nodes by short names; T(tree).n("ShaderNodeMath", {settings}, socket=value or (node, output))"""
    def __init__(self, tree):
        self.t = tree

    def n(self, id, props=None, *order, **sockets):
        n = self.t.nodes.new(id)
        for k, v in (props or {}).items():
            setattr(n, k, v)
        for k, v in list(enumerate(order)) + list(sockets.items()):
            if v is None:
                continue
            s = n.inputs[k] if isinstance(k, int) else next(i for i in n.inputs if i.enabled and i.name.replace(" ", "_") == k)
            if isinstance(v, bpy.types.Node):
                v = next(o for o in v.outputs if o.enabled)
            if isinstance(v, bpy.types.NodeSocket):
                self.t.links.new(v, s)
            else:
                s.default_value = v
        return n


def out(n, name):
    return next(o for o in n.outputs if o.enabled and o.name == name)


def scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    sc = bpy.context.scene
    sc.render.engine = "CYCLES"
    sc.cycles.samples, sc.cycles.use_denoising, sc.cycles.use_adaptive_sampling = SAMPLES, False, False
    # one more would do for surfaces, but clouds of smoke and fog are only right with many
    sc.cycles.sample_clamp_indirect, sc.cycles.volume_bounces = 0, 12
    # the other way to walk through smoke loses light where it is thin
    sc.cycles.volume_biased = True
    sc.cycles.device = "CPU"
    sc.render.resolution_x = sc.render.resolution_y = SIZE
    sc.render.resolution_percentage = 100
    sc.render.threads_mode, sc.render.threads = "FIXED", 4
    sc.view_settings.view_transform = "Raw"
    sc.render.image_settings.file_format = "OPEN_EXR"
    sc.render.image_settings.color_depth = "32"
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32)
    ob = bpy.context.object
    bpy.ops.object.shade_smooth()
    m = bpy.data.materials.new("Look")
    ob.data.materials.append(m)
    c = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
    c.location = (0, -5.5, 1.2)
    c.rotation_euler = (Vector((0, 0, 0)) - c.location).to_track_quat("-Z", "Y").to_euler()
    c.data.lens = 70
    sc.collection.objects.link(c)
    sc.camera = c
    l = bpy.data.objects.new("Key", bpy.data.lights.new("Key", "AREA"))
    l.data.energy, l.data.size, l.data.color = 300, 1.5, (1, .9, .8)
    l.location = (3, -3, 3.5)
    l.rotation_euler = (-l.location).to_track_quat("-Z", "Y").to_euler()
    sc.collection.objects.link(l)
    w = bpy.data.worlds.new("World")
    sc.world = w
    # dark below, light above
    t = T(w.node_tree)
    w.node_tree.nodes.clear()
    co = t.n("ShaderNodeTexCoord")
    s = t.n("ShaderNodeSeparateXYZ", None, out(co, "Generated"))
    r = t.n("ShaderNodeMapRange", None, out(s, "Z"), -1, 1, .1, .7)
    b = t.n("ShaderNodeBackground", None, Color=(.5, .7, 1, 1), Strength=r)
    t.n("ShaderNodeOutputWorld", None, b)
    m.node_tree.nodes.clear()
    return sc, ob, T(m.node_tree)


def end(t, surface=None, **k):
    return t.n("ShaderNodeOutputMaterial", None, Surface=surface, **k)


P, G = "ShaderNodeBsdfPrincipled", "ShaderNodeNewGeometry"


@look
def diffuse(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfDiffuse", None, (.7, .3, .1, 1), .6))
@look
def plastic(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.1, .3, .8, 1), Roughness=.25, Specular_IOR_Level=.7, Specular_Tint=(1, .6, .3, 1)))
@look
def brushed(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.8, .6, .4, 1), Metallic=1, Roughness=.3, Anisotropic=.7, Anisotropic_Rotation=.2, Tangent=t.n("ShaderNodeTangent", {"axis": "Z"})))
@look
def coated(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.5, .05, .05, 1), Roughness=.6, Coat_Weight=1, Coat_Roughness=.05, Coat_IOR=1.6, Coat_Tint=(1, .8, .5, 1)))
@look
def velvet(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.2, .02, .1, 1), Roughness=.8, Sheen_Weight=1, Sheen_Roughness=.4, Sheen_Tint=(1, .7, .8, 1)))
@look
def wax(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.8, .5, .3, 1), Roughness=.5, Subsurface_Weight=1, Subsurface_Radius=(1, .4, .2), Subsurface_Scale=.15))
@look
def subsurface(t, ob, sc):
    end(t, t.n("ShaderNodeSubsurfaceScattering", None, Color=(.7, .8, .6, 1), Scale=.1, Radius=(1, .6, .3)))
@look
def thin_film(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.02, .02, .02, 1), Roughness=.2, Thin_Film_Thickness=420, Thin_Film_IOR=1.4, Metallic=1))
@look
def crystal(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.8, .95, .9, 1), Roughness=.15, Transmission_Weight=1, IOR=1.5))
@look
def glass(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfGlass", None, Color=(.9, .95, 1, 1), Roughness=.05, IOR=1.45))
@look
def refraction(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfRefraction", None, Color=(.9, .7, .6, 1), Roughness=.2, IOR=1.2))
@look
def glossy(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfAnisotropic", {"distribution": "GGX"}, Color=(.7, .8, .5, 1), Roughness=.35))
@look
def gold(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfMetallic", {"fresnel_type": "F82"}, Base_Color=(.9, .6, .25, 1), Edge_Tint=(.9, .8, .6, 1), Roughness=.3))
@look
def copper(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfMetallic", {"fresnel_type": "PHYSICAL_CONDUCTOR"}, IOR=(.27, .68, 1.32), Extinction=(3.6, 2.6, 2.3), Roughness=.2))
@look
def leaf(t, ob, sc):
    end(t, t.n("ShaderNodeMixShader", None, .5, t.n("ShaderNodeBsdfDiffuse", None, (.2, .5, .1, 1)), t.n("ShaderNodeBsdfTranslucent", None, (.5, .7, .1, 1))))
@look
def ghost(t, ob, sc):
    w = t.n("ShaderNodeLayerWeight", None, .35)
    end(t, t.n("ShaderNodeMixShader", None, out(w, "Facing"), t.n("ShaderNodeBsdfTransparent", None, (1, .9, .8, 1)), t.n("ShaderNodeEmission", None, (.2, .6, 1, 1), 1.5)))
@look
def toon(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfToon", None, (.8, .4, .2, 1), .5, .2))
@look
def fabric(t, ob, sc):
    end(t, t.n("ShaderNodeAddShader", None, t.n("ShaderNodeBsdfSheen", None, (.6, .7, .9, 1), .4), t.n("ShaderNodeBsdfDiffuse", None, (.1, .1, .2, 1))))
@look
def hot(t, ob, sc):
    f = t.n("ShaderNodeFresnel", None, 1.6)
    s = t.n("ShaderNodeMath", {"operation": "MULTIPLY_ADD"}, f, 3, .5)
    end(t, t.n("ShaderNodeEmission", None, t.n("ShaderNodeBlackbody", None, 2800), s))
@look
def marble(t, ob, sc):
    n = t.n("ShaderNodeTexNoise", None, Vector=out(t.n("ShaderNodeTexCoord"), "Object"), Scale=2.5, Detail=6, Roughness=.6, Distortion=1)
    r = t.n("ShaderNodeValToRGB", None, n)
    e = r.color_ramp.elements
    e[0].position, e[0].color, e[1].position, e[1].color = .35, (.02, .03, .08, 1), .65, (.9, .85, .8, 1)
    r.color_ramp.interpolation = "B_SPLINE"
    x = e.new(.5)
    x.color = (.5, .2, .1, 1)
    end(t, t.n(P, None, Base_Color=r, Roughness=.3))
@look
def cells(t, ob, sc):
    v = t.n("ShaderNodeTexVoronoi", {"feature": "SMOOTH_F1"}, Vector=out(t.n("ShaderNodeTexCoord"), "Generated"), Scale=6)
    end(t, t.n("ShaderNodeEmission", None, out(v, "Color"), out(v, "Distance")))
@look
def cracks(t, ob, sc):
    v = t.n("ShaderNodeTexVoronoi", {"feature": "DISTANCE_TO_EDGE"}, Vector=out(t.n("ShaderNodeTexCoord"), "Object"), Scale=4)
    end(t, t.n("ShaderNodeBsdfDiffuse", None, t.n("ShaderNodeMath", {"operation": "GREATER_THAN"}, v, .06)))
@look
def waves(t, ob, sc):
    w = t.n("ShaderNodeTexWave", {"wave_type": "RINGS", "rings_direction": "Z", "wave_profile": "SAW"}, Scale=3, Distortion=0, Vector=out(t.n("ShaderNodeTexCoord"), "Object"))
    end(t, t.n("ShaderNodeEmission", None, w, 1))
@look
def bricks(t, ob, sc):
    b = t.n("ShaderNodeTexBrick", None, Vector=out(t.n("ShaderNodeTexCoord"), "UV"), Color1=(.6, .2, .1, 1), Color2=(.3, .1, .05, 1), Mortar=(.8, .8, .75, 1), Scale=8, Mortar_Size=.03)
    c = t.n("ShaderNodeTexChecker", None, Vector=out(t.n("ShaderNodeTexCoord"), "Object"), Scale=5)
    end(t, t.n(P, None, Base_Color=t.n("ShaderNodeMix", {"data_type": "RGBA", "blend_type": "MULTIPLY"}, Factor=.5, A=b, B=c), Roughness=.8))
@look
def magic(t, ob, sc):
    m = t.n("ShaderNodeTexMagic", {"turbulence_depth": 3}, Vector=out(t.n("ShaderNodeTexCoord"), "Object"), Scale=2.5, Distortion=1.3)
    g = t.n("ShaderNodeTexGradient", {"gradient_type": "SPHERICAL"}, Vector=t.n("ShaderNodeVectorMath", {"operation": "SCALE"}, out(t.n("ShaderNodeTexCoord"), "Object"), Scale=.8))
    end(t, t.n("ShaderNodeEmission", None, t.n("ShaderNodeMix", {"data_type": "RGBA", "blend_type": "ADD"}, Factor=.7, A=m, B=g)))
@look
def bumps(t, ob, sc):
    w = t.n("ShaderNodeTexWave", None, Scale=2, Distortion=0, Vector=out(t.n("ShaderNodeTexCoord"), "Object"))
    end(t, t.n(P, None, Base_Color=(.5, .5, .5, 1), Roughness=.4, Normal=t.n("ShaderNodeBump", None, Strength=.6, Distance=.1, Height=w)))
@look
def painted(t, ob, sc):
    i = bpy.data.images.new("Paint", 32, 32)
    i.pixels = [v for y in range(32) for x in range(32) for v in (x / 31, y / 31, (x // 4 + y // 4) % 2, 1)]
    i.pack()
    e = t.n("ShaderNodeTexImage", {"image": i, "projection": "BOX", "projection_blend": .3}, t.n("ShaderNodeMapping", None, out(t.n("ShaderNodeTexCoord"), "Object"), (.1, .2, 0), (.3, 0, .5), (.8, .8, .8)))
    end(t, t.n("ShaderNodeBsdfDiffuse", None, e))
@look
def dents(t, ob, sc):
    i = bpy.data.images.new("Dents", 32, 32, is_data=True)
    i.colorspace_settings.name = "Non-Color"
    i.pixels = [v for y in range(32) for x in range(32) for v in (.5 + .35 * math.sin(x * math.pi / 4), .5 + .35 * math.cos(y * math.pi / 4), .85, 1)]
    i.pack()
    m = t.n("ShaderNodeMapping", None, out(t.n("ShaderNodeTexCoord"), "UV"), (0, 0, 0), (0, 0, 0), (4, 2, 1))
    end(t, t.n(P, None, Base_Color=(.6, .6, .6, 1), Roughness=.35, Normal=t.n("ShaderNodeNormalMap", None, .8, t.n("ShaderNodeTexImage", {"image": i}, m))))
@look
def colours(t, ob, sc):
    c = t.n("ShaderNodeRGBCurve", None, .8, out(t.n("ShaderNodeTexCoord"), "Generated"))
    c.mapping.curves[3].points.new(.3, .6)
    c.mapping.curves[0].points.new(.6, .2)
    c.mapping.update()
    h = t.n("ShaderNodeHueSaturation", None, .3, 1.4, .9, .9, c)
    b = t.n("ShaderNodeBrightContrast", None, h, .05, .3)
    g = t.n("ShaderNodeGamma", None, t.n("ShaderNodeInvert", None, .3, b), 1.6)
    end(t, t.n("ShaderNodeEmission", None, g))
@look
def blends(t, ob, sc):
    a = out(t.n("ShaderNodeTexCoord"), "Generated")
    x = t.n("ShaderNodeSeparateXYZ", None, a)
    for i, m in enumerate(("OVERLAY", "SOFT_LIGHT", "HUE", "DIVIDE", "DARKEN", "EXCLUSION", "COLOR")):
        a = t.n("ShaderNodeMix", {"data_type": "RGBA", "blend_type": m, "clamp_result": True}, Factor=.6, A=a, B=(.2 + .1 * i, .8 - .1 * i, .5, 1))
    f = t.n("ShaderNodeMapRange", {"interpolation_type": "SMOOTHERSTEP"}, out(x, "X"), .2, .8, 0, 1)
    end(t, t.n("ShaderNodeEmission", None, a, f))
@look
def places(t, ob, sc):
    ob.rotation_euler, ob.scale = (.4, .3, 1), (1, .8, 1.1)
    g = t.n(G)
    n = t.n("ShaderNodeVectorTransform", {"vector_type": "NORMAL", "convert_from": "WORLD", "convert_to": "CAMERA"}, out(g, "Normal"))
    a = t.n("ShaderNodeVectorMath", {"operation": "MULTIPLY_ADD"}, n, (.5, .5, .5), (.5, .5, .5))
    b = t.n("ShaderNodeVectorMath", {"operation": "FRACTION"}, out(t.n("ShaderNodeTexCoord"), "Reflection"))
    c = t.n("ShaderNodeVectorMath", {"operation": "WRAP"}, out(t.n("ShaderNodeTexCoord"), "Window"), (1, 1, 1), (0, 0, 0))
    s = t.n("ShaderNodeVectorMath", {"operation": "ADD"}, t.n("ShaderNodeVectorMath", {"operation": "MULTIPLY"}, b, (.3, .3, .3)), t.n("ShaderNodeVectorMath", {"operation": "MULTIPLY"}, c, a))
    end(t, t.n("ShaderNodeEmission", None, s))
@look
def corners(t, ob, sc):
    bpy.ops.mesh.primitive_cube_add(size=1.2, location=(0, 0, -.6), rotation=(0, 0, .6))
    bpy.context.object.data.materials.append(ob.data.materials[0])
    a = t.n("ShaderNodeAmbientOcclusion", None, Color=(.9, .8, .7, 1), Distance=.8)
    end(t, t.n("ShaderNodeEmission", None, out(a, "Color"), out(a, "AO")))
@look
def zones(t, ob, sc):
    """a repeat zone, a closure in a bundle and a menu"""
    n = t.t.nodes
    a, b = n.new("GeometryNodeRepeatInput"), n.new("GeometryNodeRepeatOutput")
    a.pair_with_output(b)
    b.repeat_items.clear()
    b.repeat_items.new("VECTOR", "P")
    b.repeat_items.new("FLOAT", "Sum")
    a.inputs["Iterations"].default_value = 5
    t.t.links.new(out(t.n("ShaderNodeTexCoord"), "Object"), a.inputs["P"])
    q = t.n("ShaderNodeVectorMath", {"operation": "ABSOLUTE"}, a.outputs["P"])
    q = t.n("ShaderNodeVectorMath", {"operation": "MULTIPLY_ADD"}, q, (1.7, 1.7, 1.7), (-.9, -.7, -.5))
    ci, co = n.new("NodeClosureInput"), n.new("NodeClosureOutput")
    ci.pair_with_output(co)
    co.input_items.new("FLOAT", "x")
    co.output_items.new("FLOAT", "y")
    t.t.links.new(t.n("ShaderNodeMath", {"operation": "SINE"}, t.n("ShaderNodeMath", {"operation": "MULTIPLY"}, ci.outputs["x"], 3)).outputs[0], co.inputs["y"])
    e = n.new("NodeEvaluateClosure")
    e.input_items.new("FLOAT", "x")
    e.output_items.new("FLOAT", "y")
    t.t.links.new(co.outputs[0], e.inputs[0])
    t.t.links.new(out(t.n("ShaderNodeVectorMath", {"operation": "LENGTH"}, q), "Value"), e.inputs["x"])
    t.t.links.new(q.outputs[0], b.inputs["P"])
    t.t.links.new(t.n("ShaderNodeMath", {"operation": "ADD"}, a.outputs["Sum"], e.outputs["y"]).outputs[0], b.inputs["Sum"])
    s = t.n("ShaderNodeMath", {"operation": "MULTIPLY_ADD"}, b.outputs["Sum"], .1, .5)
    m = n.new("GeometryNodeMenuSwitch")
    m.data_type = "RGBA"
    m.enum_items.clear()
    m.enum_items.new("Cold")
    m.enum_items.new("Warm")
    m.inputs["Menu"].default_value = "Warm"
    m.inputs["Cold"].default_value, m.inputs["Warm"].default_value = (0, .2, 1, 1), (1, .5, .1, 1)
    end(t, t.n("ShaderNodeEmission", None, m.outputs[0], s))
@look
def fog(t, ob, sc):
    end(t, None, Volume=t.n("ShaderNodeVolumeScatter", None, Color=(.7, .8, 1, 1), Density=1.5, Anisotropy=.3))
@look
def smoke(t, ob, sc):
    end(t, None, Volume=t.n("ShaderNodeVolumePrincipled", None, Color=(.8, .5, .3, 1), Density=2, Anisotropy=0, Emission_Strength=.2, Emission_Color=(1, .3, .1, 1)))
def grids(ob, name):
    """the ball becomes a cloud in a VDB file: density, temperature and colour"""
    import numpy as np
    import openvdb as vdb
    x, y, z = np.meshgrid(*[np.linspace(-1.2, 1.2, 60)] * 3, indexing="ij")
    r = np.sqrt(x * x + y * y + z * z) + .15 * np.sin(6 * x) * np.cos(5 * y) * np.sin(7 * z)
    d = np.clip((1 - r) * 4, 0, 1).astype(np.float32)
    l = []
    for n, a in (("density", d), ("temperature", (d * (1 - z)).astype(np.float32)), ("color", (np.stack([x, y, z], 3) * .4 + .5).astype(np.float32) * (d[..., None] > 0))):
        g = (vdb.Vec3SGrid if a.ndim == 4 else vdb.FloatGrid)()
        g.name = n
        g.copyFromArray(a)
        g.transform = vdb.createLinearTransform([[2.4 / 59, 0, 0, 0], [0, 2.4 / 59, 0, 0], [0, 0, 2.4 / 59, 0], [-1.2, -1.2, -1.2, 1]])
        l.append(g)
    vdb.write(f"{DIR}/{name}.vdb", l)
    v = bpy.data.volumes.new(name)
    v.filepath = f"{DIR}/{name}.vdb"
    v.materials.append(ob.data.materials[0])
    bpy.context.collection.objects.link(bpy.data.objects.new(name, v))
    bpy.data.objects.remove(ob)
@look
def cloud(t, ob, sc):
    grids(ob, "cloud")
    end(t, None, Volume=t.n("ShaderNodeVolumePrincipled", None, Color=(.9, .7, .5, 1), Density=3, Anisotropy=.4))
@look
def fire(t, ob, sc):
    grids(ob, "fire")
    end(t, None, Volume=t.n("ShaderNodeVolumePrincipled", None, Color=(.5, .5, .5, 1), Density=2, Blackbody_Intensity=1, Temperature=1500))
@look
def dyed(t, ob, sc):
    grids(ob, "dyed")
    a = t.n("ShaderNodeAttribute", {"attribute_name": "color"})
    b = t.n("ShaderNodeAttribute", {"attribute_name": "density"})
    end(t, None, Volume=t.n("ShaderNodeVolumeScatter", None, Color=out(a, "Color"), Density=t.n("ShaderNodeMath", {"operation": "MULTIPLY"}, out(b, "Factor"), 4.)))
@look
def tea(t, ob, sc):
    end(t, None, Volume=t.n("ShaderNodeVolumeAbsorption", None, Color=(.8, .4, .1, 1), Density=1.2))
@look
def ink(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfGlass", None, Color=(1, 1, 1, 1), Roughness=0, IOR=1.33), Volume=t.n("ShaderNodeVolumeAbsorption", None, Color=(.2, .4, .9, 1), Density=1))
@look
def sky(t, ob, sc):
    w = T(sc.world.node_tree)
    w.t.nodes.clear()
    s = w.n("ShaderNodeTexSky", {"sky_type": "MULTIPLE_SCATTERING", "sun_elevation": .5, "sun_rotation": 2.5, "sun_disc": False})
    w.n("ShaderNodeOutputWorld", None, w.n("ShaderNodeBackground", None, s, .15))
    end(t, t.n(P, None, Base_Color=(.6, .6, .6, 1), Roughness=.4))
@look
def lamp(t, ob, sc):
    l = sc.objects["Key"].data = bpy.data.lights.new("Spot", "SPOT")
    l.energy, l.spot_size, l.spot_blend = 800, 1.0, .3
    l.use_nodes = True
    w = T(l.node_tree)
    w.t.nodes.clear()
    f = w.n("ShaderNodeLightFalloff", None, 1.0, .5)
    e = w.n("ShaderNodeEmission", None, w.n("ShaderNodeTexChecker", None, out(w.n("ShaderNodeTexCoord"), "Normal"), (1, .3, .2, 1), (.2, .8, 1, 1), 12), out(f, "Linear"))
    w.n("ShaderNodeOutputLight", None, e)
    end(t, t.n("ShaderNodeBsdfDiffuse", None, (.7, .7, .7, 1)))

@look
def bubble(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfGlass", None, Color=(1, 1, 1, 1), Roughness=0, IOR=1.5, Thin_Film_Thickness=380, Thin_Film_IOR=1.33))
@look
def soap(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.9, .95, 1, 1), Roughness=.1, Transmission_Weight=1, IOR=1.4, Thin_Film_Thickness=300, Thin_Film_IOR=1.7))
@look
def oiled(t, ob, sc):
    end(t, t.n(P, None, Base_Color=(.05, .02, .02, 1), Roughness=.15, IOR=1.5, Thin_Film_Thickness=450, Thin_Film_IOR=1.8))
@look
def tempered(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfMetallic", {"fresnel_type": "PHYSICAL_CONDUCTOR"}, IOR=(2.9, 2.9, 2.6), Extinction=(3.1, 2.9, 2.8), Roughness=.25, Thin_Film_Thickness=60, Thin_Film_IOR=2.4))
@look
def pressed(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfAnisotropic", {"distribution": "BECKMANN"}, Color=(.8, .7, .5, 1), Roughness=.45, Anisotropy=.5, Tangent=t.n("ShaderNodeTangent", {"axis": "Z"})))
@look
def combed(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfAnisotropic", {"distribution": "ASHIKHMIN_SHIRLEY"}, Color=(.7, .75, .8, 1), Roughness=.4, Anisotropy=-.6, Tangent=t.n("ShaderNodeTangent", {"axis": "Z"})))
@look
def cast(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfMetallic", {"fresnel_type": "F82", "distribution": "BECKMANN"}, Base_Color=(.9, .6, .25, 1), Edge_Tint=(.9, .8, .6, 1), Roughness=.6))
@look
def frosted(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfGlass", {"distribution": "BECKMANN"}, Color=(.7, .9, .8, 1), Roughness=.5, IOR=1.5))
@look
def etched(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfGlass", {"distribution": "MULTI_GGX"}, Color=(.9, .7, .8, 1), Roughness=.6, IOR=1.45))
@look
def milky(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfGlass", {"distribution": "GGX"}, Color=(.9, .7, .8, 1), Roughness=.6, IOR=1.45))
@look
def beaded(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfRefraction", {"distribution": "BECKMANN"}, Color=(.9, .7, .6, 1), Roughness=.5, IOR=1.3))
def sun(sc):
    l = sc.objects["Key"].data = bpy.data.lights.new("Sun", "SUN")
    l.energy, l.angle = 4, .05
@look
def air(t, ob, sc):
    sun(sc)
    end(t, None, Volume=t.n("ShaderNodeVolumeScatter", {"phase": "RAYLEIGH"}, Color=(.6, .8, 1, 1), Density=1.5))
@look
def dust(t, ob, sc):
    end(t, None, Volume=t.n("ShaderNodeVolumeScatter", {"phase": "DRAINE"}, Color=(1, .8, .6, 1), Density=2, Anisotropy=.6, Alpha=4))
@look
def sea(t, ob, sc):
    sun(sc)
    end(t, None, Volume=t.n("ShaderNodeVolumeScatter", {"phase": "FOURNIER_FORAND"}, Color=(.5, .8, 1, 1), Density=4, IOR=1.2, Backscatter=.05))
@look
def mist(t, ob, sc):
    sun(sc)
    end(t, None, Volume=t.n("ShaderNodeVolumeScatter", {"phase": "MIE"}, Color=(.95, .95, 1, 1), Density=3, Diameter=12))
@look
def haze(t, ob, sc):
    """two kinds of dust in one place"""
    end(t, None, Volume=t.n("ShaderNodeAddShader", None, t.n("ShaderNodeVolumeScatter", {"phase": "MIE"}, Color=(.9, .5, .3, 1), Density=1, Diameter=3), t.n("ShaderNodeVolumeScatter", {"phase": "RAYLEIGH"}, Color=(.3, .5, .9, 1), Density=1)))
@look
def clouds(t, ob, sc):
    """two plain ways to scatter in one place: forwards and a little back"""
    end(t, None, Volume=t.n("ShaderNodeAddShader", None, t.n("ShaderNodeVolumeScatter", None, Color=(.9, .5, .3, 1), Density=1, Anisotropy=.8), t.n("ShaderNodeVolumeScatter", None, Color=(.3, .5, .9, 1), Density=1, Anisotropy=-.3)))
@look
def worn(t, ob, sc):
    bpy.data.objects.remove(ob)
    bpy.ops.mesh.primitive_monkey_add(size=2.2)
    o = bpy.context.object
    m = o.modifiers.new("Fine", "SUBSURF")
    m.levels = m.render_levels = 1
    o.data.materials.append(bpy.data.materials["Look"])
    r = t.n("ShaderNodeMapRange", None, out(t.n(G), "Pointiness"), .42, .58, 0, 1)
    end(t, t.n("ShaderNodeEmission", None, r))
@look
def plush(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfSheen", {"distribution": "ASHIKHMIN"}, (.8, .5, .6, 1), .45))
@look
def felt(t, ob, sc):
    end(t, t.n("ShaderNodeBsdfSheen", {"distribution": "MICROFIBER"}, (.8, .8, .9, 1), .3))
@look
def portal(t, ob, sc):
    """through the ball one looks at another place, turned a little; what stands there has a surface of its own"""
    for i, (x, c) in enumerate((((10, 1, 0), (.8, .2, .1, 1)), ((9, 1.5, .8), (.1, .6, .2, 1)), ((11, 1.2, -.7), (.2, .3, .9, 1)))):
        bpy.ops.mesh.primitive_cube_add(size=1.2, location=x, rotation=(i, .5, .3))
        m = bpy.data.materials.new("Box")
        bpy.context.object.data.materials.append(m)
        q = T(m.node_tree)
        m.node_tree.nodes.clear()
        end(q, q.n("ShaderNodeBsdfDiffuse", None, c))
    g = t.n(G)
    at = t.n("ShaderNodeVectorMath", {"operation": "ADD"}, out(g, "Position"), (10, -1, 0))
    way = t.n("ShaderNodeVectorRotate", {"rotation_type": "Z_AXIS"}, t.n("ShaderNodeVectorMath", {"operation": "SCALE"}, out(g, "Incoming"), Scale=-1), (0, 0, 0), Angle=.15)
    end(t, t.n("ShaderNodeBsdfRayPortal", None, Color=(1, .9, .8, 1), Position=at, Direction=way))
@look
def caster(t, ob, sc):
    """a floor that knows how far the ball over it is, and what is painted there"""
    a = ob.data.attributes.new("tone", "FLOAT_COLOR", "POINT")
    a.data.foreach_set("color", [x for v in ob.data.vertices for x in (v.co.x * .5 + .5, v.co.y * .5 + .5, .3, 1)])
    b = ob.data.attributes.new("height", "FLOAT", "POINT")
    b.data.foreach_set("value", [v.co.z for v in ob.data.vertices])
    q = T(bpy.data.materials["Look"].node_tree)
    end(q, q.n("ShaderNodeBsdfDiffuse", None, (.5, .5, .5, 1)))
    ob.location.z = .4
    bpy.ops.mesh.primitive_plane_add(size=6, location=(0, 0, -.8))
    m = bpy.data.materials.new("Floor")
    bpy.context.object.data.materials.append(m)
    q = T(m.node_tree)
    m.node_tree.nodes.clear()
    r = q.n("ShaderNodeRaycast", None, Length=2.5)
    r.sample_attribute_items.new("RGBA", "Tone")
    r.sample_attribute_items.new("FLOAT", "High")
    for s, v in zip([s for s in r.inputs if s.type == "STRING"], ("tone", "height")):
        s.default_value = v
    d = q.n("ShaderNodeMath", {"operation": "MULTIPLY"}, r.outputs["Hit Distance"], .1)
    k = q.n("ShaderNodeMath", {"operation": "ADD"}, d, q.n("ShaderNodeMath", {"operation": "MULTIPLY"}, r.outputs["High"], -.2))
    n = q.n("ShaderNodeVectorMath", {"operation": "MULTIPLY_ADD"}, r.outputs["Hit Normal"], (.2, .2, .2), k)
    end(q, q.n("ShaderNodeEmission", None, q.n("ShaderNodeVectorMath", {"operation": "ADD"}, n, r.outputs["Tone"])))
@look
def labels(t, ob, sc):
    """balls that nodes have placed: values of the object, of what placed it, and of the scene"""
    ob["warm"], ob.color, ob["paint"] = .7, (.2, .5, .9, 1), (.9, .3, .1)
    sc["dim"] = .4
    ob.location = (0, 40, 0)
    ob.scale = (.45, .45, .45)
    bpy.ops.mesh.primitive_grid_add(x_subdivisions=2, y_subdivisions=2, size=1.6, rotation=(1.3, 0, 0))
    b = bpy.context.object
    b.color, b["warm"], b["bright"] = (.9, .8, .1, 1), .2, .5
    m = b.modifiers.new("Nodes", "NODES")
    g = m.node_group = bpy.data.node_groups.new("Place", "GeometryNodeTree")
    g.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    g.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    q = T(g)
    i, o = q.n("NodeGroupInput"), q.n("NodeGroupOutput")
    p = q.n("GeometryNodeInstanceOnPoints", None, Points=i.outputs[0], Instance=q.n("GeometryNodeObjectInfo", None, Object=ob).outputs["Geometry"], Scale=(.45, .45, .45))
    q.n("GeometryNodeObjectInfo")
    s = q.n("GeometryNodeStoreNamedAttribute", {"data_type": "FLOAT_VECTOR", "domain": "INSTANCE"}, Geometry=p, Name="spot", Value=q.n("ShaderNodeVectorMath", {"operation": "MULTIPLY_ADD"}, q.n("GeometryNodeInputPosition"), (.5, .5, .5), (.5, .5, .5)))
    g.links.new(s.outputs[0], o.inputs[0])
    a = lambda kind, name: t.n("ShaderNodeAttribute", {"attribute_type": kind, "attribute_name": name})
    x = out(a("INSTANCER", "spot"), "Color")
    for kind, name, o, k in (("INSTANCER", "bright", "Factor", .5), ("INSTANCER", "color", "Color", .2), ("OBJECT", "warm", "Factor", .3), ("OBJECT", "paint", "Color", .3), ("VIEW_LAYER", "dim", "Factor", .5), ("VIEW_LAYER", "render.fps", "Factor", .01)):
        y = t.n("ShaderNodeVectorMath", {"operation": "SCALE"}, out(a(kind, name), o), Scale=k)
        x = t.n("ShaderNodeVectorMath", {"operation": "ADD"}, x, y)
    end(t, t.n("ShaderNodeEmission", None, x))


def compare():
    """both pictures side by side, their means and how far they are apart"""
    import numpy as np
    rows, tiles = [], []
    for name in LOOKS:
        a, b = f"{DIR}/{name}.exr", f"{DIR}/{name}.f32"
        if not (os.path.exists(a) and os.path.exists(b)) or only[1:] and name not in only:
            continue
        i = bpy.data.images.load(a)
        i.colorspace_settings.name = "Non-Color"
        c = np.array(i.pixels[:], np.float32).reshape(SIZE, SIZE, 4)[::-1, :, :3]
        r = np.fromfile(b, np.float32).reshape(SIZE, SIZE, 3)
        y, x = np.mgrid[:SIZE, :SIZE]
        disc = ((x - SIZE / 2) ** 2 + (y - SIZE / 2) ** 2) < (SIZE * .36) ** 2
        ma, mb = c[disc].mean(0), r[disc].mean(0)
        # parts of 8 x 8 pixels, so that the grain does not count
        k = SIZE // 8
        s = lambda p: np.minimum(p, 20).reshape(k, 8, k, 8, 3).mean((1, 3))
        rms = float(np.sqrt(((s(c) - s(r)) ** 2).mean()) / max(s(c).mean(), 1e-6))
        rows.append((name, ma, mb, float((mb.sum() / max(ma.sum(), 1e-9) - 1) * 100), rms * 100))
        tiles.append(np.concatenate([c, r, np.abs(c - r) * 4], 1))
    for n, a, b, d, r in rows:
        print(f"## {n:12} there {a.round(4)}  here {b.round(4)}  mean {d:+6.1f} %  parts {r:5.1f} %")
    cols = 4
    h, w = tiles[0].shape[:2]
    grid = np.zeros(((len(tiles) + cols - 1) // cols * (h + 4), cols * (w + 8), 3), np.float32)
    for n, p in enumerate(tiles):
        y, x = n // cols * (h + 4), n % cols * (w + 8)
        grid[y:y + h, x:x + w] = p
    s = np.clip(grid, 0, 1)
    s = np.where(s <= .0031308, s * 12.92, 1.055 * np.maximum(s, 1e-9) ** (1 / 2.4) - .055)
    o = bpy.data.images.new("Grid", grid.shape[1], grid.shape[0])
    o.colorspace_settings.name = "Non-Color"
    o.pixels = np.concatenate([s, np.ones_like(s[..., :1])], 2)[::-1].ravel().tolist()
    o.filepath_raw, o.file_format = f"{DIR}/compare.png", "PNG"
    o.save()


if only[:1] == ["compare"]:
    compare()
else:
    for name, f in LOOKS.items():
        if only and name not in only:
            continue
        sc, ob, t = scene()
        f(t, ob, sc)
        sc.render.filepath = f"{DIR}/{name}.exr"
        bpy.ops.wm.save_as_mainfile(filepath=f"{DIR}/{name}.blend")
        bpy.ops.render.render(write_still=True)
        print("##", name)
