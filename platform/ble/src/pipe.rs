//! `MessagePipe` berbasis antrean terbatas dua arah, dipakai SEMUA backend OS.
//!
//! `pipe(mtu, depth)` mengembalikan dua pegangan atas satu keadaan bersama:
//! - `PipeEnd`: ujung untuk aplikasi (`MessagePipe`); diberikan ke engine.
//! - `PipeDriver`: ujung untuk backend OS; `deliver` memasukkan pesan masuk dari radio,
//!   `take_outgoing` mengambil pesan yang harus ditulis ke radio.
//!
//! Aturan:
//! - Antrean MASUK dibatasi jumlah pesan dan BYTE (`tetituts::ble_link::max_inbound_wire_bytes`): lawan jujur yang mematuhi kredit `ble_link` bisa sah mengirim jauh lebih dari
//!   `depth` pesan kecil sebelum aplikasi memompa. `deliver` menolak pesan kosong dan antrean yang penuh.
//! - `try_send`: `InvalidInput` bila pesan > mtu, `WouldBlock` bila antrean keluar penuh
//!   (`depth` pesan), `ConnectionReset` bila pipa sudah ditutup.
//! - `try_recv`: menguras pesan masuk yang tersisa dulu; setelah itu pipa tertutup memberi
//!   `ConnectionReset`.
//! - Waker (`set_waker`) dibangunkan saat pesan masuk, saat ruang kirim tersedia (antrean
//!   keluar tadinya penuh), dan saat ditutup. Waker TIDAK dipanggil sambil memegang mutex.
//! - `PipeEnd` di-drop => `PipeDriver::is_closed()`; notifikasi keluar dibunyikan agar backend
//!   segera memutus tautan radio.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use tetituts::ports::MessagePipe;

type Wake = Arc<dyn Fn() + Send + Sync>;

struct State {
    mtu: usize,
    depth: usize,
    /// Batas byte antrean masuk.
    inbound_limit: usize,
    incoming_bytes: usize,
    incoming: VecDeque<Vec<u8>>,
    outgoing: VecDeque<Vec<u8>>,
    /// Ditutup lewat `PipeDriver::close`.
    closed: bool,
    /// `PipeEnd` sudah di-drop.
    end_dropped: bool,
    waker: Option<Wake>,
    out_notify: Option<Wake>,
}

struct Shared(Mutex<State>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Mutex hanya beracun bila waker/pemanggil panik di luar kunci; keadaan tetap konsisten.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn call(w: Option<Wake>) {
    if let Some(w) = w {
        w();
    }
}

/// Ujung aplikasi.
pub(crate) struct PipeEnd {
    shared: Arc<Shared>,
}

/// Ujung backend OS. `Clone + Send + Sync`.
#[derive(Clone)]
pub(crate) struct PipeDriver {
    shared: Arc<Shared>,
}

/// Leave most of the backlog in BleLink, where control can still
/// overtake file data. The OS drains these packets in strict FIFO order.
/// This limit is independent of incoming credits and callback queues.
pub(crate) fn radio_pipe(mtu: usize) -> (PipeEnd, PipeDriver) {
    pipe(mtu, 8)
}

/// Buat sepasang ujung. `depth` = jumlah pesan maksimum antrean KELUAR (minimal 1); antrean
/// masuk dibatasi byte sesuai `max_inbound_wire_bytes(mtu)`.
pub(crate) fn pipe(mtu: usize, depth: usize) -> (PipeEnd, PipeDriver) {
    pipe_with_limit(mtu, depth, tetituts::ble_link::max_inbound_wire_bytes(mtu))
}

/// Seperti `pipe` dengan batas byte antrean masuk eksplisit.
pub(crate) fn pipe_with_limit(
    mtu: usize,
    depth: usize,
    inbound_limit: usize,
) -> (PipeEnd, PipeDriver) {
    let shared = Arc::new(Shared(Mutex::new(State {
        mtu,
        depth: depth.max(1),
        inbound_limit,
        incoming_bytes: 0,
        incoming: VecDeque::new(),
        outgoing: VecDeque::new(),
        closed: false,
        end_dropped: false,
        waker: None,
        out_notify: None,
    })));
    (
        PipeEnd {
            shared: shared.clone(),
        },
        PipeDriver { shared },
    )
}

fn reset() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, "ble: connection closed")
}

impl MessagePipe for PipeEnd {
    fn mtu(&self) -> usize {
        self.shared.lock().mtu
    }

    fn try_send(&mut self, msg: &[u8]) -> io::Result<()> {
        let notify = {
            let mut s = self.shared.lock();
            if s.closed {
                return Err(reset());
            }
            if msg.len() > s.mtu {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "ble: the {}-byte packet exceeds the {}-byte limit",
                        msg.len(),
                        s.mtu
                    ),
                ));
            }
            if s.outgoing.len() >= s.depth {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            s.outgoing.push_back(msg.to_vec());
            s.out_notify.clone()
        };
        call(notify);
        Ok(())
    }

    fn try_recv(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut s = self.shared.lock();
        match s.incoming.pop_front() {
            Some(m) => {
                s.incoming_bytes -= m.len();
                Ok(Some(m))
            }
            None if s.closed => Err(reset()),
            None => Ok(None),
        }
    }

    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.shared.lock().waker = Some(wake);
    }
}

impl Drop for PipeEnd {
    fn drop(&mut self) {
        let notify = {
            let mut s = self.shared.lock();
            s.end_dropped = true;
            s.waker = None;
            s.out_notify.clone()
        };
        call(notify);
    }
}

impl PipeDriver {
    /// A drain worker may finish after the OS has accepted a new subscription.
    pub(crate) fn same_pipe(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    /// Pesan masuk dari radio. `false` bila pipa tertutup atau byte antrean masuk akan melebihi
    /// batas (pemanggil sebaiknya menutup tautan: aliran akan rusak bila pesan dibuang).
    pub(crate) fn deliver(&self, msg: Vec<u8>) -> bool {
        let waker = {
            let mut s = self.shared.lock();
            // One DATA packet per byte of credit, plus control packets.
            let max_messages = (s.inbound_limit / 10).saturating_add(64);
            if s.closed
                || s.end_dropped
                || msg.is_empty()
                || s.incoming.len() >= max_messages
                || s.incoming_bytes.saturating_add(msg.len()) > s.inbound_limit
            {
                return false;
            }
            s.incoming_bytes += msg.len();
            s.incoming.push_back(msg);
            s.waker.clone()
        };
        call(waker);
        true
    }

    /// Pesan berikutnya untuk ditulis ke radio; membangunkan aplikasi bila ruang kirim kembali ada.
    pub(crate) fn take_outgoing(&self) -> Option<Vec<u8>> {
        let (msg, waker) = {
            let mut s = self.shared.lock();
            let was_full = s.outgoing.len() >= s.depth;
            let m = s.outgoing.pop_front();
            let w = if m.is_some() && was_full {
                s.waker.clone()
            } else {
                None
            };
            (m, w)
        };
        call(waker);
        msg
    }

    /// Dipanggil setiap ada pesan keluar baru (dan saat `PipeEnd` di-drop). Bila antrean keluar
    /// sudah berisi saat dipasang, langsung dibunyikan sekali.
    pub(crate) fn set_outgoing_notify(&self, f: Arc<dyn Fn() + Send + Sync>) {
        let fire = {
            let mut s = self.shared.lock();
            s.out_notify = Some(f.clone());
            !s.outgoing.is_empty() || s.end_dropped
        };
        if fire {
            f();
        }
    }

    pub(crate) fn set_mtu(&self, mtu: usize) {
        self.shared.lock().mtu = mtu;
    }

    /// Tutup (diskoneksi). Idempoten. Membangunkan aplikasi.
    pub(crate) fn close(&self) {
        let waker = {
            let mut s = self.shared.lock();
            if s.closed {
                return;
            }
            s.closed = true;
            s.outgoing.clear();
            s.out_notify = None;
            s.waker.clone()
        };
        call(waker);
    }

    pub(crate) fn is_closed(&self) -> bool {
        let s = self.shared.lock();
        s.closed || s.end_dropped
    }

    // A final send and a dropped PipeEnd can race the preceding empty pop.
    // Decide whether to stop while holding the same lock as the queue.
    fn drain_finished(&self) -> bool {
        let s = self.shared.lock();
        s.closed || (s.end_dropped && s.outgoing.is_empty())
    }
}

/// Drain for backends whose send blocks (BlueZ and WinRT). Messages stay in the
/// pipe, so one notification is enough to empty the whole queue. Input travels
/// through this thread when Bluetooth is the active route.
pub(crate) fn spawn_drain(
    drv: PipeDriver,
    mut send: impl FnMut(Vec<u8>) -> io::Result<()> + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) {
    let (wake, ready) = std::sync::mpsc::sync_channel(1);
    drv.set_outgoing_notify(Arc::new(move || {
        let _ = wake.try_send(());
    }));
    tetituts::priority::spawn("tetituts-ble-send", move || {
        loop {
            while let Some(message) = drv.take_outgoing() {
                if send(message).is_err() {
                    drv.close();
                    break;
                }
            }
            // close() releases the sender. Dropping PipeEnd also wakes this worker.
            if drv.drain_finished() || ready.recv().is_err() {
                break;
            }
        }
        on_exit();
    })
    .expect("the OS refused to start a thread");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn a_full_file_transfer_cannot_queue_a_long_burst_ahead_of_control() {
        use tetituts::ble_link::{BleLink, LinkOpts, LinkRole};

        for mtu in [20, 244] {
            let (sender, radio) = radio_pipe(mtu);
            let (receiver, peer) = radio_pipe(mtu);
            let a = BleLink::new(
                Box::new(sender),
                LinkRole::ControlClient,
                LinkOpts::default(),
            )
            .unwrap();
            let b = BleLink::new(
                Box::new(receiver),
                LinkRole::ControlServer,
                LinkOpts::default(),
            )
            .unwrap();
            let mut tx = a.control().unwrap();
            let mut rx = b.control().unwrap();
            let mut file = a.open_data().unwrap();
            for _ in 0..8 {
                assert_eq!(file.try_write(&[0; 4096]).unwrap(), 4096);
            }
            assert_eq!(tx.try_write(b"input").unwrap(), 5);
            let mut buf = [0; 5];
            // Even with an unread file channel, only a short burst can
            // already be in the OS queue when the input becomes ready.
            for writes in 1..=9 {
                assert!(peer.deliver(radio.take_outgoing().unwrap()));
                let _ = tx.try_read(&mut [0; 1]);
                match rx.try_read(&mut buf) {
                    Ok(n) => {
                        assert_eq!(&buf[..n], b"input");
                        break;
                    }
                    Err(e) => {
                        assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                        assert!(writes < 9, "control stuck behind file packets, mtu {mtu}");
                    }
                }
            }
        }
    }

    #[test]
    fn drain_sends_existing_and_new_messages_in_order_before_exit() {
        let (mut end, drv) = pipe(8, 4);
        let (tx, rx) = channel();
        let sent = tx.clone();
        end.try_send(b"first").unwrap();
        spawn_drain(
            drv,
            move |message| {
                sent.send(Some(message)).unwrap();
                Ok(())
            },
            move || tx.send(None).unwrap(),
        );
        let next = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Some(b"first".to_vec()));
        end.try_send(b"second").unwrap();
        end.try_send(b"last").unwrap();
        drop(end);
        assert_eq!(next(), Some(b"second".to_vec()));
        assert_eq!(next(), Some(b"last".to_vec()));
        assert_eq!(next(), None);
    }

    #[test]
    fn last_message_after_an_empty_pop_prevents_early_drain_exit() {
        let (mut end, drv) = pipe(8, 1);
        assert_eq!(drv.take_outgoing(), None);
        end.try_send(b"last").unwrap();
        drop(end);
        assert!(drv.is_closed());
        assert!(!drv.drain_finished());
        assert_eq!(drv.take_outgoing(), Some(b"last".to_vec()));
        assert!(drv.drain_finished());
    }

    #[test]
    fn drain_closes_and_discards_backlog_on_send_failure() {
        let (mut end, drv) = pipe(8, 4);
        end.try_send(b"first").unwrap();
        end.try_send(b"unsent").unwrap();
        let (tx, rx) = channel();
        spawn_drain(
            drv,
            |message| {
                assert_eq!(message, b"first");
                Err(io::ErrorKind::BrokenPipe.into())
            },
            move || tx.send(()).unwrap(),
        );
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            end.try_send(b"later").unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[test]
    fn closing_an_idle_pipe_releases_the_drain() {
        let (_end, drv) = pipe(8, 4);
        let (tx, rx) = channel();
        spawn_drain(
            drv.clone(),
            |_| unreachable!(),
            move || tx.send(()).unwrap(),
        );
        drv.close();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    fn counter() -> (Arc<AtomicUsize>, Wake) {
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        (
            n,
            Arc::new(move || {
                n2.fetch_add(1, Ordering::SeqCst);
            }),
        )
    }

    #[test]
    fn send_flows_to_driver_in_order() {
        let (mut end, drv) = pipe(20, 4);
        assert_eq!(end.mtu(), 20);
        end.try_send(b"a").unwrap();
        end.try_send(b"bc").unwrap();
        assert_eq!(drv.take_outgoing().unwrap(), b"a");
        assert_eq!(drv.take_outgoing().unwrap(), b"bc");
        assert!(drv.take_outgoing().is_none());
    }

    #[test]
    fn send_full_and_oversize() {
        let (mut end, drv) = pipe(4, 2);
        end.try_send(b"1").unwrap();
        end.try_send(b"2").unwrap();
        assert_eq!(
            end.try_send(b"3").unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            end.try_send(b"12345").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        // tepat mtu lolos setelah ada ruang
        drv.take_outgoing().unwrap();
        end.try_send(b"1234").unwrap();
    }

    #[test]
    fn space_available_wakes_only_when_it_was_full() {
        let (mut end, drv) = pipe(8, 2);
        let (n, w) = counter();
        end.set_waker(w);
        end.try_send(b"1").unwrap();
        drv.take_outgoing().unwrap(); // tidak penuh -> tidak bangun
        assert_eq!(n.load(Ordering::SeqCst), 0);
        end.try_send(b"1").unwrap();
        end.try_send(b"2").unwrap();
        drv.take_outgoing().unwrap(); // tadinya penuh -> bangun
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drv.take_outgoing().unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn deliver_wakes_and_bounds_incoming() {
        let (mut end, drv) = pipe_with_limit(8, 2, 2);
        let (n, w) = counter();
        end.set_waker(w);
        assert!(end.try_recv().unwrap().is_none());
        assert!(drv.deliver(b"x".to_vec()));
        assert!(drv.deliver(b"y".to_vec()));
        assert!(!drv.deliver(b"z".to_vec()), "The inbound queue is full");
        assert_eq!(n.load(Ordering::SeqCst), 2);
        assert_eq!(end.try_recv().unwrap().unwrap(), b"x");
        assert_eq!(end.try_recv().unwrap().unwrap(), b"y");
        assert!(end.try_recv().unwrap().is_none());
    }

    #[test]
    fn inbound_bounded_by_bytes_not_depth() {
        // depth 2, batas 100 byte: 10 pesan 10 byte lolos; pesan ke-11 ditolak; membaca membebaskan.
        let (mut end, drv) = pipe_with_limit(20, 2, 100);
        for _ in 0..10 {
            assert!(drv.deliver(vec![0; 10]));
        }
        assert!(!drv.deliver(vec![0; 1]), "tepat di batas byte");
        end.try_recv().unwrap().unwrap();
        assert!(!drv.deliver(vec![0; 11]), "melebihi sisa");
        assert!(drv.deliver(vec![0; 10]));
        assert!(!drv.deliver(vec![0; 1]));
    }

    #[test]
    fn empty_and_excess_messages_do_not_grow_the_queue() {
        let (mut end, drv) = pipe_with_limit(20, 2, 1000);
        assert!(!drv.deliver(vec![]));
        for _ in 0..164 {
            assert!(drv.deliver(vec![1]));
        }
        assert!(!drv.deliver(vec![1]));
        assert!(end.try_recv().unwrap().is_some());
        assert!(drv.deliver(vec![1]));
    }

    #[test]
    fn default_inbound_limit_covers_all_credit_windows() {
        let mtu = 20;
        let (_end, drv) = pipe(mtu, 256);
        let limit = tetituts::ble_link::max_inbound_wire_bytes(mtu);
        // pesan 1 byte: jauh lebih dari 256 pesan harus diterima (dulu: 256 pesan = putus)
        for i in 0..1000 {
            assert!(drv.deliver(vec![0]), "pesan {i}");
        }
        let rest = limit - 1000;
        assert!(drv.deliver(vec![0; rest]));
        assert!(!drv.deliver(vec![0]), "tepat setelah batas byte");
    }

    #[test]
    fn close_drains_incoming_then_resets() {
        let (mut end, drv) = pipe(8, 4);
        let (n, w) = counter();
        end.set_waker(w);
        drv.deliver(b"last".to_vec());
        drv.close();
        drv.close(); // idempoten
        assert!(drv.is_closed());
        assert_eq!(
            n.load(Ordering::SeqCst),
            2,
            "deliver + close, bukan close dua kali"
        );
        assert_eq!(end.try_recv().unwrap().unwrap(), b"last");
        assert_eq!(
            end.try_recv().unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert_eq!(
            end.try_send(b"x").unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert!(!drv.deliver(b"late".to_vec()));
        assert!(drv.take_outgoing().is_none());
    }

    #[test]
    fn dropping_end_closes_and_notifies_driver() {
        let (end, drv) = pipe(8, 4);
        let (n, f) = counter();
        drv.set_outgoing_notify(f);
        assert_eq!(n.load(Ordering::SeqCst), 0);
        assert!(!drv.is_closed());
        drop(end);
        assert!(drv.is_closed());
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(!drv.deliver(b"x".to_vec()));
    }

    #[test]
    fn outgoing_notify_fires_per_send_and_immediately_if_backlog() {
        let (mut end, drv) = pipe(8, 4);
        end.try_send(b"early").unwrap();
        let (n, f) = counter();
        drv.set_outgoing_notify(f);
        assert_eq!(n.load(Ordering::SeqCst), 1, "antrean sudah berisi");
        end.try_send(b"1").unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn set_mtu_applies_to_later_sends() {
        let (mut end, drv) = pipe(4, 4);
        assert!(end.try_send(b"12345").is_err());
        drv.set_mtu(8);
        assert_eq!(end.mtu(), 8);
        end.try_send(b"12345").unwrap();
    }

    #[test]
    fn wakers_may_reenter_the_pipe() {
        // Waker memanggil try_recv pada ujung lain tidak boleh deadlock: dipanggil tanpa mutex.
        let (end, drv) = pipe(8, 4);
        let end = Arc::new(Mutex::new(end));
        let e2 = end.clone();
        let got = Arc::new(Mutex::new(Vec::new()));
        let g2 = got.clone();
        // set_waker butuh &mut: lakukan sebelum dibagikan ke waker.
        end.lock().unwrap().set_waker(Arc::new(move || {
            // kunci `end` sudah dipegang pemanggil tes? tidak: deliver dipanggil dari driver.
            if let Ok(Some(m)) = e2.lock().unwrap().try_recv() {
                g2.lock().unwrap().push(m);
            }
        }));
        assert!(drv.deliver(b"hi".to_vec()));
        assert_eq!(got.lock().unwrap().as_slice(), &[b"hi".to_vec()]);
    }

    #[test]
    fn cross_thread_roundtrip() {
        let (mut end, drv) = pipe(16, 8);
        let d2 = drv.clone();
        let t = std::thread::spawn(move || {
            for i in 0..100u8 {
                while !d2.deliver(vec![i]) {
                    std::thread::yield_now();
                }
            }
        });
        let mut next = 0u8;
        while next < 100 {
            match end.try_recv().unwrap() {
                Some(m) => {
                    assert_eq!(m, vec![next]);
                    next += 1;
                }
                None => std::thread::yield_now(),
            }
        }
        t.join().unwrap();
    }
}
