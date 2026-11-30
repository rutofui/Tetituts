#!/bin/sh
# L-03 sub-butir "peer bertahan setelah restart": kepercayaan tersimpan di --dir, koneksi pulih tanpa pairing ulang.
usage() {
  cat <<'U'
Pemakaian: pair-restart.sh [--report [BERKAS]] [--release] [--wait-s 20]
Dua headless_peer (A pengendali, B perekam) di direktori sementara.
  1. Pairing: B --port <tetap> --trust fpA; A --pair-with 127.0.0.1:<tetap> --trust fpB. Kedua sisi "paired".
  2. Hentikan keduanya (SIGTERM).
  3. Restart dengan --dir YANG SAMA, TANPA --trust/--pair-with: A --focus fpB + skrip "down key 30/up key 30";
     B port tetap yang sama (A hanya menyimpan alamat saat pairing). Lulus bila rekaman B menerima key_down+key_up
     (hanya mungkin bila kepercayaan bertahan di peers.json) dan tidak ada "pairing refused".
  4. Negatif: A dengan --dir lama, B dengan direktori BARU (identitas baru) pada port tetap yang sama: rekaman B
     TIDAK boleh menerima input dalam --wait-s detik (sertifikat lawan tak dipercaya).
Port tetap dipilih acak bebas (bukan 47391/24832). Tidak ada GUI, tidak ada dialog sistem.
Env: HEADLESS_PEER=<biner> (bila kosong dibangun: cargo build --locked --example headless_peer --features dev-hooks).
Keluaran key=value di stdout (+ --report). Kode keluar: 0 lulus, 1 gagal, 2 prasyarat, 3 terblokir-manusia.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
REPORT=""; REL=""; WAIT=20
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    --release) REL=release ;;
    --wait-s) [ $# -ge 2 ] || die 2 "--wait-s butuh angka"; WAIT=$2; shift ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
case $WAIT in ''|*[!0-9]*) die 2 "--wait-s bukan angka" ;; esac
lib_init
report_init
resolve_peer "$REL"
PY="python3 -I $LOCAL_DIR/_lat.py"
FAIL=0

PORT=$(python3 -I -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
[ "$PORT" != 47391 ] && [ "$PORT" != 24832 ] || die 2 "port acak bentrok dengan port terlarang"

stop_peer() { # PID: SIGTERM lalu tunggu mati (<= 5 s)
  kill -TERM "$1" 2>/dev/null || true
  _i=0; while kill -0 "$1" 2>/dev/null && [ $_i -lt 100 ]; do sleep 0.05; _i=$((_i + 1)); done
  ! kill -0 "$1" 2>/dev/null
}

A_DIR=$WORK/a; B_DIR=$WORK/b; N_DIR=$WORK/n
FP_A=$(gen_identity "$A_DIR"); FP_B=$(gen_identity "$B_DIR"); FP_N=$(gen_identity "$N_DIR")
[ -n "$FP_A" ] && [ -n "$FP_B" ] && [ -n "$FP_N" ] || die 2 "fingerprint tak terbaca"
kv profile_build "$(peer_profile)"
kv fixed_port "$PORT"

# 1. pairing
start_peer b1 "$B_DIR" "" --trust "$FP_A" --port "$PORT"; B1=$P_PID
start_peer a1 "$A_DIR" "" --pair-with "127.0.0.1:$PORT" --trust "$FP_B"; A1=$P_PID
wait_grep "$WORK/a1.out" "paired $FP_B" 30 && wait_grep "$WORK/b1.out" "paired $FP_A" 30 \
  || { kv pairing gagal; die 1 "pairing awal gagal: $(cat "$WORK/a1.err" "$WORK/b1.err" 2>/dev/null)"; }
kv pairing lulus
[ -s "$A_DIR/peers.json" ] && [ -s "$B_DIR/peers.json" ] && kv peers_json_ada lulus || { kv peers_json_ada gagal; FAIL=1; }

# 2. hentikan keduanya
stop_peer "$A1" && stop_peer "$B1" && kv stop_both lulus || { kv stop_both gagal; FAIL=1; }

# 3. restart tanpa --trust/--pair-with, dir sama
printf 'down key 30\nup key 30\n' > "$WORK/script.txt"
A_ENV="TETITUTS_SOURCE=script TETITUTS_SCRIPT_PATH=$WORK/script.txt"
B_ENV="TETITUTS_SINK=record TETITUTS_RECORD_PATH=$WORK/b2.rec"
T0=$(now_ns)
start_peer b2 "$B_DIR" "$B_ENV" --port "$PORT"; B2=$P_PID
start_peer a2 "$A_DIR" "$A_ENV" --focus "$FP_B"; A2=$P_PID
if $PY wait-rec "$WORK/b2.rec" "$WAIT" key_down,key_up; then
  kv restart_input_ms "$(python3 -I -c "print(round(($(now_ns)-$T0)/1e6,1))")"
  kv restart_trust_persists lulus
else
  kv restart_trust_persists gagal; FAIL=1
  kv restart_a_err "$(tr '\n' ' ' < "$WORK/a2.err" | cut -c1-200)"
fi
grep -q 'pairing refused' "$WORK/a2.out" "$WORK/b2.out" 2>/dev/null && { kv restart_pairing_refused ada; FAIL=1; } || kv restart_pairing_refused tidak
stop_peer "$A2" && stop_peer "$B2" || FAIL=1

# 4. negatif: B identitas baru di port yang sama
B_ENV="TETITUTS_SINK=record TETITUTS_RECORD_PATH=$WORK/n.rec"
start_peer bn "$N_DIR" "$B_ENV" --port "$PORT"; BN=$P_PID
start_peer an "$A_DIR" "$A_ENV" --focus "$FP_B"; AN=$P_PID
if $PY wait-rec "$WORK/n.rec" "$WAIT" key_down; then kv negative_new_identity_blocked gagal; FAIL=1
else kv negative_new_identity_blocked lulus; fi
kv negative_wait_s "$WAIT"
stop_peer "$AN" && stop_peer "$BN" || FAIL=1

kv result "$([ $FAIL = 0 ] && echo lulus || echo gagal)"
[ $FAIL = 0 ]
