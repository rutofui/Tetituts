//! Simulator murni WS-14: beberapa simpul `ClipSync` + `MemoryClipboard`.
//!
//! Murni (tanpa `net`, tanpa thread, tanpa jam dinding): pesan dan operasi OS
//! diantrekan sebagai [`Event`] dan baru diproses ketika tes memanggil
//! [`Sim::run`], [`Sim::step`] atau [`Sim::step_where`], sehingga tes dapat
//! mengatur urutan kejadian (balapan, keterlambatan, pembuangan). Aksi
//! pengguna (`copy_text`, `focus`, `send_to`, ...) berjalan seketika dan hanya
//! menaruh keluarannya di antrean.
//!
//! Dicatat untuk pemeriksaan: setiap [`Output`] per simpul, setiap pesan
//! terkirim ([`Sent`]), pembatalan berkas, token yang dilepas, status, dan log
//! `Debug` seluruhnya ([`Sim::debug_dump`]) untuk uji privasi.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::clipboard::{ClipHandle, MemoryClipboard};
use crate::clip_sync::{
    redacted, ClipSync, ClipboardStatus, Endpoint, Env, Output, PeerInfo, PublishFailure, Role,
    SendError,
};
use crate::ports::{ClipCaps, ClipContent, ClipWriteError, ClipboardBackend};
use crate::proto::{DeviceId, FocusView, LeasePurpose, Message, OfferId, Perms};

pub type NodeId = usize;

/// Izin klip penuh dua arah.
pub fn full_perms() -> Perms {
    Perms {
        clip_read: true,
        clip_write: true,
        ..Perms::default()
    }
}

pub enum Event {
    Msg {
        from: NodeId,
        to: NodeId,
        msg: Message,
    },
    Read {
        node: NodeId,
        version: u64,
    },
    Publish {
        node: NodeId,
        publication: crate::clipboard::Publication,
    },
    NeedFiles {
        node: NodeId,
        source: Endpoint,
        version: u64,
        dst: Endpoint,
    },
    FilesReady {
        node: NodeId,
        from: DeviceId,
        offer: OfferId,
    },
    /// Pemantau clipboard: `peek` lalu `on_local_change`.
    Watch {
        node: NodeId,
    },
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::Msg { from, to, msg } => {
                write!(
                    f,
                    "Msg {{ from: {from}, to: {to}, msg: {} }}",
                    redacted(msg)
                )
            }
            Event::Read { node, version } => {
                write!(f, "Read {{ node: {node}, version: {version} }}")
            }
            Event::Publish { node, publication } => {
                write!(
                    f,
                    "Publish {{ node: {node}, publication: {publication:?} }}"
                )
            }
            Event::NeedFiles {
                node,
                source,
                version,
                dst,
            } => write!(
                f,
                "NeedFiles {{ node: {node}, source: {source:?}, version: {version}, dst: {dst:?} }}"
            ),
            Event::FilesReady { node, from, offer } => {
                write!(
                    f,
                    "FilesReady {{ node: {node}, from: {from:?}, offer: {offer:?} }}"
                )
            }
            Event::Watch { node } => write!(f, "Watch {{ node: {node} }}"),
        }
    }
}

/// Pesan yang pernah dikirim (sudah diantrekan), berurutan.
#[derive(Clone, Debug)]
pub struct Sent {
    pub from: NodeId,
    pub to: NodeId,
    pub msg: SentMsg,
}

/// Pesan terkirim; `Debug` menyensor teks.
#[derive(Clone)]
pub struct SentMsg(pub Message);

impl std::fmt::Debug for SentMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&redacted(&self.0))
    }
}

pub struct Node {
    pub id: DeviceId,
    pub name: String,
    pub sync: ClipSync,
    pub clip: MemoryClipboard,
    pub handle: ClipHandle,
    pub caps: ClipCaps,
    /// Semua `Output` yang pernah dikeluarkan simpul ini.
    pub outputs: Vec<Output>,
    pub statuses: Vec<ClipboardStatus>,
    pub released: Vec<u64>,
    pub cancelled: Vec<(Endpoint, OfferId)>,
}

struct Link {
    hub: NodeId,
    target: NodeId,
    hub_mine: Perms,
    target_mine: Perms,
    session: u64,
    /// Kedua sisi mengiklankan `Caps::CLIP_MESH`.
    mesh: bool,
    /// Tanpa pengendali: kedua sisi melihat lawannya sebagai `Role::Target`.
    flat: bool,
}

pub struct Sim {
    pub nodes: Vec<Node>,
    pub events: VecDeque<Event>,
    pub sent: Vec<Sent>,
    pub now: Instant,
    /// Bila true, `FilesReady` tidak dijadwalkan otomatis.
    pub hold_files: bool,
    /// Tautan yang dibuat selagi true mengiklankan `Caps::CLIP_MESH`.
    pub mesh: bool,
    pub debug_log: Vec<String>,
    links: Vec<Link>,
    next_session: u64,
    next_offer: u64,
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}

impl Sim {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            events: VecDeque::new(),
            sent: Vec::new(),
            now: Instant::now(),
            hold_files: false,
            mesh: false,
            debug_log: Vec::new(),
            links: Vec::new(),
            next_session: 100,
            next_offer: 0,
        }
    }

    pub fn add(&mut self, name: &str) -> NodeId {
        self.add_with_caps(
            name,
            ClipCaps {
                text: true,
                files: true,
            },
        )
    }

    pub fn add_with_caps(&mut self, name: &str, caps: ClipCaps) -> NodeId {
        let n = self.nodes.len();
        let id = [n as u8 + 1; 32];
        let (clip, handle) = MemoryClipboard::pair();
        handle.set_caps(caps);
        let mut sync = ClipSync::new(id, name.to_owned(), caps);
        sync.prime(clip.peek().expect("peek"));
        self.nodes.push(Node {
            id,
            name: name.to_owned(),
            sync,
            clip,
            handle,
            caps,
            outputs: Vec::new(),
            statuses: Vec::new(),
            released: Vec::new(),
            cancelled: Vec::new(),
        });
        n
    }

    pub fn id(&self, n: NodeId) -> DeviceId {
        self.nodes[n].id
    }

    pub fn index_of(&self, id: DeviceId) -> NodeId {
        self.nodes
            .iter()
            .position(|n| n.id == id)
            .expect("simpul dikenal")
    }

    fn env(&self, n: NodeId) -> Env {
        Env {
            now: self.now,
            token: self.nodes[n].clip.change_token(),
        }
    }

    // ------------------------------------------------------------ topologi

    pub fn link(&mut self, hub: NodeId, target: NodeId) {
        self.link_with(hub, target, full_perms(), full_perms());
    }

    /// `hub_mine`: izin hub untuk target; `target_mine`: izin target untuk hub.
    pub fn link_with(&mut self, hub: NodeId, target: NodeId, hub_mine: Perms, target_mine: Perms) {
        self.next_session += 1;
        let session = self.next_session;
        self.links.push(Link {
            hub,
            target,
            hub_mine,
            target_mine,
            session,
            mesh: self.mesh,
            flat: false,
        });
        self.peer_up_pair(self.links.len() - 1);
    }

    /// Dua perangkat setara tanpa pengendali, keduanya mesh, izin penuh.
    pub fn link_mesh(&mut self, a: NodeId, b: NodeId) {
        self.next_session += 1;
        self.links.push(Link {
            hub: a,
            target: b,
            hub_mine: full_perms(),
            target_mine: full_perms(),
            session: self.next_session,
            mesh: true,
            flat: true,
        });
        self.peer_up_pair(self.links.len() - 1);
    }

    fn peer_up_pair(&mut self, idx: usize) {
        let (hub, target, hm, tm, session, mesh, flat) = {
            let l = &self.links[idx];
            (
                l.hub,
                l.target,
                l.hub_mine,
                l.target_mine,
                l.session,
                l.mesh,
                l.flat,
            )
        };
        let extra = if mesh {
            crate::proto::Caps::CLIP_MESH
        } else {
            crate::proto::Caps::empty()
        };
        let (hid, tid) = (self.id(hub), self.id(target));
        let (hname, tname) = (
            self.nodes[hub].name.clone(),
            self.nodes[target].name.clone(),
        );
        let (hcaps, tcaps) = (self.nodes[hub].caps, self.nodes[target].caps);
        let info_h = PeerInfo {
            name: tname,
            role: Role::Target,
            session,
            mine: hm,
            theirs: tm,
            caps: ClipSync::hello_caps(tcaps) | extra,
        };
        let info_t = PeerInfo {
            name: hname,
            role: if flat { Role::Target } else { Role::Controller },
            session,
            mine: tm,
            theirs: hm,
            caps: ClipSync::hello_caps(hcaps) | extra,
        };
        if !flat {
            self.nodes[hub].sync.set_controller(true);
        }
        let env = self.env(hub);
        let o = self.nodes[hub].sync.peer_up(tid, info_h, env);
        self.emit(hub, o);
        let env = self.env(target);
        let o = self.nodes[target].sync.peer_up(hid, info_t, env);
        self.emit(target, o);
    }

    fn link_index(&self, hub: NodeId, target: NodeId) -> usize {
        self.links
            .iter()
            .position(|l| l.hub == hub && l.target == target)
            .expect("tautan dikenal")
    }

    /// Putus lalu sambung lagi dengan generasi sesi baru. Antrean kejadian tidak disentuh.
    pub fn relink(&mut self, hub: NodeId, target: NodeId) {
        let idx = self.link_index(hub, target);
        self.peer_down_pair(idx);
        self.next_session += 1;
        self.links[idx].session = self.next_session;
        self.peer_up_pair(idx);
    }

    fn peer_down_pair(&mut self, idx: usize) {
        let (hub, target) = (self.links[idx].hub, self.links[idx].target);
        let (hid, tid) = (self.id(hub), self.id(target));
        let env = self.env(hub);
        let o = self.nodes[hub].sync.peer_down(tid, env);
        self.emit(hub, o);
        let env = self.env(target);
        let o = self.nodes[target].sync.peer_down(hid, env);
        self.emit(target, o);
    }

    /// Mulai ulang proses `node`: `ClipSync` baru (keadaan hilang), clipboard OS tetap,
    /// lalu semua tautannya disambung ulang dengan sesi baru.
    pub fn restart(&mut self, node: NodeId) {
        let (id, name, caps) = {
            let n = &self.nodes[node];
            (n.id, n.name.clone(), n.caps)
        };
        let idxs: Vec<usize> = (0..self.links.len())
            .filter(|&i| self.links[i].hub == node || self.links[i].target == node)
            .collect();
        for &i in &idxs {
            let (hub, target) = (self.links[i].hub, self.links[i].target);
            let other = if hub == node { target } else { hub };
            let env = self.env(other);
            let o = self.nodes[other].sync.peer_down(id, env);
            self.emit(other, o);
        }
        let mut sync = ClipSync::new(id, name, caps);
        sync.prime(self.nodes[node].clip.peek().expect("peek"));
        self.nodes[node].sync = sync;
        for i in idxs {
            self.next_session += 1;
            self.links[i].session = self.next_session;
            self.peer_up_pair(i);
        }
    }

    /// Ubah izin pasangan (hub_mine/target_mine) dan beri tahu kedua sisi.
    pub fn set_perms(&mut self, hub: NodeId, target: NodeId, hub_mine: Perms, target_mine: Perms) {
        let idx = self.link_index(hub, target);
        self.links[idx].hub_mine = hub_mine;
        self.links[idx].target_mine = target_mine;
        let (hid, tid) = (self.id(hub), self.id(target));
        let env = self.env(hub);
        let o = self.nodes[hub]
            .sync
            .peer_updated(tid, hub_mine, target_mine, env);
        self.emit(hub, o);
        let env = self.env(target);
        let o = self.nodes[target]
            .sync
            .peer_updated(hid, target_mine, hub_mine, env);
        self.emit(target, o);
    }

    // ------------------------------------------------------------ aksi pengguna dan engine

    pub fn copy_text(&mut self, n: NodeId, text: &str) {
        self.nodes[n].handle.external_set_text(text);
        self.notify(n);
    }

    pub fn copy_files(&mut self, n: NodeId, paths: Vec<PathBuf>) {
        self.nodes[n].handle.external_set_files(paths);
        self.notify(n);
    }

    /// Pemantau melaporkan perubahan clipboard `n` (hanya bila token berubah).
    pub fn notify(&mut self, n: NodeId) {
        let meta = self.nodes[n].clip.peek().expect("peek");
        let env = self.env(n);
        let o = self.nodes[n].sync.on_local_change(meta, env);
        self.emit(n, o);
    }

    pub fn focus(&mut self, hub: NodeId, view: FocusView) {
        let env = self.env(hub);
        let o = self.nodes[hub].sync.on_focus_changed(view, env);
        self.emit(hub, o);
    }

    /// `target`: lease aktif dari `controller` (None = tidak ada).
    pub fn lease(&mut self, target: NodeId, active: Option<(NodeId, LeasePurpose)>) {
        let a = active.map(|(c, p)| (self.id(c), p));
        let env = self.env(target);
        let o = self.nodes[target].sync.on_target_lease_changed(a, env);
        self.emit(target, o);
    }

    pub fn send_to(&mut self, hub: NodeId, peer: NodeId) -> Result<(), SendError> {
        let env = self.env(hub);
        let pid = self.id(peer);
        match self.nodes[hub].sync.send_to(pid, env) {
            Ok(o) => {
                self.emit(hub, o);
                Ok(())
            }
            Err(e) => {
                self.debug_log.push(format!("{e:?}"));
                Err(e)
            }
        }
    }

    pub fn pause(&mut self, n: NodeId, paused: bool) {
        let env = self.env(n);
        let o = self.nodes[n].sync.set_paused(paused, env);
        self.emit(n, o);
    }

    pub fn revoke(&mut self, n: NodeId, peer: NodeId) {
        let env = self.env(n);
        let pid = self.id(peer);
        let o = self.nodes[n].sync.revoke(pid, env);
        self.emit(n, o);
    }

    pub fn advance(&mut self, d: Duration) {
        self.now += d;
    }

    pub fn tick(&mut self, n: NodeId) {
        let env = self.env(n);
        let o = self.nodes[n].sync.tick(env);
        self.emit(n, o);
    }

    // ------------------------------------------------------------ mesin kejadian

    /// Catat keluaran `node` dan ubah menjadi kejadian.
    pub fn emit(&mut self, node: NodeId, outs: Vec<Output>) {
        for o in outs {
            self.debug_log.push(format!("{o:?}"));
            self.nodes[node].outputs.push(o.clone());
            match o {
                Output::Send(to_id, msg) => {
                    let to = self.index_of(to_id);
                    self.sent.push(Sent {
                        from: node,
                        to,
                        msg: SentMsg(msg.clone()),
                    });
                    self.events.push_back(Event::Msg {
                        from: node,
                        to,
                        msg,
                    });
                }
                Output::ReadLocal { version } => {
                    self.events.push_back(Event::Read { node, version })
                }
                Output::Publish(publication) => {
                    self.events.push_back(Event::Publish { node, publication })
                }
                Output::NeedFiles {
                    source,
                    version,
                    dst,
                } => self.events.push_back(Event::NeedFiles {
                    node,
                    source,
                    version,
                    dst,
                }),
                Output::CancelFiles { peer, offer } => {
                    self.nodes[node].cancelled.push((peer, offer))
                }
                Output::Release { token } => {
                    self.nodes[node].released.push(token);
                    let _ = self.nodes[node].clip.clear_if_token(token);
                    self.events.push_back(Event::Watch { node });
                }
                Output::Status(s) => self.nodes[node].statuses.push(s),
            }
        }
    }

    /// Proses satu kejadian terdepan; false bila antrean kosong.
    pub fn step(&mut self) -> bool {
        match self.events.pop_front() {
            Some(e) => {
                self.process(e);
                true
            }
            None => false,
        }
    }

    /// Proses kejadian pertama yang cocok `pred`; false bila tidak ada.
    pub fn step_where(&mut self, pred: impl Fn(&Event) -> bool) -> bool {
        match self.events.iter().position(pred) {
            Some(i) => {
                let e = self.events.remove(i).expect("indeks sah");
                self.process(e);
                true
            }
            None => false,
        }
    }

    /// Buang semua kejadian yang cocok (jaringan menjatuhkan paket); kembalikan jumlahnya.
    pub fn drop_where(&mut self, pred: impl Fn(&Event) -> bool) -> usize {
        let before = self.events.len();
        self.events.retain(|e| !pred(e));
        before - self.events.len()
    }

    /// Jalankan sampai antrean kosong (dengan batas pengaman).
    pub fn run(&mut self) {
        let mut guard = 0;
        while self.step() {
            guard += 1;
            assert!(guard < 10_000, "simulator tidak berhenti (lingkaran?)");
        }
    }

    fn process(&mut self, e: Event) {
        match e {
            Event::Msg { from, to, msg } => {
                let fid = self.id(from);
                let env = self.env(to);
                let o = self.nodes[to].sync.on_message(fid, &msg, env);
                self.emit(to, o);
                if let Message::ClipOffer {
                    payload: crate::proto::ClipPayload::Files { offer },
                    ..
                } = &msg
                {
                    if !self.hold_files && self.nodes[to].sync.expects_files(fid, *offer) {
                        self.events.push_back(Event::FilesReady {
                            node: to,
                            from: fid,
                            offer: *offer,
                        });
                    }
                }
            }
            Event::Read { node, version } => {
                let read = self.nodes[node].clip.read().expect("read");
                let env = self.env(node);
                let o = self.nodes[node].sync.on_local_read(version, read, env);
                self.emit(node, o);
            }
            Event::Publish { node, publication } => {
                let result = self.write(node, &publication);
                let env = self.env(node);
                let o = self.nodes[node]
                    .sync
                    .publish_result(publication.prepared, result, env);
                self.emit(node, o);
                self.events.push_back(Event::Watch { node });
            }
            Event::NeedFiles {
                node,
                source,
                version,
                dst,
            } => {
                self.next_offer += 1;
                let mut offer = [0u8; 16];
                offer[..8].copy_from_slice(&self.next_offer.to_be_bytes());
                let env = self.env(node);
                let o = self.nodes[node]
                    .sync
                    .files_offered(dst, source, version, offer, env);
                self.emit(node, o);
                if let (Endpoint::Local, Endpoint::Peer(s)) = (dst, source) {
                    if !self.hold_files && self.nodes[node].sync.expects_files(s, offer) {
                        self.events.push_back(Event::FilesReady {
                            node,
                            from: s,
                            offer,
                        });
                    }
                }
            }
            Event::FilesReady { node, from, offer } => {
                let env = self.env(node);
                let o = self.nodes[node].sync.files_ready(from, offer, env);
                self.emit(node, o);
            }
            Event::Watch { node } => self.notify(node),
        }
    }

    fn write(
        &mut self,
        node: NodeId,
        p: &crate::clipboard::Publication,
    ) -> Result<u64, PublishFailure> {
        let clip = &mut self.nodes[node].clip;
        let r = match &p.payload {
            crate::clipboard::Payload::Text(t) => clip.write_text(t, p.expect_token),
            crate::clipboard::Payload::Files(offer) => {
                let path = PathBuf::from(format!(
                    "/sim/{}",
                    offer[0..8]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                ));
                clip.write_files(&[path], p.expect_token)
            }
        };
        match r {
            Ok(t) => Ok(t),
            Err(ClipWriteError::Changed) => Err(PublishFailure::Changed),
            Err(ClipWriteError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                Err(PublishFailure::Busy)
            }
            Err(ClipWriteError::Io(_)) => Err(PublishFailure::Failed),
        }
    }

    // ------------------------------------------------------------ pemeriksaan

    /// Teks clipboard OS `n` saat ini (None bila bukan teks).
    pub fn text(&self, n: NodeId) -> Option<String> {
        match self.nodes[n].handle.content() {
            ClipContent::Text(t) => Some(t),
            _ => None,
        }
    }

    /// Jumlah pesan terkirim dari `from` ke `to` yang cocok `pred`.
    pub fn count_sent(&self, from: NodeId, to: NodeId, pred: impl Fn(&Message) -> bool) -> usize {
        self.sent
            .iter()
            .filter(|s| s.from == from && s.to == to && pred(&s.msg.0))
            .count()
    }

    /// Jumlah semua pesan terkirim yang cocok `pred` (tanpa melihat arah).
    pub fn count_all(&self, pred: impl Fn(&Message) -> bool) -> usize {
        self.sent.iter().filter(|s| pred(&s.msg.0)).count()
    }

    /// Semua pesan yang diterima `to` dari siapa pun.
    pub fn sent_to(&self, to: NodeId) -> Vec<&Message> {
        self.sent
            .iter()
            .filter(|s| s.to == to)
            .map(|s| &s.msg.0)
            .collect()
    }

    /// Debug seluruh log (keluaran, galat, kejadian tersisa) untuk pencarian rahasia.
    pub fn debug_dump(&self) -> Vec<String> {
        let mut v = self.debug_log.clone();
        v.extend(self.sent.iter().map(|s| format!("{s:?}")));
        v.extend(self.events.iter().map(|e| format!("{e:?}")));
        for n in &self.nodes {
            v.push(format!("{:?}", n.sync));
            v.extend(n.outputs.iter().map(|o| format!("{o:?}")));
        }
        v
    }
}
