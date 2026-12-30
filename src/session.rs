//! Sesi kendali per peer di atas `link::Mux` (WS-30 sub-tugas 1; K-2 aturan
//! `Hello`/`Bye`, K-1 lease, D-06).
//!
//! # Peran berkas ini
//! Satu sesi = satu koneksi kendali yang sudah menjadi `Mux`. Berkas ini TIDAK
//! memiliki state engine; ia hanya:
//!
//! 1. `SessionCore`: mesin status murni (tanpa thread, tanpa I/O, waktu
//!    disuntik) untuk satu sesi: `Hello` pertama dari kedua sisi, versi,
//!    jawaban `Ping`/`Pong` aplikasi, `Bye`, dan KLASIFIKASI tiap `Inbound`
//!    menjadi `Action` (kirim, laporkan ke aktor, teruskan ke thread router
//!    pengendali, teruskan ke thread tujuan, tutup).
//! 2. `spawn_pump`: thread "tetituts-sess" yang menguras `Receiver<Inbound>`
//!    milik mux (WAJIB dikuras terus, lihat `link.rs` "Saluran masuk berbatas"),
//!    menjalankan `SessionCore`, dan menerapkan `Action` lewat `SessionHost`.
//! 3. `duplicate_verdict`: aturan satu koneksi kendali per pasangan,
//!    fungsi murni yang dipanggil aktor (`mod.rs`) saat koneksi tiba.
//!
//! # Yang BUKAN urusan berkas ini
//! Kebijakan grant (aktor + `control::grant_policy`), keadaan peer, penyimpanan,
//! rute, dan pembuatan `Mux` (aktor memanggil `Connection::into_nonblocking` +
//! `Mux::spawn`, lalu `spawn_pump`).
//!
//! # Keepalive
//! Keepalive transport (Ping/Pong `n >= link::KEEPALIVE_N_BASE`, mati 6 detik
//! -> `Inbound::Closed(TimedOut)`) dikerjakan `Mux`. `SessionCore` hanya
//! menjawab `Ping { n }` aplikasi (n < `KEEPALIVE_N_BASE`) dengan `Pong { n }`
//! dan mengabaikan `Pong`.
//!
//! # Klasifikasi pesan (saat `Ready`)
//! | Masukan | Tujuan |
//! |---|---|
//! | `Frame::Grant`, `Frame::Challenge` | thread router pengendali (`Action::Controller`) |
//! | `Frame::Response`, `Frame::Input` | thread tujuan (`Action::Target`) |
//! | `Frame::End` | KEDUANYA (id disaring pemiliknya) |
//! | `Msg(LeaseDenied)`, `Msg(LeaseEnded)`, `Msg(Holder)` | thread router pengendali |
//! | `Msg(LeaseRequest)` | aktor (`Upward::LeaseRequest`; kebijakan grant ada di aktor) |
//! | `Msg(Bye)` | aktor (`Upward::Closed(PeerBye)`) lalu sesi berhenti |
//! | `Msg(Ping)` | `Send(Pong)`; `Msg(Pong)` diabaikan |
//! | `Msg(Hello)` kedua | pelanggaran protokol (`Close`) |
//! | pesan lain (`MonitorsChanged`, `PermsChanged`, `Roster`, `Identify`, `Clip*`, `Transfer*`, `Drag*`) | aktor (`Upward::Msg`) |
//!
//! Frame lease/`Msg` selain `Bye` SEBELUM `Hello` = pelanggaran protokol. `Hello`
//! tidak datang dalam `HELLO_TIMEOUT` = `Close(HelloTimeout)`. Versi `Hello`
//! != `PROTO_VERSION` = `Send(Bye { VersionMismatch })` + `Close(VersionMismatch)`.
//!
//! # Urutan dan kausalitas
//! Frame lease hanya boleh diteruskan langsung ke thread kendali/tujuan setelah
//! aktor mendaftarkan peer di thread itu. Itu terjamin kausalitas: lawan hanya
//! mengirim `Grant`/`Challenge` setelah kita mengirim `LeaseRequest` (kita sudah
//! mendaftarkannya), dan hanya mengirim `Response`/`Input` setelah kita memberi
//! `Grant` (aktor sudah mendaftarkannya). Frame yang tiba untuk peer yang belum
//! atau tidak lagi terdaftar DIBUANG oleh thread penerima (bukan galat).

use crate::control_session::Frame;
use crate::link::{Inbound, MuxHandle, KEEPALIVE_N_BASE};
use crate::proto::{
    ByeReason, Caps, DeviceId, LeasePurpose, Message, MonitorInfo, Os, Perms, PROTO_VERSION,
};
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Batas menunggu `Hello` lawan sejak sesi mulai (pump sudah mengirim `Hello` kita).
pub(crate) const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

// ------------------------------------------------------------------ Hello

/// Isi `Message::Hello` (sisi mana pun). Disusun aktor dari state-nya saat
/// koneksi dibuat; perubahan sesudahnya lewat `MonitorsChanged`/`PermsChanged`,
/// BUKAN `Hello` baru.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HelloInfo {
    pub name: String,
    pub os: Os,
    pub caps: Caps,
    /// Peran pengendali (`settings.controller`).
    pub controller: bool,
    /// Daftar yang SAMA (isi dan urutan) dengan yang diberikan ke
    /// `InputSink::set_monitors`.
    pub monitors: Vec<MonitorInfo>,
    /// Yang SAYA izinkan untuk peer ini (informasi UI lawan; penegakan lokal).
    pub perms: Perms,
    pub receive_label: String,
}

impl HelloInfo {
    /// `Message::Hello` dengan `version = PROTO_VERSION`.
    pub fn to_message(&self) -> Message {
        Message::Hello {
            version: PROTO_VERSION,
            name: self.name.clone(),
            os: self.os,
            caps: self.caps,
            controller: self.controller,
            monitors: self.monitors.clone(),
            perms: self.perms,
            receive_label: self.receive_label.clone(),
        }
    }

    /// `(versi lawan, isi)` bila `msg` adalah `Hello`; selain itu `None`.
    pub fn from_message(msg: &Message) -> Option<(u16, HelloInfo)> {
        match msg {
            Message::Hello {
                version,
                name,
                os,
                caps,
                controller,
                monitors,
                perms,
                receive_label,
            } => Some((
                *version,
                HelloInfo {
                    name: crate::tailscale::sanitize_name(name),
                    os: *os,
                    caps: *caps,
                    controller: *controller,
                    monitors: monitors.clone(),
                    perms: *perms,
                    receive_label: receive_label.clone(),
                },
            )),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ keluaran sesi

/// Item lease yang diteruskan ke thread router pengendali atau thread tujuan.
#[derive(Debug)]
pub(crate) enum LeaseItem {
    Frame(Frame),
    /// Hanya `LeaseDenied`/`LeaseEnded` (ke pengendali).
    Msg(Message),
}

/// Sebab sesi berakhir (dilaporkan sekali, `Upward::Closed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseWhy {
    /// `Inbound::Closed(kind)` dari mux (konvensi di `link.rs`).
    Transport(io::ErrorKind),
    /// Lawan mengirim `Bye`.
    PeerBye(ByeReason),
    /// `Hello` lawan berversi lain (nilai = versi lawan).
    VersionMismatch(u16),
    HelloTimeout,
    /// The other computer broke the protocol. The reason is static, never message content.
    Protocol(&'static str),
    /// A control request stayed unanswered while the link itself was alive.
    LeaseTimeout,
    /// Pump berhenti karena aktor memutuskan (handle mux ditutup lokal).
    Local,
}

/// Dari sesi ke aktor (lewat `Ev::Session`).
#[derive(Debug)]
pub(crate) enum Upward {
    /// `Hello` lawan sah (versi cocok). Dilaporkan SEKALI. Setelah ini sesi `Ready`.
    Hello(HelloInfo),
    /// Pesan aplikasi/engine non-lease (`MonitorsChanged`, `PermsChanged`, `Roster`,
    /// `Identify`, `Clip*`, `Transfer*`, `Drag*`). Aktor yang menyalurkan ke
    /// `SharingHooks::on_message` (lihat desain, "Penyaluran pesan").
    Msg(Message),
    /// Minta lease; aktor menerapkan kebijakan grant.
    LeaseRequest(LeasePurpose),
    /// Sesi selesai. Terakhir; tidak ada `Upward` lain sesudahnya.
    Closed(CloseWhy),
}

/// Satu laporan dari pump ke aktor. `gen` = `ControlBinding::generation()`
/// sesi ini; aktor MEMBUANG laporan yang `gen`-nya bukan sesi hidup peer itu.
#[derive(Debug)]
pub(crate) struct SessionUp {
    pub peer: DeviceId,
    pub gen: u64,
    pub what: Upward,
}

/// Hasil `SessionCore` untuk satu masukan; diterapkan berurutan oleh pump.
#[derive(Debug)]
pub(crate) enum Action {
    /// `MuxHandle::send_msg` (tidak memblokir).
    Send(Message),
    /// Laporan ke aktor.
    Up(Upward),
    /// Ke thread router pengendali.
    Controller(LeaseItem),
    /// Ke thread tujuan.
    Target(LeaseItem),
    /// Akhiri sesi: pump melaporkan `Upward::Closed(why)` (bila belum), menutup
    /// mux (`MuxHandle::close`), lalu thread berhenti.
    Close(CloseWhy),
}

/// Sisi luar pump; diimplementasikan `mod.rs` (`Wiring { ev: EvTx, ctl: ControlHandle }`)
/// dan tiruan di tes unit session. Semua metode TIDAK memblokir lama
/// (kanal aktor berbatas: `up` boleh menunggu bila aktor sibuk; itu backpressure
/// yang disengaja ke mux).
pub(crate) trait SessionHost: Send + Sync {
    fn up(&self, up: SessionUp);
    fn to_controller(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool;
    fn to_target(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool;
}

// ------------------------------------------------------------------ mesin status murni

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    AwaitHello { deadline: Instant },
    Ready,
    Closed,
}

/// Mesin status satu sesi. Murni: tanpa thread, tanpa jam sendiri, tanpa I/O.
pub(crate) struct SessionCore {
    phase: Phase,
}

impl SessionCore {
    /// Sesi baru: menunggu `Hello` sampai `now + HELLO_TIMEOUT`. (`Hello` kita
    /// dikirim pump sebelum loop; bukan urusan mesin ini.)
    pub fn new(now: Instant) -> Self {
        SessionCore {
            phase: Phase::AwaitHello {
                deadline: now + HELLO_TIMEOUT,
            },
        }
    }

    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.phase == Phase::Ready
    }

    /// Tenggat `Hello`; `None` setelah `Ready`/`Closed`.
    pub fn next_deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::AwaitHello { deadline } => Some(deadline),
            _ => None,
        }
    }

    /// Proses satu `Inbound`. Tabel klasifikasi ada di dokumentasi modul.
    /// `Inbound::Closed(kind)` -> `[Close(Transport(kind))]` (fase `Closed`).
    /// Setelah `Closed` semua masukan -> kosong.
    pub fn on_inbound(&mut self, inbound: Inbound, now: Instant) -> Vec<Action> {
        if self.phase == Phase::Closed {
            return Vec::new();
        }
        if let Inbound::Closed(kind) = inbound {
            return self.close(CloseWhy::Transport(kind));
        }
        if let Phase::AwaitHello { deadline } = self.phase {
            if now >= deadline {
                return self.close(CloseWhy::HelloTimeout);
            }
            return match inbound {
                // A rejected duplicate never starts a session pump or sends Hello.
                Inbound::Msg(Message::Bye { why }) => self.close(CloseWhy::PeerBye(why)),
                Inbound::Msg(msg) => match HelloInfo::from_message(&msg) {
                    Some((version, _)) if version != PROTO_VERSION => {
                        let mut out = vec![Action::Send(Message::Bye {
                            why: ByeReason::VersionMismatch,
                        })];
                        out.extend(self.close(CloseWhy::VersionMismatch(version)));
                        out
                    }
                    Some((_, info)) => {
                        self.phase = Phase::Ready;
                        vec![Action::Up(Upward::Hello(info))]
                    }
                    None => self.close(CloseWhy::Protocol("message before Hello")),
                },
                _ => self.close(CloseWhy::Protocol("frame before Hello")),
            };
        }
        match inbound {
            Inbound::Frame(f) => match f {
                Frame::Grant { .. } | Frame::Challenge { .. } => {
                    vec![Action::Controller(LeaseItem::Frame(f))]
                }
                Frame::Response { .. } | Frame::Input { .. } => {
                    vec![Action::Target(LeaseItem::Frame(f))]
                }
                Frame::End { .. } => vec![
                    Action::Controller(LeaseItem::Frame(f)),
                    Action::Target(LeaseItem::Frame(f)),
                ],
            },
            Inbound::Msg(msg) => match msg {
                Message::Hello { .. } => self.close(CloseWhy::Protocol("Hello kedua")),
                Message::Bye { why } => self.close(CloseWhy::PeerBye(why)),
                Message::Ping { n } if n < KEEPALIVE_N_BASE => {
                    vec![Action::Send(Message::Pong { n })]
                }
                // Keepalive transport (n >= BASE) dan Pong: diabaikan.
                Message::Ping { .. } | Message::Pong { .. } => Vec::new(),
                Message::LeaseRequest { purpose } => {
                    vec![Action::Up(Upward::LeaseRequest(purpose))]
                }
                Message::LeaseDenied { .. }
                | Message::LeaseEnded { .. }
                | Message::Holder { .. } => {
                    vec![Action::Controller(LeaseItem::Msg(msg))]
                }
                other => vec![Action::Up(Upward::Msg(other))],
            },
            Inbound::Closed(_) => unreachable!("ditangani di atas"),
        }
    }

    fn close(&mut self, why: CloseWhy) -> Vec<Action> {
        self.phase = Phase::Closed;
        vec![Action::Close(why)]
    }

    /// Tenggat `Hello` lewat -> `[Close(HelloTimeout)]`; selain itu kosong.
    pub fn on_tick(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::AwaitHello { deadline } if now >= deadline => self.close(CloseWhy::HelloTimeout),
            _ => Vec::new(),
        }
    }
}

// ------------------------------------------------------------------ satu koneksi per pasangan

/// Keterangan satu koneksi kendali untuk keputusan duplikat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConnInfo {
    /// `true` bila kita (sisi lokal) yang men-dial koneksi ini.
    pub dialer_is_local: bool,
}

/// Putusan saat dua koneksi kendali ke peer yang sama ada bersamaan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DuplicateVerdict {
    /// Koneksi yang sudah ada dipertahankan; koneksi BARU ditolak (`Bye { Duplicate }`).
    KeepExisting,
    /// Koneksi BARU dipertahankan; yang lama diakhiri (`Bye { Duplicate }` lalu tutup).
    KeepNew,
    /// Pendial yang sama men-dial ulang: koneksi lama hampir pasti basi. Baru
    /// menggantikan lama TANPA `Bye` (lama ditutup saja).
    ReplaceStale,
}

/// dua koneksi kendali ke pasangan yang sama -> yang di-dial `DeviceId`
/// lebih kecil dipertahankan. Kedua ujung menghitung sama persis karena
/// masing-masing tahu siapa pendial tiap koneksi. Pendial yang sama (sambung
/// ulang) -> `ReplaceStale`.
pub(crate) fn duplicate_verdict(
    local: DeviceId,
    peer: DeviceId,
    existing: ConnInfo,
    new: ConnInfo,
) -> DuplicateVerdict {
    if existing.dialer_is_local == new.dialer_is_local {
        return DuplicateVerdict::ReplaceStale;
    }
    let dialer_of = |c: ConnInfo| if c.dialer_is_local { local } else { peer };
    if dialer_of(existing) < dialer_of(new) {
        DuplicateVerdict::KeepExisting
    } else {
        DuplicateVerdict::KeepNew
    }
}

// ------------------------------------------------------------------ pump

/// Parameter thread pump satu sesi.
pub(crate) struct PumpParams {
    pub peer: DeviceId,
    /// `ControlBinding::generation()` sesi ini.
    pub gen: u64,
    /// Handle kirim ke mux yang sama (pump mengirim `Hello`, `Pong`, `Bye`).
    pub mux: MuxHandle,
    /// Saluran masuk mux; pump satu-satunya pemegangnya dan WAJIB menguras terus.
    pub inbound: Receiver<Inbound>,
    /// `Hello` kita; dikirim PERTAMA, sebelum membaca apa pun.
    pub hello: HelloInfo,
    /// Pesan pertama yang SUDAH dibaca pendial saat memeriksa `unknown_ca`
    /// (lihat desain "dial kendali"): disuntikkan sebagai `Inbound::Msg` pertama.
    pub preread: Option<Message>,
    pub host: Arc<dyn SessionHost>,
}

/// Mulai thread `tetituts-sess-<hex8 peer>`. Mengembalikan handle thread (aktor
/// menyimpannya agar dapat `join` saat `Shutdown`; thread berhenti sendiri
/// setelah `Close` atau saat `Receiver` putus). Gagal hanya bila thread tak
/// dapat dibuat.
pub(crate) fn spawn_pump(params: PumpParams) -> io::Result<JoinHandle<()>> {
    let name = format!(
        "tetituts-sess-{}",
        params.peer[..4]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    crate::priority::spawn(name, move || run_pump(params))
}

fn run_pump(p: PumpParams) {
    let PumpParams {
        peer,
        gen,
        mux,
        inbound,
        hello,
        preread,
        host,
    } = p;
    // `Hello` kita PERTAMA. Galat kirim (mux sudah tutup) cukup diabaikan:
    // alasan sebenarnya tiba sebagai `Inbound::Closed` atau Receiver putus.
    let _ = mux.send_msg(hello.to_message());
    let mut core = SessionCore::new(Instant::now());
    let mut closed = false;
    // Satu langkah: terapkan aksi berurutan; `true` bila sesi berakhir.
    let apply = |actions: Vec<Action>, closed: &mut bool| {
        for a in actions {
            match a {
                Action::Send(m) => {
                    let _ = mux.send_msg(m);
                }
                Action::Up(what) => host.up(SessionUp { peer, gen, what }),
                Action::Controller(item) => {
                    if !host.to_controller(peer, gen, item) {
                        *closed = true;
                        mux.close();
                        host.up(SessionUp {
                            peer,
                            gen,
                            what: Upward::Closed(CloseWhy::Transport(io::ErrorKind::WouldBlock)),
                        });
                        return;
                    }
                }
                Action::Target(item) => {
                    if !host.to_target(peer, gen, item) {
                        *closed = true;
                        mux.close();
                        host.up(SessionUp {
                            peer,
                            gen,
                            what: Upward::Closed(CloseWhy::Transport(io::ErrorKind::WouldBlock)),
                        });
                        return;
                    }
                }
                Action::Close(why) => {
                    if !*closed {
                        *closed = true;
                        host.up(SessionUp {
                            peer,
                            gen,
                            what: Upward::Closed(why),
                        });
                    }
                    mux.close();
                    return;
                }
            }
        }
    };
    if let Some(m) = preread {
        apply(
            core.on_inbound(Inbound::Msg(m), Instant::now()),
            &mut closed,
        );
    }
    while !closed {
        let got = match core.next_deadline() {
            Some(d) => inbound.recv_timeout(d.saturating_duration_since(Instant::now())),
            None => inbound.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let actions = match got {
            Ok(i) => core.on_inbound(i, Instant::now()),
            Err(RecvTimeoutError::Timeout) => core.on_tick(Instant::now()),
            Err(RecvTimeoutError::Disconnected) => {
                // Mux berhenti tanpa `Closed` (ditutup lokal).
                vec![Action::Close(CloseWhy::Local)]
            }
        };
        apply(actions, &mut closed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];

    fn local() -> ConnInfo {
        ConnInfo {
            dialer_is_local: true,
        }
    }
    fn remote() -> ConnInfo {
        ConnInfo {
            dialer_is_local: false,
        }
    }

    #[test]
    fn duplicate_keeps_connection_dialed_by_smaller_id_on_both_ends() {
        // A < B. Koneksi X di-dial A, Y di-dial B.
        // Di sisi A: X = local, Y = remote. Di sisi B: X = remote, Y = local.
        // Kedua sisi harus mempertahankan X (di-dial A, id lebih kecil).
        // Sisi A, X sudah ada, Y baru:
        assert_eq!(
            duplicate_verdict(A, B, local(), remote()),
            DuplicateVerdict::KeepExisting
        );
        // Sisi B, X sudah ada (remote), Y baru (local):
        assert_eq!(
            duplicate_verdict(B, A, remote(), local()),
            DuplicateVerdict::KeepExisting
        );
        // Urutan kedatangan terbalik: Y sudah ada, X baru -> X menang.
        assert_eq!(
            duplicate_verdict(A, B, remote(), local()),
            DuplicateVerdict::KeepNew
        );
        assert_eq!(
            duplicate_verdict(B, A, local(), remote()),
            DuplicateVerdict::KeepNew
        );
    }

    #[test]
    fn same_dialer_reconnect_replaces_stale() {
        assert_eq!(
            duplicate_verdict(A, B, local(), local()),
            DuplicateVerdict::ReplaceStale
        );
        assert_eq!(
            duplicate_verdict(A, B, remote(), remote()),
            DuplicateVerdict::ReplaceStale
        );
    }

    #[test]
    fn hello_round_trips_through_message() {
        let info = HelloInfo {
            name: "mac".into(),
            os: Os::Macos,
            caps: Caps::CONTROL_TARGET | Caps::CLIP_TEXT,
            controller: true,
            monitors: Vec::new(),
            perms: Perms::default(),
            receive_label: "Tetituts".into(),
        };
        let (version, back) = HelloInfo::from_message(&info.to_message()).unwrap();
        assert_eq!(version, PROTO_VERSION);
        assert_eq!(back, info);
        assert!(HelloInfo::from_message(&Message::Ping { n: 1 }).is_none());
    }

    #[test]
    fn new_core_waits_for_hello_until_deadline() {
        let now = Instant::now();
        let core = SessionCore::new(now);
        assert!(!core.is_ready());
        assert_eq!(core.next_deadline(), Some(now + HELLO_TIMEOUT));
    }

    // ---- SessionCore

    use crate::control_session::SessionId;
    use crate::link::{Mux, MuxConfig};
    use crate::proto::{DenyReason, EndReason};
    use crate::testkit::net::nb_connection_pair;
    use crate::testkit::DuplexOpts;
    use std::sync::mpsc::{self, Sender};
    use std::sync::Mutex;

    const SID: SessionId = [9; 16];

    fn info() -> HelloInfo {
        HelloInfo {
            name: "mac".into(),
            os: Os::Macos,
            caps: Caps::CONTROL_TARGET,
            controller: true,
            monitors: Vec::new(),
            perms: Perms::default(),
            receive_label: "T".into(),
        }
    }

    fn ready_core(now: Instant) -> SessionCore {
        let mut c = SessionCore::new(now);
        let out = c.on_inbound(Inbound::Msg(info().to_message()), now);
        assert!(matches!(out.as_slice(), [Action::Up(Upward::Hello(_))]));
        assert!(c.is_ready());
        assert_eq!(c.next_deadline(), None);
        c
    }

    fn msg(m: Message) -> Inbound {
        Inbound::Msg(m)
    }

    #[test]
    fn hello_makes_ready_and_reports_info_once() {
        let now = Instant::now();
        let mut c = SessionCore::new(now);
        match c.on_inbound(msg(info().to_message()), now).as_slice() {
            [Action::Up(Upward::Hello(h))] => assert_eq!(*h, info()),
            other => panic!("{other:?}"),
        }
        // Hello kedua = pelanggaran protokol.
        let out = c.on_inbound(msg(info().to_message()), now);
        assert!(matches!(
            out.as_slice(),
            [Action::Close(CloseWhy::Protocol(_))]
        ));
        assert!(c.on_inbound(msg(Message::Ping { n: 1 }), now).is_empty());
    }

    #[test]
    fn early_bye_closes_once_without_opening_the_session() {
        let now = Instant::now();
        for why in [
            ByeReason::Duplicate,
            ByeReason::Shutdown,
            ByeReason::Revoked,
            ByeReason::VersionMismatch,
        ] {
            let mut c = SessionCore::new(now);
            assert!(
                matches!(c.on_inbound(msg(Message::Bye {why}), now).as_slice(),
                [Action::Close(CloseWhy::PeerBye(r))] if *r == why)
            );
            assert!(c.on_inbound(msg(info().to_message()), now).is_empty());
        }
    }

    #[test]
    fn data_before_hello_is_protocol_violation() {
        let now = Instant::now();
        for inb in [
            msg(Message::Ping { n: 1 }),
            msg(Message::LeaseRequest {
                purpose: LeasePurpose::Focus,
            }),
            Inbound::Frame(Frame::Grant { id: SID }),
        ] {
            let mut c = SessionCore::new(now);
            let out = c.on_inbound(inb, now);
            assert!(
                matches!(out.as_slice(), [Action::Close(CloseWhy::Protocol(_))]),
                "{out:?}"
            );
            assert!(c.on_inbound(msg(info().to_message()), now).is_empty());
        }
    }

    #[test]
    fn version_mismatch_sends_bye_then_closes() {
        let now = Instant::now();
        let mut c = SessionCore::new(now);
        let mut m = info().to_message();
        if let Message::Hello { version, .. } = &mut m {
            *version = PROTO_VERSION.wrapping_add(1);
        }
        let out = c.on_inbound(msg(m), now);
        match out.as_slice() {
            [Action::Send(Message::Bye {
                why: ByeReason::VersionMismatch,
            }), Action::Close(CloseWhy::VersionMismatch(v))] => {
                assert_eq!(*v, PROTO_VERSION.wrapping_add(1))
            }
            other => panic!("{other:?}"),
        }
        assert!(!c.is_ready());
        assert!(c.on_inbound(msg(Message::Ping { n: 1 }), now).is_empty());
    }

    #[test]
    fn hello_timeout_via_tick_only_at_deadline() {
        let now = Instant::now();
        let mut c = SessionCore::new(now);
        assert!(c
            .on_tick(now + HELLO_TIMEOUT - Duration::from_millis(1))
            .is_empty());
        let out = c.on_tick(now + HELLO_TIMEOUT);
        assert!(matches!(
            out.as_slice(),
            [Action::Close(CloseWhy::HelloTimeout)]
        ));
        assert!(c.on_tick(now + HELLO_TIMEOUT * 2).is_empty());
        assert_eq!(c.next_deadline(), None);
        // Tick tidak berbuat apa pun saat Ready.
        let mut r = ready_core(now);
        assert!(r.on_tick(now + HELLO_TIMEOUT * 10).is_empty());
    }

    #[test]
    fn late_hello_is_timeout() {
        let now = Instant::now();
        let mut c = SessionCore::new(now);
        let out = c.on_inbound(msg(info().to_message()), now + HELLO_TIMEOUT);
        assert!(matches!(
            out.as_slice(),
            [Action::Close(CloseWhy::HelloTimeout)]
        ));
    }

    #[test]
    fn transport_close_then_nothing() {
        let now = Instant::now();
        for mut c in [SessionCore::new(now), ready_core(now)] {
            let out = c.on_inbound(Inbound::Closed(io::ErrorKind::TimedOut), now);
            assert!(matches!(
                out.as_slice(),
                [Action::Close(CloseWhy::Transport(io::ErrorKind::TimedOut))]
            ));
            assert!(c.on_inbound(msg(Message::Ping { n: 1 }), now).is_empty());
            assert!(c
                .on_inbound(Inbound::Closed(io::ErrorKind::Other), now)
                .is_empty());
            assert!(c.on_tick(now + HELLO_TIMEOUT * 2).is_empty());
        }
    }

    #[test]
    fn frames_are_routed_by_kind() {
        let now = Instant::now();
        let mut c = ready_core(now);
        let nonce = [1; 16];
        for f in [
            Frame::Grant { id: SID },
            Frame::Challenge { id: SID, nonce },
        ] {
            let out = c.on_inbound(Inbound::Frame(f), now);
            assert!(
                matches!(out.as_slice(), [Action::Controller(LeaseItem::Frame(g))] if *g == f),
                "{out:?}"
            );
        }
        let input = Frame::Input {
            id: SID,
            seq: 3,
            event: crate::lease::Input::Motion { dx: 1, dy: 2 },
        };
        for f in [Frame::Response { id: SID, nonce }, input] {
            let out = c.on_inbound(Inbound::Frame(f), now);
            assert!(
                matches!(out.as_slice(), [Action::Target(LeaseItem::Frame(g))] if *g == f),
                "{out:?}"
            );
        }
        let end = Frame::End { id: SID };
        let out = c.on_inbound(Inbound::Frame(end), now);
        assert!(matches!(
            out.as_slice(),
            [
                Action::Controller(LeaseItem::Frame(a)),
                Action::Target(LeaseItem::Frame(b))
            ] if *a == end && *b == end
        ));
    }

    #[test]
    fn messages_are_classified() {
        let now = Instant::now();
        let mut c = ready_core(now);
        // Ping aplikasi -> Pong; keepalive transport dan Pong diabaikan.
        let out = c.on_inbound(msg(Message::Ping { n: 7 }), now);
        assert!(matches!(
            out.as_slice(),
            [Action::Send(Message::Pong { n: 7 })]
        ));
        assert!(c
            .on_inbound(
                msg(Message::Ping {
                    n: KEEPALIVE_N_BASE
                }),
                now
            )
            .is_empty());
        assert!(c.on_inbound(msg(Message::Pong { n: 7 }), now).is_empty());
        // Lease.
        let out = c.on_inbound(
            msg(Message::LeaseRequest {
                purpose: LeasePurpose::Broadcast { monitor: 2 },
            }),
            now,
        );
        assert!(matches!(
            out.as_slice(),
            [Action::Up(Upward::LeaseRequest(LeasePurpose::Broadcast {
                monitor: 2
            }))]
        ));
        let out = c.on_inbound(
            msg(Message::LeaseDenied {
                why: DenyReason::Busy,
            }),
            now,
        );
        assert!(matches!(
            out.as_slice(),
            [Action::Controller(LeaseItem::Msg(
                Message::LeaseDenied { .. }
            ))]
        ));
        let out = c.on_inbound(
            msg(Message::LeaseEnded {
                id: SID,
                why: EndReason::Released,
            }),
            now,
        );
        assert!(matches!(
            out.as_slice(),
            [Action::Controller(LeaseItem::Msg(
                Message::LeaseEnded { .. }
            ))]
        ));
        // Pointer bersama: keyakinan pemegang milik thread pengendali.
        let out = c.on_inbound(
            msg(Message::Holder {
                holder: None,
                epoch: 1,
            }),
            now,
        );
        assert!(matches!(
            out.as_slice(),
            [Action::Controller(LeaseItem::Msg(Message::Holder { .. }))]
        ));
        // Pesan lain -> aktor.
        for m in [
            Message::MonitorsChanged {
                monitors: Vec::new(),
            },
            Message::PermsChanged {
                perms: Perms::default(),
            },
            Message::Roster { peers: Vec::new() },
            Message::Identify {
                secs: 1,
                labels: Vec::new(),
            },
            Message::ClipFetch { version: 1 },
        ] {
            let out = c.on_inbound(msg(m.clone()), now);
            assert!(
                matches!(out.as_slice(), [Action::Up(Upward::Msg(g))] if *g == m),
                "{out:?}"
            );
        }
        // Bye -> Close(PeerBye), lalu kosong.
        let out = c.on_inbound(
            msg(Message::Bye {
                why: ByeReason::Duplicate,
            }),
            now,
        );
        assert!(matches!(
            out.as_slice(),
            [Action::Close(CloseWhy::PeerBye(ByeReason::Duplicate))]
        ));
        assert!(c.on_inbound(msg(Message::Ping { n: 1 }), now).is_empty());
    }

    // ---- spawn_pump

    const T: Duration = Duration::from_secs(10);

    enum Ev {
        Up(SessionUp),
        Ctl(DeviceId, u64, Frame),
        Tgt(Frame),
    }

    struct MockHost(Mutex<Sender<Ev>>);

    impl SessionHost for MockHost {
        fn up(&self, up: SessionUp) {
            let _ = self.0.lock().unwrap().send(Ev::Up(up));
        }
        fn to_controller(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool {
            if let LeaseItem::Frame(f) = item {
                let _ = self.0.lock().unwrap().send(Ev::Ctl(peer, gen, f));
            }
            true
        }
        fn to_target(&self, _peer: DeviceId, _gen: u64, item: LeaseItem) -> bool {
            if let LeaseItem::Frame(f) = item {
                let _ = self.0.lock().unwrap().send(Ev::Tgt(f));
            }
            true
        }
    }

    struct Rig {
        remote: crate::link::MuxHandle,
        remote_rx: Receiver<Inbound>,
        evs: Receiver<Ev>,
        gen: u64,
        join: JoinHandle<()>,
    }

    fn rig(preread: Option<Message>) -> Rig {
        let p = nb_connection_pair(DuplexOpts::default()).expect("pasangan");
        let (lh, lrx) = Mux::spawn(p.client, MuxConfig::default()).unwrap();
        let (remote, remote_rx) = Mux::spawn(p.server, MuxConfig::default()).unwrap();
        let (tx, evs) = mpsc::channel();
        let gen = lh.binding().generation();
        let join = spawn_pump(PumpParams {
            peer: B,
            gen,
            mux: lh,
            inbound: lrx,
            hello: info(),
            preread,
            host: Arc::new(MockHost(Mutex::new(tx))),
        })
        .unwrap();
        Rig {
            remote,
            remote_rx,
            evs,
            gen,
            join,
        }
    }

    fn next_up(r: &Rig) -> Upward {
        match r.evs.recv_timeout(T).expect("tenggat Ev") {
            Ev::Up(u) => {
                assert_eq!(u.peer, B);
                assert_eq!(u.gen, r.gen);
                u.what
            }
            _ => panic!("Ev lease tak terduga"),
        }
    }

    #[test]
    fn pump_sends_hello_first_and_injects_preread_first() {
        let r = rig(Some(info().to_message()));
        // Hello kita tiba PERTAMA di lawan.
        match r.remote_rx.recv_timeout(T).unwrap() {
            Inbound::Msg(m) => assert_eq!(m, info().to_message()),
            other => panic!("{other:?}"),
        }
        // preread (Hello lawan) diproses pertama -> sesi Ready tanpa kiriman lawan.
        assert!(matches!(next_up(&r), Upward::Hello(h) if h == info()));
        // Ping aplikasi dijawab Pong; Grant ke router pengendali.
        r.remote.send_msg(Message::Ping { n: 5 }).unwrap();
        match r.remote_rx.recv_timeout(T).unwrap() {
            Inbound::Msg(Message::Pong { n: 5 }) => {}
            other => panic!("{other:?}"),
        }
        r.remote.send_frame(Frame::Grant { id: SID }).unwrap();
        match r.evs.recv_timeout(T).unwrap() {
            Ev::Ctl(peer, gen, Frame::Grant { id }) => {
                assert_eq!((peer, gen, id), (B, r.gen, SID));
            }
            _ => panic!("harus Controller"),
        }
        r.remote
            .send_frame(Frame::Response {
                id: SID,
                nonce: [0; 16],
            })
            .unwrap();
        assert!(matches!(
            r.evs.recv_timeout(T).unwrap(),
            Ev::Tgt(Frame::Response { .. })
        ));
        // Bye lawan: Closed(PeerBye) tepat sekali, thread berhenti.
        r.remote
            .send_msg(Message::Bye {
                why: ByeReason::Shutdown,
            })
            .unwrap();
        assert!(matches!(
            next_up(&r),
            Upward::Closed(CloseWhy::PeerBye(ByeReason::Shutdown))
        ));
        r.join.join().unwrap();
        assert!(r.evs.try_recv().is_err());
    }

    #[test]
    fn pump_reports_transport_close_exactly_once() {
        let r = rig(None);
        let _ = r.remote_rx.recv_timeout(T).unwrap(); // Hello kita
        r.remote.send_msg(info().to_message()).unwrap();
        assert!(matches!(next_up(&r), Upward::Hello(_)));
        r.remote.close();
        assert!(matches!(
            next_up(&r),
            Upward::Closed(CloseWhy::Transport(_))
        ));
        r.join.join().unwrap();
        assert!(r.evs.try_recv().is_err());
    }

    #[test]
    fn pump_protocol_violation_closes_mux() {
        let r = rig(None);
        let _ = r.remote_rx.recv_timeout(T).unwrap();
        r.remote.send_msg(Message::Ping { n: 1 }).unwrap(); // sebelum Hello
        assert!(matches!(next_up(&r), Upward::Closed(CloseWhy::Protocol(_))));
        r.join.join().unwrap();
        // Mux ditutup pump: lawan melihat Closed.
        let end = Instant::now() + T;
        loop {
            match r
                .remote_rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(Inbound::Closed(_)) => break,
                Ok(_) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
    }
}
