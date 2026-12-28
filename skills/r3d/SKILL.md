---
name: r3d
description: Drive Rust3D, the 3D and 2D studio in this repository, from an agent. Model, texture, light, rig, animate, draw, composite and render through MCP tools, the r3d command line or Python. Use when the user wants a 3D or 2D scene, a render, a film, a mesh, a material or an animation made or changed with Rust3D or when a .r3d file is involved.
---

# Rust3D for agents

Everything the window can do is a **command** (`object.move`, `mesh.bevel`, `render.start`) or a **property path**
(`objects/Cube/location`). Menus, shortcuts, the command line, Python and MCP all use the same ones, so nothing is out
of reach. Every call is one undo step; a call that fails changes nothing.

## Three ways in

| Way | When | How |
|---|---|---|
| MCP | default for an agent | `.mcp.json` in the repository: `rust3d` works without a window, `rust3d-window` joins the open window so that the user watches |
| Command line | one-off jobs, batch renders | `r3d run <command> '<json>' --open a.r3d --save b.r3d`, `r3d render a.r3d --frames 1-250` |
| Python | computed geometry, NumPy data, long scripts | `import r3d; app = r3d.App()` (or `App(window=True)`), folder `python/` |

`r3d` is `r3d.exe` of a release, or `target/release/r3d.exe` after a build; without `.exe` on Linux and macOS. `r3d commands <words>` searches the commands without starting a session.

## How to work

1. **Look first.** `scene_query` lists objects, sizes, materials, camera and frames. `viewport_image` shows them.
2. **Find, never guess.** `command_list {"query": "bevel"}`, then `command_describe {"ids": ["mesh.bevel"]}`. For values,
   `property_describe {"path": "objects/Cube"}` gives names, units and limits.
3. **Do it in batches.** `command_batch` runs many commands as one undo step and takes them all back if one fails.
   `"$0"` in a later command is the result of the first one.
4. **Look again** with `viewport_image` (fast, any angle) after every step that changes the shape or the look, and use
   `render_still` for the final camera. Do not report a picture you have not looked at.
5. **Save** with `file {"action": "save", "path": "D:/x/scene.r3d"}`.

Errors say what is wrong and what would be right. Read them; do not repeat the same call.

## Paths

```
objects/<name>/location              objects/<name>/modifiers/<name>/levels
materials/<name>/nodes/<node>/inputs/Roughness      lights/<name>/power
scene/render/samples                 scene/camera        worlds/<name>/top
```

- Datablocks are set by name: `{"objects/Cube/data": "meshes/Gear"}`; `null` clears a reference.
- Angles are radians. Lengths are in scene units (`scene/unit_scale` in metres: 1 = metre, 0.001 = millimetre).
- Z is up, front is -Y. Cameras and lights look along their own -Z.
- Colours are linear, 0 to 1 (more for light).

## Recipes

**Object with a material**

```json
{"commands": [
  {"id": "object.add_mesh", "params": {"kind": "torus", "name": "Ring"}},
  {"id": "material.assign", "params": {"material": "Gold", "objects": ["Ring"]}}
]}
```

then `node_graph_edit {"target": "materials/Gold", "set": {"Principled BSDF/Base Color": [1.0, 0.71, 0.29], "Principled BSDF/Metallic": 1, "Principled BSDF/Roughness": 0.2}}`. New nodes: `"nodes": {"n": ["tex_noise", {"Scale": 5}], "Principled BSDF": {"set": {"Roughness": "@n.Fac"}}}`.
`node.catalog {"tree": "shader", "query": "noise"}` finds nodes with their sockets (`geometry` and `compositor` too).
`defs.list {"kind": "modifier"}` lists modifiers, and with `"id": "bevel"` all settings of one; `constraint`, `physics`,
`strip`, `strip_modifier`, `brush` and `effect` work the same way.

**Ready things**: `asset.list {"search": "wood"}` finds materials, node groups and what the user kept;
`asset.add {"asset": "Materials/wood/Oak", "objects": ["Table"]}` puts them on objects or, with `location`, into the scene;
`asset.save {"item": "objects/Chair", "category": "Furniture"}` keeps one for other projects. Parts of another project:
`library.contents {"path": "D:/x/set.r3d"}`, then `library.append` (a copy) or `library.link` (follows the file). What you
change in a linked part stays when its file changes: `library.list {}` names these changes, `library.reset {"changes": ["objects/Seat/modifiers/Bevel"]}` drops them.

**Pictures as textures**: `image.open {"path": "D:/x/wall.png"}`; a film or, with `"sequence": true`, numbered pictures follow
the frame. `image.pack {}` puts them into the project file, `file.find_missing {"folder": "D:/x"}` finds moved ones.

**Movement**: `keyframe {"keys": [{"path": "objects/Ring/rotation_euler/2", "frame": 1, "value": 0}, {"path": "objects/Ring/rotation_euler/2", "frame": 60, "value": 6.283, "interpolation": "linear"}]}`

**Your own geometry**: `mesh_write` for a few thousand points. For more, `mesh.from_arrays {"object": "Coil", "positions": "p.npy", "faces": "f.npy"}` reads NumPy files; in Python `app.mesh_write("Coil", p, f)` does that by itself.

**Pictures**: `render_still {"path": "D:/x/a.png", "width": 1920, "height": 1080, "samples": 256}`. Films: set
`scene/render/output` to a name ending in `.mp4`, or give `render_job {"output": "D:/x/a.mp4"}`. `job_status` follows it.
Long rows of pictures: `r3d render film.r3d --share` in several places at once (other computers with the same folder, `--gpu all`
for all cards) shares the frames; `scene/render/share` is the same switch.

**Lines of 3D things**: `drawing.line_art {"objects": "Ring, Gear*", "hidden": true}` draws outlines, creases and
intersections as the scene camera sees them, in every frame; the width counts pixels of a picture 1080 pixels high. More
settings: `defs.list {"kind": "modifier", "id": "draw_line_art"}`.

**Sounds in the scene**: `object.add_speaker {"path": "D:/x/tick.wav", "parent": "Balance", "starts": [1, 6, 11]}` plays at
these frames from the place of the object, as the scene camera hears it; films written with `render_job` contain it.

**Things put into a film**: `track.auto` follows points through an opened film and finds the camera that took it (its lens
too, unless `lens` is given); `track.to_scene` brings that camera into the scene with the film behind it.

```json
{"commands": [
  {"id": "image.open", "params": {"path": "D:/x/street.mp4"}},
  {"id": "track.auto", "params": {"distortion": true}},
  {"id": "track.to_scene", "params": {"compose": true}}
]}
```

An error below one pixel is good; `track.info {"details": true}` tells which tracks are bad. `track.orient {"floor":
["Auto.001", "Auto.014", "Auto.020"], "between": ["Auto.001", "Auto.014"], "distance": 2.5}` sets floor and size; run
`track.to_scene` again afterwards. A single point: `track.add {"at": [0.4, 0.6], "name": "Sign"}`, then `track.follow`.
Shaky films in the edit: `strip.stabilize {"strips": ["a"]}`.

**Cutting a film**: films, music, titles and transitions are strips on channels (`scene/strips/<name>/...`).

```json
{"commands": [
  {"id": "strip.add_sound", "params": {"path": "D:/x/music.mp3", "name": "Music"}},
  {"id": "strip.mark_beats", "params": {"strip": "Music", "every": 4}},
  {"id": "strip.add_files", "params": {"paths": ["D:/x/a.mp4", "D:/x/b.mp4", "D:/x/c.png"], "channel": 2, "sound": false}},
  {"id": "strip.to_markers", "params": {"strips": ["a", "b", "c"], "markers": "beat*"}},
  {"id": "strip.transition", "params": {"strips": ["a", "b"], "kind": "cross", "length": 12}},
  {"id": "strip.add", "params": {"kind": "text", "text": "Hello", "name": "Title", "length": 48}},
  {"id": "strip.fade", "params": {"strips": ["Title", "Music"], "fade_out": 24}},
  {"id": "strip.scene_range", "params": {}}
]}
```

`strip.list` tells what lies where and what is missing, `strip.picture {"path": "D:/x/sheet.png", "frames": [1, 60, 120]}`
shows it, `render_job {"output": "D:/x/film.mp4"}` or `strip.export` writes it with its sound. Colour correction, masks
and equalizers are `strip.add_modifier`; speed ramps are `strip.retime`.

**Loops and conditions**: `script_run` with lines such as

```
for i in 0..12
  let a = i / 12 * tau
  object.add_mesh {"kind": "uv_sphere", "name": "Bead", "radius": 0.08, "location": [${cos(a)}, ${sin(a)}, 0]}
end
```

## New commands of your own: add-ons

When a job comes back, or the user wants a button for it, write an add-on: one Python file whose functions become commands
like all others (menu, F3, keys, `command_run`, undo in one step). `addon.new {"name": "my_tools"}` writes one that works into
the folder of the user, switches it on and returns its path; edit that file. A complete one:

```python
"""Posts along a line."""
import r3d

@r3d.command("fence.posts", label="Fence Posts", menu="Add/Mesh", keys=["object:Ctrl+Alt+F"])
def posts(app, count: int = r3d.Num(8, min=1, max=500), gap: float = r3d.Num(1.5, min=0.01), height: float = 1.2, paint: r3d.Material = ""):
    """Put posts in a row.

    count: how many
    gap: from one to the next
    """
    names = []
    for i in range(count):
        app.progress(i / count)
        post = app.object.add_mesh(kind="cube", name="Post", dimensions=[0.1, 0.1, height], location=[i * gap, 0, height / 2])
        names.append(post["name"])
    if paint:
        app.material.assign(material=paint, objects=names)
    return {"objects": names}

@r3d.panel("Fence")                      # a tab of the side panel; editor="properties", tab="object" is the other place
def panel(app, ui):
    ui.fields("fence.posts", "Build")

@r3d.on("save")                          # also load, frame, render_done
def saved(app, info):
    print("written", info["file"])       # Activity Log, addon.log
```

- `app` has everything `r3d.App()` has (`app.active`, `app.selected`, `app[path]`, `app.mesh_read`, `app.mesh_write`, `app.run`);
  `r3d.path("objects", name, "location")` makes a path of any name.
- Parameters need a type or a value: int, float, bool, str, `Literal`, an Enum, `r3d.Vec3`, `r3d.Color`, `r3d.Object`. `raise` with
  a sentence for what cannot work: everything is taken back.
- `addon.reload {"name": ...}` reads the file again and answers with the line of a mistake; `addon.log {}` has output and tracebacks,
  `addon.list {}` shows all. More in `python/r3d/addon.py`; examples in `python/addons/`.
- Add-ons beside a project (`addons/` next to the .r3d) wait for the user. `addon.allow` does not work for agents: ask the user to look at the file and to allow it in the Preferences.

## Looks that hold up

- Metal needs something to reflect: large soft cards (`lights`, kind Card, with `feather`) and a studio world do more
  than strong point lights.
- `finish` nodes (circular and straight grain, perlage, Geneva stripes, sunray, anglage, blued steel, ruby) carry their
  own edge rounding; no bevel geometry is needed for a hairline highlight.
- 32 to 64 samples with the denoiser are enough to judge; final pictures use 256 or more.
- Objects that move fast need motion blur: `scene/render/motion_blur` and `shutter`.

## Traps

- Two programs on the graphics card at once make both slow and every timing worthless.
- `viewport_image` with `shading: solid` ignores lights; a dark or black render is usually a missing light or world.
- Commands act on the selection unless they take a name. Give names; select only when a command asks for it.
- Edit mode is a state of the session: `mode.set {"mode": "Object"}` before working with whole objects again.
