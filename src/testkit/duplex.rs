//! Pasangan `DuplexIo` dalam memori (murni) dengan MTU, laju, jitter, dan putus.
//!
//! Model: dua arah searah, masing-masing dengan penyangga terbatas
//! (`capacity`). Tiap `try_write` yang diterima menjadi satu potongan dengan
//! waktu siap (`ready_at`). Laju (`rate_bytes_per_sec`) menunda serialisasi:
//! potongan siap setelah `len / rate` sejak potongan sebelumnya selesai.
//! Jitter menambah tunda acak `0..=max` yang deterministik (xorshift
//! ber-seed); urutan byte tetap terjaga.
//!
//! `try_read` hanya mengembalikan byte yang sudah siap; selain itu
//! `WouldBlock`. Jam: `DuplexOpts::clock = Some(ManualClock)` membuat waktu
//! sepenuhnya deterministik (waker dipanggil dari `ManualClock::advance`);
//! tanpa jam, satu pewaktu per pasangan melayani kedua arah. Pewaktu
//! menunggu tanpa polling saat antrean kosong dan keluar saat kedua
//! ujung ditutup atau pasangan dijatuhkan.
//!
//! Waker dipanggil (di luar kunci internal) saat data tiba, saat ruang
//! tersedia setelah `WouldBlock` tulis, dan saat status berubah (putus/tutup).

use super::clock::ManualClock;
use super::lock;
use crate::ports::DuplexIo;
use std::collections::VecDeque;
use std::io;
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutKind {
    /// Penyangga yang sudah diterima tetap terbaca; setelah itu `Ok(0)`;
    /// penulisan `BrokenPipe`.
    Eof,
    /// Penyangga dibuang; baca dan tulis `ConnectionReset`.
    Reset,
}

#[derive(Clone)]
pub struct DuplexOpts {
    /// Maks byte per `try_write`/`try_read` (`None` = tak dibatasi).
    pub mtu: Option<usize>,
    /// Byte/detik per arah (`None` = tak terbatas).
    pub rate_bytes_per_sec: Option<u64>,
    /// `(maks tunda, seed)`; tunda acak deterministik per potongan.
    pub jitter: Option<(Duration, u64)>,
    /// Putus setelah total N byte (kedua arah) diterima penulisan; penulisan
    /// yang melewati batas diterima sebagian.
    pub cut_after_bytes: Option<(usize, CutKind)>,
    /// Kapasitas penyangga per arah (byte).
    pub capacity: usize,
    pub clock: Option<ManualClock>,
}

impl Default for DuplexOpts {
    fn default() -> Self {
        Self {
            mtu: None,
            rate_bytes_per_sec: None,
            jitter: None,
            cut_after_bytes: None,
            capacity: 64 * 1024,
            clock: None,
        }
    }
}

struct Chunk {
    data: Vec<u8>,
    pos: usize,
    ready_at: Instant,
}

struct Pipe {
    chunks: VecDeque<Chunk>,
    buffered: usize,
    /// Penulis menutup (shutdown/drop) atau putus Eof.
    writer_closed: bool,
    /// Pembaca menutup.
    reader_closed: bool,
    reset: bool,
    next_free: Option<Instant>,
    last_ready: Option<Instant>,
    rng: u64,
    /// Penulis pernah mendapat WouldBlock penuh dan menunggu ruang.
    writer_blocked: bool,
}

impl Pipe {
    fn new(seed: u64) -> Self {
        Self {
            chunks: VecDeque::new(),
            buffered: 0,
            writer_closed: false,
            reader_closed: false,
            reset: false,
            next_free: None,
            last_ready: None,
            // xorshift tidak boleh berawal nol
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            writer_blocked: false,
        }
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }
}

struct State {
    pipes: [Pipe; 2],
    wakers: [Option<Waker>; 2],
    total: usize,
    cut_after: Option<(usize, CutKind)>,
    cut: Option<CutKind>,
    timer: Option<mpsc::SyncSender<()>>,
    timer_at: Option<Instant>,
}

struct Core {
    state: Mutex<State>,
    opts: DuplexOpts,
}

impl Core {
    fn now(&self) -> Instant {
        match &self.opts.clock {
            Some(c) => c.now(),
            None => Instant::now(),
        }
    }
}

/// Satu ujung pasangan. Dijatuhkan = `shutdown`.
pub struct MemDuplex {
    core: Arc<Core>,
    /// Ujung ini menulis ke `pipes[side]` dan membaca dari `pipes[1 - side]`.
    side: usize,
}

/// Pegangan kendali pasangan (untuk memutus dari tes).
#[derive(Clone)]
pub struct DuplexHandle {
    core: Arc<Core>,
}

pub fn duplex_pair(opts: DuplexOpts) -> (MemDuplex, MemDuplex) {
    let (a, b, _) = duplex_pair_with_handle(opts);
    (a, b)
}

pub fn duplex_pair_with_handle(opts: DuplexOpts) -> (MemDuplex, MemDuplex, DuplexHandle) {
    let seed = opts.jitter.map(|(_, s)| s).unwrap_or(0);
    let state = State {
        pipes: [Pipe::new(seed), Pipe::new(seed ^ 0xA5A5_A5A5_5A5A_5A5A)],
        wakers: [None, None],
        total: 0,
        cut_after: opts.cut_after_bytes,
        cut: None,
        timer: None,
        timer_at: None,
    };
    let core = Arc::new(Core {
        state: Mutex::new(state),
        opts,
    });
    if let Some(clock) = &core.opts.clock {
        let weak: Weak<Core> = Arc::downgrade(&core);
        clock.subscribe(move || {
            if let Some(core) = weak.upgrade() {
                wake_ready(&core);
            }
        });
    }
    (
        MemDuplex {
            core: core.clone(),
            side: 0,
        },
        MemDuplex {
            core: core.clone(),
            side: 1,
        },
        DuplexHandle { core },
    )
}

fn call(wakers: Vec<Waker>) {
    for w in wakers {
        w();
    }
}

fn both(st: &State) -> Vec<Waker> {
    st.wakers.iter().flatten().cloned().collect()
}

/// Bangunkan pembaca yang punya byte siap.
fn wake_ready(core: &Core) -> Option<Instant> {
    let now = core.now();
    let (wakers, next) = {
        let mut st = lock(&core.state);
        let mut v = Vec::new();
        for reader in 0..2 {
            // pembaca `reader` membaca pipes[1 - reader]
            let p = &st.pipes[1 - reader];
            if p.chunks.front().is_some_and(|c| c.ready_at <= now) {
                if let Some(w) = &st.wakers[reader] {
                    v.push(w.clone());
                }
            }
        }
        // Per-pipe deadlines are sorted. Inspect the next outstanding
        // deadline under the same lock as the due readers so no wake is lost.
        let next = st
            .pipes
            .iter()
            .filter(|p| !p.reader_closed)
            .filter_map(|p| {
                let i = p.chunks.partition_point(|c| c.ready_at <= now);
                p.chunks.get(i).map(|c| c.ready_at)
            })
            .min();
        st.timer_at = next;
        (v, next)
    };
    call(wakers);
    next
}

fn schedule_timer(core: &Arc<Core>, st: &mut State, ready: Instant) {
    if core.opts.clock.is_some() || st.timer_at.is_some_and(|t| t <= ready) {
        return;
    }
    st.timer_at = Some(ready);
    if let Some(timer) = &st.timer {
        // A shorter message in the reverse direction can become due first.
        // One outstanding notification always recomputes both deadlines.
        let _ = timer.try_send(());
        return;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    st.timer = Some(tx);
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || loop {
        let Some(core) = weak.upgrade() else { return };
        let target = wake_ready(&core);
        drop(core);
        match target {
            Some(t) => {
                let wait = t.saturating_duration_since(Instant::now());
                if rx.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Disconnected) {
                    return;
                }
            }
            None if rx.recv().is_err() => return,
            None => {}
        }
    });
}

fn invalid_cut(kind: CutKind) -> io::Error {
    match kind {
        CutKind::Eof => io::Error::new(io::ErrorKind::BrokenPipe, "duplex closed"),
        CutKind::Reset => io::Error::new(io::ErrorKind::ConnectionReset, "duplex reset"),
    }
}

fn apply_cut(st: &mut State, kind: CutKind) {
    if st.cut.is_some() {
        return;
    }
    st.cut = Some(kind);
    for p in st.pipes.iter_mut() {
        p.writer_closed = true;
        if kind == CutKind::Reset {
            p.reset = true;
            p.chunks.clear();
            p.buffered = 0;
        }
    }
}

impl MemDuplex {
    pub fn handle(&self) -> DuplexHandle {
        DuplexHandle {
            core: self.core.clone(),
        }
    }

    fn do_shutdown(&mut self) {
        let wakers = {
            let mut st = lock(&self.core.state);
            st.pipes[self.side].writer_closed = true;
            st.pipes[1 - self.side].reader_closed = true;
            if st.pipes.iter().all(|p| p.reader_closed) {
                st.timer.take();
            }
            both(&st)
        };
        call(wakers);
    }
}

impl Drop for MemDuplex {
    fn drop(&mut self) {
        self.do_shutdown();
    }
}

impl DuplexIo for MemDuplex {
    fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let now = self.core.now();
        let limit = self
            .core
            .opts
            .mtu
            .map_or(buf.len(), |m| m.max(1).min(buf.len()));
        let (n, wake) = {
            let mut st = lock(&self.core.state);
            let pipe = &mut st.pipes[1 - self.side];
            if pipe.reset {
                return Err(invalid_cut(CutKind::Reset));
            }
            if pipe.reader_closed {
                return Ok(0);
            }
            let mut n = 0;
            while n < limit {
                let Some(front) = pipe.chunks.front_mut() else {
                    break;
                };
                if front.ready_at > now {
                    break;
                }
                let take = (front.data.len() - front.pos).min(limit - n);
                buf[n..n + take].copy_from_slice(&front.data[front.pos..front.pos + take]);
                front.pos += take;
                n += take;
                if front.pos == front.data.len() {
                    pipe.chunks.pop_front();
                }
            }
            if n == 0 {
                if pipe.chunks.is_empty() && pipe.writer_closed {
                    return Ok(0);
                }
                return Err(io::ErrorKind::WouldBlock.into());
            }
            pipe.buffered -= n;
            let wake = if pipe.writer_blocked {
                pipe.writer_blocked = false;
                st.wakers[1 - self.side].clone()
            } else {
                None
            };
            (n, wake)
        };
        if let Some(w) = wake {
            w();
        }
        Ok(n)
    }

    fn try_write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let core = self.core.clone();
        let now = core.now();
        let mut wakers = Vec::new();
        let result = {
            let mut st = lock(&core.state);
            let side = self.side;
            if st.pipes[side].reset || st.pipes[1 - side].reset {
                return Err(invalid_cut(CutKind::Reset));
            }
            if st.pipes[side].writer_closed || st.pipes[side].reader_closed {
                return Err(invalid_cut(CutKind::Eof));
            }
            let space = core.opts.capacity.saturating_sub(st.pipes[side].buffered);
            if space == 0 {
                st.pipes[side].writer_blocked = true;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let mut n = buf.len().min(space);
            if let Some(m) = core.opts.mtu {
                n = n.min(m.max(1));
            }
            let mut cut_now = None;
            if let Some((limit, kind)) = st.cut_after {
                let remaining = limit.saturating_sub(st.total);
                if remaining == 0 {
                    apply_cut(&mut st, kind);
                    let w = both(&st);
                    drop(st);
                    call(w);
                    return Err(invalid_cut(kind));
                }
                if n >= remaining {
                    n = remaining;
                    cut_now = Some(kind);
                }
            }
            // waktu siap: serialisasi (laju) lalu jitter, urutan terjaga
            let mut ready = now;
            if let Some(rate) = core.opts.rate_bytes_per_sec {
                let start = st.pipes[side].next_free.map_or(now, |f| f.max(now));
                let done = start + Duration::from_secs_f64(n as f64 / rate.max(1) as f64);
                st.pipes[side].next_free = Some(done);
                ready = done;
            }
            if let Some((max, _)) = core.opts.jitter {
                let nanos = max.as_nanos() as u64;
                if nanos > 0 {
                    let extra = st.pipes[side].next_rand() % (nanos + 1);
                    ready += Duration::from_nanos(extra);
                }
            }
            if let Some(last) = st.pipes[side].last_ready {
                ready = ready.max(last);
            }
            st.pipes[side].last_ready = Some(ready);
            let pipe = &mut st.pipes[side];
            pipe.chunks.push_back(Chunk {
                data: buf[..n].to_vec(),
                pos: 0,
                ready_at: ready,
            });
            pipe.buffered += n;
            st.total += n;
            if ready > now {
                schedule_timer(&core, &mut st, ready);
            } else if let Some(w) = &st.wakers[1 - side] {
                wakers.push(w.clone());
            }
            if let Some(kind) = cut_now {
                apply_cut(&mut st, kind);
                wakers = both(&st);
            }
            Ok(n)
        };
        call(wakers);
        result
    }

    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        lock(&self.core.state).wakers[self.side] = Some(wake);
    }

    fn shutdown(&mut self) {
        self.do_shutdown();
    }
}

impl DuplexHandle {
    /// Putus sekarang dan bangunkan kedua ujung.
    pub fn cut(&self, kind: CutKind) {
        let wakers = {
            let mut st = lock(&self.core.state);
            apply_cut(&mut st, kind);
            both(&st)
        };
        call(wakers);
    }

    pub fn is_cut(&self) -> bool {
        lock(&self.core.state).cut.is_some()
    }

    /// A quiet link alone does not prove the writer has run.
    #[cfg(test)]
    pub(super) fn writer_blocked(&self) -> bool {
        let st = lock(&self.core.state);
        st.cut.is_none() && st.pipes.iter().any(|pipe| pipe.writer_blocked)
    }

    /// Total byte yang diterima penulisan (kedua arah).
    pub fn bytes_written(&self) -> usize {
        lock(&self.core.state).total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn kind(r: io::Result<usize>) -> io::ErrorKind {
        r.unwrap_err().kind()
    }

    fn counter(io: &mut MemDuplex) -> Arc<AtomicUsize> {
        let c = Arc::new(AtomicUsize::new(0));
        let c2 = c.clone();
        io.set_waker(Arc::new(move || {
            c2.fetch_add(1, Ordering::SeqCst);
        }));
        c
    }

    #[test]
    fn roundtrip_wouldblock_and_waker() {
        let (mut a, mut b) = duplex_pair(DuplexOpts::default());
        let wb = counter(&mut b);
        let mut buf = [0u8; 16];
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::WouldBlock);
        assert_eq!(a.try_write(b"halo").unwrap(), 4);
        assert_eq!(wb.load(Ordering::SeqCst), 1);
        assert_eq!(b.try_read(&mut buf).unwrap(), 4);
        assert_eq!(&buf[..4], b"halo");
        // arah sebaliknya
        assert_eq!(b.try_write(b"x").unwrap(), 1);
        assert_eq!(a.try_read(&mut buf).unwrap(), 1);
    }

    #[test]
    fn mtu_limits_both_directions_of_call() {
        let (mut a, mut b) = duplex_pair(DuplexOpts {
            mtu: Some(3),
            ..Default::default()
        });
        assert_eq!(a.try_write(b"abcdefgh").unwrap(), 3);
        assert_eq!(a.try_write(b"defgh").unwrap(), 3);
        let mut buf = [0u8; 10];
        assert_eq!(b.try_read(&mut buf).unwrap(), 3);
        assert_eq!(b.try_read(&mut buf).unwrap(), 3);
        assert_eq!(&buf[..3], b"def");
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn full_buffer_blocks_then_wakes_writer() {
        let (mut a, mut b, handle) = duplex_pair_with_handle(DuplexOpts {
            capacity: 4,
            ..Default::default()
        });
        let wa = counter(&mut a);
        assert!(!handle.writer_blocked());
        assert_eq!(a.try_write(b"abcdef").unwrap(), 4);
        assert!(!handle.writer_blocked());
        assert_eq!(kind(a.try_write(b"ef")), io::ErrorKind::WouldBlock);
        assert!(handle.writer_blocked());
        assert_eq!(wa.load(Ordering::SeqCst), 0);
        let mut buf = [0u8; 2];
        assert_eq!(b.try_read(&mut buf).unwrap(), 2);
        assert_eq!(wa.load(Ordering::SeqCst), 1);
        assert!(!handle.writer_blocked());
        assert_eq!(a.try_write(b"ef").unwrap(), 2);
    }

    #[test]
    fn rate_delays_delivery_with_manual_clock() {
        let clock = ManualClock::new();
        let (mut a, mut b) = duplex_pair(DuplexOpts {
            rate_bytes_per_sec: Some(100),
            clock: Some(clock.clone()),
            ..Default::default()
        });
        let wb = counter(&mut b);
        assert_eq!(a.try_write(&[1u8; 50]).unwrap(), 50);
        assert_eq!(a.try_write(&[2u8; 50]).unwrap(), 50);
        let mut buf = [0u8; 100];
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::WouldBlock);
        assert_eq!(wb.load(Ordering::SeqCst), 0);
        clock.advance(Duration::from_millis(499));
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::WouldBlock);
        clock.advance(Duration::from_millis(1));
        assert_eq!(wb.load(Ordering::SeqCst), 1);
        assert_eq!(b.try_read(&mut buf).unwrap(), 50);
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::WouldBlock);
        clock.advance(Duration::from_millis(500));
        assert_eq!(b.try_read(&mut buf).unwrap(), 50);
        assert_eq!(buf[0], 2);
    }

    #[test]
    fn jitter_is_deterministic_and_preserves_order() {
        let run = |seed: u64| {
            let clock = ManualClock::new();
            let (mut a, mut b) = duplex_pair(DuplexOpts {
                jitter: Some((Duration::from_millis(50), seed)),
                clock: Some(clock.clone()),
                ..Default::default()
            });
            for i in 0..20u8 {
                a.try_write(&[i]).unwrap();
            }
            let mut got = Vec::new();
            let mut times = Vec::new();
            let mut buf = [0u8; 4];
            for _ in 0..200 {
                while let Ok(n) = b.try_read(&mut buf) {
                    got.extend_from_slice(&buf[..n]);
                    times.push((clock.elapsed(), got.len()));
                }
                clock.advance(Duration::from_millis(1));
            }
            (got, times)
        };
        let (got1, t1) = run(7);
        let (got2, t2) = run(7);
        let (_, t3) = run(8);
        assert_eq!(got1, (0..20u8).collect::<Vec<_>>());
        assert_eq!(got1, got2);
        assert_eq!(t1, t2);
        assert_ne!(t1, t3);
    }

    #[test]
    fn late_first_timer_tick_wakes_the_reader_after_the_last_deadline() {
        let clock = ManualClock::new();
        let (mut a, mut b) = duplex_pair(DuplexOpts {
            rate_bytes_per_sec: Some(1),
            clock: Some(clock.clone()),
            ..Default::default()
        });
        let wb = counter(&mut b);
        // Simulate the gap between scheduling a wake and its first poll.
        lock(&a.core.state).timer_at = Some(clock.now() + Duration::from_secs(1));
        a.try_write(b"x").unwrap();
        let mut buf = [0];
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::WouldBlock);
        assert_eq!(wb.load(Ordering::SeqCst), 0);
        clock.advance(Duration::from_secs(2));
        assert_eq!(wb.load(Ordering::SeqCst), 1);
        assert!(lock(&a.core.state).timer_at.is_none());
        assert_eq!(b.try_read(&mut buf).unwrap(), 1);
        assert_eq!(buf, [b'x']);
    }

    #[test]
    fn real_clock_delay_wakes_reader_via_timer() {
        let (mut a, mut b) = duplex_pair(DuplexOpts {
            jitter: Some((Duration::from_millis(30), 3)),
            rate_bytes_per_sec: Some(1_000_000),
            ..Default::default()
        });
        let (tx, rx) = std::sync::mpsc::channel();
        b.set_waker(Arc::new(move || {
            let _ = tx.send(());
        }));
        a.try_write(b"ping").unwrap();
        let mut buf = [0u8; 8];
        let mut got = 0;
        // tenggat longgar: 10 detik, tanpa bergantung pada kecepatan
        let deadline = Instant::now() + Duration::from_secs(10);
        while got == 0 && Instant::now() < deadline {
            match b.try_read(&mut buf) {
                Ok(n) => got = n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let _ = rx.recv_timeout(Duration::from_secs(2));
                }
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(&buf[..got], b"ping");
    }

    #[test]
    fn earlier_timer_deadline_wakes_the_worker_and_later_writes_coalesce() {
        let (a, b) = duplex_pair(DuplexOpts::default());
        let (tx, rx) = mpsc::sync_channel(1);
        let now = Instant::now();
        {
            let mut st = lock(&a.core.state);
            st.timer = Some(tx);
            st.timer_at = Some(now + Duration::from_secs(3));
            schedule_timer(&a.core, &mut st, now + Duration::from_secs(1));
            assert_eq!(rx.try_recv(), Ok(()));
            schedule_timer(&b.core, &mut st, now + Duration::from_secs(2));
            assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
            assert_eq!(st.timer_at, Some(now + Duration::from_secs(1)));
        }
        let handle = a.handle();
        drop((a, b));
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(handle.bytes_written(), 0);
    }

    #[test]
    fn timed_writes_reuse_the_same_worker_across_idle_gaps() {
        let (mut a, mut b) = duplex_pair(DuplexOpts {
            rate_bytes_per_sec: Some(100),
            ..Default::default()
        });
        let (tx, rx) = std::sync::mpsc::channel();
        b.set_waker(Arc::new(move || {
            let _ = tx.send(std::thread::current().id());
        }));
        let mut first = None;
        for byte in *b"test" {
            a.try_write(&[byte]).unwrap();
            let id = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(id, *first.get_or_insert(id));
            let mut buf = [0];
            assert_eq!(b.try_read(&mut buf).unwrap(), 1);
            assert_eq!(buf, [byte]);
        }
    }

    #[test]
    fn cut_after_bytes_eof_drains_then_closes() {
        let (mut a, mut b, h) = duplex_pair_with_handle(DuplexOpts {
            cut_after_bytes: Some((5, CutKind::Eof)),
            ..Default::default()
        });
        let wb = counter(&mut b);
        assert_eq!(a.try_write(b"abc").unwrap(), 3);
        assert_eq!(a.try_write(b"defgh").unwrap(), 2);
        assert!(h.is_cut());
        assert!(wb.load(Ordering::SeqCst) >= 1);
        assert_eq!(kind(a.try_write(b"x")), io::ErrorKind::BrokenPipe);
        let mut buf = [0u8; 16];
        assert_eq!(b.try_read(&mut buf).unwrap(), 5);
        assert_eq!(&buf[..5], b"abcde");
        assert_eq!(b.try_read(&mut buf).unwrap(), 0);
        assert_eq!(kind(b.try_write(b"x")), io::ErrorKind::BrokenPipe);
        assert_eq!(h.bytes_written(), 5);
    }

    #[test]
    fn handle_cut_reset_errors_both_sides() {
        let (mut a, mut b, h) = duplex_pair_with_handle(DuplexOpts::default());
        let wa = counter(&mut a);
        a.try_write(b"data").unwrap();
        h.cut(CutKind::Reset);
        assert!(wa.load(Ordering::SeqCst) >= 1);
        let mut buf = [0u8; 8];
        assert_eq!(kind(b.try_read(&mut buf)), io::ErrorKind::ConnectionReset);
        assert_eq!(kind(a.try_read(&mut buf)), io::ErrorKind::ConnectionReset);
        assert_eq!(kind(a.try_write(b"x")), io::ErrorKind::ConnectionReset);
    }

    #[test]
    fn shutdown_and_drop_close_peer() {
        let (mut a, mut b) = duplex_pair(DuplexOpts::default());
        a.try_write(b"ab").unwrap();
        a.shutdown();
        let mut buf = [0u8; 8];
        assert_eq!(b.try_read(&mut buf).unwrap(), 2);
        assert_eq!(b.try_read(&mut buf).unwrap(), 0);
        assert_eq!(kind(b.try_write(b"x")), io::ErrorKind::BrokenPipe);
        assert_eq!(a.try_read(&mut buf).unwrap(), 0);
        let (a2, mut b2) = duplex_pair(DuplexOpts::default());
        drop(a2);
        assert_eq!(b2.try_read(&mut buf).unwrap(), 0);
    }
}
