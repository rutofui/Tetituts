//! Irisan tipis kontrak WS-04 (D-23): bukti pola mux (sub-tugas 1) dan API
//! `rustls` untuk D-07 (sub-tugas 6). Hanya API publik `tetituts::...`.
//!
//! Berkas ini dibagi tiga bagian agar WS-12 dapat mengganti purwarupa dengan
//! `link::Mux` nyata tanpa menyentuh tes perilaku:
//!
//! 1. `purwarupa`: loop mux purwarupa (SATU `mio::Poll` + SATU `mio::Waker`).
//!    WS-12 menghapus modul ini.
//! 2. `MuxUnderTest` + `SPAWN` + `tes_mux`: kontrak perilaku yang harus dipenuhi
//!    mux mana pun. WS-12 hanya mengganti isi `SPAWN` (dan adaptor di bawahnya).
//! 3. `d07`: purwarupa dan tes API rustls untuk D-07 (bukan bagian mux).
//!
//! Catatan WS-12: `docs/kontrak/pola-mux.md`. Hasil rustls: `docs/kontrak/rustls-d07.md`.
#![cfg(feature = "net")]

use std::io;
use std::sync::Arc;
use std::time::Duration;

use tetituts::control_session::Frame;
use tetituts::link::{ControlBinding, Inbound, NbConnection, SendError};
use tetituts::proto::Message;

/// Tenggat keseluruhan tiap penantian di tes ini (tes tidak boleh menggantung).
const DEADLINE: Duration = Duration::from_secs(10);

// =====================================================================
// 1. PURWARUPA (diganti WS-12 dengan `link::Mux`)
// =====================================================================

mod purwarupa {
    use super::*;
    use mio::{Events, Poll, Token, Waker};
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::sync::Mutex;
    use std::time::Instant;
    use tetituts::link::NbIo;
    use tetituts::ports::DuplexIo;
    use tetituts::proto::{
        decode_msg_frame, encode_msg_frame, FrameTag, PartReader, PartWriter, Priority,
    };
    use tetituts::testkit::net::pump_tls;

    /// Satu-satunya token: waker bersama (antrean keluar + kesiapan DuplexIo).
    const WAKE: Token = Token(0);
    /// Ukuran potongan `Part` purwarupa (sengaja kecil agar pesan menjadi banyak potongan).
    pub const PART_BYTES: usize = 4096;
    /// Batas isi satu frame di kawat purwarupa (> frame Msg 16 KiB + tag).
    const MAX_WIRE_PAYLOAD: usize = 64 * 1024;
    /// Batas menunggu penutupan (close_notify terkirim) sebelum menyerah.
    const CLOSE_GRACE: Duration = Duration::from_secs(2);

    enum Cmd {
        Frame(Frame),
        Msg(Message),
        Close,
    }

    /// Pegangan purwarupa; bentuknya meniru `MuxHandle` + `Receiver<Inbound>`.
    pub struct ProtoMux {
        tx: Sender<Cmd>,
        waker: Arc<Waker>,
        rx: Mutex<Receiver<Inbound>>,
        binding: ControlBinding,
        iterations: Arc<AtomicU64>,
    }

    impl ProtoMux {
        fn submit(&self, c: Cmd) -> Result<(), SendError> {
            self.tx.send(c).map_err(|_| SendError::Closed)?;
            // Waker yang SAMA dengan yang dipanggil `DuplexIo::set_waker`.
            self.waker.wake().map_err(|_| SendError::Closed)
        }
        pub fn send_frame(&self, f: Frame) -> Result<(), SendError> {
            self.submit(Cmd::Frame(f))
        }
        pub fn send_msg(&self, m: Message) -> Result<(), SendError> {
            self.submit(Cmd::Msg(m))
        }
        pub fn recv(&self, within: Duration) -> Option<Inbound> {
            self.rx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .recv_timeout(within)
                .ok()
        }
        pub fn binding(&self) -> ControlBinding {
            self.binding.clone()
        }
        pub fn close(&self) {
            let _ = self.submit(Cmd::Close);
        }
        pub fn iterations(&self) -> u64 {
            self.iterations.load(Ordering::Relaxed)
        }
    }

    impl Drop for ProtoMux {
        fn drop(&mut self) {
            let _ = self.submit(Cmd::Close);
        }
    }

    /// Bangun mux di atas `NbConnection` (hanya `NbIo::Generic`; jalur TCP
    /// dengan pendaftaran minat adalah pekerjaan WS-12).
    pub fn spawn(conn: NbConnection) -> io::Result<ProtoMux> {
        let NbConnection {
            tls,
            io,
            lifetime,
            binding,
            ..
        } = conn;
        let NbIo::Generic(mut io) = io else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "purwarupa hanya NbIo::Generic",
            ));
        };
        let poll = Poll::new()?;
        let waker = Arc::new(Waker::new(poll.registry(), WAKE)?);
        {
            // Klosur membungkus Waker yang sama; dipanggil dari thread mana pun
            // (mis. thread pewaktu DuplexIo), jadi hanya `wake()`, tanpa kunci.
            let w = waker.clone();
            io.set_waker(Arc::new(move || {
                let _ = w.wake();
            }));
        }
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (in_tx, in_rx) = mpsc::channel();
        let iterations = Arc::new(AtomicU64::new(0));
        let svc = Service {
            tls,
            io,
            out: Out::default(),
            inbuf: Vec::new(),
            parts: PartReader::new(),
            in_tx,
            closing: false,
        };
        let iters = iterations.clone();
        std::thread::Builder::new()
            .name("proto-mux".into())
            .spawn(move || run(svc, poll, cmd_rx, iters, lifetime))?;
        Ok(ProtoMux {
            tx: cmd_tx,
            waker,
            rx: Mutex::new(in_rx),
            binding,
            iterations,
        })
    }

    // ------------------------------------------------------------ keluar

    fn wire(tag: Option<FrameTag>, body: &[u8]) -> Vec<u8> {
        let extra = usize::from(tag.is_some());
        let mut v = Vec::with_capacity(4 + extra + body.len());
        v.extend_from_slice(&((extra + body.len()) as u32).to_be_bytes());
        if let Some(t) = tag {
            v.push(t.as_u8());
        }
        v.extend_from_slice(body);
        v
    }

    #[derive(Default)]
    struct Out {
        high: VecDeque<Vec<u8>>,
        normal: VecDeque<Message>,
        active: Option<PartWriter>,
        next_stream: u32,
    }

    impl Out {
        fn push_frame(&mut self, f: Frame) {
            // `Frame::encode` sudah memuat tag di byte pertama.
            self.high.push_back(wire(None, &f.encode()));
        }
        fn push_msg(&mut self, m: Message) {
            match m.priority() {
                Priority::High => {
                    if let Ok(b) = encode_msg_frame(&m) {
                        self.high.push_back(wire(Some(FrameTag::Msg), &b));
                    }
                }
                Priority::Normal => self.normal.push_back(m),
            }
        }
        /// Pilih byte berikutnya: tinggi dulu, lalu aliran `Part` aktif, lalu
        /// pesan normal berikutnya. Satu `Part` per panggilan, sehingga frame
        /// tinggi tidak pernah di belakang lebih dari satu `Part`.
        fn next(&mut self) -> Option<Vec<u8>> {
            if let Some(b) = self.high.pop_front() {
                return Some(b);
            }
            if let Some(w) = self.active.as_mut() {
                match w.next() {
                    Some(p) => return Some(wire(Some(FrameTag::Part), &p)),
                    None => self.active = None,
                }
            }
            while let Some(m) = self.normal.pop_front() {
                if let Ok(b) = encode_msg_frame(&m) {
                    return Some(wire(Some(FrameTag::Msg), &b));
                }
                let stream = self.next_stream;
                self.next_stream += 1;
                if let Ok(mut w) = PartWriter::with_chunk(stream, &m, PART_BYTES) {
                    let first = w.next().map(|p| wire(Some(FrameTag::Part), &p));
                    self.active = Some(w);
                    return first;
                }
                // Pesan tak terkirim (terlalu besar/bukan-Part): purwarupa membuangnya.
            }
            None
        }
    }

    // ------------------------------------------------------------ layanan

    struct Service {
        tls: rustls::Connection,
        io: Box<dyn DuplexIo>,
        out: Out,
        inbuf: Vec<u8>,
        parts: PartReader,
        in_tx: Sender<Inbound>,
        closing: bool,
    }

    fn invalid(why: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
    }

    impl Service {
        /// Layani semua yang bisa dikerjakan tanpa memblokir, sampai tidak ada
        /// kemajuan. `Err` = sambungan berakhir (jenis galat dilaporkan ke `Closed`).
        fn service(&mut self) -> io::Result<()> {
            loop {
                let mut progress = false;
                // Isi plaintext TLS hanya bila buffer TLS keluar kosong: tidak ada
                // antrean bayangan di dalam rustls (D-04: satu Part berikutnya
                // setelah buffer kosong dan penulisan tuntas).
                while !self.closing && !self.tls.wants_write() {
                    let Some(b) = self.out.next() else { break };
                    self.tls.writer().write_all(&b)?;
                    progress = true;
                }
                let pumped = pump_tls(&mut self.tls, self.io.as_mut());
                if pumped.is_err() {
                    // Jebakan: `process_new_packets` yang gagal meninggalkan alert di
                    // antrean TLS; harus ditulis sebelum sambungan ditutup.
                    let _ = self.flush_best_effort();
                }
                progress |= self.drain_plain()?;
                progress |= pumped?;
                if !progress {
                    return Ok(());
                }
            }
        }

        fn flush_best_effort(&mut self) -> io::Result<()> {
            struct W<'a>(&'a mut dyn DuplexIo);
            impl Write for W<'_> {
                fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                    self.0.try_write(b)
                }
                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }
            while self.tls.wants_write() {
                if self.tls.write_tls(&mut W(self.io.as_mut()))? == 0 {
                    break;
                }
            }
            Ok(())
        }

        /// Baca plaintext TLS dan pecah menjadi frame. `Ok(true)` bila ada byte baru.
        fn drain_plain(&mut self) -> io::Result<bool> {
            let mut buf = [0u8; 8192];
            let mut progress = false;
            let mut eof = false;
            loop {
                match self.tls.reader().read(&mut buf) {
                    Ok(0) => {
                        eof = true; // close_notify bersih dari peer
                        break;
                    }
                    Ok(n) => {
                        self.inbuf.extend_from_slice(&buf[..n]);
                        progress = true;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
            self.parse()?;
            if eof {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "close_notify",
                ));
            }
            Ok(progress)
        }

        fn parse(&mut self) -> io::Result<()> {
            loop {
                let Some((len, _)) = self.inbuf.split_first_chunk::<4>() else {
                    return Ok(());
                };
                let len = u32::from_be_bytes(*len) as usize;
                if len == 0 || len > MAX_WIRE_PAYLOAD {
                    return Err(invalid("panjang frame di luar batas"));
                }
                if self.inbuf.len() < 4 + len {
                    return Ok(());
                }
                let payload: Vec<u8> = self.inbuf.drain(..4 + len).skip(4).collect();
                self.dispatch(&payload)?;
            }
        }

        fn dispatch(&mut self, payload: &[u8]) -> io::Result<()> {
            let (tag, body) = payload.split_first().ok_or_else(|| invalid("kosong"))?;
            let item = match *tag {
                t if (1..=5).contains(&t) => Some(Inbound::Frame(Frame::decode(payload)?)),
                t if t == FrameTag::Msg.as_u8() => Some(Inbound::Msg(decode_msg_frame(body)?)),
                t if t == FrameTag::Part.as_u8() => self.parts.push(body)?.map(Inbound::Msg),
                _ => return Err(invalid("tag tak dikenal")),
            };
            if let Some(i) = item {
                let _ = self.in_tx.send(i); // penerima hilang = abaikan
            }
            Ok(())
        }
    }

    // ------------------------------------------------------------ loop

    fn run(
        mut s: Service,
        mut poll: Poll,
        cmd_rx: Receiver<Cmd>,
        iterations: Arc<AtomicU64>,
        lifetime: Arc<()>,
    ) {
        let mut events = Events::with_capacity(16);
        let mut deadline: Option<Instant> = None;
        let end = loop {
            iterations.fetch_add(1, Ordering::Relaxed);
            // 1. Kosongkan antrean keluar. Dilakukan SEBELUM poll: perintah yang
            //    tiba setelah ini sudah memicu Waker, dan Waker mio tidak hilang
            //    walau dipicu sebelum `poll` (event menunggu sampai dibaca).
            loop {
                match cmd_rx.try_recv() {
                    Ok(Cmd::Frame(f)) => s.out.push_frame(f),
                    Ok(Cmd::Msg(m)) => s.out.push_msg(m),
                    Ok(Cmd::Close) | Err(TryRecvError::Disconnected) => {
                        if !s.closing {
                            s.closing = true;
                            s.tls.send_close_notify();
                            deadline = Some(Instant::now() + CLOSE_GRACE);
                        }
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            // 2. Layani I/O (satu-satunya tempat I/O disentuh).
            if let Err(e) = s.service() {
                break e.kind();
            }
            if s.closing && !s.tls.wants_write() {
                break io::ErrorKind::ConnectionAborted;
            }
            // 3. Tidur sampai Waker. Tanpa tenggat kecuali saat menutup: tidak
            //    ada polling sibuk.
            let timeout = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break io::ErrorKind::TimedOut;
                    }
                    Some(left)
                }
                None => None,
            };
            match poll.poll(&mut events, timeout) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break e.kind(),
            }
        };
        let _ = s.in_tx.send(Inbound::Closed(end));
        s.io.shutdown();
        drop(lifetime); // satu-satunya pemegang kuat token umur
    }
}

// =====================================================================
// 2. KONTRAK PERILAKU MUX (dipertahankan WS-12)
// =====================================================================

/// Permukaan yang dipakai tes; sama dengan `MuxHandle` + `Receiver<Inbound>`.
/// `send_msg` memilih sendiri `Msg` atau `Part` menurut ukuran (di `Mux` nyata
/// itu tugas mux/enkoder).
trait MuxUnderTest: Send + Sync {
    fn send_frame(&self, f: Frame) -> Result<(), SendError>;
    fn send_msg(&self, m: Message) -> Result<(), SendError>;
    fn recv(&self, within: Duration) -> Option<Inbound>;
    fn binding(&self) -> ControlBinding;
    fn close(&self);
    /// Jumlah putaran loop mux. WAJIB disediakan adaptor (mis. lewat kait uji
    /// `dev-hooks`/`cfg(test)` di `Mux`): `idle_tidak_polling_sibuk` panik bila
    /// `None`, supaya bukti larangan polling sibuk tidak menjadi tes kosong.
    fn loop_iterations(&self) -> Option<u64> {
        None
    }
}

impl MuxUnderTest for purwarupa::ProtoMux {
    fn send_frame(&self, f: Frame) -> Result<(), SendError> {
        purwarupa::ProtoMux::send_frame(self, f)
    }
    fn send_msg(&self, m: Message) -> Result<(), SendError> {
        purwarupa::ProtoMux::send_msg(self, m)
    }
    fn recv(&self, within: Duration) -> Option<Inbound> {
        purwarupa::ProtoMux::recv(self, within)
    }
    fn binding(&self) -> ControlBinding {
        purwarupa::ProtoMux::binding(self)
    }
    fn close(&self) {
        purwarupa::ProtoMux::close(self)
    }
    fn loop_iterations(&self) -> Option<u64> {
        Some(self.iterations())
    }
}

type Spawn = fn(NbConnection) -> Arc<dyn MuxUnderTest>;

/// WS-12: ganti isi fungsi ini dengan `Mux::spawn(conn, cfg)` + adaptor
/// `MuxUnderTest` (mis. `send_msg` memilih Msg/Part). Tes di bawah tidak berubah.
const SPAWN: Spawn = spawn_purwarupa;

fn spawn_purwarupa(conn: NbConnection) -> Arc<dyn MuxUnderTest> {
    Arc::new(purwarupa::spawn(conn).expect("spawn purwarupa"))
}

mod tes_mux {
    use super::*;
    use std::time::Instant;
    use tetituts::lease::Input;
    use tetituts::proto::MAX_PART_BYTES;
    use tetituts::testkit::net::nb_connection_pair;
    use tetituts::testkit::DuplexOpts;

    fn mux_pair(opts: DuplexOpts) -> (Arc<dyn MuxUnderTest>, Arc<dyn MuxUnderTest>) {
        let pair = nb_connection_pair(opts).expect("pasangan NbConnection");
        (SPAWN(pair.client), SPAWN(pair.server))
    }

    fn big_text(len: usize, salt: usize) -> String {
        (0..len)
            .map(|i| char::from(b'a' + ((i * 7 + salt) % 26) as u8))
            .collect()
    }

    fn clip(version: u64, len: usize) -> Message {
        Message::ClipData {
            version,
            text: big_text(len, version as usize),
        }
    }

    fn ping(n: u8) -> Message {
        Message::Ping { n: u32::from(n) }
    }

    fn recv_n(m: &Arc<dyn MuxUnderTest>, n: usize) -> Vec<Inbound> {
        let end = Instant::now() + DEADLINE;
        let mut got = Vec::new();
        while got.len() < n {
            let left = end.saturating_duration_since(Instant::now());
            match m.recv(left) {
                Some(Inbound::Closed(k)) => panic!("tertutup dini: {k:?}; diterima {}", got.len()),
                Some(i) => got.push(i),
                None => panic!("tenggat: baru {} dari {n} item", got.len()),
            }
        }
        got
    }

    fn has_frame(v: &[Inbound], f: &Frame) -> bool {
        v.iter().any(|i| matches!(i, Inbound::Frame(x) if x == f))
    }
    fn has_msg(v: &[Inbound], m: &Message) -> bool {
        v.iter().any(|i| matches!(i, Inbound::Msg(x) if x == m))
    }

    fn sample_frames() -> [Frame; 2] {
        [
            Frame::Challenge {
                id: [1; 16],
                nonce: [2; 16],
            },
            Frame::Input {
                id: [1; 16],
                seq: 7,
                event: Input::Motion { dx: 3, dy: -4 },
            },
        ]
    }

    /// Satu Frame, satu Message inline, satu pesan ber-Part: DUA ARAH.
    #[test]
    fn frame_msg_dan_part_dua_arah() {
        let (a, b) = mux_pair(DuplexOpts::default());
        let big_ab = clip(1, 50_000);
        let big_ba = clip(2, 45_000);
        // Premis: lebih dari satu potongan di konfigurasi mana pun.
        const _: () = assert!(45_000 > MAX_PART_BYTES);
        let small = clip(3, 40);
        let [f1, f2] = sample_frames();

        for (tx, big) in [(&a, &big_ab), (&b, &big_ba)] {
            tx.send_frame(f1).unwrap();
            tx.send_frame(f2).unwrap();
            tx.send_msg(small.clone()).unwrap();
            tx.send_msg(ping(9)).unwrap();
            tx.send_msg(big.clone()).unwrap();
        }
        for (rx, big) in [(&b, &big_ab), (&a, &big_ba)] {
            let got = recv_n(rx, 5);
            assert!(has_frame(&got, &f1) && has_frame(&got, &f2), "{got:?}");
            assert!(has_msg(&got, &small), "Msg inline hilang");
            assert!(has_msg(&got, &ping(9)), "Msg tinggi hilang");
            assert!(has_msg(&got, big), "pesan ber-Part tidak cocok");
        }
    }

    /// Kirim bersamaan dari banyak thread (antrean keluar + Waker) sambil
    /// kedua arah mengalir; urutan per pengirim terjaga.
    #[test]
    fn banyak_pengirim_serentak_urutan_per_pengirim() {
        let (a, b) = mux_pair(DuplexOpts::default());
        const THREADS: u64 = 4;
        const EACH: u64 = 100;
        let mut hs = Vec::new();
        for t in 0..THREADS {
            let a = a.clone();
            hs.push(std::thread::spawn(move || {
                for i in 0..EACH {
                    a.send_msg(clip(t * 1000 + i, 20)).unwrap();
                }
            }));
        }
        // arah balik sekaligus
        for i in 0..EACH {
            b.send_msg(clip(9000 + i, 20)).unwrap();
        }
        for h in hs {
            h.join().unwrap();
        }
        let got = recv_n(&b, (THREADS * EACH) as usize);
        for t in 0..THREADS {
            let seq: Vec<u64> = got
                .iter()
                .filter_map(|i| match i {
                    Inbound::Msg(Message::ClipData { version, .. }) if version / 1000 == t => {
                        Some(*version)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(seq.len() as u64, EACH, "pengirim {t}");
            assert!(seq.windows(2).all(|w| w[0] < w[1]), "urutan {t}: {seq:?}");
        }
        let back = recv_n(&a, EACH as usize);
        assert_eq!(back.len() as u64, EACH);
    }

    /// Pipa kecil dan MTU kecil: penulisan sering `WouldBlock`; hanya Waker dari
    /// DuplexIo (ruang tersedia) yang melanjutkan. Dua arah, dua pesan besar
    /// serentak (tanpa kebuntuan).
    #[test]
    fn pipa_kecil_backpressure_dua_arah() {
        let opts = DuplexOpts {
            mtu: Some(512),
            capacity: 4096,
            ..DuplexOpts::default()
        };
        let (a, b) = mux_pair(opts);
        let ab = clip(11, 120_000);
        let ba = clip(12, 110_000);
        a.send_msg(ab.clone()).unwrap();
        b.send_msg(ba.clone()).unwrap();
        assert!(has_msg(&recv_n(&b, 1), &ab));
        assert!(has_msg(&recv_n(&a, 1), &ba));
    }

    /// Frame tinggi menyalip pesan besar yang sedang berjalan (tidak di
    /// belakang lebih dari satu Part + buffer terbatas) pada tautan berlaju.
    #[test]
    fn prioritas_tinggi_menyalip_part_di_tautan_lambat() {
        let opts = DuplexOpts {
            rate_bytes_per_sec: Some(200 * 1024),
            capacity: 8192,
            ..DuplexOpts::default()
        };
        let (a, b) = mux_pair(opts);
        let big = clip(21, 120_000);
        a.send_msg(big.clone()).unwrap();
        a.send_msg(ping(5)).unwrap();
        let got = recv_n(&b, 2);
        assert!(
            matches!(&got[0], Inbound::Msg(m) if *m == ping(5)),
            "Ping harus tiba sebelum pesan besar selesai: {:?}",
            got.iter()
                .map(|i| match i {
                    Inbound::Msg(Message::ClipData { .. }) => "ClipData",
                    Inbound::Msg(Message::Ping { .. }) => "Ping",
                    _ => "lain",
                })
                .collect::<Vec<_>>()
        );
        assert!(has_msg(&got, &big));
    }

    /// Terukur (3 kali): selisih putaran saat idle 400 ms = 0 di kedua sisi (loop
    /// tidur di `Waker`). Ambang 5 meloloskan beberapa bangun palsu pada mesin sibuk
    /// tetapi menangkap polling sekecil apa pun (`poll(10 ms)` = ~40 putaran).
    const IDLE_MAX_ROUNDS: u64 = 5;

    /// Setelah lalu lintas berhenti, loop tidur (menunggu Waker) dan tidak
    /// berputar: tidak ada thread polling sibuk.
    #[test]
    fn idle_tidak_polling_sibuk() {
        let (a, b) = mux_pair(DuplexOpts::default());
        a.send_msg(clip(31, 100)).unwrap();
        b.send_msg(clip(32, 100)).unwrap();
        recv_n(&b, 1);
        recv_n(&a, 1);
        std::thread::sleep(Duration::from_millis(100)); // biarkan mengendap
        let before = (a.loop_iterations(), b.loop_iterations());
        std::thread::sleep(Duration::from_millis(400));
        let after = (a.loop_iterations(), b.loop_iterations());
        let ((Some(a0), Some(b0)), (Some(a1), Some(b1))) = (before, after) else {
            panic!(
                "adaptor MuxUnderTest wajib menyediakan loop_iterations (penghitung putaran mux, mis. lewat kait uji)"
            );
        };
        assert!(
            a1 - a0 <= IDLE_MAX_ROUNDS,
            "A berputar {} kali saat idle",
            a1 - a0
        );
        assert!(
            b1 - b0 <= IDLE_MAX_ROUNDS,
            "B berputar {} kali saat idle",
            b1 - b0
        );
    }

    /// Penutupan bersih: lawan melihat `Closed`, token umur sesi dijatuhkan di
    /// kedua sisi (ControlBinding.is_alive() menjadi false).
    #[test]
    fn tutup_bersih_melepas_token_umur() {
        let (a, b) = mux_pair(DuplexOpts::default());
        let (ba, bb) = (a.binding(), b.binding());
        assert!(ba.is_alive() && bb.is_alive());
        a.send_msg(clip(41, 10)).unwrap();
        recv_n(&b, 1);
        a.close();
        let end = Instant::now() + DEADLINE;
        let closed = loop {
            let left = end.saturating_duration_since(Instant::now());
            match b.recv(left) {
                Some(Inbound::Closed(k)) => break k,
                Some(_) => {}
                None => panic!("B tidak melihat Closed"),
            }
        };
        let _ = closed; // jenis galat penutupan bersih ditetapkan WS-12
        while (ba.is_alive() || bb.is_alive()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!ba.is_alive(), "token umur A masih hidup");
        assert!(!bb.is_alive(), "token umur B masih hidup");
        assert_eq!(a.send_msg(clip(42, 10)), Err(SendError::Closed));
    }
}

// =====================================================================
// 3. rustls untuk D-07
// =====================================================================

mod d07 {
    use super::*;
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::client::Resumption;
    use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
    use rustls::pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime,
    };
    use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
    use rustls::server::{Acceptor, NoServerSessionStorage, WebPkiClientVerifier};
    use rustls::{
        AlertDescription, CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct,
        DistinguishedName, Error, HandshakeKind, RootCertStore, ServerConfig, SignatureScheme,
    };
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use tetituts::identity::{Identity, SERVER_NAME};
    use tetituts::pairing::MAX_CERTIFICATE_BYTES;
    use tetituts::ports::DuplexIo;
    use tetituts::proto::{ALPN_CONTROL, ALPN_DATA, ALPN_PAIR};
    use tetituts::testkit::net::pump_tls;
    use tetituts::testkit::{duplex_pair, DuplexOpts};

    type Store = Arc<Mutex<Vec<CertificateDer<'static>>>>;

    fn provider() -> Arc<CryptoProvider> {
        Arc::new(rustls::crypto::ring::default_provider())
    }

    /// Verifier trust-store: lolos hanya bila DER sertifikat klien PERSIS ada di
    /// store yang hidup saat itu. Store kosong tidak membangun akar apa pun;
    /// semuanya ditolak dengan `UnknownIssuer` (alert `unknown_ca`).
    #[derive(Debug)]
    struct TrustStoreVerifier {
        store: Store,
        provider: Arc<CryptoProvider>,
    }

    impl TrustStoreVerifier {
        fn new(store: Store) -> Self {
            Self {
                store,
                provider: provider(),
            }
        }
    }

    fn sig_schemes(p: &CryptoProvider) -> Vec<SignatureScheme> {
        p.signature_verification_algorithms.supported_schemes()
    }

    impl ClientCertVerifier for TrustStoreVerifier {
        fn root_hint_subjects(&self) -> &[DistinguishedName] {
            &[]
        }
        fn verify_client_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _now: UnixTime,
        ) -> Result<ClientCertVerified, Error> {
            let known = self
                .store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|c| c.as_ref() == end_entity.as_ref());
            if known {
                Ok(ClientCertVerified::assertion())
            } else {
                Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
            }
        }
        fn verify_tls12_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            sig_schemes(&self.provider)
        }
    }

    /// Verifier `pair/1`: sertifikat tak dikenal diterima HANYA bila jendela
    /// pemasangan terbuka; satu sertifikat, <= `MAX_CERTIFICATE_BYTES`.
    #[derive(Debug)]
    struct PairVerifier {
        window_open: Arc<AtomicBool>,
        provider: Arc<CryptoProvider>,
    }

    impl ClientCertVerifier for PairVerifier {
        fn root_hint_subjects(&self) -> &[DistinguishedName] {
            &[]
        }
        fn verify_client_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            intermediates: &[CertificateDer<'_>],
            _now: UnixTime,
        ) -> Result<ClientCertVerified, Error> {
            if !self.window_open.load(Ordering::SeqCst) {
                return Err(Error::InvalidCertificate(CertificateError::UnknownIssuer));
            }
            if !intermediates.is_empty() || end_entity.len() > MAX_CERTIFICATE_BYTES {
                return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
            }
            Ok(ClientCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            sig_schemes(&self.provider)
        }
    }

    /// Verifier server untuk `pair/1` di sisi pemrakarsa: kontak pertama, sertifikat
    /// penjawab belum dikenal, jadi diterima apa adanya (tanpa rantai, <= batas
    /// ukuran); bukti kepemilikan kunci tetap diperiksa lewat tanda tangan
    /// CertificateVerify. Penyematan terjadi sesudah SAS dikonfirmasi (D-08).
    #[derive(Debug)]
    struct AcceptAnyServer {
        provider: Arc<CryptoProvider>,
    }

    impl ServerCertVerifier for AcceptAnyServer {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp: &[u8],
            _now: UnixTime,
        ) -> Result<ServerCertVerified, Error> {
            if !intermediates.is_empty() || end_entity.len() > MAX_CERTIFICATE_BYTES {
                return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
            }
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            sig_schemes(&self.provider)
        }
    }

    // ------------------------------------------------------------ konfigurasi

    struct ServerSet {
        control: Arc<ServerConfig>,
        data: Arc<ServerConfig>,
        pair: Arc<ServerConfig>,
    }

    fn server_cfg(
        cert: &CertificateDer<'static>,
        key: &PrivateKeyDer<'static>,
        verifier: Arc<dyn ClientCertVerifier>,
        alpn: &[u8],
        resumption_off: bool,
    ) -> Arc<ServerConfig> {
        let mut cfg = ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![cert.clone()], key.clone_key())
            .expect("server cert");
        cfg.alpn_protocols = vec![alpn.to_vec()];
        if resumption_off {
            cfg.session_storage = Arc::new(NoServerSessionStorage {});
            cfg.send_tls13_tickets = 0;
        }
        Arc::new(cfg)
    }

    fn server_set(
        server: &Identity,
        store: Store,
        window: Arc<AtomicBool>,
        resumption_off: bool,
    ) -> ServerSet {
        let (cert, key) = identity_parts(server);
        let trust: Arc<dyn ClientCertVerifier> = Arc::new(TrustStoreVerifier::new(store));
        let pair_v: Arc<dyn ClientCertVerifier> = Arc::new(PairVerifier {
            window_open: window,
            provider: provider(),
        });
        ServerSet {
            control: server_cfg(&cert, &key, trust.clone(), ALPN_CONTROL, resumption_off),
            data: server_cfg(&cert, &key, trust, ALPN_DATA, resumption_off),
            pair: server_cfg(&cert, &key, pair_v, ALPN_PAIR, resumption_off),
        }
    }

    /// Sertifikat + kunci privat identitas lewat API publik (`credentials_for`).
    fn identity_parts(id: &Identity) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let other = Identity::generate().unwrap();
        let c = id
            .credentials_for(other.certificate().clone(), &other.fingerprint())
            .unwrap();
        (c.certificate, c.key)
    }

    fn client_cfg(
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        server_cert: &CertificateDer<'static>,
        alpn: &[u8],
        resumption_off: bool,
    ) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(server_cert.clone()).unwrap();
        let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, key)
            .expect("client cert");
        cfg.alpn_protocols = vec![alpn.to_vec()];
        if resumption_off {
            cfg.resumption = Resumption::disabled();
        }
        Arc::new(cfg)
    }

    fn client_of(
        id: &Identity,
        server: &Identity,
        alpn: &[u8],
        resumption_off: bool,
    ) -> Arc<ClientConfig> {
        let c = id
            .credentials_for(server.certificate().clone(), &server.fingerprint())
            .unwrap();
        client_cfg(vec![c.certificate], c.key, &c.peer, alpn, resumption_off)
    }

    // ------------------------------------------------------------ penggerak

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Which {
        Control,
        Data,
        Pair,
        Unknown,
        /// ClientHello tanpa ekstensi ALPN sama sekali (m-3).
        NoAlpn,
    }

    /// Rekaman TLS alert fatal `no_application_protocol` (120) dalam teks polos:
    /// tipe 21, versi 0x0303, panjang 2, level 2 (fatal), deskripsi 120.
    /// rustls 0.23 tidak punya API untuk menulis alert tanpa jalur galat
    /// (`send_fatal_alert` privat; `AcceptedAlert` hanya lahir dari galat), dan
    /// tanpa ekstensi ALPN rustls TIDAK galat (`hs.rs` hanya menolak di cabang
    /// `if let Some(their_protocols)`), jadi pemilih menulis rekaman ini sendiri.
    const ALERT_NO_APPLICATION_PROTOCOL: [u8; 7] = [21, 3, 3, 0, 2, 2, 120];

    fn pick(alpns: &[Vec<u8>]) -> Which {
        for a in alpns {
            if a == ALPN_CONTROL {
                return Which::Control;
            }
            if a == ALPN_DATA {
                return Which::Data;
            }
            if a == ALPN_PAIR {
                return Which::Pair;
            }
        }
        Which::Unknown
    }

    struct W<'a>(&'a mut dyn DuplexIo);
    impl Write for W<'_> {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.try_write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    struct R<'a>(&'a mut dyn DuplexIo);
    impl Read for R<'_> {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.try_read(b)
        }
    }

    /// `pump_tls` + penulisan alert setelah galat. Jebakan: `pump_tls` kembali
    /// segera saat `process_new_packets` gagal; alert di antrean TLS harus
    /// ditulis (`write_tls`) agar sampai ke lawan.
    fn pump(tls: &mut rustls::Connection, io: &mut dyn DuplexIo) -> Result<bool, Error> {
        match pump_tls(tls, io) {
            Ok(p) => Ok(p),
            Err(e) => {
                while tls.wants_write() {
                    match tls.write_tls(&mut W(io)) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
                match e.get_ref().and_then(|s| s.downcast_ref::<Error>()).cloned() {
                    Some(t) => Err(t),
                    None => panic!("galat I/O tak terduga: {e}"),
                }
            }
        }
    }

    struct Run {
        client: Option<rustls::Connection>,
        server: Option<rustls::Connection>,
        client_err: Option<Error>,
        server_err: Option<Error>,
        chosen: Option<Which>,
    }

    /// Jalankan jabat tangan dan teruskan sampai senyap (alert dan tiket sesi
    /// tiba setelah klien menganggap jabat tangan selesai di TLS 1.3).
    fn run(client_cfg: &Arc<ClientConfig>, set: &ServerSet) -> Run {
        let (mut cio, mut sio) = duplex_pair(DuplexOpts::default());
        let mut client: rustls::Connection = ClientConnection::new(
            client_cfg.clone(),
            ServerName::try_from(SERVER_NAME).unwrap(),
        )
        .unwrap()
        .into();
        let mut acceptor = Some(Acceptor::default());
        let mut r = Run {
            client: None,
            server: None,
            client_err: None,
            server_err: None,
            chosen: None,
        };
        for _ in 0..1000 {
            let mut progress = false;
            if r.client_err.is_none() {
                match pump(&mut client, &mut cio) {
                    Ok(p) => progress |= p,
                    Err(e) => {
                        r.client_err = Some(e);
                        progress = true;
                    }
                }
            }
            if let Some(acc) = acceptor.as_mut() {
                loop {
                    match acc.read_tls(&mut R(&mut sio)) {
                        Ok(0) => break,
                        Ok(_) => progress = true,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) => panic!("read_tls acceptor: {e}"),
                    }
                }
                match acc.accept() {
                    Ok(None) => {}
                    Ok(Some(accepted)) => {
                        let alpns: Option<Vec<Vec<u8>>> = accepted
                            .client_hello()
                            .alpn()
                            .map(|it| it.map(<[u8]>::to_vec).collect());
                        let Some(alpns) = alpns else {
                            // m-3: tanpa ekstensi ALPN rustls melanjutkan jabat tangan
                            // dengan `alpn_protocol() == None`; pemilih menolak eksplisit.
                            r.chosen = Some(Which::NoAlpn);
                            let _ = W(&mut sio).write_all(&ALERT_NO_APPLICATION_PROTOCOL);
                            r.server_err = Some(Error::NoApplicationProtocol);
                            acceptor = None;
                            continue;
                        };
                        let which = pick(&alpns);
                        r.chosen = Some(which);
                        // ALPN yang DITAWARKAN tetapi tak dikenal: konfigurasi terketat
                        // (control); rustls menolak dengan `no_application_protocol`
                        // karena `alpn_protocols` server tidak kosong. (Ini TIDAK berlaku
                        // bila ekstensi ALPN absen; itu ditolak di atas.)
                        let cfg = match which {
                            Which::Data => set.data.clone(),
                            Which::Pair => set.pair.clone(),
                            Which::Control | Which::Unknown | Which::NoAlpn => set.control.clone(),
                        };
                        acceptor = None;
                        progress = true;
                        match accepted.into_connection(cfg) {
                            Ok(conn) => r.server = Some(conn.into()),
                            Err((e, mut alert)) => {
                                let _ = alert.write_all(&mut W(&mut sio));
                                r.server_err = Some(e);
                            }
                        }
                    }
                    Err((e, mut alert)) => {
                        let _ = alert.write_all(&mut W(&mut sio));
                        r.server_err = Some(e);
                        acceptor = None;
                        progress = true;
                    }
                }
            } else if let (Some(s), None) = (r.server.as_mut(), r.server_err.as_ref()) {
                match pump(s, &mut sio) {
                    Ok(p) => progress |= p,
                    Err(e) => {
                        r.server_err = Some(e);
                        progress = true;
                    }
                }
            }
            if !progress {
                break;
            }
        }
        r.client = Some(client);
        r
    }

    impl Run {
        fn client(&self) -> &rustls::Connection {
            self.client.as_ref().unwrap()
        }
        fn established(&self) -> bool {
            self.client_err.is_none()
                && self.server_err.is_none()
                && self.client.as_ref().is_some_and(|c| !c.is_handshaking())
                && self.server.as_ref().is_some_and(|s| !s.is_handshaking())
                // m-3: setelah jabat tangan ALPN server wajib terpilih (bukan `None`).
                && self.server.as_ref().is_some_and(|s| s.alpn_protocol().is_some())
        }
    }

    struct World {
        server: Identity,
        known: Identity,
        stranger: Identity,
        store: Store,
        window: Arc<AtomicBool>,
    }

    fn world() -> World {
        let server = Identity::generate().unwrap();
        let known = Identity::generate().unwrap();
        let stranger = Identity::generate().unwrap();
        let store: Store = Arc::new(Mutex::new(vec![known.certificate().clone()]));
        World {
            server,
            known,
            stranger,
            store,
            window: Arc::new(AtomicBool::new(false)),
        }
    }

    fn unknown_ca(r: &Run) {
        assert_eq!(
            r.client_err,
            Some(Error::AlertReceived(AlertDescription::UnknownCA)),
            "klien harus menerima unknown_ca; server: {:?}",
            r.server_err
        );
        assert_eq!(
            r.server_err,
            Some(Error::InvalidCertificate(CertificateError::UnknownIssuer))
        );
    }

    // ------------------------------------------------------------ tes

    #[test]
    fn acceptor_memilih_konfigurasi_menurut_alpn() {
        let w = world();
        w.window.store(true, Ordering::SeqCst);
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        for (alpn, which) in [
            (ALPN_CONTROL, Which::Control),
            (ALPN_DATA, Which::Data),
            (ALPN_PAIR, Which::Pair),
        ] {
            let r = run(&client_of(&w.known, &w.server, alpn, true), &set);
            assert!(
                r.established(),
                "{which:?}: {:?} / {:?}",
                r.client_err,
                r.server_err
            );
            assert_eq!(r.chosen, Some(which));
            assert_eq!(r.client().alpn_protocol(), Some(alpn));
            let s = r.server.as_ref().unwrap();
            assert_eq!(s.alpn_protocol(), Some(alpn));
            // Pencocokan ulang pasca-jabat-tangan (D-07 butir 3): DER persis di store hidup.
            let peer = s.peer_certificates().and_then(|c| c.first()).unwrap();
            assert_eq!(peer, w.known.certificate());
            assert!(w.store.lock().unwrap().iter().any(|c| c == peer));
        }
    }

    #[test]
    fn alpn_tak_dikenal_ditolak_dengan_alert() {
        let w = world();
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        let r = run(
            &client_of(&w.known, &w.server, b"tetituts/lain/9", true),
            &set,
        );
        assert_eq!(r.chosen, Some(Which::Unknown));
        assert_eq!(r.server_err, Some(Error::NoApplicationProtocol));
        assert_eq!(
            r.client_err,
            Some(Error::AlertReceived(
                AlertDescription::NoApplicationProtocol
            ))
        );
    }

    /// m-3: ClientHello tanpa ekstensi ALPN tidak ditolak rustls sendiri; pemilih
    /// `Acceptor` wajib menolak eksplisit (alert `no_application_protocol`).
    #[test]
    fn tanpa_alpn_ditolak() {
        let w = world();
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        let mut cfg = Arc::unwrap_or_clone(client_of(&w.known, &w.server, ALPN_CONTROL, true));
        cfg.alpn_protocols = vec![];
        let r = run(&Arc::new(cfg), &set);
        assert_eq!(r.chosen, Some(Which::NoAlpn));
        assert!(r.server.is_none(), "tidak boleh ada ServerConnection");
        assert!(!r.established());
        assert_eq!(r.server_err, Some(Error::NoApplicationProtocol));
        assert_eq!(
            r.client_err,
            Some(Error::AlertReceived(
                AlertDescription::NoApplicationProtocol
            ))
        );
    }

    #[test]
    fn bukan_tls_ditolak_acceptor_dengan_alert() {
        let mut acc = Acceptor::default();
        let mut junk: &[u8] = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
        acc.read_tls(&mut junk).unwrap();
        let (err, mut alert) = match acc.accept() {
            Err(e) => e,
            Ok(_) => panic!("seharusnya galat"),
        };
        let mut out = Vec::new();
        alert.write_all(&mut out).unwrap();
        assert!(!out.is_empty(), "alert harus ditulis: {err:?}");
    }

    #[test]
    fn tak_dikenal_menerima_unknown_ca_di_control_dan_data() {
        let w = world();
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        for alpn in [ALPN_CONTROL, ALPN_DATA] {
            let r = run(&client_of(&w.stranger, &w.server, alpn, true), &set);
            unknown_ca(&r);
        }
    }

    #[test]
    fn trust_store_kosong_menerima_unknown_ca() {
        let w = world();
        w.store.lock().unwrap().clear();
        // Akar kosong pada verifier standar tidak dapat dibangun (F-12)...
        assert!(WebPkiClientVerifier::builder_with_provider(
            Arc::new(RootCertStore::empty()),
            provider()
        )
        .build()
        .is_err());
        // ...jadi verifier tolak-semua yang dipakai, juga untuk peer yang dulu dikenal.
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        for who in [&w.known, &w.stranger] {
            unknown_ca(&run(&client_of(who, &w.server, ALPN_CONTROL, true), &set));
        }
    }

    #[test]
    fn pencabutan_langsung_dengan_resumption_mati() {
        let w = world();
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        let cfg = client_of(&w.known, &w.server, ALPN_CONTROL, true);
        assert!(run(&cfg, &set).established());
        w.store.lock().unwrap().clear(); // dicabut
        unknown_ca(&run(&cfg, &set));
    }

    /// Kontrol negatif: dengan resumption MENYALA, peer yang dicabut tetap
    /// dapat melanjutkan sesi (verifier sertifikat klien tidak dipanggil ulang).
    /// Inilah alasan D-07 butir 2 wajib.
    #[test]
    fn kontrol_resumption_menyala_menembus_pencabutan() {
        let w = world();
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), false);
        let cfg = client_of(&w.known, &w.server, ALPN_CONTROL, false);
        let first = run(&cfg, &set);
        assert!(first.established());
        assert_eq!(first.client().handshake_kind(), Some(HandshakeKind::Full));
        w.store.lock().unwrap().clear(); // dicabut
        let second = run(&cfg, &set);
        assert_eq!(
            second.client().handshake_kind(),
            Some(HandshakeKind::Resumed)
        );
        assert!(
            second.established(),
            "resumption menembus pencabutan: {:?} / {:?}",
            second.client_err,
            second.server_err
        );
    }

    #[test]
    fn resumption_mati_di_klien_dan_server() {
        for (client_off, server_off) in [(true, true), (true, false), (false, true)] {
            let w = world();
            let set = server_set(&w.server, w.store.clone(), w.window.clone(), server_off);
            let cfg = client_of(&w.known, &w.server, ALPN_CONTROL, client_off);
            for n in 1..=3 {
                let r = run(&cfg, &set);
                assert!(r.established());
                assert_eq!(
                    r.client().handshake_kind(),
                    Some(HandshakeKind::Full),
                    "klien off={client_off} server off={server_off} jabat tangan {n}"
                );
                assert_eq!(
                    r.server.as_ref().unwrap().handshake_kind(),
                    Some(HandshakeKind::Full)
                );
            }
        }
    }

    #[test]
    fn pair_menerima_tak_dikenal_hanya_saat_jendela_terbuka() {
        let w = world();
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        let cfg = client_of(&w.stranger, &w.server, ALPN_PAIR, true);
        unknown_ca(&run(&cfg, &set)); // jendela tertutup
        w.window.store(true, Ordering::SeqCst);
        let r = run(&cfg, &set);
        assert!(r.established(), "{:?} / {:?}", r.client_err, r.server_err);
        let peer = r.server.as_ref().unwrap().peer_certificates().unwrap();
        assert_eq!(peer.len(), 1);
        assert_eq!(&peer[0], w.stranger.certificate());
        w.window.store(false, Ordering::SeqCst);
        unknown_ca(&run(&cfg, &set)); // ditutup lagi
    }

    #[test]
    fn pair_menolak_rantai_dan_sertifikat_terlalu_besar() {
        let w = world();
        w.window.store(true, Ordering::SeqCst);
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        let server_cert = w.server.certificate().clone();

        // (a) rantai dua sertifikat
        let (cert, key) = identity_parts(&w.stranger);
        let cfg = client_cfg(vec![cert.clone(), cert], key, &server_cert, ALPN_PAIR, true);
        let r = run(&cfg, &set);
        assert_eq!(
            r.server_err,
            Some(Error::InvalidCertificate(CertificateError::BadEncoding))
        );
        assert_eq!(
            r.client_err,
            Some(Error::AlertReceived(AlertDescription::BadCertificate))
        );

        // (b) satu sertifikat lebih besar dari MAX_CERTIFICATE_BYTES
        let sans: Vec<String> = (0..80)
            .map(|i| {
                let l = "a".repeat(55);
                format!("{l}.{l}.{l}.{l}.n{i:03}.example")
            })
            .collect();
        let key = rcgen::KeyPair::generate().unwrap();
        let big = rcgen::CertificateParams::new(sans)
            .unwrap()
            .self_signed(&key)
            .unwrap();
        assert!(
            big.der().len() > MAX_CERTIFICATE_BYTES,
            "{}",
            big.der().len()
        );
        let cfg = client_cfg(
            vec![big.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            &server_cert,
            ALPN_PAIR,
            true,
        );
        let r = run(&cfg, &set);
        assert_eq!(
            r.server_err,
            Some(Error::InvalidCertificate(CertificateError::BadEncoding))
        );
        assert_eq!(
            r.client_err,
            Some(Error::AlertReceived(AlertDescription::BadCertificate))
        );
    }

    /// Kontak pertama sungguhan: kedua sisi tidak saling mengenal. Pemrakarsa memakai
    /// verifier server terima-apa-adanya; kedua ujung mendapat exporter `E`
    /// identik (bahan SAS D-08) dan melihat sertifikat lawan yang benar.
    #[test]
    fn pair_kontak_pertama_kedua_sisi_tak_saling_kenal_dan_exporter_sama() {
        let w = world();
        w.window.store(true, Ordering::SeqCst);
        let set = server_set(&w.server, w.store.clone(), w.window.clone(), true);
        let c = w
            .stranger
            .credentials_for(w.server.certificate().clone(), &w.server.fingerprint())
            .unwrap();
        let mut cfg = ClientConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServer {
                provider: provider(),
            }))
            .with_client_auth_cert(vec![c.certificate], c.key)
            .unwrap();
        cfg.alpn_protocols = vec![ALPN_PAIR.to_vec()];
        cfg.resumption = Resumption::disabled();
        let r = run(&Arc::new(cfg), &set);
        assert!(r.established(), "{:?} / {:?}", r.client_err, r.server_err);
        let s = r.server.as_ref().unwrap();
        let label = b"EXPORTER-Tetituts-Pair-v1";
        let ec = r
            .client()
            .export_keying_material([0u8; 32], label, None)
            .unwrap();
        let es = s.export_keying_material([0u8; 32], label, None).unwrap();
        assert_eq!(ec, es);
        assert_ne!(ec, [0u8; 32]);
        assert_eq!(
            r.client().peer_certificates().unwrap()[0],
            *w.server.certificate()
        );
        assert_eq!(s.peer_certificates().unwrap()[0], *w.stranger.certificate());
    }
}

// =====================================================================
// 4. KAIT DENGAN KONTEKS (WS-04 sub-tugas 3)
// =====================================================================
//
// Dua "engine" tiruan (satu thread tiap engine) memanggil `SharingHooks` lewat
// `HookCtx`. Koneksi kendali = `transport::Connection` TLS loopback NYATA,
// dipakai untuk menurunkan `ControlBinding` (`control_binding`) dan memegang
// token umur sesi; pesan kendali (`Message`) lewat kanal dalam memori yang
// mewakili mux (mux sendiri dibuktikan di bagian 1-2). Koneksi data = TLS
// loopback nyata: dial + `send_data_offer` + `bind_data_with` di pekerja
// `cx.spawn`, sisi penerima-koneksi lewat `on_data_connection` (validasi M-2,
// ikat SEGERA di pekerja, lalu parkir koneksi TERIKAT bila jawaban belum ada).
// Catatan: `docs/kontrak/kait.md`.

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod kait {
    use super::DEADLINE;
    use rustls::pki_types::ServerName;
    use sha2::{Digest, Sha256};
    use std::any::Any;
    use std::collections::HashMap;
    use std::fs::File;
    use std::io;
    use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::{self, JoinHandle, ThreadId};
    use std::time::{Duration, Instant};
    use tetituts::engine::api::{
        DataDialer, EngineCommand, EngineEvent, HookCtx, HookHost, JobTx, Reply, SharingHooks,
        TransferState,
    };
    use tetituts::identity::{Identity, SERVER_NAME};
    use tetituts::link::{ControlBinding, SendError};
    use tetituts::ports::ClipboardBackend;
    use tetituts::proto::{
        decode_msg_frame, encode_msg_frame, ClipPayload, DeviceId, EntryKindWire, EntryWire,
        FocusView, LeasePurpose, Message, OfferId, Origin, Perms, Purpose, RejectReason,
        RouteClass,
    };
    use tetituts::testkit::net::credential_pair;
    use tetituts::testkit::MemoryClipboard;
    use tetituts::transfer_channel;
    use tetituts::transfer_manifest::{validate, EntryKind, ManifestEntry, ValidatedManifest};
    use tetituts::transfer_storage::{ReceivePosition, Receiver};
    use tetituts::transport::{Channel, Connection, Credentials};

    /// Koneksi kendali tiruan dan `connect_timeout` TCP (bukan koneksi data).
    const IO_TIMEOUT: Duration = Duration::from_secs(5);
    /// Tenggat jabat tangan TLS (D-06) per langkah; satu tenggat penyiapan penuh = kewajiban WS-10 (kait.md).
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
    /// D-13: tenggat I/O per frame setelah terikat (kelas rute).
    const FAST_IO: Duration = Duration::from_secs(30);
    const SLOW_IO: Duration = Duration::from_secs(120);
    const TICK: Duration = Duration::from_millis(20);
    const PARK_TTL: Duration = Duration::from_secs(5);
    /// m-1: batas parkir per peer, ditambah batas global.
    const MAX_PARKED_PER_PEER: usize = 4;
    const MAX_PARKED_TOTAL: usize = 16;
    /// B-2(b): bind serentak dimiliki kait sendiri (BUKAN slot engine); penuh -> tutup.
    const MAX_BINDS: usize = 8;
    /// Umur tawaran aktif di kait (M-2: "belum kedaluwarsa").
    const OFFER_TTL: Duration = Duration::from_secs(60);
    const FILE_BYTES: usize = 1024;

    fn class_timeout(class: Option<RouteClass>) -> Duration {
        match class {
            Some(RouteClass::Slow) => SLOW_IO,
            Some(RouteClass::Fast) | None => FAST_IO,
        }
    }

    // ------------------------------------------------------------ pembantu

    type Log = Arc<Mutex<Vec<String>>>;

    fn note(log: &Log, s: impl Into<String>) {
        log.lock().unwrap_or_else(|e| e.into_inner()).push(s.into());
    }

    fn snapshot(log: &Log) -> Vec<String> {
        log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Tunggu entri log persis ada; kembalikan indeksnya. Bertenggat.
    fn wait_for(log: &Log, what: &str) -> usize {
        let end = Instant::now() + DEADLINE;
        loop {
            if let Some(i) = snapshot(log).iter().position(|x| x == what) {
                return i;
            }
            assert!(
                Instant::now() < end,
                "tenggat menunggu {what:?}; log: {:?}",
                snapshot(log)
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn index_of(log: &Log, what: &str) -> usize {
        snapshot(log)
            .iter()
            .position(|x| x == what)
            .unwrap_or_else(|| panic!("tidak ada {what:?}: {:?}", snapshot(log)))
    }

    fn micros(t0: Instant) -> u128 {
        t0.elapsed().as_micros()
    }

    /// Gerbang uji: pekerja menunggu sampai dibuka (bertenggat).
    struct Gate {
        open: Mutex<bool>,
        cv: Condvar,
    }

    impl Gate {
        fn new(open: bool) -> Arc<Self> {
            Arc::new(Gate {
                open: Mutex::new(open),
                cv: Condvar::new(),
            })
        }
        fn release(&self) {
            *self.open.lock().unwrap() = true;
            self.cv.notify_all();
        }
        fn is_open(&self) -> bool {
            *self.open.lock().unwrap()
        }
        fn wait(&self) {
            let g = self.open.lock().unwrap();
            let _ = self
                .cv
                .wait_timeout_while(g, DEADLINE, |open| !*open)
                .unwrap();
        }
    }

    // ------------------------------------------------------------ engine tiruan

    #[allow(clippy::large_enum_variant)] // tes: Connection besar, jumlah sedikit
    enum Inbox {
        Cmd(EngineCommand, mpsc::Sender<Reply>),
        Msg {
            from: DeviceId,
            msg: Message,
        },
        Data {
            peer: DeviceId,
            offer: OfferId,
            conn: Connection,
        },
        DropSession,
        /// Sesi peer yang sama tersambung ulang: token baru, generasi + 1.
        Reconnect,
        Wake,
        Stop,
    }

    struct DialSetup {
        creds: Arc<Credentials>,
        addr: SocketAddr,
    }

    struct MockHost {
        me: DeviceId,
        other: DeviceId,
        controller: bool,
        peer_inbox: mpsc::Sender<Inbox>,
        events: mpsc::Sender<EngineEvent>,
        /// `Some` selama sesi hidup; token umur HANYA di sini (pemilik = "mux").
        lifetime: Option<Arc<()>>,
        binding: ControlBinding,
        generation: u64,
        /// Peer lain yang tepercaya dan punya sesi sendiri di host ini (tes M-2).
        extra: HashMap<DeviceId, ControlBinding>,
        /// Token umur + koneksi kendali peer lain (ditahan agar sesinya hidup).
        _extra_keep: Vec<Box<dyn Any + Send>>,
        /// Koneksi kendali nyata, ditahan agar TLS tetap hidup.
        _control: Connection,
        dial: Option<DialSetup>,
        clip: MemoryClipboard,
        job_tx: JobTx,
        engine_tid: Arc<Mutex<Option<ThreadId>>>,
        log: Log,
        t0: Instant,
    }

    impl HookHost for MockHost {
        fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), SendError> {
            if peer != self.other || self.lifetime.is_none() {
                return Err(SendError::Closed);
            }
            // Lewat codec kawat sungguhan (batas bidang + ukuran inline).
            let wire = encode_msg_frame(&msg).map_err(|_| SendError::Closed)?;
            let back = decode_msg_frame(&wire).map_err(|_| SendError::Closed)?;
            self.peer_inbox
                .send(Inbox::Msg {
                    from: self.me,
                    msg: back,
                })
                .map_err(|_| SendError::Closed)
        }
        fn data_dialer(&self, peer: DeviceId) -> Option<DataDialer> {
            if peer != self.other || self.lifetime.is_none() {
                return None;
            }
            let setup = self.dial.as_ref()?;
            let (creds, addr) = (setup.creds.clone(), setup.addr);
            let binding = self.binding.clone();
            let io_timeout = class_timeout(self.route_class(peer));
            let (tid, log, t0) = (self.engine_tid.clone(), self.log.clone(), self.t0);
            Some(DataDialer::from_fn(move |offer| {
                // Seluruh dial/jabat tangan/pembuka/pengikatan di thread pekerja.
                if *tid.lock().unwrap() == Some(thread::current().id()) {
                    note(&log, "dial_on_engine_thread");
                }
                note(&log, format!("dial_start@{}", micros(t0)));
                let r = (|| -> io::Result<Connection> {
                    let sock = TcpStream::connect_timeout(&addr, IO_TIMEOUT)?;
                    let mut conn = creds
                        .connect(
                            sock,
                            ServerName::try_from(SERVER_NAME).map_err(io::Error::other)?,
                            Channel::Data,
                            HANDSHAKE_TIMEOUT,
                        )
                        .map_err(|e| io::Error::other(e.to_string()))?;
                    conn.send_data_offer(offer)?;
                    conn.bind_data_with(&binding, offer)
                        .map_err(|e| io::Error::other(e.to_string()))?;
                    // D-13: setelah terikat, tenggat per frame = kelas rute.
                    conn.set_io_timeout(io_timeout)?;
                    Ok(conn)
                })();
                note(&log, format!("dial_end@{}", micros(t0)));
                r
            }))
        }
        fn binding(&self, peer: DeviceId) -> Option<ControlBinding> {
            if peer == self.other {
                return self.lifetime.is_some().then(|| self.binding.clone());
            }
            self.extra.get(&peer).cloned()
        }
        fn route_class(&self, peer: DeviceId) -> Option<RouteClass> {
            (peer == self.other || self.extra.contains_key(&peer)).then_some(RouteClass::Fast)
        }
        fn emit(&mut self, ev: EngineEvent) {
            let _ = self.events.send(ev);
        }
        fn perms(&self, peer: DeviceId) -> Option<(Perms, Perms)> {
            let all = Perms {
                control: true,
                broadcast: true,
                clip_read: true,
                clip_write: true,
                files_send: true,
                files_receive: true,
            };
            (peer == self.other).then_some((all, all))
        }
        fn peers(&self) -> Vec<DeviceId> {
            vec![self.other]
        }
        fn focus(&self) -> FocusView {
            FocusView::Local
        }
        fn is_controller(&self) -> bool {
            self.controller
        }
        fn lease_active(&self, _peer: DeviceId) -> bool {
            false
        }
        fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
            &mut self.clip
        }
        fn spawn(&mut self, name: &str, job: Box<dyn FnOnce(JobTx) + Send>) {
            let tx = self.job_tx.clone();
            thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || job(tx))
                .expect("spawn pekerja");
        }
        fn now(&self) -> Instant {
            Instant::now()
        }
    }

    fn engine_loop(
        mut hooks: Box<dyn SharingHooks>,
        mut host: MockHost,
        rx: mpsc::Receiver<Inbox>,
        job_rx: mpsc::Receiver<Box<dyn Any + Send>>,
        answer_gate: Arc<Gate>,
    ) {
        *host.engine_tid.lock().unwrap() = Some(thread::current().id());
        let (other, t0) = (host.other, host.t0);
        // `TransferAnswer` yang ditahan gerbang (mensimulasikan mux yang lambat
        // menyerahkan jawaban sementara koneksi data sudah tiba). Loop tetap berputar.
        let mut held: Vec<(DeviceId, Message)> = Vec::new();
        loop {
            if answer_gate.is_open() {
                for (from, msg) in std::mem::take(&mut held) {
                    hooks.on_message(&mut HookCtx::new(&mut host), from, &msg);
                }
            }
            match rx.recv_timeout(TICK) {
                Ok(Inbox::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Inbox::Cmd(cmd, reply)) => {
                    hooks.on_command(&mut HookCtx::new(&mut host), &cmd);
                    let _ = reply.send(Reply::Done);
                }
                Ok(Inbox::Msg { from, msg }) => {
                    if matches!(msg, Message::TransferAnswer { .. }) && !answer_gate.is_open() {
                        note(&host.log, "answer_held");
                        held.push((from, msg));
                    } else {
                        hooks.on_message(&mut HookCtx::new(&mut host), from, &msg)
                    }
                }
                Ok(Inbox::Data { peer, offer, conn }) => {
                    hooks.on_data_connection(&mut HookCtx::new(&mut host), peer, offer, conn)
                }
                Ok(Inbox::DropSession) => {
                    host.lifetime = None; // token umur dijatuhkan: ControlBinding mati
                    hooks.on_peer_gone(&mut HookCtx::new(&mut host), other);
                }
                Ok(Inbox::Reconnect) => {
                    host.lifetime = None; // generasi lama mati
                    hooks.on_peer_gone(&mut HookCtx::new(&mut host), other);
                    let life = Arc::new(());
                    host.generation += 1;
                    host.binding = host
                        ._control
                        .control_binding(Arc::downgrade(&life), host.generation)
                        .expect("control_binding sambung ulang");
                    host.lifetime = Some(life);
                    note(&host.log, format!("session_gen={}", host.generation));
                }
                Ok(Inbox::Wake) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            while let Ok(job) = job_rx.try_recv() {
                hooks.on_job(&mut HookCtx::new(&mut host), job);
            }
            hooks.tick(&mut HookCtx::new(&mut host), Instant::now());
            // Pengganti event `State`: satu per putaran loop, bercap waktu.
            let _ = host.events.send(EngineEvent::Notice {
                code: "state",
                message: micros(t0).to_string(),
            });
        }
    }

    struct Eng {
        tx: mpsc::Sender<Inbox>,
        events: mpsc::Receiver<EngineEvent>,
        log: Log,
        join: Option<JoinHandle<()>>,
    }

    impl Eng {
        /// Kirim perintah; kembalikan lama sampai dibalas.
        fn call(&self, cmd: EngineCommand) -> Duration {
            let (rtx, rrx) = mpsc::channel();
            let start = Instant::now();
            self.tx.send(Inbox::Cmd(cmd, rtx)).expect("engine hidup");
            assert!(
                matches!(rrx.recv_timeout(DEADLINE), Ok(Reply::Done)),
                "perintah tidak dibalas"
            );
            start.elapsed()
        }
    }

    impl Drop for Eng {
        fn drop(&mut self) {
            let _ = self.tx.send(Inbox::Stop);
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    // ------------------------------------------------------------ kait tiruan

    #[derive(Clone)]
    struct Cfg {
        /// Pendial men-dial segera setelah mengirim TransferOffer (tanpa menunggu jawaban).
        dial_early: bool,
        /// Penyerahan `TransferAnswer` ke engine ini ditahan sampai dibuka.
        answer_gate: Arc<Gate>,
        /// `on_peer_gone` tidak membuang tawaran (hanya parkir): kait yang
        /// mempertahankan tawaran lintas sambung ulang, agar generasi sesi
        /// (bukan hilangnya entri) yang menolak hasil job lama.
        keep_on_gone: bool,
        /// Penerima menunda `Receiver::begin` (dan karenanya `TransferAnswer`) sampai dibuka.
        receiver_gate: Arc<Gate>,
        /// Pekerja dial menahan hasilnya sampai dibuka.
        dialed_gate: Arc<Gate>,
    }

    impl Cfg {
        fn plain() -> Self {
            Cfg {
                dial_early: false,
                answer_gate: Gate::new(true),
                keep_on_gone: false,
                receiver_gate: Gate::new(true),
                dialed_gate: Gate::new(true),
            }
        }
    }

    type Prepared = io::Result<(Vec<EntryWire>, Vec<[u8; 32]>)>;

    /// Hasil pekerja; selalu membawa identitas tawaran dan generasi sesi.
    enum Job {
        Prepared {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: Prepared,
        },
        ReceiverReady {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: io::Result<Receiver>,
        },
        /// Pengendali PENGIRIM: koneksi data terdial, terikat.
        Dialed {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: io::Result<Connection>,
        },
        /// Pengendali PENERIMA: koneksi data terdial, terikat (arah D-13 yang sebenarnya).
        DialedIn {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: io::Result<Connection>,
        },
        Sent {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: io::Result<()>,
        },
        /// Koneksi data MASUK (sisi penerima-koneksi, pengirim atau penerima) selesai diikat.
        Bound {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: io::Result<Connection>,
        },
        Received {
            offer: OfferId,
            peer: DeviceId,
            gen: u64,
            res: io::Result<()>,
        },
    }

    struct OutState {
        peer: DeviceId,
        gen: u64,
        path: PathBuf,
        manifest: Option<ValidatedManifest>,
        /// `Some(resume)` setelah TransferAnswer diterima.
        answer: Option<Option<(u32, u64)>>,
        conn: Option<Connection>,
        dialing: bool,
        /// Koneksi data masuk untuk tawaran ini sudah diterima (sekali pakai).
        used: bool,
        expires: Instant,
    }

    struct InState {
        peer: DeviceId,
        gen: u64,
        receiver: Option<Receiver>,
        answered: bool,
        dialing: bool,
        used: bool,
        expires: Instant,
    }

    /// Koneksi data TERIKAT yang menunggu jawaban/kesiapan; tidak dibaca/ditulis.
    struct Parked {
        offer: OfferId,
        peer: DeviceId,
        conn: Connection,
        since: Instant,
    }

    struct FileHooks {
        me: DeviceId,
        cfg: Cfg,
        recv_dir: PathBuf,
        log: Log,
        engine_tid: Arc<Mutex<Option<ThreadId>>>,
        out: HashMap<OfferId, OutState>,
        inc: HashMap<OfferId, InState>,
        clip_seen: Vec<OfferId>,
        parked: Vec<Parked>,
        /// B-2(b): bind berjalan (naik saat `cx.spawn` bind, turun di `on_job(Bound)`).
        binds: usize,
    }

    fn session_ok(cx: &HookCtx<'_>, peer: DeviceId, gen: u64) -> bool {
        cx.binding(peer)
            .is_some_and(|b| b.is_alive() && b.generation() == gen)
    }

    /// D-13 (B-1): predikat arah PER PEER. `data_dialer(peer)` adalah `Some` JIKA DAN
    /// HANYA JIKA perangkat ini klien TLS koneksi kendali yang hidup untuk `peer`
    /// (dua pengendali: sisi klien koneksi yang dipertahankan D-06). Jadi `true` =
    /// "sisi ini pembuka kanal data untuk `peer`"; `false` = sisi ini penerima koneksi.
    /// BUKAN `cx.is_controller()`: server TLS kendali yang juga pengendali tetap
    /// penerima koneksi data.
    fn opens_data(cx: &HookCtx<'_>, peer: DeviceId) -> bool {
        cx.data_dialer(peer).is_some()
    }

    /// Alasan hasil job dianggap basi (untuk log dan tes).
    fn stale_why(cx: &HookCtx<'_>, peer: DeviceId, gen: u64, entry_ok: bool) -> &'static str {
        if !entry_ok {
            return "entry";
        }
        match cx.binding(peer) {
            None => "no_session",
            Some(b) if !b.is_alive() => "dead",
            Some(b) if b.generation() != gen => "gen",
            Some(_) => "ok",
        }
    }

    fn authorizer(binding: ControlBinding) -> impl FnMut() -> io::Result<()> {
        move || {
            if binding.is_alive() {
                Ok(())
            } else {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
    }

    fn prepare(path: &PathBuf) -> Prepared {
        let bytes = std::fs::read(path)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::other("nama"))?
            .to_owned();
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        Ok((
            vec![EntryWire {
                path: name,
                kind: EntryKindWire::File,
                size: bytes.len() as u64,
            }],
            vec![hash],
        ))
    }

    impl FileHooks {
        fn chk(&self) {
            if *self.engine_tid.lock().unwrap() != Some(thread::current().id()) {
                note(&self.log, "hook_off_engine_thread");
            }
        }

        fn origin(&self) -> Origin {
            Origin {
                id: self.me,
                name: "uji".into(),
            }
        }

        /// Parkir koneksi TERIKAT (batas per peer + global; TTL di `tick`).
        fn park(&mut self, cx: &HookCtx<'_>, offer: OfferId, peer: DeviceId, conn: Connection) {
            let of_peer = self.parked.iter().filter(|p| p.peer == peer).count();
            if of_peer < MAX_PARKED_PER_PEER && self.parked.len() < MAX_PARKED_TOTAL {
                self.parked.push(Parked {
                    offer,
                    peer,
                    conn,
                    since: cx.now(),
                });
                note(&self.log, "parked");
            } else {
                note(&self.log, "park_full_dropped");
            }
        }

        /// Lepas parkir: cocokkan `(offer, peer)`, bukan `offer` saja (M-2).
        fn take_parked(&mut self, offer: OfferId, peer: DeviceId) -> Option<Connection> {
            let k = self
                .parked
                .iter()
                .position(|p| p.offer == offer && p.peer == peer)?;
            Some(self.parked.remove(k).conn)
        }

        /// Pengendali pengirim: dial koneksi data untuk tawaran keluar.
        fn start_dial(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
            let Some(o) = self.out.get_mut(&offer) else {
                return;
            };
            if o.dialing {
                return;
            }
            let Some(dialer) = cx.data_dialer(o.peer) else {
                note(&self.log, "no_dialer");
                return;
            };
            o.dialing = true;
            let (peer, gen, gate) = (o.peer, o.gen, self.cfg.dialed_gate.clone());
            cx.spawn(
                "dial",
                Box::new(move |tx| {
                    let res = dialer.open(offer);
                    gate.wait();
                    tx.send(Box::new(Job::Dialed {
                        offer,
                        peer,
                        gen,
                        res,
                    }));
                }),
            );
        }

        /// Pengendali PENERIMA: dial setelah jawaban terkirim (arah D-13).
        fn start_dial_in(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
            let Some(i) = self.inc.get_mut(&offer) else {
                return;
            };
            if i.dialing {
                return;
            }
            let Some(dialer) = cx.data_dialer(i.peer) else {
                note(&self.log, "no_dialer");
                return;
            };
            i.dialing = true;
            let (peer, gen, gate) = (i.peer, i.gen, self.cfg.dialed_gate.clone());
            cx.spawn(
                "dial_in",
                Box::new(move |tx| {
                    let res = dialer.open(offer);
                    gate.wait();
                    tx.send(Box::new(Job::DialedIn {
                        offer,
                        peer,
                        gen,
                        res,
                    }));
                }),
            );
        }

        fn start_send(&mut self, cx: &mut HookCtx<'_>, offer: OfferId) {
            let Some(o) = self.out.get_mut(&offer) else {
                return;
            };
            let (Some(resume), Some(manifest)) = (o.answer, o.manifest.clone()) else {
                return;
            };
            let Some(binding) = cx.binding(o.peer) else {
                return;
            };
            let Some(conn) = o.conn.take() else { return };
            let (peer, gen, path) = (o.peer, o.gen, o.path.clone());
            cx.spawn(
                "send",
                Box::new(move |tx| {
                    let res = (|| {
                        let mut files = [Some(File::open(&path)?)];
                        transfer_channel::send(
                            conn,
                            &manifest,
                            &mut files,
                            resume.map(|(i, o)| ReceivePosition {
                                file_index: i as usize,
                                offset: o,
                            }),
                            authorizer(binding),
                        )
                    })();
                    tx.send(Box::new(Job::Sent {
                        offer,
                        peer,
                        gen,
                        res,
                    }));
                }),
            );
        }

        fn start_receive(
            &mut self,
            cx: &mut HookCtx<'_>,
            offer: OfferId,
            peer: DeviceId,
            conn: Connection,
        ) {
            let Some(binding) = cx.binding(peer) else {
                note(&self.log, "receive_no_session");
                return;
            };
            let Some((gen, mut receiver)) = self
                .inc
                .get_mut(&offer)
                .and_then(|i| i.receiver.take().map(|r| (i.gen, r)))
            else {
                return;
            };
            cx.spawn(
                "receive",
                Box::new(move |tx| {
                    let res = transfer_channel::receive(conn, &mut receiver, authorizer(binding))
                        .and_then(|()| receiver.publish("received"));
                    tx.send(Box::new(Job::Received {
                        offer,
                        peer,
                        gen,
                        res,
                    }));
                }),
            );
        }

        /// Ikat SEGERA di pekerja, tanpa menunggu jawaban. Pekerja SELALU mengirim
        /// `Job::Bound` (sukses atau gagal): itulah yang menurunkan penghitung `binds`.
        fn start_bind(
            &mut self,
            cx: &mut HookCtx<'_>,
            peer: DeviceId,
            offer: OfferId,
            mut conn: Connection,
        ) {
            let Some(binding) = cx.binding(peer) else {
                note(&self.log, "bind_no_session");
                return;
            };
            // n-2: job distempel generasi BINDING yang dipakai bind. Tawaran yang
            // dilanjutkan di sesi baru (`Suspended`, D-13) memperbarui generasi entri.
            let gen = binding.generation();
            if let Some(o) = self.out.get_mut(&offer) {
                o.gen = gen;
            } else if let Some(i) = self.inc.get_mut(&offer) {
                i.gen = gen;
            } else {
                return;
            }
            self.binds += 1;
            let io_timeout = class_timeout(cx.route_class(peer));
            note(&self.log, "bind_start");
            cx.spawn(
                "bind",
                Box::new(move |tx| {
                    let res = conn
                        .bind_data_with(&binding, offer)
                        .map_err(|e| io::Error::other(e.to_string()))
                        // D-13: setelah terikat, tenggat per frame = kelas rute.
                        .and_then(|()| conn.set_io_timeout(io_timeout))
                        .map(|()| conn);
                    tx.send(Box::new(Job::Bound {
                        offer,
                        peer,
                        gen,
                        res,
                    }));
                }),
            );
        }
    }

    impl SharingHooks for FileHooks {
        fn on_message(&mut self, cx: &mut HookCtx<'_>, peer: DeviceId, msg: &Message) {
            self.chk();
            match msg {
                Message::ClipOffer {
                    payload: ClipPayload::Files { offer },
                    ..
                } => {
                    self.clip_seen.push(*offer);
                    note(&self.log, "clip_offer");
                }
                Message::TransferOffer {
                    offer,
                    entries,
                    hashes,
                    ..
                } => {
                    let (Some(gen), true) = (
                        cx.binding(peer).map(|b| b.generation()),
                        self.clip_seen.contains(offer),
                    ) else {
                        note(&self.log, "offer_ignored");
                        return;
                    };
                    let manifest = validate(
                        entries
                            .iter()
                            .map(|e| ManifestEntry {
                                path: e.path.clone(),
                                kind: match e.kind {
                                    EntryKindWire::File => EntryKind::File,
                                    EntryKindWire::Directory => EntryKind::Directory,
                                },
                                size: e.size,
                            })
                            .collect(),
                    );
                    let Ok(manifest) = manifest else {
                        let _ = cx.send(
                            peer,
                            Message::TransferAnswer {
                                offer: *offer,
                                accept: false,
                                resume: None,
                                why: Some(RejectReason::InvalidManifest),
                            },
                        );
                        return;
                    };
                    self.inc.insert(
                        *offer,
                        InState {
                            peer,
                            gen,
                            receiver: None,
                            answered: false,
                            dialing: false,
                            used: false,
                            expires: cx.now() + OFFER_TTL,
                        },
                    );
                    note(&self.log, "offer_recv");
                    let (offer, hashes, dir) = (*offer, hashes.clone(), self.recv_dir.clone());
                    let gate = self.cfg.receiver_gate.clone();
                    cx.spawn(
                        "receiver",
                        Box::new(move |tx| {
                            gate.wait();
                            // Disk di pekerja, bukan di thread engine.
                            let res = Receiver::begin(&dir, manifest, hashes, 1 << 20);
                            tx.send(Box::new(Job::ReceiverReady {
                                offer,
                                peer,
                                gen,
                                res,
                            }));
                        }),
                    );
                }
                Message::TransferAnswer {
                    offer,
                    accept,
                    resume,
                    ..
                } => {
                    let Some(o) = self.out.get_mut(offer) else {
                        return;
                    };
                    if o.peer != peer {
                        note(&self.log, "answer_wrong_peer");
                        return;
                    }
                    if o.answer.is_some() {
                        return;
                    }
                    if !accept {
                        note(&self.log, "answer_declined");
                        // D-13: jawaban menolak -> koneksi terparkir `(offer, peer)` ditutup.
                        if self.take_parked(*offer, peer).is_some() {
                            note(&self.log, "park_declined_dropped");
                        }
                        self.out.remove(offer);
                        return;
                    }
                    o.answer = Some(*resume);
                    note(&self.log, "answer_recv");
                    let have_conn = o.conn.is_some();
                    // Koneksi data TERIKAT yang sudah menunggu di parkir (sisi penerima-koneksi).
                    let parked = if have_conn {
                        None
                    } else {
                        self.take_parked(*offer, peer)
                    };
                    if let Some(conn) = parked {
                        if let Some(o) = self.out.get_mut(offer) {
                            o.conn = Some(conn);
                        }
                        note(&self.log, "unparked");
                        self.start_send(cx, *offer);
                    } else if have_conn {
                        self.start_send(cx, *offer);
                    } else if opens_data(cx, peer) && !self.cfg.dial_early {
                        self.start_dial(cx, *offer);
                    }
                }
                _ => {}
            }
        }

        fn on_command(&mut self, cx: &mut HookCtx<'_>, cmd: &EngineCommand) {
            self.chk();
            if let EngineCommand::SendFiles { peer, paths } = cmd {
                let (Some(b), Some(path)) = (cx.binding(*peer), paths.first()) else {
                    note(&self.log, "send_no_session");
                    return;
                };
                let offer = [0x42u8; 16];
                self.out.insert(
                    offer,
                    OutState {
                        peer: *peer,
                        gen: b.generation(),
                        path: path.clone(),
                        manifest: None,
                        answer: None,
                        conn: None,
                        dialing: false,
                        used: false,
                        expires: cx.now() + OFFER_TTL,
                    },
                );
                let _ = cx.send(
                    *peer,
                    Message::ClipOffer {
                        version: 1,
                        origin: self.origin(),
                        explicit: true,
                        payload: ClipPayload::Files { offer },
                    },
                );
                let (path, peer, gen) = (path.clone(), *peer, b.generation());
                cx.spawn(
                    "prepare",
                    Box::new(move |tx| {
                        let res = prepare(&path);
                        tx.send(Box::new(Job::Prepared {
                            offer,
                            peer,
                            gen,
                            res,
                        }));
                    }),
                );
            }
        }

        fn on_focus_changed(&mut self, _cx: &mut HookCtx<'_>, _old: FocusView, _new: FocusView) {}

        fn on_target_lease_changed(
            &mut self,
            _cx: &mut HookCtx<'_>,
            _active: Option<(DeviceId, LeasePurpose)>,
        ) {
        }

        fn on_peer_gone(&mut self, _cx: &mut HookCtx<'_>, peer: DeviceId) {
            self.chk();
            // m-1: hanya milik `peer` itu; peer lain tidak terganggu.
            self.parked.retain(|p| p.peer != peer); // koneksi terparkir sesi yang mati: tutup
            if !self.cfg.keep_on_gone {
                self.out.retain(|_, o| o.peer != peer);
                self.inc.retain(|_, i| i.peer != peer);
            }
            note(&self.log, "peer_gone");
        }

        /// Kewajiban pemanggil (M-2): pemilik == `conn.peer_device()` (`peer`), arah,
        /// status, sekali pakai (ditandai DI SINI, thread engine), belum kedaluwarsa.
        /// Lolos -> ikat SEGERA di pekerja; gagal -> `conn` dijatuhkan (ditutup), tidak diparkir.
        fn on_data_connection(
            &mut self,
            cx: &mut HookCtx<'_>,
            peer: DeviceId,
            offer: OfferId,
            conn: Connection,
        ) {
            self.chk();
            note(&self.log, "data_conn_arrived");
            // Arah D-13: koneksi MASUK hanya sah bila sisi ini BUKAN pembuka untuk `peer`.
            if opens_data(cx, peer) {
                note(&self.log, "reject_direction");
                return;
            }
            let (owner, used, expires) = if let Some(o) = self.out.get(&offer) {
                (o.peer, o.used || o.conn.is_some(), o.expires)
            } else if let Some(i) = self.inc.get(&offer) {
                (i.peer, i.used, i.expires)
            } else {
                note(&self.log, "reject_unknown");
                return;
            };
            if owner != peer {
                note(&self.log, "reject_owner");
                return;
            }
            if used {
                note(&self.log, "reject_reused");
                return;
            }
            if cx.now() >= expires {
                note(&self.log, "reject_expired");
                return;
            }
            // B-2(b): batas bind serentak milik kait; penuh -> tutup (drop), tawaran tetap sah.
            if self.binds >= MAX_BINDS {
                note(&self.log, "bind_full");
                return;
            }
            // Tandai terpakai SEBELUM mengikat (atomik di thread engine).
            if let Some(o) = self.out.get_mut(&offer) {
                o.used = true;
            } else if let Some(i) = self.inc.get_mut(&offer) {
                i.used = true;
            }
            self.start_bind(cx, peer, offer, conn);
        }

        fn on_job(&mut self, cx: &mut HookCtx<'_>, job: Box<dyn Any + Send>) {
            self.chk();
            let Ok(job) = job.downcast::<Job>() else {
                return;
            };
            match *job {
                Job::Prepared {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    if !self.out.contains_key(&offer) || !session_ok(cx, peer, gen) {
                        note(&self.log, "stale_prepared");
                        return;
                    }
                    let Ok((entries, hashes)) = res else {
                        note(&self.log, "prepare_err");
                        return;
                    };
                    let manifest = validate(
                        entries
                            .iter()
                            .map(|e| ManifestEntry {
                                path: e.path.clone(),
                                kind: EntryKind::File,
                                size: e.size,
                            })
                            .collect(),
                    )
                    .expect("manifest sah");
                    if let Some(o) = self.out.get_mut(&offer) {
                        o.manifest = Some(manifest);
                    }
                    let _ = cx.send(
                        peer,
                        Message::TransferOffer {
                            offer,
                            origin: self.origin(),
                            destination: peer,
                            purpose: Purpose::Clipboard,
                            entries,
                            hashes,
                        },
                    );
                    note(&self.log, "offer_sent");
                    if self.cfg.dial_early && opens_data(cx, peer) {
                        self.start_dial(cx, offer);
                    }
                }
                Job::ReceiverReady {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    let entry_ok = self.inc.contains_key(&offer);
                    if !entry_ok || !session_ok(cx, peer, gen) {
                        note(&self.log, "stale_receiver");
                        note(
                            &self.log,
                            format!("stale_receiver_why:{}", stale_why(cx, peer, gen, entry_ok)),
                        );
                        if let Ok(r) = res {
                            let _ = r.cancel();
                        }
                        return;
                    }
                    let Ok(receiver) = res else {
                        let _ = cx.send(
                            peer,
                            Message::TransferAnswer {
                                offer,
                                accept: false,
                                resume: None,
                                why: Some(RejectReason::NoSpace),
                            },
                        );
                        self.inc.remove(&offer);
                        return;
                    };
                    let resume = receiver.position().map(|p| (p.file_index as u32, p.offset));
                    if let Some(i) = self.inc.get_mut(&offer) {
                        i.receiver = Some(receiver);
                        i.answered = true;
                    }
                    let _ = cx.send(
                        peer,
                        Message::TransferAnswer {
                            offer,
                            accept: true,
                            resume,
                            why: None,
                        },
                    );
                    note(&self.log, "answer_sent");
                    if opens_data(cx, peer) {
                        // Klien TLS kendali (pembuka) penerima men-dial SETELAH menjawab (D-13).
                        self.start_dial_in(cx, offer);
                    } else if let Some(conn) = self.take_parked(offer, peer) {
                        note(&self.log, "unparked");
                        self.start_receive(cx, offer, peer, conn);
                    }
                }
                Job::Dialed {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    let entry_ok = self.out.get(&offer).is_some_and(|o| o.peer == peer);
                    if !entry_ok || !session_ok(cx, peer, gen) {
                        note(&self.log, "stale_dialed"); // `res` dijatuhkan: koneksi ditutup
                        note(
                            &self.log,
                            format!("stale_dialed_why:{}", stale_why(cx, peer, gen, entry_ok)),
                        );
                        return;
                    }
                    let Ok(conn) = res else {
                        note(&self.log, "dial_err");
                        return;
                    };
                    let answered = self.out.get_mut(&offer).map(|o| {
                        o.conn = Some(conn);
                        o.answer.is_some()
                    });
                    if answered == Some(true) {
                        self.start_send(cx, offer);
                    }
                }
                Job::DialedIn {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    let entry_ok = self
                        .inc
                        .get(&offer)
                        .is_some_and(|i| i.peer == peer && i.answered);
                    if !entry_ok || !session_ok(cx, peer, gen) {
                        note(&self.log, "stale_dialed_in");
                        note(
                            &self.log,
                            format!("stale_dialed_in_why:{}", stale_why(cx, peer, gen, entry_ok)),
                        );
                        return;
                    }
                    match res {
                        Ok(conn) => self.start_receive(cx, offer, peer, conn),
                        Err(_) => note(&self.log, "dial_err"),
                    }
                }
                Job::Sent {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    let live = self.out.remove(&offer).is_some() && session_ok(cx, peer, gen);
                    note(
                        &self.log,
                        match (&res, live) {
                            (Ok(()), true) => "sent_ok",
                            (Ok(()), false) => "sent_ok_stale",
                            (Err(_), _) => "sent_err",
                        },
                    );
                    cx.emit(EngineEvent::Transfer {
                        offer,
                        done: FILE_BYTES as u64,
                        total: FILE_BYTES as u64,
                        state: match res {
                            Ok(()) => TransferState::Verified,
                            Err(e) => TransferState::Failed { why: e.to_string() },
                        },
                    });
                }
                Job::Bound {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    // Selalu turunkan: sukses, gagal, maupun basi (B-2(b)).
                    self.binds = self.binds.saturating_sub(1);
                    // Periksa ulang sesi DAN entri (termasuk pemiliknya) sebelum memakai koneksi.
                    let entry_ok = self.out.get(&offer).is_some_and(|o| o.peer == peer)
                        || self.inc.get(&offer).is_some_and(|i| i.peer == peer);
                    let (true, true, Ok(conn)) = (entry_ok, session_ok(cx, peer, gen), res) else {
                        note(&self.log, "stale_bound");
                        return;
                    };
                    note(&self.log, "bound_ok");
                    if let Some(answered) = self.out.get(&offer).map(|o| o.answer.is_some()) {
                        // Pengirim penerima-koneksi: koneksi masuk terikat.
                        if answered {
                            if let Some(o) = self.out.get_mut(&offer) {
                                o.conn = Some(conn);
                            }
                            self.start_send(cx, offer);
                        } else {
                            self.park(cx, offer, peer, conn);
                        }
                    } else if self.inc.get(&offer).is_some_and(|i| i.receiver.is_some()) {
                        self.start_receive(cx, offer, peer, conn);
                    } else {
                        // Penerima penerima-koneksi yang belum menjawab: ikat-lalu-parkir.
                        self.park(cx, offer, peer, conn);
                    }
                }
                Job::Received {
                    offer,
                    peer,
                    gen,
                    res,
                } => {
                    let live = self.inc.remove(&offer).is_some() && session_ok(cx, peer, gen);
                    match (&res, live) {
                        (Ok(()), true) => note(&self.log, "received_ok"),
                        (Ok(()), false) => note(&self.log, "received_ok_stale"),
                        (Err(e), _) => note(&self.log, format!("received_err:{:?}", e.kind())),
                    }
                    cx.emit(EngineEvent::Transfer {
                        offer,
                        done: FILE_BYTES as u64,
                        total: FILE_BYTES as u64,
                        state: match res {
                            Ok(()) => TransferState::Verified,
                            Err(e) => TransferState::Failed { why: e.to_string() },
                        },
                    });
                }
            }
        }

        fn tick(&mut self, _cx: &mut HookCtx<'_>, now: Instant) {
            self.chk();
            let before = self.parked.len();
            self.parked
                .retain(|p| now.duration_since(p.since) < PARK_TTL);
            if self.parked.len() != before {
                note(&self.log, "park_expired");
            }
        }
    }

    // ------------------------------------------------------------ dunia uji

    /// Peer ketiga B (M-2): tepercaya oleh D, punya sesi kendali dan
    /// `ControlBinding` sendiri di D, dan pendengar data D khusus untuknya.
    struct Third {
        device: DeviceId,
        creds: Arc<Credentials>,
        /// Binding sisi B (dari koneksi kendali B-D nyata).
        binding: ControlBinding,
        addr: SocketAddr,
        _ctl: Connection,
        _life: Arc<()>,
    }

    struct World {
        c: Eng,
        d: Eng,
        c_device: DeviceId,
        d_device: DeviceId,
        recv: tempfile::TempDir,
        src: PathBuf,
        content: Vec<u8>,
        t0: Instant,
        stop: Arc<AtomicBool>,
        addr: SocketAddr,
        proxy_addr: Option<SocketAddr>,
        /// Kredensial dan binding C yang sama dengan milik engine C (untuk pembuka uji).
        c_creds: Arc<Credentials>,
        /// Kredensial D (server TLS kendali); dipakai tes arah untuk menyuntik koneksi ke C.
        d_creds: Arc<Credentials>,
        c_binding: ControlBinding,
        third: Option<Third>,
        _src_dir: tempfile::TempDir,
    }

    impl World {
        fn kick(&self) {
            self.stop.store(true, Ordering::SeqCst);
            let third = self.third.as_ref().map(|t| t.addr);
            for a in [Some(self.addr), self.proxy_addr, third]
                .into_iter()
                .flatten()
            {
                let _ = TcpStream::connect_timeout(&a, Duration::from_millis(200));
            }
        }

        /// Dial koneksi data sebagai C (peer nyata A) langsung dari tes:
        /// jabat tangan + opener + pengikatan, tenggat 2 s.
        fn open_as_c(&self, offer: OfferId) -> io::Result<Connection> {
            open_data(&self.c_creds, self.addr, &self.c_binding, offer)
        }

        /// Sama, tetapi sebagai peer ketiga B ke pendengar D untuk B.
        fn open_as_b(&self, offer: OfferId) -> io::Result<Connection> {
            let t = self.third.as_ref().expect("dunia tanpa peer ketiga");
            open_data(&t.creds, t.addr, &t.binding, offer)
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            self.kick();
        }
    }

    /// Dial koneksi data nyata: TLS (ALPN data) + opener + `bind_data_with`.
    fn open_data(
        creds: &Credentials,
        addr: SocketAddr,
        binding: &ControlBinding,
        offer: OfferId,
    ) -> io::Result<Connection> {
        let sock = TcpStream::connect_timeout(&addr, IO_TIMEOUT)?;
        let mut conn = creds
            .connect(
                sock,
                ServerName::try_from(SERVER_NAME).map_err(io::Error::other)?,
                Channel::Data,
                HANDSHAKE_TIMEOUT,
            )
            .map_err(|e| io::Error::other(e.to_string()))?;
        conn.send_data_offer(offer)?;
        conn.bind_data_with(binding, offer)
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(conn)
    }

    /// Koneksi kendali TLS loopback nyata `(klien, server, pendengar, alamat)`.
    fn control_link(
        client: &Credentials,
        server: Arc<Credentials>,
    ) -> (Connection, Connection, TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let acc = thread::spawn(move || {
            let conn = server
                .accept(listener.accept().unwrap().0, IO_TIMEOUT)
                .unwrap();
            (conn, listener)
        });
        let ctl_c = client
            .connect(
                TcpStream::connect_timeout(&addr, IO_TIMEOUT).unwrap(),
                ServerName::try_from(SERVER_NAME).unwrap(),
                Channel::Control,
                IO_TIMEOUT,
            )
            .unwrap();
        let (ctl_s, listener) = acc.join().unwrap();
        (ctl_c, ctl_s, listener, addr)
    }

    /// Pendengar data: tiap soket ditangani pekerja terbatas sendiri (jabat
    /// tangan + pembuka, tenggat D-06 2 s), lalu diserahkan ke engine sebagai
    /// `Inbox::Data` dengan `peer` = `conn.peer_device()` (BUKAN konstanta).
    fn data_listener(
        listener: TcpListener,
        creds: Arc<Credentials>,
        d_tx: mpsc::Sender<Inbox>,
        stop: Arc<AtomicBool>,
    ) {
        thread::spawn(move || {
            while let Ok((sock, _)) = listener.accept() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (d_tx, creds) = (d_tx.clone(), creds.clone());
                thread::spawn(move || {
                    let Ok(mut conn) = creds.accept(sock, HANDSHAKE_TIMEOUT) else {
                        return;
                    };
                    if conn.channel() != Channel::Data {
                        return;
                    }
                    let Ok(peer) = conn.peer_device() else {
                        return;
                    };
                    if let Ok(offer) = conn.read_data_offer() {
                        let _ = d_tx.send(Inbox::Data { peer, offer, conn });
                    }
                });
            }
        });
    }

    /// Proksi TCP yang menunda tiap koneksi baru `delay` sebelum diteruskan.
    fn delaying_proxy(upstream: SocketAddr, delay: Duration, stop: Arc<AtomicBool>) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        thread::spawn(move || {
            while let Ok((mut a, _)) = l.accept() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                thread::spawn(move || {
                    thread::sleep(delay);
                    let Ok(mut b) = TcpStream::connect(upstream) else {
                        return;
                    };
                    let (Ok(mut a2), Ok(mut b2)) = (a.try_clone(), b.try_clone()) else {
                        return;
                    };
                    thread::spawn(move || {
                        let _ = io::copy(&mut a2, &mut b2);
                        let _ = b2.shutdown(Shutdown::Write);
                    });
                    let _ = io::copy(&mut b, &mut a);
                    let _ = a.shutdown(Shutdown::Write);
                });
            }
        });
        addr
    }

    /// Peer lain yang diketahui host (tes M-2): binding + hal yang ditahan hidup.
    type Extra = (HashMap<DeviceId, ControlBinding>, Vec<Box<dyn Any + Send>>);

    #[allow(clippy::too_many_arguments)] // pembantu tes
    fn spawn_engine(
        me: DeviceId,
        other: DeviceId,
        controller: bool,
        creds_for_dial: Option<DialSetup>,
        control: Connection,
        binding_of: impl FnOnce(&Connection, &Arc<()>) -> ControlBinding,
        cfg: Cfg,
        recv_dir: PathBuf,
        wiring: (
            mpsc::Sender<Inbox>,
            mpsc::Sender<Inbox>,
            mpsc::Receiver<Inbox>,
        ),
        t0: Instant,
        extra: Extra,
    ) -> Eng {
        let (peer_inbox, own_tx, rx) = wiring;
        let (ev_tx, ev_rx) = mpsc::channel();
        let (job_tx_raw, job_rx) = mpsc::channel();
        let wake_tx = own_tx.clone();
        let job_tx = JobTx::new(
            job_tx_raw,
            Arc::new(move || {
                let _ = wake_tx.send(Inbox::Wake);
            }),
        );
        let log: Log = Arc::default();
        let engine_tid = Arc::new(Mutex::new(None));
        let lifetime = Arc::new(());
        let binding = binding_of(&control, &lifetime);
        let answer_gate = cfg.answer_gate.clone();
        let host = MockHost {
            me,
            other,
            controller,
            peer_inbox,
            events: ev_tx,
            lifetime: Some(lifetime),
            binding,
            generation: 1,
            extra: extra.0,
            _extra_keep: extra.1,
            _control: control,
            dial: creds_for_dial,
            clip: MemoryClipboard::new(),
            job_tx,
            engine_tid: engine_tid.clone(),
            log: log.clone(),
            t0,
        };
        let hooks = Box::new(FileHooks {
            me,
            cfg,
            recv_dir,
            log: log.clone(),
            engine_tid,
            out: HashMap::new(),
            inc: HashMap::new(),
            clip_seen: Vec::new(),
            parked: Vec::new(),
            binds: 0,
        });
        let join = thread::Builder::new()
            .name("engine".into())
            .spawn(move || engine_loop(hooks, host, rx, job_rx, answer_gate))
            .unwrap();
        Eng {
            tx: own_tx,
            events: ev_rx,
            log,
            join: Some(join),
        }
    }

    /// Bangun dua engine: C (pengendali, klien TLS kendali, pendial data) dan
    /// D (bukan pengendali, server TLS kendali, pendengar data). Berkas dapat
    /// mengalir C->D (C mengirim) maupun D->C (D mengirim; C menjawab lalu men-dial).
    fn world(cfg_c: Cfg, cfg_d: Cfg, proxy_delay: Option<Duration>) -> World {
        world_ext(cfg_c, cfg_d, proxy_delay, false)
    }

    /// `third`: tambah peer B (tepercaya oleh D, sesi/binding sendiri di D).
    fn world_ext(cfg_c: Cfg, cfg_d: Cfg, proxy_delay: Option<Duration>, third: bool) -> World {
        world_full(cfg_c, cfg_d, proxy_delay, third, false)
    }

    /// `d_controller`: D juga pengendali (D-06, dua pengendali). D tetap SERVER TLS
    /// koneksi kendali, jadi TANPA `DataDialer`; MockHost mematuhi semantik K-4:
    /// dialer `Some` JIKA DAN HANYA JIKA sisi itu klien TLS kendali untuk peer itu.
    fn world_full(
        cfg_c: Cfg,
        cfg_d: Cfg,
        proxy_delay: Option<Duration>,
        third: bool,
        d_controller: bool,
    ) -> World {
        let t0 = Instant::now();
        let cp = credential_pair().expect("kredensial");
        let (c_dev, d_dev) = (cp.client_device, cp.server_device);
        let (client, server) = (Arc::new(cp.client), Arc::new(cp.server));

        // Koneksi kendali nyata C-D.
        let (ctl_c, ctl_d, listener, addr) = control_link(&client, server.clone());

        let stop = Arc::new(AtomicBool::new(false));
        let (c_tx, c_rx) = mpsc::channel();
        let (d_tx, d_rx) = mpsc::channel();
        data_listener(listener, server.clone(), d_tx.clone(), stop.clone());
        let proxy_addr = proxy_delay.map(|d| delaying_proxy(addr, d, stop.clone()));

        // Peer ketiga B: identitas sendiri; D memakai sertifikat/kunci yang SAMA
        // dengan untuk C, dengan sertifikat B sebagai peer yang dipin.
        let mut d_extra: Extra = (HashMap::new(), Vec::new());
        let third = third.then(|| {
            let b = Identity::generate().unwrap();
            let b_creds = Arc::new(
                b.credentials_for(server.certificate.clone(), &d_dev)
                    .unwrap(),
            );
            let d_for_b = Arc::new(Credentials {
                certificate: server.certificate.clone(),
                key: server.key.clone_key(),
                peer: b.certificate().clone(),
            });
            let (ctl_b, ctl_d_b, b_listener, b_addr) = control_link(&b_creds, d_for_b.clone());
            let life_b = Arc::new(());
            let b_binding = ctl_b.control_binding(Arc::downgrade(&life_b), 1).unwrap();
            // Sisi D untuk B: sesi hidup (token ditahan di host D), binding sendiri.
            let d_life_b = Arc::new(());
            let d_binding_b = ctl_d_b
                .control_binding(Arc::downgrade(&d_life_b), 1)
                .unwrap();
            let b_dev = b.fingerprint();
            assert_ne!(b_dev, c_dev);
            d_extra.0.insert(b_dev, d_binding_b);
            d_extra.1.push(Box::new(d_life_b));
            d_extra.1.push(Box::new(ctl_d_b));
            data_listener(b_listener, d_for_b, d_tx.clone(), stop.clone());
            Third {
                device: b_dev,
                creds: b_creds,
                binding: b_binding,
                addr: b_addr,
                _ctl: ctl_b,
                _life: life_b,
            }
        });

        let src_dir = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("sample.bin");
        let content: Vec<u8> = (0..FILE_BYTES).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(&src, &content).unwrap();
        let recv = tempfile::tempdir().unwrap();
        let recv_path = recv.path().canonicalize().unwrap();

        let c_binding_slot: Arc<Mutex<Option<ControlBinding>>> = Arc::default();
        let slot = c_binding_slot.clone();
        let c = spawn_engine(
            c_dev,
            d_dev,
            true,
            Some(DialSetup {
                creds: client.clone(),
                addr: proxy_addr.unwrap_or(addr),
            }),
            ctl_c,
            move |conn, life| {
                let b = conn
                    .control_binding(Arc::downgrade(life), 1)
                    .expect("control_binding C");
                *slot.lock().unwrap() = Some(b.clone());
                b
            },
            cfg_c,
            recv_path.clone(),
            (d_tx.clone(), c_tx.clone(), c_rx),
            t0,
            (HashMap::new(), Vec::new()),
        );
        let d = spawn_engine(
            d_dev,
            c_dev,
            d_controller,
            None, // server TLS kendali: tidak pernah punya dialer (K-4)
            ctl_d,
            |conn, life| {
                conn.control_binding(Arc::downgrade(life), 1)
                    .expect("control_binding D")
            },
            cfg_d,
            recv_path,
            (c_tx, d_tx, d_rx),
            t0,
            d_extra,
        );
        let c_binding = c_binding_slot.lock().unwrap().take().expect("binding C");
        World {
            c,
            d,
            c_device: c_dev,
            d_device: d_dev,
            recv,
            src,
            content,
            t0,
            stop,
            addr,
            proxy_addr,
            c_creds: client,
            d_creds: server,
            c_binding,
            third,
            _src_dir: src_dir,
        }
    }

    fn send_files(w: &World) -> Duration {
        w.c.call(EngineCommand::SendFiles {
            peer: w.d_device,
            paths: vec![w.src.clone()],
        })
    }

    fn assert_clean(w: &World) {
        for e in [&w.c, &w.d] {
            let l = snapshot(&e.log);
            assert!(!l.iter().any(|x| x == "hook_off_engine_thread"), "{l:?}");
            assert!(!l.iter().any(|x| x == "dial_on_engine_thread"), "{l:?}");
        }
    }

    fn stamp(log: &Log, prefix: &str) -> u128 {
        snapshot(log)
            .iter()
            .find_map(|x| x.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("tidak ada {prefix}: {:?}", snapshot(log)))
            .parse()
            .unwrap()
    }

    // ------------------------------------------------------------ tes

    /// ClipOffer + berkas 1 KiB lewat kanal data terikat, byte-persis.
    #[test]
    fn clipoffer_dan_berkas_1kib_lewat_kanal_data_terikat() {
        let w = world(Cfg::plain(), Cfg::plain(), None);
        send_files(&w);
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        let dl = snapshot(&w.d.log);
        assert!(dl.contains(&"clip_offer".to_owned()), "{dl:?}");
        assert!(dl.contains(&"bound_ok".to_owned()), "{dl:?}");
        let got = std::fs::read(w.recv.path().join("received/sample.bin")).unwrap();
        assert_eq!(got, w.content, "isi harus byte-persis");
        // Tidak ada asumsi urutan jawaban vs pengikatan (ikat-lalu-parkir, D-13);
        // yang dijamin: opener diterima, diikat, lalu dipakai.
        assert!(
            index_of(&w.d.log, "data_conn_arrived") < index_of(&w.d.log, "bind_start")
                && index_of(&w.d.log, "bind_start") < index_of(&w.d.log, "bound_ok")
        );
        // Kedua sisi menerbitkan event Transfer terverifikasi.
        for e in [&w.c, &w.d] {
            let verified = e.events.try_iter().any(|ev| {
                matches!(
                    ev,
                    EngineEvent::Transfer {
                        state: TransferState::Verified,
                        ..
                    }
                )
            });
            assert!(verified, "event Transfer tidak terbit");
        }
        assert_clean(&w);
    }

    /// Jabat tangan data 500 ms (proksi menunda) tidak menunda perintah lain
    /// maupun event keadaan loop engine.
    #[test]
    fn jabat_tangan_data_lambat_tidak_menunda_loop_engine() {
        let delay = Duration::from_millis(500);
        let w = world(Cfg::plain(), Cfg::plain(), Some(delay));
        send_files(&w);
        wait_for(&w.c.log, "offer_sent");
        wait_for(&w.c.log, "answer_recv");
        // Dial dimulai; ukur perintah lain selama jabat tangan berlangsung.
        wait_for_prefix(&w.c.log, "dial_start@");
        let mut worst = Duration::ZERO;
        let mut samples = 0;
        while !has_prefix(&w.c.log, "dial_end@") {
            let l = w.c.call(EngineCommand::ClipboardPause(samples % 2 == 0));
            worst = worst.max(l);
            samples += 1;
            thread::sleep(Duration::from_millis(10));
            assert!(w.t0.elapsed() < DEADLINE * 2, "tenggat");
        }
        wait_for(&w.d.log, "received_ok");
        let (s, e) = (stamp(&w.c.log, "dial_start@"), stamp(&w.c.log, "dial_end@"));
        assert!(
            e - s >= 450_000,
            "jabat tangan harus benar-benar lambat: {} us",
            e - s
        );
        assert!(samples >= 5, "hanya {samples} perintah selama jabat tangan");
        assert!(
            worst < Duration::from_millis(250),
            "perintah tertunda {worst:?} (< 250 ms; jabat tangan 500 ms)"
        );
        // Event keadaan terus terbit selama jabat tangan (jeda maks < 300 ms).
        let mut stamps: Vec<u128> =
            w.c.events
                .try_iter()
                .filter_map(|ev| match ev {
                    EngineEvent::Notice {
                        code: "state",
                        message,
                    } => message.parse().ok(),
                    _ => None,
                })
                .filter(|t| *t >= s && *t <= e)
                .collect();
        stamps.sort_unstable();
        assert!(stamps.len() >= 8, "event keadaan: {}", stamps.len());
        let gap = stamps.windows(2).map(|p| p[1] - p[0]).max().unwrap();
        assert!(gap < 300_000, "jeda event keadaan {gap} us");
        assert_clean(&w);
    }

    fn has_prefix(log: &Log, p: &str) -> bool {
        snapshot(log).iter().any(|x| x.starts_with(p))
    }

    fn wait_for_prefix(log: &Log, p: &str) {
        let end = Instant::now() + DEADLINE;
        while !has_prefix(log, p) {
            assert!(Instant::now() < end, "tenggat {p}: {:?}", snapshot(log));
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn send_files_from_d(w: &World) -> Duration {
        w.d.call(EngineCommand::SendFiles {
            peer: w.c_device,
            paths: vec![w.src.clone()],
        })
    }

    fn contains(log: &Log, what: &str) -> bool {
        snapshot(log).iter().any(|x| x == what)
    }

    fn assert_file_ok(w: &World) {
        let got = std::fs::read(w.recv.path().join("received/sample.bin")).unwrap();
        assert_eq!(got, w.content, "isi harus byte-persis");
    }

    fn assert_verified_both(w: &World) {
        for e in [&w.c, &w.d] {
            let verified = e.events.try_iter().any(|ev| {
                matches!(
                    ev,
                    EngineEvent::Transfer {
                        state: TransferState::Verified,
                        ..
                    }
                )
            });
            assert!(verified, "event Transfer Verified tidak terbit");
        }
    }

    /// Varian `dial_early` (C->D): pendial men-dial sebelum jawaban. Penerima D
    /// MENGIKAT segera (`bound_ok`), baru memarkir koneksi TERIKAT (`parked`)
    /// sementara `Receiver::begin` tertahan; setelah jawaban, koneksi dilepas.
    #[test]
    fn koneksi_data_sebelum_jawaban_diikat_lalu_diparkir_di_penerima() {
        let cfg_c = Cfg {
            dial_early: true,
            ..Cfg::plain()
        };
        let gate = Gate::new(false);
        let cfg_d = Cfg {
            receiver_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world(cfg_c, cfg_d, None);
        send_files(&w);
        wait_for(&w.d.log, "parked");
        assert!(
            !contains(&w.d.log, "answer_sent"),
            "jawaban belum boleh terkirim"
        );
        gate.release();
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        let (arr, bs, bo, p, a, un, r) = (
            index_of(&w.d.log, "data_conn_arrived"),
            index_of(&w.d.log, "bind_start"),
            index_of(&w.d.log, "bound_ok"),
            index_of(&w.d.log, "parked"),
            index_of(&w.d.log, "answer_sent"),
            index_of(&w.d.log, "unparked"),
            index_of(&w.d.log, "received_ok"),
        );
        // Diparkir SETELAH terikat; dilepas setelah jawaban.
        assert!(
            arr < bs && bs < bo && bo < p && p < a && a < un && un < r,
            "urutan {:?}",
            snapshot(&w.d.log)
        );
        assert_file_ok(&w);
        assert_verified_both(&w);
        assert_clean(&w);
    }

    /// Arah D-13 yang sebenarnya: D (BUKAN pengendali) mengirim berkas ke C
    /// (pengendali). C menjawab lalu men-dial (tanpa `dial_early`). Penyerahan
    /// `TransferAnswer` ke engine D ditahan gerbang, jadi koneksi data tiba di
    /// pengirim D LEBIH DULU: D mengikat (`bound_ok`) lalu memarkir (`parked`),
    /// belum mengirim data. Gerbang ditahan > 2 s (tenggat jabat tangan D-06)
    /// setelah `parked`: parkir tidak membuat pendial TimedOut (tenggat I/O
    /// diganti kelas rute setelah terikat). Setelah dibuka: berkas byte-persis.
    #[test]
    fn d13_koneksi_data_tiba_sebelum_jawaban_di_pengirim_terikat_lalu_parkir() {
        let gate = Gate::new(false);
        let cfg_d = Cfg {
            answer_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world(Cfg::plain(), cfg_d, None);
        send_files_from_d(&w);
        wait_for(&w.d.log, "parked");
        // Urutan di D: opener -> ikat -> terikat -> parkir, SEMUA sebelum jawaban diproses.
        let (arr, bs, bo, p) = (
            index_of(&w.d.log, "data_conn_arrived"),
            index_of(&w.d.log, "bind_start"),
            index_of(&w.d.log, "bound_ok"),
            index_of(&w.d.log, "parked"),
        );
        assert!(arr < bs && bs < bo && bo < p, "{:?}", snapshot(&w.d.log));
        assert!(contains(&w.d.log, "answer_held"), "jawaban harus tertahan");
        assert!(!contains(&w.d.log, "answer_recv"));
        assert!(!snapshot(&w.d.log).iter().any(|x| x.starts_with("sent_")));
        // Tahan > tenggat jabat tangan 2 s sejak `parked` (jeda tunggu, bukan sinkronisasi).
        thread::sleep(HANDSHAKE_TIMEOUT + Duration::from_millis(500));
        for l in [&w.c.log, &w.d.log] {
            let snap = snapshot(l);
            assert!(
                !snap.iter().any(|x| x.starts_with("received_err")
                    || x.starts_with("sent_")
                    || x == "dial_err"
                    || x == "park_expired"
                    || x.starts_with("stale_")),
                "parkir > 2 s tidak boleh merusak transfer: {snap:?}"
            );
        }
        assert!(!contains(&w.d.log, "answer_recv"), "gerbang masih tertutup");
        gate.release();
        wait_for(&w.d.log, "answer_recv");
        wait_for(&w.c.log, "received_ok");
        wait_for(&w.d.log, "sent_ok");
        let dl = snapshot(&w.d.log);
        let (p, a, un, s) = (
            index_of(&w.d.log, "parked"),
            index_of(&w.d.log, "answer_recv"),
            index_of(&w.d.log, "unparked"),
            index_of(&w.d.log, "sent_ok"),
        );
        assert!(p < a && a < un && un < s, "{dl:?}");
        assert_file_ok(&w);
        assert_verified_both(&w);
        assert_clean(&w);
    }

    /// M-2 (a): opener dengan offer tak dikenal oleh peer yang sah ditutup,
    /// tidak diikat dan tidak diparkir.
    #[test]
    fn opener_offer_tak_dikenal_ditutup_tidak_diparkir() {
        let w = world(Cfg::plain(), Cfg::plain(), None);
        let res = w.open_as_c([0x77u8; 16]);
        assert!(
            res.is_err(),
            "D harus menutup koneksi: pengikatan tidak boleh sukses"
        );
        wait_for(&w.d.log, "reject_unknown");
        let dl = snapshot(&w.d.log);
        assert!(
            !dl.iter()
                .any(|x| x == "parked" || x == "bind_start" || x == "bound_ok"),
            "{dl:?}"
        );
        assert_clean(&w);
    }

    /// M-2: offer sekali pakai. Koneksi kedua untuk offer yang sudah diterima
    /// (diparkir) ditolak, dan koneksi pertama tetap sah.
    #[test]
    fn opener_kedua_untuk_offer_terpakai_ditolak() {
        let cfg_c = Cfg {
            dial_early: true,
            ..Cfg::plain()
        };
        let gate = Gate::new(false);
        let cfg_d = Cfg {
            receiver_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world(cfg_c, cfg_d, None);
        send_files(&w);
        wait_for(&w.d.log, "parked");
        let res = w.open_as_c([0x42u8; 16]);
        assert!(res.is_err(), "koneksi kedua tidak boleh terikat");
        wait_for(&w.d.log, "reject_reused");
        gate.release();
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        assert_file_ok(&w);
        assert_clean(&w);
    }

    /// M-2 (b): peer B (tepercaya oleh D, sesi/binding sendiri di D) tidak bisa
    /// merebut slot tawaran milik A(=C) yang sedang aktif: koneksi data TLS nyata
    /// terautentikasi sebagai B dengan opener berisi offer A ditolak
    /// (`reject_owner`), tidak diikat, tidak diparkir; transfer A tetap selesai.
    #[test]
    fn peer_lain_tidak_bisa_merebut_slot_tawaran_peer_a() {
        let gate = Gate::new(false);
        let cfg_d = Cfg {
            receiver_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world_ext(Cfg::plain(), cfg_d, None, true);
        let t = w.third.as_ref().unwrap();
        assert_ne!(t.device, w.c_device);
        send_files(&w);
        wait_for(&w.d.log, "offer_recv"); // tawaran A aktif di D (jawaban tertahan)
        let res = w.open_as_b([0x42u8; 16]);
        assert!(res.is_err(), "B tidak boleh terikat ke slot A");
        wait_for(&w.d.log, "reject_owner");
        let dl = snapshot(&w.d.log);
        assert!(
            !dl.iter()
                .any(|x| x == "parked" || x == "bind_start" || x == "bound_ok"),
            "{dl:?}"
        );
        // Transfer A tidak terganggu: selesai byte-persis.
        gate.release();
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        assert_file_ok(&w);
        assert_verified_both(&w);
        assert_clean(&w);
    }

    /// B-1 (D-13/D-06): DUA pengendali. D juga pengendali tetapi tetap server TLS
    /// koneksi kendali: tanpa dialer, jadi D adalah PENERIMA koneksi data (bukan
    /// pembuka). C (klien TLS kendali) selalu pembuka. Kedua arah berkas selesai
    /// byte-persis tanpa `reject_direction`/`no_dialer`.
    #[test]
    fn dua_pengendali_server_tls_menerima_koneksi_data() {
        fn assert_no_direction_errors(w: &World) {
            for (n, e) in [("C", &w.c), ("D", &w.d)] {
                let l = snapshot(&e.log);
                assert!(
                    !l.iter()
                        .any(|x| x == "reject_direction" || x == "no_dialer"),
                    "{n}: {l:?}"
                );
            }
        }
        // C -> D: C pengirim (pembuka), D penerima koneksi.
        let w = world_full(Cfg::plain(), Cfg::plain(), None, false, true);
        send_files(&w);
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        assert_file_ok(&w);
        assert_verified_both(&w);
        assert_no_direction_errors(&w);
        assert!(contains(&w.d.log, "bound_ok"), "{:?}", snapshot(&w.d.log));
        assert_clean(&w);
        drop(w);
        // D -> C: D pengirim di server TLS kendali (menerima koneksi masuk dari C).
        let w = world_full(Cfg::plain(), Cfg::plain(), None, false, true);
        send_files_from_d(&w);
        wait_for(&w.c.log, "received_ok");
        wait_for(&w.d.log, "sent_ok");
        assert_file_ok(&w);
        assert_verified_both(&w);
        assert_no_direction_errors(&w);
        assert!(contains(&w.d.log, "bound_ok"), "{:?}", snapshot(&w.d.log));
        assert_clean(&w);
    }

    /// Suntik koneksi data MASUK (TLS nyata, opener terbaca) ke engine C seolah
    /// dari D. Mengembalikan ujung klien agar tetap hidup.
    fn inject_data_into_c(w: &World, offer: OfferId) -> Connection {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let creds = w.c_creds.clone();
        let acc = thread::spawn(move || {
            let mut conn = creds
                .accept(l.accept().unwrap().0, HANDSHAKE_TIMEOUT)
                .unwrap();
            let offer = conn.read_data_offer().unwrap();
            (conn, offer)
        });
        let mut client = w
            .d_creds
            .connect(
                TcpStream::connect_timeout(&addr, IO_TIMEOUT).unwrap(),
                ServerName::try_from(SERVER_NAME).unwrap(),
                Channel::Data,
                HANDSHAKE_TIMEOUT,
            )
            .unwrap();
        client.send_data_offer(offer).unwrap();
        let (conn, got) = acc.join().unwrap();
        let peer = conn.peer_device().unwrap();
        assert_eq!(peer, w.d_device);
        w.c.tx
            .send(Inbox::Data {
                peer,
                offer: got,
                conn,
            })
            .unwrap();
        client
    }

    /// B-1 negatif: koneksi data MASUK di sisi klien TLS kendali (yang punya
    /// dialer, jadi pembuka untuk peer itu) ditolak `reject_direction`, tidak
    /// diikat, dan tawaran yang sah TIDAK terbakar (transfer tetap selesai).
    #[test]
    fn koneksi_data_masuk_di_klien_tls_kendali_ditolak_reject_direction() {
        let gate = Gate::new(false);
        let cfg_d = Cfg {
            receiver_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world(Cfg::plain(), cfg_d, None);
        send_files(&w);
        wait_for(&w.c.log, "offer_sent"); // tawaran 0x42 aktif di C (milik D sebagai lawan)
        let _client = inject_data_into_c(&w, [0x42u8; 16]);
        wait_for(&w.c.log, "reject_direction");
        let cl = snapshot(&w.c.log);
        assert!(
            !cl.iter()
                .any(|x| x == "bind_start" || x == "bound_ok" || x == "parked"),
            "tidak boleh diikat/diparkir: {cl:?}"
        );
        // Tawaran tidak terbakar: transfer sungguhan tetap selesai.
        gate.release();
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        assert_file_ok(&w);
        assert_clean(&w);
    }

    /// m-2(i): varian `dial_early` (C->D). D memarkir, lepas parkir (`unparked`),
    /// lalu `TransferAnswer` di C ditahan > 2 s SETELAH `unparked` di D. Penerima
    /// D sudah membaca dengan tenggat kelas rute (`set_io_timeout` di `start_bind`):
    /// isi tiba byte-persis tanpa `received_err`.
    #[test]
    fn dial_early_tenggat_io_penerima_diganti_setelah_terikat() {
        let gate_c = Gate::new(false);
        let gate_d = Gate::new(false);
        let cfg_c = Cfg {
            dial_early: true,
            answer_gate: gate_c.clone(),
            ..Cfg::plain()
        };
        let cfg_d = Cfg {
            receiver_gate: gate_d.clone(),
            ..Cfg::plain()
        };
        let w = world(cfg_c, cfg_d, None);
        send_files(&w);
        wait_for(&w.d.log, "parked");
        gate_d.release();
        wait_for(&w.d.log, "unparked");
        wait_for(&w.c.log, "answer_held");
        // Tahan > tenggat penyiapan 2 s sejak `unparked` (jeda tunggu, bukan sinkronisasi).
        thread::sleep(HANDSHAKE_TIMEOUT + Duration::from_millis(500));
        let dl = snapshot(&w.d.log);
        assert!(
            !dl.iter()
                .any(|x| x.starts_with("received_err") || x == "park_expired"),
            "penerima harus menunggu dengan tenggat kelas rute: {dl:?}"
        );
        assert!(!contains(&w.c.log, "answer_recv"), "gerbang masih tertutup");
        gate_c.release();
        wait_for(&w.d.log, "received_ok");
        wait_for(&w.c.log, "sent_ok");
        assert_file_ok(&w);
        assert_verified_both(&w);
        assert_clean(&w);
    }

    /// m-2(ii): TTL parkir. Gerbang jawaban di D ditahan > 5 s -> `park_expired`;
    /// pendial (C) melihat koneksi putus, tidak ada berkas terbit, tidak ada data terkirim.
    #[test]
    fn parkir_kedaluwarsa_ttl_menutup_koneksi_tanpa_berkas() {
        let gate = Gate::new(false);
        let cfg_d = Cfg {
            answer_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world(Cfg::plain(), cfg_d, None);
        send_files_from_d(&w);
        wait_for(&w.d.log, "parked");
        wait_for(&w.d.log, "park_expired"); // ~5 s (PARK_TTL) di `tick`
                                            // Pendial melihat koneksi data putus.
        let end = Instant::now() + DEADLINE;
        while !snapshot(&w.c.log)
            .iter()
            .any(|x| x.starts_with("received_err"))
        {
            assert!(Instant::now() < end, "C: {:?}", snapshot(&w.c.log));
            thread::sleep(Duration::from_millis(5));
        }
        // Jawaban baru dibuka SETELAH TTL: tidak ada koneksi untuk dilepas.
        gate.release();
        wait_for(&w.d.log, "answer_recv");
        thread::sleep(Duration::from_millis(200));
        let dl = snapshot(&w.d.log);
        assert!(
            !dl.iter().any(|x| x == "unparked" || x.starts_with("sent_")),
            "{dl:?}"
        );
        assert!(!contains(&w.c.log, "received_ok"));
        assert!(!w.recv.path().join("received").exists());
        assert!(!w.c.events.try_iter().any(|ev| matches!(
            ev,
            EngineEvent::Transfer {
                state: TransferState::Verified,
                ..
            }
        )));
        assert_clean(&w);
    }

    /// n-6: sambung ulang peer yang sama. Generasi 1 dijatuhkan, generasi 2
    /// hidup; hasil job generasi 1 (ditahan gerbang) ditolak walau tawaran dan
    /// token baru ada (alasan `gen`): tidak ada data terkirim atau terbit.
    #[test]
    fn hasil_job_generasi_lama_setelah_sambung_ulang_ditolak() {
        let gate = Gate::new(false);
        let cfg_c = Cfg {
            dialed_gate: gate.clone(),
            keep_on_gone: true,
            ..Cfg::plain()
        };
        let w = world(cfg_c, Cfg::plain(), None);
        send_files(&w);
        wait_for_prefix(&w.c.log, "dial_end@"); // terikat; hasil generasi 1 ditahan
        w.c.tx.send(Inbox::Reconnect).unwrap();
        wait_for(&w.c.log, "session_gen=2");
        gate.release();
        wait_for(&w.c.log, "stale_dialed");
        wait_for(&w.c.log, "stale_dialed_why:gen");
        let cl = snapshot(&w.c.log);
        assert!(!cl.iter().any(|x| x.starts_with("sent_")), "{cl:?}");
        // D melihat koneksi data jatuh: tidak ada berkas terbit.
        let end = Instant::now() + DEADLINE;
        while !snapshot(&w.d.log)
            .iter()
            .any(|x| x.starts_with("received_err"))
        {
            assert!(Instant::now() < end, "D: {:?}", snapshot(&w.d.log));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!snapshot(&w.d.log).contains(&"received_ok".to_owned()));
        assert!(!w.recv.path().join("received").exists());
        // Tidak ada event Transfer Verified di C.
        assert!(!w.c.events.try_iter().any(|ev| matches!(
            ev,
            EngineEvent::Transfer {
                state: TransferState::Verified,
                ..
            }
        )));
        assert_clean(&w);
    }

    /// Hasil job yang tiba setelah sesi berganti/habis diperiksa ulang dan
    /// DITOLAK: koneksi dijatuhkan, tidak ada yang dikirim atau diterbitkan.
    #[test]
    fn hasil_job_basi_setelah_sesi_habis_ditolak() {
        let gate = Gate::new(false);
        let cfg_c = Cfg {
            dialed_gate: gate.clone(),
            ..Cfg::plain()
        };
        let w = world(cfg_c, Cfg::plain(), None);
        send_files(&w);
        wait_for_prefix(&w.c.log, "dial_end@"); // terhubung dan terikat, hasil ditahan
        w.c.tx.send(Inbox::DropSession).unwrap();
        wait_for(&w.c.log, "peer_gone");
        gate.release();
        wait_for(&w.c.log, "stale_dialed");
        let cl = snapshot(&w.c.log);
        assert!(!cl.iter().any(|x| x.starts_with("sent_")), "{cl:?}");
        // D melihat koneksi data jatuh: tidak ada berkas terbit.
        let end = Instant::now() + DEADLINE;
        while !snapshot(&w.d.log)
            .iter()
            .any(|x| x.starts_with("received_err"))
        {
            assert!(Instant::now() < end, "D: {:?}", snapshot(&w.d.log));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!w.recv.path().join("received").exists());
        assert_clean(&w);
    }
}
