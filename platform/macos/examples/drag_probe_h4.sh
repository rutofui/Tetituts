#!/bin/bash
# H-4 (SPIKE WS-75): skrip untuk MANUSIA. Membangun probe drag, membungkus + menandatangani + memasangnya
# sebagai Tetituts.app (id local.tetituts.desktop) lewat desktop/packaging/install-dev.sh, menjalankan
# tiap mode probe, dan meringkas hitungan lulus/gagal per langkah. Jalankan dari root repo di Terminal biasa.
#
# Prasyarat: H-1a (create-dev-identity.sh) sudah dijalankan dan H-1b: setelah pemasangan pertama,
# beri bundel izin Aksesibilitas (dan Pemantauan Input bila diminta) di Pengaturan Sistem.
# Skrip TIDAK menimpa bundel terpasang tanpa --replace; dengan --replace bundel lama DICADANGKAN dulu.
if [ -z "${BASH_VERSION:-}" ] || shopt -oq posix 2>/dev/null; then exec /bin/bash "$0" "$@"; fi
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: platform/macos/examples/drag_probe_h4.sh [--replace] [--identity <nama>] [--trials N]
                                                [--modes a,b,...] [--out <folder>] [--skip-build]
  --replace         izinkan mengganti bundel terpasang (dicadangkan ke <dev-home>/backup/ lebih dulu)
  --identity <nama> identitas signing (bawaan "Tetituts Local Dev")
  --trials N        percobaan per mode (bawaan 10)
  --modes <daftar>  subset berurutan dari: read,promise,inject,inject-finder,cancel,inject-cancel,abort-mid
                    (bawaan: semuanya)
  --out <folder>    folder keluaran laporan (bawaan: $HOME/tetituts-drag-h4-<waktu>)
  --skip-build      jangan cargo build (pakai biner example yang ada)
Keluar: 0 semua langkah memenuhi ambang, 1 ada yang tidak, 2 argumen/prasyarat salah.
USAGE
}

die() { echo "ERROR: $*" >&2; exit 2; }

replace=0; identity="Tetituts Local Dev"; trials=10; skip_build=0; out=""
modes="read,promise,inject,inject-finder,cancel,inject-cancel,abort-mid"
while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --replace) replace=1; shift ;;
    --skip-build) skip_build=1; shift ;;
    --identity) [[ $# -ge 2 ]] || die "--identity butuh nilai"; identity=$2; shift 2 ;;
    --trials) [[ $# -ge 2 && $2 =~ ^[0-9]+$ && $2 -ge 1 && $2 -le 100 ]] || die "--trials 1..100"; trials=$2; shift 2 ;;
    --modes) [[ $# -ge 2 ]] || die "--modes butuh nilai"; modes=$2; shift 2 ;;
    --out) [[ $# -ge 2 ]] || die "--out butuh nilai"; out=$2; shift 2 ;;
    *) echo "Argumen tidak dikenal: $1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$(uname -s)" == Darwin ]] || die "hanya macOS"
repo=$(git rev-parse --show-toplevel 2>/dev/null) || die "jalankan di dalam repo Tetituts"
cd "$repo"
[[ -x desktop/packaging/install-dev.sh || -f desktop/packaging/install-dev.sh ]] || die "desktop/packaging/install-dev.sh tidak ada"
IFS=, read -r -a mode_list <<<"$modes"
for m in "${mode_list[@]}"; do
  case "$m" in read|promise|inject|inject-finder|cancel|inject-cancel|abort-mid) ;; *) die "mode tidak dikenal: $m" ;; esac
done

dev_home=${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}
app="$dev_home/Tetituts.app"
stamp=$(date +%Y%m%d-%H%M%S)
[[ -n "$out" ]] || out="$HOME/tetituts-drag-h4-$stamp"
mkdir -p "$out"

# Pertanyaan manual: jawaban dinormalkan (y/ya/yes, huruf besar/kecil apa pun -> y; lainnya -> N) lalu
# dicatat ke manual.txt sebagai "<kunci> = y|N". EOF (Ctrl-D) = N, skrip tetap lanjut sampai RINGKASAN.
ask() {
  local a=
  read -r -p "$2 [y/N] " a || a=
  case "$a" in [yY] | [yY][aA] | [yY][eE][sS]) a=y ;; *) a=N ;; esac
  echo "$1 = $a" >>"$out/manual.txt"
}
exe=platform/macos/target/debug/examples/drag_probe

echo "== H-4 drag native: keluaran di $out"

# --- prasyarat identitas
if ! bash desktop/packaging/create-dev-identity.sh --name "$identity" --check >/dev/null 2>&1; then
  die "identitas \"$identity\" belum ada/tepercaya. Jalankan dulu (H-1a): desktop/packaging/create-dev-identity.sh"
fi

# --- build
if [[ $skip_build -eq 0 ]]; then
  echo "== build example drag_probe"
  cargo build --manifest-path platform/macos/Cargo.toml --example drag_probe
fi
[[ -x "$exe" ]] || die "biner $exe tidak ada"

# --- pasang (tidak menimpa tanpa --replace; bundel lama dicadangkan)
if [[ -e "$app" ]]; then
  [[ $replace -eq 1 ]] || die "bundel sudah terpasang di $app. Tambahkan --replace untuk menggantinya (dicadangkan dulu), atau pasang probe ke folder lain: TETITUTS_DEV_HOME=<folder-lain> $0 ..."
  pgrep -f "$app/Contents/MacOS/tetituts-desktop" >/dev/null 2>&1 && die "bundel terpasang sedang berjalan; tutup dulu"
  mkdir -p "$dev_home/backup"
  backup="$dev_home/backup/Tetituts.app.$stamp"
  /usr/bin/ditto "$app" "$backup"
  echo "== bundel lama dicadangkan: $backup"
  echo "   KEMBALIKAN bundel semula nanti dengan:"
  echo "   sh desktop/packaging/install-dev.sh \"$backup\" --replace"
fi
echo "== pasang probe sebagai $app (identitas: $identity)"
install_args=("$exe" --identity "$identity")
[[ $replace -eq 1 ]] && install_args+=(--replace)
bash desktop/packaging/install-dev.sh "${install_args[@]}"
echo
echo "== H-1b: pastikan $app aktif di Pengaturan Sistem > Privasi & Keamanan > Aksesibilitas"
echo "   (dan Pemantauan Input bila macOS memintanya). Mode inject* melapor SKIP/FAIL bila izin belum ada."
read -r -p "Tekan Enter bila izin sudah diberikan (atau Ctrl-C untuk berhenti): " _

# Folder tujuan Finder untuk mode promise / inject-finder: dest-root/{sub-a,sub-b}
dest="$out/dest-root"
mkdir -p "$dest/sub-a" "$dest/sub-b"
# Mode read: satu subfolder unik per percobaan (read-01, read-02, ...) agar Finder tidak
# menampilkan dialog "ganti berkas" saat a/b/c.txt diseret berulang.
for ((i = 1; i <= trials; i++)); do mkdir -p "$dest/$(printf 'read-%02d' "$i")"; done
# Berkas contoh untuk mode read (nama tetap agar --expect bisa memeriksa).
src_dir="$out/read-files"
mkdir -p "$src_dir"
for n in a.txt b.txt c.txt; do echo "isi $n" >"$src_dir/$n"; done

cleanup() {
  echo
  echo "Dihentikan. Bila ada proses probe tersisa: pkill -f \"$app/Contents/MacOS/tetituts-desktop\""
  echo "  (SIGTERM aman: probe melepas tombol mouse saat SIGTERM/SIGINT/SIGHUP dan saat Quit aplikasi."
  echo "   JANGAN pakai pkill -9 / kill -9: SIGKILL tidak dapat ditangkap dan bisa menyangkutkan tombol.)"
  echo "Bila tombol mouse terasa tersangkut (mis. setelah SIGKILL): klik kiri sekali secara manual."
  exit 130
}
trap cleanup INT TERM

run_probe() { # <nama-laporan> <mode> [argumen probe...]
  local name=$1 mode=$2; shift 2
  local report="$out/$name.json"
  rm -f "$report"
  # open mengembalikan kode 0 walau probe gagal; hasil dibaca dari laporan.
  open -n -W --env TETITUTS_REQUIRE_TCC=1 "$app" --args "$mode" --trials "$trials" --report "$report" --workdir "$out/work-$name" "$@" || true
  [[ -f "$report" ]] || echo "!! laporan $report tidak ada (probe tidak selesai?)" >&2
}

for m in "${mode_list[@]}"; do
  echo
  case "$m" in
    read)
      echo "=== LANGKAH 1 (read): baca daftar berkas dari pasteboard drag ==="
      echo "Finder akan membuka $src_dir. Pada tiap percobaan (judul jendela probe menunjukkan nomor):"
      echo "  pilih a.txt b.txt c.txt, tahan Option dan klik kiri untuk menyalin, seret ke subfolder PERCOBAAN ITU di $dest, lepas klik lalu Option, kemudian ulangi."
      echo "  Percobaan 1 -> read-01, percobaan 2 -> read-02, dst (subfolder sudah disiapkan; jangan pakai ulang"
      echo "  satu subfolder, agar Finder tidak menanyakan 'ganti berkas')."
      open "$src_dir"; open "$dest"
      read -r -p "Enter untuk mulai: " _
      run_probe read read --expect a.txt,b.txt,c.txt
      ask "read: drag Finder normal" "Apakah SEMUA drag Finder tetap berjalan normal (berkas tersalin ke tujuan)?" ;;
    promise)
      echo "=== LANGKAH 2 (promise): drag native file-promise dari jendela bantu ==="
      echo "Jendela biru muncul. Tiap percobaan: seret jendela biru ke subfolder (sub-a atau sub-b) di Finder $dest."
      open "$dest"
      read -r -p "Enter untuk mulai: " _
      run_probe promise promise --dest-root "$dest" ;;
    inject)
      echo "=== LANGKAH 3 (inject, tujuan zona drop hijau di proses sama) ==="
      echo "JANGAN sentuh mouse/trackpad selama berjalan; injektor menekan, menyeret, dan melepas sendiri."
      read -r -p "Enter untuk mulai: " _
      run_probe inject inject --drop self ;;
    inject-finder)
      echo "=== LANGKAH 3b (inject ke Finder) ==="
      echo "Buka jendela Finder $dest dan letakkan di sisi kanan layar, subfolder sub-a terlihat."
      echo "Setelah Enter ada hitung mundur 8 detik: taruh kursor DI ATAS ikon/baris sub-a, lalu lepaskan mouse."
      open "$dest"
      read -r -p "Enter untuk mulai: " _
      run_probe inject-finder inject --name-prefix inject-finder --drop cursor --dest-root "$dest" ;;
    cancel)
      echo "=== LANGKAH 5a (cancel): Escape saat drag berjalan ==="
      echo "Tiap percobaan: seret jendela biru, TAHAN klik kiri, tekan Escape (tahan sebentar, ±0,5 s) SAMBIL TETAP MENAHAN klik kiri,"
      echo "tunggu sampai drag batal / ikon meluncur kembali selesai, BARU lepas klik."
      echo "Lulus hanya bila tombol kiri masih ditekan saat drag berakhir dan Escape tercatat. Melepas klik lebih dulu = fail. Tidak boleh ada berkas jatuh."
      read -r -p "Enter untuk mulai: " _
      run_probe cancel cancel
      ask "cancel: batal sebelum lepas" "Apakah ikon meluncur kembali (drag batal) SEBELUM Anda melepas klik pada semua percobaan?" ;;
    inject-cancel)
      echo "=== LANGKAH 5b (inject-cancel): Escape injeksi ==="
      echo "JANGAN sentuh mouse/keyboard selama berjalan, tetapi AMATI ikon drag tiap percobaan:"
      echo "apakah ikon meluncur kembali (drag batal) SEGERA setelah Escape injeksi, SEBELUM injektor melepas"
      echo "tombol (±1,8 s kemudian)? Anda akan ditanya setelah semua percobaan selesai."
      read -r -p "Enter untuk mulai: " _
      run_probe inject-cancel inject-cancel
      ask "inject-cancel: batal sebelum lepas" "Apakah ikon meluncur kembali (drag batal) SEGERA setelah Escape, SEBELUM tombol dilepas injektor (±1,8 s kemudian), pada semua percobaan?" ;;
    abort-mid)
      echo "=== LANGKAH 5c (abort-mid): injektor berhenti di tengah gesture ==="
      echo "Tombol ditahan beberapa detik tanpa event, lalu watchdog melepasnya. JANGAN sentuh mouse."
      read -r -p "Enter untuk mulai: " _
      run_probe abort-mid abort-mid --watchdog 3 ;;
  esac
done

echo
echo "=== RINGKASAN ($out) ==="
rc=0
/usr/bin/python3 - "$out" "$trials" "${mode_list[@]}" <<'PY' || rc=$?
import json, os, sys
out, expected, modes = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
man = os.path.join(out, "manual.txt")
# Jawaban "batal sebelum lepas" per mode (cancel <-> cancel, inject-cancel <-> inject-cancel).
manual = {}
if os.path.exists(man):
    for line in open(man):
        k, sep, v = line.partition(": batal sebelum lepas = ")
        if sep:
            manual[k.strip()] = v.strip()
# Ambang (konvensi skrip ini; rencana WS-75): read/promise/inject* >= 90% dari percobaan,
# cancel/inject-cancel = semua percobaan, abort-mid = informasi (lihat detail).
need = lambda m, n: n if m in ("cancel", "inject-cancel") else (0 if m == "abort-mid" else -(-n * 9 // 10))
ok_all = True
for m in modes:
    p = os.path.join(out, m + ".json")
    if not os.path.exists(p):
        print(f"{m:14s} TIDAK ADA LAPORAN"); ok_all = False; continue
    try:
        r = json.load(open(p))
    except Exception as e:
        print(f"{m:14s} laporan rusak: {e}"); ok_all = False; continue
    acts = [a for a in r["actions"] if a["name"] != "preflight"]
    # release-final fail (tombol tersangkut) menggagalkan ringkasan di SEMUA mode, termasuk abort-mid.
    release_failed = any(a["name"] == "release-final" and a["status"] == "fail" for a in acts)
    if release_failed:
        ok_all = False
    pre = [a for a in r["actions"] if a["name"] == "preflight"]
    if pre:
        print(f"{m:14s} PREFLIGHT {pre[0]['status']}: {pre[0]['detail']}"); ok_all = False; continue
    trials = [a for a in acts if a["name"] != "release-final"]
    if sorted(a["name"] for a in trials) != sorted(f"{m}-{i:02}" for i in range(1, expected + 1)):
        print(f"{m:14s} nomor percobaan tidak lengkap atau ganda (diminta {expected})")
        ok_all = False
        continue
    c = {s: sum(1 for a in trials if a["status"] == s) for s in ("pass", "fail", "skip")}
    n = len(trials)
    ok = not release_failed and c["pass"] >= need(m, n) and c["skip"] == 0
    if m != "abort-mid":
        ok_all &= ok
    print(f"{m:14s} pass={c['pass']}/{n} fail={c['fail']} skip={c['skip']} ambang>={need(m, n)} -> {'LULUS' if ok else 'TIDAK'}")
    for a in acts:
        if a["status"] != "pass":
            print(f"   {a['name']}: {a['status']} {a['detail']}")
    # Dokumen 7.8: gagal seragam "tombol kiri sudah dilepas" bisa artefak waktu callback AppKit.
    # Hanya jawaban manual milik mode itu sendiri yang dipakai (bukan jawaban cancel untuk inject-cancel).
    if m in ("cancel", "inject-cancel") and trials and all(
        a["status"] == "fail" and "sudah dilepas" in a["detail"] for a in trials
    ):
        ans = manual.get(m, "tidak ada")
        if ans == "y":
            print(f"   {m}: SEMUA gagal 'tombol kiri sudah dilepas' + jawaban manual {m} = y"
                  " -> kemungkinan INKONKLUSIF (dokumen 7.8)")
        else:
            print(f"   {m}: SEMUA gagal 'tombol kiri sudah dilepas', jawaban manual {m} = {ans} -> tetap GAGAL")
if os.path.exists(man):
    print("--- jawaban manual ---")
    print(open(man).read().rstrip())
sys.exit(0 if ok_all else 1)
PY
echo
echo "Catatan manual: $out/manual.txt (bila ada). Kembalikan bundel semula bila perlu (lihat perintah di atas)."
exit $rc
