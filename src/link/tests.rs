use super::*;
use crate::lease::Control;
use crate::proto::{encode_part, LeasePurpose};
use crate::testkit::net::nb_connection_pair;
use crate::testkit::ws12::{
    clip, ping, sndbuf_of, tcp_nb_pair, wait_stalled, wait_until, RawPeer, Seen,
};
use crate::testkit::{CutKind, DuplexOpts};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::RecvTimeoutError;

const T: Duration = Duration::from_secs(10);

struct Side {
    h: MuxHandle,
    rx: Receiver<Inbound>,
}

fn side(conn: NbConnection, cfg: MuxConfig) -> Side {
    let (h, rx) = Mux::spawn(conn, cfg).expect("spawn");
    Side { h, rx }
}

fn pair(opts: DuplexOpts, ca: MuxConfig, cb: MuxConfig) -> (Side, Side) {
    let p = nb_connection_pair(opts).expect("pasangan");
    (side(p.client, ca), side(p.server, cb))
}

fn pair_h(
    opts: DuplexOpts,
    ca: MuxConfig,
    cb: MuxConfig,
) -> (Side, Side, crate::testkit::DuplexHandle) {
    let p = nb_connection_pair(opts).expect("pasangan");
    (side(p.client, ca), side(p.server, cb), p.handle)
}

fn next(s: &Side) -> Inbound {
    s.rx.recv_timeout(T).expect("tenggat menunggu Inbound")
}

fn next_msg(s: &Side) -> Message {
    match next(s) {
        Inbound::Msg(m) => m,
        other => panic!("diharapkan Msg, dapat {other:?}"),
    }
}

fn wait_closed(s: &Side) -> io::ErrorKind {
    let end = Instant::now() + T;
    loop {
        match s
            .rx
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            Ok(Inbound::Closed(k)) => return k,
            Ok(_) => {}
            Err(e) => panic!("tidak ada Closed: {e:?}"),
        }
    }
}

fn lease_id() -> SessionId {
    [7; 16]
}

fn result_msg(n: u64) -> Message {
    Message::ClipResult {
        version: n,
        applied: true,
    }
}

/// Raw peer + mux di sisi klien; tautan sempit supaya mudah dibuat macet.
fn stalled_setup(
    cfg: MuxConfig,
) -> (
    MuxHandle,
    Receiver<Inbound>,
    RawPeer,
    crate::testkit::DuplexHandle,
) {
    let p = nb_connection_pair(DuplexOpts {
        capacity: 4096,
        ..DuplexOpts::default()
    })
    .unwrap();
    let (h, rx) = Mux::spawn(p.client, cfg).unwrap();
    let raw = RawPeer::new(p.server);
    // Pesan besar: mengisi penyangga dan buffer TLS lalu macet (lawan tidak membaca).
    h.send_msg(clip(1, 100_000)).unwrap();
    assert!(
        wait_stalled(&p.handle, Duration::from_millis(60), T),
        "tautan tidak macet"
    );
    (h, rx, raw, p.handle)
}

fn inputs(raw: &RawPeer) -> Vec<(u64, Input)> {
    raw.seen
        .iter()
        .filter_map(|s| match s {
            Seen::Frame(Frame::Input { seq, event, .. }) => Some((*seq, *event)),
            _ => None,
        })
        .collect()
}

#[cfg(feature = "dev-hooks")]
#[test]
fn lifecycle_diagnostic_mux_links_merged_captures_to_wire_seq() {
    let tmp = crate::testkit::TempDir::new("mux-trace");
    let path = tmp.path().join("latency");
    let log = Arc::new(crate::engine::control::LatencyLog::open(&path).unwrap());
    let (h, _rx, mut raw, _) = stalled_setup(MuxConfig::default());
    for n in 4..=6 {
        h.send_traced_input(
            lease_id(),
            Input::Motion { dx: 1, dy: 0 },
            false,
            InputTrace {
                log: log.clone(),
                first: n,
                last: n,
                count: 1,
            },
        )
        .unwrap();
    }
    raw.pump_until_quiet(Duration::from_millis(150), T);
    assert_eq!(inputs(&raw), vec![(1, Input::Motion { dx: 3, dy: 0 })]);
    let rows = std::fs::read_to_string(path).unwrap();
    let fields: Vec<_> = rows.split_whitespace().collect();
    assert_eq!(fields[0], "v2");
    assert_eq!(&fields[4..], &["mux", "1", "4", "6", "3"]);
}

// ------------------------------------------------------------ (a) memori

#[test]
fn prioritas_tinggi_mendahului_normal_dan_fifo_normal() {
    let (h, _rx, mut raw, _d) = stalled_setup(MuxConfig::default());
    for n in 0..3 {
        h.send_msg(result_msg(n)).unwrap();
    }
    h.send_msg(ping(1)).unwrap();
    h.send_frame(Frame::Grant { id: lease_id() }).unwrap();
    h.send_msg(Message::LeaseRequest {
        purpose: LeasePurpose::Focus,
    })
    .unwrap();
    raw.pump_until_quiet(Duration::from_millis(150), T);

    let pos = |f: &dyn Fn(&Seen) -> bool| raw.seen.iter().position(f).expect("ada");
    let big = pos(&|s| matches!(s, Seen::Assembled(Message::ClipData { .. })));
    let p_ping = pos(&|s| matches!(s, Seen::Msg(Message::Ping { .. })));
    let p_grant = pos(&|s| matches!(s, Seen::Frame(Frame::Grant { .. })));
    let p_req = pos(&|s| matches!(s, Seen::Msg(Message::LeaseRequest { .. })));
    let first_result = pos(&|s| matches!(s, Seen::Msg(Message::ClipResult { .. })));
    assert!(
        p_ping < p_grant && p_grant < p_req,
        "FIFO di antrean tinggi"
    );
    assert!(
        p_req < big,
        "frame tinggi harus mendahului akhir pesan besar"
    );
    assert!(
        big < first_result,
        "pesan normal menunggu aliran Part selesai"
    );
    let results: Vec<u64> = raw
        .seen
        .iter()
        .filter_map(|s| match s {
            Seen::Msg(Message::ClipResult { version, .. }) => Some(*version),
            _ => None,
        })
        .collect();
    assert_eq!(results, vec![0, 1, 2], "FIFO antrean normal");
    // Anggaran: di depan frame tinggi paling banyak satu Part (+ penyangga lapisan bawah).
    let parts_before = raw.seen[..p_ping]
        .iter()
        .filter(|s| matches!(s, Seen::Part { .. }))
        .count();
    assert!(
        parts_before <= 2,
        "{parts_before} Part di depan frame tinggi"
    );
}

#[test]
fn ble_transfer_frames_can_interrupt_text_without_reordering_other_messages() {
    use crate::proto::EntryOutcome;

    for ble in [true, false] {
        let p = nb_connection_pair(DuplexOpts {
            capacity: 4096,
            ..DuplexOpts::default()
        })
        .unwrap();
        let cfg = MuxConfig {
            part_bytes: 384,
            ..MuxConfig::default()
        };
        let (h, _rx) = Mux::spawn_for_link(p.client, cfg, ble).unwrap();
        let mut raw = RawPeer::new(p.server);
        let text = clip(1, 32 * 1024);
        h.send_msg(text.clone()).unwrap();
        assert!(wait_stalled(&p.handle, Duration::from_millis(60), T));
        let answer = Message::TransferAnswer {
            offer: [1; 16],
            accept: true,
            resume: Some((0, 0)),
            why: None,
        };
        let done = Message::TransferDone {
            offer: [1; 16],
            entries: (0..512).map(|i| (i, EntryOutcome::Skipped)).collect(),
        };
        let barrier = result_msg(1);
        let next = Message::TransferVerified { offer: [2; 16] };
        for msg in [&answer, &done, &barrier, &next] {
            h.send_msg(msg.clone()).unwrap();
        }
        h.send_frame(Frame::Grant { id: lease_id() }).unwrap();
        assert!(raw.pump_while(T, |r| r
            .seen
            .iter()
            .any(|s| matches!(s, Seen::Msg(m) if m == &next))));
        let messages: Vec<_> = raw
            .seen
            .iter()
            .filter_map(|s| match s {
                Seen::Msg(m) | Seen::Assembled(m) => Some(m),
                _ => None,
            })
            .collect();
        if ble {
            assert_eq!(messages, [&answer, &done, &text, &barrier, &next]);
            let manifest = raw
                .seen
                .iter()
                .position(|s| matches!(s, Seen::Part { stream: 1, .. }))
                .unwrap();
            assert!(matches!(
                raw.seen[manifest + 1],
                Seen::Part { stream: 0, .. }
            ));
        } else {
            assert_eq!(messages, [&text, &answer, &done, &barrier, &next]);
        }
        assert!(matches!(
            raw.seen.iter().find(|s| !matches!(s, Seen::Part { .. })),
            Some(Seen::Frame(Frame::Grant { .. }))
        ));
        assert_eq!(lock(&h.shared().q).normal_bytes, 0);
    }
}

#[test]
fn penggabungan_input_tidak_melintasi_frame_lain() {
    let (h, _rx, mut raw, _d) = stalled_setup(MuxConfig::default());
    let l = lease_id();
    let m = [9; 16];
    let mv = |x: u16| Input::MoveTo {
        monitor: 0,
        x,
        y: x,
    };
    for x in 1..=3 {
        h.send_input(l, mv(x)).unwrap(); // -> satu MoveTo(3,3)
    }
    h.send_input(l, Input::Down(Control::Key(4))).unwrap();
    h.send_input(l, mv(9)).unwrap();
    h.send_input(l, Input::Motion { dx: 1, dy: 2 }).unwrap();
    h.send_input(l, Input::Motion { dx: 3, dy: 4 }).unwrap(); // -> (4,6)
    h.send_input(l, Input::Scroll { dx: 0, dy: 1 }).unwrap();
    h.send_input(
        l,
        Input::Motion {
            dx: i32::MAX,
            dy: i32::MIN,
        },
    )
    .unwrap();
    h.send_input(l, Input::Motion { dx: 5, dy: -5 }).unwrap(); // saturasi
    h.send_input(m, Input::Motion { dx: 1, dy: 1 }).unwrap(); // lease lain: tidak digabung
    h.send_input(l, Input::Up(Control::Key(4))).unwrap();
    raw.pump_until_quiet(Duration::from_millis(150), T);
    let got = inputs(&raw);
    let events: Vec<Input> = got.iter().map(|(_, e)| *e).collect();
    assert_eq!(
        events,
        vec![
            mv(3),
            Input::Down(Control::Key(4)),
            mv(9),
            Input::Motion { dx: 4, dy: 6 },
            Input::Scroll { dx: 0, dy: 1 },
            Input::Motion {
                dx: i32::MAX,
                dy: i32::MIN
            },
            Input::Motion { dx: 1, dy: 1 },
            Input::Up(Control::Key(4)),
        ]
    );
    let seqs: Vec<u64> = got.iter().map(|(s, _)| *s).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "seq naik: {seqs:?}");
}

#[test]
fn posisi_masuk_tidak_digabung_dengan_gerakan_setelahnya() {
    let (h, _rx, mut raw, _d) = stalled_setup(MuxConfig::default());
    let lease = lease_id();
    let position = |x| Input::MoveTo {
        monitor: 0,
        x,
        y: 512,
    };
    h.send_input(lease, position(400)).unwrap();
    h.send_entry_input(lease, position(u16::MAX)).unwrap();
    h.send_input(lease, position(65000)).unwrap();
    h.send_input(lease, position(64000)).unwrap();
    raw.pump_until_quiet(Duration::from_millis(150), T);
    let frames = inputs(&raw);
    let events: Vec<_> = frames.iter().map(|(_, input)| *input).collect();
    assert_eq!(events, [position(400), position(u16::MAX), position(64000)]);
    assert!(frames.windows(2).all(|pair| pair[0].0 < pair[1].0));
}

#[test]
fn overflow_antrean_tinggi_tidak_memblokir_dan_tidak_menghilangkan() {
    let cfg = MuxConfig {
        high_queue: 4,
        ..MuxConfig::default()
    };
    let (h, _rx, mut raw, _d) = stalled_setup(cfg);
    let l = lease_id();
    let mv = |x: u16| Input::MoveTo {
        monitor: 0,
        x,
        y: 0,
    };
    let t0 = Instant::now();
    // gerak yang tak dapat digabung (selang-seling) memenuhi antrean
    h.send_input(l, mv(1)).unwrap();
    h.send_input(l, Input::Motion { dx: 1, dy: 0 }).unwrap();
    h.send_input(l, mv(2)).unwrap();
    h.send_input(l, Input::Motion { dx: 2, dy: 0 }).unwrap();
    // penuh: tekan/lepas/frame tinggi lain -> Overflow
    assert_eq!(
        h.send_input(l, Input::Up(Control::Key(4))),
        Err(SendError::Overflow)
    );
    assert_eq!(
        h.send_input(l, Input::Down(Control::Button(1))),
        Err(SendError::Overflow)
    );
    assert_eq!(h.send_msg(ping(3)), Err(SendError::Overflow));
    assert_eq!(
        h.send_frame(Frame::Grant { id: l }),
        Err(SendError::Overflow)
    );
    // yang dapat digabung dengan ekor tetap masuk walau penuh
    h.send_input(l, Input::Motion { dx: 3, dy: 0 }).unwrap();
    // antrean normal tidak terpengaruh
    h.send_msg(result_msg(9)).unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "ada panggilan memblokir"
    );
    raw.pump_until_quiet(Duration::from_millis(150), T);
    let events: Vec<Input> = inputs(&raw).into_iter().map(|(_, e)| e).collect();
    assert_eq!(
        events,
        vec![
            mv(1),
            Input::Motion { dx: 1, dy: 0 },
            mv(2),
            Input::Motion { dx: 5, dy: 0 }
        ]
    );
    assert_eq!(
        raw.count(|s| matches!(s, Seen::Msg(Message::Ping { .. }))),
        0
    );
}

#[test]
fn backpressure_normal_dan_lawan_berhenti_membaca_tanpa_kehilangan() {
    let cfg = MuxConfig {
        normal_queue: 3,
        ..MuxConfig::default()
    };
    let (h, _rx, mut raw, _d) = stalled_setup(cfg);
    let t0 = Instant::now();
    let mut accepted = Vec::new();
    let mut refused = None;
    for n in 0..50 {
        match h.send_msg(result_msg(n)) {
            Ok(()) => accepted.push(n),
            Err(e) => {
                refused = Some(e);
                break;
            }
        }
    }
    assert_eq!(refused, Some(SendError::Backpressure));
    assert_eq!(accepted, vec![0, 1, 2]);
    // frame tinggi tetap diterima (antrean tinggi tidak ikut penuh)
    h.send_msg(ping(7)).unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "ada panggilan memblokir"
    );
    // lawan lanjut membaca: semua yang diterima tiba, berurutan, tidak ada tambahan
    raw.pump_until_quiet(Duration::from_millis(150), T);
    let results: Vec<u64> = raw
        .seen
        .iter()
        .filter_map(|s| match s {
            Seen::Msg(Message::ClipResult { version, .. }) => Some(*version),
            _ => None,
        })
        .collect();
    assert_eq!(results, accepted);
    assert_eq!(
        raw.count(|s| matches!(s, Seen::Msg(Message::Ping { n: 7 }))),
        1
    );
    assert_eq!(raw.count(|s| matches!(s, Seen::Assembled(_))), 1);
    // setelah lapang, kirim diterima lagi
    h.send_msg(result_msg(99)).unwrap();
}

#[test]
fn perakitan_part_berbagai_ukuran_dan_pesan_tak_terenkode_dibuang() {
    let small_parts = MuxConfig {
        part_bytes: 1000,
        ..MuxConfig::default()
    };
    let (a, b) = pair(DuplexOpts::default(), small_parts, MuxConfig::default());
    for (i, len) in [16 * 1024, 16 * 1024 + 1, 100_000, 1024 * 1024]
        .into_iter()
        .enumerate()
    {
        let m = clip(i as u64 + 1, len);
        a.h.send_msg(m.clone()).unwrap();
        assert_eq!(next_msg(&b), m, "ukuran {len}");
    }
    // melanggar batas bidang (teks > 1 MiB): dibuang dan dihitung, mux tetap hidup
    assert_eq!(a.h.rejected_msgs(), 0);
    a.h.send_msg(clip(9, 1024 * 1024 + 1)).unwrap();
    assert_eq!(a.h.rejected_msgs(), 1);
    let ok = clip(10, 40_000);
    a.h.send_msg(ok.clone()).unwrap();
    assert_eq!(next_msg(&b), ok);
}

#[test]
fn pelanggaran_protokol_menutup_koneksi() {
    let part_gap = {
        // aliran baru yang indeksnya bukan 0
        let mut p = vec![FrameTag::Part.as_u8()];
        p.extend(encode_part(5, 1, 100, &[1; 10]).unwrap());
        p
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("Unknown tag", {
            let mut v = 1u32.to_be_bytes().to_vec();
            v.push(99);
            v
        }),
        ("panjang nol", 0u32.to_be_bytes().to_vec()),
        ("panjang > 64 KiB", 70_000u32.to_be_bytes().to_vec()),
        ("Msg > 16 KiB", {
            let mut v = (17_000u32 + 1).to_be_bytes().to_vec();
            v.push(FrameTag::Msg.as_u8());
            v.extend(vec![0u8; 17_000]);
            v
        }),
        ("Msg sampah", {
            let mut v = 3u32.to_be_bytes().to_vec();
            v.extend([FrameTag::Msg.as_u8(), 255, 255]);
            v
        }),
        ("Part melompat", {
            let mut v = (part_gap.len() as u32).to_be_bytes().to_vec();
            v.extend(part_gap);
            v
        }),
        ("Challenge salah panjang", {
            let mut v = 5u32.to_be_bytes().to_vec();
            v.extend([FrameTag::Challenge.as_u8(), 1, 2, 3, 4]);
            v
        }),
    ];
    for (name, bytes) in cases {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        let s = side(p.client, MuxConfig::default());
        let mut raw = RawPeer::new(p.server);
        let binding = s.h.binding();
        assert!(binding.is_alive());
        // bytes mentah, tanpa pembungkus panjang tambahan
        raw.conn.tls.writer().write_all(&bytes).unwrap();
        raw.pump();
        assert_eq!(wait_closed(&s), io::ErrorKind::InvalidData, "{name}");
        assert!(!binding.is_alive(), "{name}: token umur masih hidup");
        assert_eq!(
            s.h.send_msg(result_msg(1)),
            Err(SendError::Closed),
            "{name}"
        );
        // lawan melihat penutupan (close_notify) tanpa panik
        assert!(
            raw.pump_while(T, |r| r.clean_close || r.error.is_some()),
            "{name}: lawan tidak melihat penutupan"
        );
    }
}

#[test]
fn tutup_bersih_kind_tepat_sekali_dan_token_jatuh() {
    let (a, b) = pair(
        DuplexOpts::default(),
        MuxConfig::default(),
        MuxConfig::default(),
    );
    let (ba, bb) = (a.h.binding(), b.h.binding());
    a.h.send_msg(clip(1, 10)).unwrap();
    next_msg(&b);
    a.h.close();
    assert_eq!(wait_closed(&b), io::ErrorKind::ConnectionAborted);
    assert_eq!(wait_closed(&a), io::ErrorKind::NotConnected);
    assert!(!ba.is_alive() && !bb.is_alive());
    // tepat sekali: setelah Closed saluran terputus, tidak ada item lagi
    for s in [&a, &b] {
        assert_eq!(
            s.rx.recv_timeout(Duration::from_millis(300)).unwrap_err(),
            RecvTimeoutError::Disconnected
        );
        assert_eq!(s.h.send_msg(clip(2, 10)), Err(SendError::Closed));
        assert_eq!(
            s.h.send_frame(Frame::Grant { id: [0; 16] }),
            Err(SendError::Closed)
        );
        assert_eq!(
            s.h.send_input(lease_id(), Input::Motion { dx: 1, dy: 1 }),
            Err(SendError::Closed)
        );
    }
}

#[test]
fn close_menguras_antrean_dan_drop_handle_terakhir_menutup() {
    let (a, b) = pair(
        DuplexOpts::default(),
        MuxConfig::default(),
        MuxConfig::default(),
    );
    for n in 0..50 {
        a.h.send_msg(result_msg(n)).unwrap();
    }
    let big = clip(77, 200_000);
    a.h.send_msg(big.clone()).unwrap();
    a.h.close();
    for n in 0..50 {
        assert_eq!(next_msg(&b), result_msg(n));
    }
    assert_eq!(next_msg(&b), big);
    assert_eq!(wait_closed(&b), io::ErrorKind::ConnectionAborted);

    // handle terakhir dijatuhkan = close; klon yang tersisa menjaga mux tetap hidup
    let (c, d) = pair(
        DuplexOpts::default(),
        MuxConfig::default(),
        MuxConfig::default(),
    );
    let Side { h, rx } = c;
    let h2 = h.clone();
    drop(h);
    h2.send_msg(result_msg(1)).unwrap();
    assert_eq!(next_msg(&d), result_msg(1));
    drop(h2);
    assert_eq!(wait_closed(&d), io::ErrorKind::ConnectionAborted);
    drop(rx);
}

#[test]
fn eof_tanpa_close_notify_dilaporkan_unexpected_eof() {
    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let s = side(p.client, MuxConfig::default());
    let mut raw = RawPeer::new(p.server);
    raw.send_msg(&result_msg(5));
    if let NbIo::Generic(io) = &mut raw.conn.io {
        io.shutdown();
    }
    // pesan yang sudah tiba tetap dikirim sebelum Closed (jebakan 3)
    assert_eq!(next_msg(&s), result_msg(5));
    assert_eq!(wait_closed(&s), io::ErrorKind::UnexpectedEof);
    assert!(!s.h.binding().is_alive());
}

#[test]
fn keepalive_mati_melapor_timed_out_dan_menjatuhkan_token() {
    let cfg = MuxConfig {
        keepalive_interval: Duration::from_millis(40),
        dead_after: Duration::from_millis(300),
        ..MuxConfig::default()
    };
    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let s = side(p.client, cfg);
    let mut raw = RawPeer::new(p.server); // tidak pernah membalas
    let t0 = Instant::now();
    assert_eq!(wait_closed(&s), io::ErrorKind::TimedOut);
    let took = t0.elapsed();
    assert!(
        took >= Duration::from_millis(250) && took < Duration::from_secs(3),
        "mati setelah {took:?}"
    );
    assert!(!s.h.binding().is_alive());
    raw.pump_until_quiet(Duration::from_millis(50), T);
    let pings: Vec<u32> = raw
        .seen
        .iter()
        .filter_map(|s| match s {
            Seen::Msg(Message::Ping { n }) => Some(*n),
            _ => None,
        })
        .collect();
    assert!(pings.len() >= 3, "keepalive terkirim berkala: {pings:?}");
    assert!(pings.iter().all(|n| *n >= KEEPALIVE_N_BASE));
}

#[test]
fn keepalive_reads_queued_data_before_reporting_idle_timeout() {
    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let mut raw = RawPeer::new(p.server);
    raw.send_msg(&Message::Pong {
        n: KEEPALIVE_N_BASE,
    });
    raw.send_msg(&result_msg(7));
    // Byte sudah tiba sebelum thread mux mulai. Tenggat yang amat pendek
    // memastikan pengiriman ke konsumen tetap didahulukan saat mux terlambat.
    let cfg = MuxConfig {
        keepalive_interval: Duration::from_nanos(1),
        dead_after: Duration::from_nanos(2),
        ..MuxConfig::default()
    };
    let s = side(p.client, cfg);
    assert_eq!(next_msg(&s), result_msg(7));
    assert_eq!(wait_closed(&s), io::ErrorKind::TimedOut);
}

#[test]
fn only_matching_keepalive_replies_publish_latency() {
    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let cfg = MuxConfig {
        keepalive_interval: Duration::from_millis(400),
        ..MuxConfig::default()
    };
    let s = side(p.client, cfg);
    let mut raw = RawPeer::new(p.server);
    let n = KEEPALIVE_N_BASE + 1;
    raw.send_msg(&Message::Pong { n: n + 1 });
    assert!(raw.pump_while(T, |r| r.seen.contains(&Seen::Msg(Message::Ping { n }))));
    assert_eq!(s.h.rtt_ms(), None);
    raw.send_msg(&Message::Pong { n });
    assert!(raw.pump_while(T, |_| s.h.rtt_ms().is_some()));
    assert_eq!(s.h.rtt_ms().unwrap() % 10, 0);
    assert!(raw.pump_while(T, |_| s.h.rtt_ms().is_none()));
}

#[test]
fn keepalive_menjaga_koneksi_idle_hidup_tanpa_bocor_ke_inbound() {
    let cfg = MuxConfig {
        keepalive_interval: Duration::from_millis(40),
        dead_after: Duration::from_secs(1),
        ..MuxConfig::default()
    };
    let (a, b) = pair(DuplexOpts::default(), cfg.clone(), cfg);
    for s in [&a, &b] {
        let received = s.rx.recv_timeout(Duration::from_millis(1200));
        assert!(
            matches!(received, Err(RecvTimeoutError::Timeout)),
            "keepalive tidak boleh muncul di Inbound dan tidak boleh mati: {received:?}"
        );
    }
    assert!(a.h.binding().is_alive() && b.h.binding().is_alive());
    a.h.send_msg(clip(1, 10)).unwrap();
    assert_eq!(next_msg(&b), clip(1, 10));
}

#[test]
fn ping_reservasi_dijawab_pong_dan_ping_biasa_diteruskan_tanpa_jawaban() {
    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let s = side(p.client, MuxConfig::default());
    let mut raw = RawPeer::new(p.server);
    raw.send_msg(&Message::Ping {
        n: KEEPALIVE_N_BASE + 7,
    });
    assert!(
        raw.pump_while(T, |r| r.seen.contains(&Seen::Msg(Message::Pong {
            n: KEEPALIVE_N_BASE + 7
        })))
    );
    raw.send_msg(&Message::Pong {
        n: KEEPALIVE_N_BASE + 8,
    });
    raw.send_msg(&ping(5));
    assert_eq!(next_msg(&s), ping(5), "hanya Ping biasa yang diteruskan");
    raw.pump_until_quiet(Duration::from_millis(100), T);
    assert_eq!(
        raw.count(|x| matches!(x, Seen::Msg(Message::Pong { n: 5 }))),
        0
    );
    assert!(matches!(
        s.rx.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    ));
}

#[test]
fn saluran_masuk_berbatas_tidak_membuang_dan_tidak_polling_sibuk() {
    let cfg = MuxConfig {
        inbound_capacity: 2,
        ..MuxConfig::default()
    };
    let (a, b) = pair(DuplexOpts::default(), MuxConfig::default(), cfg);
    for n in 0..40 {
        a.h.send_msg(result_msg(n)).unwrap();
    }
    // konsumen tidak membaca: mux B berhenti membaca, tetapi tidak berputar sibuk
    std::thread::sleep(Duration::from_millis(150));
    let i0 = b.h.loop_iterations();
    std::thread::sleep(Duration::from_millis(300));
    let spun = b.h.loop_iterations() - i0;
    assert!(
        spun < 150,
        "berputar {spun} kali selama saluran masuk penuh"
    );
    for n in 0..40 {
        assert_eq!(next_msg(&b), result_msg(n), "kehilangan/urutan di {n}");
    }
    // lapang lagi: kembali tidur sampai Waker
    std::thread::sleep(Duration::from_millis(100));
    let (i1, j1) = (a.h.loop_iterations(), b.h.loop_iterations());
    std::thread::sleep(Duration::from_millis(400));
    assert!(a.h.loop_iterations() - i1 <= 5);
    assert!(b.h.loop_iterations() - j1 <= 5);
}

#[test]
fn idle_tidak_berputar() {
    let (a, b) = pair(
        DuplexOpts::default(),
        MuxConfig::default(),
        MuxConfig::default(),
    );
    a.h.send_msg(clip(1, 100)).unwrap();
    b.h.send_msg(clip(2, 100)).unwrap();
    next(&b);
    next(&a);
    std::thread::sleep(Duration::from_millis(100));
    let before = (a.h.loop_iterations(), b.h.loop_iterations());
    std::thread::sleep(Duration::from_millis(400));
    assert!(a.h.loop_iterations() - before.0 <= 5);
    assert!(b.h.loop_iterations() - before.1 <= 5);
}

#[test]
fn outbound_input_gets_a_turn_during_a_continuously_readable_stream() {
    struct Fragmented {
        inner: Box<dyn DuplexIo>,
        reads: usize,
        started: SyncSender<()>,
        resume: Receiver<()>,
        first_write: Option<SyncSender<usize>>,
    }
    impl DuplexIo for Fragmented {
        fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = buf.len().min(32);
            let n = self.inner.try_read(&mut buf[..len])?;
            self.reads += 1;
            if self.reads == 1 {
                // Enqueue a real key while a burst is already being read.
                self.started.send(()).unwrap();
                self.resume.recv_timeout(T).unwrap();
            }
            Ok(n)
        }

        fn try_write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = self.inner.try_write(buf)?;
            if self.reads > 0 {
                if let Some(tx) = self.first_write.take() {
                    tx.send(self.reads).unwrap();
                }
            }
            Ok(n)
        }

        fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
            self.inner.set_waker(wake);
        }

        fn shutdown(&mut self) {
            self.inner.shutdown();
        }
    }

    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let mut raw = RawPeer::new(p.client);
    for n in 0..48 {
        raw.send_msg(&result_msg(n));
    }
    let mut conn = p.server;
    let NbIo::Generic(inner) = conn.io else {
        unreachable!()
    };
    let (started, first_read) = mpsc::sync_channel(1);
    let (resume, gate) = mpsc::channel();
    let (write, reads) = mpsc::sync_channel(1);
    conn.io = NbIo::Generic(Box::new(Fragmented {
        inner,
        reads: 0,
        started,
        resume: gate,
        first_write: Some(write),
    }));
    let s = side(conn, MuxConfig::default());
    first_read.recv_timeout(T).unwrap();
    let key = Input::Down(Control::Key(4));
    s.h.send_input(lease_id(), key).unwrap();
    resume.send(()).unwrap();
    let count = reads.recv_timeout(T).unwrap();
    assert!(count <= 8, "input waited for {count} reads");
    assert!(raw.pump_while(T, |r| !inputs(r).is_empty()));
    assert_eq!(inputs(&raw)[0].1, key);
    for n in 0..48 {
        assert_eq!(next_msg(&s), result_msg(n));
    }
}

#[test]
fn sisa_plaintext_dan_tls_tersangga_dilayani_sebelum_poll_pertama() {
    let p = nb_connection_pair(DuplexOpts::default()).unwrap();
    let mut raw = RawPeer::new(p.client);
    let mut conn = p.server;
    raw.send_msg(&result_msg(1));
    // pindahkan ke plaintext rustls SEBELUM mux ada (tak ada waker yang akan memicu)
    let moved = wait_until(T, || {
        conn.pump_for_test().unwrap();
        let mut probe = [0u8; 0];
        conn.tls.reader().read(&mut probe).is_ok()
    });
    assert!(moved);
    // pesan kedua tetap di penyangga duplex (belum dibaca TLS)
    raw.send_msg(&result_msg(2));
    let s = side(conn, MuxConfig::default());
    assert_eq!(next_msg(&s), result_msg(1));
    assert_eq!(next_msg(&s), result_msg(2));
}

#[test]
fn konfigurasi_tidak_sah_ditolak_dan_nol_berarti_bawaan() {
    let spawn = |cfg: MuxConfig| {
        let p = nb_connection_pair(DuplexOpts::default()).unwrap();
        Mux::spawn(p.client, cfg).map(|_| ())
    };
    let bad = |cfg| spawn(cfg).unwrap_err().kind();
    assert_eq!(
        bad(MuxConfig {
            part_bytes: MAX_PART_BYTES + 1,
            ..MuxConfig::default()
        }),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        bad(MuxConfig {
            send_buffer_bytes: MAX_SEND_BUFFER_BYTES + 1,
            ..MuxConfig::default()
        }),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        bad(MuxConfig {
            keepalive_interval: Duration::from_secs(3),
            dead_after: Duration::from_secs(3),
            ..MuxConfig::default()
        }),
        io::ErrorKind::InvalidInput
    );
    let d = MuxConfig::default();
    assert_eq!(
        (d.part_bytes, d.keepalive_interval, d.dead_after),
        (16 * 1024, Duration::from_secs(2), Duration::from_secs(6))
    );
    assert_eq!(MuxConfig::for_route(RouteClass::Slow).part_bytes, 2 * 1024);
    // K-WS12-6: kelas lambat 8 KiB (~0.4 s pada 20 KiB/s), cepat tetap 64 KiB.
    assert_eq!(
        MuxConfig::for_route(RouteClass::Slow).send_buffer_bytes,
        8 * 1024
    );
    assert_eq!(d.send_buffer_bytes, MAX_SEND_BUFFER_BYTES);
    // semua nol: bawaan, mux bekerja
    let zero = MuxConfig {
        high_queue: 0,
        normal_queue: 0,
        part_bytes: 0,
        normal_queue_bytes: 0,
        inbound_capacity: 0,
        keepalive_interval: Duration::ZERO,
        dead_after: Duration::ZERO,
        close_grace: Duration::ZERO,
        send_buffer_bytes: 0,
        inbound_retry: Duration::ZERO,
    };
    let (a, b) = pair(DuplexOpts::default(), zero.clone(), zero);
    let m = clip(1, 50_000);
    a.h.send_msg(m.clone()).unwrap();
    assert_eq!(next_msg(&b), m);
}

#[test]
fn banyak_thread_input_dan_pesan_serentak_urutan_per_pengirim() {
    let cfg = MuxConfig {
        high_queue: 4096,
        ..MuxConfig::default()
    };
    let (a, b) = pair(DuplexOpts::default(), cfg, MuxConfig::default());
    const THREADS: i32 = 4;
    const EACH: i32 = 200;
    let hs: Vec<_> = (0..THREADS)
        .map(|t| {
            let h = a.h.clone();
            std::thread::spawn(move || {
                for i in 0..EACH {
                    // Scroll tidak pernah digabung; dx = pengirim, dy = urutan
                    h.send_input(lease_id(), Input::Scroll { dx: t, dy: i })
                        .unwrap();
                    h.send_msg(clip((t * 1000 + i) as u64, 20)).unwrap();
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    let (mut scrolls, mut clips) = (Vec::new(), Vec::new());
    let mut seqs = Vec::new();
    while scrolls.len() < (THREADS * EACH) as usize || clips.len() < (THREADS * EACH) as usize {
        match next(&b) {
            Inbound::Frame(Frame::Input {
                seq,
                event: Input::Scroll { dx, dy },
                ..
            }) => {
                seqs.push(seq);
                scrolls.push((dx, dy));
            }
            Inbound::Msg(Message::ClipData { version, .. }) => clips.push(version),
            other => panic!("tak terduga: {other:?}"),
        }
    }
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    for t in 0..THREADS {
        let s: Vec<i32> = scrolls
            .iter()
            .filter(|(dx, _)| *dx == t)
            .map(|(_, dy)| *dy)
            .collect();
        assert_eq!(s, (0..EACH).collect::<Vec<_>>(), "input pengirim {t}");
        let c: Vec<u64> = clips
            .iter()
            .copied()
            .filter(|v| (*v / 1000) as i32 == t)
            .collect();
        assert!(c.windows(2).all(|w| w[0] < w[1]) && c.len() == EACH as usize);
    }
}

// ------------------------------------------------------------ (b) berlaju

/// Penghitung byte monoton (diterima penulisan, atau diteruskan relay).
type ByteCounter = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Penerima mencatat waktu tiba tiap frame tinggi dan pesan besar terakit.
struct Probe {
    delays: Vec<Duration>,
    arrivals: Vec<Instant>,
    sent: Vec<Instant>,
    bigs: usize,
    /// Selisih penghitung byte relay antara kirim dan tiba (hanya `probe_counted`).
    ahead: Vec<u64>,
    /// Antrean kernel terukur (`queued()`) saat tiap frame tinggi dikirim.
    queued_at_send: Vec<u64>,
}

fn is_high(i: &Inbound) -> bool {
    match i {
        Inbound::Frame(_) => true,
        Inbound::Msg(m) => m.priority() == Priority::High,
        Inbound::Closed(_) => false,
    }
}

/// Kirim `bigs` dari `a`; selama itu kirim frame tinggi tiap `every` dan ukur jeda
/// tiba di penerima `b`. Berhenti setelah semua `bigs` tiba.
///
/// Bila `counter` ada (byte yang diteruskan relay ke penerima),
/// tiap frame tinggi mencatat nilainya saat dikirim dan saat tiba. Selisihnya =
/// byte yang melewati relay selama frame itu menempuh pipa = byte di depannya
/// (ditambah frame itu sendiri), tidak bergantung pada kecepatan relay.
/// `queued(sent)` memakai sampel penghitung yang sama saat kirim.
fn probe_counted(
    a: &Side,
    b: Side,
    bigs: Vec<Message>,
    every: Duration,
    limit: Duration,
    counter: Option<ByteCounter>,
    queued: &dyn Fn(u64) -> u64,
) -> Probe {
    let n_big = bigs.len();
    let done = Arc::new(AtomicBool::new(false));
    let done_rx = done.clone();
    let Side { h: _bh, rx } = b;
    let rx_counter = counter.clone();
    let collector = std::thread::spawn(move || {
        let read = || rx_counter.as_ref().map_or(0, |c| c());
        let mut arrivals = Vec::new();
        let mut at_arrival: Vec<u64> = Vec::new();
        let mut got_bigs = Vec::new();
        while got_bigs.len() < n_big {
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(Inbound::Msg(m @ Message::ClipData { .. })) => got_bigs.push(m),
                Ok(i) if is_high(&i) => {
                    at_arrival.push(read());
                    arrivals.push(Instant::now());
                }
                Ok(Inbound::Closed(k)) => panic!("tertutup dini: {k:?}"),
                Ok(_) => {}
                Err(e) => panic!("penerima macet: {e:?}"),
            }
        }
        done_rx.store(true, Ordering::SeqCst);
        // kuras sisa frame tinggi yang sudah dikirim sebelum pesan terakhir tiba
        while let Ok(i) = rx.recv_timeout(Duration::from_millis(300)) {
            if is_high(&i) {
                at_arrival.push(read());
                arrivals.push(Instant::now());
            }
        }
        (arrivals, got_bigs, at_arrival)
    });
    let expect = bigs.clone();
    for m in bigs {
        a.h.send_msg(m).unwrap();
    }
    let mut sent = Vec::new();
    let mut at_send: Vec<u64> = Vec::new();
    let mut queued_at_send: Vec<u64> = Vec::new();
    let start = Instant::now();
    let mut i = 0u32;
    while !done.load(Ordering::SeqCst) {
        assert!(start.elapsed() < limit, "melewati batas {limit:?}");
        sent.push(Instant::now());
        let r = match i % 4 {
            0 => a.h.send_msg(Message::Ping { n: i }),
            1 => a.h.send_msg(Message::Pong { n: i }),
            2 => a.h.send_msg(Message::LeaseRequest {
                purpose: LeasePurpose::Focus,
            }),
            _ => a.h.send_frame(Frame::Response {
                id: lease_id(),
                nonce: [i as u8; 16],
            }),
        };
        r.expect("frame tinggi diterima");
        // Dibaca SETELAH frame masuk antrean: batas atas tegas (mux tak dapat lagi
        // mengisi potongan baru di depannya; bila frame sudah tertulis, selisih mengecil).
        let count = counter.as_ref().map_or(0, |c| c());
        at_send.push(count);
        queued_at_send.push(queued(count));
        i += 1;
        // Jarak tak seragam (deterministik, rata-rata ~1.1 x every): jarak tetap dapat
        // terkunci fase dengan siklus potongan dan selalu mengambil sampel pada fase sama.
        const SKEW: [u32; 7] = [100, 137, 83, 121, 94, 149, 111];
        std::thread::sleep(every * SKEW[i as usize % 7] / 100);
    }
    let (arrivals, got_bigs, at_arrival) = collector.join().unwrap();
    assert_eq!(got_bigs, expect, "pesan besar rusak/hilang");
    assert_eq!(arrivals.len(), sent.len(), "ada frame tinggi yang hilang");
    let delays = sent
        .iter()
        .zip(&arrivals)
        .map(|(s, r)| r.saturating_duration_since(*s))
        .collect();
    Probe {
        delays,
        arrivals,
        sent,
        bigs: n_big,
        ahead: at_send
            .iter()
            .zip(&at_arrival)
            .map(|(s, r)| r.saturating_sub(*s))
            .collect(),
        queued_at_send,
    }
}

fn max_gap(p: &Probe) -> Duration {
    p.arrivals
        .windows(2)
        .map(|w| w[1].duration_since(w[0]))
        .max()
        .unwrap_or_default()
}

/// Batas jeda: byte di depan (penyangga bawah + satu frame) pada laju `rate`,
/// ditambah jitter dan kelonggaran penjadwalan.
fn budget(buffer: usize, frame: usize, rate: u64, jitter: Duration, slack: Duration) -> Duration {
    Duration::from_secs_f64((buffer + frame) as f64 / rate as f64) + jitter + slack
}

/// Anggaran BYTE deterministik: byte yang diterima penulisan antara kirim dan tiba
/// frame tinggi <= penyangga pipa (`cap`, terisi lagi di belakang frame) + satu `Part`
/// penuh yang sudah di buffer TLS di depannya (kepala 17 + dua record TLS 2 x 22) +
/// konstanta <= 1 KiB (frame itu sendiri, keepalive arah balik) + `rate * sched_ms / 1000`
/// (jeda penjadwalan antara tiba dan pembacaan penghitung: pipa terus terkuras `rate`
/// byte/s dan mux mengisinya lagi; terukur 2-4 KiB pada 512 KiB/s di mesin berbeban).
/// Rute cepat memakai 20 ms (margin runner CI, review-WS-12-ulang-1 R-1); rute lambat
/// 10 ms, karena 20 ms di sana meloloskan mutan M2b (laporan-tugas-merge-G1 butir 3).
/// Mux yang menaruh dua `Part` (atau satu frame inline besar) di depannya melampauinya.
fn assert_byte_budget(
    label: &str,
    p: &Probe,
    cap: usize,
    part_bytes: usize,
    rate: u64,
    sched_ms: u64,
    min: usize,
) {
    let bound = (cap + part_bytes + 17 + 2 * 22 + 1024) as u64 + rate * sched_ms / 1000;
    let worst = p.ahead.iter().max().copied().unwrap_or(0);
    eprintln!(
        "[ws12/{label}-byte] frame tinggi={} byte-di-depan-terburuk={worst} batas={bound} \
         (cap={cap} part={part_bytes})",
        p.ahead.len()
    );
    assert!(
        p.ahead.len() >= min,
        "terlalu sedikit sampel: {} < {min}",
        p.ahead.len()
    );
    assert!(
        worst <= bound,
        "byte di depan frame tinggi {worst} > anggaran {bound}"
    );
}

#[test]
fn frame_tinggi_tidak_kelaparan_dan_dalam_anggaran_di_tautan_berlaju() {
    const RATE: u64 = 512 * 1024;
    const CAP: usize = 8 * 1024;
    let jitter = Duration::from_millis(20);
    let opts = DuplexOpts {
        rate_bytes_per_sec: Some(RATE),
        capacity: CAP,
        jitter: Some((jitter, 7)),
        ..DuplexOpts::default()
    };
    let (a, b, h) = pair_h(opts, MuxConfig::default(), MuxConfig::default());
    // Dua ClipData 1 MiB (batas teks sah) = 2 MiB mengalir (~4 detik pada 512 KiB/s).
    let bigs = vec![clip(1, 1024 * 1024), clip(2, 1024 * 1024)];
    let p = probe_counted(
        &a,
        b,
        bigs,
        Duration::from_millis(40),
        Duration::from_secs(30),
        Some(Arc::new(move || h.bytes_written() as u64)),
        &|_| 0,
    );
    let frame = MAX_PART_BYTES + 17 + 2 * 22; // satu Part + kepala + overhead dua record
    let bound = budget(CAP, frame, RATE, jitter, Duration::from_millis(200));
    let worst = p.delays.iter().max().copied().unwrap();
    eprintln!(
        "[ws12/b-cepat] frame tinggi={} terburuk={worst:?} batas={bound:?} jeda-maks={:?} bigs={}",
        p.delays.len(),
        max_gap(&p),
        p.bigs
    );
    // Bukti utama: byte (deterministik); waktu di bawah hanya pemeriksaan kewajaran.
    assert_byte_budget("b-cepat", &p, CAP, MAX_PART_BYTES, RATE, 20, 50);
    assert!(
        worst <= bound,
        "jeda terburuk {worst:?} > anggaran {bound:?}"
    );
    // Tanpa prioritas jeda terburuk >= waktu seluruh pesan (~4 s); anggaran jauh di bawahnya.
    assert!(bound < Duration::from_millis(1000));
    let _ = p.sent;
}

#[test]
fn rute_lambat_20kib_frame_tinggi_mengalir_selama_clipdata_besar() {
    const RATE: u64 = 20 * 1024;
    // Pipa lebih kecil dari satu potongan (2 KiB): byte yang ditahan buffer TLS mux
    // menjadi suku dominan pada selisih penghitung. Pada pipa >= 2 potongan, pipa
    // menyerap potongan kedua sekaligus dan anggaran 2 `Part` tak terbedakan dari 1
    // (lihat tes menengah di bawah yang memakai 4 KiB seperti `lease_lambat`).
    const CAP: usize = 1024;
    let jitter = Duration::from_millis(20);
    let opts = DuplexOpts {
        rate_bytes_per_sec: Some(RATE),
        capacity: CAP,
        jitter: Some((jitter, 11)),
        ..DuplexOpts::default()
    };
    let slow = MuxConfig::for_route(RouteClass::Slow);
    let (a, b, h) = pair_h(opts, slow.clone(), slow);
    // 96 KiB (bukan 1 MiB, yang butuh ~51 s pada 20 KiB/s): batas jeda tidak bergantung
    // pada panjang pesan, hanya pada penyangga + satu potongan. Frame tinggi tiap ~55 ms
    // (lebih rapat dari heartbeat 400 ms, dan lebih rapat dari satu potongan lambat ~103 ms
    // sehingga frame pertama tiap rentetan tertahan di fase terburuk): ~85 sampel melintas.
    let p = probe_counted(
        &a,
        b,
        vec![clip(1, 96 * 1024)],
        Duration::from_millis(50),
        Duration::from_secs(30),
        Some(Arc::new(move || h.bytes_written() as u64)),
        &|_| 0,
    );
    let frame = MAX_PART_BYTES_SLOW + 17 + 2 * 22;
    let bound = budget(CAP, frame, RATE, jitter, Duration::from_millis(250));
    let worst = p.delays.iter().max().copied().unwrap();
    let gap = max_gap(&p);
    eprintln!(
        "[ws12/b-lambat] frame tinggi={} terburuk={worst:?} batas={bound:?} jeda-maks={gap:?}",
        p.delays.len()
    );
    assert_byte_budget("b-lambat", &p, CAP, MAX_PART_BYTES_SLOW, RATE, 10, 40);
    assert!(
        worst <= bound,
        "jeda terburuk {worst:?} > anggaran {bound:?}"
    );
    // masa lease kelas lambat 1500 ms: tak ada celah antar-tiba yang melampauinya
    assert!(
        gap < Duration::from_millis(1500),
        "celah {gap:?} >= masa lease"
    );
}

/// Cacat 1: pesan normal 3-15 KiB muat inline, tetapi di rute lambat harus tetap
/// dipotong 2 KiB; frame inline 15 KiB menaruh ~8 potongan lambat di depan frame tinggi.
#[test]
fn rute_lambat_clipdata_menengah_dipotong_dan_frame_tinggi_dalam_anggaran() {
    const RATE: u64 = 20 * 1024;
    const CAP: usize = 4 * 1024;
    let jitter = Duration::from_millis(20);
    let opts = DuplexOpts {
        rate_bytes_per_sec: Some(RATE),
        capacity: CAP,
        jitter: Some((jitter, 13)),
        ..DuplexOpts::default()
    };
    let slow = MuxConfig::for_route(RouteClass::Slow);
    let (a, b, h) = pair_h(opts, slow.clone(), slow);
    // 6 x 15 KiB + 3, 5, 8 KiB = ~106 KiB (~5.3 s pada 20 KiB/s); semuanya muat inline.
    let mut bigs: Vec<Message> = (0..6).map(|v| clip(v, 15 * 1024)).collect();
    bigs.extend([clip(10, 3 * 1024), clip(11, 5 * 1024), clip(12, 8 * 1024)]);
    let p = probe_counted(
        &a,
        b,
        bigs,
        Duration::from_millis(50),
        Duration::from_secs(40),
        Some(Arc::new(move || h.bytes_written() as u64)),
        &|_| 0,
    );
    let frame = MAX_PART_BYTES_SLOW + 17 + 2 * 22;
    let bound = budget(CAP, frame, RATE, jitter, Duration::from_millis(250));
    let worst = p.delays.iter().max().copied().unwrap();
    eprintln!(
        "[ws12/b-lambat-menengah] frame tinggi={} terburuk={worst:?} batas={bound:?} jeda-maks={:?}",
        p.delays.len(),
        max_gap(&p)
    );
    assert_byte_budget(
        "b-lambat-menengah",
        &p,
        CAP,
        MAX_PART_BYTES_SLOW,
        RATE,
        10,
        40,
    );
    assert!(
        worst <= bound,
        "jeda terburuk {worst:?} > anggaran {bound:?}"
    );
    assert!(max_gap(&p) < Duration::from_millis(1500));
}

#[test]
fn putus_acak_dilaporkan_closed_tanpa_macet() {
    for seed in 0u64..6 {
        let kind = if seed % 2 == 0 {
            CutKind::Eof
        } else {
            CutKind::Reset
        };
        let opts = DuplexOpts {
            rate_bytes_per_sec: Some(4 * 1024 * 1024),
            capacity: 16 * 1024,
            jitter: Some((Duration::from_millis(5), seed + 1)),
            mtu: if seed % 3 == 0 { Some(700) } else { None },
            ..DuplexOpts::default()
        };
        let p = nb_connection_pair(opts).unwrap();
        let handle = p.handle.clone();
        let a = side(p.client, MuxConfig::default());
        let b = side(p.server, MuxConfig::default());
        let (ba, bb) = (a.h.binding(), b.h.binding());
        a.h.send_msg(clip(1, 1024 * 1024)).unwrap();
        b.h.send_msg(clip(2, 512 * 1024)).unwrap();
        let threshold = handle.bytes_written() + 20_000 + (seed as usize) * 37_000;
        assert!(
            wait_until(T, || handle.bytes_written() >= threshold),
            "seed {seed}"
        );
        handle.cut(kind);
        for (name, s) in [("a", &a), ("b", &b)] {
            let k = wait_closed(s);
            assert!(
                matches!(
                    k,
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::InvalidData
                ),
                "seed {seed} sisi {name}: {k:?}"
            );
        }
        assert!(
            wait_until(T, || !ba.is_alive() && !bb.is_alive()),
            "seed {seed}"
        );
        assert_eq!(a.h.send_msg(ping(1)), Err(SendError::Closed));
    }
}

// ------------------------------------------------------------ (c) TCP nyata

#[test]
fn tcp_loopback_dua_arah_dan_tutup_bersih() {
    let link = tcp_nb_pair(None).unwrap();
    let a = side(link.client, MuxConfig::default());
    let b = side(link.server, MuxConfig::default());
    let (ba, bb) = (a.h.binding(), b.h.binding());
    let big_ab = clip(1, 800_000);
    let big_ba = clip(2, 300_000);
    a.h.send_msg(big_ab.clone()).unwrap();
    b.h.send_msg(big_ba.clone()).unwrap();
    a.h.send_frame(Frame::Grant { id: lease_id() }).unwrap();
    a.h.send_input(lease_id(), Input::Motion { dx: 1, dy: 2 })
        .unwrap();
    let mut seen = Vec::new();
    while seen.len() < 3 {
        seen.push(next(&b));
    }
    assert!(seen
        .iter()
        .any(|i| matches!(i, Inbound::Msg(m) if *m == big_ab)));
    assert!(seen
        .iter()
        .any(|i| matches!(i, Inbound::Frame(Frame::Grant { .. }))));
    assert!(seen
        .iter()
        .any(|i| matches!(i, Inbound::Frame(Frame::Input { .. }))));
    assert_eq!(next_msg(&a), big_ba);
    a.h.close();
    assert_eq!(wait_closed(&b), io::ErrorKind::ConnectionAborted);
    assert_eq!(wait_closed(&a), io::ErrorKind::NotConnected);
    assert!(wait_until(T, || !ba.is_alive() && !bb.is_alive()));
}

/// `Mux::spawn` benar-benar memasang `SO_SNDBUF` kelas rute (lambat 8 KiB),
/// dibaca balik dari soket klien. Nilai aktual berbeda antar OS (Linux menggandakan
/// lalu membulatkan ke atas; macOS membulatkan ke kelipatan/minimum sendiri), jadi
/// yang diasersikan: lambat jauh di bawah bawaan OS dan di bawah rute cepat, serta
/// dalam batas wajar di sekitar 8 KiB (<= 2x + 4 KiB selip pembulatan).
#[test]
fn spawn_installs_send_buffer_of_the_route_class_on_the_socket() {
    let measure = |cfg: MuxConfig| {
        let link = tcp_nb_pair(None).unwrap();
        let before = sndbuf_of(&link.client_sock);
        let _a = side(link.client, cfg);
        (before, sndbuf_of(&link.client_sock))
    };
    let (default, slow) = measure(MuxConfig::for_route(RouteClass::Slow));
    let (_, fast) = measure(MuxConfig::for_route(RouteClass::Fast));
    assert!(
        slow <= 2 * SLOW_SEND_BUFFER_BYTES + 4096,
        "lambat {slow} (bawaan OS {default})"
    );
    assert!(
        slow < default,
        "lambat {slow} tidak lebih kecil dari bawaan {default}"
    );
    assert!(
        slow < fast,
        "lambat {slow} tidak lebih kecil dari cepat {fast}"
    );
    assert!(fast <= MAX_SEND_BUFFER_BYTES + 4096, "cepat {fast}");
    // macOS membaca balik nilai persis; OS lain tetap memakai toleransi di atas.
    #[cfg(target_os = "macos")]
    assert_eq!(slow, SLOW_SEND_BUFFER_BYTES);
}

// Enqueue and dequeue run under the same queue lock. Count encrypted bytes
// through the end of each high-priority batch, including every partial write.
// A sleeping receiver cannot add later, unrelated writes to these samples.
#[derive(Default)]
pub(super) struct WriteProbe {
    written: u64,
    enqueued: Vec<u64>,
    batched: usize,
    completed: Vec<u64>,
}

impl WriteProbe {
    pub(super) fn enqueue(&mut self) {
        self.enqueued.push(self.written);
    }

    pub(super) fn batch(&mut self) {
        self.batched += 1;
    }

    pub(super) fn accept(&mut self, bytes: usize, drained: bool) {
        self.written += bytes as u64;
        if drained {
            self.completed.resize(self.batched, self.written);
        }
    }
}

#[test]
fn priority_samples_stop_at_their_own_batch_even_after_partial_writes() {
    let mut probe = WriteProbe::default();
    probe.accept(100, false);
    probe.enqueue();
    probe.accept(20, true);
    assert!(probe.completed.is_empty());
    probe.enqueue();
    probe.batch();
    probe.batch();
    probe.accept(5, false);
    probe.enqueue();
    assert!(probe.completed.is_empty());
    probe.accept(15, true);
    assert_eq!(probe.completed, [140, 140]);
    probe.batch();
    probe.accept(10, true);
    probe.accept(4096, true);
    assert_eq!(probe.enqueued, [100, 120, 125]);
    assert_eq!(probe.completed, [140, 140, 150]);
}

#[test]
fn tcp_loopback_frame_tinggi_dalam_anggaran_saat_pesan_besar_mengalir() {
    const RATE: u64 = 1024 * 1024; // relay membatasi klien -> server
    let link = tcp_nb_pair(Some(RATE)).unwrap();
    let relayed = link.relayed.clone();
    let a = side(link.client, MuxConfig::default());
    let b = side(link.server, MuxConfig::default());
    // SO_SNDBUF sudah dipasang Mux::spawn; ukur nilai aktual (kernel boleh membulatkan).
    let sndbuf = sndbuf_of(&link.client_sock);
    assert!(
        sndbuf <= MAX_SEND_BUFFER_BYTES + 4096,
        "SO_SNDBUF aktual {sndbuf}"
    );
    // The socket and relay counters cover the same encrypted stream.
    let writes = a.h.shared().write_probe.get_or_init(Default::default);
    let queued = |forwarded| lock(writes).written.saturating_sub(forwarded);
    let bigs = vec![clip(1, 1024 * 1024), clip(2, 1024 * 1024)];
    let p = probe_counted(
        &a,
        b,
        bigs,
        Duration::from_millis(20),
        Duration::from_secs(30),
        Some(Arc::new(move || relayed.load(Ordering::SeqCst))),
        &queued,
    );
    // K-WS12-4 bounds outstanding mux and TLS bytes. Relay counts and arrival
    // times still describe the full path, including kernel and receiver queues.
    let part_frame = MAX_PART_BYTES + 17 + 2 * 22;
    let mux_bound = (part_frame + 2 * 2048 + 8 * 1024) as u64;
    let samples = lock(writes);
    assert_eq!(samples.enqueued.len(), p.sent.len());
    assert_eq!(samples.completed.len(), p.arrivals.len());
    let worst_mux = samples
        .completed
        .iter()
        .zip(&samples.enqueued)
        .map(|(end, start)| end - start)
        .max()
        .unwrap();
    let worst_ahead = p.ahead.iter().max().copied().unwrap();
    let worst_queued = p.queued_at_send.iter().max().copied().unwrap();
    let worst = p.delays.iter().max().copied().unwrap();
    eprintln!(
        "[ws12/c-tcp] frame tinggi={} sndbuf={sndbuf} antrean-kernel-maks={worst_queued} \
         byte-di-depan-terburuk={worst_ahead} sisa-mux-terburuk={worst_mux} \
         batas-mux={mux_bound} waktu-terburuk={worst:?} (kewajaran saja)",
        p.ahead.len()
    );
    assert!(
        p.ahead.len() >= 30,
        "terlalu sedikit sampel: {}",
        p.ahead.len()
    );
    assert!(
        worst_mux <= mux_bound,
        "byte di depan frame tinggi di luar antrean kernel {worst_mux} > anggaran {mux_bound}"
    );
    // kewajaran waktu longgar: jauh di bawah durasi seluruh pesan (~2 s pada 1 MiB/s)
    assert!(
        worst < Duration::from_millis(1000),
        "jeda terburuk {worst:?}"
    );
}

#[test]
fn clip_part_meter_is_bound_to_the_version_and_session() {
    let slow = MuxConfig::for_route(RouteClass::Slow);
    let (a, b) = pair(DuplexOpts::default(), slow.clone(), slow);
    let msg = clip(u64::MAX, 64 * 1024);
    assert_eq!(b.h.last_clip_part(u64::MAX), None);
    let start = Instant::now();
    a.h.send_msg(msg.clone()).unwrap();
    assert_eq!(next_msg(&b), msg);
    let at = b.h.last_clip_part(u64::MAX).unwrap();
    assert!(at >= start && at <= Instant::now());
    assert_eq!(a.h.last_clip_part(u64::MAX), None);
    assert_eq!(b.h.last_clip_part(0), None);
    a.h.send_msg(ping(1)).unwrap();
    assert_eq!(next_msg(&b), ping(1));
    assert_eq!(b.h.last_clip_part(u64::MAX), Some(at));
}

#[test]
fn only_complete_clip_headers_with_consistent_lengths_report_progress() {
    for version in [0, 127, 128, u64::MAX] {
        let msg = Message::ClipData {
            version,
            text: "日".repeat(700),
        };
        let data = crate::proto::encode(&msg);
        let start = data.len() - 2100;
        for i in 0..start {
            assert!(partial_clip_version(&data[..i], data.len()).is_none());
        }
        assert_eq!(
            partial_clip_version(&data[..start + 1], data.len()),
            Some(version)
        );
        assert!(partial_clip_version(&data[..start + 1], data.len() + 1).is_none());
        let mut other = data.clone();
        other[0] += 1;
        assert!(partial_clip_version(&other, other.len()).is_none());
    }
    let oversized =
        postcard::to_allocvec(&(13u32, 2u64, crate::proto::MAX_CLIP_TEXT_BYTES + 1)).unwrap();
    assert!(partial_clip_version(
        &oversized,
        oversized.len() + crate::proto::MAX_CLIP_TEXT_BYTES + 1
    )
    .is_none());
}
