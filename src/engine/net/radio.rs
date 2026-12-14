//! BLE discovery and advertising have separate lifetimes. A stopped worker
//! can still have events in the actor queue, so compare the subscription's
//! token before accepting either candidates or status changes.

use super::*;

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

    pub fn browse_ble(&mut self, on: bool) -> Result<(), EngineError> {
        let Some(ble) = &self.ble else {
            return Err(EngineError::not_available());
        };
        if !on {
            if let Some(stop) = self.ble_browse.take() {
                stop.store(true, Ordering::Release);
                ble.host.post(|t| {
                    let _ = t.browse(false, mpsc::channel().0);
                });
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
            .subscribe(
                "tetituts-ble-browse",
                self.ev.clone(),
                |t, tx| t.browse(true, tx),
                |ev, flag, item| ev.net(NetEvent::BleFound(flag.clone(), item)),
            )
            .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        self.ble_browse = Some(token);
        self.radio.scan_id = self.radio.scan_id.wrapping_add(1);
        self.radio.scan = BleStatus::Starting;
        Ok(())
    }

    pub(super) fn start_ble_advert(&mut self) {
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

    pub fn apply_ble_status(&mut self, token: &Arc<AtomicBool>, status: BleStatus) -> bool {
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
            if status != BleStatus::Active {
                self.stop_ble_advert();
            }
            self.radio.advertising = status;
        } else {
            return false;
        }
        true
    }

    pub fn apply_ble_found(&mut self, token: &Arc<AtomicBool>, mut found: BleCandidate) -> bool {
        if !self
            .ble_browse
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, token))
            || !routes::valid_ble_id(&found.id)
        {
            return false;
        }
        // Local names are untrusted advertisement data. Never let control
        // characters or empty names disguise another device in the picker.
        found.name.retain(|c| !c.is_control() && !matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
        let name = found.name.trim();
        found.name = name[..name.floor_char_boundary(proto::MAX_NAME_BYTES)]
            .trim_end()
            .to_owned();
        if found.name.is_empty() {
            found.name = "Bluetooth device".into();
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
