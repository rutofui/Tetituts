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
Usage: platform/macos/examples/drag_probe_h4.sh [--replace] [--identity <name>] [--trials N]
                                                [--modes a,b,...] [--out <folder>] [--skip-build]
  --replace         Back up the existing bundle to <dev-home>/backup/ before replacing it
  --identity <name> Signing identity (default: "Tetituts Local Dev")
  --trials N        Trials per mode (default: 10)
  --modes <list>    Ordered subset of: read,promise,inject,inject-finder,cancel,inject-cancel,abort-mid
                    (default: all)
  --out <folder>    New or empty report directory (default: $HOME/tetituts-drag-h4-<timestamp>)
  --skip-build      Use the existing example binary without rebuilding
Exit codes: 0 all steps meet the thresholds, 1 a step did not meet them, 2 invalid arguments or prerequisites.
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
    --identity) [[ $# -ge 2 ]] || die "--identity requires a value"; identity=$2; shift 2 ;;
    --trials)
      [[ $# -ge 2 && $2 =~ ^[0-9]{1,3}$ ]] || die "--trials 1..100"
      trials=$((10#$2))
      (( trials >= 1 && trials <= 100 )) || die "--trials 1..100"
      shift 2 ;;
    --modes) [[ $# -ge 2 ]] || die "--modes requires a value"; modes=$2; shift 2 ;;
    --out)
      [[ $# -ge 2 && -n "$2" ]] || die "--out requires a value"
      case "$2" in /*) out=$2 ;; *) out="$PWD/$2" ;; esac
      shift 2 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$(uname -s)" == Darwin ]] || die "This script requires macOS"
repo=$(git rev-parse --show-toplevel 2>/dev/null) || die "Run this script inside the Tetituts repository"
cd "$repo"
[[ -x desktop/packaging/install-dev.sh || -f desktop/packaging/install-dev.sh ]] || die "desktop/packaging/install-dev.sh was not found"
[[ -n "$modes" && "$modes" != *, && "$modes" != *$'\n'* ]] || die "Specify at least one mode and no empty entries"
IFS=, read -r -a mode_list <<<"$modes"
seen=,
for m in "${mode_list[@]}"; do
  [[ "$seen" != *",$m,"* ]] || die "Repeated mode: $m"
  seen+="$m,"
  case "$m" in read|promise|inject|inject-finder|cancel|inject-cancel|abort-mid) ;; *) die "Unknown mode: $m" ;; esac
done

dev_home=${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}
app="$dev_home/Tetituts.app"
stamp=$(date +%Y%m%d-%H%M%S)
[[ -n "$out" ]] || out="$HOME/tetituts-drag-h4-$stamp"
mkdir -p "$out"
out=$(cd "$out" && pwd -P)
# Reusing an earlier run can overwrite reports or make an old Finder copy
# count as a new delivery. Reserve the working paths before installation.
contents=$(LC_ALL=C ls -A "$out") || die "Could not read the report directory"
[[ -z "$contents" ]] || die "Use a new or empty --out folder to keep previous results intact"

# Pertanyaan manual: jawaban dinormalkan (y/ya/yes, huruf besar/kecil apa pun -> y; lainnya -> N) lalu
# dicatat ke manual.txt sebagai "<kunci> = y|N". EOF (Ctrl-D) = N, skrip tetap lanjut sampai RINGKASAN.
ask() {
  local a=
  read -r -p "$2 [y/N] " a || a=
  case "$a" in [yY] | [yY][aA] | [yY][eE][sS]) a=y ;; *) a=N ;; esac
  echo "$1 = $a" >>"$out/manual.txt"
}
target=${CARGO_TARGET_DIR:-platform/macos/target}
exe="$target/debug/examples/drag_probe"

echo "== H-4 native drag: writing reports to $out"

# --- prasyarat identitas
if ! bash desktop/packaging/create-dev-identity.sh --name "$identity" --check >/dev/null 2>&1; then
  die "Signing identity \"$identity\" is missing or untrusted. Complete H-1a first with desktop/packaging/create-dev-identity.sh"
fi

# --- build
if [[ $skip_build -eq 0 ]]; then
  echo "== Building the drag_probe example"
  cargo build --locked --target-dir "$target" --manifest-path platform/macos/Cargo.toml --example drag_probe
fi
[[ -x "$exe" ]] || die "The probe binary was not found at $exe"

# --- pasang (tidak menimpa tanpa --replace; bundel lama dicadangkan)
if [[ -e "$app" ]]; then
  [[ $replace -eq 1 ]] || die "An app is already installed at $app. Use --replace to back up and replace it, or set TETITUTS_DEV_HOME=<other-folder> before running $0."
  pgrep -f "$app/Contents/MacOS/tetituts-desktop" >/dev/null 2>&1 && die "Quit the installed app before replacing it"
  mkdir -p "$dev_home/backup"
  backup="$dev_home/backup/Tetituts.app.$stamp"
  /usr/bin/ditto "$app" "$backup"
  echo "== Previous bundle backed up to $backup"
  echo "   Restore the previous bundle with:"
  echo "   sh desktop/packaging/install-dev.sh \"$backup\" --replace"
fi
mkdir "$out/read-files" "$out/dest-root"
echo "== Installing the probe as $app (identity: $identity)"
install_args=("$exe" --identity "$identity")
[[ $replace -eq 1 ]] && install_args+=(--replace)
bash desktop/packaging/install-dev.sh "${install_args[@]}"
echo
echo "== H-1b: enable $app under System Settings > Privacy & Security > Accessibility"
echo "   (and Input Monitoring if macOS asks). Injection modes report SKIP or FAIL if permission is missing."
read -r -p "Press Enter after granting permission, or Ctrl-C to stop: " _

# Prepare a separate destination for each Finder copy.
read_dest="$out/dest-root"
# Mode read: satu subfolder unik per percobaan (read-01, read-02, ...) agar Finder tidak
# menampilkan dialog "ganti berkas" saat a/b/c.txt diseret berulang.
for ((i = 1; i <= trials; i++)); do mkdir "$read_dest/$(printf 'read-%02d' "$i")"; done
# Berkas contoh untuk mode read (nama tetap agar --expect bisa memeriksa).
src_dir="$out/read-files"
for n in a.txt b.txt c.txt; do echo "Contents of $n" >"$src_dir/$n"; done

cleanup() {
  echo
  echo "Stopped. If the probe is still running, use: pkill -f \"$app/Contents/MacOS/tetituts-desktop\""
  echo "  The probe releases the mouse button on SIGTERM, SIGINT, SIGHUP, and application Quit."
  echo "   Avoid pkill -9 and kill -9. The probe cannot catch SIGKILL and the button can stay held."
  echo "If the button stays held after SIGKILL, click once with the physical mouse or trackpad."
  exit 130
}
trap cleanup INT TERM

run_probe() { # <nama-laporan> <mode> [argumen probe...]
  local name=$1 mode=$2; shift 2
  local report="$out/$name.json"
  [[ ! -e "$report" && ! -L "$report" ]] || die "A report already exists at $report"
  # open mengembalikan kode 0 walau probe gagal; hasil dibaca dari laporan.
  open -n -W --env TETITUTS_REQUIRE_TCC=1 "$app" --args "$mode" --trials "$trials" --report "$report" --workdir "$out/work-$name" "$@" || true
  [[ -f "$report" ]] || echo "!! The report was not found at $report. Check whether the probe completed." >&2
}

for m in "${mode_list[@]}"; do
  echo
  # Both promise modes produce probe-01.txt, probe-02.txt and so on.
  # Separate roots avoid a replace dialog during the injected gesture.
  if [[ "$m" == promise || "$m" == inject-finder ]]; then
    dest="$out/dest-$m"
    mkdir "$dest" "$dest/sub-a" "$dest/sub-b"
  fi
  case "$m" in
    read)
      dest="$read_dest"
      echo "=== STEP 1 (read): Read the file list from the drag pasteboard ==="
      echo "Finder opens $src_dir. The probe window title shows the trial number."
      echo "  Select a.txt, b.txt, and c.txt. Hold Option and left-click to copy them, drag to the trial's subfolder in $dest, release the mouse button, then release Option."
      echo "  Use read-01 for trial 1, read-02 for trial 2, and so on. The folders already exist."
      echo "  Use each subfolder once to avoid Finder's file replacement prompt."
      open "$src_dir"; open "$dest"
      read -r -p "Press Enter to start: " _
      run_probe read read --expect a.txt,b.txt,c.txt
      ask "read: drag Finder normal" "Did Finder copy the files to the destination in every trial?" ;;
    promise)
      echo "=== STEP 2 (promise): Drag a native file promise from the helper window ==="
      echo "In each trial, drag the blue window to sub-a or sub-b in the Finder folder $dest."
      open "$dest"
      read -r -p "Press Enter to start: " _
      run_probe promise promise --dest-root "$dest" ;;
    inject)
      echo "=== STEP 3 (inject): Use the green in-process drop zone ==="
      echo "Keep the mouse and trackpad still. The injector presses, drags, and releases."
      read -r -p "Press Enter to start: " _
      run_probe inject inject --drop self ;;
    inject-finder)
      echo "=== STEP 3b (inject into Finder) ==="
      echo "Place the Finder window $dest on the right side of the screen with sub-a visible."
      echo "After pressing Enter, use the eight-second countdown to place the cursor over sub-a. Then leave the mouse still."
      open "$dest"
      read -r -p "Press Enter to start: " _
      run_probe inject-finder inject --name-prefix inject-finder --drop cursor --dest-root "$dest" ;;
    cancel)
      echo "=== STEP 5a (cancel): Press Escape mid-drag ==="
      echo "In each trial, drag the blue window, keep the left button held, and press Escape for about half a second."
      echo "Wait for the icon to slide back before releasing the mouse button."
      echo "Pass requires the button to remain held at session end, Escape to be recorded, and no file to be delivered."
      read -r -p "Press Enter to start: " _
      run_probe cancel cancel
      ask "cancel: batal sebelum lepas" "Did the icon slide back before you released the button in every trial?" ;;
    inject-cancel)
      echo "=== STEP 5b (inject-cancel): Inject Escape ==="
      echo "Keep the mouse and keyboard still and watch the drag icon in each trial."
      echo "Check whether it slides back as soon as Escape is injected, before the injector"
      echo "releases the button (about 1.8 seconds later). Record the result when prompted."
      read -r -p "Press Enter to start: " _
      run_probe inject-cancel inject-cancel
      ask "inject-cancel: batal sebelum lepas" "Did the icon slide back immediately after Escape and before the injector released the button in every trial?" ;;
    abort-mid)
      echo "=== STEP 5c (abort-mid): Stop the injector mid-gesture ==="
      echo "The button stays held for a few seconds without events until the watchdog releases it. Keep the mouse still."
      read -r -p "Press Enter to start: " _
      run_probe abort-mid abort-mid --watchdog 3 ;;
  esac
done

echo
echo "=== SUMMARY ($out) ==="
rc=0
/usr/bin/python3 -B platform/macos/examples/drag_probe_report.py "$out" "$trials" "${mode_list[@]}" || rc=$?
echo
echo "Manual answers: $out/manual.txt (if available). Use the command above to restore the previous bundle if needed."
exit $rc
