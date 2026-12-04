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
  --out <folder>    Report directory (default: $HOME/tetituts-drag-h4-<timestamp>)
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
    --trials) [[ $# -ge 2 && $2 =~ ^[0-9]+$ && $2 -ge 1 && $2 -le 100 ]] || die "--trials 1..100"; trials=$2; shift 2 ;;
    --modes) [[ $# -ge 2 ]] || die "--modes requires a value"; modes=$2; shift 2 ;;
    --out) [[ $# -ge 2 ]] || die "--out requires a value"; out=$2; shift 2 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ "$(uname -s)" == Darwin ]] || die "This script requires macOS"
repo=$(git rev-parse --show-toplevel 2>/dev/null) || die "Run this script inside the Tetituts repository"
cd "$repo"
[[ -x desktop/packaging/install-dev.sh || -f desktop/packaging/install-dev.sh ]] || die "desktop/packaging/install-dev.sh was not found"
IFS=, read -r -a mode_list <<<"$modes"
for m in "${mode_list[@]}"; do
  case "$m" in read|promise|inject|inject-finder|cancel|inject-cancel|abort-mid) ;; *) die "Unknown mode: $m" ;; esac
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

echo "== H-4 native drag: writing reports to $out"

# --- prasyarat identitas
if ! bash desktop/packaging/create-dev-identity.sh --name "$identity" --check >/dev/null 2>&1; then
  die "Signing identity \"$identity\" is missing or untrusted. Complete H-1a first with desktop/packaging/create-dev-identity.sh"
fi

# --- build
if [[ $skip_build -eq 0 ]]; then
  echo "== Building the drag_probe example"
  cargo build --manifest-path platform/macos/Cargo.toml --example drag_probe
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
echo "== Installing the probe as $app (identity: $identity)"
install_args=("$exe" --identity "$identity")
[[ $replace -eq 1 ]] && install_args+=(--replace)
bash desktop/packaging/install-dev.sh "${install_args[@]}"
echo
echo "== H-1b: enable $app under System Settings > Privacy & Security > Accessibility"
echo "   (and Input Monitoring if macOS asks). Injection modes report SKIP or FAIL if permission is missing."
read -r -p "Press Enter after granting permission, or Ctrl-C to stop: " _

# Folder tujuan Finder untuk mode promise / inject-finder: dest-root/{sub-a,sub-b}
dest="$out/dest-root"
mkdir -p "$dest/sub-a" "$dest/sub-b"
# Mode read: satu subfolder unik per percobaan (read-01, read-02, ...) agar Finder tidak
# menampilkan dialog "ganti berkas" saat a/b/c.txt diseret berulang.
for ((i = 1; i <= trials; i++)); do mkdir -p "$dest/$(printf 'read-%02d' "$i")"; done
# Berkas contoh untuk mode read (nama tetap agar --expect bisa memeriksa).
src_dir="$out/read-files"
mkdir -p "$src_dir"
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
  rm -f "$report"
  # open mengembalikan kode 0 walau probe gagal; hasil dibaca dari laporan.
  open -n -W --env TETITUTS_REQUIRE_TCC=1 "$app" --args "$mode" --trials "$trials" --report "$report" --workdir "$out/work-$name" "$@" || true
  [[ -f "$report" ]] || echo "!! The report was not found at $report. Check whether the probe completed." >&2
}

for m in "${mode_list[@]}"; do
  echo
  case "$m" in
    read)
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
        print(f"{m:14s} NO REPORT"); ok_all = False; continue
    try:
        r = json.load(open(p))
    except Exception as e:
        print(f"{m:14s} Invalid report: {e}"); ok_all = False; continue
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
        print(f"{m:14s} Incomplete or duplicate trial numbers (expected {expected})")
        ok_all = False
        continue
    c = {s: sum(1 for a in trials if a["status"] == s) for s in ("pass", "fail", "skip")}
    n = len(trials)
    ok = not release_failed and c["pass"] >= need(m, n) and c["skip"] == 0
    if m != "abort-mid":
        ok_all &= ok
    print(f"{m:14s} pass={c['pass']}/{n} fail={c['fail']} skip={c['skip']} threshold>={need(m, n)} -> {'PASS' if ok else 'FAIL'}")
    for a in acts:
        if a["status"] != "pass":
            print(f"   {a['name']}: {a['status']} {a['detail']}")
    # A consistent early-release failure can reflect AppKit callback timing (section 7.8).
    # The manual answer must belong to the same mode. Recognize reports from either UI language.
    if m in ("cancel", "inject-cancel") and trials and all(
        a["status"] == "fail" and (
            "The left button was already released" in a["detail"]
            or "tombol kiri sudah dilepas" in a["detail"]
        )
        for a in trials
    ):
        ans = manual.get(m, "missing")
        if ans == "y":
            print(f"   {m}: All trials reported that the left button was already released, and the manual answer for {m} is y"
                  ". This may be inconclusive (see section 7.8).")
        else:
            print(f"   {m}: All trials reported that the left button was already released. The manual answer for {m} is {ans}. The result is still a failure.")
if os.path.exists(man):
    print("--- Manual answers ---")
    answers = open(man).read().rstrip()
    answers = answers.replace("batal sebelum lepas", "canceled before release")
    print(answers.replace("drag Finder normal", "Finder drag remained normal"))
sys.exit(0 if ok_all else 1)
PY
echo
echo "Manual answers: $out/manual.txt (if available). Use the command above to restore the previous bundle if needed."
exit $rc
