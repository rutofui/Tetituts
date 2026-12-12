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
//! Aktor memegang [`Control`] dan memanggil [`ControlHandle`] (`controller`,
//! `target`); hasilnya kembali sebagai [`CtlEvent`] lewat `EvTx::ctl`. Thread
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
//!    [`ControlHandle::is_controlling`] (bendera atomik yang ditulis thread
//!    pengendali = `!Local` ATAU ada `LeaseRequest` tertunda, dihitung ulang
//!    setelah tiap masukan router) dibaca aktor dalam [`grant_policy`].
//! 9. **Mengakhiri Broadcast di sisi tujuan**: `TgtCmd::End`/`MonitorsChanged`
//!    mengakhiri lease Broadcast juga; monitor terpilih (`LeasePurpose::Broadcast
//!    { monitor }`) disimpan thread tujuan dan dipakai [`resolve_broadcast_input`]
//!    sebagai `apply` untuk `TargetLease::on_frame` (galat -> lease berakhir `Error`).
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
#![allow(dead_code)] // bidang payload yang hanya dibaca lewat Debug

use super::EvTx;
use crate::broadcast::{Mode, TargetInput};
use crate::control_session::{
    ControllerLease, Frame, LeaseEvent as LE, Out, Outbound, SessionId, TargetLease,
};
use crate::layout::Geometry;
use crate::lease::Input;
use crate::link::{MuxHandle, SendError};
use crate::ports::{
    CaptureControl, CaptureMode, Captured, Chord, ChordAction, ForceReason, InputSink, InputSource,
    SinkCaps, SourceCaps, StopReason,
};
use crate::proto::{
    DenyReason, DeviceId, EndReason, FocusTarget, FocusView, LeasePurpose, LeaseTiming, Message,
    MonitorInfo, RouteClass, LEASE_FAST_DEFAULT, LEASE_SLOW_DEFAULT,
};
use crate::router::{
    HeldProbe, LeaseEvent as RLease, PeerParams, Router, RouterIn, RouterOut, UnavailableAction,
    UnavailableReason,
};
use crate::session::LeaseItem;
use crate::shared::{hard_deny, hard_end, Act, Belief, Shared};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::{self, BufWriter, Write};
#[cfg(any(test, feature = "dev-hooks"))]
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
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
    Focus(FocusTarget),
    BroadcastStart {
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
    BroadcastStop,
    /// Kembali lokal tanpa syarat (sesi terkunci, tidur, izin dicabut).
    ReturnLocal,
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

/// Aktor -> thread tujuan.
pub(crate) enum TgtCmd {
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
    /// bersama ikut berakhir kecuali pada `Takeover` (aksi atas lease klasik).
    End {
        why: EndReason,
    },
    /// Host ini berhenti menjadi pemegang pointer: akhiri SEMUA lease bersama
    /// (`Released`), lalu jawab `true` bila tuntas (tak ada pelepasan tertunda).
    EndShared {
        ack: Sender<bool>,
    },
    /// Akhiri hanya bila lease aktif milik `peer` (Revoked: izin/kepercayaan dicabut).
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
pub(crate) enum LeaseOutcome {
    Granted,
    Denied(DenyReason),
    Expired,
    Ended(EndReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceState {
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
    },
    ApplyFailed(io::ErrorKind),
    ReleaseFailed(io::ErrorKind),
}

/// Thread -> aktor (`Ev::Ctl`).
#[derive(Debug)]
pub(crate) enum CtlEvent {
    BroadcastStarted {
        attempt: u64,
        members: Vec<(DeviceId, u16)>,
        mode: Mode,
    },
    BroadcastEnded(u64),
    /// Fokus router berubah (`RouterOut::FocusChanged`). Aktor memanggil
    /// `SharingHooks::on_focus_changed(old, new)` dan menyegarkan `AppState.focus`.
    Focus(FocusView),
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

// ------------------------------------------------------------------ handle dan kepemilikan

/// Pintu masuk ke kedua thread. Murah di-klon; semua metode tidak memblokir.
/// Juga pengumpan lease untuk pump sesi (lewat `Wiring` di `mod.rs`).
#[derive(Clone)]
pub(crate) struct ControlHandle {
    ctl: Sender<CtlIn>,
    tgt: Sender<TgtIn>,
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

impl ControlHandle {
    /// Dipanggil pump sesi di thread pump. Tidak memblokir.
    pub fn to_controller(&self, peer: DeviceId, gen: u64, item: LeaseItem) {
        let _ = self.ctl.send(CtlIn::Lease { peer, gen, item });
    }
    pub fn to_target(&self, peer: DeviceId, gen: u64, item: LeaseItem) {
        let _ = self.tgt.send(TgtIn::Lease { peer, gen, item });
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
            start_source,
            shared_pointer,
            shared_only,
            ev,
        } = init;
        let source_caps = source.caps();
        let sink_caps = sink.caps();
        sink.set_monitors(&local_monitors);
        let latency = latency.map(Arc::new);
        let (ctl_tx, ctl_rx) = mpsc::channel();
        let (tgt_tx, tgt_rx) = mpsc::channel();
        let controlling = Arc::new(AtomicBool::new(false));
        let timings: Timings = Arc::default();
        let handle = ControlHandle {
            ctl: ctl_tx.clone(),
            tgt: tgt_tx.clone(),
            controlling: controlling.clone(),
            timings: timings.clone(),
        };
        let ctl = Ctl::new(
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
        let tgt = Tgt::new(sink, local_monitors, ev, latency, timings, ctl_tx);
        let t_ctl = std::thread::Builder::new()
            .name("tetituts-ctl".into())
            .spawn(move || ctl_main(ctl, ctl_rx))?;
        let t_tgt = match std::thread::Builder::new()
            .name("tetituts-tgt".into())
            .spawn(move || tgt_main(tgt, tgt_rx))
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
            threads: vec![t_ctl, t_tgt],
        })
    }

    pub fn handle(&self) -> ControlHandle {
        self.handle.clone()
    }

    /// Kemampuan sumber (`InputSource::caps`) dibaca sekali saat `spawn`.
    pub fn source_caps(&self) -> SourceCaps {
        self.source_caps
    }

    /// Kemampuan sink (`InputSink::caps`) dibaca sekali saat `spawn`.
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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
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

// ------------------------------------------------------------------ thread pengendali

/// Antrean `SyncSender<Captured>` yang diberikan ke `InputSource::start`.
const CAPTURE_QUEUE: usize = 1024;
/// Batas atas item `Captured` yang belum diproses di kanal `CtlIn` sebelum jembatan menahan baca
/// (menjaga backpressure `CAPTURE_QUEUE` dan `ForceLocal(Overflow)` tanpa memblokir `CtlCmd`).
const CAPTURE_PENDING_CAP: usize = 256;
/// Selang pengecekan bendera henti jembatan capture.
const BRIDGE_POLL: Duration = Duration::from_millis(100);

/// Jembatan `Captured` -> `CtlIn::Captured` sampai `stop`, `Stopped`, atau kanal putus.
fn bridge(
    rx: &Receiver<Captured>,
    stop: &AtomicBool,
    me: &Sender<CtlIn>,
    gen: u64,
    pending: &AtomicUsize,
) {
    loop {
        while pending.load(Ordering::Acquire) >= CAPTURE_PENDING_CAP {
            if stop.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        match rx.recv_timeout(BRIDGE_POLL) {
            Ok(c) => {
                let last = matches!(c, Captured::Stopped(_));
                if stop.load(Ordering::Acquire) {
                    return;
                }
                pending.fetch_add(1, Ordering::AcqRel);
                if me.send(CtlIn::Captured { gen, item: c }).is_err() {
                    pending.fetch_sub(1, Ordering::AcqRel);
                    return;
                }
                if last {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                // Sumber mati tanpa `Stopped` (utas capture panik) dan bukan karena kita:
                // perlakukan sebagai Fatal agar router kembali Local dan sumber dimulai ulang.
                if !stop.load(Ordering::Acquire) {
                    pending.fetch_add(1, Ordering::AcqRel);
                    if me
                        .send(CtlIn::Captured {
                            gen,
                            item: Captured::Stopped(StopReason::Fatal),
                        })
                        .is_err()
                    {
                        pending.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                return;
            }
        }
    }
}

/// Pembaca "tuts tertahan" saat sumber belum/tidak hidup: tidak pernah menahan.
struct NoHeld;

impl HeldProbe for NoHeld {
    fn any_held(&self) -> io::Result<bool> {
        Ok(false)
    }
}

fn probe(capture: &Option<Box<dyn CaptureControl>>) -> &dyn HeldProbe {
    match capture {
        Some(c) => c,
        None => &NoHeld,
    }
}

fn lat(log: &Option<Arc<LatencyLog>>, lease: Option<SessionId>, event: LatencyEvent, n: u64) {
    if let Some(l) = log {
        l.record(lease, event, n);
    }
}

/// Satu koneksi kendali ke peer (sisi pengendali).
struct PeerCtl {
    gen: u64,
    mux: MuxHandle,
    lease: ControllerLease,
    pointer_absolute: bool,
    swap_ctrl_cmd: bool,
    broadcast_approved: bool,
    /// Bendera `shared` peer dari aktor. Berlaku hanya bersama setelan sendiri
    /// (`Ctl::is_shared`): setelah setelan diubah, bendera ini basi sampai sesi
    /// tersambung ulang.
    shared: bool,
    /// `Hello.monitors` peer. Router menerimanya lewat `LayoutApplied` dari aktor.
    monitors: Vec<MonitorInfo>,
    timing: LeaseTiming,
    /// `req` router yang kini tertunda atau aktif di `lease`.
    cur: Option<(u64, LeasePurpose)>,
    /// `req` yang baru diminta tetapi `LeaseRequest`-nya belum terkirim
    /// (ditahan `ControllerLease` karena permintaan lama kedaluwarsa-tertunda).
    want: Option<(u64, LeasePurpose)>,
    /// `end()` pada lease aktif: `LeaseEnded { id }` yang menyusul disintesis
    /// menjadi `Ended` untuk router (aturan 1).
    ending: Option<(SessionId, (u64, LeasePurpose))>,
}

impl PeerCtl {
    /// `shared_mode` = setelan pointer bersama host ini.
    fn params(&self, shared_mode: bool) -> PeerParams {
        PeerParams {
            connection: self.gen,
            pointer_absolute: self.pointer_absolute,
            grant_timeout: self.timing.2,
            lease_lifetime: self.timing.0,
            swap_ctrl_cmd: self.swap_ctrl_cmd,
            broadcast_approved: self.broadcast_approved,
            shared: self.shared && shared_mode,
        }
    }
}

/// Masukan router yang berarti "pengguna/OS membatalkan", bukan tenggat.
fn is_cancel(input: &RouterIn) -> bool {
    matches!(
        input,
        RouterIn::Captured(
            Captured::Chord(_)
                | Captured::ForceLocal(_)
                | Captured::Stopped(_)
                | Captured::Pointer { .. }
        ) | RouterIn::Focus(FocusTarget::Local)
            | RouterIn::BroadcastStop
            | RouterIn::PeerOffline { .. }
            | RouterIn::LayoutApplied { .. }
    )
}

#[derive(Clone, Copy)]
enum RestoreCapture {
    Release {
        activation: Option<u64>,
        at: Option<(i32, i32)>,
    },
    Observe,
}

impl RestoreCapture {
    fn run(self, cap: &dyn CaptureControl) -> io::Result<()> {
        match self {
            Self::Release { activation, at } => cap.release(activation, at),
            Self::Observe => cap.set_mode(CaptureMode::Observe),
        }
    }
}

struct CaptureRecovery {
    action: RestoreCapture,
    retries: u8,
    // None after retiring the failed source. Only a new Observe ACK can unblock it.
    next: Option<Instant>,
}

/// Keadaan thread pengendali. Murni terhadap waktu (`now` disuntik) agar tes
/// dapat menjalankannya serempak dengan jam manual; thread hanya memutar
/// [`ctl_main`].
pub(crate) struct Ctl {
    self_id: DeviceId,
    fence: Option<u64>,
    ev: EvTx,
    /// Pengirim ke kanal masukan sendiri (untuk pekerja `InputSource::start`).
    me: Sender<CtlIn>,
    /// Kanal thread tujuan: grant lease bersama dan `EndShared` (aturan 10).
    tgt: Sender<TgtIn>,
    controlling: Arc<AtomicBool>,
    latency: Option<Arc<LatencyLog>>,
    source: Arc<Mutex<Box<dyn InputSource>>>,
    source_caps: SourceCaps,
    router: Router,
    capture: Option<Box<dyn CaptureControl>>,
    /// Pengguna menyalakan sumber (tetap benar setelah `Stopped`, untuk `RestartSource`).
    want_source: bool,
    starting: bool,
    source_gen: u64,
    captured_pending: Arc<AtomicUsize>,
    bridge_stop: Option<Arc<AtomicBool>>,
    source_workers: Vec<std::thread::JoinHandle<()>>,
    chord: Chord,
    /// `settings.shared_pointer` (`CtlCmd::SetShared`).
    shared: bool,
    /// Keyakinan pemegang pointer bersama; diam selagi `shared` mati.
    belief: Shared,
    /// Chord darurat/pengguna meminta kembali: klaim setelah router `Local`.
    claim_after: bool,
    locked: bool,
    recovery: Option<CaptureRecovery>,
    watchdog: Option<Duration>,
    peers: BTreeMap<DeviceId, PeerCtl>,
    /// Antrean anggota Broadcast: `peer -> (req, antrean)`.
    members: BTreeMap<DeviceId, (u64, TargetInput)>,
    last_broadcast: u64,
    broadcast_attempt: Option<u64>,
    /// Lease `Focus` yang sudah `Granted` tetapi router belum `Remote`
    /// (menunggu tuts dilepas): bila router membatalkannya karena tenggat,
    /// aktor/UI diberi `Unavailable` (K30-42).
    granted_wait: Option<(DeviceId, u64)>,
    #[cfg(feature = "dev-hooks")]
    routing_capture: u64,
    inputs: u64,
}

impl Ctl {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        self_id: DeviceId,
        ev: EvTx,
        me: Sender<CtlIn>,
        tgt: Sender<TgtIn>,
        controlling: Arc<AtomicBool>,
        latency: Option<Arc<LatencyLog>>,
        source: Box<dyn InputSource>,
        chord: Chord,
        watchdog: Option<Duration>,
    ) -> Ctl {
        let source_caps = source.caps();
        Ctl {
            self_id,
            fence: None,
            ev,
            me,
            tgt,
            controlling,
            latency,
            source: Arc::new(Mutex::new(source)),
            source_caps,
            router: Router::new(self_id, source_caps),
            capture: None,
            want_source: false,
            starting: false,
            source_gen: 0,
            captured_pending: Arc::new(AtomicUsize::new(0)),
            bridge_stop: None,
            source_workers: Vec::new(),
            chord,
            shared: false,
            belief: Shared::new(self_id),
            claim_after: false,
            locked: false,
            recovery: None,
            watchdog,
            peers: BTreeMap::new(),
            members: BTreeMap::new(),
            last_broadcast: 0,
            broadcast_attempt: None,
            granted_wait: None,
            #[cfg(feature = "dev-hooks")]
            routing_capture: 0,
            inputs: 0,
        }
    }

    /// Tenggat terdekat: `ControllerLease` tiap peer, router, dan coba-ulang follow.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.peers
            .values()
            .filter_map(|p| p.lease.next_deadline())
            .chain(self.router.next_deadline())
            .chain(self.belief.next_deadline())
            .chain(self.recovery.as_ref().and_then(|r| r.next))
            .min()
    }

    /// Proses satu masukan. `false` = thread harus berhenti (`Shutdown`).
    pub(crate) fn on_in(&mut self, m: CtlIn, now: Instant) -> bool {
        let mut q = VecDeque::new();
        match m {
            CtlIn::Cmd(CtlCmd::Shutdown) => {
                self.shutdown(now);
                return false;
            }
            CtlIn::Cmd(c) => self.on_cmd(c, now, &mut q),
            CtlIn::Lease { peer, gen, item } => self.on_lease(peer, gen, item, now, &mut q),
            CtlIn::Captured { gen, item } => {
                self.captured_pending.fetch_sub(1, Ordering::AcqRel);
                self.on_captured(gen, item, now, &mut q);
            }
            CtlIn::SourceReady { gen, res } => self.on_source_ready(gen, res),
            CtlIn::Injected { pos, dx, dy, held } => {
                // Hanya pemegang yang diam yang menilai tepi; umpan yang tiba
                // setelah host ini berhenti `Local` (atau selagi drag) dibuang.
                let idle = self.shared
                    && !self.control_blocked()
                    && self.capture.is_some()
                    && self.router.is_local()
                    && self.router.capture_mode() == CaptureMode::Observe;
                if let (Some((x, y)), false, true) = (pos, held, idle) {
                    q.push_back(RouterIn::Injected { x, y, dx, dy });
                }
            }
            CtlIn::FollowerExpired => {
                let acts = self.belief.reassert();
                self.act(acts, &mut q);
            }
        }
        self.settle(&mut q, now);
        true
    }

    /// Jalankan tenggat yang jatuh tempo (`ControllerLease::tick`, `Router::tick`).
    pub(crate) fn tick(&mut self, now: Instant) {
        let mut q = VecDeque::new();
        let mut acted = false;
        if self
            .recovery
            .as_ref()
            .and_then(|r| r.next)
            .is_some_and(|t| t <= now)
        {
            self.retry_release(now, &mut q);
            acted = true;
        }
        let due: Vec<DeviceId> = self
            .peers
            .iter()
            .filter(|(_, p)| p.lease.next_deadline().is_some_and(|d| now >= d))
            .map(|(k, _)| *k)
            .collect();
        for peer in due {
            let Some(p) = self.peers.get_mut(&peer) else {
                continue;
            };
            let out = p.lease.tick(now);
            self.handle_out(peer, out, now, &mut q);
            acted = true;
        }
        if self.router.next_deadline().is_some_and(|d| now >= d) {
            let outs = self.router.tick(now, probe(&self.capture));
            self.apply(outs, false, &mut q, now);
            acted = true;
        }
        if self.belief.next_deadline().is_some_and(|d| now >= d) {
            let acts = self.belief.tick(now);
            self.act(acts, &mut q);
            acted = true;
        }
        if acted {
            self.settle(&mut q, now);
        }
    }

    // ------------------------------------------------------------ perintah

    fn on_cmd(&mut self, cmd: CtlCmd, now: Instant, q: &mut VecDeque<RouterIn>) {
        match cmd {
            CtlCmd::Fence { epoch, until, ack } => {
                let idle = now < until
                    && self.fence.is_none()
                    && self.router.is_local()
                    && !self.starting
                    && self.recovery.is_none()
                    && self.router.capture_mode() == CaptureMode::Observe
                    && self.granted_wait.is_none()
                    && self.members.is_empty()
                    // The last belief survives disabling sharing or losing a
                    // peer. Neither can produce a new follow request.
                    && self.belief.holder().is_none_or(|holder| {
                        holder == self.self_id || !self.shared || !self.belief.usable(holder)
                    })
                    && self.peers.values().all(|p| {
                        p.cur.is_none()
                            && p.want.is_none()
                            && p.ending.is_none()
                            // A cancelled or expired request can only answer a
                            // late Grant with End. Its cleanup timer is harmless.
                            && !p.lease.is_active()
                    });
                if idle {
                    self.fence = Some(epoch);
                    // FIFO after every shared grant already forwarded by this worker.
                    let _ = self
                        .tgt
                        .send(TgtIn::Cmd(TgtCmd::Fence { epoch, until, ack }));
                } else {
                    let _ = ack.send((epoch, false));
                }
            }
            CtlCmd::Unfence(epoch) => {
                if self.fence == Some(epoch) {
                    self.fence = None;
                    let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::Unfence(epoch)));
                }
            }
            CtlCmd::PeerUp(up) => self.peer_up(up, now, q),
            CtlCmd::PeerDown { peer, gen } => {
                if self.peers.get(&peer).is_some_and(|p| p.gen == gen) {
                    self.peers.remove(&peer);
                    self.members.remove(&peer);
                    self.belief.peer_down(peer);
                    q.push_back(RouterIn::PeerOffline { peer });
                }
            }
            CtlCmd::PeerParams {
                peer,
                gen,
                pointer_absolute,
                swap_ctrl_cmd,
                broadcast_approved,
                monitors,
                shared,
            } => {
                let was = self.is_shared(peer);
                let mode = self.shared;
                if let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) {
                    p.shared = shared;
                    p.pointer_absolute = pointer_absolute;
                    p.swap_ctrl_cmd = swap_ctrl_cmd;
                    p.broadcast_approved = broadcast_approved;
                    p.monitors = monitors;
                    q.push_back(RouterIn::PeerOnline {
                        peer,
                        params: p.params(mode),
                    });
                }
                self.sync_shared(peer, was, now, q);
            }
            CtlCmd::LayoutApplied {
                geometry,
                local_monitors,
                peer_monitors,
            } => q.push_back(RouterIn::LayoutApplied {
                geometry,
                local_monitors,
                peer_monitors,
            }),
            CtlCmd::Focus(target) => {
                if matches!(target, FocusTarget::Peer(_))
                    && (self.capture.is_none() || self.control_blocked())
                {
                    self.ev.ctl(CtlEvent::Unavailable {
                        action: UnavailableAction::Focus(target),
                        reason: if self.control_blocked() {
                            UnavailableReason::Busy
                        } else {
                            UnavailableReason::NoSource
                        },
                    });
                } else {
                    // C3: pengguna menarik pointer ke sini selagi mengikuti.
                    self.claim_after |=
                        matches!(target, FocusTarget::Local) && self.belief.following().is_some();
                    q.push_back(RouterIn::Focus(target));
                }
            }
            CtlCmd::BroadcastStart { members, mode } => {
                if !members.is_empty() && (self.capture.is_none() || self.control_blocked()) {
                    self.ev.ctl(CtlEvent::Unavailable {
                        action: UnavailableAction::Broadcast,
                        reason: if self.control_blocked() {
                            UnavailableReason::Busy
                        } else {
                            UnavailableReason::NoSource
                        },
                    });
                } else {
                    q.push_back(RouterIn::BroadcastStart { members, mode });
                }
            }
            CtlCmd::BroadcastStop => q.push_back(RouterIn::BroadcastStop),
            CtlCmd::ReturnLocal => q.push_back(RouterIn::Captured(Captured::Chord(
                ChordAction::ReturnLocal,
            ))),
            CtlCmd::SetController(on) => self.set_controller(on, q),
            CtlCmd::SetChord(chord) => {
                if let Some(c) = &self.capture {
                    // Chord tidak sah ditolak sumber; yang lama tetap berlaku.
                    let _ = c.set_chord(&chord);
                }
                self.chord = chord;
            }
            CtlCmd::SetShared(on) => {
                if on != self.shared {
                    self.shared = on;
                    if let Some(c) = &self.capture {
                        c.set_hide_cursor(on);
                    }
                    // Setelan sendiri ikut menentukan `shared` tiap peer (bendera
                    // per peer basi sampai sesi tersambung ulang).
                    let mut acts = self.belief.set_enabled(on, now);
                    for (peer, p) in self.peers.iter().filter(|(_, p)| p.shared) {
                        q.push_back(RouterIn::PeerOnline {
                            peer: *peer,
                            params: p.params(on),
                        });
                        if on {
                            acts.extend(self.belief.peer_up(*peer, now));
                        } else {
                            self.belief.peer_down(*peer);
                        }
                    }
                    self.act(acts, q);
                }
            }
            CtlCmd::SharedOnly(on) => q.push_back(RouterIn::SharedOnly(on)),
            CtlCmd::SetLocked(locked) => {
                self.locked = locked;
                if locked {
                    self.claim_after = false;
                    q.push_back(RouterIn::Focus(FocusTarget::Local));
                }
                // `SharedGrant` yang antre sebelum kunci bisa dikabulkan SETELAH
                // `End { Locked }` aktor lewat di thread tujuan: akhiri lagi dari
                // sini, di belakang `Grant` kita sendiri (kanal FIFO).
                if locked && self.shared {
                    let why = EndReason::Locked;
                    let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::End { why }));
                }
                let acts = self.belief.set_locked(locked, now);
                self.act(acts, q);
            }
            CtlCmd::SharedGrant { peer, gen, purpose } => {
                self.shared_grant(peer, gen, purpose, now, q)
            }
            CtlCmd::RestartSource => {
                if self.want_source && self.capture.is_none() && !self.starting {
                    self.start_source();
                }
            }
            CtlCmd::Shutdown => {}
        }
    }

    fn peer_up(&mut self, up: PeerUp, now: Instant, q: &mut VecDeque<RouterIn>) {
        // Parameter lease tak sah: peer tidak didaftarkan, sehingga fokus ke sana
        // ditolak router (`PeerOffline`) dan lease tidak pernah dimulai.
        let Some(lease) = ControllerLease::new(up.timing) else {
            return;
        };
        if self.peers.contains_key(&up.peer) {
            self.members.remove(&up.peer);
            self.belief.peer_down(up.peer);
            q.push_back(RouterIn::PeerOffline { peer: up.peer });
        }
        let p = PeerCtl {
            gen: up.gen,
            mux: up.mux,
            lease,
            pointer_absolute: up.pointer_absolute,
            swap_ctrl_cmd: up.swap_ctrl_cmd,
            broadcast_approved: up.broadcast_approved,
            shared: up.shared,
            monitors: up.monitors,
            timing: up.timing,
            cur: None,
            want: None,
            ending: None,
        };
        q.push_back(RouterIn::PeerOnline {
            peer: up.peer,
            params: p.params(self.shared),
        });
        self.peers.insert(up.peer, p);
        self.sync_shared(up.peer, false, now, q);
    }

    // ------------------------------------------------------------ pointer bersama

    /// Peer ikut pointer bersama: setelan sendiri DAN bendera per peer.
    fn is_shared(&self, peer: DeviceId) -> bool {
        self.shared && self.peers.get(&peer).is_some_and(|p| p.shared)
    }

    /// Samakan keanggotaan `peer` di keyakinan setelah `shared`-nya mungkin berubah.
    fn sync_shared(&mut self, peer: DeviceId, was: bool, now: Instant, q: &mut VecDeque<RouterIn>) {
        let is = self.is_shared(peer);
        if is && !was {
            let acts = self.belief.peer_up(peer, now);
            self.act(acts, q);
        } else if was && !is {
            self.belief.peer_down(peer);
            // Seperti pada kunci: slot yang dikabulkan dari `SharedGrant` lama
            // setelah `EndPeer { Revoked }` aktor tidak boleh tertinggal.
            let why = EndReason::Revoked;
            let _ = self.tgt.send(TgtIn::Cmd(TgtCmd::EndSlot { peer, why }));
            // Sesi follow ke peer yang tak lagi bersama tidak dibiarkan hidup.
            if self.router.heading() == Some(peer) {
                q.push_back(RouterIn::Focus(FocusTarget::Local));
            }
        }
    }

    /// Jalankan `Act` keyakinan berurutan.
    fn act(&mut self, acts: Vec<Act>, q: &mut VecDeque<RouterIn>) {
        for a in acts {
            match a {
                Act::Announce { to, belief } => {
                    if let Some(p) = self.peers.get(&to) {
                        // Hilang di jalan tidak apa: coba-ulang follow mengirimnya lagi.
                        let _ = p.mux.send_msg(Message::Holder {
                            holder: belief.holder,
                            epoch: belief.epoch,
                        });
                    }
                }
                // Tanpa sumber berjalan tidak ada yang diteruskan, dan sesi klasik
                // (ke peer non-bersama) tidak direbut; coba-ulang sudah terjadwal.
                Act::Follow(peer) => {
                    let free = self.router.heading().is_none_or(|h| self.is_shared(h));
                    if self.capture.is_some() && free && !self.control_blocked() {
                        q.push_back(RouterIn::Follow { peer });
                    }
                }
                Act::Local => q.push_back(RouterIn::Focus(FocusTarget::Local)),
                Act::HolderChanged(holder) => {
                    self.ev.ctl(CtlEvent::Holder(holder));
                }
            }
        }
    }

    /// Keputusan grant untuk peer bersama (aturan 10). `Follow`: hanya bila
    /// router `Local`. `Focus` ("pointer pindah ke sini"): `Local`, atau mengalah
    /// dulu bila host ini sedang mengikuti/menuju `peer` yang diyakini pemegang.
    /// Selain itu `LeaseDenied { Busy }` + keyakinan saya. Mengalah TIDAK mengklaim.
    fn shared_grant(
        &mut self,
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        // Sesi itu sudah mati: tidak ada yang menunggu jawaban.
        if self.peers.get(&peer).is_none_or(|p| p.gen != gen) {
            return;
        }
        let grant = self.fence.is_none()
            && !self.control_blocked()
            && self.is_shared(peer)
            && match purpose {
                LeasePurpose::Follow => self.router.is_local(),
                LeasePurpose::Focus => self.router.is_local() || self.yield_to(peer, now),
                LeasePurpose::Broadcast { .. } => false,
            };
        // Kanal FIFO thread tujuan mengurutkan "lepas capture, baru terima suntikan".
        if grant
            && self
                .tgt
                .send(TgtIn::Cmd(TgtCmd::Grant {
                    peer,
                    gen,
                    purpose,
                    shared: true,
                }))
                .is_ok()
        {
            return;
        }
        // Jendela setelah setelan diubah (bendera per peer basi): `Follow` ke
        // host yang tidak ikut pointer bersama tetap `Unsupported`.
        let why = if purpose == LeasePurpose::Follow && !self.is_shared(peer) {
            DenyReason::Unsupported
        } else {
            DenyReason::Busy
        };
        if let Some(p) = self.peers.get(&peer) {
            let _ = p.mux.send_msg(Message::LeaseDenied { why });
        }
        let acts = self.belief.denied_request(peer).into_iter().collect();
        self.act(acts, q);
    }

    /// Mengalah kepada `peer` (pemegang yang diyakini) yang menyerahkan pointer
    /// ke sini: kembali lokal dan lepas capture secara sinkron. `false` bila
    /// router tidak sedang mengikuti/menuju `peer` atau pelepasan gagal.
    fn yield_to(&mut self, peer: DeviceId, now: Instant) -> bool {
        if self.router.heading() != Some(peer) || self.belief.holder() != Some(peer) {
            return false;
        }
        let mut q = VecDeque::from([RouterIn::Focus(FocusTarget::Local)]);
        self.settle(&mut q, now);
        self.router.is_local() && !self.control_blocked()
    }

    /// Akhiri semua lease bersama di thread tujuan dan tunggu ack-nya.
    fn end_shared(&self) -> bool {
        let (ack, done) = mpsc::channel();
        self.tgt.send(TgtIn::Cmd(TgtCmd::EndShared { ack })).is_ok()
            && done.recv_timeout(END_SHARED_WAIT).unwrap_or(false)
    }

    /// Laporkan hasil lease `cur` ke aktor dan, untuk peer bersama, ke keyakinan
    /// (keras vs sementara: `hard_end`/`hard_deny`; tenggat lokal = keras).
    #[allow(clippy::too_many_arguments)]
    fn report(
        ev: &EvTx,
        belief: &mut Shared,
        shared: bool,
        peer: DeviceId,
        gen: u64,
        (req, purpose): (u64, LeasePurpose),
        outcome: LeaseOutcome,
        now: Instant,
    ) {
        // Lease Broadcast ke peer bersama tetap lease klasik: Notice dan
        // pengeluaran anggota jalan, keyakinan tidak disentuh.
        let shared = shared && !matches!(purpose, LeasePurpose::Broadcast { .. });
        let quiet = purpose == LeasePurpose::Follow
            || (shared && !matches!(outcome, LeaseOutcome::Denied(_)));
        ev.ctl(CtlEvent::LeaseOutcome {
            peer,
            gen,
            req,
            outcome,
            quiet,
        });
        if shared {
            let hard = match outcome {
                LeaseOutcome::Granted => return,
                LeaseOutcome::Denied(why) => hard_deny(why),
                LeaseOutcome::Expired => true,
                LeaseOutcome::Ended(why) => hard_end(why),
            };
            belief.on_follow_ended(peer, hard, now);
        }
    }

    // ------------------------------------------------------------ sumber

    fn control_blocked(&self) -> bool {
        self.locked || self.recovery.is_some()
    }

    fn confirm_release(&mut self) {
        if self.recovery.take().is_some() {
            self.ev.ctl(CtlEvent::Source(SourceState::Recovered));
        }
    }

    fn restore_capture(&mut self, action: RestoreCapture, now: Instant) {
        let Some(cap) = self.capture.as_deref() else {
            return;
        };
        // Releasing an obsolete barrier activation is a successful no-op.
        // Only an explicit Observe ACK can resolve that ambiguity on retry.
        let activation_only = matches!(
            action,
            RestoreCapture::Release {
                activation: Some(_),
                ..
            }
        );
        if action.run(cap).is_ok() {
            if !activation_only {
                self.confirm_release();
            }
        } else if self.recovery.is_none() {
            self.recovery = Some(CaptureRecovery {
                action: if activation_only {
                    RestoreCapture::Observe
                } else {
                    action
                },
                retries: CAPTURE_RELEASE_RETRIES,
                next: Some(now + RELEASE_RETRY),
            });
            self.ev.ctl(CtlEvent::Source(SourceState::Recovering));
        }
    }

    fn retry_release(&mut self, now: Instant, q: &mut VecDeque<RouterIn>) {
        let Some(recovery) = &mut self.recovery else {
            return;
        };
        let Some(cap) = self.capture.as_deref() else {
            recovery.next = None;
            return;
        };
        if recovery.action.run(cap).is_ok() {
            self.confirm_release();
            return;
        }
        recovery.retries -= 1;
        if recovery.retries > 0 {
            recovery.next = Some(now + RELEASE_RETRY);
            return;
        }
        // A hung adapter must not keep suppressing input while we wait for a
        // user action. Retire its bridge and require Observe on the new source.
        recovery.next = None;
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            cap.stop();
        }
        q.push_back(RouterIn::Captured(Captured::Stopped(StopReason::Fatal)));
        if self.want_source {
            self.start_source();
        }
    }

    fn set_controller(&mut self, on: bool, q: &mut VecDeque<RouterIn>) {
        if on {
            self.want_source = true;
            if self.capture.is_none() && !self.starting {
                self.start_source();
            }
            return;
        }
        self.want_source = false;
        if let Some(cap) = self.capture.take() {
            // Sumber dianggap mati bagi router: kembali lokal tanpa memanggil `cap`.
            q.push_back(RouterIn::Captured(Captured::Stopped(StopReason::Fatal)));
            self.stop_bridge();
            cap.stop();
        }
        if !self.starting {
            self.source_off();
        }
    }

    /// Disabling capture is also a safe exit from recovery. The native
    /// control has stopped, and no pending start or bridge may outlive it.
    fn source_off(&mut self) {
        debug_assert!(!self.want_source && !self.starting && self.capture.is_none());
        if self.recovery.is_some() {
            for worker in self.source_workers.drain(..) {
                let _ = worker.join();
            }
            self.confirm_release();
        }
        self.ev.ctl(CtlEvent::Source(SourceState::Off));
    }

    fn stop_bridge(&mut self) {
        if let Some(flag) = self.bridge_stop.take() {
            flag.store(true, Ordering::Release);
        }
    }

    /// `InputSource::start` boleh memblokir (dialog izin): jalankan di pekerja
    /// yang juga menjadi jembatan `Captured` -> `CtlIn::Captured`.
    fn start_source(&mut self) {
        self.starting = true;
        self.source_gen = self.source_gen.wrapping_add(1).max(1);
        let gen = self.source_gen;
        let stop = Arc::new(AtomicBool::new(false));
        self.bridge_stop = Some(stop.clone());
        let source = self.source.clone();
        let me = self.me.clone();
        let pending = self.captured_pending.clone();
        let spawned = std::thread::Builder::new()
            .name("tetituts-src".into())
            .spawn(move || {
                let (tx, rx) = mpsc::sync_channel::<Captured>(CAPTURE_QUEUE);
                let started = lock(&source).start(tx);
                match started {
                    Ok(cap) => {
                        if me.send(CtlIn::SourceReady { gen, res: Ok(cap) }).is_ok() {
                            bridge(&rx, &stop, &me, gen, &pending);
                        }
                    }
                    Err(e) => {
                        let _ = me.send(CtlIn::SourceReady { gen, res: Err(e) });
                    }
                }
            });
        self.source_workers.retain(|worker| !worker.is_finished());
        match spawned {
            Ok(worker) => self.source_workers.push(worker),
            Err(e) => {
                self.starting = false;
                self.stop_bridge();
                self.ev
                    .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
            }
        }
    }

    fn on_source_ready(&mut self, gen: u64, r: io::Result<Box<dyn CaptureControl>>) {
        if gen != self.source_gen {
            if let Ok(cap) = r {
                cap.stop();
            }
            return;
        }
        self.starting = false;
        if !self.want_source {
            // Disabled while start was running, possibly during recovery.
            self.stop_bridge();
            if let Ok(cap) = r {
                cap.stop();
            }
            self.source_off();
            return;
        }
        match r {
            Ok(cap) => {
                if self.recovery.is_some() {
                    if let Err(e) = cap.set_mode(CaptureMode::Observe) {
                        self.stop_bridge();
                        cap.stop();
                        self.ev
                            .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
                        return;
                    }
                    self.confirm_release();
                }
                // Galat di sini tidak fatal: sumber memakai chord/watchdog bawaannya.
                let _ = cap.set_chord(&self.chord);
                cap.set_hide_cursor(self.shared);
                let _ = cap.set_watchdog(self.watchdog);
                self.capture = Some(cap);
                self.ev
                    .ctl(CtlEvent::Source(SourceState::Started(self.source_caps)));
            }
            Err(e) => {
                self.stop_bridge();
                self.ev
                    .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
            }
        }
    }

    fn on_captured(&mut self, gen: u64, c: Captured, now: Instant, q: &mut VecDeque<RouterIn>) {
        // Sisa kiriman jembatan lama setelah sumber dimatikan/mati/diganti.
        if gen != self.source_gen || self.capture.is_none() {
            return;
        }
        if self.control_blocked() {
            match c {
                // Keep the router's pre-lock held-key bookkeeping current.
                Captured::Input {
                    input: Input::Up(_),
                    ..
                } => {}
                Captured::Input { .. } | Captured::Pointer { .. } => return,
                Captured::Activated { activation, .. } => {
                    // A barrier can already be holding the local pointer. Never
                    // let the router defer this handoff until after unlock.
                    self.restore_capture(
                        RestoreCapture::Release {
                            activation: Some(activation),
                            at: None,
                        },
                        now,
                    );
                    return;
                }
                _ => {}
            }
        }
        match &c {
            Captured::Input { input, at } => {
                self.inputs += 1;
                #[cfg(feature = "dev-hooks")]
                if let Some(log) = &self.latency {
                    log.record_v2(
                        None,
                        "capture",
                        self.inputs,
                        (self.inputs, self.inputs, 1),
                        at.elapsed(),
                    );
                }
                lat(&self.latency, None, LatencyEvent::InputIn, self.inputs);
                if let (true, Input::Motion { dx, dy }) = (self.shared, *input) {
                    // C1: hanya gerakan fisik dari jembatan capture yang boleh
                    // mengklaim (bukan `Pointer`, bukan umpan `Injected`).
                    let idle = self.router.is_local()
                        && self.router.capture_mode() == CaptureMode::Observe;
                    let acts = self.belief.on_physical_motion(dx, dy, *at, idle);
                    self.act(acts, q);
                }
            }
            Captured::Chord(_) => {
                // C2: chord darurat selagi fokus bukan lokal.
                self.claim_after |= self.router.focus() != FocusView::Local;
            }
            Captured::Stopped(why) => {
                // Bendera jembatan dulu: `cap.stop()` menjatuhkan pengirim.
                self.stop_bridge();
                if let Some(cap) = self.capture.take() {
                    cap.stop();
                }
                self.ev.ctl(CtlEvent::Source(SourceState::Stopped(*why)));
                if *why != StopReason::PermissionLost && self.recovery.is_some() && self.want_source
                {
                    self.start_source();
                }
            }
            _ => {}
        }
        q.push_back(RouterIn::Captured(c));
    }

    fn set_capture(&mut self, mode: CaptureMode) -> io::Result<()> {
        let n = u64::from(mode == CaptureMode::Suppress);
        lat(&self.latency, None, LatencyEvent::CaptureMode, n);
        self.capture
            .as_ref()
            .ok_or_else(|| io::Error::other("capture stopped"))?
            .set_mode(mode)
    }

    // ------------------------------------------------------------ router

    /// Jalankan masukan hingga tidak ada keluaran yang menghasilkan masukan baru,
    /// lalu kuras antrean Broadcast dan segarkan bendera `controlling`.
    fn settle(&mut self, q: &mut VecDeque<RouterIn>, now: Instant) {
        loop {
            while let Some(input) = q.pop_front() {
                let cancel = is_cancel(&input);
                let granted = match &input {
                    RouterIn::Lease {
                        peer,
                        req,
                        event: RLease::Granted,
                    } => Some((*peer, *req)),
                    _ => None,
                };
                #[cfg(feature = "dev-hooks")]
                {
                    self.routing_capture =
                        if matches!(input, RouterIn::Captured(Captured::Input { .. })) {
                            self.inputs
                        } else {
                            0
                        };
                }
                let start = match &input {
                    RouterIn::BroadcastStart { members, mode } => Some((members.clone(), *mode)),
                    _ => None,
                };
                let outs = self.router.handle(input, now, probe(&self.capture));
                if let Some((members, mode)) = start {
                    self.last_broadcast += 1;
                    let attempt = self.last_broadcast;
                    if outs.iter().any(|o| {
                        matches!(
                            o,
                            RouterOut::Unavailable {
                                action: UnavailableAction::Broadcast,
                                ..
                            }
                        )
                    }) {
                        // A rejected reselect must not replace the pending attempt.
                        self.ev.ctl(CtlEvent::BroadcastEnded(attempt));
                    } else {
                        let replaced = self.broadcast_attempt.replace(attempt);
                        self.ev.ctl(CtlEvent::BroadcastStarted {
                            attempt,
                            members,
                            mode,
                        });
                        if let Some(prev) = replaced {
                            self.ev.ctl(CtlEvent::BroadcastEnded(prev));
                        }
                    }
                }
                self.apply(outs, cancel, q, now);
                if let Some((peer, req)) = granted {
                    self.note_granted(peer, req);
                }
            }
            self.drain_members(now, q);
            // C2/C3 (W1): klaim baru setelah router benar-benar `Local`.
            if std::mem::take(&mut self.claim_after)
                && self.router.is_local()
                && !self.control_blocked()
            {
                let acts = self.belief.claim();
                self.act(acts, q);
            }
            if q.is_empty() {
                break;
            }
        }
        // The last request can fail without ever changing the visible focus.
        if !self.router.broadcasting() {
            if let Some(attempt) = self.broadcast_attempt.take() {
                self.ev.ctl(CtlEvent::BroadcastEnded(attempt));
            }
        }
        self.refresh_controlling();
    }

    fn note_granted(&mut self, peer: DeviceId, req: u64) {
        let focus_lease = self
            .peers
            .get(&peer)
            .and_then(|p| p.cur)
            .is_some_and(|(r, purpose)| r == req && purpose == LeasePurpose::Focus);
        let remote = matches!(self.router.focus(), FocusView::Peer(p) if p == peer);
        if focus_lease && !remote {
            self.granted_wait = Some((peer, req));
        }
    }

    fn apply(
        &mut self,
        outs: Vec<RouterOut>,
        cancel: bool,
        q: &mut VecDeque<RouterIn>,
        now: Instant,
    ) {
        let mut capture_failure = None;
        for out in outs {
            // Pertahankan efek cleanup dari batch yang sama, termasuk EndLease.
            if capture_failure.is_some() && out.requires_capture() {
                continue;
            }
            match out {
                RouterOut::RequestLease { peer, req, purpose } => {
                    self.request_lease(peer, req, purpose, now, q)
                }
                RouterOut::Send { peer, input } => self.send_input(peer, input, false, now, q),
                RouterOut::SendEntry { peer, input } => self.send_input(peer, input, true, now, q),
                RouterOut::EndLease { peer, req } => {
                    if self.granted_wait == Some((peer, req)) {
                        self.granted_wait = None;
                        if !cancel {
                            // Perpindahan gagal karena tenggat setelah `Granted`
                            // tertunda (tuts masih tertahan): beri tahu UI (K30-42).
                            self.ev.ctl(CtlEvent::Unavailable {
                                action: UnavailableAction::Focus(FocusTarget::Peer(peer)),
                                reason: UnavailableReason::Held,
                            });
                        }
                    }
                    self.end_lease(peer, req, now);
                }
                RouterOut::SetCapture(mode) => {
                    if mode == CaptureMode::Observe {
                        lat(&self.latency, None, LatencyEvent::CaptureMode, 0);
                        self.restore_capture(RestoreCapture::Observe, now);
                        continue;
                    }
                    // Berhenti menjadi pemegang (aturan 10): lease bersama di
                    // tujuan diakhiri dan diakui SEBELUM input lokal ditahan.
                    let result = if self.control_blocked() || (self.shared && !self.end_shared()) {
                        Err(io::Error::from(io::ErrorKind::TimedOut))
                    } else {
                        self.set_capture(mode)
                    };
                    match result {
                        Ok(()) => {
                            let at = self
                                .capture
                                .as_ref()
                                .and_then(|c| c.suppress_started_at())
                                .unwrap_or_else(Instant::now);
                            self.router.capture_confirmed(at);
                        }
                        Err(e) => capture_failure = Some(e.kind()),
                    }
                }
                RouterOut::SetBarriers { rev, barriers } => {
                    if let Some(c) = &self.capture {
                        // Tidak fatal: tanpa penghalang hanya tidak ada `Activated`.
                        let _ = c.set_barriers(rev, &barriers);
                    }
                }
                RouterOut::Release { activation, at } => {
                    if activation.is_none() {
                        lat(&self.latency, None, LatencyEvent::CaptureMode, 0);
                    }
                    self.restore_capture(RestoreCapture::Release { activation, at }, now);
                }
                RouterOut::WarpLocal { x, y } => {
                    if self.source_caps.pointer_observe {
                        if let Some(c) = &self.capture {
                            capture_failure = c.park_cursor(x, y).err().map(|e| e.kind());
                        }
                    }
                }
                RouterOut::FocusChanged(view) => {
                    match &view {
                        FocusView::Local => {
                            lat(&self.latency, None, LatencyEvent::FocusLocal, 0);
                            self.belief.on_became_local(now);
                        }
                        FocusView::Peer(p) => {
                            if self.granted_wait.is_some_and(|(gp, _)| gp == *p) {
                                self.granted_wait = None;
                            }
                            if self.is_shared(*p) {
                                let focus = self
                                    .peers
                                    .get(p)
                                    .and_then(|pc| pc.cur)
                                    .is_some_and(|(_, purpose)| purpose == LeasePurpose::Focus);
                                if focus {
                                    // W2: pointer baru saja diserahkan ke `p`.
                                    let acts = self.belief.handed_off(*p, now);
                                    self.act(acts, q);
                                } else {
                                    self.belief.on_following(*p, now);
                                }
                            }
                        }
                        FocusView::Broadcast { .. } => {}
                    }
                    self.ev.ctl(CtlEvent::Focus(view));
                }
                RouterOut::BroadcastJoined {
                    peer, req, queue, ..
                } => {
                    self.members.insert(peer, (req, queue));
                }
                RouterOut::Unavailable { action, reason } => {
                    self.ev.ctl(CtlEvent::Unavailable { action, reason });
                }
            }
        }
        if let Some(kind) = capture_failure {
            q.push_front(RouterIn::Captured(Captured::ForceLocal(
                force_reason_for_suppress_error(kind),
            )));
        } else if self.recovery.is_some() && !self.router.is_local() {
            q.push_front(RouterIn::Focus(FocusTarget::Local));
        }
    }

    // ------------------------------------------------------------ lease

    fn request_lease(
        &mut self,
        peer: DeviceId,
        req: u64,
        purpose: LeasePurpose,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        if self.fence.is_some() || self.control_blocked() {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Denied(DenyReason::Busy),
            });
            return;
        }
        let Some(p) = self.peers.get_mut(&peer) else {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Denied(DenyReason::Unsupported),
            });
            return;
        };
        p.want = Some((req, purpose));
        let out = p.lease.request(now, purpose);
        self.handle_out(peer, out, now, q);
    }

    /// Kirim isi `Out` berurutan ke mux peer lalu terjemahkan `events`
    /// `ControllerLease` menjadi masukan router dan event aktor.
    fn handle_out(&mut self, peer: DeviceId, out: Out, now: Instant, q: &mut VecDeque<RouterIn>) {
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        if out
            .msgs()
            .any(|m| matches!(m, Message::LeaseRequest { .. }))
        {
            p.cur = p.want.take();
        }
        let gen = p.gen;
        let shared = self.shared && p.shared;
        let mut overflow = false;
        for o in &out.send {
            let r = match o {
                Outbound::Frame(f) => p.mux.send_frame(*f),
                Outbound::Msg(m) => p.mux.send_msg(m.clone()),
            };
            overflow |= matches!(r, Err(SendError::Overflow | SendError::Backpressure));
        }
        let belief = &mut self.belief;
        let mut outcome = |ev: &EvTx, cur: (u64, LeasePurpose), o: LeaseOutcome| {
            // Router still needs stray grants to return the lease, but an old
            // denial or timeout must not evict a new selection of this peer.
            if matches!(cur.1, LeasePurpose::Broadcast { .. })
                && !self.router.broadcast_request(peer, cur.0)
            {
                return;
            }
            Self::report(ev, belief, shared, peer, gen, cur, o, now);
        };
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    if let Some(cur @ (req, _)) = p.cur {
                        lat(&self.latency, Some(id), LatencyEvent::Granted, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Granted,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Granted);
                    }
                }
                LE::Ended { id, why } => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Ended(why),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Ended(why));
                    }
                    self.members.remove(&peer);
                }
                LE::Denied { why } => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(why),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Denied(why));
                    }
                }
                LE::Expired(_) => {
                    if let Some(cur @ (req, _)) = p.cur.take() {
                        lat(&self.latency, None, LatencyEvent::Expired, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Expired);
                    }
                    self.members.remove(&peer);
                }
                LE::CloseConnection => {
                    self.ev.ctl(CtlEvent::LinkFault {
                        peer,
                        gen,
                        fault: LinkFault::Redial,
                    });
                    // Permintaan yang ditahan tidak akan pernah terkirim.
                    if let Some(cur @ (req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Expired);
                    }
                }
                LE::Held => {}
                LE::Busy => {
                    if let Some(cur @ (req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(DenyReason::Busy),
                        });
                        outcome(&self.ev, cur, LeaseOutcome::Denied(DenyReason::Busy));
                    }
                }
                LE::ApplyFailed(_) | LE::ReleaseFailed(_) => {}
            }
        }
        if overflow {
            self.overflow(peer, now, q);
        }
    }

    /// Router meminta mengakhiri lease `req` ke `peer`.
    fn end_lease(&mut self, peer: DeviceId, req: u64, now: Instant) {
        // Anggota Broadcast: router menaruh `Up` terakhir di antreannya tepat sebelum
        // `EndLease`; kirim dulu agar tuts di tujuan dilepas, bukan menunggu masa lease.
        if self.members.get(&peer).is_some_and(|(id, _)| *id == req) {
            let (_, queue) = self
                .members
                .remove(&peer)
                .expect("matching Broadcast member");
            if let Some(id) = self.peers.get(&peer).and_then(|p| p.lease.active_id()) {
                let mux = &self.peers[&peer].mux;
                while let Ok(input) = queue.try_recv() {
                    if mux.send_input(id, input).is_err() {
                        break;
                    }
                }
            }
        }
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        if p.want.is_some_and(|(pending, _)| pending == req) {
            p.want = None;
            p.lease.cancel_queued();
            return;
        }
        let Some(cur) = p.cur.filter(|(r, _)| *r == req) else {
            return;
        };
        let was_active = p.lease.active_id();
        let out = p.lease.end(now);
        p.cur = None;
        if let Some(id) = was_active {
            p.ending = Some((id, cur));
        }
        // `End` (bila ada) hanya upaya terbaik.
        for o in &out.send {
            if let Outbound::Frame(f) = o {
                let _ = p.mux.send_frame(*f);
            }
        }
    }

    /// Antrean tinggi mux penuh (aturan 5): akhiri lease peer itu, laporkan
    /// `Expired` ke router (fokus kembali lokal / anggota Broadcast dikeluarkan).
    fn overflow(&mut self, peer: DeviceId, now: Instant, q: &mut VecDeque<RouterIn>) {
        self.members.remove(&peer);
        let Some(p) = self.peers.get_mut(&peer) else {
            return;
        };
        let out = p.lease.end(now);
        for o in &out.send {
            if let Outbound::Frame(f) = o {
                let _ = p.mux.send_frame(*f);
            }
        }
        p.ending = None;
        let gen = p.gen;
        let shared = self.shared && p.shared;
        if let Some(cur @ (req, _)) = p.cur.take().or_else(|| p.want.take()) {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Expired,
            });
            let expired = LeaseOutcome::Expired;
            Self::report(
                &self.ev,
                &mut self.belief,
                shared,
                peer,
                gen,
                cur,
                expired,
                now,
            );
        }
        self.ev.ctl(CtlEvent::LinkFault {
            peer,
            gen,
            fault: LinkFault::Overflow,
        });
    }

    fn send_input(
        &mut self,
        peer: DeviceId,
        input: Input,
        entry: bool,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        let Some(p) = self.peers.get(&peer) else {
            return;
        };
        // Lease sudah mati (router akan segera diberi tahu): jangan kirim.
        let Some(id) = p.lease.active_id() else {
            return;
        };
        #[cfg(feature = "dev-hooks")]
        if let Some(log) = &self.latency {
            let n = if entry { 0 } else { self.routing_capture };
            let trace = crate::link::InputTrace {
                log: log.clone(),
                first: n,
                last: n,
                count: u64::from(n != 0),
            };
            if matches!(
                p.mux.send_traced_input(id, input, entry, trace),
                Err(SendError::Overflow | SendError::Backpressure)
            ) {
                self.overflow(peer, now, q);
            }
            return;
        }
        let result = if entry {
            p.mux.send_entry_input(id, input)
        } else {
            p.mux.send_input(id, input)
        };
        match result {
            Err(SendError::Overflow | SendError::Backpressure) => self.overflow(peer, now, q),
            Ok(()) | Err(SendError::Closed) => {}
        }
    }

    /// Kuras antrean anggota Broadcast (aturan 6): anggota lambat dikeluarkan
    /// tanpa menahan yang lain.
    fn drain_members(&mut self, now: Instant, q: &mut VecDeque<RouterIn>) {
        if self.members.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        let mut slow = Vec::new();
        for (peer, (_, queue)) in &self.members {
            let Some(p) = self.peers.get(peer) else {
                gone.push(*peer);
                continue;
            };
            loop {
                match queue.try_recv() {
                    Ok(input) => {
                        let Some(id) = p.lease.active_id() else {
                            continue;
                        };
                        match p.mux.send_input(id, input) {
                            Ok(()) => {}
                            Err(SendError::Closed) => break,
                            Err(_) => {
                                slow.push(*peer);
                                break;
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        gone.push(*peer);
                        break;
                    }
                }
            }
        }
        for peer in gone {
            self.members.remove(&peer);
        }
        for peer in slow {
            self.overflow(peer, now, q);
        }
    }

    fn on_lease(
        &mut self,
        peer: DeviceId,
        gen: u64,
        item: LeaseItem,
        now: Instant,
        q: &mut VecDeque<RouterIn>,
    ) {
        if let LeaseItem::Msg(Message::Holder { holder, epoch }) = item {
            // Keyakinan pemegang dari peer bersama pada sesi yang masih berlaku.
            if self.is_shared(peer) && self.peers[&peer].gen == gen {
                let acts = self
                    .belief
                    .on_holder_msg(peer, Belief { epoch, holder }, now);
                self.act(acts, q);
            }
            return;
        }
        let shared = self.is_shared(peer);
        let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) else {
            return;
        };
        if let LeaseItem::Msg(Message::LeaseEnded { id, why }) = &item {
            if let Some((eid, cur @ (req, _))) = p.ending {
                if eid == *id {
                    // Pengakuan atas `End` kita: `ControllerLease` mengabaikannya
                    // (sudah Idle), router (A -> B) justru menunggunya.
                    p.ending = None;
                    lat(&self.latency, Some(eid), LatencyEvent::Ended, req);
                    q.push_back(RouterIn::Lease {
                        peer,
                        req,
                        event: RLease::Ended(*why),
                    });
                    let ended = LeaseOutcome::Ended(*why);
                    if matches!(cur.1, LeasePurpose::Broadcast { .. })
                        && !self.router.broadcast_request(peer, req)
                    {
                        // The actor must retire the old lease by request ID.
                        // It must not report an eviction in a newer Broadcast.
                        self.ev.ctl(CtlEvent::LeaseOutcome {
                            peer,
                            gen,
                            req,
                            outcome: ended,
                            quiet: true,
                        });
                    } else {
                        Self::report(
                            &self.ev,
                            &mut self.belief,
                            shared,
                            peer,
                            gen,
                            cur,
                            ended,
                            now,
                        );
                    }
                }
            }
        }
        let out = match item {
            LeaseItem::Frame(f) => p.lease.on_frame(f, now),
            LeaseItem::Msg(m) => p.lease.on_message(&m, now),
        };
        self.handle_out(peer, out, now, q);
    }

    fn refresh_controlling(&mut self) {
        let any = self
            .peers
            .values()
            .any(|p| p.lease.is_pending() || p.lease.is_active() || p.want.is_some());
        // H5 (K30-41): router yang masih menahan `Suppress` dianggap mengendalikan.
        let flag = controlling_flag(&self.router.focus(), any)
            || self.recovery.is_some()
            || self.router.capture_mode() == CaptureMode::Suppress;
        self.controlling.store(flag, Ordering::Release);
    }

    /// `Shutdown`: kembali lokal, akhiri semua lease, hentikan sumber.
    fn shutdown(&mut self, now: Instant) {
        let mut q = VecDeque::new();
        q.push_back(RouterIn::Captured(Captured::Chord(
            ChordAction::ReturnLocal,
        )));
        self.settle(&mut q, now);
        for p in self.peers.values_mut() {
            let out = p.lease.end(now);
            for o in &out.send {
                if let Outbound::Frame(f) = o {
                    let _ = p.mux.send_frame(*f);
                }
            }
        }
        self.members.clear();
        self.want_source = false;
        self.stop_bridge();
        if let Some(cap) = self.capture.take() {
            cap.stop();
        }
        for worker in self.source_workers.drain(..) {
            let _ = worker.join();
        }
        self.controlling.store(false, Ordering::Release);
    }
}

fn ctl_main(mut c: Ctl, rx: Receiver<CtlIn>) {
    loop {
        let now = Instant::now();
        let got = match c.next_deadline() {
            Some(d) => {
                let wait = d.saturating_duration_since(now);
                // Tenggat yang tak tersingkirkan `tick` tidak boleh memutar CPU.
                rx.recv_timeout(wait.max(Duration::from_millis(1)))
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(m) => {
                if !c.on_in(m, Instant::now()) {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                c.shutdown(Instant::now());
                return;
            }
        }
        c.tick(Instant::now());
    }
}

// ------------------------------------------------------------------ thread tujuan

/// Lease satu pengikut pointer bersama (aturan 10).
struct Slot {
    gen: u64,
    lease: TargetLease,
    purpose: LeasePurpose,
    /// Kontrol yang kini ditahan lease ini (bendera `held` umpan `Injected`).
    // ponytail: dua pengikut yang menahan tuts yang sama berbagi satu set `held`
    // di sink (Up pertama melepasnya). Naik kelas: hitung acuan per kontrol.
    held: BTreeSet<crate::lease::Control>,
}

/// Keadaan thread tujuan: `TargetLease` + `InputSink`. Murni terhadap waktu
/// seperti [`Ctl`].
pub(crate) struct Tgt {
    fence: Option<u64>,
    sink: Box<dyn InputSink>,
    /// Lease klasik tunggal (aturan lama tak berubah).
    lease: TargetLease,
    /// Lease bersama: satu per pengikut, serentak, waktu lease per slot. Slot
    /// dibuang begitu lease-nya berakhir dan semua tutsnya terlepas.
    shared: BTreeMap<DeviceId, Slot>,
    /// Kanal thread pengendali untuk umpan `Injected` (tidak pernah ditunggu).
    ctl: Sender<CtlIn>,
    lease_timing: LeaseTiming,
    monitors: Vec<MonitorInfo>,
    peers: BTreeMap<DeviceId, (u64, MuxHandle)>,
    /// Pemilik lease aktif (atau yang terakhir berakhir, untuk `LeaseEnded` tertunda).
    owner: Option<(DeviceId, u64)>,
    /// Tujuan permintaan terakhir; dipakai saat `Granted`.
    purpose: Option<LeasePurpose>,
    /// Monitor Broadcast terpilih dari lease aktif (aturan 9).
    chosen: Option<u16>,
    ev: EvTx,
    latency: Option<Arc<LatencyLog>>,
    timings: Timings,
    /// `seq` frame input terakhir (hanya untuk log latensi).
    seq: u64,
    next_retry: Option<Instant>,
    release_failed: bool,
}

impl Tgt {
    pub(crate) fn new(
        sink: Box<dyn InputSink>,
        monitors: Vec<MonitorInfo>,
        ev: EvTx,
        latency: Option<Arc<LatencyLog>>,
        timings: Timings,
        ctl: Sender<CtlIn>,
    ) -> Tgt {
        Tgt {
            fence: None,
            sink,
            shared: BTreeMap::new(),
            ctl,
            lease: TargetLease::new(LEASE_FAST_DEFAULT).expect("LEASE_FAST_DEFAULT sah"),
            lease_timing: LEASE_FAST_DEFAULT,
            monitors,
            peers: BTreeMap::new(),
            owner: None,
            purpose: None,
            chosen: None,
            ev,
            latency,
            timings,
            seq: 0,
            next_retry: None,
            release_failed: false,
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        [self.lease.next_deadline(), self.next_retry]
            .into_iter()
            .flatten()
            .chain(self.shared.values().filter_map(|s| s.lease.next_deadline()))
            .min()
    }

    fn emit(&self, e: TargetEvent) {
        self.ev.ctl(CtlEvent::Target(e));
    }

    /// Jalankan `f` dengan `apply` = penggantian 0xFFFF lalu `InputSink::dispatch`.
    fn with_apply<R>(
        &mut self,
        f: impl FnOnce(&mut TargetLease, &mut dyn FnMut(Input) -> io::Result<()>) -> R,
    ) -> R {
        let chosen = self.chosen;
        let count = self.monitors.len();
        let id = self.lease.active_id();
        let seq = self.seq;
        let Tgt {
            sink,
            lease,
            latency,
            ..
        } = self;
        let mut apply = |input: Input| -> io::Result<()> {
            let input = resolve_broadcast_input(input, chosen, count)?;
            let r = sink.dispatch(input);
            if r.is_ok() {
                lat(latency, id, LatencyEvent::Dispatched, seq);
            }
            r
        };
        f(lease, &mut apply)
    }

    /// Kirim `out.send` ke `dest` (bila sesinya masih generasi itu) lalu terjemahkan
    /// `events` menjadi event aktor.
    fn deliver(&mut self, out: Out, dest: Option<(DeviceId, u64)>) {
        if let Some((peer, gen)) = dest {
            if let Some((g, mux)) = self.peers.get(&peer) {
                if *g == gen {
                    for o in &out.send {
                        // Kegagalan kirim = sesi sudah mati; tujuan tak bergantung padanya.
                        let _ = match o {
                            Outbound::Frame(f) => mux.send_frame(*f),
                            Outbound::Msg(m) => mux.send_msg(m.clone()),
                        };
                    }
                }
            }
        }
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    if let Some((peer, gen)) = dest {
                        let purpose = self.purpose.unwrap_or(LeasePurpose::Focus);
                        self.owner = Some((peer, gen));
                        self.chosen = match purpose {
                            LeasePurpose::Broadcast { monitor } => Some(monitor),
                            LeasePurpose::Focus | LeasePurpose::Follow => None,
                        };
                        lat(&self.latency, Some(id), LatencyEvent::Granted, gen);
                        self.emit(TargetEvent::LeaseStarted {
                            peer,
                            gen,
                            purpose,
                            shared: false,
                        });
                    }
                }
                LE::Ended { id, why } => {
                    if let Some((peer, gen)) = self.owner {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, gen);
                        self.emit(TargetEvent::LeaseEnded {
                            peer,
                            gen,
                            why,
                            shared: false,
                        });
                    }
                    self.chosen = None;
                }
                LE::ApplyFailed(kind) => self.emit(TargetEvent::ApplyFailed(kind)),
                LE::ReleaseFailed(kind) => self.report_release_failed(kind),
                _ => {}
            }
        }
    }

    /// Seperti `with_apply` untuk lease bersama `peer` (`None` bila tak ada
    /// slot): mencatat kontrol tertahan dan, setelah gerakan pointer, menyuapkan
    /// posisi ke thread pengendali (`CtlIn::Injected`).
    fn with_slot<R>(
        &mut self,
        peer: DeviceId,
        f: impl FnOnce(&mut TargetLease, &mut dyn FnMut(Input) -> io::Result<()>) -> R,
    ) -> Option<R> {
        let count = self.monitors.len();
        let Tgt { sink, shared, .. } = self;
        let Slot { lease, held, .. } = shared.get_mut(&peer)?;
        let mut moved = None;
        let mut apply = |input: Input| -> io::Result<()> {
            // Lease bersama tidak pernah Broadcast: 0xFFFF tidak sah di sini.
            let input = resolve_broadcast_input(input, None, count)?;
            sink.dispatch(input)?;
            match input {
                Input::Down(c) => drop(held.insert(c)),
                Input::Up(c) => drop(held.remove(&c)),
                Input::Motion { dx, dy } => moved = Some((dx, dy)),
                Input::MoveTo { .. } => moved = Some((0, 0)),
                Input::Scroll { .. } => {}
            }
            Ok(())
        };
        let r = f(lease, &mut apply);
        if let Some((dx, dy)) = moved {
            let _ = self.ctl.send(CtlIn::Injected {
                pos: self.sink.pointer(),
                dx,
                dy,
                held: self.shared.values().any(|s| !s.held.is_empty()),
            });
        }
        Some(r)
    }

    /// `deliver` untuk slot `peer`: kirim ke sesi pemilik slot, terjemahkan
    /// `events` (dengan `shared: true`), lalu buang slot yang sudah tuntas.
    fn deliver_shared(&mut self, peer: DeviceId, out: Out) {
        let Some(slot) = self.shared.get(&peer) else {
            return;
        };
        let (gen, purpose) = (slot.gen, slot.purpose);
        if let Some((_, mux)) = self.peers.get(&peer).filter(|(g, _)| *g == gen) {
            for o in &out.send {
                let _ = match o {
                    Outbound::Frame(f) => mux.send_frame(*f),
                    Outbound::Msg(m) => mux.send_msg(m.clone()),
                };
            }
        }
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    lat(&self.latency, Some(id), LatencyEvent::Granted, gen);
                    self.emit(TargetEvent::LeaseStarted {
                        peer,
                        gen,
                        purpose,
                        shared: true,
                    });
                }
                LE::Ended { id, why } => {
                    lat(&self.latency, Some(id), LatencyEvent::Ended, gen);
                    self.emit(TargetEvent::LeaseEnded {
                        peer,
                        gen,
                        why,
                        shared: true,
                    });
                    // Tautan senyap: bagi pengikut itu pemegangnya hilang keras;
                    // pemegang mengumumkan diri lagi supaya ia ikut begitu pulih.
                    if why == EndReason::Expired {
                        let _ = self.ctl.send(CtlIn::FollowerExpired);
                    }
                }
                LE::ApplyFailed(kind) => self.emit(TargetEvent::ApplyFailed(kind)),
                LE::ReleaseFailed(kind) => self.report_release_failed(kind),
                _ => {}
            }
        }
        if self
            .shared
            .get(&peer)
            .is_some_and(|s| s.lease.active_conn().is_none() && !s.lease.has_pending_releases())
        {
            self.shared.remove(&peer);
        }
    }

    fn slot_op(
        &mut self,
        peer: DeviceId,
        f: impl FnOnce(&mut TargetLease, &mut dyn FnMut(Input) -> io::Result<()>) -> Out,
    ) {
        if let Some(out) = self.with_slot(peer, f) {
            self.deliver_shared(peer, out);
        }
    }

    /// Akhiri semua lease bersama; tuts yang ditahannya dilepas seperti lease klasik.
    fn end_shared(&mut self, why: EndReason) {
        let peers: Vec<DeviceId> = self.shared.keys().copied().collect();
        for peer in peers {
            self.slot_op(peer, |l, a| l.end(why, a));
        }
    }

    /// Sink menyimpan sisa yang harus disapu (`finish_cleanup`). Sink nyata
    /// melaporkan `cleanup_pending` selama ada kontrol tertahan, dan kontrol
    /// yang ditahan lease AKTIF (klasik maupun bersama) bukan sisa: tanpa
    /// syarat menganggur, tiap tuts/tombol dilepas paksa `RELEASE_RETRY`
    /// setelah ditekan.
    fn sink_stale(&self) -> bool {
        self.lease.active_conn().is_none()
            && self
                .shared
                .values()
                .all(|s| s.lease.active_conn().is_none())
            && self.sink.cleanup_pending()
    }

    fn deny(&self, peer: DeviceId, why: DenyReason) {
        if let Some((_, mux)) = self.peers.get(&peer) {
            let _ = mux.send_msg(Message::LeaseDenied { why });
        }
    }

    fn report_release_failed(&mut self, kind: io::ErrorKind) {
        if !self.release_failed {
            self.release_failed = true;
            self.emit(TargetEvent::ReleaseFailed(kind));
        }
    }

    pub(crate) fn on_in(&mut self, m: TgtIn, now: Instant) -> bool {
        match m {
            TgtIn::Cmd(TgtCmd::Shutdown) => {
                self.shutdown();
                return false;
            }
            TgtIn::Cmd(c) => self.on_cmd(c, now),
            TgtIn::Lease { peer, gen, item } => self.on_lease(peer, gen, item, now),
        }
        self.reschedule(now);
        true
    }

    fn end_active(&mut self, why: EndReason) {
        let out = self.with_apply(|l, a| l.end(why, a));
        let owner = self.owner;
        self.deliver(out, owner);
    }

    fn on_cmd(&mut self, cmd: TgtCmd, now: Instant) {
        match cmd {
            TgtCmd::Fence { epoch, until, ack } => {
                let idle = now < until
                    && self.fence.is_none()
                    && self.lease.active_conn().is_none()
                    && !self.lease.has_pending_releases()
                    && self.shared.is_empty()
                    && !self.sink.cleanup_pending();
                if idle {
                    self.fence = Some(epoch);
                }
                let _ = ack.send((epoch, idle));
            }
            TgtCmd::Unfence(epoch) => {
                if self.fence == Some(epoch) {
                    self.fence = None;
                }
            }
            TgtCmd::PeerUp { peer, gen, mux } => {
                if let Some(old_gen) = self.peers.get(&peer).map(|(g, _)| *g) {
                    if old_gen != gen && self.owner.is_some_and(|(p, g)| p == peer && g == old_gen)
                    {
                        let out = self.with_apply(|l, a| l.end_conn(old_gen, EndReason::Error, a));
                        let owner = self.owner;
                        self.deliver(out, owner);
                    }
                    if old_gen != gen {
                        self.slot_op(peer, |l, a| l.end_conn(old_gen, EndReason::Error, a));
                    }
                }
                self.peers.insert(peer, (gen, mux));
            }
            TgtCmd::PeerDown { peer, gen } => {
                self.slot_op(peer, |l, a| l.end_conn(gen, EndReason::Error, a));
                if self.owner.is_some_and(|(p, _)| p == peer) {
                    // Tuts yang ditahan sesi itu dilepas secara fisik (aturan 5);
                    // `LeaseEnded` tak terkirim karena sesinya sudah mati.
                    let out = self.with_apply(|l, a| l.end_conn(gen, EndReason::Error, a));
                    let owner = self.owner;
                    self.deliver(out, owner);
                }
                if self.peers.get(&peer).is_some_and(|(g, _)| *g == gen) {
                    self.peers.remove(&peer);
                }
            }
            TgtCmd::Grant {
                peer,
                gen,
                purpose,
                shared,
            } => {
                if self.fence.is_some() {
                    if self.peers.get(&peer).is_some_and(|(g, _)| *g == gen) {
                        self.deny(peer, DenyReason::Busy);
                    }
                } else if shared {
                    self.grant_shared(peer, gen, purpose, now);
                } else {
                    self.grant(peer, gen, purpose, now);
                }
            }
            TgtCmd::End { why } => {
                self.end_active(why);
                if why != EndReason::Takeover {
                    self.end_shared(why);
                }
            }
            TgtCmd::EndShared { ack } => {
                // Host yang masih dikendalikan lease klasik tidak boleh menahan
                // inputnya (suntikan klasik akan jatuh di layar yang kursornya
                // tersembunyi): tolak tanpa mengusik pengikut; pemanggil gagal
                // diam-diam dan mencoba lagi.
                let classic = self.lease.active_conn().is_some();
                if !classic {
                    self.end_shared(EndReason::Released);
                }
                // Slot yang tersisa = pelepasan tuts tertunda: belum tuntas.
                let _ = ack.send(!classic && self.shared.is_empty());
            }
            TgtCmd::EndPeer { peer, why } => {
                if self.lease.active_conn().is_some() && self.owner.is_some_and(|(p, _)| p == peer)
                {
                    self.end_active(why);
                }
                self.slot_op(peer, |l, a| l.end(why, a));
            }
            TgtCmd::EndSlot { peer, why } => self.slot_op(peer, |l, a| l.end(why, a)),
            TgtCmd::MonitorsChanged(monitors) => {
                // Indeks `MoveTo.monitor` lawan menjadi basi hanya bila daftar id
                // berurutan berubah; perubahan geometri murni mempertahankan lease.
                if !self
                    .monitors
                    .iter()
                    .map(|m| &m.id)
                    .eq(monitors.iter().map(|m| &m.id))
                {
                    self.end_active(EndReason::MonitorsChanged);
                    self.end_shared(EndReason::MonitorsChanged);
                }
                self.sink.set_monitors(&monitors);
                self.monitors = monitors;
            }
            TgtCmd::Shutdown => {}
        }
    }

    /// Waktu lease sesi `gen` peer.
    fn timing_of(&self, peer: DeviceId, gen: u64) -> LeaseTiming {
        lock(&self.timings)
            .get(&peer)
            .filter(|(g, _)| *g == gen)
            .map(|(_, t)| *t)
            // Tak diketahui: masa terpanjang yang sah (pelepasan tetap <= 1,5 s).
            .unwrap_or(LEASE_SLOW_DEFAULT)
    }

    /// Samakan `TargetLease` dengan waktu lease sesi peer (hanya bila menganggur).
    fn sync_timing(&mut self, peer: DeviceId, gen: u64) {
        let wanted = self.timing_of(peer, gen);
        if wanted != self.lease_timing
            && self.lease.active_conn().is_none()
            && !self.lease.has_pending_releases()
        {
            if let Some(l) = TargetLease::new(wanted) {
                self.lease = l;
                self.lease_timing = wanted;
            }
        }
    }

    fn grant(&mut self, peer: DeviceId, gen: u64, purpose: LeasePurpose, now: Instant) {
        if self.peers.get(&peer).map(|(g, _)| *g) != Some(gen) {
            return;
        }
        // `request` tidak punya `apply`: bereskan kedaluwarsa dan pelepasan dulu.
        let out = self.with_apply(|l, a| l.tick(now, a));
        let owner = self.owner;
        self.deliver(out, owner);
        self.retry();
        if self.sink_stale() {
            self.deny(peer, DenyReason::Busy);
            return;
        }
        if let LeasePurpose::Broadcast { monitor } = purpose {
            if usize::from(monitor) >= self.monitors.len() {
                self.deny(peer, DenyReason::Unsupported);
                return;
            }
        }
        self.sync_timing(peer, gen);
        self.purpose = Some(purpose);
        let out = self.lease.request(gen, now);
        self.deliver(out, Some((peer, gen)));
    }

    /// `Grant` lease bersama: slot baru per pengikut dengan waktu lease sesinya.
    /// Slot lama yang belum tuntas (masih aktif atau tutsnya belum terlepas) ->
    /// `Busy`. Tiap permintaan dijawab tepat satu kali (grant atau tolak).
    fn grant_shared(&mut self, peer: DeviceId, gen: u64, purpose: LeasePurpose, now: Instant) {
        if self.peers.get(&peer).map(|(g, _)| *g) != Some(gen) {
            return;
        }
        // Seperti `grant`: bereskan kedaluwarsa dan pelepasan tertunda dulu.
        self.slot_op(peer, |l, a| l.tick(now, a));
        self.retry();
        let timing = self.timing_of(peer, gen);
        let stale = self.sink_stale();
        let slot = match self.shared.entry(peer) {
            Entry::Vacant(e) if !stale => TargetLease::new(timing).map(|lease| {
                e.insert(Slot {
                    gen,
                    lease,
                    purpose,
                    held: BTreeSet::new(),
                })
            }),
            _ => None,
        };
        let Some(slot) = slot else {
            self.deny(peer, DenyReason::Busy);
            return;
        };
        let out = slot.lease.request(gen, now);
        self.deliver_shared(peer, out);
    }

    fn on_lease(&mut self, peer: DeviceId, gen: u64, item: LeaseItem, now: Instant) {
        // Aturan 1: hanya frame dari koneksi pemilik lease aktif.
        let LeaseItem::Frame(frame) = item else {
            return;
        };
        #[cfg(feature = "dev-hooks")]
        let log = self.latency.clone();
        let on_frame = |lease: &mut TargetLease, apply: &mut dyn FnMut(Input) -> io::Result<()>| {
            #[cfg(feature = "dev-hooks")]
            let trace = match frame {
                Frame::Input { id, seq, event }
                    if lease.active_id() == Some(id)
                        && lease.next_deadline().is_some_and(|d| now < d) =>
                {
                    Some((id, seq, event))
                }
                _ => None,
            };
            lease.on_frame(frame, now, |input| {
                apply(input)?;
                #[cfg(feature = "dev-hooks")]
                if let (Some(log), Some((id, seq, event))) = (&log, trace) {
                    if input == event {
                        log.record_v2(
                            Some(id),
                            if matches!(input, Input::MoveTo { .. }) {
                                "dispatch_entry"
                            } else {
                                "dispatch"
                            },
                            seq,
                            (0, 0, 0),
                            Duration::ZERO,
                        );
                    }
                }
                Ok(())
            })
        };
        // Lease bersama peer ini; frame ber-id lain diabaikan mesinnya sendiri,
        // jadi frame yang sama aman diteruskan juga ke lease klasik di bawah.
        if self.shared.get(&peer).is_some_and(|s| s.gen == gen) {
            self.slot_op(peer, on_frame);
        }
        if self.lease.active_conn() != Some(gen) || self.owner != Some((peer, gen)) {
            return;
        }
        if let Frame::Input { seq, .. } = frame {
            self.seq = seq;
        }
        let out = self.with_apply(on_frame);
        let owner = self.owner;
        self.deliver(out, owner);
    }

    pub(crate) fn tick(&mut self, now: Instant) {
        if self.lease.next_deadline().is_some_and(|d| now >= d) {
            let out = self.with_apply(|l, a| l.tick(now, a));
            let owner = self.owner;
            self.deliver(out, owner);
        }
        let due: Vec<DeviceId> = self
            .shared
            .iter()
            .filter(|(_, s)| s.lease.next_deadline().is_some_and(|d| now >= d))
            .map(|(peer, _)| *peer)
            .collect();
        for peer in due {
            self.slot_op(peer, |l, a| l.tick(now, a));
        }
        if self.next_retry.is_some_and(|t| now >= t) {
            self.retry();
        }
        self.reschedule(now);
    }

    /// Ulangi pelepasan tuts dan pembersihan sink yang tertunda.
    fn retry(&mut self) {
        if self.lease.has_pending_releases() {
            match self.with_apply(|l, a| l.retry_releases(a)) {
                Ok(out) => {
                    let owner = self.owner;
                    self.deliver(out, owner);
                }
                Err(e) => self.report_release_failed(e.kind()),
            }
        }
        let pending: Vec<DeviceId> = self
            .shared
            .iter()
            .filter(|(_, s)| s.lease.has_pending_releases())
            .map(|(peer, _)| *peer)
            .collect();
        for peer in pending {
            match self.with_slot(peer, |l, a| l.retry_releases(a)) {
                Some(Ok(out)) => self.deliver_shared(peer, out),
                Some(Err(e)) => self.report_release_failed(e.kind()),
                None => {}
            }
        }
        if self.sink_stale() {
            if let Err(e) = self.sink.finish_cleanup() {
                self.report_release_failed(e.kind());
            }
        }
        self.next_retry = None;
    }

    fn reschedule(&mut self, now: Instant) {
        let pending = self.lease.has_pending_releases()
            || self.sink_stale()
            || self.shared.values().any(|s| s.lease.has_pending_releases());
        if pending {
            self.next_retry.get_or_insert(now + RELEASE_RETRY);
        } else {
            self.next_retry = None;
            self.release_failed = false;
        }
    }

    fn shutdown(&mut self) {
        self.end_active(EndReason::Error);
        self.end_shared(EndReason::Error);
        self.retry();
    }
}

fn tgt_main(mut t: Tgt, rx: Receiver<TgtIn>) {
    loop {
        let now = Instant::now();
        let got = match t.next_deadline() {
            Some(d) => {
                let wait = d.saturating_duration_since(now);
                rx.recv_timeout(wait.max(Duration::from_millis(1)))
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(m) => {
                if !t.on_in(m, Instant::now()) {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                t.shutdown();
                return;
            }
        }
        t.tick(Instant::now());
    }
}

// ------------------------------------------------------------------ fungsi murni (sudah diisi)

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
/// (dua yang terakhir dilewati untuk `shared`).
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
    if ctx.shared {
        return Ok(());
    }
    if ctx.takeover_pause {
        return Err(DenyReason::TakenOver);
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
mod tests {
    use super::*;

    fn ok_ctx() -> GrantCtx {
        GrantCtx {
            session_ready: true,
            allow_control: true,
            allow_broadcast: false,
            purpose: LeasePurpose::Focus,
            sink_usable: true,
            local_monitor_count: 2,
            locked: false,
            takeover_pause: false,
            controlling_others: false,
            shared: false,
        }
    }

    #[test]
    fn grant_policy_order_and_reasons() {
        assert_eq!(grant_policy(&ok_ctx()), Ok(()));
        let mut c = ok_ctx();
        c.allow_control = false;
        assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
        c = ok_ctx();
        c.locked = true;
        assert_eq!(grant_policy(&c), Err(DenyReason::Locked));
        c = ok_ctx();
        c.takeover_pause = true;
        assert_eq!(grant_policy(&c), Err(DenyReason::TakenOver));
        c = ok_ctx();
        c.controlling_others = true;
        assert_eq!(grant_policy(&c), Err(DenyReason::Busy));
        c = ok_ctx();
        c.sink_usable = false;
        assert_eq!(grant_policy(&c), Err(DenyReason::Unsupported));
        // `Follow` hanya untuk peer bersama.
        c = ok_ctx();
        c.purpose = LeasePurpose::Follow;
        assert_eq!(grant_policy(&c), Err(DenyReason::Unsupported));
        // Peer bersama: hanya kebijakan statis. "Sedang mengendalikan" dan jeda
        // ambil alih bukan urusan aktor; terkunci dan izin tetap menolak.
        c.shared = true;
        c.controlling_others = true;
        c.takeover_pause = true;
        assert_eq!(grant_policy(&c), Ok(()));
        c.purpose = LeasePurpose::Focus;
        assert_eq!(grant_policy(&c), Ok(()));
        c.locked = true;
        assert_eq!(grant_policy(&c), Err(DenyReason::Locked));
        c.allow_control = false;
        assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
        // Tanpa izin lebih dulu daripada terkunci (alasan pertama yang gagal).
        c = ok_ctx();
        c.allow_control = false;
        c.locked = true;
        assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
    }

    #[test]
    fn broadcast_needs_both_permissions_and_a_valid_monitor() {
        let mut c = ok_ctx();
        c.purpose = LeasePurpose::Broadcast { monitor: 1 };
        assert_eq!(grant_policy(&c), Err(DenyReason::NoPermission));
        c.allow_broadcast = true;
        assert_eq!(grant_policy(&c), Ok(()));
        c.purpose = LeasePurpose::Broadcast { monitor: 2 };
        assert_eq!(grant_policy(&c), Err(DenyReason::Unsupported));
    }

    #[test]
    fn broadcast_wire_monitor_is_replaced_before_dispatch() {
        let wire = Input::MoveTo {
            monitor: BROADCAST_WIRE_MONITOR,
            x: 10,
            y: 20,
        };
        assert_eq!(
            resolve_broadcast_input(wire, Some(1), 2).unwrap(),
            Input::MoveTo {
                monitor: 1,
                x: 10,
                y: 20
            }
        );
        // Monitor terpilih hilang (daftar menyusut) -> galat -> lease berakhir.
        assert!(resolve_broadcast_input(wire, Some(1), 1).is_err());
        // 0xFFFF di lease Focus tidak sah.
        assert!(resolve_broadcast_input(wire, None, 4).is_err());
        // Indeks biasa lolos bila ada; selain MoveTo tidak disentuh.
        let plain = Input::MoveTo {
            monitor: 0,
            x: 1,
            y: 2,
        };
        assert_eq!(resolve_broadcast_input(plain, None, 1).unwrap(), plain);
        assert!(resolve_broadcast_input(plain, None, 0).is_err());
        let motion = Input::Motion { dx: 3, dy: 4 };
        assert_eq!(resolve_broadcast_input(motion, None, 0).unwrap(), motion);
    }

    #[test]
    fn suppress_errors_map_to_force_reasons() {
        assert_eq!(
            force_reason_for_suppress_error(io::ErrorKind::PermissionDenied),
            ForceReason::SecureInput
        );
        assert_eq!(
            force_reason_for_suppress_error(io::ErrorKind::WouldBlock),
            ForceReason::SecureInput
        );
        assert_eq!(
            force_reason_for_suppress_error(io::ErrorKind::Other),
            ForceReason::TapTimeout
        );
    }

    #[test]
    fn controlling_flag_covers_pending_requests() {
        assert!(!controlling_flag(&FocusView::Local, false));
        assert!(controlling_flag(&FocusView::Local, true));
        assert!(controlling_flag(&FocusView::Peer([1; 32]), false));
    }

    // ------------------------------------------------------------ rig serempak
    //
    // `Ctl` dan `Tgt` dijalankan serempak dengan jam manual (tanpa thread
    // pengendali/tujuan); frame lease lewat `Mux` nyata di atas duplex dalam
    // memori. Waktu hanya maju lewat `Rig::advance`.

    use crate::control_session::Frame;
    use crate::engine::Ev;
    use crate::layout::{Availability, Monitor, MonitorId, Rect};
    use crate::layout_doc::hexid;
    use crate::lease::Control as Btn;
    use crate::link::{Inbound, Mux, MuxConfig};
    use crate::ports::SourceCaps;
    use crate::testkit::net::nb_connection_pair;
    use crate::testkit::ws12::{clip, wait_stalled, RawPeer};
    use crate::testkit::{
        DuplexOpts, ManualClock, RecordingSink, ScriptedSource, SinkHandle, SourceHandle,
    };

    const HOST: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];
    const C: DeviceId = [3; 32];
    const KEY: Input = Input::Down(Btn::Key(4));
    const KEY_UP: Input = Input::Up(Btn::Key(4));

    /// `RecordingSink` bersemantik sink NYATA (macOS/Windows): `cleanup_pending`
    /// = masih ada kontrol tertahan, `finish_cleanup` melepas semuanya. Dengan
    /// bendera manual `RecordingSink` saja, sapuan saat lease aktif tak terlihat.
    struct HeldSink {
        inner: RecordingSink,
        held: BTreeSet<Btn>,
    }

    impl HeldSink {
        fn new(inner: RecordingSink) -> HeldSink {
            HeldSink {
                inner,
                held: BTreeSet::new(),
            }
        }
    }

    impl InputSink for HeldSink {
        fn caps(&self) -> SinkCaps {
            self.inner.caps()
        }
        fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
            self.inner.set_monitors(monitors)
        }
        fn dispatch(&mut self, input: Input) -> io::Result<()> {
            self.inner.dispatch(input)?;
            match input {
                Input::Down(c) => drop(self.held.insert(c)),
                Input::Up(c) => drop(self.held.remove(&c)),
                _ => {}
            }
            Ok(())
        }
        fn unsupported_count(&self) -> u64 {
            self.inner.unsupported_count()
        }
        fn cleanup_pending(&self) -> bool {
            !self.held.is_empty() || self.inner.cleanup_pending()
        }
        fn finish_cleanup(&mut self) -> io::Result<()> {
            for c in std::mem::take(&mut self.held) {
                self.inner.dispatch(Input::Up(c))?;
            }
            self.inner.finish_cleanup()
        }
        fn pointer(&self) -> Option<(i32, i32)> {
            self.inner.pointer()
        }
    }

    fn info(id: &str, x: i32, y: i32, w: u32, h: u32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.to_string(),
            x,
            y,
            w,
            h,
            scale_milli: 1000,
            primary,
        }
    }

    fn mon(dev: DeviceId, id: &str, x: i64, y: i64, w: i64, h: i64) -> Monitor {
        Monitor {
            id: MonitorId {
                device: hexid::encode(&dev),
                monitor: id.to_string(),
            },
            rect: Some(Rect {
                x,
                y,
                width: w,
                height: h,
            }),
            availability: Availability::Online,
        }
    }

    /// HOST | B | C berjejer.
    fn layout_cmd() -> CtlCmd {
        let geometry = Geometry::new(vec![
            mon(HOST, "a0", 0, 0, 1920, 1080),
            mon(B, "b0", 1920, 0, 1920, 1080),
            mon(C, "c0", 3840, 0, 1280, 720),
        ])
        .unwrap();
        let mut peers = BTreeMap::new();
        peers.insert(B, vec![info("b0", 0, 0, 1920, 1080, true)]);
        peers.insert(C, vec![info("c0", 0, 0, 1280, 720, true)]);
        CtlCmd::LayoutApplied {
            geometry,
            local_monitors: vec![info("a0", 100, 50, 1920, 1080, true)],
            peer_monitors: peers,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    struct Node {
        id: DeviceId,
        gen: u64,
        cmux: MuxHandle,
        crx: Receiver<Inbound>,
        tgt: Tgt,
        trx: Receiver<Inbound>,
        tev: Receiver<Ev>,
        sink: SinkHandle,
        /// Tujuan berhenti membalas dua arah (koneksi tetap terbuka).
        mute: bool,
        /// Tujuan menahan `LeaseRequest` (jawaban terlambat).
        hold: bool,
        held: Vec<LeasePurpose>,
        events: Vec<TargetEvent>,
        _tmux: MuxHandle,
    }

    struct Rig {
        ctl: Ctl,
        rx: Receiver<CtlIn>,
        cev: Receiver<Ev>,
        clock: ManualClock,
        src: SourceHandle,
        nodes: Vec<Node>,
        events: Vec<CtlEvent>,
        timings: Timings,
        controlling: Arc<AtomicBool>,
        /// Kanal thread tujuan milik `Ctl` rig ini: tidak pernah dikuras (rig
        /// ini tidak punya `Tgt` sendiri), jadi `EndShared` di sini habis waktu.
        _tgt_rx: Receiver<TgtIn>,
    }

    impl Rig {
        fn new(ids: &[DeviceId]) -> Rig {
            Self::with_caps(
                ids,
                SourceCaps {
                    pointer_observe: true,
                    barriers: false,
                },
            )
        }

        fn with_caps(ids: &[DeviceId], caps: SourceCaps) -> Rig {
            let clock = ManualClock::new();
            let (ev, cev) = EvTx::channel();
            let (me, rx) = mpsc::channel();
            let (source, src) = ScriptedSource::pair(caps, Vec::new());
            let controlling = Arc::new(AtomicBool::new(false));
            let (tgt, _tgt_rx) = mpsc::channel();
            let ctl = Ctl::new(
                HOST,
                ev,
                me,
                tgt,
                controlling.clone(),
                None,
                Box::new(source),
                Chord::default(),
                None,
            );
            let mut rig = Rig {
                ctl,
                rx,
                cev,
                clock,
                src,
                nodes: Vec::new(),
                events: Vec::new(),
                timings: Arc::default(),
                controlling,
                _tgt_rx,
            };
            rig.cmd(CtlCmd::SetController(true));
            rig.pump();
            assert!(
                rig.events
                    .iter()
                    .any(|e| matches!(e, CtlEvent::Source(SourceState::Started(_)))),
                "sumber tidak mulai: {:?}",
                rig.events
            );
            rig.cmd(layout_cmd());
            for (i, id) in ids.iter().enumerate() {
                rig.add_node(*id, i as u64 + 1);
            }
            rig.pump();
            rig
        }

        fn add_node(&mut self, id: DeviceId, gen: u64) {
            let p = nb_connection_pair(DuplexOpts::default()).unwrap();
            let cfg = MuxConfig::for_route(RouteClass::Fast);
            let (cmux, crx) = Mux::spawn(p.client, cfg.clone()).unwrap();
            let (tmux, trx) = Mux::spawn(p.server, cfg).unwrap();
            let (tev_tx, tev) = EvTx::channel();
            let (sink, handle) = RecordingSink::pair();
            lock(&self.timings).insert(HOST, (gen, LEASE_FAST_DEFAULT));
            let mut tgt = Tgt::new(
                Box::new(HeldSink::new(sink)),
                vec![
                    info("t0", 0, 0, 1920, 1080, true),
                    info("t1", 1920, 0, 1920, 1080, false),
                ],
                tev_tx,
                None,
                self.timings.clone(),
                mpsc::channel().0,
            );
            tgt.on_in(
                TgtIn::Cmd(TgtCmd::PeerUp {
                    peer: HOST,
                    gen,
                    mux: tmux.clone(),
                }),
                self.clock.now(),
            );
            self.cmd(CtlCmd::PeerUp(PeerUp {
                peer: id,
                gen,
                mux: cmux.clone(),
                class: RouteClass::Fast,
                timing: LEASE_FAST_DEFAULT,
                pointer_absolute: true,
                swap_ctrl_cmd: false,
                broadcast_approved: true,
                monitors: Vec::new(),
                shared: false,
            }));
            self.nodes.push(Node {
                id,
                gen,
                cmux,
                crx,
                tgt,
                trx,
                tev,
                sink: handle,
                mute: false,
                hold: false,
                held: Vec::new(),
                events: Vec::new(),
                _tmux: tmux,
            });
        }

        fn node(&mut self, id: DeviceId) -> &mut Node {
            self.nodes.iter_mut().find(|n| n.id == id).unwrap()
        }

        fn cmd(&mut self, c: CtlCmd) {
            let now = self.clock.now();
            self.ctl.on_in(CtlIn::Cmd(c), now);
        }

        fn emit(&mut self, input: Input) {
            self.src.emit(Captured::Input {
                input,
                at: Instant::now(),
            });
            self.pump();
        }

        fn focus(&mut self, peer: DeviceId) {
            self.cmd(CtlCmd::Focus(FocusTarget::Peer(peer)));
            self.pump();
        }

        fn advance(&mut self, by: Duration) {
            self.clock.advance(by);
            self.pump();
        }

        /// Probe the controller half of lifecycle admission. This rig has no
        /// local target worker, so the forwarded target ACK cannot arrive.
        fn controller_idle(&mut self) -> bool {
            let (ack, _) = mpsc::channel();
            self.cmd(CtlCmd::Fence {
                epoch: 1,
                until: self.clock.now() + ms(500),
                ack,
            });
            let idle = self.ctl.fence == Some(1);
            self.cmd(CtlCmd::Unfence(1));
            idle
        }

        fn collect(&mut self) {
            while let Ok(e) = self.cev.try_recv() {
                if let Ev::Ctl(c) = e {
                    self.events.push(c);
                }
            }
            for n in &mut self.nodes {
                while let Ok(e) = n.tev.try_recv() {
                    if let Ev::Ctl(CtlEvent::Target(t)) = e {
                        n.events.push(t);
                    }
                }
            }
        }

        /// Alirkan semua frame/pesan sampai senyap (mux nyata, jadi menunggu
        /// KEADAAN: tiga putaran berturut tanpa kemajuan).
        fn pump(&mut self) {
            let mut idle = 0;
            while idle < 3 {
                let now = self.clock.now();
                let mut progress = false;
                self.ctl.tick(now);
                for n in &mut self.nodes {
                    n.tgt.tick(now);
                }
                while let Ok(m) = self.rx.recv_timeout(ms(3)) {
                    self.ctl.on_in(m, now);
                    progress = true;
                }
                for n in &mut self.nodes {
                    while let Ok(inb) = n.crx.recv_timeout(ms(3)) {
                        progress = true;
                        if n.mute {
                            // Tujuan bisu: tidak ada jawaban yang sampai ke pengendali.
                            continue;
                        }
                        let item = match inb {
                            Inbound::Frame(
                                f @ (Frame::Grant { .. }
                                | Frame::Challenge { .. }
                                | Frame::End { .. }),
                            ) => LeaseItem::Frame(f),
                            Inbound::Msg(
                                m @ (Message::LeaseDenied { .. } | Message::LeaseEnded { .. }),
                            ) => LeaseItem::Msg(m),
                            _ => continue,
                        };
                        self.ctl.on_in(
                            CtlIn::Lease {
                                peer: n.id,
                                gen: n.gen,
                                item,
                            },
                            now,
                        );
                    }
                    while let Ok(inb) = n.trx.recv_timeout(ms(3)) {
                        progress = true;
                        if n.mute {
                            continue;
                        }
                        match inb {
                            Inbound::Frame(
                                f @ (Frame::Response { .. }
                                | Frame::Input { .. }
                                | Frame::End { .. }),
                            ) => {
                                n.tgt.on_in(
                                    TgtIn::Lease {
                                        peer: HOST,
                                        gen: n.gen,
                                        item: LeaseItem::Frame(f),
                                    },
                                    now,
                                );
                            }
                            Inbound::Msg(Message::LeaseRequest { purpose }) => {
                                if n.hold {
                                    n.held.push(purpose);
                                } else {
                                    n.tgt.on_in(
                                        TgtIn::Cmd(TgtCmd::Grant {
                                            peer: HOST,
                                            gen: n.gen,
                                            purpose,
                                            shared: false,
                                        }),
                                        now,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.collect();
                idle = if progress { 0 } else { idle + 1 };
            }
        }

        fn release_held(&mut self, id: DeviceId) {
            let now = self.clock.now();
            let n = self.node(id);
            for purpose in std::mem::take(&mut n.held) {
                n.tgt.on_in(
                    TgtIn::Cmd(TgtCmd::Grant {
                        peer: HOST,
                        gen: n.gen,
                        purpose,
                        shared: false,
                    }),
                    now,
                );
            }
            self.pump();
        }

        fn focus_now(&self) -> FocusView {
            self.ctl.router.focus()
        }

        fn focus_events(&self) -> Vec<FocusView> {
            self.events
                .iter()
                .filter_map(|e| match e {
                    CtlEvent::Focus(v) => Some(v.clone()),
                    _ => None,
                })
                .collect()
        }

        fn outcomes(&self, outcome: LeaseOutcome) -> usize {
            self.events
                .iter()
                .filter(|e| matches!(e, CtlEvent::LeaseOutcome { outcome: o, .. } if *o == outcome))
                .count()
        }
    }

    /// Input yang diterima sink tujuan tanpa `MoveTo` penempatan kursor awal router.
    fn got(h: &SinkHandle) -> Vec<Input> {
        h.inputs()
            .into_iter()
            .filter(|i| !matches!(i, Input::MoveTo { .. }))
            .collect()
    }

    fn ended_with(n: &Node, why: EndReason) -> bool {
        n.events
            .iter()
            .any(|e| matches!(e, TargetEvent::LeaseEnded { why: w, .. } if *w == why))
    }

    #[test]
    fn locked_barrier_activation_is_released_without_delayed_handoff() {
        let mut rig = Rig::with_caps(
            &[B],
            SourceCaps {
                pointer_observe: false,
                barriers: true,
            },
        );
        let (rev, edges) = rig.src.barrier_history().pop().unwrap();
        assert!(!edges.is_empty());
        rig.src.set_any_held(true);
        rig.cmd(CtlCmd::SetLocked(true));
        rig.src.arm_activation(rev, 25, 1, 2019, 500);
        assert_eq!(rig.src.fire(rev), 1);
        rig.pump();
        assert!(rig.src.releases().contains(&(Some(25), None)));
        assert_eq!(rig.src.current_activation(), None);
        rig.cmd(CtlCmd::SetLocked(false));
        rig.src.set_any_held(false);
        rig.emit(KEY_UP);
        assert!(rig.controller_idle());
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig.node(B).events.is_empty());
    }

    #[test]
    fn stale_broadcast_end_cannot_evict_same_peer_in_new_attempt() {
        let mut rig = Rig::new(&[B]);
        let start = || CtlCmd::BroadcastStart {
            members: vec![(B, 0)],
            mode: Mode::Both,
        };
        rig.cmd(start());
        rig.pump();
        rig.cmd(CtlCmd::BroadcastStop);
        let old @ (id, (req, _)) = rig.ctl.peers[&B].ending.unwrap();
        rig.pump();
        rig.cmd(start());
        rig.pump();
        let gen = rig.ctl.peers[&B].gen;
        assert_ne!(rig.ctl.peers[&B].cur.unwrap().0, req);
        // Simulate a delayed end on the same transport generation.
        rig.ctl.peers.get_mut(&B).unwrap().ending = Some(old);
        rig.events.clear();
        rig.ctl.on_in(
            CtlIn::Lease {
                peer: B,
                gen,
                item: LeaseItem::Msg(Message::LeaseEnded {
                    id,
                    why: EndReason::Locked,
                }),
            },
            rig.clock.now(),
        );
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![B] });
        assert!(rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::LeaseOutcome {
            peer: B, req: ended, outcome: LeaseOutcome::Ended(EndReason::Locked), quiet: true, ..
        } if *ended == req)));
    }

    #[test]
    fn release_recovery_blocks_routing_and_lifecycle_until_adapter_ack() {
        let mut rig = Rig::new(&[B, C]);
        rig.focus(B);
        rig.src.reject_release(true);
        rig.cmd(CtlCmd::ReturnLocal);
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Suppress));
        assert!(rig.controlling.load(Ordering::Acquire));
        assert!(!rig.controller_idle());
        assert!(rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Source(SourceState::Recovering))));

        rig.focus(C);
        rig.cmd(CtlCmd::BroadcastStart {
            members: vec![(C, 0)],
            mode: Mode::Both,
        });
        rig.emit(KEY);
        rig.emit(KEY_UP);
        assert!(rig.node(C).events.is_empty());
        assert_eq!(rig.focus_now(), FocusView::Local);

        rig.src.reject_release(false);
        rig.advance(RELEASE_RETRY);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert_eq!(rig.src.start_count(), 1);
        assert!(rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Source(SourceState::Recovered))));
        assert!(!rig.controlling.load(Ordering::Acquire));
        assert!(rig.controller_idle());
        rig.focus(C);
        assert_eq!(rig.focus_now(), FocusView::Peer(C));
        assert!(
            got(&rig.node(C).sink).is_empty(),
            "input during recovery must be discarded"
        );
        rig.cmd(CtlCmd::ReturnLocal);
        rig.pump();
        assert!(rig.controller_idle());
    }

    #[test]
    fn persistent_release_failure_restarts_capture_once_and_confirms_observe() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.src.reject_release(true);
        rig.cmd(CtlCmd::ReturnLocal);
        rig.pump();
        for _ in 0..CAPTURE_RELEASE_RETRIES {
            assert!(!rig.controller_idle());
            assert_eq!(rig.src.last_mode(), Some(CaptureMode::Suppress));
            rig.advance(RELEASE_RETRY);
        }
        assert_eq!(rig.src.start_count(), 2);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert!(rig.controller_idle());
        rig.advance(ms(2000));
        assert_eq!(rig.src.start_count(), 2);
    }

    #[test]
    fn disable_during_release_recovery_stops_capture_before_admitting_lifecycle() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.src.reject_release(true);
        rig.src.reject_observe(true);
        rig.cmd(CtlCmd::ReturnLocal);
        rig.pump();
        assert!(!rig.controller_idle());
        rig.cmd(CtlCmd::SetController(false));
        rig.pump();
        assert!(rig.src.is_stopped());
        assert!(rig.ctl.source_workers.is_empty());
        assert!(rig.controller_idle());
        rig.advance(ms(1000));
        assert_eq!(rig.src.start_count(), 1);
        assert!(!rig.controlling.load(Ordering::Acquire));
    }

    #[test]
    fn unexpected_stop_during_release_recovery_restarts_before_admitting_lifecycle() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.src.reject_release(true);
        rig.cmd(CtlCmd::ReturnLocal);
        rig.pump();
        assert!(!rig.controller_idle());
        rig.src.emit(Captured::Stopped(StopReason::Fatal));
        rig.pump();
        assert_eq!(rig.src.start_count(), 2);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert!(rig.controller_idle());
        rig.advance(ms(1000));
        assert_eq!(rig.src.start_count(), 2);
    }

    #[test]
    fn unconfirmed_replacement_capture_stays_blocked_without_a_restart_loop() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.src.reject_release(true);
        rig.src.reject_observe(true);
        rig.cmd(CtlCmd::ReturnLocal);
        rig.pump();
        for _ in 0..CAPTURE_RELEASE_RETRIES {
            rig.advance(RELEASE_RETRY);
        }
        rig.advance(ms(5000));
        assert_eq!(rig.src.start_count(), 2);
        assert!(rig.src.is_stopped());
        assert!(!rig.controller_idle());
        rig.focus(B);
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Source(SourceState::StartFailed(_)))));
        rig.src.reject_observe(false);
        rig.cmd(CtlCmd::RestartSource);
        rig.pump();
        assert_eq!(rig.src.start_count(), 3);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert!(rig.controller_idle());
    }

    #[test]
    fn broadcast_without_a_first_grant_ends_on_stop_or_timeout_and_ignores_late_grant() {
        for stop in [true, false] {
            let mut rig = Rig::new(&[B, C]);
            rig.node(B).hold = true;
            let start = |p| CtlCmd::BroadcastStart {
                members: vec![(p, 0)],
                mode: Mode::Both,
            };
            rig.cmd(start(B));
            rig.pump();
            assert_eq!(rig.node(B).held.len(), 1);
            assert!(!rig.controller_idle());
            let first = rig.ctl.broadcast_attempt.unwrap();
            if stop {
                rig.cmd(CtlCmd::BroadcastStop);
                rig.pump();
            } else {
                rig.advance(LEASE_FAST_DEFAULT.2);
            }
            assert!(rig.focus_events().is_empty());
            assert!(rig
                .events
                .iter()
                .any(|e| matches!(e, CtlEvent::BroadcastEnded(id) if *id == first)));
            assert!(rig.controller_idle());
            rig.cmd(start(C));
            rig.pump();
            let second = rig.ctl.broadcast_attempt.unwrap();
            assert_ne!(first, second);
            rig.release_held(B);
            assert_eq!(rig.ctl.broadcast_attempt, Some(second));
            assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![C] });
            // The synthetic timeout can put the rig clock ahead of the
            // adapter's real ACK time. This key belongs to the second lease.
            rig.src.emit(Captured::Input {
                input: KEY,
                at: rig.clock.now().max(Instant::now()),
            });
            rig.pump();
            assert!(got(&rig.node(B).sink).is_empty());
            assert_eq!(got(&rig.node(C).sink), vec![KEY]);
        }
    }

    #[test]
    fn focus_moves_a_b_c_without_waiting_for_the_lease_lifetime() {
        let mut rig = Rig::new(&[B, C]);
        rig.focus(B);
        assert_eq!(rig.focus_now(), FocusView::Peer(B));
        assert!(rig.controlling.load(Ordering::Acquire));
        rig.emit(KEY);
        assert_eq!(got(&rig.node(B).sink), vec![KEY]);

        // B -> C: tuts di B dilepas, `LeaseEnded { Released }` B menggantikan
        // penantian masa lease terburuk (jam manual tidak maju sama sekali).
        rig.focus(C);
        assert_eq!(rig.focus_now(), FocusView::Peer(C));
        assert_eq!(rig.clock.elapsed(), Duration::ZERO);
        assert_eq!(got(&rig.node(B).sink), vec![KEY, KEY_UP]);
        assert!(ended_with(rig.node(B), EndReason::Released));

        let key5 = Input::Down(Btn::Key(5));
        rig.emit(key5);
        assert_eq!(got(&rig.node(C).sink), vec![key5]);
        assert_eq!(got(&rig.node(B).sink).len(), 2);

        rig.cmd(CtlCmd::Focus(FocusTarget::Local));
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert_eq!(got(&rig.node(C).sink), vec![key5, Input::Up(Btn::Key(5))]);
        assert!(ended_with(rig.node(C), EndReason::Released));
        assert!(!rig.controlling.load(Ordering::Acquire));
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
    }

    #[test]
    fn controller_silence_releases_target_keys_and_returns_local_within_two_seconds() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.emit(KEY);
        assert_eq!(got(&rig.node(B).sink), vec![KEY]);
        // Tujuan berhenti membalas dengan koneksi terbuka.
        rig.node(B).mute = true;
        let mut waited = Duration::ZERO;
        while rig.focus_now() != FocusView::Local && waited < ms(2000) {
            rig.advance(ms(50));
            waited += ms(50);
        }
        assert_eq!(rig.focus_now(), FocusView::Local, "tidak kembali lokal");
        assert!(waited <= ms(1000), "kembali lokal terlalu lama: {waited:?}");
        assert!(rig.outcomes(LeaseOutcome::Expired) >= 1);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert!(!rig.controlling.load(Ordering::Acquire));
        // Sisi tujuan (tidak membalas tetapi tenggat lokalnya jalan): tuts dilepas.
        rig.advance(ms(1000));
        assert_eq!(got(&rig.node(B).sink), vec![KEY, KEY_UP]);
        assert!(ended_with(rig.node(B), EndReason::Expired));
    }

    #[test]
    fn mux_overflow_returns_local_and_reports_link_fault() {
        let mut rig = Rig::new(&[]);
        // Tautan macet (lawan tidak membaca) dan antrean tinggi sempit.
        let p = nb_connection_pair(DuplexOpts {
            capacity: 4096,
            ..DuplexOpts::default()
        })
        .unwrap();
        let mut cfg = MuxConfig::for_route(RouteClass::Fast);
        cfg.high_queue = 4;
        let (cmux, _crx) = Mux::spawn(p.client, cfg).unwrap();
        let _raw = RawPeer::new(p.server);
        cmux.send_msg(clip(1, 100_000)).unwrap();
        assert!(wait_stalled(&p.handle, ms(60), Duration::from_secs(10)));
        rig.cmd(CtlCmd::PeerUp(PeerUp {
            peer: B,
            gen: 1,
            mux: cmux,
            class: RouteClass::Fast,
            timing: LEASE_FAST_DEFAULT,
            pointer_absolute: true,
            swap_ctrl_cmd: false,
            broadcast_approved: true,
            monitors: Vec::new(),
            shared: false,
        }));
        rig.focus(B);
        let now = rig.clock.now();
        rig.ctl.on_in(
            CtlIn::Lease {
                peer: B,
                gen: 1,
                item: LeaseItem::Frame(Frame::Grant { id: [9; 16] }),
            },
            now,
        );
        assert_eq!(rig.focus_now(), FocusView::Peer(B));
        for i in 0..8u16 {
            let key = Btn::Key(10 + i);
            rig.emit(Input::Down(key));
            rig.emit(Input::Up(key));
            if rig.focus_now() == FocusView::Local {
                break;
            }
        }
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig.events.iter().any(|e| matches!(
            e,
            CtlEvent::LinkFault {
                fault: LinkFault::Overflow,
                ..
            }
        )));
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert!(!rig.controlling.load(Ordering::Acquire));
    }

    #[test]
    fn late_grant_after_timeout_produces_no_suppress_and_no_input() {
        let mut rig = Rig::new(&[B]);
        rig.node(B).hold = true;
        rig.focus(B);
        assert_eq!(rig.focus_now(), FocusView::Local);
        // Tenggat grant (500 ms) lewat: permintaan kedaluwarsa-tertunda.
        rig.advance(ms(520));
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig.outcomes(LeaseOutcome::Expired) >= 1);
        // Tujuan akhirnya menjawab: `Grant` terlambat dijawab `End`.
        rig.release_held(B);
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
        rig.emit(KEY);
        assert!(got(&rig.node(B).sink).is_empty());
        assert!(ended_with(rig.node(B), EndReason::Released));
        assert_eq!(rig.outcomes(LeaseOutcome::Granted), 0);
        assert!(!rig.controlling.load(Ordering::Acquire));
    }

    #[test]
    fn target_ignores_old_and_foreign_frames_after_the_lease_ended() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        let old = rig.node(B).tgt.lease.active_id().expect("lease aktif");
        rig.cmd(CtlCmd::Focus(FocusTarget::Local));
        rig.pump();
        let n = rig.node(B);
        assert!(n.tgt.lease.active_id().is_none());
        let before = n.sink.inputs().len();
        let now = rig.clock.now();
        let n = rig.node(B);
        let stale = Frame::Input {
            id: old,
            seq: 999,
            event: Input::Down(Btn::Key(9)),
        };
        n.tgt.on_in(
            TgtIn::Lease {
                peer: HOST,
                gen: n.gen,
                item: LeaseItem::Frame(stale),
            },
            now,
        );
        assert_eq!(n.sink.inputs().len(), before);
        // Lease baru: frame dari generasi koneksi lain ditolak.
        n.tgt.on_in(
            TgtIn::Cmd(TgtCmd::Grant {
                peer: HOST,
                gen: n.gen,
                purpose: LeasePurpose::Focus,
                shared: false,
            }),
            now,
        );
        let id = n.tgt.lease.active_id().unwrap();
        n.tgt.on_in(
            TgtIn::Lease {
                peer: HOST,
                gen: n.gen + 1,
                item: LeaseItem::Frame(Frame::Input {
                    id,
                    seq: 0,
                    event: Input::Down(Btn::Key(9)),
                }),
            },
            now,
        );
        assert_eq!(n.sink.inputs().len(), before);
    }

    #[test]
    fn target_replaces_0xffff_with_the_broadcast_monitor_before_dispatch() {
        let mut rig = Rig::new(&[B]);
        let now = rig.clock.now();
        let n = rig.node(B);
        let gen = n.gen;
        n.tgt.on_in(
            TgtIn::Cmd(TgtCmd::Grant {
                peer: HOST,
                gen,
                purpose: LeasePurpose::Broadcast { monitor: 1 },
                shared: false,
            }),
            now,
        );
        let id = n.tgt.lease.active_id().expect("lease Broadcast aktif");
        let send = |tgt: &mut Tgt, seq: u64, event: Input| {
            tgt.on_in(
                TgtIn::Lease {
                    peer: HOST,
                    gen,
                    item: LeaseItem::Frame(Frame::Input { id, seq, event }),
                },
                now,
            );
        };
        send(
            &mut n.tgt,
            0,
            Input::MoveTo {
                monitor: BROADCAST_WIRE_MONITOR,
                x: 5,
                y: 6,
            },
        );
        send(&mut n.tgt, 1, KEY);
        assert_eq!(
            n.sink.inputs(),
            vec![
                Input::MoveTo {
                    monitor: 1,
                    x: 5,
                    y: 6
                },
                KEY
            ]
        );
        // Geometri berubah dengan id yang sama: lease bertahan, daftar baru dipasang.
        let before = n.sink.inputs().len();
        n.tgt.on_in(
            TgtIn::Cmd(TgtCmd::MonitorsChanged(vec![
                info("t0", 0, 0, 2560, 1440, true),
                info("t1", 2560, 0, 1280, 720, false),
            ])),
            now,
        );
        assert_eq!(n.tgt.lease.active_id(), Some(id));
        assert_eq!(n.sink.inputs().len(), before, "tuts tidak dilepas");
        assert_eq!(
            n.sink.last_monitors().map(|m| (m.len(), m[0].w, m[1].x)),
            Some((2, 2560, 2560))
        );
        // Daftar id berubah: lease berakhir, tuts dilepas, daftar baru dipasang.
        n.tgt.on_in(
            TgtIn::Cmd(TgtCmd::MonitorsChanged(vec![info(
                "t0", 0, 0, 1920, 1080, true,
            )])),
            now,
        );
        assert_eq!(n.sink.inputs().last(), Some(&KEY_UP));
        assert_eq!(n.sink.last_monitors().map(|m| m.len()), Some(1));
        rig.collect();
        assert!(ended_with(rig.node(B), EndReason::MonitorsChanged));
    }

    #[test]
    fn target_ends_on_lock_and_when_0xffff_arrives_outside_broadcast() {
        let mut rig = Rig::new(&[B]);
        let now = rig.clock.now();
        let n = rig.node(B);
        let gen = n.gen;
        let grant = |tgt: &mut Tgt| {
            tgt.on_in(
                TgtIn::Cmd(TgtCmd::Grant {
                    peer: HOST,
                    gen,
                    purpose: LeasePurpose::Focus,
                    shared: false,
                }),
                now,
            );
            tgt.lease.active_id().expect("lease aktif")
        };
        // Kunci layar.
        let id = grant(&mut n.tgt);
        n.tgt.on_in(
            TgtIn::Cmd(TgtCmd::End {
                why: EndReason::Locked,
            }),
            now,
        );
        assert!(n.tgt.lease.active_id().is_none());
        // Lease Focus menerima 0xFFFF: galat apply -> lease berakhir `Error`.
        let id2 = grant(&mut n.tgt);
        assert_ne!(id, id2);
        n.tgt.on_in(
            TgtIn::Lease {
                peer: HOST,
                gen,
                item: LeaseItem::Frame(Frame::Input {
                    id: id2,
                    seq: 0,
                    event: Input::MoveTo {
                        monitor: BROADCAST_WIRE_MONITOR,
                        x: 0,
                        y: 0,
                    },
                }),
            },
            now,
        );
        assert!(n.tgt.lease.active_id().is_none());
        assert!(n.sink.inputs().is_empty());
        rig.collect();
        let n = rig.node(B);
        assert!(ended_with(n, EndReason::Locked));
        assert!(ended_with(n, EndReason::Error));
        assert!(n
            .events
            .iter()
            .any(|e| matches!(e, TargetEvent::ApplyFailed(_))));
    }

    #[test]
    fn broadcast_failed_member_is_dropped_and_the_rest_continue_until_return_local() {
        let mut rig = Rig::new(&[B, C]);
        // C tidak pernah menjawab permintaan lease.
        rig.node(C).hold = true;
        rig.cmd(CtlCmd::BroadcastStart {
            members: vec![(B, 0), (C, 0)],
            mode: Mode::Both,
        });
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![B] });
        rig.emit(KEY);
        assert_eq!(got(&rig.node(B).sink), vec![KEY]);
        assert!(got(&rig.node(C).sink).is_empty());

        // C kedaluwarsa (tenggat grant) tanpa menahan B.
        rig.advance(ms(520));
        assert!(rig.outcomes(LeaseOutcome::Expired) >= 1);
        rig.emit(KEY_UP);
        assert_eq!(got(&rig.node(B).sink), vec![KEY, KEY_UP]);
        assert_eq!(rig.focus_now(), FocusView::Broadcast { members: vec![B] });

        // Chord ReturnLocal: akhiri Broadcast, kembali lokal, `Up` terakhir terkirim.
        let key5 = Input::Down(Btn::Key(5));
        rig.emit(key5);
        rig.src.emit(Captured::Chord(ChordAction::ReturnLocal));
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert_eq!(
            got(&rig.node(B).sink),
            vec![KEY, KEY_UP, key5, Input::Up(Btn::Key(5))]
        );
        assert!(ended_with(rig.node(B), EndReason::Released));
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        // Permintaan C yang tak terjawab masih tertunda (H5) hingga ditutup 1,5 s
        // sejak habis waktu: koneksi C diminta dial ulang.
        assert!(rig.controlling.load(Ordering::Acquire));
        for _ in 0..16 {
            rig.advance(ms(100));
        }
        assert!(rig.events.iter().any(|e| matches!(
            e,
            CtlEvent::LinkFault { peer, fault: LinkFault::Redial, .. } if *peer == C
        )));
        assert!(!rig.controlling.load(Ordering::Acquire));
    }

    #[test]
    fn ws4_rejected_suppress_forces_local_and_ends_the_lease() {
        let mut rig = Rig::new(&[B]);
        rig.src.reject_suppress(true);
        rig.focus(B);
        assert!(!rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(_)))));
        assert!(rig.node(B).sink.inputs().is_empty());
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(ended_with(rig.node(B), EndReason::Released));
        rig.emit(KEY);
        assert!(got(&rig.node(B).sink).is_empty());
        assert!(!rig.controlling.load(Ordering::Acquire));
    }

    #[test]
    fn ws4_local_down_during_handoff_and_remote_up_after_release() {
        for control in [Btn::Key(0xe0), Btn::Button(1)] {
            let mut rig = Rig::new(&[B]);
            rig.src.down_before_ack(control);
            rig.focus(B);
            assert!(ended_with(rig.node(B), EndReason::Released));
            rig.emit(Input::Up(control));
            assert!(rig.node(B).sink.inputs().is_empty());
            rig.focus(B);
            rig.emit(Input::Down(control));
            rig.cmd(CtlCmd::Focus(FocusTarget::Local));
            rig.emit(Input::Up(control));
            assert_eq!(
                got(&rig.node(B).sink),
                [Input::Down(control), Input::Up(control)]
            );
        }
    }

    #[test]
    fn ws4_queued_local_pair_and_first_remote_down_share_one_ack() {
        for broadcast in [false, true] {
            let mut rig = Rig::new(&[B]);
            let key = Btn::Button(1);
            rig.src.inputs_at_switch(key);
            if broadcast {
                rig.cmd(CtlCmd::BroadcastStart {
                    members: vec![(B, 0)],
                    mode: Mode::Both,
                });
                rig.pump();
            } else {
                rig.focus(B);
            }
            assert_eq!(got(&rig.node(B).sink), [Input::Down(key)]);
            rig.emit(Input::Up(key));
            assert_eq!(got(&rig.node(B).sink), [Input::Down(key), Input::Up(key)]);
        }
    }

    #[test]
    fn ws4_park_failure_after_suppress_aborts_entry_and_releases() {
        let mut rig = Rig::new(&[B]);
        rig.src.reject_park(true);
        for x in [1900, 2018, 2019] {
            rig.src.emit(Captured::Pointer {
                x,
                y: 450,
                at: Instant::now(),
            });
        }
        rig.emit(Input::Motion { dx: 5, dy: 0 });
        assert!(rig.src.modes().contains(&CaptureMode::Suppress));
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        assert!(rig.node(B).sink.inputs().is_empty());
        assert!(ended_with(rig.node(B), EndReason::Released));
        assert!(!rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(_)))));
    }

    #[test]
    fn ws4_broadcast_failed_capture_keeps_all_cleanup() {
        let mut rig = Rig::new(&[B, C]);
        rig.src.reject_suppress(true);
        rig.cmd(CtlCmd::BroadcastStart {
            members: vec![(B, 0), (C, 0)],
            mode: Mode::Both,
        });
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig.ctl.members.is_empty());
        assert!(!rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Focus(FocusView::Broadcast { .. }))));
        for peer in [B, C] {
            assert!(ended_with(rig.node(peer), EndReason::Released));
            assert!(rig.node(peer).sink.inputs().is_empty());
        }
    }

    #[test]
    fn granted_switch_failed_by_deadline_tells_the_actor_why() {
        let mut rig = Rig::new(&[B]);
        rig.node(B).hold = true;
        rig.focus(B);
        // Tuts ditekan selagi permintaan berjalan, lalu `Granted` tiba: router menunggu
        // tuts dilepas hingga tenggat.
        rig.emit(KEY);
        rig.release_held(B);
        assert_eq!(rig.focus_now(), FocusView::Local);
        rig.advance(ms(520));
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(rig.events.iter().any(|e| matches!(
            e,
            CtlEvent::Unavailable {
                action: UnavailableAction::Focus(FocusTarget::Peer(p)),
                reason: UnavailableReason::Held,
            } if *p == B
        )));
        assert!(ended_with(rig.node(B), EndReason::Released));
        assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
    }

    #[test]
    fn peer_down_returns_local_and_drops_the_connection() {
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.cmd(CtlCmd::PeerDown { peer: B, gen: 1 });
        rig.pump();
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert_eq!(rig.src.last_mode(), Some(CaptureMode::Observe));
        // Fokus ke peer yang hilang ditolak.
        rig.focus(B);
        assert!(rig.events.iter().any(|e| matches!(
            e,
            CtlEvent::Unavailable {
                reason: UnavailableReason::PeerOffline,
                ..
            }
        )));
    }

    /// `SetShared` diteruskan ke sumber saat berubah dan setelah tiap `start`;
    /// `Holder` dari peer yang bukan peer bersama diabaikan.
    #[test]
    fn set_shared_reaches_the_source_and_holder_is_ignored() {
        let mut rig = Rig::new(&[B]);
        assert_eq!(rig.src.hide_cursor_calls(), [false]);
        rig.cmd(CtlCmd::SetShared(true));
        rig.cmd(CtlCmd::SetShared(true));
        assert_eq!(rig.src.hide_cursor_calls(), [false, true]);
        rig.cmd(CtlCmd::SetController(false));
        rig.cmd(CtlCmd::SetController(true));
        rig.pump();
        assert_eq!(rig.src.hide_cursor_calls(), [false, true, true]);
        rig.cmd(CtlCmd::SetShared(false));
        assert_eq!(rig.src.hide_cursor_calls(), [false, true, true, false]);

        rig.focus(B);
        let before = rig.events.len();
        let now = rig.clock.now();
        rig.ctl.on_in(
            CtlIn::Lease {
                peer: B,
                gen: 1,
                item: LeaseItem::Msg(Message::Holder {
                    holder: Some(B),
                    epoch: 7,
                }),
            },
            now,
        );
        rig.pump();
        assert_eq!(rig.events.len(), before);
        assert_eq!(rig.focus_now(), FocusView::Peer(B));
    }

    #[test]
    fn latency_log_writes_counters_without_input_content() {
        let path = std::env::temp_dir().join(format!("tetituts-lat-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let log = LatencyLog::open(&path).unwrap();
        log.record(Some([0xab; 16]), LatencyEvent::Granted, 7);
        log.record(None, LatencyEvent::FocusLocal, 0);
        // Catatan jalur panas juga terbaca seketika: tanpa flush selang/idle.
        log.record(None, LatencyEvent::InputIn, 1);
        log.record(Some([0xcd; 16]), LatencyEvent::Dispatched, 2);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].ends_with(&format!("{} granted 7", "ab".repeat(16))));
        assert!(lines[1].ends_with(" - focus_local 0"));
        assert!(lines[2].ends_with(" - input_in 1"));
        assert!(lines[3].ends_with(&format!("{} dispatched 2", "cd".repeat(16))));
        assert!(LatencyLog::now_ns() > 0);
    }

    #[test]
    fn control_spawns_and_shuts_down_with_real_threads() {
        let (ev, rx) = EvTx::channel();
        let (sink, sink_h) = RecordingSink::pair();
        let (source, _src_h) = ScriptedSource::pair(
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            },
            Vec::new(),
        );
        let mut ctl = Control::spawn(ControlInit {
            self_id: HOST,
            sink: Box::new(sink),
            source: Box::new(source),
            local_monitors: vec![info("a0", 0, 0, 1920, 1080, true)],
            chord: Chord::default(),
            watchdog: None,
            latency: None,
            start_source: true,
            shared_pointer: false,
            shared_only: false,
            ev,
        })
        .unwrap();
        assert!(ctl.sink_caps().keyboard);
        assert!(ctl.source_caps().pointer_observe);
        assert_eq!(sink_h.last_monitors().map(|m| m.len()), Some(1));
        let started = loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ev::Ctl(CtlEvent::Source(s))) => break s,
                Ok(_) => {}
                Err(e) => panic!("sumber tidak mulai: {e:?}"),
            }
        };
        assert!(matches!(started, SourceState::Started(_)));
        assert!(!ctl.handle().is_controlling());
        let t0 = Instant::now();
        ctl.shutdown();
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    /// Sumber uji: menyimpan pengirim agar tes dapat menjatuhkannya (utas capture mati).
    type TxSlot = Arc<Mutex<Option<mpsc::SyncSender<Captured>>>>;
    struct DyingSource(TxSlot);
    struct NopControl;
    impl crate::ports::InputSource for DyingSource {
        fn caps(&self) -> SourceCaps {
            SourceCaps {
                pointer_observe: true,
                barriers: false,
            }
        }
        fn start(
            &mut self,
            events: mpsc::SyncSender<Captured>,
        ) -> io::Result<Box<dyn CaptureControl>> {
            *self.0.lock().unwrap() = Some(events);
            Ok(Box::new(NopControl))
        }
    }
    impl CaptureControl for NopControl {
        fn set_mode(&self, _: CaptureMode) -> io::Result<()> {
            Ok(())
        }
        fn set_barriers(&self, _: u32, _: &[crate::ports::Barrier]) -> io::Result<()> {
            Ok(())
        }
        fn release(&self, _: Option<u64>, _: Option<(i32, i32)>) -> io::Result<()> {
            Ok(())
        }
        fn warp(&self, _: i32, _: i32) -> io::Result<()> {
            Ok(())
        }
        fn any_held(&self) -> io::Result<bool> {
            Ok(false)
        }
        fn set_chord(&self, _: &Chord) -> io::Result<()> {
            Ok(())
        }
        fn set_watchdog(&self, _: Option<Duration>) -> io::Result<()> {
            Ok(())
        }
        fn stop(self: Box<Self>) {}
    }

    fn spawn_dying() -> (Control, mpsc::Receiver<Ev>, TxSlot) {
        let (ev, rx) = EvTx::channel();
        let slot: TxSlot = Arc::default();
        let (sink, _h) = RecordingSink::pair();
        let ctl = Control::spawn(ControlInit {
            self_id: HOST,
            sink: Box::new(sink),
            source: Box::new(DyingSource(slot.clone())),
            local_monitors: vec![info("a0", 0, 0, 1920, 1080, true)],
            chord: Chord::default(),
            watchdog: None,
            latency: None,
            start_source: true,
            shared_pointer: false,
            shared_only: false,
            ev,
        })
        .unwrap();
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ev::Ctl(CtlEvent::Source(SourceState::Started(_)))) => break,
                Ok(_) => {}
                Err(e) => panic!("sumber tidak mulai: {e:?}"),
            }
        }
        (ctl, rx, slot)
    }

    /// kanal capture putus tanpa `Stopped` dan tanpa permintaan stop (utas capture
    /// panik) diperlakukan sebagai `Stopped(Fatal)`.
    #[test]
    fn capture_channel_dropped_without_stop_is_fatal() {
        let (mut ctl, rx, slot) = spawn_dying();
        drop(slot.lock().unwrap().take());
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ev::Ctl(CtlEvent::Source(SourceState::Stopped(why)))) => {
                    assert_eq!(why, StopReason::Fatal);
                    break;
                }
                Ok(_) => {}
                Err(e) => panic!("Stopped(Fatal) tidak datang: {e:?}"),
            }
        }
        ctl.shutdown();
    }

    /// kanal putus setelah stop yang diminta tidak mengirim apa pun; tanpa stop = Fatal.
    /// (Lewat aktor, `capture == None` menyembunyikan kiriman palsu; di sini langsung.)
    #[test]
    fn bridge_disconnect_is_fatal_only_without_stop() {
        for (stopped, want_fatal) in [(true, false), (false, true)] {
            let (tx, rx) = mpsc::sync_channel::<Captured>(1);
            let (me, got) = mpsc::channel();
            let pending = AtomicUsize::new(0);
            drop(tx);
            bridge(&rx, &AtomicBool::new(stopped), &me, 1, &pending);
            let fatal = matches!(
                got.try_recv(),
                Ok(CtlIn::Captured {
                    gen: 1,
                    item: Captured::Stopped(StopReason::Fatal),
                })
            );
            assert_eq!(fatal, want_fatal, "stop={stopped}");
            assert!(got.try_recv().is_err());
        }
    }

    /// stop yang diminta (matikan pengendali) tidak memicu jalur fatal.
    #[test]
    fn requested_source_stop_is_not_fatal() {
        let (mut ctl, rx, slot) = spawn_dying();
        assert!(ctl.handle().controller(CtlCmd::SetController(false)));
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ev::Ctl(CtlEvent::Source(SourceState::Off))) => break,
                Ok(Ev::Ctl(CtlEvent::Source(SourceState::Stopped(_)))) => {
                    panic!("stop yang diminta dilaporkan sebagai Stopped")
                }
                Ok(_) => {}
                Err(e) => panic!("Off tidak datang: {e:?}"),
            }
        }
        drop(slot.lock().unwrap().take()); // sumber menjatuhkan pengirim setelah stop
        let quiet = Instant::now() + Duration::from_millis(400);
        while let Some(left) = quiet.checked_duration_since(Instant::now()) {
            if let Ok(Ev::Ctl(CtlEvent::Source(SourceState::Stopped(_)))) = rx.recv_timeout(left) {
                panic!("Stopped palsu setelah stop yang diminta");
            }
        }
        ctl.shutdown();
    }

    // ------------------------------------------------------------ rig pointer bersama
    //
    // Tiap perangkat utuh: `Ctl` + `Tgt` + sumber + sink di bawah jam manual.
    // `Tgt` diputar utas pompa sendiri karena `Ctl` menunggu ack `EndShared`
    // secara sinkron (di produksi keduanya juga utas terpisah). Pompa rig
    // berperan sebagai pump sesi dan aktor: `LeaseRequest` dari peer bersama
    // langsung menjadi `CtlCmd::SharedGrant`.

    /// Sink penjaga invarian: tidak ada dispatch (pointer maupun pelepasan tuts
    /// lease yang diakhiri) pada host yang sumbernya sedang menahan input
    /// (`Suppress`).
    struct GuardSink {
        inner: HeldSink,
        src: SourceHandle,
        bad: Arc<AtomicUsize>,
    }

    impl InputSink for GuardSink {
        fn caps(&self) -> SinkCaps {
            self.inner.caps()
        }
        fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
            self.inner.set_monitors(monitors)
        }
        fn dispatch(&mut self, input: Input) -> io::Result<()> {
            if self.src.last_mode() == Some(CaptureMode::Suppress) {
                self.bad.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.dispatch(input)
        }
        fn unsupported_count(&self) -> u64 {
            self.inner.unsupported_count()
        }
        fn cleanup_pending(&self) -> bool {
            self.inner.cleanup_pending()
        }
        fn finish_cleanup(&mut self) -> io::Result<()> {
            self.inner.finish_cleanup()
        }
        fn pointer(&self) -> Option<(i32, i32)> {
            self.inner.pointer()
        }
    }

    struct Station {
        id: DeviceId,
        ctl: Ctl,
        rx: Receiver<CtlIn>,
        tgt: Arc<Mutex<Tgt>>,
        tgt_tx: Sender<TgtIn>,
        ev: Receiver<Ev>,
        events: Vec<CtlEvent>,
        src: SourceHandle,
        sink: SinkHandle,
        bad: Arc<AtomicUsize>,
        timings: Timings,
        links: Vec<(DeviceId, MuxHandle, Receiver<Inbound>)>,
        /// Tidak memproses apa pun dari jaringan (pesan tetap antre).
        deaf: bool,
    }

    /// Perangkat berjejer kiri ke kanan: HOST | B | C, semua saling bersama.
    struct Mesh {
        clock: ManualClock,
        st: Vec<Station>,
        /// (penerima, pengirim, pesan) lease dan keyakinan yang lewat pompa.
        wire: Vec<(DeviceId, DeviceId, Message)>,
        /// (penerima, pengirim) tiap `Frame::Grant`.
        grants: Vec<(DeviceId, DeviceId)>,
    }

    const FOLLOW: LeasePurpose = LeasePurpose::Follow;

    impl Mesh {
        fn new(n: usize) -> Mesh {
            let ids = &[HOST, B, C][..n];
            let clock = ManualClock::new();
            let screen = vec![info("m0", 0, 0, 1920, 1080, true)];
            let geometry = || {
                let row = ids.iter().enumerate();
                Geometry::new(
                    row.map(|(i, id)| mon(*id, "m0", 1920 * i as i64, 0, 1920, 1080))
                        .collect(),
                )
                .unwrap()
            };
            let mut st = Vec::new();
            for &id in ids {
                let (ev_tx, ev) = EvTx::channel();
                let (ctl_tx, rx) = mpsc::channel();
                let (tgt_tx, tgt_rx) = mpsc::channel();
                let (source, src) = ScriptedSource::pair(
                    SourceCaps {
                        pointer_observe: true,
                        barriers: false,
                    },
                    Vec::new(),
                );
                let (mut inner, sink) = RecordingSink::pair();
                inner.set_monitors(&screen);
                let bad = Arc::new(AtomicUsize::new(0));
                let guard = GuardSink {
                    inner: HeldSink::new(inner),
                    src: src.clone(),
                    bad: bad.clone(),
                };
                let timings: Timings = Arc::default();
                let ctl = Ctl::new(
                    id,
                    ev_tx.clone(),
                    ctl_tx.clone(),
                    tgt_tx.clone(),
                    Arc::default(),
                    None,
                    Box::new(source),
                    Chord::default(),
                    None,
                );
                let tgt = Arc::new(Mutex::new(Tgt::new(
                    Box::new(guard),
                    screen.clone(),
                    ev_tx,
                    None,
                    timings.clone(),
                    ctl_tx,
                )));
                let (t, c) = (tgt.clone(), clock.clone());
                std::thread::spawn(move || {
                    while let Ok(m) = tgt_rx.recv() {
                        let now = c.now();
                        if !lock(&t).on_in(m, now) {
                            break;
                        }
                    }
                });
                st.push(Station {
                    id,
                    ctl,
                    rx,
                    tgt,
                    tgt_tx,
                    ev,
                    events: Vec::new(),
                    src,
                    sink,
                    bad,
                    timings,
                    links: Vec::new(),
                    deaf: false,
                });
            }
            let mut mesh = Mesh {
                clock,
                st,
                wire: Vec::new(),
                grants: Vec::new(),
            };
            for &id in ids {
                mesh.cmd(id, CtlCmd::SetShared(true));
                mesh.cmd(id, CtlCmd::SharedOnly(true));
                mesh.cmd(id, CtlCmd::SetController(true));
                mesh.cmd(
                    id,
                    CtlCmd::LayoutApplied {
                        geometry: geometry(),
                        local_monitors: screen.clone(),
                        peer_monitors: ids
                            .iter()
                            .filter(|p| **p != id)
                            .map(|p| (*p, screen.clone()))
                            .collect(),
                    },
                );
            }
            mesh.pump();
            for i in 0..n {
                for j in i + 1..n {
                    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
                    let cfg = MuxConfig::for_route(RouteClass::Fast);
                    let (mi, ri) = Mux::spawn(p.client, cfg.clone()).unwrap();
                    let (mj, rj) = Mux::spawn(p.server, cfg).unwrap();
                    mesh.link(i, ids[j], mi, ri);
                    mesh.link(j, ids[i], mj, rj);
                }
            }
            mesh.pump();
            mesh
        }

        /// HOST mengklaim lewat gerakan fisik (C1) dan semua yang lain mengikutinya.
        fn settled(n: usize) -> Mesh {
            let mut m = Mesh::new(n);
            m.motion(HOST, 10, 0);
            for i in 1..n {
                assert_eq!(m.focus(m.st[i].id), FocusView::Peer(HOST));
            }
            assert_eq!(m.focus(HOST), FocusView::Local);
            m
        }

        fn link(&mut self, i: usize, peer: DeviceId, mux: MuxHandle, rx: Receiver<Inbound>) {
            let now = self.clock.now();
            let s = &mut self.st[i];
            lock(&s.timings).insert(peer, (1, LEASE_FAST_DEFAULT));
            let up = TgtCmd::PeerUp {
                peer,
                gen: 1,
                mux: mux.clone(),
            };
            s.tgt_tx.send(TgtIn::Cmd(up)).unwrap();
            let up = PeerUp {
                peer,
                gen: 1,
                mux: mux.clone(),
                class: RouteClass::Fast,
                timing: LEASE_FAST_DEFAULT,
                pointer_absolute: true,
                swap_ctrl_cmd: false,
                broadcast_approved: false,
                monitors: Vec::new(),
                shared: true,
            };
            s.ctl.on_in(CtlIn::Cmd(CtlCmd::PeerUp(up)), now);
            s.links.push((peer, mux, rx));
        }

        fn at(&mut self, id: DeviceId) -> &mut Station {
            self.st.iter_mut().find(|s| s.id == id).unwrap()
        }

        fn cmd(&mut self, id: DeviceId, c: CtlCmd) {
            let now = self.clock.now();
            self.at(id).ctl.on_in(CtlIn::Cmd(c), now);
        }

        /// Perintah ke thread tujuan `id`, lalu pompa sampai senyap.
        fn tgt_cmd(&mut self, id: DeviceId, c: TgtCmd) {
            self.at(id).tgt_tx.send(TgtIn::Cmd(c)).unwrap();
            self.pump();
        }

        fn emit(&mut self, id: DeviceId, c: Captured) {
            self.at(id).src.emit(c);
            self.pump();
        }

        fn input(&mut self, id: DeviceId, input: Input) {
            self.emit(
                id,
                Captured::Input {
                    input,
                    at: Instant::now(),
                },
            );
        }

        /// Gerakan fisik di `id`.
        fn motion(&mut self, id: DeviceId, dx: i32, dy: i32) {
            self.input(id, Input::Motion { dx, dy });
        }

        /// Majukan jam selangkah-selangkah agar heartbeat lease tetap terlayani.
        fn advance(&mut self, by: Duration) {
            let mut left = by;
            while !left.is_zero() {
                let step = left.min(ms(100));
                self.clock.advance(step);
                self.pump();
                left -= step;
            }
        }

        fn pump(&mut self) {
            let Mesh {
                clock,
                st,
                wire,
                grants,
            } = self;
            let mut idle = 0;
            while idle < 3 {
                let now = clock.now();
                let mut progress = false;
                for s in st.iter_mut() {
                    s.ctl.tick(now);
                    lock(&s.tgt).tick(now);
                    while let Ok(m) = s.rx.recv_timeout(ms(2)) {
                        s.ctl.on_in(m, now);
                        progress = true;
                    }
                    for l in 0..s.links.len() {
                        let peer = s.links[l].0;
                        while !s.deaf {
                            let Ok(inb) = s.links[l].2.recv_timeout(ms(2)) else {
                                break;
                            };
                            progress = true;
                            let lease = |item| CtlIn::Lease { peer, gen: 1, item };
                            match inb {
                                Inbound::Frame(f) => {
                                    let to_ctl = match f {
                                        Frame::Grant { .. } => {
                                            grants.push((s.id, peer));
                                            true
                                        }
                                        Frame::Challenge { .. } | Frame::End { .. } => true,
                                        Frame::Response { .. } | Frame::Input { .. } => false,
                                    };
                                    if to_ctl {
                                        s.ctl.on_in(lease(LeaseItem::Frame(f)), now);
                                    }
                                    if !matches!(f, Frame::Grant { .. } | Frame::Challenge { .. }) {
                                        let item = LeaseItem::Frame(f);
                                        let _ = s.tgt_tx.send(TgtIn::Lease { peer, gen: 1, item });
                                    }
                                }
                                Inbound::Msg(m) => {
                                    let known = matches!(
                                        m,
                                        Message::LeaseRequest { .. }
                                            | Message::LeaseDenied { .. }
                                            | Message::LeaseEnded { .. }
                                            | Message::Holder { .. }
                                    );
                                    if !known {
                                        continue;
                                    }
                                    wire.push((s.id, peer, m.clone()));
                                    let m = match m {
                                        Message::LeaseRequest { purpose } => {
                                            CtlIn::Cmd(CtlCmd::SharedGrant {
                                                peer,
                                                gen: 1,
                                                purpose,
                                            })
                                        }
                                        m => lease(LeaseItem::Msg(m)),
                                    };
                                    s.ctl.on_in(m, now);
                                }
                                Inbound::Closed(_) => {}
                            }
                        }
                    }
                    while let Ok(e) = s.ev.try_recv() {
                        if let Ev::Ctl(c) = e {
                            s.events.push(c);
                        }
                    }
                }
                idle = if progress { 0 } else { idle + 1 };
            }
        }

        fn focus(&mut self, id: DeviceId) -> FocusView {
            self.at(id).ctl.router.focus()
        }

        fn mode(&mut self, id: DeviceId) -> Option<CaptureMode> {
            self.at(id).src.last_mode()
        }

        /// Riwayat `CtlEvent::Holder` di `id`.
        fn holders(&mut self, id: DeviceId) -> Vec<Option<DeviceId>> {
            self.at(id)
                .events
                .iter()
                .filter_map(|e| match e {
                    CtlEvent::Holder(h) => Some(*h),
                    _ => None,
                })
                .collect()
        }

        /// Event thread tujuan di `id`.
        fn target_events(&mut self, id: DeviceId) -> Vec<TargetEvent> {
            self.at(id)
                .events
                .iter()
                .filter_map(|e| match e {
                    CtlEvent::Target(t) => Some(*t),
                    _ => None,
                })
                .collect()
        }

        /// Pesan `want` yang diterima `to` dari `from`.
        fn seen(&self, to: DeviceId, from: DeviceId, want: impl Fn(&Message) -> bool) -> usize {
            self.wire
                .iter()
                .filter(|(t, f, m)| *t == to && *f == from && want(m))
                .count()
        }

        /// Invarian setelah tiap skenario: tidak ada dispatch pointer pada host
        /// yang sedang `Suppress`, tidak ada hasil lease yang layak Notice, dan
        /// tiap `LeaseRequest` dijawab tepat satu kali (`Grant` atau `LeaseDenied`).
        fn clean(&self) {
            for s in &self.st {
                assert_eq!(s.bad.load(Ordering::SeqCst), 0, "dispatch saat Suppress");
                assert!(
                    s.events.iter().all(|e| !matches!(
                        e,
                        CtlEvent::LeaseOutcome { quiet: false, outcome, .. }
                            if *outcome != LeaseOutcome::Granted
                    ) && !matches!(e, CtlEvent::Unavailable { .. })),
                    "hasil pointer bersama memunculkan Notice: {:?}",
                    s.events
                );
                for t in &self.st {
                    let asked =
                        self.seen(t.id, s.id, |m| matches!(m, Message::LeaseRequest { .. }));
                    let denied =
                        self.seen(s.id, t.id, |m| matches!(m, Message::LeaseDenied { .. }));
                    let granted = self.grants.iter().filter(|g| **g == (s.id, t.id)).count();
                    assert_eq!(
                        asked,
                        denied + granted,
                        "permintaan tak terjawab tepat sekali"
                    );
                }
            }
        }
    }

    fn holder_msg(holder: DeviceId, epoch: u64) -> impl Fn(&Message) -> bool {
        move |m| {
            *m == Message::Holder {
                holder: Some(holder),
                epoch,
            }
        }
    }

    #[test]
    fn follower_follows_after_a_holder_message() {
        let mut m = Mesh::new(2);
        // Belum ada pemegang: tidak ada yang mengikuti, kursor keduanya terlihat.
        assert_eq!(m.focus(B), FocusView::Local);
        assert!(m.holders(HOST).is_empty());
        // C1: gerakan fisik di HOST mengklaim; `Holder` membuat B mengikuti.
        m.motion(HOST, 10, 0);
        assert_eq!(m.focus(HOST), FocusView::Local);
        assert_eq!(m.focus(B), FocusView::Peer(HOST));
        assert_eq!(m.mode(B), Some(CaptureMode::Suppress));
        assert_eq!(m.at(B).src.hide_cursor_calls(), [true]);
        assert_eq!(m.seen(B, HOST, holder_msg(HOST, 1)), 1);
        assert_eq!(m.holders(HOST), [Some(HOST)]);
        assert_eq!(m.holders(B), [Some(HOST)]);
        assert_eq!(m.at(HOST).ctl.belief.holder(), Some(HOST));
        assert_eq!(m.at(B).ctl.belief.following(), Some(HOST));
        assert_eq!(
            m.target_events(HOST),
            [TargetEvent::LeaseStarted {
                peer: B,
                gen: 1,
                purpose: FOLLOW,
                shared: true
            }]
        );
        // Tanpa penempatan masuk dan tanpa parkir: kursor milik pemegang.
        assert!(m.at(HOST).sink.inputs().is_empty());
        assert!(m.at(B).src.parks().is_empty());
        // Input fisik B diteruskan mentah ke pemegang.
        m.motion(B, 7, -3);
        m.input(B, KEY);
        m.input(B, KEY_UP);
        assert_eq!(
            m.at(HOST).sink.inputs(),
            [Input::Motion { dx: 7, dy: -3 }, KEY, KEY_UP]
        );
        // Gerakan pemegang sendiri tetap lokal dan tidak mengklaim ulang.
        m.motion(HOST, 50, 0);
        assert_eq!(m.holders(HOST), [Some(HOST)]);
        m.clean();
    }

    #[test]
    fn injected_motion_at_the_edge_hands_the_pointer_off_and_announces_w2() {
        let mut m = Mesh::settled(2);
        // Tombol ditahan pengikut (drag): umpan `Injected` dibuang, tidak menyeberang.
        m.input(B, Input::Down(Btn::Button(1)));
        m.motion(B, 3000, 0);
        assert_eq!(m.at(HOST).sink.pointer(), Some((1919, 540)));
        assert_eq!(m.focus(HOST), FocusView::Local);
        m.input(B, Input::Up(Btn::Button(1)));
        // Dilepas: dorongan berikutnya di tepi kanan HOST menyerahkan pointer ke B.
        m.motion(B, 40, 0);
        assert_eq!(m.focus(B), FocusView::Local);
        assert_eq!(m.focus(HOST), FocusView::Peer(B));
        assert_eq!(m.mode(B), Some(CaptureMode::Observe));
        assert_eq!(m.mode(HOST), Some(CaptureMode::Suppress));
        assert_eq!(m.at(HOST).src.parks(), [(1919, 540)]);
        // W2: pemegang lama mengumumkan pemegang baru dengan epoch + 1.
        assert_eq!(m.seen(B, HOST, holder_msg(B, 2)), 1);
        assert_eq!(m.holders(HOST), [Some(HOST), Some(B)]);
        assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
        assert_eq!(m.at(HOST).ctl.belief.following(), Some(B));
        // B mengalah dulu (lokal, capture dilepas), baru lease `Focus` dimulai,
        // dan `MoveTo` masuk menaruh pointer di tepi kiri B.
        let ev = &m.at(B).events;
        let local = ev
            .iter()
            .rposition(|e| matches!(e, CtlEvent::Focus(FocusView::Local)))
            .unwrap();
        let started = ev
            .iter()
            .position(|e| {
                matches!(
                    e,
                    CtlEvent::Target(TargetEvent::LeaseStarted {
                        peer: HOST,
                        purpose: LeasePurpose::Focus,
                        shared: true,
                        ..
                    })
                )
            })
            .unwrap();
        assert!(local < started, "grant mendahului pelepasan capture");
        assert!(matches!(
            m.at(B).sink.inputs()[..],
            [Input::MoveTo {
                monitor: 0,
                x: 0,
                ..
            }]
        ));
        assert_eq!(m.at(B).sink.pointer().map(|p| p.0), Some(0));
        // Sejak itu gerakan HOST mentah ke B; `MoveTo` masuk tidak memantul balik.
        m.motion(HOST, 5, 5);
        assert_eq!(
            m.at(B).sink.inputs().last(),
            Some(&Input::Motion { dx: 5, dy: 5 })
        );
        assert_eq!(m.focus(B), FocusView::Local);
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        m.clean();
    }

    #[test]
    fn yield_with_a_failed_release_denies_busy() {
        let mut m = Mesh::settled(2);
        m.at(B).src.reject_release(true);
        m.motion(B, 3000, 0);
        // B tidak dapat melepas capture: tolak `Busy` + keyakinan, tanpa grant.
        assert_eq!(
            m.seen(HOST, B, |m| *m
                == Message::LeaseDenied {
                    why: DenyReason::Busy
                }),
            1
        );
        assert_eq!(m.seen(HOST, B, holder_msg(HOST, 1)), 1);
        assert_eq!(m.focus(HOST), FocusView::Local);
        assert!(m.at(B).sink.inputs().is_empty());
        assert!(m.target_events(B).is_empty());
        assert_eq!(m.holders(HOST), [Some(HOST)]);
        assert_eq!(m.at(B).bad.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn follow_request_is_denied_busy_with_belief_when_not_local() {
        let mut m = Mesh::settled(3);
        // B sedang mengikuti HOST, bukan pemegang: permintaan `Follow` dari C
        // ditolak `Busy` dan B mengirim keyakinannya.
        m.cmd(
            B,
            CtlCmd::SharedGrant {
                peer: C,
                gen: 1,
                purpose: FOLLOW,
            },
        );
        m.pump();
        assert_eq!(
            m.seen(C, B, |m| *m
                == Message::LeaseDenied {
                    why: DenyReason::Busy
                }),
            1
        );
        // Satu saat PeerUp (belum ada pemegang) tidak dihitung: yang ini (1, HOST).
        assert_eq!(m.seen(C, B, holder_msg(HOST, 1)), 1);
        assert!(m.target_events(B).is_empty());
        assert_eq!(m.focus(B), FocusView::Peer(HOST));
        // Sesi yang sudah mati tidak dijawab; peer non-bersama: `Follow` tak didukung.
        m.cmd(
            B,
            CtlCmd::SharedGrant {
                peer: C,
                gen: 9,
                purpose: FOLLOW,
            },
        );
        m.cmd(B, CtlCmd::SetShared(false));
        m.cmd(
            B,
            CtlCmd::SharedGrant {
                peer: C,
                gen: 1,
                purpose: FOLLOW,
            },
        );
        m.pump();
        assert_eq!(
            m.seen(C, B, |m| matches!(m, Message::LeaseDenied { .. })),
            2
        );
        assert_eq!(
            m.seen(C, B, |m| *m
                == Message::LeaseDenied {
                    why: DenyReason::Unsupported
                }),
            1
        );
    }

    #[test]
    fn chord_claims_and_end_shared_is_acked_before_suppress() {
        let mut m = Mesh::settled(3);
        assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 2);
        // C menahan tuts lalu membisu: lease-nya di HOST masih hidup saat HOST
        // berhenti jadi pemegang.
        m.input(C, KEY);
        m.at(C).deaf = true;
        // C2: chord darurat di B selagi mengikuti = klaim.
        m.emit(B, Captured::Chord(ChordAction::ReturnLocal));
        assert_eq!(m.focus(B), FocusView::Local);
        assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
        assert_eq!(m.seen(HOST, B, holder_msg(B, 2)), 1);
        // HOST mengadopsi dan mengikuti B: lease C diakhiri (`Released`) dan diakui
        // thread tujuan SEBELUM capture HOST menahan input.
        assert_eq!(m.focus(HOST), FocusView::Peer(B));
        assert_eq!(m.mode(HOST), Some(CaptureMode::Suppress));
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        // Tuts C dilepas selagi HOST belum `Suppress` (`clean` memeriksa urutannya).
        assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
        let ev = &m.at(HOST).events;
        let ended = ev
            .iter()
            .position(|e| {
                matches!(
                    e,
                    CtlEvent::Target(TargetEvent::LeaseEnded {
                        peer: C,
                        why: EndReason::Released,
                        shared: true,
                        ..
                    })
                )
            })
            .expect("lease C diakhiri");
        let followed = ev
            .iter()
            .position(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(B))))
            .unwrap();
        assert!(ended < followed);
        // C sadar kembali: lease lama berakhir sementara, `Holder` mengarahkannya ke B.
        m.at(C).deaf = false;
        m.pump();
        assert_eq!(m.focus(C), FocusView::Peer(B));
        assert_eq!(lock(&m.at(B).tgt).shared.len(), 2);
        m.clean();
    }

    #[test]
    fn end_shared_timeout_is_a_capture_failure() {
        // Rig lama: kanal thread tujuan milik `Ctl` tidak pernah dikuras.
        let mut rig = Rig::new(&[B]);
        rig.cmd(CtlCmd::SetShared(true));
        rig.focus(B);
        assert_eq!(rig.focus_now(), FocusView::Local);
        assert!(!rig.src.modes().contains(&CaptureMode::Suppress));
        assert!(!rig
            .events
            .iter()
            .any(|e| matches!(e, CtlEvent::Focus(FocusView::Peer(_)))));
        assert!(ended_with(rig.node(B), EndReason::Released));
        assert!(rig.node(B).sink.inputs().is_empty());
    }

    #[test]
    fn stale_injected_is_dropped_unless_idle_local() {
        let mut m = Mesh::settled(2);
        let now = m.clock.now();
        let feed = |pos, held| CtlIn::Injected {
            pos,
            dx: 50,
            dy: 0,
            held,
        };
        let asks =
            |m: &Mesh, to, from| m.seen(to, from, |m| matches!(m, Message::LeaseRequest { .. }));
        // B bukan `Local` (mengikuti HOST): umpan basi dibuang.
        m.at(B).ctl.on_in(feed(Some((1919, 540)), false), now);
        m.pump();
        assert_eq!(asks(&m, HOST, B), 1, "hanya permintaan Follow awal");
        // HOST `Local`, tetapi ada kontrol tertahan atau posisi tak diketahui.
        m.at(HOST).ctl.on_in(feed(Some((1919, 540)), true), now);
        m.at(HOST).ctl.on_in(feed(None, false), now);
        m.pump();
        assert_eq!(asks(&m, B, HOST), 0);
        // Umpan sah di tepi kanan: serah-terima.
        m.at(HOST).ctl.on_in(feed(Some((1919, 540)), false), now);
        m.pump();
        assert_eq!(asks(&m, B, HOST), 1);
        assert_eq!(m.focus(HOST), FocusView::Peer(B));
        m.clean();
    }

    #[test]
    fn lock_returns_local_without_claim_and_user_return_claims() {
        let mut m = Mesh::settled(2);
        // Kunci/tidur: kembali lokal BUKAN klaim, dan tidak follow ulang.
        m.cmd(B, CtlCmd::SetLocked(true));
        m.cmd(B, CtlCmd::ReturnLocal);
        m.pump();
        m.advance(ms(3000));
        assert_eq!(m.focus(B), FocusView::Local);
        assert_eq!(m.mode(B), Some(CaptureMode::Observe));
        assert_eq!(m.holders(B), [Some(HOST)]);
        assert_eq!(
            m.seen(HOST, B, |m| matches!(m, Message::LeaseRequest { .. })),
            1
        );
        // Gerakan fisik selagi terkunci juga bukan klaim.
        m.motion(B, 50, 0);
        assert_eq!(m.holders(B), [Some(HOST)]);
        // Terbuka: langsung mengikuti pemegang lagi.
        m.cmd(B, CtlCmd::SetLocked(false));
        m.pump();
        assert_eq!(m.focus(B), FocusView::Peer(HOST));
        // C3: pengguna menarik pointer ke B = klaim; HOST lalu mengikuti B.
        m.cmd(B, CtlCmd::Focus(FocusTarget::Local));
        m.pump();
        assert_eq!(m.focus(B), FocusView::Local);
        assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
        assert_eq!(m.focus(HOST), FocusView::Peer(B));
        m.clean();
    }

    #[test]
    fn follow_retries_quietly_after_a_transient_suppress_failure() {
        let mut m = Mesh::new(2);
        // `set_mode(Suppress)` ditolak (Secure Input, tuts tertahan): sementara.
        m.at(B).src.reject_suppress(true);
        m.motion(HOST, 10, 0);
        assert_eq!(m.focus(B), FocusView::Local);
        assert_eq!(m.at(B).ctl.belief.holder(), Some(HOST));
        assert!(m.at(B).ctl.belief.usable(HOST), "bukan hilang keras");
        // Penyebabnya hilang: coba-ulang berikutnya (1 s) berhasil, tanpa Notice.
        m.at(B).src.reject_suppress(false);
        m.advance(ms(1100));
        assert_eq!(m.focus(B), FocusView::Peer(HOST));
        m.clean();
    }

    #[test]
    fn shared_slots_are_concurrent_and_end_with_the_right_reasons() {
        let mut m = Mesh::settled(3);
        let key5 = Btn::Key(5);
        m.input(B, KEY);
        m.input(C, Input::Down(key5));
        assert_eq!(m.at(HOST).sink.inputs(), [KEY, Input::Down(key5)]);
        // `Takeover` adalah aksi atas lease klasik: lease bersama bertahan.
        m.tgt_cmd(
            HOST,
            TgtCmd::End {
                why: EndReason::Takeover,
            },
        );
        assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 2);
        // Izin B dicabut: hanya slot B berakhir, tutsnya dilepas; C tetap jalan.
        m.tgt_cmd(
            HOST,
            TgtCmd::EndPeer {
                peer: B,
                why: EndReason::Revoked,
            },
        );
        assert_eq!(m.at(HOST).sink.inputs().last(), Some(&KEY_UP));
        assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1);
        m.motion(C, 3, 4);
        assert_eq!(
            m.at(HOST).sink.inputs().last(),
            Some(&Input::Motion { dx: 3, dy: 4 })
        );
        // `Revoked` = hilang keras: B kembali lokal dan tidak mencoba lagi.
        m.advance(ms(2500));
        assert_eq!(m.focus(B), FocusView::Local);
        assert!(!m.at(B).ctl.belief.usable(HOST));
        assert_eq!(
            m.seen(HOST, B, |m| matches!(m, Message::LeaseRequest { .. })),
            1
        );
        // Kunci layar pemegang: sisa lease bersama berakhir `Locked`.
        m.tgt_cmd(
            HOST,
            TgtCmd::End {
                why: EndReason::Locked,
            },
        );
        assert_eq!(m.at(HOST).sink.inputs().last(), Some(&Input::Up(key5)));
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        assert_eq!(m.focus(C), FocusView::Local);
        let ends: Vec<(DeviceId, EndReason)> = m
            .target_events(HOST)
            .into_iter()
            .filter_map(|e| match e {
                TargetEvent::LeaseEnded {
                    peer,
                    why,
                    shared: true,
                    ..
                } => Some((peer, why)),
                _ => None,
            })
            .collect();
        assert_eq!(ends, [(B, EndReason::Revoked), (C, EndReason::Locked)]);
        // Mouse B mengklaim (pemegang hilang keras); C, yang juga kehilangan
        // pemegang, mengikuti B.
        let at = m.clock.now() + ms(200);
        m.emit(
            B,
            Captured::Input {
                input: Input::Motion { dx: 20, dy: 0 },
                at,
            },
        );
        assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
        assert_eq!(m.focus(C), FocusView::Peer(B));
        m.clean();
    }

    #[test]
    fn holder_reannounces_when_a_follower_lease_expires_and_the_follower_returns() {
        let mut m = Mesh::settled(2);
        // Tautan senyap melewati masa lease: kedua sisi kedaluwarsa, B lokal dan
        // (bagi B) pemegangnya hilang keras.
        m.at(B).deaf = true;
        m.advance(ms(2000));
        assert_eq!(m.focus(B), FocusView::Local);
        assert!(!m.at(B).ctl.belief.usable(HOST));
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        // Pemegang mengumumkan lagi keyakinannya (epoch tetap) ...
        assert_eq!(m.at(HOST).ctl.belief.belief().epoch, 1);
        assert_eq!(m.holders(HOST), [Some(HOST)]);
        // ... sehingga B mengikuti lagi begitu tautan pulih, tanpa klaim baru.
        m.at(B).deaf = false;
        m.pump();
        assert_eq!(m.seen(B, HOST, holder_msg(HOST, 1)), 2);
        assert_eq!(m.focus(B), FocusView::Peer(HOST));
        assert_eq!(m.holders(B), [Some(HOST)]);
        m.clean();
    }

    #[test]
    fn peer_down_ends_the_shared_slot_and_releases_its_keys() {
        let mut m = Mesh::settled(2);
        m.input(B, KEY);
        m.tgt_cmd(HOST, TgtCmd::PeerDown { peer: B, gen: 1 });
        assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        assert_eq!(
            m.target_events(HOST).last(),
            Some(&TargetEvent::LeaseEnded {
                peer: B,
                gen: 1,
                why: EndReason::Error,
                shared: true
            })
        );
        // Frame susulan dari sesi itu tidak lagi di-dispatch.
        m.motion(B, 9, 9);
        assert_eq!(m.at(HOST).sink.inputs().len(), 2);
    }

    #[test]
    fn held_controls_are_not_swept_while_a_lease_is_active() {
        // Lease klasik: tuts tertahan melewati `RELEASE_RETRY` (sink nyata
        // melaporkan `cleanup_pending` selama ada kontrol tertahan).
        let mut rig = Rig::new(&[B]);
        rig.focus(B);
        rig.emit(KEY);
        for _ in 0..4 {
            rig.advance(ms(100));
        }
        assert_eq!(got(&rig.node(B).sink), [KEY]);
        rig.emit(KEY_UP);
        assert_eq!(got(&rig.node(B).sink), [KEY, KEY_UP]);

        // Lease bersama: tuts B bertahan, juga ketika pengikut lain (C) meminta
        // slot lagi; tuts B yang hidup bukan "keadaan basi" yang menolak C.
        let mut m = Mesh::settled(3);
        m.input(B, KEY);
        m.tgt_cmd(
            HOST,
            TgtCmd::EndSlot {
                peer: C,
                why: EndReason::Released,
            },
        );
        assert_eq!(m.focus(C), FocusView::Local);
        m.advance(ms(2100));
        assert_eq!(m.focus(C), FocusView::Peer(HOST));
        assert_eq!(m.at(HOST).sink.inputs(), [KEY]);
        m.input(B, KEY_UP);
        assert_eq!(m.at(HOST).sink.inputs(), [KEY, KEY_UP]);
        m.clean();
    }

    #[test]
    fn entry_move_to_does_not_bounce_off_a_receiver_that_was_already_local() {
        let mut m = Mesh::new(2);
        // B gagal follow (sementara): tetap `Local`, tepinya aktif, posisi
        // terakhirnya (kursor fisik sendiri) di tengah layar.
        m.at(B).src.reject_suppress(true);
        m.motion(HOST, 10, 0);
        m.at(B).src.reject_suppress(false);
        let pointer = |x| Captured::Pointer {
            x,
            y: 540,
            at: Instant::now(),
        };
        m.emit(B, pointer(700));
        assert_eq!(m.focus(B), FocusView::Local);
        // Mouse HOST sendiri mendorong pointer melewati tepi kanannya, ke B.
        m.emit(HOST, pointer(1889));
        m.motion(HOST, 30, 0);
        m.emit(HOST, pointer(1919));
        // `MoveTo` masuk hanya menaruh pointer di tepi kiri B: tidak memantul.
        assert_eq!(m.at(B).sink.pointer().map(|p| p.0), Some(0));
        assert_eq!(m.focus(HOST), FocusView::Peer(B));
        assert_eq!(m.focus(B), FocusView::Local);
        assert_eq!(
            m.seen(HOST, B, |m| *m
                == Message::LeaseRequest {
                    purpose: LeasePurpose::Focus
                }),
            0
        );
        assert_eq!(m.holders(B), [Some(HOST), Some(B)]);
        m.clean();
    }

    #[test]
    fn grant_queued_before_a_lock_or_revoke_does_not_outlive_it() {
        // Kunci: aktor mengirim `End { Locked }` ke thread tujuan; `SharedGrant`
        // yang antre lebih dulu di thread pengendali baru diproses SETELAHNYA.
        // `LeaseRequest` B sudah di jalan (HOST belum membacanya) ketika `end`
        // lewat di thread tujuan HOST; baru sesudahnya permintaan itu dikabulkan.
        let late_grant = |end: TgtCmd| {
            let mut m = Mesh::new(2);
            m.at(HOST).deaf = true;
            m.motion(HOST, 10, 0);
            m.tgt_cmd(HOST, end);
            m.at(HOST).deaf = false;
            m.pump();
            assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1, "slot susulan");
            assert_eq!(m.focus(B), FocusView::Peer(HOST));
            m
        };
        let why = EndReason::Locked;
        let mut m = late_grant(TgtCmd::End { why });
        m.cmd(HOST, CtlCmd::SetLocked(true));
        m.pump();
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        assert_eq!(m.focus(B), FocusView::Local);
        m.clean();

        // Izin dicabut: `EndPeer { Revoked }` mendahului, `PeerParams` menyusul.
        let why = EndReason::Revoked;
        let mut m = late_grant(TgtCmd::EndPeer { peer: B, why });
        m.cmd(
            HOST,
            CtlCmd::PeerParams {
                peer: B,
                gen: 1,
                pointer_absolute: true,
                swap_ctrl_cmd: false,
                broadcast_approved: false,
                monitors: Vec::new(),
                shared: false,
            },
        );
        m.pump();
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
        assert_eq!(m.focus(B), FocusView::Local);
        m.clean();
    }

    #[test]
    fn lifecycle_fence_orders_worker_grants_and_ignores_stale_cancel() {
        let mut mesh = Mesh::new(2);
        let until = mesh.clock.now() + ms(500);
        let request = |mesh: &mut Mesh, epoch, until| {
            let (ack, reply) = mpsc::channel();
            mesh.cmd(HOST, CtlCmd::Fence { epoch, until, ack });
            reply
        };
        let expired = mesh.clock.now();
        assert_eq!(
            request(&mut mesh, 1, expired).recv_timeout(ms(1000)),
            Ok((1, false))
        );
        assert_eq!(
            request(&mut mesh, 2, until).recv_timeout(ms(1000)),
            Ok((2, true))
        );
        mesh.cmd(HOST, CtlCmd::Unfence(1));
        mesh.cmd(HOST, CtlCmd::Focus(FocusTarget::Peer(B)));
        mesh.tgt_cmd(
            HOST,
            TgtCmd::Grant {
                peer: B,
                gen: 1,
                purpose: LeasePurpose::Focus,
                shared: false,
            },
        );
        assert!(mesh.at(HOST).ctl.router.is_local());
        assert!(lock(&mesh.at(HOST).tgt).lease.active_conn().is_none());
        mesh.cmd(HOST, CtlCmd::Unfence(2));
        mesh.cmd(
            HOST,
            CtlCmd::SharedGrant {
                peer: B,
                gen: 1,
                purpose: LeasePurpose::Follow,
            },
        );
        // The target must see the grant already sent by the controller before its fence.
        assert_eq!(
            request(&mut mesh, 3, until).recv_timeout(ms(1000)),
            Ok((3, false))
        );
        mesh.cmd(HOST, CtlCmd::Unfence(3));
    }

    #[test]
    fn lifecycle_late_target_ack_stays_with_its_epoch() {
        let mut m = Mesh::new(2);
        let target = m.at(HOST).tgt.clone();
        let pause = lock(&target);
        let until = m.clock.now() + ms(500);
        let (ack, stale) = mpsc::channel();
        m.cmd(
            HOST,
            CtlCmd::Fence {
                epoch: 1,
                until,
                ack,
            },
        );
        assert_eq!(stale.try_recv(), Err(mpsc::TryRecvError::Empty));
        m.cmd(HOST, CtlCmd::Unfence(1));
        let (ack, current) = mpsc::channel();
        m.cmd(
            HOST,
            CtlCmd::Fence {
                epoch: 2,
                until,
                ack,
            },
        );
        drop(pause);
        assert_eq!(stale.recv_timeout(ms(1000)), Ok((1, true)));
        assert_eq!(current.recv_timeout(ms(1000)), Ok((2, true)));
        m.cmd(HOST, CtlCmd::Unfence(1));
        assert_eq!(lock(&target).fence, Some(2));
        m.cmd(HOST, CtlCmd::Unfence(2));
    }

    #[test]
    fn lifecycle_rejects_shared_holder_with_follower_and_remote_follower() {
        let mut m = Mesh::settled(2);
        for host in [HOST, B] {
            let until = m.clock.now() + ms(500);
            let (ack, reply) = mpsc::channel();
            m.cmd(
                host,
                CtlCmd::Fence {
                    epoch: 1,
                    until,
                    ack,
                },
            );
            assert_eq!(reply.recv_timeout(ms(1000)), Ok((1, false)));
            m.cmd(host, CtlCmd::Unfence(1));
        }
    }

    #[test]
    fn a_classically_controlled_host_refuses_to_stop_being_holder() {
        let mut m = Mesh::settled(2);
        // B membisu: `Grant` klasik tak diminta di bawah ini tidak ia jawab.
        m.at(B).deaf = true;
        let end_shared = |m: &mut Mesh| {
            let (ack, done) = mpsc::channel();
            m.tgt_cmd(HOST, TgtCmd::EndShared { ack });
            done.recv_timeout(ms(1000))
        };
        // Lease klasik masuk yang aktif di HOST (pengendali non-bersama).
        m.tgt_cmd(
            HOST,
            TgtCmd::Grant {
                peer: B,
                gen: 1,
                purpose: LeasePurpose::Focus,
                shared: false,
            },
        );
        assert!(lock(&m.at(HOST).tgt).lease.active_conn().is_some());
        // Menahan input HOST sekarang = suntikan klasik jatuh di layar yang
        // kursornya tersembunyi: ditolak, dan para pengikut tidak diusik.
        assert_eq!(end_shared(&mut m), Ok(false));
        assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1);
        // Lease klasik berakhir: berhenti menjadi pemegang berjalan lagi.
        let why = EndReason::Takeover;
        m.tgt_cmd(HOST, TgtCmd::End { why });
        assert_eq!(lock(&m.at(HOST).tgt).shared.len(), 1);
        assert_eq!(end_shared(&mut m), Ok(true));
        assert!(lock(&m.at(HOST).tgt).shared.is_empty());
    }

    #[test]
    fn broadcast_outcomes_to_a_shared_peer_stay_classic() {
        let (ev, rx) = EvTx::channel();
        let now = Instant::now();
        let mut belief = Shared::new(HOST);
        belief.set_enabled(true, now);
        belief.peer_up(B, now);
        let holder = Belief {
            epoch: 1,
            holder: Some(B),
        };
        belief.on_holder_msg(B, holder, now);
        let quiet = |belief: &mut Shared, purpose| {
            let expired = LeaseOutcome::Expired;
            Ctl::report(&ev, belief, true, B, 1, (7, purpose), expired, now);
            match rx.try_recv() {
                Ok(Ev::Ctl(CtlEvent::LeaseOutcome { quiet, .. })) => quiet,
                _ => panic!("LeaseOutcome tidak dipancarkan"),
            }
        };
        // Lease Broadcast ke peer bersama bukan lease pointer bersama: Notice
        // dan pengeluaran anggota tetap jalan, keyakinan tidak disentuh.
        let broadcast = LeasePurpose::Broadcast { monitor: 0 };
        assert!(!quiet(&mut belief, broadcast));
        assert!(belief.usable(B));
        // Pembanding: lease `Follow` ke peer yang sama diam dan hilang keras.
        assert!(quiet(&mut belief, FOLLOW));
        assert!(!belief.usable(B));
    }
}
