#!/bin/bash
# Checks two bundles share the same stable designated requirement (see WS-03 contract).
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: verify-requirement.sh <app-a> <app-b>

Exit 0 only if `codesign -d -r-` of both bundles is identical, contains no
cdhash, and contains identifier "local.tetituts.desktop". Prints the requirement.
Exit 1 on mismatch, 2 on bad arguments.
EOF
}

case "${1:-}" in -h|--help) usage; exit 0 ;; esac
if [[ $# -ne 2 ]]; then usage >&2; exit 2; fi

req_of() {
  local out
  out=$(codesign -d -r- "$1" 2>/dev/null) || { echo "codesign cannot read requirement of: $1" >&2; return 1; }
  grep '^designated' <<<"$out" || { echo "No designated requirement in: $1" >&2; return 1; }
}

for a in "$1" "$2"; do
  [[ -d "$a" ]] || { echo "Not a bundle: $a" >&2; exit 1; }
done

req_a=$(req_of "$1") || exit 1
req_b=$(req_of "$2") || exit 1
echo "$1: $req_a"
echo "$2: $req_b"

status=0
if [[ "$req_a" != "$req_b" ]]; then
  echo "FAIL: requirements differ" >&2; status=1
fi
if grep -q 'cdhash' <<<"$req_a$req_b"; then
  echo "FAIL: requirement contains cdhash (not a stable identity signature)" >&2; status=1
fi
for r in "$req_a" "$req_b"; do
  if ! grep -qF 'identifier "local.tetituts.desktop"' <<<"$r"; then
    echo "FAIL: requirement lacks identifier \"local.tetituts.desktop\"" >&2; status=1
  fi
done
[[ $status -ne 0 ]] || echo "OK: requirements identical and stable"
exit $status
