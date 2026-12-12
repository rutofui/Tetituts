//! Bagian transfer subsistem berbagi: `TransferMgr` + pekerja kanal
//! data (dial/bind/parkir/kirim/terima/relay/terbit), batas kelas rute, D-21.
//!
//! `TransferMgr` adalah mesin status tanpa I/O; berkas ini mengeksekusi semua
//! [`Effect`]-nya di atas `HookCtx`: pesan lewat `cx.send`, event lewat `cx.emit`,
//! dan seluruh I/O (hash manifest, `Receiver::begin`, dial/bind koneksi data,
//! kirim/terima/relay, terbit, pembersihan) di pekerja `cx.spawn`. Hasil pekerja
//! kembali lewat `on_job` dan SELALU diperiksa ulang terhadap (offer, peer,
//! generasi sesi kendali, attempt) sebelum dipakai (kait.md butir 5, 11).
//!
//! Aturan kanal data (kait.md "Kewajiban pemanggil" M-2):
//! - pembuka = `cx.data_dialer(peer).is_some()` dibaca ulang tiap keputusan, bukan
//!   `is_controller()`; koneksi masuk hanya sah bila sisi ini BUKAN pembuka;
//! - validasi M-2 lewat `TransferMgr::claim_data_connection` (tawaran milik peer,
//!   status, sekali pakai, belum kedaluwarsa) di thread engine, SEBELUM bind;
//! - ikat-lalu-parkir: bind SEGERA di pekerja (`MAX_BINDS`), lalu parkir koneksi
//!   TERIKAT (4/peer, 16 total, TTL 5 s) sampai `StartSend`/`StartReceive`/
//!   `StartRelay` tiba; `set_io_timeout` kelas rute setelah terikat;
//! - `flags.is_cancelled()` tepat sebelum dial dan sebelum bind;
//! - `shutdown_handle` diambil SEBELUM koneksi pindah ke pekerja.
//!
//! Nilai `why` yang keluar ke UI selalu dari [`WHY_CODES`] (tabel WHY panel
//! transfer WS-52); kode lain dipetakan ke `io`.

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::engine::api::{
    EngineCommand, EngineConfig, EngineEvent, HookCtx, JobTx, PeerName, Settings, TransferState,
    TransferView,
};
use crate::link::ControlBinding;
use crate::proto::{
    DeviceId, EntryKindWire, EntryWire, Limits, Message, OfferId, Origin, Perms, Purpose,
    RejectReason, RouteClass,
};
use crate::transfer_channel;
use crate::transfer_manifest::{
    self, is_source_changed, EntryKind, ManifestEntry, SourceSet, ValidatedManifest,
    MAX_TOTAL_BYTES,
};
use crate::transfer_mgr::{
    DataFailure, DataReject, Effect, JobFlags, ManifestOutcome, PeerEnv, SetupError, TokenBucket,
    TransferMgr,
};
use crate::transfer_storage::{
    prepare_receive_dir, Cache, PublishAction, PublishOutcome, Receiver, StageIdentity,
};
use crate::transport::{Connection, ShutdownHandle};

/// B-2(b): bind serentak dimiliki kait sendiri (bukan slot engine); penuh -> tutup.
pub(crate) const MAX_BINDS: usize = 8;
/// m-1: batas parkir per peer, ditambah batas global.
pub(crate) const MAX_PARKED_PER_PEER: usize = 4;
pub(crate) const MAX_PARKED_TOTAL: usize = 16;
/// TTL koneksi data terparkir.
pub(crate) const PARK_TTL: Duration = Duration::from_secs(5);
/// Setelah `StartSend/StartReceive/StartRelay`, batas menunggu koneksi data sebelum
/// pekerja gagal (`Disconnected`).
const DATA_WAIT: Duration = Duration::from_secs(30);
/// Laju paling cepat laporan progres pekerja (4 Hz, sama dengan mgr).
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// Info tawaran tanpa tampilan dan tanpa kegiatan dibuang setelah ini.
const META_TTL: Duration = Duration::from_secs(120);
/// Batas info tawaran yang diingat.
const META_MAX: usize = 256;
/// Selang sapuan cache clipboard-file.
const SWEEP_EVERY: Duration = Duration::from_secs(60);
/// Phases without a manager deadline must eventually release their slot.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(120);
/// Allow the initial save, the single conflict window, a last-second retry,
/// and one minute for the control messages to reach the sender.
const VERIFIED_TIMEOUT: Duration = PUBLISH_TIMEOUT
    .saturating_mul(2)
    .saturating_add(crate::transfer_mgr::CONFLICT_TIMEOUT)
    .saturating_add(Duration::from_secs(60));

/// Active books belong to this profile. Only immutable, previously sealed paths
/// are handed to recovery workers. Revisiting a destination keeps its active book.
#[derive(Default)]
struct Ledger {
    books: PathBuf,
    opened: Mutex<std::collections::HashSet<PathBuf>>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn nonce() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| io::Error::other("could not generate a ledger name"))?;
    Ok(hex(&bytes))
}

fn valid_rel(rel: &str) -> bool {
    rel.strip_prefix("Tetituts/")
        .unwrap_or(rel)
        .strip_prefix(".tetituts-s2-")
        .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Windows commits the directory operation with MOVEFILE_WRITE_THROUGH.
fn move_book(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    #[cfg(windows)]
    return crate::transfer_storage::move_durable(from, to, replace);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        if replace {
            std::fs::rename(from, to)?;
        } else {
            renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?;
        }
        sync_parent(to)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (from, to, replace);
        Err(io::ErrorKind::Unsupported.into())
    }
}

const MAX_BOOK_BYTES: u64 = 1024 * 1024;
const BOOK_HEADER: &str = "tetituts-staging-v2";

#[derive(serde::Serialize, serde::Deserialize)]
struct BookEntry {
    rel: String,
    identity: StageIdentity,
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}

fn read_book(path: &Path) -> io::Result<Vec<BookEntry>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let m = file.metadata()?;
    if is_link(&m) || !m.is_file() || m.len() > MAX_BOOK_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    file.take(MAX_BOOK_BYTES + 1).read_to_string(&mut text)?;
    let (version, body) = text.split_once('\n').ok_or(io::ErrorKind::InvalidData)?;
    let key = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidData)?;
    if version != format!("{BOOK_HEADER} {key}") || text.len() as u64 > MAX_BOOK_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let entries: Vec<BookEntry> = serde_json::from_str(body)?;
    if !entries.iter().all(|e| valid_rel(&e.rel)) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(entries)
}

fn write_book(path: &Path, entries: &[BookEntry]) -> io::Result<()> {
    use std::io::Write;
    let key = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidData)?;
    let text = format!("{BOOK_HEADER} {key}\n{}", serde_json::to_string(entries)?);
    if text.len() as u64 > MAX_BOOK_BYTES {
        return Err(io::ErrorKind::StorageFull.into());
    }
    let tmp = path.with_extension(format!("tmp-{}", nonce()?));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        move_book(&tmp, path, true)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

impl Ledger {
    fn quarantine_legacy(&self) -> io::Result<()> {
        if self.books.as_os_str().is_empty() {
            return Ok(());
        }
        let legacy = self.books.with_file_name("staging-ledger");
        match std::fs::symlink_metadata(&legacy) {
            Ok(_) => move_book(
                &legacy,
                &legacy.with_extension(format!("quarantine-{}", nonce()?)),
                false,
            )?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn path(&self, dir: &Path, me: DeviceId) -> PathBuf {
        let h = Sha256::digest(dir.as_os_str().as_encoded_bytes());
        self.books.join(format!("{}-{}", hex(&h[..16]), hex(&me)))
    }

    /// dir is canonical. Seal before admission, including pending generations
    /// left by a crash during an earlier sweep. No directory payload is examined.
    fn open(&self, dir: &Path, me: DeviceId) -> io::Result<Vec<PathBuf>> {
        if self.books.as_os_str().is_empty() {
            return Ok(Vec::new());
        }
        let path = self.path(dir, me);
        let mut opened = self.opened.lock().unwrap_or_else(|e| e.into_inner());
        if opened.contains(&path) {
            return Ok(Vec::new());
        }
        self.quarantine_legacy()?;
        match std::fs::symlink_metadata(&self.books) {
            Ok(m) if m.is_dir() && !is_link(&m) => (),
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                opened.insert(path);
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        }
        match std::fs::symlink_metadata(&path) {
            Ok(_) => move_book(
                &path,
                &path.with_extension(format!("batch-{}", nonce()?)),
                false,
            )?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut batches = Vec::new();
        for entry in std::fs::read_dir(&self.books)? {
            let candidate = entry?.path();
            if candidate.file_stem() == path.file_name()
                && candidate
                    .extension()
                    .and_then(|x| x.to_str())
                    .and_then(|x| x.strip_prefix("batch-"))
                    .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                batches.push(candidate);
            }
        }
        opened.insert(path);
        Ok(batches)
    }

    fn note(
        &self,
        dir: &Path,
        me: DeviceId,
        dest: &Path,
        name: &str,
        identity: StageIdentity,
    ) -> io::Result<()> {
        if self.books.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file reception requires a profile cache directory",
            ));
        }
        let rel = if dest == dir {
            name.to_owned()
        } else if dest == dir.join("Tetituts") {
            format!("Tetituts/{name}")
        } else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if !valid_rel(&rel) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = self.path(dir, me);
        let opened = self.opened.lock().unwrap_or_else(|e| e.into_inner());
        if !opened.contains(&path) {
            return Err(io::Error::other("receive folder is not initialized"));
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.books)?;
        let meta = std::fs::symlink_metadata(&self.books)?;
        if is_link(&meta) || !meta.is_dir() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        sync_parent(&self.books)?;
        let mut entries = match read_book(&path) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        entries.retain(|r| r.rel != rel && !matches!(std::fs::symlink_metadata(dir.join(&r.rel)), Err(e) if e.kind() == io::ErrorKind::NotFound));
        entries.push(BookEntry { rel, identity });
        write_book(&path, &entries)
    }

    fn activate(&self, requested: &Path, me: DeviceId) -> io::Result<(PathBuf, Vec<PathBuf>)> {
        let dir = requested.canonicalize().inspect_err(|_| {
            // Rollback must also be safe when the configured volume is offline.
            let _ = self.quarantine_legacy();
        })?;
        let batches = self.open(&dir, me)?;
        Ok((dir, batches))
    }
}

fn schedule_sweep(cx: &mut HookCtx<'_>, dir: PathBuf, batches: Vec<PathBuf>) {
    if !batches.is_empty() {
        cx.spawn(
            "xfer-sweep-staging",
            Box::new(move |_| {
                for batch in batches {
                    let _ = sweep_batch(&dir, &batch);
                }
            }),
        );
    }
}

fn sweep_batch(dir: &Path, batch: &Path) -> io::Result<usize> {
    let entries = read_book(batch)?;
    let mut keep = Vec::new();
    let mut removed = 0;
    for entry in entries {
        let sub = dir.join("Tetituts");
        let (parent, name) = match entry.rel.strip_prefix("Tetituts/") {
            Some(name) => (sub.as_path(), name),
            None => (dir, entry.rel.as_str()),
        };
        match crate::transfer_storage::remove_recorded_stage(parent, name, entry.identity) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => keep.push(entry),
        }
    }
    if keep.is_empty() {
        std::fs::remove_file(batch)?;
        sync_parent(batch)?;
    } else {
        write_book(batch, &keep)?;
    }
    Ok(removed)
}

/// Kode `why` yang dipetakan tabel WHY `desktop/ui/panels/transfer.js`. Kode baru
/// WAJIB lewat TIKET (tambahkan di tabel UI lalu di sini).
pub(crate) const WHY_CODES: [&str; 26] = [
    "relay_broken",
    "peer_gone",
    "peer_cancelled",
    "peer_revoked",
    "revoked",
    "peer_timeout",
    "peer_error",
    "peer_unavailable",
    "verify_failed",
    "source_changed",
    "manifest_changed",
    "nothing_to_send",
    "file_too_large",
    "expired",
    "conflict_timeout",
    "no_answer",
    "offer_not_sent",
    "declined",
    "no_permission",
    "busy",
    "no_space",
    "invalid_manifest",
    "unsupported",
    "unsafe_volume",
    "bad_resume",
    "io",
];

/// Kode `why` aman untuk UI: kode tabel apa adanya, selain itu `io`.
pub(crate) fn why_code(why: &str) -> String {
    if WHY_CODES.contains(&why) {
        why.to_owned()
    } else {
        "io".to_owned()
    }
}

fn sanitize(ev: EngineEvent) -> EngineEvent {
    match ev {
        EngineEvent::Transfer {
            offer,
            done,
            total,
            state: TransferState::Failed { why },
        } => EngineEvent::Transfer {
            offer,
            done,
            total,
            state: TransferState::Failed {
                why: why_code(&why),
            },
        },
        other => other,
    }
}

// ------------------------------------------------------------------ NFC

/// Komposisi kanonik (NFC) minimal untuk nama berkas dari macOS (NFD).
///
/// ponytail: hanya huruf Latin dasar + SATU tanda kombinasi umum (U+0300..U+036F
/// yang punya bentuk prakomposisi Latin: grave, acute, circumflex, tilde, macron,
/// breve, titik atas, diaeresis, cincin, double acute, caron, cedilla, ogonek).
/// Tidak ditangani: tanda bertumpuk/urutan kanonik, Vietnam (dua tanda), Hangul,
/// kana ber-dakuten, Yunani/Sirilik. Batas lain sama dengan USULAN-KONTRAK di
/// papan: crate `unicode-normalization` penuh di WS-80.
pub(crate) fn nfc(s: &str) -> String {
    if s.is_ascii() {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if ('\u{300}'..='\u{36F}').contains(&c) {
            if let Some(last) = out.chars().last() {
                if let Some(joined) = compose(last, c) {
                    out.pop();
                    out.push(joined);
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

/// (tanda, huruf dasar, hasil prakomposisi), sejajar per indeks karakter.
const COMPOSE: [(char, &str, &str); 13] = [
    ('\u{300}', "AEIOUaeiou", "ÀÈÌÒÙàèìòù"),
    (
        '\u{301}',
        "AEIOUYaeiouyCLNRSZclnrsz",
        "ÁÉÍÓÚÝáéíóúýĆĹŃŔŚŹćĺńŕśź",
    ),
    (
        '\u{302}',
        "AEIOUaeiouCGHJSWYcghjswy",
        "ÂÊÎÔÛâêîôûĈĜĤĴŜŴŶĉĝĥĵŝŵŷ",
    ),
    ('\u{303}', "ANOanoIiUu", "ÃÑÕãñõĨĩŨũ"),
    ('\u{304}', "AEIOUaeiou", "ĀĒĪŌŪāēīōū"),
    ('\u{306}', "AEGIOUaegiou", "ĂĔĞĬŎŬăĕğĭŏŭ"),
    ('\u{307}', "CEGIZcegz", "ĊĖĠİŻċėġż"),
    ('\u{308}', "AEIOUaeiouyY", "ÄËÏÖÜäëïöüÿŸ"),
    ('\u{30A}', "AaUu", "ÅåŮů"),
    ('\u{30B}', "OUou", "ŐŰőű"),
    (
        '\u{30C}',
        "CDELNRSTZcdelnrstzAaIiOoUu",
        "ČĎĚĽŇŘŠŤŽčďěľňřšťžǍǎǏǐǑǒǓǔ",
    ),
    ('\u{327}', "CcGgKkLlNnRrSsTt", "ÇçĢģĶķĻļŅņŖŗŞşŢţ"),
    ('\u{328}', "AEIUaeiu", "ĄĘĮŲąęįų"),
];

fn compose(base: char, mark: char) -> Option<char> {
    let (_, bases, joined) = COMPOSE.iter().find(|(m, _, _)| *m == mark)?;
    let i = bases.chars().position(|b| b == base)?;
    joined.chars().nth(i)
}

/// `build_manifest` + normalisasi NFC nama entri (sisi PENGIRIM, WS-21 TIKET).
/// Urutan entri tetap, jadi `SourceSet` (indeks -> jalur asli) dan `hashes` tetap
/// cocok; manifest divalidasi ulang (tabrakan setelah NFC = `InvalidInput`).
#[cfg(test)]
fn build_nfc(paths: &[PathBuf]) -> io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)> {
    build_nfc_checked(paths, &mut |_, _| Ok(()))
}

fn build_nfc_checked(
    paths: &[PathBuf],
    check: &mut dyn FnMut(u32, u64) -> io::Result<()>,
) -> io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)> {
    let (manifest, hashes, source) = transfer_manifest::build_manifest_checked(paths, check)?;
    if manifest.entries().iter().all(|e| e.path.is_ascii()) {
        return Ok((manifest, hashes, source));
    }
    let entries = manifest
        .entries()
        .iter()
        .map(|e| ManifestEntry {
            path: nfc(&e.path),
            kind: e.kind,
            size: e.size,
        })
        .collect();
    let manifest = transfer_manifest::validate(entries)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("{e:?}")))?;
    Ok((manifest, hashes, source))
}

// ------------------------------------------------------------------ pembantu

/// `EntryWire` -> manifest tervalidasi.
fn manifest_of(entries: &[EntryWire]) -> io::Result<ValidatedManifest> {
    transfer_manifest::validate(
        entries
            .iter()
            .map(|e| ManifestEntry {
                path: e.path.clone(),
                kind: match e.kind {
                    EntryKindWire::File => EntryKind::File,
                    EntryKindWire::Directory => EntryKind::Directory,
                },
                size: e.size,
            })
            .collect(),
    )
    .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("{e:?}")))
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Transfer canceled")
}

/// `authorize` pekerja: pembatalan mgr (batal/cabut izin/kedaluwarsa) dan umur sesi.
fn authorizer(
    bindings: Vec<ControlBinding>,
    flags: JobFlags,
) -> impl FnMut() -> io::Result<()> + Send + 'static {
    move || {
        if flags.is_cancelled() {
            Err(cancelled())
        } else if bindings.iter().any(|b| !b.is_alive()) {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

/// tidur sebesar `wait` dalam irisan kecil agar pembatalan tetap cepat.
fn pace_sleep(wait: Duration, flags: &JobFlags) -> io::Result<()> {
    let end = Instant::now() + wait;
    loop {
        if flags.is_cancelled() {
            return Err(cancelled());
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// Byte berkas yang sudah dilewati menurut `resume` (`None` = semuanya).
fn bytes_before(m: &ValidatedManifest, resume: Option<(u32, u64)>) -> u64 {
    let Some((idx, off)) = resume else {
        return m.total_file_bytes();
    };
    let before: u64 = m
        .entries()
        .iter()
        .take(idx as usize)
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| e.size)
        .sum();
    before + off
}

/// Penghitung kemajuan terima: mengikuti pemotongan chunk pengirim persis
/// (`PAYLOAD_LIMIT`, urutan manifest), satu langkah per frame.
struct Cursor {
    sizes: Vec<(u64, bool)>,
    idx: usize,
    off: u64,
    done: u64,
    stepped: u64,
}

impl Cursor {
    fn new(m: &ValidatedManifest, start: Option<(u32, u64)>) -> Self {
        let sizes: Vec<(u64, bool)> = m
            .entries()
            .iter()
            .map(|e| (e.size, e.kind == EntryKind::File && e.size > 0))
            .collect();
        let (idx, off) = match start {
            Some((i, o)) => (i as usize, o),
            None => (sizes.len(), 0),
        };
        Cursor {
            done: bytes_before(m, start),
            sizes,
            idx,
            off,
            stepped: 0,
        }
    }

    fn step_to(&mut self, frames: u64) -> u64 {
        while self.stepped < frames {
            self.stepped += 1;
            let Some(&(size, _)) = self.sizes.get(self.idx) else {
                break;
            };
            let n = (size - self.off).min(transfer_channel::PAYLOAD_LIMIT as u64);
            self.done += n;
            self.off += n;
            if self.off >= size {
                self.off = 0;
                self.idx = (self.idx + 1..self.sizes.len())
                    .find(|&i| self.sizes[i].1)
                    .unwrap_or(self.sizes.len());
            }
        }
        self.done
    }
}

pub(super) fn fresh_offer() -> OfferId {
    let mut id = [0u8; 16];
    // getrandom gagal praktis mustahil; id nol hanya menabrak tawaran sama (ditolak mgr).
    let _ = getrandom::fill(&mut id);
    id
}

fn classify_send(e: &io::Error) -> DataFailure {
    if is_source_changed(e) {
        return DataFailure::SourceChanged;
    }
    match e.kind() {
        // `InvalidInput` (EINVAL) sengaja TIDAK fatal: macOS mengembalikannya untuk
        // soket yang sudah ditutup lawan/penerus, yaitu putus yang dapat dipulihkan.
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => {
            DataFailure::Fatal("io".into())
        }
        _ => DataFailure::Disconnected,
    }
}

/// Tolak lebih awal (`no_space`) bila ruang bebas folder penerimaan < ukuran tawaran.
fn check_free_space(dir: &Path, need: u64) -> io::Result<()> {
    #[cfg(unix)]
    if let Ok(s) = rustix::fs::statvfs(dir) {
        if s.f_bavail.saturating_mul(s.f_frsize) < need {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Not enough disk space",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut free_avail = 0_u64;
        // SAFETY: `wide` berakhiran NUL; `free_avail` menunjuk u64 yang dapat ditulis.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 && free_avail < need {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Not enough disk space",
            ));
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (dir, need);
    Ok(())
}

fn classify_receive(e: &io::Error) -> DataFailure {
    if e.kind() == io::ErrorKind::InvalidData && e.to_string().contains("SHA-256") {
        return DataFailure::VerifyFailed;
    }
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            DataFailure::Fatal("no_space".into())
        }
        io::ErrorKind::PermissionDenied
        | io::ErrorKind::FileTooLarge
        | io::ErrorKind::ReadOnlyFilesystem => DataFailure::Fatal("io".into()),
        _ => DataFailure::Disconnected,
    }
}

// ------------------------------------------------------------------ keadaan

/// Berkas clipboard-file yang diterima ke pekerja (jembatan ke `ClipPart`).
#[derive(Debug)]
pub(crate) enum Bridge {
    Manifest(OfferId),
    Done(OfferId),
    Ready {
        from: DeviceId,
        offer: OfferId,
        paths: Vec<PathBuf>,
    },
    Failed {
        from: DeviceId,
        offer: OfferId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Out,
    In,
    Relay,
}

/// Data tawaran yang hidup selama tampilan (asal, relay, generasi sesi).
struct Meta {
    kind: Kind,
    peer: DeviceId,
    peer2: Option<DeviceId>,
    purpose: Purpose,
    origin: Option<PeerName>,
    relay: bool,
    /// Entri tawaran (hanya relay: manifest relay dibangun dari ini).
    entries: Option<Vec<EntryWire>>,
    /// Generasi sesi kendali tiap kaki saat tawaran terakhir dikonfirmasi di sesi itu
    /// (dibuat/dikirim/diterima ulang); TIDAK disamakan oleh `session`.
    /// Percobaan yang berjalan memakai `Start.gen`.
    gen: [u64; 2],
    at: Instant,
    /// Masuk (berkas): folder tempat entri diterbitkan, dari pekerja penerima.
    saved_dir: Option<PathBuf>,
}

impl Meta {
    fn involves(&self, p: DeviceId) -> bool {
        self.peer == p || self.peer2 == Some(p)
    }
    fn leg(&self, p: DeviceId) -> Option<usize> {
        if self.peer == p {
            Some(0)
        } else if self.peer2 == Some(p) {
            Some(1)
        } else {
            None
        }
    }
}

#[derive(Clone)]
struct Start {
    attempt: u64,
    flags: JobFlags,
    resume: Option<(u32, u64)>,
    route: RouteClass,
    at: Instant,
    /// generasi sesi kendali tiap kaki saat PERCOBAAN ini dimulai.
    gen: [u64; 2],
}

#[derive(Default)]
struct Leg {
    dialing: bool,
    conn: Option<Connection>,
}

/// Keadaan jalur data satu tawaran; dibuang saat `Cleanup`.
#[derive(Default)]
struct Run {
    start: Option<Start>,
    manifest: Option<Arc<ValidatedManifest>>,
    source: Option<Arc<SourceSet>>,
    receiver: Option<Receiver>,
    cache_dir: Option<PathBuf>,
    tops: Vec<(u32, String)>,
    /// Pengirim: jawaban diproses (StartSend). Penerima: `TransferAnswer` terkirim.
    answered: bool,
    /// Pekerja kirim/terima/relay berjalan.
    worker: bool,
    legs: [Leg; 2],
    handles: Vec<ShutdownHandle>,
    cancel0: Option<Arc<AtomicBool>>,
    /// Penerima: StartReceive{resume} menunggu pekerja lama mengembalikan `Receiver`.
    resume_pending: bool,
    /// B-1: pekerja percobaan ini kembali SUKSES; pengawas `DATA_WAIT` tidak berlaku.
    finished: bool,
}

impl Run {
    fn reset_attempt(&mut self) {
        for h in self.handles.drain(..) {
            let _ = h.shutdown();
        }
        self.legs = [Leg::default(), Leg::default()];
        self.answered = false;
        self.finished = false;
    }
}

struct Parked {
    offer: OfferId,
    peer: DeviceId,
    conn: Connection,
    since: Instant,
}

/// Hasil pekerja (`Box<dyn Any + Send>` di `on_job`). Semua membawa (offer, peer,
/// generasi); yang terkait percobaan juga `attempt`.
enum Job {
    Manifest {
        offer: OfferId,
        gen: u64,
        res: io::Result<(ValidatedManifest, Vec<[u8; 32]>, SourceSet)>,
    },
    ReceiverReady {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        /// (penerima, folder cache papan klip, folder terbit berkas).
        res: io::Result<(Receiver, Option<PathBuf>, Option<PathBuf>)>,
    },
    Dialed {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<Connection>,
    },
    Bound {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        res: io::Result<Connection>,
    },
    Progress {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        done: u64,
    },
    Sent {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<()>,
    },
    Received {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        receiver: Receiver,
        res: io::Result<()>,
    },
    Relayed {
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
        res: io::Result<u64>,
    },
    Published {
        cancel: Arc<AtomicBool>,
        generation: u64,
        attempt: u64,
        offer: OfferId,
        peer: DeviceId,
        receiver: Receiver,
        res: io::Result<Vec<(u32, PublishOutcome)>>,
    },
}

/// Satu peer: generasi sesi kendali dan keadaan yang terakhir diberikan ke mgr.
struct Sess {
    gen: u64,
    key: (Perms, RouteClass, bool, bool),
}

pub(crate) struct XferPart {
    me: Origin,
    mgr: TransferMgr,
    limits: Limits,
    auto_accept: bool,
    receive_dir: PathBuf,
    cache_dir: PathBuf,
    /// Private per-profile receipt directory and locations opened in this lifetime.
    ledger: Arc<Ledger>,
    startup_sweep: Option<(PathBuf, Vec<PathBuf>)>,
    cache_quota: u64,
    cache: Arc<Mutex<Option<Cache>>>,
    last_sweep: Option<Instant>,
    /// (jenis fase, sejak kapan) per tawaran yang sedang dipantau.
    watch: HashMap<OfferId, (u8, Instant)>,
    sess: HashMap<DeviceId, Sess>,
    /// `PeerEnv` terakhir per peer (tetap ada setelah sesi putus): `SetPerms` untuk
    /// peer terputus diterapkan ke mgr dari sini (T5).
    envs: HashMap<DeviceId, PeerEnv>,
    meta: HashMap<OfferId, Meta>,
    run: HashMap<OfferId, Run>,
    parked: Vec<Parked>,
    binds: usize,
    buckets: HashMap<DeviceId, Arc<Mutex<TokenBucket>>>,
    bridges: Vec<Bridge>,
    workers: HashMap<OfferId, Arc<Mutex<(u32, u64)>>>,
    manifest_queue: VecDeque<(OfferId, Vec<PathBuf>, Arc<AtomicBool>)>,
    /// Cache terverifikasi yang masih menunggu konfirmasi pelepasan referensi OS.
    published_cache: Vec<OfferId>,
    /// Catatan keputusan (kode pendek); untuk tes dan diagnosis. Dibatasi 256.
    events: Vec<&'static str>,
}

impl XferPart {
    pub fn new(me: DeviceId, cfg: &EngineConfig, settings: &Settings) -> Self {
        let receive_dir = if settings.receive_dir.as_os_str().is_empty() {
            cfg.receive_dir.clone()
        } else {
            settings.receive_dir.clone()
        };
        let mut mgr = TransferMgr::new(
            Origin {
                id: me,
                name: settings.name.clone(),
            },
            cfg.limits.clone(),
        );
        mgr.set_auto_accept(settings.auto_accept_files);
        let ledger = Arc::new(Ledger {
            books: if cfg.cache_dir.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                cfg.cache_dir.join("staging-ledger-v2")
            },
            ..Ledger::default()
        });
        let startup_sweep = ledger
            .activate(&receive_dir, me)
            .ok()
            .filter(|(_, batches)| !batches.is_empty());
        XferPart {
            me: Origin {
                id: me,
                name: settings.name.clone(),
            },
            mgr,
            limits: cfg.limits.clone(),
            auto_accept: settings.auto_accept_files,
            receive_dir,
            // `Cache::open` mengosongkan direktorinya: pakai subfolder khusus.
            cache_dir: cfg.cache_dir.join("clip-files"),
            ledger,
            startup_sweep,
            cache_quota: cfg.limits.cache_quota_bytes,
            cache: Arc::new(Mutex::new(None)),
            last_sweep: None,
            watch: HashMap::new(),
            sess: HashMap::new(),
            envs: HashMap::new(),
            meta: HashMap::new(),
            run: HashMap::new(),
            parked: Vec::new(),
            binds: 0,
            buckets: HashMap::new(),
            bridges: Vec::new(),
            workers: HashMap::new(),
            manifest_queue: VecDeque::new(),
            published_cache: Vec::new(),
            events: Vec::new(),
        }
    }

    fn ev(&mut self, what: &'static str) {
        if self.events.len() >= 256 {
            self.events.remove(0);
        }
        self.events.push(what);
    }

    /// Jembatan clipboard-file yang menunggu koordinator (`ClipPart::files_*`).
    pub fn take_bridges(&mut self) -> Vec<Bridge> {
        // A failed notification in the same manager turn invalidates pending publication.
        self.bridges
            .sort_by_key(|b| !matches!(b, Bridge::Failed { .. }));
        std::mem::take(&mut self.bridges)
    }

    /// Tampilan: `origin`/`relay` dari info tawaran, `why` hanya kode tabel, label NFC.
    pub fn views(&self) -> Vec<TransferView> {
        self.mgr
            .views()
            .into_iter()
            .map(|mut v| {
                if let Some(m) = self.meta.get(&v.offer) {
                    // B-2: relay di hub menampilkan asal sebenarnya (B) walau `peer == B`.
                    v.origin = m.origin.clone().filter(|o| m.relay || o.device != v.peer);
                    v.relay = m.relay;
                    if m.kind == Kind::In && m.purpose != Purpose::Clipboard {
                        v.saved_dir = m.saved_dir.clone();
                        // A saved entry remains available even after cancellation or expiry.
                        // Linux tidak didukung: pengelola berkasnya hanya menerima nama jalur
                        // lewat `xdg-open`, yang dapat menjalankan berkas bila jalur ditukar.
                        v.can_reveal = cfg!(any(target_os = "macos", target_os = "windows"))
                            && v.saved_dir.is_some()
                            && v.received_results().is_some_and(|entries| {
                                entries.iter().any(|e| {
                                    matches!(
                                        e.outcome,
                                        crate::engine::api::EntryOutcomeView::Published { .. }
                                    )
                                })
                            });
                    }
                }
                v.label = nfc(&v.label);
                if let TransferState::Failed { why } = &mut v.state {
                    *why = why_code(why);
                }
                v
            })
            .collect()
    }

    fn is_controller(&self, peer: DeviceId) -> bool {
        self.sess.get(&peer).is_some_and(|s| s.key.2)
    }

    fn bucket(&mut self, peer: DeviceId) -> Arc<Mutex<TokenBucket>> {
        self.buckets.entry(peer).or_default().clone()
    }

    // ------------------------------------------------------------ sesi peer

    /// Peer hidup dengan generasi `gen`: perbarui keadaan di mgr. Generasi berganti
    /// = sesi lama mati (penangguhan) lalu sesi baru (kirim ulang tawaran).
    pub fn session(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        gen: u64,
        mine: Perms,
        peer_is_controller: bool,
    ) {
        let route = cx.route_class(peer).unwrap_or(RouteClass::Slow);
        let lease = cx.lease_active(peer);
        let key = (mine, route, peer_is_controller, lease);
        let known = self.sess.get(&peer).map(|s| (s.gen, s.key));
        if known == Some((gen, key)) {
            return;
        }
        if known.is_some_and(|(g, _)| g != gen) {
            self.peer_gone(cx, peer);
        }
        self.sess.insert(peer, Sess { gen, key });
        let env = PeerEnv {
            connected: true,
            perms: mine,
            route,
            peer_is_controller,
            lease_active: lease,
        };
        self.envs.insert(peer, env.clone());
        let eff = self.mgr.set_peer(cx.now(), peer, env);
        self.run(cx, eff);
    }

    /// Sesi kendali ke `peer` hilang: putuskan kanal data, parkir dibuang, mgr
    /// menangguhkan (langsung) atau menggagalkan (relay).
    pub fn peer_gone(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        self.sess.remove(&peer);
        self.reset_peer_attempts(peer);
        let eff = self.mgr.peer_gone(cx.now(), peer);
        self.run(cx, eff);
    }

    /// `EngineCommand::Forget`: kepercayaan `peer` dicabut. Semua tawaran yang
    /// melibatkan `peer` (Out/In/Relay, kedua kaki) dibatalkan dengan alasan dicabut
    /// (`Cleanup{Revoked}`, BUKAN penangguhan) sehingga staging dibersihkan, dan
    /// parkir milik `peer` dibuang. Engine meneruskannya SEBELUM membuang keadaan
    /// peer (sesi masih hidup, izin lama masih terbaca): `TransferCancel{Revoked}`
    /// masih terkirim. `sess` sengaja dibiarkan: tanpa `env` di mgr, sesi yang masih
    /// tersisa tidak dapat membuka tawaran baru.
    fn forget(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId) {
        self.envs.remove(&peer);
        self.reset_peer_attempts(peer);
        let eff = self.mgr.peer_revoked(cx.now(), peer);
        self.run(cx, eff);
    }

    fn reset_peer_attempts(&mut self, peer: DeviceId) {
        self.parked.retain(|p| p.peer != peer);
        for (o, _) in self.meta.iter().filter(|(_, m)| m.involves(peer)) {
            if let Some(r) = self.run.get_mut(o) {
                r.reset_attempt();
            }
        }
    }

    // ------------------------------------------------------------ pesan

    /// Pesan `Transfer*` dari `peer`. `clip_expects`: bagian clipboard menunggu
    /// berkas untuk tawaran ini dari `peer` (hanya relevan untuk tawaran masuk).
    pub fn on_message(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        msg: &Message,
        clip_expects: bool,
    ) {
        let now = cx.now();
        let mut auto = false;
        let mut offered = None;
        if let Message::TransferOffer {
            offer,
            origin,
            destination,
            purpose,
            entries,
            ..
        } = msg
        {
            // Drag memerlukan binding gesture tersendiri, termasuk di kaki relay.
            if *purpose == Purpose::Drag {
                let _ = cx.send(
                    peer,
                    Message::TransferAnswer {
                        offer: *offer,
                        accept: false,
                        resume: None,
                        why: Some(RejectReason::Declined),
                    },
                );
                return;
            }
            let relay = *destination != self.me.id;
            if !relay && *purpose == Purpose::Clipboard {
                if !clip_expects {
                    // Tawaran clipboard-file tak terduga: tolak, jangan tanya pengguna.
                    self.ev("clip_offer_unexpected");
                    let _ = cx.send(
                        peer,
                        Message::TransferAnswer {
                            offer: *offer,
                            accept: false,
                            resume: None,
                            why: Some(RejectReason::Declined),
                        },
                    );
                    return;
                }
                auto = true;
            }
            offered = Some((*offer, origin, *destination, *purpose, entries, relay));
        }
        if let Message::TransferAnswer {
            offer,
            accept: false,
            ..
        } = msg
        {
            // jawaban menolak -> koneksi terparkir `(offer, peer)` ditutup.
            if let Some(pos) = self
                .parked
                .iter()
                .position(|k| k.offer == *offer && k.peer == peer)
            {
                self.parked.remove(pos);
                self.ev("park_declined_dropped");
            }
        }
        // ID dipakai ulang setelah transfer sebelumnya berakhir (atau catatannya sudah
        // dibuang): mgr memulai transfer baru, jadi metadata lama (purpose, asal, folder
        // terbit) tidak boleh terbawa. Kelanjutan transfer yang belum berakhir tetap memakainya.
        let had_live_offer = offered
            .as_ref()
            .and_then(|(offer, ..)| self.mgr.offer_record(offer))
            .is_some_and(|(_, live)| live);
        if auto {
            self.mgr.set_auto_accept(true);
        }
        let eff = self.mgr.on_message(now, peer, msg);
        if auto {
            self.mgr.set_auto_accept(self.auto_accept);
        }
        // info tawaran dicatat hanya bila mgr benar-benar menyimpannya (tawaran
        // yang ditolak tidak boleh memenuhi `META_MAX`). Efek baru dijalankan sesudah
        // ini, jadi `start_*` selalu menemukan info-nya.
        if let Some((offer, origin, destination, purpose, entries, relay)) = offered {
            if let Some((_, live)) = self.mgr.offer_record(&offer).filter(|(p, _)| *p == peer) {
                // Pergantian metadata hanya bila mgr benar-benar MEMBUAT transfer baru
                // (sebelumnya berakhir/tidak ada, kini aktif untuk peer ini). Pengiriman
                // ulang hasil berakhir (mis. `Done` setelah reconnect) mempertahankan
                // metadata lama, termasuk folder terbit; metadata peer lain diganti.
                if !had_live_offer && live {
                    self.meta.remove(&offer);
                }
                self.remember(
                    cx,
                    peer,
                    offer,
                    origin,
                    destination,
                    purpose,
                    entries,
                    relay,
                );
            }
        }
        if let Message::TransferOffer {
            offer,
            purpose: Purpose::Clipboard,
            ..
        } = msg
        {
            if self.meta.get(offer).is_some_and(|m| m.peer == peer) {
                self.bridges.push(Bridge::Manifest(*offer));
            } else {
                self.bridges.push(Bridge::Failed {
                    from: peer,
                    offer: *offer,
                });
            }
        }
        self.run(cx, eff);
    }

    #[allow(clippy::too_many_arguments)]
    fn remember(
        &mut self,
        cx: &HookCtx<'_>,
        peer: DeviceId,
        offer: OfferId,
        origin: &Origin,
        destination: DeviceId,
        purpose: Purpose,
        entries: &[EntryWire],
        relay: bool,
    ) {
        if self.meta.get(&offer).is_some_and(|m| m.peer != peer) {
            return; // tawaran milik peer lain: mgr menolaknya
        }

        if self.meta.len() >= META_MAX && !self.meta.contains_key(&offer) {
            self.prune(cx.now());
            if self.meta.len() >= META_MAX {
                return;
            }
        }
        let gen = cx.binding(peer).map_or(0, |b| b.generation());
        let m = self.meta.entry(offer).or_insert_with(|| Meta {
            kind: if relay { Kind::Relay } else { Kind::In },
            peer,
            peer2: relay.then_some(destination),
            purpose,
            // B-2: relay menyimpan asal walau `origin.id == peer` (hub: peer = B).
            origin: (relay || origin.id != peer).then(|| PeerName {
                device: origin.id,
                name: origin.name.clone(),
            }),
            relay,
            entries: None,
            gen: [gen, 0],
            at: cx.now(),
            saved_dir: None,
        });
        if relay {
            // Diisi ulang bila tawaran ber-id sama datang lagi setelah `cleanup` mengosongkannya.
            m.entries.get_or_insert_with(|| entries.to_vec());
        }
        m.at = cx.now();
        // tawaran dikonfirmasi ulang di sesi ini (kaki `peer` = kaki 0).
        m.gen[0] = gen;
    }

    // ------------------------------------------------------------ perintah

    pub fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) {
        let now = cx.now();
        let eff = match cmd {
            EngineCommand::SendFiles { peer, paths } => {
                self.send_files(cx, *peer, paths.clone());
                return;
            }
            EngineCommand::Forget { peer } => {
                self.forget(cx, *peer);
                return;
            }
            // T5: peer TERPUTUS (tanpa sesi, `cx.perms` = None): izin baru langsung ke
            // mgr (Suspended yang izinnya dicabut dibatalkan, staging dibersihkan).
            // Peer tersambung sudah dibaca ulang lewat `reconcile`.
            EngineCommand::SetPerms { peer, perms } if !self.sess.contains_key(peer) => {
                let Some(env) = self.envs.get_mut(peer) else {
                    return;
                };
                env.perms = *perms;
                env.connected = false;
                let env = env.clone();
                self.mgr.set_peer(now, *peer, env)
            }
            EngineCommand::AnswerTransfer { offer, accept } => {
                self.mgr.answer(now, *offer, *accept)
            }
            EngineCommand::ResolveTransfer { offer, actions } => {
                self.mgr.resolve(now, *offer, actions.clone())
            }
            EngineCommand::CancelTransfer { offer } => self.mgr.cancel(now, *offer),
            EngineCommand::UpdateSettings(s) => {
                self.auto_accept = s.auto_accept_files;
                self.mgr.set_auto_accept(s.auto_accept_files);
                self.mgr.set_name(s.name.clone());
                if !s.receive_dir.as_os_str().is_empty() && s.receive_dir != self.receive_dir {
                    self.receive_dir = s.receive_dir.clone();
                    if let Ok((dir, batches)) = self.ledger.activate(&self.receive_dir, self.me.id)
                    {
                        schedule_sweep(cx, dir, batches);
                    }
                }
                return;
            }
            _ => return,
        };
        self.run(cx, eff);
    }

    /// Kirim berkas ke `peer`. Peer langsung = kiriman langsung; peer yang bukan
    /// peer langsung (zona drop B -> C) dikirim lewat pengendali sebagai
    /// `destination`.
    fn send_files(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        paths: Vec<PathBuf>,
    ) -> Option<OfferId> {
        let direct = cx.peers().contains(&peer);
        let hop = if direct {
            Some(peer)
        } else {
            cx.peers().into_iter().find(|p| self.is_controller(*p))
        };
        let Some(hop) = hop.filter(|_| peer != self.me.id) else {
            cx.emit(EngineEvent::Notice {
                code: "files_peer_offline",
                message: "The destination device is not connected.".into(),
            });
            return None;
        };
        let offer = fresh_offer();
        self.send_via(cx, hop, offer, peer, paths, Purpose::Drop)
            .then_some(offer)
    }

    pub(super) fn send_via(
        &mut self,
        cx: &mut HookCtx<'_>,
        hop: DeviceId,
        offer: OfferId,
        destination: DeviceId,
        paths: Vec<PathBuf>,
        purpose: Purpose,
    ) -> bool {
        let Some(gen) = cx
            .binding(hop)
            .filter(|b| b.is_alive())
            .map(|b| b.generation())
        else {
            return false;
        };
        let now = cx.now();
        if self.meta.len() >= META_MAX {
            self.prune(now);
            if self.meta.len() >= META_MAX {
                return false;
            }
        }
        self.meta.insert(
            offer,
            Meta {
                kind: Kind::Out,
                peer: hop,
                peer2: None,
                purpose,
                origin: None,
                relay: false,
                entries: None,
                gen: [gen, 0],
                at: now,
                saved_dir: None,
            },
        );
        let eff = self
            .mgr
            .send_files(now, offer, hop, destination, paths, purpose);
        self.run(cx, eff);
        let known = self.mgr.offer_record(&offer).is_some();
        if !known {
            self.meta.remove(&offer);
        }
        known
    }

    pub fn reserve_clipboard_slot(&mut self, offer: OfferId) -> bool {
        self.mgr.reserve_clipboard_slot(offer)
    }

    pub fn release_clipboard_slot(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
        let effects = self.mgr.release_clipboard_slot(cx.now(), offer);
        self.run(cx, effects);
    }

    pub fn available(&self, offer: OfferId) -> bool {
        !self.meta.contains_key(&offer)
            && !self.workers.contains_key(&offer)
            && self.mgr.offer_record(&offer).is_none()
    }

    pub fn local_progress(&self, offer: OfferId) -> Option<(u32, u64)> {
        self.workers
            .get(&offer)
            .map(|p| *p.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn cancel_clip(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
        let eff = self.mgr.cancel(cx.now(), offer);
        // The coordinator notifies only the generations that know this reservation.
        for effect in eff {
            if !matches!(
                effect,
                Effect::Send {
                    msg: Message::TransferCancel { .. },
                    ..
                }
            ) {
                self.exec(cx, effect);
            }
        }
    }

    // ------------------------------------------------------------ eksekusi efek

    fn run(&mut self, cx: &mut HookCtx<'_>, effects: Vec<Effect>) {
        for eff in effects {
            self.exec(cx, eff);
        }
    }

    fn exec(&mut self, cx: &mut HookCtx<'_>, eff: Effect) {
        match eff {
            Effect::Send { peer, msg } => {
                if let Message::TransferOffer { offer, .. } = &msg {
                    // tawaran (dikirim ulang/diteruskan) di sesi sekarang.
                    if let (Some(m), Some(b)) = (self.meta.get_mut(offer), cx.binding(peer)) {
                        if let Some(leg) = m.leg(peer) {
                            m.gen[leg] = b.generation();
                        }
                    }
                }
                let binding = match &msg {
                    Message::TransferOffer {
                        offer,
                        purpose: Purpose::Clipboard,
                        ..
                    } => Some((*offer, true)),
                    Message::TransferAnswer {
                        offer,
                        accept: false,
                        ..
                    } => Some((*offer, false)),
                    _ => None,
                };
                let control_offer = match &msg {
                    Message::TransferAnswer { offer, .. }
                    | Message::TransferVerified { offer }
                    | Message::TransferDone { offer, .. } => Some(*offer),
                    _ => None,
                };
                let file_offer = match &msg {
                    Message::TransferOffer {
                        offer,
                        purpose: Purpose::Drop,
                        ..
                    } => Some(*offer),
                    _ => None,
                };
                let sent = cx.send(peer, msg).is_ok();
                if let Some((offer, manifest)) = binding {
                    if sent && manifest {
                        self.bridges.push(Bridge::Manifest(offer));
                    } else {
                        self.bridges.push(Bridge::Failed { from: peer, offer });
                    }
                }
                if !sent {
                    if let Some(offer) = file_offer {
                        let effects = self.mgr.offer_not_sent(cx.now(), offer, peer);
                        self.run(cx, effects);
                    }
                    if let Some(offer) = control_offer.filter(|o| {
                        self.meta
                            .get(o)
                            .is_some_and(|m| m.purpose == Purpose::Clipboard)
                    }) {
                        self.bridges.push(Bridge::Failed { from: peer, offer });
                    }
                    self.ev("send_failed");
                }
            }
            // A failed send above already emitted the terminal state. Discard the
            // pending offer event from that same batch of effects.
            Effect::Emit(EngineEvent::Transfer {
                offer,
                state: TransferState::Offered,
                ..
            }) if !self
                .mgr
                .offer_record(&offer)
                .is_some_and(|(_, active)| active) => {}
            Effect::Emit(ev) => cx.emit(sanitize(ev)),
            Effect::BuildManifest {
                offer,
                paths,
                cancel,
            } => self.start_manifest(cx, offer, paths, cancel),
            Effect::StartSend {
                offer,
                peer,
                resume,
                flags,
                route,
            } => self.start_attempt(cx, offer, peer, None, resume, flags, route),
            Effect::StartReceive {
                offer,
                peer,
                entries,
                hashes,
                resume,
                flags,
                route,
            } => self.start_receive(cx, offer, peer, entries, hashes, resume, flags, route),
            Effect::StartRelay {
                offer,
                from,
                to,
                resume,
                flags,
                route_from,
                ..
            } => self.start_attempt(cx, offer, from, Some(to), resume, flags, route_from),
            Effect::Publish {
                offer,
                peer,
                actions,
            } => self.start_publish(cx, offer, peer, actions),
            Effect::Cleanup {
                offer,
                peer,
                reason,
                ..
            } => self.cleanup(cx, offer, peer, reason),
            Effect::CloseConnection { peer, why } => {
                self.ev("close_connection_requested");
                cx.close_peer(peer);
                cx.emit(EngineEvent::Notice {
                    code: "transfer_protocol_violation",
                    message: format!(
                        "Device {} violated the transfer protocol ({why}).",
                        hex8(peer)
                    ),
                });
            }
        }
    }

    fn start_manifest(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        paths: Vec<PathBuf>,
        cancel: Arc<AtomicBool>,
    ) {
        let Some(m) = self.meta.get(&offer) else {
            self.ev("manifest_no_meta");
            return;
        };
        let gen = m.gen[0];
        self.run.entry(offer).or_default().cancel0 = Some(cancel.clone());
        if self.workers.len() >= self.limits.max_concurrent_transfers as usize {
            self.manifest_queue.push_back((offer, paths, cancel));
            return;
        }
        let counters = Arc::new(Mutex::new((0u32, 0u64)));
        self.workers.insert(offer, counters.clone());
        let clipboard = m.purpose == Purpose::Clipboard;
        let quota = self.cache_quota.min(MAX_TOTAL_BYTES);
        cx.spawn(
            "xfer-manifest",
            Box::new(move |tx| {
                let res = build_nfc_checked(&paths, &mut |entries, bytes| {
                    if cancel.load(Ordering::Acquire) {
                        return Err(cancelled());
                    }
                    if clipboard && (entries != 0 || bytes != 0) {
                        let mut p = counters.lock().unwrap_or_else(|e| e.into_inner());
                        p.0 += entries;
                        p.1 += bytes;
                        if p.0 as usize > transfer_manifest::MAX_ENTRIES || p.1 > quota {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "manifest limit",
                            ));
                        }
                    }
                    Ok(())
                });
                tx.send(Box::new(Job::Manifest { offer, gen, res }));
            }),
        );
    }

    /// `StartSend` (kaki `peer`) atau `StartRelay` (kaki `peer`/`to`).
    #[allow(clippy::too_many_arguments)]
    fn start_attempt(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        to: Option<DeviceId>,
        resume: Option<(u32, u64)>,
        flags: JobFlags,
        route: RouteClass,
    ) {
        let Some(b) = cx.binding(peer) else {
            self.ev("start_no_session");
            return;
        };
        let b2 = match to {
            Some(t) => match cx.binding(t) {
                Some(b) => Some(b),
                None => {
                    self.ev("start_no_session");
                    return;
                }
            },
            None => None,
        };
        let Some(m) = self.meta.get_mut(&offer) else {
            self.ev("start_no_meta");
            return;
        };
        let gen = [b.generation(), b2.as_ref().map_or(0, |b| b.generation())];
        m.gen = gen;
        let run = self.run.entry(offer).or_default();
        run.reset_attempt();
        run.worker = false;
        run.answered = true;
        run.start = Some(Start {
            attempt: flags.attempt,
            flags,
            resume,
            route,
            at: cx.now(),
            gen,
        });
        self.drive(cx, offer);
    }

    #[allow(clippy::too_many_arguments)]
    fn start_receive(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        entries: Vec<EntryWire>,
        hashes: Vec<[u8; 32]>,
        resume: bool,
        flags: JobFlags,
        route: RouteClass,
    ) {
        let Some(b) = cx.binding(peer) else {
            self.ev("start_no_session");
            let eff = self.mgr.receiver_ready(
                cx.now(),
                offer,
                flags.attempt,
                Err(SetupError::Failed("peer_gone".into())),
            );
            self.run(cx, eff);
            return;
        };
        let gen = b.generation();
        let (purpose, ok) = match self.meta.get_mut(&offer) {
            Some(m) => {
                m.gen[0] = gen;
                (m.purpose, true)
            }
            None => (Purpose::Drop, false),
        };
        if !ok {
            self.ev("start_no_meta");
            return;
        }
        let attempt = flags.attempt;
        let run = self.run.entry(offer).or_default();
        run.reset_attempt();
        // Manifest penerima (untuk kursor progres); validasi murni tanpa I/O.
        if run.manifest.is_none() {
            run.manifest = manifest_of(&entries).ok().map(Arc::new);
        }
        run.start = Some(Start {
            attempt,
            flags: flags.clone(),
            resume: None,
            route,
            at: cx.now(),
            gen: [gen, 0],
        });
        if resume {
            // Pekerja lama mungkin masih memegang `Receiver`: ia dihentikan
            // (`reset_attempt`), lalu hasilnya mengembalikan penerima.
            if run.receiver.is_some() && !run.worker {
                self.receiver_ready(cx, offer, attempt);
            } else if run.worker || run.receiver.is_none() {
                run.resume_pending = true;
                if !run.worker {
                    run.resume_pending = false;
                    let eff = self.mgr.receiver_ready(
                        cx.now(),
                        offer,
                        attempt,
                        Err(SetupError::Failed("io".into())),
                    );
                    self.run(cx, eff);
                }
            }
            return;
        }
        let (cache, cache_dir, quota) =
            (self.cache.clone(), self.cache_dir.clone(), self.cache_quota);
        let dir = self.receive_dir.clone();
        let ledger = self.ledger.clone();
        let me = self.me.id;
        cx.spawn(
            "xfer-receiver",
            Box::new(move |tx| {
                let res = (|| -> io::Result<(Receiver, Option<PathBuf>, Option<PathBuf>)> {
                    if flags.is_cancelled() {
                        return Err(cancelled());
                    }
                    let manifest = manifest_of(&entries)?;
                    if purpose == Purpose::Clipboard {
                        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.is_none() {
                            *guard = Some(Cache::open(&cache_dir, quota)?);
                        }
                        let c = guard.as_mut().expect("dibuka di atas");
                        let dest = c.reserve(offer, manifest.total_file_bytes(), Instant::now())?;
                        match Receiver::begin(&dest, manifest, hashes, MAX_TOTAL_BYTES) {
                            Ok(r) => Ok((r, Some(dest), None)),
                            Err(e) => {
                                let _ = c.revoke(offer);
                                Err(e)
                            }
                        }
                    } else {
                        let (dir, batches) = ledger.activate(&dir, me)?;
                        for batch in batches {
                            let _ = sweep_batch(&dir, &batch);
                        }
                        let dest = prepare_receive_dir(&dir)?;
                        check_free_space(&dest, manifest.total_file_bytes())?;
                        let r = Receiver::begin_recorded(
                            &dest,
                            manifest,
                            hashes,
                            MAX_TOTAL_BYTES,
                            |name, id| ledger.note(&dir, me, &dest, name, id()?),
                        )?;
                        Ok((r, None, Some(dest)))
                    }
                })();
                tx.send(Box::new(Job::ReceiverReady {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    /// Penerima siap: laporkan posisi ke mgr (yang mengirim `TransferAnswer`).
    fn receiver_ready(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, attempt: u64) {
        let Some(run) = self.run.get_mut(&offer) else {
            return;
        };
        let Some(pos) = run.receiver.as_ref().map(|r| r.position()) else {
            return;
        };
        run.answered = true;
        let wire = transfer_channel::resume_to_wire(pos);
        let eff = self.mgr.receiver_ready(cx.now(), offer, attempt, Ok(wire));
        self.run(cx, eff);
        self.drive(cx, offer);
    }

    fn start_publish(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        actions: Vec<(u32, PublishAction)>,
    ) {
        let Some(run) = self.run.get_mut(&offer) else {
            let eff = self.mgr.publish_failed(cx.now(), offer, "io".into());
            self.run(cx, eff);
            return;
        };
        let Some(mut receiver) = run.receiver.take() else {
            let eff = self.mgr.publish_failed(cx.now(), offer, "io".into());
            self.run(cx, eff);
            return;
        };
        let generation = self.meta[&offer].gen[0];
        let attempt = run.start.as_ref().map_or(0, |s| s.attempt);
        run.tops = receiver.top_level();
        let cancel = run
            .start
            .as_ref()
            .map(|s| s.flags.cancel.clone())
            .unwrap_or_default();
        cx.spawn(
            "xfer-publish",
            Box::new(move |tx| {
                let res = receiver.publish_entries(&actions, || {
                    if cancel.load(Ordering::SeqCst) {
                        Err(cancelled())
                    } else {
                        Ok(())
                    }
                });
                tx.send(Box::new(Job::Published {
                    cancel,
                    generation,
                    attempt,
                    offer,
                    peer,
                    receiver,
                    res,
                }));
            }),
        );
    }

    fn cleanup(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        reason: crate::transfer_mgr::CleanupReason,
    ) {
        use crate::transfer_mgr::CleanupReason::Completed;
        self.parked.retain(|p| p.offer != offer);
        // Manifest relay tidak dibutuhkan lagi; Meta tetap hidup selama tampilan (prune).
        if let Some(m) = self.meta.get_mut(&offer) {
            m.entries = None;
        }
        let purpose = self.meta.get(&offer).map(|m| m.purpose);
        if let Some(mut run) = self.run.remove(&offer) {
            for h in run.handles.drain(..) {
                let _ = h.shutdown();
            }
            if let Some(r) = run.receiver.take() {
                if reason == Completed {
                    drop(r);
                } else {
                    self.dispose(cx, offer, r);
                }
            }
        }
        self.manifest_queue.retain(|(id, _, _)| *id != offer);
        if purpose == Some(Purpose::Clipboard) && reason == Completed {
            self.bridges.push(Bridge::Done(offer));
        }
        if purpose == Some(Purpose::Clipboard) && reason != Completed {
            self.bridges.push(Bridge::Failed { from: peer, offer });
        }
    }

    /// Hapus staging `Receiver` yatim di pekerja (disk) dan cabut entri cache.
    fn dispose(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, receiver: Receiver) {
        let cache = self.cache.clone();
        let clip = self
            .meta
            .get(&offer)
            .is_some_and(|m| m.purpose == Purpose::Clipboard);
        cx.spawn(
            "xfer-cleanup",
            Box::new(move |_tx| {
                let _ = receiver.cancel();
                if clip {
                    if let Some(c) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                        let _ = c.revoke(offer);
                    }
                }
            }),
        );
    }

    // ------------------------------------------------------------ kanal data

    /// Jalankan langkah berikut jalur data tawaran: dial (bila pembuka), ambil dari
    /// parkir, atau mulai pekerja bila semua prasyarat ada.
    fn drive(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
        let (kind, peer, peer2) = match self.meta.get(&offer) {
            Some(m) => (m.kind, m.peer, m.peer2),
            None => return,
        };
        let Some(run) = self.run.get(&offer) else {
            return;
        };
        let (Some(start), false) = (run.start.clone(), run.worker) else {
            return;
        };
        let ready = match kind {
            Kind::Out | Kind::Relay => run.answered,
            Kind::In => run.answered && run.receiver.is_some(),
        };
        if !ready {
            return;
        }
        let legs: Vec<(usize, DeviceId)> = match (kind, peer2) {
            (Kind::Relay, Some(p2)) => vec![(0, peer), (1, p2)],
            _ => vec![(0, peer)],
        };
        for &(leg, p) in &legs {
            let have = self.run[&offer].legs[leg].conn.is_some();
            let dialing = self.run[&offer].legs[leg].dialing;
            if have || dialing {
                continue;
            }
            if let Some(k) = self.take_parked(offer, p) {
                self.ev("unparked");
                if let Some(r) = self.run.get_mut(&offer) {
                    r.legs[leg].conn = Some(k.conn);
                }
            } else if cx.data_dialer(p).is_some() {
                self.spawn_dial(cx, offer, p, leg, &start);
            }
            // Selain itu: sisi ini penerima koneksi; tunggu `on_data_connection`.
        }
        let all = legs
            .iter()
            .all(|&(leg, _)| self.run[&offer].legs[leg].conn.is_some());
        if all {
            match kind {
                Kind::Out => self.spawn_send(cx, offer, &start),
                Kind::In => self.spawn_receive(cx, offer, &start),
                Kind::Relay => self.spawn_relay(cx, offer, &start),
            }
        }
    }

    /// Lepas parkir: HARUS cocok `(offer, peer)` (kait.md M-2 #8); offer relay yang
    /// sama punya satu koneksi per kaki.
    fn take_parked(&mut self, offer: OfferId, peer: DeviceId) -> Option<Parked> {
        let pos = self
            .parked
            .iter()
            .position(|k| k.offer == offer && k.peer == peer)?;
        Some(self.parked.remove(pos))
    }

    fn spawn_dial(
        &mut self,
        cx: &mut HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        leg: usize,
        start: &Start,
    ) {
        let (Some(dialer), Some(b)) = (cx.data_dialer(peer), cx.binding(peer)) else {
            return;
        };
        let (gen, attempt, flags) = (b.generation(), start.attempt, start.flags.clone());
        if let Some(r) = self.run.get_mut(&offer) {
            r.legs[leg].dialing = true;
        }
        cx.spawn(
            "xfer-dial",
            Box::new(move |tx| {
                // N-2: batal dicek tepat sebelum dial.
                let res = if flags.is_cancelled() {
                    Err(cancelled())
                } else {
                    dialer.open(offer)
                };
                tx.send(Box::new(Job::Dialed {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    fn take_conn(&mut self, offer: OfferId, leg: usize) -> Option<(Connection, ShutdownHandle)> {
        let run = self.run.get_mut(&offer)?;
        let conn = run.legs[leg].conn.take()?;
        match conn.shutdown_handle() {
            Ok(h) => Some((conn, h)),
            Err(_) => None,
        }
    }

    fn fail(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, attempt: u64, f: DataFailure) {
        let eff = self.mgr.data_failed(cx.now(), offer, attempt, f);
        self.run(cx, eff);
    }

    fn spawn_send(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, start: &Start) {
        let peer = self.meta[&offer].peer;
        let run = &self.run[&offer];
        let (Some(manifest), Some(source), Some(binding)) =
            (run.manifest.clone(), run.source.clone(), cx.binding(peer))
        else {
            self.ev("send_not_ready");
            self.fail(cx, offer, start.attempt, DataFailure::Fatal("io".into()));
            return;
        };
        let Some((conn, handle)) = self.take_conn(offer, 0) else {
            self.fail(cx, offer, start.attempt, DataFailure::Disconnected);
            return;
        };
        let gen = binding.generation();
        let run = self.run.get_mut(&offer).expect("ada");
        run.handles.push(handle);
        run.worker = true;
        let (flags, attempt, resume) = (start.flags.clone(), start.attempt, start.resume);
        let base = bytes_before(&manifest, resume);
        let bucket = self.bucket(peer);
        let auth = authorizer(vec![binding], flags.clone());
        cx.spawn(
            "xfer-send",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt);
                let mut sent = 0u64;
                let res = transfer_channel::send_with(
                    conn,
                    &manifest,
                    |i, _| source.open(i),
                    transfer_channel::resume_from_wire(resume),
                    auth,
                    |n| {
                        let wait = bucket.lock().unwrap_or_else(|e| e.into_inner()).reserve(
                            Instant::now(),
                            n as u64,
                            flags.is_throttled(),
                        );
                        pace_sleep(wait, &flags)?;
                        sent += n as u64;
                        report.at(base + sent);
                        Ok(())
                    },
                );
                tx.send(Box::new(Job::Sent {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    fn spawn_receive(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, start: &Start) {
        let peer = self.meta[&offer].peer;
        let Some(binding) = cx.binding(peer) else {
            self.ev("receive_no_session");
            return;
        };
        let Some((conn, handle)) = self.take_conn(offer, 0) else {
            self.fail(cx, offer, start.attempt, DataFailure::Disconnected);
            return;
        };
        let run = self.run.get_mut(&offer).expect("ada");
        let Some(mut receiver) = run.receiver.take() else {
            return;
        };
        run.handles.push(handle);
        run.worker = true;
        let gen = binding.generation();
        let (flags, attempt) = (start.flags.clone(), start.attempt);
        let pos = transfer_channel::resume_to_wire(receiver.position());
        let cursor = run.manifest.as_ref().map(|m| Cursor::new(m, pos));
        let mut auth = authorizer(vec![binding], flags);
        cx.spawn(
            "xfer-receive",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt);
                let (mut calls, mut cursor) = (0u64, cursor);
                let res = transfer_channel::receive(conn, &mut receiver, || {
                    // `receive` memanggil authorize dua kali per frame (sebelum baca dan
                    // sesudah baca): setengahnya = frame yang sudah tiba.
                    calls += 1;
                    if let Some(c) = cursor.as_mut() {
                        let done = c.step_to(calls / 2);
                        report.at(done);
                    }
                    auth()
                });
                tx.send(Box::new(Job::Received {
                    offer,
                    peer,
                    gen,
                    attempt,
                    receiver,
                    res,
                }));
            }),
        );
    }

    fn spawn_relay(&mut self, cx: &mut HookCtx<'_>, offer: OfferId, start: &Start) {
        let (peer, to, entries) = {
            let m = &self.meta[&offer];
            (m.peer, m.peer2, m.entries.clone())
        };
        let (Some(to), Some(entries)) = (to, entries) else {
            return;
        };
        let (Some(b1), Some(b2)) = (cx.binding(peer), cx.binding(to)) else {
            self.ev("relay_no_session");
            return;
        };
        let Ok(manifest) = manifest_of(&entries) else {
            self.fail(
                cx,
                offer,
                start.attempt,
                DataFailure::Fatal("invalid_manifest".into()),
            );
            return;
        };
        let (Some((from_conn, h1)), Some((to_conn, h2))) =
            (self.take_conn(offer, 0), self.take_conn(offer, 1))
        else {
            self.fail(cx, offer, start.attempt, DataFailure::Disconnected);
            return;
        };
        let run = self.run.get_mut(&offer).expect("ada");
        run.handles.extend([h1, h2]);
        run.worker = true;
        let gen = b1.generation();
        let (flags, attempt, resume) = (start.flags.clone(), start.attempt, start.resume);
        let base = bytes_before(&manifest, resume);
        let bucket = self.bucket(to);
        let auth = authorizer(vec![b1, b2], flags.clone());
        cx.spawn(
            "xfer-relay",
            Box::new(move |tx| {
                let mut report = Reporter::new(tx.clone(), offer, peer, gen, attempt);
                let mut moved = 0u64;
                let res = transfer_channel::relay_with(
                    from_conn,
                    to_conn,
                    &manifest,
                    transfer_channel::resume_from_wire(resume),
                    auth,
                    |n| {
                        // lease kaki penerima (`to`) menentukan `is_throttled`.
                        let wait = bucket.lock().unwrap_or_else(|e| e.into_inner()).reserve(
                            Instant::now(),
                            n as u64,
                            flags.is_throttled(),
                        );
                        pace_sleep(wait, &flags)?;
                        moved += n as u64;
                        report.at(base + moved);
                        Ok(())
                    },
                );
                tx.send(Box::new(Job::Relayed {
                    offer,
                    peer,
                    gen,
                    attempt,
                    res,
                }));
            }),
        );
    }

    /// Koneksi data masuk dari `peer` (kewajiban M-2, kait.md). Gagal validasi ->
    /// `conn` dijatuhkan (ditutup), tidak diparkir, tidak diikat.
    pub fn on_data_connection(
        &mut self,
        cx: &mut HookCtx<'_>,
        peer: DeviceId,
        offer: OfferId,
        conn: Connection,
    ) {
        // Arah D-13: koneksi masuk sah hanya bila sisi ini BUKAN pembuka untuk `peer`.
        if cx.data_dialer(peer).is_some() {
            self.ev("reject_direction");
            return;
        }
        let Some(binding) = cx.binding(peer) else {
            self.ev("reject_no_session");
            return;
        };
        match self.meta.get(&offer) {
            None => {
                self.ev("reject_unknown");
                return;
            }
            Some(m) if !m.involves(peer) => {
                self.ev("reject_owner");
                return;
            }
            Some(m) => {
                // generasi saat tawaran terakhir dikonfirmasi di sesi (`m.gen`:
                // `remember`, kirim ulang `TransferOffer`, `StartX`; `session` tidak
                // menyamakannya). Koneksi untuk tawaran yang sudah dikirim ulang di sesi
                // baru sah walau `StartSend` baru belum ada (ikat-lalu-parkir, D-13).
                let leg = m.leg(peer).unwrap_or(0);
                let want = m.gen[leg];
                if want != binding.generation() {
                    self.ev("reject_stale");
                    return;
                }
            }
        }
        // B-2(b): batas bind serentak milik kait; penuh -> tutup, tawaran TIDAK terpakai
        // (dicek sebelum klaim).
        if self.binds >= MAX_BINDS {
            self.ev("bind_full");
            return;
        }
        match self.mgr.claim_data_connection(cx.now(), peer, offer) {
            Ok(_role) => {}
            Err(DataReject::Unknown) => {
                self.ev("reject_unknown");
                return;
            }
            Err(DataReject::BadState) => {
                self.ev("reject_state");
                return;
            }
            Err(DataReject::AlreadyClaimed) => {
                self.ev("reject_reused");
                return;
            }
            Err(DataReject::Expired) => {
                self.ev("reject_expired");
                return;
            }
        }
        let gen = binding.generation();
        let io_timeout = crate::routes::params(
            cx.route_class(peer).unwrap_or(RouteClass::Fast),
            &self.limits,
        )
        .data_io_timeout;
        let cancel = self.cancel_flag(offer);
        let mut conn = conn;
        self.binds += 1;
        self.ev("bind_start");
        cx.spawn(
            "xfer-bind",
            Box::new(move |tx| {
                // N-2: batal dicek tepat sebelum bind. Pekerja SELALU mengirim `Bound`
                // (juga saat gagal): itulah yang menurunkan penghitung `binds`.
                let res = if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
                    Err(cancelled())
                } else {
                    conn.bind_data_with(&binding, offer)
                        .map_err(|e| io::Error::other(e.to_string()))
                        // setelah terikat, tenggat per frame = kelas rute.
                        .and_then(|()| conn.set_io_timeout(io_timeout))
                        .map(|()| conn)
                };
                tx.send(Box::new(Job::Bound {
                    offer,
                    peer,
                    gen,
                    res,
                }));
            }),
        );
    }

    fn cancel_flag(&self, offer: OfferId) -> Option<Arc<AtomicBool>> {
        let run = self.run.get(&offer)?;
        run.start
            .as_ref()
            .map(|s| s.flags.cancel.clone())
            .or_else(|| run.cancel0.clone())
    }

    fn park(&mut self, cx: &HookCtx<'_>, offer: OfferId, peer: DeviceId, conn: Connection) {
        let of_peer = self.parked.iter().filter(|p| p.peer == peer).count();
        if of_peer < MAX_PARKED_PER_PEER && self.parked.len() < MAX_PARKED_TOTAL {
            self.parked.push(Parked {
                offer,
                peer,
                conn,
                since: cx.now(),
            });
            self.ev("parked");
        } else {
            self.ev("park_full_dropped");
        }
    }

    // ------------------------------------------------------------ hasil pekerja

    /// Sesi kendali `peer` masih hidup dengan generasi `gen`.
    fn session_ok(cx: &HookCtx<'_>, peer: DeviceId, gen: u64) -> bool {
        cx.binding(peer)
            .is_some_and(|b| b.is_alive() && b.generation() == gen)
    }

    /// B-1: pekerja percobaan berjalan tuntas; tidak ada lagi koneksi data yang
    /// ditunggu (pengawas `DATA_WAIT` hanya untuk percobaan yang belum berjalan).
    fn mark_finished(&mut self, offer: OfferId) {
        if let Some(r) = self.run.get_mut(&offer) {
            r.finished = true;
        }
    }

    /// Percobaan `attempt` masih yang berlaku untuk `offer` dan sesi `peer`/`gen` hidup.
    fn fresh(
        &self,
        cx: &HookCtx<'_>,
        offer: OfferId,
        peer: DeviceId,
        gen: u64,
        attempt: u64,
    ) -> bool {
        self.meta.get(&offer).is_some_and(|m| m.involves(peer))
            && self
                .run
                .get(&offer)
                .and_then(|r| r.start.as_ref())
                .is_some_and(|s| s.attempt == attempt)
            && Self::session_ok(cx, peer, gen)
    }

    /// `Err(job)` bila bukan job transfer.
    pub fn on_job(
        &mut self,
        cx: &mut HookCtx<'_>,
        job: Box<dyn Any + Send>,
    ) -> Result<(), Box<dyn Any + Send>> {
        let job = *job.downcast::<Job>()?;
        let now = cx.now();
        match job {
            Job::Manifest { offer, gen, res } => {
                self.workers.remove(&offer);
                while let Some((next, paths, cancel)) = self.manifest_queue.pop_front() {
                    if !cancel.load(Ordering::Acquire) {
                        self.start_manifest(cx, next, paths, cancel);
                        break;
                    }
                }
                if self.meta.get(&offer).is_some_and(|m| {
                    m.purpose == Purpose::Clipboard && !Self::session_ok(cx, m.peer, gen)
                }) {
                    return Ok(());
                }
                let Some(run) = self
                    .run
                    .get_mut(&offer)
                    .filter(|_| self.meta.contains_key(&offer))
                else {
                    self.ev("stale_manifest");
                    return Ok(());
                };
                let outcome = match res {
                    Ok((manifest, hashes, source)) => {
                        let skipped = source.skipped().len();
                        if skipped > 0 {
                            cx.emit(EngineEvent::Notice {
                                code: "files_skipped",
                                message: format!(
                                    "Skipped {skipped} symbolic links or special files."
                                ),
                            });
                        }
                        run.manifest = Some(Arc::new(manifest.clone()));
                        run.source = Some(Arc::new(source));
                        ManifestOutcome::Ready { manifest, hashes }
                    }
                    Err(e) if is_source_changed(&e) => ManifestOutcome::SourceChanged,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        self.ev("manifest_cancelled");
                        return Ok(());
                    }
                    Err(e) => ManifestOutcome::Failed(match e.kind() {
                        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => {
                            "invalid_manifest".into()
                        }
                        _ => "io".into(),
                    }),
                };
                let eff = self.mgr.manifest_ready(now, offer, outcome);
                self.run(cx, eff);
            }
            Job::ReceiverReady {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                if !self.fresh(cx, offer, peer, gen, attempt) {
                    self.ev("stale_receiver");
                    if let Ok((r, _, _)) = res {
                        self.dispose(cx, offer, r);
                    }
                    return Ok(());
                }
                match res {
                    Ok((receiver, dir, saved)) => {
                        if let Some(run) = self.run.get_mut(&offer) {
                            run.receiver = Some(receiver);
                            run.cache_dir = dir;
                        }
                        if let (Some(m), Some(saved)) = (self.meta.get_mut(&offer), saved) {
                            m.saved_dir = Some(saved);
                        }
                        self.receiver_ready(cx, offer, attempt);
                    }
                    Err(e) => {
                        let err = if e.kind() == io::ErrorKind::StorageFull
                            || e.kind() == io::ErrorKind::QuotaExceeded
                        {
                            SetupError::NoSpace
                        } else {
                            SetupError::Failed("io".into())
                        };
                        let eff = self.mgr.receiver_ready(now, offer, attempt, Err(err));
                        self.run(cx, eff);
                    }
                }
            }
            Job::Dialed {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                // Hasil dial basi (generasi/percobaan/tawaran berganti): `res` dijatuhkan,
                // koneksi ditutup.
                if !self.fresh(cx, offer, peer, gen, attempt) {
                    self.ev("stale_dialed");
                    return Ok(());
                }
                let leg = self.meta[&offer].leg(peer).unwrap_or(0);
                if let Some(r) = self.run.get_mut(&offer) {
                    r.legs[leg].dialing = false;
                }
                match res {
                    Ok(conn) => {
                        if let Some(r) = self.run.get_mut(&offer) {
                            r.legs[leg].conn = Some(conn);
                        }
                        self.drive(cx, offer);
                    }
                    Err(_) => {
                        self.ev("dial_err");
                        self.fail(cx, offer, attempt, DataFailure::Disconnected);
                    }
                }
            }
            Job::Bound {
                offer,
                peer,
                gen,
                res,
            } => {
                // Selalu turunkan: sukses, gagal, maupun basi (B-2(b)).
                self.binds = self.binds.saturating_sub(1);
                let ok = self.meta.get(&offer).is_some_and(|m| m.involves(peer))
                    && (self.run.contains_key(&offer)
                        || self.meta.get(&offer).is_some_and(|m| m.kind == Kind::Relay))
                    && Self::session_ok(cx, peer, gen);
                let (true, Ok(conn)) = (ok, res) else {
                    self.ev("stale_bound");
                    return Ok(());
                };
                self.ev("bound_ok");
                let leg = self.meta[&offer].leg(peer).unwrap_or(0);
                let ready = self
                    .run
                    .get(&offer)
                    .is_some_and(|r| r.start.is_some() && r.answered);
                if ready {
                    if let Some(r) = self.run.get_mut(&offer) {
                        r.legs[leg].conn = Some(conn);
                    }
                    self.drive(cx, offer);
                } else {
                    // Ikat-lalu-parkir: jawaban/penerima belum siap.
                    self.park(cx, offer, peer, conn);
                }
            }
            Job::Progress {
                offer,
                peer,
                gen,
                attempt,
                done,
            } => {
                if self.fresh(cx, offer, peer, gen, attempt) {
                    let eff = self.mgr.progress(now, offer, attempt, done);
                    self.run(cx, eff);
                }
            }
            Job::Sent {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                let live = self.fresh(cx, offer, peer, gen, attempt);
                if let Some(r) = self.run.get_mut(&offer) {
                    if r.start.as_ref().is_some_and(|s| s.attempt == attempt) {
                        r.worker = false;
                    }
                }
                match (res, live) {
                    (Ok(()), true) => {
                        self.mark_finished(offer);
                        self.ev("sent_ok");
                    }
                    (Ok(()), false) => self.ev("sent_ok_stale"),
                    (Err(_), false) => self.ev("stale_sent"),
                    (Err(e), true) => {
                        if e.kind() == io::ErrorKind::Interrupted {
                            self.ev("send_cancelled");
                        } else {
                            self.ev("sent_err");
                            self.fail(cx, offer, attempt, classify_send(&e));
                        }
                    }
                }
            }
            Job::Received {
                offer,
                peer,
                gen,
                attempt,
                receiver,
                res,
            } => {
                // `Receiver` selalu dikembalikan ke keadaan (resume memakainya lagi);
                // tanpa tawaran lagi, staging dihapus.
                let live = self.fresh(cx, offer, peer, gen, attempt);
                match self.run.get_mut(&offer) {
                    Some(run) => {
                        run.receiver = Some(receiver);
                        // Pekerja terima selalu tunggal per tawaran dan baru kembali bila
                        // ia selesai: bendera SELALU diturunkan, juga untuk hasil sesi mati
                        // (kembali sebelum `StartReceive{resume}` tiba). Dulu hanya bila
                        // `live`, sehingga resume menunggu pekerja yang sudah kembali
                        // selamanya (transfer macet di `Offered`).
                        run.worker = false;
                    }
                    None => {
                        self.dispose(cx, offer, receiver);
                        self.ev("received_orphan");
                        return Ok(());
                    }
                }
                let resumed = self
                    .run
                    .get_mut(&offer)
                    .is_some_and(|r| std::mem::take(&mut r.resume_pending));
                if resumed {
                    let a = self.run[&offer].start.as_ref().map(|s| s.attempt);
                    if let Some(a) = a {
                        self.receiver_ready(cx, offer, a);
                    }
                }
                if !live {
                    self.ev("stale_received");
                    return Ok(());
                }
                match res {
                    Ok(()) => {
                        self.mark_finished(offer);
                        self.ev("received_ok");
                        let eff = self.mgr.receive_complete(now, offer, attempt);
                        self.run(cx, eff);
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        self.ev("receive_cancelled");
                    }
                    Err(e) => {
                        self.ev("received_err");
                        let mut failure = classify_receive(&e);
                        // Penerima yang sudah dibatalkan (galat disk) tidak bisa dilanjutkan:
                        // mengirim ulang hanya akan berputar sampai anggaran coba-ulang habis.
                        let invalidated = self
                            .run
                            .get(&offer)
                            .and_then(|r| r.receiver.as_ref())
                            .is_some_and(|r| r.position().is_none() && !r.is_complete());
                        if invalidated && matches!(failure, DataFailure::Disconnected) {
                            failure = DataFailure::Fatal("io".into());
                        }
                        self.fail(cx, offer, attempt, failure);
                    }
                }
            }
            Job::Relayed {
                offer,
                peer,
                gen,
                attempt,
                res,
            } => {
                let live = self.fresh(cx, offer, peer, gen, attempt);
                if let Some(r) = self.run.get_mut(&offer) {
                    if r.start.as_ref().is_some_and(|s| s.attempt == attempt) {
                        r.worker = false;
                    }
                }
                match (res, live) {
                    (Ok(_), true) => {
                        self.mark_finished(offer);
                        self.ev("relayed_ok");
                    }
                    (Ok(_), false) => self.ev("relayed_ok"),
                    (Err(_), false) => self.ev("stale_relayed"),
                    (Err(e), true) => {
                        if e.kind() != io::ErrorKind::Interrupted {
                            self.ev("relay_err");
                            // Relay putus: gagal bersih (`relay_broken`), tanpa resume.
                            self.fail(cx, offer, attempt, DataFailure::Disconnected);
                        }
                    }
                }
            }
            Job::Published {
                cancel,
                generation,
                attempt,
                offer,
                peer,
                receiver,
                res,
            } => {
                let known = self
                    .cancel_flag(offer)
                    .is_some_and(|flag| Arc::ptr_eq(&cancel, &flag))
                    && self.meta.get(&offer).is_some_and(|m| {
                        m.purpose != Purpose::Clipboard
                            || (!cancel.load(Ordering::Acquire)
                                && self.fresh(cx, offer, peer, generation, attempt))
                    });
                if (!known || res.is_err())
                    && self
                        .meta
                        .get(&offer)
                        .is_some_and(|m| m.purpose == Purpose::Drop)
                {
                    self.mgr.interrupted_publication(
                        offer,
                        &cancel,
                        receiver.top_level(),
                        receiver.outcomes(),
                    );
                }
                let Some(run) = self.run.get_mut(&offer).filter(|_| known) else {
                    self.dispose(cx, offer, receiver);
                    self.ev("published_orphan");
                    return Ok(());
                };
                run.receiver = Some(receiver);
                let tops = run.tops.clone();
                let dir = run.cache_dir.clone();
                match res {
                    Ok(results) => {
                        let clip = self.meta[&offer].purpose == Purpose::Clipboard;
                        if clip {
                            self.clip_result(offer, peer, &tops, dir, &results);
                        }
                        let clip_failed = clip
                            && (results.len() != tops.len()
                                || results
                                    .iter()
                                    .any(|(_, o)| !matches!(o, PublishOutcome::Published { .. })));
                        let eff = if clip_failed {
                            self.mgr.publish_failed(now, offer, "io".into())
                        } else {
                            self.mgr.publish_finished(now, offer, results)
                        };
                        self.run(cx, eff);
                    }
                    Err(e) => {
                        self.ev("publish_err");
                        let clipboard = self.meta[&offer].purpose == Purpose::Clipboard;
                        if clipboard {
                            self.bridges.push(Bridge::Failed { from: peer, offer });
                        }
                        let why = if e.kind() == io::ErrorKind::Unsupported {
                            let message = if clipboard {
                                "The clipboard cache cannot safely save these files. Try sending them from Files instead."
                            } else {
                                "This volume cannot safely save the transfer. Choose a different receive folder and send the files again."
                            };
                            cx.emit(EngineEvent::Notice {
                                code: "files_publish_unsupported",
                                message: message.into(),
                            });
                            "unsafe_volume"
                        } else {
                            "io"
                        };
                        let eff = self.mgr.publish_failed(now, offer, why.into());
                        self.run(cx, eff);
                    }
                }
            }
        }
        Ok(())
    }

    /// Clipboard-file: semua entri terbit -> `files_ready` dengan jalur di `Cache`.
    fn clip_result(
        &mut self,
        offer: OfferId,
        from: DeviceId,
        tops: &[(u32, String)],
        dir: Option<PathBuf>,
        results: &[(u32, PublishOutcome)],
    ) {
        let paths = dir
            .filter(|_| !tops.is_empty() && results.len() == tops.len())
            .and_then(|d| {
                tops.iter()
                    .zip(results)
                    .map(|((expected, name), (actual, outcome))| match outcome {
                        PublishOutcome::Published { renamed } if expected == actual => {
                            Some(d.join(renamed.as_ref().unwrap_or(name)))
                        }
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
            });
        if let Some(paths) = paths {
            self.bridges.push(Bridge::Ready { from, offer, paths });
            self.published_cache.push(offer);
        } else {
            self.bridges.push(Bridge::Failed { from, offer });
        }
    }

    pub(super) fn release_unused_cache(
        &mut self,
        now: Instant,
        mut in_use: impl FnMut(OfferId) -> bool,
    ) {
        if self.published_cache.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.cache.try_lock() {
            self.published_cache.retain(|&offer| {
                if in_use(offer) {
                    return true;
                }
                if let Some(cache) = guard.as_mut() {
                    cache.release(offer, now);
                }
                false
            });
        }
    }

    // ------------------------------------------------------------ jam

    pub(super) fn has_pending_sweep(&self) -> bool {
        self.startup_sweep.is_some()
    }

    pub fn tick(&mut self, cx: &mut HookCtx<'_>, now: Instant) {
        if let Some((dir, batches)) = self.startup_sweep.take() {
            schedule_sweep(cx, dir, batches);
        }
        let eff = self.mgr.tick(now);
        self.run(cx, eff);
        // Parkir kedaluwarsa (TTL).
        let before = self.parked.len();
        self.parked
            .retain(|p| now.saturating_duration_since(p.since) < PARK_TTL);
        if self.parked.len() != before {
            self.ev("park_expired");
        }
        // Koneksi data yang tak kunjung tiba setelah StartX: gagal (suspend/relay putus).
        let stuck: Vec<(OfferId, u64)> = self
            .run
            .iter()
            .filter_map(|(o, r)| {
                let s = r.start.as_ref()?;
                (!r.worker
                    && !r.finished
                    && r.answered
                    && now.saturating_duration_since(s.at) >= DATA_WAIT)
                    .then_some((*o, s.attempt))
            })
            .collect();
        for (offer, attempt) in stuck {
            if let Some(s) = self.run.get_mut(&offer).and_then(|r| r.start.as_mut()) {
                s.at = now;
            }
            self.ev("data_wait_timeout");
            self.fail(cx, offer, attempt, DataFailure::Disconnected);
        }
        // Sapuan cache (disk) di pekerja.
        if self
            .last_sweep
            .is_none_or(|t| now.saturating_duration_since(t) >= SWEEP_EVERY)
        {
            self.last_sweep = Some(now);
            if self.cache.try_lock().is_ok_and(|g| g.is_some()) {
                let cache = self.cache.clone();
                cx.spawn(
                    "xfer-sweep",
                    Box::new(move |_tx: JobTx| {
                        if let Some(c) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                            let _ = c.sweep(Instant::now());
                        }
                    }),
                );
            }
        }
        self.watch_phases(cx, now);
        self.prune(now);
    }

    /// batalkan fase yang terlalu lama tanpa tenggat di mgr.
    fn watch_phases(&mut self, cx: &mut HookCtx<'_>, now: Instant) {
        use crate::engine::api::TransferDirection::{Receive, Send};
        let mut expired: Vec<(OfferId, u8)> = Vec::new();
        let mut seen: Vec<OfferId> = Vec::new();
        for v in self.mgr.views() {
            let (kind, limit) = match (v.direction, &v.state) {
                (Receive, TransferState::Verified) => (2, PUBLISH_TIMEOUT),
                (Send, TransferState::Verified) => (3, VERIFIED_TIMEOUT),
                _ => continue,
            };
            seen.push(v.offer);
            let since = match self.watch.get(&v.offer) {
                Some((k, t)) if *k == kind => *t,
                _ => {
                    self.watch.insert(v.offer, (kind, now));
                    now
                }
            };
            if now.saturating_duration_since(since) >= limit {
                expired.push((v.offer, kind));
            }
        }
        self.watch.retain(|o, _| seen.contains(o));
        for (offer, kind) in expired {
            self.watch.remove(&offer);
            self.ev("phase_timeout");
            let eff = match kind {
                // Penerbitan macet: `Failed{expired}` + `TransferCancel{Error}` + Cleanup.
                2 => self.mgr.publish_failed(now, offer, "expired".into()),
                // Sender is still waiting for TransferDone.
                _ => self.mgr.cancel(now, offer),
            };
            self.run(cx, eff);
        }
    }

    /// Buang info tawaran yang tak lagi tampil, tak aktif, dan sudah lama.
    fn prune(&mut self, now: Instant) {
        self.meta.retain(|o, m| {
            self.mgr.offer_record(o).is_some()
                || self.run.contains_key(o)
                || now.saturating_duration_since(m.at) < META_TTL
        });
    }
}

fn hex8(id: DeviceId) -> String {
    id.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// Laporan progres pekerja ke `on_job` (<= 4 Hz).
struct Reporter {
    tx: JobTx,
    offer: OfferId,
    peer: DeviceId,
    gen: u64,
    attempt: u64,
    last: Option<Instant>,
}

impl Reporter {
    fn new(tx: JobTx, offer: OfferId, peer: DeviceId, gen: u64, attempt: u64) -> Self {
        Reporter {
            tx,
            offer,
            peer,
            gen,
            attempt,
            last: None,
        }
    }

    fn at(&mut self, done: u64) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < PROGRESS_EVERY)
        {
            return;
        }
        self.last = Some(now);
        self.tx.send(Box::new(Job::Progress {
            offer: self.offer,
            peer: self.peer,
            gen: self.gen,
            attempt: self.attempt,
            done,
        }));
    }
}

/// Alat bantu tes (juga dipakai tes koordinator).
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::engine::api::{DataDialer, HookHost};
    use crate::link::SendError;
    use crate::ports::ClipboardBackend;
    use crate::testkit::MemoryClipboard;
    use std::sync::mpsc;
    use std::sync::Weak;

    use crate::ports::{ClipCaps, ClipMeta, ClipRead, ClipWriteError};
    pub struct BusyClipboard(pub MemoryClipboard, pub Arc<AtomicBool>);
    impl ClipboardBackend for BusyClipboard {
        fn caps(&self) -> ClipCaps {
            self.0.caps()
        }
        fn change_token(&self) -> u64 {
            self.0.change_token()
        }
        fn peek(&self) -> io::Result<ClipMeta> {
            self.0.peek()
        }
        fn read(&self) -> io::Result<ClipRead> {
            if self.1.load(Ordering::Relaxed) {
                Err(io::ErrorKind::WouldBlock.into())
            } else {
                self.0.read()
            }
        }
        fn write_text(&mut self, t: &str, e: u64) -> Result<u64, ClipWriteError> {
            self.0.write_text(t, e)
        }
        fn write_files(&mut self, p: &[PathBuf], e: u64) -> Result<u64, ClipWriteError> {
            if self.1.load(Ordering::Relaxed) {
                return Err(ClipWriteError::Io(io::ErrorKind::WouldBlock.into()));
            }
            self.0.write_files(p, e)
        }
        fn clear_if_token(&mut self, t: u64) -> io::Result<bool> {
            self.0.clear_if_token(t)
        }
    }
    pub type Held = (String, Box<dyn FnOnce(JobTx) + Send>);

    pub struct PeerCfg {
        pub life: Arc<()>,
        pub gen: u64,
        pub caps: crate::proto::Caps,
        pub perms: Perms,
        pub dialer: bool,
        pub route: RouteClass,
        pub lease: bool,
    }

    /// `HookHost` tiruan: pekerja berjalan inline (`inline`) atau ditahan di `held`.
    pub struct MockHost {
        pub peers: HashMap<DeviceId, PeerCfg>,
        pub sent: Vec<(DeviceId, Message)>,
        pub emitted: Vec<EngineEvent>,
        pub held: Vec<Held>,
        pub inline: bool,
        pub jobs_tx: mpsc::Sender<Box<dyn Any + Send>>,
        pub jobs_rx: mpsc::Receiver<Box<dyn Any + Send>>,
        pub clip: MemoryClipboard,
        pub clip_override: Option<Box<dyn ClipboardBackend>>,
        pub controller: bool,
        pub now: Instant,
    }

    pub fn full_perms() -> Perms {
        Perms {
            control: false,
            broadcast: false,
            clip_read: true,
            clip_write: true,
            files_send: true,
            files_receive: true,
        }
    }

    impl MockHost {
        pub fn new() -> Self {
            let (jobs_tx, jobs_rx) = mpsc::channel();
            MockHost {
                peers: HashMap::new(),
                sent: Vec::new(),
                emitted: Vec::new(),
                held: Vec::new(),
                inline: true,
                jobs_tx,
                jobs_rx,
                clip: MemoryClipboard::new(),
                clip_override: None,
                controller: false,
                now: Instant::now(),
            }
        }

        pub fn add_peer(&mut self, id: DeviceId, gen: u64, dialer: bool) {
            self.peers.insert(
                id,
                PeerCfg {
                    life: Arc::new(()),
                    gen,
                    caps: Default::default(),
                    perms: full_perms(),
                    dialer,
                    route: RouteClass::Fast,
                    lease: false,
                },
            );
        }

        /// Sesi baru untuk `id` dengan generasi `gen` (token umur lama dijatuhkan).
        pub fn reconnect(&mut self, id: DeviceId, gen: u64) {
            if let Some(p) = self.peers.get_mut(&id) {
                p.life = Arc::new(());
                p.gen = gen;
            }
        }

        pub fn drain_jobs(&mut self) -> Vec<Box<dyn Any + Send>> {
            self.jobs_rx.try_iter().collect()
        }

        pub fn events(&self) -> Vec<&EngineEvent> {
            self.emitted.iter().collect()
        }
    }

    impl HookHost for MockHost {
        fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), SendError> {
            if self.peers.contains_key(&peer) {
                self.sent.push((peer, msg));
                Ok(())
            } else {
                Err(SendError::Closed)
            }
        }
        fn data_dialer(&self, peer: DeviceId) -> Option<DataDialer> {
            self.peers
                .get(&peer)
                .filter(|p| p.dialer)
                .map(|_| DataDialer::from_fn(|_| Err(io::ErrorKind::NotConnected.into())))
        }
        fn binding(&self, peer: DeviceId) -> Option<ControlBinding> {
            self.peers.get(&peer).map(|p| {
                let weak: Weak<()> = Arc::downgrade(&p.life);
                ControlBinding::new([7; 32], weak, peer, p.gen)
            })
        }
        fn negotiated_caps(&self, peer: DeviceId) -> crate::proto::Caps {
            self.peers.get(&peer).map(|p| p.caps).unwrap_or_default()
        }
        fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
            self.peers.get(&peer).map(|p| p.route)
        }
        fn emit(&mut self, ev: EngineEvent) {
            self.emitted.push(ev);
        }
        fn perms(&self, peer: DeviceId) -> Option<(Perms, Perms)> {
            self.peers.get(&peer).map(|p| (p.perms, p.perms))
        }
        fn peers(&self) -> Vec<DeviceId> {
            self.peers.keys().copied().collect()
        }
        fn focus(&self) -> crate::proto::FocusView {
            crate::proto::FocusView::Local
        }
        fn is_controller(&self) -> bool {
            self.controller
        }
        fn lease_active(&self, peer: DeviceId) -> bool {
            self.peers.get(&peer).is_some_and(|p| p.lease)
        }
        fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
            self.clip_override.as_deref_mut().unwrap_or(&mut self.clip)
        }
        fn spawn(&mut self, name: &str, job: Box<dyn FnOnce(JobTx) + Send>) {
            if self.inline {
                let tx = self.jobs_tx.clone();
                job(JobTx::new(tx, Arc::new(|| {})));
            } else {
                self.held.push((name.to_owned(), job));
            }
        }
        fn now(&self) -> Instant {
            self.now
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::engine::api::HookCtx;
    use crate::testkit::net::tcp_connection_pair;
    use crate::testkit::TempDir;

    const ME: DeviceId = [1; 32];
    const P: DeviceId = [2; 32];
    const Q: DeviceId = [3; 32];

    /// cek ruang disk sebelum menerima -> `StorageFull` (dipetakan ke `no_space`).
    #[test]
    fn ws4_k2_cancelled_worker_keeps_slot_until_return() {
        let dir = TempDir::new("k2-worker-slot");
        let file = dir.path().join("item");
        std::fs::write(&file, b"item").unwrap();
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.inline = false;
        let mut x = part(dir.path());
        x.limits.max_concurrent_transfers = 1;
        up(&mut x, &mut h, P);
        let first = [15; 16];
        let next = [16; 16];
        assert!(x.send_via(
            &mut HookCtx::new(&mut h),
            P,
            first,
            P,
            vec![file.clone()],
            Purpose::Clipboard
        ));
        x.cancel_clip(&mut HookCtx::new(&mut h), first);
        assert!(x.send_via(
            &mut HookCtx::new(&mut h),
            P,
            next,
            P,
            vec![file],
            Purpose::Clipboard
        ));
        assert_eq!(h.held.len(), 1);
        assert_eq!(x.manifest_queue.len(), 1);
        let tx = JobTx::new(h.jobs_tx.clone(), Arc::new(|| {}));
        let (_, old) = h.held.remove(0);
        old(tx.clone());
        pump(&mut x, &mut h);
        assert_eq!(h.held.len(), 1);
        let (_, new) = h.held.remove(0);
        new(tx);
        pump(&mut x, &mut h);
        assert!(x.workers.is_empty());
        assert!(h
            .sent
            .iter()
            .any(|(_, m)| matches!(m,Message::TransferOffer {offer,..} if *offer==next)));
        assert!(!h
            .sent
            .iter()
            .any(|(_, m)| matches!(m,Message::TransferOffer {offer,..} if *offer==first)));
    }

    #[test]
    fn free_space_check_rejects_offers_larger_than_the_disk() {
        let dir = TempDir::new("ruang");
        check_free_space(dir.path(), 1).expect("1 byte muat");
        let err = check_free_space(dir.path(), u64::MAX).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        // ENOSPC saat menulis juga `no_space`, bukan `io`.
        assert!(matches!(
            classify_receive(&err),
            DataFailure::Fatal(w) if w == "no_space"
        ));
    }

    fn part(dir: &std::path::Path) -> XferPart {
        let settings = Settings::secure_defaults("saya", 1, dir.to_path_buf());
        let cfg = EngineConfig::new("saya", 1, "uji", dir.to_path_buf(), dir.join("cache"));
        XferPart::new(ME, &cfg, &settings)
    }

    fn perms_for(h: &MockHost, p: DeviceId) -> Perms {
        h.peers[&p].perms
    }

    fn up(x: &mut XferPart, h: &mut MockHost, p: DeviceId) {
        let gen = h.peers[&p].gen;
        let perms = perms_for(h, p);
        let mut cx = HookCtx::new(h);
        x.session(&mut cx, p, gen, perms, false);
    }

    fn pump(x: &mut XferPart, h: &mut MockHost) {
        for job in h.drain_jobs() {
            let mut cx = HookCtx::new(h);
            assert!(x.on_job(&mut cx, job).is_ok());
        }
    }

    /// Tawaran keluar ke `P` sampai `TransferOffer` terkirim (fase Offered).
    fn offered(dir: &std::path::Path) -> (XferPart, MockHost, OfferId, PathBuf) {
        let file = dir.join("data.bin");
        std::fs::write(&file, vec![9u8; 4096]).unwrap();
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(dir);
        up(&mut x, &mut h, P);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_command(
                &mut cx,
                &EngineCommand::SendFiles {
                    peer: P,
                    paths: vec![file.clone()],
                },
            );
        }
        pump(&mut x, &mut h);
        let offer = h
            .sent
            .iter()
            .find_map(|(_, m)| match m {
                Message::TransferOffer { offer, .. } => Some(*offer),
                _ => None,
            })
            .expect("TransferOffer terkirim");
        (x, h, offer, file)
    }

    #[test]
    fn an_unsent_offer_never_announces_waiting_for_the_recipient() {
        let tmp = TempDir::new("xfer-offer-rejected");
        let file = tmp.path().join("file.txt");
        std::fs::write(&file, b"data").unwrap();
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = x
            .send_files(&mut HookCtx::new(&mut h), P, vec![file])
            .unwrap();
        assert_eq!(state_of(&x, offer), TransferState::Preparing);
        // The link closes after manifest creation but before its offer can be enqueued.
        h.peers.remove(&P);
        pump(&mut x, &mut h);
        assert!(h.sent.is_empty());
        assert_eq!(
            state_of(&x, offer),
            TransferState::Failed {
                why: "offer_not_sent".into()
            }
        );
        assert!(!h.emitted.iter().any(|ev| matches!(
            ev,
            EngineEvent::Transfer {
                state: TransferState::Offered,
                ..
            }
        )));
        assert_eq!(x.mgr.active_count(), 0);
        assert!(!x.run.contains_key(&offer));
    }

    fn data_conn() -> Connection {
        // Koneksi apa pun cukup: validasi M-2 terjadi sebelum bind dan `conn` dijatuhkan
        // pada penolakan.
        tcp_connection_pair().unwrap().0
    }

    #[test]
    fn reject_unknown_owner_reused_direction() {
        let tmp = TempDir::new("xfer-m2");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.add_peer(Q, 1, false);
        h.inline = false;

        // unknown
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, [0xEE; 16], data_conn());
        }
        assert!(x.events.contains(&"reject_unknown"));
        assert!(h.held.is_empty());

        // owner: peer ketiga mencoba tawaran milik P
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, Q, offer, data_conn());
        }
        assert!(x.events.contains(&"reject_owner"));
        assert!(h.held.is_empty());

        // direction: sisi ini pembuka untuk P (punya dialer)
        h.peers.get_mut(&P).unwrap().dialer = true;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert!(x.events.contains(&"reject_direction"));
        assert!(h.held.is_empty());
        h.peers.get_mut(&P).unwrap().dialer = false;

        // diterima sekali, kedua ditolak (sekali pakai)
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert_eq!(h.held.len(), 1);
        assert_eq!(x.binds, 1);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert!(x.events.contains(&"reject_reused"));
        assert_eq!(h.held.len(), 1);
    }

    #[test]
    fn bind_full_menutup_tanpa_menandai_tawaran_terpakai() {
        let tmp = TempDir::new("xfer-bindfull");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.inline = false;
        x.binds = MAX_BINDS; // 8 bind serentak sedang berjalan
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert!(x.events.contains(&"bind_full"));
        assert!(h.held.is_empty(), "bind ke-9 tidak boleh membuat pekerja");
        assert_eq!(x.binds, MAX_BINDS);
        // Tawaran tidak terpakai: setelah satu bind selesai, koneksi berikutnya sah.
        x.binds = MAX_BINDS - 1;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert_eq!(h.held.len(), 1);
        assert!(!x.events.contains(&"reject_reused"));
    }

    #[test]
    fn hasil_job_generasi_lama_ditolak() {
        let tmp = TempDir::new("xfer-stale");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        // Jawaban diterima: StartSend, pembuka (dialer) men-dial -> hasil ditahan.
        h.peers.get_mut(&P).unwrap().dialer = true;
        h.inline = false;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(
                &mut cx,
                P,
                &Message::TransferAnswer {
                    offer,
                    accept: true,
                    resume: Some((0, 0)),
                    why: None,
                },
                false,
            );
        }
        assert!(h.held.iter().any(|(n, _)| n == "xfer-dial"));
        let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
        // Sesi tersambung ulang (generasi 2); hasil dial generasi 1 tiba terlambat.
        h.reconnect(P, 2);
        up(&mut x, &mut h, P);
        let conn = data_conn();
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Dialed {
            offer,
            peer: P,
            gen: 1,
            attempt,
            res: Ok(conn),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
        assert!(x.events.contains(&"stale_dialed"));
        assert!(x.run[&offer].legs[0].conn.is_none());
    }

    #[test]
    fn nfc_nama_beraksen() {
        assert_eq!(nfc("e\u{301}"), "\u{e9}");
        assert_eq!(nfc("Cafe\u{301}.txt"), "Caf\u{e9}.txt");
        assert_eq!(nfc("n\u{303}o\u{308}"), "\u{f1}\u{f6}");
        assert_eq!(nfc("polos"), "polos");
        // tanda tanpa huruf dasar yang dikenal dibiarkan
        assert_eq!(nfc("x\u{301}"), "x\u{301}");
        // sudah NFC tidak berubah
        assert_eq!(nfc("\u{e9}"), "\u{e9}");
    }

    #[test]
    fn manifest_pengirim_ternormalisasi_nfc_dan_sumber_tetap_terbuka() {
        let tmp = TempDir::new("xfer-nfc");
        let nfd = tmp.path().join("re\u{301}sume\u{301}.txt");
        std::fs::write(&nfd, b"isi").unwrap();
        let (manifest, hashes, source) = build_nfc(&[nfd]).unwrap();
        assert_eq!(manifest.entries()[0].path, "r\u{e9}sum\u{e9}.txt");
        assert_eq!(hashes.len(), 1);
        let mut buf = String::new();
        std::io::Read::read_to_string(&mut source.open(0).unwrap(), &mut buf).unwrap();
        assert_eq!(buf, "isi");
    }

    #[test]
    fn why_selalu_kode_tabel() {
        assert_eq!(why_code("peer_gone"), "peer_gone");
        assert_eq!(why_code("Permission denied (os error 13)"), "io");
        // Tabel UI = daftar kait.
        let js = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("desktop/ui/panels/transfer.js"),
        );
        if let Ok(js) = js {
            let body = js
                .split("const WHY = {")
                .nth(1)
                .and_then(|r| r.split("};").next())
                .expect("tabel WHY");
            let mut keys: Vec<&str> = body
                .lines()
                .filter_map(|l| l.trim().split_once(':').map(|(k, _)| k.trim()))
                .collect();
            let mut mine: Vec<&str> = WHY_CODES.to_vec();
            keys.sort_unstable();
            mine.sort_unstable();
            assert_eq!(keys, mine);
        }
        // Event Failed dari mgr dengan kode tak dikenal tidak bocor mentah.
        let ev = sanitize(EngineEvent::Transfer {
            offer: [0; 16],
            done: 0,
            total: 0,
            state: TransferState::Failed {
                why: "teks bebas".into(),
            },
        });
        assert!(matches!(
            ev,
            EngineEvent::Transfer { state: TransferState::Failed { why }, .. } if why == "io"
        ));
    }

    #[test]
    fn hub_relay_meneruskan_tawaran_men_dial_dua_kaki_dan_gagal_bersih() {
        let tmp = TempDir::new("xfer-relay");
        let (b, c) = (P, Q);
        let mut h = MockHost::new();
        h.controller = true;
        h.add_peer(b, 1, true);
        h.add_peer(c, 1, true);
        h.inline = false;
        let mut x = part(tmp.path());
        up(&mut x, &mut h, b);
        up(&mut x, &mut h, c);
        let offer = [0x77; 16];
        let offer_msg = Message::TransferOffer {
            offer,
            origin: Origin {
                id: b,
                name: "B".into(),
            },
            destination: c,
            purpose: Purpose::Drop,
            entries: vec![EntryWire {
                path: "r.bin".into(),
                kind: EntryKindWire::File,
                size: 10,
            }],
            hashes: vec![[1; 32]],
        };
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, b, &offer_msg, false);
        }
        assert!(
            h.sent
                .iter()
                .any(|(to, m)| *to == c && matches!(m, Message::TransferOffer { .. })),
            "hub harus meneruskan tawaran ke C"
        );
        let v = x.views();
        // B-2: origin relay di hub = asal sebenarnya (B), bukan None walau peer == B.
        assert!(v[0].relay && v[0].peer == b);
        assert_eq!(
            v[0].origin,
            Some(PeerName {
                device: b,
                name: "B".into()
            })
        );
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(
                &mut cx,
                c,
                &Message::TransferAnswer {
                    offer,
                    accept: true,
                    resume: Some((0, 0)),
                    why: None,
                },
                false,
            );
        }
        // Jawaban C diteruskan ke B dan kedua kaki di-dial (hub = pembuka untuk keduanya).
        assert!(h
            .sent
            .iter()
            .any(|(to, m)| *to == b && matches!(m, Message::TransferAnswer { accept: true, .. })));
        assert_eq!(h.held.iter().filter(|(n, _)| n == "xfer-dial").count(), 2);
        // Satu kaki gagal di-dial: relay gagal bersih (tanpa resume).
        let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
        let mut cx = HookCtx::new(&mut h);
        let job: Box<dyn Any + Send> = Box::new(Job::Dialed {
            offer,
            peer: b,
            gen: 1,
            attempt,
            res: Err(io::ErrorKind::NotConnected.into()),
        });
        assert!(x.on_job(&mut cx, job).is_ok());
        assert!(matches!(
            &x.views()[0].state,
            TransferState::Failed { why } if why == "relay_broken"
        ));
    }

    #[test]
    fn izin_dicabut_saat_tertangguh_membatalkan_pada_sinkron_ulang() {
        let tmp = TempDir::new("xfer-revoke");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        {
            let mut cx = HookCtx::new(&mut h);
            x.peer_gone(&mut cx, P);
        }
        assert_eq!(
            x.views().iter().find(|v| v.offer == offer).unwrap().state,
            TransferState::Suspended
        );
        // Tersambung ulang dengan izin kirim dicabut: tawaran dibatalkan (`revoked`).
        h.reconnect(P, 2);
        h.peers.get_mut(&P).unwrap().perms.files_send = false;
        up(&mut x, &mut h, P);
        assert!(matches!(
            &x.views().iter().find(|v| v.offer == offer).unwrap().state,
            TransferState::Failed { why } if why == "revoked"
        ));
        assert!(!x.run.contains_key(&offer));
    }

    /// T5: `SetPerms` untuk peer TERPUTUS (Suspended) membatalkan seketika, tanpa
    /// menunggu peer tersambung lagi.
    #[test]
    fn setperms_peer_terputus_membatalkan_yang_tertangguh() {
        let tmp = TempDir::new("xfer-revoke-off");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        let mut perms = perms_for(&h, P);
        {
            let mut cx = HookCtx::new(&mut h);
            x.peer_gone(&mut cx, P);
        }
        perms.files_send = false;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_command(&mut cx, &EngineCommand::SetPerms { peer: P, perms });
        }
        assert!(matches!(
            &x.views().iter().find(|v| v.offer == offer).unwrap().state,
            TransferState::Failed { why } if why == "revoked"
        ));
        assert!(!x.run.contains_key(&offer));
    }

    fn inbound_offer(offer: OfferId) -> Message {
        Message::TransferOffer {
            offer,
            origin: Origin {
                id: P,
                name: "P".into(),
            },
            destination: ME,
            purpose: Purpose::Drop,
            entries: vec![EntryWire {
                path: "f.bin".into(),
                kind: EntryKindWire::File,
                size: 10,
            }],
            hashes: vec![[3; 32]],
        }
    }

    #[test]
    fn cancellation_between_atomic_save_and_worker_reply_keeps_local_results() {
        let tmp = TempDir::new("xfer-late-save");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = [0x68; 16];
        let mut msg = inbound_offer(offer);
        if let Message::TransferOffer {
            entries, hashes, ..
        } = &mut msg
        {
            entries[0].size = 1;
            entries.push(EntryWire {
                path: "other.txt".into(),
                kind: EntryKindWire::File,
                size: 1,
            });
            *hashes = vec![Sha256::digest(b"x").into(); 2];
        }
        x.on_message(&mut HookCtx::new(&mut h), P, &msg, false);
        x.on_command(
            &mut HookCtx::new(&mut h),
            &EngineCommand::AnswerTransfer {
                offer,
                accept: true,
            },
        );
        pump(&mut x, &mut h);
        let dir = x.meta[&offer].saved_dir.clone().unwrap();
        std::fs::write(dir.join("other.txt"), b"original").unwrap();
        let run = x.run.get_mut(&offer).unwrap();
        let attempt = run.start.as_ref().unwrap().attempt;
        let mut receiver = run.receiver.take().unwrap();
        for _ in 0..2 {
            receiver
                .write_chunk(receiver.position().unwrap(), b"x")
                .unwrap();
        }
        let received = Job::Received {
            offer,
            peer: P,
            gen: 1,
            attempt,
            receiver,
            res: Ok(()),
        };
        assert!(x
            .on_job(&mut HookCtx::new(&mut h), Box::new(received))
            .is_ok());
        // The mock worker ran inline, but Published is still queued.
        assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"x");
        x.on_command(
            &mut HookCtx::new(&mut h),
            &EngineCommand::CancelTransfer { offer },
        );
        pump(&mut x, &mut h);
        let result = x.views().into_iter().find(|v| v.offer == offer).unwrap();
        assert_eq!(result.state, TransferState::Cancelled);
        assert_eq!(result.partial.as_ref().unwrap().total, 2);
        assert_eq!(result.received_results().unwrap()[0].entry, "f.bin");
        assert_eq!(std::fs::read(dir.join("other.txt")).unwrap(), b"original");
        assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"x");
        assert!(!std::fs::read_dir(&dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".tetituts-")));
    }

    #[test]
    fn ws4_generic_drag_declined_before_storage_and_relay() {
        for auto in [false, true] {
            let tmp = TempDir::new("xfer-drag");
            let mut h = MockHost::new();
            h.controller = true;
            let mut x = part(tmp.path());
            for peer in [P, Q] {
                h.add_peer(peer, 1, false);
                up(&mut x, &mut h, peer);
            }
            x.auto_accept = auto;
            x.mgr.set_auto_accept(auto);
            for dst in [ME, Q] {
                let offer = [0x44; 16];
                let mut msg = inbound_offer(offer);
                if let Message::TransferOffer {
                    destination,
                    purpose,
                    hashes,
                    ..
                } = &mut msg
                {
                    *destination = dst;
                    *purpose = Purpose::Drag;
                    hashes[0] = Sha256::digest(b"0123456789").into();
                }
                msg.validate().unwrap();
                h.sent.clear();
                x.on_message(&mut HookCtx::new(&mut h), P, &msg, true);
                assert!(matches!(h.sent.as_slice(), [(P, Message::TransferAnswer {
                    offer: o, accept: false, .. })] if *o == offer));
                assert!(x.views().is_empty() && x.meta.is_empty() && x.run.is_empty());
                assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
            }
            for (id, kind) in [(1, Purpose::Drop), (2, Purpose::Clipboard)] {
                let mut msg = inbound_offer([id; 16]);
                if let Message::TransferOffer { purpose, .. } = &mut msg {
                    *purpose = kind;
                }
                x.on_message(&mut HookCtx::new(&mut h), P, &msg, true);
                assert!(x.meta.contains_key(&[id; 16]));
            }
        }
    }

    /// ID tawaran dipakai ulang setelah transfer sebelumnya berakhir: metadata lama
    /// (purpose, folder terbit) tidak terbawa ke tawaran baru.
    #[test]
    fn id_dipakai_ulang_setelah_berakhir_memulai_metadata_baru() {
        let tmp = TempDir::new("xfer-reuse");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = [0x5a; 16];
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
            x.on_command(
                &mut cx,
                &EngineCommand::AnswerTransfer {
                    offer,
                    accept: false,
                },
            );
        }
        assert!(matches!(
            state_of(&x, offer),
            TransferState::Failed { .. } | TransferState::Cancelled
        ));
        x.meta.get_mut(&offer).unwrap().saved_dir = Some(tmp.path().to_path_buf());
        x.meta.get_mut(&offer).unwrap().origin = Some(PeerName {
            device: [0x77; 32],
            name: "asal lama".into(),
        });
        // Tawaran yang sama dikirim ulang selagi catatan berakhir ditahan: mgr menjawab
        // dari catatan itu (tetap berakhir), jadi metadata (folder terbit) dipertahankan.
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
        }
        assert!(!matches!(state_of(&x, offer), TransferState::Offered));
        assert_eq!(
            x.meta.get(&offer).unwrap().saved_dir.as_deref(),
            Some(tmp.path()),
            "pengulangan hasil berakhir tidak menghapus metadata"
        );
        // Sesudah masa tahan (tanpa tick: metadata lama belum dipangkas prune), ID boleh
        // dipakai tawaran baru dan metadata lama harus diganti saat mgr membuatnya.
        h.now += std::time::Duration::from_secs(130);
        let _ = x.mgr.tick(h.now); // hanya mgr: metadata XferPart sengaja belum dipangkas
        assert!(
            x.meta.contains_key(&offer),
            "metadata lama masih ada sebelum tawaran baru"
        );
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
        }
        assert_eq!(
            state_of(&x, offer),
            TransferState::Offered,
            "tawaran baru diterima mgr"
        );
        let m = x.meta.get(&offer).expect("metadata tawaran baru");
        assert_eq!(m.saved_dir, None, "folder terbit lama tidak terbawa");
        assert_eq!(m.origin, None, "asal lama tidak terbawa");
        assert!(!x.views().iter().any(|v| v.offer == offer && v.can_reveal));
    }

    fn answers(h: &MockHost) -> usize {
        h.sent
            .iter()
            .filter(|(_, m)| matches!(m, Message::TransferAnswer { accept: true, .. }))
            .count()
    }

    /// Regresi balapan resume: pekerja terima lama kembali (sesi mati) SEBELUM
    /// `StartReceive{resume}` tiba; resume tetap harus menjawab (bukan menunggu
    /// pekerja yang sudah kembali).
    #[test]
    fn resume_terima_setelah_pekerja_lama_kembali_lebih_dulu_tetap_menjawab() {
        let tmp = TempDir::new("xfer-resume");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = [0x55; 16];
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
            x.on_command(
                &mut cx,
                &EngineCommand::AnswerTransfer {
                    offer,
                    accept: true,
                },
            );
        }
        pump(&mut x, &mut h);
        assert_eq!(answers(&h), 1);
        // Pekerja terima "berjalan" memegang Receiver, lalu sesi putus.
        let (receiver, attempt) = {
            let run = x.run.get_mut(&offer).unwrap();
            run.worker = true;
            (
                run.receiver.take().unwrap(),
                run.start.as_ref().unwrap().attempt,
            )
        };
        {
            let mut cx = HookCtx::new(&mut h);
            x.peer_gone(&mut cx, P);
        }
        h.reconnect(P, 2);
        up(&mut x, &mut h, P);
        {
            let mut cx = HookCtx::new(&mut h);
            let job: Box<dyn Any + Send> = Box::new(Job::Received {
                offer,
                peer: P,
                gen: 1,
                attempt,
                receiver,
                res: Err(io::ErrorKind::BrokenPipe.into()),
            });
            assert!(x.on_job(&mut cx, job).is_ok());
            // Pengirim mengirim ulang tawaran di sesi baru.
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
        }
        assert_eq!(answers(&h), 2, "resume harus menjawab TransferAnswer lagi");
        assert!(!x.run[&offer].worker);
    }

    fn park_conn(x: &mut XferPart, h: &mut MockHost, offer: OfferId, peer: DeviceId) {
        let cx = HookCtx::new(h);
        x.park(&cx, offer, peer, data_conn());
    }

    #[test]
    fn peer_gone_hanya_membuang_parkir_milik_peer_itu() {
        let tmp = TempDir::new("xfer-k07a");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.add_peer(Q, 1, false);
        up(&mut x, &mut h, Q);
        park_conn(&mut x, &mut h, offer, P);
        park_conn(&mut x, &mut h, [0x31; 16], Q);
        assert_eq!(x.parked.len(), 2);
        {
            let mut cx = HookCtx::new(&mut h);
            x.peer_gone(&mut cx, P);
        }
        assert_eq!(x.parked.len(), 1);
        assert_eq!(
            x.parked[0].peer, Q,
            "parkir peer lain tidak boleh terganggu"
        );
    }

    #[test]
    fn jawaban_menolak_menjatuhkan_koneksi_terparkir() {
        let tmp = TempDir::new("xfer-k07b");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        park_conn(&mut x, &mut h, offer, P);
        park_conn(&mut x, &mut h, [0x32; 16], P);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(
                &mut cx,
                P,
                &Message::TransferAnswer {
                    offer,
                    accept: false,
                    resume: None,
                    why: Some(RejectReason::Declined),
                },
                false,
            );
        }
        assert!(x.events.contains(&"park_declined_dropped"));
        assert_eq!(x.parked.len(), 1);
        assert_eq!(x.parked[0].offer, [0x32; 16]);
    }

    fn fresh_ledger(cache: &Path) -> Ledger {
        Ledger {
            books: cache.join("staging-ledger-v2"),
            ..Ledger::default()
        }
    }

    fn stage_with_file(dir: &Path, ledger: &Ledger, owner: DeviceId) -> Receiver {
        let manifest = transfer_manifest::validate(vec![ManifestEntry {
            path: "payload".into(),
            kind: EntryKind::File,
            size: 4,
        }])
        .unwrap();
        let dest = prepare_receive_dir(dir).unwrap();
        Receiver::begin_recorded(
            &dest,
            manifest,
            vec![Sha256::digest(b"data").into()],
            4,
            |name, id| ledger.note(dir, owner, &dest, name, id()?),
        )
        .unwrap()
    }

    // Re-enter this exact test in a subprocess so exit bypasses Rust destructors
    // and the OS releases all open handles, including Windows directory pins.
    #[test]
    fn stage_crash_child() {
        let Some(root) = std::env::var_os("TETITUTS_W2_CRASH_DIR") else {
            return;
        };
        let dir = Path::new(&root);
        let dest = prepare_receive_dir(dir).unwrap();
        let ledger = fresh_ledger(&PathBuf::from(
            std::env::var_os("TETITUTS_W2_CACHE").unwrap(),
        ));
        let phase = std::env::var("TETITUTS_W2_PHASE").unwrap();
        ledger.opened.lock().unwrap().insert(ledger.path(dir, ME));
        let manifest = transfer_manifest::validate(vec![ManifestEntry {
            path: "tree/payload".into(),
            kind: EntryKind::File,
            size: 4,
        }])
        .unwrap();
        let mut r = Receiver::begin_recorded(
            &dest,
            manifest,
            vec![Sha256::digest(b"data").into()],
            4,
            |name, id| {
                assert_eq!(std::fs::read_dir(dest.join(name))?.count(), 0);
                if phase == "before" {
                    std::process::exit(31);
                }
                ledger.note(dir, ME, &dest, name, id()?)?;
                if phase == "commit" {
                    std::process::exit(31);
                }
                Ok(())
            },
        )
        .unwrap();
        r.write_chunk(r.position().unwrap(), b"da").unwrap();
        std::process::exit(31);
    }

    fn crash_stage(dir: &Path, cache: &Path, phase: &str) -> PathBuf {
        let before = staging_of(dir);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "engine::sharing::xfer::tests::stage_crash_child",
                "--test-threads=1",
            ])
            .env("TETITUTS_W2_CRASH_DIR", dir)
            .env("TETITUTS_W2_CACHE", cache)
            .env("TETITUTS_W2_PHASE", phase)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(31));
        let names: Vec<_> = staging_of(dir)
            .into_iter()
            .filter(|n| !before.contains(n))
            .collect();
        assert_eq!(names.len(), 1);
        prepare_receive_dir(dir).unwrap().join(&names[0])
    }

    #[test]
    fn crash_before_commit_leaves_only_an_empty_unowned_directory() {
        let tmp = TempDir::new("book-crash-empty");
        let dir = tmp.path().canonicalize().unwrap();
        let cache = dir.join("profile");
        let empty = crash_stage(&dir, &cache, "before");
        let recorded = crash_stage(&dir, &cache, "commit");
        assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(&recorded).unwrap().count(), 0);
        let batch = fresh_ledger(&cache).open(&dir, ME).unwrap().pop().unwrap();
        assert_eq!(sweep_batch(&dir, &batch).unwrap(), 1);
        assert!(empty.exists() && !recorded.exists());
    }

    fn publish_checked(dir: &Path, mut receiver: Receiver, name: &str) {
        receiver
            .write_chunk(receiver.position().unwrap(), b"data")
            .unwrap();
        receiver.publish(name).unwrap();
        assert_eq!(
            Sha256::digest(std::fs::read(dir.join(name).join("payload")).unwrap()),
            Sha256::digest(b"data")
        );
    }

    #[test]
    fn interleaved_profile_begins_record_only_their_pinned_stage() {
        let tmp = TempDir::new("book-interleave");
        let dir = tmp.path().canonicalize().unwrap();
        let dest = prepare_receive_dir(&dir).unwrap();
        let a = fresh_ledger(&dir.join("a"));
        let b = fresh_ledger(&dir.join("b"));
        a.open(&dir, ME).unwrap();
        b.open(&dir, Q).unwrap();
        let mut receiver_b = None;
        let manifest = transfer_manifest::validate(vec![ManifestEntry {
            path: "payload".into(),
            kind: EntryKind::File,
            size: 4,
        }])
        .unwrap();
        let receiver_a = Receiver::begin_recorded(
            &dest,
            manifest,
            vec![Sha256::digest(b"data").into()],
            4,
            |name, identity| {
                // B completes registration between A's mkdir/pin and A's commit.
                receiver_b = Some(stage_with_file(&dir, &b, Q));
                a.note(&dir, ME, &dest, name, identity()?)
            },
        )
        .unwrap();
        let a_entries = read_book(&a.path(&dir, ME)).unwrap();
        let b_entries = read_book(&b.path(&dir, Q)).unwrap();
        assert_eq!((a_entries.len(), b_entries.len()), (1, 1));
        assert_ne!(a_entries[0].rel, b_entries[0].rel);
        receiver_a.cancel().unwrap();
        publish_checked(&dest, receiver_b.unwrap(), "b-verified");
    }

    #[test]
    fn sealed_batches_survive_two_restarts_and_a_delayed_sweep() {
        let tmp = TempDir::new("book-generations");
        let dir = tmp.path().canonicalize().unwrap();
        let dest = prepare_receive_dir(&dir).unwrap();
        let cache = dir.join("profile-a");
        let ledger = fresh_ledger(&cache);
        assert!(ledger.open(&dir, ME).unwrap().is_empty());
        let foreign = fresh_ledger(&dir.join("profile-b"));
        foreign.open(&dir, Q).unwrap();
        let other = stage_with_file(&dir, &foreign, Q);
        let a = crash_stage(&dir, &cache, "partial");
        let second = fresh_ledger(&cache);
        let first_batches = second.open(&dir, ME).unwrap();
        assert_eq!(first_batches.len(), 1);
        let b = crash_stage(&dir, &cache, "partial");
        let third = fresh_ledger(&cache);
        let batches = third.open(&dir, ME).unwrap();
        assert_eq!(batches.len(), 2);
        assert!(batches.contains(&first_batches[0]));
        let current = stage_with_file(&dir, &third, ME);
        // Switching away and back during an active transfer cannot seal it.
        let alternate = dir.join("alternate");
        std::fs::create_dir(&alternate).unwrap();
        third.activate(&alternate, ME).unwrap();
        assert!(third.open(&dir, ME).unwrap().is_empty());
        for batch in batches {
            assert_eq!(sweep_batch(&dir, &batch).unwrap(), 1);
        }
        assert!(!a.exists() && !b.exists());
        publish_checked(&dest, current, "current");
        publish_checked(&dest, other, "foreign");
    }

    #[test]
    fn delayed_startup_and_folder_change_workers_only_touch_their_sealed_batch() {
        for startup in [true, false] {
            let tmp = TempDir::new("sweep-trigger");
            let root = tmp.path().canonicalize().unwrap();
            let next = root.join("receive");
            std::fs::create_dir(&next).unwrap();
            let orphan = crash_stage(&next, &root.join("cache"), "partial");
            let initial = if startup { &next } else { &root };
            let cfg = EngineConfig::new("me", 1, "profile", initial.clone(), root.join("cache"));
            let mut settings = Settings::secure_defaults("me", 1, initial.clone());
            let mut part = XferPart::new(ME, &cfg, &settings);
            let mut host = MockHost::new();
            host.inline = false;
            if startup {
                let now = host.now;
                part.tick(&mut HookCtx::new(&mut host), now);
            } else {
                settings.receive_dir = next.clone();
                part.on_command(
                    &mut HookCtx::new(&mut host),
                    &EngineCommand::UpdateSettings(settings),
                );
            }
            let current = stage_with_file(&next, &part.ledger, ME);
            assert!(orphan.exists());
            let idx = host
                .held
                .iter()
                .position(|(name, _)| name == "xfer-sweep-staging")
                .unwrap();
            let (_, job) = host.held.remove(idx);
            job(JobTx::new(host.jobs_tx.clone(), Arc::new(|| {})));
            assert!(!orphan.exists());
            publish_checked(&prepare_receive_dir(&next).unwrap(), current, "complete");
        }
    }

    #[test]
    fn a_failed_book_commit_aborts_before_materializing_the_manifest() {
        let tmp = TempDir::new("book-write-failure");
        let dir = tmp.path().canonicalize().unwrap();
        let dest = prepare_receive_dir(&dir).unwrap();
        let ledger = fresh_ledger(&dir.join("profile"));
        ledger.open(&dir, ME).unwrap();
        std::fs::create_dir_all(&ledger.books).unwrap();
        std::fs::write(ledger.path(&dir, ME), b"unsupported or torn book").unwrap();
        let m = transfer_manifest::validate(vec![ManifestEntry {
            path: "top/payload".into(),
            kind: EntryKind::File,
            size: 1,
        }])
        .unwrap();
        let e = Receiver::begin_recorded(&dest, m, vec![[0; 32]], 1, |name, identity| {
            assert_eq!(std::fs::read_dir(dest.join(name))?.count(), 0);
            ledger.note(&dir, ME, &dest, name, identity()?)
        })
        .err()
        .unwrap();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(staging_of(&dir).is_empty());
        assert_eq!(
            std::fs::read(ledger.path(&dir, ME)).unwrap(),
            b"unsupported or torn book"
        );
    }

    #[test]
    fn failed_cleanup_retries_and_legacy_books_are_quarantined() {
        let tmp = TempDir::new("book-retry");
        let dir = tmp.path().canonicalize().unwrap();
        let cache = dir.join("profile");
        let old = cache.join("staging-ledger");
        std::fs::create_dir_all(&old).unwrap();
        let legacy_stage = ".tetituts-0123456789abcdef0123456789abcdef";
        std::fs::create_dir(dir.join(legacy_stage)).unwrap();
        for book in ["active", "old.sweeping"] {
            std::fs::write(old.join(book), legacy_stage).unwrap();
        }
        let one = fresh_ledger(&cache);
        one.open(&dir, ME).unwrap();
        assert!(!old.exists());
        let quarantine = std::fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("staging-ledger.quarantine-")
            })
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(quarantine.join("old.sweeping")).unwrap(),
            legacy_stage
        );
        let st = crash_stage(&dir, &cache, "partial");
        let name = st.file_name().unwrap().to_str().unwrap();
        assert!(!name
            .strip_prefix(".tetituts-")
            .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())));
        let moved = dir.join("original");
        std::fs::rename(&st, &moved).unwrap();
        std::fs::create_dir(&st).unwrap();
        std::fs::write(st.join("sentinel"), b"sentinel").unwrap();
        let two = fresh_ledger(&cache);
        let batch = two.open(&dir, ME).unwrap().pop().unwrap();
        assert_eq!(sweep_batch(&dir, &batch).unwrap(), 0);
        assert_eq!(read_book(&batch).unwrap().len(), 1);
        assert_eq!(std::fs::read(st.join("sentinel")).unwrap(), b"sentinel");
        std::fs::rename(&st, dir.join("replacement")).unwrap();
        std::fs::rename(&moved, &st).unwrap();
        let three = fresh_ledger(&cache);
        assert_eq!(
            three.open(&dir, ME).unwrap().as_slice(),
            std::slice::from_ref(&batch)
        );
        assert_eq!(sweep_batch(&dir, &batch).unwrap(), 1);
        assert!(dir.join(legacy_stage).exists());
    }

    #[test]
    fn copied_book_cannot_claim_another_profile_or_location() {
        let tmp = TempDir::new("book-key");
        let dir = tmp.path().canonicalize().unwrap();
        let cache = dir.join("profile");
        let original = crash_stage(&dir, &cache, "partial");
        let ledger = fresh_ledger(&cache);
        let book = ledger.path(&dir, ME);
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        for forged in [ledger.path(&dir, Q), ledger.path(&elsewhere, ME)] {
            std::fs::copy(&book, &forged).unwrap();
            assert_eq!(
                sweep_batch(&dir, &forged).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(original.join("tree/payload").is_file());
        }
    }

    #[cfg(unix)]
    #[test]
    fn ledger_and_subfolder_symlinks_preserve_targets() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new("book-symlink");
        let dir = tmp.path().canonicalize().unwrap();
        let ledger = fresh_ledger(&dir.join("profile"));
        ledger.open(&dir, ME).unwrap();
        let sub = dir.join("Tetituts");
        std::fs::create_dir(&sub).unwrap();
        let mut id = None;
        let manifest = transfer_manifest::validate(vec![ManifestEntry {
            path: "file".into(),
            kind: EntryKind::File,
            size: 1,
        }])
        .unwrap();
        let receiver =
            Receiver::begin_recorded(&sub, manifest, vec![[0; 32]], 1, |name, identity| {
                let identity = identity()?;
                ledger.note(&dir, ME, &sub, name, identity)?;
                id = Some((name.to_owned(), identity));
                Ok(())
            })
            .unwrap();
        let (name, identity) = id.unwrap();
        let victim = dir.join("victim");
        std::fs::rename(&sub, &victim).unwrap();
        symlink(&victim, &sub).unwrap();
        let next = fresh_ledger(&dir.join("profile"));
        let batch = next.open(&dir, ME).unwrap().pop().unwrap();
        assert_eq!(sweep_batch(&dir, &batch).unwrap(), 0);
        assert!(victim.join(&name).exists() && batch.exists());
        drop(receiver);
        let forged = dir.join("forged");
        std::fs::write(&forged, b"sentinel").unwrap();
        symlink(&forged, next.path(&dir, ME)).unwrap();
        assert!(next.note(&dir, ME, &dir, &name, identity).is_err());
        assert_eq!(std::fs::read(forged).unwrap(), b"sentinel");
    }

    #[test]
    fn fase_tanpa_tenggat_dibatalkan_oleh_kait() {
        let tmp = TempDir::new("xfer-k32");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &Message::TransferVerified { offer }, false);
        }
        let state = |x: &XferPart| {
            x.views()
                .iter()
                .find(|v| v.offer == offer)
                .unwrap()
                .state
                .clone()
        };
        assert_eq!(state(&x), TransferState::Verified);
        let t0 = h.now;
        {
            let mut cx = HookCtx::new(&mut h);
            x.tick(&mut cx, t0);
        }
        {
            let mut cx = HookCtx::new(&mut h);
            let last_save =
                t0 + PUBLISH_TIMEOUT + crate::transfer_mgr::CONFLICT_TIMEOUT + PUBLISH_TIMEOUT;
            x.tick(&mut cx, last_save);
            assert_eq!(state(&x), TransferState::Verified);
            x.tick(&mut cx, t0 + VERIFIED_TIMEOUT - Duration::from_secs(1));
        }
        assert_eq!(state(&x), TransferState::Verified, "belum waktunya");
        h.now = t0 + VERIFIED_TIMEOUT;
        {
            let mut cx = HookCtx::new(&mut h);
            x.tick(&mut cx, t0 + VERIFIED_TIMEOUT);
        }
        assert_eq!(state(&x), TransferState::Cancelled);
        assert!(x.events.contains(&"phase_timeout"));
    }

    #[test]
    fn kursor_progres_mengikuti_pemotongan_chunk() {
        let m = transfer_manifest::validate(vec![
            ManifestEntry {
                path: "a".into(),
                kind: EntryKind::File,
                size: 10,
            },
            ManifestEntry {
                path: "b".into(),
                kind: EntryKind::File,
                size: 0,
            },
            ManifestEntry {
                path: "c".into(),
                kind: EntryKind::File,
                size: 5,
            },
        ])
        .unwrap();
        let mut c = Cursor::new(&m, Some((0, 0)));
        assert_eq!(c.step_to(1), 10);
        assert_eq!(c.step_to(2), 15);
        assert_eq!(c.step_to(9), 15);
        assert_eq!(Cursor::new(&m, None).step_to(5), 15);
    }

    // ---------------------------------------------------------------- PERBAIKAN 1

    fn staging_of(dir: &std::path::Path) -> Vec<String> {
        [dir.to_owned(), dir.join("Tetituts")]
            .into_iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| valid_rel(n))
            .collect()
    }

    fn state_of(x: &XferPart, offer: OfferId) -> TransferState {
        x.views()
            .iter()
            .find(|v| v.offer == offer)
            .expect("tampilan ada")
            .state
            .clone()
    }

    fn relay_hub(
        dir: &std::path::Path,
        offer: OfferId,
    ) -> (XferPart, MockHost, DeviceId, DeviceId) {
        let (b, c) = (P, Q);
        let mut h = MockHost::new();
        h.controller = true;
        h.add_peer(b, 1, true);
        h.add_peer(c, 1, true);
        h.inline = false;
        let mut x = part(dir);
        up(&mut x, &mut h, b);
        up(&mut x, &mut h, c);
        let offer_msg = Message::TransferOffer {
            offer,
            origin: Origin {
                id: b,
                name: "B".into(),
            },
            destination: c,
            purpose: Purpose::Drop,
            entries: vec![EntryWire {
                path: "r.bin".into(),
                kind: EntryKindWire::File,
                size: 10,
            }],
            hashes: vec![[1; 32]],
        };
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, b, &offer_msg, false);
        }
        (x, h, b, c)
    }

    fn answer_yes(offer: OfferId) -> Message {
        Message::TransferAnswer {
            offer,
            accept: true,
            resume: Some((0, 0)),
            why: None,
        }
    }

    /// B-1: relay yang pekerjanya sudah selesai tidak dibunuh `DATA_WAIT` (30 s).
    #[test]
    fn relay_selesai_tidak_dibunuh_data_wait() {
        let tmp = TempDir::new("xfer-relay-wait");
        let offer = [0x78; 16];
        let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, c, &answer_yes(offer), false);
        }
        let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
        // Pekerja relay berjalan lalu selesai sukses (semua byte + ACK lewat).
        x.run.get_mut(&offer).unwrap().worker = true;
        {
            let mut cx = HookCtx::new(&mut h);
            let job: Box<dyn Any + Send> = Box::new(Job::Relayed {
                offer,
                peer: b,
                gen: 1,
                attempt,
                res: Ok(10),
            });
            assert!(x.on_job(&mut cx, job).is_ok());
            // C memverifikasi (lalu, misalnya, menampilkan konflik nama ke pengguna).
            x.on_message(&mut cx, c, &Message::TransferVerified { offer }, false);
        }
        assert_eq!(x.views()[0].state, TransferState::Verified);
        // 31 s kemudian (pengguna C masih memilih nama): relay tidak boleh gagal.
        h.now += Duration::from_secs(31);
        let t = h.now;
        {
            let mut cx = HookCtx::new(&mut h);
            x.tick(&mut cx, t);
        }
        assert_eq!(
            x.views()[0].state,
            TransferState::Verified,
            "relay dibunuh DATA_WAIT; events={:?}",
            x.events
        );
        assert!(!x.events.contains(&"data_wait_timeout"));
    }

    /// B-1: pengirim langsung yang sudah `Sent` ok tidak menawarkan ulang karena
    /// `DATA_WAIT` (celah antara `Sent` dan `TransferVerified`).
    #[test]
    fn pengirim_sent_ok_lalu_tick_31s_tidak_mengulang() {
        let tmp = TempDir::new("xfer-out-wait");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.inline = false;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &answer_yes(offer), false);
        }
        let attempt = x.run[&offer].start.as_ref().unwrap().attempt;
        x.run.get_mut(&offer).unwrap().worker = true;
        h.now += Duration::from_secs(31);
        {
            let mut cx = HookCtx::new(&mut h);
            let job: Box<dyn Any + Send> = Box::new(Job::Sent {
                offer,
                peer: P,
                gen: 1,
                attempt,
                res: Ok(()),
            });
            assert!(x.on_job(&mut cx, job).is_ok());
        }
        let n_before = h.sent.len();
        let t = h.now;
        {
            let mut cx = HookCtx::new(&mut h);
            x.tick(&mut cx, t);
        }
        let attempt2 = x
            .run
            .get(&offer)
            .and_then(|r| r.start.as_ref())
            .map(|s| s.attempt);
        assert!(
            !x.events.contains(&"data_wait_timeout") && attempt2 == Some(attempt),
            "pengirim yang sudah Sent ok diulang: events={:?} pesan baru={:?}",
            x.events,
            &h.sent[n_before..]
        );
        assert_eq!(h.sent.len(), n_before, "tidak boleh ada TransferOffer baru");
    }

    /// B-3(a): Forget pada peer tersambung membatalkan penerimaan yang berjalan:
    /// bukan `Suspended`, staging hilang, peer diberi `TransferCancel{Revoked}`.
    #[test]
    fn forget_membatalkan_penerimaan_berjalan_dan_membersihkan_staging() {
        let tmp = TempDir::new("xfer-forget-in");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = [0x56; 16];
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
            x.on_command(
                &mut cx,
                &EngineCommand::AnswerTransfer {
                    offer,
                    accept: true,
                },
            );
        }
        pump(&mut x, &mut h);
        assert_eq!(answers(&h), 1);
        assert_eq!(staging_of(tmp.path()).len(), 1, "staging dibuat penerima");
        // Satu koneksi terparkir milik P ikut dibuang.
        park_conn(&mut x, &mut h, [0x99; 16], P);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_command(&mut cx, &EngineCommand::Forget { peer: P });
        }
        pump(&mut x, &mut h);
        assert!(matches!(
            state_of(&x, offer),
            TransferState::Failed { ref why } if why == "revoked"
        ));
        assert!(
            staging_of(tmp.path()).is_empty(),
            "staging harus dibersihkan"
        );
        assert!(x.parked.is_empty());
        assert!(!x.run.contains_key(&offer));
        assert!(h.sent.iter().any(|(to, m)| *to == P
            && matches!(
                m,
                Message::TransferCancel {
                    why: crate::proto::CancelReason::Revoked,
                    ..
                }
            )));
    }

    /// B-3(a'): tawaran keluar yang menunggu jawaban ikut dicabut, dan tawaran peer
    /// lain tidak tersentuh.
    #[test]
    fn forget_hanya_membatalkan_tawaran_peer_itu() {
        let tmp = TempDir::new("xfer-forget-out");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.add_peer(Q, 1, false);
        up(&mut x, &mut h, Q);
        let other = [0x57; 16];
        let mut cx = HookCtx::new(&mut h);
        let mut im = inbound_offer(other);
        if let Message::TransferOffer { origin, .. } = &mut im {
            origin.id = Q;
        }
        x.on_message(&mut cx, Q, &im, false);
        x.on_command(&mut cx, &EngineCommand::Forget { peer: P });
        assert!(matches!(
            state_of(&x, offer),
            TransferState::Failed { ref why } if why == "revoked"
        ));
        assert!(
            !matches!(state_of(&x, other), TransferState::Failed { .. }),
            "tawaran Q tidak boleh ikut dicabut"
        );
    }

    /// B-3(b): Forget pada salah satu ujung relay membatalkan kedua kaki.
    /// Manifest relay di `Meta` dilepas saat cleanup dan diisi lagi bila tawaran ber-id
    /// sama datang ulang dari peer yang sama.
    #[test]
    fn relay_entries_dilepas_saat_cleanup_dan_diisi_ulang() {
        let tmp = TempDir::new("xfer-relay-entries");
        let offer = [0x7a; 16];
        let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
        assert!(x.meta[&offer].entries.is_some());
        let cancel = Message::TransferCancel {
            offer,
            why: crate::proto::CancelReason::User,
        };
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, b, &cancel, false);
        }
        assert!(x.meta[&offer].entries.is_none(), "events={:?}", x.events);
        let again = Message::TransferOffer {
            offer,
            origin: Origin {
                id: b,
                name: "B".into(),
            },
            destination: c,
            purpose: Purpose::Drop,
            entries: vec![EntryWire {
                path: "r.bin".into(),
                kind: EntryKindWire::File,
                size: 10,
            }],
            hashes: vec![[1; 32]],
        };
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, b, &again, false);
        }
        assert_eq!(x.meta[&offer].entries.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn forget_relay_membatalkan_kedua_kaki() {
        let tmp = TempDir::new("xfer-forget-relay");
        let offer = [0x79; 16];
        let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, c, &answer_yes(offer), false);
        }
        park_conn(&mut x, &mut h, offer, c);
        let n = h.sent.len();
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_command(&mut cx, &EngineCommand::Forget { peer: c });
        }
        assert!(matches!(
            state_of(&x, offer),
            TransferState::Failed { ref why } if why == "revoked"
        ));
        let cancelled: Vec<DeviceId> = h.sent[n..]
            .iter()
            .filter(|(_, m)| matches!(m, Message::TransferCancel { .. }))
            .map(|(p, _)| *p)
            .collect();
        assert!(
            cancelled.contains(&b) && cancelled.contains(&c),
            "kedua kaki diberi TransferCancel: {cancelled:?}"
        );
        assert!(!x.run.contains_key(&offer));
        assert!(x.parked.is_empty());
        // Manifest relay dilepas saat cleanup walau tampilannya masih ada.
        assert!(x.meta[&offer].entries.is_none());
    }

    /// sesi gen 1, percobaan dimulai, lalu sesi gen 2 SEBELUM tawaran
    /// dikonfirmasi ulang di sesi itu: koneksi data gen 2 ditolak `reject_stale`.
    /// Koneksi yang diikat di sesi gen 1 dan baru selesai setelah reconnect juga
    /// ditolak (`stale_bound`), tidak dipasang ke percobaan mana pun.
    #[test]
    fn koneksi_data_sesudah_reconnect_untuk_percobaan_lama_ditolak() {
        let tmp = TempDir::new("xfer-s1a");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.inline = false;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &answer_yes(offer), false);
        }
        assert_eq!(x.run[&offer].start.as_ref().unwrap().gen, [1, 0]);
        h.reconnect(P, 2); // sesi baru, tawaran belum dikirim ulang (`m.gen` = 1)
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert!(x.events.contains(&"reject_stale"), "events={:?}", x.events);
        assert!(h.held.is_empty(), "tidak boleh ada bind");
        assert_eq!(x.binds, 0);
        // Ikatan dari generasi lama yang selesai sesudah reconnect: dibuang.
        x.binds = 1;
        {
            let mut cx = HookCtx::new(&mut h);
            let job: Box<dyn Any + Send> = Box::new(Job::Bound {
                offer,
                peer: P,
                gen: 1,
                res: Ok(data_conn()),
            });
            assert!(x.on_job(&mut cx, job).is_ok());
        }
        assert!(x.events.contains(&"stale_bound"), "events={:?}", x.events);
        assert!(x.parked.is_empty());
        assert!(x.run[&offer].legs[0].conn.is_none());
        assert_eq!(x.binds, 0);
    }

    /// R-2 (regresi rv_reoffer_gen2_conn_before_answer): setelah reconnect mgr
    /// mengirim ulang tawaran di gen 2; koneksi gen 2 yang tiba SEBELUM
    /// `TransferAnswer` baru sah: diikat, diparkir (bukan dipasang ke percobaan
    /// gen 1), lalu dipakai `StartSend` percobaan gen 2.
    #[test]
    fn rv_reoffer_gen2_conn_before_answer() {
        let tmp = TempDir::new("xfer-rv1");
        let (mut x, mut h, offer, _f) = offered(tmp.path());
        h.inline = false;
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &answer_yes(offer), false);
        }
        h.reconnect(P, 2);
        let n = h.sent.len();
        up(&mut x, &mut h, P);
        assert!(
            h.sent[n..].iter().any(|(p, m)| *p == P
                && matches!(m, Message::TransferOffer { offer: o, .. } if *o == offer)),
            "tawaran dikirim ulang di gen 2"
        );
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert!(!x.events.contains(&"reject_stale"), "events={:?}", x.events);
        assert!(x.events.contains(&"bind_start"), "events={:?}", x.events);
        assert!(h.held.iter().any(|(n, _)| n == "xfer-bind"));
        // Pekerja bind selesai (disimulasikan): diparkir, bukan dipasang ke gen 1.
        {
            let mut cx = HookCtx::new(&mut h);
            let job: Box<dyn Any + Send> = Box::new(Job::Bound {
                offer,
                peer: P,
                gen: 2,
                res: Ok(data_conn()),
            });
            assert!(x.on_job(&mut cx, job).is_ok());
        }
        assert!(x.events.contains(&"parked"), "events={:?}", x.events);
        assert_eq!(x.parked.len(), 1);
        assert!(x.run[&offer].legs[0].conn.is_none());
        // Jawaban di gen 2 -> StartSend percobaan baru memakai koneksi terparkir.
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &answer_yes(offer), false);
        }
        assert_eq!(x.run[&offer].start.as_ref().unwrap().gen, [2, 0]);
        assert!(x.events.contains(&"unparked"), "events={:?}", x.events);
        assert!(x.parked.is_empty());
    }

    /// tawaran masuk belum dikonfirmasi ulang di sesi gen 2 -> koneksi gen 2
    /// ditolak; setelah tawaran dikirim ulang di sesi itu, cek generasi lolos.
    #[test]
    fn koneksi_data_untuk_tawaran_belum_dilanjutkan_di_sesi_baru_ditolak() {
        let tmp = TempDir::new("xfer-s1b");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.inline = false;
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        let offer = [0x58; 16];
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
        }
        h.reconnect(P, 2);
        up(&mut x, &mut h, P);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        let stale = |x: &XferPart| x.events.iter().filter(|e| **e == "reject_stale").count();
        assert_eq!(stale(&x), 1, "events={:?}", x.events);
        assert!(h.held.is_empty() && x.binds == 0);
        // Pengirim mengirim ulang tawaran di sesi gen 2: tidak lagi basi.
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer(offer), false);
            x.on_data_connection(&mut cx, P, offer, data_conn());
        }
        assert_eq!(stale(&x), 1, "events={:?}", x.events);
    }

    /// S-2 (3), M7: dua koneksi terparkir untuk offer relay yang SAMA dari peer
    /// berbeda; `drive` memasang masing-masing ke kakinya (`(offer, peer)`).
    #[test]
    fn lepas_parkir_relay_mencocokkan_offer_dan_peer() {
        let tmp = TempDir::new("xfer-m7");
        let offer = [0x7a; 16];
        let (mut x, mut h, b, c) = relay_hub(tmp.path(), offer);
        // Hub bukan pembuka: kedua kaki datang sebagai koneksi masuk (diparkir).
        h.peers.get_mut(&b).unwrap().dialer = false;
        h.peers.get_mut(&c).unwrap().dialer = false;
        park_conn(&mut x, &mut h, offer, c); // urutan sengaja terbalik: C dulu
        park_conn(&mut x, &mut h, offer, b);
        // Pemilihan: tiap kaki mendapat koneksi peer-nya sendiri.
        let kb = x.take_parked(offer, b).expect("parkir B");
        assert_eq!(kb.peer, b);
        assert_eq!(x.parked.len(), 1);
        assert_eq!(x.parked[0].peer, c);
        x.parked.push(kb);
        // drive: kedua kaki terpasang, parkir kosong, pekerja relay mulai.
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, c, &answer_yes(offer), false);
        }
        assert!(x.parked.is_empty());
        assert!(h.held.iter().any(|(n, _)| n == "xfer-relay"));
        assert!(x.events.iter().filter(|e| **e == "unparked").count() == 2);
    }

    /// tawaran yang ditolak mgr (tanpa izin terima) tidak menambah `meta`.
    #[test]
    fn tawaran_ditolak_mgr_tidak_menambah_meta() {
        let tmp = TempDir::new("xfer-k1");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        h.peers.get_mut(&P).unwrap().perms.files_receive = false;
        let mut x = part(tmp.path());
        up(&mut x, &mut h, P);
        {
            let mut cx = HookCtx::new(&mut h);
            for i in 0..5u8 {
                x.on_message(&mut cx, P, &inbound_offer([0x60 + i; 16]), false);
            }
        }
        assert!(x.views().is_empty(), "mgr tidak menyimpan tawaran");
        assert!(x.meta.is_empty(), "meta tawaran ditolak: {}", x.meta.len());
        // Bandingan: dengan izin, tawaran tersimpan dan meta dicatat.
        h.peers.get_mut(&P).unwrap().perms.files_receive = true;
        up(&mut x, &mut h, P);
        {
            let mut cx = HookCtx::new(&mut h);
            x.on_message(&mut cx, P, &inbound_offer([0x70; 16]), false);
        }
        assert_eq!(x.views().len(), 1);
        assert_eq!(x.meta.len(), 1);
    }

    #[test]
    fn ws4_k2_busy_publication_cancel_then_cache_pinned_to_os_token() {
        use crate::engine::api::SharingHooks;
        use crate::engine::sharing::Sharing;
        use crate::proto::{CancelReason, ClipPayload};
        let tmp = TempDir::new("k2-publish-pin");
        let mut h = MockHost::new();
        h.add_peer(P, 3, false);
        h.peers.get_mut(&P).unwrap().perms.control = true;
        let (backend, handle) = crate::testkit::MemoryClipboard::pair();
        let busy = Arc::new(AtomicBool::new(true));
        h.clip_override = Some(Box::new(BusyClipboard(backend, busy.clone())));
        let settings = Settings::secure_defaults("me", 1, tmp.path().into());
        let cfg = EngineConfig::new("me", 1, "test", tmp.path().into(), tmp.path().join("cache"));
        let mut s = Sharing::new(ME, &cfg, &settings);
        *s.xfer.cache.lock().unwrap() =
            Some(Cache::open(&tmp.path().join("published"), 100).unwrap());
        for n in 1..=2 {
            let offer = [n; 16];
            let clip = Message::ClipOffer {
                version: n.into(),
                origin: Origin {
                    id: P,
                    name: "A".into(),
                },
                explicit: true,
                payload: ClipPayload::Files { offer },
            };
            s.on_message(&mut HookCtx::new(&mut h), P, &clip);
            let dest = s
                .xfer
                .cache
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .reserve(offer, 20, h.now)
                .unwrap();
            std::fs::write(dest.join("item"), b"verified").unwrap();
            s.xfer.bridges.push(Bridge::Manifest(offer));
            s.xfer.clip_result(
                offer,
                P,
                &[(0, "item".into())],
                Some(dest.clone()),
                &[(0, PublishOutcome::Published { renamed: None })],
            );
            s.xfer.bridges.push(Bridge::Done(offer));
            let mut cx = HookCtx::new(&mut h);
            s.pump(&mut cx, vec![]);
            s.publish(&mut cx);
            assert!(s.clip.publication_pending(offer));
            assert!(s.files.contains_key(&offer));
            assert!(s.xfer.published_cache.contains(&offer));
            if n == 1 {
                s.on_message(
                    &mut cx,
                    P,
                    &Message::TransferCancel {
                        offer,
                        why: CancelReason::User,
                    },
                );
                assert!(!s.clip.publication_pending(offer));
                assert!(!s.files.contains_key(&offer));
                assert!(!s.xfer.published_cache.contains(&offer));
            } else {
                busy.store(false, Ordering::Release);
                let now = h.now + Duration::from_secs(1);
                h.now = now;
                s.tick(&mut HookCtx::new(&mut h), now);
                assert!(!s.clip.publication_pending(offer));
                assert!(!s.files.contains_key(&offer));
                assert_eq!(
                    handle.writes(),
                    vec![crate::ports::ClipContent::Files(vec![dest.join("item")])]
                );
                assert!(s.xfer.published_cache.contains(&offer));
                handle.external_set_text("replacement");
                let now = h.now + Duration::from_secs(1);
                h.now = now;
                s.tick(&mut HookCtx::new(&mut h), now);
                assert!(!s.xfer.published_cache.contains(&offer));
            }
        }
    }
    /// kunci cache dipegang pekerja saat `clip_result`: pelepasan dicatat dan
    /// dilakukan pada `tick` berikut.
    #[test]
    fn pelepasan_cache_tertunda_dilakukan_pada_tick_berikut() {
        let tmp = TempDir::new("xfer-k3");
        let mut h = MockHost::new();
        h.add_peer(P, 1, false);
        let mut x = part(tmp.path());
        let (offer, other) = ([0x5a; 16], [0x5b; 16]);
        let dest = {
            let mut c = Cache::open(&tmp.path().join("kc"), 100).unwrap();
            let d = c.reserve(offer, 80, h.now).unwrap();
            *x.cache.lock().unwrap() = Some(c);
            d
        };
        let tops = vec![(0u32, "f.txt".to_owned())];
        let results = vec![(0u32, PublishOutcome::Published { renamed: None })];
        let held = x.cache.clone();
        let guard = held.lock().unwrap(); // pekerja memegang kunci
        x.clip_result(offer, P, &tops, Some(dest), &results);
        x.release_unused_cache(h.now, |_| false);
        assert_eq!(x.published_cache, vec![offer]);
        drop(guard);
        x.release_unused_cache(h.now, |_| true);
        let later = h.now + Duration::from_secs(11 * 60);
        assert!(x
            .cache
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .reserve(other, 80, later)
            .is_err());
        x.release_unused_cache(h.now, |_| false);
        assert!(x.published_cache.is_empty());
        // Terlepas: kuota penuh (80/100) tetap bisa digusur setelah tenggang.
        let later = h.now + Duration::from_secs(11 * 60);
        let ok = x
            .cache
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .reserve(other, 80, later)
            .is_ok();
        assert!(ok, "entri yang dilepas harus bisa digusur");
    }
}
