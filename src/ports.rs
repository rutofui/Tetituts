//! Port adaptor. Modul murni: tanpa fitur `net`, tidak memuat tipe
//! `mio`/`rustls`.
//!
//! Semua koordinat port (`Captured::Pointer`, `Activated`, `Barrier`, `warp`,
//! `release`) berada di ruang logis yang sama dengan `MonitorInfo` adaptor itu;
//! konversi dari dan ke koordinat OS adalah kewajiban adaptor.
//!
//! Konvensi galat (semua port): `PermissionDenied` = izin OS hilang/ditolak
//! (termasuk Secure Input); `Unsupported` = backend ini tidak bisa selamanya;
//! `WouldBlock` = sementara tidak bisa, coba lagi (grab X sibuk, clipboard
//! Windows sibuk); `InvalidInput` = argumen salah; selain itu `Other`.

mod capture_queue;
mod fallback;
mod shared_drag;
pub use capture_queue::CaptureQueue;
pub use shared_drag::{SharedDragSource, SharedMotion};

use crate::lease::Input;
use crate::proto::{ClipKind, MonitorInfo};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- injeksi

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SinkCaps {
    /// Mendukung `Input::MoveTo`.
    pub pointer_absolute: bool,
    pub keyboard: bool,
    pub buttons: bool,
    pub scroll: bool,
}

/// Session status for backends with an explicit remote input consent dialog.
/// The desktop must still use `SinkCaps` to decide which input can be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteInputStatus {
    Starting,
    Ready,
    Paused,
    PermissionDenied,
    /// The desktop lacks an interface needed to receive input. Asking for
    /// another grant on the same backend cannot establish the session.
    Unsupported,
    Failed,
}

impl RemoteInputStatus {
    pub fn can_retry(self) -> bool {
        matches!(self, Self::PermissionDenied | Self::Failed)
    }
}

pub trait InputSink: Send {
    fn caps(&self) -> SinkCaps;
    fn remote_input_status(&self) -> Option<RemoteInputStatus> {
        None
    }
    /// Explicit user request only. Start the consent dialog on a worker.
    fn retry_remote_input(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Daftar dan urutan yang sama dengan yang dikirim di `Hello`/`MonitorsChanged`.
    fn set_monitors(&mut self, monitors: &[MonitorInfo]);
    /// Kembali cepat. Kontrol yang tidak didukung: `Ok(())` + dihitung.
    /// `Err` HANYA bila penyerahan ke OS gagal atau izin hilang.
    fn dispatch(&mut self, input: Input) -> io::Result<()>;
    fn unsupported_count(&self) -> u64;
    fn cleanup_pending(&self) -> bool;
    /// Called when the last input lease ends, even after a clean key-up.
    /// Release any held controls and discard per-session pointer, click and
    /// scroll state. Failure is retried before the next grant.
    fn finish_cleanup(&mut self) -> io::Result<()>;
    /// Posisi pointer OS saat ini, di ruang koordinat yang SAMA dengan
    /// `Captured::Pointer` pada OS itu, segar tepat setelah `dispatch`.
    /// Dipakai mode pointer bersama: pemegang pointer mendeteksi tepi untuk
    /// gerakan yang disuntikkan (capture mengabaikan event suntikan sendiri).
    /// `None` = tidak didukung/belum diketahui (bawaan).
    fn pointer(&self) -> Option<(i32, i32)> {
        None
    }
    /// Optional bridge to the native file source on this desktop. Only
    /// relative motion from the lease holding the primary button is eligible.
    fn shared_drag(&self) -> Option<&SharedDragSource> {
        None
    }
}

// ---------------------------------------------------------------- capture

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Observe,
    Suppress,
}

/// Pintasan darurat "Kembali ke komputer ini". Dideteksi
/// di dalam capture platform sendiri, jadi tipe ini tinggal di modul murni
/// (paket platform memakai inti tanpa `net`); `engine::api::Chord` adalah
/// re-export-nya. Bentuk serde (`settings.json`, IPC) tidak berubah.
///
/// Modifier cocok tanpa memandang sisi (kiri/kanan): `ctrl` = Control,
/// `alt` = Option/Alt, `shift` = Shift, `meta` = Command/Windows/Super.
///
/// `key` = nama tuts fisik platform-netral menurut kosakata W3C UI Events
/// `KeyboardEvent.code` (sama dengan yang dibaca UI saat merekam pintasan).
/// Kosakata yang sah adalah tepat nama yang dipetakan [`Chord::key_usage`]:
/// `KeyA`..`KeyZ`, `Digit0`..`Digit9`, `F1`..`F24`, `Escape`, `Enter`, `Tab`,
/// `Space`, `Backspace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`,
/// `PageDown`, `ArrowUp`/`Down`/`Left`/`Right`, `Minus`, `Equal`,
/// `BracketLeft`, `BracketRight`, `Backslash`, `Semicolon`, `Quote`,
/// `Backquote`, `Comma`, `Period`, `Slash`, `CapsLock`, `PrintScreen`,
/// `ScrollLock`, `Pause`. Adaptor membandingkan HID usage hasil
/// [`Chord::key_usage`] dengan HID usage tuts yang ditekan (`Control::Key`,
/// K-1), sehingga tidak ada tabel nama per adaptor.
///
/// Aturan pencocokan (sama untuk keempat adaptor capture, lewat
/// [`Chord::matches`]): chord cocok pada `Down` tuts `key` saat himpunan
/// modifier yang sedang tertahan SAMA PERSIS dengan modifier chord
/// (ctrl/alt/shift/meta, tanpa memandang sisi kiri/kanan). Himpunan lebih
/// besar (mis. Ctrl+Option+Shift+Cmd+Esc terhadap bawaan) maupun lebih kecil
/// TIDAK cocok. Setelah cocok, `Down`, auto-repeat, dan `Up` tuts `key` itu
/// ditelan (tidak diteruskan ke mana pun, tidak dikirim sebagai `Input`);
/// modifier yang sudah terkirim ke tujuan dilepas lewat aturan pelepasan
/// sesi. Chord tak sah (`!is_valid()`) tidak pernah cocok.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    pub key: String,
}

impl Default for Chord {
    /// `Ctrl+Option+Shift+Escape`.
    fn default() -> Self {
        Chord {
            ctrl: true,
            alt: true,
            shift: true,
            meta: false,
            key: "Escape".to_string(),
        }
    }
}

/// Himpunan modifier yang tertahan, tanpa sisi kiri/kanan. Adaptor mengisinya
/// dari status modifier OS/event (Control, Option/Alt, Shift, Command/Win/Super)
/// untuk [`Chord::matches`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChordMods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Chord {
    /// Modifier chord sebagai [`ChordMods`].
    pub fn mods(&self) -> ChordMods {
        ChordMods {
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            meta: self.meta,
        }
    }

    /// Fungsi murni pencocokan untuk adaptor capture: `true` bila chord sah,
    /// `usage` (HID usage tuts yang ditekan, K-1) sama dengan [`Chord::key_usage`],
    /// dan `held` SAMA PERSIS dengan [`Chord::mods`] (bukan superset/subset).
    /// Dipanggil pada `Down` tuts non-modifier; pemanggil juga menelan
    /// auto-repeat dan `Up` tuts itu setelah cocok.
    pub fn matches(&self, held: ChordMods, usage: u16) -> bool {
        self.is_valid() && held == self.mods() && self.key_usage() == Some(usage)
    }

    /// HID usage (halaman keyboard 0x07) untuk `key`, atau `None` bila nama
    /// tidak ada dalam kosakata.
    pub fn key_usage(&self) -> Option<u16> {
        key_name_usage(&self.key)
    }

    /// Chord sah: `key` dikenal dan minimal satu dari Ctrl, Alt, atau Meta aktif.
    /// Chord tanpa modifier memakan tuts biasa; chord yang hanya memakai Shift
    /// memakan ketikan huruf besar dan simbol di perangkat yang dikendalikan.
    /// `CaptureControl::set_chord` menolak chord yang tidak sah.
    pub fn is_valid(&self) -> bool {
        self.key_usage().is_some() && (self.ctrl || self.alt || self.meta)
    }
}

/// Pengaturan untuk satu sesi capture. Setiap sumber baru memakai chord
/// bawaan dan watchdog nonaktif sampai nilai yang valid diterapkan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureSettings {
    chord: Chord,
    watchdog: Option<Duration>,
}

impl CaptureSettings {
    /// Chord tak sah -> `InvalidInput` dan chord lama TETAP.
    pub fn set_chord(&mut self, chord: &Chord) -> io::Result<()> {
        if !chord.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Input capture: the shortcut requires a recognized key and a modifier",
            ));
        }
        self.chord = chord.clone();
        Ok(())
    }

    /// `Some(0)` -> `InvalidInput`; `None` mematikan watchdog.
    pub fn set_watchdog(&mut self, max: Option<Duration>) -> io::Result<()> {
        if max == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Input capture: the watchdog timeout must be greater than zero",
            ));
        }
        self.watchdog = max;
        Ok(())
    }

    pub fn chord(&self) -> &Chord {
        &self.chord
    }

    pub fn watchdog(&self) -> Option<Duration> {
        self.watchdog
    }
}

/// Peta kosakata `Chord::key` → HID usage halaman keyboard.
fn key_name_usage(name: &str) -> Option<u16> {
    fn index_in(name: &str, prefix: &str, lo: u32, hi: u32) -> Option<u32> {
        let rest = name.strip_prefix(prefix)?;
        let n: u32 = rest.parse().ok()?;
        // Bentuk kanonis saja: tanpa nol di depan atau tanda (`F01`, `Digit+1` ditolak).
        ((lo..=hi).contains(&n) && rest == n.to_string()).then_some(n)
    }
    if let Some(rest) = name.strip_prefix("Key") {
        let b = rest.as_bytes();
        if b.len() == 1 && b[0].is_ascii_uppercase() {
            return Some(0x04 + u16::from(b[0] - b'A'));
        }
        return None;
    }
    if name.starts_with("Digit") {
        let d = index_in(name, "Digit", 0, 9)?;
        return Some(if d == 0 { 0x27 } else { 0x1E + d as u16 - 1 });
    }
    if name.starts_with('F') && name.len() > 1 && name[1..].bytes().all(|c| c.is_ascii_digit()) {
        let f = index_in(name, "F", 1, 24)? as u16;
        return Some(if f <= 12 { 0x3A + f - 1 } else { 0x68 + f - 13 });
    }
    Some(match name {
        "Enter" => 0x28,
        "Escape" => 0x29,
        "Backspace" => 0x2A,
        "Tab" => 0x2B,
        "Space" => 0x2C,
        "Minus" => 0x2D,
        "Equal" => 0x2E,
        "BracketLeft" => 0x2F,
        "BracketRight" => 0x30,
        "Backslash" => 0x31,
        "Semicolon" => 0x33,
        "Quote" => 0x34,
        "Backquote" => 0x35,
        "Comma" => 0x36,
        "Period" => 0x37,
        "Slash" => 0x38,
        "CapsLock" => 0x39,
        "PrintScreen" => 0x46,
        "ScrollLock" => 0x47,
        "Pause" => 0x48,
        "Insert" => 0x49,
        "Home" => 0x4A,
        "PageUp" => 0x4B,
        "Delete" => 0x4C,
        "End" => 0x4D,
        "PageDown" => 0x4E,
        "ArrowRight" => 0x4F,
        "ArrowLeft" => 0x50,
        "ArrowDown" => 0x51,
        "ArrowUp" => 0x52,
        _ => return None,
    })
}

/// macOS/Windows/X11: `(true, false)`; Wayland: `(false, true)`.
/// `(false, false)` = tidak ada sumber: engine tidak mengiklankan
/// `CONTROL_SOURCE` dan `InputSource::start` → `Err(Unsupported)` (komponen nol
/// K-8, Wayland tanpa portal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceCaps {
    pub pointer_observe: bool,
    pub barriers: bool,
}

/// Segmen tepi, koordinat logis lokal. `id >= 1` (0 tidak sah) dan segmen
/// sejajar sumbu (`x1 == x2` atau `y1 == y2`). Sesuai InputCapture, kedua ujung
/// inklusif, tetapi posisi batas kanan/bawah ialah x + lebar atau y + tinggi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Barrier {
    pub id: u32,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

/// Capture HANYA mengirim `Captured::Chord(ChordAction::ReturnLocal)` saat chord
/// terdeteksi. Router yang menafsirkannya: bila sedang Broadcast → akhiri
/// Broadcast dan kembali lokal; selain itu → kembali lokal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordAction {
    /// Satu-satunya nilai yang dikirim adaptor capture. "Akhiri Broadcast
    /// (bila sedang) dan kembali lokal."
    ReturnLocal,
    /// Cadangan: TIDAK dikirim adaptor capture (varian dipertahankan demi
    /// bentuk enum yang beku).
    StopBroadcast,
}

/// Counts from a single physical probe. No key codes or button numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldSummary {
    pub non_modifiers: u32,
    pub stale: u32,
    pub modifiers: u32,
    pub button: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapEvent {
    Disabled,
    Enabled,
    StaleAdded(u32),
    StaleReleased(u32),
    SuppressBlocked {
        local: usize,
        remote: usize,
        summary: HeldSummary,
    },
}

pub type TapObserver = Arc<dyn Fn(TapEvent) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForceReason {
    SecureInput,
    TapTimeout,
    CompositorReleased,
    Watchdog,
    /// Antrean `SyncSender<Captured>` macet melewati ambang (mis. 250 ms):
    /// adaptor turun ke `Observe` lalu mengirim `ForceLocal(Overflow)`; sumber
    /// tetap hidup. Aturan antrean penuh: lihat [`InputSource`].
    Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    PermissionLost,
    Fatal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Captured {
    /// `Motion` = delta mentah. Sumber TIDAK PERNAH mengirim `Input::MoveTo`
    /// (tipe `Input` mengizinkannya, kontrak sumber tidak).
    Input {
        input: Input,
        at: Instant,
    },
    /// Hanya bila `pointer_observe`.
    Pointer {
        x: i32,
        y: i32,
        at: Instant,
    },
    /// Hanya bila `barriers`. `rev` = `rev` pada `set_barriers` terakhir yang
    /// berhasil; `activation` = id aktivasi compositor (u32) diperlebar ke u64,
    /// buram bagi engine.
    Activated {
        rev: u32,
        activation: u64,
        barrier: u32,
        x: i32,
        y: i32,
    },
    Chord(ChordAction),
    /// Sumber TETAP hidup.
    ForceLocal(ForceReason),
    /// Sumber mati.
    Stopped(StopReason),
}

/// Aturan antrean (`SyncSender<Captured>`): callback tap/hook/utas capture
/// memakai `try_send` dan TIDAK PERNAH memblokir (tap/hook timeout menonaktifkan
/// tap; memblokir utas capture membuat chord tak terdeteksi dan pengguna
/// terkunci). Bila penuh: `Motion`/`Scroll`/`Pointer` digabung (delta
/// dijumlahkan) di akumulator lokal; `Down`/`Up`/`Chord`/`ForceLocal`/`Stopped`
/// tidak boleh dibuang. Bila backlog esensial melewati ambang, adaptor turun ke
/// `Observe` dan melapor `ForceLocal(ForceReason::Overflow)`.
pub trait InputSource: Send {
    fn set_tap_observer(&mut self, _observer: TapObserver) {}
    /// `SourceCaps` semua `false` = tidak ada sumber (lihat [`SourceCaps`]).
    fn caps(&self) -> SourceCaps;
    /// Boleh memblokir sampai dialog izin selesai (Wayland/portal); engine
    /// memanggilnya dari pekerja, bukan dari loop engine. Gagal:
    /// `PermissionDenied` (izin ditolak), `Unsupported` (tanpa sumber), atau `Other`.
    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>>;

    /// Backends waiting for user consent should observe `cancel` while
    /// starting. The controller sets it on disable or shutdown, including
    /// while a portal is still showing a permission dialog.
    fn start_cancellable(
        &mut self,
        events: SyncSender<Captured>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> io::Result<Box<dyn CaptureControl>> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.start(events)
    }
}

pub trait CaptureControl: Send {
    /// ACK Suppress menjamin callback sudah menahan input dan pointer lokal.
    /// Tolak bila Down milik lokal belum memperoleh Up pasangannya. Saat
    /// kembali Observe, tahan Up fisik susulan untuk Down milik remote.
    /// `Suppress` dapat ditolak (mis. SecureInput: `PermissionDenied`/`WouldBlock`;
    /// grab X sibuk: `WouldBlock`). Backend `barriers` (Wayland): `Suppress` tanpa
    /// aktivasi aktif → `Err(Unsupported)`, dengan aktivasi aktif → `Ok`;
    /// `Observe` saat aktivasi aktif ≡ `release(aktivasi sekarang, None)`.
    /// Backend `pointer_observe`: kembali ke lokal = `set_mode(Observe)` lalu `warp(at)`.
    fn set_mode(&self, mode: CaptureMode) -> io::Result<()>;
    /// Timestamp efektif perubahan mode, dari jam yang sama dengan Captured::Input.at.
    /// Backend yang dapat menerima input remote sebelum jawaban set_mode sampai
    /// ke engine menyediakan batas ini agar Down pertama tetap dapat diteruskan.
    /// Tanpa timestamp, engine hanya menerima input sejak ACK lokal.
    fn suppress_started_at(&self) -> Option<Instant> {
        None
    }
    /// Tanpa efek bila `!barriers`. Semua-atau-tidak: bila sebagian segmen gagal
    /// di compositor → `Err(InvalidInput)` (pesan memuat id) dan himpunan lama
    /// tidak berlaku. `Barrier.id >= 1`, segmen sejajar sumbu.
    fn set_barriers(&self, rev: u32, barriers: &[Barrier]) -> io::Result<()>;
    /// Kembalikan input ke lokal; pelepasan untuk aktivasi lama diabaikan.
    /// Backend `pointer_observe`: `release(None, at)` ≡ `set_mode(Observe)` +
    /// `warp(at)`, idempoten. Backend `barriers`: `Release(activation, at)`.
    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()>;
    /// Engine memanggilnya HANYA bila `caps().pointer_observe`; backend
    /// `barriers` → `Err(Unsupported)`.
    fn warp(&self, x: i32, y: i32) -> io::Result<()>;
    /// Tahan kursor yang terlihat pada tepi asal saat capture aktif, bila
    /// backend dapat memisahkan posisi kursor dari gerakan mouse. Backend
    /// yang memerlukan park mengembalikan hasil aktual dari utas capture.
    /// Default berlaku bila set_mode(Suppress) sudah menahan pointer langsung.
    fn park_cursor(&self, _x: i32, _y: i32) -> io::Result<()> {
        Ok(())
    }
    /// Mode pointer bersama: sembunyikan kursor lokal selama `Suppress`, bukan
    /// hanya menahannya. Berlaku sejak `Suppress` berikutnya; setiap jalur
    /// kembali ke `Observe` (termasuk gagal-terbuka) WAJIB menampilkannya lagi.
    /// Bawaan tanpa efek (X11: `Suppress` sudah menyembunyikan kursor). Backend
    /// juga memakainya sebagai sakelar perilaku khusus mode bersama (macOS:
    /// sembunyikan + modifier lokal; Windows: gerakan suntikan saat `Suppress`).
    /// Mati sejak tiap `start`.
    fn set_hide_cursor(&self, _on: bool) {}
    /// Tuts/tombol fisik masih tertahan, dibaca dari OS (bukan dari event yang
    /// terlihat). Pengecualian Wayland: OS tak punya keadaan fisik global, jadi
    /// dipakai keadaan terlacak dari event sejak aktivasi; saat tak aktif `Ok(false)`.
    fn any_held(&self) -> io::Result<bool>;

    /// Return the decision and optional counts from exactly the same sample.
    fn held_sample(&self) -> io::Result<(bool, Option<HeldSummary>)> {
        self.any_held().map(|held| (held, None))
    }
    /// Atur chord darurat. Chord yang berlaku di-reset ke
    /// `Chord::default()` pada tiap `start` dan bertahan sampai `set_chord`
    /// berikutnya, jadi mode tahan tidak pernah tanpa chord. Engine
    /// memanggilnya setelah tiap `start` berhasil dan saat `UpdateSettings`
    /// mengubah chord. Chord tidak sah (`!Chord::is_valid()`) →
    /// `Err(InvalidInput)` dan chord lama tetap berlaku.
    /// Pencocokan: [`Chord::matches`] (modifier tertahan SAMA PERSIS; `Down`,
    /// auto-repeat, dan `Up` tuts chord ditelan; modifier yang sudah terkirim
    /// dilepas lewat aturan pelepasan sesi WS-13).
    /// Saat chord terdeteksi dalam `Suppress`, capture sendiri (gagal-terbuka,
    /// tanpa menunggu router) turun ke `Observe`, menelan tuts chord, lalu
    /// mengirim `Captured::Chord(ChordAction::ReturnLocal)` (hanya nilai itu).
    /// Deteksi WAJIB dalam `Suppress`; dalam `Observe` opsional (macOS tanpa tap
    /// keyboard tidak mendeteksi; Wayland tanpa event tidak mendeteksi). Bila
    /// terdeteksi dalam `Observe`, hanya `Chord(ReturnLocal)` yang dikirim.
    fn set_chord(&self, chord: &Chord) -> io::Result<()>;
    /// Watchdog (D-20 "opsional", K-9 `TETITUTS_CAPTURE_MAX_SECS`): batas lama
    /// satu periode `Suppress` berturut, dihitung dari awal periode. Terlampaui →
    /// capture sendiri turun ke `Observe` lalu mengirim
    /// `Captured::ForceLocal(ForceReason::Watchdog)`. `None` = mati (bawaan,
    /// juga sejak tiap `start`). Nilai berasal dari
    /// `DevHooks.capture_max_secs`/`TETITUTS_CAPTURE_MAX_SECS`, diserahkan engine.
    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()>;
    fn stop(self: Box<Self>);
}

// ---------------------------------------------------------------- monitor

pub trait MonitorProvider: Send {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>>;
    /// Dipanggil sekali per adaptor. Tanpa "unwatch": adaptor berhenti saat
    /// `send` gagal (penerima di-drop). Kejadian beruntun digabung (debounce).
    fn watch(&self, changed: Sender<()>);
}

// ---------------------------------------------------------------- clipboard

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipContent {
    Empty,
    Text(String),
    Files(Vec<PathBuf>),
}

/// Kemampuan clipboard backend. Dipakai engine untuk bit `CLIP_TEXT`/`CLIP_FILES`
/// di `Hello.caps`. Komponen nol: `ClipCaps::default()` (semua `false`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipCaps {
    pub text: bool,
    pub files: bool,
}

/// Tanpa isi. Bila clipboard tidak tersedia, `change_token()` konstan `0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipMeta {
    pub token: u64,
    /// `None` = clipboard kosong ATAU jenis tidak didukung (mis. gambar saja;
    /// RTF tidak termasuk: adaptor macOS melaporkannya sebagai `Text` karena macOS
    /// menyediakan teks polos):
    /// tidak diumumkan, tetapi token tetap berubah sehingga "salinan lokal baru"
    /// membatalkan penerapan. Bila teks dan berkas ada bersamaan (Finder),
    /// `Files` didahulukan atas `Text`. `Some(Text { bytes: 0 })` BUKAN "teks
    /// kosong" melainkan "teks, ukuran tidak diketahui tanpa membaca isi"
    /// (selaras `proto::ClipKind`); teks kosong tidak dibedakan dan tidak diumumkan.
    pub kind: Option<ClipKind>,
    pub sensitive: bool,
    pub ours: bool,
}

/// `sensitive`: ditandai rahasia/sementara oleh sumber → tidak diumumkan.
/// `ours`: ditulis instans Tetituts (penanda asal) → tidak diumumkan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRead {
    pub token: u64,
    pub content: ClipContent,
    pub sensitive: bool,
    pub ours: bool,
}

#[derive(Debug)]
pub enum ClipWriteError {
    /// token ≠ expect
    Changed,
    Io(io::Error),
}

pub trait ClipboardBackend: Send {
    /// Kemampuan saat ini untuk `Hello.caps` (`CLIP_TEXT`/`CLIP_FILES`).
    /// Izin portal bisa tiba atau dicabut setelah startup. Engine membuat
    /// sesi baru bila kemampuan yang diumumkan berubah.
    fn caps(&self) -> ClipCaps;
    fn change_token(&self) -> u64;
    /// Jenis dan penanda saja; tidak membaca isi (dipakai pemantau).
    fn peek(&self) -> io::Result<ClipMeta>;
    /// Isi; hanya saat `ClipFetch` atau penulisan yang butuh pembanding.
    fn read(&self) -> io::Result<ClipRead>;
    /// Tulis hanya bila token == expect (jaminan per backend, D-12); kembalikan token baru.
    /// `ClipWriteError::Io(WouldBlock)` = clipboard sibuk (Windows): engine
    /// mencoba ulang pada siklus polling berikutnya, bukan `Changed`.
    fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError>;
    fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError>;
    fn clear_if_token(&mut self, token: u64) -> io::Result<bool>;
}

// ---------------------------------------------------------------- sesi OS, izin, daya

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Locked,
    Unlocked,
    WillSleep,
    DidWake,
}

pub trait SessionWatch: Send {
    /// Block control until the adapter explicitly reports an unlocked session.
    fn requires_initial_state(&self) -> bool {
        false
    }

    /// Dipanggil sekali per adaptor; berhenti saat `send` gagal (penerima di-drop).
    fn watch(&self, events: Sender<SessionEvent>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermKind {
    PostEvents,
    ListenEvents,
    Accessibility,
    LocalNetwork,
    Bluetooth,
    Pasteboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermState {
    Granted,
    Denied,
    NotDetermined,
    /// Tidak berlaku di OS/backend ini.
    NotApplicable,
    Unknown,
}

/// Disajikan di `AppState.os_permissions` dan perintah `os_permissions_status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermStatus {
    pub post_events: PermState,
    pub listen_events: PermState,
    pub accessibility: PermState,
    pub local_network: PermState,
    pub bluetooth: PermState,
    pub pasteboard: PermState,
}

impl PermStatus {
    /// Semua izin berstatus sama (pembantu tes dan adaptor sederhana).
    pub fn uniform(state: PermState) -> Self {
        Self {
            post_events: state,
            listen_events: state,
            accessibility: state,
            local_network: state,
            bluetooth: state,
            pasteboard: state,
        }
    }
}

pub trait OsPermissions: Send {
    fn status(&self) -> PermStatus;
    /// Asinkron: memicu dialog/permintaan lalu kembali segera; hasilnya dibaca
    /// dengan memoll `status()`.
    fn request(&self, which: PermKind) -> io::Result<()>;
}

pub trait PowerHint: Send {
    /// Keep the app responsive while a computer is connected. Never blocks idle
    /// sleep, since a connection can stay open for days. Dropping it ends the hold.
    fn hold_active(&self, reason: &str) -> Box<dyn Send>;

    /// Keep the system from going to sleep on its own while remote input or a file
    /// transfer is using this computer. Sleep that the user asks for still works.
    /// The default holds nothing. Dropping it ends the hold.
    fn hold_awake(&self, _reason: &str) -> Box<dyn Send> {
        Box::new(())
    }
}

// ---------------------------------------------------------------- BLE

/// Pipa pesan GATT dari `platform/ble`; `ble_link` membaginya menjadi kanal logis.
pub trait MessagePipe: Send {
    /// Current maximum outbound GATT value, including link headers. A peer
    /// can use a different size. Negotiation can finish after subscription.
    fn mtu(&self) -> usize;
    /// `WouldBlock` bila penuh.
    fn try_send(&mut self, msg: &[u8]) -> io::Result<()>;
    fn try_recv(&mut self) -> io::Result<Option<Vec<u8>>>;
    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BleCandidate {
    /// Id kandidat buram dari platform (dipakai `BleTransport::connect`, `Endpoint::Ble`).
    pub id: String,
    pub name: String,
    pub rssi: Option<i16>,
}

pub trait BleTransport: Send {
    fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()>;
    fn advertise(&self, on: bool, incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()>;
    fn connect(&self, candidate: &str) -> io::Result<Box<dyn MessagePipe>>;
}

// ---------------------------------------------------------------- kumpulan adaptor

pub struct Adapters {
    /// `SinkCaps` semua `false` = tidak ada tujuan (tanpa `CONTROL_TARGET`).
    pub sink: Box<dyn InputSink>,
    pub source: Box<dyn InputSource>,
    pub monitors: Box<dyn MonitorProvider>,
    pub clipboard: Box<dyn ClipboardBackend>,
    pub session: Box<dyn SessionWatch>,
    pub permissions: Box<dyn OsPermissions>,
    pub power: Box<dyn PowerHint>,
    /// `None` tanpa fitur desktop `ble`.
    pub ble: Option<Box<dyn BleTransport>>,
}

// ---------------------------------------------------------------- aliran byte

/// Aliran byte non-blocking, bebas mio/rustls.
pub trait DuplexIo: Send {
    /// May the mux seal a new TLS record? A transport returning false must
    /// wake the writer when ready. Already sealed records always drain.
    fn can_start_record(&mut self) -> bool {
        true
    }
    /// `WouldBlock` bila kosong; `Ok(0)` = tutup.
    fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// `WouldBlock` bila penuh.
    fn try_write(&mut self, buf: &[u8]) -> io::Result<usize>;
    /// Dipanggil implementasi saat menjadi siap baca atau tulis.
    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>);
    fn shutdown(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_settings_reject_invalid_changes_atomically() {
        let mut settings = CaptureSettings::default();
        assert_eq!(settings.chord(), &Chord::default());
        assert_eq!(settings.watchdog(), None);
        let mut chord = Chord {
            key: "KeyM".into(),
            ..Chord::default()
        };
        settings.set_chord(&chord).unwrap();
        settings
            .set_watchdog(Some(Duration::from_millis(1)))
            .unwrap();
        let saved = settings.clone();
        chord.key.clear();
        assert_eq!(
            settings.set_chord(&chord).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            settings
                .set_watchdog(Some(Duration::ZERO))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(settings, saved);
        settings.set_watchdog(None).unwrap();
        assert_eq!(settings.watchdog(), None);
        assert_eq!(settings.chord(), saved.chord());
    }

    #[test]
    fn chord_default_without_net() {
        let c = Chord::default();
        assert!(c.ctrl && c.alt && c.shift && !c.meta);
        assert_eq!(c.key, "Escape");
        assert_eq!(c.key_usage(), Some(0x29));
        assert!(c.is_valid());
    }

    #[test]
    fn chord_serde_shape_is_stable() {
        let v = serde_json::to_value(Chord::default()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "ctrl": true, "alt": true, "shift": true, "meta": false, "key": "Escape"
            })
        );
        // `#[serde(default)]`: bidang yang hilang diisi bawaan.
        let c: Chord = serde_json::from_str(r#"{"key":"KeyQ","meta":true}"#).unwrap();
        assert!(c.ctrl && c.meta);
        assert_eq!(c.key_usage(), Some(0x14));
    }

    #[test]
    fn chord_key_vocabulary() {
        let u = |k: &str| {
            Chord {
                key: k.to_string(),
                ..Chord::default()
            }
            .key_usage()
        };
        assert_eq!(u("KeyA"), Some(0x04));
        assert_eq!(u("KeyZ"), Some(0x1D));
        assert_eq!(u("Digit1"), Some(0x1E));
        assert_eq!(u("Digit9"), Some(0x26));
        assert_eq!(u("Digit0"), Some(0x27));
        assert_eq!(u("F1"), Some(0x3A));
        assert_eq!(u("F12"), Some(0x45));
        assert_eq!(u("F13"), Some(0x68));
        assert_eq!(u("F24"), Some(0x73));
        assert_eq!(u("ArrowUp"), Some(0x52));
        assert_eq!(u("Pause"), Some(0x48));
        for bad in [
            "",
            "Key",
            "Keya",
            "KeyAB",
            "Digit10",
            "F0",
            "F25",
            "F",
            "Fx",
            "F01",
            "Digit00",
            "Digit+1",
            "escape",
            "ShiftLeft",
        ] {
            assert_eq!(u(bad), None, "{bad}");
        }
    }

    fn mods(ctrl: bool, alt: bool, shift: bool, meta: bool) -> ChordMods {
        ChordMods {
            ctrl,
            alt,
            shift,
            meta,
        }
    }

    #[test]
    fn chord_matches_exact_modifiers_and_key() {
        let c = Chord::default();
        assert_eq!(c.mods(), mods(true, true, true, false));
        assert!(c.matches(mods(true, true, true, false), 0x29));
        // superset (Ctrl+Opt+Shift+Cmd+Esc) tidak cocok
        assert!(!c.matches(mods(true, true, true, true), 0x29));
        // subset tidak cocok
        assert!(!c.matches(mods(true, true, false, false), 0x29));
        assert!(!c.matches(ChordMods::default(), 0x29));
        // modifier berbeda, jumlah sama
        assert!(!c.matches(mods(true, true, false, true), 0x29));
        // tuts lain
        assert!(!c.matches(mods(true, true, true, false), 0x2A));
    }

    #[test]
    fn invalid_chord_never_matches() {
        let bad_key = Chord {
            key: "Nope".into(),
            ..Chord::default()
        };
        assert!(!bad_key.matches(bad_key.mods(), 0x29));
        let no_mods = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: "Escape".into(),
        };
        assert!(!no_mods.is_valid());
        assert!(!no_mods.matches(ChordMods::default(), 0x29));
    }

    #[test]
    fn chord_validity_requires_modifier_and_known_key() {
        let c = Chord {
            key: "Nope".into(),
            ..Chord::default()
        };
        assert!(!c.is_valid());
        let c = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: "Escape".into(),
        };
        assert!(!c.is_valid());
        let shift_only = Chord {
            ctrl: false,
            alt: false,
            shift: true,
            meta: false,
            key: "KeyA".into(),
        };
        assert!(!shift_only.is_valid(), "Shift saja memakan huruf besar");
        for (ctrl, alt, meta) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let c = Chord {
                ctrl,
                alt,
                shift: true,
                meta,
                key: "KeyA".into(),
            };
            assert!(c.is_valid());
        }
    }
}
