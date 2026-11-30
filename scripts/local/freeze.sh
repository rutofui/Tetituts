#!/bin/sh
# L-07: pembekuan pengendali / tujuan dengan SIGSTOP pada dua headless_peer (tanpa GUI, tanpa tap nyata).
usage() {
  cat <<'U'
Pemakaian: freeze.sh [--report [BERKAS]] [--release] [--limit-ms 2000]
Dua headless_peer (A pengendali, sumber berskrip yang MENAHAN tuts+tombol; B perekam), dipasangkan lewat
--trust/--pair-with, A --focus B. Port 0 (OS memilih). Direktori sementara, dibersihkan di trap.
  (a) SIGSTOP A saat tuts ditahan: B harus melepas semua tuts <= batas (rekaman key_up/button_up).
  (b) SIGSTOP B: A kembali lokal <= batas (focus_local/ended/expired di log A).
  (c) setelah SIGCONT: tidak ada dispatched/tuts-turun baru dengan lease lama.
Env: HEADLESS_PEER=<biner> (bila kosong dibangun: cargo build --locked --example headless_peer
     --features dev-hooks, --release untuk profil release).
Keluaran: key=value di stdout (+ --report). Kode keluar: 0 lulus, 1 gagal, 2 prasyarat, 3 terblokir-manusia.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
REPORT=""; REL=""; LIMIT=2000
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    --release) REL=release ;;
    --limit-ms) [ $# -ge 2 ] || die 2 "--limit-ms butuh angka"; LIMIT=$2; shift ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
case $LIMIT in ''|*[!0-9]*) die 2 "--limit-ms bukan angka" ;; esac
lib_init
report_init
resolve_peer "$REL"
gui_lock
PY="python3 -I $LOCAL_DIR/_lat.py"
FAIL=0

reset_world() {
  for p in $CHILD_PIDS; do kill -CONT "$p" 2>/dev/null || true; kill -TERM "$p" 2>/dev/null || true; done
  sleep 0.5
  for p in $CHILD_PIDS; do kill -9 "$p" 2>/dev/null || true; done
  CHILD_PIDS=""
  rm -rf "$WORK"/* 2>/dev/null || true
}

# up_world: pasang pasangan, tunggu sampai tuts ditahan dan tercatat di B. Skrip A menekan Ctrl (224)
# dan tombol 0 lalu TIDAK melepas.
up_world() {
  printf 'down key 224\ndown button 0\n' > "$WORK/script.txt"
  A_ENV="TETITUTS_SOURCE=script TETITUTS_SCRIPT_PATH=$WORK/script.txt TETITUTS_LATENCY_LOG=$WORK/a.lat"
  B_ENV="TETITUTS_SINK=record TETITUTS_RECORD_PATH=$WORK/b.rec TETITUTS_RECORD_DETAIL=1 TETITUTS_LATENCY_LOG=$WORK/b.lat"
  A_KEYS="TETITUTS_SOURCE TETITUTS_SCRIPT_PATH TETITUTS_LATENCY_LOG"
  B_KEYS="TETITUTS_SINK TETITUTS_RECORD_PATH TETITUTS_LATENCY_LOG"
  pair_peers
  $PY wait-rec "$WORK/b.rec" 20 key_down,button_down || die 1 "tuts tertahan tak sampai ke B dalam 20 s"
  sleep 0.3  # biarkan log latensi (flush 100 ms) terkirim
}

verdict() { # nama ms
  case $2 in
    none|timeout|"") kv "$1" gagal; FAIL=1 ;;
    *) if python3 -c "import sys;sys.exit(0 if float('$2')<=$LIMIT else 1)"; then kv "$1" lulus; else kv "$1" gagal; FAIL=1; fi ;;
  esac
}
field() { sed -n "s/^$1=//p" "$2" | head -1; }

kv profile_build "$(peer_profile)"
kv limit_ms "$LIMIT"

# ---- (a) SIGSTOP pengendali A, tuts ditahan; (c) lalu SIGCONT ----
up_world
T0=$(now_ns)
kill -STOP "$A_PID"
$PY wait-rec "$WORK/b.rec" 6 key_up,button_up || true
sleep 0.4
TC=$(now_ns)
kill -CONT "$A_PID"
sleep 3
$PY freeze-a "$WORK/b.rec" "$WORK/b.lat" "$T0" "$TC" > "$WORK/a.res"
sed 's/^/a_/' "$WORK/a.res" | while IFS= read -r l; do kv "${l%%=*}" "${l#*=}"; done
verdict a_release_status "$(field release_ms "$WORK/a.res")"
verdict a_lease_end_status "$(field lease_end_ms "$WORK/a.res")"
[ "$(field post_cont_dispatched "$WORK/a.res")" = 0 ] && [ "$(field post_cont_new_down "$WORK/a.res")" = 0 ] \
  && kv c_after_cont_a lulus || { kv c_after_cont_a gagal; FAIL=1; }
reset_world

# ---- (b) SIGSTOP tujuan B; (c) lalu SIGCONT ----
up_world
T0=$(now_ns)
kill -STOP "$B_PID"
$PY wait-first "$WORK/a.lat" "$T0" 6 focus_local,ended,expired > "$WORK/b.res" || true
TC=$(now_ns)
kill -CONT "$B_PID"
sleep 3
$PY freeze-b "$WORK/a.lat" "$WORK/b.lat" "$WORK/b.rec" "$T0" "$TC" >> "$WORK/b.res"
kv b_a_back_local_kind "$(field first_kind "$WORK/b.res")"
kv b_a_back_local_ms "$(field first_ms "$WORK/b.res")"
for k in a_events_after_stop post_cont_dispatched post_cont_new_down post_cont_up post_cont_a_granted; do
  kv "b_$k" "$(field $k "$WORK/b.res")"
done
verdict b_back_local_status "$(field first_ms "$WORK/b.res")"
# Setelah B pulih ia boleh MELEPAS tuts yang tertahan (dispatched = rilis); tidak boleh ada tekan baru.
[ "$(field post_cont_dispatched "$WORK/b.res")" -le "$(field post_cont_up "$WORK/b.res")" ] \
  && [ "$(field post_cont_new_down "$WORK/b.res")" = 0 ] \
  && kv c_after_cont_b lulus || { kv c_after_cont_b gagal; FAIL=1; }
reset_world

kv result "$([ $FAIL = 0 ] && echo lulus || echo gagal)"
[ $FAIL = 0 ]
