"""The package for macOS out of the folder that `tools/release.py` has filled: a .dmg with Rust3D.app in it, to be dragged
onto the folder of programs. Called by it, and needs only what macOS and the command line tools of Xcode bring along.

The program is signed without an account at Apple ("ad hoc"), because one costs money. So macOS warns when it was fetched from
the net, and the person has to allow it once.
"""
import plistlib, re, shutil, subprocess, tempfile
from pathlib import Path

# what the program looks for beside itself. A signed program may have nothing but programs there, so these are links
BESIDE = ("oidn", "python", "skills", "docs")


def run(*a):
    r = subprocess.run([str(x) for x in a], capture_output=True, text=True)
    if r.returncode:
        raise SystemExit(f"{a[0]} failed: {r.stdout}{r.stderr}")
    return r.stdout


def icon(png, to, work):
    """The icon in every size macOS asks for."""
    d = work / "Rust3D.iconset"
    d.mkdir()
    for size in (16, 32, 128, 256, 512):
        for name, wide in ((f"icon_{size}x{size}.png", size), (f"icon_{size}x{size}@2x.png", size * 2)):
            run("sips", "-z", wide, wide, png, "--out", d / name)
    run("iconutil", "-c", "icns", d, "-o", to)


def app(files, root, to, version, work):
    inside, own = to / "Contents", to / "Contents/Resources"
    (inside / "MacOS").mkdir(parents=True)
    shutil.copytree(files, own)
    program = inside / "MacOS/r3d"
    (own / "r3d").rename(program)
    program.chmod(0o755)
    for n in BESIDE:
        (inside / "MacOS" / n).symlink_to(f"../Resources/{n}")
    icon(root / "docs/logo/icon.png", own / "Rust3D.icns", work)
    oldest = re.search(r"minos (\S+)", run("otool", "-l", program))[1]
    (inside / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": "io.github.eedali.rust3d",
        "CFBundleName": "Rust3D",
        "CFBundleDisplayName": "Rust3D",
        "CFBundleExecutable": "r3d",
        "CFBundleIconFile": "Rust3D",
        "CFBundlePackageType": "APPL",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version.split("-")[0],
        "LSApplicationCategoryType": "public.app-category.graphics-design",
        "LSMinimumSystemVersion": oldest,
        "NSHighResolutionCapable": True,
        # a double click on a project opens it here. Not as the owner of all such files: cameras of RED name theirs .R3D, too
        "CFBundleDocumentTypes": [{"CFBundleTypeName": "Rust3D project", "CFBundleTypeRole": "Editor", "LSHandlerRank": "Default", "CFBundleTypeIconFile": "Rust3D", "LSItemContentTypes": ["io.github.eedali.rust3d.project"]}],
        "UTExportedTypeDeclarations": [{"UTTypeIdentifier": "io.github.eedali.rust3d.project", "UTTypeDescription": "Rust3D project", "UTTypeConformsTo": ["public.data", "public.content"], "UTTypeTagSpecification": {"public.filename-extension": ["r3d"]}}],
    }))
    # from the inside out: a signature holds what lies in the folder
    for lib in sorted((own / "oidn").glob("*.dylib")):
        run("codesign", "--force", "--sign", "-", lib)
    run("codesign", "--force", "--sign", "-", to)
    run("codesign", "--verify", "--deep", "--strict", to)


def pack(files, root, dist, name, version):
    out = dist / f"{name}.dmg"
    with tempfile.TemporaryDirectory(dir=dist) as w:
        work = Path(w)
        disk = work / "disk"
        disk.mkdir()
        app(files, root, disk / "Rust3D.app", version, work)
        (disk / "Applications").symlink_to("/Applications")
        run("hdiutil", "create", "-volname", "Rust3D", "-srcfolder", disk, "-fs", "HFS+", "-format", "UDZO", "-imagekey", "zlib-level=9", "-ov", out)
        run("hdiutil", "verify", out)
    return [out]
