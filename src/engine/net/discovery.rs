//! Penemuan LAN, BLE dan Tailscale, pembaruan rute dan diagnosis di pekerja.

use super::*;

impl Net {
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
            return Ok(());
        }
        if self.browse.is_some() {
            return Ok(());
        }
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
                        if !ev.net(NetEvent::Lan(change)) {
                            return;
                        }
                    }
                    Ok(None) => thread::sleep(poll),
                    Err(e) => {
                        ev.net(NetEvent::LanStopped(e.kind()));
                        return;
                    }
                }
            }
        })
        .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        self.browse = Some(stop);
        Ok(())
    }

    /// `BrowseBle(on)`: selama `Adapters.ble` kosong (`attach_ble` tak dipanggil) ->
    /// `Err(belum_tersedia)`. Selain itu `BleTransport::browse` di thread transport;
    /// kandidat -> `NetEvent::BleFound`. Berhenti membuang kandidat BLE.
    /// Iklan (peripheral) dan `connect` ada di `set_listening`/dial/pairing.
    pub fn browse_ble(&mut self, on: bool) -> Result<(), EngineError> {
        let Some(ble) = self.ble.clone() else {
            return Err(EngineError::not_available());
        };
        if !on {
            if let Some(stop) = self.ble_browse.take() {
                stop.store(true, Ordering::SeqCst);
                ble.host.post(|t| {
                    let (tx, _rx) = mpsc::channel();
                    let _ = t.browse(false, tx);
                });
            }
            self.ble_cands.clear();
            return Ok(());
        }
        if self.ble_browse.is_some() {
            return Ok(());
        }
        if self.down {
            return Err(EngineError::stopped());
        }
        let (tx, rx) = mpsc::channel::<BleCandidate>();
        let ev = self.ev.clone();
        let err_ev = ev.clone();
        ble.host.post(move |t| {
            if let Err(e) = t.browse(true, tx) {
                err_ev.net(NetEvent::BleStopped(e.kind()));
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        spawn_named("tetituts-ble-browse", move || {
            while !flag.load(Ordering::Relaxed) {
                match rx.recv_timeout(ACCEPT_POLL * 5) {
                    Ok(found) => {
                        if !ev.net(NetEvent::BleFound(found)) {
                            return;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .map_err(|e| EngineError::new("gagal_penemuan", e.kind().to_string()))?;
        self.ble_browse = Some(stop);
        Ok(())
    }

    /// Terapkan `NetEvent::BleFound`; `true` bila daftar kandidat berubah. Hanya selama
    /// `BrowseBle` hidup; id yang tidak membentuk `ble://<id>` sah dibuang.
    pub fn apply_ble_found(&mut self, found: BleCandidate) -> bool {
        if self.ble_browse.is_none() || !routes::valid_ble_id(&found.id) {
            return false;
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

    /// Browse/iklan BLE berhenti sendiri (galat platform): lepas keadaan browse.
    pub fn apply_ble_stopped(&mut self) {
        if let Some(stop) = self.ble_browse.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.ble_cands.clear();
    }

    /// `ProbeTailscale`: pekerja `tailscale::status()` -> `NetEvent::Tailscale`.
    pub fn probe_tailscale(&mut self) {
        let ev = self.ev.clone();
        let cli = self.init_tuning.tailscale_cli.clone();
        let _ = spawn_named("tetituts-tailscale", move || {
            ev.net(NetEvent::Tailscale(match cli {
                Some(cli) => tailscale::status_with(&cli, tailscale::STATUS_TIMEOUT),
                None => tailscale::status(),
            }));
        });
    }

    /// Selang probe otomatis (`NetTuning::tailscale_auto`).
    pub fn tailscale_auto(&self) -> Option<Duration> {
        self.init_tuning.tailscale_auto
    }

    /// Jabat tangan diagnosis memakai ALPN `pair/1` (menerima sertifikat server mana
    /// pun); ia membuktikan layanan Tetituts menjawab, bukan identitas peer.
    pub fn diagnose(&mut self, endpoint: String) {
        let cx = self.dial_cx();
        let _ = spawn_named("tetituts-diagnose", move || {
            let mut handshake = |stream: TcpStream, _addr: SocketAddr| -> io::Result<()> {
                let _ = stream.set_nodelay(true);
                connect_pairing(stream, &cx.identity, cx.timeout)
                    .map(|_| ())
                    .map_err(io_of)
            };
            let steps = netdiag::diagnose(
                &endpoint,
                DEFAULT_PORT,
                &DiagOptions::default(),
                &mut handshake,
            );
            cx.ev.net(NetEvent::Diagnosis { endpoint, steps });
        });
    }

    /// Terapkan `DiscoveryChange`; kembalikan `true` bila kandidat berubah. Iklan ber-`id8`
    /// milik sendiri dibuang (`DiscoveredPeer::is_self`). Iklan yang `id8`-nya cocok
    /// dengan peer tepercaya (`trusted_id8`: id8 -> DeviceId) menambah alamat ke
    /// `RouteBook` (`replace_source(.., Lan, ..)`); dial tetap dipaku sertifikat
    /// (`connect_trusted`), jadi `id8` yang tak terautentikasi tidak berbahaya.
    /// Hanya berlaku selama `BrowseLan` hidup (event terlambat setelah berhenti diabaikan).
    /// ponytail: `Removed` tidak mencabut alamat LAN dari `RouteBook` (alamat basi
    /// diganti `replace_source` pada penampakan berikutnya atau diusir batas 8).
    pub fn apply_lan_change(
        &mut self,
        change: DiscoveryChange,
        trusted_id8: &BTreeMap<String, DeviceId>,
    ) -> bool {
        if self.browse.is_none() {
            return false;
        }
        let seen_id8 = match &change {
            DiscoveryChange::Upsert(found) => {
                if found.is_self(&self.own_id8) {
                    return false;
                }
                found.id8.clone()
            }
            DiscoveryChange::Removed(_) => None,
        };
        let changed = self.lan.apply(change);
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
        if !targets.is_empty() {
            self.routes.replace_source(peer, RouteSource::Lan, targets);
        }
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
        let running = status.state == TailscaleState::Running;
        self.tailscale = Some(status);
        if running {
            self.sync_tailscale_routes();
        }
    }

    /// Alamat tailnet (IP atau nama MagicDNS) yang sudah diautentikasi untuk `peer`
    /// (lihat [`Net::apply_tailscale`]).
    fn tailscale_bound(&self, peer: DeviceId) -> Option<TailscaleBind> {
        [self.routes.last_ok(peer), self.routes.active_target(peer)]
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
            .filter(|n| !n.ips.is_empty())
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
                        nodes.iter().filter(|n| n.online && !taken(n)).collect();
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
            if direct.is_some() {
                self.routes.set_tailscale_direct(id, direct);
            }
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
            }
        });
        lan.chain(ts).chain(ble).collect()
    }
}
