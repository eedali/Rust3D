# Tools

| Tool | What it does |
|---|---|
| `fetch_oidn.py` | downloads Open Image Denoise into `oidn/`, where programs built here find it |
| `release.py` | builds and packs a release, with `linux_packages.py` on Linux and `macos_package.py` on macOS |
| `asset_sheet.py` | pictures of the materials and node groups that come with the program |
| `fonts.py` | makes the fonts of the window from a release of Inter |
| `blend_*.py` | measures the files and the behaviour of the reference, see below |

## The reference

Rust3D reads and writes `.blend` files, and scenes from them should look and move as they did. No source code of the program they come
from was used or read for this. Its behaviour was measured from outside: the scripts run inside of it through its public Python
interface, write down what it shows, and the tests here compare with that. In comments and tests it is called *the
reference*.

`$REFERENCE` in the head of each script stands for the path of that program. Version 5.2 was measured, and 4.2 where a script
says so.

| Script | Makes |
|---|---|
| `blend_map.py`, `blend_nodes.py`, `blend_old.py`, `blend_sockets.py` | the tables in `crates/r3d-io/data`: where a file keeps which property, and which sockets a node has |
| `blend_base.py` | `crates/r3d-io/data/blend_base.blend`: one of everything, which the writer copies and changes |
| `blend_motion_test.py`, `blend_nodes_test.py`, `blend_shapes_test.py`, `blend_spaces_test.py`, `blend_comp.py`, `blend_vdb.py` | files and numbers in `crates/r3d-io/tests/data` |
| `blend_nurbs.py` | `crates/r3d-geom/tests/data/nurbs.json` |
| `blend_sample.py` with `blend_compare.py` | a file with every node there is, and what came in of it |
| `blend_values.py`, `blend_looks.py` | values of nodes and pictures of materials, side by side; `blend_looks.py` also renders files that were written here again |
| `blend_open.py` | opens a file that was written here and says how far everything in it moves from the original |
| `blend_dna.py` | prints the structs a file describes in itself |
