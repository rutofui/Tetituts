use super::ble_io::{ble_control_io, ble_remote};
use super::dial::{ble_last, test_remap};
use super::listener::bind_on;
use super::*;
use crate::pair_sas::{encode_pair, PairMsg};
use crate::proto::MAX_PAIR_MSG_BYTES;
use std::collections::VecDeque;
use std::net::Ipv6Addr;
use std::sync::mpsc::Receiver;

#[test]
fn backoff_doubles_up_to_max_and_resets() {
    let cfg = BackoffCfg {
        min: Duration::from_millis(100),
        max: Duration::from_millis(350),
    };
    let mut b = Backoff::new(cfg);
    let t0 = Instant::now();
    assert!(b.due(t0));
    assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(100));
    assert!(!b.due(t0));
    assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(200));
    assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(350));
    assert_eq!(b.on_failure(t0), t0 + Duration::from_millis(350));
    assert_eq!(b.failures(), 4);
    b.reset();
    assert!(b.due(t0));
    assert_eq!(b.failures(), 0);
    assert_eq!(b.next_at(), None);
}

#[test]
fn lan_timeout_gets_one_early_attempt_after_hello_and_keeps_normal_failure_budget() {
    let cfg = BackoffCfg::default();
    let mut b = Backoff::new(cfg);
    let now = Instant::now();
    let lived = Duration::from_secs(6);
    b.after_session(now, lived, true);
    let retry = now + Duration::from_millis(750);
    assert!(!b.due(now));
    assert_eq!(b.next_at(), Some(retry));
    assert_eq!(b.on_failure(retry), retry + cfg.min);
    assert_eq!(b.on_failure(retry), retry + cfg.min * 2);
    b.reset();
    b.after_session(now, lived, false);
    assert_eq!(b.next_at(), Some(now + cfg.min));
    b.after_session(now, Duration::from_millis(60), true);
    assert_eq!(b.next_at(), Some(now + cfg.min * 2));
    b.after_session(now, Duration::from_secs(20), false);
    assert!(b.due(now));
    let mut fast = Backoff::new(BackoffCfg {
        min: Duration::from_millis(60),
        ..cfg
    });
    fast.after_session(now, lived, true);
    assert_eq!(fast.next_at(), Some(now + Duration::from_millis(60)));
}

#[test]
fn restored_lan_retries_a_transient_failure_only_once_and_only_for_that_link() {
    use std::io::ErrorKind as K;
    let cfg = BackoffCfg::default();
    let start = Instant::now();
    let now = start + Duration::from_millis(600);
    let mut b = Backoff::new(cfg);
    let fail = |ip: &str, kind: K| {
        (
            RouteTarget::Ip(ip.parse().unwrap()),
            dial_error_io(&kind.into()),
        )
    };
    let lan = "10.2.1.3:24832";
    let outage = [fail(lan, K::HostUnreachable)];
    b.on_failure(start);
    b.lan_restored(start);
    assert!(b.due(start));
    b.after_dial_failure(now, &outage);
    assert_eq!(b.next_at(), Some(now + Duration::from_millis(750)));
    b.after_dial_failure(now, &outage);
    assert_eq!(b.next_at(), Some(now + cfg.min));
    let mut auth = fail(lan, K::TimedOut);
    auth.1.unknown_ca = true;
    for errors in [
        vec![],
        vec![auth],
        vec![fail(lan, K::ConnectionRefused)],
        vec![fail("100.81.4.2:24832", K::TimedOut)],
        vec![fail(lan, K::TimedOut), fail(lan, K::InvalidData)],
    ] {
        b.lan_restored(start);
        b.after_dial_failure(now, &errors);
        assert_eq!(b.next_at(), Some(now + cfg.min));
    }
    b.lan_restored(start);
    let late = now + Duration::from_secs(5);
    b.after_dial_failure(late, &outage);
    assert_eq!(b.next_at(), Some(late + cfg.min));
}

#[test]
fn backoff_does_not_overflow_after_many_failures() {
    let mut b = Backoff::new(BackoffCfg::default());
    let t0 = Instant::now();
    for _ in 0..200 {
        b.on_failure(t0);
    }
    assert_eq!(b.next_at(), Some(t0 + Duration::from_secs(60)));
}

#[test]
fn inbound_route_kind_from_remote_address() {
    let lo = classify_inbound("127.0.0.1:5000".parse().unwrap());
    assert_eq!(lo.kind, RouteKind::Loopback);
    assert_eq!(lo.class, RouteClass::Fast);
    let lan = classify_inbound("192.168.1.5:5000".parse().unwrap());
    assert_eq!(lan.kind, RouteKind::Lan);
    assert_eq!(lan.class, RouteClass::Fast);
    let ts = classify_inbound("100.101.102.103:5000".parse().unwrap());
    assert_eq!(ts.kind, RouteKind::Tailscale);
    assert_eq!(ts.class, RouteClass::Slow);
}

#[test]
fn pairing_close_reasons_map_per_papan() {
    use PairingClosedReason as P;
    assert_eq!(closed_reason(CloseReason::Expired), P::Expired);
    assert_eq!(
        closed_reason(CloseReason::AttemptsExhausted),
        P::AttemptsExhausted
    );
    assert_eq!(closed_reason(CloseReason::Paired), P::Paired);
    for r in [
        CloseReason::Cancelled,
        CloseReason::Rejected,
        CloseReason::Failed,
    ] {
        assert_eq!(closed_reason(r), P::Closed);
    }
}

// ------------------------------------------------------------ tes WS-30 sub-tugas 2 dan 3

use crate::discovery::DiscoveredPeer;
use crate::engine::Ev;
use crate::proto::{MAX_PART_BYTES, MAX_PART_BYTES_SLOW};
use crate::trust::TrustedPeer;
use std::io::Read;

const WAIT: Duration = Duration::from_secs(5);

fn loopback() -> NetTuning {
    NetTuning {
        bind: BindMode::Loopback,
        advertise: false,
        tailscale_auto: None,
        ..NetTuning::default()
    }
}

struct Side {
    id: Arc<Identity>,
    trust: TrustStore,
    gate: PairAcceptGate,
    net: Net,
    rx: Receiver<Ev>,
}

impl Side {
    fn new(tuning: NetTuning) -> Side {
        let id = Arc::new(Identity::generate().expect("identitas uji"));
        let trust = TrustStore::new();
        let gate = PairAcceptGate::default();
        let (ev, rx) = EvTx::channel();
        let net = Net::new(NetInit {
            identity: id.clone(),
            trust: trust.clone(),
            gate: gate.clone(),
            advert_name: "uji".into(),
            own_id8: "00000000".into(),
            tuning,
            ev,
        });
        Side {
            id,
            trust,
            gate,
            net,
            rx,
        }
    }

    fn device(&self) -> DeviceId {
        self.id.fingerprint()
    }

    fn trusts(&self, other: &Side) {
        let peer = TrustedPeer::new(other.id.certificate().clone(), "peer", Perms::default())
            .expect("sertifikat uji");
        self.trust.insert(peer);
    }

    fn listen(&mut self) -> SocketAddr {
        let port = self.net.set_listening(true, 0).expect("mendengar");
        SocketAddr::from(([127, 0, 0, 1], port))
    }
}

fn next_net(rx: &Receiver<Ev>, wait: Duration) -> Option<NetEvent> {
    let end = Instant::now() + wait;
    loop {
        let left = end.checked_duration_since(Instant::now())?;
        match rx.recv_timeout(left) {
            Ok(Ev::Net(event)) => return Some(event),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

fn dial_trusted(from: &Side, to: &Side, addr: SocketAddr, channel: Channel) -> Connection {
    let stream = TcpStream::connect(addr).expect("tcp");
    connect_trusted(
        stream,
        &from.id,
        &from.trust,
        to.device(),
        channel,
        Duration::from_secs(2),
    )
    .expect("jabat tangan")
}

#[test]
fn rate_limiter_caps_burst_per_address_and_resets_after_window() {
    let mut limiter = RateLimiter::new(3, Duration::from_secs(10));
    let t0 = Instant::now();
    let a: IpAddr = "192.168.1.5".parse().unwrap();
    let b: IpAddr = "192.168.1.6".parse().unwrap();
    for _ in 0..3 {
        assert!(limiter.allow(a, t0));
    }
    assert!(!limiter.allow(a, t0), "koneksi ke-4 dalam jendela ditolak");
    assert!(limiter.allow(b, t0), "alamat lain tidak terpengaruh");
    assert!(!limiter.allow(a, t0 + Duration::from_secs(9)));
    assert!(
        limiter.allow(a, t0 + Duration::from_secs(10)),
        "jendela baru"
    );
    let mut one = RateLimiter::new(1, Duration::from_secs(10));
    assert!(one.allow("10.0.0.1".parse().unwrap(), t0));
    assert!(
        !one.allow("::ffff:10.0.0.1".parse().unwrap(), t0),
        "v4-mapped = alamat v4 yang sama"
    );
}

#[test]
fn separate_prefixes_keep_capacity_when_the_rate_table_is_full() {
    let now = Instant::now();
    let mut r = RateLimiter::new(1, Duration::from_secs(10));
    assert!(r.allow("fd00::1".parse().unwrap(), now));
    assert!(!r.allow("fd00::2".parse().unwrap(), now));
    for i in 0..LIMITER_CAP {
        assert!(r.allow(IpAddr::V4((i as u32).into()), now));
    }
    assert!(r.allow("fd01::1".parse().unwrap(), now));
    assert_eq!(r.seen.len(), LIMITER_CAP);
}

#[test]
fn handshake_slots_cap_at_eight_and_release() {
    let slots = Slots::new(8);
    let mut held: Vec<_> = (0..8).map(|_| slots.try_acquire().expect("slot")).collect();
    assert!(slots.try_acquire().is_none(), "ke-9 ditolak");
    held.pop();
    let again = slots.try_acquire();
    assert!(again.is_some(), "slot yang dilepas bisa dipakai lagi");
    assert!(slots.try_acquire().is_none());
}

#[test]
fn bind_on_shares_one_port_and_marks_v6_only() {
    let (listeners, port) = bind_on(Ipv4Addr::LOCALHOST, Some(Ipv6Addr::LOCALHOST), 0).unwrap();
    assert_ne!(port, 0);
    assert_eq!(listeners[0].local_addr().unwrap().port(), port);
    match listeners.get(1) {
        Some(v6) => {
            assert_eq!(v6.local_addr().unwrap().port(), port);
            assert!(socket2::SockRef::from(v6).only_v6().unwrap());
        }
        None => eprintln!("IPv6 loopback tidak tersedia: jatuh ke IPv4 saja (sah)"),
    }
    let (only4, _) = bind_on(Ipv4Addr::LOCALHOST, None, 0).unwrap();
    assert_eq!(only4.len(), 1);
}

#[test]
fn address_changes_and_errors_belong_to_one_listener_even_on_the_same_port() {
    let mut side = Side::new(loopback());
    let port = side.listen().port();
    let net = &mut side.net;
    let first = net.listening.as_ref().unwrap().cx.stop.clone();
    let now = Instant::now();
    let ips = vec![format!("10.4.2.1:{port}")];
    assert!(net.current_listener(&first));
    assert!(!net.update_addresses(&first, ips.clone(), now));
    assert_eq!(net.local_addresses(), ips);
    assert!(!net.update_addresses(&first, ips.clone(), now));
    assert!(!net.update_addresses(&first, vec![], now));
    assert!(net.update_addresses(&first, ips.clone(), now));
    net.set_listening(false, port).unwrap();
    assert!(first.load(Ordering::Acquire));
    assert!(!net.current_listener(&first));
    assert!(net.local_addresses().is_empty());
    net.set_listening(true, port).unwrap();
    assert!(!net.current_listener(&first));
    assert!(!net.update_addresses(&first, ips, now));
    assert!(net.local_addresses().is_empty());
}

#[test]
fn a_returning_lan_waits_for_discovery_only_before_a_fallback() {
    let mut side = Side::new(loopback());
    let port = side.listen().port();
    let net = &mut side.net;
    let token = net.listening.as_ref().unwrap().cx.stop.clone();
    net.browse = Some(Arc::new(AtomicBool::new(false)));
    let bluetooth = [1; 32];
    let overlay = [2; 32];
    let local = [3; 32];
    let saved = [4; 32];
    net.add_manual(bluetooth, RouteTarget::Ble("ble-1".into()));
    net.add_manual(overlay, "100.70.1.2:24832".parse().unwrap());
    net.add_manual(local, "127.0.0.1:24832".parse().unwrap());
    net.add_manual(saved, "192.168.1.9:24832".parse().unwrap());
    let now = Instant::now();
    let addresses = vec![format!("10.4.2.1:{port}")];
    assert!(!net.update_addresses(&token, vec![], now));
    assert_eq!(net.lan_ready_at(bluetooth, now, None), now);
    assert!(net.update_addresses(&token, addresses.clone(), now));
    let until = now + Duration::from_millis(2500);
    assert_eq!(net.lan_ready_at(bluetooth, now, None), until);
    assert_eq!(net.lan_ready_at(overlay, now, None), until);
    assert_eq!(net.lan_ready_at(saved, now, None), now);
    assert_eq!(net.lan_ready_at(local, now, None), now);
    // Staggered interface notifications must not keep extending the wait.
    let later = now + Duration::from_secs(1);
    assert!(net.update_addresses(&token, vec![format!("10.4.2.2:{port}")], later));
    assert_eq!(net.lan_ready_at(bluetooth, later, None), until);
    let trusted = [("aabbccdd".to_owned(), bluetooth)].into();
    let change = DiscoveryChange::Upsert(found("a._t.", "10.4.2.8:24832", Some("aabbccdd")));
    assert!(net.apply_lan_change(change, &trusted));
    assert_eq!(net.lan_ready_at(bluetooth, later, None), later);
    assert_eq!(net.lan_ready_at(overlay, until, None), until);
    net.browse_lan(false).unwrap();
    assert_eq!(net.lan_ready_at(overlay, later, None), later);
}

#[test]
fn a_lan_wait_ends_on_link_loss_or_listener_replacement() {
    let mut side = Side::new(loopback());
    let port = side.listen().port();
    let net = &mut side.net;
    let token = net.listening.as_ref().unwrap().cx.stop.clone();
    net.browse = Some(Arc::new(AtomicBool::new(false)));
    let peer = [1; 32];
    net.add_manual(peer, RouteTarget::Ble("ble-1".into()));
    let now = Instant::now();
    let addresses = vec![format!("10.4.2.1:{port}")];
    // The initial list is not a network change, including on a port rebind.
    assert!(!net.update_addresses(&token, addresses.clone(), now));
    assert_eq!(net.lan_ready_at(peer, now, None), now);
    for _ in 0..2 {
        assert!(!net.update_addresses(&token, vec![], now));
        assert_eq!(net.lan_ready_at(peer, now, None), now);
        assert!(net.update_addresses(&token, addresses.clone(), now));
        assert!(net.lan_ready_at(peer, now, None) > now);
    }
    net.set_listening(false, port).unwrap();
    net.set_listening(true, port).unwrap();
    assert!(!net.update_addresses(&token, addresses, now));
    assert_eq!(net.lan_ready_at(peer, now, None), now);
}

#[test]
fn failed_rebind_keeps_old_listener_and_drop_releases_the_port() {
    let mut side = Side::new(loopback());
    let old = side.listen();
    let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = occupied.local_addr().unwrap().port();
    assert!(side.net.set_listening(true, port).is_err());
    assert_eq!(side.net.listening_port(), Some(old.port()));
    assert!(std::net::TcpListener::bind(old).is_err());
    drop(side);
    std::net::TcpListener::bind(old).unwrap();
}

#[test]
fn listening_is_idempotent_and_off_refuses_new_connections() {
    let mut s = Side::new(loopback());
    let port = s.net.set_listening(true, 0).unwrap();
    assert_ne!(port, 0);
    assert_eq!(s.net.listening_port(), Some(port));
    assert_eq!(s.net.set_listening(true, 0).unwrap(), port);
    assert_eq!(s.net.set_listening(true, port).unwrap(), port);
    TcpStream::connect(("127.0.0.1", port)).expect("menerima");
    s.net.set_listening(false, 0).unwrap();
    assert_eq!(s.net.listening_port(), None);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    let again = s.net.set_listening(true, 0).unwrap();
    assert_ne!(again, 0);
    s.net.shutdown();
    s.net.shutdown();
    assert!(s.net.set_listening(true, 0).is_err(), "setelah shutdown");
}

#[test]
fn silent_peers_hold_at_most_eight_slots_and_hit_the_deadline() {
    let mut s = Side::new(NetTuning {
        handshake_timeout: Duration::from_millis(600),
        ..loopback()
    });
    let addr = s.listen();
    let started = Instant::now();
    let mut conns: Vec<TcpStream> = (0..9)
        .map(|_| TcpStream::connect(addr).expect("tcp"))
        .collect();
    thread::sleep(Duration::from_millis(200));
    let mut byte = [0u8; 1];
    // Ke-9 dijatuhkan segera (kuota 8); 8 pertama masih ditahan (lawan diam).
    conns[8]
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    match conns[8].read(&mut byte) {
        Ok(0) => {}
        Err(e)
            if !matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) => {}
        other => panic!("sambungan ke-9 harus ditutup, dapat {other:?}"),
    }
    conns[0]
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let held = conns[0].read(&mut byte);
    assert!(
        matches!(&held, Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)),
        "sambungan pertama masih ditahan: {held:?}"
    );
    // Tenggat jabat tangan menutup lawan diam.
    for conn in conns.iter_mut().take(8) {
        conn.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        loop {
            match conn.read(&mut byte) {
                Ok(_) => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    assert!(
                        started.elapsed() < Duration::from_millis(2500),
                        "tenggat tidak ditegakkan"
                    );
                }
                Err(_) => break,
            }
        }
    }
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "ditutup sebelum tenggat"
    );
    // Utas pekerja melepas SlotGuard sesaat setelah menutup soket; beri waktu singkat agar deterministik di Windows.
    let deadline = Instant::now() + Duration::from_millis(500);
    while s.net.slots.used.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(s.net.slots.used.load(Ordering::SeqCst), 0, "slot dilepas");
    assert!(next_net(&s.rx, Duration::from_millis(50)).is_none());
}

#[test]
fn data_opener_is_read_within_deadline_and_sorted_by_channel() {
    let mut s = Side::new(NetTuning {
        handshake_timeout: Duration::from_millis(600),
        ..loopback()
    });
    let c = Side::new(loopback());
    s.trusts(&c);
    c.trusts(&s);
    let addr = s.listen();

    let _control = dial_trusted(&c, &s, addr, Channel::Control);
    match next_net(&s.rx, WAIT) {
        Some(NetEvent::Incoming { peer, remote, .. }) => {
            assert_eq!(peer, c.device());
            assert!(remote.ip().is_loopback());
        }
        _ => panic!("harus Incoming"),
    }

    let mut data = dial_trusted(&c, &s, addr, Channel::Data);
    data.send_data_offer([7; 16]).unwrap();
    match next_net(&s.rx, WAIT) {
        Some(NetEvent::DataConn { peer, offer, .. }) => {
            assert_eq!(peer, c.device(), "peer dari koneksi itu sendiri (K30-01)");
            assert_eq!(offer, [7; 16]);
        }
        _ => panic!("harus DataConn"),
    }

    // Tanpa pembuka sah dalam tenggat: tidak ada event, koneksi dibuang.
    let _silent = dial_trusted(&c, &s, addr, Channel::Data);
    assert!(next_net(&s.rx, Duration::from_millis(1200)).is_none());

    // Klien tak dikenal server: tidak pernah menjadi event.
    let stranger = Side::new(loopback());
    stranger.trusts(&s);
    let mut intruder = dial_trusted(&stranger, &s, addr, Channel::Data);
    let _ = intruder.send_data_offer([1; 16]);
    assert!(next_net(&s.rx, Duration::from_millis(900)).is_none());
}

fn first_ping(conn: &mut Connection) {
    let payload = msg_frame(&Message::Ping { n: 7 }).unwrap();
    conn.write_frame(&payload).unwrap();
}

#[test]
fn control_dial_returns_first_message_and_remote() {
    let mut a = Side::new(loopback());
    let mut b = Side::new(loopback());
    a.trusts(&b);
    b.trusts(&a);
    let addr = a.listen();
    b.net.restore_addresses(a.device(), &[addr.to_string()]);
    b.net.dial_control(a.device()).unwrap();
    let Some(NetEvent::Incoming { mut conn, peer, .. }) = next_net(&a.rx, WAIT) else {
        panic!("harus Incoming");
    };
    assert_eq!(peer, b.device());
    first_ping(&mut conn);
    match next_net(&b.rx, WAIT) {
        Some(NetEvent::Dialed {
            peer,
            target,
            first,
            remote,
            ..
        }) => {
            assert_eq!(peer, a.device());
            assert_eq!(target, RouteTarget::Ip(addr));
            assert_eq!(remote, Some(addr));
            assert_eq!(*first, Message::Ping { n: 7 });
        }
        _ => panic!("harus Dialed"),
    }
}

#[test]
fn rejected_certificate_surfaces_unknown_ca() {
    let mut a = Side::new(loopback());
    let mut b = Side::new(loopback());
    b.trusts(&a); // a TIDAK mempercayai b
    let addr = a.listen();
    b.net.restore_addresses(a.device(), &[addr.to_string()]);
    b.net.dial_control(a.device()).unwrap();
    match next_net(&b.rx, WAIT) {
        Some(NetEvent::DialFailed { peer, errors, .. }) => {
            assert_eq!(peer, a.device());
            assert_eq!(errors.len(), 1);
            assert!(errors[0].1.unknown_ca, "{:?}", errors[0].1);
            b.net.note_dial_failed(peer, &errors);
        }
        _ => panic!("harus DialFailed"),
    }
    // Tanpa alamat sama sekali: gagal tanpa galat per alamat.
    b.net.dial_control([9; 32]).unwrap();
    match next_net(&b.rx, WAIT) {
        Some(NetEvent::DialFailed { errors, .. }) => assert!(errors.is_empty()),
        _ => panic!("harus DialFailed"),
    }
}

/// alert `unknown_ca` polos sebelum server terverifikasi (penyerang di rute)
/// tidak boleh ditandai `unknown_ca` (yang akan menghapus entri `pending`).
#[test]
fn plaintext_unknown_ca_before_server_auth_is_not_trusted() {
    use std::io::{Read, Write};
    let a = Side::new(loopback());
    let mut b = Side::new(loopback());
    b.trusts(&a);
    let fake = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = fake.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut s, _) = fake.accept().unwrap();
        let mut buf = [0u8; 512];
        let _ = s.read(&mut buf); // ClientHello
        s.write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x30])
            .unwrap();
        thread::sleep(Duration::from_millis(200));
    });
    b.net.restore_addresses(a.device(), &[addr.to_string()]);
    b.net.dial_control(a.device()).unwrap();
    match next_net(&b.rx, WAIT) {
        Some(NetEvent::DialFailed { peer, errors, .. }) => {
            assert_eq!(peer, a.device());
            assert_eq!(errors.len(), 1);
            assert!(!errors[0].1.unknown_ca, "{:?}", errors[0].1);
        }
        _ => panic!("harus DialFailed"),
    }
    server.join().unwrap();
}

fn ts_status(nodes: &[(&str, &str, bool)]) -> TailscaleStatus {
    let peers: Vec<String> = nodes
        .iter()
        .enumerate()
        .map(|(i, (name, ip, online))| {
            format!(r#""n{i}":{{"HostName":"{name}","TailscaleIPs":["{ip}"],"Online":{online}}}"#)
        })
        .collect();
    let json = format!(
        r#"{{"BackendState":"Running","Self":{{"HostName":"saya","TailscaleIPs":["100.64.0.1"],"Online":true}},"Peer":{{{}}}}}"#,
        peers.join(",")
    );
    tailscale::parse_status(json.as_bytes()).expect("status tiruan")
}

fn ts_targets(net: &Net, peer: DeviceId) -> Vec<RouteTarget> {
    net.routes
        .attempt_order(peer)
        .into_iter()
        .filter(|(_, s)| *s == RouteSource::Tailscale)
        .map(|(t, _)| t)
        .collect()
}

fn route_engines() -> (crate::engine::Engine, crate::engine::Engine) {
    use crate::engine::tests::pairing_engine;
    let (mut a, _) = pairing_engine();
    let (mut b, _) = pairing_engine();
    let (left, right) = (a.core.net.identity.clone(), b.core.net.identity.clone());
    for (engine, other) in [(&mut a, right), (&mut b, left)] {
        engine.core.trust.insert(
            TrustedPeer::new(other.certificate().clone(), "paired", Perms::default()).unwrap(),
        );
        engine.entry_mut(other.fingerprint());
    }
    (a, b)
}

#[test]
fn automatic_routes_with_a_legacy_peer_upgrade_only_after_verified_ip_checks() {
    use crate::testkit::{net::TcpRelay, FakeBle};
    let (mut a, mut b) = route_engines();
    let peer = b.core.id;
    // Suppress MULTI_ROUTE and outgoing IP on the receiver. Its loopback
    // listener still accepts normal control and data, as a v2 peer does.
    b.core.net.init_tuning.bluetooth_control_only = true;
    let port = b.core.net.set_listening(true, 0).unwrap();
    let ip = TcpRelay::start(SocketAddr::from(([127, 0, 0, 1], port))).unwrap();
    let radio = FakeBle::new();
    b.core.net.attach_ble(radio.transport("receiver"));
    a.core.net.attach_ble(radio.transport("client"));
    a.core
        .net
        .add_manual(peer, RouteTarget::Ble("fake-ble-0".into()));
    let mut wait = |a: &mut crate::engine::Engine, want: RouteKind, budget| {
        let start = Instant::now();
        loop {
            for e in [&mut *a, &mut b] {
                while let Ok(event) = e.rx.try_recv() {
                    e.handle_ev(event);
                }
                e.tick(e.now());
            }
            let route = a
                .core
                .exposed(&peer)
                .and_then(|s| a.core.net.socket_route(peer, s.remote));
            if route.is_some_and(|r| r.kind == want) && b.core.exposed(&a.core.id).is_some() {
                break;
            }
            assert!(start.elapsed() < budget, "wanted {want:?}, got {route:?}");
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&mut a, RouteKind::Ble, WAIT);
    assert!(!a.core.peers[&peer]
        .last_hello
        .as_ref()
        .unwrap()
        .caps
        .contains(proto::Caps::MULTI_ROUTE));
    a.core.net.add_manual(peer, RouteTarget::Ip(ip.addr()));
    wait(&mut a, RouteKind::Loopback, Duration::from_secs(12));
    assert!(ip.accepted() >= 3);
    assert!(a.core.peers[&peer].paths.ready().is_empty());
    ip.refuse(true);
    ip.cut();
    wait(&mut a, RouteKind::Ble, WAIT);
    assert!(a.finish());
    assert!(b.finish());
}

// Drive two actual actors. Only the tailnet socket addresses are emulated:
// both TCP streams use independent loopback relays, with the same TLS and
// standby mux as production. The third link uses the in-memory GATT radio.
#[test]
fn simultaneous_routes_survive_lan_then_tailnet_failure_without_a_redial() {
    use crate::engine::Engine;
    use crate::testkit::{net::TcpRelay, FakeBle, PipeOpts};

    let (mut a, mut b) = route_engines();
    let (client, server) = (a.core.id, b.core.id);
    let port = b.core.net.set_listening(true, 0).unwrap();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let lan = TcpRelay::start(addr).unwrap();
    let tailnet = TcpRelay::start(addr).unwrap();
    let ts = SocketAddr::new("100.111.22.33".parse().unwrap(), tailnet.addr().port());
    test_remap::set(ts, tailnet.addr());
    let radio = FakeBle::new();
    // Failover ranks the spares by one measured reply each. An instant radio
    // would win as soon as a busy test machine held a tailnet reply for 20 ms.
    radio.set_pipe_opts(PipeOpts {
        delay: Duration::from_millis(100),
        ..PipeOpts::default()
    });
    b.core.net.attach_ble(radio.transport("server"));
    a.core.net.attach_ble(radio.transport("client"));
    a.core.net.add_manual(server, RouteTarget::Ip(lan.addr()));
    a.core.net.add_manual(server, RouteTarget::Ip(ts));
    a.core
        .net
        .add_manual(server, RouteTarget::Ble("fake-ble-0".into()));

    let step = |engine: &mut Engine| {
        while let Ok(mut event) = engine.rx.try_recv() {
            if let Ev::Net(NetEvent::Incoming { conn, remote, .. }) = &mut event {
                if conn.is_standby() && remote.ip().is_loopback() {
                    // The only incoming TCP standby in this scenario is
                    // the simulated tailnet client.
                    remote.set_ip("100.111.22.34".parse().unwrap());
                }
            }
            engine.handle_ev(event);
        }
        engine.tick(engine.now());
    };
    let state = |engine: &Engine, peer| {
        let entry = &engine.core.peers[&peer];
        let active = engine
            .core
            .exposed(&peer)
            .and_then(|l| engine.core.net.socket_route(peer, l.remote))
            .map(|r| r.kind);
        (active, entry.paths.ready())
    };
    let mut wait = |want, count, budget| {
        let start = Instant::now();
        loop {
            step(&mut a);
            step(&mut b);
            let left = state(&a, server);
            let right = state(&b, client);
            if [&left, &right]
                .iter()
                .all(|(kind, spare)| *kind == Some(want) && spare.len() == count)
            {
                break;
            }
            assert!(
                start.elapsed() < budget,
                "wanted {want:?}, got {left:?}, {right:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait(RouteKind::Loopback, 2, Duration::from_secs(12));
    assert_eq!(lan.open_connections(), 1);
    assert_eq!(tailnet.open_connections(), 1);
    let tcp = tailnet.accepted();
    let ble = radio.connections_made();
    lan.refuse(true);
    lan.cut();
    wait(RouteKind::Tailscale, 1, Duration::from_secs(3));
    assert_eq!(tailnet.accepted(), tcp);
    tailnet.refuse(true);
    tailnet.cut();
    wait(RouteKind::Ble, 0, Duration::from_secs(3));
    assert_eq!(radio.connections_made(), ble);
    assert!(a.finish());
    assert!(b.finish());
}

#[test]
fn reconnect_tries_rediscovered_lan_before_remembered_tailnet() {
    use crate::testkit::net::TcpRelay;
    let mut host = Side::new(loopback());
    let mut guest = Side::new(loopback());
    host.trusts(&guest);
    guest.trusts(&host);
    let peer = host.device();
    let direct = host.listen();
    let relay = TcpRelay::start(direct).unwrap();
    let ts = SocketAddr::new("100.99.77.22".parse().unwrap(), relay.addr().port());
    test_remap::set(ts, relay.addr());
    let fallback = RouteTarget::Ip(ts);
    guest
        .net
        .routes
        .add(peer, fallback.clone(), RouteSource::Tailscale);
    let stale = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let old = stale.local_addr().unwrap();
    drop(stale);
    for (lan, want) in [(old, fallback.clone()), (direct, RouteTarget::Ip(direct))] {
        guest
            .net
            .routes
            .replace_source(peer, RouteSource::Lan, vec![RouteTarget::Ip(lan)]);
        guest.net.dial_control(peer).unwrap();
        let Some(NetEvent::Incoming { mut conn, .. }) = next_net(&host.rx, WAIT) else {
            panic!("incoming")
        };
        first_ping(&mut conn);
        let Some(NetEvent::Dialed { target, .. }) = next_net(&guest.rx, WAIT) else {
            panic!("dialed")
        };
        assert_eq!(target, want);
        guest.net.note_connected(peer, Some(&target), None);
        guest.net.note_disconnected(peer, None);
    }
    assert_eq!(relay.accepted(), 1);
}

#[test]
fn saved_private_lan_address_precedes_tailnet_even_without_mdns() {
    let mut guest = Side::new(loopback());
    let peer = [4; 32];
    let tail = "100.70.1.2:24832";
    let lan = "192.168.1.8:24832";
    guest
        .net
        .restore_addresses(peer, &[tail.into(), "203.0.113.5:24832".into(), lan.into()]);
    let mut order = guest.net.routes.attempt_order(peer);
    let now = Instant::now();
    assert_eq!(
        guest.net.promote_lan(peer, &mut order, now),
        Some(lan.parse().unwrap())
    );
    assert_eq!(order[0].0.to_string(), lan);
    assert_eq!(order[1].0.to_string(), tail);
    let mut retry = guest.net.routes.attempt_order(peer);
    assert_eq!(guest.net.promote_lan(peer, &mut retry, now), None);
    assert_eq!(retry[0].0.to_string(), tail);
}

#[test]
fn reconnect_promotion_expires_and_only_caps_the_promoted_connect() {
    use super::dial::control_connect_timeout;
    let mut guest = Side::new(loopback());
    let peer = [4; 32];
    let now = Instant::now();
    let addr: SocketAddr = "127.0.0.1:5000".parse().unwrap();
    let lan = RouteTarget::Ip(addr);
    let fallback = RouteTarget::Ip("100.99.77.23:5000".parse().unwrap());
    let order = || {
        [
            (fallback.clone(), RouteSource::Tailscale),
            (lan.clone(), RouteSource::Lan),
        ]
    };
    let promoted = guest.net.promote_lan(peer, &mut order(), now);
    assert_eq!(promoted, Some(addr));
    let normal = Duration::from_secs(6);
    let short = Duration::from_millis(250);
    assert_eq!(
        control_connect_timeout(&lan, promoted, normal),
        Duration::from_secs(1)
    );
    assert_eq!(control_connect_timeout(&lan, promoted, short), short);
    assert_eq!(control_connect_timeout(&fallback, promoted, normal), normal);
    assert_eq!(guest.net.promote_lan(peer, &mut order(), now), None);
    let later = now + Duration::from_secs(180);
    assert_eq!(guest.net.promote_lan(peer, &mut order(), later), promoted);
    guest.net.note_connected(peer, Some(&lan), None);
    assert_eq!(guest.net.promote_lan(peer, &mut order(), later), promoted);
}

#[test]
fn reconnect_backs_off_after_failed_lan_promotion() {
    reconnect_after_refusal(false);
}

#[test]
fn reconnect_promotes_failed_lan_again_after_fresh_advertisement() {
    reconnect_after_refusal(true);
}

fn reconnect_after_refusal(refresh: bool) {
    use crate::testkit::net::TcpRelay;
    let mut host = Side::new(loopback());
    let mut guest = Side::new(loopback());
    host.trusts(&guest);
    guest.trusts(&host);
    let peer = host.device();
    let direct = host.listen();
    let lan = TcpRelay::start(direct).unwrap();
    let tail = TcpRelay::start(direct).unwrap();
    let ts = SocketAddr::new("100.99.77.23".parse().unwrap(), tail.addr().port());
    test_remap::set(ts, tail.addr());
    let fallback = RouteTarget::Ip(ts);
    guest
        .net
        .routes
        .add(peer, fallback.clone(), RouteSource::Tailscale);
    guest.net.note_connected(peer, Some(&fallback), None);
    guest.net.note_disconnected(peer, None);
    guest.net.browse = Some(Arc::new(AtomicBool::new(false)));
    let trusted = BTreeMap::from([("aabbccdd".to_owned(), peer)]);
    let advert =
        || DiscoveryChange::Upsert(found("a._t.", &lan.addr().to_string(), Some("aabbccdd")));
    guest.net.apply_lan_change(advert(), &trusted);
    for first in [true, false] {
        lan.refuse(first);
        if !first && refresh {
            guest.net.apply_lan_change(advert(), &trusted);
        }
        guest.net.dial_control(peer).unwrap();
        let Some(NetEvent::Incoming { mut conn, .. }) = next_net(&host.rx, WAIT) else {
            panic!("incoming")
        };
        first_ping(&mut conn);
        let Some(NetEvent::Dialed { target, .. }) = next_net(&guest.rx, WAIT) else {
            panic!("dialed")
        };
        if first || !refresh {
            assert_eq!(target, fallback);
        } else {
            assert_eq!(target, RouteTarget::Ip(lan.addr()));
        }
        guest.net.note_connected(peer, Some(&target), None);
        guest.net.note_disconnected(peer, None);
    }
    assert_eq!(tail.accepted(), if refresh { 1 } else { 2 });
    assert_eq!(lan.accepted(), u64::from(refresh));
}

#[test]
fn data_uses_the_current_socket_even_for_a_short_name_and_a_cached_probe() {
    let mut side = Side::new(loopback());
    let other = Side::new(loopback());
    let peer = other.device();
    side.trusts(&other);
    let addr = "100.70.1.2:24832".parse().unwrap();
    let dns = RouteTarget::Host {
        host: "office".into(),
        port: DEFAULT_PORT,
    };
    let mut status = ts_status(&[("office", "100.70.1.2", true)]);
    status.peers[0].direct = Some(true);
    side.net.apply_tailscale(status.clone());
    side.net.add_manual(peer, dns.clone());
    let paired_hint = |net: &Net| {
        net.candidates(&BTreeMap::new())
            .into_iter()
            .find(|c| c.name == "office")
            .unwrap()
            .paired_hint
    };
    assert!(
        !paired_hint(&side.net),
        "the name alone cannot confirm pairing"
    );
    side.net.note_connected(peer, Some(&dns), Some(addr));
    assert!(
        paired_hint(&side.net),
        "the active address identifies the correct candidate"
    );
    assert_eq!(side.net.routes.last_ok(peer), Some(&dns));
    assert_eq!(
        lock(&side.net.dial_targets).get(&peer),
        Some(&RouteTarget::Ip(addr))
    );
    for (direct, class) in [
        (Some(true), RouteClass::Fast),
        (Some(false), RouteClass::Slow),
        (None, RouteClass::Slow),
    ] {
        let route = side.net.socket_route(peer, Some(addr)).unwrap();
        assert_eq!(
            (route.kind, route.direct, route.class),
            (RouteKind::Tailscale, direct, class)
        );
        status.peers[0].direct = if direct == Some(true) {
            Some(false)
        } else {
            None
        };
        side.net.apply_tailscale(status.clone());
    }
    side.net.note_disconnected(peer, None);
    assert!(side.net.socket_route(peer, Some(addr)).is_none());
    assert!(!lock(&side.net.dial_targets).contains_key(&peer));
    let local = "10.88.1.2:24832".parse().unwrap();
    side.net.note_connected(peer, Some(&dns), Some(local));
    assert!(
        !paired_hint(&side.net),
        "a changed DNS address must not inherit the hint"
    );
    let route = side.net.socket_route(peer, Some(local)).unwrap();
    assert_eq!(
        (route.kind, route.class),
        (RouteKind::Lan, RouteClass::Fast)
    );
    assert_eq!(
        lock(&side.net.dial_targets).get(&peer),
        Some(&RouteTarget::Ip(local))
    );
}

#[test]
fn route_detail_requires_a_matching_live_tailnet_address() {
    let mut side = Side::new(loopback());
    let addr: SocketAddr = "100.70.1.2:5000".parse().unwrap();
    let mut status = ts_status(&[("test", "100.70.1.2", true)]);
    for direct in [Some(false), Some(true), None] {
        status.peers[0].direct = direct;
        side.net.apply_tailscale(status.clone());
        assert_eq!(side.net.direct_for(Some(addr)), direct);
        assert_eq!(
            side.net.direct_for(Some("127.0.0.1:5000".parse().unwrap())),
            None
        );
    }
}

/// peer dipasangkan lewat LAN/manual; alamat itu gagal; probe Tailscale
/// (tiruan) memberi node tailnet -> dial berikutnya berhasil lewat tailnet, dengan
/// sertifikat ter-pin, lalu node itu terikat ke peer (rute tunggal + `paired_hint`).
#[test]
fn lan_fails_then_dial_succeeds_via_tailnet_and_binds_the_node() {
    let mut a = Side::new(loopback());
    let mut b = Side::new(loopback());
    a.trusts(&b);
    b.trusts(&a);
    let live = a.listen();
    // Alamat "LAN" lama yang kini mati (port yang sama, IP lain tidak menjawab).
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_addr = dead.local_addr().unwrap();
    drop(dead);
    b.net
        .restore_addresses(a.device(), &[dead_addr.to_string()]);
    let ts_ip: IpAddr = "100.101.102.103".parse().unwrap();
    test_remap::set(SocketAddr::new(ts_ip, dead_addr.port()), live);
    // Node lain yang juga menjalankan Tetituts (sertifikat berbeda) dicoba lebih dulu:
    // pin sertifikat menolaknya, dial lanjut ke node berikutnya.
    let mut c = Side::new(loopback());
    let impostor = c.listen();
    let other: IpAddr = "100.101.102.104".parse().unwrap();
    test_remap::set(SocketAddr::new(other, dead_addr.port()), impostor);
    b.net.apply_tailscale(ts_status(&[
        ("aaa-lain", "100.101.102.104", true),
        ("alfa", "100.101.102.103", true),
        ("mati", "100.101.102.105", false),
    ]));
    let order = b.net.routes.attempt_order(a.device());
    assert_eq!(order[0], (RouteTarget::Ip(dead_addr), RouteSource::Manual));
    let ts = ts_targets(&b.net, a.device());
    assert_eq!(
        ts,
        vec![
            RouteTarget::Ip(SocketAddr::new(other, dead_addr.port())),
            RouteTarget::Ip(SocketAddr::new(ts_ip, dead_addr.port())),
        ],
        "hanya node online; urutan setelah manual"
    );
    b.net.dial_control(a.device()).unwrap();
    let Some(NetEvent::Incoming { mut conn, peer, .. }) = next_net(&a.rx, WAIT) else {
        panic!("harus Incoming");
    };
    assert_eq!(peer, b.device());
    first_ping(&mut conn);
    let target = match next_net(&b.rx, WAIT) {
        Some(NetEvent::Dialed { peer, target, .. }) => {
            assert_eq!(peer, a.device());
            target
        }
        _ => panic!("harus Dialed lewat tailnet"),
    };
    assert_eq!(
        target,
        RouteTarget::Ip(SocketAddr::new(ts_ip, dead_addr.port()))
    );
    b.net.note_connected(a.device(), Some(&target), None);
    // Probe berikutnya: node terikat = satu-satunya target Tailscale peer itu.
    b.net.apply_tailscale(ts_status(&[
        ("aaa-lain", "100.101.102.104", true),
        ("alfa", "100.101.102.103", true),
    ]));
    assert_eq!(ts_targets(&b.net, a.device()), vec![target.clone()]);
    let cands = b.net.candidates(&BTreeMap::new());
    let hint = |ip: &str| {
        cands
            .iter()
            .find(|c| c.addresses.first().map(String::as_str) == Some(ip))
            .map(|c| c.paired_hint)
    };
    assert_eq!(hint("100.101.102.103"), Some(true));
    assert_eq!(hint("100.101.102.104"), Some(false));
    // Tailscale tidak berjalan: rute tidak diubah.
    let mut stopped = ts_status(&[]);
    stopped.state = TailscaleState::Stopped;
    b.net.apply_tailscale(stopped);
    assert_eq!(ts_targets(&b.net, a.device()), vec![target]);
}

/// node yang terikat ke peer lain tidak ditawarkan ke peer belum terikat; node
/// bernama sama dengan peer didahulukan.
#[test]
fn unbound_peers_skip_nodes_bound_to_other_peers_and_prefer_matching_names() {
    let mut b = Side::new(loopback());
    let a = Side::new(loopback());
    let c = Side::new(loopback());
    b.trusts(&a);
    b.trusts(&c);
    let a_ts: SocketAddr = "100.70.0.1:24832".parse().unwrap();
    b.net
        .restore_addresses(a.device(), &[format!("last:{a_ts}")]);
    let c_name = b.trust.get(&c.device()).unwrap().name.to_lowercase();
    b.net.apply_tailscale(ts_status(&[
        ("x1", "100.70.0.9", true),
        ("x2", "100.70.0.1", true),
        (c_name.as_str(), "100.70.0.5", true),
    ]));
    assert_eq!(ts_targets(&b.net, a.device()), vec![RouteTarget::Ip(a_ts)]);
    let for_c = ts_targets(&b.net, c.device());
    assert_eq!(
        for_c,
        vec![
            RouteTarget::Ip("100.70.0.5:24832".parse().unwrap()),
            RouteTarget::Ip("100.70.0.9:24832".parse().unwrap()),
        ]
    );
}

#[test]
fn magicdns_bound_peer_updates_tailscale_direct_and_paired_hint() {
    let mut b = Side::new(loopback());
    let a = Side::new(loopback());
    b.trusts(&a);
    let magic = RouteTarget::Host {
        host: "hype-r.tailnet.ts.net".into(),
        port: DEFAULT_PORT,
    };
    b.net.add_manual(a.device(), magic.clone());
    b.net.note_connected(a.device(), Some(&magic), None);
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Slow));

    let status = tailscale::TailscaleStatus {
        state: TailscaleState::Running,
        self_node: None,
        peers: vec![tailscale::TsNode {
            host_name: "hype-r".into(),
            dns_name: "hype-r.tailnet.ts.net".into(),
            ips: vec!["100.70.0.42".parse().unwrap()],
            online: true,
            os: "windows".into(),
            direct: Some(true),
        }],
        detail: None,
    };
    b.net.apply_tailscale(status.clone());
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Fast));
    let cands = b.net.candidates(&BTreeMap::new());
    assert_eq!(cands.len(), 1);
    assert!(cands[0].paired_hint);
    let mut ambiguous = status.clone();
    ambiguous.peers[0].direct = None;
    b.net.apply_tailscale(ambiguous);
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Slow));
    b.net.apply_tailscale(status.clone());
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Fast));
    let mut offline = status.clone();
    offline.peers[0].online = false;
    b.net.apply_tailscale(offline);
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Slow));
    b.net.apply_tailscale(status);
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Fast));
    let mut stopped = ts_status(&[]);
    stopped.state = TailscaleState::Stopped;
    b.net.apply_tailscale(stopped);
    assert_eq!(b.net.route_class(a.device()), Some(RouteClass::Slow));
    assert!(ts_targets(&b.net, a.device()).is_empty());
    assert_eq!(
        b.net.routes.attempt_order(a.device()),
        [(magic, RouteSource::Manual)]
    );
}

#[test]
fn reject_incoming_delivers_bye_as_first_message() {
    let mut a = Side::new(loopback());
    let mut b = Side::new(loopback());
    a.trusts(&b);
    b.trusts(&a);
    let addr = a.listen();
    b.net.restore_addresses(a.device(), &[addr.to_string()]);
    b.net.dial_control(a.device()).unwrap();
    let Some(NetEvent::Incoming { conn, .. }) = next_net(&a.rx, WAIT) else {
        panic!("harus Incoming");
    };
    a.net.reject_incoming(conn, ByeReason::Duplicate);
    match next_net(&b.rx, WAIT) {
        Some(NetEvent::Dialed { first, .. }) => {
            assert_eq!(
                *first,
                Message::Bye {
                    why: ByeReason::Duplicate
                }
            );
        }
        _ => panic!("harus Dialed dengan Bye"),
    }
}

#[test]
fn data_dialer_picks_route_at_open_and_binds_to_the_control_session() {
    let mut a = Side::new(loopback());
    let mut b = Side::new(loopback());
    a.trusts(&b);
    b.trusts(&a);
    let addr = a.listen();
    b.net.restore_addresses(a.device(), &[addr.to_string()]);
    b.net.dial_control(a.device()).unwrap();
    let Some(NetEvent::Incoming { mut conn, .. }) = next_net(&a.rx, WAIT) else {
        panic!("harus Incoming");
    };
    first_ping(&mut conn);
    let Some(NetEvent::Dialed {
        conn: dialed,
        target,
        ..
    }) = next_net(&b.rx, WAIT)
    else {
        panic!("harus Dialed");
    };
    let nb_a = conn.into_nonblocking().unwrap();
    let nb_b = dialed.into_nonblocking().unwrap();
    let dialer = b
        .net
        .data_dialer(a.device(), nb_b.binding.clone(), RouteClass::Fast)
        .expect("dialer dibuat tanpa memeriksa rute");
    // Belum ada rute aktif: open gagal (BUKAN dialer None) dan tanpa dial.
    assert_eq!(
        dialer.open([5; 16]).err().map(|e| e.kind()),
        Some(io::ErrorKind::NotConnected)
    );
    b.net.note_connected(a.device(), Some(&target), None);
    let opener = thread::spawn(move || dialer.open([5; 16]));
    let Some(NetEvent::DataConn {
        peer,
        offer,
        conn: mut data_a,
    }) = next_net(&a.rx, WAIT)
    else {
        panic!("harus DataConn");
    };
    assert_eq!((peer, offer), (b.device(), [5; 16]));
    data_a.bind_data_with(&nb_a.binding, offer).unwrap();
    let mut data_b = opener.join().unwrap().expect("open berhasil");
    data_b.write_frame(b"halo").unwrap();
    assert_eq!(data_a.read_frame().unwrap(), b"halo");
    // Koneksi kendali putus: rute dilupakan, open berikutnya gagal.
    b.net.note_disconnected(a.device(), None);
    let again = b
        .net
        .data_dialer(a.device(), nb_b.binding.clone(), RouteClass::Fast)
        .unwrap();
    assert!(again.open([6; 16]).is_err());
}

#[test]
fn route_class_and_mux_config_follow_the_active_route() {
    let s = &mut Side::new(loopback());
    let peer = [9; 32];
    assert_eq!(s.net.mux_config(peer).part_bytes, MAX_PART_BYTES);
    let ts: SocketAddr = "100.101.102.103:5000".parse().unwrap();
    s.net.note_connected(peer, None, Some(ts));
    assert_eq!(
        s.net.active_route(peer),
        Some(PeerRoute {
            rtt_ms: None,
            direct: None,
            kind: RouteKind::Tailscale,
            class: RouteClass::Slow
        })
    );
    assert_eq!(s.net.route_class(peer), Some(RouteClass::Slow));
    let slow = s.net.mux_config(peer);
    assert_eq!(slow.part_bytes, MAX_PART_BYTES_SLOW);
    assert_eq!(
        slow.send_buffer_bytes,
        MuxConfig::for_route(RouteClass::Slow).send_buffer_bytes
    );
    assert_ne!(slow.part_bytes, MuxConfig::default().part_bytes);
    for remote in [
        "127.0.0.1:1",
        "192.168.1.5:1",
        "100.64.0.9:1",
        "[fd7a:115c:a1e0::5]:1",
    ] {
        let remote: SocketAddr = remote.parse().unwrap();
        s.net.note_connected(peer, None, Some(remote));
        assert_eq!(s.net.active_route(peer), Some(classify_inbound(remote)));
    }
    s.net.note_disconnected(peer, None);
    assert_eq!(s.net.active_route(peer), None);
    assert_eq!(s.net.mux_config(peer).part_bytes, MAX_PART_BYTES);
}

#[test]
fn addresses_persist_in_canonical_forms_per_device() {
    let mut s = Side::new(loopback());
    let (peer, other) = ([1; 32], [2; 32]);
    s.net.restore_addresses(
        peer,
        &[
            "10.0.0.5:24832".to_owned(),
            "last:192.168.1.9:24832".to_owned(),
            "bukan alamat".to_owned(),
        ],
    );
    let mut saved = s.net.persisted_addresses(peer);
    saved.sort();
    assert_eq!(saved, ["10.0.0.5:24832", "last:192.168.1.9:24832"]);
    let mut again = Side::new(loopback());
    again.net.restore_addresses(peer, &saved);
    let mut round = again.net.persisted_addresses(peer);
    round.sort();
    assert_eq!(round, saved, "simpan-muat tidak menumpuk");
    // BLE: bentuk kanonis ble://<id> (hanya last_ok yang diingat).
    let ble = RouteTarget::Ble("abc".into());
    s.net.add_manual(other, ble.clone());
    s.net.note_connected(other, Some(&ble), None);
    assert_eq!(s.net.persisted_addresses(other), ["last:ble://abc"]);
    s.net.forget(other);
    assert!(s.net.persisted_addresses(other).is_empty());
    assert!(
        s.net.persisted_addresses(peer).len() == 2,
        "peer lain tak terpengaruh"
    );
}

fn found(fullname: &str, addr: &str, id8: Option<&str>) -> DiscoveredPeer {
    DiscoveredPeer {
        fullname: fullname.into(),
        name: fullname.split('.').next().unwrap().into(),
        addresses: vec![addr.parse().unwrap()],
        id8: id8.map(str::to_owned),
    }
}

#[test]
fn lan_changes_skip_own_advert_and_unify_addresses_per_device() {
    let mut s = Side::new(loopback());
    let peer = [4; 32];
    let trusted: BTreeMap<String, DeviceId> = [("aabbccdd".to_owned(), peer)].into();
    let upsert = |p| DiscoveryChange::Upsert(p);
    // Tanpa BrowseLan, perubahan terlambat diabaikan.
    assert!(!s.net.apply_lan_change(
        upsert(found("a._t.", "192.168.1.9:24832", Some("aabbccdd"))),
        &trusted
    ));
    s.net.browse = Some(Arc::new(AtomicBool::new(false)));
    // Iklan milik sendiri (own_id8 = 00000000) dibuang.
    assert!(!s.net.apply_lan_change(
        upsert(found("self._t.", "192.168.1.2:24832", Some("00000000"))),
        &trusted
    ));
    assert!(s.net.candidates(&trusted).is_empty());
    // Dua iklan satu id8 -> dua alamat pada DeviceId yang sama.
    assert!(s.net.apply_lan_change(
        upsert(found("a._t.", "192.168.1.9:24832", Some("aabbccdd"))),
        &trusted
    ));
    assert!(s.net.apply_lan_change(
        upsert(found("b._t.", "10.1.1.1:24832", Some("aabbccdd"))),
        &trusted
    ));
    let order: Vec<RouteTarget> = s
        .net
        .routes
        .attempt_order(peer)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(order.len(), 2);
    assert!(order.contains(&RouteTarget::Ip("192.168.1.9:24832".parse().unwrap())));
    assert!(order.contains(&RouteTarget::Ip("10.1.1.1:24832".parse().unwrap())));
    // id8 yang tak dikenal tidak menyentuh RouteBook.
    assert!(s.net.apply_lan_change(
        upsert(found("c._t.", "10.9.9.9:24832", Some("11111111"))),
        &trusted
    ));
    assert!(s.net.routes.attempt_order([5; 32]).is_empty());
    let cands = s.net.candidates(&trusted);
    assert_eq!(cands.len(), 3);
    assert_eq!(cands.iter().filter(|c| c.paired_hint).count(), 2);
    assert!(cands.iter().all(|c| c.source == CandidateSource::Lan));
    assert!(s
        .net
        .apply_lan_change(DiscoveryChange::Removed("c._t.".into()), &trusted));
    s.net.browse_lan(false).unwrap();
    assert!(
        s.net.candidates(&trusted).is_empty(),
        "berhenti membuang kandidat"
    );
}

#[test]
fn replacement_lan_search_ignores_a_late_stop_from_an_old_subscription() {
    let mut side = Side::new(loopback());
    let old = Arc::new(AtomicBool::new(false));
    let new = Arc::new(AtomicBool::new(false));
    side.net.browse = Some(new.clone());
    assert!(!side.net.current_lan(&old));
    assert!(!side.net.lan_stopped(&old));
    assert!(side.net.current_lan(&new));
    assert!(!side.net.discovery_view().lan_interrupted);
    assert!(side.net.lan_stopped(&new));
    assert!(!side.net.current_lan(&new));
    assert!(side.net.discovery_view().lan_interrupted);
    side.net.browse_lan(false).unwrap();
    assert!(!side.net.discovery_view().lan_interrupted);
}

#[test]
fn repeated_tailscale_checks_share_one_worker_and_publish_each_completed_check() {
    let dir = tempfile::tempdir().unwrap();
    let mut tuning = loopback();
    tuning.tailscale_cli = Some(dir.path().join("absent"));
    let mut side = Side::new(tuning);
    for revision in 1..=2 {
        for _ in 0..20 {
            side.net.probe_tailscale().unwrap();
        }
        assert!(side.net.discovery_view().tailscale_checking);
        let Some(NetEvent::Tailscale(status)) = next_net(&side.rx, WAIT) else {
            panic!("expected Tailscale result");
        };
        side.net.apply_tailscale(status);
        let view = side.net.discovery_view();
        assert!(!view.tailscale_checking);
        assert_eq!(view.tailscale_revision, revision);
        assert!(next_net(&side.rx, Duration::from_millis(50)).is_none());
    }
}

#[test]
fn withdrawn_lan_addresses_leave_manual_and_other_services_intact() {
    let mut side = Side::new(loopback());
    side.net.browse = Some(Arc::new(AtomicBool::new(false)));
    let peer = [4; 32];
    let trusted = [("aabbccdd".to_owned(), peer)].into();
    let service = |name, address| DiscoveryChange::Upsert(found(name, address, Some("aabbccdd")));
    let ip = |addr: &str| RouteTarget::Ip(addr.parse().unwrap());
    let manual = ip("192.168.1.4:24832");
    let keep = ip("192.168.1.7:24832");
    side.net.add_manual(peer, manual.clone());
    assert!(side
        .net
        .apply_lan_change(service("a", "192.168.1.4:24832"), &trusted));
    assert!(side
        .net
        .apply_lan_change(service("b", "192.168.1.7:24832"), &trusted));
    assert!(side
        .net
        .apply_lan_change(service("c", "192.168.1.8:24832"), &trusted));
    assert!(side
        .net
        .apply_lan_change(DiscoveryChange::Removed("a".into()), &trusted));
    assert!(side
        .net
        .apply_lan_change(DiscoveryChange::Removed("c".into()), &trusted));
    assert_eq!(
        side.net.routes.attempt_order(peer),
        [
            (keep, RouteSource::Lan),
            (manual.clone(), RouteSource::Manual)
        ]
    );
    // The service name now belongs to a different device.
    assert!(side.net.apply_lan_change(
        DiscoveryChange::Upsert(found("b", "192.168.1.9:24832", Some("00001111"))),
        &trusted
    ));
    assert_eq!(
        side.net.routes.attempt_order(peer),
        [(manual, RouteSource::Manual)]
    );
}

#[test]
fn ninth_manual_address_is_refused_without_evicting() {
    let mut s = Side::new(loopback());
    let peer = [3; 32];
    let addr = |i: u8| RouteTarget::Ip(format!("10.0.0.{i}:24832").parse().unwrap());
    for i in 0..8 {
        s.net.try_add_manual(peer, addr(i)).unwrap();
    }
    let err = s.net.try_add_manual(peer, addr(99)).unwrap_err();
    assert_eq!(err.code, "alamat_manual_penuh");
    assert_eq!(err.code, ERR_MANUAL_FULL);
    s.net
        .try_add_manual(peer, addr(0))
        .expect("alamat yang sudah ada tetap sah");
    s.net.add_manual(peer, addr(99));
    let saved = s.net.persisted_addresses(peer);
    assert_eq!(saved.len(), 8);
    assert!(
        saved.contains(&"10.0.0.0:24832".to_owned()),
        "tertua tidak diusir"
    );
    assert!(!saved.contains(&"10.0.0.99:24832".to_owned()));
    s.net
        .try_add_manual([8; 32], addr(99))
        .expect("peer lain punya kuota sendiri");
}

#[test]
fn ble_and_malformed_endpoints_are_refused_early() {
    let mut s = Side::new(loopback());
    let ble = s
        .net
        .start_pair_outbound(&Endpoint::Ble("x".into()), 1)
        .unwrap_err();
    assert_eq!(ble.code, codes::NOT_AVAILABLE);
    let bad = s
        .net
        .start_pair_outbound(&Endpoint::Ip("bukan host!!".into()), 2)
        .unwrap_err();
    assert_eq!(bad.code, codes::INVALID_ARGUMENT);
    assert_eq!(
        s.net.browse_ble(true).unwrap_err().code,
        codes::NOT_AVAILABLE
    );
    assert_eq!(s.net.tailscale_view().state, TailscaleState::Unknown);
}

#[test]
fn ble_remote_marker_is_never_a_real_remote() {
    assert_eq!(ble_remote_id(ble_remote(7)), Some(7));
    for real in ["127.0.0.1:5", "192.168.1.5:7", "[::1]:7"] {
        assert_eq!(ble_remote_id(real.parse().unwrap()), None, "{real}");
    }
}

#[test]
fn replacing_an_inbound_session_preserves_the_winning_outbound_ble_link() {
    let mut s = Side::new(loopback());
    let fake = crate::testkit::FakeBle::new();
    s.net.attach_ble(fake.transport("side"));
    let peer = [9; 32];
    s.net.note_connected(peer, None, Some(ble_remote(3)));
    let ble = s.net.ble.as_ref().unwrap().clone();
    let (pipe, _other, _handle) = crate::testkit::pipe_pair(Default::default());
    let (link, _io) = ble_control_io(&ble, Box::new(pipe), LinkRole::ControlClient).unwrap();
    lock(&ble.dialed).insert(peer, link);
    s.net.note_disconnected(peer, None);
    assert!(s.net.current_ble_dial(peer));
    let target = RouteTarget::Ble("outbound".into());
    s.net.note_connected(peer, Some(&target), None);
    assert!(!s.net.current_ble_dial(peer));
    assert!(s
        .net
        .set_ble_credit_pacing(peer, CreditPacing::AwaitingHello));
    assert!(lock(&ble.live).get(&peer).unwrap().open_data().is_ok());
    s.net.note_disconnected(peer, None);
    assert!(!s
        .net
        .set_ble_credit_pacing(peer, CreditPacing::AwaitingHello));
}

#[test]
fn ble_inbound_session_records_a_slow_ble_route_without_any_address() {
    let mut s = Side::new(loopback());
    let fake = crate::testkit::FakeBle::new();
    s.net.attach_ble(fake.transport("sisi"));
    let peer = [9; 32];
    s.net.note_connected(peer, None, Some(ble_remote(3)));
    let route = s.net.active_route(peer).expect("rute aktif");
    assert_eq!(
        (route.kind, route.class),
        (RouteKind::Ble, RouteClass::Slow)
    );
    assert!(s.net.persisted_addresses(peer).is_empty());
    s.net.note_disconnected(peer, None);
    assert_eq!(s.net.active_route(peer), None);
}

#[test]
fn ble_dials_last_when_ip_targets_exist() {
    let t = |s: &str| RouteTarget::Ble(s.into());
    let ip = |s: &str| RouteTarget::Ip(s.parse().unwrap());
    let mut order = vec![
        (t("x"), RouteSource::Ble),
        (ip("10.0.0.2:1"), RouteSource::Lan),
        (t("y"), RouteSource::Ble),
        (ip("10.0.0.3:1"), RouteSource::Manual),
    ];
    ble_last(&mut order);
    let got: Vec<_> = order.into_iter().map(|(t, _)| t).collect();
    assert_eq!(got, [ip("10.0.0.2:1"), ip("10.0.0.3:1"), t("x"), t("y")]);
    // Hanya BLE: urutan tak berubah.
    let mut only = vec![(t("b"), RouteSource::Ble), (t("a"), RouteSource::Ble)];
    ble_last(&mut only);
    assert_eq!(only[0].0, t("b"));
}

/// review-WS-74-ulang-1 N-2: pemanggil `ble_last` di `dial_control`. Rute `last_ok` BLE yang
/// HIDUP (tujuan mengiklankan) tetap dicoba sesudah alamat IP.
#[test]
fn dial_control_tries_ip_before_a_remembered_ble_route() {
    let fake = crate::testkit::FakeBle::new();
    let mut a = Side::new(loopback());
    let mut b = Side::new(loopback());
    a.net.attach_ble(fake.transport("a")); // kandidat "fake-ble-0"
    b.net.attach_ble(fake.transport("b"));
    a.trusts(&b);
    b.trusts(&a);
    let addr = a.listen(); // juga mengiklankan BLE
    thread::sleep(Duration::from_millis(200));
    let ble = RouteTarget::Ble("fake-ble-0".into());
    b.net.try_add_manual(a.device(), ble.clone()).unwrap();
    b.net.add_manual(a.device(), RouteTarget::Ip(addr));
    assert_eq!(
        b.net.routes.attempt_order(a.device())[0].0,
        ble,
        "prasyarat: last_ok BLE di depan"
    );
    b.net.dial_control(a.device()).unwrap();
    let mut conn = loop {
        match next_net(&a.rx, WAIT) {
            Some(NetEvent::Incoming { conn, .. }) => break conn,
            Some(_) => {}
            None => panic!("harus Incoming"),
        }
    };
    first_ping(&mut conn);
    let target = loop {
        match next_net(&b.rx, WAIT) {
            Some(NetEvent::Dialed { target, .. }) => break target,
            Some(_) => {}
            None => panic!("harus Dialed"),
        }
    };
    assert_eq!(target, RouteTarget::Ip(addr), "BLE didial lebih dulu");
}

#[test]
fn silent_ble_pipes_never_take_ip_handshake_slots() {
    let mut s = Side::new(NetTuning {
        ble_handshake_timeout: Duration::from_secs(3),
        ..loopback()
    });
    let fake = crate::testkit::FakeBle::new();
    let other = fake.transport("lain");
    s.net.attach_ble(fake.transport("sisi"));
    let addr = s.listen();
    // `set_listening` mem-post `advertise(true)` secara asinkron; beri waktu singkat agar siap.
    let mut pipes = Vec::new();
    for _ in 0..(BLE_HANDSHAKE_SLOTS + 6) {
        let deadline = Instant::now() + Duration::from_secs(1);
        let pipe = loop {
            match other.connect("fake-ble-1") {
                Ok(p) => break p,
                Err(e)
                    if e.kind() == io::ErrorKind::ConnectionRefused
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("pipa BLE diam: {e:?}"),
            }
        };
        pipes.push(pipe);
    }
    thread::sleep(Duration::from_millis(300));
    let ble_used = s
        .net
        .ble
        .as_ref()
        .unwrap()
        .slots
        .used
        .load(Ordering::SeqCst);
    assert_eq!(
        ble_used, BLE_HANDSHAKE_SLOTS,
        "BLE dibatasi slotnya sendiri"
    );
    assert_eq!(s.net.slots.used.load(Ordering::SeqCst), 0, "slot IP utuh");
    // Satu sumber hanya dapat memakai tiga slot meskipun BLE penuh.
    let mut conns: Vec<TcpStream> = (0..8)
        .map(|_| TcpStream::connect(addr).expect("tcp"))
        .collect();
    thread::sleep(Duration::from_millis(200));
    let mut byte = [0u8; 1];
    let last = &mut conns[0];
    last.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    assert!(
        matches!(last.read(&mut byte), Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)),
        "TCP pertama harus ditahan (diterima), bukan ditutup"
    );
    assert_eq!(s.net.slots.used.load(Ordering::SeqCst), 3);
    assert!(s.net.slots.try_acquire().is_some());
    drop(pipes);
}

#[test]
fn ble_browse_lists_advertisers_and_stops_cleanly() {
    let mut s = Side::new(loopback());
    let fake = crate::testkit::FakeBle::new();
    let other = fake.transport("lain");
    s.net.attach_ble(fake.transport("sisi"));
    let (tx, _rx) = mpsc::channel();
    other.advertise(true, tx).expect("iklan lawan");
    s.net.browse_ble(true).expect("browse");
    let (token, found) = loop {
        match next_net(&s.rx, WAIT) {
            Some(NetEvent::BleFound(token, c)) => break (token, c),
            Some(NetEvent::BleStatus(token, status)) => {
                assert!(s.net.apply_ble_status(&token, status, Instant::now()));
            }
            Some(_) => {}
            None => panic!("kandidat BLE tidak datang"),
        }
    };
    assert_eq!(s.net.ble_view().unwrap().scan, BleStatus::Active);
    assert!(s.net.apply_ble_found(&token, found.clone()));
    assert!(
        !s.net.apply_ble_found(&token, found.clone()),
        "kandidat sama = tak berubah"
    );
    let cands = s.net.candidates(&BTreeMap::new());
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].source, CandidateSource::Ble);
    assert_eq!(cands[0].ble_id.as_deref(), Some(found.id.as_str()));
    assert_eq!(cands[0].rssi, found.rssi);
    assert!(cands[0].addresses.is_empty());
    s.net.browse_ble(false).expect("berhenti");
    assert!(s.net.candidates(&BTreeMap::new()).is_empty());
    // Id yang bukan `ble://<id>` sah dibuang (spasi).
    s.net.browse_ble(true).expect("browse lagi");
    let current = s.net.ble_browse.clone().unwrap();
    assert!(!s
        .net
        .apply_ble_status(&token, BleStatus::Interrupted, Instant::now()));
    assert!(!s.net.apply_ble_found(&token, found.clone()));
    assert!(s.net.candidates(&BTreeMap::new()).is_empty());
    assert_eq!(s.net.ble_view().unwrap().scan_id, 2);
    let bad = BleCandidate {
        id: "ada spasi".into(),
        name: "x".into(),
        rssi: None,
    };
    assert!(!s.net.apply_ble_found(&current, bad));
    let mut noisy = found;
    noisy.name = format!("\u{202e}{}\n", "🎵".repeat(32));
    assert!(s.net.apply_ble_found(&current, noisy));
    assert_eq!(s.net.ble_cands[0].name, "🎵".repeat(15));
    assert!(s
        .net
        .apply_ble_status(&current, BleStatus::Interrupted, Instant::now()));
    assert!(s.net.candidates(&BTreeMap::new()).is_empty());
    assert!(s.net.ble_browse.is_none());
}

#[test]
fn bluetooth_survives_a_successful_ip_route_and_does_not_use_a_manual_slot() {
    let peer = [1; 32];
    let mut s = Side::new(loopback());
    s.net
        .restore_addresses(peer, &["last:ble://original".into()]);
    let lan: RouteTarget = "192.168.1.5:24832".parse().unwrap();
    s.net.routes.add(peer, lan.clone(), RouteSource::Lan);
    s.net.note_connected(peer, Some(&lan), None);
    let saved = s.net.persisted_addresses(peer);
    assert_eq!(saved, ["last:192.168.1.5:24832", "ble://original"]);
    let mut restored = Side::new(loopback());
    restored.net.restore_addresses(peer, &saved);
    assert_eq!(restored.net.persisted_addresses(peer), saved);
    for i in 1..=routes::MAX_MANUAL_TARGETS {
        restored
            .net
            .try_add_manual(peer, format!("10.0.0.{i}:10").parse().unwrap())
            .unwrap();
    }
    restored
        .net
        .try_add_manual(peer, RouteTarget::Ble("new".into()))
        .unwrap();
    let saved = restored.net.persisted_addresses(peer);
    assert_eq!(saved.len(), routes::MAX_MANUAL_TARGETS + 1);
    assert!(saved.iter().any(|s| s == "last:ble://new"));
    assert!(!restored.net.routes.known_ble_id("original"));
}

fn next_ble_start(side: &mut Side, now: Instant) -> Arc<AtomicBool> {
    loop {
        match next_net(&side.rx, WAIT) {
            Some(NetEvent::BleStatus(token, BleStatus::Active)) => return token,
            // The old native sender can close after the actor replaced it.
            Some(NetEvent::BleStatus(token, status)) if token.load(Ordering::Acquire) => {
                assert!(!side.net.apply_ble_status(&token, status, now));
            }
            Some(NetEvent::LocalAddresses { .. }) => {}
            _ => panic!("expected an active Bluetooth subscription"),
        }
    }
}

#[test]
fn background_discovery_yields_to_the_picker_and_ignores_old_results() {
    let mut s = Side::new(loopback());
    let radio = crate::testkit::FakeBle::new();
    let other = radio.transport("other");
    let (tx, _rx) = mpsc::channel();
    other.advertise(true, tx).unwrap();
    let id = [1; 32];
    let now = Instant::now();
    s.net
        .restore_addresses(id, &["last:ble://fake-ble-0".into()]);
    s.net.attach_ble(radio.transport("local"));
    s.net.recover_ble(now, [id].into_iter());
    let scan = next_ble_start(&mut s, now);
    assert!(!s.net.apply_ble_status(&scan, BleStatus::Active, now));
    let Some(NetEvent::BleFound(token, found)) = next_net(&s.rx, WAIT) else {
        panic!("no advertisement");
    };
    assert!(Arc::ptr_eq(&scan, &token));
    assert!(!s.net.apply_ble_found(&scan, found.clone()));
    assert!(s.net.candidates(&BTreeMap::new()).is_empty());
    assert_eq!(s.net.ble_view(), Some(BleView::default()));
    let end = s.net.ble_deadline().unwrap();
    assert!(end > now);
    s.net.recover_ble(end, [id].into_iter());
    assert!(scan.load(Ordering::Acquire));
    assert!(s.net.has_ble_hint(id));
    let resume = s.net.ble_deadline().unwrap();
    assert!(resume > end);
    s.net.recover_ble(resume, [id].into_iter());
    let second = next_ble_start(&mut s, resume);
    s.net.browse_ble(true).unwrap();
    assert!(second.load(Ordering::Acquire));
    assert!(!s.net.apply_ble_found(&second, found));
    assert!(!s
        .net
        .apply_ble_status(&second, BleStatus::Interrupted, resume));
    s.net.recover_ble(resume, [id].into_iter());
    assert!(s.net.ble_deadline().is_none());
    assert!(!s.net.has_ble_hint(id));
    assert_eq!(s.net.ble_view().unwrap().scan_id, 1);
    assert_eq!(s.net.ble_view().unwrap().scan, BleStatus::Starting);
    let foreground = s.net.ble_browse.clone().unwrap();
    s.net.recover_ble(resume, std::iter::empty());
    assert!(!foreground.load(Ordering::Acquire));
    s.net.browse_ble(false).unwrap();
    s.net.recover_ble(resume, [id].into_iter());
    s.net.detach_ble();
    assert!(s.net.ble_deadline().is_none());
    assert!(s.net.ble_view().is_none());
}

#[test]
fn one_recovery_scan_serves_multiple_peers_without_reusing_another_saved_radio() {
    let mut side = Side::new(loopback());
    let radio = crate::testkit::FakeBle::new();
    side.net.attach_ble(radio.transport("local"));
    let (known, offline_a, offline_b, busy) = ([1; 32], [2; 32], [3; 32], [4; 32]);
    for (peer, id) in [
        (known, "known"),
        (offline_a, "a"),
        (offline_b, "b"),
        (busy, "busy"),
    ] {
        side.net
            .restore_addresses(peer, &[format!("last:ble://{id}")]);
    }
    let eligible = || [known, offline_a, offline_b].into_iter();
    let mut now = Instant::now();
    for rotated in [offline_a, offline_b] {
        side.net.recover_ble(now, eligible());
        let scan = next_ble_start(&mut side, now);
        side.net.apply_ble_status(&scan, BleStatus::Active, now);
        for id in ["busy", "new", "known", "new", "invalid id"] {
            side.net.apply_ble_found(
                &scan,
                BleCandidate {
                    id: id.into(),
                    name: "same name".into(),
                    rssi: Some(-40),
                },
            );
        }
        let at = side.net.ble_deadline().unwrap();
        side.net.recover_ble(at, eligible());
        assert_eq!(
            side.net.recovery.hints,
            BTreeMap::from([(known, "known".into()), (rotated, "new".into()),])
        );
        assert_eq!(side.net.persisted_addresses(offline_a), ["last:ble://a"]);
        assert_eq!(side.net.persisted_addresses(offline_b), ["last:ble://b"]);
        now = side.net.ble_deadline().unwrap();
    }
}

#[test]
fn interrupted_recovery_waits_before_retrying_and_respects_permission_denial() {
    let mut side = Side::new(loopback());
    let id = [1; 32];
    side.net.restore_addresses(id, &["last:ble://old".into()]);
    side.net
        .attach_ble(crate::testkit::FakeBle::new().transport("local"));
    let now = Instant::now();
    side.net.recover_ble(now, [id].into_iter());
    let scan = next_ble_start(&mut side, now);
    side.net
        .apply_ble_status(&scan, BleStatus::Interrupted, now);
    let at = side.net.ble_deadline().unwrap();
    assert!(at > now);
    side.net.recover_ble(now, [id].into_iter());
    assert_eq!(side.net.ble_deadline(), Some(at));
    side.net.recover_ble(at, [id].into_iter());
    let retry = next_ble_start(&mut side, at);
    side.net
        .apply_ble_status(&retry, BleStatus::PermissionDenied, at);
    side.net
        .recover_ble(at + Duration::from_secs(60), [id].into_iter());
    assert!(side.net.ble_deadline().is_none());
    while let Some(event) = next_net(&side.rx, Duration::from_millis(80)) {
        assert!(matches!(event, NetEvent::BleStatus(token, _) if token.load(Ordering::Acquire)));
    }
}

#[test]
fn interrupted_advertising_recovers_only_while_still_listening() {
    let mut s = Side::new(loopback());
    s.net
        .attach_ble(crate::testkit::FakeBle::new().transport("radio"));
    let addr = s.listen();
    let now = Instant::now();
    let apply = |s: &mut Side, now| {
        let token = next_ble_start(s, now);
        assert!(s.net.apply_ble_status(&token, BleStatus::Active, now));
        assert!(s.net.apply_ble_status(&token, BleStatus::Interrupted, now));
        assert!(token.load(Ordering::Acquire));
        s.net.ble_deadline().unwrap()
    };
    let at = apply(&mut s, now);
    assert!(at > now);
    s.net.recover_ble(now, std::iter::empty());
    assert!(s.net.ble_advert.is_none());
    s.net.recover_ble(at, std::iter::empty());
    assert_eq!(s.net.listening_port(), Some(addr.port()));
    let next = apply(&mut s, at);
    s.net.set_listening(false, 0).unwrap();
    s.net.recover_ble(next, std::iter::empty());
    assert!(s.net.ble_advert.is_none());
    assert!(s.net.ble_deadline().is_none());
}

#[test]
fn dropping_the_network_stops_scans_advertising_and_open_ble_channels() {
    let mut side = Side::new(loopback());
    let radio = crate::testkit::FakeBle::new();
    side.net.attach_ble(radio.transport("drop"));
    side.listen();
    side.net.browse_ble(true).unwrap();
    let scan = side.net.ble_browse.clone().unwrap();
    let advert = side.net.ble_advert.clone().unwrap();
    let (pipe, _peer, _handle) = crate::testkit::pipe_pair(Default::default());
    let (link, _channel) = ble_control_io(
        side.net.ble.as_ref().unwrap(),
        Box::new(pipe),
        LinkRole::ControlClient,
    )
    .unwrap();
    assert!(!link.is_closed());
    drop(side);
    assert!(scan.load(Ordering::Acquire));
    assert!(advert.load(Ordering::Acquire));
    assert!(link.is_closed());
}

#[test]
fn bluetooth_control_filters_ip_only_for_the_current_run() {
    let mut side = Side::new(NetTuning {
        bluetooth_control_only: true,
        background_lan: true,
        ..NetTuning::default()
    });
    assert_eq!(side.net.init_tuning.bind, BindMode::Loopback);
    assert!(!side.net.init_tuning.advertise);
    assert!(!side.net.background_lan());
    assert!(side.net.tailscale_auto().is_none());
    let peer = [9; 32];
    let ip = RouteTarget::Ip("192.168.1.4:24832".parse().unwrap());
    side.net.add_manual(peer, ip.clone());
    let radio = crate::testkit::FakeBle::new();
    side.net.attach_ble(radio.transport("central"));
    assert!(!side.net.has_control_route(peer));
    assert!(!side.net.has_lan_route(peer));
    side.net
        .restore_addresses(peer, &["ble://fake-ble-1".into()]);
    assert!(side.net.has_control_route(peer));
    assert!(matches!(
        &side.net.control_targets(peer)[..],
        [(RouteTarget::Ble(_), _)]
    ));
    side.net.detach_ble();
    assert!(!side.net.has_control_route(peer));
    assert!(side
        .net
        .routes
        .attempt_order(peer)
        .iter()
        .any(|(target, _)| *target == ip));
}

#[test]
fn disabling_ble_closes_pending_channels_and_does_not_disturb_tcp() {
    let mut side = Side::new(loopback());
    let addr = side.listen();
    let radio = crate::testkit::FakeBle::new();
    side.net.attach_ble(radio.transport("first"));
    assert!(side.net.ble_advert.is_some());
    side.net.browse_ble(true).unwrap();
    let token = side.net.ble_browse.clone().unwrap();
    let old = side.net.ble.clone().unwrap();
    let (pipe, _peer, _handle) = crate::testkit::pipe_pair(Default::default());
    let (link, _channel) = ble_control_io(&old, Box::new(pipe), LinkRole::ControlClient).unwrap();
    assert!(!link.is_closed());
    let peer = [9; 32];
    side.net
        .restore_addresses(peer, &["ble://fake-ble-1".to_string()]);
    assert!(side.net.has_control_route(peer));
    side.net.detach_ble();
    assert!(link.is_closed());
    assert!(side.net.ble_view().is_none());
    assert!(!side.net.has_control_route(peer));
    assert!(!side
        .net
        .apply_ble_status(&token, BleStatus::Active, Instant::now()));
    assert!(side.net.browse_ble(true).is_err());
    let (pipe, _other, _handle) = crate::testkit::pipe_pair(Default::default());
    assert!(ble_control_io(&old, Box::new(pipe), LinkRole::ControlClient).is_err());
    assert!(TcpStream::connect(addr).is_ok());
    side.net.attach_ble(radio.transport("second"));
    assert!(side.net.has_control_route(peer));
    assert!(side.net.ble_advert.is_some());
    assert_eq!(side.listen(), addr);
    side.net.shutdown();
}

#[test]
fn ble_role_failures_are_retryable_without_rebinding_tcp() {
    struct PartialRadio {
        scans: AtomicUsize,
        active: Mutex<Option<Sender<BleCandidate>>>,
    }
    impl BleTransport for PartialRadio {
        fn browse(&self, on: bool, tx: Sender<BleCandidate>) -> io::Result<()> {
            if on && self.scans.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            *lock(&self.active) = on.then_some(tx);
            Ok(())
        }
        fn advertise(&self, on: bool, _: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
            if on {
                return Err(io::ErrorKind::Unsupported.into());
            }
            Ok(())
        }
        fn connect(&self, _: &str) -> io::Result<Box<dyn MessagePipe>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
    let mut s = Side::new(loopback());
    s.net.attach_ble(Box::new(PartialRadio {
        scans: AtomicUsize::new(0),
        active: Mutex::new(None),
    }));
    let apply = |s: &mut Side| {
        let Some(NetEvent::BleStatus(token, status)) = next_net(&s.rx, WAIT) else {
            panic!("missing BLE status");
        };
        assert!(s.net.apply_ble_status(&token, status, Instant::now()));
    };
    let addr = s.listen();
    s.net.browse_ble(true).unwrap();
    apply(&mut s);
    apply(&mut s);
    let radio = s.net.ble_view().unwrap();
    assert_eq!(radio.advertising, BleStatus::Unsupported);
    assert_eq!(radio.scan, BleStatus::PermissionDenied);
    s.net.browse_ble(true).unwrap();
    apply(&mut s);
    assert_eq!(s.net.ble_view().unwrap().scan, BleStatus::Active);
    assert_eq!(s.listen(), addr);
    apply(&mut s);
    assert_eq!(
        s.net.ble_view().unwrap().advertising,
        BleStatus::Unsupported
    );
    assert_eq!(s.net.ble_view().unwrap().scan, BleStatus::Active);
    assert!(TcpStream::connect(addr).is_ok());
    s.net.shutdown();
    assert_eq!(s.net.ble_view().unwrap().scan, BleStatus::Idle);
}

#[test]
fn pair_frames_over_the_cap_are_rejected_before_decode() {
    let mut s = Side::new(loopback());
    let c = Side::new(loopback());
    let addr = s.listen();
    s.gate.open_until(Instant::now() + Duration::from_secs(10));
    let (mut conn, _cert) = connect_pairing(
        TcpStream::connect(addr).unwrap(),
        &c.id,
        Duration::from_secs(2),
    )
    .unwrap();
    let Some(NetEvent::Pair(PairNetEvent::Inbound { link, .. })) = next_net(&s.rx, WAIT) else {
        panic!("harus Pair::Inbound");
    };
    link.read(Duration::from_secs(2));
    conn.write_frame(&encode_pair(&PairMsg::Confirm).unwrap())
        .unwrap();
    match next_net(&s.rx, WAIT) {
        Some(NetEvent::Pair(PairNetEvent::Io {
            io: PairIo::Msg(PairMsg::Confirm),
            ..
        })) => {}
        _ => panic!("pesan sah harus lolos"),
    }
    link.read(Duration::from_secs(2));
    conn.write_frame(&vec![0u8; MAX_PAIR_MSG_BYTES + 1])
        .unwrap();
    match next_net(&s.rx, WAIT) {
        Some(NetEvent::Pair(PairNetEvent::Io {
            io: PairIo::Failed(kind),
            ..
        })) => assert_eq!(kind, io::ErrorKind::InvalidData),
        _ => panic!("frame terlalu besar harus gagal"),
    }
}

// ---- alur pairing ujung ke ujung (dua `Net` + dua `PairingFlow`, tanpa aktor engine)

#[derive(Default)]
struct Log {
    codes: Vec<String>,
    /// (attempt, initiator) tiap prompt, untuk keputusan yang ditunda.
    prompts: Vec<(u64, bool)>,
    reviews: Vec<(u64, Option<PairingRequest>)>,
    paired: Vec<PairedPeer>,
    results: Vec<(bool, Option<String>)>,
    closed: Vec<CloseReason>,
}

/// `decide`: `Some(accept)` = jawab prompt segera; `None` = biarkan menunggu.
fn absorb(flow: &mut PairingFlow, outs: Vec<PairingOut>, decide: Option<bool>, log: &mut Log) {
    let mut queue: VecDeque<PairingOut> = outs.into();
    while let Some(out) = queue.pop_front() {
        match out {
            PairingOut::Prompt {
                attempt,
                code,
                initiator,
                ..
            } => {
                log.codes.push(code);
                log.prompts.push((attempt, initiator));
                if let Some(accept) = decide {
                    let more = flow
                        .confirm(
                            attempt,
                            accept,
                            Perms::default(),
                            initiator,
                            None,
                            Instant::now(),
                        )
                        .expect("confirm");
                    queue.extend(more);
                }
            }
            PairingOut::Paired(p) => log.paired.push(p),
            PairingOut::Review { attempt, request } => log.reviews.push((attempt, request)),
            PairingOut::Result { ok, why, .. } => log.results.push((ok, why)),
            PairingOut::WindowClosed(reason) => log.closed.push(reason),
            PairingOut::Dirty => {}
        }
    }
}

struct Pair {
    a: Side,
    b: Side,
    fa: PairingFlow,
    fb: PairingFlow,
    la: Log,
    lb: Log,
    addr: SocketAddr,
}

impl Pair {
    /// `a` menjawab (jendela terbuka), `b` memulai `PairWith`.
    fn start(tuning: NetTuning) -> Pair {
        Self::start_with(tuning, true)
    }

    fn start_with(tuning: NetTuning, open: bool) -> Pair {
        let mut a = Side::new(tuning.clone());
        let b = Side::new(tuning.clone());
        let addr = a.listen();
        let mut fa = PairingFlow::new(&a.id, "Alfa".into(), a.gate.clone());
        let mut fb = PairingFlow::new(&b.id, "Beta".into(), b.gate.clone());
        fa.set_tuning(&tuning);
        fb.set_tuning(&tuning);
        let mut p = Pair {
            a,
            b,
            fa,
            fb,
            la: Log::default(),
            lb: Log::default(),
            addr,
        };
        let now = Instant::now();
        if open {
            p.fa.open(now).expect("buka jendela");
            assert!(p.a.gate.is_open(), "gerbang dibuka bersama jendela");
        }
        let attempt = p.fb.next_attempt();
        assert_eq!(attempt, 1);
        p.fb.expect_outbound(attempt, now).unwrap();
        assert_eq!(
            p.fb.expect_outbound(2, now).unwrap_err().code,
            ERR_BUSY,
            "satu pairing keluar sekaligus"
        );
        p.b.net
            .start_pair_outbound(&Endpoint::Ip(addr.to_string()), attempt)
            .unwrap();
        p
    }

    /// Pompa event sampai `done` benar atau 10 detik habis.
    fn run(&mut self, da: Option<bool>, db: Option<bool>, done: impl Fn(&Pair) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < end, "pairing tidak selesai");
            let now = Instant::now();
            if self.fa.next_deadline().is_some_and(|d| d <= now) {
                let outs = self.fa.tick(now);
                absorb(&mut self.fa, outs, da, &mut self.la);
            }
            if self.fb.next_deadline().is_some_and(|d| d <= now) {
                let outs = self.fb.tick(now);
                absorb(&mut self.fb, outs, db, &mut self.lb);
            }
            while let Ok(ev) = self.a.rx.try_recv() {
                if let Ev::Net(NetEvent::Pair(pe)) = ev {
                    let outs = self.fa.on_net(pe, Instant::now());
                    absorb(&mut self.fa, outs, da, &mut self.la);
                }
            }
            while let Ok(ev) = self.b.rx.try_recv() {
                if let Ev::Net(NetEvent::Pair(pe)) = ev {
                    let outs = self.fb.on_net(pe, Instant::now());
                    absorb(&mut self.fb, outs, db, &mut self.lb);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn pairing_flow_pairs_two_devices_end_to_end() {
    let mut p = Pair::start(loopback());
    p.run(Some(true), Some(true), |p| {
        !p.la.paired.is_empty() && !p.lb.paired.is_empty()
    });
    assert_eq!(p.la.codes.len(), 1);
    assert_eq!(
        p.la.codes, p.lb.codes,
        "kedua sisi melihat kode SAS yang sama"
    );
    let (pa, pb) = (&p.la.paired[0], &p.lb.paired[0]);
    assert_eq!(pa.paired.fingerprint, p.b.device());
    assert_eq!(pb.paired.fingerprint, p.a.device());
    assert!(!pa.paired.pending && !pb.paired.pending);
    assert!(pa.inbound.is_some() && pb.inbound.is_none());
    assert!(pb.make_controller && !pa.make_controller);
    assert_eq!(pb.dialed, Some(RouteTarget::Ip(p.addr)));
    assert_eq!(pa.dialed, None);
    assert!(p.la.results.contains(&(true, None)));
    assert!(p.lb.results.contains(&(true, None)));
    // Berpasangan menutup jendela dan gerbang transport (K30-16).
    assert!(!p.a.gate.is_open());
    let view = p.fa.view(Instant::now(), 1_000);
    assert_eq!(view.closed_reason, Some(PairingClosedReason::Paired));
    assert_eq!(view.open_until, None);
    // Sesi dan link dibersihkan; pairing keluar baru boleh dimulai.
    assert!(!p.fa.has_inbound());
    p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
    p.fa.shutdown();
    p.fb.shutdown();
}

#[test]
fn pairing_rejection_survives_an_unread_confirmation() {
    use std::io::Read;
    let mut receiver = Side::new(loopback());
    let initiator = Side::new(loopback());
    let addr = receiver.listen();
    receiver.gate.open_until(Instant::now() + WAIT);
    let tcp = TcpStream::connect(addr).unwrap();
    let mut socket = tcp.try_clone().unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    let (mut conn, _) = connect_pairing(tcp, &initiator.id, WAIT).unwrap();
    let Some(NetEvent::Pair(PairNetEvent::Inbound { link, .. })) = next_net(&receiver.rx, WAIT)
    else {
        panic!("missing incoming pairing");
    };

    // The sender accepts just as the receiver declines. Keep Confirm queued
    // in the receiver's TCP buffer while its worker sends the final Abort.
    conn.write_frame(&encode_pair(&PairMsg::Confirm).unwrap())
        .unwrap();
    let rejection = PairMsg::Abort {
        why: PairAbortReason::UserRejected,
    };
    assert!(link.send(vec![rejection.clone()]));
    link.finish();
    drop(link);
    assert_eq!(conn.read_frame().unwrap(), encode_pair(&rejection).unwrap());
    // A reset here can discard the Abort on a slower reader.
    assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
}

#[test]
fn pairing_flow_reports_rejection_by_the_responder() {
    let mut p = Pair::start(loopback());
    p.run(Some(false), Some(true), |p| {
        !p.la.results.is_empty() && !p.lb.results.is_empty()
    });
    assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
    assert_eq!(
        p.la.results.last(),
        Some(&(false, Some("rejected".to_owned())))
    );
    assert_eq!(
        p.lb.results.last(),
        Some(&(false, Some("rejected".to_owned())))
    );
    assert!(!p.a.gate.is_open(), "penolakan menutup jendela (D-08)");
    p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
}

#[test]
fn pairing_timeout_before_code_is_a_connection_failure() {
    let side = Side::new(loopback());
    let mut flow = PairingFlow::new(&side.id, "Beta".into(), side.gate.clone());
    let now = Instant::now();
    for attempt in [1, 2] {
        flow.expect_outbound(attempt, now).unwrap();
        let events = if attempt == 1 {
            flow.on_net(
                PairNetEvent::OutboundFailed {
                    attempt,
                    error: dial_error_io(&io::ErrorKind::TimedOut.into()),
                },
                now,
            )
        } else {
            flow.tick(now + PAIR_DIAL_BUDGET)
        };
        assert!(events.iter().any(|ev| matches!(
            ev, PairingOut::Result { attempt: id, ok: false, why: Some(why), .. }
            if *id == attempt && why == "connection_timeout"
        )));
    }
}

/// jendela pemasangan tujuan belum dibuka -> pemrakarsa mendapat alasan
/// khusus, bukan "failed".
#[test]
fn pairing_to_a_closed_window_reports_target_window_closed() {
    let mut p = Pair::start_with(loopback(), false);
    p.run(None, Some(true), |p| !p.lb.results.is_empty());
    assert!(p.lb.paired.is_empty() && p.lb.codes.is_empty());
    assert_eq!(
        p.lb.results.last(),
        Some(&(false, Some("target_window_closed".to_owned())))
    );
    assert!(p.la.results.is_empty(), "tujuan tidak melihat apa pun");
    p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
}

#[test]
fn pairing_dial_delayed_after_a_closed_window_keeps_the_reason() {
    let mut p = Pair::start_with(loopback(), false);
    let Some(NetEvent::Pair(event)) = next_net(&p.b.rx, WAIT) else {
        panic!("missing outgoing pairing");
    };
    // Let the rejecting server finish its 250 ms drain. The initiator
    // must see the queued refusal even if its first send would reset TCP.
    thread::sleep(Duration::from_millis(450));
    let outs = p.fb.on_net(event, Instant::now());
    absorb(&mut p.fb, outs, Some(true), &mut p.lb);
    p.run(None, Some(true), |p| !p.lb.results.is_empty());
    assert_eq!(
        p.lb.results,
        [(false, Some("target_window_closed".to_owned()))]
    );
    assert!(p.lb.codes.is_empty() && p.lb.paired.is_empty());
    assert!(p.la.results.is_empty());
    p.fb.expect_outbound(2, Instant::now()).unwrap();
}

#[test]
fn pairing_dial_disconnected_without_a_refusal_is_not_a_closed_window() {
    let mut p = Pair::start(loopback());
    let Some(NetEvent::Pair(PairNetEvent::Inbound { link, .. })) = next_net(&p.a.rx, WAIT) else {
        panic!("missing incoming pairing");
    };
    link.close();
    p.run(None, Some(true), |p| !p.lb.results.is_empty());
    assert_eq!(p.lb.results, [(false, Some("failed".to_owned()))]);
    assert!(p.lb.codes.is_empty() && p.lb.paired.is_empty());
}

#[test]
fn pairing_flow_gives_up_when_nobody_decides() {
    let mut p = Pair::start(NetTuning {
        pair_dialog_timeout: Duration::from_secs(5),
        ..loopback()
    });
    p.run(None, None, prompts_shown);
    // The initiator's dialog expires first. Its Abort ends the receiver's
    // wait without waiting for the network allowance to run out.
    let now = Instant::now() + Duration::from_secs(5);
    let a = p.fa.tick(now);
    absorb(&mut p.fa, a, None, &mut p.la);
    let b = p.fb.tick(now);
    absorb(&mut p.fb, b, None, &mut p.lb);
    p.run(None, None, |p| !p.la.results.is_empty());
    assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
    assert_eq!(p.la.results, [(false, Some("expired".to_owned()))]);
    assert_eq!(p.lb.results, [(false, Some("expired".to_owned()))]);
    assert!(!p.fa.has_inbound(), "sesi masuk dibebaskan");
    p.fb.expect_outbound(2, Instant::now())
        .expect("koneksi keluar ditutup sendiri");
}

#[test]
fn pairing_refresh_preserves_the_live_comparison_without_renewing_it() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let now = Instant::now();
    for (flow, log) in [(&mut p.fa, &p.la), (&mut p.fb, &p.lb)] {
        let before = flow.view(now, 42);
        assert!(before.preferred_attempt.is_none());
        let deadline = flow.next_deadline();
        let mut recovered = Log::default();
        for _ in 0..2 {
            let events = flow.refresh_prompt(now);
            absorb(flow, events, None, &mut recovered);
            assert_eq!(flow.view(now, 42), before);
            assert_eq!(flow.next_deadline(), deadline);
        }
        assert_eq!(recovered.prompts, log.prompts.repeat(2));
        assert!(recovered.codes.iter().all(|code| code == &log.codes[0]));
        assert!(recovered.reviews.is_empty());
        assert!(recovered.results.is_empty() && recovered.paired.is_empty());
    }
    let closed = p.fa.close(now);
    absorb(&mut p.fa, closed, None, &mut p.la);
    assert!(!contains_comparison(&p.fa.refresh_prompt(now)));
    p.run(None, None, |p| !p.lb.results.is_empty());
    assert!(!contains_comparison(&p.fb.refresh_prompt(Instant::now())));
}

fn contains_comparison(events: &[PairingOut]) -> bool {
    events
        .iter()
        .any(|item| matches!(item, PairingOut::Prompt { .. } | PairingOut::Review { .. }))
}

#[test]
fn pairing_refresh_finds_both_crossed_comparisons_in_turn() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let addr = p.b.listen();
    let now = Instant::now();
    p.fb.open(now).unwrap();
    let attempt = p.fa.next_attempt();
    p.fa.expect_outbound(attempt, now).unwrap();
    p.a.net
        .start_pair_outbound(&Endpoint::Ip(addr.to_string()), attempt)
        .unwrap();
    p.run(None, None, |pair| {
        pair.la.prompts.len() == 2 && pair.lb.prompts.len() == 2
    });

    let now = Instant::now();
    let preferred = if p.a.device() < p.b.device() { 2 } else { 1 };
    for (flow, incoming, outgoing, log) in [(&mut p.fa, 1, 2, &p.la), (&mut p.fb, 2, 1, &p.lb)] {
        let view = flow.view(now, 100);
        assert_eq!(view.incoming_attempt, Some(incoming));
        assert!(view.incoming_review.is_none());
        assert_eq!(view.outgoing_review.unwrap().attempt, outgoing);
        let mut check = Log::default();
        let read = flow.refresh_prompt(now);
        absorb(flow, read, None, &mut check);
        assert_eq!(view.preferred_attempt, Some(preferred));
        assert_eq!(check.prompts, [(preferred, outgoing == preferred)]);
        assert!(check.codes[0] == log.codes[preferred as usize - 1]);
        assert_eq!(view, flow.view(now, 100));
    }

    let declined =
        p.fa.confirm(2, false, Perms::default(), false, None, now)
            .unwrap();
    absorb(&mut p.fa, declined, None, &mut p.la);
    p.run(None, None, |pair| !pair.lb.results.is_empty());
    let now = Instant::now();
    for (flow, log, initiator) in [(&mut p.fa, &p.la, false), (&mut p.fb, &p.lb, true)] {
        let remaining = flow.view(now, 100);
        assert!(remaining.awaiting_decision);
        assert_eq!(remaining.incoming_attempt, (!initiator).then_some(1));
        assert!(remaining.preferred_attempt.is_none());
        let read = flow.refresh_prompt(now);
        let mut check = Log::default();
        absorb(flow, read, None, &mut check);
        assert_eq!(check.prompts, [(1, initiator)]);
        assert!(check.codes[0] == log.codes[0]);
        assert_eq!(flow.view(now, 100), remaining);
        assert!(check.paired.is_empty() && check.results.is_empty());
    }
}

// Both computers dial before either receives an inbound prompt. Attempt 1
// is outgoing and attempt 2 is incoming on *both* computers.
fn simultaneous_pair() -> Pair {
    let mut p = Pair::start(loopback());
    let addr = p.b.listen();
    let now = Instant::now();
    p.fb.open(now).unwrap();
    let attempt = p.fa.next_attempt();
    assert_eq!(attempt, 1);
    p.fa.expect_outbound(attempt, now).unwrap();
    p.a.net
        .start_pair_outbound(&Endpoint::Ip(addr.to_string()), attempt)
        .unwrap();
    p.run(None, None, |p| {
        p.la.prompts.len() == 2 && p.lb.prompts.len() == 2
    });
    for log in [&p.la, &p.lb] {
        assert!(log.prompts.contains(&(1, true)));
        assert!(log.prompts.contains(&(2, false)));
        assert!(log.results.is_empty() && log.paired.is_empty());
    }
    p
}

fn refresh_once(flow: &mut PairingFlow) -> Log {
    let now = Instant::now();
    let before = flow.view(now, 100);
    let deadline = flow.next_deadline();
    let mut check = Log::default();
    let read = flow.refresh_prompt(now);
    absorb(flow, read, None, &mut check);
    assert_eq!(flow.view(now, 100), before);
    assert_eq!(flow.next_deadline(), deadline);
    assert_eq!(check.prompts.len(), 1);
    assert_eq!(before.preferred_attempt, Some(check.prompts[0].0));
    assert!(check.results.is_empty() && check.paired.is_empty());
    check
}

#[test]
fn pairing_refresh_simultaneous_dials_show_the_same_comparison_and_can_finish() {
    let mut p = simultaneous_pair();
    let a = refresh_once(&mut p.fa);
    let b = refresh_once(&mut p.fb);
    assert_ne!(a.prompts[0].1, b.prompts[0].1);
    assert!(a.codes == b.codes);
    assert!(a.reviews.is_empty() && b.reviews.is_empty());
    let a_starts = a.prompts[0].1;
    assert_eq!(a_starts, p.a.device() < p.b.device());
    let (sender, log) = if a_starts {
        (&mut p.fa, &mut p.la)
    } else {
        (&mut p.fb, &mut p.lb)
    };
    let request = Some(PairingRequest {
        files: true,
        ..Default::default()
    });
    let events = sender
        .confirm(1, true, Perms::default(), false, request, Instant::now())
        .unwrap();
    absorb(sender, events, None, log);
    p.run(None, None, |p| {
        !p.la.reviews.is_empty() || !p.lb.reviews.is_empty()
    });
    let (receiver, log) = if a_starts {
        (&mut p.fb, &mut p.lb)
    } else {
        (&mut p.fa, &mut p.la)
    };
    let review = refresh_once(receiver);
    assert_eq!(review.prompts, [(2, false)]);
    assert_eq!(review.reviews, [(2, request)]);
    assert!(review.codes == a.codes);
    assert!(log.paired.is_empty());
    let events = receiver
        .confirm(2, true, Perms::default(), false, None, Instant::now())
        .unwrap();
    absorb(receiver, events, None, log);
    p.run(None, None, |p| {
        !p.la.paired.is_empty() && !p.lb.paired.is_empty()
    });
    for log in [&p.la, &p.lb] {
        assert_eq!(log.paired.len(), 1);
        assert_eq!(log.results, [(true, None)]);
    }
    assert_eq!(p.la.paired[0].paired.fingerprint, p.b.device());
    assert_eq!(p.lb.paired[0].paired.fingerprint, p.a.device());
}

#[test]
fn pairing_refresh_honors_a_review_sent_before_the_crossing_was_seen() {
    let mut p = simultaneous_pair();
    // The other computer may already have acted on its first prompt.
    let a_starts = p.a.device() > p.b.device();
    let (sender, log) = if a_starts {
        (&mut p.fa, &mut p.la)
    } else {
        (&mut p.fb, &mut p.lb)
    };
    let events = sender
        .confirm(1, true, Perms::default(), false, None, Instant::now())
        .unwrap();
    absorb(sender, events, None, log);
    p.run(None, None, |p| {
        !p.la.reviews.is_empty() || !p.lb.reviews.is_empty()
    });
    let receiver = if a_starts { &mut p.fb } else { &mut p.fa };
    let review = refresh_once(receiver);
    assert_eq!(review.prompts, [(2, false)]);
    assert_eq!(review.reviews, [(2, None)]);
}

#[test]
fn pairing_refresh_cannot_redisplay_an_expired_code_before_tick() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let deadline = p.fb.next_deadline().unwrap();
    let events = p.fb.refresh_prompt(deadline);
    assert!(!contains_comparison(&events));
    absorb(&mut p.fb, events, None, &mut p.lb);
    assert_eq!(p.lb.results, [(false, Some("expired".to_owned()))]);
    assert!(!contains_comparison(&p.fb.refresh_prompt(deadline)));
    assert!(!p.fb.view(deadline, 42).awaiting_decision);
}

#[test]
fn pairing_refresh_restores_only_the_undecided_side_with_the_original_review() {
    for request in [
        None,
        Some(PairingRequest {
            files: true,
            ..Default::default()
        }),
    ] {
        let mut p = Pair::start(loopback());
        p.run(None, None, prompts_shown);
        let now = Instant::now();
        let outs =
            p.fb.confirm(
                p.lb.prompts[0].0,
                true,
                Perms::default(),
                false,
                request,
                now,
            )
            .unwrap();
        absorb(&mut p.fb, outs, None, &mut p.lb);
        assert!(!contains_comparison(&p.fb.refresh_prompt(now)));
        p.run(None, None, |p| !p.la.reviews.is_empty());
        let now = Instant::now();
        let before = p.fa.view(now, 42);
        let restored = p.fa.refresh_prompt(now);
        assert!(matches!(
            restored.as_slice(),
            [PairingOut::Prompt { .. }, PairingOut::Review { .. }]
        ));
        let mut log = Log::default();
        absorb(&mut p.fa, restored, None, &mut log);
        assert_eq!(log.prompts, p.la.prompts);
        assert!(log.codes == p.la.codes);
        assert_eq!(log.reviews, [(p.la.prompts[0].0, request)]);
        assert_eq!(p.fa.view(now, 42), before);
        let outs =
            p.fa.confirm(p.la.prompts[0].0, false, Perms::default(), false, None, now)
                .unwrap();
        absorb(&mut p.fa, outs, None, &mut p.la);
        assert!(!contains_comparison(&p.fa.refresh_prompt(now)));
        assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
    }
}

#[test]
fn pairing_click_at_deadline_cannot_restart_the_dialog_before_tick() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let deadline = p.fb.next_deadline().unwrap();
    let attempt = p.lb.prompts[0].0;
    let view = p.fb.view(deadline - Duration::from_secs(3), 42);
    let review = view.outgoing_review.unwrap();
    assert_eq!(review.attempt, attempt);
    assert_eq!(review.until, 3042);
    assert!(view.incoming_review.is_none());
    let result =
        p.fb.confirm(
            attempt,
            true,
            Perms::default(),
            false,
            Some(PairingRequest::default()),
            deadline,
        )
        .unwrap();
    absorb(&mut p.fb, result, None, &mut p.lb);
    assert_eq!(p.lb.results, [(false, Some("expired".to_owned()))]);
    assert!(p.fb.outbound_link().is_none());
    p.run(None, None, |p| !p.la.results.is_empty());
    assert_eq!(p.la.results, [(false, Some("expired".to_owned()))]);
    assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
}

#[test]
fn pairing_v2_closes_admission_before_expiring_the_active_dialog() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let now = Instant::now() + pairing::PAIRING_WINDOW;
    let a = p.fa.tick(now);
    absorb(&mut p.fa, a, None, &mut p.la);
    assert!(p.la.closed.contains(&CloseReason::Expired));
    assert!(!p.a.gate.is_open());
    assert!(p.fa.has_inbound());
    assert!(p.fa.view(now, 42).awaiting_decision);
    assert!(
        p.fa.view(now, 42).incoming_review.is_none(),
        "no countdown before the request arrives"
    );
    assert!(p.la.results.is_empty());
    assert!(p.fa.open(now).is_err(), "cannot replace a pending code");
    let deadline = p.fa.next_deadline().unwrap();
    assert!(deadline > now);
    let a = p.fa.tick(deadline);
    absorb(&mut p.fa, a, None, &mut p.la);
    assert!(!p.fa.view(deadline, 42).awaiting_decision);
    p.run(None, None, |p| !p.lb.results.is_empty());
    assert_eq!(p.la.results, [(false, Some("expired".to_owned()))]);
    assert_eq!(p.lb.results, [(false, Some("expired".to_owned()))]);
    assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
}

/// K30-P10: dialog lawan harus tertutup segera, jauh sebelum tenggat dialog
/// (bawaan 120 s) bila satu sisi menolak atau koneksinya hilang.
const P10_BUDGET: Duration = Duration::from_secs(4);

fn prompts_shown(p: &Pair) -> bool {
    !p.la.prompts.is_empty() && !p.lb.prompts.is_empty()
}

#[test]
fn rejection_by_the_initiator_closes_the_responder_dialog_at_once() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let t0 = Instant::now();
    let (attempt, _) = p.lb.prompts[0];
    let outs =
        p.fb.confirm(
            attempt,
            false,
            Perms::default(),
            false,
            None,
            Instant::now(),
        )
        .unwrap();
    absorb(&mut p.fb, outs, None, &mut p.lb);
    p.run(None, None, |p| !p.la.results.is_empty());
    assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
    assert_eq!(
        p.la.results.last(),
        Some(&(false, Some("rejected".to_owned())))
    );
    assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
    assert!(!p.fa.has_inbound(), "sesi masuk dibebaskan");
}

#[test]
fn rejection_by_the_responder_closes_the_initiator_dialog_at_once() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let t0 = Instant::now();
    let (attempt, _) = p.la.prompts[0];
    let outs =
        p.fa.confirm(
            attempt,
            false,
            Perms::default(),
            false,
            None,
            Instant::now(),
        )
        .unwrap();
    absorb(&mut p.fa, outs, None, &mut p.la);
    p.run(None, None, |p| !p.lb.results.is_empty());
    assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
    assert_eq!(
        p.lb.results.last(),
        Some(&(false, Some("rejected".to_owned())))
    );
    assert!(p.lb.paired.is_empty() && p.la.paired.is_empty());
    p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
}

#[test]
fn peer_connection_loss_closes_the_responder_dialog() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let t0 = Instant::now();
    p.fb.shutdown();
    p.run(None, None, |p| !p.la.results.is_empty());
    assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
    assert_eq!(
        p.la.results.last(),
        Some(&(false, Some("failed".to_owned())))
    );
    assert!(p.la.paired.is_empty());
    assert!(!p.fa.has_inbound(), "sesi masuk dibebaskan");
}

#[test]
fn peer_connection_loss_closes_the_initiator_dialog() {
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let t0 = Instant::now();
    p.fa.shutdown();
    p.run(None, None, |p| !p.lb.results.is_empty());
    assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
    assert_eq!(
        p.lb.results.last(),
        Some(&(false, Some("failed".to_owned())))
    );
    assert!(p.lb.paired.is_empty());
    p.fb.expect_outbound(2, Instant::now()).expect("bebas lagi");
}

#[test]
fn early_peer_confirm_is_kept_until_the_local_decision() {
    // B menyetujui lebih dulu (Confirm terkirim); A masih membuka dialog dan
    // mengamati koneksi. Confirm itu tidak boleh hilang saat A menyetujui.
    let mut p = Pair::start(loopback());
    p.run(None, Some(true), prompts_shown);
    // Beri kesempatan pengamat A menerima Confirm (benar dengan ataupun tanpa
    // pengamatan dini; ini hanya menajamkan jalur "tertahan").
    let settle = Instant::now() + Duration::from_millis(250);
    p.run(None, Some(true), |_| Instant::now() >= settle);
    assert!(
        p.la.results.is_empty() && p.la.paired.is_empty(),
        "A masih menunggu"
    );
    let (attempt, _) = p.la.prompts[0];
    let outs =
        p.fa.confirm(attempt, true, Perms::default(), false, None, Instant::now())
            .unwrap();
    absorb(&mut p.fa, outs, None, &mut p.la);
    p.run(None, Some(true), |p| {
        !p.la.results.is_empty() && !p.lb.results.is_empty()
    });
    assert!(p.la.results.contains(&(true, None)), "{:?}", p.la.results);
    assert!(p.lb.results.contains(&(true, None)), "{:?}", p.lb.results);
    assert_eq!(p.la.paired.len(), 1);
    assert_eq!(p.lb.paired.len(), 1);
    assert!(!p.la.paired[0].paired.pending && !p.lb.paired[0].paired.pending);
}

#[test]
fn peer_loss_after_early_confirm_closes_the_dialog_at_once() {
    // N-1: B menyetujui (Confirm tertahan di A) lalu koneksi B putus; dialog
    // A harus tertutup segera, bukan menunggu tenggat 120 s.
    let mut p = Pair::start(loopback());
    p.run(None, Some(true), prompts_shown);
    let settle = Instant::now() + Duration::from_millis(250);
    p.run(None, Some(true), |_| Instant::now() >= settle);
    assert!(p.la.results.is_empty(), "A masih menunggu");
    let t0 = Instant::now();
    p.fb.shutdown();
    p.run(None, None, |p| !p.la.results.is_empty());
    assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
    assert_eq!(
        p.la.results.last(),
        Some(&(false, Some("failed".to_owned())))
    );
    assert!(p.la.paired.is_empty());
    assert!(!p.fa.has_inbound(), "sesi masuk dibebaskan");
}

#[test]
fn flood_of_pair_frames_during_the_dialog_fails_the_session() {
    // E-2: peer belum dipercaya membanjiri frame non-Abort selama dialog SAS;
    // frame ke-(PAIR_HELD_MAX+1) harus menggagalkan sesi, bukan antre tanpa batas.
    let mut p = Pair::start(loopback());
    p.run(None, None, prompts_shown);
    let t0 = Instant::now();
    let link = p.fb.outbound_link().unwrap();
    // Sengaja literal: 9 = PAIR_HELD_MAX (8) + 1, agar mutasi batas ikut terdeteksi.
    assert!(link.send(vec![PairMsg::Confirm; 9]));
    p.run(None, None, |p| !p.la.results.is_empty());
    assert!(t0.elapsed() < P10_BUDGET, "dialog basi: {:?}", t0.elapsed());
    assert_eq!(p.la.results, [(false, Some("failed".to_owned()))]);
    assert!(p.la.paired.is_empty() && p.lb.paired.is_empty());
    assert!(!p.fa.has_inbound(), "sesi masuk dibebaskan");
}

#[test]
fn pairing_window_closing_blocks_new_pair_connections() {
    let mut a = Side::new(loopback());
    let c = Side::new(loopback());
    let addr = a.listen();
    let mut flow = PairingFlow::new(&a.id, "Alfa".into(), a.gate.clone());
    let now = Instant::now();
    flow.open(now).unwrap();
    assert!(a.gate.is_open());
    let outs = flow.close(now);
    assert!(!a.gate.is_open());
    assert!(outs
        .iter()
        .any(|o| matches!(o, PairingOut::WindowClosed(CloseReason::Cancelled))));
    let refused = connect_pairing(
        TcpStream::connect(addr).unwrap(),
        &c.id,
        Duration::from_secs(2),
    );
    // TLS 1.3: penolakan tampil di bacaan pertama, tetapi server tidak mengirim event.
    drop(refused);
    assert!(next_net(&a.rx, Duration::from_millis(500)).is_none());
}
