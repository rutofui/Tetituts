//! Clipboard x11 (`ClipboardBackend`, seleksi CLIPBOARD).
//!
//! KONSTRUKTOR BEKU: `x11::clipboard::System::new(opts: &AdapterOpts) -> io::Result<System>`
//! (impl `ClipboardBackend`)
//!
//! Rancangan (paritas perilaku dengan `platform/macos/src/clipboard.rs`):
//! - Bagian MURNI (tanpa x11rb, dites di host): pengodean/penguraian `text/uri-list` (RFC 2483) dan
//!   `x-special/gnome-copied-files`, serta `classify` (jenis dari daftar target).
//! - `System` (hanya Linux) memegang dua koneksi X. (1) koneksi PEMILIK + utas yang tetap hidup:
//!   memiliki seleksi, melayani `SelectionRequest` (TARGETS, UTF8_STRING, text/uri-list,
//!   x-special/gnome-copied-files, penanda asal; INCR bila data > [`INCR_CHUNK`]) dan menerima
//!   `XFixesSelectionNotify` yang menaikkan token. (2) koneksi PEMBACA (`Reader`) untuk
//!   `ConvertSelection` (TARGETS dan isi, termasuk INCR). Isi yang kita tulis hilang bila
//!   `System` di-drop (diterima; pengelola clipboard desktop bisa mengambil alih isi).
//! - Token = penghitung monoton milik kita (mulai 1), naik pada tiap pergantian pemilik seleksi
//!   yang dilaporkan XFixes dan pada tiap tulis/hapus oleh kita. Pemberitahuan XFixes atas tulisan
//!   kita sendiri tidak menaikkan lagi (antrean `expect`).
//! - Tulis bersyarat (hasil X1): periksa `token == expect`, lalu
//!   `SetSelectionOwner(time = stempel perubahan terakhir yang kita ketahui)`. Server mengabaikan
//!   permintaan bila stempelnya lebih lama dari perubahan pemilik terakhir, jadi pihak lain yang
//!   menyelip sebelum permintaan kita menjadikan kita bukan pemilik -> `Err(Changed)` (atomik di
//!   server; token di sisi kita hanyalah pemeriksaan awal). Isi lama dipulihkan.
//! - `peek` hanya membaca TARGETS (tanpa isi). `Files` bila `text/uri-list` atau
//!   `x-special/gnome-copied-files` ada (didahulukan), `Text{bytes:0}` bila `UTF8_STRING`, selain
//!   itu `None`. `sensitive` = target `x-kde-passwordManagerHint`; `ours` = target penanda
//!   [`ORIGIN_TARGET`] ada (apa pun profilnya, seperti macOS).
//! - `clear_if_token(t)` hanya melepas seleksi bila `token == t` DAN kita pemiliknya sekarang.
//! - Jalur lama yang SENGAJA tidak ada: STRING/COMPOUND_TEXT/UTF-8 alternatif, MULTIPLE,
//!   gambar; `application/x-kde-cutselection` (salin dianggap "copy" oleh Dolphin bila tak ada).

use std::path::{Path, PathBuf};
use tetituts::ports::ClipMeta;
use tetituts::proto::ClipKind;

/// Target penanda asal Tetituts (nilai = nama profil), hanya untuk diagnosis/`ours`.
pub const ORIGIN_TARGET: &str = "local.tetituts.origin";
pub const URI_LIST: &str = "text/uri-list";
pub const GNOME_FILES: &str = "x-special/gnome-copied-files";
/// KeePassXC/Klipper/dll. menandai isi rahasia dengan target ini.
pub const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// Di atas ukuran ini balasan memakai INCR (dan potongan sebesar ini).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const INCR_CHUNK: usize = 512 * 1024;
/// Batas isi yang dibaca dari pemilik lain (inti membatasi teks 1 MiB; ini hanya pengaman memori).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const MAX_READ: usize = 16 * 1024 * 1024;

// ---------------------------------------------------------------- bagian murni

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// `file://` + path dengan percent-encoding byte mentah (UTF-8 apa adanya; non-UTF-8 pun aman).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn encode_uri(path: &Path) -> String {
    let mut s = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if is_unreserved(b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Tiap URI diakhiri CRLF (RFC 2483).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn encode_uri_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("{}\r\n", encode_uri(p)))
        .collect()
}

/// `"copy\n"` + URI dipisah `\n`, tanpa akhiran (format Nautilus/Nemo/Caja/Thunar).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn encode_gnome_files(paths: &[PathBuf]) -> String {
    let uris: Vec<String> = paths.iter().map(|p| encode_uri(p)).collect();
    format!("copy\n{}", uris.join("\n"))
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// `%XX` -> byte; urutan rusak (`%zz`, `%` di ujung) dibiarkan apa adanya.
fn percent_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%' {
            if let (Some(h), Some(l)) = (
                s.get(i + 1).copied().and_then(hex),
                s.get(i + 2).copied().and_then(hex),
            ) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
            return None;
        }
        out.push(s[i]);
        i += 1;
    }
    Some(out)
}

/// Satu URI -> path lokal. Hanya `file:` dengan host kosong/`localhost`; selain itu `None`.
fn uri_to_path(uri: &[u8]) -> Option<PathBuf> {
    if uri.len() < 5 || !uri[..5].eq_ignore_ascii_case(b"file:") {
        return None;
    }
    let rest = &uri[5..];
    let path = if let Some(after) = rest.strip_prefix(b"//") {
        let slash = after.iter().position(|&b| b == b'/')?;
        let host = &after[..slash];
        if !(host.is_empty() || host.eq_ignore_ascii_case(b"localhost")) {
            return None;
        }
        &after[slash..]
    } else if rest.starts_with(b"/") {
        rest // `file:/path` (tanpa otoritas)
    } else {
        return None;
    };
    if path.contains(&b'?') || path.contains(&b'#') {
        return None;
    }
    let decoded = percent_decode(path)?;
    if decoded.contains(&0) {
        return None;
    }
    if decoded.first() != Some(&b'/') {
        return None;
    }
    crate::unix_path(decoded)
}

/// `text/uri-list`: baris dipisah CRLF atau LF, `#` = komentar, baris kosong dan URI non-file diabaikan.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_uri_list(data: &[u8]) -> Vec<PathBuf> {
    data.split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty() && l[0] != b'#')
        .filter_map(uri_to_path)
        .collect()
}

/// `x-special/gnome-copied-files`: baris pertama `copy`/`cut`, lalu URI.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_gnome_files(data: &[u8]) -> Vec<PathBuf> {
    let first_end = data.iter().position(|&b| b == b'\n').unwrap_or(data.len());
    let first = data[..first_end]
        .strip_suffix(b"\r")
        .unwrap_or(&data[..first_end]);
    if first == b"copy" || first == b"cut" {
        parse_uri_list(&data[first_end..])
    } else {
        parse_uri_list(data)
    }
}

/// (kind, sensitive, ours) dari NAMA target yang ditawarkan pemilik seleksi; murni.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn classify(targets: &[&str]) -> (Option<ClipKind>, bool, bool) {
    let has = |t: &str| targets.contains(&t);
    let kind = if has(URI_LIST) || has(GNOME_FILES) {
        Some(ClipKind::Files { count: 0, total: 0 })
    } else if has("UTF8_STRING") {
        Some(ClipKind::Text { bytes: 0 })
    } else {
        None
    };
    (kind, has(SECRET_HINT), has(ORIGIN_TARGET))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn meta(token: u64, targets: &[&str]) -> ClipMeta {
    let (kind, sensitive, ours) = classify(targets);
    ClipMeta {
        token,
        kind,
        sensitive,
        ours,
    }
}

#[cfg(target_os = "linux")]
pub use sys::System;

// ---------------------------------------------------------------- bagian X11 (hanya Linux)

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use crate::AdapterOpts;
    use std::collections::{HashMap, VecDeque};
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use tetituts::ports::{ClipCaps, ClipContent, ClipRead, ClipWriteError, ClipboardBackend};
    use x11rb::connection::{Connection, RequestConnection};
    use x11rb::protocol::xfixes::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{
        self, Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property,
        Window, WindowClass,
    };
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::CURRENT_TIME;
    use x11rb::NONE;

    /// Batas menunggu pemilik seleksi lain menjawab satu konversi.
    const CONVERT_TIMEOUT: Duration = Duration::from_secs(3);
    /// Batas menunggu pemberitahuan XFixes atas tulisan kita sendiri.
    const ACK_TIMEOUT: Duration = Duration::from_millis(500);

    fn io_err<E: std::error::Error + Send + Sync + 'static>(e: E) -> io::Error {
        io::Error::other(e)
    }

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn connect() -> io::Result<(RustConnection, usize)> {
        let display = std::env::var("DISPLAY").map_err(|_| {
            io::Error::new(io::ErrorKind::NotConnected, "Clipboard: DISPLAY is unset")
        })?;
        let display = crate::x11::local_display(&display).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "Clipboard: a local DISPLAY is required",
            )
        })?;
        x11rb::connect(Some(&display)).map_err(io_err)
    }

    #[derive(Clone, Copy, Debug)]
    struct Atoms {
        clipboard: Atom,
        targets: Atom,
        utf8: Atom,
        uri_list: Atom,
        gnome: Atom,
        marker: Atom,
        secret: Atom,
        incr: Atom,
        timestamp: Atom,
        /// Properti penampung hasil `ConvertSelection` di jendela pembaca.
        prop: Atom,
    }

    impl Atoms {
        fn intern(c: &RustConnection) -> io::Result<Atoms> {
            let names: [&[u8]; 10] = [
                b"CLIPBOARD",
                b"TARGETS",
                b"UTF8_STRING",
                URI_LIST.as_bytes(),
                GNOME_FILES.as_bytes(),
                ORIGIN_TARGET.as_bytes(),
                SECRET_HINT.as_bytes(),
                b"INCR",
                b"TIMESTAMP",
                // Private result property on our read window. Keep its name
                // distinct from the TETITUTS_* test environment variables.
                b"Tetituts-Selection",
            ];
            let cookies: Vec<_> = names
                .iter()
                .map(|n| c.intern_atom(false, n).map_err(io_err))
                .collect::<io::Result<_>>()?;
            let mut v = Vec::with_capacity(names.len());
            for ck in cookies {
                v.push(ck.reply().map_err(io_err)?.atom);
            }
            Ok(Atoms {
                clipboard: v[0],
                targets: v[1],
                utf8: v[2],
                uri_list: v[3],
                gnome: v[4],
                marker: v[5],
                secret: v[6],
                incr: v[7],
                timestamp: v[8],
                prop: v[9],
            })
        }

        /// Nama target yang kita kenal untuk `classify`.
        fn names(&self, atoms: &[Atom]) -> Vec<&'static str> {
            let table = [
                (self.utf8, "UTF8_STRING"),
                (self.uri_list, URI_LIST),
                (self.gnome, GNOME_FILES),
                (self.marker, ORIGIN_TARGET),
                (self.secret, SECRET_HINT),
                (self.timestamp, "TIMESTAMP"),
            ];
            atoms
                .iter()
                .filter_map(|a| table.iter().find(|(x, _)| x == a).map(|(_, n)| *n))
                .collect()
        }
    }

    fn input_only_window(c: &RustConnection, screen: usize) -> io::Result<Window> {
        let root = c.setup().roots[screen].root;
        let win = c.generate_id().map_err(io_err)?;
        c.create_window(
            0,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(io_err)?
        .check()
        .map_err(io_err)?;
        Ok(win)
    }

    // ------------------------------------------------------------ pembaca (ConvertSelection)

    /// Klien X "biasa" yang membaca seleksi CLIPBOARD (juga dipakai tes sebagai klien lain).
    struct Reader {
        conn: RustConnection,
        win: Window,
        a: Atoms,
    }

    impl Reader {
        fn connect() -> io::Result<Reader> {
            let (conn, screen) = connect()?;
            let a = Atoms::intern(&conn)?;
            let win = input_only_window(&conn, screen)?;
            Ok(Reader { conn, win, a })
        }

        fn wait_event(
            &self,
            deadline: Instant,
            pred: impl Fn(&Event) -> bool,
        ) -> io::Result<Event> {
            loop {
                while let Some(ev) = self.conn.poll_for_event().map_err(io_err)? {
                    if pred(&ev) {
                        return Ok(ev);
                    }
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Clipboard: the selection owner did not respond",
                    ));
                }
                // ponytail: polling 2 ms (RustConnection tak punya tunggu berbatas waktu); ganti
                // dengan poll(2) pada fd koneksi bila latensi baca terukur menjadi masalah.
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        /// Baca seluruh properti penampung lalu hapus (penghapusan = isyarat ke pemilik).
        fn fetch(&self) -> io::Result<(Atom, Vec<u8>)> {
            let (mut ty, mut out, mut off) = (NONE, Vec::new(), 0u32);
            loop {
                let r = self
                    .conn
                    .get_property(false, self.win, self.a.prop, AtomEnum::ANY, off, 1 << 20)
                    .map_err(io_err)?
                    .reply()
                    .map_err(io_err)?;
                ty = if ty == NONE { r.type_ } else { ty };
                off += (r.value.len() / 4) as u32;
                out.extend_from_slice(&r.value);
                if r.bytes_after == 0 || r.value.is_empty() || out.len() > MAX_READ {
                    break;
                }
            }
            self.conn
                .delete_property(self.win, self.a.prop)
                .map_err(io_err)?;
            self.conn.flush().map_err(io_err)?;
            Ok((ty, out))
        }

        /// `None` = tak ada pemilik atau pemilik menolak target.
        fn convert(&self, target: Atom) -> io::Result<Option<Vec<u8>>> {
            while self.conn.poll_for_event().map_err(io_err)?.is_some() {}
            self.conn
                .delete_property(self.win, self.a.prop)
                .map_err(io_err)?;
            self.conn
                .convert_selection(
                    self.win,
                    self.a.clipboard,
                    target,
                    self.a.prop,
                    CURRENT_TIME,
                )
                .map_err(io_err)?;
            self.conn.flush().map_err(io_err)?;
            let win = self.win;
            let deadline = Instant::now() + CONVERT_TIMEOUT;
            let ev = self.wait_event(deadline, |e| {
                matches!(e, Event::SelectionNotify(n) if n.requestor == win && n.target == target)
            })?;
            let Event::SelectionNotify(n) = ev else {
                return Ok(None);
            };
            if n.property == NONE {
                return Ok(None);
            }
            let (ty, mut data) = self.fetch()?;
            if ty == self.a.incr {
                data.clear();
                let prop = self.a.prop;
                loop {
                    self.wait_event(deadline, |e| {
                        matches!(e, Event::PropertyNotify(p)
                            if p.window == win && p.atom == prop && p.state == Property::NEW_VALUE)
                    })?;
                    let (_, chunk) = self.fetch()?;
                    if chunk.is_empty() {
                        break;
                    }
                    if data.len() + chunk.len() > MAX_READ {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Clipboard: the content is too large",
                        ));
                    }
                    data.extend_from_slice(&chunk);
                }
            }
            Ok(Some(data))
        }

        fn targets(&self) -> io::Result<Vec<Atom>> {
            Ok(self
                .convert(self.a.targets)?
                .map(|v| {
                    v.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| u32::from_ne_bytes(*c))
                        .collect()
                })
                .unwrap_or_default())
        }
    }

    // ------------------------------------------------------------ keadaan bersama + utas pemilik

    /// Isi yang kita tawarkan sebagai pemilik seleksi.
    #[derive(Clone)]
    struct Offer {
        text: Option<Arc<Vec<u8>>>,
        uri: Option<Arc<Vec<u8>>>,
        gnome: Option<Arc<Vec<u8>>>,
        profile: Arc<Vec<u8>>,
    }

    impl Offer {
        fn text(text: &str, profile: &str) -> Offer {
            Offer {
                text: Some(Arc::new(text.as_bytes().to_vec())),
                uri: None,
                gnome: None,
                profile: Arc::new(profile_value(profile)),
            }
        }

        fn files(paths: &[PathBuf], profile: &str) -> Offer {
            Offer {
                text: None,
                uri: Some(Arc::new(encode_uri_list(paths).into_bytes())),
                gnome: Some(Arc::new(encode_gnome_files(paths).into_bytes())),
                profile: Arc::new(profile_value(profile)),
            }
        }

        fn data_for(&self, a: &Atoms, target: Atom) -> Option<Arc<Vec<u8>>> {
            if target == a.utf8 {
                self.text.clone()
            } else if target == a.uri_list {
                self.uri.clone()
            } else if target == a.gnome {
                self.gnome.clone()
            } else if target == a.marker {
                Some(self.profile.clone())
            } else {
                None
            }
        }

        fn targets(&self, a: &Atoms, marker: bool) -> Vec<Atom> {
            let mut v = vec![a.targets, a.timestamp];
            if self.text.is_some() {
                v.push(a.utf8);
            }
            if self.uri.is_some() {
                v.push(a.uri_list);
                v.push(a.gnome);
            }
            if marker {
                v.push(a.marker);
            }
            v
        }
    }

    fn profile_value(profile: &str) -> Vec<u8> {
        if profile.is_empty() {
            "default"
        } else {
            profile
        }
        .as_bytes()
        .to_vec()
    }

    struct State {
        token: u64,
        /// Stempel perubahan pemilik seleksi terakhir yang kita ketahui (0 = belum tahu).
        last_time: u32,
        offer: Option<Offer>,
        /// Pemilik yang kita harapkan pada pemberitahuan XFixes atas tulisan/hapus kita.
        expect: VecDeque<Window>,
        /// Hanya tes: matikan target penanda untuk mensimulasikan pemilik non-Tetituts.
        marker: bool,
        dead: bool,
    }

    struct Shared {
        st: Mutex<State>,
        cv: Condvar,
        /// Hanya tes: jumlah entri INCR yang masih ditahan utas pemilik.
        #[cfg(test)]
        incr_len: std::sync::atomic::AtomicUsize,
    }

    struct OwnerCtx {
        conn: Arc<RustConnection>,
        win: Window,
        a: Atoms,
        sh: Arc<Shared>,
        stop: Arc<AtomicBool>,
        chunk: usize,
    }

    struct Incr {
        deadline: Instant,
        data: Arc<Vec<u8>>,
        off: usize,
        target: Atom,
    }

    impl OwnerCtx {
        fn notify(&self, req: &xproto::SelectionRequestEvent, property: Atom) {
            let ev = xproto::SelectionNotifyEvent {
                response_type: xproto::SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: req.time,
                requestor: req.requestor,
                selection: req.selection,
                target: req.target,
                property,
            };
            let _ = self
                .conn
                .send_event(false, req.requestor, EventMask::NO_EVENT, ev);
            let _ = self.conn.flush();
        }

        fn request(
            &self,
            req: xproto::SelectionRequestEvent,
            incr: &mut HashMap<(Window, Atom), Incr>,
        ) {
            let a = &self.a;
            let (offer, marker, stamp) = {
                let st = lock(&self.sh.st);
                (st.offer.clone(), st.marker, st.last_time)
            };
            let prop = if req.property == NONE {
                req.target
            } else {
                req.property
            };
            let Some(offer) = offer.filter(|_| req.selection == a.clipboard) else {
                return self.notify(&req, NONE);
            };
            let c = &*self.conn;
            incr.retain(|_, t| t.deadline > Instant::now());
            let ok = if req.target == a.targets {
                let t = offer.targets(a, marker);
                c.change_property32(PropMode::REPLACE, req.requestor, prop, AtomEnum::ATOM, &t)
                    .is_ok()
            } else if req.target == a.timestamp {
                // ICCCM: stempel waktu kepemilikan kita (INTEGER, format 32).
                c.change_property32(
                    PropMode::REPLACE,
                    req.requestor,
                    prop,
                    AtomEnum::INTEGER,
                    &[stamp],
                )
                .is_ok()
            } else if let Some(data) = offer
                .data_for(a, req.target)
                .filter(|_| req.target != a.marker || marker)
            {
                if data.len() > self.chunk && incr.len() >= 16 {
                    false
                } else if data.len() > self.chunk {
                    let _ = c.change_window_attributes(
                        req.requestor,
                        &xproto::ChangeWindowAttributesAux::new()
                            .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
                    );
                    let sent = c
                        .change_property32(
                            PropMode::REPLACE,
                            req.requestor,
                            prop,
                            a.incr,
                            &[data.len() as u32],
                        )
                        .is_ok();
                    if sent {
                        incr.insert(
                            (req.requestor, prop),
                            Incr {
                                deadline: Instant::now() + CONVERT_TIMEOUT,
                                data,
                                off: 0,
                                target: req.target,
                            },
                        );
                    }
                    sent
                } else {
                    c.change_property8(PropMode::REPLACE, req.requestor, prop, req.target, &data)
                        .is_ok()
                }
            } else {
                false
            };
            self.notify(&req, if ok { prop } else { NONE });
        }

        fn incr_step(
            &self,
            p: &xproto::PropertyNotifyEvent,
            incr: &mut HashMap<(Window, Atom), Incr>,
        ) {
            let key = (p.window, p.atom);
            incr.retain(|_, t| t.deadline > Instant::now());
            let Some(t) = incr.get_mut(&key) else { return };
            let end = (t.off + self.chunk).min(t.data.len());
            let _ = self.conn.change_property8(
                PropMode::REPLACE,
                p.window,
                p.atom,
                t.target,
                &t.data[t.off..end],
            );
            let _ = self.conn.flush();
            if t.off >= t.data.len() {
                incr.remove(&key); // potongan kosong barusan = akhir
            } else {
                t.off = end;
            }
        }

        fn xfixes(&self, n: &xfixes::SelectionNotifyEvent) {
            let mut st = lock(&self.sh.st);
            st.last_time = n.selection_timestamp;
            let ours_ack = st.expect.front() == Some(&n.owner);
            if n.owner == self.win || (n.owner == NONE && ours_ack) {
                // Tulisan/hapus kita sendiri: token sudah dinaikkan oleh pemanggilnya.
                if ours_ack {
                    st.expect.pop_front();
                }
                self.sh.cv.notify_all();
            } else {
                st.token += 1;
                st.offer = None;
            }
        }

        fn run(self) {
            let mut incr: HashMap<(Window, Atom), Incr> = HashMap::new();
            while let Ok(ev) = self.conn.wait_for_event() {
                if self.stop.load(Ordering::Acquire) {
                    break;
                }
                match ev {
                    Event::SelectionRequest(r) => self.request(r, &mut incr),
                    Event::XfixesSelectionNotify(n) if n.selection == self.a.clipboard => {
                        self.xfixes(&n)
                    }
                    Event::PropertyNotify(p) if p.state == Property::DELETE => {
                        self.incr_step(&p, &mut incr)
                    }
                    // Peminta INCR mati di tengah jalan: buang entrinya (tahan Arc isi penuh).
                    Event::DestroyNotify(d) => incr.retain(|(w, _), _| *w != d.window),
                    // SelectionClear diabaikan: XFixes melaporkan pergantian pemilik berurutan
                    // dengan tulisan kita, sedangkan SelectionClear basi dapat menghapus isi baru.
                    _ => {}
                }
                #[cfg(test)]
                self.sh.incr_len.store(incr.len(), Ordering::Release);
            }
            lock(&self.sh.st).dead = true;
            self.sh.cv.notify_all();
        }
    }

    // ------------------------------------------------------------ System

    pub struct System {
        profile: String,
        conn: Arc<RustConnection>,
        win: Window,
        a: Atoms,
        sh: Arc<Shared>,
        stop: Arc<AtomicBool>,
        reader: Reader,
        thread: Option<JoinHandle<()>>,
    }

    impl System {
        pub fn new(opts: &AdapterOpts) -> io::Result<System> {
            let reader = Reader::connect()?;
            let a = reader.a;
            let (conn, screen) = connect()?;
            let conn = Arc::new(conn);
            let win = input_only_window(&conn, screen)?;
            conn.xfixes_query_version(5, 0)
                .map_err(io_err)?
                .reply()
                .map_err(io_err)?;
            conn.xfixes_select_selection_input(
                win,
                a.clipboard,
                xfixes::SelectionEventMask::SET_SELECTION_OWNER
                    | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                    | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
            )
            .map_err(io_err)?
            .check()
            .map_err(io_err)?;
            let sh = Arc::new(Shared {
                st: Mutex::new(State {
                    token: 1,
                    last_time: 0,
                    offer: None,
                    expect: VecDeque::new(),
                    marker: true,
                    dead: false,
                }),
                cv: Condvar::new(),
                #[cfg(test)]
                incr_len: std::sync::atomic::AtomicUsize::new(0),
            });
            let stop = Arc::new(AtomicBool::new(false));
            let ctx = OwnerCtx {
                conn: conn.clone(),
                win,
                a,
                sh: sh.clone(),
                stop: stop.clone(),
                chunk: INCR_CHUNK.min(conn.maximum_request_bytes().saturating_sub(1024)),
            };
            let thread = std::thread::Builder::new()
                .name("tetituts-x11-clipboard".into())
                .spawn(move || ctx.run())?;
            Ok(System {
                profile: opts.profile.clone(),
                conn,
                win,
                a,
                sh,
                stop,
                reader,
                thread: Some(thread),
            })
        }

        fn token(&self) -> u64 {
            lock(&self.sh.st).token
        }

        /// Ambil alih seleksi dengan `offer` bila `token == expect` (lihat komentar kepala).
        fn own(&self, offer: Offer, expect: u64) -> Result<u64, ClipWriteError> {
            let mut st = lock(&self.sh.st);
            if st.dead {
                return Err(ClipWriteError::Io(io::ErrorKind::BrokenPipe.into()));
            }
            if st.token != expect {
                return Err(ClipWriteError::Changed);
            }
            let old = st.offer.replace(offer);
            let owner = (|| {
                self.conn
                    .set_selection_owner(self.win, self.a.clipboard, st.last_time)
                    .map_err(io_err)?
                    .check()
                    .map_err(io_err)?;
                Ok::<_, io::Error>(
                    self.conn
                        .get_selection_owner(self.a.clipboard)
                        .map_err(io_err)?
                        .reply()
                        .map_err(io_err)?
                        .owner,
                )
            })();
            match owner {
                Ok(o) if o == self.win => {}
                Ok(_) => {
                    st.offer = old; // pihak lain menyelip: server mengabaikan permintaan kita
                    return Err(ClipWriteError::Changed);
                }
                Err(e) => {
                    st.offer = old;
                    return Err(ClipWriteError::Io(e));
                }
            }
            st.token += 1;
            let token = st.token;
            self.await_ack(st, self.win);
            Ok(token)
        }

        /// Tunggu pemberitahuan XFixes atas perubahan kita (agar `last_time` mutakhir).
        fn await_ack(&self, mut st: MutexGuard<'_, State>, owner: Window) {
            st.expect.push_back(owner);
            let (mut st, res) = self
                .sh
                .cv
                .wait_timeout_while(st, ACK_TIMEOUT, |s| !s.expect.is_empty() && !s.dead)
                .unwrap_or_else(|e| e.into_inner());
            if res.timed_out() {
                st.expect.pop_back();
            }
        }

        #[cfg(test)]
        fn set_marker(&self, on: bool) {
            lock(&self.sh.st).marker = on;
        }
    }

    impl Drop for System {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            // Bangunkan utas yang menunggu event.
            let ev = xproto::ClientMessageEvent::new(32, self.win, self.a.prop, [0u32; 5]);
            let _ = self
                .conn
                .send_event(false, self.win, EventMask::NO_EVENT, ev);
            let _ = self.conn.flush();
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    impl ClipboardBackend for System {
        fn caps(&self) -> ClipCaps {
            ClipCaps {
                text: true,
                files: true,
            }
        }

        fn change_token(&self) -> u64 {
            self.token()
        }

        fn peek(&self) -> io::Result<ClipMeta> {
            // Token dibaca SEBELUM isi: bila seleksi berubah selama membaca, token sudah basi.
            let token = self.token();
            let atoms = self.reader.targets()?;
            Ok(meta(token, &self.a.names(&atoms)))
        }

        fn read(&self) -> io::Result<ClipRead> {
            let token = self.token();
            let atoms = self.reader.targets()?;
            let names = self.a.names(&atoms);
            let (kind, sensitive, ours) = classify(&names);
            let a = &self.a;
            let mut content = ClipContent::Empty;
            if matches!(kind, Some(ClipKind::Files { .. })) {
                let files = if names.contains(&URI_LIST) {
                    self.reader.convert(a.uri_list)?.map(|d| parse_uri_list(&d))
                } else {
                    None
                };
                let files = match files.filter(|f| !f.is_empty()) {
                    Some(f) => Some(f),
                    None if names.contains(&GNOME_FILES) => self
                        .reader
                        .convert(a.gnome)?
                        .map(|d| parse_gnome_files(&d))
                        .filter(|f| !f.is_empty()),
                    None => None,
                };
                if let Some(f) = files {
                    content = ClipContent::Files(f);
                }
            }
            if content == ClipContent::Empty && names.contains(&"UTF8_STRING") {
                if let Some(d) = self.reader.convert(a.utf8)? {
                    let s = String::from_utf8_lossy(&d).into_owned();
                    if !s.is_empty() {
                        content = ClipContent::Text(s);
                    }
                }
            }
            Ok(ClipRead {
                token,
                content,
                sensitive,
                ours,
            })
        }

        fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
            self.own(Offer::text(text, &self.profile), expect)
        }

        fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
            if paths.is_empty() {
                return Err(ClipWriteError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Clipboard: the file list is empty",
                )));
            }
            if let Some(p) = paths.iter().find(|p| !p.is_absolute()) {
                return Err(ClipWriteError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Clipboard: expected an absolute path: {}", p.display()),
                )));
            }
            self.own(Offer::files(paths, &self.profile), expect)
        }

        fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
            let mut st = lock(&self.sh.st);
            if st.dead {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            // Hanya isi kita sendiri yang boleh dihapus (paritas macOS: bertanda Tetituts).
            if st.token != token || st.offer.is_none() {
                return Ok(false);
            }
            let c = &self.conn;
            c.set_selection_owner(NONE, self.a.clipboard, st.last_time)
                .map_err(io_err)?
                .check()
                .map_err(io_err)?;
            let owner = c
                .get_selection_owner(self.a.clipboard)
                .map_err(io_err)?
                .reply()
                .map_err(io_err)?
                .owner;
            if owner != NONE {
                return Ok(false); // pihak lain menyelip
            }
            st.token += 1;
            st.offer = None;
            self.await_ack(st, NONE);
            Ok(true)
        }
    }

    // ------------------------------------------------------------ tes Xvfb

    #[cfg(test)]
    mod xvfb_tests {
        use super::*;

        /// Koneksi penahan selama proses tes: server X tanpa `-noreset` mereset diri saat klien
        /// terakhir putus, sehingga koneksi yang datang pada saat itu diputus ("Connection reset").
        static KEEPALIVE: std::sync::OnceLock<Option<RustConnection>> = std::sync::OnceLock::new();

        fn need_display() {
            assert!(
                std::env::var_os("DISPLAY").is_some(),
                "DISPLAY is unset: tes ini wajib dijalankan di Xvfb"
            );
            KEEPALIVE.get_or_init(|| connect().ok().map(|(c, _)| c));
        }

        fn reader() -> Reader {
            need_display();
            Reader::connect().expect("koneksi X")
        }

        fn sys(profile: &str) -> System {
            need_display();
            System::new(&AdapterOpts::new(profile)).expect("koneksi X")
        }

        fn wait_for(what: &str, f: impl Fn() -> bool) {
            let end = Instant::now() + Duration::from_secs(3);
            while !f() {
                assert!(Instant::now() < end, "timeout menunggu: {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// Klien X lain (koneksi terpisah) membaca seleksi sebagai teks.
        fn foreign_text(r: &Reader) -> Option<String> {
            r.convert(r.a.utf8)
                .unwrap()
                .map(|d| String::from_utf8(d).unwrap())
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_caps_and_empty_start() {
            let s = sys("tes");
            assert_eq!(
                s.caps(),
                ClipCaps {
                    text: true,
                    files: true
                }
            );
            assert!(s.change_token() >= 1);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_write_text_read_by_foreign_client_and_self() {
            let mut s = sys("tes");
            let r = reader();
            let text = "héllo 日本語 😀\nbaris dua";
            let t0 = s.change_token();
            let t1 = s.write_text(text, t0).unwrap();
            assert!(t1 > t0);
            assert_eq!(s.change_token(), t1);
            // Klien lain (ConvertSelection) membaca.
            assert_eq!(foreign_text(&r).as_deref(), Some(text));
            // TARGETS memuat penanda asal dan UTF8_STRING, bukan daftar berkas.
            let names = r.a.names(&r.targets().unwrap());
            assert!(names.contains(&"UTF8_STRING") && names.contains(&ORIGIN_TARGET));
            assert!(
                names.contains(&"TIMESTAMP"),
                "ICCCM: TARGETS memuat TIMESTAMP"
            );
            assert!(!names.contains(&URI_LIST));
            // Penanda berisi nama profil.
            let m = r.convert(r.a.marker).unwrap().unwrap();
            assert_eq!(m, b"tes");
            // Baca lewat adaptor sendiri.
            let m = s.peek().unwrap();
            assert_eq!(
                (m.token, m.kind, m.ours, m.sensitive),
                (t1, Some(ClipKind::Text { bytes: 0 }), true, false)
            );
            let rd = s.read().unwrap();
            assert_eq!(rd.content, ClipContent::Text(text.into()));
            assert!(rd.ours);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_foreign_owner_text_is_read_not_ours() {
            let mut a = sys("a");
            let mut b = sys("b");
            b.set_marker(false); // mensimulasikan pemilik non-Tetituts
            let t = b.change_token();
            b.write_text("dari klien lain", t).unwrap();
            wait_for("token a naik", || a.change_token() > 1);
            let rd = a.read().unwrap();
            assert_eq!(rd.content, ClipContent::Text("dari klien lain".into()));
            assert!(!rd.ours, "tanpa penanda asal");
            // Tulis dari a sekarang bersyarat pada token terbaru.
            let ta = a.change_token();
            a.write_text("balasan", ta).unwrap();
            wait_for("token b berubah", || b.change_token() > t + 1);
            assert_eq!(
                b.read().unwrap().content,
                ClipContent::Text("balasan".into())
            );
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_files_roundtrip() {
            let mut s = sys("tes");
            let r = reader();
            let paths = vec![
                PathBuf::from("/tmp/ada spasi/é日本.txt"),
                PathBuf::from("/tmp/100%/a#b?c.bin"),
                PathBuf::from("/tmp/biasa.txt"),
            ];
            let t0 = s.change_token();
            let t1 = s.write_files(&paths, t0).unwrap();
            let m = s.peek().unwrap();
            assert_eq!(m.token, t1);
            assert!(matches!(m.kind, Some(ClipKind::Files { .. })) && m.ours);
            let rd = s.read().unwrap();
            assert_eq!(rd.content, ClipContent::Files(paths.clone()));
            // Klien lain melihat kedua format berkas, bukan teks.
            let names = r.a.names(&r.targets().unwrap());
            assert!(names.contains(&URI_LIST) && names.contains(&GNOME_FILES));
            assert!(!names.contains(&"UTF8_STRING"));
            let uri = r.convert(r.a.uri_list).unwrap().unwrap();
            assert_eq!(uri, encode_uri_list(&paths).into_bytes());
            assert!(uri.ends_with(b"\r\n"));
            let g = r.convert(r.a.gnome).unwrap().unwrap();
            assert!(g.starts_with(b"copy\nfile:///tmp/ada%20spasi/"));
            assert_eq!(parse_gnome_files(&g), paths);
            // Daftar kosong dan path relatif ditolak tanpa menyentuh seleksi.
            assert!(matches!(s.write_files(&[], t1), Err(ClipWriteError::Io(_))));
            assert!(matches!(
                s.write_files(&[PathBuf::from("rel/x")], t1),
                Err(ClipWriteError::Io(_))
            ));
            assert_eq!(s.change_token(), t1);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_token_bumps_on_foreign_take_and_conditional_write_refused() {
            let mut a = sys("a");
            let mut b = sys("b");
            let ta = a.change_token();
            let ta1 = a.write_text("A", ta).unwrap();
            // Klien lain mengambil seleksi: token a naik (XFixes) dan isi a dilepas.
            let tb = b.change_token();
            b.write_text("B", tb).unwrap();
            wait_for("token a naik", || a.change_token() > ta1);
            let ta2 = a.change_token();
            // Tulis dengan token basi ditolak, seleksi tak berubah.
            assert!(matches!(
                a.write_text("basi", ta1),
                Err(ClipWriteError::Changed)
            ));
            assert!(matches!(
                a.write_files(&[PathBuf::from("/tmp/x")], ta1),
                Err(ClipWriteError::Changed)
            ));
            assert_eq!(a.change_token(), ta2);
            assert_eq!(a.read().unwrap().content, ClipContent::Text("B".into()));
            // Dengan token terkini berhasil; token monoton.
            let ta3 = a.write_text("A2", ta2).unwrap();
            assert!(ta3 > ta2);
            wait_for("b melihat perubahan", || b.change_token() > tb + 1);
            assert_eq!(b.read().unwrap().content, ClipContent::Text("A2".into()));
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_server_arbitrates_stale_timestamp() {
            // Pihak lain menyelip SEBELUM utas kita memproses pemberitahuannya: token masih sama,
            // tetapi stempel server menolak permintaan kita.
            let mut a = sys("a");
            let (conn, screen) = connect().unwrap();
            let win = input_only_window(&conn, screen).unwrap();
            let t0 = a.change_token();
            let t1 = a.write_text("A", t0).unwrap();
            // Tahan lock sehingga utas pemilik tak bisa memproses XFixes selagi kita menyelip.
            // Stempel X beresolusi ms: tunggu agar stempel penyelip pasti lebih baru.
            std::thread::sleep(Duration::from_millis(20));
            let hold = lock(&a.sh.st);
            conn.set_selection_owner(win, a.a.clipboard, CURRENT_TIME)
                .unwrap()
                .check()
                .unwrap();
            conn.get_selection_owner(a.a.clipboard)
                .unwrap()
                .reply()
                .unwrap();
            drop(hold);
            let res = a.write_text("basi", t1);
            // Utas mungkin sempat menaikkan token (Changed oleh token) atau belum (Changed oleh server).
            assert!(matches!(res, Err(ClipWriteError::Changed)), "{res:?}");
            wait_for("token naik", || a.change_token() > t1);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_clear_if_token() {
            let mut a = sys("a");
            let t0 = a.change_token();
            let t1 = a.write_text("rahasia kita", t0).unwrap();
            assert!(!a.clear_if_token(t0).unwrap(), "token basi tak menghapus");
            assert!(a.clear_if_token(t1).unwrap());
            assert!(a.change_token() > t1);
            let m = a.peek().unwrap();
            assert_eq!(m.kind, None);
            assert_eq!(a.read().unwrap().content, ClipContent::Empty);
            // Tak ada isi kita lagi: tak ada yang dihapus.
            assert!(!a.clear_if_token(a.change_token()).unwrap());
            // Isi pihak lain tidak dihapus.
            let mut b = sys("b");
            let tb = b.change_token();
            b.write_text("milik b", tb).unwrap();
            wait_for("a melihat b", || {
                a.peek().map(|m| m.kind.is_some()).unwrap_or(false)
            });
            assert!(!a.clear_if_token(a.change_token()).unwrap());
            assert_eq!(
                b.read().unwrap().content,
                ClipContent::Text("milik b".into())
            );
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_large_text_uses_incr_both_directions() {
            let mut a = sys("a");
            let r = reader();
            let big: String = "Aé日😀 0123456789\n".repeat(150_000); // ~3,6 MB > INCR_CHUNK
            assert!(big.len() > 2 * INCR_CHUNK);
            let t = a.change_token();
            a.write_text(&big, t).unwrap();
            // Pembaca (klien lain) menerima INCR dari pemilik kita.
            assert_eq!(foreign_text(&r).as_deref(), Some(big.as_str()));
            // Dan adaptor membaca balik lewat jalur yang sama.
            assert_eq!(a.read().unwrap().content, ClipContent::Text(big));
            // Permintaan lain setelah INCR tetap terlayani.
            assert!(r.targets().unwrap().len() >= 3);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_timestamp_target_returns_ownership_time() {
            let mut a = sys("a");
            let r = reader();
            let t = a.change_token();
            a.write_text("x", t).unwrap();
            let stamp = lock(&a.sh.st).last_time;
            assert_ne!(stamp, 0, "stempel kepemilikan dicatat dari XFixes");
            let d = r
                .convert(r.a.timestamp)
                .unwrap()
                .expect("TIMESTAMP dilayani");
            assert_eq!(d, stamp.to_ne_bytes());
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_incr_entry_dropped_when_requestor_dies() {
            let mut a = sys("a");
            let t = a.change_token();
            a.write_text(&"x".repeat(2 * INCR_CHUNK), t).unwrap();
            let r = reader();
            r.conn
                .convert_selection(r.win, r.a.clipboard, r.a.utf8, r.a.prop, CURRENT_TIME)
                .unwrap();
            r.conn.flush().unwrap();
            let win = r.win;
            let ev = r
                .wait_event(
                    Instant::now() + CONVERT_TIMEOUT,
                    |e| matches!(e, Event::SelectionNotify(n) if n.requestor == win),
                )
                .unwrap();
            assert!(matches!(ev, Event::SelectionNotify(n) if n.property != NONE));
            let n = || a.sh.incr_len.load(Ordering::Acquire);
            wait_for("entri INCR tercatat", || n() == 1);
            // Peminta mati tanpa pernah menghapus properti.
            drop(r);
            wait_for("entri INCR dibuang", || n() == 0);
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_unknown_target_refused_and_empty_selection() {
            let mut a = sys("a");
            let r = reader();
            // Seleksi kosong (atau milik sisa tes lain): kosongkan dulu lewat tulis lalu hapus.
            let t = a.change_token();
            let t = a.write_text("x", t).unwrap();
            assert!(a.clear_if_token(t).unwrap());
            assert_eq!(r.convert(r.a.utf8).unwrap(), None);
            assert_eq!(a.peek().unwrap().kind, None);
            let t = a.change_token();
            a.write_text("x", t).unwrap();
            let png = r
                .conn
                .intern_atom(false, b"image/png")
                .unwrap()
                .reply()
                .unwrap()
                .atom;
            assert_eq!(r.convert(png).unwrap(), None, "target tak dikenal ditolak");
        }

        #[test]
        #[ignore = "butuh server X: platform/linux/tests/xvfb/jalankan.sh"]
        fn xvfb_clipboard_drop_releases_selection() {
            let r = reader();
            {
                let mut a = sys("a");
                let t = a.change_token();
                a.write_text("sementara", t).unwrap();
                assert!(foreign_text(&r).is_some());
            }
            // pemilik hilang -> isi hilang.
            assert_eq!(r.convert(r.a.utf8).unwrap(), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn encode_escapes_everything_but_unreserved() {
        assert_eq!(
            encode_uri(&p("/tmp/a b/é.txt")),
            "file:///tmp/a%20b/%C3%A9.txt"
        );
        assert_eq!(
            encode_uri(&p("/tmp/100%/a#b?c")),
            "file:///tmp/100%25/a%23b%3Fc"
        );
        assert_eq!(encode_uri(&p("/x/~y_z-1.0")), "file:///x/~y_z-1.0");
    }

    #[test]
    fn uri_list_is_crlf_terminated_and_gnome_has_copy_header() {
        let v = vec![p("/a"), p("/b c")];
        assert_eq!(encode_uri_list(&v), "file:///a\r\nfile:///b%20c\r\n");
        assert_eq!(encode_gnome_files(&v), "copy\nfile:///a\nfile:///b%20c");
    }

    #[test]
    fn roundtrip_odd_names() {
        let v = vec![
            p("/tmp/ada spasi/é日本😀.txt"),
            p("/tmp/%25 literal/100%"),
            p("/tmp/a#b?c&d=e;f"),
            p("/tmp/dengan\ttab"),
            p("/"),
        ];
        assert_eq!(parse_uri_list(encode_uri_list(&v).as_bytes()), v);
        assert_eq!(parse_gnome_files(encode_gnome_files(&v).as_bytes()), v);
    }

    #[cfg(unix)]
    #[test]
    fn roundtrip_non_utf8_path() {
        use std::os::unix::ffi::OsStringExt;
        let raw = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/\xff\xfe.bin".to_vec()));
        assert_eq!(encode_uri(&raw), "file:///tmp/%FF%FE.bin");
        assert_eq!(
            parse_uri_list(encode_uri_list(std::slice::from_ref(&raw)).as_bytes()),
            vec![raw]
        );
    }

    #[test]
    fn parse_accepts_lf_comments_blank_and_hosts() {
        let d = b"# komentar\r\n\r\nfile:///a\nfile://localhost/b%20c\r\nFILE:///d\r\nfile:/e\r\n";
        assert_eq!(
            parse_uri_list(d),
            vec![p("/a"), p("/b c"), p("/d"), p("/e")]
        );
    }

    #[test]
    fn parse_ignores_non_file_remote_host_and_junk() {
        let d = b"http://example.com/x\r\nfile://host.lain/x\r\nftp://a/b\r\nfile:rel\r\nfile://\r\nfile:\r\n/abs/tanpa/skema\r\nfile:///ok\r\n";
        assert_eq!(parse_uri_list(d), vec![p("/ok")]);
        assert!(parse_uri_list(b"").is_empty());
        assert!(parse_uri_list(b"\r\n\r\n").is_empty());
    }

    #[test]
    fn percent_decode_rejects_broken_sequences() {
        for bad in [
            "file:///a%zzb",
            "file:///a%",
            "file:///a%4",
            "file:///a%00b",
            "file:///a?b",
        ] {
            assert!(parse_uri_list(bad.as_bytes()).is_empty());
        }
        assert_eq!(parse_uri_list(b"file:///a%41%62"), vec![p("/aAb")]);
        assert_eq!(parse_uri_list(b"file:///%25"), vec![p("/%")]);
    }

    #[test]
    fn gnome_parse_accepts_cut_and_bare_lists() {
        assert_eq!(
            parse_gnome_files(b"cut\nfile:///a\nfile:///b"),
            vec![p("/a"), p("/b")]
        );
        assert_eq!(parse_gnome_files(b"copy\r\nfile:///a"), vec![p("/a")]);
        assert_eq!(
            parse_gnome_files(b"file:///a\nfile:///b"),
            vec![p("/a"), p("/b")]
        );
        assert!(parse_gnome_files(b"copy").is_empty());
        assert!(parse_gnome_files(b"").is_empty());
    }

    #[test]
    fn classify_prefers_files_over_text() {
        let k = |t: &[&str]| classify(t).0;
        assert_eq!(k(&[]), None);
        assert_eq!(k(&["TARGETS"]), None);
        assert_eq!(k(&["UTF8_STRING"]), Some(ClipKind::Text { bytes: 0 }));
        assert_eq!(k(&[URI_LIST]), Some(ClipKind::Files { count: 0, total: 0 }));
        assert_eq!(
            k(&[GNOME_FILES]),
            Some(ClipKind::Files { count: 0, total: 0 })
        );
        assert_eq!(
            k(&["UTF8_STRING", URI_LIST, GNOME_FILES]),
            Some(ClipKind::Files { count: 0, total: 0 })
        );
    }

    #[test]
    fn classify_flags_sensitive_and_ours() {
        assert_eq!(
            classify(&["UTF8_STRING"]),
            (Some(ClipKind::Text { bytes: 0 }), false, false)
        );
        let (_, sensitive, ours) = classify(&["UTF8_STRING", SECRET_HINT, ORIGIN_TARGET]);
        assert!(sensitive && ours);
        let m = meta(7, &[ORIGIN_TARGET]);
        assert_eq!((m.token, m.kind, m.ours), (7, None, true));
    }
}
