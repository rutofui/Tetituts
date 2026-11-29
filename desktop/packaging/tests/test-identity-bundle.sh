#!/bin/bash
# End-to-end test of the --identity path with a throwaway keychain and an
# untrusted test identity (create-dev-identity.sh --no-trust). Never touches the
# login keychain, trust settings or the real ~/Applications/Tetituts-dev.
# security create-keychain adds the new keychain to the user search list; it is removed again immediately
# (search list restored to its snapshot) so a killed run never leaves it there. Every later operation uses the
# keychain path explicitly (import -k, find-identity <kc>, --keychain, TETITUTS_KEYCHAIN).
if [ -z "${BASH_VERSION:-}" ] || shopt -oq posix 2>/dev/null; then exec /bin/bash "$0" "$@"; fi
set -uo pipefail

PKG=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
SEC=/usr/bin/security
T=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-identity-bundle.XXXXXX")
T=$(cd "$T" && pwd -P)
kc="$T/test.keychain-db"
export TETITUTS_KEYCHAIN_PASSWORD="pw-$$-$RANDOM"
export TETITUTS_DEV_HOME="$T/dev"
cn="Tetituts WS03 E2E $$"
REAL="$HOME/Applications/Tetituts-dev"

orig_list=$($SEC list-keychains -d user </dev/null 2>&1)
orig_default=$($SEC default-keychain -d user </dev/null 2>&1)
orig_list_args=()
while IFS= read -r l; do l=${l#*\"}; l=${l%\"*}; [[ -n "$l" ]] && orig_list_args+=("$l"); done <<<"$orig_list"
orig_default_path=${orig_default#*\"}; orig_default_path=${orig_default_path%\"*}
real_before=$([[ -e "$REAL" ]] && echo present || echo absent)
ids_before=$($SEC find-identity -v -p codesigning </dev/null 2>&1 | tail -1)

kcs=()
restore() {
  pkill -KILL -f "$T/" 2>/dev/null || true
  local k
  for k in ${kcs[@]+"${kcs[@]}"}; do $SEC delete-keychain "$k" </dev/null >/dev/null 2>&1 || true; done
  rm -rf "$T"
}
trap restore EXIT
trap 'exit 130' INT TERM

fails=0; total=0
pass() { total=$((total+1)); echo "PASS: $1"; }
fail() { total=$((total+1)); fails=$((fails+1)); echo "FAIL: $1${2:+ ($2)}"; }
expect_rc() { # name expected_rc cmd...
  local name=$1 want=$2; shift 2
  local rc=0
  LAST_OUT=$("$@" </dev/null 2>&1) || rc=$?
  if [[ $rc -eq $want ]]; then pass "$name (rc=$rc)"; else fail "$name" "want rc=$want got rc=$rc; $(tail -n 5 <<<"$LAST_OUT" | tr '\n' '|')"; fi
}
dr() { codesign -d -r- "$1" 2>&1 | sed -n 's/^designated => //p'; }
authority() { codesign -dvv "$1" 2>&1 | sed -n 's/^Authority=//p' | head -1; }

# mkkc <path>: create + unlock, then at once take it out of the user search list again.
mkkc() {
  kcs+=("$1")
  $SEC create-keychain -p "$TETITUTS_KEYCHAIN_PASSWORD" "$1" </dev/null || { echo "FAIL: create-keychain"; exit 1; }
  $SEC list-keychains -d user -s "${orig_list_args[@]}" </dev/null >/dev/null 2>&1
  $SEC unlock-keychain -p "$TETITUTS_KEYCHAIN_PASSWORD" "$1" </dev/null
}
list_same() { [[ "$($SEC list-keychains -d user </dev/null 2>&1)" == "$orig_list" ]]; }
mkkc "$kc"
list_same && pass "search list == snapshot right after create-keychain (before any script under test)" || { fail "search list differs after mkkc"; exit 1; }

echo "== test identity (untrusted, throwaway keychain) =="
expect_rc "create-dev-identity --no-trust" 0 sh "$PKG/create-dev-identity.sh" --keychain "$kc" --no-trust --name "$cn"

echo "== two bundles from different executables =="
cp /usr/bin/true "$T/exe-a"; cp /bin/echo "$T/exe-b"
expect_rc "build A --identity" 0 sh "$PKG/build-macos-app.sh" "$T/exe-a" "$T/a" --identity "$cn" --keychain "$kc"
expect_rc "build B --identity (options first)" 0 sh "$PKG/build-macos-app.sh" --identity "$cn" --keychain "$kc" "$T/exe-b" "$T/b"
A="$T/a/Tetituts.app"; B="$T/b/Tetituts.app"
if cmp -s "$A/Contents/MacOS/tetituts-desktop" "$B/Contents/MacOS/tetituts-desktop"; then fail "executables differ"; else pass "executables differ"; fi
expect_rc "codesign --verify --deep --strict A" 0 codesign --verify --deep --strict "$A"
[[ "$(authority "$A")" == "$cn" ]] && pass "Authority A = test CN" || fail "Authority A" "$(authority "$A")"
dra=$(dr "$A"); drb=$(dr "$B")
echo "  DR A: $dra"; echo "  DR B: $drb"
[[ -n "$dra" && "$dra" == "$drb" ]] && pass "DR identical across builds" || fail "DR identical"
[[ "$dra" != *cdhash* ]] && pass "DR has no cdhash" || fail "DR has cdhash"
[[ "$dra" == *'identifier "local.tetituts.desktop"'* && "$dra" == *'certificate '*'H"'* ]] && pass "DR pins identifier + certificate" || fail "DR content"
expect_rc "verify-requirement.sh A B" 0 sh "$PKG/verify-requirement.sh" "$A" "$B"
ad="$T/adhoc"; expect_rc "build ad-hoc" 0 sh "$PKG/build-macos-app.sh" "$T/exe-a" "$ad"
expect_rc "verify-requirement.sh ad-hoc vs identity" 1 sh "$PKG/verify-requirement.sh" "$ad/Tetituts.app" "$A"

echo "== --replace keeps the requirement =="
expect_rc "rebuild A from exe-b --replace" 0 sh "$PKG/build-macos-app.sh" "$T/exe-b" "$T/a" --identity "$cn" --keychain "$kc" --replace
[[ "$(dr "$A")" == "$dra" ]] && pass "DR unchanged after --replace" || fail "DR after --replace"
leftovers=$(find "$T/a" "$T/b" -maxdepth 1 -name '.Tetituts.app.tmp.*' | wc -l | tr -d ' ')
[[ "$leftovers" == 0 ]] && pass "no staging leftovers" || fail "staging leftovers" "$leftovers"

echo "== install-dev + selftest preconditions with identity =="
cat >"$T/fake" <<'FAKE'
#!/bin/bash
report=""; prev=""
for a in "$@"; do [[ $prev == --report ]] && report=$a; prev=$a; done
[[ -n "$report" ]] || exit 0
printf '%s' '{"version":1,"mode":"smoke","actions":[{"name":"launch","status":"pass","detail":"fake"}]}' >"$report.tmp" && mv "$report.tmp" "$report"
FAKE
chmod +x "$T/fake"
expect_rc "install-dev --identity" 0 sh "$PKG/install-dev.sh" "$T/fake" --identity "$cn" --keychain "$kc"
I="$TETITUTS_DEV_HOME/Tetituts.app"
[[ "$(dr "$I")" == "$dra" ]] && pass "installed DR = build DR" || fail "installed DR" "$(dr "$I")"
expect_rc "selftest default expects 'Tetituts Local Dev' -> precondition" 2 sh "$PKG/selftest.sh" --timeout 30 smoke
expect_rc "selftest --expect-identity other -> precondition" 2 sh "$PKG/selftest.sh" --expect-identity "Someone Else" --timeout 30 smoke
expect_rc "selftest --expect-identity test CN -> pass" 0 env TETITUTS_KEYCHAIN="$kc" sh "$PKG/selftest.sh" --expect-identity "$cn" --timeout 60 smoke
expect_rc "install-dev again without --replace refused" 1 sh "$PKG/install-dev.sh" "$T/fake" --identity "$cn" --keychain "$kc"
expect_rc "install-dev --replace with identity" 0 sh "$PKG/install-dev.sh" "$T/fake" --identity "$cn" --keychain "$kc" --replace
[[ "$(dr "$I")" == "$dra" ]] && pass "DR stable after reinstall" || fail "DR after reinstall"

echo "== exact identity name resolution (two identities, one name a prefix of the other) =="
cn2="$cn 2"
expect_rc "create-dev-identity --no-trust (second, longer name)" 0 sh "$PKG/create-dev-identity.sh" --keychain "$kc" --no-trust --name "$cn2"
list_same && pass "search list == snapshot before build under test" || fail "search list differs"
idsha() { # idsha <keychain> <exact CN> -> SHA-1 lowercase, one per line
  $SEC find-identity -p codesigning "$1" </dev/null 2>/dev/null | sed -n 's/^ *[0-9]*) \([0-9A-F]\{40\}\) "\(.*\)".*/\1 \2/p' | while read -r h n; do [[ "$n" == "$2" ]] && echo "$h" | tr 'A-F' 'a-f'; done
}
sha1=$(idsha "$kc" "$cn"); sha2=$(idsha "$kc" "$cn2")
[[ ${#sha1} -eq 40 && ${#sha2} -eq 40 && "$sha1" != "$sha2" ]] && pass "two distinct identities ($sha1 / $sha2)" || fail "two identities" "$sha1 / $sha2"
expect_rc "build --identity '<short name>' with '<short name> 2' present" 0 sh "$PKG/build-macos-app.sh" "$T/exe-a" "$T/x" --identity "$cn" --keychain "$kc"
drx=$(dr "$T/x/Tetituts.app"); echo "  DR X: $drx"
[[ "$drx" == *"H\"$sha1\""* && "$drx" != *"$sha2"* ]] && pass "DR leaf is the SHA-1 of '$cn', not of '$cn 2'" || fail "DR leaf" "$drx"
expect_rc "build --identity '<longer name>'" 0 sh "$PKG/build-macos-app.sh" "$T/exe-a" "$T/y" --identity "$cn2" --keychain "$kc"
dry=$(dr "$T/y/Tetituts.app")
[[ "$dry" == *"H\"$sha2\""* ]] && pass "DR leaf of longer name = its own SHA-1" || fail "DR leaf (longer)" "$dry"
expect_rc "build --identity <40-hex sha1>" 0 sh "$PKG/build-macos-app.sh" "$T/exe-a" "$T/z" --identity "$sha1" --keychain "$kc"
[[ "$(dr "$T/z/Tetituts.app")" == *"H\"$sha1\""* ]] && pass "DR leaf via sha1 = same" || fail "DR leaf via sha1"
expect_rc "build --identity unknown name -> 1" 1 sh "$PKG/build-macos-app.sh" "$T/exe-a" "$T/w" --identity "no such identity $$" --keychain "$kc"
[[ "$LAST_OUT" == *"No code signing identity named exactly"* ]] && pass "unknown name message" || fail "unknown name message" "$LAST_OUT"
[[ ! -e "$T/w/Tetituts.app" ]] && pass "failed build left no bundle" || fail "bundle created on failure"

echo "== selftest: bundle certificate must match the current identity =="
# Installed bundle $I is signed by certificate A (sha1). A second keychain holds a different certificate with the SAME CN (B).
kc2="$T/test2.keychain-db"; mkkc "$kc2"
kc3="$T/empty.keychain-db"; mkkc "$kc3"
list_same && pass "search list == snapshot after extra keychains" || fail "search list differs after extra keychains"
expect_rc "create-dev-identity --no-trust (same CN, other keychain)" 0 sh "$PKG/create-dev-identity.sh" --keychain "$kc2" --no-trust --name "$cn"
shaB=$(idsha "$kc2" "$cn")
[[ ${#shaB} -eq 40 && "$shaB" != "$sha1" ]] && pass "second certificate with same CN differs ($shaB)" || fail "same-CN certificate" "$shaB"
expect_rc "selftest, bundle cert A vs current identity B -> precondition 2" 2 env TETITUTS_KEYCHAIN="$kc2" sh "$PKG/selftest.sh" --expect-identity "$cn" --timeout 30 smoke
[[ "$LAST_OUT" == *"$sha1"* && "$LAST_OUT" == *"$shaB"* && "$LAST_OUT" == *"TCC"* ]] && pass "message names both SHA-1 and the TCC advice" || fail "mismatch message" "$LAST_OUT"
expect_rc "selftest, no such identity in keychain -> precondition 2" 2 env TETITUTS_KEYCHAIN="$kc3" sh "$PKG/selftest.sh" --expect-identity "$cn" --timeout 30 smoke
[[ "$LAST_OUT" == *"no code signing identity named exactly"* ]] && pass "missing identity message" || fail "missing identity message" "$LAST_OUT"
expect_rc "selftest, matching certificate -> 0 (prints SHA-1)" 0 env TETITUTS_KEYCHAIN="$kc" sh "$PKG/selftest.sh" --expect-identity "$cn" --timeout 60 smoke
[[ "$LAST_OUT" == *"SHA-1 $sha1"* ]] && pass "selftest prints identity SHA-1" || fail "SHA-1 not printed" "$LAST_OUT"

echo "== environment untouched =="
# The throwaway keychains never became default nor stayed in the search list.
[[ "$($SEC default-keychain -d user </dev/null 2>&1)" == "$orig_default" ]] && pass "default keychain unchanged" || fail "default keychain changed"
[[ "$( [[ -e "$REAL" ]] && echo present || echo absent)" == "$real_before" ]] && pass "real ~/Applications/Tetituts-dev untouched ($real_before)" || fail "real install dir changed"
list_same && pass "search list == snapshot at the end (never changed after the initial restore)" || fail "search list differs"
trap - EXIT; restore
[[ "$($SEC find-identity -v -p codesigning </dev/null 2>&1 | tail -1)" == "$ids_before" ]] && pass "valid codesigning identities unchanged ($ids_before)" || fail "identities changed"
pgrep -f "$T/" >/dev/null 2>&1 && fail "leftover processes" || pass "no leftover processes"

echo "== $((total-fails))/$total passed =="
[[ $fails -eq 0 ]]
