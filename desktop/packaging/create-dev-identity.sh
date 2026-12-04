#!/bin/bash
# Creates a self-signed local code signing identity ("Tetituts Local Dev") so
# macOS privacy permissions persist across builds. Run in your terminal for H-1a.
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -euo pipefail

DEFAULT_CN="Tetituts Local Dev"
OPENSSL=/usr/bin/openssl

usage() {
  cat <<USAGE
Usage: create-dev-identity.sh [--name <CN>] [--keychain <path>] [--no-trust] [--check] [--dry-run]

  --name <CN>        Identity common name (default: "$DEFAULT_CN")
  --keychain <path>  Target keychain (default: your login keychain). Its directory
                     must exist and belong to you, along with the file if it
                     already exists. The script checks ownership after resolving
                     symlinks. Disallowed paths exit 2, or 1 with --check.
                     System paths (/Library, /System, /Network, /private/var/db)
                     are disallowed regardless of capitalization.
  --no-trust         Skip add-trusted-cert (for testing)
  --check            Check only. Exit 0 if the identity exists and is valid, 1
                     if the check fails (including missing or disallowed
                     keychain paths), and 2 for invalid arguments
  --dry-run          Print the planned commands
  -h, --help         Show help

The script uses a user-owned keychain and changes trust in the user domain.
It leaves the search list, default keychain, system keychains, and admin trust
settings intact. Rerunning it for an existing identity repeats the codesign
partition-list step, which prompts for your keychain password again.
USAGE
}
die_usage() { echo "create-dev-identity.sh: $1" >&2; usage >&2; exit 2; }
# An invalid keychain path exits 2, or 1 with --check.
die_kc() {
  if [[ $check -eq 1 ]]; then echo "create-dev-identity.sh: $1" >&2; exit 1; fi
  die_usage "$1"
}

cn="$DEFAULT_CN"; keychain=""; no_trust=0; check=0; dry=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --name) [[ $# -ge 2 ]] || die_usage "--name requires a value"; cn=$2; shift 2 ;;
    --keychain) [[ $# -ge 2 ]] || die_usage "--keychain requires a value"; keychain=$2; shift 2 ;;
    --no-trust) no_trust=1; shift ;;
    --check) check=1; shift ;;
    --dry-run) dry=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die_usage "Unknown argument: $1" ;;
  esac
done
[[ -n "$cn" && "$cn" =~ ^[A-Za-z0-9][A-Za-z0-9\ ._-]*$ ]] || die_usage "--name must start with an ASCII letter or digit. Spaces, periods, underscores, and hyphens are also allowed after the first character"
[[ $# -eq 0 ]] || die_usage "Unexpected extra arguments"

login_kc="$HOME/Library/Keychains/login.keychain-db"
kc_label="login keychain"
if [[ -n "$keychain" ]]; then
  kc_label="custom keychain"
  # Resolve directory and file symlinks before rejecting system paths.
  kc_dir=$(dirname -- "$keychain"); kc_base=$(basename -- "$keychain")
  kc_dir=$(cd "$kc_dir" 2>/dev/null && pwd -P) || die_kc "--keychain directory was not found: $(dirname -- "$keychain")"
  keychain="$kc_dir/$kc_base"
  kc_hops=0
  while [[ -L "$keychain" && $kc_hops -lt 10 ]]; do
    kc_link=$(readlink "$keychain")
    [[ "$kc_link" == /* ]] || kc_link="$(dirname -- "$keychain")/$kc_link"
    kc_dir=$(cd "$(dirname -- "$kc_link")" 2>/dev/null && pwd -P) || die_kc "--keychain symlink points to a missing directory"
    keychain="$kc_dir/$(basename -- "$kc_link")"
    kc_hops=$((kc_hops+1))
  done
  [[ ! -L "$keychain" ]] || die_kc "--keychain symlink chain is too long: $keychain"
  # APFS may ignore case, and pwd -P preserves an initial //. Normalize both for the denylist.
  kc_norm=$(printf '%s' "$keychain" | /usr/bin/tr -s '/' | /usr/bin/tr 'A-Z' 'a-z')
  case "$kc_norm" in
    /library/*|/system/*|/network/*|/private/var/db/*)
      die_kc "--keychain points to a system location ($keychain). Use a keychain in a directory you own." ;;
  esac
  # Ownership also covers aliases to system locations, for example /Volumes/<disk>/Library/...
  [[ -O "$kc_dir" ]] || die_kc "--keychain directory is owned by another user ($kc_dir). Use a directory you own."
  [[ ! -e "$keychain" || -O "$keychain" ]] || die_kc "--keychain file is owned by another user ($keychain)."
else
  keychain=$login_kc
fi

if [[ $dry -eq 1 ]]; then
  cat <<PLAN
[dry-run] No changes made.
  Target keychain: $keychain ($kc_label)
  Identity name: $cn
Planned steps:
  1. Use security find-certificate and find-identity to check for "$cn". Skip steps 2–4 if it already exists.
  2. $OPENSSL req -x509 -newkey rsa:2048 in a temporary directory with mode 700. The certificate is valid for 10 years with keyUsage digitalSignature, extendedKeyUsage codeSigning, and CA:FALSE.
  3. $OPENSSL pkcs12 -export with a temporary random passphrase.
  4. security import <p12> -k "$keychain" -T /usr/bin/codesign
  5. security set-key-partition-list -S apple-tool:,apple:,codesign: -s -l "$cn" "$keychain"
     This step applies only to the exact key label "$cn", prompts for the keychain password in the terminal, and stops the script if it fails.
     The partition-list step also runs for an existing identity.
PLAN
  if [[ $no_trust -eq 1 ]]; then
    echo "  6. (--no-trust) Skip add-trusted-cert."
  else
    echo "  6. security add-trusted-cert -r trustRoot -p codeSign -k \"$keychain\" <certificate> (macOS authorization dialog, user domain)"
  fi
  echo "  7. Sign a copy of /usr/bin/true and run codesign --verify."
  exit 0
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-identity.XXXXXX")
chmod 700 "$tmp"
trap 'rm -rf "$tmp"' EXIT

[[ -f "$keychain" ]] || { [[ $check -eq 1 ]] && exit 1; echo "Keychain not found: $keychain" >&2; exit 1; }

# Save certificates whose CN matches exactly to $tmp/exact/cert-N.pem and print the count.
find_exact() {
  local d="$tmp/exact" f n=0 subj_cn
  rm -rf "$d"; mkdir -p "$d/all"
  /usr/bin/security find-certificate -a -c "$cn" -p "$keychain" > "$d/bundle.pem" 2>/dev/null || true
  /usr/bin/awk -v dir="$d/all" '/-----BEGIN CERTIFICATE-----/{i++; f=sprintf("%s/c%d.pem",dir,i)} f{print > f} /-----END CERTIFICATE-----/{f=""}' "$d/bundle.pem"
  shopt -s nullglob
  for f in "$d"/all/c*.pem; do
    subj_cn=$($OPENSSL x509 -in "$f" -noout -subject -nameopt multiline 2>/dev/null | /usr/bin/sed -n 's/^ *commonName *= //p')
    if [[ "$subj_cn" == "$cn" ]]; then n=$((n+1)); cp "$f" "$d/cert-$n.pem"; fi
  done
  shopt -u nullglob
  echo "$n"
}
sha1_of() { $OPENSSL x509 -in "$1" -noout -fingerprint -sha1 | /usr/bin/sed 's/.*=//; s/://g' | /usr/bin/tr 'a-f' 'A-F'; }
# has_identity <sha1> [valid] checks for a code signing identity with its private key.
has_identity() {
  local out
  if [[ "${2:-}" == valid ]]; then
    out=$(/usr/bin/security find-identity -v -p codesigning "$keychain" 2>/dev/null </dev/null || true)
  else
    out=$(/usr/bin/security find-identity -p codesigning "$keychain" 2>/dev/null </dev/null || true)
  fi
  grep -q "^ *[0-9]*) $1 " <<<"$out"
}

# Count exact $cn key labels using a whole-line fixed-string match.
count_keys() {
  /usr/bin/security dump-keychain "$keychain" 2>/dev/null </dev/null | grep -cxF "    0x00000001 <blob>=\"$cn\"" || true
}

# Grant codesign access to the exact $cn key and stop if it fails.
set_partition_list() {
  local nk pl_args pl_out pl_n pl_rc=0
  nk=$(count_keys)
  if [[ "$nk" -ne 1 ]]; then
    echo "Found $nk keys labeled \"$cn\" in $keychain. The partition list requires exactly one key for the certificate. Remove duplicate or orphaned keys in Keychain Access and rerun the script." >&2
    exit 1
  fi
  pl_args=(-S apple-tool:,apple:,codesign: -s -l "$cn")
  if [[ -n "${TETITUTS_KEYCHAIN_PASSWORD:-}" ]]; then
    pl_args+=(-k "$TETITUTS_KEYCHAIN_PASSWORD")
  else
    echo "Enter your keychain password if set-key-partition-list prompts for it."
  fi
  pl_out=$(/usr/bin/security set-key-partition-list "${pl_args[@]}" "$keychain") || pl_rc=$?   # Keep the password prompt visible on stderr.
  pl_n=$(grep -c '^class: 0x00000010' <<<"$pl_out" || true)
  echo "set-key-partition-list: keys updated = $pl_n (expected 1, the key labeled \"$cn\"), rc=$pl_rc"
  if [[ "$pl_rc" -ne 0 || "$pl_n" -ne 1 ]]; then
    echo "FAIL: The identity was imported, but the codesign partition list could not be set. Rerun the script to retry the keychain password prompt." >&2
    exit 1
  fi
}

count=$(find_exact)
if [[ "$count" -gt 1 ]]; then
  [[ $check -eq 1 ]] && exit 1
  {
    echo "Found $count certificates with CN \"$cn\" in $keychain. The match is ambiguous."
    echo "Remove duplicates in Keychain Access until one or zero certificates and keys named \"$cn\" remain, then rerun the script."
  } >&2
  exit 1
fi

existing_sha=""
if [[ "$count" -eq 1 ]]; then existing_sha=$(sha1_of "$tmp/exact/cert-1.pem"); fi

if [[ $check -eq 1 ]]; then
  [[ -n "$existing_sha" ]] || exit 1
  if [[ $no_trust -eq 1 ]]; then has_identity "$existing_sha" && exit 0 || exit 1; fi
  has_identity "$existing_sha" valid && exit 0 || exit 1
fi

explain() { # explain [already-trusted] omits the trust prompt when trust settings will stay the same.
  local trust_step=1
  [[ $no_trust -eq 0 && "${1:-}" != already-trusted ]] || trust_step=0
  echo
  echo "== What to expect =="
  echo " 1. The terminal may prompt for your Mac login password to unlock your keychain."
  echo "    The prompt comes from security set-key-partition-list. The script does not save the password."
  echo "    The prompt also appears when you run the script again for an existing identity."
  if [[ $trust_step -eq 1 ]]; then
    echo " 2. In the macOS authorization dialog, enter your password or use Touch ID to change certificate trust."
    echo "    The user trust setting applies to code signing only."
  fi
  echo " 3. If codesign asks for key access during signing, choose \"Always Allow\"."
}

verify_sign() { # verify_sign <sha1> signs with the certificate's SHA-1 fingerprint.
  local c="$tmp/true-copy" req
  cp /usr/bin/true "$c"
  /usr/bin/codesign --force --sign "$1" --keychain "$keychain" "$c" >/dev/null 2>&1 \
    || { echo "Verification failed. codesign could not sign with \"$cn\"." >&2; return 1; }
  /usr/bin/codesign --verify --strict "$c" >/dev/null 2>&1 \
    || { echo "Verification failed. codesign --verify rejected the signature." >&2; return 1; }
  req=$(/usr/bin/codesign -d -r- "$c" 2>&1 || true)
  if [[ "$req" == *cdhash* ]]; then
    echo "Verification failed. The designated requirement uses cdhash, which indicates an unrecognized signing certificate." >&2
    return 1
  fi
  echo "Verification passed. Signed a copy of /usr/bin/true with \"$cn\" ($1)."
}

do_trust() {
  echo "Adding user-level code signing trust for \"$cn\"..."
  /usr/bin/security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$1"
}

if [[ -n "$existing_sha" ]]; then
  has_identity "$existing_sha" || { echo "The \"$cn\" certificate in $keychain is missing its private key. Remove it and rerun the script to create the signing identity." >&2; exit 1; }
  if has_identity "$existing_sha" valid; then explain already-trusted; else explain; fi
  echo "Identity \"$cn\" already exists (SHA-1: $existing_sha). Reapplying codesign access..."
  set_partition_list
  if ! has_identity "$existing_sha" valid && [[ $no_trust -eq 0 ]]; then
    do_trust "$tmp/exact/cert-1.pem"
    has_identity "$existing_sha" valid || { echo "The identity is still invalid after updating certificate trust." >&2; exit 1; }
  fi
  verify_sign "$existing_sha"
  echo "Identity \"$cn\" is ready. SHA-1: $existing_sha"; exit 0
fi

# --- Create an identity. ---
stray=$(count_keys)
if [[ "$stray" -ne 0 ]]; then
  echo "Found $stray keys labeled \"$cn\" in $keychain without a matching certificate. Remove those keys in Keychain Access and rerun the script. The partition list must match only the intended key." >&2
  exit 1
fi
cat > "$tmp/openssl.cnf" <<CNF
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
subjectKeyIdentifier = hash
CNF
$OPENSSL req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$tmp/openssl.cnf" -extensions v3 \
  -keyout "$tmp/key.pem" -out "$tmp/cert.pem" 2>/dev/null
p12pass=$($OPENSSL rand -hex 16)
P12PASS=$p12pass $OPENSSL pkcs12 -export -inkey "$tmp/key.pem" -in "$tmp/cert.pem" -name "$cn" \
  -passout env:P12PASS -out "$tmp/id.p12"
new_sha=$(sha1_of "$tmp/cert.pem")

explain
echo
echo "Importing the identity into $keychain..."
# The -P argument appears briefly in ps. It contains a one-time passphrase for the temporary PKCS#12 file.
/usr/bin/security import "$tmp/id.p12" -k "$keychain" -P "$p12pass" -T /usr/bin/codesign >/dev/null
rm -f "$tmp/key.pem" "$tmp/id.p12"

set_partition_list

has_identity "$new_sha" || { echo "Import failed. The identity did not appear in $keychain." >&2; exit 1; }
if [[ $no_trust -eq 1 ]]; then
  echo "(--no-trust) Skipped the certificate trust step."
else
  do_trust "$tmp/cert.pem"
  has_identity "$new_sha" valid || { echo "The identity is invalid after updating certificate trust." >&2; exit 1; }
fi
verify_sign "$new_sha"
echo "Created identity \"$cn\". SHA-1: $new_sha"
