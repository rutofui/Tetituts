//! Pembagi `ports::MessagePipe` (pipa pesan GATT) menjadi kanal logis `ports::DuplexIo`.
//!
//! Satu pipa membawa tiga kanal: kanal 0 (kontrol, dibawa TLS oleh engine) dan
//! kanal data 1..=2 (transfer). Modul murni (std + `ports` + `ble_fragments`),
//! tanpa thread sendiri: pemompaan pipa terjadi di dalam `try_read`/`try_write`/
//! `open_data`/`accept_data`/`shutdown` pemanggil.
//!
//! # Format kawat
//!
//! Satu pesan pipa (<= `mtu` byte) = 1 byte kepala + isi:
//!
//! ```text
//! byte 0 = (jenis << 4) | kanal          kanal in {0,1,2}
//! jenis 0 DATA   : isi = satu fragmen `ble_fragments` (kepala 8 byte + payload) dari satu
//!                  potongan byte aliran kanal; batas payload fragmen = mtu - 9
//! jenis 1 CREDIT : isi = u32 BE jumlah byte aliran yang diberikan penerima ke pengirim
//! jenis 2 OPEN   : isi kosong; ControlClient membuka kanal data 1..=2 (bukan kanal 0)
//! jenis 3 CLOSE  : isi kosong; penutupan kanal oleh pengirim (setelah semua DATA-nya)
//! ```
//!
//! Each message keeps one fragment size. The first fragment determines
//! the inbound size independently of our write/notification MTU. Channels
//! can interleave without changing each other's reassembly state.
//!
//! # Penjadwal dan tekanan balik
//!
//! Urutan kirim per pesan: antrean kendali (CREDIT/OPEN) -> kanal 0 -> kanal data
//! bergiliran. Tiap kanal punya kredit byte: pengirim hanya menerima `try_write`
//! sebanyak kredit yang tersisa; penerima memberi kredit saat aplikasi MEMBACA.
//! Awal kredit = jendela (`CONTROL_WINDOW` untuk kanal 0, `LinkOpts::data_window`
//! untuk kanal data; kedua ujung wajib memakai nilai yang sama). Karena penerima
//! selalu menguras pipa ke penyangga per kanal yang dibatasi jendela, kanal data
//! yang tidak dibaca tidak pernah menahan kanal 0. Antrean keluar kanal 0 dibatasi
//! `CONTROL_OUT_LIMIT` (satu record TLS).
//!
//! After both control Hellos advertise BLE_CREDIT_PACING, each sender
//! also bounds outstanding stream bytes per channel. The original windows
//! still validate incoming frames and account for bytes sent before Hello.
//! The peer returns credit more frequently so even a deep OS queue cannot
//! absorb the whole window ahead of a lease response.
//!
//! # Pemompaan
//!
//! Tanpa thread: antrean keluar baru dikirim ke pipa dan pesan masuk baru dibaca
//! saat ada `try_read`/`try_write`/`open_data`/`accept_data`/`shutdown`/`close`
//! pada salah satu kanal. Pemilik kanal (mux engine atau thread `BlockingDuplex`)
//! wajib tetap memolling kanalnya (lewat waker) selama ada data yang menunggu
//! terkirim; waker pipa membangunkan semua kanal untuk keperluan ini.
//!
//! # Penutupan dan galat
//!
//! `shutdown()` kanal mengirim CLOSE; `try_read` lawan: sisa byte lalu `Ok(0)`,
//! `try_write`: `BrokenPipe`. Kanal data bebas dipakai ulang setelah kedua arah
//! tutup dan CLOSE lokal terkirim. Pegangan kanal yang di-drop = `shutdown`.
//! Pipa putus/galat, pesan rusak (jenis/kanal tak dikenal, fragmen rusak, kredit
//! tak sah, data melebihi jendela), OPEN dari ControlServer, OPEN pada kanal yang
//! sedang dipakai, atau `close()` mematikan SEMUA kanal: `try_read`/`try_write`/
//! `open_data`/`accept_data` memberi `ConnectionReset`, `is_closed()` true, dan
//! semua waker (kanal + accept) dibangunkan.
//!
//! # Waker
//!
//! Waker kanal dipanggil saat data masuk, kanal ditutup lawan, kredit/ruang tulis
//! tersedia setelah `WouldBlock` tulis, dan saat link mati; waker pipa membangunkan
//! semua kanal. Waker accept dipanggil saat kanal data masuk (server), saat slot
//! kanal data bebas (client), dan saat link mati. Waker TIDAK pernah dipanggil
//! sambil memegang mutex internal; waker pipa yang dipanggil sinkron di dalam
//! `try_send`/`try_recv` ditunda sampai mutex dilepas.

use crate::ble_fragments::{fragment, Reassembler};
use crate::ports::{DuplexIo, MessagePipe};
use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

pub const CONTROL_CHANNEL: u8 = 0;
pub const DATA_CHANNELS: [u8; 2] = [1, 2];
/// Minimum MTU pipa yang diterima (payload GATT ATT_MTU-3 terkecil = 20).
pub const MIN_MTU: usize = 20;

/// Satu record TLS maksimum (16 KiB + kepala/MAC/padding); batas antrean keluar kanal 0.
pub const CONTROL_OUT_LIMIT: usize = 16 * 1024 + 512;
/// Jendela kredit kanal 0 (dua record).
pub const CONTROL_WINDOW: usize = 2 * CONTROL_OUT_LIMIT;
/// Jendela kredit kanal data bawaan.
pub const DEFAULT_DATA_WINDOW: usize = 32 * 1024;
const MAX_DATA_WINDOW: usize = 1024 * 1024;
/// Potongan terbesar per `try_write` kanal data.
const DATA_CHUNK: usize = 4096;
// Allow a burst of batched input or one sealed 384-byte clipboard Part.
// A file can keep two 480-byte payloads in flight on a 512-byte GATT link.
// A stalled file reader must never consume the control channel's budget.
const PACED_CONTROL: usize = 1024;
const PACED_DATA: usize = 960;
const CONTROL_GRANT: usize = 64;
const DATA_GRANT: usize = PACED_DATA / 2;
/// Kepala per pesan pipa: 1 byte jenis/kanal + 8 byte kepala `ble_fragments`.
const WIRE_OVERHEAD: usize = 9;
/// Jatah pesan kendali tak berkredit (CREDIT/OPEN/CLOSE) dalam `max_inbound_wire_bytes`.
const CTL_ALLOWANCE_MSGS: usize = 64;
/// Pesan kendali terbesar di kawat: CREDIT = 1 byte kepala + u32.
const CTL_MSG_BYTES: usize = 5;

/// Batas atas byte KAWAT (jumlah panjang pesan pipa) yang boleh dikirim lawan JUJUR sebelum
/// penerima memompa (mengosongkan antrean masuk pipa). Adaptor nyata wajib membatasi antrean
/// masuknya dengan nilai ini (bukan jumlah pesan): lewat batas = lawan melanggar kredit.
///
/// Bukti batas:
/// - DATA: dikirim hanya sebanyak `send_credit` <= jendela kanal (kanal 0 `CONTROL_WINDOW`,
///   kanal data `data_window`); kredit baru hanya datang dari penerima yang membaca, jadi selama
///   penerima tidak memompa total DATA <= jumlah jendela. Tiap `try_write` menjadi satu pesan
///   aplikasi berkepala `WIRE_OVERHEAD` per fragmen; kasus terburuk tulis 1 byte = 1 + 9 byte
///   kawat, jadi pengali terburuk `WIRE_OVERHEAD + 1` per byte aliran, TIDAK bergantung pada MTU
///   (pesan yang lebih besar memakai kepala lebih sedikit per byte).
/// - CREDIT: allow a quarter-window grant or a paced grant, whichever is
///   smaller. Account for a full legacy window crossing the Hello boundary.
///   Each channel may also have one partial grant from an earlier read.
/// - OPEN: <= 2 (hanya kanal data bebas). CLOSE: sekali per inkarnasi kanal; inkarnasi baru
///   butuh CLOSE lawan yang sudah diproses. Seluruh pesan kendali ini dijatah
///   `CTL_ALLOWANCE_MSGS` x `CTL_MSG_BYTES` in addition to the paced grants.
///
/// `_mtu` hanya menjaga bentuk antarmuka: batas terburuk sama untuk semua MTU >= `MIN_MTU`.
pub fn max_inbound_wire_bytes_with(_mtu: usize, data_window: usize) -> usize {
    let stream = CONTROL_WINDOW + 2 * data_window.min(MAX_DATA_WINDOW);
    stream * (WIRE_OVERHEAD + 1)
        + (CTL_ALLOWANCE_MSGS
            + CONTROL_WINDOW.div_ceil(CONTROL_GRANT)
            + 2 * data_window.min(MAX_DATA_WINDOW).div_ceil(DATA_GRANT))
            * CTL_MSG_BYTES
}

/// `max_inbound_wire_bytes_with` untuk jendela data bawaan (`LinkOpts::default()`).
pub fn max_inbound_wire_bytes(mtu: usize) -> usize {
    max_inbound_wire_bytes_with(mtu, DEFAULT_DATA_WINDOW)
}

const K_DATA: u8 = 0;
const K_CREDIT: u8 = 1;
const K_OPEN: u8 = 2;
const K_CLOSE: u8 = 3;

const WAKE_ACCEPT: u8 = 1 << 3;
const WAKE_ALL: u8 = 0b1111;

/// Peran TLS di kanal 0, BUKAN peran radio. Pihak yang memanggil
/// `BleTransport::connect` = `ControlClient`; pihak yang menerima pipa dari `advertise` = `ControlServer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkRole {
    ControlClient,
    ControlServer,
}

#[derive(Clone, Debug)]
pub struct LinkOpts {
    /// Jendela kredit tiap kanal data (byte). WAJIB sama di kedua ujung.
    pub data_window: usize,
}

impl Default for LinkOpts {
    fn default() -> Self {
        Self {
            data_window: DEFAULT_DATA_WINDOW,
        }
    }
}

type Waker = Arc<dyn Fn() + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn reset() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, "ble link closed")
}

fn bad(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

struct Item {
    msg: Vec<u8>,
    /// Byte aliran yang dibebaskan dari `out_pending` saat pesan ini terkirim.
    acct: usize,
    close: bool,
}

struct Chan {
    open: bool,
    gen: u64,
    /// Pegangan sudah diambil (client: saat open; server: saat accept).
    taken: bool,
    rx: VecDeque<u8>,
    reasm: Option<Reassembler>,
    send_credit: usize,
    grant_pending: usize,
    local_shut: bool,
    close_sent: bool,
    remote_closed: bool,
    write_blocked: bool,
    q: VecDeque<Item>,
    out_pending: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CreditPacing {
    Legacy,
    // A dialer may have read our Hello before its own Hello is sent.
    // Be ready to return credit before advertising the capability.
    #[cfg(any(feature = "net", test))]
    AwaitingHello,
    Negotiated,
}

struct Inner {
    pipe: Option<Box<dyn MessagePipe>>,
    /// Pipa yang dijatuhkan `fail`; dibuang `op` SETELAH mutex dilepas.
    graveyard: Option<Box<dyn MessagePipe>>,
    role: LinkRole,
    data_window: usize,
    pacing: CreditPacing,
    chans: [Chan; 3],
    ctl: VecDeque<Vec<u8>>,
    rr: usize,
    dead: bool,
    control_taken: bool,
    wake: u8,
}

struct Shared {
    inner: Mutex<Inner>,
    /// Terpisah dari `inner` agar waker pipa yang sinkron tidak mengunci `inner`.
    wakers: Mutex<[Option<Waker>; 4]>,
    deferred: AtomicBool,
}

thread_local! {
    /// Alamat `Shared` yang sedang memanggil pipanya di thread ini (0 = tidak ada).
    static IN_PIPE: Cell<usize> = const { Cell::new(0) };
}

struct PipeGuard(usize);
impl Drop for PipeGuard {
    fn drop(&mut self) {
        IN_PIPE.with(|c| c.set(self.0));
    }
}

fn bit(ch: usize) -> u8 {
    1 << ch
}

impl Inner {
    fn window(&self, ch: usize) -> usize {
        if ch == 0 {
            CONTROL_WINDOW
        } else {
            self.data_window
        }
    }

    fn send_room(&self, ch: usize, requested: usize) -> usize {
        let credit = self.chans[ch].send_credit;
        if self.pacing != CreditPacing::Negotiated {
            return credit;
        }
        let window = self.window(ch);
        let outstanding = window - credit;
        let limit = window.min(if ch == 0 { PACED_CONTROL } else { PACED_DATA });
        // Handshake bytes already in flight can exceed the new limit.
        let room = limit.saturating_sub(outstanding);
        // Avoid splitting every TLS record into tiny GATT writes. Wait only
        // if the outstanding bytes alone suffice to trigger another grant.
        if room < requested && outstanding >= self.grant_threshold(ch) {
            return 0;
        }
        room
    }

    fn grant_threshold(&self, ch: usize) -> usize {
        let mut threshold = (self.window(ch) / 4).max(1);
        if self.pacing != CreditPacing::Legacy {
            threshold = threshold.min(if ch == 0 { CONTROL_GRANT } else { DATA_GRANT });
        }
        threshold
    }

    fn grant_read_credit(&mut self, ch: usize) {
        let threshold = self.grant_threshold(ch);
        let c = &mut self.chans[ch];
        if c.open && !c.remote_closed && !c.local_shut && c.grant_pending >= threshold {
            let mut msg = vec![Self::header(K_CREDIT, ch)];
            msg.extend_from_slice(&(c.grant_pending as u32).to_be_bytes());
            c.grant_pending = 0;
            self.ctl.push_back(msg);
        }
    }

    fn fail(&mut self) {
        self.dead = true;
        self.graveyard = self.pipe.take();
        self.ctl.clear();
        for c in self.chans.iter_mut() {
            c.q.clear();
            c.rx.clear();
            c.out_pending = 0;
        }
        self.wake = WAKE_ALL;
    }

    fn open_chan(&mut self, ch: usize, taken: bool) {
        let window = self.window(ch);
        let c = &mut self.chans[ch];
        c.open = true;
        c.gen += 1;
        c.taken = taken;
        c.rx.clear();
        c.reasm = None;
        c.send_credit = window;
        c.grant_pending = 0;
        c.local_shut = false;
        c.close_sent = false;
        c.remote_closed = false;
        c.write_blocked = false;
        c.q.clear();
        c.out_pending = 0;
    }

    fn maybe_free(&mut self, ch: usize) {
        let c = &mut self.chans[ch];
        if ch != 0 && c.open && c.local_shut && c.close_sent && c.remote_closed {
            c.open = false;
            c.rx.clear();
            self.wake |= WAKE_ACCEPT;
        }
    }

    fn on_msg(&mut self, m: &[u8]) -> io::Result<()> {
        let (&b, rest) = m.split_first().ok_or_else(|| bad("empty ble message"))?;
        let kind = b >> 4;
        let ch = (b & 0xf) as usize;
        if ch > 2 {
            return Err(bad("unknown ble channel"));
        }
        match kind {
            K_DATA => {
                let window = self.window(ch);
                let c = &mut self.chans[ch];
                if !c.open || c.remote_closed {
                    return Err(bad("data on closed channel"));
                }
                // Fragmen pertama (urutan 0) membawa `total`: tolak bila sudah pasti melebihi
                // sisa jendela, sebelum `Reassembler` mengumpulkan byte.
                if let Some((seq, total)) = rest.get(..8).map(|h| {
                    (
                        u32::from_be_bytes(h[..4].try_into().unwrap()),
                        u32::from_be_bytes(h[4..8].try_into().unwrap()) as usize,
                    )
                }) {
                    if seq == 0 && (total == 0 || total > window.saturating_sub(c.rx.len())) {
                        return Err(bad("message exceeds channel window"));
                    }
                }
                // BlueZ may learn the ATT MTU only on the first write, and
                // notification and write limits can differ. Infer the peer's
                // size once per message. The decoder still enforces sequence,
                // total and exact non-final lengths until the last fragment.
                if c.reasm.is_none() {
                    let limit = m.len().max(MIN_MTU) - WIRE_OVERHEAD;
                    c.reasm = Some(Reassembler::new(limit)?);
                }
                let decoder = c.reasm.as_mut().expect("initialized for this message");
                if let Some(msg) = decoder.push(rest)? {
                    c.reasm = None;
                    if c.rx.len() + msg.len() > window {
                        return Err(bad("channel window exceeded"));
                    }
                    c.rx.extend(msg);
                    self.wake |= bit(ch);
                }
            }
            K_CREDIT => {
                let window = self.window(ch);
                let c = &mut self.chans[ch];
                let amt: [u8; 4] = rest.try_into().map_err(|_| bad("bad credit length"))?;
                if !c.open {
                    return Err(bad("credit on closed channel"));
                }
                if amt == [0; 4] {
                    return Err(bad("empty credit"));
                }
                let total = c
                    .send_credit
                    .checked_add(u32::from_be_bytes(amt) as usize)
                    .filter(|t| *t <= window)
                    .ok_or_else(|| bad("credit overflow"))?;
                c.send_credit = total;
                if c.write_blocked {
                    self.wake |= bit(ch);
                }
            }
            K_OPEN => {
                if self.role != LinkRole::ControlServer || ch == 0 || !rest.is_empty() {
                    return Err(bad("illegal channel open"));
                }
                if self.chans[ch].open {
                    return Err(bad("channel already open"));
                }
                self.open_chan(ch, false);
                self.wake |= WAKE_ACCEPT;
            }
            K_CLOSE => {
                let c = &mut self.chans[ch];
                if !rest.is_empty() || !c.open || c.remote_closed || c.reasm.is_some() {
                    return Err(bad("illegal channel close"));
                }
                c.remote_closed = true;
                self.wake |= bit(ch);
                self.maybe_free(ch);
            }
            _ => return Err(bad("unknown ble message kind")),
        }
        Ok(())
    }

    fn pump_rx(&mut self) {
        while !self.dead {
            let r = match self.pipe.as_mut() {
                Some(p) => p.try_recv(),
                None => return,
            };
            match r {
                Ok(Some(m)) => {
                    if self.on_msg(&m).is_err() {
                        self.fail();
                    }
                }
                Ok(None) => return,
                Err(_) => self.fail(),
            }
        }
    }

    fn flush(&mut self) {
        while !self.dead {
            // Pilih sumber: kendali > kanal 0 > data bergiliran.
            enum Src {
                Ctl,
                Chan(usize),
            }
            let src = if !self.ctl.is_empty() {
                Src::Ctl
            } else if !self.chans[0].q.is_empty() {
                Src::Chan(0)
            } else {
                match (0..2)
                    .map(|i| 1 + (self.rr + i) % 2)
                    .find(|&ch| !self.chans[ch].q.is_empty())
                {
                    Some(ch) => Src::Chan(ch),
                    None => return,
                }
            };
            let (msg, item) = match src {
                Src::Ctl => (self.ctl.pop_front().unwrap(), None),
                Src::Chan(ch) => {
                    let Item { msg, acct, close } = self.chans[ch].q.pop_front().unwrap();
                    (msg, Some((ch, acct, close)))
                }
            };
            let Some(pipe) = self.pipe.as_mut() else {
                return;
            };
            match pipe.try_send(&msg) {
                Ok(()) => {
                    if let Some((ch, acct, close)) = item {
                        let c = &mut self.chans[ch];
                        c.out_pending -= acct;
                        if acct > 0 && c.write_blocked {
                            self.wake |= bit(ch);
                        }
                        if close {
                            c.close_sent = true;
                            self.maybe_free(ch);
                        }
                        if ch != 0 {
                            self.rr = ch % 2; // berikutnya: kanal data lain
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    match item {
                        None => self.ctl.push_front(msg),
                        Some((ch, acct, close)) => {
                            self.chans[ch].q.push_front(Item { msg, acct, close })
                        }
                    }
                    return;
                }
                Err(_) => self.fail(),
            }
        }
    }

    fn header(kind: u8, ch: usize) -> u8 {
        (kind << 4) | ch as u8
    }

    fn enqueue_stream(&mut self, ch: usize, data: &[u8]) -> io::Result<()> {
        let mtu = self.pipe.as_ref().ok_or_else(reset)?.mtu();
        if mtu < MIN_MTU {
            return Err(bad("ble pipe mtu below minimum"));
        }
        let limit = (mtu - WIRE_OVERHEAD).min(u16::MAX as usize);
        let n = data.len().div_ceil(limit).max(1);
        let c = &mut self.chans[ch];
        for (i, f) in fragment(data, limit)?.enumerate() {
            let mut msg = Vec::with_capacity(1 + f.len());
            msg.push(Self::header(K_DATA, ch));
            msg.extend_from_slice(&f);
            let acct = if i + 1 == n { data.len() } else { 0 };
            c.q.push_back(Item {
                msg,
                acct,
                close: false,
            });
        }
        c.out_pending += data.len();
        Ok(())
    }

    fn do_shutdown(&mut self, ch: usize, gen: u64) {
        let c = &mut self.chans[ch];
        if self.dead || !c.open || c.gen != gen || c.local_shut {
            return;
        }
        c.local_shut = true;
        c.q.push_back(Item {
            msg: vec![Self::header(K_CLOSE, ch)],
            acct: 0,
            close: true,
        });
    }
}

impl Shared {
    fn addr(&self) -> usize {
        self as *const Shared as usize
    }

    /// Jalankan `f` di bawah mutex dengan pompa masuk/keluar di sekitarnya, lalu
    /// bangunkan waker SETELAH mutex dilepas.
    fn op<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let (r, mask, grave) = {
            let mut g = lock(&self.inner);
            let _guard = PipeGuard(IN_PIPE.with(|c| c.replace(self.addr())));
            g.pump_rx();
            let r = f(&mut g);
            g.flush();
            let mut mask = std::mem::take(&mut g.wake);
            if self.deferred.swap(false, Ordering::AcqRel) {
                mask = WAKE_ALL;
            }
            (r, mask, g.graveyard.take())
        };
        drop(grave);
        self.fire(mask);
        r
    }

    fn fire(&self, mask: u8) {
        if mask == 0 {
            return;
        }
        let list: Vec<Waker> = {
            let w = lock(&self.wakers);
            (0..4)
                .filter(|i| mask & (1 << i) != 0)
                .filter_map(|i| w[i].clone())
                .collect()
        };
        for w in list {
            w();
        }
    }

    fn set_waker(&self, slot: usize, gen: Option<u64>, wake: Waker) {
        let g = lock(&self.inner);
        if gen.is_some_and(|gn| g.chans[slot].gen != gn) {
            return;
        }
        lock(&self.wakers)[slot] = Some(wake);
        drop(g);
    }
}

/// Pegangan bersama (Clone + Send + Sync). Semua kanal mati bila pipa putus/galat atau `close()`.
#[derive(Clone)]
pub struct BleLink {
    shared: Arc<Shared>,
}

impl BleLink {
    /// Reject an initial MTU below `MIN_MTU`. Each new write samples the
    /// current outbound limit, which can change after subscription.
    pub fn new(
        mut pipe: Box<dyn MessagePipe>,
        role: LinkRole,
        opts: LinkOpts,
    ) -> io::Result<BleLink> {
        let mtu = pipe.mtu();
        if mtu < MIN_MTU {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ble pipe mtu below minimum",
            ));
        }
        if !(1..=MAX_DATA_WINDOW).contains(&opts.data_window) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "data_window must be between 1 byte and 1 MiB",
            ));
        }
        let mk = || Chan {
            open: false,
            gen: 0,
            taken: false,
            rx: VecDeque::new(),
            reasm: None,
            send_credit: 0,
            grant_pending: 0,
            local_shut: false,
            close_sent: false,
            remote_closed: false,
            write_blocked: false,
            q: VecDeque::new(),
            out_pending: 0,
        };
        let mut inner = Inner {
            pipe: None,
            graveyard: None,
            role,
            data_window: opts.data_window,
            pacing: CreditPacing::Legacy,
            chans: [mk(), mk(), mk()],
            ctl: VecDeque::new(),
            rr: 0,
            dead: false,
            control_taken: false,
            wake: 0,
        };
        inner.open_chan(0, false);
        let shared = Arc::new(Shared {
            inner: Mutex::new(inner),
            wakers: Mutex::new([None, None, None, None]),
            deferred: AtomicBool::new(false),
        });
        let weak: Weak<Shared> = Arc::downgrade(&shared);
        pipe.set_waker(Arc::new(move || {
            let Some(s) = weak.upgrade() else { return };
            if IN_PIPE.with(|c| c.get()) == s.addr() {
                // Dipanggil sinkron dari pipa saat kita memegang mutex: tunda.
                s.deferred.store(true, Ordering::Release);
            } else {
                s.fire(WAKE_ALL);
            }
        }));
        lock(&shared.inner).pipe = Some(pipe);
        Ok(BleLink { shared })
    }

    /// Recheck bytes already read, including the TLS handshake. Otherwise
    /// a paced writer can wait for credit below the old grant threshold.
    #[cfg(any(feature = "net", test))]
    pub(crate) fn set_credit_pacing(&self, pacing: CreditPacing) {
        self.shared.op(|i| {
            i.pacing = pacing;
            for ch in 0..i.chans.len() {
                i.grant_read_credit(ch);
            }
        });
    }

    /// Kanal 0 sebagai DuplexIo; hanya sekali (kedua kali -> AlreadyExists).
    pub fn control(&self) -> io::Result<Box<dyn DuplexIo>> {
        let mut g = lock(&self.shared.inner);
        if g.control_taken {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "control channel already taken",
            ));
        }
        g.control_taken = true;
        g.chans[0].taken = true;
        let gen = g.chans[0].gen;
        drop(g);
        Ok(self.handle(0, gen))
    }

    fn handle(&self, ch: usize, gen: u64) -> Box<dyn DuplexIo> {
        Box::new(ChanIo {
            shared: self.shared.clone(),
            ch,
            gen,
        })
    }

    /// Hanya ControlClient (lainnya -> PermissionDenied). Ambil kanal data bebas 1..=2; habis -> WouldBlock.
    pub fn open_data(&self) -> io::Result<Box<dyn DuplexIo>> {
        let r = self.shared.op(|i| {
            if i.role != LinkRole::ControlClient {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "only ControlClient opens data channels",
                ));
            }
            if i.dead {
                return Err(reset());
            }
            let ch = DATA_CHANNELS
                .iter()
                .map(|&c| c as usize)
                .find(|&c| !i.chans[c].open)
                .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "no free data channel"))?;
            i.open_chan(ch, true);
            i.ctl.push_back(vec![Inner::header(K_OPEN, ch)]);
            Ok((ch, i.chans[ch].gen))
        })?;
        Ok(self.handle(r.0, r.1))
    }

    /// Hanya ControlServer (lainnya -> PermissionDenied). Kanal data yang dibuka lawan; Ok(None) bila belum ada.
    pub fn accept_data(&self) -> io::Result<Option<Box<dyn DuplexIo>>> {
        let r = self.shared.op(|i| {
            if i.role != LinkRole::ControlServer {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "only ControlServer accepts data channels",
                ));
            }
            if i.dead {
                return Err(reset());
            }
            Ok(DATA_CHANNELS
                .iter()
                .map(|&c| c as usize)
                .find(|&c| i.chans[c].open && !i.chans[c].taken)
                .map(|c| {
                    i.chans[c].taken = true;
                    (c, i.chans[c].gen)
                }))
        })?;
        Ok(r.map(|(c, g)| self.handle(c, g)))
    }

    /// Dipanggil saat ada kanal data masuk baru (sisi ControlServer), saat slot
    /// kanal data bebas (sisi ControlClient), atau link mati.
    pub fn set_accept_waker(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        lock(&self.shared.wakers)[3] = Some(wake);
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.shared.inner).dead
    }

    /// Mematikan semua kanal dan menjatuhkan pipa (lawan melihat pipa putus).
    pub fn close(&self) {
        self.shared.op(|i| i.fail());
    }
}

/// Satu kanal sebagai `DuplexIo`. Di-drop = `shutdown`.
struct ChanIo {
    shared: Arc<Shared>,
    ch: usize,
    gen: u64,
}

impl ChanIo {
    /// `Some(())` bila kanal ini masih inkarnasi yang sama dan terbuka.
    fn live(&self, i: &Inner) -> io::Result<bool> {
        if i.dead {
            return Err(reset());
        }
        let c = &i.chans[self.ch];
        Ok(c.open && c.gen == self.gen)
    }
}

impl DuplexIo for ChanIo {
    fn can_start_record(&mut self) -> bool {
        self.shared.op(|i| {
            if self.ch != 0 || i.pacing != CreditPacing::Negotiated {
                return true;
            }
            let c = &mut i.chans[0];
            // Keep unsent input in the mux so it batches while the radio
            // drains. Below one grant, a credit might never arrive.
            if !i.dead
                && !c.remote_closed
                && !c.local_shut
                && CONTROL_WINDOW - c.send_credit >= CONTROL_GRANT
            {
                c.write_blocked = true;
                return false;
            }
            true
        })
    }

    fn try_read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let ch = self.ch;
        self.shared.op(|i| {
            if !self.live(i)? {
                return Ok(0);
            }
            let c = &mut i.chans[ch];
            if c.local_shut {
                return Ok(0);
            }
            if buf.is_empty() {
                return Ok(0);
            }
            if c.rx.is_empty() {
                return if c.remote_closed {
                    Ok(0)
                } else {
                    Err(io::Error::new(io::ErrorKind::WouldBlock, "no data"))
                };
            }
            let n = buf.len().min(c.rx.len());
            for (d, s) in buf.iter_mut().zip(c.rx.drain(..n)) {
                *d = s;
            }
            c.grant_pending += n;
            i.grant_read_credit(ch);
            Ok(n)
        })
    }

    fn try_write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let ch = self.ch;
        self.shared.op(|i| {
            if !self.live(i)? || i.chans[ch].local_shut || i.chans[ch].remote_closed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "channel closed"));
            }
            if buf.is_empty() {
                return Ok(0);
            }
            let c = &i.chans[ch];
            let room = if ch == 0 {
                // Return backpressure to the mux after one pending write.
                // Otherwise seconds of small clipboard records can be sealed
                // ahead of the next lease challenge on a slow radio.
                if c.out_pending == 0 {
                    CONTROL_OUT_LIMIT
                } else {
                    0
                }
            } else {
                DATA_CHUNK
            };
            let requested = buf.len().min(room);
            let n = requested.min(i.send_room(ch, requested));
            if n == 0 {
                i.chans[ch].write_blocked = true;
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "channel full"));
            }
            i.enqueue_stream(ch, &buf[..n])?;
            let c = &mut i.chans[ch];
            c.send_credit -= n;
            c.write_blocked = false;
            Ok(n)
        })
    }

    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.shared.set_waker(self.ch, Some(self.gen), wake);
    }

    fn shutdown(&mut self) {
        let (ch, gen) = (self.ch, self.gen);
        self.shared.op(|i| i.do_shutdown(ch, gen));
    }
}

impl Drop for ChanIo {
    fn drop(&mut self) {
        self.shutdown();
        // lepas waker agar tidak ada siklus kepemilikan; hanya bila masih inkarnasi ini
        // (urutan kunci: inner lalu wakers, sama dengan `set_waker`)
        let g = lock(&self.shared.inner);
        if g.chans[self.ch].gen == self.gen {
            lock(&self.shared.wakers)[self.ch] = None;
        }
        drop(g);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::ble::{pipe_pair, MemPipe, PipeHandle, PipeOpts};
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    const SEED: u64 = 0xB1E;

    fn opts(mtu: usize) -> PipeOpts {
        PipeOpts {
            mtu,
            seed: SEED,
            ..PipeOpts::default()
        }
    }

    fn links(o: PipeOpts, lo: LinkOpts) -> (BleLink, BleLink, PipeHandle) {
        let (a, b, h) = pipe_pair(o);
        (
            BleLink::new(Box::new(a), LinkRole::ControlClient, lo.clone()).unwrap(),
            BleLink::new(Box::new(b), LinkRole::ControlServer, lo).unwrap(),
            h,
        )
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| (i.wrapping_mul(31) ^ (i >> 8)) as u8)
            .collect()
    }

    /// Pompa dua sisi sampai `total` byte dari `tx` terbaca di `rx`.
    fn transfer(tx: &mut dyn DuplexIo, rx: &mut dyn DuplexIo, msg: &[u8]) -> Vec<u8> {
        let mut sent = 0;
        let mut got = Vec::new();
        let mut buf = vec![0u8; 3000];
        let deadline = Instant::now() + Duration::from_secs(15);
        while got.len() < msg.len() {
            assert!(
                Instant::now() < deadline,
                "transfer stuck {sent}/{}",
                got.len()
            );
            let mut progress = false;
            if sent < msg.len() {
                match tx.try_write(&msg[sent..]) {
                    Ok(n) => {
                        sent += n;
                        progress = true;
                    }
                    Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
                }
            }
            match rx.try_read(&mut buf) {
                Ok(n) => {
                    got.extend_from_slice(&buf[..n]);
                    progress = true;
                }
                Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
            }
            // pompa sisi pengirim juga (kredit masuk, sisa antrean keluar)
            let _ = tx.try_read(&mut buf[..1]);
            if !progress {
                std::thread::yield_now();
            }
        }
        got
    }

    #[test]
    fn paced_channels_have_independent_limits_and_return_credit_on_read() {
        let (c, s, _h) = links(opts(512), LinkOpts::default());
        c.set_credit_pacing(CreditPacing::Negotiated);
        s.set_credit_pacing(CreditPacing::Negotiated);
        let mut tx = c.control().unwrap();
        let mut rx = s.control().unwrap();
        let mut files = [c.open_data().unwrap(), c.open_data().unwrap()];
        let bytes = data(4096);
        for file in &mut files {
            assert_eq!(file.try_write(&bytes).unwrap(), PACED_DATA);
        }
        assert_eq!(tx.try_write(&bytes).unwrap(), PACED_CONTROL);
        assert_eq!(
            tx.try_write(&bytes).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut buf = [0; PACED_CONTROL];
        let split = CONTROL_GRANT - 1;
        assert_eq!(rx.try_read(&mut buf[..split]).unwrap(), split);
        assert_eq!(
            tx.try_write(&bytes[..1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(rx.try_read(&mut buf[split..CONTROL_GRANT]).unwrap(), 1);
        assert_eq!(
            tx.try_write(&bytes[..CONTROL_GRANT]).unwrap(),
            CONTROL_GRANT
        );
        assert_eq!(
            rx.try_read(&mut buf[CONTROL_GRANT..]).unwrap(),
            PACED_CONTROL - CONTROL_GRANT
        );
        assert_eq!(buf, bytes[..PACED_CONTROL]);
        for file in &mut files {
            assert_eq!(
                file.try_write(&bytes[..1]).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn paced_mux_waits_before_sealing_but_never_strands_a_partial_grant() {
        let (c, s, _h) = links(opts(512), LinkOpts::default());
        c.set_credit_pacing(CreditPacing::Negotiated);
        s.set_credit_pacing(CreditPacing::Negotiated);
        let mut tx = c.control().unwrap();
        let mut rx = s.control().unwrap();
        let woke = Arc::new(AtomicUsize::new(0));
        let counter = woke.clone();
        tx.set_waker(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        let small = [1; CONTROL_GRANT - 1];
        assert_eq!(tx.try_write(&small).unwrap(), small.len());
        assert!(tx.can_start_record());
        assert_eq!(tx.try_write(&[2]).unwrap(), 1);
        assert!(!tx.can_start_record());
        let mut buf = [0; CONTROL_GRANT];
        let before = woke.load(Ordering::SeqCst);
        assert_eq!(rx.try_read(&mut buf).unwrap(), CONTROL_GRANT);
        assert!(woke.load(Ordering::SeqCst) > before);
        assert!(tx.can_start_record());
        assert_eq!(&buf[..small.len()], &small);
        assert_eq!(buf[small.len()], 2);
    }

    #[test]
    fn paced_dialer_can_finish_a_large_hello_while_the_server_waits_for_it() {
        let (c, s, _h) = links(opts(512), LinkOpts::default());
        let mut tx = c.control().unwrap();
        let mut rx = s.control().unwrap();
        // Previously consumed TLS bytes are still charged to the legacy window.
        let handshake = data(3 * 1024);
        assert_eq!(tx.try_write(&handshake).unwrap(), handshake.len());
        assert_eq!(rx.try_read(&mut [0; 3072]).unwrap(), handshake.len());
        s.set_credit_pacing(CreditPacing::AwaitingHello);
        c.set_credit_pacing(CreditPacing::AwaitingHello);
        c.set_credit_pacing(CreditPacing::Negotiated);
        let hello = data(4096);
        assert_eq!(transfer(&mut *tx, &mut *rx, &hello), hello);
        s.set_credit_pacing(CreditPacing::Negotiated);
        assert_eq!(transfer(&mut *rx, &mut *tx, &hello), hello);
    }

    #[test]
    fn paced_fallback_keeps_the_original_window_for_a_legacy_peer() {
        let (c, s, _h) = links(opts(512), LinkOpts::default());
        let mut tx = c.control().unwrap();
        let mut rx = s.control().unwrap();
        c.set_credit_pacing(CreditPacing::AwaitingHello);
        c.set_credit_pacing(CreditPacing::Legacy);
        let bytes = data(4096);
        assert_eq!(tx.try_write(&bytes).unwrap(), bytes.len());
        assert_eq!(rx.try_read(&mut [0; 4096]).unwrap(), bytes.len());
        let large = data(2 * CONTROL_WINDOW);
        assert_eq!(transfer(&mut *tx, &mut *rx, &large), large);
        assert_eq!(transfer(&mut *rx, &mut *tx, &large), large);
    }

    #[test]
    fn large_message_all_mtus_both_channel_kinds() {
        let msg = data(256 * 1024 + 7);
        for mtu in [20, 23, 185, 244] {
            let (c, s, _h) = links(opts(mtu), LinkOpts::default());
            let mut c0 = c.control().unwrap();
            let mut s0 = s.control().unwrap();
            assert_eq!(
                transfer(&mut *c0, &mut *s0, &msg),
                msg,
                "ctl c->s mtu {mtu}"
            );
            assert_eq!(
                transfer(&mut *s0, &mut *c0, &msg),
                msg,
                "ctl s->c mtu {mtu}"
            );
            let mut cd = c.open_data().unwrap();
            // server tak tahu kanal sampai OPEN terbaca; pompa lewat accept
            let mut sd = loop {
                if let Some(d) = s.accept_data().unwrap() {
                    break d;
                }
                std::thread::yield_now();
            };
            assert_eq!(
                transfer(&mut *cd, &mut *sd, &msg),
                msg,
                "data c->s mtu {mtu}"
            );
            assert_eq!(
                transfer(&mut *sd, &mut *cd, &msg),
                msg,
                "data s->c mtu {mtu}"
            );
        }
    }

    // A peripheral starts with the ATT default. The central can already
    // send larger writes before the first notification updates the sender.
    struct VariablePipe {
        inner: MemPipe,
        mtu: Arc<AtomicUsize>,
        longest: Arc<AtomicUsize>,
    }

    impl MessagePipe for VariablePipe {
        fn mtu(&self) -> usize {
            self.mtu.load(Ordering::SeqCst)
        }

        fn try_send(&mut self, msg: &[u8]) -> io::Result<()> {
            assert!(msg.len() <= self.mtu());
            self.longest.fetch_max(msg.len(), Ordering::SeqCst);
            self.inner.try_send(msg)
        }

        fn try_recv(&mut self) -> io::Result<Option<Vec<u8>>> {
            self.inner.try_recv()
        }

        fn set_waker(&mut self, wake: Waker) {
            self.inner.set_waker(wake);
        }
    }

    #[test]
    fn writes_and_notifications_can_have_different_sizes_and_change_between_messages() {
        let (a, b, _handle) = pipe_pair(opts(244));
        let mtu = Arc::new(AtomicUsize::new(20));
        let longest = Arc::new(AtomicUsize::new(0));
        let client =
            BleLink::new(Box::new(a), LinkRole::ControlClient, LinkOpts::default()).unwrap();
        let server = BleLink::new(
            Box::new(VariablePipe {
                inner: b,
                mtu: mtu.clone(),
                longest: longest.clone(),
            }),
            LinkRole::ControlServer,
            LinkOpts::default(),
        )
        .unwrap();
        let mut write = client.control().unwrap();
        let mut notify = server.control().unwrap();
        let msg = data(4095);
        assert_eq!(transfer(&mut *write, &mut *notify, &msg), msg);
        for max in [20, 244, 185, 20] {
            mtu.store(max, Ordering::SeqCst);
            longest.store(0, Ordering::SeqCst);
            assert_eq!(transfer(&mut *notify, &mut *write, &msg), msg);
            assert_eq!(longest.load(Ordering::SeqCst), max);
        }
        let mut send = client.open_data().unwrap();
        let mut receive = server.accept_data().unwrap().unwrap();
        assert_eq!(transfer(&mut *send, &mut *receive, &msg), msg);
        assert_eq!(transfer(&mut *receive, &mut *send, &msg), msg);
    }

    #[test]
    fn first_fragment_does_not_allow_mid_message_resize_or_sequence_reset() {
        for restart in [false, true] {
            let (link, mut radio) = raw_peer(LinkRole::ControlServer);
            let mut channel = link.control().unwrap();
            let msg = data(200);
            let mut fragments = fragment(&msg, MIN_MTU - WIRE_OVERHEAD).unwrap();
            let first = fragments.next().unwrap();
            let mut second = if restart {
                first.clone()
            } else {
                fragments.next().unwrap()
            };
            if !restart {
                second.pop();
            }
            for body in [first, second] {
                let mut packet = vec![CONTROL_CHANNEL];
                packet.extend(body);
                radio.try_send(&packet).unwrap();
            }
            assert_eq!(
                channel.try_read(&mut [0; 128]).unwrap_err().kind(),
                io::ErrorKind::ConnectionReset
            );
            assert!(link.is_closed());
        }
    }

    #[test]
    fn mtu_below_min_rejected() {
        struct Tiny;
        impl MessagePipe for Tiny {
            fn mtu(&self) -> usize {
                MIN_MTU - 1
            }
            fn try_send(&mut self, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn try_recv(&mut self) -> io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn set_waker(&mut self, _: Arc<dyn Fn() + Send + Sync>) {}
        }
        let e = BleLink::new(Box::new(Tiny), LinkRole::ControlClient, LinkOpts::default())
            .err()
            .unwrap();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn roles_and_channel_limits_and_reuse() {
        let (c, s, _h) = links(opts(185), LinkOpts::default());
        assert_eq!(
            s.open_data().err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            c.accept_data().err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(c.control().is_ok());
        assert_eq!(
            c.control().err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );

        let mut d1 = c.open_data().unwrap();
        let mut d2 = c.open_data().unwrap();
        assert_eq!(
            c.open_data().err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut s1 = s.accept_data().unwrap().unwrap();
        let mut s2 = s.accept_data().unwrap().unwrap();
        assert!(s.accept_data().unwrap().is_none());

        // tutup dua arah kanal pertama -> bisa dipakai ulang
        d1.shutdown();
        s1.shutdown();
        let mut b = [0u8; 4];
        assert_eq!(d1.try_read(&mut b).unwrap(), 0);
        assert_eq!(
            d1.try_write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        // pompa sampai slot bebas
        let mut again = None;
        for _ in 0..1000 {
            let _ = s2.try_read(&mut b);
            let _ = d2.try_read(&mut b);
            match c.open_data() {
                Ok(d) => {
                    again = Some(d);
                    break;
                }
                Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
            }
            let _ = s.accept_data();
        }
        let mut again = again.expect("slot reused");
        let mut s_again = loop {
            if let Some(d) = s.accept_data().unwrap() {
                break d;
            }
        };
        assert_eq!(transfer(&mut *again, &mut *s_again, b"baru"), b"baru");
        // pegangan basi tidak mengganggu inkarnasi baru
        d1.shutdown();
        assert_eq!(transfer(&mut *s_again, &mut *again, b"ok"), b"ok");
    }

    #[test]
    fn shutdown_gives_eof_after_remaining_bytes() {
        let (c, s, _h) = links(opts(244), LinkOpts::default());
        let mut c0 = c.control().unwrap();
        let mut s0 = s.control().unwrap();
        assert_eq!(c0.try_write(b"selamat").unwrap(), 7);
        c0.shutdown();
        let mut buf = [0u8; 16];
        let mut got = Vec::new();
        for _ in 0..100 {
            match s0.try_read(&mut buf) {
                Ok(0) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        assert_eq!(got, b"selamat");
        assert_eq!(
            s0.try_write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn control_priority_over_flooded_data() {
        // laju terbatas -> antrean keluar menumpuk; pesan kecil kanal 0 harus menyalip.
        let o = PipeOpts {
            rate_bytes_per_sec: Some(400_000),
            ..opts(185)
        };
        let lo = LinkOpts {
            data_window: 64 * 1024,
        };
        let (c, s, _h) = links(o, lo);
        let mut c0 = c.control().unwrap();
        let mut s0 = s.control().unwrap();
        let mut cd = c.open_data().unwrap();
        let mut sd = loop {
            if let Some(d) = s.accept_data().unwrap() {
                break d;
            }
        };
        let flood = data(60 * 1024);
        let mut sent = 0;
        while sent < flood.len() {
            match cd.try_write(&flood[sent..]) {
                Ok(n) => sent += n,
                Err(_) => break,
            }
        }
        assert!(sent >= 32 * 1024, "flood queued {sent}");
        assert_eq!(c0.try_write(b"PING").unwrap(), 4);
        // baca sisi server: kanal 0 harus tiba sementara data belum habis
        let mut data_got = 0;
        let mut buf = vec![0u8; 4096];
        let mut ping = None;
        let deadline = Instant::now() + Duration::from_secs(15);
        while ping.is_none() {
            assert!(Instant::now() < deadline);
            if let Ok(n) = sd.try_read(&mut buf) {
                data_got += n;
            }
            let _ = c0.try_read(&mut buf[..1]); // pompa sisi pengirim
            let mut b = [0u8; 8];
            if let Ok(n) = s0.try_read(&mut b) {
                assert_eq!(&b[..n], b"PING");
                ping = Some(data_got);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            ping.unwrap() < sent / 2,
            "ping arrived after {} of {sent} data bytes",
            ping.unwrap()
        );
    }

    #[test]
    fn a_blocked_control_write_cannot_absorb_more_clipboard_parts() {
        let (client, server, _h) = links(
            PipeOpts {
                depth: 1,
                ..opts(20)
            },
            LinkOpts::default(),
        );
        let mut tx = client.control().unwrap();
        let mut rx = server.control().unwrap();
        let part = [7u8; 512];
        assert_eq!(tx.try_write(&part).unwrap(), part.len());
        assert_eq!(
            tx.try_write(&part).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut buf = [0; 512];
        for _ in 0..part.len() {
            let _ = tx.try_read(&mut [0; 1]);
            match rx.try_read(&mut buf) {
                Ok(n) => {
                    assert_eq!(n, part.len());
                    break;
                }
                Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
            }
        }
        assert_eq!(buf, part);
        assert_eq!(transfer(&mut *tx, &mut *rx, b"next"), b"next");
    }

    #[test]
    fn control_out_buffer_is_one_record() {
        let (c, _s, _h) = links(opts(20), LinkOpts::default());
        let mut c0 = c.control().unwrap();
        let big = vec![7u8; CONTROL_OUT_LIMIT * 3];
        // MTU 20 + tanpa pompa dari sisi lain: pipa penuh, antrean tertahan
        let mut total = 0;
        loop {
            match c0.try_write(&big) {
                Ok(n) => total += n,
                Err(e) => {
                    assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                    break;
                }
            }
        }
        // pipa (kedalaman bawaan) menampung sebagian; sisanya <= satu record
        let depth_bytes = PipeOpts::default().depth * (20 - WIRE_OVERHEAD);
        assert!(total <= CONTROL_OUT_LIMIT + depth_bytes, "total {total}");
        assert!(total <= CONTROL_WINDOW);
    }

    #[test]
    fn unread_data_channel_does_not_stall_control() {
        let lo = LinkOpts { data_window: 4096 };
        let (c, s, _h) = links(opts(244), lo);
        let mut c0 = c.control().unwrap();
        let mut s0 = s.control().unwrap();
        let mut cd = c.open_data().unwrap();
        let _sd = loop {
            if let Some(d) = s.accept_data().unwrap() {
                break d;
            }
        };
        // isi kanal data sampai macet (server tidak pernah membaca)
        let chunk = [1u8; 1024];
        let mut total = 0;
        for _ in 0..1000 {
            match cd.try_write(&chunk) {
                Ok(n) => total += n,
                Err(e) => {
                    assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                    break;
                }
            }
        }
        assert_eq!(total, 4096, "macet tepat di jendela");
        // kanal 0 tetap mengalir dua arah, jauh melebihi jendela data
        let msg = data(100 * 1024);
        assert_eq!(transfer(&mut *c0, &mut *s0, &msg), msg);
        assert_eq!(transfer(&mut *s0, &mut *c0, &msg), msg);
        assert_eq!(
            cd.try_write(&chunk).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn cut_kills_all_channels_and_wakes() {
        let (c, s, h) = links(opts(185), LinkOpts::default());
        let mut c0 = c.control().unwrap();
        let mut cd = c.open_data().unwrap();
        let mut s0 = s.control().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        for w in [&mut *c0, &mut *cd, &mut *s0] {
            let h = hits.clone();
            w.set_waker(Arc::new(move || {
                h.fetch_add(1, Ordering::SeqCst);
            }));
        }
        let acc = Arc::new(AtomicUsize::new(0));
        let a2 = acc.clone();
        s.set_accept_waker(Arc::new(move || {
            a2.fetch_add(1, Ordering::SeqCst);
        }));
        let before = hits.load(Ordering::SeqCst);
        h.cut();
        // la waker pipa membangunkan semua kanal
        assert!(hits.load(Ordering::SeqCst) > before);
        let mut b = [0u8; 8];
        for e in [
            c0.try_read(&mut b).unwrap_err(),
            c0.try_write(b"x").unwrap_err(),
            cd.try_read(&mut b).unwrap_err(),
            s0.try_read(&mut b).unwrap_err(),
        ] {
            assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
        }
        assert!(c.is_closed() && s.is_closed());
        assert!(acc.load(Ordering::SeqCst) >= 1, "accept waker");
        assert_eq!(
            c.open_data().err().unwrap().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert_eq!(
            s.accept_data().err().unwrap().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[test]
    fn local_close_kills_both_sides() {
        let (c, s, _h) = links(opts(185), LinkOpts::default());
        let mut c0 = c.control().unwrap();
        let mut s0 = s.control().unwrap();
        let wakes = Arc::new(AtomicUsize::new(0));
        let w2 = wakes.clone();
        c0.set_waker(Arc::new(move || {
            w2.fetch_add(1, Ordering::SeqCst);
        }));
        c.close();
        assert!(c.is_closed());
        assert!(wakes.load(Ordering::SeqCst) >= 1);
        let mut b = [0u8; 4];
        assert_eq!(
            c0.try_read(&mut b).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert_eq!(
            s0.try_read(&mut b).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert!(s.is_closed());
    }

    /// Ujung mentah untuk menyuntik pesan rusak.
    fn raw_peer(role: LinkRole) -> (BleLink, MemPipe) {
        let (a, b, _h) = pipe_pair(opts(185));
        (
            BleLink::new(Box::new(a), role, LinkOpts::default()).unwrap(),
            b,
        )
    }

    fn assert_dead_after(role: LinkRole, bytes: &[u8]) {
        let (l, mut raw) = raw_peer(role);
        let mut c0 = l.control().unwrap();
        raw.try_send(bytes).unwrap();
        let mut b = [0u8; 4];
        assert_eq!(
            c0.try_read(&mut b).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset,
            "{bytes:?}"
        );
        assert!(l.is_closed());
    }

    #[test]
    fn malformed_or_illegal_messages_kill_link() {
        use LinkRole::*;
        assert_dead_after(ControlServer, &[]); // kosong
        assert_dead_after(ControlServer, &[0x70]); // jenis tak dikenal
        assert_dead_after(ControlServer, &[0x03]); // kanal 3
        assert_dead_after(ControlServer, &[0x00, 1, 2, 3]); // fragmen rusak
        assert_dead_after(ControlServer, &[0x10, 0, 0, 0, 1]); // kredit di luar jendela
        assert_dead_after(ControlServer, &[0x11, 0, 0, 0, 1]); // kredit kanal tertutup
        assert_dead_after(ControlServer, &[0x20]); // OPEN kanal 0
        assert_dead_after(ControlServer, &[0x21, 9]); // OPEN dengan isi
        assert_dead_after(ControlClient, &[0x21]); // OPEN ke ControlClient
        assert_dead_after(ControlServer, &[0x31]); // CLOSE kanal tertutup
                                                   // DATA setelah CLOSE dari lawan
        let (l, mut raw) = raw_peer(ControlServer);
        let mut c0 = l.control().unwrap();
        let mut b = [0u8; 4];
        raw.try_send(&[0x21]).unwrap(); // OPEN kanal 1
        raw.try_send(&[0x31]).unwrap(); // CLOSE kanal 1
        assert!(c0
            .try_read(&mut b)
            .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock));
        assert!(!l.is_closed(), "OPEN + CLOSE sah");
        let mut m = vec![0x01];
        m.extend_from_slice(
            &crate::ble_fragments::fragment(b"x", 10)
                .unwrap()
                .next()
                .unwrap(),
        );
        raw.try_send(&m).unwrap();
        assert_eq!(
            c0.try_read(&mut b).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        // OPEN ganda pada kanal yang sudah terbuka
        let (l, mut raw) = raw_peer(ControlServer);
        let mut c0 = l.control().unwrap();
        raw.try_send(&[0x21]).unwrap();
        raw.try_send(&[0x21]).unwrap();
        let mut b = [0u8; 4];
        assert_eq!(
            c0.try_read(&mut b).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    #[test]
    fn first_fragment_total_beyond_window_kills_link_early() {
        // satu fragmen pertama valid dengan total 1 MiB: mati tanpa menunggu fragmen lain
        let (l, mut raw) = raw_peer(LinkRole::ControlServer);
        let mut c0 = l.control().unwrap();
        let mut m = vec![0x00];
        m.extend_from_slice(&0u32.to_be_bytes());
        m.extend_from_slice(&(1024u32 * 1024).to_be_bytes());
        m.extend_from_slice(&[0u8; 185 - WIRE_OVERHEAD]);
        raw.try_send(&m).unwrap();
        let mut b = [0u8; 4];
        assert_eq!(
            c0.try_read(&mut b).unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert!(l.is_closed());
    }

    /// Pipa tiruan lokal: menampung tanpa batas dan menghitung byte kawat yang dikirim.
    struct Sink {
        mtu: usize,
        bytes: Arc<AtomicUsize>,
    }
    impl MessagePipe for Sink {
        fn mtu(&self) -> usize {
            self.mtu
        }
        fn try_send(&mut self, msg: &[u8]) -> io::Result<()> {
            assert!(msg.len() <= self.mtu);
            self.bytes.fetch_add(msg.len(), Ordering::SeqCst);
            Ok(())
        }
        fn try_recv(&mut self) -> io::Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn set_waker(&mut self, _: Arc<dyn Fn() + Send + Sync>) {}
    }

    #[test]
    fn honest_sender_never_exceeds_inbound_wire_bound() {
        for mtu in [20, 244] {
            for step in [usize::MAX, 1] {
                let bytes = Arc::new(AtomicUsize::new(0));
                let sink = Sink {
                    mtu,
                    bytes: bytes.clone(),
                };
                let l = BleLink::new(Box::new(sink), LinkRole::ControlClient, LinkOpts::default())
                    .unwrap();
                let mut chans = [
                    l.control().unwrap(),
                    l.open_data().unwrap(),
                    l.open_data().unwrap(),
                ];
                let big = vec![0xA5u8; CONTROL_OUT_LIMIT];
                let mut stream = 0;
                for c in chans.iter_mut() {
                    loop {
                        match c.try_write(&big[..step.min(big.len())]) {
                            Ok(n) => stream += n,
                            Err(e) => {
                                assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                                break;
                            }
                        }
                    }
                }
                assert_eq!(
                    stream,
                    CONTROL_WINDOW + 2 * DEFAULT_DATA_WINDOW,
                    "semua kredit terpakai"
                );
                let wire = bytes.load(Ordering::SeqCst);
                let bound = max_inbound_wire_bytes(mtu);
                assert!(wire > stream, "kawat membawa kepala: {wire}");
                assert!(
                    wire <= bound,
                    "mtu {mtu} step {step}: kawat {wire} > batas {bound}"
                );
            }
        }
    }

    #[test]
    fn data_beyond_window_kills_link() {
        let (l, mut raw) = raw_peer(LinkRole::ControlServer);
        let mut c0 = l.control().unwrap();
        // satu pesan lebih besar dari CONTROL_WINDOW (fragmen valid)
        let big = vec![0u8; CONTROL_WINDOW + 1];
        let mut b = [0u8; 4];
        for f in crate::ble_fragments::fragment(&big, 185 - WIRE_OVERHEAD).unwrap() {
            let mut m = vec![0x00];
            m.extend_from_slice(&f);
            while let Err(e) = raw.try_send(&m) {
                if e.kind() != io::ErrorKind::WouldBlock {
                    break;
                }
                let _ = c0.try_read(&mut b);
            }
        }
        let mut dead = false;
        for _ in 0..100 {
            if c0
                .try_read(&mut b)
                .is_err_and(|e| e.kind() == io::ErrorKind::ConnectionReset)
            {
                dead = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(dead);
    }

    #[test]
    fn reentrant_waker_from_pipe_does_not_deadlock() {
        // waker kanal memanggil try_read sinkron; dipicu oleh try_send/try_recv pipa.
        let (c, s, _h) = links(opts(185), LinkOpts::default());
        let mut c0 = c.control().unwrap();
        let s0 = Arc::new(Mutex::new(s.control().unwrap()));
        let s0b = s0.clone();
        let hit = Arc::new(AtomicUsize::new(0));
        let h2 = hit.clone();
        lock(&s0).set_waker(Arc::new(move || {
            h2.fetch_add(1, Ordering::SeqCst);
            let mut b = [0u8; 16];
            if let Ok(mut g) = s0b.try_lock() {
                let _ = g.try_read(&mut b);
            }
        }));
        for _ in 0..50 {
            c0.try_write(b"abc").unwrap();
            let mut b = [0u8; 16];
            let _ = lock(&s0).try_read(&mut b);
        }
        assert!(hit.load(Ordering::SeqCst) > 0);
    }

    #[cfg(feature = "net")]
    #[test]
    fn blocking_duplex_over_control_channel() {
        use crate::transport::BlockingDuplex;
        use std::io::{Read, Write};
        let (c, s, _h) = links(
            PipeOpts {
                rate_bytes_per_sec: Some(2_000_000),
                jitter: Some(Duration::from_millis(1)),
                ..opts(185)
            },
            LinkOpts::default(),
        );
        let mut a = BlockingDuplex::new(c.control().unwrap());
        let mut b = BlockingDuplex::new(s.control().unwrap());
        let deadline = Some(Instant::now() + Duration::from_secs(15));
        a.set_deadline(deadline);
        b.set_deadline(deadline);
        let msg = data(200 * 1024);
        let m2 = msg.clone();
        let t = std::thread::spawn(move || {
            a.write_all(&m2).unwrap();
            let mut back = vec![0u8; m2.len()];
            a.read_exact(&mut back).unwrap();
            assert_eq!(back, m2);
        });
        let mut got = vec![0u8; msg.len()];
        b.read_exact(&mut got).unwrap();
        assert_eq!(got, msg);
        b.write_all(&got).unwrap();
        // Link tanpa thread: sisi pengirim terakhir harus tetap di-poll agar sisa antrean keluar terkirim.
        while !t.is_finished() {
            b.set_deadline(Some(Instant::now() + Duration::from_millis(5)));
            let _ = b.read(&mut [0u8; 1]);
        }
        t.join().unwrap();
    }
}
