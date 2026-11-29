//! Port adaptor (K-3). Modul murni: tanpa fitur `net`, tidak memuat tipe
//! `mio`/`rustls`. Ditulis WS-00, dibuktikan WS-04, lalu beku.
//!
//! Semua koordinat port (`Captured::Pointer`, `Activated`, `Barrier`, `warp`,
//! `release`) berada di ruang logis yang sama dengan `MonitorInfo` adaptor itu;
//! konversi dari dan ke koordinat OS adalah kewajiban adaptor.
#![allow(dead_code)]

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

pub trait InputSink: Send {
    fn caps(&self) -> SinkCaps;
    /// Daftar dan urutan yang sama dengan yang dikirim di `Hello`/`MonitorsChanged`.
    fn set_monitors(&mut self, monitors: &[MonitorInfo]);
    /// Kembali cepat. Kontrol yang tidak didukung: `Ok(())` + dihitung.
    /// `Err` HANYA bila penyerahan ke OS gagal atau izin hilang.
    fn dispatch(&mut self, input: Input) -> io::Result<()>;
    fn unsupported_count(&self) -> u64;
    fn cleanup_pending(&self) -> bool;
    fn finish_cleanup(&mut self) -> io::Result<()>;
}

// ---------------------------------------------------------------- capture

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Observe,
    Suppress,
}

/// Pintasan darurat "Kembali ke komputer ini" (Q-5, D-17, D-20). Dideteksi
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

impl Chord {
    /// HID usage (halaman keyboard 0x07) untuk `key`, atau `None` bila nama
    /// tidak ada dalam kosakata.
    pub fn key_usage(&self) -> Option<u16> {
        key_name_usage(&self.key)
    }

    /// Chord sah: `key` dikenal dan minimal satu modifier aktif (chord tanpa
    /// modifier akan memakan tuts biasa). `CaptureControl::set_chord` menolak
    /// chord yang tidak sah.
    pub fn is_valid(&self) -> bool {
        self.key_usage().is_some() && (self.ctrl || self.alt || self.shift || self.meta)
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceCaps {
    pub pointer_observe: bool,
    pub barriers: bool,
}

/// Segmen tepi, koordinat logis lokal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Barrier {
    pub id: u32,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordAction {
    /// Kembalikan fokus ke perangkat lokal.
    ReturnLocal,
    /// Lepas Broadcast.
    StopBroadcast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForceReason {
    SecureInput,
    TapTimeout,
    CompositorReleased,
    Watchdog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    PermissionLost,
    Fatal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Captured {
    /// `Motion` = delta mentah.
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
    /// Hanya bila `barriers`; `activation` = id buram dari compositor.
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

pub trait InputSource: Send {
    fn caps(&self) -> SourceCaps;
    fn start(&mut self, events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>>;
}

pub trait CaptureControl: Send {
    /// `Suppress` dapat ditolak (mis. SecureInput).
    fn set_mode(&self, mode: CaptureMode) -> io::Result<()>;
    /// Tanpa efek bila `!barriers`.
    fn set_barriers(&self, rev: u32, barriers: &[Barrier]) -> io::Result<()>;
    /// Kembalikan input ke lokal; pelepasan untuk aktivasi lama diabaikan.
    fn release(&self, activation: Option<u64>, at: Option<(i32, i32)>) -> io::Result<()>;
    fn warp(&self, x: i32, y: i32) -> io::Result<()>;
    /// Tuts/tombol fisik masih tertahan, dibaca dari OS (bukan dari event yang terlihat).
    fn any_held(&self) -> io::Result<bool>;
    /// Atur chord darurat (D-17, D-20). Sejak `start` sampai panggilan pertama,
    /// capture memakai `Chord::default()`, jadi mode tahan tidak pernah tanpa
    /// chord. Engine memanggilnya setelah tiap `start` berhasil dan saat
    /// `UpdateSettings` mengubah chord. Chord tidak sah (`!Chord::is_valid()`)
    /// → `Err(InvalidInput)` dan chord lama tetap berlaku.
    /// Saat chord terdeteksi dalam `Suppress`, capture sendiri (gagal-terbuka,
    /// tanpa menunggu router) turun ke `Observe`, tidak meneruskan tuts chord ke
    /// mana pun, lalu mengirim `Captured::Chord(ChordAction::ReturnLocal)`.
    fn set_chord(&self, chord: &Chord) -> io::Result<()>;
    /// Watchdog (D-20 "opsional", K-9 `TETITUTS_CAPTURE_MAX_SECS`): batas lama
    /// satu periode `Suppress` berturut, dihitung dari awal periode. Terlampaui →
    /// capture sendiri turun ke `Observe` lalu mengirim
    /// `Captured::ForceLocal(ForceReason::Watchdog)`. `None` = mati (bawaan).
    fn set_watchdog(&self, max: Option<Duration>) -> io::Result<()>;
    fn stop(self: Box<Self>);
}

// ---------------------------------------------------------------- monitor

pub trait MonitorProvider: Send {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>>;
    fn watch(&self, changed: Sender<()>);
}

// ---------------------------------------------------------------- clipboard

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipContent {
    Empty,
    Text(String),
    Files(Vec<PathBuf>),
}

/// Tanpa isi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipMeta {
    pub token: u64,
    pub kind: ClipKind,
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
    fn change_token(&self) -> u64;
    /// Jenis dan penanda saja; tidak membaca isi (dipakai pemantau).
    fn peek(&self) -> io::Result<ClipMeta>;
    /// Isi; hanya saat `ClipFetch` atau penulisan yang butuh pembanding.
    fn read(&self) -> io::Result<ClipRead>;
    /// Tulis hanya bila token == expect (jaminan per backend, D-12); kembalikan token baru.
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
    fn request(&self, which: PermKind) -> io::Result<()>;
}

pub trait PowerHint: Send {
    /// Penjaga aktivitas; dilepas saat di-drop.
    fn hold_active(&self, reason: &str) -> Box<dyn Send>;
}

// ---------------------------------------------------------------- BLE

/// Pipa pesan GATT dari `platform/ble`; `ble_link` membaginya menjadi kanal logis.
pub trait MessagePipe: Send {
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
    }
}
