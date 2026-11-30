# Fungsi bersama skrip uji lokal WS-60 (di-source, bukan dijalankan). POSIX sh.
# Kode keluar semua skrip: 0 lulus, 1 gagal, 2 prasyarat/argumen, 3 terblokir-manusia.
# Pemanggil WAJIB: set -eu; . "$(dirname "$0")/lib.sh"; lib_init

LOCAL_DIR=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$LOCAL_DIR/../.." && pwd)
WORK=""
CHILD_PIDS=""
LOCK_DIR="${TMPDIR:-/tmp}/tetituts-gui.lock"
LOCK_HELD=0

err() { printf '%s\n' "$*" >&2; }
die() { _c=$1; shift; err "$*"; exit "$_c"; }
blocked() { err "TERBLOKIR-MANUSIA: $*"; exit 3; }
need() { command -v "$1" >/dev/null 2>&1 || die 2 "prasyarat hilang: $1"; }

# lib_init: tmpdir, trap pembersih, python3.
lib_init() {
  need python3
  WORK=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-local.XXXXXX") || die 2 "mktemp gagal"
  trap lib_cleanup EXIT
  trap 'exit 130' INT TERM HUP
}

lib_cleanup() {
  _rc=$?
  trap - EXIT INT TERM HUP
  # SIGCONT dulu: proses yang dibekukan tidak menangani SIGTERM.
  for p in $CHILD_PIDS; do kill -CONT "$p" 2>/dev/null || true; kill -TERM "$p" 2>/dev/null || true; done
  _i=0
  while [ $_i -lt 30 ]; do
    _alive=0
    for p in $CHILD_PIDS; do kill -0 "$p" 2>/dev/null && _alive=1; done
    [ $_alive -eq 0 ] && break
    sleep 0.1; _i=$((_i + 1))
  done
  for p in $CHILD_PIDS; do kill -9 "$p" 2>/dev/null || true; done
  gui_unlock
  [ -n "$WORK" ] && rm -rf "$WORK"
  exit $_rc
}

# Kunci GUI (D-22): mkdir + pid pemilik; gagal cepat (2) bila dipegang proses hidup lain.
gui_lock() {
  if ! mkdir "$LOCK_DIR" 2>/dev/null; then
    _o=$(cat "$LOCK_DIR/pid" 2>/dev/null || true)
    if [ -n "$_o" ] && kill -0 "$_o" 2>/dev/null; then
      die 2 "kunci GUI dipegang pid $_o ($LOCK_DIR)"
    fi
    rm -rf "$LOCK_DIR"  # basi: pemilik sudah mati
    mkdir "$LOCK_DIR" 2>/dev/null || die 2 "kunci GUI tak bisa diambil"
  fi
  echo $$ > "$LOCK_DIR/pid"
  LOCK_HELD=1
}
gui_unlock() {
  [ "$LOCK_HELD" = 1 ] || return 0
  [ "$(cat "$LOCK_DIR/pid" 2>/dev/null)" = "$$" ] && rm -rf "$LOCK_DIR"
  LOCK_HELD=0
}

# Jam monotonik host (CLOCK_UPTIME_RAW di macOS) dalam ns, jam yang sama dengan t_ns dan log latensi.
now_ns() {
  if [ "$(uname)" = Darwin ]; then
    python3 -c 'import time;print(time.clock_gettime_ns(time.CLOCK_UPTIME_RAW))'
  else
    python3 -c 'import time;print(time.clock_gettime_ns(time.CLOCK_MONOTONIC))'
  fi
}

# resolve_peer [release]: HEADLESS_PEER dari env, atau bangun sendiri.
resolve_peer() {
  if [ -n "${HEADLESS_PEER:-}" ]; then
    [ -x "$HEADLESS_PEER" ] || die 2 "HEADLESS_PEER tidak dapat dieksekusi: $HEADLESS_PEER"
    return 0
  fi
  need cargo
  _prof=debug; _flag=""
  if [ "${1:-}" = release ]; then _prof=release; _flag="--release"; fi
  (cd "$ROOT" && cargo build --locked --example headless_peer --features dev-hooks $_flag) >&2 \
    || die 2 "build headless_peer gagal"
  HEADLESS_PEER="$ROOT/target/$_prof/examples/headless_peer"
  [ -x "$HEADLESS_PEER" ] || die 2 "biner tidak ada: $HEADLESS_PEER"
}

# Profil build dari jalur biner (debug/release) untuk laporan.
peer_profile() {
  case "$HEADLESS_PEER" in
    *release*) echo release ;;
    *debug*|*headless_peer-*) echo debug ;;
    *) echo unknown ;;
  esac
}

# gen_identity DIR -> cetak fingerprint (jalankan peer sebentar agar identity.bin dibuat).
gen_identity() {
  mkdir -p "$1"
  "$HEADLESS_PEER" --profile gen --port 0 --dir "$1" </dev/null >"$WORK/gen.out" 2>"$WORK/gen.err" || true
  sed -n 's/.*: fingerprint \([0-9a-f]\{64\}\).*/\1/p' "$WORK/gen.out" | head -1
}

# start_peer NAME DIR "ENV=.. ENV=.." [argumen headless_peer...]
# Hasil: P_PID, P_PORT (dari stdout "listening on port"). stdin dijaga terbuka lewat FIFO.
start_peer() {
  _n=$1; _d=$2; _e=$3; shift 3
  mkdir -p "$_d"
  mkfifo "$WORK/$_n.in"
  sleep 86400 > "$WORK/$_n.in" & CHILD_PIDS="$CHILD_PIDS $!"
  # shellcheck disable=SC2086
  env $_e "$HEADLESS_PEER" --profile "$_n" --port 0 --dir "$_d" "$@" \
    < "$WORK/$_n.in" > "$WORK/$_n.out" 2> "$WORK/$_n.err" &
  P_PID=$!; CHILD_PIDS="$CHILD_PIDS $P_PID"
  wait_grep "$WORK/$_n.out" "listening on port" 20 || die 2 "peer $_n tak mendengarkan: $(cat "$WORK/$_n.err" 2>/dev/null)"
  P_PORT=$(sed -n 's/.*listening on port \([0-9]*\).*/\1/p' "$WORK/$_n.out" | head -1)
}

# wait_grep FILE FIXED_STRING SEKON -> 0 bila muncul.
wait_grep() {
  _i=0; _max=$(( $3 * 20 ))
  while [ $_i -lt $_max ]; do
    grep -qF -- "$2" "$1" 2>/dev/null && return 0
    sleep 0.05; _i=$((_i + 1))
  done
  return 1
}

# check_marker DIR PID KEY... : dev-hooks-active.json ada, pid cocok dengan proses hidup, kait tercantum.
check_marker() {
  _dir=$1; _pid=$2; shift 2
  kill -0 "$_pid" 2>/dev/null || return 1
  python3 -I - "$_dir/dev-hooks-active.json" "$_pid" "$@" <<'PY'
import json, sys
path, pid, *keys = sys.argv[1:]
try:
    m = json.load(open(path))
except Exception as e:
    sys.exit("penanda tak terbaca: %s" % e)
if str(m.get("pid")) != pid:
    sys.exit("pid penanda %s != %s" % (m.get("pid"), pid))
miss = [k for k in keys if k not in m.get("hooks", {})]
if miss:
    sys.exit("kait tak tercantum: %s" % miss)
PY
}

# pair_peers: A pengendali (--pair-with B --trust fpB --focus fpB), B tujuan (--trust fpA).
# Env: A_ENV, B_ENV (daftar VAR=nilai); A_KEYS, B_KEYS (kait yang wajib tercantum di penanda). Hasil: A_PID A_PORT B_PID B_PORT A_DIR B_DIR FP_A FP_B.
pair_peers() {
  A_DIR=$WORK/a; B_DIR=$WORK/b
  FP_A=$(gen_identity "$A_DIR"); FP_B=$(gen_identity "$B_DIR")
  [ -n "$FP_A" ] && [ -n "$FP_B" ] || die 2 "fingerprint tak terbaca"
  start_peer b "$B_DIR" "${B_ENV:-}" --trust "$FP_A"
  B_PID=$P_PID; B_PORT=$P_PORT
  check_marker "$B_DIR" "$B_PID" ${B_KEYS:-} || die 1 "penanda kait B tidak valid"
  start_peer a "$A_DIR" "${A_ENV:-}" --pair-with "127.0.0.1:$B_PORT" --trust "$FP_B" --focus "$FP_B"
  A_PID=$P_PID; A_PORT=$P_PORT
  check_marker "$A_DIR" "$A_PID" ${A_KEYS:-} || die 1 "penanda kait A tidak valid"
  wait_grep "$WORK/a.out" "paired $FP_B" 30 || die 1 "pairing A gagal: $(cat "$WORK/a.err")"
  wait_grep "$WORK/b.out" "paired $FP_A" 30 || die 1 "pairing B gagal: $(cat "$WORK/b.err")"
}

# Pastikan tidak ada headless_peer tertinggal milik kita (diperiksa pemanggil sesudah cleanup via pgrep).
no_leftover_peers() { ! pgrep -f "headless_peer.* --dir $WORK/" >/dev/null 2>&1; }

# kv KEY VALUE: baris ringkasan mesin-terbaca (stdout) dan salinan ke $REPORT bila ada.
kv() {
  printf '%s=%s\n' "$1" "$2"
  [ -n "${REPORT:-}" ] && printf '%s=%s\n' "$1" "$2" >> "$REPORT"
  return 0
}
# --report tanpa berkas (REPORT=-): bawaan target/local-report/<skrip>-<waktu>.txt, jalurnya dicetak.
report_init() {
  [ -n "${REPORT:-}" ] || return 0
  if [ "$REPORT" = - ]; then
    mkdir -p "$ROOT/target/local-report" || die 2 "tak bisa membuat target/local-report"
    REPORT=$ROOT/target/local-report/$(basename "$0" .sh)-$(date +%Y%m%d-%H%M%S).txt
    : > "$REPORT" || die 2 "tak bisa menulis $REPORT"
    kv laporan "$REPORT"
    return 0
  fi
  : > "$REPORT" || die 2 "tak bisa menulis $REPORT"
}
