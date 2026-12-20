#!/bin/bash
# Tests for build-macos-app.sh and verify-requirement.sh (ad-hoc and negative paths only).
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
build="$here/../build-macos-app.sh"
verify="$here/../verify-requirement.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fails=0
pass() { echo "PASS: $1"; }
fail() { echo "FAIL: $1"; fails=$((fails + 1)); }
check() { # check <desc> <cmd...>
  local desc=$1; shift
  if "$@" >/dev/null 2>&1; then pass "$desc"; else fail "$desc"; fi
}
expect_rc() { # expect_rc <desc> <rc|nonzero> <cmd...>
  local desc=$1 want=$2; shift 2
  "$@" >/dev/null 2>&1; local rc=$?
  if [[ "$want" == nonzero ]]; then
    [[ $rc -ne 0 ]] && pass "$desc (rc=$rc)" || fail "$desc (rc=0)"
  else
    [[ $rc -eq $want ]] && pass "$desc (rc=$rc)" || fail "$desc (want $want, got $rc)"
  fi
}
leftovers() { # leftovers <dir> : staging dirs present?
  compgen -G "$1/.Tetituts.app.tmp.*" >/dev/null
}

cp /usr/bin/true "$work/exe-a"
cp /bin/echo "$work/exe-b"
chmod 755 "$work/exe-a" "$work/exe-b"

# --- basic build ---
out="$work/a"
bash "$build" "$work/exe-a" "$out" >"$work/a.log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "build ad-hoc rc=0" || { fail "build ad-hoc rc=$rc"; cat "$work/a.log"; }
app="$out/Tetituts.app"
last=$(tail -n 1 "$work/a.log")
[[ "$last" == "Created $out/Tetituts.app" || "$last" == "Created $(cd "$out" && pwd -P)/Tetituts.app" ]] \
  && pass "last stdout line is Created <path>" || fail "last line: $last"

exe="$app/Contents/MacOS/tetituts-desktop"
[[ -f "$exe" ]] && pass "executable at Contents/MacOS/tetituts-desktop" || fail "executable missing"
mode=$(stat -f '%Lp' "$exe" 2>/dev/null)
[[ "$mode" == 755 ]] && pass "executable mode 755" || fail "mode $mode"
plist="$app/Contents/Info.plist"
check "Info.plist plutil -lint" plutil -lint "$plist"
head -c 5 "$plist" | grep -q '<?xml' && pass "Info.plist is XML" || fail "Info.plist not XML"

plist_eq() { # key expected
  local got; got=$(plutil -extract "$1" raw -o - "$plist" 2>/dev/null)
  [[ "$got" == "$2" ]] && pass "plist $1 = $2" || fail "plist $1: got '$got', want '$2'"
}
plist_eq CFBundleDevelopmentRegion en
plist_eq CFBundleDisplayName Tetituts
plist_eq CFBundleExecutable tetituts-desktop
plist_eq CFBundleIdentifier local.tetituts.desktop
plist_eq CFBundleInfoDictionaryVersion 6.0
plist_eq CFBundleName Tetituts
plist_eq CFBundlePackageType APPL
desktop_version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$here/../../Cargo.toml" | head -1)
[[ -n "$desktop_version" ]] || fail "missing desktop package version"
plist_eq CFBundleShortVersionString "$desktop_version"
plist_eq CFBundleVersion "$desktop_version"
plist_eq CFBundleIconFile icon.icns
check "desktop icon matches" cmp "$app/Contents/Resources/icon.icns" "$here/../../icons/icon.icns"
plist_eq LSMinimumSystemVersion 11.0
plist_eq NSHighResolutionCapable true
plist_eq NSLocalNetworkUsageDescription "Tetituts discovers and connects to your other computers on the local network to share the mouse, keyboard, clipboard, and files."
plist_eq NSBluetoothAlwaysUsageDescription "Tetituts can connect to your other computers over Bluetooth when no network connection is available."
bonjour=$(plutil -extract NSBonjourServices json -o - "$plist" 2>/dev/null | tr -d ' \n')
[[ "$bonjour" == '["_tetituts._tcp"]' ]] && pass "NSBonjourServices exact" || fail "NSBonjourServices: $bonjour"

check "codesign --verify --deep --strict" codesign --verify --deep --strict "$app"
expect_rc "bundle version override" 0 bash "$build" "$work/exe-b" "$work/version" --bundle-version 3.2.19
original_plist="$plist"
plist="$work/version/Tetituts.app/Contents/Info.plist"
plist_eq CFBundleShortVersionString 3.2.19
plist_eq CFBundleVersion 3.2.19
plist="$original_plist"
for version in '' 1.2 1.2.3-test 1.02.3 1.2.3.4; do
  expect_rc "reject invalid version '$version'" 2 bash "$build" "$work/exe-b" "$work/bad-version" "--bundle-version=$version"
done
[[ ! -e "$work/bad-version" ]] || fail "invalid version created a bundle"
codesign -dv "$app" 2>&1 | grep -qi 'Signature=adhoc' && pass "signature is ad-hoc" || fail "not ad-hoc"
if codesign -d --entitlements - "$app" 2>/dev/null | grep -q '<key>'; then fail "unexpected entitlements"; else pass "no entitlements"; fi
if codesign -dv "$app" 2>&1 | grep -q 'flags=.*runtime'; then fail "hardened runtime enabled"; else pass "no hardened runtime"; fi
leftovers "$out" && fail "staging left after build" || pass "no staging after build"

# --- refuse overwrite ---
before=$(shasum "$exe" | cut -d' ' -f1)
expect_rc "refuses overwrite without --replace" nonzero bash "$build" "$work/exe-b" "$out"
after=$(shasum "$exe" | cut -d' ' -f1)
[[ "$before" == "$after" ]] && pass "old bundle intact after refusal" || fail "old bundle changed"
leftovers "$out" && fail "staging left after refusal" || pass "no staging after refusal"

# --- replace ---
bash "$build" "$work/exe-b" "$out" --replace >"$work/r.log" 2>&1; rc=$?
[[ $rc -eq 0 ]] && pass "--replace rc=0" || { fail "--replace rc=$rc"; cat "$work/r.log"; }
[[ "$("$exe" marker-b)" == "marker-b" ]] && pass "--replace installed new executable (echo, not true)" || fail "--replace executable not new"
check "--replace signature valid" codesign --verify --deep --strict "$app"
leftovers "$out" && fail "staging left after replace" || pass "no staging after replace"
n=$(ls -A "$out" | wc -l | tr -d ' ')
[[ "$n" == 1 ]] && pass "only Tetituts.app remains in output dir" || fail "output dir has $n entries"
tail -n 1 "$work/r.log" | grep -q '^Created ' && pass "--replace prints Created" || fail "--replace last line"

# --replace into empty dir works as plain build
bash "$build" "$work/exe-a" "$work/fresh" --replace >/dev/null 2>&1 && [[ -d "$work/fresh/Tetituts.app" ]] \
  && pass "--replace with no existing bundle" || fail "--replace with no existing bundle"

# --- option ordering / via sh ---
expect_rc "options before positionals" 0 bash "$build" --replace "$work/exe-a" "$work/o1"
expect_rc "options between positionals" 0 bash "$build" "$work/exe-a" --replace "$work/o2"
expect_rc "options after positionals" 0 bash "$build" "$work/exe-a" "$work/o3" --replace
expect_rc "invoked via sh" 0 sh "$build" "$work/exe-a" "$work/o4"
[[ -d "$work/o4/Tetituts.app" ]] && pass "sh invocation produced bundle" || fail "sh invocation no bundle"
expect_rc "old two-arg usage" 0 bash "$build" "$work/exe-a" "$work/o5"
expect_rc "relative executable path" 0 bash -c "cd '$work' && bash '$build' exe-a o6"

# --- argument errors ---
expect_rc "no args -> 2" 2 bash "$build"
expect_rc "one arg -> 2" 2 bash "$build" "$work/exe-a"
expect_rc "three positionals -> 2" 2 bash "$build" "$work/exe-a" "$work/x" "$work/y"
expect_rc "unknown option -> 2" 2 bash "$build" "$work/exe-a" "$work/x" --bogus
expect_rc "--identity without value -> 2" 2 bash "$build" "$work/exe-a" "$work/x" --identity
expect_rc "--keychain without --identity -> 2" 2 bash "$build" "$work/exe-a" "$work/x" --keychain "$work/kc.keychain-db"
expect_rc "--help -> 0" 0 bash "$build" --help
expect_rc "missing executable -> 1" 1 bash "$build" "$work/nope" "$work/x"
printf 'x' >"$work/notexec"; chmod 644 "$work/notexec"
expect_rc "non-executable -> 1" 1 bash "$build" "$work/notexec" "$work/x"
[[ ! -e "$work/x" ]] && pass "bad input created no output dir" || fail "output dir created for bad input"

# --- identity negative path ---
neg="$work/neg"
ident="Tetituts Nonexistent $$"
bash "$build" "$work/exe-a" "$neg" --identity "$ident" >"$work/neg.log" 2>&1; rc=$?
[[ $rc -ne 0 ]] && pass "nonexistent identity fails (rc=$rc)" || fail "nonexistent identity succeeded"
leftovers "$neg" && fail "staging left after identity failure" || pass "no staging after identity failure"
[[ ! -e "$neg/Tetituts.app" ]] && pass "no half-built bundle after identity failure" || fail "bundle exists after identity failure"
# failed --replace leaves the existing bundle untouched
before=$(shasum "$exe" | cut -d' ' -f1)
bash "$build" "$work/exe-a" "$out" --replace --identity "$ident" >/dev/null 2>&1; rc=$?
after=$(shasum "$exe" | cut -d' ' -f1)
[[ $rc -ne 0 && "$before" == "$after" ]] && pass "failed --replace keeps old bundle" || fail "failed --replace damaged old bundle"
leftovers "$out" && fail "staging left after failed replace" || pass "no staging after failed replace"

# --- verify-requirement.sh ---
bash "$build" "$work/exe-a" "$work/va" >/dev/null 2>&1
bash "$build" "$work/exe-b" "$work/vb" >/dev/null 2>&1
expect_rc "verify: two ad-hoc bundles -> 1" 1 bash "$verify" "$work/va/Tetituts.app" "$work/vb/Tetituts.app"
expect_rc "verify: no args -> 2" 2 bash "$verify"
expect_rc "verify: one arg -> 2" 2 bash "$verify" "$work/va/Tetituts.app"
expect_rc "verify: three args -> 2" 2 bash "$verify" a b c
expect_rc "verify: --help -> 0" 0 bash "$verify" --help
expect_rc "verify: missing bundle -> 1" 1 bash "$verify" "$work/va/Tetituts.app" "$work/missing.app"

echo
if [[ $fails -eq 0 ]]; then echo "ALL PASSED"; exit 0; else echo "$fails FAILED"; exit 1; fi
