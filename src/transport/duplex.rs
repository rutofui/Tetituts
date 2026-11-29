//! `BlockingDuplex`: adaptor `DuplexIo` non-blocking -> `Read`/`Write` blocking
//! bertenggat lewat `set_waker` + condvar (WS-10 sub-tugas 6; dipakai `Connection`
//! di atas kanal logis BLE dan pasangan memori).
//!
//! Desain anti-wakeup-hilang: waker hanya menaikkan penghitung `epoch` di mutex
//! kecil `Notify` (terpisah dari mutex aliran) lalu `notify_all`. Pembaca/penulis
//! membaca `epoch` SEBELUM memanggil `try_*` dan hanya menunggu bila `epoch`
//! belum berubah, jadi waker yang berjalan di dalam `try_*` (thread sama) atau
//! di thread lain kapan saja tidak pernah hilang, dan waker tidak pernah
//! mengunci mutex aliran (tanpa deadlock).
//!
//! Semantik setelah `DuplexShutdown::shutdown()`: `read` -> `Ok(0)` (EOF),
//! `write` -> `BrokenPipe`; penunggu dibangunkan. `shutdown` idempoten.
//! `into_inner` setelah shutdown -> `BrokenPipe`. Waker yang terpasang tetap ada
//! pada aliran yang dikembalikan; pemilik baru wajib memanggil `set_waker`.

use crate::ports::DuplexIo;
use std::io::{self, Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Default)]
struct NotifyState {
    epoch: u64,
    closed: bool,
}

struct Shared {
    notify: Mutex<NotifyState>,
    cv: Condvar,
    stream: Mutex<Option<Box<dyn DuplexIo>>>,
}

impl Shared {
    fn bump(&self) {
        lock(&self.notify).epoch += 1;
        self.cv.notify_all();
    }

    /// `(epoch, closed)` saat ini.
    fn snapshot(&self) -> (u64, bool) {
        let n = lock(&self.notify);
        (n.epoch, n.closed)
    }

    /// Tunggu sampai `epoch` berubah dari `seen`, ditutup, atau tenggat.
    fn wait(&self, seen: u64, deadline: Option<Instant>) -> io::Result<()> {
        let mut n = lock(&self.notify);
        while n.epoch == seen && !n.closed {
            match deadline {
                None => n = self.cv.wait(n).unwrap_or_else(|p| p.into_inner()),
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "duplex timeout"));
                    }
                    n = self
                        .cv
                        .wait_timeout(n, d - now)
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                }
            }
        }
        Ok(())
    }
}

pub struct BlockingDuplex {
    shared: Arc<Shared>,
    deadline: Option<Instant>,
}

/// Pegangan pemutus yang dapat diklon dan dikirim ke thread lain.
#[derive(Clone)]
pub struct DuplexShutdown {
    shared: Arc<Shared>,
}

impl BlockingDuplex {
    pub fn new(mut io: Box<dyn DuplexIo>) -> Self {
        let shared = Arc::new(Shared {
            notify: Mutex::new(NotifyState::default()),
            cv: Condvar::new(),
            stream: Mutex::new(None),
        });
        let weak = Arc::downgrade(&shared);
        io.set_waker(Arc::new(move || {
            if let Some(s) = weak.upgrade() {
                s.bump();
            }
        }));
        *lock(&shared.stream) = Some(io);
        // Aliran bisa sudah siap sebelum waker dipasang; epoch awal 0 aman karena
        // tiap operasi selalu mencoba `try_*` dulu.
        Self {
            shared,
            deadline: None,
        }
    }

    /// Tenggat absolut untuk baca/tulis berikutnya; `None` = tanpa tenggat.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    pub fn shutdown_handle(&self) -> DuplexShutdown {
        DuplexShutdown {
            shared: self.shared.clone(),
        }
    }

    /// Kembalikan aliran non-blocking (untuk `NbIo::Generic`). Waker lama tidak
    /// lagi dipakai; pemilik baru wajib memanggil `set_waker` sendiri. Setelah
    /// shutdown -> `BrokenPipe`.
    pub fn into_inner(self) -> io::Result<Box<dyn DuplexIo>> {
        if self.shared.snapshot().1 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "duplex shut down",
            ));
        }
        lock(&self.shared.stream)
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "duplex taken"))
    }

    fn run<F>(&self, mut op: F) -> io::Result<usize>
    where
        F: FnMut(&mut dyn DuplexIo) -> io::Result<usize>,
    {
        loop {
            let (seen, closed) = self.shared.snapshot();
            if closed {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "duplex shut down",
                ));
            }
            let r = match lock(&self.shared.stream).as_mut() {
                Some(s) => op(s.as_mut()),
                None => return Err(io::Error::new(io::ErrorKind::BrokenPipe, "duplex taken")),
            };
            match r {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.shared.wait(seen, self.deadline)?;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }
}

impl DuplexShutdown {
    /// Idempoten; boleh dari thread mana pun.
    pub fn shutdown(&self) {
        {
            let mut n = lock(&self.shared.notify);
            if n.closed {
                return;
            }
            n.closed = true;
            n.epoch += 1;
        }
        self.shared.cv.notify_all();
        if let Some(s) = lock(&self.shared.stream).as_mut() {
            s.shutdown();
        }
    }
}

impl Read for BlockingDuplex {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match self.run(|s| s.try_read(buf)) {
            // Setelah shutdown lokal, baca = EOF.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe && self.shared.snapshot().1 => Ok(0),
            other => other,
        }
    }
}

impl Write for BlockingDuplex {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.run(|s| s.try_write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::duplex::{duplex_pair, duplex_pair_with_handle, CutKind, DuplexOpts};
    use std::thread;
    use std::time::Duration;

    fn pair(opts: DuplexOpts) -> (BlockingDuplex, BlockingDuplex) {
        let (a, b) = duplex_pair(opts);
        (
            BlockingDuplex::new(Box::new(a)),
            BlockingDuplex::new(Box::new(b)),
        )
    }

    fn after(secs: u64) -> Option<Instant> {
        Some(Instant::now() + Duration::from_secs(secs))
    }

    #[test]
    fn read_waits_for_data_from_other_thread() {
        let (mut a, mut b) = pair(DuplexOpts::default());
        b.set_deadline(after(30));
        let t = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            a.write_all(b"halo").unwrap();
            a
        });
        let mut buf = [0u8; 8];
        let n = b.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"halo");
        let _a = t.join().unwrap();
    }

    #[test]
    fn read_deadline_times_out() {
        let (_a, mut b) = pair(DuplexOpts::default());
        let start = Instant::now();
        b.set_deadline(Some(start + Duration::from_millis(150)));
        let mut buf = [0u8; 8];
        let e = b.read(&mut buf).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        let el = start.elapsed();
        assert!(el >= Duration::from_millis(140), "{el:?}");
        assert!(el < Duration::from_secs(10), "{el:?}");
        // tenggat sudah lewat sebelum mulai
        b.set_deadline(Some(Instant::now() - Duration::from_millis(1)));
        assert_eq!(
            b.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn expired_deadline_still_returns_available_data() {
        let (mut a, mut b) = pair(DuplexOpts::default());
        a.write_all(b"x").unwrap();
        b.set_deadline(Some(Instant::now() - Duration::from_secs(1)));
        let mut buf = [0u8; 4];
        assert_eq!(b.read(&mut buf).unwrap(), 1);
        assert_eq!(b.read(&mut []).unwrap(), 0);
    }

    #[test]
    fn write_waits_for_capacity_until_peer_drains() {
        let (mut a, mut b) = pair(DuplexOpts {
            capacity: 8,
            ..Default::default()
        });
        a.set_deadline(after(30));
        b.set_deadline(after(30));
        let t = thread::spawn(move || {
            a.write_all(&[7u8; 64]).unwrap();
            a
        });
        thread::sleep(Duration::from_millis(100));
        let mut got = 0;
        let mut buf = [0u8; 5];
        while got < 64 {
            got += b.read(&mut buf).unwrap();
        }
        let _a = t.join().unwrap();
        assert_eq!(got, 64);
    }

    #[test]
    fn write_deadline_times_out_when_full() {
        let (mut a, _b) = pair(DuplexOpts {
            capacity: 4,
            ..Default::default()
        });
        assert_eq!(a.write(b"abcdefgh").unwrap(), 4);
        a.set_deadline(Some(Instant::now() + Duration::from_millis(100)));
        assert_eq!(a.write(b"z").unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    fn pattern(len: usize, salt: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(salt))
            .collect()
    }

    #[test]
    fn bulk_transfer_both_directions_intact() {
        const LEN: usize = 300 * 1024; // kelipatan 100 bukan wajib; chunks menangani sisa
        let (mut a, mut b) = pair(DuplexOpts {
            mtu: Some(20),
            capacity: 1024,
            ..Default::default()
        });
        a.set_deadline(after(120));
        b.set_deadline(after(120));
        let da = pattern(LEN, 1);
        let db = pattern(LEN, 2);
        let (ea, eb) = (db.clone(), da.clone());
        // Lockstep per potongan 100 byte (tulis lalu baca persis 100): kedua arah
        // aktif serentak dan penyangga terbatas tak pernah saling mengunci.
        let side = |mut s: BlockingDuplex, send: Vec<u8>, expect: Vec<u8>| {
            thread::spawn(move || {
                let mut got = Vec::with_capacity(expect.len());
                let mut chunk = [0u8; 100];
                for part in send.chunks(100) {
                    s.write_all(part).unwrap();
                    let buf = &mut chunk[..part.len()];
                    s.read_exact(buf).unwrap();
                    got.extend_from_slice(buf);
                }
                assert_eq!(got, expect);
            })
        };
        let t1 = side(a, da, ea);
        let t2 = side(b, db, eb);
        t1.join().unwrap();
        t2.join().unwrap();
    }

    #[test]
    fn cut_eof_and_reset_do_not_hang() {
        let (a, b, h) = duplex_pair_with_handle(DuplexOpts::default());
        let (mut a, mut b) = (
            BlockingDuplex::new(Box::new(a)),
            BlockingDuplex::new(Box::new(b)),
        );
        a.set_deadline(after(30));
        b.set_deadline(after(30));
        a.write_all(b"ab").unwrap();
        h.cut(CutKind::Eof);
        let mut buf = [0u8; 8];
        assert_eq!(b.read(&mut buf).unwrap(), 2);
        assert_eq!(b.read(&mut buf).unwrap(), 0);
        assert_eq!(a.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);

        let (a, b, h) = duplex_pair_with_handle(DuplexOpts::default());
        let (mut a, mut b) = (
            BlockingDuplex::new(Box::new(a)),
            BlockingDuplex::new(Box::new(b)),
        );
        a.set_deadline(after(30));
        b.set_deadline(after(30));
        let t = thread::spawn(move || {
            let mut buf = [0u8; 8];
            let e = b.read(&mut buf).unwrap_err();
            e.kind()
        });
        thread::sleep(Duration::from_millis(50));
        h.cut(CutKind::Reset);
        assert_eq!(t.join().unwrap(), io::ErrorKind::ConnectionReset);
        assert_eq!(
            a.write(b"x").unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[test]
    fn cut_after_bytes_fails_writer_without_hanging() {
        let (mut a, mut b) = pair(DuplexOpts {
            cut_after_bytes: Some((10, CutKind::Eof)),
            ..Default::default()
        });
        a.set_deadline(after(30));
        b.set_deadline(after(30));
        let e = a.write_all(&[1u8; 100]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        let mut all = Vec::new();
        let mut buf = [0u8; 64];
        loop {
            let n = b.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n]);
        }
        assert_eq!(all.len(), 10);
    }

    #[test]
    fn shutdown_from_other_thread_wakes_blocked_read() {
        let (_a, mut b) = pair(DuplexOpts::default());
        let h = b.shutdown_handle();
        let t = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            h.shutdown();
            h.shutdown(); // idempoten
        });
        let mut buf = [0u8; 8];
        assert_eq!(b.read(&mut buf).unwrap(), 0);
        t.join().unwrap();
        assert_eq!(b.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(b.read(&mut buf).unwrap(), 0);
        assert_eq!(
            b.into_inner().err().unwrap().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn shutdown_closes_peer() {
        let (a, mut b) = pair(DuplexOpts::default());
        a.shutdown_handle().shutdown();
        b.set_deadline(after(30));
        let mut buf = [0u8; 8];
        assert_eq!(b.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn into_inner_returns_usable_stream() {
        let (mut a, b) = pair(DuplexOpts::default());
        let h = b.shutdown_handle();
        let mut raw = b.into_inner().unwrap();
        h.shutdown(); // sudah tak berefek pada aliran
        a.write_all(b"hi").unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(raw.try_read(&mut buf).unwrap(), 2);
        assert_eq!(raw.try_write(b"yo").unwrap(), 2);
        a.set_deadline(after(30));
        assert_eq!(a.read(&mut buf).unwrap(), 2);
    }

    #[test]
    fn wakeup_stress_many_small_messages() {
        const N: usize = 5000;
        let (mut a, mut b) = pair(DuplexOpts {
            capacity: 16,
            mtu: Some(4),
            ..Default::default()
        });
        a.set_deadline(after(120));
        b.set_deadline(after(120));
        let ta = thread::spawn(move || {
            let mut buf = [0u8; 4];
            for i in 0..N {
                a.write_all(&(i as u32).to_le_bytes()).unwrap();
                b_read(&mut a, &mut buf, i);
            }
        });
        fn b_read(s: &mut BlockingDuplex, buf: &mut [u8; 4], i: usize) {
            s.read_exact(buf).unwrap();
            assert_eq!(u32::from_le_bytes(*buf) as usize, i + 1_000_000);
        }
        let tb = thread::spawn(move || {
            let mut buf = [0u8; 4];
            for i in 0..N {
                b.read_exact(&mut buf).unwrap();
                assert_eq!(u32::from_le_bytes(buf) as usize, i);
                b.write_all(&((i + 1_000_000) as u32).to_le_bytes())
                    .unwrap();
            }
        });
        ta.join().unwrap();
        tb.join().unwrap();
    }
}
