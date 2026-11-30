#!/bin/sh
# Uji ours()/track() run-pair.sh (E-3): --stop hanya boleh mengenai pid yang diluncurkan skrip.
# Tanpa GUI, tanpa build; proses uji hanya sleep/python3 di direktori sementara. Kode keluar 0 = lulus.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
STATE=$(mktemp -d "${TMPDIR:-/tmp}/run-pair-ours.XXXXXX")
PIDS=""
trap 'for p in $PIDS; do kill -9 "$p" 2>/dev/null || true; done; wait 2>/dev/null; rm -rf "$STATE"' EXIT
eval "$(sed -n '/^track() {/p; /^ours() {/,/^}/p' "$HERE/run-pair.sh")"
fail=0
expect() { # harap(0|1) pid label
  if ours "$2"; then got=0; else got=1; fi
  if [ "$got" = "$1" ]; then echo "ok   $3"; else echo "GAGAL $3 (harap $1, dapat $got)"; fail=1; fi
}
spawn() { "$@" >/dev/null 2>&1 & PIDS="$PIDS $!"; LAST=$!; sleep 0.3; }

# Proses lain yang argumennya memuat jalur repo (seperti sesi agent/cargo): tidak boleh cocok.
spawn python3 -I -c 'import time; time.sleep(30)' "$HERE/../../Tetituts" /Users/x/Documents/Tetituts
track "$LAST"; expect 1 "$LAST" "proses berargumen jalur repo Tetituts"
spawn python3 -I -c 'import time; time.sleep(30)' tetituts headless_peer
track "$LAST"; expect 1 "$LAST" "proses berargumen 'tetituts headless_peer'"
# Biner yang memang diluncurkan skrip: cocok.
spawn sleep 86400
track "$LAST"; expect 0 "$LAST" "sleep 86400 tercatat"
mkdir -p "$STATE/Tetituts.app/Contents/MacOS"
printf '#!/usr/bin/python3 -I\nimport time; time.sleep(30)\n' > "$STATE/Tetituts.app/Contents/MacOS/tetituts-desktop"
chmod +x "$STATE/Tetituts.app/Contents/MacOS/tetituts-desktop"
spawn "$STATE/Tetituts.app/Contents/MacOS/tetituts-desktop" --profile a --port 1
track "$LAST"; expect 0 "$LAST" "bundel tetituts-desktop --profile a"
# Pid dipakai ulang (lstart berbeda) atau tak tercatat: tidak cocok.
echo "Thu Jan  1 00:00:00 1970" > "$STATE/lstart.$LAST"; expect 1 "$LAST" "lstart berbeda (pid dipakai ulang)"
spawn sleep 86400
expect 1 "$LAST" "pid tak tercatat"
[ $fail = 0 ] && echo "result=lulus" || { echo "result=gagal"; exit 1; }
