# Rust3D

A 3D and 2D studio in Rust: modelling, textures, materials, animation, rendering, editing. Everything done in the window is a
**command**; the command line, Python and agents over MCP use the same ones.

- Architecture and house rules: `docs/ARCHITECTURE.md` (read it before touching code). Using the program as an agent:
  `skills/r3d/SKILL.md`. How to contribute: `CONTRIBUTING.md`.
- What works and what is missing: `docs/FEATURES.md`. Measured speed: `docs/BENCH.md`.
- Version: `Cargo.toml` in the root, `[workspace.package] version`. Published on GitHub Releases; notes in `CHANGELOG.md`.

## Build and test
- Quick: `cargo build --profile fast -p r3d` → `target/fast/r3d.exe`. Final: `cargo build --release -p r3d`.
- Tests: `cargo test --profile fast -p <crate>`, all with `--workspace`. Many need a graphics card; at most two such programs at
  the same time, more have wedged a driver. The `debug` profile is too slow to be useful.
- `python tools/fetch_oidn.py` puts the denoiser (Open Image Denoise) into `oidn/`, where programs built here find it.
- The look of the window: "The window" in `docs/ARCHITECTURE.md`. Colours and corners come from `theme.rs`, buttons and boxes from
  `widgets.rs`; `r3d picture` makes a picture of the window without opening it.
- A new command or setting shows up in the window, in MCP and on the command line by itself. Its translation goes into
  `crates/r3d-ui/lang/tr.txt`; a test fails when it is missing. The other languages: `python tools/languages.py` before a release.
- Add-ons in Python: `python/addons` come with the program, `addons/` beside a project runs only after the user allowed it.

## Rules
- English everywhere in the repository, except for the translation table.
- No code from GPL programs, not even for reading along. Behaviour is learned by running a program and measuring
  (`tools/README.md`).
- Set a limit on memory when trying large files.
- Workflows of GitHub Actions run by hand only (`workflow_dispatch`).

## Running
- `run.bat` (double click, or `run.bat scene.r3d`; `run.bat build` builds again). It builds first when the program is missing or
  its sources have changed, which takes about ten minutes.
- macOS: `./run-macos.sh`, with or without a file. It asks cargo every time, so changes that are not committed count, too.
- Agents: `.mcp.json` (`rust3d` works without a window, `rust3d-window` drives the open one) uses `target/release/r3d`.

## Release
- `python tools/release.py` builds and packs `dist/Rust3D-<version>-windows-x64.zip`; on Linux .tar.gz, .deb, .rpm, a package for Arch and an AppImage; on macOS a .dmg. Steps before and after: `CONTRIBUTING.md`.
