//! Pendengar TCP. Soket, thread, iklan, dan port terikat memiliki umur yang sama.

use super::*;
use crate::discovery::LanAdvertisement;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv6Addr, TcpListener};

/// Galat accept beruntun sebelum pendengar menyerah dan melapor `ListenFailed`.
const ACCEPT_MAX_ERRORS: u32 = 50;

pub(super) struct Listening {
    pub(super) cx: Arc<ListenCx>,
    port: u16,
    threads: Vec<JoinHandle<()>>,
    advert: Option<LanAdvertisement>,
}

impl Listening {
    /// `Drop` iklan menunggu daemon mDNS; kerjakan di thread lain agar aktor tak terblokir.
    fn drop_advert(&mut self) {
        if let Some(advert) = self.advert.take() {
            let _ = spawn_named("tetituts-advert-stop", move || drop(advert));
        }
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.cx.stop.store(true, Ordering::SeqCst);
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
        self.drop_advert();
    }
}

impl Net {
    /// Mulai/hentikan pendengar. `on = true`: ikat soket (port 0 = bebas; `socket2`,
    /// `IPV6_V6ONLY` untuk soket v6; jatuh ke IPv4 saja bila IPv6 tak ada), jalankan
    /// thread pendengar dan kumpulan pekerja jabat tangan, mulai iklan bila
    /// `tuning.advertise`. Mengembalikan port yang BENAR-BENAR terikat (`AppState.me.port`).
    /// Pengikatan cepat dan boleh dikerjakan di thread aktor. Idempoten (port sama).
    /// `on = false`: tutup pendengar (koneksi yang sudah berjalan tidak disentuh),
    /// hentikan iklan. Pairing dan koneksi masuk baru ditolak sampai dinyalakan lagi.
    pub fn set_listening(&mut self, on: bool, port: u16) -> io::Result<u16> {
        if !on {
            self.stop_listeners();
            return Ok(port);
        }
        if self.down {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Networking is disabled",
            ));
        }
        if let Some(current) = self.listening_port() {
            if port == 0 || port == current {
                self.start_ble_advert();
                return Ok(current);
            }
        }
        let (listeners, bound) = bind_listeners(self.init_tuning.bind, port)?;
        self.stop_listeners();
        let cx = Arc::new(ListenCx {
            identity: self.identity.clone(),
            trust: self.trust.clone(),
            gate: self.gate.clone(),
            ev: self.ev.clone(),
            timeout: self.init_tuning.handshake_timeout,
            limiter: self.limiter.clone(),
            slots: self.slots.clone(),
            active_sources: Mutex::default(),
            stop: AtomicBool::new(false),
            link_ids: self.link_ids.clone(),
            ble_timeout: self.init_tuning.ble_handshake_timeout,
        });
        // Create the guard before starting any thread. If a later spawn fails,
        // dropping the partial group stops and joins the listeners already running.
        let mut active = Listening {
            cx,
            port: bound,
            threads: Vec::new(),
            advert: None,
        };
        for listener in listeners {
            let cx = active.cx.clone();
            active.threads.push(spawn_named("tetituts-listen", move || {
                accept_loop(listener, cx)
            })?);
        }
        self.listening = Some(active);
        self.start_ble_advert();
        if self.init_tuning.advertise {
            self.advertise();
        }
        Ok(bound)
    }

    pub(super) fn stop_listeners(&mut self) {
        if self.listening.take().is_some() {
            self.stop_ble_advert();
        }
    }

    fn advertise(&mut self) {
        if let Some(active) = self.listening.as_mut() {
            active.drop_advert();
            // Iklan gagal tidak menggagalkan pendengar (LAN tetap bisa dial manual).
            active.advert =
                LanAdvertisement::start_wildcard(active.port, &self.advert_name, &self.own_id8)
                    .ok();
        }
    }

    /// Mengganti nama iklan LAN; iklan yang sedang aktif dipasang ulang dengan nama baru.
    pub fn set_advert_name(&mut self, name: String) {
        if name == self.advert_name {
            return;
        }
        self.advert_name = name;
        if self
            .listening
            .as_ref()
            .is_some_and(|active| active.advert.is_some())
        {
            self.advertise();
        }
    }

    pub fn listening_port(&self) -> Option<u16> {
        self.listening.as_ref().map(|active| active.port)
    }
}

fn bind_one(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        // Satu soket per keluarga; tanpa ini soket v6 menelan lalu lintas v4.
        socket.set_only_v6(true)?;
    }
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// IPv4 wajib; IPv6 (`IPV6_V6ONLY`, port yang sama) dicoba dan dilewati bila tak ada.
pub(super) fn bind_on(
    v4: Ipv4Addr,
    v6: Option<Ipv6Addr>,
    port: u16,
) -> io::Result<(Vec<TcpListener>, u16)> {
    let first = bind_one(SocketAddr::new(v4.into(), port))?;
    let bound = first.local_addr()?.port();
    let mut listeners = vec![first];
    if let Some(v6) = v6 {
        if let Ok(second) = bind_one(SocketAddr::new(v6.into(), bound)) {
            listeners.push(second);
        }
    }
    Ok((listeners, bound))
}

fn bind_listeners(mode: BindMode, port: u16) -> io::Result<(Vec<TcpListener>, u16)> {
    match mode {
        BindMode::Wildcard => bind_on(Ipv4Addr::UNSPECIFIED, Some(Ipv6Addr::UNSPECIFIED), port),
        BindMode::Loopback => bind_on(Ipv4Addr::LOCALHOST, None, port),
    }
}

fn accept_loop(listener: TcpListener, cx: Arc<ListenCx>) {
    let mut errors = 0u32;
    while !cx.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((socket, remote)) => {
                errors = 0;
                admit(socket, remote, &cx);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                errors += 1;
                if errors >= ACCEPT_MAX_ERRORS {
                    cx.ev.net_until_stopped(
                        NetEvent::ListenFailed {
                            error: e.kind(),
                            detail: e.kind().to_string(),
                        },
                        &cx.stop,
                    );
                    return;
                }
                thread::sleep(ACCEPT_POLL * 5);
            }
        }
    }
}

struct SourcePermit(Arc<ListenCx>, IpAddr);
impl Drop for SourcePermit {
    fn drop(&mut self) {
        let mut active = lock(&self.0.active_sources);
        if let Some(n) = active.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                active.remove(&self.1);
            }
        }
    }
}

/// Batas laju per alamat, lalu kuota 8 serentak; selebihnya dijatuhkan sebelum
/// jabat tangan (tanpa membuat thread).
fn admit(socket: TcpStream, remote: SocketAddr, cx: &Arc<ListenCx>) {
    if !lock(&cx.limiter).allow(remote.ip(), Instant::now()) {
        return;
    }
    let Some(slot) = cx.slots.try_acquire() else {
        return;
    };
    let key = RateLimiter::source(remote.ip());
    let permit = {
        let mut active = lock(&cx.active_sources);
        let count = active.entry(key).or_default();
        if *count >= 3 {
            return;
        }
        *count += 1;
        SourcePermit(cx.clone(), key)
    };
    // Soket hasil accept dapat mewarisi mode non-blocking (BSD/macOS).
    if socket.set_nonblocking(false).is_err() {
        return;
    }
    let _ = socket.set_nodelay(true);
    let cx = cx.clone();
    let _ = spawn_named("tetituts-handshake", move || {
        let _slot = (slot, permit);
        serve(socket, remote, &cx);
    });
}

fn serve(socket: TcpStream, remote: SocketAddr, cx: &ListenCx) {
    // Tenggat absolut 2 detik dimulai di sini dan, untuk kanal data, mencakup pembuka.
    let accepted = accept_any(socket, &cx.identity, &cx.trust, &cx.gate, cx.timeout);
    if cx.stop.load(Ordering::Relaxed) {
        return;
    }
    match accepted {
        Ok(Accepted::Trusted { conn, peer }) => serve_trusted(conn, peer, remote, cx),
        Ok(Accepted::Pairing { conn, peer_cert }) => {
            cx.accept_pairing(conn, peer_cert);
        }
        Err(_) => {}
    }
}

fn serve_trusted(conn: Connection, peer: DeviceId, remote: SocketAddr, cx: &ListenCx) {
    match conn.channel() {
        Channel::Control => {
            cx.ev.net(NetEvent::Incoming { conn, peer, remote });
        }
        Channel::Data => serve_data(conn, cx),
        Channel::Pair => {}
    }
}
