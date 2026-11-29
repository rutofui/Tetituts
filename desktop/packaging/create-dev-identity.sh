#!/bin/bash
# Membuat identitas code signing self-signed lokal ("Tetituts Local Dev") supaya
# izin TCC macOS bertahan antar-build. Dijalankan PENGGUNA di terminal (langkah H-1a).
[ -n "${BASH_VERSION:-}" ] || exec /bin/bash "$0" "$@"
set -euo pipefail

DEFAULT_CN="Tetituts Local Dev"
OPENSSL=/usr/bin/openssl

usage() {
  cat <<USAGE
Usage: create-dev-identity.sh [--name <CN>] [--keychain <path>] [--no-trust] [--check] [--dry-run]

  --name <CN>        Nama identitas / Common Name (bawaan: "$DEFAULT_CN")
  --keychain <path>  Keychain sasaran (bawaan: login keychain pengguna). Direktorinya harus ada
                     dan MILIK Anda (begitu pula berkasnya bila sudah ada), diperiksa setelah
                     symlink diurai, apa pun ejaan path-nya; selain itu ditolak (keluar 2;
                     dengan --check keluar 1). Lokasi sistem (/Library, /System, /Network,
                     /private/var/db, tanpa peduli huruf besar/kecil) selalu ditolak.
  --no-trust         Lewati langkah add-trusted-cert (hanya untuk uji)
  --check            Hanya periksa; keluar 0 bila identitas ada dan valid, 1 bila tidak
                     (termasuk --keychain yang tidak ada atau ditolak); 2 hanya untuk argumen
                     yang salah (opsi tak dikenal, --name tidak sah)
  --dry-run          Cetak rencana tanpa mengubah apa pun
  -h, --help         Tampilkan bantuan

Skrip ini tidak pernah mengubah search list atau default keychain, dan tidak
menyentuh keychain sistem maupun trust domain admin. Menjalankan ulang pada
identitas yang sudah ada selalu mengulang langkah akses codesign (partition
list), sehingga password keychain diminta lagi.
USAGE
}
die_usage() { echo "create-dev-identity.sh: $1" >&2; usage >&2; exit 2; }
# Masalah path --keychain: keluar 2, kecuali --check (kontrak 0/1) yang keluar 1.
die_kc() {
  if [[ $check -eq 1 ]]; then echo "create-dev-identity.sh: $1" >&2; exit 1; fi
  die_usage "$1"
}

cn="$DEFAULT_CN"; keychain=""; no_trust=0; check=0; dry=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --name) [[ $# -ge 2 ]] || die_usage "--name butuh nilai"; cn=$2; shift 2 ;;
    --keychain) [[ $# -ge 2 ]] || die_usage "--keychain butuh nilai"; keychain=$2; shift 2 ;;
    --no-trust) no_trust=1; shift ;;
    --check) check=1; shift ;;
    --dry-run) dry=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die_usage "argumen tidak dikenal: $1" ;;
  esac
done
[[ -n "$cn" && "$cn" =~ ^[A-Za-z0-9][A-Za-z0-9\ ._-]*$ ]] || die_usage "--name hanya boleh huruf, angka, spasi, titik, garis bawah, minus"
[[ $# -eq 0 ]] || die_usage "argumen berlebih"

login_kc="$HOME/Library/Keychains/login.keychain-db"
kc_label="login keychain"
if [[ -n "$keychain" ]]; then
  kc_label="keychain khusus"
  # Urai path (direktori + symlink berkas) lalu tolak lokasi sistem, sebelum apa pun dijalankan.
  kc_dir=$(dirname -- "$keychain"); kc_base=$(basename -- "$keychain")
  kc_dir=$(cd "$kc_dir" 2>/dev/null && pwd -P) || die_kc "--keychain: direktori tidak ada: $(dirname -- "$keychain")"
  keychain="$kc_dir/$kc_base"
  kc_hops=0
  while [[ -L "$keychain" && $kc_hops -lt 10 ]]; do
    kc_link=$(readlink "$keychain")
    [[ "$kc_link" == /* ]] || kc_link="$(dirname -- "$keychain")/$kc_link"
    kc_dir=$(cd "$(dirname -- "$kc_link")" 2>/dev/null && pwd -P) || die_kc "--keychain: symlink menunjuk ke direktori yang tidak ada"
    keychain="$kc_dir/$(basename -- "$kc_link")"
    kc_hops=$((kc_hops+1))
  done
  [[ ! -L "$keychain" ]] || die_kc "--keychain: rantai symlink terlalu panjang: $keychain"
  # Denylist (pesan jelas): dibandingkan dalam huruf kecil dan dengan // diringkas, karena APFS
  # tidak peka huruf besar/kecil dan pwd -P mempertahankan awalan //.
  kc_norm=$(printf '%s' "$keychain" | /usr/bin/tr -s '/' | /usr/bin/tr 'A-Z' 'a-z')
  case "$kc_norm" in
    /library/*|/system/*|/network/*|/private/var/db/*)
      die_kc "--keychain menunjuk ke lokasi sistem ($keychain); ditolak. Pakai keychain di direktori milik Anda." ;;
  esac
  # Penjaga utama, tidak bergantung ejaan path (mis. /Volumes/<disk>/Library/...): direktori dan
  # berkas (bila ada) harus milik pengguna yang menjalankan skrip.
  [[ -O "$kc_dir" ]] || die_kc "--keychain: direktori bukan milik Anda ($kc_dir); ditolak. Pakai keychain di direktori milik Anda."
  [[ ! -e "$keychain" || -O "$keychain" ]] || die_kc "--keychain: berkas bukan milik Anda ($keychain); ditolak."
else
  keychain=$login_kc
fi

if [[ $dry -eq 1 ]]; then
  cat <<PLAN
[dry-run] Tidak ada perubahan yang dilakukan.
  Keychain sasaran : $keychain ($kc_label)
  Nama identitas   : $cn
Langkah yang AKAN dijalankan:
  1. Periksa apakah identitas "$cn" sudah ada (security find-certificate / find-identity); bila sudah ada, langkah 2-4 dilewati.
  2. $OPENSSL req -x509 -newkey rsa:2048 (10 tahun; keyUsage digitalSignature, extendedKeyUsage codeSigning, CA:FALSE) di direktori sementara mode 700.
  3. $OPENSSL pkcs12 -export dengan passphrase acak sementara.
  4. security import <p12> -k "$keychain" -T /usr/bin/codesign
  5. security set-key-partition-list -S apple-tool:,apple:,codesign: -s -l "$cn" "$keychain"   (hanya kunci berlabel persis "$cn"; kunci lain tidak diubah; password keychain diminta di terminal; gagal = fatal)
     Bila identitas sudah ada, langkah 2-4 dilewati tetapi langkah 5 SELALU dijalankan ulang (password diminta lagi).
PLAN
  if [[ $no_trust -eq 1 ]]; then
    echo "  6. (--no-trust) langkah add-trusted-cert DILEWATI."
  else
    echo "  6. security add-trusted-cert -r trustRoot -p codeSign -k \"$keychain\" <sertifikat>   (dialog otorisasi macOS; domain pengguna, tanpa -d)"
  fi
  echo "  7. Verifikasi: tanda tangani salinan /usr/bin/true dan jalankan codesign --verify."
  exit 0
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/tetituts-identity.XXXXXX")
chmod 700 "$tmp"
trap 'rm -rf "$tmp"' EXIT

[[ -f "$keychain" ]] || { [[ $check -eq 1 ]] && exit 1; echo "Keychain tidak ditemukan: $keychain" >&2; exit 1; }

# Mengisi $tmp/exact/cert-N.pem dengan sertifikat yang CN-nya PERSIS sama; cetak jumlahnya.
find_exact() {
  local d="$tmp/exact" f n=0 subj_cn
  rm -rf "$d"; mkdir -p "$d/all"
  /usr/bin/security find-certificate -a -c "$cn" -p "$keychain" > "$d/bundle.pem" 2>/dev/null || true
  /usr/bin/awk -v dir="$d/all" '/-----BEGIN CERTIFICATE-----/{i++; f=sprintf("%s/c%d.pem",dir,i)} f{print > f} /-----END CERTIFICATE-----/{f=""}' "$d/bundle.pem"
  shopt -s nullglob
  for f in "$d"/all/c*.pem; do
    subj_cn=$($OPENSSL x509 -in "$f" -noout -subject -nameopt multiline 2>/dev/null | /usr/bin/sed -n 's/^ *commonName *= //p')
    if [[ "$subj_cn" == "$cn" ]]; then n=$((n+1)); cp "$f" "$d/cert-$n.pem"; fi
  done
  shopt -u nullglob
  echo "$n"
}
sha1_of() { $OPENSSL x509 -in "$1" -noout -fingerprint -sha1 | /usr/bin/sed 's/.*=//; s/://g' | /usr/bin/tr 'a-f' 'A-F'; }
# has_identity <sha1> [valid]: identitas code signing (dengan kunci privat) di keychain itu
has_identity() {
  local out
  if [[ "${2:-}" == valid ]]; then
    out=$(/usr/bin/security find-identity -v -p codesigning "$keychain" 2>/dev/null </dev/null || true)
  else
    out=$(/usr/bin/security find-identity -p codesigning "$keychain" 2>/dev/null </dev/null || true)
  fi
  grep -q "^ *[0-9]*) $1 " <<<"$out"
}

# Jumlah kunci berlabel PERSIS $cn (pencocokan string tetap, baris penuh; titik bukan wildcard).
count_keys() {
  /usr/bin/security dump-keychain "$keychain" 2>/dev/null </dev/null | grep -cxF "    0x00000001 <blob>=\"$cn\"" || true
}

# Langkah akses codesign: partition list HANYA untuk kunci berlabel persis $cn. Gagal = fatal.
set_partition_list() {
  local nk pl_args pl_out pl_n pl_rc=0
  nk=$(count_keys)
  if [[ "$nk" -ne 1 ]]; then
    echo "Ditemukan $nk kunci berlabel \"$cn\" di $keychain (diharapkan tepat 1, milik sertifikatnya); partition list tidak diatur supaya kunci lain tidak ikut berubah. Bersihkan kunci duplikat/yatim di Keychain Access lalu jalankan ulang." >&2
    exit 1
  fi
  pl_args=(-S apple-tool:,apple:,codesign: -s -l "$cn")
  if [[ -n "${TETITUTS_KEYCHAIN_PASSWORD:-}" ]]; then
    pl_args+=(-k "$TETITUTS_KEYCHAIN_PASSWORD")
  else
    echo "Masukkan password keychain bila diminta (untuk set-key-partition-list)."
  fi
  pl_out=$(/usr/bin/security set-key-partition-list "${pl_args[@]}" "$keychain") || pl_rc=$?   # stderr tetap terlihat (prompt password)
  pl_n=$(grep -c '^class: 0x00000010' <<<"$pl_out" || true)
  echo "set-key-partition-list: kunci terkena = $pl_n (diharapkan 1, hanya kunci \"$cn\"), rc=$pl_rc"
  if [[ "$pl_rc" -ne 0 || "$pl_n" -ne 1 ]]; then
    echo "GAGAL: identitas sudah diimpor tetapi akses codesign (partition list) belum diatur; jalankan ulang skrip ini (password akan diminta lagi)." >&2
    exit 1
  fi
}

count=$(find_exact)
if [[ "$count" -gt 1 ]]; then
  [[ $check -eq 1 ]] && exit 1
  {
    echo "Ditemukan $count sertifikat dengan CN \"$cn\" di $keychain (ambigu)."
    echo "Bersihkan dulu: buka Keychain Access, hapus sertifikat/kunci duplikat bernama \"$cn\" sampai tersisa satu (atau nol), lalu jalankan ulang."
  } >&2
  exit 1
fi

existing_sha=""
if [[ "$count" -eq 1 ]]; then existing_sha=$(sha1_of "$tmp/exact/cert-1.pem"); fi

if [[ $check -eq 1 ]]; then
  [[ -n "$existing_sha" ]] || exit 1
  if [[ $no_trust -eq 1 ]]; then has_identity "$existing_sha" && exit 0 || exit 1; fi
  has_identity "$existing_sha" valid && exit 0 || exit 1
fi

explain() { # explain [sudah-dipercaya]: tanpa menyebut dialog trust bila trust tidak akan diubah
  local trust_step=1
  [[ $no_trust -eq 0 && "${1:-}" != sudah-dipercaya ]] || trust_step=0
  echo
  echo "== Yang akan Anda lihat =="
  echo " 1. Prompt di terminal: \"password to unlock keychain\" (password login Mac Anda), dari"
  echo "    \`security set-key-partition-list\`; password tidak disimpan ke berkas."
  echo "    (Muncul juga saat skrip dijalankan ulang pada identitas yang sudah ada.)"
  if [[ $trust_step -eq 1 ]]; then
    echo " 2. Dialog otorisasi macOS untuk mengubah trust sertifikat: masukkan password/Touch ID Anda."
    echo "    Trust hanya untuk code signing, domain pengguna."
  fi
  echo " 3. Bila saat penandatanganan muncul dialog \"codesign ingin mengakses kunci ...\": pilih \"Always Allow\"."
}

verify_sign() { # verify_sign <sha1>: tanda tangani dengan hash SHA-1 sertifikat, bukan nama
  local c="$tmp/true-copy" req
  cp /usr/bin/true "$c"
  /usr/bin/codesign --force --sign "$1" --keychain "$keychain" "$c" >/dev/null 2>&1 \
    || { echo "Verifikasi gagal: codesign tidak bisa menandatangani dengan \"$cn\"." >&2; return 1; }
  /usr/bin/codesign --verify --strict "$c" >/dev/null 2>&1 \
    || { echo "Verifikasi gagal: codesign --verify menolak hasil tanda tangan." >&2; return 1; }
  req=$(/usr/bin/codesign -d -r- "$c" 2>&1 || true)
  if [[ "$req" == *cdhash* ]]; then
    echo "Verifikasi gagal: designated requirement memuat cdhash (identitas tidak dikenali sebagai sertifikat penandatangan)." >&2
    return 1
  fi
  echo "Verifikasi OK: salinan /usr/bin/true tertandatangani dengan \"$cn\" ($1)."
}

do_trust() {
  echo "Menambahkan trust code signing (domain pengguna) untuk \"$cn\"..."
  /usr/bin/security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$1"
}

if [[ -n "$existing_sha" ]]; then
  has_identity "$existing_sha" || { echo "Sertifikat \"$cn\" ada tetapi bukan identitas code signing (kunci privat tidak ada) di $keychain. Hapus lalu jalankan ulang." >&2; exit 1; }
  if has_identity "$existing_sha" valid; then explain sudah-dipercaya; else explain; fi
  echo "Identitas \"$cn\" sudah ada (SHA-1: $existing_sha); mengulang langkah akses codesign ..."
  set_partition_list
  if ! has_identity "$existing_sha" valid && [[ $no_trust -eq 0 ]]; then
    do_trust "$tmp/exact/cert-1.pem"
    has_identity "$existing_sha" valid || { echo "Identitas masih belum valid setelah trust." >&2; exit 1; }
  fi
  verify_sign "$existing_sha"
  echo "Identitas \"$cn\" siap. SHA-1: $existing_sha"; exit 0
fi

# --- buat baru ---
stray=$(count_keys)
if [[ "$stray" -ne 0 ]]; then
  echo "Sudah ada $stray kunci berlabel \"$cn\" di $keychain tanpa sertifikat pasangannya. Hapus kunci itu di Keychain Access lalu jalankan ulang (agar filter partition list tidak mengenai kunci lain)." >&2
  exit 1
fi
cat > "$tmp/openssl.cnf" <<CNF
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
subjectKeyIdentifier = hash
CNF
$OPENSSL req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$tmp/openssl.cnf" -extensions v3 \
  -keyout "$tmp/key.pem" -out "$tmp/cert.pem" 2>/dev/null
p12pass=$($OPENSSL rand -hex 16)
P12PASS=$p12pass $OPENSSL pkcs12 -export -inkey "$tmp/key.pem" -in "$tmp/cert.pem" -name "$cn" \
  -passout env:P12PASS -out "$tmp/id.p12"
new_sha=$(sha1_of "$tmp/cert.pem")

explain
echo
echo "Mengimpor identitas ke $keychain ..."
# Catatan: -P terlihat di `ps` selama sepersekian detik; passphrase acak sekali pakai untuk p12 sementara.
/usr/bin/security import "$tmp/id.p12" -k "$keychain" -P "$p12pass" -T /usr/bin/codesign >/dev/null
rm -f "$tmp/key.pem" "$tmp/id.p12"

set_partition_list

has_identity "$new_sha" || { echo "Impor gagal: identitas tidak muncul di $keychain." >&2; exit 1; }
if [[ $no_trust -eq 1 ]]; then
  echo "(--no-trust) langkah trust dilewati."
else
  do_trust "$tmp/cert.pem"
  has_identity "$new_sha" valid || { echo "Identitas belum valid setelah trust." >&2; exit 1; }
fi
verify_sign "$new_sha"
echo "Identitas \"$cn\" dibuat. SHA-1: $new_sha"
