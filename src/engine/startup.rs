//! Memuat profil dan merakit port, pekerja, serta state awal aktor.

use super::*;

fn pending_remaining(now: u64, added_at: u64) -> Duration {
    if added_at == 0 || added_at > now {
        return Duration::ZERO;
    }
    PENDING_TTL.saturating_sub(Duration::from_secs(now - added_at))
}

#[test]
fn pending_after_restart_keeps_only_the_remaining_ttl() {
    assert_eq!(pending_remaining(1000, 401), Duration::from_secs(1));
    for t in [0, 400, 1001] {
        assert_eq!(pending_remaining(1000, t), Duration::ZERO);
    }
}

/// Bangun aktor beserta adaptornya tanpa menjalankan utas aktor (tes memanggil metodenya langsung).
pub(super) fn build(
    cfg: EngineConfig,
    identity: Identity,
    adapters: Adapters,
    store: Box<dyn Store>,
    env: EngineEnv,
) -> io::Result<(Engine, EvTx, Receiver<EngineEvent>)> {
    let persisted = store.load()?;
    let (out_tx, out_rx) = mpsc::channel::<EngineEvent>();

    let (trust, mut dropped) = load_trust(&persisted.peers);
    if trust.remove(&identity.fingerprint()).is_some() {
        dropped += 1;
    }
    if dropped > 0 {
        let _ = out_tx.send(EngineEvent::Notice {
            code: notice::PEERS_CORRUPT,
            message: format!(
                "Removed {dropped} invalid entries from the list of paired computers."
            ),
        });
    }
    let settings = effective_settings(persisted.settings, &cfg);
    let mut layout = persisted.layout.unwrap_or_else(LayoutDoc::empty);
    layout::recover_meta(&mut layout, env.clock.unix_ms());

    let id = identity.fingerprint();
    let identity = Arc::new(identity);
    let (mut ev, ev_rx) = EvTx::channel();
    cfg.diagnostics.configure(&settings);
    ev.diagnostics = cfg.diagnostics.clone();
    #[cfg(any(test, feature = "testkit"))]
    {
        ev.buffered_pair_confirms = env.buffered_pair_confirms;
    }
    let clock = env.clock;
    {
        let waker = ev.waker();
        clock.on_advance(Box::new(move || waker()));
    }

    let Adapters {
        sink,
        mut source,
        monitors,
        clipboard,
        session,
        permissions,
        power,
        ble,
    } = adapters;

    // Watcher OS lewat thread penerus (adaptor menulis ke `Sender`, kita meneruskan ke aktor).
    {
        let (tx, rx) = mpsc::channel::<()>();
        monitors.watch(tx);
        let ev = ev.clone();
        std::thread::Builder::new()
            .name("tetituts-watch-mon".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    if !ev.os(OsEvent::MonitorsChanged) {
                        break;
                    }
                }
            })?;
    }
    let awaiting_session = session.requires_initial_state();
    {
        let (tx, rx) = mpsc::channel::<SessionEvent>();
        session.watch(tx);
        let ev = ev.clone();
        std::thread::Builder::new()
            .name("tetituts-watch-sess".into())
            .spawn(move || {
                while let Ok(e) = rx.recv() {
                    if !ev.os(OsEvent::Session(e)) {
                        break;
                    }
                }
            })?;
    }

    let mut local_monitors = monitors.monitors().unwrap_or_default();
    local_monitors.truncate(MAX_MONITORS);
    clamp_monitor_ids(&mut local_monitors);

    #[cfg(feature = "dev-hooks")]
    let (watchdog, latency) = (
        cfg.hooks.capture_max_secs.map(Duration::from_secs),
        cfg.hooks
            .latency_log
            .as_deref()
            .and_then(|p| control::LatencyLog::open(p).ok()),
    );
    #[cfg(not(feature = "dev-hooks"))]
    let (watchdog, latency) = (None, None);

    let log = cfg.diagnostics.clone();
    source.set_tap_observer(Arc::new(move |event| log.record(Diagnostic::Tap(event))));
    let ctl = Control::spawn(ControlInit {
        self_id: id,
        sink,
        source,
        local_monitors: local_monitors.clone(),
        chord: settings.chord.clone(),
        watchdog,
        latency,
        edge_hold: cfg.edge_hold,
        start_source: source_runs(&settings),
        shared_pointer: shared_mode(&settings),
        shared_only: shared_only(&settings),
        ev: ev.clone(),
    })?;

    let gate = PairAcceptGate::default();
    // The initial desktop name already includes a profile suffix. An explicit
    // rename controls exactly what other computers see on the network.
    let advert_name = settings.name.clone();
    let backoff_cfg = env.net.backoff;
    let net_tuning = env.net;
    let mut net = Net::new(NetInit {
        identity: identity.clone(),
        trust: trust.clone(),
        gate: gate.clone(),
        advert_name,
        own_id8: crate::discovery::id8_of(&id),
        tuning: net_tuning.clone(),
        ev: ev.clone(),
    });
    if let Some(b) = ble {
        net.attach_ble(b);
    }
    let mut pairing = PairingFlow::new(&identity, settings.name.clone(), gate.clone());
    pairing.set_tuning(&net_tuning);

    // Entri peer hidup dari trust; alamat tersimpan ke RouteBook.
    let now = clock.now();
    let unix_secs = clock.unix_ms() / 1000;
    let mut peers = BTreeMap::new();
    for (pid, tp) in trust.snapshot().iter() {
        net.restore_addresses(*pid, &tp.addresses);
        let mut entry = PeerEntry::new(*pid, backoff_cfg);
        if tp.pending {
            let remaining = pending_remaining(unix_secs, tp.added_at);
            if remaining.is_zero() {
                trust.remove(pid);
                continue;
            }
            entry.pending_deadline = Some(now + remaining);
        }
        peers.insert(*pid, entry);
    }

    // Pengikatan pendengar: kegagalan = Notice, bukan Err.
    if settings.listening {
        if let Err(e) = net.set_listening(true, settings.port) {
            let _ = out_tx.send(EngineEvent::Notice {
                code: notice::LISTEN_FAILED,
                message: format!(
                    "Could not start listening on the configured port: {:?}",
                    e.kind()
                ),
            });
        }
    }

    let (jobs_tx, jobs_rx) = mpsc::channel();
    let os_status = permissions.status();
    cfg.diagnostics.record(Diagnostic::Permissions(os_status));
    // T1: produksi memasang kait berbagi (tes tetap boleh mengganti lewat env).
    let sharing = true;
    let hooks = env
        .hooks
        .unwrap_or_else(|| Box::new(sharing::Sharing::new(id, &cfg, &settings)));
    let mut core = Core {
        drags: Default::default(),
        settings_rev: (0, None),
        share: None,
        cfg,
        env_takeover_pause: env.takeover_pause,
        os: env.os.unwrap_or_else(local_os),
        holder: None,
        id,
        clock,
        ev: ev.clone(),
        out: out_tx,
        store,
        trust,
        capture: source_runs(&settings).then_some(api::CaptureStatus::Starting),
        settings,
        layout_profiles: layout_profiles::Profiles::load(persisted.layout_profiles, &layout),
        layout,
        peers,
        net,
        pairing,
        ctl,
        clipboard,
        monitors,
        _session: session,
        permissions,
        power,
        power_guard: None,
        awake_guard: None,
        input_at: None,
        local_monitors,
        focus: FocusView::Local,
        pending_focus_request: None,
        focus_request_finished: None,
        broadcast: None,
        broadcast_finished: 0,
        incoming: None,
        shared_incoming: BTreeMap::new(),
        shared_focus: None,
        controlled_by: None,
        session_blocks: SessionBlocks {
            screen_locked: awaiting_session,
            ..Default::default()
        },
        takeover_until: None,
        roster: Vec::new(),
        snapshot: SnapshotGate::default(),
        hook_workers: Vec::new(),
        jobs_tx,
        jobs_rx,
        last_os_poll: None,
        last_local_caps: None,
        lan_startup_until: None,
        ts_next: None,
        ts_misses: 0,
        shutting_down: false,
        gate,
        backoff_cfg,
        os_status,
        source_recovering: false,
        outgoing: BTreeMap::new(),
        peers_dirty: true,
        last_hook_tick: None,
        sharing,
        pair_peers: BTreeMap::new(),
        pair_targets: BTreeMap::new(),
    };
    core.snapshot.mark();
    let mut engine = Engine {
        lifecycle: Lifecycle::default(),
        stop_reply: None,
        core,
        hooks,
        rx: ev_rx,
    };
    if awaiting_session {
        engine.ctl_cmd(CtlCmd::SetLocked(true));
        engine.forward_to_hooks(&Cmd::ClipboardPause(true));
    }
    // The display configuration can change while the application is closed.
    if !engine.core.layout.devices.is_empty() && !engine.core.local_monitors.is_empty() {
        engine.reconcile_layout(false);
    }
    Ok((engine, ev, out_rx))
}
