"""Packages for Linux out of the folder that `tools/release.py` has filled: .tar.gz, .deb, .rpm, a package for Arch and an
AppImage. Called by it; what is made depends on the tools that are there:

    .tar.gz, .deb     nothing but Python
    .rpm              rpmbuild
    .pkg.tar.zst      makepkg (Arch and its relatives)
    .AppImage         appimagetool, in the PATH or named by APPIMAGETOOL (https://github.com/AppImage/appimagetool)

A program runs on systems whose C library is as new as that of the system it was built on, or newer. Packages for everybody
are built on an old one, such as Ubuntu 22.04.
"""
import gzip, io, os, re, shutil, struct, subprocess, tarfile, tempfile
from pathlib import Path

ABOUT = "3D and 2D studio: modelling, materials, animation, rendering, video"
TEXT = "Rust3D models, textures, animates, renders and edits films. Everything done in its window is a command that scripts and agents can use as well."
SITE = "https://github.com/eedali/Rust3D"
HOME = "usr/lib/rust3d"
DESKTOP = """[Desktop Entry]
Type=Application
Name=Rust3D
Comment=3D and 2D studio
Comment[de]=3D- und 2D-Studio
Exec=r3d %f
Icon=rust3d
Terminal=false
Categories=Graphics;3DGraphics;
MimeType=application/x-rust3d;
StartupWMClass=Rust3D
StartupNotify=true
"""
MIME = """<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
	<mime-type type="application/x-rust3d">
		<comment>Rust3D project</comment>
		<glob pattern="*.r3d"/>
	</mime-type>
</mime-info>
"""


def glibc(exe):
    """The oldest C library the program and what lies beside it run with."""
    b = exe.read_bytes()
    return max((tuple(map(int, v.split(b"."))) for v in re.findall(rb"GLIBC_(\d+\.\d+)", b)), default=(2, 17))


def icons(file, to):
    """The pictures of the icon for Windows, each in the folder of its size."""
    b = file.read_bytes()
    for i in range(struct.unpack_from("<H", b, 4)[0]):
        wide, size, at = struct.unpack_from("<B7xII", b, 6 + 16 * i)
        if b[at:at + 4] == b"\x89PNG":
            d = to / f"{wide or 256}x{wide or 256}" / "apps"
            d.mkdir(parents=True)
            (d / "rust3d.png").write_bytes(b[at:at + size])


def tree(files, root, to):
    """The places of an installed program."""
    home = to / HOME
    shutil.copytree(files, home)
    (home / "r3d").chmod(0o755)
    for d in ("usr/bin", "usr/share/applications", "usr/share/mime/packages"):
        (to / d).mkdir(parents=True)
    (to / "usr/bin/r3d").symlink_to("../lib/rust3d/r3d")
    (to / "usr/share/applications/Rust3D.desktop").write_text(DESKTOP, encoding="utf-8")
    (to / "usr/share/mime/packages/rust3d.xml").write_text(MIME, encoding="utf-8")
    icons(root / "apps/r3d/icon.ico", to / "usr/share/icons/hicolor")
    for p in [to, *to.rglob("*")]:
        if not p.is_symlink():
            p.chmod(0o755 if p.is_dir() or os.access(p, os.X_OK) else 0o644)


def root_owned(i):
    (i.uid, i.gid, i.uname, i.gname) = (0, 0, "root", "root")
    return i


def tar(folder, name, out):
    with tarfile.open(out, "w:gz", compresslevel=9) as t:
        t.add(folder, name, filter=root_owned)


def deb(at, dist, version, libc):
    size = sum(f.lstat().st_size for f in at.rglob("*") if not f.is_dir()) // 1024
    control = f"""Package: rust3d
Version: {version.replace("-", "~")}
Architecture: amd64
Maintainer: Rust3D <{SITE}>
Installed-Size: {size}
Depends: libc6 (>= {libc}), libstdc++6, libgcc-s1, libasound2t64 | libasound2, libvulkan1, libxkbcommon0, ffmpeg (>= 7:5.1)
Recommends: mesa-vulkan-drivers, libwayland-client0, libx11-6, libxcursor1, libxi6, libxkbcommon-x11-0, xdg-desktop-portal, python3
Section: graphics
Priority: optional
Homepage: {SITE}
Description: {ABOUT}
 {TEXT}
"""

    def packed(add):
        b = io.BytesIO()
        with gzip.GzipFile(fileobj=b, mode="wb", mtime=0) as z, tarfile.open(fileobj=z, mode="w", format=tarfile.GNU_FORMAT) as t:
            add(t)
        return b.getvalue()

    def about(t):
        i = root_owned(tarfile.TarInfo("./control"))
        (i.size, i.mode) = (len(control.encode()), 0o644)
        t.addfile(i, io.BytesIO(control.encode()))

    out = dist / f"rust3d_{version}_amd64.deb"
    with open(out, "wb") as f:
        f.write(b"!<arch>\n")
        for name, data in (("debian-binary", b"2.0\n"), ("control.tar.gz", packed(about)), ("data.tar.gz", packed(lambda t: t.add(at, ".", filter=root_owned)))):
            f.write(f"{name:<16}{0:<12}{0:<6}{0:<6}{'100644':<8}{len(data):<10}`\n".encode() + data + b"\n" * (len(data) % 2))
    return out


def rpm(at, dist, version, work):
    # its own finder names the libraries the program is linked with; those that are opened later are named here
    private = r"^/usr/lib/rust3d/oidn/.*$"
    spec = work / "rust3d.spec"
    spec.write_text(f"""%global __provides_exclude_from {private}
%global __requires_exclude_from {private}
%global __requires_exclude ^/usr/bin/(env|python.*)$
%global debug_package %{{nil}}
%global __os_install_post %{{nil}}
%global _build_id_links none
Name: rust3d
Version: {version.replace("-", "~")}
Release: 1
Summary: {ABOUT}
License: MIT OR Apache-2.0
URL: {SITE}
Requires: libvulkan.so.1()(64bit), libxkbcommon.so.0()(64bit), /usr/bin/ffmpeg, /usr/bin/ffprobe
Recommends: mesa-vulkan-drivers, xdg-desktop-portal, python3
%description
{TEXT}
%install
mkdir -p %{{buildroot}}
cp -a "{at}/." %{{buildroot}}/
%files
%defattr(-,root,root,-)
/usr/bin/r3d
/{HOME}
/usr/share/applications/Rust3D.desktop
/usr/share/mime/packages/rust3d.xml
/usr/share/icons/hicolor/*/apps/rust3d.png
""", encoding="utf-8")
    top = work / "rpm"
    subprocess.run(["rpmbuild", "-bb", "--quiet", "--target", "x86_64", "--define", f"_topdir {top}", str(spec)], check=True)
    made = next(top.rglob("*.rpm"))
    return Path(shutil.copy2(made, dist / made.name))


def arch(at, dist, version, libc, work):
    to = work / "arch"
    to.mkdir()
    (to / "PKGBUILD").write_text(f"""pkgname=rust3d-bin
pkgver={version.replace("-", "_")}
pkgrel=1
pkgdesc="{ABOUT}"
arch=(x86_64)
url="{SITE}"
license=('MIT OR Apache-2.0')
depends=('glibc>={libc}' 'libstdc++' libgcc alsa-lib vulkan-icd-loader libxkbcommon ffmpeg)
optdepends=('vulkan-driver: for the graphics card' 'python: add-ons and scripts' 'xdg-desktop-portal: dialogs for files')
provides=(rust3d)
conflicts=(rust3d)
options=(!strip !debug)
package() {{
	cp -a "{at}/." "$pkgdir/"
}}
""", encoding="utf-8")
    env = {**os.environ, "PKGDEST": str(dist), "PKGEXT": ".pkg.tar.zst", "BUILDDIR": str(to / "build")}
    # nothing is compiled: what the program needs has to be there only where it is installed
    subprocess.run(["makepkg", "-f", "--nodeps", "--noconfirm"], cwd=to, env=env, check=True)
    return next(dist.glob("rust3d-bin-*.pkg.tar.zst"))


def appimage(at, dist, name, work, tool):
    to = work / "Rust3D.AppDir"
    shutil.copytree(at, to, symlinks=True)
    shutil.copy2(to / "usr/share/applications/Rust3D.desktop", to)
    shutil.copy2(to / "usr/share/icons/hicolor/256x256/apps/rust3d.png", to)
    (to / ".DirIcon").symlink_to("rust3d.png")
    run = to / "AppRun"
    run.write_text(f'#!/bin/sh\nexec "$(dirname "$(readlink -f "$0")")/{HOME}/r3d" "$@"\n', encoding="utf-8")
    run.chmod(0o755)
    out = dist / f"{name}.AppImage"
    # the tool is an AppImage itself, and not every system can open those
    subprocess.run([tool, "--no-appstream", str(to), str(out)], env={**os.environ, "ARCH": "x86_64", "APPIMAGE_EXTRACT_AND_RUN": "1"}, check=True)
    out.chmod(0o755)
    return out


def pack(files, root, dist, name, version):
    """Every package there are tools for. Gives the files."""
    libc = ".".join(map(str, glibc(files / "r3d")))
    print(f"needs glibc {libc} or newer")
    out = [dist / f"{name}.tar.gz"]
    tar(files, name, out[0])
    with tempfile.TemporaryDirectory(dir=dist) as w:
        work = Path(w)
        at = work / "tree"
        tree(files, root, at)
        out.append(deb(at, dist, version, libc))
        if shutil.which("rpmbuild"):
            out.append(rpm(at, dist, version, work))
        else:
            print("no .rpm: rpmbuild is not there")
        if shutil.which("makepkg"):
            out.append(arch(at, dist, version, libc, work))
        else:
            print("no package for Arch: makepkg is not there")
        if tool := os.environ.get("APPIMAGETOOL") or shutil.which("appimagetool"):
            out.append(appimage(at, dist, name, work, tool))
        else:
            print("no .AppImage: appimagetool is not there")
    return out
