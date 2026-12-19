use super::*;
use crate::engine::api::{DataDialer, HookHost};
use crate::link::{ControlBinding, SendError};
use crate::ports::{ClipCaps, ClipMeta, ClipRead, ClipWriteError, ClipboardBackend};
use crate::testkit::MemoryClipboard;
use std::any::Any;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Weak;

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
    pub drop_folder: Option<(DeviceId, OfferId, PathBuf)>,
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
            drop_folder: None,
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
                caps: crate::proto::Caps::CLIP_TEXT | crate::proto::Caps::CLIP_FILES,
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
}

impl HookHost for MockHost {
    fn take_drop_folder(&mut self, peer: DeviceId, offer: OfferId) -> Option<PathBuf> {
        self.drop_folder
            .take_if(|(p, o, _)| *p == peer && *o == offer)
            .map(|(_, _, dir)| dir)
    }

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
