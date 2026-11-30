#!/bin/sh
# Pemeriksa prasyarat manual L-05 dan L-06 (WS-20 butir 9). HANYA MEMBACA:
# tidak meluncurkan aplikasi, tidak memposting input, tidak memanggil
# tccutil/osascript/open, dan tidak memicu dialog izin.
# Keluar: 0 semua prasyarat ada, 1 pemakaian salah, 2 ada yang kurang.
set -eu

IDENTITY="Tetituts Local Dev"
BUNDLE_ID="local.tetituts.desktop"
here=$(cd "$(dirname "$0")" && pwd)
checklist="$here/input_manual_l05_l06.md"
dev_home=${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}
app="$dev_home/Tetituts.app"
q='"'
missing=""

usage() {
  cat <<'USAGE'
Usage: input_manual_l05_l06.sh [direktori-profil ...]

Memeriksa prasyarat manual L-05 dan L-06 lalu mencetak langkahnya. Hanya membaca.
  direktori-profil   opsional, boleh lebih dari satu; diperiksa berkas
                     dev-hooks-active.json-nya (ada setelah profil dijalankan).
Prasyarat:
  H-1a   identitas signing "Tetituts Local Dev" (security find-identity).
  H-1b   bundel ${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}/Tetituts.app
         dengan CFBundleIdentifier local.tetituts.desktop.
  PROFIL direktori profil yang diberikan memuat dev-hooks-active.json.
Izin Aksesibilitas dan Pemantauan Input (H-1b) tidak diperiksa di sini; itu
dicentang manusia di daftar periksa.
Keluar: 0 semua ada, 1 pemakaian salah, 2 ada prasyarat yang kurang.
USAGE
}

say_ok() { echo "ok      $1"; }
say_kurang() { echo "KURANG $1 $2"; missing="$missing $1"; }

case "${1:-}" in
  -h|--help) usage; exit 0 ;;
esac
for a in "$@"; do
  case "$a" in
    -*) echo "Opsi tidak dikenal: $a" >&2; usage >&2; exit 1 ;;
  esac
done

echo "Pemeriksaan prasyarat L-05 dan L-06 (hanya membaca)"

# H-1a: identitas signing.
ids=""
if command -v security >/dev/null 2>&1; then
  ids=$(security find-identity -v -p codesigning 2>/dev/null || true)
fi
case "$ids" in
  *"$q$IDENTITY$q"*) say_ok "H-1a identitas \"$IDENTITY\" ada" ;;
  *) say_kurang H-1a "identitas \"$IDENTITY\" tidak ada. Jalankan desktop/packaging/create-dev-identity.sh (sekali, di Terminal biasa)." ;;
esac

# H-1b: bundel terpasang dengan pengenal yang benar.
bid=""
plist="$app/Contents/Info.plist"
if [ -x "$app/Contents/MacOS/tetituts-desktop" ] && [ -f "$plist" ] && command -v plutil >/dev/null 2>&1; then
  bid=$(plutil -extract CFBundleIdentifier raw -o - "$plist" 2>/dev/null || true)
fi
if [ "$bid" = "$BUNDLE_ID" ]; then
  say_ok "H-1b bundel terpasang: $app"
else
  say_kurang H-1b "bundel tidak ada atau pengenalnya bukan $BUNDLE_ID: $app. Pasang dengan install-dev.sh --identity \"$IDENTITY\" --replace."
fi

# PROFIL: dev-hooks-active.json di tiap direktori profil yang diberikan.
for d in "$@"; do
  if [ -f "$d/dev-hooks-active.json" ]; then
    say_ok "PROFIL dev-hooks-active.json ada: $d"
  else
    say_kurang PROFIL "dev-hooks-active.json tidak ada di: $d. Jalankan profil itu dulu lewat run-profile.sh."
  fi
done

echo
echo "Langkah lengkap dan kotak centang: $checklist"
echo "Contoh perintah (dari root repo; port dan path rekaman diganti sesuai rencana):"
cat <<'CONTOH'
  sh desktop/packaging/run-profile.sh a <port-a> TETITUTS_SINK=record TETITUTS_RECORD_PATH=<rekaman-a> TETITUTS_RECORD_DETAIL=1 TETITUTS_CAPTURE_MAX_SECS=20 TETITUTS_REQUIRE_TCC=1
  sh desktop/packaging/run-profile.sh b <port-b> TETITUTS_SINK=record TETITUTS_RECORD_PATH=<rekaman-b> TETITUTS_RECORD_DETAIL=1 TETITUTS_CAPTURE_MAX_SECS=20 TETITUTS_REQUIRE_TCC=1
  sh platform/macos/tests/input_manual_l05_l06.sh <dir-profil-a> <dir-profil-b>
CONTOH

if [ -n "$missing" ]; then
  echo "Prasyarat kurang:$missing. Selesaikan dulu; lihat daftar di atas." >&2
  exit 2
fi
echo "Semua prasyarat yang bisa diperiksa otomatis ada. Lanjutkan dengan daftar periksa."
exit 0
