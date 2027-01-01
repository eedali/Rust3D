<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo/wordmark.png">
    <img src="docs/logo/wordmark-light.png" alt="Rust3D" width="420">
  </picture>
</p>

<p align="center">
  A 3D and 2D studio written in Rust: model, sculpt, paint, animate, simulate, render, composite and cut, in one program.<br>
  Everything the window does is a command, so scripts and AI agents can do all of it too.
</p>

<p align="center">
  <a href="https://github.com/eedali/Rust3D/releases">Download</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#what-is-in-it">What is in it</a> ·
  <a href="#scripts-and-agents">Scripts and agents</a> ·
  <a href="#building-from-source">Building</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

![The window of Rust3D](docs/images/window.png)

## Why

- **One renderer.** The view you work in and the final picture come from the same path tracer. What you see while you work is
  what you get, with fewer samples.
- **Fast.** Ray tracing hardware does the tracing, all cores do the rest. A 1920 x 1080 picture with 256 samples of the test
  scene takes about half a second; see [Speed](#speed).
- **Everything is a command.** Menus, shortcuts, the command line, Python and agents over
  [MCP](https://modelcontextprotocol.io) call the same 927 commands, each with described parameters, each one undo step.
- **One file to run.** No installer, no account, no network. Unpack and start.

![A frame of a short film, rendered with the path tracer](docs/images/render.jpg)

## Getting started

### Download

**Windows**

1. Get `Rust3D-<version>-windows-x64.zip` from the [releases](https://github.com/eedali/Rust3D/releases) and unpack it.
2. Start `r3d.exe`. Windows may warn about a program it does not know, because the file is not signed: choose "More info",
   then "Run anyway".

**Linux (beta)**

1. Get `Rust3D-<version>-linux-x64.AppImage` from the [releases](https://github.com/eedali/Rust3D/releases).
2. Make it executable with `chmod +x` and start it. It needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36), a driver
   for Vulkan, and `ffmpeg` for films.

**macOS (beta)**

1. Get `Rust3D-<version>-macos-arm64.dmg` from the [releases](https://github.com/eedali/Rust3D/releases), open it and drag Rust3D onto
   Applications. It is for Macs with a chip of Apple (M1 or later).
2. The first start is blocked, because the app is not signed with a certificate of Apple. Allow it with "Open Anyway" in
   System Settings > Privacy & Security.

| | Needed | Better |
|---|---|---|
| System | Windows 10 or 11, 64 bit; Linux (beta); macOS (beta) | |
| Processor | with AVX2 (Intel since 2013, AMD since 2015); on a Mac a chip of Apple | many cores |
| Graphics card | Vulkan, DirectX 12 or Metal, with bindless textures | hardware ray tracing (NVIDIA RTX, AMD RX 6000 and later, Intel Arc): about ten times faster |
| Python | only for add-ons and scripts | 3.9 or later |

Rust3D is made and tested on Windows with an NVIDIA card. **Linux and macOS are a beta**: the program works there, but few
people have tried it. On Linux it has been opened on CachyOS (GNOME and KDE, Wayland) and Mageia (KDE, X11), each time with an NVIDIA
card. On macOS it was tried on one machine with an M1 Pro, where rays are traced by Metal. Nobody has reported from cards of AMD or
Intel, or from a Mac with Intel, yet. Reports are welcome, for [Linux](https://github.com/eedali/Rust3D/issues/1) and for
[macOS](https://github.com/eedali/Rust3D/issues/2).

Film files are read and written through Windows or macOS, on Linux through the program `ffmpeg` (5.1 or newer), which has to be
installed.

### The first minutes

| Do | With |
|---|---|
| Turn, move, zoom the view | middle mouse button, Shift + middle, wheel |
| Find any command by its name | F3 |
| Add something | Shift + A |
| Move, rotate, scale | G, R, S, then X, Y or Z and a number if you like |
| Change the last operation | F9 |
| Edit the points of a mesh | Tab |
| Extrude, inset, bevel, loop cut | E, I, Ctrl + B, Ctrl + R |
| Render the picture | F12 |
| Play the animation | Space |

The line at the bottom of the window always says what the mouse does where it is. All keys are listed, and can be changed,
under Shortcuts. The interface is in English; 19 other languages can be chosen in the Preferences: Brazilian Portuguese,
Chinese, Czech, Dutch, Finnish, French, German, Hungarian, Italian, Japanese, Korean, Polish, Romanian, Russian, Spanish, Swedish,
Turkish, Ukrainian and Vietnamese. Most of them are machine translated, and [corrections are welcome](CONTRIBUTING.md#languages).

## What is in it

| | |
|---|---|
| **Modelling** | edit mode with extrude, inset, bevel, loop cut, knife, bridge and the like; a stack of modifiers; exact booleans; curves, NURBS, 3D text, metaballs; UV unwrapping and packing |
| **Sculpting and painting** | 27 brushes, dynamic topology, multiresolution, masks; painting textures in layers with stencils and projection; baking |
| **Materials** | a node editor, 120 ready materials, procedural textures, skin, hair, glass, cloth, thin film, and finishes of fine metalwork |
| **Rendering** | path tracing with motion blur, depth of field, volumes, lamps from IES files, light groups, passes, cryptomatte, denoising; several graphics cards or computers at one film |
| **Animation** | keys, curve editor, layers of actions, armatures, constraints, inverse kinematics, shape keys, drivers, ready rigs |
| **Simulation** | rigid bodies, cloth, soft bodies, particles, hair, smoke, fire, liquid, ocean |
| **Geometry nodes** | fields, instances, repeat and simulation zones, nodes as tools |
| **2D** | drawing with pressure, onion skin and in-betweens; vectors, text, SVG, Lottie; line art of 3D scenes |
| **Compositing** | nodes, colour management (AgX, Filmic, ACES), keying, lens effects, camera tracking, stabilising |
| **Video and sound** | strips, transitions, effects, speed ramps, equalizer, sounds placed in the 3D scene |

It is a young program with far fewer hours of use behind it than the studios you may know. What is simpler here, and what is
missing, is written down in [docs/FEATURES.md](docs/FEATURES.md).

### Files

| Reads and writes | `.blend` with objects, rigs, animation, materials and nodes; glTF / GLB, FBX, USD, Alembic, OBJ, PLY, STL, 3MF, OpenVDB; SVG, Lottie; PNG, JPEG, WebP, EXR with layers; films (MP4 with H.264 or HEVC) |
|---|---|
| **Reads** | the compositor of `.blend` files; TGA, BMP, TIFF, HDR; IES; LUTs |
| **Its own** | `.r3d`, compressed and readable JSON inside; saved automatically while you work |

`file.export_game` writes levels of detail and collision shapes the way Godot and Unreal expect them.

![Node editor of a material](docs/images/nodes.png)

## Scripts and agents

### Command line

```
r3d scene.r3d                                     open a file in the window
r3d render scene.r3d --frames 1-250 --out film/   render without a window
r3d commands bevel                                find commands
r3d run object.add_mesh '{"kind": "torus"}' --save ring.r3d
r3d bench                                         how fast this machine is
```

`r3d render --gpu all` uses every graphics card, `--share` lets several computers make the frames of one film together.
`r3d help` lists the rest.

### Python

```python
import r3d                            # the folder `python` beside the program

app = r3d.App()                       # a session of its own; r3d.App(window=True) joins the open window
app.object.add_mesh(kind="torus", name="Ring")
app.object.shade_smooth(objects=["Ring"])
app.asset.add(asset="Materials/metal/Gold", objects=["Ring"])
app.object.add_camera(location=[3, -4, 3], look_at=[0, 0, 0])
app["worlds/World/kind"] = "sky"
app["objects/Ring/rotation_euler/0"] = 0.5
app.keyframe("objects/Ring/rotation_euler/2", {1: 0, 60: 6.28})
app.still("ring.png")
```

Every command is a method, every setting has a path. It needs nothing but Python; with NumPy, large meshes go in and out as
arrays. **Add-ons** are Python files whose functions become commands, menu entries, keys and panels of the program; three
examples are in [python/addons](python/addons).

### Agents over MCP

`r3d mcp` gives an agent tools to search and run commands, read and change every property, edit meshes and node graphs, look at
the view and render. In Claude Code, for example:

```
claude mcp add rust3d -- "C:/path/to/r3d.exe" mcp              works on its own, without a window
claude mcp add rust3d -- "C:/path/to/r3d.exe" mcp --bridge     works in the window you have open, while you watch
```

On Linux it is `r3d` from a package, or the path of the AppImage or of `target/release/r3d`. The Preferences show the line for
your program.

[skills/r3d/SKILL.md](skills/r3d/SKILL.md) is a guide written for agents, with recipes.

## Speed

The same scene in Blender, Rust3D and three.js. The times are for the whole film of 48 pictures, 1920 x 1080 each, from the start
of the program to the last picture:

![One scene in three programs. Path tracing with 256 samples: Blender Cycles 5 min 37 s, Rust3D 1 min 51 s, three.js path tracer 12 min 30 s. Real time: Blender EEVEE 43.7 s, Rust3D 14.4 s, three.js WebGPU 13.0 s](docs/images/compare.webp)

- **Path tracing:** the same settings in all three, and nearly the same picture. Rust3D is 3 times as fast as Cycles and nearly 7 times
  as fast as the path tracer for three.js.
- **Real time:** each program draws in its own way, so the pictures differ. three.js is the fastest, and leaves out the light and the
  reflections that go from thing to thing. Rust3D traces paths here as well, only fewer of them.
- **The first picture** takes Rust3D as long as Cycles, because the denoiser has to start. The gain comes with the pictures after it.

Versions, settings and more numbers: [docs/BENCH.md](docs/BENCH.md#beside-other-programs).

Rust3D by itself, on an RTX 4070 Ti, Ryzen 5 5600 and Windows 11; the middle one of five runs of `r3d bench`:

| Job | Time |
|---|---|
| Start without a window, add a cube, quit | 100 ms |
| Subdivision surface, 98k quads, 2 levels | 153 ms |
| Boolean difference of two balls, 328k triangles each | 110 ms |
| Voxel remesh of a ball with bumps, voxel 0.006 | 88 ms |
| Animated armature: 60 bones, 200k vertices, per frame | 2.43 ms |
| Open a project with 500k quads | 49 ms |
| Read GLB, 500k quads | 134 ms |
| Turn the view round 10 million triangles, 1920 x 1080, per picture | 26 ms |
| Path tracing, 1920 x 1080, 256 samples | 557 ms |

All jobs, and how they are measured: [docs/BENCH.md](docs/BENCH.md).

## Building from source

You need [Rust](https://rustup.rs) (stable, 1.100 or later was used), the C++ build tools of Visual Studio for a few C libraries, and
Python for the small tools.

```
git clone https://github.com/eedali/Rust3D
cd Rust3D
python tools/fetch_oidn.py          Open Image Denoise, the library that takes out the noise
cargo build --release -p r3d        about ten minutes; the program is target/release/r3d.exe
```

On Windows `run.bat` does all of that when it is needed, and then opens the window. Without the denoiser everything else works.
While developing, `cargo build --profile fast -p r3d` is quicker.

On macOS `./run-macos.sh` does the same: it fetches the denoiser, builds what has changed and opens the window. It needs the
command line tools of Xcode (`xcode-select --install`) beside Rust; the program is `target/release/r3d`. Films need nothing else.
Video formats that macOS cannot read by itself, such as MKV or WebM, work once `ffmpeg` (5.1 or newer) is installed; it is used
only for those. It is found on the `PATH` and in the folders of Homebrew (`/opt/homebrew/bin`, `/usr/local/bin`) and MacPorts
(`/opt/local/bin`), also when the app is started from the Finder. An `ffmpeg` downloaded by hand belongs in `/usr/local/bin`,
together with `ffprobe`.
`python3 tools/release.py` packs a `.dmg` into `dist/`. The app is not signed with an Apple developer certificate, so macOS blocks its
first start after a download. To allow it, choose "Open Anyway" in System Settings > Privacy & Security.
Once it has been opened, a double click on a `.r3d` file opens it there. Cameras of RED name their films `.R3D`, too: which program
opens such files is chosen in the Finder, with Get Info > Open with > Change All.

On Linux the same commands work. Beside Rust it needs a C compiler and the headers for sound: `build-essential`, `pkg-config`
and `libasound2-dev` on Debian and Ubuntu. A driver for Vulkan has to be there, too. Dialogs for files are those of the desktop.
With `zenity` an error that ends the program is told in a box, without it only on the console.
Films, MP3 and AAC need `ffmpeg` (5.1 or newer), and so do the tests that use them.

### What is where

| | |
|---|---|
| `apps/r3d` | the program: window, command line, tools for agents |
| `crates` | the parts it is made of, from the document (`r3d-core`) to the window (`r3d-ui`) |
| `python` | the client library, and the add-ons that come with the program |
| `skills/r3d` | the guide for agents |
| `docs` | [architecture](docs/ARCHITECTURE.md), [features and limits](docs/FEATURES.md), [measurements](docs/BENCH.md) |
| `tools` | scripts for releases, fonts, previews and measuring |

## Contributing

Bug reports, ideas and pull requests are welcome; [CONTRIBUTING.md](CONTRIBUTING.md) says how, and what the house rules are.
Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Licence

Either the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), as you like. Parts that come from others are
named in [NOTICE](NOTICE). Releases contain [Open Image Denoise](https://www.openimagedenoise.org) (Apache-2.0).
