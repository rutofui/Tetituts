"""Compare the application in both Linux packages with the local release build."""

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import tempfile


TAG = b"__TAURI_BUNDLE_TYPE_VAR_"
SECTIONS = (".text", ".rodata", ".eh_frame", ".gcc_except_table", ".data.rel.ro", ".data")
MARKERS = Path(__file__).with_name("hook-markers.txt")


def expected_appimage(compiled, deb):
    """Tauri tags each executable before linuxdeploy adjusts the AppImage RPATH."""
    if compiled.count(TAG + b"UNK") == 1:
        if compiled.replace(TAG + b"UNK", TAG + b"DEB") == deb:
            return compiled.replace(TAG + b"UNK", TAG + b"APP")
    elif TAG + b"UNK" not in compiled:
        # A separate 'tauri bundle --bundles appimage' can leave the APP
        # tag in the output. Require a single, exact substitution at that slot.
        for found in re.finditer(TAG + b"APP", compiled):
            if compiled[:found.start()] + TAG + b"DEB" + compiled[found.end():] == deb:
                return compiled
    raise ValueError("Debian executable differs from the build or has the wrong bundle tag")


def check_assets(label, data, qa):
    if b"/lib/ipc.js" not in data:
        raise ValueError(f"{label} is missing native IPC")
    patterns = [s.strip() for s in MARKERS.read_bytes().splitlines()
                if s.strip() and not s.lstrip().startswith(b"#")]
    if not patterns:
        raise ValueError("No distribution marker patterns")
    for pattern in patterns:
        if re.search(pattern, data):
            raise ValueError(f"{label} contains a test hook or test asset ({pattern!r})")
    if qa and b"/releases/latest/download/latest.json" in data:
        raise ValueError(f"{label} contains a release updater endpoint")


def sections(executable):
    # Always supply a separate output path. Without one, objcopy may rewrite
    # its input even for --dump-section. A missing section must fail the test.
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        args = ["objcopy"]
        for name in SECTIONS:
            args.extend(["--dump-section", f"{name}={work / name}"])
        subprocess.run([*args, executable, work / "unused"], check=True)
        result = {}
        for name in SECTIONS:
            data = (work / name).read_bytes()
            if not data:
                raise ValueError(f"Empty ELF section {name}")
            result[name] = hashlib.sha256(data).digest()
        return result


def verify(compiled, deb, image, qa):
    deb_bytes = deb.read_bytes()
    expected = expected_appimage(compiled.read_bytes(), deb_bytes)
    check_assets("Debian package", deb_bytes, qa)
    check_assets("AppImage", image.read_bytes(), qa)
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "expected"
        source.write_bytes(expected)
        reference, actual = sections(source), sections(image)
    for name in SECTIONS:
        if reference[name] != actual[name]:
            raise ValueError(f"AppImage differs from the build in ELF section {name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiled", type=Path, help="executable from the same Tauri build")
    parser.add_argument("deb", type=Path, help="executable extracted from the .deb")
    parser.add_argument("image", type=Path, help="executable extracted from the AppImage")
    parser.add_argument("--qa", action="store_true", help="require the release updater to be absent")
    args = parser.parse_args()
    try:
        verify(args.compiled, args.deb, args.image, args.qa)
    except (ValueError, OSError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"Linux package check failed: {exc}\n")
    print("Debian executable and AppImage application sections match the release build.")
