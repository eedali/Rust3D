# Changelog

All notable changes of Rust3D. Versions follow [Semantic Versioning](https://semver.org); until 1.0 commands and files may
still change between minor versions.

## [Unreleased]

## [0.4.1] - 2027-01-01

### Added
- macOS: a .dmg to download, for Macs with a chip of Apple. It is a beta, as the one for Linux is, and both are part of the same
  release as Windows from now on, so that programs which look for updates on GitHub find them (asked for by @mcolinp, and the way
  to build it by @rr-rosendahl)

### Changed
- Bottle Glass of the material library is green glass on things one or two units across, where it was nearly black. It takes away light by
  the distance the light goes through it; for something much smaller raise Absorption of its glass node

### Fixed
- A click on an entry of a submenu works in the menus that open at the pointer. Shift+A > Empty > Plain Axes and everything else in
  a submenu there closed the menu and added nothing, in the 3D view and in the node editor; the menu bar and letters worked (reported
  by @mcolinp)
- The 3D cursor and the marks of lights and sounds have the same size on the screen wherever they are. They became huge in the view of the
  camera after zooming far out, and so did the cells of the grid (reported by @mcolinp)

## [0.4.0] - 2026-12-31

### Added
- macOS, as a beta: `run-macos.sh` builds the program and opens the window. This and everything else about macOS below is
  [#10](https://github.com/eedali/Rust3D/pull/10) by @rr-rosendahl
- macOS: `tools/release.py` makes a .dmg, and a double click on a `.r3d` file opens it in the program from there
- macOS: films are written and read, and MP3 and AAC sounds, by the system itself, with the chip for films where there is one.
  `ffmpeg` is needed only for films macOS does not read, such as MKV

### Fixed
- The right mouse button opens a menu in every mode of the 3D view. Except for editing meshes and curves it was an empty box, on every
  system (reported by @heikostark)
- macOS: path tracing works with Metal. Things that stand still lie where they belong, and the first picture of a large scene
  is complete
- macOS: Cmd+Q asks about unsaved work
- Corner Pin with all corners in one place gives an empty picture on every graphics card ([#10](https://github.com/eedali/Rust3D/pull/10))
- An add-on that hangs can be stopped, too, when the program was started in the background ([#10](https://github.com/eedali/Rust3D/pull/10))

## [0.3.0] - 2026-12-29

### Added
- 18 more languages beside English and Turkish: Brazilian Portuguese, Chinese, Czech, Dutch, Finnish, French, German
  ([#5](https://github.com/eedali/Rust3D/pull/5) by @Hervar77), Hungarian, Italian, Japanese, Korean, Polish, Romanian, Russian,
  Spanish, Swedish, Ukrainian and Vietnamese. Most are machine translated and corrections are welcome:
  Preferences > Interface > Language
- Names in Chinese, Japanese and Korean can be read in every language
- Alt and the right mouse button can stand for the middle one, in every editor: Preferences > Navigation
  ([#6](https://github.com/eedali/Rust3D/pull/6) by @Hervar77)
- Linux: films are written and read, and MP3 and AAC sounds, where the program `ffmpeg` is installed
  ([#7](https://github.com/eedali/Rust3D/pull/7) by @Hervar77)
- Linux: `tools/release.py` makes .tar.gz, .deb, .rpm, a package for Arch and an AppImage
  ([#9](https://github.com/eedali/Rust3D/pull/9) by @Hervar77)
- `.mcp.json` works on Linux and macOS, too

### Fixed
- Linux: small copies of films are kept in `~/.cache/Rust3D`, no longer in the folder for temporary files, which is emptied
  ([#8](https://github.com/eedali/Rust3D/pull/8) by @Hervar77)
- Buttons at the end of the bar of the node editor no longer lie over the names when the editor is narrow

## [0.2.1] - 2026-12-28

### Fixed
- Smoke and other volumes no longer show the values of a frame before now and then ([#3](https://github.com/eedali/Rust3D/pull/3) by @Hervar77)
- Linux: shortcuts of the number block work ([#4](https://github.com/eedali/Rust3D/pull/4) by @Hervar77)
- The question about unsaved work is asked in the window itself. On Linux it needed `zenity`, and without that the window did not
  close
- Import JSON asks about unsaved work, too

## [0.2.0] - 2026-12-28

### Added
- `.blend` files can be written: objects, modifiers, constraints, materials and node trees, rigs, animation, hair and drawings
  stay editable. Compositor, video strips and simulations are left out, and the export says so
- 3MF for 3D printing, in both directions: millimetres, materials, colours, pictures, and the parts of files from slicers
- Thickness of walls: the thinnest place, thin faces selected or shown in colour, and a ruler through the wall under the
  pointer (Shift)
- Linux: the program builds from source there without changes and its tests pass. Films cannot be written there yet
- Collections have an offset for the objects that show them

### Fixed
- `.blend` import: constraints of bones in the spaces of pose, parent and owner, the size of instances on faces, the offset of
  collections, actions that repeat, animated strength of the world, drivers that look along own axes
- Worlds made of nodes can be drawn on graphics cards without ray tracing

## [0.1.0] - 2026-12-24

The first public release.

### The studio
- Modelling: edit mode, modifiers, booleans, curves, NURBS, 3D text, metaballs, UV unwrapping, sculpting with 27 brushes
- Materials: node editor, 120 ready materials, texture painting with layers, baking
- Rendering: a path tracer on ray tracing hardware, the same one in the view with few samples, denoising, passes,
  cryptomatte, motion blur, volumes, several graphics cards and computers
- Animation: keys, graph editor, NLA, armatures, constraints, inverse kinematics, shape keys, drivers, ready rigs
- Simulation: rigid bodies, cloth, soft bodies, particles, hair, smoke, fire, liquid, ocean
- Geometry nodes with fields, zones and node tools
- 2D: drawings, vectors, text, SVG, Lottie, line art of 3D scenes
- Compositor, colour management, camera tracking, video editor and sound

### For scripts and agents
- Every action is one of 925 commands, on the command line, in Python and over MCP, with or without a window
- Add-ons in Python: commands, menus, keys, panels and handlers

### Files
- Reads and writes glTF, FBX, USD, Alembic, OBJ, PLY, STL, OpenVDB, SVG and Lottie; reads `.blend`
