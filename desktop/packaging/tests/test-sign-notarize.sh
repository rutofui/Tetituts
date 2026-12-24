#!/bin/bash
# Tests for sign-notarize.sh without real credentials: every Apple tool is a stub that logs its call.
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/../sign-notarize.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fails=0
pass() { echo "PASS: $1"; }
fail() { echo "FAIL: $1"; fails=$((fails + 1)); }

# Stubs first on PATH; they only append "<tool> <args>" to $STUB_LOG.
stubs="$work/stubs"; mkdir "$stubs"
for tool in codesign xcrun ditto spctl; do
  cat >"$stubs/$tool" <<'STUB'
#!/bin/bash
echo "$(basename "$0") $*" >>"$STUB_LOG"
if [[ "$(basename "$0")" == xcrun && "$1" == notarytool ]]; then echo "  status: ${STUB_NOTARY_STATUS:-Accepted}"; fi
exit 0
STUB
  chmod +x "$stubs/$tool"
done
export STUB_LOG="$work/calls.log"
app="$work/Tetituts.app"; mkdir -p "$app/Contents/MacOS"
# /index.html: the asset key sign-notarize.sh requires as proof that strings really read the executable.
printf 'clean distribution executable\0/index.html\0\n' >"$app/Contents/MacOS/tetituts-desktop"
key="$work/AuthKey_ABC.p8"; echo fake >"$key"

run_clean() { # run_clean <env assignments...> -- <args...> ; only the given Apple vars are set
  local envs=()
  while [[ $1 != -- ]]; do envs+=("$1"); shift; done; shift
  : >"$STUB_LOG"
  env -i PATH="${pre_path:+$pre_path:}$stubs:/usr/bin:/bin" HOME="$work" STUB_LOG="$STUB_LOG" ${STUB_NOTARY_STATUS:+STUB_NOTARY_STATUS="$STUB_NOTARY_STATUS"} \
    ${envs[@]+"${envs[@]}"} /bin/bash "$script" "$@" >"$work/out" 2>"$work/err"
}
calls() { cat "$STUB_LOG"; }

# --- arguments ---
run_clean -- ; [[ $? -eq 2 ]] && pass "no argument -> 2" || fail "no argument"
run_clean -- "$app" extra; [[ $? -eq 2 ]] && pass "two positionals -> 2" || fail "two positionals"
run_clean -- --bogus "$app"; [[ $? -eq 2 ]] && pass "unknown option -> 2" || fail "unknown option"
run_clean -- --entitlements; [[ $? -eq 2 ]] && pass "--entitlements without value -> 2" || fail "--entitlements without value"
run_clean -- --help; rc=$?
[[ $rc -eq 0 ]] && grep -q 'APPLE_SIGNING_IDENTITY' "$work/out" && pass "--help rc=0 lists env" || fail "--help rc=$rc"

# --- empty env: non-zero, names on stderr, no tool called ---
run_clean -- "$app"; rc=$?
if [[ $rc -ne 0 && $rc -ne 2 ]] && grep -q APPLE_SIGNING_IDENTITY "$work/err" && grep -q APPLE_ID "$work/err" \
   && grep -q APPLE_PASSWORD "$work/err" && grep -q APPLE_TEAM_ID "$work/err"; then pass "empty env -> rc=$rc, missing names on stderr"; else fail "empty env rc=$rc: $(cat "$work/err")"; fi
[[ ! -s "$STUB_LOG" ]] && pass "empty env: no tool called" || fail "empty env called: $(calls)"

run_clean APPLE_SIGNING_IDENTITY=X APPLE_ID=a@b.c -- "$app"; rc=$?
if [[ $rc -eq 1 ]] && grep -q APPLE_PASSWORD "$work/err" && grep -q APPLE_TEAM_ID "$work/err" && ! grep -q 'APPLE_SIGNING_IDENTITY' <(sed -n 1p "$work/err"); then
  pass "partial Apple ID env names only the missing ones"; else fail "partial env rc=$rc: $(cat "$work/err")"; fi
run_clean APPLE_SIGNING_IDENTITY=X APPLE_API_KEY=K -- "$app"; rc=$?
if [[ $rc -eq 1 ]] && grep -q APPLE_API_ISSUER "$work/err" && grep -q APPLE_API_KEY_PATH "$work/err" && [[ ! -s "$STUB_LOG" ]]; then
  pass "partial API key env names APPLE_API_ISSUER and APPLE_API_KEY_PATH"; else fail "partial api env rc=$rc: $(cat "$work/err")"; fi
run_clean APPLE_ID=a APPLE_PASSWORD=p APPLE_TEAM_ID=t -- "$app"; rc=$?
[[ $rc -eq 1 ]] && grep -q APPLE_SIGNING_IDENTITY "$work/err" && pass "missing identity named" || fail "missing identity rc=$rc"

# --- --dry-run: prints, calls nothing, masks the password ---
idv="Developer ID Application: Test (TEAM123)"
run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_ID=a@b.c APPLE_PASSWORD=sekrit-pw-1 APPLE_TEAM_ID=TEAM123 -- --dry-run "$app"; rc=$?
[[ $rc -eq 0 ]] && pass "dry-run (Apple ID) rc=0" || fail "dry-run rc=$rc: $(cat "$work/err")"
[[ ! -s "$STUB_LOG" ]] && pass "dry-run calls no tool" || fail "dry-run called: $(calls)"
out=$(cat "$work/out")
grep -q 'codesign --force --options runtime --timestamp --sign Developer\\ ID\\ Application:' <<<"$out" && pass "dry-run prints codesign with runtime+timestamp" || fail "codesign line: $out"
grep -q 'ditto -c -k --keepParent' <<<"$out" && pass "dry-run prints ditto" || fail "ditto line"
grep -q 'xcrun notarytool submit .* --apple-id a@b.c --password \*\*\* --team-id TEAM123 --wait' <<<"$out" && pass "dry-run prints notarytool --wait with masked password" || fail "notarytool line: $out"
grep -q 'xcrun stapler staple' <<<"$out" && grep -q 'codesign --verify --deep --strict' <<<"$out" && grep -q 'spctl -a -vv' <<<"$out" && pass "dry-run prints staple, verify, spctl" || fail "verify lines"
! grep -q 'sekrit-pw-1' "$work/out" "$work/err" && pass "password never printed" || fail "password leaked"

run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- --dry-run --entitlements "$key" "$app"; rc=$?
out=$(cat "$work/out")
[[ $rc -eq 0 ]] && grep -q -- "--key $key --key-id KID --issuer ISS --wait" <<<"$out" && grep -q -- "--entitlements $key" <<<"$out" \
  && pass "dry-run (API key) prints --key/--key-id/--issuer and --entitlements" || fail "api dry-run rc=$rc: $out"
! grep -q -- '--password' <<<"$out" && pass "API key route has no --password" || fail "password flag on api route"

# --- full run against stubs ---
run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$app"; rc=$?
order=$(awk '{print $1 ($1=="xcrun" ? " " $2 : "")}' "$STUB_LOG" | tr '\n' ',')
[[ $rc -eq 0 && "$order" == "codesign,ditto,xcrun notarytool,xcrun stapler,xcrun stapler,codesign,spctl," ]] \
  && pass "stubbed run: order sign, zip, notarize, staple, validate, verify, spctl" || fail "stubbed run rc=$rc order=$order"
STUB_NOTARY_STATUS=Invalid run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$app"; rc=$?
if [[ $rc -eq 1 ]] && ! grep -q stapler "$STUB_LOG"; then pass "rejected notarization -> rc=1, no staple"; else fail "rejected rc=$rc: $(calls)"; fi

# Full Apple ID run (not dry): the app-specific password must never reach stdout/stderr (m-4).
run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_ID=a@b.c APPLE_PASSWORD=sekrit-pw-2 APPLE_TEAM_ID=TEAM123 -- "$app"; rc=$?
order=$(awk '{print $1 ($1=="xcrun" ? " " $2 : "")}' "$STUB_LOG" | tr '\n' ',')
[[ $rc -eq 0 && "$order" == "codesign,ditto,xcrun notarytool,xcrun stapler,xcrun stapler,codesign,spctl," ]] \
  && grep -q -- '--password sekrit-pw-2' "$STUB_LOG" \
  && pass "stubbed run (Apple ID): full order, password passed to notarytool" || fail "Apple ID run rc=$rc order=$order"
! grep -q 'sekrit-pw-2' "$work/out" "$work/err" && grep -q -- '--password \*\*\*' "$work/out" \
  && pass "Apple ID run: password masked in output" || fail "Apple ID run leaked the password: $(cat "$work/out" "$work/err")"

# --- dev-hooks bundles are refused BEFORE codesign, also in --dry-run ---
hooked="$work/hooked/Tetituts.app"; mkdir -p "$hooked/Contents/MacOS"
printf 'xx\0dev_fixtures\0yy\n' >"$hooked/Contents/MacOS/tetituts-desktop"
for dry in "" --dry-run; do
  run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- $dry "$hooked"; rc=$?
  [[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && grep -q "dev_fixtures" "$work/err" \
    && pass "executable with dev_fixtures refused ${dry:-(full run)}: rc=1, no tool called" || fail "hook marker ${dry} rc=$rc: $(calls) $(cat "$work/err")"
done
for asset in fixtures native-ipc; do
  printf 'xx\0/index.html\0/lib/%s.js\0yy\n' "$asset" >"$hooked/Contents/MacOS/tetituts-desktop"
  run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$hooked"; rc=$?
  [[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && grep -qF "/lib/$asset" "$work/err" \
    && pass "refused embedded test asset $asset.js" || fail "test asset $asset.js rc=$rc $(cat "$work/err")"
done
selft="$work/selft/Tetituts.app"; mkdir -p "$selft/Contents/MacOS"
printf 'clean\n' >"$selft/Contents/MacOS/tetituts-desktop"; printf 'clean\n' >"$selft/Contents/MacOS/tetituts-selftest"
run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$selft"; rc=$?
[[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && grep -q "tetituts-selftest" "$work/err" \
  && pass "bundle with tetituts-selftest refused: rc=1, no tool called" || fail "selftest bundle rc=$rc: $(calls) $(cat "$work/err")"
envv="$work/envv/Tetituts.app"; mkdir -p "$envv/Contents/MacOS"
printf 'a\0TETITUTS_CLIPBOARD_SEED\0b\n' >"$envv/Contents/MacOS/tetituts-desktop"
run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$envv"; rc=$?
[[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && pass "executable with a TETITUTS_* hook variable refused" || fail "hook env var rc=$rc: $(calls)"

# --- fail closed when strings cannot read the executable ---
# A broken strings (xcrun shim without active CLT/licence) must not look like "no markers".
bad="$work/badstrings"; mkdir "$bad"
printf '#!/bin/bash\necho "xcrun: error: invalid active developer path" >&2\nexit 1\n' >"$bad/strings"; chmod +x "$bad/strings"
pre_path=$bad run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- --dry-run "$hooked"; rc=$?
[[ $rc -eq 1 && ! -s "$STUB_LOG" && ! -s "$work/out" ]] && grep -q "cannot run strings" "$work/err" \
  && pass "failing strings on a dev-hooks bundle: refused, rc=1, nothing signed or printed" || fail "failing strings rc=$rc: $(calls) $(cat "$work/out" "$work/err")"
pre_path=$bad run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$app"; rc=$?
[[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && pass "failing strings on a clean bundle (full run): rc=1, no tool called" || fail "failing strings clean rc=$rc: $(calls)"
nos="$work/nosentinel/Tetituts.app"; mkdir -p "$nos/Contents/MacOS"
printf 'clean but no asset key\n' >"$nos/Contents/MacOS/tetituts-desktop"
run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- "$nos"; rc=$?
[[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && grep -q "lacks /index.html" "$work/err" \
  && pass "executable without /index.html refused: rc=1, no tool called" || fail "no sentinel rc=$rc: $(calls) $(cat "$work/err")"

# --- bundle whose Contents/MacOS is empty: nothing to check, so refuse (nit-a, mutant F) ---
noexe="$work/noexe/Tetituts.app"; mkdir -p "$noexe/Contents/MacOS"
for dry in "" --dry-run; do
  run_clean "APPLE_SIGNING_IDENTITY=$idv" APPLE_API_KEY=KID APPLE_API_ISSUER=ISS "APPLE_API_KEY_PATH=$key" -- $dry "$noexe"; rc=$?
  [[ $rc -eq 1 && ! -s "$STUB_LOG" ]] && grep -q "no executable" "$work/err" \
    && pass "empty Contents/MacOS refused ${dry:-(full run)}: rc=1, no tool called, 'no executable'" || fail "empty MacOS ${dry} rc=$rc: $(calls) $(cat "$work/err")"
done

[[ $fails -eq 0 ]] && echo "ALL PASS" || { echo "$fails FAILED"; exit 1; }
