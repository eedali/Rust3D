"""Scatter copies of one object over the surface of others."""
import bisect, itertools, math, random

import r3d

__version__ = "1.0"


def triangles(mesh):
    """Corners of all triangles; faces with more corners are cut into a fan."""
    p, f, o = mesh["positions"], mesh["faces"], mesh["face_offsets"]
    for a, b in zip(o, o[1:]):
        for i in range(a + 1, b - 1):
            yield p[f[a]], p[f[i]], p[f[i + 1]]


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def spread(mesh, count, seed):
    """Points on the surface with their normals; every bit of it has the same chance."""
    corners = [[tuple(map(float, c)) for c in t] for t in triangles(mesh)]
    normals = [cross([b[i] - a[i] for i in range(3)], [c[i] - a[i] for i in range(3)]) for a, b, c in corners]
    sizes = [math.dist(n, (0, 0, 0)) for n in normals]
    until = list(itertools.accumulate(sizes))
    if not until or until[-1] <= 0:
        raise ValueError("there is no surface to scatter on")
    dice = random.Random(seed)
    for _ in range(count):
        i = min(bisect.bisect(until, dice.random() * until[-1]), len(corners) - 1)
        u, v = dice.random(), dice.random()
        if u + v > 1:
            u, v = 1 - u, 1 - v
        a, b, c = corners[i]
        yield [a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]) for k in range(3)], [x / sizes[i] for x in normals[i]], dice


def angles(n, turn):
    """Euler angles (XYZ) that turn Z to `n`, after a turn round Z itself."""
    # the matrix Rz(b) * Ry(t) * Rz(turn), where b and t are the directions of n
    t, b = math.acos(max(-1.0, min(1.0, n[2]))), math.atan2(n[1], n[0])
    ct, st, cb, sb, c, s = math.cos(t), math.sin(t), math.cos(b), math.sin(b), math.cos(turn - b), math.sin(turn - b)
    m00, m10, m20 = cb * ct * c - sb * s, sb * ct * c + cb * s, -st * c
    m21, m22 = st * s, ct
    return [math.atan2(m21, m22), math.asin(max(-1.0, min(1.0, -m20))), math.atan2(m10, m00)]


@r3d.command("scatter.selection", label="Scatter on Selection", menu="Object", needs="selection")
def scatter(
    app,
    what: r3d.Object,
    count: int = r3d.Num(50, min=1, max=5000),
    smallest: float = r3d.Num(0.7, min=0.001),
    largest: float = r3d.Num(1.3, min=0.001),
    upright: bool = False,
    seed: int = 0,
):
    """Put copies of an object on the selected meshes. The copies share the data of the object.

    what: the object to copy
    count: copies on every selected object
    smallest: size of the smallest copy
    largest: size of the largest copy
    upright: all stand up instead of following the surface
    seed: another number, another arrangement
    """
    places = [n for n in app.selected if n != what]
    if not places:
        raise ValueError(f"select something else than '{what}' to put it on")
    size = app[r3d.path("objects", what, "scale")]
    turned = app[r3d.path("objects", what, "rotation_mode")]
    made, new = [], {}
    for k, place in enumerate(places):
        for i, (at, n, dice) in enumerate(spread(app.mesh_read(place, evaluated=True, world=True), count, seed + 7919 * k)):
            app.progress((k + i / count) / len(places))
            copy = app.object.duplicate(objects=[what], linked=True)["objects"][0]
            s = dice.uniform(min(smallest, largest), max(smallest, largest))
            new[r3d.path("objects", copy, "location")] = at
            new[r3d.path("objects", copy, "scale")] = [x * s for x in size]
            if turned != "quaternion":
                new[r3d.path("objects", copy, "rotation_euler")] = angles((0, 0, 1) if upright else n, dice.uniform(0, 2 * math.pi))
            made.append(copy)
    app.set(new)
    return {"objects": len(made)}


@r3d.panel("Scatter", needs="selection")
def panel(app, ui):
    ui.fields("scatter.selection", "Scatter")
