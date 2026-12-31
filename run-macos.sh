#!/bin/bash
# Rust3D on macOS: builds what has changed, then opens the window. What run.bat does on Windows.
# "./run-macos.sh scene.r3d" opens a file, "./run-macos.sh build" only names the build that happens anyway.
# The program stays in this terminal, so that its messages can be read; Ctrl+C ends it.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# a terminal opened before Rust was installed does not know where it is
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null; then
	echo "Rust is missing. Install it from https://rustup.rs, then start this file again." >&2
	exit 1
fi
if ! xcode-select -p >/dev/null 2>&1; then
	echo "The compiler for C is missing. Run 'xcode-select --install', then start this file again." >&2
	exit 1
fi

# in the folder of the repository, because cargo looks for .cargo/config.toml from where it is started
(
	cd "$root"
	if [ ! -f oidn/libOpenImageDenoise.dylib ]; then
		python3 tools/fetch_oidn.py || echo "Going on without the denoiser; everything else works." >&2
	fi
	[ -x target/release/r3d ] || echo "Building Rust3D. The first time takes several minutes."
	cargo build --release -p r3d
)

if [ "${1:-}" = build ]; then shift; fi
# from the folder of the caller, so that "scene.r3d" is the file that was meant
exec "$root/target/release/r3d" "$@"
