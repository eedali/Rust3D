# Changelog

All notable changes of Rust3D. Versions follow [Semantic Versioning](https://semver.org); until 1.0 commands and files may
still change between minor versions.

## [Unreleased]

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
