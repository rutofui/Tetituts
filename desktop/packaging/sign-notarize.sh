#!/bin/bash
# Signs Tetituts.app with a Developer ID, notarizes it, staples the ticket and verifies it (WS-77, GF-DIST.2).
# Credentials come ONLY from the environment (same names as tauri-cli). Needs a real Apple Developer account: human step H-DIST.
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -euo pipefail

usage() {
  cat <<'EOF2'
Usage: sign-notarize.sh <Tetituts.app> [--entitlements <plist>] [--dry-run]

Signs <Tetituts.app> (Developer ID, hardened runtime, secure timestamp), submits it to Apple notarization and
waits, staples the ticket, then verifies with codesign and spctl.
  --entitlements <plist>  entitlements for codesign (default: entitlements.plist next to this script, if it exists)
  --dry-run               print the commands (secrets masked) without running anything

Environment (required; nothing is read from files or arguments):
  APPLE_SIGNING_IDENTITY  e.g. "Developer ID Application: Name (TEAMID)" or its SHA-1
  notarization, either an App Store Connect API key (preferred; no secret on the command line):
    APPLE_API_KEY         key ID
    APPLE_API_ISSUER      issuer UUID
    APPLE_API_KEY_PATH    path to the AuthKey_<ID>.p8 file
  or an Apple ID:
    APPLE_ID, APPLE_PASSWORD (app-specific password), APPLE_TEAM_ID
If any APPLE_API_* variable is set the API key route is used, otherwise the Apple ID route.
Exit codes: 0 ok, 1 missing env/app or a step failed, 2 bad arguments.
EOF2
}

die_usage() { echo "$1" >&2; usage >&2; exit 2; }

here=$(cd "$(dirname "$0")" && pwd)
dry=0
entitlements=""
positional=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --dry-run) dry=1; shift ;;
    --entitlements)
      [[ $# -ge 2 && -n "$2" ]] || die_usage "--entitlements needs a value"
      entitlements=$2; shift 2 ;;
    --entitlements=*) entitlements=${1#*=}; [[ -n "$entitlements" ]] || die_usage "--entitlements needs a value"; shift ;;
    --) shift; while [[ $# -gt 0 ]]; do positional+=("$1"); shift; done ;;
    -*) die_usage "Unknown option: $1" ;;
    *) positional+=("$1"); shift ;;
  esac
done
[[ ${#positional[@]} -eq 1 ]] || die_usage "Expected exactly one <Tetituts.app>"
app=${positional[0]}
if [[ -z "$entitlements" && -f "$here/entitlements.plist" ]]; then entitlements="$here/entitlements.plist"; fi

# --- credentials: check everything BEFORE touching codesign/xcrun ---
missing=()
need() { [[ -n "${!1:-}" ]] || missing+=("$1"); }
need APPLE_SIGNING_IDENTITY
mode=appleid
if [[ -n "${APPLE_API_KEY:-}${APPLE_API_ISSUER:-}${APPLE_API_KEY_PATH:-}" ]]; then
  mode=apikey
  need APPLE_API_KEY; need APPLE_API_ISSUER; need APPLE_API_KEY_PATH
else
  need APPLE_ID; need APPLE_PASSWORD; need APPLE_TEAM_ID
fi
if [[ ${#missing[@]} -gt 0 ]]; then
  echo "Missing environment variables: ${missing[*]}" >&2
  if [[ $mode == appleid ]]; then
    echo "Notarization needs APPLE_ID + APPLE_PASSWORD + APPLE_TEAM_ID, or APPLE_API_KEY + APPLE_API_ISSUER + APPLE_API_KEY_PATH." >&2
  fi
  echo "Real signing needs an Apple Developer account (human step H-DIST, see README)." >&2
  exit 1
fi
[[ -d "$app" ]] || { echo "Not a bundle directory: $app" >&2; exit 1; }
[[ -z "$entitlements" || -f "$entitlements" ]] || { echo "Entitlements file not found: $entitlements" >&2; exit 1; }
if [[ $mode == apikey && $dry -eq 0 && ! -f "$APPLE_API_KEY_PATH" ]]; then
  echo "APPLE_API_KEY_PATH is not a file: $APPLE_API_KEY_PATH" >&2; exit 1
fi

# --- never sign/notarize a dev-hooks build (GF-DIST: artefacts with test hooks must not ship) ---
# Same patterns as tests/test-dist.sh (single source: hook-markers.txt). Runs in --dry-run too.
markers="$here/hook-markers.txt"
[[ -f "$markers" ]] || { echo "Missing $markers: cannot check for dev-hooks" >&2; exit 1; }
hooks=$(find "$app" -iname '*selftest*' 2>/dev/null | head -n 3 || true)
if [[ -n "$hooks" ]]; then
  echo "Refusing to sign: dev-hooks build (selftest files inside): $hooks" >&2; exit 1
fi
pats=$(grep -Ev '^[[:space:]]*(#|$)' "$markers" || true)
[[ -n "$pats" ]] || { echo "No patterns in $markers: cannot check for dev-hooks" >&2; exit 1; }
# Fail closed: if strings fails (xcrun shim without active CLT/licence) or does not show the always-embedded
# asset key /index.html, we cannot tell, so refuse.
# ponytail: every executable in Contents/MacOS must carry /index.html; a future sidecar needs its own sentinel.
nexe=0
for exe in "$app"/Contents/MacOS/*; do
  [[ -f "$exe" ]] || continue
  nexe=$((nexe + 1))
  strs=$(strings -a "$exe") || { echo "Refusing to sign: cannot run strings on $exe (Xcode CLT/licence?)" >&2; exit 1; }
  hit=$(grep -Eo -e "$pats" <<<"$strs" | head -n 1 || true)
  if [[ -n "$hit" ]]; then
    echo "Refusing to sign: $exe contains dev-hooks marker '$hit'. Rebuild WITHOUT --features dev-hooks." >&2; exit 1
  fi
  grep -qF '/index.html' <<<"$strs" || { echo "Refusing to sign: strings output of $exe is empty or lacks /index.html: cannot check for dev-hooks" >&2; exit 1; }
done
[[ $nexe -gt 0 ]] || { echo "Refusing to sign: no executable in $app/Contents/MacOS" >&2; exit 1; }

# --- run / print (APPLE_PASSWORD is masked in anything printed) ---
show() {
  local a out=""
  for a in "$@"; do
    if [[ -n "${APPLE_PASSWORD:-}" && "$a" == "$APPLE_PASSWORD" ]]; then out+='*** '; else out+="$(printf '%q' "$a") "; fi
  done
  echo "+ ${out% }"
}
run() { show "$@"; [[ $dry -eq 1 ]] || "$@"; }

if [[ $dry -eq 1 ]]; then
  work=/path/to/tmp
else
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
fi
zip="$work/Tetituts-notarize.zip"

sign=(codesign --force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY")
[[ -z "$entitlements" ]] || sign+=(--entitlements "$entitlements")
run "${sign[@]}" "$app"
run ditto -c -k --keepParent "$app" "$zip"

if [[ $mode == apikey ]]; then
  auth=(--key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER")
else
  auth=(--apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID")
fi
submit=(xcrun notarytool submit "$zip" "${auth[@]}" --wait)
if [[ $dry -eq 1 ]]; then
  show "${submit[@]}"
else
  # notarytool can exit 0 for a rejected submission: require an explicit Accepted.
  show "${submit[@]}"
  log="$work/notary.log"
  "${submit[@]}" 2>&1 | tee "$log" || true
  if ! grep -Eq '^[[:space:]]*status:[[:space:]]*Accepted' "$log"; then
    echo "Notarization was not accepted. Fetch the log with: xcrun notarytool log <submission id> <same credentials>" >&2
    exit 1
  fi
fi

run xcrun stapler staple "$app"
run xcrun stapler validate "$app"
run codesign --verify --deep --strict --verbose=2 "$app"
run spctl -a -vv -t exec "$app"
[[ $dry -eq 1 ]] && echo "Dry run: nothing was executed." || echo "Signed, notarized and verified: $app"
