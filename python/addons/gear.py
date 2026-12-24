"""Gears with involute teeth, and a second gear that runs with the first."""
import math

import r3d

__version__ = "1.0"


def outline(teeth, module, pressure, fine=6):
    """One turn of the outline, against the clock. The flanks are involutes of the base circle, so that two gears of the
    same module roll on each other; the tips stand one module above the pitch circle, the roots 1.25 below."""
    pitch = teeth * module / 2
    base, tip, root = pitch * math.cos(pressure), pitch + module, pitch - 1.25 * module

    def half(r):
        # half the width of a tooth at this radius, as an angle
        a = math.acos(min(1.0, base / max(r, base)))
        return max(math.pi / (2 * teeth) + math.tan(pressure) - pressure - (math.tan(a) - a), 0.002 / teeth)

    low = max(root, base)
    up = [low + (tip - low) * i / fine for i in range(fine + 1)]
    flank = ([(root, half(low))] if root < base else []) + [(r, half(r)) for r in up]
    points = []
    for t in range(teeth):
        middle = 2 * math.pi * t / teeth
        for r, w in flank:
            points.append((r, middle - w))
        for r, w in reversed(flank):
            points.append((r, middle + w))
    return points


def build(teeth, module, width, hole, pressure, twist):
    """Points and faces: rings of the same number of points, so that all faces have four corners."""
    line = outline(teeth, module, pressure)
    n = len(line)
    rings = max(1, math.ceil(abs(twist) / math.radians(6)))
    points, faces = [], []
    for k in range(rings + 1):
        z, turn = width * (k / rings - 0.5), twist * (k / rings - 0.5)
        points += [(r * math.cos(a + turn), r * math.sin(a + turn), z) for r, a in line]
    for k in range(rings):
        for i in range(n):
            j = (i + 1) % n
            faces.append((k * n + i, k * n + j, (k + 1) * n + j, (k + 1) * n + i))
    first = len(points)
    for z, turn in ((-width / 2, -twist / 2), (width / 2, twist / 2)):
        points += [(hole * math.cos(a + turn), hole * math.sin(a + turn), z) for _, a in line]
    top, low, high = rings * n, first, first + n
    for i in range(n):
        j = (i + 1) % n
        faces.append((j, i, low + i, low + j))
        faces.append((top + i, top + j, high + j, high + i))
        faces.append((low + j, low + i, high + i, high + j))
    return points, faces


@r3d.command("gear.add", label="Gear", menu="Add/Mesh")
def add(
    app,
    teeth: int = r3d.Num(20, min=5, max=400),
    module: float = r3d.Num(0.1, min=0.0001),
    width: float = r3d.Num(0.2, min=0.0001),
    hole: float = r3d.Num(0.3, min=0.01, max=0.95),
    pressure_angle: float = r3d.Num(math.radians(20), min=math.radians(10), max=math.radians(35), unit="angle"),
    helix: float = r3d.Num(0.0, min=math.radians(-45), max=math.radians(45), unit="angle"),
    location: r3d.Vec3 = (0, 0, 0),
    name: str = "Gear",
):
    """Add a gear with involute teeth.

    module: size of the teeth; the pitch circle is this wide times the number of teeth
    hole: radius of the hole, as a part of the circle between the teeth
    pressure_angle: slope of the flanks; both gears of a pair have the same
    helix: teeth run round the axis at this angle
    """
    root = teeth * module / 2 - 1.25 * module
    twist = math.tan(helix) * width / (teeth * module / 2)
    points, faces = build(teeth, module, width, hole * root, pressure_angle, twist)
    taken = set(app.objects)
    free = name if name not in taken else next(f"{name}.{i:03}" for i in range(1, 10000) if f"{name}.{i:03}" not in taken)
    app.mesh_write(free, points, faces, location=location)
    # the second gear reads them; they stand under Custom Properties
    about = {"teeth": teeth, "module": module, "width": width, "pressure_angle": pressure_angle, "helix": helix}
    app.set({r3d.path("objects", free, "props", k): v for k, v in about.items()})
    return {"object": free, "pitch_radius": teeth * module / 2, "faces": len(faces)}


def gear(app):
    """What `add` wrote about the active object, or nothing."""
    about = app[r3d.path("objects", app.active, "props")] if app.active else {}
    return about if {"teeth", "module", "width", "pressure_angle", "helix"} <= set(about) else None


@r3d.command("gear.mate", label="Gear That Runs With It", menu="Add/Mesh", needs="mesh")
def mate(app, teeth: int = r3d.Num(12, min=5, max=400)):
    """Put a second gear beside the active one, with its teeth in the gaps, and drive it by the first."""
    first, about = app.active, gear(app)
    if not about:
        raise ValueError(f"'{first}' is not a gear of this add-on; make one with Add, Mesh, Gear")
    ratio = about["teeth"] / teeth
    x, y, z = app[r3d.path("objects", first, "location")]
    apart = (teeth + about["teeth"]) * about["module"] / 2
    made = add(app, teeth, about["module"], about["width"], pressure_angle=about["pressure_angle"], helix=-about["helix"], location=(x + apart, y, z), name=f"{first} Mate")["object"]
    # a gap has to look at the tooth of the first
    start = math.pi - math.pi / teeth
    turn = [r3d.path("objects", n, "rotation_euler", 2) for n in (made, first)]
    app.driver.add(path=turn[0], expression=f"{start} - a * {ratio}", vars=[{"name": "a", "path": turn[1]}])
    return {"object": made, "ratio": ratio}


@r3d.panel("Gear")
def panel(app, ui):
    ui.fields("gear.add", "Add Gear")
    if gear(app):
        with ui.box("Second Gear"):
            ui.label(f"Runs with {app.active}")
            ui.fields("gear.mate", "Add")
