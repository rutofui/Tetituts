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
use std::collections::{BTreeMap, VecDeque};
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

/// Selang `retry_releases` selagi ada tuts yang gagal dilepas (thread tujuan).
pub(crate) const RELEASE_RETRY: Duration = Duration::from_millis(100);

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
}

/// Aktor -> thread pengendali.
pub(crate) enum CtlCmd {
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
    /// Nyalakan/matikan sumber (`SetController`, `UpdateSettings.controller`).
    /// Menyalakan: `InputSource::start` di pekerja (boleh memblokir), lalu
    /// `set_chord` + `set_watchdog` (+ `LayoutApplied` ulang oleh aktor).
    SetController(bool),
    SetChord(Chord),
    /// Coba `start` ulang sumber yang berhenti `PermissionLost` (izin OS pulih).
    RestartSource,
    Shutdown,
}

/// Aktor -> thread tujuan.
pub(crate) enum TgtCmd {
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
    Grant {
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
    },
    /// Akhiri lease aktif oleh tujuan (Locked, Sleep, Takeover, Error).
    End {
        why: EndReason,
    },
    /// Akhiri hanya bila lease aktif milik `peer` (Revoked: izin/kepercayaan dicabut).
    EndPeer {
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
    LeaseStarted {
        peer: DeviceId,
        gen: u64,
        purpose: LeasePurpose,
    },
    LeaseEnded {
        peer: DeviceId,
        gen: u64,
        why: EndReason,
    },
    ApplyFailed(io::ErrorKind),
    ReleaseFailed(io::ErrorKind),
}

/// Thread -> aktor (`Ev::Ctl`).
#[derive(Debug)]
pub(crate) enum CtlEvent {
    /// Fokus router berubah (`RouterOut::FocusChanged`). Aktor memanggil
    /// `SharingHooks::on_focus_changed(old, new)` dan menyegarkan `AppState.focus`.
    Focus(FocusView),
    /// Hasil lease pengendali (untuk `last_error`/Notice/UI; router sudah diberi tahu).
    LeaseOutcome {
        peer: DeviceId,
        gen: u64,
        req: u64,
        outcome: LeaseOutcome,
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
    /// Nyalakan sumber sejak awal (`settings.controller`).
    pub start_source: bool,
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
            tgt: tgt_tx,
            controlling: controlling.clone(),
            timings: timings.clone(),
        };
        let ctl = Ctl::new(
            self_id,
            ev.clone(),
            ctl_tx,
            controlling,
            latency.clone(),
            source,
            chord,
            watchdog,
        );
        let tgt = Tgt::new(sink, local_monitors, ev, latency, timings);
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
    pub fn shutdown(&mut self) {
        self.handle.controller(CtlCmd::Shutdown);
        self.handle.target(TgtCmd::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(2);
        for t in std::mem::take(&mut self.threads) {
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            // Thread yang macet (mis. `InputSink::dispatch` tersangkut) dilepas.
            if t.is_finished() {
                let _ = t.join();
            }
        }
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

    /// Cap waktu ns untuk satu catatan: [`host_monotonic_ns`].
    pub fn now_ns() -> u64 {
        host_monotonic_ns()
    }
}

/// Jam monotonik sistem dalam ns, sama untuk semua proses di satu host (K-9;
/// bukan `Instant`, yang nilainya tak dapat dibandingkan lintas proses).
/// macOS `CLOCK_UPTIME_RAW` (basis `Instant`), Linux `CLOCK_MONOTONIC`.
/// ponytail: platform lain jatuh ke jam dinding; tambah QueryPerformanceCounter di WS-70.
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
    ending: Option<(SessionId, u64)>,
}

impl PeerCtl {
    fn params(&self) -> PeerParams {
        PeerParams {
            connection: self.gen,
            pointer_absolute: self.pointer_absolute,
            grant_timeout: self.timing.2,
            lease_lifetime: self.timing.0,
            swap_ctrl_cmd: self.swap_ctrl_cmd,
            broadcast_approved: self.broadcast_approved,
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

/// Keadaan thread pengendali. Murni terhadap waktu (`now` disuntik) agar tes
/// dapat menjalankannya serempak dengan jam manual; thread hanya memutar
/// [`ctl_main`].
pub(crate) struct Ctl {
    ev: EvTx,
    /// Pengirim ke kanal masukan sendiri (untuk pekerja `InputSource::start`).
    me: Sender<CtlIn>,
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
    chord: Chord,
    watchdog: Option<Duration>,
    peers: BTreeMap<DeviceId, PeerCtl>,
    /// Antrean anggota Broadcast: `peer -> (req, antrean)`.
    members: BTreeMap<DeviceId, (u64, TargetInput)>,
    /// Lease `Focus` yang sudah `Granted` tetapi router belum `Remote`
    /// (menunggu tuts dilepas): bila router membatalkannya karena tenggat,
    /// aktor/UI diberi `Unavailable` (K30-42).
    granted_wait: Option<(DeviceId, u64)>,
    inputs: u64,
}

impl Ctl {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        self_id: DeviceId,
        ev: EvTx,
        me: Sender<CtlIn>,
        controlling: Arc<AtomicBool>,
        latency: Option<Arc<LatencyLog>>,
        source: Box<dyn InputSource>,
        chord: Chord,
        watchdog: Option<Duration>,
    ) -> Ctl {
        let source_caps = source.caps();
        Ctl {
            ev,
            me,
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
            chord,
            watchdog,
            peers: BTreeMap::new(),
            members: BTreeMap::new(),
            granted_wait: None,
            inputs: 0,
        }
    }

    /// Tenggat terdekat: `ControllerLease` tiap peer dan router.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.peers
            .values()
            .filter_map(|p| p.lease.next_deadline())
            .chain(self.router.next_deadline())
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
            CtlIn::Cmd(c) => self.on_cmd(c, &mut q),
            CtlIn::Lease { peer, gen, item } => self.on_lease(peer, gen, item, now, &mut q),
            CtlIn::Captured { gen, item } => {
                self.captured_pending.fetch_sub(1, Ordering::AcqRel);
                self.on_captured(gen, item, &mut q);
            }
            CtlIn::SourceReady { gen, res } => self.on_source_ready(gen, res),
        }
        self.settle(&mut q, now);
        true
    }

    /// Jalankan tenggat yang jatuh tempo (`ControllerLease::tick`, `Router::tick`).
    pub(crate) fn tick(&mut self, now: Instant) {
        let mut q = VecDeque::new();
        let mut acted = false;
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
        if acted {
            self.settle(&mut q, now);
        }
    }

    // ------------------------------------------------------------ perintah

    fn on_cmd(&mut self, cmd: CtlCmd, q: &mut VecDeque<RouterIn>) {
        match cmd {
            CtlCmd::PeerUp(up) => self.peer_up(up, q),
            CtlCmd::PeerDown { peer, gen } => {
                if self.peers.get(&peer).is_some_and(|p| p.gen == gen) {
                    self.peers.remove(&peer);
                    self.members.remove(&peer);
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
            } => {
                if let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) {
                    p.pointer_absolute = pointer_absolute;
                    p.swap_ctrl_cmd = swap_ctrl_cmd;
                    p.broadcast_approved = broadcast_approved;
                    p.monitors = monitors;
                    q.push_back(RouterIn::PeerOnline {
                        peer,
                        params: p.params(),
                    });
                }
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
                if matches!(target, FocusTarget::Peer(_)) && self.capture.is_none() {
                    self.ev.ctl(CtlEvent::Unavailable {
                        action: UnavailableAction::Focus(target),
                        reason: UnavailableReason::NoSource,
                    });
                } else {
                    q.push_back(RouterIn::Focus(target));
                }
            }
            CtlCmd::BroadcastStart { members, mode } => {
                if !members.is_empty() && self.capture.is_none() {
                    self.ev.ctl(CtlEvent::Unavailable {
                        action: UnavailableAction::Broadcast,
                        reason: UnavailableReason::NoSource,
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
            CtlCmd::RestartSource => {
                if self.want_source && self.capture.is_none() && !self.starting {
                    self.start_source();
                }
            }
            CtlCmd::Shutdown => {}
        }
    }

    fn peer_up(&mut self, up: PeerUp, q: &mut VecDeque<RouterIn>) {
        // Parameter lease tak sah: peer tidak didaftarkan, sehingga fokus ke sana
        // ditolak router (`PeerOffline`) dan lease tidak pernah dimulai.
        let Some(lease) = ControllerLease::new(up.timing) else {
            return;
        };
        if self.peers.contains_key(&up.peer) {
            self.members.remove(&up.peer);
            q.push_back(RouterIn::PeerOffline { peer: up.peer });
        }
        let p = PeerCtl {
            gen: up.gen,
            mux: up.mux,
            lease,
            pointer_absolute: up.pointer_absolute,
            swap_ctrl_cmd: up.swap_ctrl_cmd,
            broadcast_approved: up.broadcast_approved,
            monitors: up.monitors,
            timing: up.timing,
            cur: None,
            want: None,
            ending: None,
        };
        q.push_back(RouterIn::PeerOnline {
            peer: up.peer,
            params: p.params(),
        });
        self.peers.insert(up.peer, p);
    }

    // ------------------------------------------------------------ sumber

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
            self.ev.ctl(CtlEvent::Source(SourceState::Off));
        }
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
        if let Err(e) = spawned {
            self.starting = false;
            self.stop_bridge();
            self.ev
                .ctl(CtlEvent::Source(SourceState::StartFailed(e.kind())));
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
        match r {
            Ok(cap) => {
                if !self.want_source {
                    // Dimatikan selagi `start` berjalan.
                    self.stop_bridge();
                    cap.stop();
                    self.ev.ctl(CtlEvent::Source(SourceState::Off));
                    return;
                }
                // Galat di sini tidak fatal: sumber memakai chord/watchdog bawaannya.
                let _ = cap.set_chord(&self.chord);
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

    fn on_captured(&mut self, gen: u64, c: Captured, q: &mut VecDeque<RouterIn>) {
        // Sisa kiriman jembatan lama setelah sumber dimatikan/mati/diganti.
        if gen != self.source_gen || self.capture.is_none() {
            return;
        }
        match c {
            Captured::Input { .. } => {
                self.inputs += 1;
                lat(&self.latency, None, LatencyEvent::InputIn, self.inputs);
            }
            Captured::Stopped(why) => {
                // Bendera jembatan dulu: `cap.stop()` menjatuhkan pengirim.
                self.stop_bridge();
                if let Some(cap) = self.capture.take() {
                    cap.stop();
                }
                self.ev.ctl(CtlEvent::Source(SourceState::Stopped(why)));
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
                let outs = self.router.handle(input, now, probe(&self.capture));
                self.apply(outs, cancel, q, now);
                if let Some((peer, req)) = granted {
                    self.note_granted(peer, req);
                }
            }
            self.drain_members(now, q);
            if q.is_empty() {
                break;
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
                    let result = self.set_capture(mode);
                    if mode == CaptureMode::Suppress {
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
                    if let Some(c) = &self.capture {
                        // Galat `release`/`warp` tidak fatal (K30-39, H6).
                        let _ = c.release(activation, at);
                    }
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
                        }
                        FocusView::Peer(p) => {
                            if self.granted_wait.is_some_and(|(gp, _)| gp == *p) {
                                self.granted_wait = None;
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
        let mut overflow = false;
        for o in &out.send {
            let r = match o {
                Outbound::Frame(f) => p.mux.send_frame(*f),
                Outbound::Msg(m) => p.mux.send_msg(m.clone()),
            };
            overflow |= matches!(r, Err(SendError::Overflow | SendError::Backpressure));
        }
        let outcome = |ev: &EvTx, req: u64, o: LeaseOutcome| {
            ev.ctl(CtlEvent::LeaseOutcome {
                peer,
                gen,
                req,
                outcome: o,
            });
        };
        for e in out.events {
            match e {
                LE::Granted { id } => {
                    if let Some((req, _)) = p.cur {
                        lat(&self.latency, Some(id), LatencyEvent::Granted, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Granted,
                        });
                        outcome(&self.ev, req, LeaseOutcome::Granted);
                    }
                }
                LE::Ended { id, why } => {
                    if let Some((req, _)) = p.cur.take() {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Ended(why),
                        });
                        outcome(&self.ev, req, LeaseOutcome::Ended(why));
                    }
                    self.members.remove(&peer);
                }
                LE::Denied { why } => {
                    if let Some((req, _)) = p.cur.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(why),
                        });
                        outcome(&self.ev, req, LeaseOutcome::Denied(why));
                    }
                }
                LE::Expired(_) => {
                    if let Some((req, _)) = p.cur.take() {
                        lat(&self.latency, None, LatencyEvent::Expired, req);
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, req, LeaseOutcome::Expired);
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
                    if let Some((req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Expired,
                        });
                        outcome(&self.ev, req, LeaseOutcome::Expired);
                    }
                }
                LE::Held => {}
                LE::Busy => {
                    if let Some((req, _)) = p.want.take() {
                        q.push_back(RouterIn::Lease {
                            peer,
                            req,
                            event: RLease::Denied(DenyReason::Busy),
                        });
                        outcome(&self.ev, req, LeaseOutcome::Denied(DenyReason::Busy));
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
        if let Some((_, queue)) = self.members.remove(&peer) {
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
        if p.cur.map(|(r, _)| r) != Some(req) {
            return;
        }
        let was_active = p.lease.active_id();
        let out = p.lease.end(now);
        p.cur = None;
        if let Some(id) = was_active {
            p.ending = Some((id, req));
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
        if let Some((req, _)) = p.cur.take().or_else(|| p.want.take()) {
            q.push_back(RouterIn::Lease {
                peer,
                req,
                event: RLease::Expired,
            });
            self.ev.ctl(CtlEvent::LeaseOutcome {
                peer,
                gen,
                req,
                outcome: LeaseOutcome::Expired,
            });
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
        let Some(p) = self.peers.get_mut(&peer).filter(|p| p.gen == gen) else {
            return;
        };
        if let LeaseItem::Msg(Message::LeaseEnded { id, why }) = &item {
            if let Some((eid, req)) = p.ending {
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
                    self.ev.ctl(CtlEvent::LeaseOutcome {
                        peer,
                        gen,
                        req,
                        outcome: LeaseOutcome::Ended(*why),
                    });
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

/// Keadaan thread tujuan: `TargetLease` + `InputSink`. Murni terhadap waktu
/// seperti [`Ctl`].
pub(crate) struct Tgt {
    sink: Box<dyn InputSink>,
    lease: TargetLease,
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
    ) -> Tgt {
        Tgt {
            sink,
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
                            LeasePurpose::Focus => None,
                        };
                        lat(&self.latency, Some(id), LatencyEvent::Granted, gen);
                        self.emit(TargetEvent::LeaseStarted { peer, gen, purpose });
                    }
                }
                LE::Ended { id, why } => {
                    if let Some((peer, gen)) = self.owner {
                        lat(&self.latency, Some(id), LatencyEvent::Ended, gen);
                        self.emit(TargetEvent::LeaseEnded { peer, gen, why });
                    }
                    self.chosen = None;
                }
                LE::ApplyFailed(kind) => self.emit(TargetEvent::ApplyFailed(kind)),
                LE::ReleaseFailed(kind) => self.report_release_failed(kind),
                _ => {}
            }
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
            TgtCmd::PeerUp { peer, gen, mux } => {
                if let Some(old_gen) = self.peers.get(&peer).map(|(g, _)| *g) {
                    if old_gen != gen && self.owner.is_some_and(|(p, g)| p == peer && g == old_gen)
                    {
                        let out = self.with_apply(|l, a| l.end_conn(old_gen, EndReason::Error, a));
                        let owner = self.owner;
                        self.deliver(out, owner);
                    }
                }
                self.peers.insert(peer, (gen, mux));
            }
            TgtCmd::PeerDown { peer, gen } => {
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
            TgtCmd::Grant { peer, gen, purpose } => self.grant(peer, gen, purpose, now),
            TgtCmd::End { why } => self.end_active(why),
            TgtCmd::EndPeer { peer, why } => {
                if self.lease.active_conn().is_some() && self.owner.is_some_and(|(p, _)| p == peer)
                {
                    self.end_active(why);
                }
            }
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
                }
                self.sink.set_monitors(&monitors);
                self.monitors = monitors;
            }
            TgtCmd::Shutdown => {}
        }
    }

    /// Samakan `TargetLease` dengan waktu lease sesi peer (hanya bila menganggur).
    fn sync_timing(&mut self, peer: DeviceId, gen: u64) {
        let wanted = lock(&self.timings)
            .get(&peer)
            .filter(|(g, _)| *g == gen)
            .map(|(_, t)| *t)
            // Tak diketahui: masa terpanjang yang sah (pelepasan tetap <= 1,5 s).
            .unwrap_or(LEASE_SLOW_DEFAULT);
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
        if self.sink.cleanup_pending() {
            if let Some((_, mux)) = self.peers.get(&peer) {
                let _ = mux.send_msg(Message::LeaseDenied {
                    why: DenyReason::Busy,
                });
            }
            return;
        }
        if let LeasePurpose::Broadcast { monitor } = purpose {
            if usize::from(monitor) >= self.monitors.len() {
                if let Some((_, mux)) = self.peers.get(&peer) {
                    let _ = mux.send_msg(Message::LeaseDenied {
                        why: DenyReason::Unsupported,
                    });
                }
                return;
            }
        }
        self.sync_timing(peer, gen);
        self.purpose = Some(purpose);
        let out = self.lease.request(gen, now);
        self.deliver(out, Some((peer, gen)));
    }

    fn on_lease(&mut self, peer: DeviceId, gen: u64, item: LeaseItem, now: Instant) {
        // Aturan 1: hanya frame dari koneksi pemilik lease aktif.
        let LeaseItem::Frame(frame) = item else {
            return;
        };
        if self.lease.active_conn() != Some(gen) || self.owner != Some((peer, gen)) {
            return;
        }
        if let Frame::Input { seq, .. } = frame {
            self.seq = seq;
        }
        let out = self.with_apply(|l, a| l.on_frame(frame, now, a));
        let owner = self.owner;
        self.deliver(out, owner);
    }

    pub(crate) fn tick(&mut self, now: Instant) {
        if self.lease.next_deadline().is_some_and(|d| now >= d) {
            let out = self.with_apply(|l, a| l.tick(now, a));
            let owner = self.owner;
            self.deliver(out, owner);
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
        if self.sink.cleanup_pending() {
            if let Err(e) = self.sink.finish_cleanup() {
                self.report_release_failed(e.kind());
            }
        }
        self.next_retry = None;
    }

    fn reschedule(&mut self, now: Instant) {
        let pending = self.lease.has_pending_releases() || self.sink.cleanup_pending();
        if pending {
            self.next_retry.get_or_insert(now + RELEASE_RETRY);
        } else {
            self.next_retry = None;
            self.release_failed = false;
        }
    }

    fn shutdown(&mut self) {
        self.end_active(EndReason::Error);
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
}

/// Kebijakan grant. Urutan pemeriksaan (alasan pertama yang gagal dipakai):
/// sesi tidak siap/sink tak dapat dipakai -> `Unsupported`; izin (`control` untuk
/// `Focus`, `control` DAN `broadcast` untuk `Broadcast`) -> `NoPermission`;
/// `Broadcast` dengan monitor di luar daftar -> `Unsupported`; terkunci/tidur
/// -> `Locked`; jeda ambil alih -> `TakenOver`; mengendalikan pihak lain -> `Busy`.
/// Lease lain yang masih aktif -> `Busy` oleh `TargetLease::request` sendiri.
pub(crate) fn grant_policy(ctx: &GrantCtx) -> Result<(), DenyReason> {
    if !ctx.session_ready || !ctx.sink_usable {
        return Err(DenyReason::Unsupported);
    }
    let permitted = match ctx.purpose {
        LeasePurpose::Focus => ctx.allow_control,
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
    }

    impl Rig {
        fn new(ids: &[DeviceId]) -> Rig {
            let clock = ManualClock::new();
            let (ev, cev) = EvTx::channel();
            let (me, rx) = mpsc::channel();
            let (source, src) = ScriptedSource::pair(
                SourceCaps {
                    pointer_observe: true,
                    barriers: false,
                },
                Vec::new(),
            );
            let controlling = Arc::new(AtomicBool::new(false));
            let ctl = Ctl::new(
                HOST,
                ev,
                me,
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
                Box::new(sink),
                vec![
                    info("t0", 0, 0, 1920, 1080, true),
                    info("t1", 1920, 0, 1920, 1080, false),
                ],
                tev_tx,
                None,
                self.timings.clone(),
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
}
