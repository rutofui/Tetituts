//! wayland-client: klien data-control (C1). Satu utas event memegang `EventQueue`; pemanggil API
//! (utas lain) mengeluarkan request lewat proxy (aman lintas utas) lalu `flush`. Logika murni ada di
//! `super` (token, klasifikasi MIME, uri-list, payload).
//!
//! Dua protokol identik bentuknya (`ext_data_control_v1` diutamakan, `zwlr_data_control_v1`
//! cadangan); makro `data_control!` membuat dispatch + `Ctl` untuk masing-masing.

use super::{
    classify, decode_uri_list, files_payload, pick_text_mime, read_limited, text_payload, ClipCaps,
    ClipMeta, ClipRead, ClipWriteError, ClipboardBackend, Payload, TokenState, MAX_TEXT,
    MAX_URI_LIST, MIME_GNOME_FILES, MIME_URI_LIST, READ_TIMEOUT,
};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tetituts::ports::ClipContent;
use wayland_client::backend::ObjectId;
use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};

mod ext_proto {
    pub use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1::{self as device, ExtDataControlDeviceV1 as Device},
        ext_data_control_manager_v1::ExtDataControlManagerV1 as Mgr,
        ext_data_control_offer_v1::{self as offer, ExtDataControlOfferV1 as Offer},
        ext_data_control_source_v1::{self as source, ExtDataControlSourceV1 as Source},
    };
}

mod wlr_proto {
    pub use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{self as device, ZwlrDataControlDeviceV1 as Device},
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Mgr,
        zwlr_data_control_offer_v1::{self as offer, ZwlrDataControlOfferV1 as Offer},
        zwlr_data_control_source_v1::{self as source, ZwlrDataControlSourceV1 as Source},
    };
}

// ------------------------------------------------------------------ keadaan bersama

trait OfferOps: Send {
    fn receive(&self, mime: &str, fd: BorrowedFd<'_>);
    fn destroy(&self);
}

trait SourceOps: Send {
    fn id(&self) -> ObjectId;
    fn destroy(&self);
}

/// Sisi request protokol terpilih.
trait Ctl: Send {
    /// Buat sumber yang menawarkan semua MIME payload lalu jadikan seleksi.
    fn publish(&self, payload: Arc<Payload>) -> Box<dyn SourceOps>;
    fn clear(&self);
}

struct Cur {
    offer: Box<dyn OfferOps>,
    mimes: Vec<String>,
}

struct Inner {
    tokens: TokenState,
    current: Option<Cur>,
    /// Sumber yang sedang kita pegang (pemilik seleksi sendiri).
    own: Option<Box<dyn SourceOps>>,
    dead: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    fn on_selection(&self, new: Option<(Box<dyn OfferOps>, Vec<String>)>) {
        let mut g = self.lock();
        g.tokens
            .on_selection(new.as_ref().map(|(_, m)| m.as_slice()));
        if let Some(old) = g.current.take() {
            old.offer.destroy();
        }
        g.current = new.map(|(offer, mimes)| Cur { offer, mimes });
    }

    fn on_cancelled(&self, id: ObjectId) {
        let mut g = self.lock();
        if g.own.as_ref().is_some_and(|s| s.id() == id) {
            if let Some(s) = g.own.take() {
                s.destroy();
            }
        }
    }

    fn mark_dead(&self) {
        self.lock().dead = true;
    }
}

#[derive(Default)]
struct OfferData {
    mimes: Mutex<Vec<String>>,
}

struct SourceData {
    payload: Arc<Payload>,
}

struct State {
    shared: Arc<Shared>,
}

/// Layani satu `send`: tulis di utas sendiri agar pembaca yang lambat tidak menahan utas event.
/// ponytail: satu utas per permintaan; penerima yang tak pernah membaca menyisakan satu utas sampai
/// ia menutup pipa.
fn serve(payload: &Arc<Payload>, mime: &str, fd: OwnedFd) {
    let Some(idx) = payload.iter().position(|(m, _)| *m == mime) else {
        return; // fd ditutup
    };
    let payload = Arc::clone(payload);
    let _ = std::thread::Builder::new()
        .name("tetituts-wl-clip-send".into())
        .spawn(move || {
            let _ = File::from(fd).write_all(&payload[idx].1);
        });
}

macro_rules! data_control {
    ($p:ident, $ctl:ident) => {
        impl OfferOps for $p::Offer {
            fn receive(&self, mime: &str, fd: BorrowedFd<'_>) {
                $p::Offer::receive(self, mime.to_string(), fd)
            }
            fn destroy(&self) {
                $p::Offer::destroy(self)
            }
        }

        impl SourceOps for $p::Source {
            fn id(&self) -> ObjectId {
                Proxy::id(self)
            }
            fn destroy(&self) {
                $p::Source::destroy(self)
            }
        }

        impl Dispatch<$p::Mgr, ()> for State {
            fn event(
                _: &mut Self,
                _: &$p::Mgr,
                _: <$p::Mgr as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<$p::Device, ()> for State {
            fn event(
                state: &mut Self,
                _: &$p::Device,
                event: $p::device::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $p::device::Event::Selection { id } => {
                        state.shared.on_selection(id.map(|o| {
                            let mimes = o
                                .data::<OfferData>()
                                .map(|d| lock(&d.mimes).clone())
                                .unwrap_or_default();
                            (Box::new(o) as Box<dyn OfferOps>, mimes)
                        }))
                    }
                    // Seleksi primer tidak dipakai; tawarannya harus tetap dibebaskan.
                    $p::device::Event::PrimarySelection { id: Some(o) } => {
                        $p::Offer::destroy(&o)
                    }
                    $p::device::Event::Finished => state.shared.mark_dead(),
                    _ => {}
                }
            }

            event_created_child!(State, $p::Device, [
                $p::device::EVT_DATA_OFFER_OPCODE => ($p::Offer, OfferData::default()),
            ]);
        }

        impl Dispatch<$p::Offer, OfferData> for State {
            fn event(
                _: &mut Self,
                _: &$p::Offer,
                event: $p::offer::Event,
                data: &OfferData,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $p::offer::Event::Offer { mime_type } = event {
                    lock(&data.mimes).push(mime_type);
                }
            }
        }

        impl Dispatch<$p::Source, SourceData> for State {
            fn event(
                state: &mut Self,
                source: &$p::Source,
                event: $p::source::Event,
                data: &SourceData,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $p::source::Event::Send { mime_type, fd } => {
                        serve(&data.payload, &mime_type, fd)
                    }
                    $p::source::Event::Cancelled => state.shared.on_cancelled(Proxy::id(source)),
                    _ => {}
                }
            }
        }

        struct $ctl {
            mgr: $p::Mgr,
            dev: $p::Device,
            qh: QueueHandle<State>,
        }

        impl $ctl {
            fn bind(
                globals: &GlobalList,
                qh: &QueueHandle<State>,
                seat: &WlSeat,
            ) -> Option<Box<dyn Ctl>> {
                let mgr = globals.bind::<$p::Mgr, _, _>(qh, 1..=1, ()).ok()?;
                let dev = mgr.get_data_device(seat, qh, ());
                Some(Box::new($ctl {
                    mgr,
                    dev,
                    qh: qh.clone(),
                }))
            }
        }

        impl Ctl for $ctl {
            fn publish(&self, payload: Arc<Payload>) -> Box<dyn SourceOps> {
                let src = self.mgr.create_data_source(
                    &self.qh,
                    SourceData {
                        payload: Arc::clone(&payload),
                    },
                );
                for (mime, _) in payload.iter() {
                    src.offer(mime.to_string());
                }
                self.dev.set_selection(Some(&src));
                Box::new(src)
            }

            fn clear(&self) {
                self.dev.set_selection(None);
            }
        }
    };
}

data_control!(ext_proto, ExtCtl);
data_control!(wlr_proto, WlrCtl);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlCallback,
        _: <WlCallback as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

// ------------------------------------------------------------------ klien

pub(super) struct Client {
    shared: Arc<Shared>,
    conn: Connection,
    qh: QueueHandle<State>,
    ctl: Box<dyn Ctl>,
    profile: String,
}

fn other(msg: impl ToString) -> io::Error {
    io::Error::other(msg.to_string())
}

impl Client {
    /// Sambung ke compositor sesi, ikat manajer data-control (ext dulu, lalu wlr), seat pertama.
    /// `Err` = C3 (pemanggil menjadikannya komponen tanpa kemampuan).
    pub(super) fn connect(profile: &str) -> io::Result<Client> {
        let conn = Connection::connect_to_env().map_err(other)?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(other)?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(other)?;
        let ctl = ExtCtl::bind(&globals, &qh, &seat)
            .or_else(|| WlrCtl::bind(&globals, &qh, &seat))
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "No data-control manager"))?;
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                tokens: TokenState::new(),
                current: None,
                own: None,
                dead: false,
            }),
            stop: AtomicBool::new(false),
        });
        let mut state = State {
            shared: Arc::clone(&shared),
        };
        // Seleksi awal diproses sebelum utas berjalan agar token awal tidak melompat sesudahnya.
        queue.roundtrip(&mut state).map_err(other)?;
        let sh = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("tetituts-wl-clipboard".into())
            .spawn(move || {
                while !sh.stop.load(Ordering::Relaxed) {
                    if queue.blocking_dispatch(&mut state).is_err() {
                        sh.mark_dead();
                        break;
                    }
                }
            })?;
        Ok(Client {
            shared,
            conn,
            qh,
            ctl,
            profile: profile.to_string(),
        })
    }

    fn flush(&self) {
        let _ = self.conn.flush();
    }

    fn guard(&self) -> io::Result<MutexGuard<'_, Inner>> {
        let g = self.shared.lock();
        if g.dead {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Wayland clipboard: the data-control connection closed",
            ));
        }
        Ok(g)
    }

    /// Minta isi `mime` dari tawaran saat ini. Gagal bila seleksi sudah berganti dari `token`.
    fn fetch(&self, token: u64, mime: &str, cap: usize) -> io::Result<Vec<u8>> {
        let reader = {
            let g = self.guard()?;
            let cur = match &g.current {
                Some(c) if g.tokens.is(token) => c,
                _ => return Err(other("The clipboard changed while being read")),
            };
            let (r, w) = std::io::pipe()?;
            cur.offer.receive(mime, w.as_fd());
            r // `w` ditutup di sini; salinannya sudah masuk request
        };
        self.flush();
        read_limited(reader, cap, READ_TIMEOUT)
    }

    fn publish(&self, g: &mut Inner, payload: Payload) -> u64 {
        let src = self.ctl.publish(Arc::new(payload));
        if let Some(old) = g.own.replace(src) {
            old.destroy();
        }
        // Tawaran lama tidak lagi sahih; gema compositor mengisi ulang.
        if let Some(old) = g.current.take() {
            old.offer.destroy();
        }
        let token = g.tokens.on_own_write();
        self.flush();
        token
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Bangunkan utas event dari `blocking_dispatch`: balasan sync memicu satu putaran lagi.
        self.shared.stop.store(true, Ordering::Relaxed);
        self.conn.display().sync(&self.qh, ());
        self.flush();
    }
}

impl ClipboardBackend for Client {
    fn caps(&self) -> ClipCaps {
        // Manajer terikat. Konservatif (C5/C6): yang dijamin hanya sisi kita (membaca dan melayani
        // teks serta uri-list); kesediaan aplikasi lain menempel berkas tidak dapat diketahui di sini.
        ClipCaps {
            text: true,
            files: true,
        }
    }

    fn change_token(&self) -> u64 {
        self.shared.lock().tokens.token
    }

    fn peek(&self) -> io::Result<ClipMeta> {
        let g = self.guard()?;
        let c = g.current.as_ref().map(|c| classify(&c.mimes));
        Ok(ClipMeta {
            token: g.tokens.token,
            kind: c.as_ref().and_then(|c| c.kind),
            sensitive: c.as_ref().is_some_and(|c| c.sensitive),
            ours: c.as_ref().is_some_and(|c| c.ours),
        })
    }

    fn read(&self) -> io::Result<ClipRead> {
        let (token, mimes) = {
            let g = self.guard()?;
            (g.tokens.token, g.current.as_ref().map(|c| c.mimes.clone()))
        };
        let info = mimes.as_deref().map(classify);
        let (sensitive, ours) = info
            .as_ref()
            .map_or((false, false), |c| (c.sensitive, c.ours));
        let done = |content| {
            Ok(ClipRead {
                token,
                content,
                sensitive,
                ours,
            })
        };
        let Some(mimes) = mimes else {
            return done(ClipContent::Empty);
        };
        // Berkas didahulukan; uri-list tanpa satu pun `file://` lokal jatuh ke teks.
        for m in [MIME_URI_LIST, MIME_GNOME_FILES] {
            if super::has_mime(&mimes, m) {
                let bytes = self.fetch(token, m, MAX_URI_LIST)?;
                let paths: Vec<PathBuf> = decode_uri_list(&String::from_utf8_lossy(&bytes));
                if !paths.is_empty() {
                    return done(ClipContent::Files(paths));
                }
            }
        }
        let Some(m) = pick_text_mime(&mimes) else {
            return done(ClipContent::Empty);
        };
        let bytes = self.fetch(token, m, MAX_TEXT)?;
        let text = String::from_utf8(bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Clipboard: the text is not valid UTF-8",
            )
        })?;
        done(if text.is_empty() {
            ClipContent::Empty
        } else {
            ClipContent::Text(text)
        })
    }

    fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
        if text.len() > MAX_TEXT {
            return Err(ClipWriteError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "clipboard: teks melebihi batas",
            )));
        }
        let mut g = self.guard().map_err(ClipWriteError::Io)?;
        if !g.tokens.is(expect) {
            return Err(ClipWriteError::Changed);
        }
        let payload = text_payload(text, &self.profile);
        Ok(self.publish(&mut g, payload))
    }

    fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
        let payload = files_payload(paths, &self.profile).map_err(ClipWriteError::Io)?;
        let mut g = self.guard().map_err(ClipWriteError::Io)?;
        if !g.tokens.is(expect) {
            return Err(ClipWriteError::Changed);
        }
        Ok(self.publish(&mut g, payload))
    }

    fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
        let mut g = self.guard()?;
        // Hanya hapus bila token masih sama dan kepemilikan seleksi berasal dari kita.
        let ours_cur = g.current.as_ref().is_some_and(|c| classify(&c.mimes).ours);
        if !g.tokens.is(token) || (g.own.is_none() && !ours_cur) {
            return Ok(false);
        }
        self.ctl.clear();
        if let Some(s) = g.own.take() {
            s.destroy();
        }
        if let Some(old) = g.current.take() {
            old.offer.destroy();
        }
        g.tokens.on_own_clear();
        self.flush();
        Ok(true)
    }
}
