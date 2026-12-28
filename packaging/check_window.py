"""Checks both desktop entries in the Linux archive.

Runs FileWiz's own check of its window on Windows: tabs, filter, sort, Back, Forward and previews.

GitHub's Windows machines have no OpenGL driver. Mesa's software driver goes next to a copy of the
program, so that it never ends up in a download.
"""
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
MESA = "https://github.com/mmozeiko/build-mesa/releases/download/26.3.2/mesa-llvmpipe-{0}-26.3.2.7z"
KINDS = {
    "windows-x64": ("x64", "904093888e5ddd8a07388929341a75499f45ff6c5c2927fe2ad071a6ad004de8"),
    "windows-arm64": ("arm64", "b71d3817287eb3ef0f4306b777f68a11e3674e9c1e869e5c83717b60adc15576"),
}


def main(system):
    if system == "linux-x64":
        # BuildWiz already opens the AppImage and installs the DEB and RPM.
        # Also check that the portable archive keeps the separate viewer.
        entries = ROOT / "packaging/linux/share/applications"
        with tarfile.open(ROOT / "dist" / f"FileWiz-{system}.tar.gz") as bundle:
            for name in ("com.batchrouter.FileWiz.desktop", "filewiz-view.desktop"):
                entry = entries / name
                subprocess.run(["desktop-file-validate", entry], check=True)
                member = bundle.getmember(f"share/applications/{name}")
                if not member.isfile() or bundle.extractfile(member).read() != entry.read_bytes():
                    sys.exit(f"The archive changed {name}.")
        print("FileWiz and its Viewer kept their desktop entries.")
        return

    processor, digest = KINDS[system]
    pictures = [ROOT / "evidence" / name for name in ("filewiz.png", "filewiz-preview.png", "filewiz-split.png")]
    pictures[0].parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        folder = Path(folder)
        shutil.unpack_archive(ROOT / "dist" / f"FileWiz-{system}.zip", folder)
        with urllib.request.urlopen(MESA.format(processor), timeout=300) as answer:
            driver = answer.read()
        if hashlib.sha256(driver).hexdigest() != digest:
            sys.exit("The software OpenGL driver is not the one this check knows.")
        (folder / "mesa.7z").write_bytes(driver)
        subprocess.run(["7z", "e", folder / "mesa.7z", "opengl32.dll", f"-o{folder}", "-y"],
                       check=True, stdout=subprocess.DEVNULL)
        if not (folder / "opengl32.dll").is_file():
            sys.exit("The software OpenGL driver has no opengl32.dll.")
        subprocess.run([folder / "filewiz.exe", ROOT, "--verify-files"], cwd=ROOT, check=True, timeout=90)
    for picture in pictures:
        if not picture.is_file() or not picture.stat().st_size:
            sys.exit(f"FileWiz did not make {picture.name}.")
    print("FileWiz showed its folders and previews.")


main(*sys.argv[1:])
