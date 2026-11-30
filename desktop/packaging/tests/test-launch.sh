#!/bin/bash
# Tests install-dev.sh, run-profile.sh and selftest.sh with fake bundles. Never touches the real ~/Applications/Tetituts-dev.
if [ -z "${BASH_VERSION:-}" ] || shopt -oq posix 2>/dev/null; then exec /bin/bash "$0" "$@"; fi
set -uo pipefail

PKG=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-launch-test.XXXXXX")
T=$(cd "$T" && pwd -P)
export TMPDIR="$T"
export TETITUTS_DEV_HOME="$T/dev"
REAL="$HOME/Applications/Tetituts-dev"
fails=0; total=0

real_state() {
  if [[ -e "$REAL" ]]; then find "$REAL" -print0 2>/dev/null | xargs -0 stat -f '%N %m %z' 2>/dev/null | shasum | cut -d' ' -f1; else echo absent; fi
}
REAL_BEFORE=$(real_state)
PIDS_BEFORE=$(pgrep -f tetituts-desktop 2>/dev/null | sort | tr '\n' ' ')

kill_fakes() { pkill -KILL -f "$T/" 2>/dev/null || true; }
cleanup() { kill_fakes; rm -rf "$T"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

pass() { total=$((total+1)); echo "PASS: $1"; }
fail() { total=$((total+1)); fails=$((fails+1)); echo "FAIL: $1${2:+ ($2)}"; }
expect_rc() { # name expected_rc cmd...
  local name=$1 want=$2; shift 2
  local out rc=0
  out=$("$@" 2>&1) || rc=$?
  LAST_OUT=$out
  if [[ $rc -eq $want ]]; then pass "$name (rc=$rc)"; else fail "$name" "want rc=$want got rc=$rc; output: $(tail -n 5 <<<"$out" | tr '\n' '|')"; fi
}
ok() { if "${@:2}"; then pass "$1"; else fail "$1"; fi; }
no_procs() { ! pgrep -f "$1" >/dev/null 2>&1; }
wait_file() { local i; for i in $(seq 1 100); do [[ -s "$1" ]] && return 0; sleep 0.2; done; return 1; }

# --- fake executables (shell scripts; one marker per variant) ---
write_fake() { # path marker
  cat >"$1" <<FAKE
#!/bin/bash
# marker: $2
if [[ " \$* " == *" --self-test "* ]]; then
  report=""; prev=""
  for a in "\$@"; do [[ \$prev == --report ]] && report=\$a; prev=\$a; done
  emit() { printf '%s' "\$1" >"\$report.tmp" && mv "\$report.tmp" "\$report"; }
  case "\${FAKE_REPORT:-pass}" in
    pass) emit '{"version":1,"mode":"x","actions":[{"name":"a","status":"pass","detail":"ok"},{"name":"b","status":"pass"}]}' ;;
    fail) emit '{"version":1,"mode":"x","actions":[{"name":"a","status":"pass"},{"name":"b","status":"fail","detail":"boom"}]}' ;;
    skip) emit '{"version":1,"mode":"x","actions":[{"name":"a","status":"pass"},{"name":"b","status":"skip","detail":"no perm"}]}' ;;
    none) ;;
    invalid) emit 'this is not json' ;;
    empty) emit '{"version":1,"mode":"x","actions":[]}' ;;
    hang) while :; do sleep 1; done ;;
  esac
  exit 0
fi
if [[ -n "\${FAKE_OUT:-}" ]]; then
  { printf 'ARG:%s\n' "\$@"; printf 'ENV_FAKE_OUT=%s\n' "\$FAKE_OUT"; printf 'ENV_TOKEN=%s\n' "\${TOKEN-unset}"; } >"\$FAKE_OUT.tmp"
  mv "\$FAKE_OUT.tmp" "\$FAKE_OUT"
fi
if [[ "\${FAKE_HANG:-}" == 1 ]]; then while :; do sleep 1; done; fi
exit 0
FAKE
  chmod +x "$1"
}
write_fake "$T/exe-a" A
write_fake "$T/exe-b" B
sh_run() { sh "$PKG/$1" "${@:2}"; }
exe_path="$TETITUTS_DEV_HOME/Tetituts.app/Contents/MacOS/tetituts-desktop"

echo "== arguments and help =="
for s in install-dev.sh run-profile.sh selftest.sh; do expect_rc "$s --help" 0 sh_run "$s" --help; done
expect_rc "install-dev no args" 2 sh_run install-dev.sh
expect_rc "install-dev --keychain without --identity" 2 sh_run install-dev.sh "$T/exe-a" --keychain /nonexistent
expect_rc "install-dev unknown option" 2 sh_run install-dev.sh "$T/exe-a" --bogus
expect_rc "install-dev missing source" 2 sh_run install-dev.sh "$T/nope"
ok "bad arguments created no dev home" test ! -e "$TETITUTS_DEV_HOME"

echo "== install-dev =="
expect_rc "install from executable (ad-hoc)" 0 sh_run install-dev.sh "$T/exe-a"
ok "installed bundle verifies" codesign --verify --deep --strict "$TETITUTS_DEV_HOME/Tetituts.app"
ok "bundle id is local.tetituts.desktop" test "$(plutil -extract CFBundleIdentifier raw -o - "$TETITUTS_DEV_HOME/Tetituts.app/Contents/Info.plist")" = local.tetituts.desktop
ok "executable is Contents/MacOS/tetituts-desktop (marker A)" grep -q 'marker: A' "$exe_path"
ok "output says ad-hoc" grep -qi 'ad-hoc' <<<"$LAST_OUT"
expect_rc "install again without --replace refused" 1 sh_run install-dev.sh "$T/exe-b"
ok "old bundle intact after refusal (marker A)" grep -q 'marker: A' "$exe_path"
ok "old bundle still verifies" codesign --verify --deep --strict "$TETITUTS_DEV_HOME/Tetituts.app"
expect_rc "install with --replace" 0 sh_run install-dev.sh "$T/exe-b" --replace
ok "replaced (marker B)" grep -q 'marker: B' "$exe_path"
ok "no staging leftovers in dev home" test "$(ls -A "$TETITUTS_DEV_HOME" | wc -l | tr -d ' ')" = 1

mkdir -p "$T/appsrc"; write_fake "$T/exe-c" C
build_out=$(bash "$PKG/build-macos-app.sh" "$T/exe-c" "$T/appsrc" 2>&1); build_rc=$?
ok "build-macos-app.sh ad-hoc for .app source" test $build_rc -eq 0
expect_rc "install from .app with --replace" 0 sh_run install-dev.sh "$T/appsrc/Tetituts.app" --replace
ok "installed from .app (marker C)" grep -q 'marker: C' "$exe_path"
ok ".app install verifies" codesign --verify --deep --strict "$TETITUTS_DEV_HOME/Tetituts.app"
expect_rc "non-bundle directory refused" 2 sh_run install-dev.sh "$T/appsrc"

echo "== run-profile =="
OUT1="$T/out1.txt"
expect_rc "run-profile launches" 0 sh_run run-profile.sh p1 4321 "FAKE_OUT=$OUT1" "TOKEN=x y"
ok "output redacts values" bash -c '! grep -q "x y" <<<"$1"' _ "$LAST_OUT"
if wait_file "$OUT1"; then
  ok "argv has --profile p1" grep -qx 'ARG:--profile' "$OUT1"
  ok "argv has profile value" grep -qx 'ARG:p1' "$OUT1"
  ok "argv has --port 4321" bash -c 'grep -qx "ARG:--port" "$1" && grep -qx "ARG:4321" "$1"' _ "$OUT1"
  ok "env FAKE_OUT arrived via --env" grep -qx "ENV_FAKE_OUT=$OUT1" "$OUT1"
  ok "env value with space arrived intact" grep -qx 'ENV_TOKEN=x y' "$OUT1"
else
  fail "fake bundle did not write output (LaunchServices refused the script bundle?)"
fi
expect_rc "bad profile" 2 sh_run run-profile.sh 'bad/name' 4321
for bad in . .. default DEFAULT -x "$(printf 'a%.0s' $(seq 33))"; do
  expect_rc "profile rejected like the app: $bad" 2 sh_run run-profile.sh "$bad" 4321
done
expect_rc "port 0" 2 sh_run run-profile.sh p1 0
expect_rc "port too large" 2 sh_run run-profile.sh p1 65536
expect_rc "port not numeric" 2 sh_run run-profile.sh p1 abc
expect_rc "VAR name invalid" 2 sh_run run-profile.sh p1 4321 '1A=b'
expect_rc "argument is not VAR=value" 2 sh_run run-profile.sh p1 4321 novalue
expect_rc "missing port" 2 sh_run run-profile.sh p1

echo "== install-dev refuses while running =="
OUT2="$T/out2.txt"
expect_rc "launch hanging fake" 0 sh_run run-profile.sh hang 4322 "FAKE_OUT=$OUT2" FAKE_HANG=1
wait_file "$OUT2" || fail "hanging fake did not start"
sleep 1
expect_rc "install --replace refused while running" 1 sh_run install-dev.sh "$T/exe-a" --replace
ok "refusal message mentions running" grep -qi 'running' <<<"$LAST_OUT"
ok "bundle unchanged (marker C)" grep -q 'marker: C' "$exe_path"
expect_rc "selftest refuses while running" 2 sh_run selftest.sh --allow-adhoc input
kill_fakes
for i in $(seq 1 25); do pgrep -f "$T/dev/Tetituts.app" >/dev/null 2>&1 || break; sleep 0.2; done
expect_rc "install --replace works once stopped" 0 sh_run install-dev.sh "$T/exe-a" --replace
ok "replaced again (marker A)" grep -q 'marker: A' "$exe_path"

echo "== selftest =="
st() { local rep=$1; shift; sh_run selftest.sh "$@" FAKE_REPORT="$rep"; }
expect_rc "selftest pass -> 0" 0 st pass --allow-adhoc input
ok "summary lists actions" grep -q '\[PASS\] a' <<<"$LAST_OUT"
expect_rc "selftest fail -> 1" 1 st fail --allow-adhoc input
expect_rc "selftest skip -> 4" 4 st skip --allow-adhoc input
expect_rc "selftest no report -> 3" 3 st none --allow-adhoc input
expect_rc "selftest invalid report -> 3" 3 st invalid --allow-adhoc input
expect_rc "selftest empty actions -> 3" 3 st empty --allow-adhoc input
expect_rc "selftest hang with --timeout 5 -> 3" 3 st hang --allow-adhoc --timeout 5 input
for i in $(seq 1 25); do pgrep -f "$T/dev/Tetituts.app" >/dev/null 2>&1 || break; sleep 0.2; done
ok "no fake process left after timeout" no_procs "$T/dev/Tetituts.app"
expect_rc "ad-hoc bundle without --allow-adhoc -> 2" 2 sh_run selftest.sh input
expect_rc "wrong expected identity on ad-hoc -> 2" 2 sh_run selftest.sh --expect-identity "Nobody" input
expect_rc "selftest no mode -> 2" 2 sh_run selftest.sh --allow-adhoc
expect_rc "selftest bad mode -> 2" 2 sh_run selftest.sh --allow-adhoc Bad_Mode
expect_rc "selftest bad timeout -> 2" 2 sh_run selftest.sh --allow-adhoc --timeout abc input
expect_rc "selftest zero timeout -> 2" 2 sh_run selftest.sh --allow-adhoc --timeout 0 input
expect_rc "selftest bad VAR -> 2" 2 sh_run selftest.sh --allow-adhoc input '1X=2'
expect_rc "selftest non-VAR extra arg -> 2" 2 sh_run selftest.sh --allow-adhoc input extra
expect_rc "selftest both identity options -> 2" 2 sh_run selftest.sh --allow-adhoc --expect-identity x input
EMPTY_HOME="$T/empty-home"; mkdir -p "$EMPTY_HOME"
expect_rc "selftest without installed bundle -> 2" 2 env TETITUTS_DEV_HOME="$EMPTY_HOME" sh "$PKG/selftest.sh" --allow-adhoc input
expect_rc "run-profile without installed bundle -> 2" 2 env TETITUTS_DEV_HOME="$EMPTY_HOME" sh "$PKG/run-profile.sh" p1 4321

echo "== isolation =="
kill_fakes
sleep 1
ok "real ~/Applications/Tetituts-dev untouched" test "$(real_state)" = "$REAL_BEFORE"
ok "no fake bundle process left" no_procs "$T/"
PIDS_AFTER=$(pgrep -f tetituts-desktop 2>/dev/null | sort | tr '\n' ' ')
echo "pgrep tetituts-desktop before: [${PIDS_BEFORE}] after: [${PIDS_AFTER}]"
echo "real dev home state: $REAL_BEFORE -> $(real_state)"
echo "$((total - fails))/$total passed"
[[ $fails -eq 0 ]]
