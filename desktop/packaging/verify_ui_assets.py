"""Check the Tauri asset keys in the executable that is being packaged."""

import argparse
from pathlib import Path
import subprocess
import tempfile


UI = Path(__file__).resolve().parents[1] / "ui"
ENTRY_POINTS = {"index.html", "app.js", "lib/ipc.js", "style/base.css",
                "identify.html", "identify.js"}
TEST_ASSETS = {"selftest.html", "selftest.js", "lib/fixtures.js", "lib/native-ipc.js"}


def runtime_paths(directory=UI):
    """Follow desktop/build.rs, including the native transport's public name."""
    paths = set()
    for item in directory.rglob("*"):
        name = item.relative_to(directory).as_posix()
        if item.is_symlink():
            raise ValueError(f"Unexpected link in UI: {name}")
        if not item.is_file() or name.startswith("selftest."):
            continue
        if name in {"lib/fixtures.js", "lib/ipc.js", "package.json"}:
            continue
        paths.add("lib/ipc.js" if name == "lib/native-ipc.js" else name)
    missing = ENTRY_POINTS - paths
    if missing:
        raise ValueError("Incomplete UI source: " + ", ".join(sorted(missing)))
    return paths


def check_keys(data, paths, label):
    # Check the packaged keys, not the build output directory. The latter can
    # contain files left by another revision or a dev-hooks build.
    missing = sorted(name for name in paths if ("/" + name).encode() not in data)
    if missing:
        raise ValueError(f"{label} is missing runtime assets: " + ", ".join(missing))
    extra = sorted(name for name in TEST_ASSETS if ("/" + name).encode() in data)
    if extra:
        raise ValueError(f"{label} contains non-distribution assets: " + ", ".join(extra))


def verify(executable, universal=False):
    paths = runtime_paths()
    if not universal:
        check_keys(executable.read_bytes(), paths, executable.name)
        return
    # A valid slice can hide missing keys on the other architecture.
    with tempfile.TemporaryDirectory() as folder:
        for arch in ("arm64", "x86_64"):
            output = Path(folder) / arch
            subprocess.run(["lipo", str(executable.resolve()), "-thin", arch,
                            "-output", str(output)], check=True)
            check_keys(output.read_bytes(), paths, f"{executable.name} ({arch})")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--universal", action="store_true", help="check both macOS architectures")
    parser.add_argument("executable", type=Path)
    args = parser.parse_args()
    try:
        verify(args.executable, args.universal)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Desktop UI check failed: {error}\n")
    print(f"Verified runtime asset keys in {args.executable.name}")
