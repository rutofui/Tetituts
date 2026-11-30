#!/bin/sh
# L-13: pairing dua headless_peer lewat alamat tailnet Mac ini (bila Tailscale aktif).
usage() {
  cat <<'U'
Pemakaian: tailscale-local.sh [--report [BERKAS]] [--release]
1. `tailscale ip -4` kosong/gagal -> keluar 3 "terblokir-manusia (H-5)" dengan langkahnya.
2. `tailscale status --json` diurai (python3): Self.HostName dan TailscaleIPs dicetak.
3. A mendengarkan (port 0, --trust fpB); B --pair-with <ip-tailnet>:<portA> --trust fpA. Lulus bila kedua
   sisi melaporkan "paired".
CATATAN: ini Mac yang sama, jadi lalu lintas ke alamat tailnet milik sendiri dirutekan kernel lewat
loopback/antarmuka lokal, TIDAK melewati tailnet (tidak ada enkripsi WireGuard atau DERP). Yang diuji:
peer mau mendengarkan dan menerima koneksi pada alamat 100.x. Deteksi Tailscale oleh engine sendiri
(`tailscale status --json`) ada di src/tailscale.rs (parse_status/status_with) dan diuji unit di modul itu.
Env: HEADLESS_PEER=<biner>. Keluaran key=value. Kode: 0 lulus, 1 gagal, 2 prasyarat, 3 terblokir-manusia.
U
}
set -eu
. "$(dirname "$0")/lib.sh"
REPORT=""; REL=""
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --report) if [ $# -ge 2 ] && [ "${2#-}" = "$2" ]; then REPORT=$2; shift; else REPORT=-; fi ;;
    --release) REL=release ;;
    *) usage >&2; die 2 "argumen tak dikenal: $1" ;;
  esac
  shift
done
need tailscale
lib_init
report_init
IP=$(tailscale ip -4 2>/dev/null | head -1 || true)
[ -n "$IP" ] || blocked "H-5: Tailscale belum aktif. Pasang Tailscale, 'tailscale up', pastikan 'tailscale ip -4' mencetak alamat 100.x, lalu ulangi."
tailscale status --json 2>/dev/null > "$WORK/ts.json" || blocked "H-5: 'tailscale status --json' gagal (daemon mati / belum login). Jalankan 'tailscale up'."
python3 -I - "$WORK/ts.json" <<'PY' > "$WORK/ts.res" || die 1 "status --json tak terurai"
import json, sys
d = json.load(open(sys.argv[1]))
s = d.get("Self") or {}
print("self_hostname=%s" % s.get("HostName"))
print("self_tailscale_ips=%s" % ",".join(s.get("TailscaleIPs") or []))
print("backend_state=%s" % d.get("BackendState"))
PY
while IFS= read -r l; do kv "${l%%=*}" "${l#*=}"; done < "$WORK/ts.res"
kv tailnet_ip "$IP"
resolve_peer "$REL"
gui_lock
FP_A=$(gen_identity "$WORK/a"); FP_B=$(gen_identity "$WORK/b")
[ -n "$FP_A" ] && [ -n "$FP_B" ] || die 2 "fingerprint tak terbaca"
start_peer a "$WORK/a" "" --trust "$FP_B"
PORT_A=$P_PORT
start_peer b "$WORK/b" "" --pair-with "$IP:$PORT_A" --trust "$FP_A"
kv peer_a_port "$PORT_A"
OK=1
wait_grep "$WORK/a.out" "paired $FP_B" 30 || OK=0
wait_grep "$WORK/b.out" "paired $FP_A" 30 || OK=0
kv paired_a "$(grep -c "paired $FP_B" "$WORK/a.out" || true)"
kv paired_b "$(grep -c "paired $FP_A" "$WORK/b.out" || true)"
kv traffic_via_tailnet "tidak (Mac yang sama: dirutekan lokal, bukan lewat WireGuard/DERP)"
[ $OK = 1 ] || err "pairing gagal: a=$(cat "$WORK/a.err") b=$(cat "$WORK/b.err")"
kv result "$([ $OK = 1 ] && echo lulus || echo gagal)"
[ $OK = 1 ]
