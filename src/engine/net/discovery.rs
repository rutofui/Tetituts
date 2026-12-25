//! Penemuan LAN, BLE dan Tailscale, pembaruan rute dan diagnosis di pekerja.

use super::*;
use crate::engine::api::{DiagCode, DiagStatus};

/// The pairing handshake establishes reachability even before the devices
/// know each other. Only a completed local pairing can confirm the identity.
/// Checking a connection never starts pairing or modifies the trust store.
fn identity_step(trust: &TrustStore, certificate: Option<&[u8]>) -> DiagStep {
    let Some(der) = certificate else {
        return DiagStep::new(
            "trust",
            DiagStatus::Skipped,
            "No computer identity to check",
            0,
        );
    };
    let started = Instant::now();
    let pending = trust
        .trusted_cert(der)
        .and_then(|id| trust.snapshot().get(&id).map(|p| p.pending));
    let elapsed = started.elapsed().as_millis() as u64;
    let (message, advice) = match pending {
        Some(false) => return DiagStep::new(
            "trust", DiagStatus::Ok, "The computer’s identity matches a completed local pairing.", elapsed,
        ),
        Some(true) => (
            "Pairing is still pending",
            "Finish pairing on both computers, then check again.",
        ),
        None => (
            "This computer does not recognize the computer at this address",
            "If you expected a paired computer, check the address first. To add a computer, select Connect a computer on it and compare the codes on both screens.",
        ),
    };
    netdiag::Diagnosis {
        code: DiagCode::UntrustedPeer,
        advice: advice.into(),
    }
    .into_step("trust", message.into(), elapsed)
}

impl Net {
    pub(in crate::engine) fn direct_for(&self, remote: Option<SocketAddr>) -> Option<bool> {
        let ip = remote?.ip().to_canonical();
        let status = self.tailscale.as_ref()?;
        if status.state != TailscaleState::Running {
            return None;
        }
        status
            .peers
            .iter()
            .find(|n| n.online && n.ips.contains(&ip))?
            .direct
    }

    pub fn discovery_view(&self) -> DiscoveryView {
        self.discovery
    }

    pub fn current_lan(&self, token: &Arc<AtomicBool>) -> bool {
        self.browse
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, token))
    }

    pub fn lan_stopped(&mut self, token: &Arc<AtomicBool>) -> bool {
        if !self.current_lan(token) {
            return false;
        }
        let _ = self.browse_lan(false);
        self.discovery.lan_interrupted = true;
        true
    }

    pub fn background_lan(&self) -> bool {
        self.init_tuning.background_lan
    }

    /// `BrowseLan(on)`: mulai/hentikan `LanBrowser` + thread poll (`lan_poll`) ->
    /// `NetEvent::Lan`. Berhenti membuang kandidat LAN.
    pub fn browse_lan(&mut self, on: bool) -> Result<(), EngineError> {
        if !on {
            if let Some(stop) = self.browse.take() {
                stop.store(true, Ordering::SeqCst);
            }
            self.lan = LanCandidates::new();
            self.discovery.lan_interrupted = false;
            return Ok(());
        }
        if self.browse.is_some() {
            return Ok(());
        }
        let result = self.start_lan();
        self.discovery.lan_interrupted = result.is_err();
        result
    }

    // A fresh daemon starts with the initial mDNS query interval. Keep an
    // existing subscription until its replacement starts successfully.
    pub fn refresh_lan(&mut self) -> Result<(), EngineError> {
        if self.browse.is_none() {
            return self.browse_lan(true);
        }
        if !self.lan.is_empty()
            || self
                .last_lan_refresh
                .is_some_and(|last| last.elapsed() < Duration::from_secs(2))
        {
            return Ok(());
        }
        self.start_lan()?;
        self.last_lan_refresh = Some(Instant::now());
        Ok(())
    }

    fn start_lan(&mut self) -> Result<(), EngineError> {
        if self.down {
            return Err(EngineError::stopped());
        }
        let browser = LanBrowser::start()
            .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ev, poll) = (self.ev.clone(), self.init_tuning.lan_poll);
        // Thread dilepas (bukan di `threads`): `LanBrowser::drop` bisa menunggu daemon.
        spawn_named("tetituts-lan-poll", move || {
            while !flag.load(Ordering::Relaxed) {
                match browser.poll() {
                    Ok(Some(change)) => {
                        if !ev.net(NetEvent::Lan(flag.clone(), change)) {
                            return;
                        }
                    }
                    Ok(None) => thread::sleep(poll),
                    Err(_) => {
                        ev.net(NetEvent::LanStopped(flag));
                        return;
                    }
                }
            }
        })
        .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        if let Some(previous) = self.browse.replace(stop) {
            previous.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    /// `ProbeTailscale`: pekerja `tailscale::status()` -> `NetEvent::Tailscale`.
    pub fn probe_tailscale(&mut self) -> Result<(), EngineError> {
        if self.down {
            return Err(EngineError::stopped());
        }
        // Manual and periodic requests share one bounded CLI invocation.
        if self.discovery.tailscale_checking {
            return Ok(());
        }
        let ev = self.ev.clone();
        let cli = self.init_tuning.tailscale_cli.clone();
        spawn_named("tetituts-tailscale", move || {
            ev.net(NetEvent::Tailscale(match cli {
                Some(cli) => tailscale::status_with(&cli, tailscale::STATUS_TIMEOUT),
                None => tailscale::status(),
            }));
        })
        .map_err(|e| {
            EngineError::new(
                "gagal_penemuan",
                format!("Could not check Tailscale ({}). Try again.", e.kind()),
            )
        })?;
        self.discovery.tailscale_checking = true;
        Ok(())
    }

    /// Selang probe otomatis (`NetTuning::tailscale_auto`).
    pub fn tailscale_auto(&self) -> Option<Duration> {
        self.init_tuning.tailscale_auto
    }

    /// Check service reachability and report the local pairing match separately.
    pub fn diagnose(&mut self, endpoint: String, request_id: Option<u64>) -> io::Result<()> {
        static WORKERS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(|| Slots::new(2));
        let permit = WORKERS.try_acquire().ok_or(io::ErrorKind::WouldBlock)?;
        let identity = self.identity.clone();
        let trust = self.trust.clone();
        let timeout = self.init_tuning.handshake_timeout;
        let ev = self.ev.clone();
        spawn_named("tetituts-diagnose", move || {
            let _permit = permit;
            let mut certificate = None;
            let mut handshake = |stream: TcpStream, _addr: SocketAddr| -> io::Result<()> {
                let _ = stream.set_nodelay(true);
                let (_, cert) = connect_pairing(stream, &identity, timeout).map_err(io_of)?;
                certificate = Some(cert);
                Ok(())
            };
            let mut steps = netdiag::diagnose(
                &endpoint,
                DEFAULT_PORT,
                &DiagOptions::default(),
                &mut handshake,
            );
            steps.push(identity_step(
                &trust,
                certificate.as_ref().map(|cert| cert.as_ref()),
            ));
            ev.net(NetEvent::Diagnosis {
                endpoint,
                request_id,
                steps,
            });
        })?;
        Ok(())
    }

    /// Terapkan `DiscoveryChange`; kembalikan `true` bila kandidat berubah. Iklan ber-`id8`
    /// milik sendiri dibuang (`DiscoveredPeer::is_self`). Iklan yang `id8`-nya cocok
    /// dengan peer tepercaya (`trusted_id8`: id8 -> DeviceId) menambah alamat ke
    /// `RouteBook` (`replace_source(.., Lan, ..)`); dial tetap dipaku sertifikat
    /// (`connect_trusted`), jadi `id8` yang tak terautentikasi tidak berbahaya.
    /// Hanya berlaku selama `BrowseLan` hidup (event terlambat setelah berhenti diabaikan).
    pub fn apply_lan_change(
        &mut self,
        change: DiscoveryChange,
        trusted_id8: &BTreeMap<String, DeviceId>,
    ) -> bool {
        if self.browse.is_none() {
            return false;
        }
        let fullname = match &change {
            DiscoveryChange::Upsert(found) => &found.fullname,
            DiscoveryChange::Removed(fullname) => fullname,
        };
        let previous_id8 = self
            .lan
            .iter()
            .find(|candidate| candidate.fullname == *fullname)
            .and_then(|candidate| candidate.id8.clone());
        let seen_id8 = match &change {
            DiscoveryChange::Upsert(found) => {
                if found.is_self(&self.own_id8) {
                    return false;
                }
                if let Some(&peer) = found.id8.as_ref().and_then(|id| trusted_id8.get(id)) {
                    for &addr in &found.addresses {
                        self.lan_retry.remove(&(peer, addr));
                    }
                }
                found.id8.clone()
            }
            DiscoveryChange::Removed(_) => None,
        };
        let changed = self.lan.apply(change);
        // A withdrawal or a reassigned service name changes the old
        // device's route set, including the case of its final address.
        if changed && previous_id8 != seen_id8 {
            if let Some(id8) = previous_id8 {
                if let Some(&peer) = trusted_id8.get(&id8) {
                    self.refresh_lan_routes(peer, &id8);
                }
            }
        }
        if let Some(id8) = seen_id8 {
            if let Some(&peer) = trusted_id8.get(&id8) {
                self.refresh_lan_routes(peer, &id8);
            }
        }
        changed
    }

    /// Tautkan rute LAN yang sudah ditemukan ketika peer baru dipercaya.
    pub fn refresh_lan_routes(&mut self, peer: DeviceId, id8: &str) {
        let targets: Vec<_> = self
            .lan
            .iter()
            .filter(|found| found.id8.as_deref() == Some(id8))
            .flat_map(|found| found.addresses.iter().map(|a| RouteTarget::Ip(*a)))
            .collect();
        self.routes.replace_source(peer, RouteSource::Lan, targets);
    }

    /// Simpan status Tailscale lalu (hanya bila `Running`) isi rute `Tailscale` tiap peer
    /// tepercaya (urutan coba LAN -> manual -> Tailscale -> BLE dari `RouteBook`).
    ///
    /// Pencocokan node tailnet dengan peer TIDAK dipercaya dari keluaran CLI (nama node
    /// dikendalikan pihak lain). Node "terikat" ke peer hanya bila IP tailnet-nya adalah rute
    /// yang SUDAH berhasil diautentikasi untuk peer itu (`last_ok`/rute aktif: sesi TLS dengan
    /// sertifikat ter-pin, dial atau masuk). Peer terikat mendapat satu target: IP itu. Peer
    /// belum terikat mendapat paling banyak `MAX_TAILSCALE_TARGETS` node online yang belum
    /// terikat ke peer lain (nama node sama dengan nama peer lebih dulu, sisanya bergilir tiap
    /// putaran); dial tetap `connect_trusted` (pin sertifikat), jadi node yang salah hanya
    /// gagal dial dan tidak pernah lolos sebagai peer.
    /// ponytail: tebakan port = port rute IP lain peer itu, cadangan `DEFAULT_PORT`.
    pub fn apply_tailscale(&mut self, status: TailscaleStatus) {
        self.discovery.tailscale_checking = false;
        self.discovery.tailscale_revision = self.discovery.tailscale_revision.wrapping_add(1);
        self.tailscale = Some(status);
        self.sync_tailscale_routes();
    }

    /// Alamat tailnet (IP atau nama MagicDNS) yang sudah diautentikasi untuk `peer`
    /// (lihat [`Net::apply_tailscale`]).
    fn tailscale_bound(&self, peer: DeviceId) -> Option<TailscaleBind> {
        // For a short name, only the authenticated socket can identify a
        // tailnet node. A matching name alone cannot establish trust.
        if let Some(RouteTarget::Ip(addr)) = lock(&self.dial_targets).get(&peer) {
            if routes::is_tailscale_addr(addr.ip()) {
                return Some(TailscaleBind::Ip(addr.ip().to_canonical()));
            }
        }
        [self.routes.active_target(peer), self.routes.last_ok(peer)]
            .into_iter()
            .flatten()
            .find_map(|t| match t {
                RouteTarget::Ip(a) if routes::is_tailscale_addr(a.ip()) => {
                    Some(TailscaleBind::Ip(a.ip()))
                }
                RouteTarget::Host { host, .. } => {
                    let norm = host.trim_end_matches('.').to_ascii_lowercase();
                    norm.ends_with(".ts.net")
                        .then_some(TailscaleBind::Dns(norm))
                }
                _ => None,
            })
    }

    fn port_hint(&self, peer: DeviceId) -> u16 {
        self.routes
            .attempt_order(peer)
            .iter()
            .find_map(|(t, _)| match t {
                RouteTarget::Ip(a) => Some(a.port()),
                RouteTarget::Host { port, .. } => Some(*port),
                RouteTarget::Ble(_) => None,
            })
            .unwrap_or(DEFAULT_PORT)
    }

    fn sync_tailscale_routes(&mut self) {
        let Some(status) = self.tailscale.as_ref() else {
            return;
        };
        let nodes: Vec<tailscale::TsNode> = status
            .peers
            .iter()
            .filter(|n| status.state == TailscaleState::Running && n.online && !n.ips.is_empty())
            .cloned()
            .collect();
        let pick = |n: &tailscale::TsNode| -> IpAddr {
            n.ips
                .iter()
                .copied()
                .find(IpAddr::is_ipv4)
                .unwrap_or(n.ips[0])
        };
        let trusted: Vec<(DeviceId, String)> = self
            .trust
            .snapshot()
            .iter()
            .map(|(id, tp)| (*id, tp.name.to_lowercase()))
            .collect();
        let bound: BTreeMap<DeviceId, TailscaleBind> = trusted
            .iter()
            .filter_map(|(id, _)| self.tailscale_bound(*id).map(|b| (*id, b)))
            .collect();
        let taken = |n: &tailscale::TsNode| bound.values().any(|b| b.matches_node(n));
        let round = self.ts_round;
        self.ts_round = self.ts_round.wrapping_add(1);
        let mut plan: Vec<(DeviceId, Vec<RouteTarget>, Option<bool>)> = Vec::new();
        for (id, name) in &trusted {
            let port = self.port_hint(*id);
            let own = bound.get(id).and_then(|b| {
                nodes.iter().find(|n| b.matches_node(n)).map(|n| {
                    let ip = match b {
                        TailscaleBind::Ip(ip) => *ip,
                        TailscaleBind::Dns(_) => pick(n),
                    };
                    (ip, n)
                })
            });
            let (targets, direct) = match own {
                Some((ip, n)) => (vec![RouteTarget::Ip(SocketAddr::new(ip, port))], n.direct),
                None => {
                    let named = |n: &tailscale::TsNode| {
                        n.display_name().to_lowercase() == *name
                            || n.dns_name.split('.').next() == Some(name.as_str())
                    };
                    let free: Vec<&tailscale::TsNode> =
                        nodes.iter().filter(|n| !taken(n)).collect();
                    let mut order: Vec<&tailscale::TsNode> =
                        free.iter().copied().filter(|n| named(n)).collect();
                    let rest: Vec<&tailscale::TsNode> =
                        free.iter().copied().filter(|n| !named(n)).collect();
                    if !rest.is_empty() {
                        let k = (round * routes::MAX_TAILSCALE_TARGETS) % rest.len();
                        order.extend(rest[k..].iter().chain(&rest[..k]));
                    }
                    let targets = order
                        .into_iter()
                        .take(routes::MAX_TAILSCALE_TARGETS)
                        .map(|n| RouteTarget::Ip(SocketAddr::new(pick(n), port)))
                        .collect();
                    (targets, None)
                }
            };
            plan.push((*id, targets, direct));
        }
        for (id, targets, direct) in plan {
            self.routes
                .replace_source(id, RouteSource::Tailscale, targets);
            self.routes.set_tailscale_direct(id, direct);
        }
    }

    /// `AppState.me.tailscale`.
    pub fn tailscale_view(&self) -> TailscaleView {
        self.tailscale.as_ref().map_or_else(
            || TailscaleView {
                state: TailscaleState::Unknown,
                addresses: Vec::new(),
                detail: None,
            },
            TailscaleStatus::view,
        )
    }

    /// `AppState.candidates` (LAN + Tailscale + BLE), `paired_hint` dari `trusted_id8`.
    pub fn candidates(&self, trusted_id8: &BTreeMap<String, DeviceId>) -> Vec<CandidateView> {
        let lan = self.lan.iter().map(|found| CandidateView {
            name: found.name.clone(),
            addresses: found
                .addresses
                .iter()
                .map(|a| RouteTarget::Ip(*a).to_string())
                .collect(),
            source: CandidateSource::Lan,
            paired_hint: found
                .id8
                .as_ref()
                .is_some_and(|id8| trusted_id8.contains_key(id8)),
            ble_id: None,
            rssi: None,
        });
        // `paired_hint` Tailscale: node yang IP/MagicDNS-nya sudah diautentikasi untuk peer tepercaya.
        let bound: Vec<String> = self
            .trust
            .snapshot()
            .keys()
            .filter_map(|id| self.tailscale_bound(*id))
            .map(|b| b.as_candidate_addr())
            .collect();
        let ts = self
            .tailscale
            .iter()
            .flat_map(TailscaleStatus::candidates)
            .map(|mut c| {
                c.paired_hint = c.addresses.iter().any(|a| bound.contains(a));
                c
            });
        let ble = self.ble_cands.iter().map(|c| {
            let known = RouteTarget::Ble(c.id.clone());
            CandidateView {
                name: c.name.clone(),
                addresses: Vec::new(),
                source: CandidateSource::Ble,
                paired_hint: trusted_id8.values().any(|peer| {
                    self.routes
                        .attempt_order(*peer)
                        .iter()
                        .any(|(t, _)| *t == known)
                }),
                ble_id: Some(c.id.clone()),
                rssi: c.rssi,
            }
        });
        lan.chain(ts).chain(ble).collect()
    }
}
