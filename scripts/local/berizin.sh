#!/bin/sh
# Satu perintah untuk butir berizin (L-04, L-05 otomatis, L-09 pasteboard umum, prasyarat L-03 UI/L-08/L-12/L-15).
usage() {
  cat <<'U'
Pemakaian: berizin.sh [--grant] [--skip-build] [--report [BERKAS]]
Jalankan SETELAH H-1a (identitas) dan SESUDAH duduk di depan layar: bundel diluncurkan dan dialog sistem muncul.
  (a) cek identitas "Tetituts Local Dev" (security find-identity -v -p codesigning); tidak ada -> cetak langkah H-1a,
      keluar 3.
  (b) bangun desktop dev-hooks, pasang: install-dev.sh <exe> --identity "Tetituts Local Dev" --replace ke
      TETITUTS_DEV_HOME (bawaan installer: ~/Applications/Tetituts-dev).
  (c) --grant: cetak langkah H-1b (Accessibility, Input Monitoring, Jaringan Lokal, pasteboard untuk
      local.tetituts.desktop) lalu berhenti (kode 0). Lakukan sekali, lalu jalankan tanpa --grant.
  (d) di bawah kunci GUI, berurutan, masing-masing TETITUTS_REQUIRE_TCC=1 (izin hilang = gagal):
        selftest.sh --expect-identity "Tetituts Local Dev" input      (L-04)
        ... capture                                                    (L-05 bagian otomatis)
        ... clipboard                                                  (L-09 pasteboard umum)
      lalu TETITUTS_LAN_GRANTED=1 scripts/local/run-pair.sh --check --skip-build (prasyarat L-03 UI/L-08/L-12/L-15).
  (e) ringkasan lulus/gagal/terblokir per butir + path laporan; juga ditulis ke --report
      (bawaan target/local-report/berizin-<waktu>.txt). Keluaran mentah tiap langkah di berkas pendamping *.log.
--skip-build  lewati (b) (pakai bundel yang sudah terpasang).
H-4 (L-18) langkah TERPISAH: bash platform/macos/examples/drag_probe_h4.sh --replace (menimpa bundel yang sama
dengan probe; jalankan berizin.sh lagi sesudahnya untuk memulihkan bundel desktop).
Keselamatan: capture memakai TETITUTS_CAPTURE_MAX_SECS=20 dan chord darurat. Bila input terkunci: dari terminal
kedua `pkill -CONT tetituts-desktop; pkill tetituts-desktop`.
Kode keluar: 0 semua lulus (atau --grant selesai), 1 ada yang gagal, 2 prasyarat/argumen, 3 terblokir-manusia.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
GRANT=0; SKIPB=0; REPORT=""
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --grant) GRANT=1 ;;
    --skip-build) SKIPB=1 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
IDENT="Tetituts Local Dev"
PK="$LOCAL_DIR/../../desktop/packaging"

# (a) identitas. security find-identity tidak memicu dialog.
need security
if ! security find-identity -v -p codesigning 2>/dev/null | grep -qF "\"$IDENT\""; then
  err "TERBLOKIR-MANUSIA (H-1a): identitas codesigning \"$IDENT\" belum ada."
  err "Jalankan sekali di Terminal biasa (boleh menampilkan dialog Keychain; pilih Always Allow bila diminta):"
  err "  sh desktop/packaging/create-dev-identity.sh"
  err "Lalu pastikan: security find-identity -v -p codesigning  (memuat \"$IDENT\"). Rincian: desktop/packaging/README.md (bagian H-1a)."
  err "Setelah itu jalankan ulang: sh scripts/local/berizin.sh"
  printf 'result=terblokir-manusia (H-1a)\n'
  exit 3
fi

DEV_HOME=${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}
case $DEV_HOME in /*) ;; *) die 2 "TETITUTS_DEV_HOME harus absolut" ;; esac
export TETITUTS_DEV_HOME=$DEV_HOME

lib_init
STAMP=$(date +%Y%m%d-%H%M%S)
OUTDIR=$ROOT/target/local-report
mkdir -p "$OUTDIR"
[ -n "$REPORT" ] || REPORT=$OUTDIR/berizin-$STAMP.txt
report_init
kv waktu "$STAMP"
kv identitas "$IDENT (ada)"
kv dev_home "$DEV_HOME"

# (b) bangun + pasang
if [ $SKIPB = 0 ]; then
  need cargo
  (cd "$ROOT" && cargo build --locked --manifest-path desktop/Cargo.toml --features dev-hooks) >&2 || die 1 "build desktop gagal"
  EXE=$ROOT/desktop/target/debug/tetituts-desktop
  [ -x "$EXE" ] || die 1 "executable tak ada: $EXE"
  kv exe_sha256 "$(shasum -a 256 "$EXE" | cut -d' ' -f1)"
  /bin/bash "$PK/install-dev.sh" "$EXE" --identity "$IDENT" --replace >&2 || die 1 "install-dev gagal"
fi
[ -d "$DEV_HOME/Tetituts.app" ] || die 2 "bundel tak terpasang di $DEV_HOME"
kv bundle_exe_sha256 "$(shasum -a 256 "$DEV_HOME/Tetituts.app/Contents/MacOS/tetituts-desktop" | cut -d' ' -f1)"

# (c) langkah H-1b
if [ $GRANT = 1 ]; then
  cat <<G
H-1b: beri izin ke bundel $DEV_HOME/Tetituts.app (id local.tetituts.desktop).
  1. Pengaturan Sistem > Privasi & Keamanan > Aksesibilitas: aktifkan Tetituts.
  2. ... > Pemantauan Input: aktifkan Tetituts.
  3. ... > Jaringan Lokal: aktifkan Tetituts (muncul sebagai dialog saat peluncuran pertama; izinkan).
  4. Akses pasteboard (macOS 15+): bila dialog "Tetituts ingin menempel dari ..." muncul saat uji clipboard, pilih Izinkan.
  5. Dialog Keychain pada peluncuran pertama: pilih Always Allow.
  Pemicu dialog: open -n -W $DEV_HOME/Tetituts.app --args request   (dan jalankan sh scripts/local/berizin.sh sekali).
  Izin melekat pada id bundel + identitas signing, jadi bertahan untuk bundel berikutnya yang ditandatangani identitas sama.
Sesudah selesai: sh scripts/local/berizin.sh
G
  kv result "langkah H-1b dicetak"
  exit 0
fi

# (d) uji berizin di bawah kunci GUI
gui_lock
FAIL=0; BLOCKED=0
step() { # nama label-butir perintah...
  _nm=$1; _lb=$2; shift 2
  _log=${REPORT%.txt}-$_nm.log
  # shellcheck disable=SC2068
  set +e; "$@" > "$_log" 2>&1; _rc=$?; set -e
  kv "${_nm}_rc" "$_rc"
  kv "${_nm}_log" "$_log"
  sed -n 's/^Summary: /'"$_nm"'_summary=/p' "$_log" | while IFS= read -r l; do kv "${l%%=*}" "${l#*=}"; done
  case $_rc in
    0) kv "${_nm}" "lulus ($_lb)" ;;
    1) kv "${_nm}" "gagal ($_lb)"; FAIL=1 ;;
    4) kv "${_nm}" "gagal: ada skip, bukan lulus ($_lb)"; FAIL=1 ;;
    *) kv "${_nm}" "gagal/terblokir kode $_rc ($_lb); lihat $_log (kemungkinan izin H-1b belum diberikan)"; FAIL=1; BLOCKED=1 ;;
  esac
}
SELF="/bin/bash $PK/selftest.sh --expect-identity"
step input L-04 $SELF "$IDENT" input TETITUTS_REQUIRE_TCC=1
step capture "L-05 otomatis" $SELF "$IDENT" capture TETITUTS_REQUIRE_TCC=1 TETITUTS_CAPTURE_MAX_SECS=20
step clipboard "L-09 pasteboard umum" $SELF "$IDENT" clipboard TETITUTS_REQUIRE_TCC=1
gui_unlock  # run-pair.sh mengambil kunci GUI sendiri
step run_pair "prasyarat L-03 UI/L-08/L-12/L-15" env TETITUTS_LAN_GRANTED=1 sh "$LOCAL_DIR/run-pair.sh" --check --skip-build

# (e) ringkasan
kv laporan "$REPORT"
kv langkah_terpisah "H-4/L-18: bash platform/macos/examples/drag_probe_h4.sh --replace"
kv langkah_manual "H-3: daftar periksa manual di docs/uji-lokal.md (L-03 UI, L-05, L-06, L-08, L-11, L-15, kunci layar)"
if [ $FAIL = 0 ]; then kv result lulus; exit 0; fi
kv result "$([ $BLOCKED = 1 ] && echo 'gagal (ada langkah terblokir izin, periksa H-1b)' || echo gagal)"
exit 1
