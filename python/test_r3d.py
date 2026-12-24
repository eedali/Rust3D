"""python -X utf8 python/test_r3d.py  (needs a built r3d; R3D names another one)"""
import os, sys, tempfile, time, unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np
import r3d


class Client(unittest.TestCase):
    def setUp(self):
        self.app = r3d.App()

    def tearDown(self):
        self.app.close()

    def test_commands_and_properties(self):
        a = self.app
        a.object.add_empty(name="P", location=[1, 2, 3])
        self.assertEqual(a["objects/P/location"], [1, 2, 3])
        a["objects/P/location"] = [0, 0, 5]
        self.assertEqual(a["objects/P/location"], [0, 0, 5])
        a.undo()
        self.assertEqual(a["objects/P/location"], [1, 2, 3])
        with self.assertRaises(r3d.R3dError):
            a.object.no_such_thing()
        with self.assertRaises(KeyError):
            a["objects/Q/location"]

    def test_mesh_both_ways(self):
        a = self.app
        n = 300
        x, y = np.meshgrid(np.linspace(0, 1, n), np.linspace(0, 1, n))
        p = np.stack([x, y, np.sin(6 * x) * 0.1], -1).reshape(-1, 3).astype(np.float32)
        i = (np.arange(n - 1)[:, None] * n + np.arange(n - 1)).reshape(-1)
        f = np.stack([i, i + 1, i + n + 1, i + n], -1)
        t = time.time()
        r = a.mesh_write("Grid", p, f, attributes={"UVMap": ("corner", p[f.reshape(-1), :2]), "height": ("vertex", p[:, 2])}, smooth=True)
        self.assertEqual(r["mesh"]["faces"], (n - 1) ** 2)
        m = a.mesh_read("Grid")
        self.assertLess(time.time() - t, 3)
        np.testing.assert_array_equal(m["positions"], p)
        np.testing.assert_array_equal(m["faces"].reshape(-1, 4), f)
        np.testing.assert_array_equal(m["height"], p[:, 2])
        a.mesh_write("Mixed", [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0], [2, 0.5, 0]], [[0, 1, 2, 3], [1, 4, 2]])
        self.assertEqual(list(a.mesh_read("Mixed")["face_offsets"]), [0, 4, 7])
        with self.assertRaises(r3d.R3dError):
            a.mesh_write("Bad", [[0, 0, 0]], [[0, 1, 2]])

    def test_save_and_open(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "a.r3d")
            self.app.object.add_empty(name="Zahnrad ü")
            self.app.save(p)
            with r3d.App(p) as b:
                self.assertEqual([o["name"] for o in b.tool("scene_query")["objects"]], ["Zahnrad ü"])


if __name__ == "__main__":
    unittest.main()
