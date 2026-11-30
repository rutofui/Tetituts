#!/bin/sh
# L-11: salin berkas dari `a` (clipboard memori, benih daftar berkas) -> `b` (bundel desktop, pasteboard sistem).
usage() {
  cat <<'U'
Pemakaian: paste-files.sh [--report [BERKAS]] [--check-prereqs]
Urutan bukti (plan WS-60 sub-tugas 6): (1) pasteboard sistem diisi penanda berbeda; (2) tempel SEBELUM siap
masih memberi penanda; (3) setelah "Siap ditempel", URL berkas di pasteboard menunjuk cache profil `b` (bukan
berkas sumber); (4) H-3 (manusia): tempel di Finder ke folder kosong; (5) skrip membandingkan SHA-256.
Skrip ini butuh bundel terpasang (run-pair.sh), izin pasteboard/Finder, dan manusia untuk langkah H-3.
Bila prasyarat belum ada: keluar 3 dan mencetak langkah persis. --check-prereqs hanya memeriksa prasyarat.
BATAS DIKETAHUI: benih TETITUTS_CLIPBOARD_SEED hanyalah BASELINE clipboard memori (ClipSync::prime, tidak
diumumkan). Agar `a` mengumumkan berkas perlu perubahan clipboard SESUDAH start; headless_peer belum punya
jalurnya (tiket WS-60 P3). Skrip mencetak ini sebagai prasyarat 4 dan keluar 3 sampai ada jalur itu
(env PASTE_FILES_SEED_ANNOUNCES=1 untuk melewati, hanya setelah jalur itu ada).
Kode keluar: 0 lulus, 1 gagal, 2 prasyarat/argumen, 3 terblokir-manusia.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
REPORT=""; ONLY=0
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    --check-prereqs) ONLY=1 ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
DEV_HOME=${TETITUTS_DEV_HOME:-$ROOT/target/local-dev}
APP=$DEV_HOME/Tetituts.app
PROF="$HOME/Library/Application Support/local.tetituts.desktop/profiles/b"
STEPS=""
add() { STEPS="$STEPS
  - $*"; }
[ "$(uname)" = Darwin ] || blocked "L-11 hanya macOS"
[ -d "$APP" ] || add "pasang bundel: sh scripts/local/run-pair.sh --check   (membangun + memasang ke $DEV_HOME)"
command -v pbcopy >/dev/null 2>&1 && command -v osascript >/dev/null 2>&1 || add "pbcopy/osascript tidak ada"
[ "${PASTE_FILES_SEED_ANNOUNCES:-0}" = 1 ] || add "headless_peer belum bisa mengumumkan berkas setelah start (benih = baseline): butuh perubahan kode headless_peer"
add "H-3 (manusia): beri izin Automation/Finder dan pasteboard pada Terminal bila macOS bertanya; siapkan satu folder KOSONG untuk tempel"
if [ $ONLY = 1 ] || [ -n "$STEPS" ]; then
  [ -n "$STEPS" ] || { echo "prasyarat lengkap"; exit 0; }
  blocked "prasyarat belum lengkap, langkah persis:$STEPS"
fi
need python3
lib_init
report_init
resolve_peer
gui_lock
# --- bahan: tiga berkas sumber (kosong, kecil, Unicode) di folder sementara ---
SRC=$WORK/src; DEST=${PASTE_DEST:-$WORK/dest}; mkdir -p "$SRC" "$DEST"
head -c 120000 /dev/urandom > "$SRC/klip.bin"; : > "$SRC/kosong.txt"; printf 'halo' > "$SRC/uji-ü.txt"
printf '%s\n' "$SRC/klip.bin" "$SRC/kosong.txt" "$SRC/uji-ü.txt" > "$WORK/seed.txt"
MARK="tetituts-penanda-$$-$(now_ns)"
printf '%s' "$MARK" | pbcopy
[ "$(pbpaste)" = "$MARK" ] || die 1 "penanda pasteboard tak terpasang"
# --- b = bundel (pasteboard SISTEM: tanpa TETITUTS_CLIPBOARD), a = headless dengan seed ---
PB=$(python3 -I -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
rm -f "$PROF/dev-hooks-active.json"
TETITUTS_DEV_HOME=$DEV_HOME /bin/bash "$ROOT/desktop/packaging/run-profile.sh" b "$PB" TETITUTS_NO_DISCOVERY=1 TETITUTS_SINK=record "TETITUTS_RECORD_PATH=$WORK/b.rec" >&2
wait_grep "$PROF/dev-hooks-active.json" '"pid"' 30 || die 1 "penanda profil b tak muncul"
BPID=$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["pid"])' "$PROF/dev-hooks-active.json")
check_marker "$PROF" "$BPID" TETITUTS_SINK || die 1 "penanda b tidak valid"
CHILD_PIDS="$CHILD_PIDS $BPID"
start_peer a "$WORK/a" "TETITUTS_CLIPBOARD_SEED=$WORK/seed.txt"
printf 'LANGKAH MANUSIA: di jendela profil b (port %s) pasangkan dengan peer a (port %s, 127.0.0.1) dan terima; lalu fokus ke b.\n' "$PB" "$P_PORT" >&2
# (2) sebelum siap: pasteboard masih penanda
sleep 2
[ "$(pbpaste)" = "$MARK" ] || die 1 "pasteboard berubah SEBELUM 'Siap ditempel'"
kv before_ready_marker_intact 1
# (3) setelah siap: URL menunjuk cache b
OK=0; _i=0
while [ $_i -lt 600 ]; do
  U=$(osascript -e 'POSIX path of (the clipboard as «class furl»)' 2>/dev/null || true)
  case $U in "$PROF"/cache/*|*/profiles/b/cache/*) OK=1; break ;; esac
  sleep 0.5; _i=$((_i+1))
done
[ $OK = 1 ] || die 1 "URL pasteboard tak pernah menunjuk cache b (terakhir: ${U:-kosong})"
kv pasteboard_url "$U"
# (4) H-3 manusia
printf 'LANGKAH MANUSIA (H-3): di Finder buka folder %s lalu Cmd+V (Edit > Tempel). Menunggu hingga 300 s.\n' "$DEST" >&2
_i=0; while [ $_i -lt 600 ] && [ "$(ls "$DEST" | wc -l | tr -d ' ')" -lt 3 ]; do sleep 0.5; _i=$((_i+1)); done
# (5) hash
FAIL=0
for f in klip.bin kosong.txt uji-ü.txt; do
  a=$(shasum -a 256 "$SRC/$f" | cut -d' ' -f1); b=$(shasum -a 256 "$DEST/$f" 2>/dev/null | cut -d' ' -f1 || true)
  [ "$a" = "$b" ] && kv "hash_$f" cocok || { kv "hash_$f" BEDA; FAIL=1; }
done
kv result "$([ $FAIL = 0 ] && echo lulus || echo gagal)"
[ $FAIL = 0 ]
