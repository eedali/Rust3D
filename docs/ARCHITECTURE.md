# Architecture

Rust3D is one program (`apps/r3d`) made of small crates. Everything a person can do in the window is a **command**; menus,
shortcuts, the command line, Python and MCP agents call the same entries.

| Crate | Holds |
|---|---|
| `r3d-core` | the document (datablocks in arenas), property paths, commands, undo, `.r3d` files |
| `r3d-geom` | triangles, normals, edge tables, primitives, modifiers, mesh editing, UV |
| `r3d-anim` | F-curves, drivers, NLA, armatures, constraints, simulation |
| `r3d-nodes` | node definitions; graph editing; shader graphs to WGSL; the same textures on the CPU; fields |
| `r3d-geonodes` | geometry nodes: the `nodes` modifier, node tools, the library of ready groups |
| `r3d-sim` | physics: rigid bodies, cloth, soft bodies, particles, hair, smoke, fire, liquid, ocean, dynamic paint |
| `r3d-eval` | the scene at one instant: animation, modifiers, instances, parents, constraints; cached |
| `r3d-gpu` | the device and small helpers |
| `r3d-render` | path tracer, denoising, film response, picture files, render jobs, viewport drawing |
| `r3d-paint` `r3d-2d` `r3d-comp` `r3d-io` | sculpting, painting and baking; drawings, text, vectors; compositor and video; foreign files |
| `r3d-track` | points followed through films, the camera that took them, stabilising |
| `r3d-video` | film files, through the system |
| `r3d-mcp` `r3d-ui` | tools for agents; the window |
| `r3d-addon` | add-ons: Python files that bring commands, panels and handlers of events |

## The document
- `Document` = arenas of datablocks (`objects`, `meshes`, `materials`, ...). `Id<T>` is a slot that is never reused.
  Cloning a document is cheap (everything is behind `Arc`, arrays are `Buf<T>` = shared until written). Undo keeps whole
  documents; the evaluator and the renderer compare array addresses to see what changed. So: **write only what changes**
  (`get_mut` and `make_mut` make a private copy and a new stamp).
- `Mesh`: `positions`, `edges`, `face_offsets`, `corner_verts`, `corner_edges` and named attributes per vertex, edge, face
  or corner (`attr::*` lists the names with a meaning: UV, material index, sharp, seam, crease, selection, hiding, groups).
  `Mesh::check()` must hold after every operation. Selection lives in `.select_vert`, `.select_edge`, `.select_face`
  (u8 arrays; missing = nothing selected), hiding in `.hide_*`.
- Property paths: `objects/Cube/location/0`, `materials/Steel/nodes/Metal/inputs/Roughness`, `scene/render/samples`.
  `#[derive(Reflect)]` gives a struct its paths, units, limits and texts. New user-facing data must be reachable by path,
  because panels, F-curves, drivers and agents only know paths.
- Things with free parameters (modifiers, constraints, nodes) are described by a `Def` (`defs.rs`): id, label, category,
  properties, sockets. Parameters are a `PropMap`; read them through the definition, so missing ones take their default.

## Commands
```rust
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Bevel {
	/// Width of the new faces
	offset: f32,
	/// Number of rows
	segments: u32,
}
pub fn register(r: &mut Registry) {
	r.add("mesh.bevel", "Bevel", "Cuts the selected edges and rounds them", |s: &mut Session, p: Bevel| { ... Ok(()) })
		.keys(&["edit:Ctrl+B"]).menu("Mesh/Edge").drag(Drag::Length("offset")).wheel("segments").poll(in_edit_mode);
}
```
- A crate exposes `pub fn register(r: &mut Registry)`; `apps/r3d` calls them all.
- Field comments become the documentation agents read. Every parameter has a sensible default. Return what the caller
  will want to know (names of new objects, counts) as something serialisable.
- Commands are functions of (document, parameters): the viewport runs them again from the same start while the mouse
  moves (`drag`, `wheel`), so they must be fast and must not keep state.
- What takes seconds is marked `.slow()`: the window runs it on a copy of the document beside itself and shows a box with a
  Stop button. Such a command calls `progress::tell(share)` now and then and ends when that returns false.
- Edit mode works on the active object (`Session::mode == Mode::Edit`, `Session::active_mesh()`), on the elements selected
  in the mesh attributes. Commands called by agents take the same route.
- Errors are sentences that say what to do: `anyhow!("select at least two edges")`.
- Shortcuts are the ones people know from other 3D programs. Prefix with the mode when it is not global: `edit:E`, `pose:Alt+R`, `sculpt:F`.

## Add-ons
- `python/r3d/addon.py` is what an add-on writes against (`@r3d.command`, `@r3d.panel`, `@r3d.on`), `python/r3d/_host.py` the
  process they run in, `python/addons/` the ones that come with the program. `r3d-addon` finds, starts and asks them.
- One Python process per program, started when something needs it; lines of JSON over its input and output. What an add-on
  asks for (`app.object.add_mesh(...)`) comes back through the same pipe and is answered by `r3d_mcp::answer` on the session
  its command runs in, so it is a part of that command: one undo step, taken back when it fails.
- A session has the commands of the program and those of the add-ons that run: `Registry::with_addons` makes a new registry
  that shares the former. `Session::reg` is exchanged when the list changes; whoever keeps something made from the commands
  compares `Registry::stamp`. `Command::addon` names where one came from; an id of the program cannot be taken.
- What an add-on brings is kept under the SHA-256 of its files (`addons-known.json`), so its commands are there without
  Python. Nothing of an add-on is read before it is switched on; those beside a project run only after `addon.allow`, which is
  remembered for these files and no others (`addons.json`). Agents cannot give that consent (`Session::agent`).
- The window never waits for Python: commands of add-ons, requests of agents and scripts that name one run on a copy
  (`Cx::beside`), panels are asked for on a thread and drawn from the list they returned last. Stop first asks Python to
  give up, then ends the process; the next call starts a new one.

## Evaluation
`Evaluator::scene(doc, options)` gives instances, lights and the camera at a time. Modifiers are functions
`Geometry -> Geometry` registered with `r3d_geom::modifier::register(def, f)`; a modifier must not read anything but its
context (`ModCtx`), or caching breaks. Constraints: `r3d_eval::register_constraint`. Armature poses:
`r3d_eval::register_pose`. Curves, text, drawings to meshes: `r3d_eval::register_converter`.

## Shaders
A node = `Def` + a function that writes WGSL (`crates/r3d-nodes/src/shader/nodes.rs`, `finish.rs`; library functions in
`lib.wgsl`, taken in only when used). Values are literals in final renders and parameters in the viewport.

## Geometry nodes
A node = `Def` + a function `(&mut Run, &Node) -> Result<()>` (`crates/r3d-geonodes/src/nodes`). A `Field` is a value per
element that is worked out only where a node asks for it, column by column in parallel; `Geo` holds mesh, curves, points,
volume and instances, all shared until written. The modifier hands `r3d_eval::register_watch` a number that changes with
everything the graph reads, so an edit is noticed and a moved node is not.

## Simulation
What an object is to the simulations (rigid body, joint, collision, force, flow, brush) stands in `Object.physics`, a list like
the modifiers with `DefKind::Physics`; what makes geometry (cloth, soft body, particles, hair, fluid, ocean, dynamic paint) is a
modifier of the category `physics`. A kind of simulation is an `engine::Kind` with a `Solver` that steps from one frame to the
next; the engine works frames out on one thread with its own pool, keeps them within a limit, and forgets them when the sum of all
that they were made from changes. `Evaluator::at(doc, time)` is the only way to the state of a frame, so a picture taken
alone and a film agree; `patience` says how long to wait for it (0 = until it is there, the window gives up sooner and shows the
last one). Solvers must give the same bits with any number of threads: sum in a fixed order, never in the order of arrival.

## Rendering
One acceleration structure per shutter moment; every sample has its own time, light path and lens point. Things that move
together share one bottom structure. `kernel.wgsl` is preprocessed: a feature a scene does not use is not in the kernel.

## The window
What is in the scene stands on the left, what is chosen on the right, the work between them. It has its own look and its own
arrangement; only the shortcuts are the usual ones.
- `title.rs` is the bar at the top (mark with the main menu, file and scene, undo, workspaces, search, Render, buttons of the
  window) and the line at the bottom. The window draws its own frame; `Prefs::system_title` gives the one of the system back.
  `start.rs` is the page a new window begins with, `logo.rs` the mark as outlines, also for the icons
  (`apps/r3d/icon.ico` is written by a test there, `apps/r3d/build.rs` puts it into the program).
- `dock.rs` arranges the editors. One that is alone in its place has no tab: its first line carries the name, which is a menu
  (show something else, divide, close). Workspaces keep their old names in files and commands; `dock::look` is what is shown.
- `carry.rs` moves editors: a name, a tab, the ⋮ of a view and the strip of a floating window are all handles, and what letting
  go would do is drawn before it happens. egui_dock's own dragging is off, it knows only tabs. An editor in a window remembers
  where it was by its neighbours (`Spot`). Every editor must draw `pane_title` or `pane_dots`, or it could never be moved again
  (a test looks after that).
- Colours, corners and fonts come from `theme.rs`, never from numbers in an editor. Mint is for what is chosen, active or the
  one thing to press; colours of axes, keys and kinds of data are the only others.
- `widgets.rs` has every part that is used twice: `bar` (first line of an editor), `foot` (line at its lower edge), `pill`
  (buttons that float in a view), `card`, `segments` (exactly one of a few), `check` (switch), `combo`, `menu` and `drop_on`
  (settings that stay open until a click outside), `tip` (name, key, what it is good for). Use them instead of egui's own.
- Icons are drawn at 15 points in fields of 26. Every button that is only an icon has a `tip`. A view keeps its corners: what
  to do at the top left, where one looks from at the top right, numbers and how it is drawn at the bottom, tools in the
  middle of the lower edge. What does not fit goes behind ⋯ and never lies over something else.
- `r3d picture` makes a picture of all this without opening a window; look at it in both languages and at 1100x700.

## House rules
- No code from GPL programs, not even for reading along. Algorithms from papers and permissive libraries (MIT, Apache-2.0,
  BSD, Zlib) only. Note the paper in a comment, and what a licence asks to be named in `NOTICE`.
- *The reference* in comments and tests is the studio whose `.blend` files are read and written here. How it behaves was learned by
  running it and measuring from outside (`tools/README.md`), never from its sources.
- Tabs, long lines are fine, few and short comments that say why, English everywhere in the repository. Texts for people
  go through `tr()` in the interface; every other language is a table in `r3d-ui/lang` (the head has the terms to keep to).
  The Turkish one has every text, the others may lag behind: what they lack is shown in English, `tools/languages.py` lists it.
  Sentences with values are templates: `trf("{} of {} vertices", ..)`; errors are translated where they are shown,
  `message()`; a word that means something else in one place has a line for it, `tr_in()`; names of nodes and sockets stay
  English, `node()`. `cargo test -p r3d texts` lists what has no translation and what was drawn without asking for one.
- Tests next to the code, each crate's suite under a minute. Numeric code gets a test against something known.
- `cargo clippy` clean (`cargo clippy --profile fast --workspace --all-targets`). No new dependency without a permissive licence; put versions into the workspace manifest.
- Build with `--profile fast` for anything that computes.

## Decisions worth knowing
- wgpu with hardware ray queries was fast enough; a renderer written against Vulkan directly was not needed.
- One top level structure per moment of the shutter gives true motion blur; every sample has its own time.
- Realtime view and final picture are one renderer. There is no second set of materials for a rasteriser to keep in step.
- Booleans use the Rust port of the Manifold library; most of the rest of `r3d-geom` is written here from papers.
- Films go through Media Foundation on Windows and AVFoundation on macOS, so no FFmpeg has to be installed there. On Linux the
  program `ffmpeg` runs beside this one; nothing of it is linked or shipped. On macOS `ffmpeg` reads what AVFoundation
  refuses, if it is installed.
- A `.blend` file is written with copies of the blocks in `r3d-io/data/blend_base.blend`, a file of the reference with one of
  everything (`tools/blend_base.py` makes it). So settings nobody here knows about keep the value a new block has there.
