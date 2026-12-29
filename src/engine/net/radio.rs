//! BLE discovery and advertising have separate lifetimes. A stopped worker
//! can still have events in the actor queue, so compare the subscription's
//! token before accepting either candidates or status changes.

use super::*;

// Native scanners can report each address just once per subscription. Short
// windows let a returning device appear again without running a scan all day.
const SCAN_WINDOW: Duration = Duration::from_secs(4);
const SCAN_PAUSE: Duration = Duration::from_secs(8);
const RADIO_RETRY: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct BleRecovery {
    scan: Option<Arc<AtomicBool>>,
    // End of an active window or earliest next start. Wait for the native
    // start acknowledgement before timing the window.
    at: Option<Instant>,
    blocked: bool,
    seen: Vec<String>,
    round: usize,
    pub(super) hints: BTreeMap<DeviceId, String>,
}

impl BleRecovery {
    fn current(&self, token: &Arc<AtomicBool>) -> bool {
        self.scan.as_ref().is_some_and(|s| Arc::ptr_eq(s, token))
    }

    fn match_peers(&mut self, routes: &RouteBook, peers: impl Iterator<Item = DeviceId>) {
        let mut missing = Vec::new();
        for peer in peers {
            let Some(id) = routes.ble_id(peer) else {
                continue;
            };
            if self.seen.iter().any(|s| s == id) {
                self.hints.insert(peer, id.to_owned());
            } else {
                missing.push(peer);
            }
        }
        // IDs can change. Try at most one unclaimed service per missing peer
        // and one peer per service in a window. Rotate so a nearby unrelated
        // computer cannot starve the right one. Names and RSSI prove nothing.
        self.seen.retain(|id| !routes.known_ble_id(id));
        self.seen.sort_unstable();
        let width = missing.len().max(self.seen.len());
        for (i, peer) in missing.into_iter().enumerate() {
            if let Some(id) = self.seen.get(i.wrapping_add(self.round) % width) {
                self.hints.insert(peer, id.clone());
            }
        }
        self.round = self.round.wrapping_add(1);
        self.seen.clear();
    }
}

fn failure(kind: io::ErrorKind) -> BleStatus {
    use io::ErrorKind as K;
    match kind {
        K::PermissionDenied => BleStatus::PermissionDenied,
        K::Unsupported => BleStatus::Unsupported,
        K::NotConnected | K::NotFound | K::NetworkDown | K::WouldBlock => BleStatus::Unavailable,
        K::BrokenPipe | K::Interrupted => BleStatus::Interrupted,
        _ => BleStatus::Failed,
    }
}

impl BleHost {
    fn scan(&self, ev: EvTx) -> io::Result<Arc<AtomicBool>> {
        self.subscribe(
            "tetituts-ble-browse",
            ev,
            |t, tx| t.browse(true, tx),
            |ev, flag, item| ev.net(NetEvent::BleFound(flag.clone(), item)),
        )
    }

    fn stop_scan(&self, token: Arc<AtomicBool>) {
        token.store(true, Ordering::Release);
        self.post(|t| {
            let _ = t.browse(false, mpsc::channel().0);
        });
    }

    // The native call may block on a permission sheet. Only its worker waits
    // for the result. A closed sender after a successful start means the OS
    // stopped the operation (radio powered off, disconnect, etc.).
    fn subscribe<T: Send + 'static>(
        &self,
        name: &str,
        ev: EvTx,
        start: impl FnOnce(&dyn BleTransport, Sender<T>) -> io::Result<()> + Send + 'static,
        mut receive: impl FnMut(&EvTx, &Arc<AtomicBool>, T) -> bool + Send + 'static,
    ) -> io::Result<Arc<AtomicBool>> {
        let token = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (ready, result) = mpsc::channel();
        let flag = token.clone();
        spawn_named(name, move || {
            let status = |s| ev.net(NetEvent::BleStatus(flag.clone(), s));
            let running = || !flag.load(Ordering::Acquire);
            while running() {
                match result.recv_timeout(ACCEPT_POLL) {
                    Ok(Ok(())) if running() && status(BleStatus::Active) => break,
                    Ok(Err(kind)) => {
                        status(failure(kind));
                        return;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        status(BleStatus::Interrupted);
                        return;
                    }
                    _ => return,
                }
            }
            while running() {
                match rx.recv_timeout(ACCEPT_POLL) {
                    Ok(item) => {
                        if !running() || !receive(&ev, &flag, item) {
                            return;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        status(BleStatus::Interrupted);
                        return;
                    }
                }
            }
        })?;
        let flag = token.clone();
        if !self.post(move |transport| {
            if !flag.load(Ordering::Acquire) {
                let _ = ready.send(start(transport, tx).map_err(|e| e.kind()));
            }
        }) {
            token.store(true, Ordering::Release);
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(token)
    }
}

impl Net {
    pub fn detach_ble(&mut self) {
        self.stop_ble_recovery();
        let _ = self.browse_ble(false);
        self.stop_ble_advert();
        if let Some(ble) = self.ble.take() {
            ble.close_all();
        }
    }

    pub fn current_ble_dial(&self, peer: DeviceId) -> bool {
        self.ble.as_ref().is_some_and(|ble| {
            lock(&ble.dialed)
                .get(&peer)
                .is_some_and(|link| !link.is_closed())
        })
    }

    pub fn current_incoming(&self, remote: SocketAddr) -> bool {
        ble_remote_id(remote).is_none_or(|id| {
            self.ble.as_ref().is_some_and(|ble| {
                lock(&ble.incoming)
                    .get(&id)
                    .is_some_and(|link| !link.is_closed())
            })
        })
    }

    pub fn ble_view(&self) -> Option<BleView> {
        self.ble.as_ref().map(|_| self.radio)
    }

    pub(in crate::engine) fn stop_ble_recovery(&mut self) {
        if let (Some(ble), Some(token)) = (&self.ble, self.recovery.scan.take()) {
            ble.host.stop_scan(token);
        }
        self.recovery = BleRecovery::default();
    }

    pub(in crate::engine) fn has_ble_hint(&self, peer: DeviceId) -> bool {
        self.recovery.hints.contains_key(&peer)
    }

    pub(in crate::engine) fn ble_deadline(&self) -> Option<Instant> {
        self.recovery
            .at
            .into_iter()
            .chain(self.advert_retry.filter(|_| self.ble_advert.is_none()))
            .min()
    }

    // Only the actor schedules scans. Never publish these candidates or scan
    // generations to the pairing UI, or add unverified IDs to the route book.
    pub(in crate::engine) fn recover_ble(
        &mut self,
        now: Instant,
        peers: impl Iterator<Item = DeviceId>,
    ) {
        if self.advert_retry.is_some_and(|at| now >= at) && self.ble_advert.is_none() {
            self.advert_retry = Some(now + RADIO_RETRY);
            self.start_ble_advert();
        }
        let Some(ble) = &self.ble else { return };
        if self.down || self.ble_browse.is_some() {
            return;
        }
        let mut peers = peers
            .filter(|p| self.routes.ble_id(*p).is_some())
            .peekable();
        if peers.peek().is_none() {
            self.stop_ble_recovery();
            return;
        }
        let r = &mut self.recovery;
        if r.blocked || r.at.is_some_and(|at| at > now) {
            return;
        }
        let host = &ble.host;
        if let Some(token) = &r.scan {
            if r.at.is_some() {
                host.stop_scan(token.clone());
                r.scan = None;
                r.at = Some(now + SCAN_PAUSE);
                r.match_peers(&self.routes, peers);
            }
        } else {
            r.hints.clear();
            r.scan = host.scan(self.ev.clone()).ok();
            r.at = r.scan.is_none().then_some(now + RADIO_RETRY);
        }
    }

    pub fn browse_ble(&mut self, on: bool) -> Result<(), EngineError> {
        if on {
            self.stop_ble_recovery();
        }
        let Some(ble) = &self.ble else {
            return Err(EngineError::not_available());
        };
        if !on {
            if let Some(stop) = self.ble_browse.take() {
                ble.host.stop_scan(stop);
            }
            self.radio.scan = BleStatus::Idle;
            self.ble_cands.clear();
            return Ok(());
        }
        if self.down {
            return Err(EngineError::stopped());
        }
        if self.ble_browse.is_some() {
            return Ok(());
        }
        let token = ble
            .host
            .scan(self.ev.clone())
            .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        self.ble_browse = Some(token);
        self.radio.scan_id = self.radio.scan_id.wrapping_add(1);
        self.radio.scan = BleStatus::Starting;
        Ok(())
    }

    pub(in crate::engine) fn start_ble_advert(&mut self) {
        let (Some(ble), Some(listening)) = (&self.ble, &self.listening) else {
            return;
        };
        if self.ble_advert.is_some() {
            return;
        }
        let (shared, cx) = (ble.clone(), listening.cx.clone());
        // A missing peripheral role must not abort the TCP listener or a scan.
        match ble.host.subscribe(
            "tetituts-ble-listen",
            self.ev.clone(),
            |t, tx| t.advertise(true, tx),
            move |_, _, pipe| {
                if cx.stop.load(Ordering::Acquire) {
                    return false;
                }
                admit_ble(pipe, &shared, &cx);
                true
            },
        ) {
            Ok(token) => {
                self.ble_advert = Some(token);
                self.radio.advertising = BleStatus::Starting;
            }
            Err(e) => self.radio.advertising = failure(e.kind()),
        }
    }

    pub(super) fn stop_ble_advert(&mut self) {
        self.advert_retry = None;
        if let Some(stop) = self.ble_advert.take() {
            stop.store(true, Ordering::Release);
            if let Some(ble) = &self.ble {
                ble.host.post(|t| {
                    let _ = t.advertise(false, mpsc::channel().0);
                });
            }
        }
        self.radio.advertising = BleStatus::Idle;
    }

    pub fn apply_ble_status(
        &mut self,
        token: &Arc<AtomicBool>,
        status: BleStatus,
        now: Instant,
    ) -> bool {
        let blocked = matches!(status, BleStatus::PermissionDenied | BleStatus::Unsupported);
        if self.recovery.current(token) {
            if status == BleStatus::Active {
                self.recovery.at = Some(now + SCAN_WINDOW);
            } else {
                self.stop_ble_recovery();
                self.recovery.blocked = blocked;
                self.recovery.at = (!blocked).then_some(now + RADIO_RETRY);
            }
            return false;
        }
        if self
            .ble_browse
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, token))
        {
            if status != BleStatus::Active {
                let _ = self.browse_ble(false);
            }
            self.radio.scan = status;
        } else if self
            .ble_advert
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, token))
        {
            if status == BleStatus::Active {
                self.advert_retry = None;
            } else {
                let retry =
                    self.radio.advertising == BleStatus::Active || self.advert_retry.is_some();
                self.stop_ble_advert();
                self.advert_retry = (retry && !blocked).then_some(now + RADIO_RETRY);
            }
            self.radio.advertising = status;
        } else {
            return false;
        }
        true
    }

    pub fn apply_ble_found(&mut self, token: &Arc<AtomicBool>, mut found: BleCandidate) -> bool {
        if !routes::valid_ble_id(&found.id) {
            return false;
        }
        if self.recovery.current(token) {
            let seen = &mut self.recovery.seen;
            if seen.len() < MAX_BLE_CANDIDATES && !seen.contains(&found.id) {
                seen.push(found.id);
            }
            return false;
        }
        if !self
            .ble_browse
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, token))
        {
            return false;
        }
        // Local names are untrusted advertisement data. Never let control
        // characters or empty names disguise another device in the picker.
        found
            .name
            .retain(|c| !crate::engine::settings::invalid_device_name_char(c));
        let name = found.name.trim();
        found.name = name[..name.floor_char_boundary(proto::MAX_NAME_BYTES)]
            .trim_end()
            .to_owned();
        if found.name.is_empty() {
            found.name = "Computer on Bluetooth".into();
        }
        if let Some(old) = self.ble_cands.iter_mut().find(|c| c.id == found.id) {
            let changed = *old != found;
            *old = found;
            return changed;
        }
        if self.ble_cands.len() >= MAX_BLE_CANDIDATES {
            self.ble_cands.remove(0);
        }
        self.ble_cands.push(found);
        true
    }
}
