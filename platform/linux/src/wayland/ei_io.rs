//! I/O soket libei bersama capture (RECEIVER) dan inject (SENDER). Hanya Linux.
//!
//! JANGAN pakai `ei::Context::handshake_blocking` atau `EiConvertEventIterator` dari reis 0.5:
//! keduanya memanggil `poll(fd, 0)` lalu `read()` pada soket non-blok, jadi berputar sibuk (100%
//! satu inti) selama sesi hidup. Di sini utas menunggu dengan `poll(2)` bertenggat sungguhan.

use reis::event::EiEventConverter;
use reis::handshake::{EiHandshaker, HandshakeResp};
use reis::{ei, PendingRequestResult};
use rustix::event::{poll, PollFd, PollFlags};
use std::io;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

/// Tenggat satu tunggu: batas atas jeda sebelum `stop` diperiksa / tulisan tertunda di-flush.
pub(super) const WAIT: Duration = Duration::from_millis(50);

/// Menunggu `fd` bisa dibaca (data, EOF, atau galat) paling lama `timeout`. `true` = siap.
/// Dibulatkan ke atas ke milidetik: sisa tenggat < 1 ms tidak boleh menjadi `poll(0)` (spin).
pub(super) fn wait_readable(fd: &impl AsFd, timeout: Duration) -> io::Result<bool> {
    let ms = i32::try_from(timeout.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX);
    let n = rustix::io::retry_on_intr(|| poll(&mut [PollFd::new(fd, PollFlags::IN)], ms))?;
    Ok(n > 0)
}

fn eof_to_pipe(e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::UnexpectedEof {
        io::Error::new(io::ErrorKind::BrokenPipe, e)
    } else {
        e
    }
}

fn parse_err(p: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{p:?}"))
}

/// Handshake ei sinkron dengan tenggat. `Ok(None)` = `stop()` menjadi benar sebelum selesai.
/// EOF -> `BrokenPipe`; tenggat habis -> `TimedOut`.
pub(super) fn handshake(
    ctx: &ei::Context,
    ty: ei::handshake::ContextType,
    timeout: Duration,
    mut stop: impl FnMut() -> bool,
) -> io::Result<Option<HandshakeResp>> {
    let mut hs = EiHandshaker::new("tetituts", ty);
    let deadline = Instant::now() + timeout;
    loop {
        if stop() {
            return Ok(None);
        }
        ctx.read().map_err(eof_to_pipe)?;
        while let Some(result) = ctx.pending_event() {
            let event = match result {
                PendingRequestResult::Request(e) => e,
                PendingRequestResult::ParseError(p) => return Err(parse_err(p)),
                PendingRequestResult::InvalidObject(_) => continue,
            };
            if let Some(resp) = hs.handle_event(event).map_err(io::Error::other)? {
                return Ok(Some(resp));
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "handshake EIS"));
        }
        wait_readable(ctx, left.min(WAIT))?;
    }
}

/// Satu putaran pompa: tunggu paling lama [`WAIT`], baca, suapkan ke `conv`. Event hasilnya
/// diambil pemanggil lewat `conv.next_event()`. Pesan yang sudah ada di buffer (mis. ikut
/// terbaca bersama handshake) diproses tanpa menunggu. EOF -> `BrokenPipe`; pesan rusak ->
/// `InvalidData` (reis tidak membuang header rusak, jadi mengabaikannya = loop tanpa akhir).
pub(super) fn pump_once(ctx: &ei::Context, conv: &mut EiEventConverter) -> io::Result<()> {
    if drain(ctx, conv)? == 0 {
        wait_readable(ctx, WAIT)?;
        ctx.read().map_err(eof_to_pipe)?;
        drain(ctx, conv)?;
    }
    Ok(())
}

/// Suapkan semua pesan utuh di buffer reis ke `conv`; kembalikan jumlahnya.
fn drain(ctx: &ei::Context, conv: &mut EiEventConverter) -> io::Result<usize> {
    let mut n = 0;
    while let Some(result) = ctx.pending_event() {
        n += 1;
        match result {
            PendingRequestResult::Request(e) => conv.handle_event(e).map_err(io::Error::other)?,
            PendingRequestResult::ParseError(p) => return Err(parse_err(p)),
            PendingRequestResult::InvalidObject(_) => {}
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    const T: Duration = Duration::from_millis(200);

    #[test]
    fn wait_blocks_until_timeout_without_data() {
        let (a, _b) = UnixStream::pair().unwrap();
        let t0 = Instant::now();
        assert!(!wait_readable(&a, T).unwrap());
        assert!(
            t0.elapsed() >= T - Duration::from_millis(20),
            "poll tidak menunggu"
        );
    }

    #[test]
    fn wait_wakes_on_data_and_hangup() {
        let (a, mut b) = UnixStream::pair().unwrap();
        b.write_all(b"x").unwrap();
        assert!(wait_readable(&a, Duration::from_secs(5)).unwrap());
        let (c, d) = UnixStream::pair().unwrap();
        drop(d);
        let t0 = Instant::now();
        assert!(wait_readable(&c, Duration::from_secs(5)).unwrap());
        assert!(t0.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn sub_ms_wait_is_not_poll0() {
        let (a, _b) = UnixStream::pair().unwrap();
        let t0 = Instant::now();
        for _ in 0..100 {
            assert!(!wait_readable(&a, Duration::from_micros(900)).unwrap());
        }
        let e = t0.elapsed();
        assert!(
            e >= Duration::from_millis(80),
            "100 x 900us selesai dalam {e:?}"
        );
    }

    #[test]
    fn handshake_times_out_and_stops_without_spinning() {
        let (a, _b) = UnixStream::pair().unwrap();
        let ctx = ei::Context::new(a).unwrap();
        let ty = ei::handshake::ContextType::Receiver;
        let rounds = std::cell::Cell::new(0u32);
        let t0 = Instant::now();
        let err = handshake(&ctx, ty, T, || {
            rounds.set(rounds.get() + 1);
            false
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(t0.elapsed() >= T - Duration::from_millis(20));
        // Tanpa spin: satu putaran per WAIT (200/50 = 4, +1 awal), bukan ribuan.
        assert!(rounds.get() <= 8, "berputar {} kali", rounds.get());
        assert!(handshake(&ctx, ty, T, || true).unwrap().is_none());
    }

    #[test]
    fn handshake_eof_is_broken_pipe() {
        let (a, b) = UnixStream::pair().unwrap();
        drop(b);
        let ctx = ei::Context::new(a).unwrap();
        let err = handshake(&ctx, ei::handshake::ContextType::Sender, T, || false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    /// Server EIS tiruan (reis::eis): jawab handshake dan, dalam paket yang sama, umumkan satu
    /// seat; lalu diam sampai `quit` lalu tutup soket.
    fn fake_eis(sock: UnixStream, quit: std::sync::mpsc::Receiver<()>) {
        use reis::eis;
        use reis::handshake::EisHandshaker;
        let ctx = eis::Context::new(sock).unwrap();
        let mut hs = EisHandshaker::new(&ctx, 1);
        let conn = 'hs: loop {
            assert!(wait_readable(&ctx, Duration::from_secs(5)).unwrap());
            ctx.read().unwrap();
            while let Some(PendingRequestResult::Request(r)) = ctx.pending_request() {
                if let Some(resp) = hs.handle_request(r).unwrap() {
                    break 'hs resp.connection;
                }
            }
        };
        let seat = conn.seat(1);
        seat.name("seat0");
        seat.done();
        ctx.flush().unwrap();
        let _ = quit.recv();
    }

    /// Handshake ke `fake_eis`; kembalikan sisi klien, salinan soket mentah, dan pengakhir server.
    fn connect_fake() -> (ei::Context, EiEventConverter, UnixStream, impl FnOnce()) {
        let (a, b) = UnixStream::pair().unwrap();
        let raw = b.try_clone().unwrap();
        let (quit, quit_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || fake_eis(b, quit_rx));
        let ctx = ei::Context::new(a).unwrap();
        let ty = ei::handshake::ContextType::Receiver;
        let resp = handshake(&ctx, ty, Duration::from_secs(5), || false)
            .unwrap()
            .expect("handshake selesai");
        let conv = EiEventConverter::new(&ctx, resp);
        let end = move || {
            quit.send(()).unwrap();
            server.join().unwrap();
        };
        (ctx, conv, raw, end)
    }

    #[test]
    fn events_read_with_handshake_are_not_delayed() {
        let (ctx, mut conv, _raw, end) = connect_fake();
        let t0 = Instant::now();
        pump_once(&ctx, &mut conv).unwrap();
        let e = t0.elapsed();
        assert!(
            matches!(conv.next_event(), Some(reis::event::EiEvent::SeatAdded(_))),
            "seat dari paket handshake tidak diproses"
        );
        assert!(
            e < WAIT / 2,
            "event tertahan {e:?} (menunggu poll padahal sudah di buffer)"
        );
        end();
    }

    #[test]
    fn corrupt_message_ends_pump_with_invalid_data() {
        let (ctx, mut conv, mut raw, end) = connect_fake();
        // Header 16 byte dengan `length` = 8 (< 16): reis -> ParseError::HeaderLength.
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&1u64.to_ne_bytes());
        hdr.extend_from_slice(&8u32.to_ne_bytes());
        hdr.extend_from_slice(&0u32.to_ne_bytes());
        raw.write_all(&hdr).unwrap();
        let t0 = Instant::now();
        let err = loop {
            match pump_once(&ctx, &mut conv) {
                Ok(()) => assert!(
                    t0.elapsed() < Duration::from_secs(2),
                    "pesan rusak didiamkan"
                ),
                Err(e) => break e,
            }
        };
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        end();
    }

    #[test]
    fn pump_waits_between_rounds_and_ends_on_eof() {
        let (ctx, mut conv, raw, end) = connect_fake();
        drop(raw);
        // Diam: tiap putaran menunggu ~WAIT, bukan kembali seketika (spin reis poll(0)).
        let (t0, mut rounds) = (Instant::now(), 0u32);
        while t0.elapsed() < T {
            pump_once(&ctx, &mut conv).unwrap();
            while conv.next_event().is_some() {}
            rounds += 1;
        }
        assert!(rounds <= 8, "berputar {rounds} kali dalam {T:?}");
        // Server menutup soket -> BrokenPipe, bukan loop tanpa akhir.
        end();
        let t0 = Instant::now();
        let err = loop {
            match pump_once(&ctx, &mut conv) {
                Ok(()) => assert!(t0.elapsed() < Duration::from_secs(2), "EOF tak terdeteksi"),
                Err(e) => break e,
            }
        };
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }
}
