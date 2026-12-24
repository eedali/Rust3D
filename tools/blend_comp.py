# Compositor graphs side by side: the reference's picture of a graph, and ours of the same graph out of its .blend.
#   $REFERENCE -b --factory-startup -P tools/blend_comp.py -- <folder> [names...]        makes graphs and its pictures (4.2 to 5.x)
#   python tools/blend_comp.py compare <folder> [names...]                            ours beside them (EXE=path of r3d; needs numpy and OpenCV)
#   $REFERENCE -b --factory-startup -P tools/blend_comp.py -- crates/r3d-io/tests/data sample      with SMALL=1: the files of the test
# The graphs are in blend_comp_new.py for 5.x and in blend_comp_old.py for files from before.
import sys, os, json


def compare(a):
    import glob, subprocess
    import numpy as np
    os.environ["OPENCV_IO_ENABLE_OPENEXR"] = "1"
    import cv2
    cv2.setLogLevel(0)
    D = os.path.abspath(a[0]).replace("\\", "/")
    only = a[1:]
    EXE = os.environ.get("EXE", "target/release/r3d.exe")
    names = sorted(os.path.basename(f)[:-6] for f in glob.glob(D + "/*.blend"))
    names = [n for n in names if (not only or any(n.startswith(o) for o in only)) and os.path.exists(f"{D}/b_{n}.exr")]
    os.makedirs(D + "/o", exist_ok=True)
    for n in names:
        p = f"{D}/o/{n}.exr"
        if os.path.exists(p): os.remove(p)
    todo = names
    notes = {}
    while todo:
        b = []
        for n in todo:
            b += [{"id": "file.new", "params": {"empty": True}}, {"id": "file.import", "params": {"path": f"{D}/{n}.blend"}}, {"id": "comp.render", "params": {"path": f"{D}/o/{n}.exr", "raw": True}}]
        open(D + "/o/batch.json", "w").write(json.dumps(b))
        r = subprocess.run([EXE, "run", "--batch", D + "/o/batch.json"], capture_output=True, text=True, encoding="utf8", errors="replace", timeout=900)
        open(D + "/o/out.txt", "w", encoding="utf8").write(r.stdout + "\n=====\n" + r.stderr)
        done = [n for n in todo if os.path.exists(f"{D}/o/{n}.exr")]
        # a graph that fails ends the batch: leave it out and go on behind it
        k = next((i for i, n in enumerate(todo) if n not in done), len(todo))
        if k < len(todo):
            t = (r.stdout + r.stderr).strip().splitlines()
            notes[todo[k]] = "FAILED " + (next((l for l in reversed(t) if "rror" in l), t[-1] if t else "") )[:300]
        todo = todo[k + 1:]
    def read(p):
        i = cv2.imread(p, cv2.IMREAD_UNCHANGED)
        if i is None: return None
        i = i.astype(np.float32)
        if i.ndim == 2: i = i[..., None].repeat(3, -1)
        if i.shape[2] == 3: i = np.concatenate([i, np.ones(i.shape[:2] + (1,), np.float32)], -1)
        return i[..., [2, 1, 0, 3]]
    rows = []
    for n in names:
        a, b = read(f"{D}/b_{n}.exr"), read(f"{D}/o/{n}.exr")
        if b is None: rows.append((9, n, notes.get(n, "no picture"))); continue
        if a.shape != b.shape: rows.append((9, n, f"size {a.shape} {b.shape}")); continue
        d = np.abs(a - b)
        c = np.abs(np.clip(a, 0, 1) - np.clip(b, 0, 1))
        rows.append((float(d[..., :3].mean()), n, f"mean {d[..., :3].mean():.5f} seen {c[..., :3].mean():.5f} max {d[..., :3].max():.3f} off>.02 {100 * (c[..., :3].max(-1) > .02).mean():.1f}% alpha {d[..., 3].mean():.5f} | level {a[..., :3].mean():.4f} {b[..., :3].mean():.4f}"))
    for r in sorted(rows, reverse=True): print(f"{r[1]:18} {r[2]}")


if sys.argv[1:2] == ["compare"]:
    compare(sys.argv[2:])
    sys.exit()

import bpy
import numpy as np
a = sys.argv[sys.argv.index("--") + 1:]
OUT, ONLY = a[0], a[1:]
NEW = bpy.app.version >= (5, 0, 0)
SMALL = "SMALL" in os.environ
W, H = (64, 36) if SMALL else (320, 180)
os.makedirs(OUT, exist_ok=True)
bpy.context.preferences.filepaths.use_file_compression = True
x, y = np.meshgrid((np.arange(W) + .5) / W, (np.arange(H) + .5) / H)

def picture(name, r, g, b, al=None):
    p = os.path.join(OUT, name + ".exr")
    px = np.stack([np.broadcast_to(np.asarray(c, dtype=np.float32), (H, W)) for c in (r, g, b, 1.0 if al is None else al)], -1).astype(np.float32)
    im = bpy.data.images.new(name, W, H, float_buffer=True, alpha=True)
    im.colorspace_settings.name = "Non-Color"
    im.alpha_mode = "PREMUL"
    im.pixels.foreach_set(px.ravel())
    im.filepath_raw, im.file_format, im.use_half_precision = p, "OPEN_EXR", False
    im.save()
    bpy.data.images.remove(im)
    im = bpy.data.images.load(p)
    im.colorspace_settings.name = "Non-Color"
    im.alpha_mode = "PREMUL"
    if SMALL:
        im.pack()
        os.remove(p)
    return im

q = x * W / H
disc = lambda cx, cy, r, s=.004: np.clip((r - np.hypot(q - cx, y - cy)) / s + .5, 0, 1)
check = ((np.floor(x * 9) + np.floor(y * 5)) % 2)
sun = disc(1.25, .7, .03) * 12 + disc(.35, .3, .012) * 30
PHOTO = picture("photo", x * .8 + sun, check * .5 + .1 + sun * .8, y * .6 + sun * .4)
al = disc(.9, .5, .35, .08)
CUT = picture("cut", (.9 * y + .05) * al, .3 * al, (.7 - .5 * x) * al, al)
green = disc(.8, .45, .3, .03)
KEY = picture("key", .08 * (1 - green) + (.7 * x + .2) * green, (.55 + .1 * x) * (1 - green) + .35 * green, .12 * (1 - green) + (.5 * y + .1) * green)
SOFT = picture("soft", al, al, al)
hard = disc(.9, .5, .3) * (1 - disc(1.0, .55, .1))
MASK = picture("mask", hard, hard, hard)
inner = disc(.9, .5, .12)
INNER = picture("inner", inner, inner, inner)
DEPTH = picture("depth", 3 + 9 * y + 30 * (1 - disc(.8, .4, .3)), 0, 0)
UV = picture("uv", x + .05 * np.sin(y * 20), y * .9 + .05, al)
SPEED = picture("speed", 14 * (x - .5) * 2, 10 * (y - .5), 14 * (x - .5) * 2, 10 * (y - .5))
WAVE = picture("wave", np.sin(y * 25), np.cos(x * 30), 0)
rng = np.random.default_rng(1)
n = rng.random((H, W, 3))
NOISE = picture("noise", (.2 + .5 * x) * 2 * n[..., 0], (.6 * check + .1) * 2 * n[..., 1], .3 * 2 * n[..., 2])
HOLES = picture("holes", x * (1 - hard), check * .5 * (1 - hard), y * (1 - hard), 1 - hard)

s = bpy.context.scene
r = s.render
r.resolution_x, r.resolution_y, r.resolution_percentage = W, H, 100
r.image_settings.file_format, r.image_settings.color_depth, r.image_settings.color_mode = "OPEN_EXR", "16" if SMALL else "32", "RGBA"
s.view_settings.view_transform = "Raw"
s.display_settings.display_device = "sRGB"
r.engine = next(e.identifier for e in r.bl_rna.properties["engine"].enum_items if e.identifier.endswith("WORKBENCH"))
r.film_transparent = True
for o in list(bpy.data.objects):
    if o.type != "CAMERA":
        bpy.data.objects.remove(o)
CAM = s.camera
CAM.data.lens, CAM.data.dof.focus_distance = 50, 6.0

class T:
    """A graph; nodes by short names."""
    def __init__(self, kind="scene", name="c"):
        if kind == "scene" and not NEW:
            s.use_nodes = True
            self.t = s.node_tree
            self.t.nodes.clear()
        else:
            self.t = bpy.data.node_groups.new(name, "CompositorNodeTree")
        self.k, self.x = kind, 0
    def n(self, id, props=None, **ins):
        n = self.t.nodes.new(id)
        n.location, self.x = (self.x, 0), self.x + 200
        for k, v in (props or {}).items():
            o = n
            *way, last = k.split(".")
            for w in way: o = getattr(o, w)
            setattr(o, last, v)
        for k, v in ins.items():
            self.put(n, k.replace("_", " "), v)
        return n
    def sock(self, l, k):
        if isinstance(k, str) and k.startswith('#'): k = int(k[1:])
        if isinstance(k, int): return l[k]
        on = [i for i in l if i.name == k and i.enabled] or [i for i in l if i.identifier == k] or [i for i in l if i.name == k]
        if not on: raise Exception(f"no socket {k} in {[i.name for i in l]}")
        return on[0]
    def put(self, n, k, v):
        i = self.sock(n.inputs, k)
        if isinstance(v, bpy.types.Image): v = self.im(v)
        if isinstance(v, bpy.types.Node): v = v.outputs[0]
        if isinstance(v, bpy.types.NodeSocket): self.t.links.new(v, i)
        else: i.default_value = v
    def im(self, i):
        for n in self.t.nodes:
            if n.type == "IMAGE" and n.image == i: return n
        return self.n("CompositorNodeImage", {"image": i})
    def out(self, v):
        if isinstance(v, bpy.types.Node): v = v.outputs[0]
        if NEW or self.k != "scene":
            self.t.interface.new_socket("Image", in_out="OUTPUT", socket_type="NodeSocketColor")
            o = self.n("NodeGroupOutput")
        else:
            o = self.n("CompositorNodeComposite")
        self.t.links.new(v, o.inputs[0])

CASES = {}
def case(f):
    CASES[f.__name__] = f
    return f
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "blend_comp_new.py" if NEW else "blend_comp_old.py")).read())

done = {}
for name, f in CASES.items():
    if ONLY and not any(name.startswith(o) for o in ONLY): continue
    t = T(name=name)
    try:
        t.out(f(t))
        if NEW:
            s.compositing_node_group = t.t
        r.use_compositing = True
        if SMALL:
            name = "comp5" if NEW else "comp4"
        r.filepath = os.path.join(OUT, name if SMALL else "b_" + name)
        bpy.ops.wm.save_as_mainfile(filepath=os.path.join(OUT, name + ".blend"), copy=True)
        for n in [n for n in t.t.nodes if n.type == "OUTPUT_FILE"]:
            t.t.nodes.remove(n)
        bpy.ops.render.render(write_still=True)
        done[name] = 1
    except Exception as e:
        print("ERR", name, repr(e)[:300])
    if NEW:
        s.compositing_node_group = None
        bpy.data.node_groups.remove(t.t)
print("DONE", len(done))
