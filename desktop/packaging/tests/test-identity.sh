#!/bin/bash
# Test create-dev-identity.sh using disposable keychains in a temporary directory.
# Every identity creation uses --no-trust.
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/../create-dev-identity.sh"
SEC=/usr/bin/security
login_kc="$HOME/Library/Keychains/login.keychain-db"

work=$(mktemp -d "${TMPDIR:-/tmp}/ws03-identity-test.XXXXXX")
kc="$work/test.keychain-db"; kc2="$work/pw.keychain-db"; kc3="$work/dot.keychain-db"
export TETITUTS_KEYCHAIN_PASSWORD="pw-$$-$RANDOM"
cn="Tetituts WS03 Test $$"

snap_list() { $SEC list-keychains -d user </dev/null 2>&1; }
snap_default() { $SEC default-keychain -d user </dev/null 2>&1; }
snap_login() { $SEC find-certificate -a -c "Tetituts" "$login_kc" </dev/null 2>&1 | /usr/bin/shasum; }
snap_trust() { $SEC dump-trust-settings </dev/null 2>&1 | /usr/bin/shasum; }

orig_list=$(snap_list); orig_default=$(snap_default)
orig_login=$(snap_login); orig_trust=$(snap_trust)
orig_list_args=()
while IFS= read -r l; do l=${l#*\"}; l=${l%\"*}; [[ -n "$l" ]] && orig_list_args+=("$l"); done <<<"$orig_list"
orig_default_path=${orig_default#*\"}; orig_default_path=${orig_default_path%\"*}

pass=0; fail=0; skip=0
P() { echo "PASS: $1"; pass=$((pass+1)); }
F() { echo "FAIL: $1"; fail=$((fail+1)); }
S() { echo "SKIP: $1"; skip=$((skip+1)); }
expect_rc() { # label expected_status actual_status
  if [[ "$3" == "$2" ]]; then P "$1 (rc=$3)"; else F "$1 (rc=$3, expected $2)"; fi
}

# Restore the search list immediately after create-keychain. Cleanup removes the test keychains
# and the working directory.
restore() {
  for k in "$kc" "$kc2" "$kc3"; do $SEC delete-keychain "$k" </dev/null >/dev/null 2>&1 || true; done
  rm -rf "$work"
}
trap restore EXIT

count_cn() { # count_cn [cn] [keychain] counts certificates with an exact subject CN match.
  local want="${1:-$cn}" k="${2:-$kc}" n=0 f s
  $SEC find-certificate -a -c "$want" -p "$k" </dev/null 2>/dev/null > "$work/c.pem"
  rm -rf "$work/split"; mkdir "$work/split"
  /usr/bin/awk -v dir="$work/split" '/-----BEGIN CERTIFICATE-----/{i++; f=sprintf("%s/c%d.pem",dir,i)} f{print > f} /-----END CERTIFICATE-----/{f=""}' "$work/c.pem"
  for f in "$work"/split/c*.pem; do
    [[ -e "$f" ]] || continue
    s=$(/usr/bin/openssl x509 -in "$f" -noout -subject -nameopt multiline 2>/dev/null | /usr/bin/sed -n 's/^ *commonName *= //p')
    [[ "$s" == "$want" ]] && n=$((n+1))
  done
  echo "$n"
}
# import_ident <cn> <keychain> imports a self-signed identity without setting a partition list.
import_ident() {
  local c="$1" k="$2" b="$work/i-$RANDOM"
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=$c" -keyout "$b.key" -out "$b.crt" 2>/dev/null
  P12PASS=x /usr/bin/openssl pkcs12 -export -inkey "$b.key" -in "$b.crt" -name "$c" -passout env:P12PASS -out "$b.p12"
  $SEC import "$b.p12" -k "$k" -P x -T /usr/bin/codesign </dev/null >/dev/null 2>&1
}
# new_kc <path> creates a test keychain and immediately restores the original search list.
new_kc() {
  $SEC create-keychain -p "$TETITUTS_KEYCHAIN_PASSWORD" "$1" </dev/null || return 1
  [[ ${#orig_list_args[@]} -gt 0 ]] && $SEC list-keychains -d user -s "${orig_list_args[@]}" </dev/null >/dev/null 2>&1
  $SEC unlock-keychain -p "$TETITUTS_KEYCHAIN_PASSWORD" "$1" </dev/null
}

new_kc "$kc" || { echo "FAIL: create-keychain"; exit 1; }
post_create_list=$(snap_list); post_create_default=$(snap_default)
[[ "$post_create_list" == "$orig_list" ]] && P "C4 Search list matches the original before running the script" || F "C4 Search list changed after new_kc"

# 1
"$script" --check --no-trust --name "$cn" --keychain "$kc" </dev/null >/dev/null 2>&1; expect_rc "1 --check with an empty keychain" 1 $?
"$script" --check --name "$cn" --keychain "$kc" </dev/null >/dev/null 2>&1; expect_rc "1b --check with an empty keychain and trust required" 1 $?

# 2
out=$("$script" --dry-run </dev/null 2>&1); rc=$?
expect_rc "2 --dry-run without --keychain" 0 $rc
[[ "$out" == *login.keychain-db* && "$out" == *add-trusted-cert* ]] && P "2 Dry run names the login keychain and add-trusted-cert" || F "2 Unexpected dry run output"
[[ "$(snap_login)" == "$orig_login" ]] && P "2 Login keychain stayed intact" || F "2 Login keychain changed"
[[ "$(snap_trust)" == "$orig_trust" ]] && P "2 Trust settings stayed intact" || F "2 Trust settings changed"
out=$("$script" --dry-run --no-trust --name "$cn" --keychain "$kc" </dev/null 2>&1); rc=$?
[[ $rc -eq 0 && $(count_cn) -eq 0 ]] && P "2b Dry run with --keychain created no identity" || F "2b Dry run changed the keychain"


# 0: Import an unrelated key with a known partition list (apple-tool: only) and
# three similarly named keys to check that matching is exact.
other_cn="Tetituts WS03 Other $$"
import_ident "$other_cn" "$kc"
$SEC set-key-partition-list -S apple-tool: -s -l "$other_cn" -k "$TETITUTS_KEYCHAIN_PASSWORD" "$kc" </dev/null >/dev/null 2>&1
lower_cn=$(echo "$cn" | /usr/bin/tr 'A-Z' 'a-z')
for sim in "$cn Old" "Old $cn" "$lower_cn"; do import_ident "$sim" "$kc"; done
[[ "$(count_cn "$other_cn")" -eq 1 && "$(count_cn "$cn Old")" -eq 1 && "$(count_cn "Old $cn")" -eq 1 && "$(count_cn "$lower_cn")" -eq 1 ]] \
  && P "0 Imported the unrelated key and three similarly named keys" || F "0 Could not import the unrelated or similarly named keys"

# 3
"$script" --keychain "$kc" --no-trust --name "$cn" </dev/null >"$work/out3.txt" 2>&1; expect_rc "3 Create identity with --no-trust" 0 $?
[[ "$(count_cn)" -eq 1 ]] && P "3 One certificate matches the test CN" || F "3 Certificate count = $(count_cn)"
sha3=$(sed -n 's/.*SHA-1: //p' "$work/out3.txt" | tail -1)
[[ -n "$sha3" ]] && echo "  (Verification output: $(grep -c 'Verification passed' "$work/out3.txt") matching lines)"

# 3b: Register the new key, match exactly one key, and preserve the other keys.
grep -q "keys updated = 1" "$work/out3.txt" && P "3b set-key-partition-list matched exactly one key" || F "3b Expected one key to be updated: $(grep 'keys updated' "$work/out3.txt")"
# The command reports exactly one match in the presence of four unrelated or similarly named keys.
# A keychain dump does not show changes made by set-key-partition-list.
$SEC dump-keychain -a "$kc" </dev/null 2>/dev/null | grep -qF '/usr/bin/codesign (OK)' && P "3b The keychain ACL contains /usr/bin/codesign" || F "3b The keychain ACL is missing /usr/bin/codesign"
S "3b The test keychain's partition list (apple-tool:/codesign:) is not visible through dump-keychain or SecACL, and set-key-partition-list leaves the test keychain file intact"

# 4
"$script" --keychain "$kc" --no-trust --name "$cn" </dev/null >"$work/out4.txt" 2>&1; expect_rc "4 Rerun the script to verify idempotency" 0 $?
[[ "$(count_cn)" -eq 1 ]] && P "4 Certificate count remains one" || F "4 Certificate count = $(count_cn)"
[[ "$(sed -n 's/.*SHA-1: //p' "$work/out4.txt" | tail -1)" == "$sha3" ]] && P "4 SHA-1 stayed the same" || F "4 SHA-1 changed"

# A partition-list failure exits with an error. Rerunning repairs it and is idempotent.
cn2="Tetituts WS03 Pw $$"
new_kc "$kc2" || { echo "FAIL: create kc2"; exit 1; }
TETITUTS_KEYCHAIN_PASSWORD=incorrect "$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >"$work/o1a.txt" 2>"$work/e1a.txt"; rc=$?
[[ $rc -ne 0 ]] && P "C1a Incorrect password returned a nonzero exit code (rc=$rc)" || F "C1a Incorrect password returned exit code 0"
grep -q "FAIL:.*partition list.*Rerun" "$work/e1a.txt" && P "C1a The error and retry instructions appear on stderr" || F "C1a Missing error message: $(cat "$work/e1a.txt")"
[[ "$(count_cn "$cn2" "$kc2")" -eq 1 ]] && P "C1a The certificate was imported before the access configuration failed" || F "C1a Expected one certificate"
"$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >"$work/o1b.txt" 2>&1; rc=$?
expect_rc "C1b Rerun with the correct password" 0 $rc
grep -q "keys updated = 1" "$work/o1b.txt" && P "C1b Output reports 'keys updated = 1'" || F "C1b Missing 'keys updated = 1': $(cat "$work/o1b.txt")"
sha1b=$(sed -n 's/.*SHA-1: //p' "$work/o1b.txt" | tail -1)
"$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >"$work/o1c.txt" 2>&1; rc=$?
expect_rc "C1c Run the script again" 0 $rc
[[ -n "$sha1b" && "$(sed -n 's/.*SHA-1: //p' "$work/o1c.txt" | tail -1)" == "$sha1b" && "$(count_cn "$cn2" "$kc2")" -eq 1 ]] && P "C1c Idempotent run preserved the SHA-1 and the single certificate" || F "C1c Repeated run changed the identity"
grep -q "keys updated = 1" "$work/o1c.txt" && P "C1c Rerun applied the partition list" || F "C1c Rerun omitted the partition-list step"
TETITUTS_KEYCHAIN_PASSWORD=incorrect "$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >/dev/null 2>&1; rc=$?
[[ $rc -ne 0 ]] && P "C1d Incorrect password with an existing identity returned a nonzero exit code (rc=$rc)" || F "C1d Rerun succeeded with an incorrect password"
TETITUTS_KEYCHAIN_PASSWORD=incorrect "$script" --check --keychain "$kc2" --no-trust --name "$cn2" </dev/null >/dev/null 2>&1; expect_rc "C1e --check is read-only and skips the partition-list step" 0 $?

# A period in the CN matches a literal period.
new_kc "$kc3" || { echo "FAIL: create kc3"; exit 1; }
import_ident "AbxDev $$" "$kc3"
"$script" --keychain "$kc3" --no-trust --name "Ab.Dev $$" </dev/null >"$work/o7b.txt" 2>&1; expect_rc "C7b Created CN 'Ab.Dev' with an existing 'AbxDev' key" 0 $?
grep -q "keys updated = 1" "$work/o7b.txt" && P "C7b 'Ab.Dev' updated exactly one key, excluding 'AbxDev'" || F "C7b $(grep 'keys updated\|already exists' "$work/o7b.txt")"

# System keychains return exit code 2, including through symlinks and in dry runs.
for bad in /Library/Keychains/System.keychain /System/Library/Keychains/SystemRootCertificates.keychain /Network/x.keychain; do
  out=$("$script" --dry-run --keychain "$bad" </dev/null 2>&1); rc=$?
  expect_rc "C2 --dry-run --keychain $bad" 2 $rc
done
out=$("$script" --dry-run --keychain /Library/Keychains/System.keychain </dev/null 2>&1)
[[ "$out" == *"system location"* ]] && P "C2 Reported the system location" || F "C2 Missing diagnostic: $out"
ln -s /Library/Keychains "$work/lnk"
"$script" --dry-run --keychain "$work/lnk/x.keychain-db" </dev/null >/dev/null 2>&1; expect_rc "C2 Directory symlink to /Library/Keychains" 2 $?
ln -s /Library/Keychains/System.keychain "$work/sys.kc"
"$script" --dry-run --keychain "$work/sys.kc" </dev/null >/dev/null 2>&1; expect_rc "C2 File symlink to System.keychain" 2 $?
"$script" --dry-run --keychain "$work/nodir/x.keychain-db" </dev/null >/dev/null 2>&1; expect_rc "C2 Missing directory" 2 $?
"$script" --dry-run --keychain "$kc" </dev/null >/dev/null 2>&1; expect_rc "C2 Valid test keychain is accepted" 0 $?
# C-2': Alternate paths to System.keychain (case, leading //, volume) return exit code 2.
for bad in /library/keychains/System.keychain //Library/Keychains/System.keychain; do
  "$script" --dry-run --keychain "$bad" </dev/null >/dev/null 2>&1; expect_rc "C2' --dry-run --keychain $bad" 2 $?
done
vol_kc="/Volumes/Macintosh HD/Library/Keychains/System.keychain"
if [[ -e "$vol_kc" ]]; then
  out=$("$script" --dry-run --keychain "$vol_kc" </dev/null 2>&1); rc=$?
  expect_rc "C2' --dry-run --keychain $vol_kc" 2 $rc
  [[ "$out" == *"system location"* || "$out" == *"owned by another user"* ]] && P "C2' Reported why the volume path was rejected" || F "C2' Missing rejection message: $out"
else
  S "C2' $vol_kc does not exist on this machine"
fi
# The ownership check also rejects root-owned directories outside the denylist.
out=$("$script" --dry-run --keychain /usr/share/x.keychain-db </dev/null 2>&1); rc=$?
expect_rc "C2' Reject the root-owned directory /usr/share" 2 $rc
[[ "$out" == *"owned by another user"* ]] && P "C2' Reported the ownership error" || F "C2' Missing ownership message: $out"
"$script" --dry-run --keychain /private/tmp/x.keychain-db </dev/null >/dev/null 2>&1; expect_rc "C2' /private/tmp (owned by root) is rejected" 2 $?
# N-2: --check returns 1 for an invalid keychain path.
"$script" --check --keychain "$work/nodir/x.keychain-db" </dev/null >/dev/null 2>&1; expect_rc "N-2 --check Missing directory" 1 $?
"$script" --check --keychain //Library/Keychains/System.keychain </dev/null >/dev/null 2>&1; expect_rc "N-2 --check with a system keychain" 1 $?
"$script" --check --bogus </dev/null >/dev/null 2>&1; expect_rc "N-2 --check returns 2 for an unknown option" 2 $?
# N-1: Verify the dry run describes which steps run for an existing identity.
out=$("$script" --dry-run --keychain "$kc" </dev/null 2>&1)
[[ "$out" != *"valid, done"* && "$out" == *"Skip steps 2–4"* ]] && P "N-1 Dry run step 1 is accurate" || F "N-1 Unexpected dry run output: $out"

# 5
"$script" --check --no-trust --keychain "$kc" --name "$cn" </dev/null >/dev/null 2>&1; expect_rc "5 --check --no-trust" 0 $?
"$script" --check --keychain "$kc" --name "$cn" </dev/null >/dev/null 2>&1; rc5b=$?
echo "  (info: --check requiring trust returned $rc5b for an untrusted identity, expected 1)"
[[ $rc5b -eq 1 ]] && P "5b --check requires a trusted identity by default" || F "5b rc=$rc5b"

# 6
cp /usr/bin/true "$work/true-copy"
cs_err=$(/usr/bin/codesign --force --keychain "$kc" -s "$sha3" "$work/true-copy" 2>&1 </dev/null); rc=$?
if [[ $rc -ne 0 ]]; then
  S "6 codesign rejected the untrusted identity: $cs_err"
else
  req=$(/usr/bin/codesign -d -r- "$work/true-copy" 2>&1)
  if [[ "$req" == *cdhash* ]]; then F "6 The designated requirement contains cdhash: $req"; else P "6 codesign used the untrusted identity and produced a requirement without cdhash"; fi
  echo "  requirement: $(echo "$req" | grep designated)"
fi

# 7: Second certificate with the same CN.
cat > "$work/dup.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = v3
[dn]
CN = $cn
[v3]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 30 -config "$work/dup.cnf" -keyout "$work/dup.key" -out "$work/dup.crt" 2>/dev/null
P12PASS=dup /usr/bin/openssl pkcs12 -export -inkey "$work/dup.key" -in "$work/dup.crt" -name "$cn" -passout env:P12PASS -out "$work/dup.p12"
$SEC import "$work/dup.p12" -k "$kc" -P dup -T /usr/bin/codesign </dev/null >/dev/null 2>&1
if [[ "$(count_cn)" -eq 2 ]]; then
  "$script" --keychain "$kc" --no-trust --name "$cn" </dev/null >"$work/out7.txt" 2>&1; expect_rc "7 Reject a duplicate certificate CN" 1 $?
  grep -q "Remove duplicates in Keychain Access" "$work/out7.txt" && P "7 Showed cleanup instructions" || F "7 Missing cleanup instructions"
  "$script" --check --no-trust --keychain "$kc" --name "$cn" </dev/null >/dev/null 2>&1; expect_rc "7b --check with a duplicate CN" 1 $?
else
  F "7 Setup failed to import a second certificate (count=$(count_cn))"
fi

# 8
"$script" --bogus </dev/null >/dev/null 2>&1; expect_rc "8 Invalid argument" 2 $?
"$script" --name >/dev/null 2>&1 </dev/null; expect_rc "8 --name without a value" 2 $?
"$script" --name 'a/b' --dry-run </dev/null >/dev/null 2>&1; expect_rc "8 Invalid CN" 2 $?
"$script" --help </dev/null >/dev/null 2>&1; expect_rc "8 --help" 0 $?
sh "$script" --help </dev/null >/dev/null 2>&1; expect_rc "8 sh --help (re-exec bash)" 0 $?

# 9 Before cleanup, check the original search list and default from test keychain creation onward.
[[ "$(snap_list)" == "$post_create_list" && "$(snap_list)" == "$orig_list" ]] && P "9 Search list matched the original throughout the test (C4)" || F "9 Search list changed"
[[ "$(snap_default)" == "$post_create_default" ]] && P "9 The default keychain stayed the same" || F "9 The script changed the default keychain"
[[ "$(snap_login)" == "$orig_login" ]] && P "9 Login keychain stayed intact" || F "9 Login keychain changed"
[[ "$(snap_trust)" == "$orig_trust" ]] && P "9 Trust settings stayed intact" || F "9 Trust settings changed"

# Run cleanup and compare the result with the original state.
trap - EXIT; restore
[[ "$(snap_list)" == "$orig_list" ]] && P "9 The search list matches the original after cleanup" || F "9 The search list differs from the original after cleanup"
[[ "$(snap_default)" == "$orig_default" ]] && P "9 The default keychain matches the original" || F "9 The default keychain differs from the original"
[[ ! -e "$kc" ]] && P "The test keychain was removed" || F "The test keychain still exists"

echo "Summary: PASS=$pass FAIL=$fail SKIP=$skip"
[[ $fail -eq 0 ]]
