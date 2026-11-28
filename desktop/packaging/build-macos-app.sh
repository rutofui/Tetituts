#!/bin/bash
set -euo pipefail

usage() {
  echo "Usage: $0 <built-executable> <output-directory>" >&2
  exit 2
}

[[ $# -eq 2 ]] || usage

binary=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
output_dir=$2
mkdir -p "$output_dir"
output_dir=$(cd "$output_dir" && pwd -P)
app_name="Tetituts.app"
app_path="$output_dir/$app_name"

[[ -f "$binary" && -x "$binary" ]] || { echo "Executable not found or not executable: $binary" >&2; exit 1; }
[[ ! -e "$app_path" && ! -L "$app_path" ]] || { echo "Refusing to overwrite: $app_path" >&2; exit 1; }

stage=$(mktemp -d "$output_dir/.Tetituts.app.tmp.XXXXXX")
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT

app="$stage/$app_name"
mkdir -p "$app/Contents/MacOS"
exe_name="tetituts-desktop"
install -m 755 "$binary" "$app/Contents/MacOS/$exe_name"

python3 - "$app/Contents/Info.plist" "$exe_name" <<'PY'
import plistlib
import sys

path, executable = sys.argv[1:]
info = {
    "CFBundleDevelopmentRegion": "en",
    "CFBundleDisplayName": "Tetituts",
    "CFBundleExecutable": executable,
    "CFBundleIdentifier": "local.tetituts.desktop",
    "CFBundleInfoDictionaryVersion": "6.0",
    "CFBundleName": "Tetituts",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": "0.1.0",
    "CFBundleVersion": "0.1.0",
}
with open(path, "wb") as plist:
    plistlib.dump(info, plist, fmt=plistlib.FMT_XML, sort_keys=True)
PY

codesign --force --deep --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"
python3 - "$app" "$app_path" <<'PY'
import ctypes
import os
import sys

renamex_np = ctypes.CDLL(None, use_errno=True).renamex_np
renamex_np.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
renamex_np.restype = ctypes.c_int
if renamex_np(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]), 0x4) != 0:
    error = ctypes.get_errno()
    raise OSError(error, os.strerror(error), sys.argv[2])
PY
echo "Created $app_path"
