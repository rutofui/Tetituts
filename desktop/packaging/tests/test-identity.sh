#!/bin/bash
# Uji create-dev-identity.sh. Semua operasi keychain memakai keychain sekali-pakai di mktemp.
# Tidak pernah memanggil add-trusted-cert (selalu --no-trust).
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/../create-dev-identity.sh"
SEC=/usr/bin/security
login_kc="$HOME/Library/Keychains/login.keychain-db"

work=$(mktemp -d "${TMPDIR:-/tmp}/ws03-identity-test.XXXXXX")
kc="$work/test.keychain-db"; kc2="$work/pw.keychain-db"; kc3="$work/dot.keychain-db"
export TETITUTS_KEYCHAIN_PASSWORD="pw-$$-$RANDOM"
cn="Tetituts WS03 Test $$"

snap_list() { $SEC list-keychains -d user </dev/null 2>&1; }
snap_default() { $SEC default-keychain -d user </dev/null 2>&1; }
snap_login() { $SEC find-certificate -a -c "Tetituts" "$login_kc" </dev/null 2>&1 | /usr/bin/shasum; }
snap_trust() { $SEC dump-trust-settings </dev/null 2>&1 | /usr/bin/shasum; }

orig_list=$(snap_list); orig_default=$(snap_default)
orig_login=$(snap_login); orig_trust=$(snap_trust)
orig_list_args=()
while IFS= read -r l; do l=${l#*\"}; l=${l%\"*}; [[ -n "$l" ]] && orig_list_args+=("$l"); done <<<"$orig_list"
orig_default_path=${orig_default#*\"}; orig_default_path=${orig_default_path%\"*}

pass=0; fail=0; skip=0
P() { echo "PASS: $1"; pass=$((pass+1)); }
F() { echo "FAIL: $1"; fail=$((fail+1)); }
S() { echo "SKIP: $1"; skip=$((skip+1)); }
expect_rc() { # nama rc_diharapkan rc_nyata
  if [[ "$3" == "$2" ]]; then P "$1 (rc=$3)"; else F "$1 (rc=$3, diharapkan $2)"; fi
}

# Keychain uji tidak pernah tinggal di search list (dipulihkan segera setelah create-keychain),
# jadi pembersihan cukup menghapus keychain dan direktori kerja.
restore() {
  for k in "$kc" "$kc2" "$kc3"; do $SEC delete-keychain "$k" </dev/null >/dev/null 2>&1 || true; done
  rm -rf "$work"
}
trap restore EXIT

count_cn() { # count_cn [cn] [keychain]: jumlah sertifikat dengan subject CN PERSIS sama
  local want="${1:-$cn}" k="${2:-$kc}" n=0 f s
  $SEC find-certificate -a -c "$want" -p "$k" </dev/null 2>/dev/null > "$work/c.pem"
  rm -rf "$work/split"; mkdir "$work/split"
  /usr/bin/awk -v dir="$work/split" '/-----BEGIN CERTIFICATE-----/{i++; f=sprintf("%s/c%d.pem",dir,i)} f{print > f} /-----END CERTIFICATE-----/{f=""}' "$work/c.pem"
  for f in "$work"/split/c*.pem; do
    [[ -e "$f" ]] || continue
    s=$(/usr/bin/openssl x509 -in "$f" -noout -subject -nameopt multiline 2>/dev/null | /usr/bin/sed -n 's/^ *commonName *= //p')
    [[ "$s" == "$want" ]] && n=$((n+1))
  done
  echo "$n"
}
# import_ident <cn> <keychain>: sertifikat+kunci self-signed berlabel <cn> (tanpa partition list)
import_ident() {
  local c="$1" k="$2" b="$work/i-$RANDOM"
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=$c" -keyout "$b.key" -out "$b.crt" 2>/dev/null
  P12PASS=x /usr/bin/openssl pkcs12 -export -inkey "$b.key" -in "$b.crt" -name "$c" -passout env:P12PASS -out "$b.p12"
  $SEC import "$b.p12" -k "$k" -P x -T /usr/bin/codesign </dev/null >/dev/null 2>&1
}
# new_kc <path>: keychain uji; search list langsung dipulihkan ke snapshot awal
new_kc() {
  $SEC create-keychain -p "$TETITUTS_KEYCHAIN_PASSWORD" "$1" </dev/null || return 1
  [[ ${#orig_list_args[@]} -gt 0 ]] && $SEC list-keychains -d user -s "${orig_list_args[@]}" </dev/null >/dev/null 2>&1
  $SEC unlock-keychain -p "$TETITUTS_KEYCHAIN_PASSWORD" "$1" </dev/null
}

new_kc "$kc" || { echo "FAIL: create-keychain"; exit 1; }
post_create_list=$(snap_list); post_create_default=$(snap_default)
[[ "$post_create_list" == "$orig_list" ]] && P "C4 search list sama dengan awal sebelum skrip dipanggil (keychain uji tidak ada di search list)" || F "C4 search list berbeda dari awal setelah new_kc"

# 1
"$script" --check --no-trust --name "$cn" --keychain "$kc" </dev/null >/dev/null 2>&1; expect_rc "1 --check keychain kosong" 1 $?
"$script" --check --name "$cn" --keychain "$kc" </dev/null >/dev/null 2>&1; expect_rc "1b --check (trust) keychain kosong" 1 $?

# 2
out=$("$script" --dry-run </dev/null 2>&1); rc=$?
expect_rc "2 --dry-run tanpa --keychain" 0 $rc
[[ "$out" == *login.keychain-db* && "$out" == *add-trusted-cert* ]] && P "2 dry-run menyebut login keychain dan add-trusted-cert" || F "2 dry-run isi keluaran"
[[ "$(snap_login)" == "$orig_login" ]] && P "2 login keychain tidak berubah" || F "2 login keychain berubah"
[[ "$(snap_trust)" == "$orig_trust" ]] && P "2 trust settings tidak berubah" || F "2 trust settings berubah"
out=$("$script" --dry-run --no-trust --name "$cn" --keychain "$kc" </dev/null 2>&1); rc=$?
[[ $rc -eq 0 && $(count_cn) -eq 0 ]] && P "2b dry-run dengan --keychain tidak membuat apa pun" || F "2b dry-run mengubah keychain"


# 0: kunci LAIN (CN berbeda) dengan partition list ber-filter yang diketahui (apple-tool: saja),
# plus kunci berlabel MIRIP (superstring dan beda huruf besar/kecil) untuk membuktikan pencocokan persis.
other_cn="Tetituts WS03 Other $$"
import_ident "$other_cn" "$kc"
$SEC set-key-partition-list -S apple-tool: -s -l "$other_cn" -k "$TETITUTS_KEYCHAIN_PASSWORD" "$kc" </dev/null >/dev/null 2>&1
lower_cn=$(echo "$cn" | /usr/bin/tr 'A-Z' 'a-z')
for sim in "$cn Old" "Old $cn" "$lower_cn"; do import_ident "$sim" "$kc"; done
[[ "$(count_cn "$other_cn")" -eq 1 && "$(count_cn "$cn Old")" -eq 1 && "$(count_cn "Old $cn")" -eq 1 && "$(count_cn "$lower_cn")" -eq 1 ]] \
  && P "0 persiapan: kunci lain dan 3 kunci berlabel mirip terimpor" || F "0 persiapan: impor kunci lain/mirip gagal"

# 3
"$script" --keychain "$kc" --no-trust --name "$cn" </dev/null >"$work/out3.txt" 2>&1; expect_rc "3 buat identitas --no-trust" 0 $?
[[ "$(count_cn)" -eq 1 ]] && P "3 satu sertifikat CN uji" || F "3 jumlah sertifikat = $(count_cn)"
sha3=$(sed -n 's/.*SHA-1: //p' "$work/out3.txt" | tail -1)
[[ -n "$sha3" ]] && echo "  (verify_sign di skrip: $(grep -c 'Verifikasi OK' "$work/out3.txt") baris OK)"

# 3b: kunci lain tidak tersentuh, kunci baru terdaftar, filter mengenai tepat satu kunci
grep -q "kunci terkena = 1" "$work/out3.txt" && P "3b set-key-partition-list mengenai tepat 1 kunci" || F "3b jumlah kunci terkena bukan 1: $(grep 'kunci terkena' "$work/out3.txt")"
# (Asersi "rekaman dump kunci lain identik" dihapus: set-key-partition-list tidak mengubah dump-keychain,
#  jadi tidak membuktikan apa pun. Pembuktian pencocokan persis = "kunci terkena = 1" di atas, dengan 4 kunci lain/mirip hadir.)
$SEC dump-keychain -a "$kc" </dev/null 2>/dev/null | grep -qF '/usr/bin/codesign (OK)' && P "3b ACL keychain memuat /usr/bin/codesign" || F "3b ACL tanpa codesign"
S "3b partition list (apple-tool:/codesign:) tidak dapat dibaca langsung di keychain uji: dump-keychain/SecACL tidak menampilkannya dan set-key-partition-list tidak mengubah berkas keychain uji"

# 4
"$script" --keychain "$kc" --no-trust --name "$cn" </dev/null >"$work/out4.txt" 2>&1; expect_rc "4 jalankan ulang (idempoten)" 0 $?
[[ "$(count_cn)" -eq 1 ]] && P "4 jumlah sertifikat tetap 1" || F "4 jumlah sertifikat = $(count_cn)"
[[ "$(sed -n 's/.*SHA-1: //p' "$work/out4.txt" | tail -1)" == "$sha3" ]] && P "4 SHA-1 sama" || F "4 SHA-1 berbeda"

# C-1: kegagalan partition list fatal; jalankan ulang memperbaiki; idempoten
cn2="Tetituts WS03 Pw $$"
new_kc "$kc2" || { echo "FAIL: create kc2"; exit 1; }
TETITUTS_KEYCHAIN_PASSWORD=salah "$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >"$work/o1a.txt" 2>"$work/e1a.txt"; rc=$?
[[ $rc -ne 0 ]] && P "C1a password salah -> rc!=0 (rc=$rc)" || F "C1a password salah tetap rc=0"
grep -q "GAGAL.*partition list.*jalankan ulang" "$work/e1a.txt" && P "C1a pesan galat jelas di stderr" || F "C1a pesan galat tidak ada: $(cat "$work/e1a.txt")"
[[ "$(count_cn "$cn2" "$kc2")" -eq 1 ]] && P "C1a sertifikat sudah terimpor (keadaan 'diimpor tetapi akses belum diatur')" || F "C1a jumlah sertifikat != 1"
"$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >"$work/o1b.txt" 2>&1; rc=$?
expect_rc "C1b jalankan ulang password benar" 0 $rc
grep -q "kunci terkena = 1" "$work/o1b.txt" && P "C1b memuat 'kunci terkena = 1'" || F "C1b tanpa 'kunci terkena = 1': $(cat "$work/o1b.txt")"
sha1b=$(sed -n 's/.*SHA-1: //p' "$work/o1b.txt" | tail -1)
"$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >"$work/o1c.txt" 2>&1; rc=$?
expect_rc "C1c jalankan ulang lagi" 0 $rc
[[ -n "$sha1b" && "$(sed -n 's/.*SHA-1: //p' "$work/o1c.txt" | tail -1)" == "$sha1b" && "$(count_cn "$cn2" "$kc2")" -eq 1 ]] && P "C1c idempoten (SHA-1 sama, satu sertifikat)" || F "C1c tidak idempoten"
grep -q "kunci terkena = 1" "$work/o1c.txt" && P "C1c jalur ulang selalu menjalankan partition list" || F "C1c partition list tidak dijalankan di jalur ulang"
TETITUTS_KEYCHAIN_PASSWORD=salah "$script" --keychain "$kc2" --no-trust --name "$cn2" </dev/null >/dev/null 2>&1; rc=$?
[[ $rc -ne 0 ]] && P "C1d jalur 'sudah ada' + password salah juga fatal (rc=$rc)" || F "C1d jalur ulang menelan kegagalan"
TETITUTS_KEYCHAIN_PASSWORD=salah "$script" --check --keychain "$kc2" --no-trust --name "$cn2" </dev/null >/dev/null 2>&1; expect_rc "C1e --check baca-saja (tidak memanggil partition list)" 0 $?

# C-7b: titik pada CN bukan wildcard
new_kc "$kc3" || { echo "FAIL: create kc3"; exit 1; }
import_ident "AbxDev $$" "$kc3"
"$script" --keychain "$kc3" --no-trust --name "Ab.Dev $$" </dev/null >"$work/o7b.txt" 2>&1; expect_rc "C7b CN 'Ab.Dev' dibuat walau ada kunci 'AbxDev'" 0 $?
grep -q "kunci terkena = 1" "$work/o7b.txt" && P "C7b 'Ab.Dev' tidak mengenai 'AbxDev' (kunci terkena = 1)" || F "C7b $(grep 'kunci\|Sudah' "$work/o7b.txt")"

# C-2: keychain sistem ditolak (rc 2), termasuk lewat symlink; --dry-run pun ditolak
for bad in /Library/Keychains/System.keychain /System/Library/Keychains/SystemRootCertificates.keychain /Network/x.keychain; do
  out=$("$script" --dry-run --keychain "$bad" </dev/null 2>&1); rc=$?
  expect_rc "C2 --dry-run --keychain $bad" 2 $rc
done
out=$("$script" --dry-run --keychain /Library/Keychains/System.keychain </dev/null 2>&1)
[[ "$out" == *"lokasi sistem"* ]] && P "C2 pesan penolakan lokasi sistem" || F "C2 pesan tidak ada: $out"
ln -s /Library/Keychains "$work/lnk"
"$script" --dry-run --keychain "$work/lnk/x.keychain-db" </dev/null >/dev/null 2>&1; expect_rc "C2 symlink direktori ke /Library/Keychains" 2 $?
ln -s /Library/Keychains/System.keychain "$work/sys.kc"
"$script" --dry-run --keychain "$work/sys.kc" </dev/null >/dev/null 2>&1; expect_rc "C2 symlink berkas ke System.keychain" 2 $?
"$script" --dry-run --keychain "$work/nodir/x.keychain-db" </dev/null >/dev/null 2>&1; expect_rc "C2 direktori tak ada" 2 $?
"$script" --dry-run --keychain "$kc" </dev/null >/dev/null 2>&1; expect_rc "C2 keychain uji sah tetap diterima" 0 $?
# C-2': ejaan lain ke System.keychain yang sama (APFS tidak peka huruf, awalan //, volume) -> rc 2
for bad in /library/keychains/System.keychain //Library/Keychains/System.keychain; do
  "$script" --dry-run --keychain "$bad" </dev/null >/dev/null 2>&1; expect_rc "C2' --dry-run --keychain $bad" 2 $?
done
vol_kc="/Volumes/Macintosh HD/Library/Keychains/System.keychain"
if [[ -e "$vol_kc" ]]; then
  out=$("$script" --dry-run --keychain "$vol_kc" </dev/null 2>&1); rc=$?
  expect_rc "C2' --dry-run --keychain $vol_kc" 2 $rc
  [[ "$out" == *"ditolak"* ]] && P "C2' pesan penolakan untuk path volume" || F "C2' pesan penolakan tidak ada: $out"
else
  S "C2' $vol_kc tidak ada di mesin ini"
fi
# Penjaga kepemilikan juga menutup lokasi yang tidak ada di denylist (direktori milik root)
out=$("$script" --dry-run --keychain /usr/share/x.keychain-db </dev/null 2>&1); rc=$?
expect_rc "C2' direktori milik root (/usr/share) ditolak" 2 $rc
[[ "$out" == *"bukan milik Anda"* ]] && P "C2' pesan penolakan kepemilikan" || F "C2' pesan kepemilikan tidak ada: $out"
"$script" --dry-run --keychain /private/tmp/x.keychain-db </dev/null >/dev/null 2>&1; expect_rc "C2' /private/tmp (milik root) ditolak" 2 $?
# N-2: --check mengikuti kontrak 0/1 untuk masalah path --keychain
"$script" --check --keychain "$work/nodir/x.keychain-db" </dev/null >/dev/null 2>&1; expect_rc "N-2 --check direktori tak ada" 1 $?
"$script" --check --keychain //Library/Keychains/System.keychain </dev/null >/dev/null 2>&1; expect_rc "N-2 --check keychain sistem" 1 $?
"$script" --check --bogus </dev/null >/dev/null 2>&1; expect_rc "N-2 --check opsi tak dikenal tetap 2" 2 $?
# N-1: teks dry-run tidak lagi menyebut "valid, selesai"
out=$("$script" --dry-run --keychain "$kc" </dev/null 2>&1)
[[ "$out" != *"valid, selesai"* && "$out" == *"langkah 2-4 dilewati"* ]] && P "N-1 teks dry-run langkah 1 konsisten" || F "N-1 teks dry-run: $out"

# 5
"$script" --check --no-trust --keychain "$kc" --name "$cn" </dev/null >/dev/null 2>&1; expect_rc "5 --check --no-trust" 0 $?
"$script" --check --keychain "$kc" --name "$cn" </dev/null >/dev/null 2>&1; rc5b=$?
echo "  (info: --check tanpa --no-trust pada identitas tak dipercaya -> rc=$rc5b; diharapkan 1)"
[[ $rc5b -eq 1 ]] && P "5b --check tanpa --no-trust menolak identitas tak dipercaya" || F "5b rc=$rc5b"

# 6
cp /usr/bin/true "$work/true-copy"
cs_err=$(/usr/bin/codesign --force --keychain "$kc" -s "$sha3" "$work/true-copy" 2>&1 </dev/null); rc=$?
if [[ $rc -ne 0 ]]; then
  S "6 codesign menolak identitas tak dipercaya: $cs_err"
else
  req=$(/usr/bin/codesign -d -r- "$work/true-copy" 2>&1)
  if [[ "$req" == *cdhash* ]]; then F "6 requirement memuat cdhash: $req"; else P "6 codesign dengan identitas tak dipercaya, requirement tanpa cdhash"; fi
  echo "  requirement: $(echo "$req" | grep designated)"
fi

# 7: sertifikat kedua dengan CN sama
cat > "$work/dup.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = v3
[dn]
CN = $cn
[v3]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 30 -config "$work/dup.cnf" -keyout "$work/dup.key" -out "$work/dup.crt" 2>/dev/null
P12PASS=dup /usr/bin/openssl pkcs12 -export -inkey "$work/dup.key" -in "$work/dup.crt" -name "$cn" -passout env:P12PASS -out "$work/dup.p12"
$SEC import "$work/dup.p12" -k "$kc" -P dup -T /usr/bin/codesign </dev/null >/dev/null 2>&1
if [[ "$(count_cn)" -eq 2 ]]; then
  "$script" --keychain "$kc" --no-trust --name "$cn" </dev/null >"$work/out7.txt" 2>&1; expect_rc "7 CN duplikat ditolak" 1 $?
  grep -q "Bersihkan" "$work/out7.txt" && P "7 pesan pembersihan ada" || F "7 pesan pembersihan tidak ada"
  "$script" --check --no-trust --keychain "$kc" --name "$cn" </dev/null >/dev/null 2>&1; expect_rc "7b --check CN duplikat" 1 $?
else
  F "7 persiapan: impor sertifikat kedua gagal (jumlah=$(count_cn))"
fi

# 8
"$script" --bogus </dev/null >/dev/null 2>&1; expect_rc "8 argumen salah" 2 $?
"$script" --name >/dev/null 2>&1 </dev/null; expect_rc "8 --name tanpa nilai" 2 $?
"$script" --name 'a/b' --dry-run </dev/null >/dev/null 2>&1; expect_rc "8 CN tak valid" 2 $?
"$script" --help </dev/null >/dev/null 2>&1; expect_rc "8 --help" 0 $?
sh "$script" --help </dev/null >/dev/null 2>&1; expect_rc "8 sh --help (re-exec bash)" 0 $?

# 9 (sebelum restore): skrip tidak boleh mengubah search list/default sejak keychain uji dibuat
[[ "$(snap_list)" == "$post_create_list" && "$(snap_list)" == "$orig_list" ]] && P "9 search list tetap sama dengan awal sepanjang uji (C4)" || F "9 search list berubah"
[[ "$(snap_default)" == "$post_create_default" ]] && P "9 default keychain tidak diubah skrip" || F "9 default keychain berubah oleh skrip"
[[ "$(snap_login)" == "$orig_login" ]] && P "9 login keychain tidak berubah" || F "9 login keychain berubah"
[[ "$(snap_trust)" == "$orig_trust" ]] && P "9 trust settings tidak berubah" || F "9 trust settings berubah"

# pembersihan eksplisit lalu bandingkan dengan keadaan awal
trap - EXIT; restore
[[ "$(snap_list)" == "$orig_list" ]] && P "9 search list identik dengan awal setelah pemulihan" || F "9 search list tidak identik setelah pemulihan"
[[ "$(snap_default)" == "$orig_default" ]] && P "9 default keychain identik dengan awal" || F "9 default keychain tidak identik"
[[ ! -e "$kc" ]] && P "keychain uji terhapus" || F "keychain uji masih ada"

echo "Ringkasan: PASS=$pass FAIL=$fail SKIP=$skip"
[[ $fail -eq 0 ]]
