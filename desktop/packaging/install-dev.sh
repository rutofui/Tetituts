#!/bin/bash
# Installs Tetituts.app into the fixed dev location (see WS-03 contract).
if [ -z "${BASH_VERSION:-}" ] || shopt -oq posix 2>/dev/null; then exec /bin/bash "$0" "$@"; fi
set -euo pipefail

BUNDLE_ID="local.tetituts.desktop"
script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

usage() {
  cat <<'USAGE'
Usage: install-dev.sh <executable|Tetituts.app> [--identity <name>] [--keychain <path>] [--replace]

Installs Tetituts.app into ${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}.
  <executable>       wrapped first with build-macos-app.sh (--identity/--keychain are passed on)
  <Tetituts.app>     used as is (--identity/--keychain are ignored with a warning); its signature is verified
  --identity <name>  code signing identity used when wrapping an executable (default: ad-hoc)
  --keychain <path>  keychain that holds the identity (requires --identity)
  --replace          atomically replace an already installed bundle (refused while it is running)
Exit codes: 0 installed, 1 refused or failed, 2 bad arguments.
USAGE
}

die_usage() { echo "$1" >&2; usage >&2; exit 2; }

identity=""; keychain=""; replace=0; src=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --identity) [[ $# -ge 2 && -n "$2" ]] || die_usage "--identity needs a value"; identity=$2; shift 2 ;;
    --identity=*) identity=${1#*=}; [[ -n "$identity" ]] || die_usage "--identity needs a value"; shift ;;
    --keychain) [[ $# -ge 2 && -n "$2" ]] || die_usage "--keychain needs a value"; keychain=$2; shift 2 ;;
    --keychain=*) keychain=${1#*=}; [[ -n "$keychain" ]] || die_usage "--keychain needs a value"; shift ;;
    --replace) replace=1; shift ;;
    -*) die_usage "Unknown option: $1" ;;
    *) [[ -z "$src" ]] || die_usage "Unexpected extra argument: $1"; src=$1; shift ;;
  esac
done
[[ -n "$src" ]] || die_usage "Expected <executable|Tetituts.app>"
[[ -z "$keychain" || -n "$identity" ]] || die_usage "--keychain requires --identity"

# Prints pids whose command line is exactly "<exe> ..." or "<interpreter> <exe> ..." (fake bundles are scripts).
find_running() {
  local psout pid cmd first rest exe cand
  psout=$(ps -axww -o pid= -o command= 2>/dev/null || true)
  while read -r pid cmd; do
    [[ -n "$pid" && "$pid" != "$$" && "$pid" != "${BASHPID:-}" ]] || continue
    first=${cmd%% *}; rest=${cmd#* }
    for exe in "$@"; do
      if [[ "$cmd" == "$exe" || "$cmd" == "$exe "* ]]; then echo "$pid"; break; fi
      case "${first##*/}" in
        sh|bash|zsh|dash|env|python3|perl)
          if [[ "$cmd" != "$first" && ( "$rest" == "$exe" || "$rest" == "$exe "* ) ]]; then echo "$pid"; break; fi ;;
      esac
    done
  done <<<"$psout"
}

if [[ -d "$src" ]]; then
  case "$src" in *.app|*.app/) ;; *) echo "Directory is not a .app bundle: $src" >&2; exit 2 ;; esac
  src=$(cd "$src" && pwd -P)
  kind=app
elif [[ -f "$src" && -x "$src" ]]; then
  src=$(cd "$(dirname "$src")" && pwd -P)/$(basename "$src")
  kind=exe
else
  echo "Source not found (need an executable file or a .app bundle): $src" >&2; exit 2
fi
if [[ $kind == app ]]; then
  if [[ -n "$identity$keychain" ]]; then
    echo "Warning: --identity/--keychain are ignored for a .app source; its existing signature is used." >&2
  fi
  [[ -f "$src/Contents/Info.plist" ]] || { echo "Not a valid bundle (no Contents/Info.plist): $src" >&2; exit 1; }
  [[ -f "$src/Contents/MacOS/tetituts-desktop" ]] || { echo "Bundle lacks Contents/MacOS/tetituts-desktop: $src" >&2; exit 1; }
  src_id=$(plutil -extract CFBundleIdentifier raw -o - "$src/Contents/Info.plist" 2>/dev/null || true)
  [[ "$src_id" == "$BUNDLE_ID" ]] || { echo "Bundle identifier is '$src_id', expected $BUNDLE_ID: $src" >&2; exit 1; }
fi

dev_home=${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}
[[ "$dev_home" == /* ]] || { echo "TETITUTS_DEV_HOME must be an absolute path: $dev_home" >&2; exit 2; }
dest_logical="$dev_home/Tetituts.app"

check_not_running() {
  local pids
  pids=$(find_running "$dest_logical/Contents/MacOS/tetituts-desktop" "$dest/Contents/MacOS/tetituts-desktop" | sort -u | tr '\n' ' ')
  if [[ -n "${pids// /}" ]]; then
    echo "Installed bundle is running (pid ${pids}). Quit it first: $dest" >&2
    exit 1
  fi
}

mkdir -p "$dev_home"
dev_home=$(cd "$dev_home" && pwd -P)
dest="$dev_home/Tetituts.app"
[[ "$kind" == exe || "$src" != "$dest" ]] || { echo "Source is already the installed bundle: $dest" >&2; exit 1; }

if [[ -e "$dest" || -L "$dest" ]]; then
  [[ $replace -eq 1 ]] || { echo "Already installed (use --replace to overwrite): $dest" >&2; exit 1; }
  check_not_running
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-install.XXXXXX")
stage=$(mktemp -d "$dev_home/.Tetituts.app.tmp.XXXXXX")
cleanup() { rm -rf "$work" "$stage"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

if [[ $kind == exe ]]; then
  build_args=("$src" "$work/out")
  [[ -z "$identity" ]] || build_args+=(--identity "$identity")
  [[ -z "$keychain" ]] || build_args+=(--keychain "$keychain")
  build_out=$(/bin/bash "$script_dir/build-macos-app.sh" "${build_args[@]}") || { echo "build-macos-app.sh failed" >&2; exit 1; }
  echo "$build_out"
  built=$(tail -n 1 <<<"$build_out")
  [[ "$built" == "Created "* ]] || { echo "Unexpected build-macos-app.sh output (no 'Created <path>' last line)" >&2; exit 1; }
  built=${built#Created }
else
  built=$src
fi
[[ -d "$built" ]] || { echo "Built bundle missing: $built" >&2; exit 1; }

/usr/bin/ditto "$built" "$stage/Tetituts.app"
staged="$stage/Tetituts.app"
codesign --verify --deep --strict "$staged" || { echo "Signature verification failed for staged bundle" >&2; exit 1; }
staged_id=$(plutil -extract CFBundleIdentifier raw -o - "$staged/Contents/Info.plist" 2>/dev/null || true)
[[ "$staged_id" == "$BUNDLE_ID" ]] || { echo "Bundle identifier is '$staged_id', expected $BUNDLE_ID" >&2; exit 1; }
[[ -x "$staged/Contents/MacOS/tetituts-desktop" ]] || { echo "Staged bundle lacks executable tetituts-desktop" >&2; exit 1; }

# flags: 0x4 RENAME_EXCL (fresh install), 0x2 RENAME_SWAP (replace); the old bundle then sits in $stage and is removed by the trap.
rename_flag=0x4
if [[ -e "$dest" || -L "$dest" ]]; then
  [[ $replace -eq 1 ]] || { echo "Already installed (use --replace to overwrite): $dest" >&2; exit 1; }
  check_not_running
  rename_flag=0x2
fi
/usr/bin/python3 - "$staged" "$dest" "$rename_flag" <<'PY'
import ctypes, os, sys
fn = ctypes.CDLL(None, use_errno=True).renamex_np
fn.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
fn.restype = ctypes.c_int
if fn(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]), int(sys.argv[3], 16)) != 0:
    e = ctypes.get_errno()
    raise OSError(e, os.strerror(e), sys.argv[2])
PY

codesign --verify --deep --strict "$dest" || { echo "Installed bundle failed verification: $dest" >&2; exit 1; }
inst_id=$(plutil -extract CFBundleIdentifier raw -o - "$dest/Contents/Info.plist" 2>/dev/null || true)
[[ "$inst_id" == "$BUNDLE_ID" ]] || { echo "Installed bundle identifier is '$inst_id', expected $BUNDLE_ID" >&2; exit 1; }

sig=$(codesign -dvv "$dest" 2>&1 || true)
authority=$(grep -m1 '^Authority=' <<<"$sig" | cut -d= -f2- || true)
requirement=$(codesign -d -r- "$dest" 2>&1 | grep '^designated' || true)
echo "Installed: $dest"
echo "Bundle identifier: $inst_id"
if grep -q 'Signature=adhoc' <<<"$sig" || [[ -z "$authority" ]]; then
  echo "Signed by: ad-hoc"
  echo "WARNING: ad-hoc signature. macOS TCC permissions (Accessibility, Input Monitoring, Screen Recording) will NOT persist across builds." >&2
  echo "         Create the local identity (create-dev-identity.sh) and reinstall with --identity \"Tetituts Local Dev\"." >&2
else
  echo "Signed by: $authority"
fi
echo "${requirement:-designated => (unavailable)}"
