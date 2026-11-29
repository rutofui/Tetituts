//! Bukti "batas sebelum alokasi" (K-2, F-18): decoder menolak prefiks jumlah/panjang
//! palsu SEBELUM memori dipesan. Diukur dengan pengalokasi penghitung per-thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use tetituts::proto::*;

struct Counting;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCATED.try_with(|c| c.set(c.get() + l.size()));
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCATED.try_with(|c| c.set(c.get() + l.size()));
        System.alloc_zeroed(l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let _ = ALLOCATED.try_with(|c| c.set(c.get() + new));
        System.realloc(p, l, new)
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Byte teralokasi (kumulatif) oleh `f` di thread ini.
fn measure<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let before = ALLOCATED.with(|c| c.get());
    let r = f();
    (r, ALLOCATED.with(|c| c.get()) - before)
}

/// Ambang: jauh di bawah prealokasi serde (sampai 1 MiB); cukup untuk objek galat.
const THRESHOLD: usize = 4096;

fn varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// `prefix` (indeks varian + bidang sebelumnya), prefiks jumlah `n`, lalu `pad` byte nol.
fn forged(prefix: &[u8], n: u64, pad: usize) -> Vec<u8> {
    let mut b = prefix.to_vec();
    varint(n, &mut b);
    b.resize(b.len() + pad, 0);
    b
}

fn assert_rejected_cheaply(label: &str, bytes: &[u8]) {
    // pemanasan agar alokasi malas (thread-local, dsb.) tidak terhitung
    let _ = decode(bytes);
    let (r, used) = measure(|| decode(bytes));
    assert!(r.is_err(), "{label}: must be rejected");
    assert!(
        used < THRESHOLD,
        "{label}: allocated {used} bytes (limit {THRESHOLD}) len={} err={:?}",
        bytes.len(),
        r
    );
}

/// Galat yang dihasilkan pemeriksaan batas `proto::bounded` (`de::Error::invalid_length`).
/// postcard 1.2.0 (terkunci di Cargo.lock) memetakan setiap galat serde kustom ke
/// `Error::SerdeDeCustom` dan membuang teksnya ("... at most N"), sehingga yang tersisa
/// hanya teks tampilan varian itu. Byte sisa ("trailing bytes") dan data terpotong
/// ("Hit the end of buffer") menghasilkan teks lain.
const LIMIT_ERR: &str = "decode: Serde Deserialization Error";

/// Seperti `assert_rejected_cheaply`, tetapi galat HARUS berasal dari pemeriksaan batas
/// `proto::bounded`, bukan dari EOF/byte sisa. Pad (nol atau 'a') terdekode sah sebagai
/// elemen/teks, jadi tanpa `bounded` decode berjalan sampai habis lalu ditolak karena byte
/// sisa (dibuktikan oleh kasus kontrol `assert_rejected_by_trailing` tepat di batas), dan
/// asersi ini gagal.
fn assert_rejected_by_limit(label: &str, bytes: &[u8]) {
    assert_rejected_cheaply(label, bytes);
    let err = decode(bytes).unwrap_err().to_string();
    assert_eq!(
        err, LIMIT_ERR,
        "{label}: rejected for the wrong reason (expected length-limit error)"
    );
}

/// Kontrol: jumlah TEPAT di batas dengan pad yang sama lolos pemeriksaan batas dan baru
/// ditolak karena byte sisa. Membuktikan bahwa pad terdekode sah, sehingga pada kasus
/// batas+1 satu-satunya pembeda adalah pemeriksaan `bounded`.
fn assert_rejected_by_trailing(label: &str, bytes: &[u8]) {
    let err = decode(bytes).unwrap_err().to_string();
    assert!(
        err.ends_with("trailing bytes"),
        "{label}: control case should fail only on trailing bytes: {err}"
    );
}

const PAD: usize = 1_000_000; // sisa byte cukup untuk memicu prealokasi serde

#[test]
fn roster_count_just_over_limit_no_alloc() {
    // Roster = varian 3
    assert_rejected_by_limit("roster 65", &forged(&[3], MAX_ROSTER as u64 + 1, PAD));
    assert_rejected_by_limit("roster 1000", &forged(&[3], 1000, PAD));
    assert_rejected_by_trailing("roster 64", &forged(&[3], MAX_ROSTER as u64, PAD));
}

#[test]
fn hello_monitors_over_limit_no_alloc() {
    // Hello: varian 0, version(2), name "" (0), os(0), caps(0), controller(0), lalu monitors
    assert_rejected_by_limit(
        "monitors 33",
        &forged(&[0, 2, 0, 0, 0, 0], MAX_MONITORS as u64 + 1, PAD),
    );
    assert_rejected_by_limit("monitors 20000", &forged(&[0, 2, 0, 0, 0, 0], 20_000, PAD));
    assert_rejected_by_trailing(
        "monitors 32",
        &forged(&[0, 2, 0, 0, 0, 0], MAX_MONITORS as u64, PAD),
    );
}

#[test]
fn identify_labels_over_limit_no_alloc() {
    // Identify = varian 10, secs
    assert_rejected_by_limit("identify 33", &forged(&[10, 1], 33, PAD));
    // Jumlah besar dengan sisa byte >= jumlah terklaim: tanpa batas, serde memprealokasi
    // min(n, 1 MiB / 4 B) elemen (~1 MiB) jauh di atas THRESHOLD, jadi kasus ini gagal
    // bila `bounded::identify_labels` dihapus. (33 saja tak cukup: ~132 B.)
    assert_rejected_by_limit("identify 300000", &forged(&[10, 1], 300_000, PAD));
    assert_rejected_by_limit("identify 20000", &forged(&[10, 1], 20_000, PAD));
    assert_rejected_by_trailing("identify 32", &forged(&[10, 1], 32, PAD));
}

#[test]
fn transfer_offer_collections_over_limit_no_alloc() {
    // TransferOffer = 17: offer(16) origin.id(32) origin.name(len 0) dest(32) purpose(0)
    let mut prefix = vec![17u8];
    prefix.extend_from_slice(&[0; 16]);
    prefix.extend_from_slice(&[0; 32]);
    prefix.push(0);
    prefix.extend_from_slice(&[0; 32]);
    prefix.push(0);
    assert_rejected_by_limit(
        "entries 10001",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64 + 1, PAD),
    );
    // entries = 0, lalu hashes 10001 dengan 400 KB sisa
    let mut p2 = prefix.clone();
    p2.push(0);
    assert_rejected_by_limit(
        "hashes 10001",
        &forged(&p2, MAX_TRANSFER_ENTRIES as u64 + 1, PAD),
    );
    assert_rejected_by_trailing(
        "entries 10000",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64, PAD),
    );
    assert_rejected_by_trailing(
        "hashes 10000",
        &forged(&p2, MAX_TRANSFER_ENTRIES as u64, PAD),
    );
}

#[test]
fn transfer_done_over_limit_no_alloc() {
    // TransferDone = 21: offer(16)
    let mut prefix = vec![21u8];
    prefix.extend_from_slice(&[0; 16]);
    assert_rejected_by_limit(
        "done 10001",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64 + 1, PAD),
    );
    assert_rejected_by_trailing(
        "done 10000",
        &forged(&prefix, MAX_TRANSFER_ENTRIES as u64, PAD),
    );
}

#[test]
fn huge_fake_counts_no_alloc() {
    for n in [u32::MAX as u64, u64::MAX >> 1, 1 << 40] {
        assert_rejected_cheaply("roster huge", &forged(&[3], n, PAD));
        assert_rejected_cheaply("roster huge, no pad", &forged(&[3], n, 0));
        let mut prefix = vec![21u8];
        prefix.extend_from_slice(&[0; 16]);
        assert_rejected_cheaply("done huge", &forged(&prefix, n, PAD));
    }
}

#[test]
fn string_lengths_over_limit_no_alloc() {
    // ClipData = 13: version(0), teks len 1 MiB + 1 dengan sisa byte cukup
    let b = {
        let mut b = vec![13u8, 0];
        varint(MAX_CLIP_TEXT_BYTES as u64 + 1, &mut b);
        b.resize(b.len() + MAX_CLIP_TEXT_BYTES + 1, b'a');
        b
    };
    assert_rejected_by_limit("clip text +1", &b);
    // Hello.name 64 lalu nol: tanpa batas, nama terdekode dan bidang berikutnya (os, caps,
    // ...) terdekode sah dari nol sampai byte sisa; pad 'a' akan memicu galat varian kustom.
    let name = |n: usize| {
        let mut b = vec![0u8, 2];
        varint(n as u64, &mut b);
        b.resize(b.len() + n, b'a');
        b.resize(b.len() + 100_000, 0);
        b
    };
    assert_rejected_by_limit("name 64", &name(64));
    assert_rejected_by_trailing("name 63", &name(63));
    // panjang string palsu u32::MAX
    assert_rejected_cheaply("name huge", &forged(&[0, 2], u32::MAX as u64, 100));
}

#[test]
fn part_reader_does_not_allocate_claimed_total() {
    let mut r = PartReader::new();
    let mut f = Vec::new();
    f.extend_from_slice(&1u32.to_be_bytes());
    f.extend_from_slice(&0u32.to_be_bytes());
    f.extend_from_slice(&(MAX_MSG_BYTES as u32).to_be_bytes());
    f.extend_from_slice(b"x");
    let (res, used) = measure(|| r.push(&f));
    assert!(res.unwrap().is_none());
    assert!(used < THRESHOLD, "allocated {used}");
    // total di atas batas ditolak tanpa alokasi
    let mut bad = f.clone();
    bad[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    bad[0..4].copy_from_slice(&2u32.to_be_bytes());
    let (res, used) = measure(|| r.push(&bad));
    assert!(res.is_err());
    assert!(used < THRESHOLD, "allocated {used}");
}

#[test]
fn control_valid_decode_allocates_proportionally() {
    // Kontrol: pengukur memang bekerja (decode valid besar > ambang).
    let m = Message::Roster {
        peers: (0..MAX_ROSTER)
            .map(|i| RosterEntry {
                id: [i as u8; 32],
                name: "x".repeat(60),
                files_receive: true,
                receive_label: "y".repeat(60),
            })
            .collect(),
    };
    let bytes = encode(&m);
    let (r, used) = measure(|| decode(&bytes));
    assert_eq!(r.unwrap(), m);
    assert!(used > THRESHOLD);
}
