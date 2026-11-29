#!/bin/bash
# Runs the installed Tetituts.app in self-test mode through LaunchServices and judges its report (see WS-03 contract, K-LAPORAN).
if [ -z "${BASH_VERSION:-}" ] || shopt -oq posix 2>/dev/null; then exec /bin/bash "$0" "$@"; fi
set -euo pipefail

BUNDLE_ID="local.tetituts.desktop"
DEFAULT_IDENTITY="Tetituts Local Dev"

usage() {
  cat <<'USAGE'
Usage: selftest.sh [--expect-identity <name> | --allow-adhoc] [--timeout <seconds>] <mode> [VAR=value ...]

Launches the installed bundle with `open -n -W [--env VAR=value]... <app> --args --self-test <mode> --report <file>`
(never executes the binary directly, so TCC attribution stays with the bundle) and reads the JSON report.
  --expect-identity <name>  required first Authority of the signature (default: "Tetituts Local Dev")
                            Unless --allow-adhoc, the bundle's designated requirement must also pin the SHA-1 of the identity with that
                            exact name (looked up with security find-identity; set TETITUTS_KEYCHAIN=<path> to search only that keychain)
  --allow-adhoc             accept an ad-hoc (or any valid) signature instead; for tests with fake bundles
  --timeout <seconds>       default 240; on expiry the app is killed and the exit code is 3
  <mode>                    [a-z-]+, passed to the app as is
Report: {"version":1,"mode":"..","actions":[{"name":"..","status":"pass|fail|skip","detail":".."}]}
Exit codes: 0 all actions pass, 1 some action failed, 2 prerequisite or argument error,
            3 report missing/invalid/empty or timeout, 4 no failure but some skip (inconclusive, NOT a pass).
USAGE
}

die_usage() { echo "$1" >&2; usage >&2; exit 2; }

expect_identity=""; allow_adhoc=0; timeout_s=240; mode=""; vars=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --expect-identity) [[ $# -ge 2 && -n "$2" ]] || die_usage "--expect-identity needs a value"; expect_identity=$2; shift 2 ;;
    --expect-identity=*) expect_identity=${1#*=}; [[ -n "$expect_identity" ]] || die_usage "--expect-identity needs a value"; shift ;;
    --allow-adhoc) allow_adhoc=1; shift ;;
    --timeout) [[ $# -ge 2 ]] || die_usage "--timeout needs a value"; timeout_s=$2; shift 2 ;;
    --timeout=*) timeout_s=${1#*=}; shift ;;
    --*) die_usage "Unknown option: $1" ;;
    [A-Za-z_]*=*)
      [[ -n "$mode" ]] || die_usage "VAR=value given before <mode>: ${1%%=*}"
      [[ "$1" =~ ^[A-Za-z_][A-Za-z0-9_]*= ]] || die_usage "Invalid VAR name: ${1%%=*}"
      vars+=("$1"); shift ;;
    *=*|-*) die_usage "Invalid argument: ${1%%=*}" ;;
    *) [[ -z "$mode" ]] || die_usage "Unexpected extra argument: $1"; mode=$1; shift ;;
  esac
done
[[ -n "$mode" ]] || die_usage "Expected <mode>"
[[ "$mode" =~ ^[a-z-]+$ ]] || die_usage "Invalid mode (use [a-z-]+): $mode"
[[ "$timeout_s" =~ ^[0-9]+$ ]] && (( 10#$timeout_s >= 1 )) || die_usage "Invalid --timeout (positive integer seconds): $timeout_s"
timeout_s=$((10#$timeout_s))
if [[ $allow_adhoc -eq 1 && -n "$expect_identity" ]]; then die_usage "--allow-adhoc and --expect-identity are mutually exclusive"; fi
[[ -n "$expect_identity" ]] || expect_identity=$DEFAULT_IDENTITY

# Prints pids whose command line is exactly "<exe> ..." or "<interpreter> <exe> ..." (fake bundles are scripts).
find_running() {
  local psout pid cmd first rest exe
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

dev_home=${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}
app_logical="$dev_home/Tetituts.app"
[[ -d "$app_logical" ]] || { echo "Prerequisite failed: no installed bundle at $app_logical (run install-dev.sh)" >&2; exit 2; }
app=$(cd "$app_logical" && pwd -P)
exes=("$app/Contents/MacOS/tetituts-desktop" "$app_logical/Contents/MacOS/tetituts-desktop")

bid=$(plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist" 2>/dev/null || true)
[[ "$bid" == "$BUNDLE_ID" ]] || { echo "Prerequisite failed: bundle identifier is '$bid', expected $BUNDLE_ID" >&2; exit 2; }
codesign --verify --deep --strict "$app" 2>/dev/null || { echo "Prerequisite failed: codesign --verify --deep --strict fails for $app" >&2; exit 2; }
sig=$(codesign -dvv "$app" 2>&1 || true)
authority=$(grep -m1 '^Authority=' <<<"$sig" | cut -d= -f2- || true)
if grep -q 'Signature=adhoc' <<<"$sig" || [[ -z "$authority" ]]; then
  signer="ad-hoc"
  if [[ $allow_adhoc -ne 1 ]]; then
    echo "Prerequisite failed: bundle is ad-hoc signed; expected identity '$expect_identity' (use --allow-adhoc only for tests)." >&2
    exit 2
  fi
else
  signer=$authority
  if [[ $allow_adhoc -ne 1 && "$authority" != "$expect_identity" ]]; then
    echo "Prerequisite failed: bundle signed by '$authority', expected '$expect_identity'." >&2
    exit 2
  fi
fi
if [[ $allow_adhoc -ne 1 ]]; then
  # TCC grants are bound to the designated requirement (certificate leaf hash), not to the name. A bundle signed by another
  # certificate with the same CN (identity recreated) must be rejected as a prerequisite error, not reported as a TCC failure.
  id_out=$(/usr/bin/security find-identity -p codesigning ${TETITUTS_KEYCHAIN:+"$TETITUTS_KEYCHAIN"} </dev/null 2>/dev/null || true)
  want_shas=()
  id_re='^[[:space:]]*[0-9]+\)[[:space:]]+([0-9A-Fa-f]{40})[[:space:]]+"(.*)"'
  while IFS= read -r id_line; do
    if [[ "$id_line" =~ $id_re && "${BASH_REMATCH[2]}" == "$expect_identity" ]]; then
      case " ${want_shas[*]-} " in *" ${BASH_REMATCH[1]} "*) ;; *) want_shas+=("${BASH_REMATCH[1]}") ;; esac
    fi
  done <<<"$id_out"
  if [[ ${#want_shas[@]} -eq 0 ]]; then
    echo "Prerequisite failed: no code signing identity named exactly '$expect_identity' found${TETITUTS_KEYCHAIN:+ in $TETITUTS_KEYCHAIN}; cannot check the bundle's certificate." >&2
    exit 2
  elif [[ ${#want_shas[@]} -gt 1 ]]; then
    echo "Prerequisite failed: ambiguous, ${#want_shas[@]} identities are named exactly '$expect_identity' (${want_shas[*]}); remove duplicates." >&2
    exit 2
  fi
  want_sha=$(tr 'A-F' 'a-f' <<<"${want_shas[0]}")
  dr_text=$(codesign -d -r- "$app" 2>&1 || true)
  have_sha=$(tr 'A-Z' 'a-z' <<<"$dr_text" | sed -n 's/.*certificate leaf = h"\([0-9a-f]\{40\}\)".*/\1/p' | head -1)
  if [[ "$have_sha" != "$want_sha" ]]; then
    echo "Prerequisite failed: bundle's designated requirement pins certificate SHA-1 '${have_sha:-none}', but the current identity '$expect_identity' has SHA-1 '$want_sha'. Build/install again with the current identity (TCC permissions are bound to the old certificate)." >&2
    exit 2
  fi
  signer="$signer (SHA-1 $want_sha)"
fi
running=$(find_running "${exes[@]}" | sort -u | tr '\n' ' ')
[[ -z "${running// /}" ]] || { echo "Prerequisite failed: installed bundle is already running (pid $running)" >&2; exit 2; }

report_dir=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-selftest.XXXXXX")
report="$report_dir/report.json"
open_pid=""; keep_dir=0

kill_app() {
  local pids i
  pids=$(find_running "${exes[@]}" | sort -u | tr '\n' ' ')
  [[ -n "${pids// /}" ]] || return 0
  kill -TERM $pids 2>/dev/null || true
  for i in 1 2 3 4 5 6 7 8 9 10; do
    sleep 0.2
    pids=$(find_running "${exes[@]}" | sort -u | tr '\n' ' ')
    [[ -n "${pids// /}" ]] || return 0
  done
  kill -KILL $pids 2>/dev/null || true
}
cleanup() {
  if [[ -n "$open_pid" ]] && kill -0 "$open_pid" 2>/dev/null; then
    kill -TERM "$open_pid" 2>/dev/null || true
    kill_app
  fi
  if [[ $keep_dir -eq 0 ]]; then rm -rf "$report_dir"; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

echo "Self-test: mode=$mode bundle=$app signer=$signer timeout=${timeout_s}s"
echo "Report: $report"
open_args=(-n -W)
for v in ${vars[@]+"${vars[@]}"}; do open_args+=(--env "$v"); done
open_args+=("$app" --args --self-test "$mode" --report "$report")

open "${open_args[@]}" </dev/null &
open_pid=$!
deadline=$((SECONDS + timeout_s))
timed_out=0
while kill -0 "$open_pid" 2>/dev/null; do
  if (( SECONDS >= deadline )); then timed_out=1; break; fi
  sleep 0.2
done
if [[ $timed_out -eq 1 ]]; then
  echo "TIMEOUT after ${timeout_s}s: stopping the app" >&2
  kill -TERM "$open_pid" 2>/dev/null || true
  kill_app
  wait "$open_pid" 2>/dev/null || true
  open_pid=""; keep_dir=1
  exit 3
fi
open_rc=0
wait "$open_pid" || open_rc=$?
open_pid=""
[[ $open_rc -eq 0 ]] || echo "Warning: open exited with status $open_rc" >&2

rc=0
/usr/bin/python3 - "$report" <<'PY' || rc=$?
import json, sys

path = sys.argv[1]
try:
    with open(path, encoding="utf-8") as f:
        raw = f.read()
except OSError as e:
    print("INVALID: report not written (%s)" % e.strerror, file=sys.stderr)
    sys.exit(3)
try:
    data = json.loads(raw)
except ValueError as e:
    print("INVALID: report is not valid JSON (%s)" % e, file=sys.stderr)
    sys.exit(3)
actions = data.get("actions") if isinstance(data, dict) else None
if not isinstance(actions, list) or not actions:
    print("INVALID: report has no actions", file=sys.stderr)
    sys.exit(3)
for i, a in enumerate(actions):
    if (not isinstance(a, dict) or not isinstance(a.get("name"), str) or not a["name"]
            or a.get("status") not in ("pass", "fail", "skip")):
        print("INVALID: action #%d is malformed: %r" % (i, a), file=sys.stderr)
        sys.exit(3)
if data.get("version") != 1:
    print("Warning: report version is %r (expected 1)" % data.get("version"), file=sys.stderr)
counts = {"pass": 0, "fail": 0, "skip": 0}
for a in actions:
    counts[a["status"]] += 1
    detail = a.get("detail")
    print("  [%s] %s%s" % (a["status"].upper(), a["name"], (" - " + str(detail)) if detail else ""))
print("Summary: %d pass, %d fail, %d skip" % (counts["pass"], counts["fail"], counts["skip"]))
if counts["fail"]:
    sys.exit(1)
if counts["skip"]:
    print("INCONCLUSIVE: some actions were skipped (this is not a pass)", file=sys.stderr)
    sys.exit(4)
sys.exit(0)
PY
[[ $rc -eq 0 ]] || keep_dir=1
exit $rc
