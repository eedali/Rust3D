"""Fetches Open Image Denoise (Apache-2.0), the library that takes the noise out of pictures, into the folder `oidn`.

    python tools/fetch_oidn.py [folder]

Programs built in this repository find it there. The download is checked against the digest below.
"""
import hashlib, io, platform, shutil, sys, tarfile, urllib.request, zipfile
from pathlib import Path

VERSION = "2.5.1"
FILES = {
    ("Windows", "AMD64"): (f"oidn-{VERSION}.x64.windows.zip", "f11f91bc072a5e3a564515724cb72ab8fcfbc445c84a84c197ff9b16cc01396f"),
    ("Linux", "x86_64"): (f"oidn-{VERSION}.x86_64.linux.tar.gz", "743c3e2aff8c220d5d70fe6cb970fb3d36f2702d2693c61d1d148e404cf37cd6"),
    ("Darwin", "arm64"): (f"oidn-{VERSION}.arm64.macos.tar.gz", "98e0aca8e7ab69e9f4f0191582a500fd8b0d9085d68662f18ab6469e934a6efd"),
    ("Darwin", "x86_64"): (f"oidn-{VERSION}.x86_64.macos.tar.gz", "a4341639005a33ce0d944bd7c771ce34de1465be7eb3189b7c3b5b0064429832"),
}


def main():
    to = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent / "oidn"
    here = (platform.system(), platform.machine())
    if here not in FILES:
        sys.exit(f"no ready package for {here}; see https://www.openimagedenoise.org")
    name, digest = FILES[here]
    url = f"https://github.com/RenderKit/oidn/releases/download/v{VERSION}/{name}"
    print("fetching", url)
    data = urllib.request.urlopen(url).read()
    if hashlib.sha256(data).hexdigest() != digest:
        sys.exit("the download is not the file it should be; nothing was written")
    to.mkdir(parents=True, exist_ok=True)

    # the libraries and the licences, without folders, headers and examples
    def keep(path):
        p = path.split("/")
        return len(p) == 3 and (p[1] in ("bin", "lib") and (p[2].endswith((".dll", ".dylib")) or ".so" in p[2]) or p[1] == "doc" and p[2].endswith(".txt"))

    n = 0
    if name.endswith(".zip"):
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            for i in z.infolist():
                if keep(i.filename):
                    (to / i.filename.split("/")[-1]).write_bytes(z.read(i))
                    n += 1
    else:
        with tarfile.open(fileobj=io.BytesIO(data)) as t:
            for i in t.getmembers():
                if keep(i.name) and (i.isfile() or i.issym()):
                    # a link becomes the file it stands for
                    with t.extractfile(i) as f, open(to / i.name.split("/")[-1], "wb") as o:
                        shutil.copyfileobj(f, o)
                    n += 1
    print(f"{n} files in {to}")


main()
