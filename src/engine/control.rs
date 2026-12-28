//! Jalur kendali engine (WS-30 sub-tugas 5, 6, 7): thread router pengendali dan
//! thread tujuan. Seluruh jalur lease, termasuk Broadcast, hanya terlihat dari
//! sini (frame lease tidak melewati aktor, kecuali `LeaseRequest` yang butuh
//! kebijakan aktor).
//!
//! # Dua thread, dua pemilik (tidak berbagi state)
//!
//! * **Thread pengendali** ("tetituts-ctl"): memiliki `Router`, `CaptureControl`
//!   (hasil `InputSource::start`), dan per peer: `MuxHandle`, `ControllerLease`,
//!   `req` router yang sedang berjalan. Satu kanal masuk (`CtlIn`) dengan
//!   `recv_timeout` ke tenggat terdekat (`Router::next_deadline` dan tiap
//!   `ControllerLease::next_deadline`). Pengumpan: bridge capture
//!   (`SyncSender<Captured>` -> `CtlIn::Captured`), pump sesi (frame/pesan lease),
//!   aktor (`CtlCmd`). Aliran: `Captured -> Router::handle -> RouterOut ->
//!   (ControllerLease / MuxHandle / CaptureControl)`.
//! * **Thread tujuan** ("tetituts-tgt"): memiliki `InputSink`, `TargetLease`,
//!   daftar monitor, dan per peer: `MuxHandle`. Pengumpan: pump sesi (`Response`,
//!   `Input`, `End`), aktor (`TgtCmd`). `InputSink::dispatch` hanya dipanggil dari
//!   thread ini dan harus kembali cepat.
//!
//! Alasan thread terpisah dari aktor: input 1000 Hz dan tenggat lease (<= 2
//! detik, D-05) tidak boleh menunggu kait `SharingHooks` atau penyimpanan di
//! aktor, dan sebaliknya.
//!
//! # Antarmuka ke aktor
//! Aktor memegang `Control` dan memanggil `ControlHandle` (`controller`,
//! `target`); hasilnya kembali sebagai `CtlEvent` lewat `EvTx::ctl`. Thread
//! TIDAK pernah memanggil aktor secara sinkron dan aktor TIDAK pernah menunggu
//! thread ini (semua kiriman tidak memblokir).
//!
//! # Aturan sesi kendali
//!
//! 1. **`LeaseEnded` setelah `end()`.** `ControllerLease::end` pada lease aktif
//!    mengirim `End` lalu langsung `Idle`; `LeaseEnded { Released }` yang datang
//!    sesudahnya DIABAIKAN mesin itu (tanpa event). Padahal router (A -> B)
//!    menunggu `LeaseEvent::Ended` dari A agar pindah tidak menunggu masa lease
//!    terburuk (D-05 butir 2, aturan perilaku 4). Maka thread pengendali mencatat
//!    `ending: Option<(SessionId, req)>` per peer saat memanggil `end` pada lease
//!    aktif, dan MENYINTESIS `RouterIn::Lease { Ended(why) }` ketika
//!    `LeaseItem::Msg(LeaseEnded { id })` dengan `id` itu tiba.
//! 2. **Satu sumber `seq`.** Produksi memakai `MuxHandle::send_input(lease_id,
//!    input)` (mux memberi `seq`); `ControllerLease::input_frame` TIDAK dipakai.
//! 3. **`Grant` terlambat.** Ditangani `ControllerLease` (menjawab `End`, tidak
//!    ada event `Granted`); thread hanya meneruskan frame apa adanya. Router
//!    tidak pernah melihat `Granted` untuk `req` yang sudah ditinggalkan.
//! 4. **Satu permintaan tertunda per koneksi.** `ControllerLease` yang menegakkan
//!    (`Held`/`Busy`/`CloseConnection`). `LeaseEvent::Held` tidak diteruskan ke
//!    router (tenggat `Switching` router sendiri yang berlaku). `Busy` -> router
//!    menerima `Denied(Busy)`. `CloseConnection` -> `CtlEvent::LinkFault(Redial)`.
//!    Pembatalan atau tenggat di router menghasilkan `EndLease` dengan nomor
//!    permintaan, termasuk untuk permintaan yang masih mengantre. Hanya router
//!    yang melacak grant yang menunggu pelepasan tuts.
//! 5. **Overflow.** `MuxHandle::send_input` -> `Err(Overflow)` (antrean tinggi
//!    penuh, aturan 3): panggil `ControllerLease::end` (End dikirim best-effort),
//!    laporkan `RouterIn::Lease { Expired }` (router kembali lokal, melepas tuts),
//!    dan `CtlEvent::LinkFault(Overflow)`. Pada Broadcast hanya anggota itu yang
//!    dikeluarkan.
//! 6. **Broadcast tanpa thread per anggota.** `RouterOut::BroadcastJoined` memberi
//!    `TargetInput` (antrean per anggota). Karena `MuxHandle::send_input` tidak
//!    pernah memblokir, thread pengendali sendiri menguras SEMUA antrean anggota
//!    (`try_recv`) tepat setelah tiap `Router::handle`/`tick`, lalu
//!    `send_input(lease_id_anggota, input)`. Anggota lambat = antrean tinggi mux-nya
//!    penuh (`Overflow`) -> dikeluarkan (aturan 5) tanpa menahan yang lain.
//!    `MoveTo { monitor: 0xFFFF }` diteruskan apa adanya (diganti tujuan).
//! 7. **Kegagalan `set_mode(Suppress)`**: ubah menjadi `RouterIn::Captured(
//!    ForceLocal(force_reason_for_suppress_error(kind)))` (lihat router.rs
//!    "Kewajiban engine"). Galat `warp`/`release`/`set_barriers` tidak fatal
//!    (Notice lewat `CtlEvent`? tidak: cukup log; router tidak bergantung padanya).
//! 8. **H5**: tujuan menolak lease saat host sedang mengendalikan pihak lain:
//!    `ControlHandle::is_controlling` (bendera atomik yang ditulis thread
//!    pengendali = `!Local` ATAU ada `LeaseRequest` tertunda, dihitung ulang
//!    setelah tiap masukan router) dibaca aktor dalam `grant_policy`.
//! 9. **Mengakhiri Broadcast di sisi tujuan**: `TgtCmd::End`/`MonitorsChanged`
//!    mengakhiri lease Broadcast juga; monitor terpilih (`LeasePurpose::Broadcast
//!    { monitor }`) disimpan thread tujuan dan dipakai `resolve_broadcast_input`
//!    sebagai `apply` untuk `TargetLease::on_frame` (galat -> lease berakhir `Error`).
//!    Pencabutan izin Broadcast mengacu ke monitor lease yang dikabulkan.
//!    Permintaan lain yang ditolak tidak mengubahnya.
//! 10. **Pointer bersama** (`settings.shared_pointer`; semua di bawah ini mati bila
//!     setelan mati ATAU peer tidak `shared`). Thread pengendali memiliki keyakinan
//!     pemegang ([`crate::shared::Shared`]) dan menjalankan `Act`-nya. Keputusan
//!     grant untuk peer bersama pindah ke sini (`CtlCmd::SharedGrant`): router yang
//!     tahu persis apakah host ini `Local`; tiap permintaan dijawab tepat satu kali
//!     (grant lewat kanal thread tujuan, atau `LeaseDenied { Busy }` + keyakinan).
//!     Thread tujuan menyimpan lease bersama di slot per peer (serentak), terpisah
//!     dari lease klasik, dan menyuapkan posisi pointer setelah tiap gerakan
//!     (`CtlIn::Injected`) agar router pemegang mendeteksi tepi. Sebelum
//!     `set_mode(Suppress)` thread pengendali menunggu ack `TgtCmd::EndShared`:
//!     tidak ada dispatch pointer bersama pada host yang inputnya ditahan. Thread
//!     tujuan TIDAK pernah menunggu thread pengendali (bebas deadlock).
//!     Saat setelan mati, `DisableShared` menyusul grant di kanal yang sama
//!     tanpa syarat lease klasik berakhir atau keharusan menunggu di aktor.
#![allow(dead_code)] // bidang payload yang hanya dibaca lewat Debug

mod controller;
mod target;

use controller::{ctl_main, Ctl};
use target::{tgt_main, Tgt};

use super::EvTx;
use crate::broadcast::Mode;
use crate::control_session::SessionId;
use crate::layout::Geometry;
use crate::lease::Input;
use crate::link::MuxHandle;
use crate::ports::{
    CaptureControl, CaptureMode, Captured, Chord, ForceReason, InputSink, InputSource,
    RemoteInputStatus, SinkCaps, SourceCaps, StopReason,
};
use crate::proto::{
    DenyReason, DeviceId, EndReason, FocusTarget, FocusView, LeasePurpose, LeaseTiming,
    MonitorInfo, RouteClass,
};
use crate::router::{EdgeHold, PeerParams, UnavailableAction, UnavailableReason};
use crate::session::LeaseItem;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
#[cfg(any(test, feature = "dev-hooks"))]
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Jeda bawaan sebelum tujuan boleh memberi lease lagi setelah "Ambil alih".
/// Dapat diatur lewat `EngineEnv::takeover_pause`.
pub(crate) const TAKEOVER_PAUSE: Duration = Duration::from_secs(2);

/// Retry interval for capture release and target key cleanup.
pub(crate) const RELEASE_RETRY: Duration = Duration::from_millis(100);
const CAPTURE_RELEASE_RETRIES: u8 = 3;

/// Batas tunggu ack `TgtCmd::EndShared` (thread tujuan paling lama sibuk satu
/// `dispatch`). Lewat = kegagalan capture: router kembali lokal.
const END_SHARED_WAIT: Duration = Duration::from_millis(100);

// ------------------------------------------------------------------ perintah aktor -> thread

/// Peer menjadi hidup dan terbuka (setelah `Hello` sah dan duplikat teratasi).
pub(crate) struct PeerUp {
    pub peer: DeviceId,
    /// Generasi sesi = `ConnId` untuk `TargetLease` dan kunci pencocokan frame.
    pub gen: u64,
    pub mux: MuxHandle,
    pub class: RouteClass,
    /// `EngineConfig::lease_timing(class)`; `ControllerLease::new` menolaknya bila tak sah.
    pub timing: LeaseTiming,
    /// Current `CONTROL_TARGET` availability on this connection.
    pub input_ready: bool,
    /// `POINTER_ABSOLUTE` di `Hello.caps` peer.
    pub pointer_absolute: bool,
    /// `PeerOptions.swap_ctrl_cmd`.
    pub swap_ctrl_cmd: bool,
    /// `Hello.perms.broadcast && Hello.perms.control` (izin Broadcast tujuan itu).
    pub broadcast_approved: bool,
    /// `Hello.monitors` peer (urutan = indeks `MoveTo.monitor`).
    pub monitors: Vec<MonitorInfo>,
    /// Peer ikut mode pointer bersama (cap ternegosiasi + izin kendali dua arah).
    pub shared: bool,
}

/// Aktor -> thread pengendali.
pub(crate) enum CtlCmd {
    EdgeAttempts(super::api::ReplyTx),
    /// Collect a delayed InputCapture portal probe without waiting for a dialog.
    PollSource,
    Fence {
        epoch: u64,
        until: Instant,
        ack: Sender<(u64, bool)>,
    },
    Unfence(u64),
    PeerUp(PeerUp),
    /// Sesi `gen` peer berakhir (peer offline bagi router).
    PeerDown {
        peer: DeviceId,
        gen: u64,
    },
    /// Parameter berubah (opsi, `PermsChanged`, `MonitorsChanged` peer).
    PeerParams {
        peer: DeviceId,
        gen: u64,
        input_ready: bool,
        pointer_absolute: bool,
        swap_ctrl_cmd: bool,
        broadcast_approved: bool,
        monitors: Vec<MonitorInfo>,
        shared: bool,
    },
    /// Tata letak baru atau monitor lokal berubah (`RouterIn::LayoutApplied`).
    LayoutApplied {
        geometry: Geometry,
        local_monitors: Vec<MonitorInfo>,
        peer_monitors: BTreeMap<DeviceId, Vec<MonitorInfo>>,
    },
    Focus(FocusTarget, Option<u64>),
    BroadcastStart {
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
    BroadcastStop,
    /// Kembali lokal tanpa syarat (sesi terkunci, tidur, izin dicabut).
    ReturnLocal,
    TakeOver,
    /// Nyalakan/matikan sumber (`settings.controller || settings.shared_pointer`).
    /// Menyalakan: `InputSource::start` di pekerja (boleh memblokir), lalu
    /// `set_chord` + `set_watchdog` (+ `LayoutApplied` ulang oleh aktor).
    SetController(bool),
    SetChord(Chord),
    /// `settings.shared_pointer`: disimpan, lalu `set_hide_cursor` pada sumber
    /// yang berjalan dan setelah tiap `start` berikutnya. Juga menyalakan/
    /// mematikan seluruh perilaku pointer bersama di thread pengendali.
    SetShared(bool),
    /// Sumber berjalan HANYA karena pointer bersama (setelan pengendali mati):
    /// lintas tepi dan fokus hanya ke peer bersama (`RouterIn::SharedOnly`).
    SharedOnly(bool),
    /// Lock or sleep cancels outgoing control and blocks new requests.
    SetLocked(bool),
    /// `LeaseRequest` `Focus`/`Follow` dari peer bersama yang lolos kebijakan
    /// statis aktor. Thread pengendali memutuskan dan SELALU menjawab.
    SharedGrant {
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
    },
    /// Coba `start` ulang sumber yang berhenti `PermissionLost` (izin OS pulih).
    RestartSource,
    Shutdown,
}

/// Aktor atau pengendali -> thread tujuan.
pub(crate) enum TgtCmd {
    PollSink(SinkCaps, Option<RemoteInputStatus>),
    RetryRemoteInput,
    Fence {
        epoch: u64,
        until: Instant,
        ack: Sender<(u64, bool)>,
    },
    Unfence(u64),
    PeerUp {
        peer: DeviceId,
        gen: u64,
        mux: MuxHandle,
    },
    /// Sesi putus: `TargetLease::end_conn(gen, ..)`; tidak ada pesan dikirim.
    PeerDown {
        peer: DeviceId,
        gen: u64,
    },
    /// Kebijakan grant sudah lolos di aktor: `TargetLease::request(gen, now)`.
    /// `shared`: lease pointer bersama (dari thread pengendali), slot per peer.
    Grant {
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
        shared: bool,
    },
    /// Akhiri lease aktif oleh tujuan (Locked, Sleep, Takeover, Error). Lease
    /// bersama juga berakhir ketika pengguna mengambil alih.
    End {
        why: EndReason,
    },
    /// Prasyarat Suppress: tolak bila lease klasik aktif. Jika tidak, akhiri
    /// lease bersama dan jawab `true` bila tidak ada pelepasan tertunda.
    EndShared {
        ack: Sender<bool>,
    },
    /// Setelan dimatikan. Lepas semua pengikut, juga selama lease klasik aktif.
    DisableShared,
    /// Akhiri hanya bila lease aktif milik `peer` (Revoked: izin/kepercayaan dicabut).
    EndBroadcast {
        peer: DeviceId,
    },
    EndPeer {
        peer: DeviceId,
        why: EndReason,
    },
    /// Akhiri hanya lease BERSAMA `peer` (ia tak lagi peer bersama); lease
    /// klasiknya tidak disentuh.
    EndSlot {
        peer: DeviceId,
        why: EndReason,
    },
    /// Monitor lokal berubah: akhiri lease (`MonitorsChanged`) bila daftar id
    /// berubah, lalu `set_monitors`.
    MonitorsChanged(Vec<MonitorInfo>),
    Shutdown,
}

// ------------------------------------------------------------------ event thread -> aktor

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseOutcome {
    Granted,
    Denied(DenyReason),
    Expired,
    Ended(EndReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceState {
    Recovering,
    Recovered,
    /// `start` berhasil (kemampuan sumber).
    Started(SourceCaps),
    /// Sumber mati (`Captured::Stopped`).
    Stopped(StopReason),
    /// `start` gagal (`PermissionDenied`, `Unsupported`, ...).
    StartFailed(io::ErrorKind),
    /// Dimatikan lokal (`SetController(false)`).
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkFault {
    /// `LeaseEvent::CloseConnection`: tutup dan dial ulang.
    Redial,
    /// `SendError::Overflow` pada `send_input`.
    Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetEvent {
    /// Local focus rights have ended, but the sink still owes key releases.
    SharedFocusEnded {
        peer: DeviceId,
        gen: u64,
    },
    /// `shared`: lease pointer bersama (bisa beberapa serentak, satu per peer).
    LeaseStarted {
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
        shared: bool,
    },
    LeaseEnded {
        peer: DeviceId,
        gen: u64,
        why: EndReason,
        shared: bool,
        interrupted_button: bool,
    },
    ApplyFailed(io::ErrorKind),
    ReleaseFailed(io::ErrorKind),
}

/// Thread -> aktor (`Ev::Ctl`).
#[derive(Debug)]
pub(crate) enum CtlEvent {
    EdgeFailed(EdgeFailure),
    RepeatedHeld,
    SinkCaps(SinkCaps),
    RemoteInput(Option<RemoteInputStatus>),
    SourceCaps(SourceCaps),
    BroadcastStarted {
        attempt: u64,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
    BroadcastRemoved {
        attempt: u64,
        peer: DeviceId,
    },
    BroadcastEnded(u64),
    /// Fokus router berubah (`RouterOut::FocusChanged`). Aktor memanggil
    /// `SharingHooks::on_focus_changed(old, new)` dan menyegarkan `AppState.focus`.
    Focus(FocusView),
    /// A tagged desktop request settled, even if the visible focus never changed.
    FocusRequestFinished(u64),
    /// Hasil lease pengendali (untuk `last_error`/Notice/UI; router sudah diberi tahu).
    /// `quiet`: hasil pointer bersama (lease `Follow`, atau lease ke peer bersama
    /// yang sudah berjalan); dicoba ulang diam-diam, tanpa Notice.
    LeaseOutcome {
        peer: DeviceId,
        gen: u64,
        req: u64,
        outcome: LeaseOutcome,
        quiet: bool,
    },
    /// `RouterOut::Unavailable` (mis. fokus ditolak). Aktor -> `Notice`.
    Unavailable {
        action: UnavailableAction,
        reason: UnavailableReason,
    },
    Source(SourceState),
    LinkFault {
        peer: DeviceId,
        gen: u64,
        fault: LinkFault,
    },
    Target(TargetEvent),
    /// Pemegang pointer bersama yang diyakini berubah (`None` = mode mati).
    Holder(Option<DeviceId>),
}

pub(crate) use super::api::EdgeFailure;

// ------------------------------------------------------------------ handle dan kepemilikan

/// Pintu masuk ke kedua thread. Murah di-klon; semua metode tidak memblokir.
/// Juga pengumpan lease untuk pump sesi (lewat `Wiring` di `mod.rs`).
#[derive(Clone)]
pub(crate) struct ControlHandle {
    ctl: Sender<CtlIn>,
    tgt: Sender<TgtIn>,
    controller_input: Arc<RemoteQueue<CtlIn>>,
    target_input: Arc<RemoteQueue<TgtIn>>,
    controlling: Arc<AtomicBool>,
    /// Waktu lease per peer (dan generasi sesinya), ditulis di `controller`
    /// saat `CtlCmd::PeerUp`/`PeerDown` lewat; dibaca thread tujuan karena
    /// `TgtCmd::PeerUp` tidak membawa kelas rute (tanda tangan beku).
    timings: Timings,
}

type Timings = Arc<Mutex<BTreeMap<DeviceId, (u64, LeaseTiming)>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Masukan thread pengendali (privat; pengumpan lewat `ControlHandle`/bridge).
pub(crate) enum CtlIn {
    Network,
    Cmd(CtlCmd),
    Lease {
        peer: DeviceId,
        gen: u64,
        item: LeaseItem,
    },
    Captured {
        gen: u64,
        item: Captured,
    },
    /// Hasil pekerja `InputSource::start`.
    SourceReady {
        gen: u64,
        res: io::Result<Box<dyn CaptureControl>>,
    },
    /// Thread tujuan baru saja men-dispatch gerakan lease bersama: `pos` =
    /// `InputSink::pointer()`, (`dx`, `dy`) = delta kawat (0 untuk `MoveTo`),
    /// `held` = ada lease bersama yang sedang menahan kontrol.
    Injected {
        pos: Option<(i32, i32)>,
        dx: i32,
        dy: i32,
        held: bool,
    },
    /// Lease bersama seorang pengikut kedaluwarsa di thread tujuan (tautan
    /// senyap): pemegang mengumumkan lagi keyakinannya (`Shared::reassert`).
    FollowerExpired,
}

/// Masukan thread tujuan.
pub(crate) enum TgtIn {
    Network,
    Cmd(TgtCmd),
    Lease {
        peer: DeviceId,
        gen: u64,
        item: LeaseItem,
    },
}

impl ControlHandle {
    /// `false` bila thread sudah berhenti.
    pub fn controller(&self, cmd: CtlCmd) -> bool {
        match &cmd {
            CtlCmd::PeerUp(up) => {
                lock(&self.timings).insert(up.peer, (up.gen, up.timing));
            }
            CtlCmd::PeerDown { peer, gen } => {
                let mut t = lock(&self.timings);
                if t.get(peer).is_some_and(|(g, _)| g == gen) {
                    t.remove(peer);
                }
            }
            _ => {}
        }
        self.ctl.send(CtlIn::Cmd(cmd)).is_ok()
    }

    /// `false` bila thread sudah berhenti.
    pub fn target(&self, cmd: TgtCmd) -> bool {
        self.tgt.send(TgtIn::Cmd(cmd)).is_ok()
    }

    /// Host sedang/hendak mengendalikan pihak lain (lihat aturan 8).
    pub fn is_controlling(&self) -> bool {
        self.controlling.load(Ordering::Acquire)
    }
}

// A single wakeup competes with local commands. Deliver one ordered remote
// frame and requeue the wake at the tail, so local recovery always gets a turn.
struct RemoteQueue<T> {
    tx: Sender<T>,
    wake: fn() -> T,
    inbox: Mutex<std::collections::VecDeque<(DeviceId, T)>>,
}

impl<T> RemoteQueue<T> {
    fn new(tx: Sender<T>, wake: fn() -> T) -> Self {
        Self {
            tx,
            wake,
            inbox: Mutex::default(),
        }
    }
    fn push(&self, peer: DeviceId, item: T) -> bool {
        let mut q = lock(&self.inbox);
        if q.len() >= 1024
            || (q.len() >= 256 && q.iter().filter(|(p, _)| *p == peer).count() >= 256)
        {
            return false;
        }
        q.push_back((peer, item));
        q.len() > 1 || self.tx.send((self.wake)()).is_ok()
    }
    fn pop(&self) -> T {
        let mut q = lock(&self.inbox);
        let (_, item) = q.pop_front().expect("one wake per nonempty inbox");
        if !q.is_empty() {
            let _ = self.tx.send((self.wake)());
        }
        item
    }
}

impl ControlHandle {
    pub fn to_controller(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool {
        self.controller_input
            .push(peer, CtlIn::Lease { peer, gen, item })
    }
    pub fn to_target(&self, peer: DeviceId, gen: u64, item: LeaseItem) -> bool {
        self.target_input
            .push(peer, TgtIn::Lease { peer, gen, item })
    }
}

/// Bahan `Control::spawn`.
pub(crate) struct ControlInit {
    pub self_id: DeviceId,
    pub sink: Box<dyn InputSink>,
    pub source: Box<dyn InputSource>,
    /// Daftar monitor awal untuk `set_monitors` pertama.
    pub local_monitors: Vec<MonitorInfo>,
    pub chord: Chord,
    /// `DevHooks.capture_max_secs` (hanya `dev-hooks`); `None` selain itu.
    pub watchdog: Option<Duration>,
    /// `DevHooks.latency_log` (hanya `dev-hooks`).
    pub latency: Option<LatencyLog>,
    pub edge_hold: EdgeHold,
    /// Nyalakan sumber sejak awal (`settings.controller || settings.shared_pointer`).
    pub start_source: bool,
    /// `settings.shared_pointer` saat start.
    pub shared_pointer: bool,
    /// `CtlCmd::SharedOnly` saat start.
    pub shared_only: bool,
    pub ev: EvTx,
}

/// Pemilik kedua thread. Hidup di aktor.
pub(crate) struct Control {
    handle: ControlHandle,
    source_caps: SourceCaps,
    sink_caps: SinkCaps,
    pub(super) remote_input: Option<RemoteInputStatus>,
    threads: Vec<JoinHandle<()>>,
}

impl Control {
    /// Membuat kanal, bendera `controlling`, thread pengendali dan thread
    /// tujuan; memanggil `sink.set_monitors(local_monitors)`; bila
    /// `start_source`, memicu `CtlCmd::SetController(true)`. Gagal hanya bila
    /// thread tak dapat dibuat. TIDAK memanggil `InputSource::start` di thread pemanggil.
    pub fn spawn(init: ControlInit) -> io::Result<Control> {
        let ControlInit {
            self_id,
            mut sink,
            source,
            local_monitors,
            chord,
            watchdog,
            latency,
            edge_hold,
            start_source,
            shared_pointer,
            shared_only,
            ev,
        } = init;
        sink.set_monitors(&local_monitors);
        let sink_caps = sink.caps();
        let remote_input = sink.remote_input_status();
        let latency = latency.map(Arc::new);
        let (ctl_tx, ctl_rx) = mpsc::channel();
        let (tgt_tx, tgt_rx) = mpsc::channel();
        let controlling = Arc::new(AtomicBool::new(false));
        let timings: Timings = Arc::default();
        let controller_input = Arc::new(RemoteQueue::new(ctl_tx.clone(), || CtlIn::Network));
        let target_input = Arc::new(RemoteQueue::new(tgt_tx.clone(), || TgtIn::Network));
        let handle = ControlHandle {
            controller_input: controller_input.clone(),
            target_input: target_input.clone(),
            ctl: ctl_tx.clone(),
            tgt: tgt_tx.clone(),
            controlling: controlling.clone(),
            timings: timings.clone(),
        };
        let mut ctl = Ctl::new(
            self_id,
            ev.clone(),
            ctl_tx.clone(),
            tgt_tx,
            controlling,
            latency.clone(),
            source,
            chord,
            watchdog,
        );
        ctl.router.set_edge_hold(edge_hold);
        let source_caps = ctl.source_caps;
        let tgt = Tgt::new(sink, local_monitors, ev, latency, timings, ctl_tx);
        let t_ctl = std::thread::Builder::new()
            .name("tetituts-ctl".into())
            .spawn(move || ctl_main(ctl, ctl_rx, controller_input))?;
        let t_tgt = match std::thread::Builder::new()
            .name("tetituts-tgt".into())
            .spawn(move || tgt_main(tgt, tgt_rx, target_input))
        {
            Ok(t) => t,
            Err(e) => {
                handle.controller(CtlCmd::Shutdown);
                let _ = t_ctl.join();
                return Err(e);
            }
        };
        if shared_pointer {
            handle.controller(CtlCmd::SetShared(true));
        }
        if shared_only {
            handle.controller(CtlCmd::SharedOnly(true));
        }
        if start_source {
            handle.controller(CtlCmd::SetController(true));
        }
        Ok(Control {
            handle,
            source_caps,
            sink_caps,
            remote_input,
            threads: vec![t_ctl, t_tgt],
        })
    }

    pub fn handle(&self) -> ControlHandle {
        self.handle.clone()
    }

    /// Updated on the actor only, in the order that each owner reports changes.
    pub fn poll_caps(&self) {
        self.handle
            .target(TgtCmd::PollSink(self.sink_caps, self.remote_input));
        if self.source_caps == SourceCaps::default() {
            self.handle.controller(CtlCmd::PollSource);
        }
    }

    pub fn set_source_caps(&mut self, caps: SourceCaps) {
        self.source_caps = caps;
    }

    pub fn set_sink_caps(&mut self, caps: SinkCaps) {
        self.sink_caps = caps;
    }

    pub fn source_caps(&self) -> SourceCaps {
        self.source_caps
    }

    pub fn sink_caps(&self) -> SinkCaps {
        self.sink_caps
    }

    /// Kirim `Shutdown` ke kedua thread (kembali lokal, lepas tuts, hentikan sumber)
    /// lalu `join` dengan batas waktu wajar (<= 2 detik; thread yang macet dilepas).
    pub fn shutdown(&mut self) -> bool {
        let mut clean = true;
        self.handle.controller(CtlCmd::Shutdown);
        self.handle.target(TgtCmd::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(2);
        for t in std::mem::take(&mut self.threads) {
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            // Thread yang macet (mis. `InputSink::dispatch` tersangkut) dilepas.
            clean &= t.is_finished() && t.join().is_ok();
        }
        clean
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.shutdown();
        }
    }
}

// ------------------------------------------------------------------ log latensi (hanya dev-hooks)

/// Jenis catatan log latensi. Tanpa identitas tuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LatencyEvent {
    /// Input diterima router (`Captured::Input`), `n` = penghitung lokal.
    InputIn,
    /// `dispatch` tujuan selesai (`seq` frame).
    Dispatched,
    Granted,
    Expired,
    Ended,
    /// Mode capture berubah (`n` = 1 untuk Suppress, 0 untuk Observe).
    CaptureMode,
    /// Fokus kembali lokal.
    FocusLocal,
}

/// Berkas log `(lease, n/seq, cap waktu ns)` (K-9 `TETITUTS_LATENCY_LOG`).
/// Ditulis dari thread pengendali dan tujuan (kunci internal). Tiap baris di-flush
/// seketika: proses bisa berhenti kapan saja (idle, SIGTERM) tanpa menahan
/// baris di buffer; harganya satu `write` per catatan, dan log ini hanya ada di dev-hooks.
/// Cap waktu = jam monotonik sistem yang sama lintas proses ([`host_monotonic_ns`]).
pub(crate) struct LatencyLog {
    inner: Mutex<LogInner>,
}

struct LogInner {
    out: BufWriter<File>,
}

impl LatencyEvent {
    fn name(self) -> &'static str {
        match self {
            LatencyEvent::InputIn => "input_in",
            LatencyEvent::Dispatched => "dispatched",
            LatencyEvent::Granted => "granted",
            LatencyEvent::Expired => "expired",
            LatencyEvent::Ended => "ended",
            LatencyEvent::CaptureMode => "capture_mode",
            LatencyEvent::FocusLocal => "focus_local",
        }
    }
}

impl LatencyLog {
    #[cfg(any(test, feature = "dev-hooks"))]
    pub fn open(path: &Path) -> io::Result<LatencyLog> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        Ok(LatencyLog {
            inner: Mutex::new(LogInner {
                out: BufWriter::new(file),
            }),
        })
    }

    /// Satu baris `<ns> <lease hex|-> <jenis> <n>`. Hanya penghitung dan id lease:
    /// tidak pernah isi ketikan (K30-37).
    pub fn record(&self, lease: Option<[u8; 16]>, event: LatencyEvent, n: u64) {
        let ns = Self::now_ns();
        let mut g = lock(&self.inner);
        let name = event.name();
        // Galat tulis diabaikan: log diagnostik tidak boleh mengganggu jalur kendali.
        let _ = match lease {
            Some(id) => {
                let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
                writeln!(g.out, "{ns} {hex} {name} {n}")
            }
            None => writeln!(g.out, "{ns} - {name} {n}"),
        };
        let _ = g.out.flush();
    }

    #[cfg(feature = "dev-hooks")]
    pub(crate) fn record_v2(
        &self,
        lease: Option<SessionId>,
        event: &str,
        n: u64,
        span: (u64, u64, u64),
        age: Duration,
    ) {
        let (first, last, count) = span;
        let mono = Self::now_ns().saturating_sub(age.as_nanos() as u64);
        let utc = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.saturating_sub(age).as_nanos());
        let lease = lease.map_or_else(
            || "-".to_owned(),
            |id| id.iter().map(|b| format!("{b:02x}")).collect(),
        );
        let mut g = lock(&self.inner);
        let _ = writeln!(
            g.out,
            "v2 {mono} {utc} {lease} {event} {n} {first} {last} {count}"
        );
        let _ = g.out.flush();
    }

    /// Cap waktu ns untuk satu catatan: [`host_monotonic_ns`].
    pub fn now_ns() -> u64 {
        host_monotonic_ns()
    }
}

/// Jam monotonik sistem dalam ns, sama untuk semua proses di satu host (K-9;
/// bukan `Instant`, yang nilainya tak dapat dibandingkan lintas proses).
/// macOS `CLOCK_UPTIME_RAW` (basis `Instant`), Linux `CLOCK_MONOTONIC`.
/// Windows memakai QueryPerformanceCounter, dengan fallback waktu sistem bila OS gagal.
pub fn host_monotonic_ns() -> u64 {
    #[cfg(all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "linux")
    ))]
    {
        #[repr(C)]
        struct Timespec {
            tv_sec: i64,
            tv_nsec: i64,
        }
        extern "C" {
            fn clock_gettime(clk: i32, tp: *mut Timespec) -> i32;
        }
        #[cfg(target_os = "macos")]
        const CLK: i32 = 8; // CLOCK_UPTIME_RAW
        #[cfg(target_os = "linux")]
        const CLK: i32 = 1; // CLOCK_MONOTONIC
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` adalah timespec 64-bit yang valid dan dapat ditulis.
        if unsafe { clock_gettime(CLK, &mut ts) } == 0 {
            return ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64;
        }
    }
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn QueryPerformanceCounter(counter: *mut i64) -> i32;
            fn QueryPerformanceFrequency(freq: *mut i64) -> i32;
        }
        let (mut ticks, mut freq) = (0i64, 0i64);
        // SAFETY: both calls receive valid writable i64 pointers.
        if unsafe {
            QueryPerformanceFrequency(&mut freq) != 0 && QueryPerformanceCounter(&mut ticks) != 0
        } && freq > 0
        {
            return (i128::from(ticks) * 1_000_000_000 / i128::from(freq)) as u64;
        }
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

fn lat(log: &Option<Arc<LatencyLog>>, lease: Option<SessionId>, event: LatencyEvent, n: u64) {
    if let Some(l) = log {
        l.record(lease, event, n);
    }
}

/// Masukan kebijakan grant tujuan (D-06/plan sub-tugas 5): semua dikumpulkan
/// aktor; fungsi murni sehingga mudah dites.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GrantCtx {
    /// Sesi peer hidup, terbuka (Hello sah) dan generasi sama dengan permintaan.
    pub session_ready: bool,
    /// `Perms.control` yang SAYA izinkan untuk peer ini.
    pub allow_control: bool,
    /// `Perms.broadcast` yang SAYA izinkan.
    pub allow_broadcast: bool,
    pub purpose: LeasePurpose,
    /// `InputSink` mendukung kendali (keyboard atau tombol atau pointer).
    pub sink_usable: bool,
    /// Jumlah monitor lokal (untuk memeriksa `Broadcast { monitor }`).
    pub local_monitor_count: usize,
    /// Layar terkunci atau perangkat tidur.
    pub locked: bool,
    /// Jeda setelah "Ambil alih" masih berlaku.
    pub takeover_pause: bool,
    /// Host sedang mengendalikan pihak lain ([`ControlHandle::is_controlling`]).
    pub controlling_others: bool,
    /// Peer bersama meminta `Focus`/`Follow`: hanya kebijakan statis di sini;
    /// "sedang mengendalikan" diputuskan thread pengendali (`CtlCmd::SharedGrant`)
    /// dan jeda ambil alih tidak berlaku.
    pub shared: bool,
}

/// Kebijakan grant. Urutan pemeriksaan (alasan pertama yang gagal dipakai):
/// sesi tidak siap/sink tak dapat dipakai/`Follow` dari peer yang bukan peer
/// bersama -> `Unsupported`; izin (`control` untuk
/// `Focus`, `control` DAN `broadcast` untuk `Broadcast`) -> `NoPermission`;
/// `Broadcast` dengan monitor di luar daftar -> `Unsupported`; terkunci/tidur
/// -> `Locked`; jeda ambil alih -> `TakenOver`; mengendalikan pihak lain -> `Busy`
/// (hanya pengecekan terakhir dilewati untuk `shared`).
/// Lease lain yang masih aktif -> `Busy` oleh `TargetLease::request` sendiri.
pub(crate) fn grant_policy(ctx: &GrantCtx) -> Result<(), DenyReason> {
    if !ctx.session_ready
        || !ctx.sink_usable
        || (ctx.purpose == LeasePurpose::Follow && !ctx.shared)
    {
        return Err(DenyReason::Unsupported);
    }
    let permitted = match ctx.purpose {
        LeasePurpose::Focus | LeasePurpose::Follow => ctx.allow_control,
        LeasePurpose::Broadcast { .. } => ctx.allow_control && ctx.allow_broadcast,
    };
    if !permitted {
        return Err(DenyReason::NoPermission);
    }
    if let LeasePurpose::Broadcast { monitor } = ctx.purpose {
        if usize::from(monitor) >= ctx.local_monitor_count {
            return Err(DenyReason::Unsupported);
        }
    }
    if ctx.locked {
        return Err(DenyReason::Locked);
    }
    if ctx.takeover_pause {
        return Err(DenyReason::TakenOver);
    }
    if ctx.shared {
        return Ok(());
    }
    if ctx.controlling_others {
        return Err(DenyReason::Busy);
    }
    Ok(())
}

/// Nilai `monitor` di kawat untuk Broadcast (diganti tujuan; K-1).
pub(crate) const BROADCAST_WIRE_MONITOR: u16 = 0xFFFF;

/// `apply` tujuan: ganti `MoveTo { monitor: 0xFFFF }` dengan monitor Broadcast
/// terpilih SEBELUM `InputSink::dispatch` (adaptor tidak pernah melihat
/// 0xFFFF). `chosen` = monitor dari `LeasePurpose::Broadcast` (None pada lease
/// `Focus`). Galat `InvalidInput` bila: 0xFFFF tanpa `chosen`, `chosen` atau
/// indeks `MoveTo` di luar `monitor_count` (monitor sudah hilang). Galat ini
/// membuat `TargetLease` mengakhiri lease dengan `EndReason::Error`.
pub(crate) fn resolve_broadcast_input(
    input: Input,
    chosen: Option<u16>,
    monitor_count: usize,
) -> io::Result<Input> {
    let Input::MoveTo { monitor, x, y } = input else {
        return Ok(input);
    };
    let bad = |why: &'static str| Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    let monitor = if monitor == BROADCAST_WIRE_MONITOR {
        match chosen {
            Some(m) => m,
            None => return bad("MoveTo 0xFFFF is only valid during Broadcast"),
        }
    } else {
        monitor
    };
    if usize::from(monitor) >= monitor_count {
        return bad("The monitor index is out of range");
    }
    Ok(Input::MoveTo { monitor, x, y })
}

/// Pemetaan galat `CaptureControl::set_mode(Suppress)` ke alasan `ForceLocal`
/// yang disuntikkan engine ke router: `PermissionDenied`/`WouldBlock` (Secure
/// Input, grab X sibuk) -> `SecureInput`; selain itu -> `TapTimeout` (capture
/// tidak berfungsi).
pub(crate) fn force_reason_for_suppress_error(kind: io::ErrorKind) -> ForceReason {
    match kind {
        io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock => ForceReason::SecureInput,
        _ => ForceReason::TapTimeout,
    }
}

/// Nilai bendera `controlling`: fokus bukan `Local` ATAU ada permintaan lease
/// pengendali yang belum selesai (`ControllerLease::is_pending`) atau lease
/// aktif pada salah satu peer.
pub(crate) fn controlling_flag(focus: &FocusView, any_lease_pending_or_active: bool) -> bool {
    !matches!(focus, FocusView::Local) || any_lease_pending_or_active
}

#[cfg(test)]
mod tests;
