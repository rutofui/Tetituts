//! Tautan BLE tiruan dalam memori (murni, std saja): `pipe_pair` (dua ujung
//! `MessagePipe` dengan MTU, laju, jitter, kedalaman antrean, putus acak ber-seed)
//! dan `FakeBle` (radio bersama: transport per perangkat, browse/advertise/connect).
//!
//! Waktu memakai jam nyata (`Instant`); urutan pesan per arah selalu terjaga.
//! Waker dipanggil di luar kunci internal: saat pesan siap dibaca, saat ruang
//! antrean tersedia setelah `WouldBlock` kirim, dan saat putus/ujung dijatuhkan.
//! Satu thread pewaktu pendek membangunkan pembaca untuk pesan yang belum siap.

use super::lock;
use crate::ports::{BleCandidate, BleTransport, MessagePipe};
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug)]
pub struct PipeOpts {
    /// MTU payload GATT per pesan (realistis 20..=244).
    pub mtu: usize,
    /// Byte/detik per arah (`None` = tak terbatas).
    pub rate_bytes_per_sec: Option<u64>,
    /// Fixed latency added to every message.
    pub delay: Duration,
    /// Tunda acak tambahan `0..=jitter` per pesan (urutan tetap terjaga).
    pub jitter: Option<Duration>,
    /// Maks pesan antri per arah; penuh -> `try_send` `WouldBlock`.
    pub depth: usize,
    pub seed: u64,
    /// Putus acak: pipa terputus setelah N pesan terkirim (total kedua arah),
    /// N dipilih seragam di `[lo, hi]` dari `seed`.
    pub drop_after: Option<(u64, u64)>,
}

impl Default for PipeOpts {
    fn default() -> Self {
        Self {
            mtu: 185,
            rate_bytes_per_sec: None,
            delay: Duration::ZERO,
            jitter: None,
            depth: 64,
            seed: 1,
            drop_after: None,
        }
    }
}

struct Msg {
    data: Vec<u8>,
    seq: u64,
    ready_at: Instant,
}

#[derive(Default)]
struct Dir {
    q: VecDeque<Msg>,
    next_seq: u64,
    /// Seq terakhir yang sudah dibangunkan pembacanya.
    notified: u64,
    next_free: Option<Instant>,
    last_ready: Option<Instant>,
    sender_blocked: bool,
    /// Penulis arah ini sudah di-drop.
    writer_gone: bool,
}

struct State {
    dirs: [Dir; 2],
    wakers: [Option<Waker>; 2],
    sent: u64,
    cut_at: Option<u64>,
    cut: bool,
    /// Putus diam: pesan dibuang tanpa galat, tak ada yang terbaca (supervision timeout belum lewat).
    stalled: bool,
    rng: u64,
    timer_running: bool,
}

impl State {
    fn rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }
}

struct Core {
    st: Mutex<State>,
    opts: PipeOpts,
}

fn call(ws: Vec<Waker>) {
    for w in ws {
        w();
    }
}

fn both(st: &State) -> Vec<Waker> {
    st.wakers.iter().flatten().cloned().collect()
}

/// Bangunkan pembaca yang punya pesan siap yang belum diberi tahu.
fn wake_ready(core: &Core) {
    let now = Instant::now();
    let ws = {
        let mut st = lock(&core.st);
        let mut v = Vec::new();
        for reader in 0..2 {
            let d = &mut st.dirs[1 - reader];
            let newest =
                d.q.iter()
                    .filter(|m| m.ready_at <= now)
                    .map(|m| m.seq)
                    .max();
            if let Some(seq) = newest.filter(|s| *s > d.notified) {
                d.notified = seq;
                if let Some(w) = &st.wakers[reader] {
                    v.push(w.clone());
                }
            }
        }
        v
    };
    call(ws);
}

fn spawn_timer(core: &Arc<Core>, st: &mut State) {
    if st.timer_running {
        return;
    }
    st.timer_running = true;
    let weak: Weak<Core> = Arc::downgrade(core);
    std::thread::spawn(move || loop {
        let Some(core) = weak.upgrade() else { return };
        let target = {
            let mut st = lock(&core.st);
            let next = st
                .dirs
                .iter()
                .filter_map(|d| d.q.iter().find(|m| m.seq > d.notified).map(|m| m.ready_at))
                .min();
            if next.is_none() || st.cut {
                st.timer_running = false;
                return;
            }
            next.unwrap()
        };
        drop(core);
        std::thread::sleep(target.saturating_duration_since(Instant::now()));
        let Some(core) = weak.upgrade() else { return };
        wake_ready(&core);
    });
}

/// Satu ujung pipa. Dijatuhkan = ujung lawan melihat pipa putus (setelah sisa
/// pesan terbaca).
pub struct MemPipe {
    core: Arc<Core>,
    side: usize,
}

/// Pegangan kendali pipa dari tes.
#[derive(Clone)]
pub struct PipeHandle {
    core: Arc<Core>,
}

impl PipeHandle {
    /// Putus kedua ujung: antrean dibuang; `try_send`/`try_recv` -> galat; waker dipanggil.
    pub fn cut(&self) {
        cut_core(&self.core);
    }
    /// Putus DIAM: kedua arah berhenti tanpa galat (kirim dibuang, terima kosong), seperti
    /// keluar jangkauan sebelum supervision timeout. Tidak ada waker dan tidak ada reset.
    pub fn stall(&self) {
        lock(&self.core.st).stalled = true;
    }
    pub fn is_cut(&self) -> bool {
        lock(&self.core.st).cut
    }
}

fn cut_core(core: &Core) {
    let ws = {
        let mut st = lock(&core.st);
        if st.cut {
            return;
        }
        st.cut = true;
        for d in st.dirs.iter_mut() {
            d.q.clear();
        }
        both(&st)
    };
    call(ws);
}

pub fn pipe_pair(opts: PipeOpts) -> (MemPipe, MemPipe, PipeHandle) {
    let mut st = State {
        dirs: [Dir::default(), Dir::default()],
        wakers: [None, None],
        sent: 0,
        cut_at: None,
        cut: false,
        stalled: false,
        rng: opts.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        timer_running: false,
    };
    if let Some((lo, hi)) = opts.drop_after {
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        st.cut_at = Some(lo + st.rand() % (hi - lo + 1));
    }
    let core = Arc::new(Core {
        st: Mutex::new(st),
        opts,
    });
    (
        MemPipe {
            core: core.clone(),
            side: 0,
        },
        MemPipe {
            core: core.clone(),
            side: 1,
        },
        PipeHandle { core },
    )
}

impl MemPipe {
    pub fn handle(&self) -> PipeHandle {
        PipeHandle {
            core: self.core.clone(),
        }
    }
}

impl Drop for MemPipe {
    fn drop(&mut self) {
        let ws = {
            let mut st = lock(&self.core.st);
            st.dirs[self.side].writer_gone = true;
            // pesan yang menuju ujung ini tak akan terbaca lagi
            st.dirs[1 - self.side].q.clear();
            st.wakers[self.side] = None;
            st.wakers[1 - self.side].iter().cloned().collect()
        };
        call(ws);
    }
}

fn broken() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "ble pipe closed")
}

impl MessagePipe for MemPipe {
    fn mtu(&self) -> usize {
        self.core.opts.mtu
    }

    fn try_send(&mut self, msg: &[u8]) -> io::Result<()> {
        if msg.len() > self.core.opts.mtu {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "message exceeds mtu",
            ));
        }
        let now = Instant::now();
        let (ws, new_cut, need_timer) = {
            let mut st = lock(&self.core.st);
            if st.cut || st.dirs[1 - self.side].writer_gone {
                return Err(broken());
            }
            if st.stalled {
                return Ok(());
            }
            let (side, depth) = (self.side, self.core.opts.depth.max(1));
            if st.dirs[side].q.len() >= depth {
                st.dirs[side].sender_blocked = true;
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "pipe full"));
            }
            let mut ready = now;
            if let Some(rate) = self.core.opts.rate_bytes_per_sec.filter(|r| *r > 0) {
                let start = st.dirs[side].next_free.map_or(now, |t| t.max(now));
                let ser =
                    Duration::from_nanos((msg.len() as u64).saturating_mul(1_000_000_000) / rate);
                ready = start + ser;
                st.dirs[side].next_free = Some(ready);
            }
            ready += self.core.opts.delay;
            if let Some(j) = self.core.opts.jitter.filter(|j| !j.is_zero()) {
                let r = st.rand() % (j.as_nanos() as u64 + 1);
                ready += Duration::from_nanos(r);
            }
            if let Some(last) = st.dirs[side].last_ready {
                ready = ready.max(last);
            }
            let d = &mut st.dirs[side];
            d.last_ready = Some(ready);
            d.next_seq += 1;
            let seq = d.next_seq;
            d.q.push_back(Msg {
                data: msg.to_vec(),
                seq,
                ready_at: ready,
            });
            let immediate = ready <= now;
            if immediate {
                d.notified = seq;
            }
            st.sent += 1;
            let new_cut = st.cut_at.is_some_and(|n| st.sent >= n);
            let ws: Vec<Waker> = if immediate {
                st.wakers[1 - side].iter().cloned().collect()
            } else {
                Vec::new()
            };
            (ws, new_cut, !immediate)
        };
        if need_timer {
            let mut st = lock(&self.core.st);
            spawn_timer(&self.core, &mut st);
        }
        call(ws);
        if new_cut {
            cut_core(&self.core);
        }
        Ok(())
    }

    fn try_recv(&mut self) -> io::Result<Option<Vec<u8>>> {
        let now = Instant::now();
        let (out, ws) = {
            let mut st = lock(&self.core.st);
            if st.cut {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "ble pipe cut",
                ));
            }
            if st.stalled {
                return Ok(None);
            }
            let from = 1 - self.side;
            let was_full = st.dirs[from].q.len() >= self.core.opts.depth.max(1);
            let front_ready = st.dirs[from].q.front().is_some_and(|m| m.ready_at <= now);
            if front_ready {
                let m = st.dirs[from].q.pop_front().unwrap();
                let mut ws = Vec::new();
                if was_full && st.dirs[from].sender_blocked {
                    st.dirs[from].sender_blocked = false;
                    ws.extend(st.wakers[from].iter().cloned());
                }
                (Some(m.data), ws)
            } else if st.dirs[from].q.is_empty() && st.dirs[from].writer_gone {
                return Err(broken());
            } else {
                (None, Vec::new())
            }
        };
        call(ws);
        Ok(out)
    }

    fn set_waker(&mut self, wake: Waker) {
        lock(&self.core.st).wakers[self.side] = Some(wake);
    }
}

// ---------------------------------------------------------------- FakeBle

struct Device {
    name: String,
    advertising: Option<Sender<Box<dyn MessagePipe>>>,
    browsing: Option<Sender<BleCandidate>>,
}

struct FakeState {
    opts: PipeOpts,
    devices: Vec<Device>,
    handles: Vec<PipeHandle>,
    conns: u64,
}

fn cand_id(idx: usize) -> String {
    format!("fake-ble-{idx}")
}

fn candidate(st: &FakeState, idx: usize) -> BleCandidate {
    BleCandidate {
        id: cand_id(idx),
        name: st.devices[idx].name.clone(),
        rssi: Some(-50),
    }
}

/// Radio BLE bersama dalam memori. `Clone` = pegangan ke radio yang sama.
#[derive(Clone)]
pub struct FakeBle {
    st: Arc<Mutex<FakeState>>,
}

impl Default for FakeBle {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBle {
    pub fn new() -> Self {
        Self {
            st: Arc::new(Mutex::new(FakeState {
                opts: PipeOpts::default(),
                devices: Vec::new(),
                handles: Vec::new(),
                conns: 0,
            })),
        }
    }

    /// Satu transport per perangkat.
    pub fn transport(&self, name: &str) -> Box<dyn BleTransport> {
        let mut st = lock(&self.st);
        st.devices.push(Device {
            name: name.to_string(),
            advertising: None,
            browsing: None,
        });
        Box::new(FakeTransport {
            fake: self.clone(),
            idx: st.devices.len() - 1,
        })
    }

    /// Opsi pipa untuk koneksi BERIKUTNYA.
    pub fn set_pipe_opts(&self, opts: PipeOpts) {
        lock(&self.st).opts = opts;
    }

    /// Putus DIAM semua koneksi yang pernah dibuat (lihat [`PipeHandle::stall`]).
    pub fn stall_all(&self) {
        let hs = lock(&self.st).handles.clone();
        for h in hs {
            h.stall();
        }
    }

    /// Putus semua koneksi yang pernah dibuat.
    pub fn cut_all(&self) {
        let hs = lock(&self.st).handles.clone();
        for h in hs {
            h.cut();
        }
    }

    /// Count pipes that are still usable, including a parked backup.
    pub fn open_connections(&self) -> usize {
        lock(&self.st)
            .handles
            .iter()
            .filter(|h| {
                let st = lock(&h.core.st);
                !st.cut && !st.dirs.iter().any(|d| d.writer_gone)
            })
            .count()
    }

    /// Distinguish promoting a warm link from opening another GATT connection.
    pub fn connections_made(&self) -> u64 {
        lock(&self.st).conns
    }
}

struct FakeTransport {
    fake: FakeBle,
    idx: usize,
}

impl BleTransport for FakeTransport {
    fn browse(&self, on: bool, found: Sender<BleCandidate>) -> io::Result<()> {
        let mut st = lock(&self.fake.st);
        if !on {
            st.devices[self.idx].browsing = None;
            return Ok(());
        }
        for i in 0..st.devices.len() {
            if i != self.idx && st.devices[i].advertising.is_some() {
                let _ = found.send(candidate(&st, i));
            }
        }
        st.devices[self.idx].browsing = Some(found);
        Ok(())
    }

    fn advertise(&self, on: bool, incoming: Sender<Box<dyn MessagePipe>>) -> io::Result<()> {
        let mut st = lock(&self.fake.st);
        if !on {
            st.devices[self.idx].advertising = None;
            return Ok(());
        }
        st.devices[self.idx].advertising = Some(incoming);
        let c = candidate(&st, self.idx);
        for (i, d) in st.devices.iter().enumerate() {
            if i != self.idx {
                if let Some(b) = &d.browsing {
                    let _ = b.send(c.clone());
                }
            }
        }
        Ok(())
    }

    fn connect(&self, candidate: &str) -> io::Result<Box<dyn MessagePipe>> {
        let mut st = lock(&self.fake.st);
        let target = (0..st.devices.len())
            .find(|&i| cand_id(i) == candidate)
            .filter(|&i| i != self.idx)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown ble candidate"))?;
        let Some(tx) = st.devices[target].advertising.clone() else {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "device not advertising",
            ));
        };
        let mut o = st.opts.clone();
        st.conns += 1;
        o.seed = o.seed.wrapping_add(st.conns);
        let (a, b, h) = pipe_pair(o);
        tx.send(Box::new(b))
            .map_err(|_| io::Error::new(io::ErrorKind::ConnectionRefused, "advertiser gone"))?;
        st.handles.push(h);
        Ok(Box::new(a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;

    fn recv_wait(p: &mut MemPipe) -> io::Result<Vec<u8>> {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(m) = p.try_recv()? {
                return Ok(m);
            }
            assert!(Instant::now() < end, "timeout");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn order_mtu_depth_and_rate() {
        let (mut a, mut b, _h) = pipe_pair(PipeOpts {
            mtu: 20,
            depth: 4,
            rate_bytes_per_sec: Some(2000),
            jitter: Some(Duration::from_millis(5)),
            ..PipeOpts::default()
        });
        assert_eq!(a.mtu(), 20);
        assert_eq!(
            a.try_send(&[0; 21]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let start = Instant::now();
        for i in 0..4u8 {
            a.try_send(&[i; 20]).unwrap();
        }
        assert_eq!(
            a.try_send(&[9; 20]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        for i in 0..4u8 {
            assert_eq!(recv_wait(&mut b).unwrap(), vec![i; 20]);
        }
        // 80 byte pada 2000 B/s = 40 ms minimal
        assert!(start.elapsed() >= Duration::from_millis(38));
        a.try_send(&[1]).unwrap();
    }

    #[test]
    fn wakers_on_data_space_and_cut() {
        let (mut a, mut b, h) = pipe_pair(PipeOpts {
            depth: 1,
            ..PipeOpts::default()
        });
        let ra = Arc::new(AtomicUsize::new(0));
        let rb = Arc::new(AtomicUsize::new(0));
        let (x, y) = (ra.clone(), rb.clone());
        a.set_waker(Arc::new(move || {
            x.fetch_add(1, Ordering::SeqCst);
        }));
        b.set_waker(Arc::new(move || {
            y.fetch_add(1, Ordering::SeqCst);
        }));
        a.try_send(b"1").unwrap();
        assert_eq!(rb.load(Ordering::SeqCst), 1);
        assert!(a.try_send(b"2").is_err());
        assert_eq!(b.try_recv().unwrap().unwrap(), b"1");
        assert_eq!(ra.load(Ordering::SeqCst), 1, "space waker");
        h.cut();
        assert_eq!(ra.load(Ordering::SeqCst), 2);
        assert_eq!(rb.load(Ordering::SeqCst), 2);
        assert!(h.is_cut());
        assert!(a.try_send(b"x").is_err());
        assert_eq!(
            b.try_recv().unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[test]
    fn drop_after_is_seeded_and_deterministic() {
        let count = |seed| {
            let (mut a, _b, h) = pipe_pair(PipeOpts {
                drop_after: Some((3, 40)),
                seed,
                depth: 1000,
                ..PipeOpts::default()
            });
            let mut n = 0;
            while a.try_send(b"m").is_ok() {
                n += 1;
                assert!(n < 100);
            }
            assert!(h.is_cut());
            n
        };
        assert_eq!(count(7), count(7));
        assert!((3..=40).contains(&count(7)));
        assert!((1..30).any(|s| count(s) != count(7)), "seed varies the cut");
    }

    #[test]
    fn stall_drops_and_withholds_silently_without_errors() {
        let (mut a, mut b, h) = pipe_pair(PipeOpts::default());
        a.try_send(b"sebelum").unwrap();
        h.stall();
        assert!(a.try_send(b"hilang").is_ok());
        assert!(b.try_send(b"hilang").is_ok());
        assert_eq!(b.try_recv().unwrap(), None, "pesan lama ditahan");
        assert_eq!(a.try_recv().unwrap(), None);
        assert!(!h.is_cut());
    }

    #[test]
    fn dropped_end_is_seen_after_drain() {
        let (mut a, mut b, _h) = pipe_pair(PipeOpts::default());
        a.try_send(b"akhir").unwrap();
        drop(a);
        assert_eq!(b.try_recv().unwrap().unwrap(), b"akhir");
        assert_eq!(b.try_recv().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(
            b.try_send(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn fake_ble_browse_connect_cut() {
        let fake = FakeBle::new();
        let phone = fake.transport("phone");
        let laptop = fake.transport("laptop");
        let (ctx, crx) = channel();
        laptop.browse(true, ctx).unwrap();
        assert!(crx.try_recv().is_err());
        let (itx, irx) = channel();
        phone.advertise(true, itx).unwrap();
        let cand = crx.try_recv().unwrap();
        assert_eq!(cand.name, "phone");
        // browse baru melihat pengiklan yang sudah ada; tidak melihat diri sendiri
        let (ctx2, crx2) = channel();
        laptop.browse(true, ctx2).unwrap();
        assert_eq!(crx2.try_recv().unwrap().id, cand.id);
        let (ctx3, crx3) = channel();
        phone.browse(true, ctx3).unwrap();
        assert!(crx3.try_recv().is_err());

        fake.set_pipe_opts(PipeOpts {
            mtu: 23,
            ..PipeOpts::default()
        });
        let mut a = laptop.connect(&cand.id).unwrap();
        let mut b = irx.try_recv().unwrap();
        assert_eq!(a.mtu(), 23);
        a.try_send(b"hai").unwrap();
        assert_eq!(recv_wait_dyn(&mut *b), b"hai");
        assert_eq!(
            laptop.connect("nope").err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        phone.advertise(false, channel().0).unwrap();
        assert_eq!(
            laptop.connect(&cand.id).err().unwrap().kind(),
            io::ErrorKind::ConnectionRefused
        );
        fake.cut_all();
        assert!(a.try_send(b"x").is_err());
        assert!(b.try_recv().is_err());
    }

    fn recv_wait_dyn(p: &mut dyn MessagePipe) -> Vec<u8> {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(m) = p.try_recv().unwrap() {
                return m;
            }
            assert!(Instant::now() < end, "timeout");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
