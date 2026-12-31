# What Rust3D can do, and what it cannot

This list is meant to be honest: what is here, what is here in a simpler form, and what is missing. "Measured" means that a
tool or a test in this repository compares numbers with those of an established renderer or studio, called *the reference*
in the sources. Speed is in [BENCH.md](BENCH.md).

Signs: **yes** works and has tests; **simpler** works, with the limits named; **no** is missing.

## Objects, scene, files

| Area | State | Notes |
|---|---|---|
| Objects, collections, parents, instances, scenes, worlds | yes | instances of collections, copies on vertices and faces (copies on vertices always take the default axes) |
| Undo | yes | whole documents that share what did not change |
| Properties by path, drivers on every number | yes | driver expressions are a small language of their own, not Python |
| Project file | yes | `.r3d` (zstd), readable JSON; automatic saves and `file.recover` |
| Asset library | yes | 120 materials and 16 ready node groups with pictures, own things in folders with categories, tags and pictures; double click or drag into the 3D view. No shelf for brushes |
| Parts of other files | yes | `library.append` copies, `library.link` follows the file and reads it again when it changed. Changes made here to a linked part last (modifiers, nodes, keys, settings one by one; the shape of a mesh as a whole), `library.list` names them and `library.reset` drops them. A linked collection is one instance; its parts are changed in place, not per instance |
| Pictures: files, tiles, numbered sequences and films as textures | yes | packed into the project or beside it, `file.find_missing` finds moved ones |
| Add-ons in Python inside the program | simpler | commands with parameters, menus, keys, panels, handlers, reload while writing; no modifiers, nodes, drawing into views or modal tools in Python |
| Languages | yes | 20, most of them machine translated; no writing from right to left; a language is one text file |
| Shortcuts and menus | simpler | the ones people know from other 3D programs, F9 changes the last operation, Q keeps favourites. Missing: a clipped region of the view, the view in four parts, walking |
| Systems | simpler | made and tested on Windows with an NVIDIA card. On Linux it builds and its tests pass on a card made of software (Mesa's lavapipe, without ray tracing hardware); a user has run the window on CachyOS with GNOME, Wayland and an RTX 5080: drawing, rendering, the denoiser, dialogs for files and sound work. Others have opened it on KDE, with Wayland (RTX 2060) and with X11 (GTX 1070). On macOS a user has built and tried it on an M1 Pro, window, ray tracing with Metal and films included; Macs with Intel were not tried. Linux and macOS are a beta. Nobody has reported from AMD or Intel cards yet |

## Modelling

| Area | State | Notes |
|---|---|---|
| Edit mode: select, extrude, inset, bevel, loop cut, knife, bridge, spin, dissolve, merge, rip, slide, smooth, bisect, fill, proportional editing, snapping | yes | |
| Modifiers | yes | subdivision (levels 7 and up of a large mesh take more than 6 GB), bevel, boolean (exact, on closed bodies), remesh, decimate, shrinkwrap, lattice, screw, skin, weld and many more |
| Volume to mesh | simpler | no adaptivity |
| Curves, NURBS, 3D text | yes | closed, up to the ends, Bezier and every combination; Inter is the built-in font |
| Metaballs | yes | a modifier that melts the vertices of a mesh together, `object.add_metaball`; five shapes, negative ones, whole collections. Two objects only melt together when they are in one collection that the modifier names |
| NURBS surfaces | no | those of imported files come as meshes |
| UV | yes | seams, angle based and conformal unwrapping, smart project, packing, tiles; pinned islands are no obstacles while packing; the UV editor has no proportional editing |
| Measuring | yes | lengths, angles and the thickness of walls: the thinnest place, how much of the surface is thinner than a limit, thin faces selected or shown in colour, and a ruler through the wall under the pointer |
| Sculpting | yes | 27 brushes, masks, face sets, dynamic topology, multiresolution, cloth and pose brushes in simple form. Voxel remesh leaves small loose chips inside unless `smallest` is set |

## Shading and textures

| Area | State | Notes |
|---|---|---|
| Shader nodes | yes | all common ones, mixed freely; Principled, Glossy and Metallic within about 1 % of the reference. Thin film goes with a quicker rule (up to 20 % darker at 45-60 degrees), which `fresnel = quick` gives to the others too |
| Sheen | yes | microfiber from the table of Zeltner, Burley and Chiang, and velvet; measured, within about 1 % |
| Subsurface | simpler | one random walk, measured within 1 %; other kinds of imported files come in as that one too |
| Hair | simpler | Chiang's model |
| Noise textures | yes | White Noise, Noise, Voronoi, Wave, Brick, Magic and Gabor in all types and dimensions, the same on the processor and the card. Compared point by point in 4000 cases, so patterns of `.blend` files keep their spots. Different: Minkowski Voronoi with an exponent near 0, hashes of matrices and of half of the rotations, points on faces of some meshes (a few more or less) |
| OSL, texture-node trees | no | |
| Finishes for watches and machines | yes | circular and straight grain, perlage, Geneva stripes, sunray, anglage, blued steel and ruby as nodes with their own edge rounding |
| Muting single links in the node editor | no | whole nodes can be muted |
| Texture painting | yes | layers, stencils, clone, fill, projection; filling leaves a thin rim at soft borders; five maps at once with a very large brush fall below 20 pictures per second |
| Baking | yes | normal, occlusion, curvature, light, combined and more, also from a detailed mesh to a simple one |

## Rendering

| Area | State | Notes |
|---|---|---|
| Path tracer | yes | hardware ray tracing; lamps, cameras and geometry measured: total light within 1 % of the reference; a closed room with a dozen bounces comes out about 2 % brighter, the cause is not found |
| Cards without ray tracing | simpler | the same pictures from trees of our own, about ten times slower than hardware; the card must know bindless textures |
| Rendering on the processor | no | |
| Motion blur | yes | camera, moving, turning and deforming things, copies made by geometry nodes, vertices and collections, volumes (moving domains, velocity grids of VDB files and of our smoke) |
| Pixel filter | yes | Blackman-Harris, Gauss, box, tent, with a width; the view uses it too |
| Volumes | yes | smoke, fire, fog, textures in them, OpenVDB files, five phase functions |
| Volumes and hair without a source | no | volumes come from simulations, nodes and files, hair from simulations and files; there is no command for an empty one |
| Denoising | yes | Open Image Denoise |
| Passes, light groups, cryptomatte, holdout, shadow catcher | yes | |
| Lamps | yes | soft falloff, lamp shaders in lamp space, IES files, pictures through a lamp, light falloff, portals: 22 scenes measured, within 0.2 % |
| Pictures round the world | yes | turned, moved and scaled by a Mapping node; suns of a few pixels are found by the light sampler |
| Caustics | simpler | "Filter Glossy" is there, but lamps are not looked for through rough glass, only met by chance: with a clamp of 10 bright spots behind glass are 20 to 30 % too dark, and frosted glass needs more samples |
| Realtime view | yes | the same path tracer with few samples, earlier light and a denoiser; light follows changes with a short delay |
| Solid view | simpler | matcaps, cavities, x-ray, wires; smoke is drawn as dots |
| Pictures larger than the card can hold | yes | traced in parts that overlap, up to 65,536 pixels a side; 16384 x 9216 took 13 GB of memory |
| Several graphics cards, network rendering | yes | frame by frame: `r3d render --gpu all` runs one program per card, `--share` lets computers with a common folder make a row of pictures together; a frame whose computer went away is made again. One single picture is not split. Tried with several programs on one card |

## Animation and rigging

| Area | State | Notes |
|---|---|---|
| Keys, curves, cycles, noise and other curve modifiers, dope sheet, graph editor, NLA | yes | measured |
| Armatures, constraints, IK, spline IK, bone collections, pose library, weights, weight painting | yes | 973 matrices measured; IK without a pole keeps the plane of the chain |
| Shape keys, drivers, motion paths, bendy bones | yes | |
| Skinning on the graphics card | yes | in the 3D view and in renders |
| Ready rigs | simpler | builders for people, animals, hands and machines |

## 2D

| Area | State | Notes |
|---|---|---|
| Drawings | yes | layers, pressure, fill, onion skin, in-betweens, sculpting, weights, modifiers, effects. Lamps do not shine on them |
| Vectors, text, SVG | yes | SVG import knows blur and shadow of the filters; mesh gradients are approximated |
| Line art from 3D | yes | outlines, creases, borders of materials, intersections, marked edges; hidden lines, dashes. No lines of shadows, no baking of a range |
| Lottie import | simpler | most shapes; morphs become one drawing per frame |
| Labels tied to 3D points | yes | a label on a vertex follows the undeformed mesh |

## Compositor, video, sound

| Area | State | Notes |
|---|---|---|
| Compositor | yes | on the processor's cores, live in the window with pictures on the nodes and a backdrop; colour management, LUTs, cryptomatte, lens effects, keying, tracks. 115 of 131 measured cases lie within .002. Others look different: ghosts of glare, anisotropic Kuwahara (softer), inpaint, noise, edges of masks (always smooth) |
| Keying screen, distortion of a film clip, stereo views, motion blur of masks and plane tracks | no | |
| Tracking of filmed cameras | yes | points by themselves or by hand, unknown lens and its distortion, turning cameras, moving objects; floor and size. A camera and one moving object at a time; no lens that zooms |
| Stabilising | yes | from the picture itself, as keys on the strip |
| Plane tracks | yes | in the compositor: `comp.track` follows four corners |
| Masks from film | no | masks are drawn and keyed by hand |
| Pictures of the viewport and `render.still` with the solid engine | simpler | not composited |
| Video editor | yes | strips, transitions, effects, speed, sound, scenes as strips, films in and out |
| Film files | simpler | through Windows or macOS (H.264, HEVC, AAC, MP3); on Linux through the program `ffmpeg` (5.1 or newer), which has to be installed. On macOS `ffmpeg` is optional and reads what the system does not, such as MKV. On Linux without it picture sequences, WAV, FLAC and OGG only |
| Speakers in a scene (3D sound) | yes | distance, cone, direction, Doppler, several starts, loops; keyed volume. No keyed pitch |

## Simulation

| Area | State | Notes |
|---|---|---|
| Rigid bodies, joints, cloth, soft bodies, particles, hair, force fields, smoke, fire, liquid, ocean, dynamic paint | yes | |
| Particles | simpler | a million of them play at 64-96 ms a frame in the solid view, of which 48-85 are the simulation; in the rendered view at about 100 ms, and 150-190 while new ones are born |
| Smoke | simpler | a dense box; mass is kept within a few per cent |
| Liquid | simpler | volume 3-6 % low after long runs; no surface tension; liquids carry no rigid bodies |
| Cloth | simpler | bending of stiff cloth differs up to 30 % from the textbook beam |

## Geometry nodes

| Area | State | Notes |
|---|---|---|
| Fields, instances, repeat, for-each and simulation zones, node tools, ready groups | yes | `node.catalog {"tree": "geometry"}` lists every node |
| Curves to drawings and back, layers of drawings, XPBD solver node | no | |

## Files of other programs

| Format | Read | Write | Notes |
|---|---|---|---|
| glTF / GLB, FBX, USD, Alembic, OBJ, PLY, STL | yes | yes | see the limits that each import reports |
| 3MF | yes | yes | in millimetres, with materials, colours per corner and pictures; the files of slicers with their part names, modifier and negative parts are read, their print settings are not. Checked with the library of the 3MF Consortium. No beam lattices, slices or encryption |
| `.blend` (5.x and older; files packed with gzip, from before 3.0, have to be saved again first) | yes | yes | Read: objects, meshes, rigs, animation, drivers, materials, compositor graphs (4.x and 5.x), speakers, scene settings, lattices, hair, points, metaballs, drawings; NURBS surfaces come as meshes, modifiers of drawings stay behind; pictures in sRGB, linear Rec.709, ACEScg and non-colour, other colour spaces are read as sRGB and told in the notes. Written, as a file of version 5.2 that 4.5 opens as well: the same with modifiers, constraints and node trees as they are, not baked. 62 materials, lights and skies look the same to the last bit after a file went through here. Left out and told in the notes: compositor, video strips, simulations, and settings and nodes that only exist here; an object with a modifier like that is written as a mesh, a drawing with its modifiers applied. Metaballs and points stay the meshes they became |
| OpenVDB | yes | yes | float, half, double and vector grids, zlib and blosc-lz4, numbered files; no point grids, no blosclz or snappy |
| SVG, Lottie | yes | SVG | |
| PNG, JPEG, WebP, TGA, BMP, TIFF, HDR, EXR (layers) | yes | yes | |

For game engines: `file.export_game` writes levels of detail, collision names for Godot and Unreal (Unity has no such
names) and keeps a triangle limit.
