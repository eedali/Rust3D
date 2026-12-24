# Measurements

`r3d bench` does the same 21 jobs on every machine, with the same input, and prints this table. Your own numbers are welcome in
an issue, together with the names of card and processor.

## How it is measured

- Every job runs five times; the middle one counts. `--repeat` changes that, `--jobs` picks some of them, `--list` names them.
- Nothing is known from the run before: meshes are new copies each time, files are read again.
- Jobs of the graphics card wait until the card is done. Shaders are prepared once before the clock runs.
- Close other programs that use the card. A second one makes every timing worthless.

## Results

2026-12-24, version 0.1.0. Windows 11, RTX 4070 Ti 12 GB, Ryzen 5 5600 (6 cores), 48 GB.

| Job | Time |
|---|---|
| Start without a window, add a cube, quit | 100 ms |
| Subdivision surface, 98k quads, 2 levels | 153 ms |
| Bevel 4,000 cubes, 3 segments | 81 ms |
| Solidify 500k quads | 62 ms |
| Boolean difference of two balls, 328k triangles each | 110 ms |
| Voxel remesh of a ball with bumps, voxel 0.006 | 88 ms |
| Decimate 328k triangles to a tenth | 26 ms |
| Animated armature: 60 bones, 200k vertices, per frame | 2.43 ms |
| The same moved by the graphics card, until it is done | 0.33 ms |
| 10,000 animated objects, per frame | 5.55 ms |
| Edit mode: extrude 98k quads as one region | 88 ms |
| Smart UV project of 328k triangles | 77 ms |
| Save a project with 500k quads | 70 ms |
| Open a project with 500k quads | 49 ms |
| Write GLB, 500k quads | 281 ms |
| Read GLB, 500k quads | 134 ms |
| Write OBJ, 500k quads | 165 ms |
| Read OBJ, 500k quads | 125 ms |
| Undo and redo an extrusion of 98k quads | 0.04 ms |
| Turn the view round 10 million triangles, 1920 x 1080, per picture | 26 ms |
| Path tracing, 1920 x 1080, 256 samples | 557 ms |

The path traced scene has five objects of metal, glass, plastic and matt stuff under two area lamps, with 8 bounces and no
denoiser. With the denoiser a picture takes about 0.1 s longer. The first time, while the driver prepares it, it can
take several seconds: 2 to 10 s have been measured on this machine.
