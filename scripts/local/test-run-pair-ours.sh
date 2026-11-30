#!/bin/sh
# Uji ours()/track() run-pair.sh (E-3): --stop hanya boleh mengenai pid yang diluncurkan skrip.
# Tanpa GUI, tanpa build; proses uji hanya sleep/python3 di direktori sementara. Kode keluar 0 = lulus.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
STATE=$(mktemp -d "${TMPDIR:-/tmp}/run-pair-ours.XXXXXX")
PIDS=""
trap 'for p in $PIDS; do kill -9 "$p" 2>/dev/null || true; done; wait 2>/dev/null; rm -rf "$STATE"' EXIT
# SRC: skrip yang diuji; uji mutan memakai salinan (RUN_PAIR_SRC) agar berkas repo tidak pernah diubah.
SRC=${RUN_PAIR_SRC:-$HERE/run-pair.sh}
eval "$(sed -n '/^track() {/p; /^ours() {/,/^}/p; /^re_esc() {/p; /^kill_launched() {/,/^}/p; /^STALE=/p; /^stop_all() {/,/^}/p' "$SRC")"
err() { printf '%s\n' "$*" >&2; }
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
# C-1: lstart tercatat di satu locale/zona waktu harus tetap cocok di locale/zona lain (--stop dari terminal lain).
spawn sleep 86400
track "$LAST"; L1=$LAST
if (export LC_ALL=fr_FR.UTF-8 TZ=Asia/Jakarta; ours "$L1"); then got=0; else got=1; fi
[ $got = 0 ] && echo "ok   ours() tahan locale/TZ berbeda" || { echo "GAGAL ours() bergantung locale/TZ"; fail=1; }
(export LC_ALL=fr_FR.UTF-8 TZ=Asia/Jakarta; track "$L1")
[ "$(tail -n 1 "$STATE/lstart.$L1")" = "$(LC_ALL=C TZ=UTC0 ps -p "$L1" -o lstart=)" ] && echo "ok   track() mencatat lstart format C/UTC0" || { echo "GAGAL track() bergantung locale/TZ"; fail=1; }

# C-1: stop_all dengan pid hidup yang tak cocok: peringatan, tidak dibunuh, kunci GUI dibiarkan.
LOCK_DIR=$STATE/lock
setup_stop() { rm -rf "$LOCK_DIR"; mkdir "$LOCK_DIR"; echo "$1" > "$LOCK_DIR/pid"; echo 1 > "$STATE/lockowner"
  echo "$1" > "$STATE/pids"; rm -f "$STATE"/lstart.*; }
spawn sleep 86400; ST=$LAST
setup_stop "$ST"; echo "Thu Jan  1 00:00:00 1970" > "$STATE/lstart.$ST"
stop_all 2> "$STATE/stop.err"
if kill -0 "$ST" 2>/dev/null; then echo "ok   stop_all tidak membunuh pid hidup tak cocok"; else echo "GAGAL stop_all membunuh pid tak cocok"; fail=1; fi
{ [ -n "$STALE" ] && grep -q PERINGATAN "$STATE/stop.err"; } && echo "ok   stop_all memperingatkan pid hidup tak cocok" || { echo "GAGAL tak ada peringatan/STALE"; fail=1; }
[ -d "$LOCK_DIR" ] && echo "ok   kunci GUI tidak dilepas saat ada pid tak cocok" || { echo "GAGAL kunci GUI dilepas"; fail=1; }
# kontrol: pid cocok dihentikan dan kunci dilepas.
spawn sleep 86400; ST=$LAST
setup_stop "$ST"; echo "$ST" > "$STATE/pids"; LC_ALL=C TZ=UTC0 ps -p "$ST" -o lstart= > "$STATE/lstart.$ST"
stop_all 2>/dev/null; sleep 0.5
if kill -0 "$ST" 2>/dev/null; then echo "GAGAL stop_all tak membunuh pid cocok"; fail=1; else echo "ok   stop_all membunuh pid cocok"; fi
{ [ -z "$STALE" ] && [ ! -d "$LOCK_DIR" ]; } && echo "ok   kunci GUI dilepas bila semua cocok" || { echo "GAGAL kunci tak dilepas"; fail=1; }

# C-2/C-3: kill_launched menghentikan profil yang diluncurkan tetapi belum tercatat; pola berjangkar + nama profil + spasi.
# Biner palsu = symlink ke yes (argv[0] = jalur bundel, seperti biner Mach-O asli); stdout ke fifo yang tak dibaca (memblok, tanpa CPU).
if [ -x /usr/bin/yes ]; then
  DEV_HOME=$STATE; NA=a; NB=b
  BIN=$STATE/Tetituts.app/Contents/MacOS/tetituts-desktop; rm -f "$BIN"; ln -s /usr/bin/yes "$BIN"
  mkfifo "$STATE/blk"; exec 3<>"$STATE/blk"
  spawnb() { "$@" >&3 2>/dev/null & PIDS="$PIDS $!"; LAST=$!; sleep 0.3; }
  spawnb "$BIN" --profile a --port 1; PA=$LAST
  spawnb "$BIN" --profile b --port 2; PB=$LAST
  spawnb "$BIN" --profile a-x1 --port 3; PAX=$LAST   # nama profil lain berawalan a
  spawn python3 -I -c 'import time; time.sleep(30)' "$BIN" --profile a --port 4; PDEC=$LAST   # argumen memuat pola, bukan argv[0]
  kill_launched
  alive() { kill -0 "$1" 2>/dev/null; }
  { ! alive "$PA" && ! alive "$PB"; } && echo "ok   kill_launched menghentikan a dan b tak tercatat" || { echo "GAGAL kill_launched tak menghentikan a/b"; fail=1; }
  alive "$PAX" && echo "ok   kill_launched tidak menyentuh profil a-x1" || { echo "GAGAL a-x1 terbunuh"; fail=1; }
  alive "$PDEC" && echo "ok   kill_launched tidak menyentuh proses berargumen pola (berjangkar)" || { echo "GAGAL pola tak berjangkar"; fail=1; }
else echo "GAGAL /usr/bin/yes tidak ada (kill_launched tak teruji)"; fail=1; fi
[ $fail = 0 ] && echo "result=lulus" || { echo "result=gagal"; exit 1; }
