#!/bin/sh
# latensi input (tekan/lepas) pengendali -> tujuan pada dua headless_peer.
usage() {
  cat <<'U'
Pemakaian: latency.sh [--report [BERKAS]] [--events N] [--interval-us US | --burst] [--release] [--logs DIR]
                      [--under-load] [--soak]
  --cross-host A B PLAYBACK N EPSILON_NS [START_UTC_NS END_UTC_NS]
                    analisis log v2 tersalin (tanpa menjalankan peer); hasil korelasi saja.
  --events N        jumlah event tekan/lepas (genap, bawaan 10000, atau 60000 dengan --under-load agar
                    jendela event tumpang tindih dengan transfer 1 GiB; tanpa motion)
  --interval-us US  jeda antar event di sumber berskrip (arahan `wait-us`), bawaan 1000 (1 ms = 1000 event/s,
                    setara mouse/papan ketik berlaju tinggi; ketikan manusia tercepat jauh di bawahnya,
                    jadi 1 ms adalah beban yang lebih berat dan realistis-konservatif). Latensi per event.
  --burst           perilaku lama: seluruh skrip diputar sekaligus (angka = antrean, bukan latensi per event).
  --under-load      buat berkas ACAK 1 GiB (bukan sparse) di direktori sementara, salin di awal skrip
                    (`clip-files`) sehingga B menarik berkas SELAMA event berjalan. Bukti: jendela transfer
                    (pertumbuhan cache+received B) harus TUMPANG TINDIH dengan jendela event; ambang p95
                    dihitung dari event yang tiba di dalam jendela transfer. Berkas dihapus saat keluar.
  --logs DIR        salin a.lat/b.lat/b.rec mentah ke DIR (untuk investigasi)
  --soak            run for one hour at 100 events/s. Cannot be combined with
                    --burst, --events or --interval-us. Optional --under-load verifies
                    a single transfer. Every run checks the press and release sequence.
  --release         bangun headless_peer --release bila HEADLESS_PEER kosong.
A pengendali: TETITUTS_SOURCE=script, diputar begitu fokus pindah (terpacu `wait-us`, kecuali --burst).
B perekam. TETITUTS_LATENCY_LOG di kedua sisi (berkas dibuat baru). Korelasi: setelah granted di A, input_in
ke-k <-> dispatched ke-k pada lease itu (aliran TLS berurutan); seq B diperiksa kontigu.
Latensi = input_in (router pengendali menerima dari sumber) -> dispatched (sesudah sink B).
Ambang plan L-14: p95 <= 5 ms tanpa beban, <= 10 ms saat transfer 1 GiB.
Env: HEADLESS_PEER=<biner>. Keluaran key=value (+ --report). Kode: 0 lulus, 1 gagal, 2 prasyarat, 3 terblokir.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
if [ "${1:-}" = --cross-host ]; then
  shift
  [ "$#" = 5 ] || [ "$#" = 7 ] || die 2 "cross-host membutuhkan A B PLAYBACK N EPSILON_NS [START_UTC_NS END_UTC_NS]"
  exec python3 -I "$(dirname "$0")/_lat.py" cross-host "$@"
fi
REPORT=""; REL=""; N=""; LOAD=0; SOAK=0; LOGS=""; IVL=""; BURST=0
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    --events) [ $# -ge 2 ] || die 2 "--events butuh angka"; N=$2; shift ;;
    --interval-us) [ $# -ge 2 ] || die 2 "--interval-us butuh angka"; IVL=$2; shift ;;
    --burst) BURST=1 ;;
    --release) REL=release ;;
    --under-load) LOAD=1 ;;
    --soak) SOAK=1 ;;
    --logs) [ $# -ge 2 ] || die 2 "--logs butuh direktori"; LOGS=$2; shift ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
if [ "$SOAK" = 1 ]; then
  [ "$BURST" = 0 ] && [ -z "$N" ] && [ -z "$IVL" ] || die 2 "--soak requires its own event count and pace"
  # A small margin ensures the observed first-to-last interval covers the full hour.
  N=360102
  IVL=10000
fi
[ -n "$IVL" ] || IVL=1000
# A loaded run must overlap the transfer even on a slow disk.
[ -n "$N" ] || { [ $LOAD = 1 ] && N=60000 || N=10000; }
case $N in ''|*[!0-9]*) die 2 "--events bukan angka" ;; esac
[ $((N % 2)) = 0 ] && [ "$N" -ge 2 ] || die 2 "--events harus genap >= 2"
case $IVL in ''|*[!0-9]*) die 2 "--interval-us bukan angka" ;; esac
[ "$IVL" -ge 1 ] || die 2 "--interval-us harus >= 1"
lib_init
report_init
resolve_peer "$REL"
gui_lock
PY="python3 -I $LOCAL_DIR/_lat.py"
field() { sed -n "s/^$1=//p" "$2" | head -1; }

BIG_BYTES=1073741824
[ $LOAD = 0 ] || {
  mkdir -p "$WORK/load"
  dd if=/dev/urandom of="$WORK/load/big.bin" bs=1048576 count=1024 2>/dev/null || die 2 "gagal membuat berkas 1 GiB"
  [ $(($(wc -c < "$WORK/load/big.bin"))) = "$BIG_BYTES" ] || die 2 "berkas beban bukan 1 GiB"
}
python3 -I - "$N" "$BURST" "$IVL" "$LOAD" "$WORK/load/big.bin" > "$WORK/script.txt" <<'PY'
import sys
n, burst, ivl, load, big = int(sys.argv[1]), sys.argv[2] == "1", sys.argv[3], sys.argv[4] == "1", sys.argv[5]
if load:
    print("clip-files " + big)
for i in range(n // 2):
    print("down key 4")
    if not burst:
        print("wait-us " + ivl)
    print("up key 4")
    if not burst:
        print("wait-us " + ivl)
PY
A_ENV="TETITUTS_SOURCE=script TETITUTS_SCRIPT_PATH=$WORK/script.txt TETITUTS_LATENCY_LOG=$WORK/a.lat"
B_ENV="TETITUTS_SINK=record TETITUTS_RECORD_PATH=$WORK/b.rec TETITUTS_LATENCY_LOG=$WORK/b.lat"
A_KEYS="TETITUTS_SOURCE TETITUTS_SCRIPT_PATH TETITUTS_LATENCY_LOG"
B_KEYS="TETITUTS_SINK TETITUTS_RECORD_PATH TETITUTS_LATENCY_LOG"
rm -f "$WORK/a.lat" "$WORK/b.lat"
COPY_OK=0
if [ $LOAD = 1 ]; then
  python3 -I "$LOCAL_DIR/_lat.py" xfer-watch "$WORK/b/cache:$WORK/b/received" "$WORK/xfer.log" 50 &
  CHILD_PIDS="$CHILD_PIDS $!"
fi
pair_peers
WAIT_S=$((60 + N * IVL / 1000000 * 2))
[ $BURST = 0 ] || WAIT_S=120
$PY wait-stable "$WORK/b.lat" dispatched "$WAIT_S" 1 "$((N+1))" > "$WORK/wait.res" || true
sleep 0.5
XARGS=""
if [ $LOAD = 1 ]; then
  # Tunggu transfer selesai (tumbuh >= 1 GiB) atau macet 150 s; jendela dipakai analisis.
  _i=0; while [ $_i -lt 150 ]; do
    $PY xfer-window "$WORK/xfer.log" "$BIG_BYTES" > "$WORK/xfer.res" || true
    [ "$(field xfer_complete "$WORK/xfer.res")" = 1 ] && break
    sleep 1; _i=$((_i+1))
  done
  if [ "$(field xfer_complete "$WORK/xfer.res")" = 1 ]; then
    # Publication and validation can continue after the last byte is written.
    _i=0
    while [ "$_i" -lt 30 ]; do
      status=0
      $PY verify-copy "$WORK/load/big.bin" "$WORK/b/cache" "$WORK/b/received" > "$WORK/copy.res" || status=$?
      if [ "$status" = 0 ]; then COPY_OK=1; break; fi
      [ "$status" = 2 ] || break
      sleep 1; _i=$((_i+1))
    done
  fi
  X0=$(field xfer_start_ns "$WORK/xfer.res"); X1=$(field xfer_end_ns "$WORK/xfer.res")
  case $X0 in ''|none) ;; *) [ -n "$X1" ] && XARGS="$X0 $X1" ;; esac
fi
# Both peers flush each row. Stop after the recorder has settled. Process
# suspension has its own test in freeze.sh and would distort this measurement.
NOW=$(now_ns)
for p in "$A_PID" "$B_PID"; do kill -TERM "$p" 2>/dev/null || true; done
_i=0; while [ $_i -lt 100 ] && { kill -0 "$A_PID" 2>/dev/null || kill -0 "$B_PID" 2>/dev/null; }; do sleep 0.1; _i=$((_i+1)); done
if [ -n "$LOGS" ]; then mkdir -p "$LOGS" && cp "$WORK/a.lat" "$WORK/b.lat" "$WORK/b.rec" "$WORK/a.err" "$WORK/b.err" "$LOGS/" 2>/dev/null || true; fi
RC=0
$PY keyboard "$WORK/a.lat" "$WORK/b.lat" "$WORK/b.rec" "$N" $XARGS > "$WORK/res.txt" || RC=1

kv profile_build "$(peer_profile)"
kv events "$N"
if [ $BURST = 1 ]; then kv source_playback "burst (seluruh skrip sekaligus; latensi termasuk antrean)"
else kv source_playback "paced wait-us $IVL (satu event per jeda; latensi per event)"; fi
kv under_load "$LOAD"
kv soak "$SOAK"
[ "$LOAD" = 0 ] || kv published_sha256_match "$COPY_OK"
[ $LOAD = 0 ] || sed 's/^/ /;s/^ //' "$WORK/xfer.res" | while IFS= read -r l; do kv "${l%%=*}" "${l#*=}"; done
sed 's/^/ /;s/^ //' "$WORK/res.txt" | while IFS= read -r l; do kv "${l%%=*}" "${l#*=}"; done
if [ -n "$(field last_dispatched_ns "$WORK/res.txt")" ]; then
  kv clock_now_minus_last_dispatched_ms "$(python3 -c "print(round(($NOW-$(field last_dispatched_ns "$WORK/res.txt"))/1e6,1))")"  # jam skrip vs jam host: harus positif dan kecil
fi
LIMIT=5; [ $LOAD = 0 ] || LIMIT=10
kv threshold_p95_ms "$LIMIT"
P95=$(field latency_p95_ns "$WORK/res.txt")
if [ $LOAD = 1 ]; then
  # "saat transfer": p95 dari event di dalam jendela transfer; tanpa tumpang tindih = bukan bukti.
  P95=$(field latency_during_transfer_p95_ns "$WORK/res.txt")
  [ "$(field xfer_complete "$WORK/xfer.res")" = 1 ] || { kv note "transfer 1 GiB tidak selesai"; P95=""; }
  [ "$COPY_OK" = 1 ] || { kv note "No identical published 1 GiB copy"; P95=""; }
  EVT=$(field events_during_transfer "$WORK/res.txt")
  [ "${EVT:-0}" -ge 100 ] || { kv note "event di dalam jendela transfer < 100: bukan bukti saat transfer"; P95=""; }
fi
OK=1
if [ "$SOAK" = 1 ]; then
  SPAN=$(field input_in_span_ns "$WORK/res.txt")
  [ "${SPAN:-0}" -ge 3600000000000 ] || { kv note "Observed input stream shorter than one hour"; OK=0; }
fi
[ "$RC" = 0 ] && [ -n "$P95" ] || OK=0
[ "$(field seq_gaps "$WORK/res.txt")" = 0 ] && [ "$(field seq_duplicates "$WORK/res.txt")" = 0 ] \
  && [ "$(field count_missing "$WORK/res.txt")" = 0 ] && [ "$(field count_extra "$WORK/res.txt")" = 0 ] || OK=0
[ "$(field input_in "$WORK/res.txt")" = "$N" ] && [ "$(field dispatched "$WORK/res.txt")" = "$N" ] \
  && [ "$(field seq_nonmonotonic "$WORK/res.txt")" = 0 ] && [ "$(field latency_negative "$WORK/res.txt")" = 0 ] \
  && [ "$(field dispatched_other_leases "$WORK/res.txt")" = 0 ] || OK=0
[ "$OK" = 1 ] && python3 -c "import sys;sys.exit(0 if int('$P95')<=$LIMIT*1000000 else 1)" || OK=0
kv result "$([ $OK = 1 ] && echo lulus || echo gagal)"
[ $OK = 1 ]
