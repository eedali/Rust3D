# Contributing

Bug reports, ideas and pull requests are welcome. For anything larger than a fix, open an issue first, so that nobody works
for nothing.

## Reporting a bug

Say what you did, what you expected and what happened. These help most:

- the version (at the lower right of the window), the system, the graphics card and its driver
- a small `.r3d` file, or the commands that lead there: the Activity Log shows every command you ran, and
  `r3d run --script steps.txt` runs them again
- the output with `R3D_LOG=debug` set

## Setting up

See "Building from source" in the [README](README.md). Then:

```
python tools/fetch_oidn.py                    the denoiser, once
cargo build --profile fast -p r3d             quick to build, nearly as fast as a release
cargo test --profile fast -p r3d-geom         tests of one crate
cargo clippy --profile fast --workspace --all-targets
```

Do not use the `debug` profile: real scenes are too slow in it. Many tests draw and trace on the graphics card and skip
themselves when there is none. Do not run more than two of those programs at the same time, some drivers do not survive it.

Tests that compare pictures say where they put the new one. `R3D_BLESS=1` accepts it as the right one; look at it first.

## House rules

They are at the end of [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). The most important ones:

- **No code from GPL programs**, not even for reading along. Algorithms come from papers and from libraries under MIT,
  Apache-2.0, BSD or Zlib. Name the paper in a comment; what a licence asks to be named goes into `NOTICE`.
- Everything a person can do is a command with described parameters. A button that does something no command can do is a bug.
- New settings must be reachable by a property path, because panels, keys, drivers and agents only know paths.
- Every fix gets a test that failed before it. Numeric code gets a test against something known.
- Texts for people go through `tr()`. Every text needs a line in `tr.txt` and `de.txt` in `crates/r3d-ui/src`; when you do not speak the language,
  say so in the pull request and leave the line to others.
- No new dependency without a permissive licence.

## Add-ons

A tool that is only useful to some people is better as an add-on: one Python file whose functions become commands, menus and
panels. `r3d run addon.new '{"name": "my_tools"}'` writes one to start from; examples are in `python/addons`.

## Making a release

1. Raise `version` in the root `Cargo.toml`, and move the notes under `[Unreleased]` in `CHANGELOG.md` to the new version.
2. Run all tests, then `python tools/release.py`. It builds without paths of your machine inside, adds the denoiser and the
   licences of all libraries, and writes a zip and its SHA-256 into `dist/`.
3. Unpack the zip somewhere else and start it.
   On Linux the same line makes .tar.gz and .deb, and .rpm, a package for Arch and an AppImage where `rpmbuild`, `makepkg` and
   `appimagetool` are there. A package runs on systems whose C library is as new as yours or newer: build on an old one, such as
   Ubuntu 22.04.
4. Tag the commit `v<version>` and attach both files to a release on GitHub.

## Licence of contributions

Unless you say otherwise, what you contribute is licensed under both the MIT License and the Apache License 2.0, as the
project is, without any additional terms.
