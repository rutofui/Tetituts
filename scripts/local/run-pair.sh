#!/bin/sh
# Pasangan bundel desktop `a` (pengendali) dan `b` (tujuan perekam) dengan kait dev-hooks, opsional peer headless `c`.
usage() {
  cat <<'U'
Pemakaian: run-pair.sh (--check | --start | --stop) [--with-c] [--release-peer] [--skip-build]
  --check   bangun + bundel + luncurkan + verifikasi penanda dev-hooks-active.json, lalu hentikan semua.
  --start   sama, tetapi biarkan berjalan (kunci GUI dipegang selama profil `a` hidup); --stop menghentikan.
  --stop    hentikan profil a, b, c dan lepas kunci GUI.
  --with-c  tambah peer headless `c` (tanpa GUI; butuh HEADLESS_PEER atau dibangun).
  --skip-build  pakai bundel yang sudah terpasang di TETITUTS_DEV_HOME.
Langkah: cargo build --locked --manifest-path desktop/Cargo.toml --features dev-hooks; bundel lewat
desktop/packaging/install-dev.sh --replace (identitas "Tetituts Local Dev" HANYA bila `security find-identity -v
-p codesigning` menemukannya, selain itu ad-hoc dan dicatat); pasang ke TETITUTS_DEV_HOME (bawaan
$ROOT/target/local-dev, BUKAN ~/Applications); profil lewat desktop/packaging/run-profile.sh dengan port acak
bebas (bukan 47391/24832). Kait: a = SOURCE=script (skrip kosong) + SINK=record + CLIPBOARD=memory;
b = SINK=record + CLIPBOARD=memory. Direktori profil: ~/Library/Application Support/local.tetituts.desktop/profiles/<nama>.
Status ada di $ROOT/target/local-dev-state. Kode keluar: 0 lulus, 1 gagal, 2 prasyarat/argumen, 3 terblokir-manusia.
TERBLOKIR (H-1b): peluncuran normal memulai mDNS multicast (UI memanggil lan_browse saat panel connect dipasang,
desktop/ui/panels/connect.js:500; iklan saat listening) -> dialog Jaringan Lokal macOS; tak bisa dimatikan lewat
settings.json. (Env dev-hooks TETITUTS_NO_DISCOVERY=1 hanya mematikan browse LAN dari UI dan selalu diteruskan ke a/b lewat
`open --env`; belum terbukti menghilangkan dialog sepenuhnya, jadi gerbang tetap.) Tanpa TETITUTS_LAN_GRANTED=1 skrip berhenti SEBELUM meluncurkan (kode 3) setelah build+bundel.
  --fresh   nama profil unik per jalan (a-<rand>, b-<rand>) agar tidak menyentuh item Keychain lama.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
MODE=""; WITHC=0; RELP=""; SKIPB=0; FRESH=0
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --check) MODE=check ;; --start) MODE=start ;; --stop) MODE=stop ;;
    --with-c) WITHC=1 ;; --release-peer) RELP=release ;; --skip-build) SKIPB=1 ;; --fresh) FRESH=1 ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
[ -n "$MODE" ] || { usage >&2; die 2 "pilih --check, --start, atau --stop"; }
[ "$(uname)" = Darwin ] || blocked "bundel desktop hanya macOS"
DEV_HOME=${TETITUTS_DEV_HOME:-$ROOT/target/local-dev}
case $DEV_HOME in /*) ;; *) die 2 "TETITUTS_DEV_HOME harus absolut" ;; esac
case $DEV_HOME in "$HOME/Applications"*) die 2 "jangan pasang ke ~/Applications dari skrip ini" ;; esac
export TETITUTS_DEV_HOME=$DEV_HOME
STATE=$ROOT/target/local-dev-state
PROFROOT="$HOME/Library/Application Support/local.tetituts.desktop/profiles"
PK="$LOCAL_DIR/../../desktop/packaging"

free_port() { python3 -I -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }

# track PID: catat pid + waktu mulainya (lstart) agar --stop tidak mengenai pid yang dipakai ulang.
# LC_ALL=C TZ=UTC0: format lstart bergantung locale dan zona waktu; --start dan --stop dari terminal lain harus sama (C-1).
track() { echo "$1" >> "$STATE/pids"; LC_ALL=C TZ=UTC0 ps -p "$1" -o lstart= > "$STATE/lstart.$1"; }
# ours PID: lstart sama dengan saat dicatat DAN command persis biner yang diluncurkan skrip (peka huruf;
# sesi agent/cargo yang argumennya memuat jalur repo tidak cocok).
ours() {
  [ -f "$STATE/lstart.$1" ] && [ "$(LC_ALL=C TZ=UTC0 ps -p "$1" -o lstart= 2>/dev/null)" = "$(cat "$STATE/lstart.$1")" ] &&
    ps -p "$1" -o command= 2>/dev/null |
    grep -Eq '/Tetituts\.app/Contents/MacOS/tetituts-desktop --profile |/headless_peer[^/ ]* --profile c |^sleep 86400$'
}
# re_esc TEKS: lolos-kan metakarakter ERE untuk pola pkill -f.
re_esc() { printf '%s' "$1" | sed 's/[].[\*^$+?(){}|]/\\&/g'; }
# kill_launched: profil a/b yang sudah diluncurkan (open -n) tetapi belum sempat di-track (verify gagal) tidak
# dikenal stop_all (C-2). Pola berjangkar ^DEV_HOME(logis|fisik)/Tetituts.app/... + nama profil + spasi (C-3).
kill_launched() {
  [ -n "${NA:-}" ] || return 0
  _d=$(re_esc "$DEV_HOME"); _p=$(re_esc "$(cd "$DEV_HOME" 2>/dev/null && pwd -P || echo "$DEV_HOME")")
  for _n in "$NA" "${NB:-}"; do
    [ -n "$_n" ] || continue
    _pat="^($_d|$_p)/Tetituts\\.app/Contents/MacOS/tetituts-desktop --profile $(re_esc "$_n") "
    if pkill -TERM -f "$_pat" 2>/dev/null; then sleep 1; pkill -KILL -f "$_pat" 2>/dev/null || true; fi
  done
}
STALE=""
stop_all() {
  STALE=""
  [ -f "$STATE/pids" ] || return 0
  _a=$(sed -n 1p "$STATE/pids")
  _live=""
  while read -r p; do
    [ -n "$p" ] || continue
    if ours "$p"; then _live="$_live $p"
    elif kill -0 "$p" 2>/dev/null; then STALE="$STALE $p"; fi  # hidup tetapi lstart/command tak cocok: jangan disentuh (C-1)
  done < "$STATE/pids"
  [ -z "$STALE" ] || err "PERINGATAN: pid tercatat masih hidup tetapi tidak cocok (lstart/command berbeda), tidak dihentikan:$STALE"
  for p in $_live; do kill -TERM "$p" 2>/dev/null || true; done
  [ -n "$_live" ] && sleep 1
  for p in $_live; do kill -9 "$p" 2>/dev/null || true; done
  rm -f "$STATE/pids" "$STATE"/lstart.*
  # Kunci GUI hanya dilepas bila masih dipegang profil a yang kita jalankan.
  # Bila ada pid hidup tak cocok, kunci dibiarkan (operator harus memeriksa).
  [ -z "$STALE" ] && [ -f "$STATE/lockowner" ] && [ -n "$_a" ] && [ "$(cat "$LOCK_DIR/pid" 2>/dev/null)" = "$_a" ] && rm -rf "$LOCK_DIR"
  rm -f "$STATE/lockowner"
}

if [ $MODE = stop ]; then
  stop_all
  [ -z "$STALE" ] || { echo "result=stop-sebagian (pid hidup tak cocok:$STALE; kunci GUI dibiarkan)"; exit 1; }
  echo "result=stopped"; exit 0
fi

lib_init
mkdir -p "$STATE"
gui_lock
# set +e: di bawah set -eu, (exit $_x) bukan-nol menghentikan trap sebelum lib_cleanup (kunci GUI dan $WORK tertinggal).
# --start juga: gagal di tengah tidak boleh meninggalkan a/b hidup tanpa kunci GUI (trap dilepas di langkah 6).
trap '_x=$?; stop_all; kill_launched; set +e; (exit $_x); lib_cleanup' EXIT  # (exit $_x): lib_cleanup membaca $? untuk kode keluar
: > "$STATE/pids"; rm -f "$STATE"/lstart.*

# 1. bangun + bundel + pasang
if [ $SKIPB = 0 ]; then
  need cargo
  (cd "$ROOT" && cargo build --locked --manifest-path desktop/Cargo.toml --features dev-hooks) >&2 || die 1 "build desktop gagal"
  EXE=$ROOT/desktop/target/debug/tetituts-desktop
  [ -x "$EXE" ] || die 1 "executable tak ada: $EXE"
  IDARGS=""
  if security find-identity -v -p codesigning 2>/dev/null | grep -qF '"Tetituts Local Dev"'; then
    IDARGS="--identity Tetituts Local Dev"; kv codesign "identitas Tetituts Local Dev"
  else
    kv codesign "ad-hoc (identitas 'Tetituts Local Dev' tidak ada; H-1a belum)"
  fi
  if [ -n "$IDARGS" ]; then /bin/bash "$PK/install-dev.sh" "$EXE" --identity "Tetituts Local Dev" --replace >&2 || die 1 "install-dev gagal"
  else /bin/bash "$PK/install-dev.sh" "$EXE" --replace >&2 || die 1 "install-dev gagal"; fi
fi
[ -d "$DEV_HOME/Tetituts.app" ] || die 2 "bundel tak terpasang di $DEV_HOME (jalankan tanpa --skip-build)"
kv dev_home "$DEV_HOME"

# 2. gerbang manusia H-1b: lihat usage. Tidak ada jalan tanpa dialog selama kode produk tak berubah.
if [ "${TETITUTS_LAN_GRANTED:-}" != 1 ]; then
  kv bundle "$DEV_HOME/Tetituts.app"
  kv exe_sha256 "$(shasum -a 256 "$DEV_HOME/Tetituts.app/Contents/MacOS/tetituts-desktop" | cut -d' ' -f1)"
  err "TERBLOKIR-MANUSIA (H-1b): peluncuran memicu dialog Jaringan Lokal (mDNS multicast); tak ada pengaturan untuk mematikannya."
  err "Langkah: (1) open -n '$DEV_HOME/Tetituts.app' --args --profile izin --port <port bebas bukan 47391/24832>; (2) klik Izinkan pada dialog Jaringan Lokal;"
  err "(3) keluar dari aplikasi (menu tray > Keluar); (4) ulangi: TETITUTS_LAN_GRANTED=1 sh scripts/local/run-pair.sh --check --skip-build."
  err "Catatan: bundel ad-hoc memakai cdhash; membangun ulang membatalkan izin. Hapus item Keychain profil 'izin': security delete-generic-password -s local.tetituts.desktop -a device-identity-v1/izin"
  kv result "terblokir-manusia (H-1b)"
  exit 3
fi
if [ $FRESH = 1 ]; then SFX=$(python3 -I -c 'import secrets;print(secrets.token_hex(3))'); NA=a-$SFX; NB=b-$SFX; else NA=a; NB=b; fi
echo "$NA $NB" > "$STATE/names"

# 3. luncurkan a dan b
PA=$(free_port); PB=$(free_port)
[ "$PA" != "$PB" ] && [ "$PA" != 47391 ] && [ "$PB" != 47391 ] || die 1 "port bentrok"
: > "$STATE/a.script"
# TETITUTS_NO_DISCOVERY=1 (K-36/K-43): `open` biasa tidak meneruskan env shell; run-profile.sh meneruskan VAR=nilai lewat
# `open --env`. Build dev-hooks lalu tidak memanggil BrowseLan (tanpa mDNS browse dari UI). Gerbang H-1b di atas tetap berlaku.
launch() { # nama port VAR=nilai...
  _n=$1; _p=$2; shift 2
  rm -f "$PROFROOT/$_n/dev-hooks-active.json"  # penanda basi dari jalan lama
  /bin/bash "$PK/run-profile.sh" "$_n" "$_p" "$@" >&2 || die 1 "run-profile $_n gagal"
}
launch "$NA" "$PA" TETITUTS_NO_DISCOVERY=1 TETITUTS_SOURCE=script "TETITUTS_SCRIPT_PATH=$STATE/a.script" TETITUTS_SINK=record \
  "TETITUTS_RECORD_PATH=$STATE/a.rec" TETITUTS_CLIPBOARD=memory "TETITUTS_LATENCY_LOG=$STATE/a.lat"
launch "$NB" "$PB" TETITUTS_NO_DISCOVERY=1 TETITUTS_SINK=record "TETITUTS_RECORD_PATH=$STATE/b.rec" TETITUTS_CLIPBOARD=memory "TETITUTS_LATENCY_LOG=$STATE/b.lat"

# 4. penanda: pid hidup + cocok dengan profil + kait tercantum
verify() { # nama port keys...
  _n=$1; _p=$2; shift 2; _m="$PROFROOT/$_n/dev-hooks-active.json"
  wait_grep "$_m" '"pid"' 30 || die 1 "penanda $_n tak muncul: $_m"
  _pid=$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["pid"])' "$_m")
  check_marker "$PROFROOT/$_n" "$_pid" "$@" || die 1 "penanda $_n tidak valid"
  ps -p "$_pid" -o command= | grep -q -- "--profile $_n" || die 1 "pid $_pid bukan profil $_n"
  track "$_pid"
  kv "profile_${_n}_pid" "$_pid"; kv "profile_${_n}_port" "$_p"
}
verify "$NA" "$PA" TETITUTS_SOURCE TETITUTS_SINK TETITUTS_CLIPBOARD
verify "$NB" "$PB" TETITUTS_SINK TETITUTS_CLIPBOARD

# 5. peer headless c (opsional)
if [ $WITHC = 1 ]; then
  resolve_peer "$RELP"
  mkfifo "$STATE/c.in" 2>/dev/null || true
  nohup sleep 86400 > "$STATE/c.in" 2>/dev/null & track $!
  nohup "$HEADLESS_PEER" --profile c --port 0 --dir "$STATE/c" < "$STATE/c.in" > "$STATE/c.out" 2> "$STATE/c.err" &
  _c=$!; track "$_c"
  wait_grep "$STATE/c.out" "listening on port" 20 || die 1 "peer c tak mendengarkan"
  check_marker "$STATE/c" "$_c" || die 1 "penanda c tidak valid"
  kv peer_c_port "$(sed -n 's/.*listening on port \([0-9]*\).*/\1/p' "$STATE/c.out" | head -1)"
fi

if [ $MODE = start ]; then
  # kunci GUI dipegang selama profil a hidup: pemilik = pid profil a
  _a=$(sed -n 1p "$STATE/pids"); echo "$_a" > "$LOCK_DIR/pid"; echo 1 > "$STATE/lockowner"; LOCK_HELD=0
  trap lib_cleanup EXIT  # 6. a/b dibiarkan hidup; kunci kini milik pid a
  kv result "berjalan (hentikan dengan: sh scripts/local/run-pair.sh --stop)"
else
  kv result lulus
fi
