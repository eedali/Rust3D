"""Builds Rust3D for others and packs it: dist/Rust3D-<version>-<system>.zip and its SHA-256.
On Linux it makes the packages of `linux_packages.py` instead, on macOS the .dmg of `macos_package.py`.

    python tools/release.py               build and pack
    python tools/release.py --no-build    pack what was built last

The program of a release differs from an ordinary build in two ways: it needs no runtime library to be installed, and the
folders of the machine it was built on are not inside. Both are checked before anything is packed.
"""
import hashlib, json, os, re, shutil, subprocess, sys, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "target-release"
WINDOWS = os.name == "nt"
TRIPLE = re.search(r"host: (\S+)", subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout)[1]
VERSION = re.search(r'^version = "(.+?)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
LINUX = sys.platform == "linux"
MACOS = sys.platform == "darwin"
SYSTEM = "windows-x64" if WINDOWS else "linux-x64" if TRIPLE == "x86_64-unknown-linux-gnu" else {"aarch64-apple-darwin": "macos-arm64", "x86_64-apple-darwin": "macos-x64"}.get(TRIPLE, TRIPLE)
NAME = f"Rust3D-{VERSION}-{SYSTEM}"
HOME = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
EXE = OUT / TRIPLE / "release" / ("r3d.exe" if WINDOWS else "r3d")
SHIPPED = EXE.with_name("r3d-stripped") if LINUX or MACOS else EXE
LICENCE = re.compile(r"^(licen[sc]e|copying|copyright|notice|unlicense|ofl)", re.I)


def build():
    flags = [f"--remap-path-prefix={HOME / 'registry' / 'src'}=deps", f"--remap-path-prefix={ROOT}=rust3d", f"--remap-path-prefix={Path.home()}=home"]
    if WINDOWS:
        flags += ["-Ctarget-feature=+crt-static", "-Clink-arg=/PDBALTPATH:r3d.pdb"]
    # added to the flags in .cargo/config.toml, which the environment variable would replace
    more = f"target.{TRIPLE}.rustflags={json.dumps(flags)}"
    env = dict(os.environ)
    if not WINDOWS:
        # libraries in C name their files, too
        maps = f"-ffile-prefix-map={HOME / 'registry' / 'src'}=deps -ffile-prefix-map={ROOT}=rust3d"
        for k in ("CFLAGS", "CXXFLAGS"):
            env[k] = f"{env.get(k, '')} {maps}".strip()
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "r3d", "--target", TRIPLE, "--target-dir", str(OUT), "--config", more], cwd=ROOT, env=env, check=True)


def check():
    if LINUX:
        # what is only for debuggers is several times as large as the program; on Windows it is in a file of its own
        subprocess.run(["strip", "-o", str(SHIPPED), str(EXE)], check=True)
    if MACOS:
        subprocess.run(["strip", "-S", "-x", "-o", str(SHIPPED), str(EXE)], check=True)
    b = SHIPPED.read_bytes().lower()
    # `/root`, the home in a container, is an ordinary word in files of USD
    home = HOME if Path.home() == Path("/root") else Path.home()
    for word in {str(home), str(ROOT), home.as_posix(), ROOT.as_posix()}:
        at = b.find(word.lower().encode())
        if at >= 0:
            sys.exit(f"the program contains a path of this machine: {b[at:at + 120]}")
    if WINDOWS and re.search(rb"vcruntime\d+(_\d)?\.dll", b):
        sys.exit("the program needs the runtime library of Visual C++")
    got = subprocess.run([str(SHIPPED), "help"], capture_output=True, text=True, timeout=60)
    if got.returncode or "r3d render" not in got.stdout:
        sys.exit("the program does not start: " + got.stderr)


def licences():
    """The licences of every library that is linked in, each text once."""
    m = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TRIPLE], cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True).stdout)
    packages, nodes = {p["id"]: p for p in m["packages"]}, {n["id"]: n for n in m["resolve"]["nodes"]}
    seen, todo = set(), [p["id"] for p in m["packages"] if p["name"] == "r3d"]
    while todo:
        i = todo.pop()
        if i not in seen:
            seen.add(i)
            todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    used = sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))
    if bad := [p["name"] for p in used if not p["license"] and not p["license_file"]]:
        sys.exit(f"no licence is known for {bad}")
    texts, without = {}, []
    for p in used:
        folder = Path(p["manifest_path"]).parent
        found = [f for f in sorted(folder.rglob("*")) if f.is_file() and LICENCE.match(f.name) and f.suffix.lower() in ("", ".txt", ".md", ".mit", ".apache", ".bsd", ".zlib") and len(f.relative_to(folder).parts) < 4]
        for f in found:
            t = "\n".join(l.rstrip() for l in f.read_text(encoding="utf-8", errors="replace").strip().splitlines())
            texts.setdefault(re.sub(r"\s+", " ", t), (t, []))[1].append(f"{p['name']} {p['version']}")
        if not found:
            without.append(p)
    line = "=" * 100
    out = ["Rust3D is linked with these libraries. Their licences follow, each text once.\n"]
    out += [f"{p['name']} {p['version']}: {p['license'] or 'see its text'}  {p['repository'] or ''}".rstrip() for p in used]
    if without:
        out += ["\nThese carry no text of their own; the name of their licence stands above, the texts of the common ones below:", ", ".join(p["name"] for p in without)]
    for t, who in sorted(texts.values(), key=lambda x: -len(x[1])):
        out += ["", line, "For " + ", ".join(sorted(set(who))), line, "", t]
    return "\n".join(out) + "\n"


def pack():
    oidn = ROOT / "oidn"
    if not any(oidn.glob("*OpenImageDenoise*")):
        subprocess.run([sys.executable, str(ROOT / "tools/fetch_oidn.py")], check=True)
    dist = ROOT / "dist"
    to = dist / NAME
    if to.exists():
        shutil.rmtree(to)
    to.mkdir(parents=True)
    shutil.copy2(SHIPPED, to / EXE.name)
    skip = shutil.ignore_patterns("__pycache__", "test_*")
    shutil.copytree(oidn, to / "oidn")
    shutil.copytree(ROOT / "python", to / "python", ignore=skip)
    shutil.copytree(ROOT / "skills", to / "skills", ignore=skip)
    shutil.copytree(ROOT / "docs", to / "docs", ignore=skip)
    for f in ("README.md", "CHANGELOG.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE"):
        shutil.copy2(ROOT / f, to)
    (to / "THIRD-PARTY-LICENSES.txt").write_bytes(licences().encode())
    if SYSTEM == "linux-x64":
        import linux_packages
        for file in linux_packages.pack(to, ROOT, dist, NAME, VERSION):
            tell(file)
        return
    if MACOS:
        import macos_package
        for file in macos_package.pack(to, ROOT, dist, NAME, VERSION):
            tell(file)
        return
    file = dist / f"{NAME}.zip"
    with zipfile.ZipFile(file, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for f in sorted(to.rglob("*")):
            if f.is_file():
                z.write(f, f.relative_to(dist))
    tell(file)


def tell(file):
    digest = hashlib.sha256(file.read_bytes()).hexdigest()
    file.with_name(file.name + ".sha256").write_bytes(f"{digest}  {file.name}\n".encode())
    print(f"{file}\n{file.stat().st_size / 1e6:.0f} MB, sha256 {digest}")


if "--no-build" not in sys.argv:
    build()
check()
pack()
