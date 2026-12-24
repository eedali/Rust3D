"""Drive Rust3D from Python, without a window or in the one that is open.

    import r3d
    app = r3d.App()                       # a session of its own; r3d.App(window=True) joins the open window
    app.object.add_mesh(kind="torus", name="Ring")
    app["objects/Ring/location"] = [0, 0, 1]
    app.keyframe("objects/Ring/rotation_euler/2", {1: 0, 60: 6.28})
    app.mesh_write("Grid", positions, faces)   # numpy arrays or lists, any size
    app.still("ring.png")

Every command is a method: `app.mesh.bevel(offset=0.1)` runs `mesh.bevel`. Find them with app.find("bevel") and read
their parameters with app.help("mesh.bevel"). Needs nothing but Python; numpy only for large arrays.

Files that run inside the program and give it new commands and panels are add-ons, see r3d.addon.
"""
import array, ast, json, os, shutil, subprocess, tempfile

from .addon import Collection, Color, Image, Material, Num, Object, Panel, Vec2, Vec3, command, on, panel

__all__ = ["App", "R3dError", "command", "panel", "on", "Num", "Panel", "Object", "Material", "Collection", "Image", "Color", "Vec2", "Vec3"]


def path(*parts):
    """Path of a property: `r3d.path("objects", name, "location")`. A name may have anything in it, also a `/`."""
    return "/".join(str(p).replace("%", "%25").replace("/", "%2F") for p in parts)


class R3dError(RuntimeError):
    """What the program said went wrong."""


def _program():
    if os.environ.get("R3D"):
        return os.environ["R3D"]
    here = os.path.dirname(os.path.abspath(__file__))
    name = "r3d.exe" if os.name == "nt" else "r3d"
    for sub in ("", "../..", "../../target/release", "../../target/fast"):
        p = os.path.normpath(os.path.join(here, sub, name))
        if os.path.isfile(p):
            return p
    return shutil.which("r3d") or name


def _rows(a):
    """Numbers in a row, and how many belong together, of a list or a list of lists."""
    a = list(a)
    if a and hasattr(a[0], "__len__"):
        return [x for r in a for x in r], (len(a), len(a[0]))
    return a, (len(a),)


def _put(path, a, kind=None):
    """Write a .npy file. Lists do not need NumPy for it. kind: f4 or u4."""
    if hasattr(a, "dtype"):
        import numpy as np

        a = np.ascontiguousarray(a, kind)
        np.save(path, a.astype(np.float32) if a.dtype == np.float64 else a)
        return path
    l, shape = _rows(a)
    kind = kind or ("i4" if all(isinstance(x, int) for x in l) else "f4")
    head = repr({"descr": "<" + kind, "fortran_order": False, "shape": shape})
    head = head.ljust((len(head) + 11 + 63) // 64 * 64 - 11) + "\n"
    with open(path, "wb") as f:
        f.write(b"\x93NUMPY\x01\x00" + len(head).to_bytes(2, "little") + head.encode())
        f.write(array.array({"f4": "f", "u4": "I", "i4": "i"}[kind], l).tobytes())
    return path


def _get(path):
    """Read a .npy file: an array, or lists where there is no NumPy."""
    try:
        import numpy as np
    except ImportError:
        with open(path, "rb") as f:
            f.seek(8)
            h = ast.literal_eval(f.read(int.from_bytes(f.read(2), "little")).decode())
            codes = {"f4": "f", "f8": "d", "u4": "I", "i4": "i", "u2": "H", "i2": "h", "u1": "B", "i1": "b", "b1": "B"}
            l = array.array(codes[h["descr"][1:]], f.read()).tolist()
        s = h["shape"]
        return [l[i : i + s[1]] for i in range(0, len(l), s[1])] if len(s) > 1 else l
    return np.load(path)


class _Group:
    """The commands of one category."""

    def __init__(self, app, name):
        self._app, self._name = app, name

    def __getattr__(self, name):
        if name.startswith("_"):
            raise AttributeError(name)
        full = self._name + "." + name
        return lambda **params: self._app.run(full, **params)


class App:
    def __init__(self, open=None, window=False, program=None):
        cmd = [program or _program(), "mcp"] + (["--bridge"] if window is True else ["--bridge", str(window)] if window else [])
        self._p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8")
        self._n = 0
        self._ask("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "python", "version": "1"}})
        if open:
            self.open(open)

    # ---- the connection
    def _ask(self, method, params):
        self._n += 1
        self._p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self._n, "method": method, "params": params}) + "\n")
        self._p.stdin.flush()
        line = self._p.stdout.readline()
        if not line:
            raise R3dError("the program has ended")
        a = json.loads(line)
        if "error" in a:
            raise R3dError(a["error"]["message"])
        return a["result"]

    def tool(self, name, **args):
        """One of the agent tools: scene_query, viewport_image, node_graph_edit, script_run ..."""
        r = self._ask("tools/call", {"name": name, "arguments": args})
        text = "".join(c.get("text", "") for c in r["content"])
        if r.get("isError"):
            raise R3dError(text)
        try:
            return json.loads(text)
        except ValueError:
            return text

    def close(self):
        self._p.stdin.close()
        self._p.wait(10)
        self._p.stdout.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    # ---- commands
    def run(self, id, **params):
        """Run a command by its id."""
        return self._ask("run", {"id": id, "params": params})

    def __getattr__(self, name):
        if name.startswith("_"):
            raise AttributeError(name)
        return _Group(self, name)

    def batch(self, *steps):
        """Several (id, params) as one undo step; all or nothing. "$0" in params is the result of the first."""
        return self.tool("command_batch", commands=[{"id": i, "params": p} for i, p in steps])

    def find(self, words=""):
        return self.tool("command_list", query=words)

    def help(self, id):
        return self.tool("command_describe", ids=[id])

    def script(self, text):
        return self.tool("script_run", script=text)

    # ---- what is chosen, and when
    @property
    def active(self):
        """Name of the active object, or None."""
        return self.run("app.info")["active"]

    @property
    def selected(self):
        """Names of the selected objects."""
        return [o["name"] for o in self.run("scene.query", selected=True)["objects"]]

    @property
    def objects(self):
        """Names of all objects of the scene."""
        return [o["name"] for o in self.run("scene.query")["objects"]]

    @property
    def frame(self):
        return self.run("app.info")["frame"]

    # ---- properties
    def __getitem__(self, path):
        v = self.tool("property_get", paths=[path])[path]
        if isinstance(v, dict) and list(v) == ["error"]:
            raise KeyError(v["error"])
        return v

    def __setitem__(self, path, value):
        self.set({path: value})

    def set(self, values):
        """Many properties as one undo step: {path: value}."""
        return self.tool("property_set", values=values)

    def describe(self, path):
        return self.tool("property_describe", path=path)

    def keyframe(self, path, keys, interpolation=None):
        """keys: {frame: value}, or a list of frames to key what is there now."""
        items = keys.items() if isinstance(keys, dict) else ((f, None) for f in keys)
        l = []
        for f, v in items:
            k = {"path": path, "frame": f}
            if v is not None:
                k["value"] = v
            if interpolation:
                k["interpolation"] = interpolation
            l.append(k)
        return self.tool("keyframe", keys=l)

    # ---- meshes
    def mesh_write(self, name, positions, faces=None, *, face_offsets=None, edges=None, attributes=None, smooth=False, location=(0, 0, 0)):
        """positions: n x 3. faces: n x 3, n x 4, a list of lists, or all corners in a row with face_offsets.
        attributes: {name: (domain, array)}, domain vertex, edge, face or corner."""
        if faces is not None and face_offsets is None and not hasattr(faces, "dtype") and len({len(f) for f in faces}) > 1:
            face_offsets = [0]
            for f in faces:
                face_offsets.append(face_offsets[-1] + len(f))
            faces = [v for f in faces for v in f]
        with tempfile.TemporaryDirectory(prefix="r3d-") as d:
            def put(n, a, kind=None):
                return _put(os.path.join(d, n + ".npy"), a, kind)

            q = {"object": name, "positions": put("positions", positions, "f4"), "smooth": smooth, "location": list(location)}
            if faces is not None:
                q["faces"] = put("faces", faces, "u4")
            if face_offsets is not None:
                q["face_offsets"] = put("face_offsets", face_offsets, "u4")
            if edges is not None:
                q["edges"] = put("edges", edges, "u4")
            q["attributes"] = {k: {"domain": v[0], "file": put(f"attr{i}", v[1])} for i, (k, v) in enumerate((attributes or {}).items())}
            return self.run("mesh.from_arrays", **q)

    def mesh_read(self, name, evaluated=False, world=False):
        """evaluated: after its modifiers; world: points where they are in the scene, not in the object. Returns {positions, faces (all corners in a row), face_offsets, edges, and every attribute} as numpy arrays (lists
        where numpy is not installed)."""
        with tempfile.TemporaryDirectory(prefix="r3d-") as d:
            return {k: _get(p) for k, p in self.run("mesh.to_arrays", object=name, folder=d, evaluated=evaluated, world=world).items()}

    # ---- files and pictures
    def open(self, path):
        return self.run("file.open", path=os.path.abspath(path))

    def save(self, path=None):
        return self.run("file.save", **({"path": os.path.abspath(path)} if path else {}))

    def load(self, path):
        """Import a file of another program."""
        return self.tool("file", action="import", path=os.path.abspath(path))

    def export(self, path):
        return self.tool("file", action="export", path=os.path.abspath(path))

    def still(self, path, **settings):
        """Render one frame in final quality. settings: frame, width, height, samples ..."""
        return self.run("render.still", path=os.path.abspath(path), **settings)

    def undo(self, steps=1):
        return self.tool("undo", steps=steps)
