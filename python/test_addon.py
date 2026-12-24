"""python -X utf8 python/test_addon.py  (needs neither the program nor NumPy)"""
import enum, importlib.util, json, math, os, sys, tempfile, unittest
from typing import List, Literal, Optional

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True
import r3d
from r3d import addon


def example(name):
    s = importlib.util.spec_from_file_location(name, os.path.join(HERE, "addons", name + ".py"))
    m = importlib.util.module_from_spec(s)
    addon._now = made = addon._Module()
    try:
        s.loader.exec_module(m)
    finally:
        addon._now = None
    return m, made


class Side(enum.Enum):
    LEFT = 1
    RIGHT = 2


class Commands(unittest.TestCase):
    def make(self, fn, id="my.thing", **k):
        addon._now = made = addon._Module()
        try:
            r3d.command(id, **k)(fn)
        finally:
            addon._now = None
        return made.commands[id]

    def test_parameters_describe_themselves(self):
        def f(app, what: r3d.Object, teeth: int = r3d.Num(12, min=3, max=200), size=0.5, on=True, kind: Literal["a", "b"] = "b", side: Side = Side.LEFT, at: r3d.Vec3 = (0, 0, 1), paint: r3d.Color = (1, 0, 0), names: List[str] = [], text: Optional[str] = None, turn=(1.0, 2.0)):
            """Make a thing.
            In two lines.

            Args:
                what (str): the thing
                teeth: how many
            """

        fn, spec, e = self.make(f, label="Thing", menu="/Add/Mesh/", keys="object:Shift+G", needs="active")
        p = e["schema"]["properties"]
        self.assertEqual((e["label"], e["doc"], e["menu"], e["keys"], e["needs"], e["limit"]), ("Thing", "Make a thing. In two lines.", "Add/Mesh", ["object:Shift+G"], ["active"], 60))
        self.assertEqual(e["schema"]["required"], ["what"])
        self.assertEqual(p["what"], {"type": "string", "format": "objects", "description": "the thing"})
        self.assertEqual(p["teeth"], {"type": "integer", "minimum": 3, "maximum": 200, "description": "how many", "default": 12})
        self.assertEqual((p["size"]["type"], p["on"]["type"], p["kind"]["enum"], p["side"]), ("number", "boolean", ["a", "b"], {"type": "string", "enum": ["left", "right"], "default": "left"}))
        self.assertEqual((p["at"]["maxItems"], p["at"]["default"], p["paint"]["format"], p["names"]["items"], p["text"], p["turn"]["maxItems"]), (3, [0, 0, 1], "color", {"type": "string"}, {"type": "string"}, 2))
        json.dumps(e)
        a = addon.arguments("my.thing", spec, {"what": "Cube", "side": "right", "teeth": 20.0})
        self.assertEqual((a["what"], a["side"], a["teeth"], type(a["teeth"]), a["at"], a["text"]), ("Cube", Side.RIGHT, 20, int, (0, 0, 1), None))
        for bad, why in (({}, "needs 'what'"), ({"what": 3}, "is not a text"), ({"what": "", "teeth": 2}, "teeth: 2 is not at least 3"), ({"what": "", "teeth": 2.5}, "not a whole number"), ({"what": "", "kind": "c"}, "'c' is not one of a, b"), ({"what": "", "at": [1, 2]}, "not a list of 3 numbers"), ({"what": "", "on": 1}, "not true or false"), ({"what": "", "size": True}, "is not a number")):
            with self.assertRaisesRegex(ValueError, why):
                addon.arguments("my.thing", spec, bad)

    def test_other_functions_can_call_a_command(self):
        def f(app, a: int = r3d.Num(2, min=1), *, b=r3d.Num(0.5, max=1)):
            return a * b

        self.make(f)
        self.assertEqual(f(None), 1.0)
        p = self.make(f, id="my.other")[2]["schema"]["properties"]
        self.assertEqual((p["a"]["minimum"], p["b"]["maximum"]), (1, 1))

    def test_mistakes_say_where_they_are(self):
        def good(app):
            pass

        def no_app():
            pass

        def no_type(app, x):
            pass

        def rest(app, *x):
            pass

        for fn, k, why in (
            (good, {"id": "gear"}, "called like 'my.gear'"),
            (good, {"keys": ["Shift-G"]}, "is no shortcut"),
            (good, {"keys": ["kitchen:G"]}, "is no shortcut"),
            (good, {"needs": "coffee"}, "means nothing"),
            (no_app, {}, "first argument"),
            (no_type, {}, "'x' needs a type"),
            (rest, {}, "name each one"),
        ):
            with self.assertRaisesRegex(addon.AddonError, why) as e:
                self.make(fn, **k)
            self.assertEqual(e.exception.line, fn.__code__.co_firstlineno)
        for k in ("object:Shift+G", "Ctrl+Alt+F5", "edit:.", "Ctrl+Numpad7", "edit::", "node:Shift+A"):
            if k != "edit::":
                self.make(good, keys=[k])

    def test_run_by_hand_nothing_is_registered(self):
        @r3d.command("my.id")
        def f(app):
            return 7

        self.assertEqual(f(None), 7)

    def test_panels(self):
        ui = r3d.Panel()
        ui.label("a")
        with ui.row():
            ui.button("object.delete", "Gone", objects=["Cube"])
            with ui.box("More"):
                ui.props("scene/render", "width", "height")
        ui.fields("my.thing", size=2)
        ui.separator()
        self.assertEqual(
            ui.items,
            [
                {"label": "a"},
                {"row": [{"button": "object.delete", "text": "Gone", "params": {"objects": ["Cube"]}}, {"box": [{"prop": "scene/render/width", "text": None}, {"prop": "scene/render/height", "text": None}], "text": "More"}], "text": None},
                {"fields": "my.thing", "text": None, "params": {"size": 2}},
                {"line": True},
            ],
        )


class Arrays(unittest.TestCase):
    def test_files_of_numpy_without_numpy(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "a.npy")
            r3d._put(p, [[1, 2, 3], [4, 5, 6.5]], "f4")
            with open(p, "rb") as f:
                b = f.read()
            n = int.from_bytes(b[8:10], "little")
            self.assertEqual((b[:8], (10 + n) % 64, b[10 + n - 1 : 10 + n], len(b) - 10 - n), (b"\x93NUMPY\x01\x00", 0, b"\n", 24))
            kept = sys.modules.get("numpy")
            sys.modules["numpy"] = None
            try:
                self.assertEqual(r3d._get(p), [[1, 2, 3], [4, 5, 6.5]])
                r3d._put(p, [3, 4])
                self.assertEqual(r3d._get(p), [3, 4])
            finally:
                del sys.modules["numpy"]
                if kept:
                    sys.modules["numpy"] = kept


class Examples(unittest.TestCase):
    def test_all_can_be_read(self):
        for f in os.listdir(os.path.join(HERE, "addons")):
            if f.endswith(".py"):
                m, made = example(f[:-3])
                self.assertTrue(m.__doc__ and made.commands and made.panels, f)
                json.dumps([c[2] for c in made.commands.values()])

    def test_gears_have_teeth_of_the_right_width(self):
        gear, _ = example("gear")
        for z in (5, 12, 20, 60):
            m, a = 0.1, math.radians(20)
            line = gear.outline(z, m, a)
            pitch = z * m / 2
            self.assertAlmostEqual(max(r for r, _ in line), pitch + m)
            self.assertAlmostEqual(min(r for r, _ in line), pitch - 1.25 * m)
            self.assertTrue(all(b > a for (_, a), (_, b) in zip(line, line[1:]) if b != a), "it goes round once")
            # on the pitch circle a tooth is as wide as a gap
            tooth = line[: len(line) // z]
            up = next((a, b) for a, b in zip(tooth, tooth[1:]) if a[0] <= pitch <= b[0])
            t = (pitch - up[0][0]) / (up[1][0] - up[0][0])
            self.assertAlmostEqual(up[0][1] + t * (up[1][1] - up[0][1]), -math.pi / (2 * z), delta=0.02 / z)
        points, faces = gear.build(12, 0.1, 0.2, 0.2, math.radians(20), 0.3)
        edges = {}
        for f in faces:
            for a, b in zip(f, f[1:] + f[:1]):
                edges[a, b] = edges.get((a, b), 0) + 1
        self.assertTrue(all(n == 1 and edges.get((b, a)) == 1 for (a, b), n in edges.items()), "closed, all faces look outwards")
        self.assertEqual({i for f in faces for i in f}, set(range(len(points))))

    def test_names(self):
        f = example("rename_many")[0].renamed
        self.assertEqual(f(["a.b", "axb"], "a.b", "c", False, "", "", False, 1, 3), ["c", "axb"])
        self.assertEqual(f(["a.b", "axb"], r"(a).b", r"\1!", True, "<", ">", False, 1, 3), ["<a!>", "<a!>"])
        self.assertEqual(f(["x", "y"], "", "", False, "", "", True, 9, 2), ["x 09", "y 10"])

    def test_points_lie_on_the_surface(self):
        s = example("scatter")[0]
        square = {"positions": [[0, 0, 1], [2, 0, 1], [2, 1, 1], [0, 1, 1]], "faces": [0, 1, 2, 3], "face_offsets": [0, 4]}
        l = list(s.spread(square, 500, 1))
        self.assertTrue(all(0 <= p[0] <= 2 and 0 <= p[1] <= 1 and abs(p[2] - 1) < 1e-6 and n == [0, 0, 1] for p, n, _ in l))
        self.assertAlmostEqual(sum(p[0] for p, _, _ in l) / 500, 1, delta=0.1)
        for n in ((0, 0, 1), (1, 0, 0), (0, -1, 0), (0.6, 0, -0.8), (0.48, 0.64, 0.6)):
            x, y, z = s.angles(n, 0.7)
            # Rz * Ry * Rx on (0, 0, 1)
            v = [math.sin(z) * math.sin(x) + math.cos(z) * math.sin(y) * math.cos(x), -math.cos(z) * math.sin(x) + math.sin(z) * math.sin(y) * math.cos(x), math.cos(y) * math.cos(x)]
            for a, b in zip(v, n):
                self.assertAlmostEqual(a, b, places=6)


if __name__ == "__main__":
    unittest.main()
