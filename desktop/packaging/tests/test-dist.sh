#!/bin/bash
# Distribution build has no test hooks (WS-77 sub-task 3, GF-DIST.4/.5, X-DIST-NOHOOKS).
# Usage: test-dist.sh [path-to-distribution-binary]   (default: desktop/target/debug/tetituts-desktop, built WITHOUT dev-hooks)
# Optional: TETITUTS_DEVHOOKS_BIN=<binary built with --features dev-hooks> enables the positive/negative control
# (the checks must FAIL on it; it is only read with strings, never executed); without it the control is skipped.
# The GUI is never launched: --self-test is rejected before anything starts, and the K-9 variables are proven
# inert by the absence of their names in the binary (see README).
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
build="$here/../build-macos-app.sh"
bin=${1:-$here/../../target/debug/tetituts-desktop}

[[ "$bin" = /* ]] || bin="$PWD/$bin"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fails=0
quiet=0
bad_list=()
pass() { [[ $quiet -eq 1 ]] || echo "PASS: $1"; }
fail() { [[ $quiet -eq 1 ]] || echo "FAIL: $1"; bad_list+=("$1"); fails=$((fails + 1)); }

# Run with a 20 s alarm; stdout/stderr to $work/o $work/e; sets rc.
run_limited() { perl -e 'alarm 20; exec @ARGV or exit 127' -- "$@" >"$work/o" 2>"$work/e" </dev/null; rc=$?; }

# Patterns (grep -E) that exist only when the dev-hooks feature is compiled in. Single source shared with
# sign-notarize.sh: ../hook-markers.txt.
markers=()
while IFS= read -r m; do markers+=("$m"); done < <(grep -Ev '^[[:space:]]*(#|$)' "$here/../hook-markers.txt")
[[ ${#markers[@]} -ge 5 ]] || { echo "FAIL: cannot read hook patterns from $here/../hook-markers.txt"; exit 1; }

check_binary() { # check_binary <binary> <label> <modes...>
  local b=$1 l=$2 mode home k9 m strs
  shift 2; local modes=("$@")
  if [[ ! -f "$b" || ! -x "$b" ]]; then fail "$l: binary missing or not executable: $b"; return; fi

  # (b)+(c) hook names absent from the binary (the GUI is not launched, so this is the proof that K-9 is inert).
  # Fail closed: a failing strings (xcrun shim without CLT/licence) or one that does not show the
  # always-embedded asset key /index.html proves nothing, so the binary is never executed.
  strs="$work/strings.txt"
  if ! strings -a "$b" >"$strs" 2>/dev/null || ! grep -qF '/index.html' "$strs"; then
    fail "$l: cannot read strings of $b (strings failed or no /index.html): NOT executed"; return
  fi
  local hooked=0
  for m in "${markers[@]}"; do
    if grep -Eq -- "$m" "$strs"; then fail "$l: binary contains hook name '$m'"; hooked=1; else pass "$l: no '$m' in binary"; fi
  done

  # (a) --self-test rejected with code 2, nothing run.
  for mode in ${modes[@]+"${modes[@]}"}; do
    # A binary with hook names might really run --self-test (inject input, open a window): never execute it.
    if [[ $hooked -eq 1 ]]; then fail "$l: --self-test $mode NOT executed (binary has hook names, would run for real)"; continue; fi
    home="$work/home-$mode"; rm -rf "$home"; mkdir -p "$home/cwd"
    k9=("TETITUTS_SINK=record" "TETITUTS_RECORD_PATH=$home/rec.jsonl" "TETITUTS_SOURCE=script"
        "TETITUTS_SCRIPT_PATH=$home/script.jsonl" "TETITUTS_LATENCY_LOG=$home/latency.log"
        "TETITUTS_PLAYBACK_REPORT=$home/playback.json")
    : >"$home/script.jsonl"
    # Own profile and TMPDIR: if a regression ignored --self-test, the GUI would not touch the real
    # profile/keyring account or the real $TMPDIR.
    mkdir -p "$home/tmp"
    (cd "$home/cwd" && run_limited env HOME="$home" TMPDIR="$home/tmp/" "${k9[@]}" "$b" --self-test "$mode" --report "$home/report.json" --profile "wsdist$$"; echo "$rc" >"$work/rc")
    rc=$(cat "$work/rc")
    if [[ $rc -eq 2 ]] && grep -q 'is only available in builds with the dev-hooks feature' "$work/e" && [[ ! -s "$work/o" ]]; then
      pass "$l: --self-test $mode rejected (rc=2, message, empty stdout)"
    else fail "$l: --self-test $mode not rejected (rc=$rc, stderr: $(head -c 200 "$work/e"))"; fi
    # (b) K-9 variables set: no record/log/report file, no marker anywhere under HOME/cwd.
    local leaked=""
    for m in rec.jsonl latency.log latency.log.playback.json playback.json report.json; do
      [[ ! -e "$home/$m" ]] || leaked+=" $m"
    done
    [[ -z "$(find "$home" -name dev-hooks-active.json 2>/dev/null)" ]] || leaked+=" dev-hooks-active.json"
    [[ -z "$(ls -A "$home/cwd")" ]] || leaked+=" cwd-files"
    [[ -z "$leaked" ]] && pass "$l: K-9 set + --self-test $mode creates no record/log/report/marker" || fail "$l: files created:$leaked"
  done

}

bundle_has_hooks() { # bundle_has_hooks <app>: 0 when a selftest executable/asset is inside
  [[ -n "$(find "$1" -iname '*selftest*' 2>/dev/null | head -n 1)" ]]
}

check_bundle() { # check_bundle <binary>
  local out="$work/bundle" app exe
  mkdir -p "$out"
  if ! bash "$build" "$1" "$out" >"$work/build.log" 2>&1; then fail "bundle: build-macos-app.sh failed: $(tail -n 3 "$work/build.log")"; return; fi
  app="$out/Tetituts.app"
  exe="$app/Contents/MacOS/tetituts-desktop"
  # (signing rewrites the Mach-O, so the bytes differ from the input: check the hook names in the bundled executable itself)
  local m found=""
  if ! strings -a "$exe" >"$work/bundle-strings.txt" 2>/dev/null || ! grep -qF '/index.html' "$work/bundle-strings.txt"; then
    fail "bundle: cannot read strings of $exe (strings failed or no /index.html)"; return
  fi
  for m in "${markers[@]}"; do ! grep -Eq -- "$m" "$work/bundle-strings.txt" || found+=" $m"; done
  [[ -z "$found" ]] && pass "bundle: bundled executable has none of the hook names" || fail "bundle: bundled executable contains:$found"
  if bundle_has_hooks "$app"; then fail "bundle: contains selftest files: $(find "$app" -iname '*selftest*')"; else pass "bundle: no tetituts-selftest or selftest.* inside"; fi
  codesign --verify --deep --strict "$app" >/dev/null 2>&1 && pass "bundle: codesign --verify --deep --strict" || fail "bundle: codesign verification failed"
  # control for the find: a planted selftest.html must be seen.
  cp -R "$app" "$work/planted.app" && : >"$work/planted.app/Contents/MacOS/tetituts-selftest"
  bundle_has_hooks "$work/planted.app" && pass "bundle: planted tetituts-selftest is detected (control)" || fail "bundle: detector missed planted file"
}

echo "== distribution binary: $bin"
check_binary "$bin" dist input ui
check_bundle "$bin"

# --- control: the same checks must fail on a dev-hooks binary ---
if [[ -n "${TETITUTS_DEVHOOKS_BIN:-}" && -x "${TETITUTS_DEVHOOKS_BIN}" ]]; then
  echo "== control: dev-hooks binary must be rejected: $TETITUTS_DEVHOOKS_BIN"
  before=$fails; quiet=1; bad_list=()
  # No mode: a dev-hooks binary is never executed (--self-test would really run); strings only.
  check_binary "$TETITUTS_DEVHOOKS_BIN" devhooks
  quiet=0; caught=("${bad_list[@]}"); fails=$before; bad_list=()
  joined=$(printf '%s\n' ${caught[@]+"${caught[@]}"})
  # nit-2: every pattern must bite on a real dev-hooks binary (dev-selftest only exists in debug builds).
  # The fixed list catches a line deleted from hook-markers.txt (the file alone cannot vouch for itself).
  required=(dev_fixtures selftest_ui_report 'dev-hooks-active\.json' tetituts-selftest 'selftest\.(html|js)' '/lib/fixtures\.js' '/lib/native-ipc\.js' 'TETITUTS_[A-Z_]{3,}')
  missed=""
  for m in "${markers[@]}" "${required[@]}"; do
    [[ $m == dev-selftest ]] || grep -qF "contains hook name '$m'" <<<"$joined" || missed+=" $m"
  done
  if [[ ${#caught[@]} -gt 0 && -z "$missed" ]]; then
    pass "control: dev-hooks binary fails ${#caught[@]} checks (every hook pattern matched, never executed)"
  else fail "control: dev-hooks binary was NOT rejected as expected (patterns not matched:${missed:- none}; failures: $joined)"; fi
else
  echo "SKIP: control (set TETITUTS_DEVHOOKS_BIN to a binary built with --features dev-hooks)"
fi

# --- control: a failing strings must not lead to execution ---
# Harmless fake "binary" that only records being run; it carries hook names a working strings would see.
fake="$work/fake-bin"; ranlog="$work/fake-ran.log"
printf '#!/bin/bash\n# dev_fixtures TETITUTS_SINK /index.html\necho "EXECUTED $*" >>%q\nexit 2\n' "$ranlog" >"$fake"; chmod +x "$fake"
mkdir -p "$work/badstrings"
printf '#!/bin/bash\necho "xcrun: error: invalid active developer path" >&2\nexit 1\n' >"$work/badstrings/strings"; chmod +x "$work/badstrings/strings"
out=$(PATH="$work/badstrings:$PATH"; check_binary "$fake" broken input ui)
if grep -q '^FAIL: broken: cannot read strings' <<<"$out" && ! grep -q '^PASS' <<<"$out" && [[ ! -e "$ranlog" ]]; then
  pass "control: failing strings -> FAIL, fake binary never executed"
else fail "control: failing strings not fail-closed (ran: $(cat "$ranlog" 2>/dev/null); out: $out)"; fi

# --- control: strings that exits 0 with NO output must fail closed too (nit-b: mutants G/H) ---
# Exit status alone is not enough: the /index.html sentinel is what catches an empty listing.
mkdir -p "$work/emptystrings"
printf '#!/bin/bash\nexit 0\n' >"$work/emptystrings/strings"; chmod +x "$work/emptystrings/strings"
rm -f "$ranlog"
out=$(PATH="$work/emptystrings:$PATH"; check_binary "$fake" broken0 input ui)
if grep -q '^FAIL: broken0: cannot read strings' <<<"$out" && ! grep -q '^PASS' <<<"$out" && [[ ! -e "$ranlog" ]]; then
  pass "control: empty strings output (exit 0) -> FAIL in check_binary, fake binary never executed"
else fail "control: empty strings output not fail-closed in check_binary (ran: $(cat "$ranlog" 2>/dev/null); out: $out)"; fi
# Same for check_bundle: fresh $work so build-macos-app.sh does not refuse to overwrite; the message must be the strings one.
out=$(es="$work/emptystrings"; work="$work/ctl-bundle"; mkdir -p "$work"; PATH="$es:$PATH"; check_bundle "$fake")
if grep -q '^FAIL: bundle: cannot read strings of' <<<"$out" && ! grep -q '^PASS: bundle: bundled executable' <<<"$out"; then
  pass "control: empty strings output (exit 0) -> FAIL in check_bundle"
else fail "control: empty strings output not fail-closed in check_bundle (out: $out)"; fi

[[ $fails -eq 0 ]] && echo "ALL PASS" || { echo "$fails FAILED"; exit 1; }
