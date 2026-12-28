//! Pipa GATT dari `Adapters.ble` -> `BleLink` (kanal logis, D-18) -> `DuplexIo` ->
//! TLS/pairing yang SAMA dengan jalur TCP (`accept_any`/`connect_trusted`/
//! `connect_pairing` menerima `Box<dyn DuplexIo>`). Pihak yang memanggil
//! `BleTransport::connect` = `ControlClient`; pipa dari `advertise` = `ControlServer`.
//!
//! Koneksi masuk BLE tidak punya alamat IP. `NetEvent::Incoming` membawa
//! `remote: SocketAddr`, jadi diisi penanda `0.0.0.0:<id>` (alamat
//! tak-ditentukan TIDAK PERNAH alamat lawan sungguhan; port = id link, bukan port jaringan).
//! `Net::note_connected` mengenalinya, mengklaim link-nya, dan mencatat rute `ble` aktif TANPA
//! menyimpan alamat apa pun ke `RouteBook`.

use super::*;
use crate::ports::DuplexIo;
use std::sync::Condvar;

/// Penanda `remote` untuk koneksi masuk BLE.
pub(super) fn ble_remote(id: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), id)
}

/// `Some(id)` bila `remote` adalah penanda BLE (alamat tak-ditentukan; lawan IP sungguhan tidak pernah begitu).
pub(super) fn ble_remote_id(remote: SocketAddr) -> Option<u16> {
    remote.ip().is_unspecified().then_some(remote.port())
}

/// Lama menunggu lawan menutup sebelum link ditutup paksa setelah kanal 0 dilepas.
const BLE_REAP: Duration = Duration::from_secs(3);

/// Kanal 0 sebuah `BleLink` yang memiliki siklus hidup link: saat dijatuhkan (sesi,
/// pairing, atau penolakan selesai) kanal ditutup anggun, antrean keluar dikuras oleh
/// thread pendek (link tak punya thread sendiri), lalu link ditutup.
struct LinkChan {
    io: Option<Box<dyn DuplexIo>>,
    link: Arc<BleLink>,
}

impl LinkChan {
    fn boxed(io: Box<dyn DuplexIo>, link: Arc<BleLink>) -> Box<dyn DuplexIo> {
        Box::new(LinkChan { io: Some(io), link })
    }

    fn io(&mut self) -> io::Result<&mut Box<dyn DuplexIo>> {
        self.io
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))
    }
}

impl DuplexIo for LinkChan {
    fn can_start_record(&mut self) -> bool {
        self.io.as_mut().is_none_or(|io| io.can_start_record())
    }

    fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.io()?.try_read(buf)
    }
    fn try_write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.io()?.try_write(buf)
    }
    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(io) = self.io() {
            io.set_waker(wake);
        }
    }
    fn shutdown(&mut self) {
        if let Ok(io) = self.io() {
            io.shutdown();
        }
    }
}

impl Drop for LinkChan {
    fn drop(&mut self) {
        let Some(mut io) = self.io.take() else { return };
        if self.link.is_closed() {
            return;
        }
        io.shutdown();
        let link = self.link.clone();
        let reaper = link.clone();
        // ponytail: satu thread pendek per link yang berakhir; ganti dengan pengurasan
        // berbasis waker bila `BleLink` kelak menyediakan sinyal "antrean keluar kosong".
        if spawn_named("tetituts-ble-reap", move || {
            let end = Instant::now() + BLE_REAP;
            let mut probe = [0u8; 1];
            while !reaper.is_closed() && Instant::now() < end {
                let _ = io.try_read(&mut probe); // memompa pipa (mengirim sisa antrean)
                thread::sleep(Duration::from_millis(10));
            }
            reaper.close();
        })
        .is_err()
        {
            link.close();
        }
    }
}

/// Pipa -> link -> kanal 0 sebagai `Box<dyn DuplexIo>` yang memiliki link.
pub(super) fn ble_control_io(
    ble: &BleShared,
    pipe: Box<dyn MessagePipe>,
    role: LinkRole,
) -> io::Result<(BleLink, Box<dyn DuplexIo>)> {
    let link = BleLink::new(pipe, role, ble.opts.clone())?;
    let ctl = link.control()?;
    let owned = Arc::new(link.clone());
    {
        let mut guard = lock(&ble.channels);
        let channels = guard.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        channels.retain(|weak| weak.strong_count() > 0);
        channels.push(Arc::downgrade(&owned));
    }
    Ok((link, LinkChan::boxed(ctl, owned)))
}

pub(super) fn admit_ble(pipe: Box<dyn MessagePipe>, ble: &Arc<BleShared>, cx: &Arc<ListenCx>) {
    // Semua lawan BLE berbagi satu kunci laju: tidak ada alamat per lawan.
    if !lock(&ble.limiter).allow(IpAddr::V4(Ipv4Addr::UNSPECIFIED), Instant::now()) {
        return;
    }
    let Some(slot) = ble.slots.try_acquire() else {
        return;
    };
    let (ble, cx) = (ble.clone(), cx.clone());
    let _ = spawn_named("tetituts-ble-handshake", move || {
        let _slot = slot;
        serve_ble(pipe, &ble, &cx);
    });
}

fn serve_ble(pipe: Box<dyn MessagePipe>, ble: &Arc<BleShared>, cx: &Arc<ListenCx>) {
    let Ok((link, io)) = ble_control_io(ble, pipe, LinkRole::ControlServer) else {
        return;
    };
    let accepted = accept_any(io, &cx.identity, &cx.trust, &cx.gate, ble.timeout);
    if cx.stop.load(Ordering::Relaxed) || link.is_closed() {
        return;
    }
    match accepted {
        // Kanal 0 hanya membawa kendali atau pairing; kanal `Data` di sini ditolak.
        Ok(Accepted::Trusted { conn, peer }) if conn.channel() == Channel::Control => {
            let id = ble.next_id();
            {
                let mut map = lock(&ble.incoming);
                map.retain(|_, l| !l.is_closed());
                map.insert(id, link.clone());
            }
            let (link, cx2) = (link.clone(), cx.clone());
            let _ = spawn_named("tetituts-ble-accept", move || ble_accept_loop(link, cx2));
            cx.ev.net(NetEvent::Incoming {
                conn,
                peer,
                remote: ble_remote(id),
            });
        }
        Ok(Accepted::Pairing { conn, peer_cert }) => {
            cx.accept_pairing(conn, peer_cert);
        }
        _ => {}
    }
}

/// Kanal data masuk (dibuka klien TLS kendali) -> jabat tangan TLS data -> `DataConn`,
/// dalam tenggat BLE yang sama. TANPA slot `BleShared.slots`: link ini
/// sudah tepercaya dan jumlah kanalnya dibatasi protokol (`DATA_CHANNELS` per link), jadi lawan
/// tak terautentikasi yang memegang slot jabat tangan tidak bisa menggagalkannya.
fn ble_accept_loop(link: BleLink, cx: Arc<ListenCx>) {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let waker = signal.clone();
    link.set_accept_waker(Arc::new(move || {
        *lock(&waker.0) = true;
        waker.1.notify_all();
    }));
    let timeout = cx.ble_timeout;
    while !cx.stop.load(Ordering::Relaxed) && !link.is_closed() {
        match link.accept_data() {
            Ok(Some(io)) => {
                let cx = cx.clone();
                let _ = spawn_named("tetituts-ble-data", move || {
                    let accepted = accept_any(io, &cx.identity, &cx.trust, &cx.gate, timeout);
                    if cx.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(Accepted::Trusted { conn, .. }) = accepted {
                        if conn.channel() == Channel::Data {
                            serve_data(conn, &cx);
                        }
                    }
                });
            }
            Ok(None) => {
                let guard = lock(&signal.0);
                let mut guard = signal
                    .1
                    .wait_timeout_while(guard, ACCEPT_POLL * 10, |woken| !*woken)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                *guard = false;
            }
            Err(_) => return,
        }
    }
}

impl BleShared {
    pub(super) fn open_control(&self, id: &str) -> io::Result<(BleLink, Box<dyn DuplexIo>)> {
        let pipe = self.host.connect(id, self.timeout)?;
        ble_control_io(self, pipe, LinkRole::ControlClient)
    }

    /// Koneksi data keluar di atas link kendali yang SAMA (`open_data`); habis kanal
    /// (maks 2) = tunggu sampai ada yang bebas dalam tenggat BLE.
    pub(super) fn open_data(&self, peer: DeviceId) -> io::Result<Box<dyn DuplexIo>> {
        let link = lock(&self.live).get(&peer).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "The BLE connection is unavailable",
            )
        })?;
        let deadline = Instant::now() + self.timeout;
        loop {
            match link.open_data() {
                Ok(io) => return Ok(io),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(e),
            }
        }
    }
}
