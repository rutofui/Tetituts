#!/bin/sh
# L-10: bukti loopback transfer berkas = tes engine yang sudah ada, dipetakan ke sub-butir L-10.
usage() {
  cat <<'U'
Pemakaian: big-transfer.sh [--report [BERKAS]] [--skip-one-gib] [--list]
Menjalankan (satu tes per baris, --test-threads=1, tanpa watch):
  cargo test --locked --test engine_sharing -- --ignored --test-threads=1 one_gib     (1 GiB, SHA-256 sumber = tujuan)
  cargo test --locked --test engine_sharing -- --test-threads=1 <nama>               (tes engine)
  cargo test --locked --lib -- --test-threads=1 <nama>                               (tes modul transfer)
dan mencetak tabel: sub-butir L-10 | tes | hasil. Baris lulus hanya bila cargo keluar 0 DAN >= 1 tes jalan
(filter kosong = gagal). Bila --report, tabel juga ditulis ke berkas.
--list mencetak daftar tanpa menjalankan. WAJIB dijalankan lewat jalankan-aman.sh (build + tes berat).
Skenario B -> C (relay lewat hub) dicakup file_target_to_target_is_relayed_by_the_hub; peer headless `c`
tidak ada jalur kirim berkas (lihat WS-60-skrip.md), jadi bukti B->C adalah tes engine, bukan peer.
Kode keluar: 0 semua lulus, 1 ada gagal, 2 prasyarat/argumen.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
REPORT=""; SKIP1=0; LIST=0
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    --skip-one-gib) SKIP1=1 ;;
    --list) LIST=1 ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
# jenis: ign = engine_sharing --ignored, eng = engine_sharing, lib = tes modul (--lib)
ROWS='1 GiB A->B, SHA-256 sumber=tujuan|ign|one_gib
A (hub) -> B (tujuan) byte-persis|eng|file_hub_to_target_is_byte_exact
B (tujuan) -> A (hub) langsung|eng|file_target_to_hub_is_byte_exact_and_direct
B -> C lewat hub (relay)|eng|file_target_to_target_is_relayed_by_the_hub
multi-file, bertingkat, kosong, Unicode (manifest)|lib|accepts_empty_nested_unicode_and_explicit_directories
multi-file, bertingkat, kosong, Unicode (penerbitan)|lib|publishes_empty_nested_and_unicode_entries_one_by_one
nama NFD diterima sebagai NFC|eng|nfd_file_name_is_received_as_nfc
konflik per entri: ganti nama|eng|conflict_after_first_entry_rename_completes_on_both_sides
konflik per entri: lewati|eng|conflict_after_first_entry_skip_completes_on_both_sides
konflik: batal|eng|conflict_after_first_entry_cancel_ends_both_sides_without_touching_the_old_file
batal (pengguna/lawan)|lib|batal_pengguna_dan_batal_lawan_membersihkan
kuota (cache)|lib|cache_quota_evicts_oldest_released_only
kuota (tolak kuota/digest)|lib|rejects_invalid_quota_digest_and_cleans_cancelled_receives
sumber berubah (alasan error)|lib|sumber_berubah_membatalkan_dengan_alasan_error
sumber berubah (manifest)|lib|source_changed_when_size_differs
resume langsung setelah putus (engine)|eng|control_session_switch_mid_transfer_resumes_at_positive_offset
resume langsung setelah putus (manajer)|lib|putus_suspended_lanjut_dengan_resume_positif_penerima
relay putus gagal bersih|lib|relay_putus_di_kaki_masuk_dan_keluar_gagal_bersih_tanpa_suspended
putus tepat setelah penerbitan terakhir (engine)|eng|cut_right_after_last_publication_leaves_one_copy_and_same_result_in_both_uis
putus tepat setelah penerbitan terakhir (manajer)|lib|putus_setelah_penerbitan_terakhir_kirim_ulang_done_identik_tanpa_receive_baru
5000 berkas kecil, batas fd rendah (manifest)|lib|build_5000_small_files_under_low_nofile_limit
5000 berkas kecil, batas fd rendah (kanal)|lib|five_thousand_small_files_under_low_fd_limit
input tetap berjalan saat transfer besar|eng|input_keeps_being_applied_while_a_large_transfer_runs
berkas di atas batas rute ditolak|eng|file_above_the_route_limit_is_refused_with_a_notice_and_small_ones_still_flow'
if [ $LIST = 1 ]; then printf '%s\n' "$ROWS" | awk -F'|' '{printf "%-55s %-4s %s\n",$1,$2,$3}'; exit 0; fi
need cargo
lib_init
report_init
cd "$ROOT"
FAIL=0
: > "$WORK/table"
printf '%s\n' "$ROWS" | while IFS='|' read -r desc kind name; do
  if [ "$kind" = ign ] && [ $SKIP1 = 1 ]; then echo "$desc|$name|dilewati" >> "$WORK/table"; continue; fi
  case $kind in
    ign) set -- --test engine_sharing -- --ignored --test-threads=1 "$name" ;;
    eng) set -- --test engine_sharing -- --test-threads=1 "$name" ;;
    lib) set -- --lib -- --test-threads=1 "$name" ;;
  esac
  rc=0
  cargo test --locked "$@" > "$WORK/out" 2>&1 || rc=$?
  n=$(sed -n 's/^test result: ok\. \([0-9]*\) passed.*/\1/p' "$WORK/out" | head -1)
  if [ "$rc" = 0 ] && [ "${n:-0}" -ge 1 ]; then res="lulus ($n tes)"; else res="GAGAL (rc=$rc, n=${n:-0})"; cp "$WORK/out" "$WORK/fail-$$.log"; tail -15 "$WORK/out" >&2; fi
  echo "$desc|$name|$res" >> "$WORK/table"
done
printf '%-55s | %-80s | %s\n' "sub-butir L-10" "tes" "hasil"
awk -F'|' '{printf "%-55s | %-80s | %s\n",$1,$2,$3}' "$WORK/table" | tee -a "${REPORT:-/dev/null}"
grep -q 'GAGAL' "$WORK/table" && FAIL=1
kv result "$([ $FAIL = 0 ] && echo lulus || echo gagal)"
[ $FAIL = 0 ]
