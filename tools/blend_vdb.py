"""VDB files of OpenVDB itself beside ours.

$REFERENCE -b --factory-startup -P tools/blend_vdb.py -- make FOLDER      grids of every kind with their values as tables
R3D_VDB=FOLDER cargo test --profile fast -p r3d-io --test vdb -- --ignored     reads them, writes ours_*.vdb
$REFERENCE -b --factory-startup -P tools/blend_vdb.py -- compare FOLDER   reads ours_*.vdb and compares
$REFERENCE -b --factory-startup -P tools/blend_vdb.py -- sample FILE      the small file in crates/r3d-io/tests/data
"""
import glob, json, os, sys
import numpy as np
import openvdb as vdb

WHAT, OUT = sys.argv[sys.argv.index("--") + 1:][:2]
rng = np.random.default_rng(5)
KIND = {"float": np.float32, "double": np.float64, "int32": np.int32, "int64": np.int64, "bool": bool, "vec3s": np.float32, "vec3d": np.float64, "vec3i": np.int32}


def puff(n):
    x, y, z = np.meshgrid(*[np.linspace(-1, 1, k) for k in n], indexing="ij")
    return np.maximum(0, 1 - np.sqrt(x * x + y * y + z * z)) * (1 + 0.3 * np.sin(9 * x) * np.cos(7 * y))


def grid(kind, name, a, at=(0, 0, 0), to=None, half=False, cls=None):
    g = kind()
    g.name = name
    g.copyFromArray(a, ijk=at)
    if to is not None:
        g.transform = to
    if cls is not None:
        g.gridClass = cls
    g.saveFloatAsHalf = half
    return g


def smoke(n):
    moved = vdb.createLinearTransform(0.25)
    moved.postTranslate((1, 2, 3))
    uneven = vdb.createLinearTransform(0.25)
    uneven.postScale((1, 2, 3))
    slanted = vdb.createLinearTransform([[0.1, 0.02, 0, 0], [0, 0.2, 0, 0], [0, 0.05, 0.3, 0], [1, 2, 3, 1]])
    k = lambda *d: [max(int(x * n), 2) for x in d]
    return [
        grid(vdb.FloatGrid, "density", puff(k(30, 40, 50)).astype(np.float32), to=vdb.createLinearTransform(0.1), cls=vdb.GridClass.FOG_VOLUME),
        grid(vdb.FloatGrid, "temperature", (puff(k(20, 20, 20)) * 900).astype(np.float32), (-7, -300, 5), slanted, True),
        grid(vdb.Vec3SGrid, "velocity", rng.normal(size=k(17, 9, 11) + [3]).astype(np.float32), (3, 4, 5), moved),
        grid(vdb.Vec3SGrid, "color", rng.random(size=k(9, 9, 9) + [3]).astype(np.float32), to=uneven, half=True),
    ]


def tiles():
    """Blocks of one value at every level, and every way in which a node can keep what is not active."""
    b = vdb.FloatGrid(background=0.25)
    b.name = "tiles"
    b.fill((0, 0, 0), (127, 127, 127), 2.0, True)
    b.fill((200, 0, 0), (207, 7, 7), 3.0, True)
    b.fill((-4096, 0, 0), (-1, 4095, 4095), 1.0, False)
    c = b.getAccessor()
    at = lambda x, i: (x + i % 8, i // 8 % 8, i // 64)
    for i in range(40):
        c.setValueOff(at(300, i), 5.0)
        c.setValueOn(at(300, i + 64), 6.0 + i)
        c.setValueOff(at(320, i), 5.0 if i % 2 else -7.0)
    for i in range(5):
        c.setValueOn(at(320, i + 64), 1.0 + i)
    for i in range(100):
        c.setValueOff(at(340, i), float(i))
    for i in range(6):
        c.setValueOff(at(360, i), -0.25)
    for i in range(512):
        c.setValueOff(at(376, i), -0.25)
    for x in (340, 360, 376):
        c.setValueOn((x, 7, 7), 9.0)
    return b


def kinds():
    l = [grid(t, n, (puff((12, 10, 9)) * 30).astype(k)) for t, n, k in ((vdb.DoubleGrid, "double", np.float64), (vdb.Int32Grid, "int", np.int32), (vdb.Int64Grid, "long", np.int64), (vdb.BoolGrid, "bool", bool))]
    l += [grid(t, n, (rng.normal(size=(6, 5, 4, 3)) * 30).astype(k)) for t, n, k in ((vdb.Vec3IGrid, "veci", np.int32), (vdb.Vec3DGrid, "vecd", np.float64))]
    p = vdb.PointDataGrid()
    p.name = "points"
    return l + [p]


def table(g):
    lo, hi = g.evalActiveVoxelBoundingBox()
    n = [int(hi[i] - lo[i] + 1) for i in range(3)]
    a = np.zeros(n + ([3] if g.valueTypeName.startswith("vec") else []), KIND[g.valueTypeName])
    g.copyToArray(a, ijk=lo)
    place = [list(g.transform.indexToWorld(p)) for p in ((0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1))]
    return a.astype(np.float32), dict(lo=[int(x) for x in lo], dims=n, active=int(g.activeVoxelCount()), frame=place, cls=str(g.gridClass))


def ball():
    g = vdb.createLevelSetSphere(radius=5.0, center=(1, 0, 2), voxelSize=0.4, halfWidth=3.0)
    g.name = "surface"
    return g


if WHAT == "make":
    os.makedirs(OUT, exist_ok=True)
    one = vdb.FloatGrid()
    one.name = "one"
    one.getAccessor().setValueOn((1, 2, 3), 7.5)
    s = smoke(1)
    twin = s[0].copy()
    half = tiles()
    half.name, half.saveFloatAsHalf = "half", True
    for name, l in (("one", [one]), ("smoke", s), ("ball", [ball()]), ("tiles", [tiles(), half]), ("kinds", kinds()), ("same", [s[0], twin])):
        vdb.write(f"{OUT}/{name}.vdb", l, metadata={"creator": "test", "frame": 3, "fps": 24.5})
        facts = {}
        for g in vdb.readAll(f"{OUT}/{name}.vdb")[0]:
            if g.activeVoxelCount() and "ptdata" not in g.valueTypeName:
                a, facts[g.name] = table(g)
                a.tofile(f"{OUT}/{name}.{g.name}.f32")
        json.dump(facts, open(f"{OUT}/{name}.json", "w"))
    # ---- volume objects
    import bpy
    os.makedirs(OUT + "/seq", exist_ok=True)
    for i in range(3, 8):
        vdb.write(f"{OUT}/seq/puff_{i:04}.vdb", grid(vdb.FloatGrid, "density", np.full((i, 2, 2), float(i), np.float32)))
    bpy.ops.wm.read_factory_settings(use_empty=True)
    def add(name, path, **k):
        v = bpy.data.volumes.new(name)
        v.filepath = path
        [setattr(v, a, b) for a, b in k.items()]
        o = bpy.data.objects.new(name, v)
        bpy.context.collection.objects.link(o)
        return v
    add("Packed", OUT + "/one.vdb")
    bpy.ops.file.pack_all()
    v = add("Smoke", OUT + "/smoke.vdb")
    v.materials.append(bpy.data.materials.new("Smoke"))
    v.render.step_size = 0.05
    for i, m in enumerate(("CLIP", "EXTEND", "REPEAT", "PING_PONG")):
        add(m, "//seq/puff_0003.vdb", is_sequence=True, sequence_mode=m, frame_start=2 + i, frame_duration=5, frame_offset=2)
    bpy.ops.wm.save_as_mainfile(filepath=OUT + "/volumes.blend", relative_remap=False)
elif WHAT == "compare":
    bad = 0
    for f in sorted(glob.glob(f"{OUT}/ours_*.vdb")):
        way, name = os.path.basename(f).split("_", 2)[1:]
        old = {g.name: g for g in vdb.readAll(f"{OUT}/{name}")[0]}
        for g in vdb.readAll(f)[0]:
            (a, x), (b, y) = table(old[g.name]), table(g)
            same = x["dims"] == y["dims"]
            place = max(np.abs(old[g.name].transform.indexToWorld(tuple(p + q for p, q in zip(x["lo"], d))) - np.array(g.transform.indexToWorld(tuple(p + q for p, q in zip(y["lo"], d))))).max() for d in ((0, 0, 0), (9, 1, 5)))
            off = float(np.abs(a - b).max() / np.abs(a).max()) if same else 9.0
            good = off < (6e-4 if way == "half" else 1e-12) and place < 1e-5
            bad += not good
            print("ok " if good else "BAD", way, name, g.name, y["dims"], f"values {off:.2g}, place {place:.2g}, {y['cls']}")
    print("wrong:", bad)
elif WHAT == "sample":
    l = smoke(0.4) + kinds()
    t = tiles()
    t.name = "tiles"
    half = tiles()
    half.name, half.saveFloatAsHalf = "half", True
    vdb.write(OUT, l + [t, half], metadata={"creator": "tools/blend_vdb.py"})
    facts = {}
    for g in vdb.readAll(OUT)[0]:
        if "ptdata" not in g.valueTypeName:
            a, facts[g.name] = table(g)
            # enough to notice any number in the wrong place
            w = np.arange(a.size).reshape(a.shape) % 97 + 1.0
            facts[g.name].update(sum=float(a.astype(np.float64).sum()), weighed=float((a.astype(np.float64) * w).sum()), low=float(a.min()), high=float(a.max()))
    json.dump(facts, open(os.path.splitext(OUT)[0] + ".json", "w"), indent="\t")
