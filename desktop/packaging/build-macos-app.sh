#!/bin/bash
# Wraps a built executable into Tetituts.app.
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: build-macos-app.sh <executable> <output-directory> [--bundle-version X.Y.Z] [--identity <name>] [--keychain <path>] [--replace]

Wraps <executable> into <output-directory>/Tetituts.app and signs it.
  --bundle-version X.Y.Z  version for both Info.plist fields (default: desktop/Cargo.toml)
  --identity <name>  sign with this code signing identity (default: ad-hoc)
  --keychain <path>  keychain to search for the identity (requires --identity)
  --replace          atomically replace an existing Tetituts.app
Last line of stdout on success: Created <absolute path to Tetituts.app>
EOF
}

die_usage() {
  echo "$1" >&2
  usage >&2
  exit 2
}

identity=""
keychain=""
bundle_version=""
replace=0
positional=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --bundle-version)
      [[ $# -ge 2 && -n "$2" ]] || die_usage "--bundle-version needs a value"
      bundle_version=$2; shift 2 ;;
    --bundle-version=*) bundle_version=${1#*=}; [[ -n "$bundle_version" ]] || die_usage "--bundle-version needs a value"; shift ;;
    --identity)
      [[ $# -ge 2 && -n "$2" ]] || die_usage "--identity needs a value"
      identity=$2; shift 2 ;;
    --identity=*) identity=${1#*=}; [[ -n "$identity" ]] || die_usage "--identity needs a value"; shift ;;
    --keychain)
      [[ $# -ge 2 && -n "$2" ]] || die_usage "--keychain needs a value"
      keychain=$2; shift 2 ;;
    --keychain=*) keychain=${1#*=}; [[ -n "$keychain" ]] || die_usage "--keychain needs a value"; shift ;;
    --replace) replace=1; shift ;;
    --) shift; while [[ $# -gt 0 ]]; do positional+=("$1"); shift; done ;;
    -*) die_usage "Unknown option: $1" ;;
    *) positional+=("$1"); shift ;;
  esac
done

[[ ${#positional[@]} -eq 2 ]] || die_usage "Expected <executable> and <output-directory>"
[[ -z "$keychain" || -n "$identity" ]] || die_usage "--keychain requires --identity"

desktop=$(cd "$(dirname "$0")/.." && pwd -P)
if [[ -z "$bundle_version" ]]; then
  # Xcode's Python may predate tomllib. Only accept the literal package
  # version, never an unrelated dependency or the core crate's version.
  bundle_version=$(awk -F '"' '
    /^\[/ { package_section = ($0 ~ /^\[package\][[:space:]]*$/) }
    package_section && /^version[[:space:]]*=[[:space:]]*"/ { print $2; exit }
  ' "$desktop/Cargo.toml")
fi
version_pattern='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
[[ "$bundle_version" =~ $version_pattern ]] || die_usage "Expected a numeric bundle version (--bundle-version X.Y.Z)"

binary_arg=${positional[0]}
[[ -f "$binary_arg" && -x "$binary_arg" ]] || { echo "Executable not found or not executable: $binary_arg" >&2; exit 1; }
binary=$(cd "$(dirname "$binary_arg")" && pwd)/$(basename "$binary_arg")
output_dir=${positional[1]}
mkdir -p "$output_dir"
output_dir=$(cd "$output_dir" && pwd -P)
app_name="Tetituts.app"
app_path="$output_dir/$app_name"

if [[ $replace -eq 0 ]]; then
  [[ ! -e "$app_path" && ! -L "$app_path" ]] || { echo "Refusing to overwrite (use --replace): $app_path" >&2; exit 1; }
fi

stage=$(mktemp -d "$output_dir/.Tetituts.app.tmp.XXXXXX")
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT

app="$stage/$app_name"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 644 "$desktop/icons/icon.icns" "$app/Contents/Resources/icon.icns"
exe_name="tetituts-desktop"
install -m 755 "$binary" "$app/Contents/MacOS/$exe_name"

/usr/bin/python3 - "$app/Contents/Info.plist" "$exe_name" "$bundle_version" <<'PY'
import plistlib
import sys

path, executable, version = sys.argv[1:]
info = {
    "CFBundleDevelopmentRegion": "en",
    "CFBundleDisplayName": "Tetituts",
    "CFBundleExecutable": executable,
    "CFBundleIconFile": "icon.icns",
    "CFBundleIdentifier": "local.tetituts.desktop",
    "CFBundleInfoDictionaryVersion": "6.0",
    "CFBundleName": "Tetituts",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": version,
    "CFBundleVersion": version,
    "LSMinimumSystemVersion": "11.0",
    "NSHighResolutionCapable": True,
    "NSAppleEventsUsageDescription": "Tetituts asks Finder which local folder is under the file pointer when you drop files from another computer.",
    "NSLocalNetworkUsageDescription": "Tetituts discovers and connects to your other computers on the local network to share the mouse, keyboard, clipboard, and files.",
    "NSBonjourServices": ["_tetituts._tcp"],
    "NSBluetoothAlwaysUsageDescription": "Tetituts can connect to your other computers over Bluetooth when no network connection is available.",
}
with open(path, "wb") as plist:
    plistlib.dump(info, plist, fmt=plistlib.FMT_XML, sort_keys=True)
PY

# codesign matches --sign names as substrings ("Dev" is ambiguous next to "Dev 2"), so a name is resolved to the SHA-1 of the
# one identity whose common name is exactly that name. A 40-hex value is used as is.
resolve_identity() {
  local want=$1 out line sha cn_found found=()
  local re='^[[:space:]]*[0-9]+\)[[:space:]]+([0-9A-Fa-f]{40})[[:space:]]+"(.*)"'
  if [[ "$want" =~ ^[0-9A-Fa-f]{40}$ ]]; then echo "$want"; return 0; fi
  if [[ -n "$keychain" ]]; then
    out=$(/usr/bin/security find-identity -p codesigning "$keychain" </dev/null 2>/dev/null || true)
  else
    out=$(/usr/bin/security find-identity -p codesigning </dev/null 2>/dev/null || true)
  fi
  while IFS= read -r line; do
    if [[ "$line" =~ $re ]]; then
      sha=${BASH_REMATCH[1]}; cn_found=${BASH_REMATCH[2]}
      if [[ "$cn_found" == "$want" ]]; then
        case " ${found[*]-} " in *" $sha "*) ;; *) found+=("$sha") ;; esac
      fi
    fi
  done <<<"$out"
  if [[ ${#found[@]} -eq 0 ]]; then
    echo "No code signing identity named exactly '$want' found${keychain:+ in $keychain}." >&2
    return 1
  elif [[ ${#found[@]} -gt 1 ]]; then
    echo "Ambiguous: ${#found[@]} code signing identities are named exactly '$want' (${found[*]}); pass the SHA-1 of the right one as --identity." >&2
    return 1
  fi
  echo "${found[0]}"
}

sign_args=(--force --deep --timestamp=none)
if [[ -n "$identity" ]]; then
  sign_sha=$(resolve_identity "$identity") || exit 1
  sign_args+=(--sign "$sign_sha")
  [[ -z "$keychain" ]] || sign_args+=(--keychain "$keychain")
else
  sign_args+=(--sign -)
fi
codesign "${sign_args[@]}" "$app"
codesign --verify --deep --strict --verbose=2 "$app"

if [[ -n "$identity" ]]; then
  requirement=$(codesign -d -r- "$app" 2>&1) || { echo "Cannot read designated requirement" >&2; exit 1; }
  if grep -q 'cdhash' <<<"$requirement"; then
    echo "Designated requirement contains cdhash (identity '$identity' did not produce a stable signature):" >&2
    echo "$requirement" >&2
    exit 1
  fi
fi

# flags: 0x4 RENAME_EXCL (new bundle), 0x2 RENAME_SWAP (replace existing)
rename_flag=0x4
if [[ $replace -eq 1 && ( -e "$app_path" || -L "$app_path" ) ]]; then
  rename_flag=0x2
fi
/usr/bin/python3 - "$app" "$app_path" "$rename_flag" <<'PY'
import ctypes
import os
import sys

renamex_np = ctypes.CDLL(None, use_errno=True).renamex_np
renamex_np.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
renamex_np.restype = ctypes.c_int
if renamex_np(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]), int(sys.argv[3], 16)) != 0:
    error = ctypes.get_errno()
    raise OSError(error, os.strerror(error), sys.argv[2])
PY
# After a swap the old bundle sits in $stage and is removed by the trap.
echo "Created $app_path"
