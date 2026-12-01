//! Lease di atas `link::Mux` nyata pada tautan lambat 20 KiB/detik (rute `Slow`).
//!
//! `ControllerLease` dan `TargetLease` saling terhubung lewat dua `Mux` nyata di
//! atas `DuplexIo` 20 KiB/detik dengan kelas rute lambat (`MuxConfig::for_route(Slow)`,
//! `LEASE_SLOW_DEFAULT`). `ClipData` 1 MiB mengalir dua arah sepanjang lease.
#![cfg(feature = "net")]

use std::io;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tetituts::link::{Inbound, Mux, MuxConfig, MuxHandle};
use tetituts::proto::Message;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Instant;
use tetituts::control_session::{ControllerLease, LeaseEvent, Out, Outbound, TargetLease};
use tetituts::lease::{Control, Input};
use tetituts::proto::{EndReason, LeasePurpose, RouteClass, LEASE_SLOW_DEFAULT};
use tetituts::testkit::net::nb_connection_pair;
use tetituts::testkit::DuplexOpts;

const KEY: Control = Control::Key(4);
const CLIP_BYTES: usize = 1024 * 1024;
/// Batas penantian tak terikat tenggat lease, agar tidur tidak membuat loop macet.
const IDLE_WAIT: Duration = Duration::from_millis(100);
/// Batas keseluruhan tes (1 MiB pada 20 KiB/detik ~ 51 detik).
const TOTAL: Duration = Duration::from_secs(150);

fn clip(version: u64) -> Message {
    Message::ClipData {
        version,
        text: (0..CLIP_BYTES)
            .map(|i| char::from(b'a' + ((i * 7 + version as usize) % 26) as u8))
            .collect(),
    }
}

/// Kirim keluaran mesin lease berurutan lewat mux; kembalikan event-nya.
fn teruskan(h: &MuxHandle, out: Out, galat: &Mutex<Vec<String>>) -> Vec<LeaseEvent> {
    for o in out.send {
        let r = match o {
            Outbound::Frame(f) => h.send_frame(f),
            Outbound::Msg(m) => h.send_msg(m),
        };
        if let Err(e) = r {
            galat.lock().unwrap().push(format!("kirim gagal: {e:?}"));
        }
    }
    out.events
}

#[derive(Default)]
struct CatatanTujuan {
    events: Vec<LeaseEvent>,
    applied: Vec<Input>,
    clips: Vec<Message>,
    closed: Option<io::ErrorKind>,
}

/// Sisi tujuan: satu `TargetLease`, dijalankan di thread sendiri.
fn jalankan_tujuan(
    h: MuxHandle,
    rx: Receiver<Inbound>,
    stop: Arc<AtomicBool>,
    cat: Arc<Mutex<CatatanTujuan>>,
    galat: Arc<Mutex<Vec<String>>>,
) {
    let mut lease = TargetLease::new(LEASE_SLOW_DEFAULT).expect("timing sah");
    let applied = cat.clone();
    let mut apply = move |e: Input| {
        applied.lock().unwrap().applied.push(e);
        Ok(())
    };
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        let wait = lease
            .next_deadline()
            .map_or(IDLE_WAIT, |d| d.saturating_duration_since(now))
            .min(IDLE_WAIT);
        let mut out = match rx.recv_timeout(wait) {
            Ok(Inbound::Frame(f)) => lease.on_frame(f, Instant::now(), &mut apply),
            Ok(Inbound::Msg(Message::LeaseRequest { .. })) => lease.request(1, Instant::now()),
            Ok(Inbound::Msg(m)) => {
                cat.lock().unwrap().clips.push(m);
                Out::default()
            }
            Ok(Inbound::Closed(k)) => {
                cat.lock().unwrap().closed = Some(k);
                break;
            }
            Err(RecvTimeoutError::Timeout) => Out::default(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Tenggat dicek tiap putaran, bukan hanya saat timeout.
        let t = lease.tick(Instant::now(), &mut apply);
        out.send.extend(t.send);
        out.events.extend(t.events);
        let events = teruskan(&h, out, &galat);
        if events
            .iter()
            .any(|e| matches!(e, LeaseEvent::Granted { .. }))
        {
            // ClipData tujuan -> pengendali dimulai saat lease aktif.
            if let Err(e) = h.send_msg(clip(2)) {
                galat
                    .lock()
                    .unwrap()
                    .push(format!("clip tujuan gagal: {e:?}"));
            }
        }
        cat.lock().unwrap().events.extend(events);
    }
}

#[test]
fn lease_bertahan_saat_clipdata_1mib_dua_arah_di_tautan_20kib_per_detik() {
    let pair = nb_connection_pair(DuplexOpts {
        rate_bytes_per_sec: Some(20 * 1024),
        jitter: Some((Duration::from_millis(20), 0x5EED)),
        // D-04 untuk `NbIo::Generic`: penyangga lapisan bawah kira-kira satu record
        // (sama dengan tes b-lambat di link.rs). 8 KiB = 4 record di depan tiap frame
        // tinggi per arah, sehingga putaran Challenge->Response (2 arah + heartbeat
        // 400 ms) sendiri sudah mendekati masa lease 1500 ms.
        capacity: 4 * 1024,
        ..DuplexOpts::default()
    })
    .expect("pasangan NbConnection");
    let cfg = MuxConfig::for_route(RouteClass::Slow);
    let (hc, rxc) = Mux::spawn(pair.client, cfg.clone()).expect("spawn pengendali");
    let (ht, rxt) = Mux::spawn(pair.server, cfg).expect("spawn tujuan");

    let galat = Arc::new(Mutex::new(Vec::<String>::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let cat = Arc::new(Mutex::new(CatatanTujuan::default()));
    let th = {
        let (stop, cat, galat) = (stop.clone(), cat.clone(), galat.clone());
        std::thread::spawn(move || jalankan_tujuan(ht, rxt, stop, cat, galat))
    };

    // Sisi pengendali berjalan di thread tes.
    let mut lease = ControllerLease::new(LEASE_SLOW_DEFAULT).expect("timing sah");
    let mulai = Instant::now();
    let batas = mulai + TOTAL;
    let mut events: Vec<LeaseEvent> = Vec::new();
    let mut clips: Vec<Message> = Vec::new();
    let mut tertutup = None;
    let out = lease.request(Instant::now(), LeasePurpose::Focus);
    events.extend(teruskan(&hc, out, &galat));
    let mut input_terkirim = false;
    let mut selesai_aktif = None;

    let clip_penuh = |clips: &[Message]| clips.iter().any(|m| *m == clip(2));
    loop {
        assert!(Instant::now() < batas, "tenggat tes: events={events:?}");
        let now = Instant::now();
        let wait = lease
            .next_deadline()
            .map_or(IDLE_WAIT, |d| d.saturating_duration_since(now))
            .min(IDLE_WAIT);
        let mut out = match rxc.recv_timeout(wait) {
            Ok(Inbound::Frame(f)) => lease.on_frame(f, Instant::now()),
            Ok(Inbound::Msg(m @ Message::ClipData { .. })) => {
                clips.push(m);
                Out::default()
            }
            Ok(Inbound::Msg(m)) => lease.on_message(&m, Instant::now()),
            Ok(Inbound::Closed(k)) => {
                tertutup = Some(k);
                break;
            }
            Err(RecvTimeoutError::Timeout) => Out::default(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let t = lease.tick(Instant::now());
        out.send.extend(t.send);
        out.events.extend(t.events);
        let ev = teruskan(&hc, out, &galat);
        for e in &ev {
            if let LeaseEvent::Granted { id } = e {
                if !input_terkirim {
                    input_terkirim = true;
                    hc.send_input(*id, Input::Down(KEY)).unwrap();
                    hc.send_input(*id, Input::Up(KEY)).unwrap();
                    hc.send_msg(clip(1)).unwrap();
                }
            }
        }
        events.extend(ev);
        if events
            .iter()
            .any(|e| matches!(e, LeaseEvent::Expired(_) | LeaseEvent::CloseConnection))
        {
            break;
        }
        let tujuan_menerima = cat.lock().unwrap().clips.iter().any(|m| *m == clip(1));
        if clip_penuh(&clips) && tujuan_menerima {
            selesai_aktif = Some(lease.is_active());
            break;
        }
    }
    let berjalan = mulai.elapsed();

    // Akhiri lease dengan sopan lalu tunggu tujuan mencatat akhirnya.
    let id = lease.active_id();
    let out = lease.end(Instant::now());
    events.extend(teruskan(&hc, out, &galat));
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end
        && !cat
            .lock()
            .unwrap()
            .events
            .iter()
            .any(|e| matches!(e, LeaseEvent::Ended { .. }))
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::SeqCst);
    th.join().unwrap();
    let cat = cat.lock().unwrap();

    assert_eq!(tertutup, None, "koneksi pengendali tertutup");
    assert_eq!(cat.closed, None, "koneksi tujuan tertutup");
    assert!(
        galat.lock().unwrap().is_empty(),
        "{:?}",
        galat.lock().unwrap()
    );
    for (nama, evs) in [("pengendali", &events), ("tujuan", &cat.events)] {
        assert!(
            !evs.iter().any(|e| matches!(
                e,
                LeaseEvent::Expired(_)
                    | LeaseEvent::CloseConnection
                    | LeaseEvent::Denied { .. }
                    | LeaseEvent::ApplyFailed(_)
                    | LeaseEvent::ReleaseFailed(_)
            )),
            "{nama}: {evs:?}"
        );
        // `TargetLease` melaporkan kedaluwarsa sebagai `Ended { why: Expired }`.
        assert!(
            !evs.iter().any(|e| matches!(
                e,
                LeaseEvent::Ended {
                    why: EndReason::Expired,
                    ..
                }
            )),
            "{nama}: lease kedaluwarsa: {evs:?}"
        );
    }
    assert!(
        events
            .iter()
            .any(|e| matches!(e, LeaseEvent::Granted { .. })),
        "pengendali tak pernah Granted: {events:?}"
    );
    assert_eq!(
        selesai_aktif,
        Some(true),
        "lease tidak aktif saat ClipData selesai: pengendali={events:?} tujuan={:?}",
        cat.events
    );
    // Lease benar-benar diperpanjang berkali-kali (jauh melampaui satu masa 1500 ms).
    assert!(
        berjalan > LEASE_SLOW_DEFAULT.0 * 10,
        "terlalu singkat ({berjalan:?}) untuk membuktikan perpanjangan"
    );
    // ClipData tiba utuh di kedua sisi.
    assert!(
        clip_penuh(&clips),
        "ClipData tujuan -> pengendali tidak utuh"
    );
    assert!(
        cat.clips.iter().any(|m| *m == clip(1)),
        "ClipData pengendali -> tujuan tidak utuh"
    );
    assert_eq!(cat.applied, [Input::Down(KEY), Input::Up(KEY)]);
    let id = id.expect("lease aktif sampai akhir");
    assert!(
        cat.events.iter().any(|e| matches!(
            e,
            LeaseEvent::Ended { id: i, why: EndReason::Released } if *i == id
        )),
        "tujuan: {:?}",
        cat.events
    );
}
