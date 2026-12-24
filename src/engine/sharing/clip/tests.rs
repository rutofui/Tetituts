use super::*;
use crate::engine::api::DataDialer;
use crate::engine::api::HookHost;
use crate::engine::api::JobTx;
use crate::link::{ControlBinding, SendError as LinkSendError};
use crate::ports::ClipboardBackend;
use crate::proto::RouteClass;
use crate::proto::{ClipPayload, Origin};
use crate::testkit::{ClipHandle, MemoryClipboard};

const ME: DeviceId = [1; 32];
const HUB: DeviceId = [2; 32];
const T1: DeviceId = [3; 32];
const T2: DeviceId = [4; 32];
const SECRET: &str = "kata-sandi-rahasia-12345";

struct TestClipboard {
    inner: MemoryClipboard,
    first_peek_busy: std::cell::Cell<bool>,
    replace_during_read: std::cell::Cell<bool>,
    read_error: Option<io::ErrorKind>,
    write_busy: bool,
}

impl ClipboardBackend for TestClipboard {
    fn caps(&self) -> crate::ports::ClipCaps {
        self.inner.caps()
    }
    fn change_token(&self) -> u64 {
        self.inner.change_token()
    }
    fn peek(&self) -> io::Result<crate::ports::ClipMeta> {
        if self.first_peek_busy.replace(false) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.inner.peek()
    }
    fn read(&self) -> io::Result<crate::ports::ClipRead> {
        if let Some(kind) = self.read_error {
            return Err(kind.into());
        }
        let mut read = self.inner.read()?;
        if self.replace_during_read.replace(false) {
            let handle = self.inner.handle();
            handle.external_set_text(SECRET);
            handle.set_sensitive(true);
            // Simulasikan isi baru dengan token dan tipe lama dari awal pembacaan.
            read.content = ClipContent::Text(SECRET.into());
        }
        Ok(read)
    }
    fn write_text(&mut self, text: &str, expect: u64) -> Result<u64, ClipWriteError> {
        if self.write_busy {
            return Err(ClipWriteError::Io(io::ErrorKind::WouldBlock.into()));
        }
        self.inner.write_text(text, expect)
    }
    fn write_files(&mut self, paths: &[PathBuf], expect: u64) -> Result<u64, ClipWriteError> {
        if self.write_busy {
            return Err(ClipWriteError::Io(io::ErrorKind::WouldBlock.into()));
        }
        self.inner.write_files(paths, expect)
    }
    fn clear_if_token(&mut self, token: u64) -> io::Result<bool> {
        self.inner.clear_if_token(token)
    }
}

struct Host {
    clip: TestClipboard,
    sent: Vec<(DeviceId, Message)>,
    reject_offer: bool,
    events: Vec<EngineEvent>,
    perms: BTreeMap<DeviceId, (Perms, Perms)>,
    focus: FocusView,
    t0: Instant,
    controller: bool,
}

fn all() -> Perms {
    Perms {
        control: true,
        broadcast: true,
        clip_read: true,
        clip_write: true,
        files_send: true,
        files_receive: true,
    }
}

impl HookHost for Host {
    fn send(&mut self, peer: DeviceId, msg: Message) -> Result<(), LinkSendError> {
        if self.reject_offer && matches!(msg, Message::ClipOffer { .. }) {
            return Err(LinkSendError::Backpressure);
        }
        self.sent.push((peer, msg));
        Ok(())
    }
    fn data_dialer(&self, _: DeviceId) -> Option<DataDialer> {
        None
    }
    fn binding(&self, _: DeviceId) -> Option<ControlBinding> {
        None
    }
    fn route_class(&self, _: DeviceId) -> Option<RouteClass> {
        None
    }
    fn emit(&mut self, ev: EngineEvent) {
        self.events.push(ev);
    }
    fn perms(&self, peer: DeviceId) -> Option<(Perms, Perms)> {
        self.perms.get(&peer).copied()
    }
    fn peers(&self) -> Vec<DeviceId> {
        self.perms.keys().copied().collect()
    }
    fn focus(&self) -> FocusView {
        self.focus.clone()
    }
    fn is_controller(&self) -> bool {
        self.controller
    }
    fn lease_active(&self, _: DeviceId) -> bool {
        false
    }
    fn clipboard(&mut self) -> &mut dyn ClipboardBackend {
        &mut self.clip
    }
    fn spawn(&mut self, _: &str, _: Box<dyn FnOnce(JobTx) + Send>) {}
    fn now(&self) -> Instant {
        self.t0
    }
}

struct Rig {
    host: Host,
    h: ClipHandle,
    part: ClipPart,
}

macro_rules! cx {
    ($r:expr) => {
        &mut HookCtx::new(&mut $r.host)
    };
}

/// `hub_peer`: peer adalah hub saya (saya tujuan/sumber). Selain itu saya hub.
fn rig(hub_peer: bool, focus: FocusView) -> Rig {
    rig_with_clipboard(hub_peer, focus, MemoryClipboard::new())
}

fn rig_with_clipboard(hub_peer: bool, focus: FocusView, clip: MemoryClipboard) -> Rig {
    rig_with_startup_peek(hub_peer, focus, clip, false)
}

fn rig_with_startup_peek(
    hub_peer: bool,
    focus: FocusView,
    clip: MemoryClipboard,
    first_peek_busy: bool,
) -> Rig {
    let h = clip.handle();
    let peer = if hub_peer { HUB } else { T1 };
    let mut perms = BTreeMap::new();
    perms.insert(peer, (all(), all()));
    let mut r = Rig {
        host: Host {
            clip: TestClipboard {
                inner: clip,
                first_peek_busy: std::cell::Cell::new(first_peek_busy),
                replace_during_read: std::cell::Cell::new(false),
                read_error: None,
                write_busy: false,
            },
            sent: vec![],
            reject_offer: false,
            events: vec![],
            perms,
            focus,
            t0: Instant::now(),
            controller: !hub_peer,
        },
        h,
        part: ClipPart::new(ME, "saya".into(), false),
    };
    let s = ClipSession {
        name: "lawan".into(),
        peer_is_controller: hub_peer,
        generation: 1,
        caps: Caps::CLIP_TEXT | Caps::CLIP_FILES,
    };
    r.part.session_up_k2(cx!(r), peer, s);
    r
}

impl Rig {
    fn at(&self, ms: u64) -> Instant {
        self.host.t0 + Duration::from_millis(ms)
    }
    fn tick(&mut self, ms: u64) -> Vec<ClipReqK2> {
        let now = self.at(ms);
        self.part.tick_k2(cx!(self), now)
    }
    fn msg(&mut self, from: DeviceId, m: Message) -> Vec<ClipReqK2> {
        self.part.on_message_k2(cx!(self), from, &m)
    }
    fn sent_kinds(&self) -> Vec<&Message> {
        self.host.sent.iter().map(|(_, m)| m).collect()
    }
}

fn offer_text(version: u64, explicit: bool, text: &str) -> Message {
    Message::ClipOffer {
        version,
        origin: Origin {
            id: [9; 32],
            name: "asal-b".into(),
        },
        explicit,
        payload: ClipPayload::Text(text.into()),
    }
}

fn offer_files(version: u64, explicit: bool, offer: OfferId) -> Message {
    Message::ClipOffer {
        version,
        origin: Origin {
            id: [9; 32],
            name: "asal-b".into(),
        },
        explicit,
        payload: ClipPayload::Files { offer },
    }
}

#[test]
fn polling_announces_and_respects_interval() {
    let mut r = rig(true, FocusView::Local);
    r.tick(0);
    let peeks = r.h.peek_count();
    r.h.external_set_text(SECRET);
    r.tick(100); // < 250 ms: tidak mengintip
    assert_eq!(r.h.peek_count(), peeks);
    assert!(r.sent_kinds().is_empty());
    r.tick(300);
    assert!(matches!(
        r.sent_kinds()[..],
        [Message::ClipAnnounce { version: 1, .. }]
    ));
    assert_eq!(r.host.sent[0].0, HUB);
    // ClipFetch -> ClipData
    r.msg(HUB, Message::ClipFetch { version: 1 });
    assert!(r
        .sent_kinds()
        .iter()
        .any(|m| matches!(m, Message::ClipData { text, .. } if text == SECRET)));
}

#[test]
fn text_changed_during_read_is_not_sent_under_previous_token() {
    let mut r = rig(true, FocusView::Local);
    r.h.external_set_text("salinan awal");
    r.tick(300);
    r.host.clip.replace_during_read.set(true);
    r.msg(HUB, Message::ClipFetch { version: 1 });
    assert!(!r
        .sent_kinds()
        .iter()
        .any(|m| matches!(m, Message::ClipData { .. })));

    r.h.external_set_text("salinan berikutnya");
    r.h.set_sensitive(false);
    r.tick(600);
    r.msg(HUB, Message::ClipFetch { version: 2 });
    assert!(matches!(
        r.sent_kinds().last(),
        Some(Message::ClipData { version: 2, text }) if text == "salinan berikutnya"
    ));
}

#[test]
fn secret_text_never_reaches_events_or_debug() {
    let mut r = rig(true, FocusView::Local);
    r.h.external_set_text(SECRET);
    r.tick(300);
    r.msg(HUB, Message::ClipFetch { version: 1 });
    r.msg(HUB, offer_text(1, true, SECRET));
    assert!(!format!("{:?}", r.host.events).contains(SECRET));
    let v = format!("{:?}", r.part.view());
    assert!(!v.contains(SECRET));
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: [7; 32] });
    assert!(!format!("{:?}", r.host.events).contains(SECRET));
}

#[test]
fn explicit_offer_without_lease_is_written_and_view_filled() {
    let mut r = rig(true, FocusView::Local);
    r.msg(HUB, offer_text(1, true, "halo"));
    assert_eq!(r.h.content(), ClipContent::Text("halo".into()));
    assert!(matches!(
        r.host.sent.last().unwrap().1,
        Message::ClipResult {
            version: 1,
            applied: true
        }
    ));
    let v = r.part.view();
    assert_eq!(v.status, ClipboardStatus::Applied);
    let o = v.origin.unwrap();
    assert_eq!((o.device, o.name.as_str()), ([9; 32], "asal-b"));
    assert_eq!(v.recipient.unwrap().device, ME);
}

#[test]
fn implicit_offer_needs_focus_lease() {
    let mut r = rig(true, FocusView::Local);
    r.msg(HUB, offer_text(1, false, "tolak"));
    assert!(r.h.writes().is_empty());
    assert!(matches!(
        r.host.sent.last().unwrap().1,
        Message::ClipResult { applied: false, .. }
    ));
    r.part
        .on_target_lease_changed_k2(cx!(r), Some((HUB, LeasePurpose::Focus)));
    r.msg(HUB, offer_text(2, false, "terima"));
    assert_eq!(r.h.content(), ClipContent::Text("terima".into()));
}

#[test]
fn explicit_offer_from_ordinary_peer_applies_and_cannot_forge_origin() {
    // T1 bukan pengendali perangkat ini. Tawaran otomatisnya ditolak, tawaran
    // eksplisitnya diterima, dan asal yang ditampilkan selalu T1 sendiri.
    let mut r = rig(false, FocusView::Local);
    r.msg(T1, offer_text(1, false, "tolak"));
    assert!(r.h.writes().is_empty());
    r.msg(T1, offer_text(2, true, "terima"));
    assert_eq!(r.h.content(), ClipContent::Text("terima".into()));
    assert_eq!(r.part.view().origin.unwrap().device, T1);
}

#[test]
fn pause_blocks_triggers_and_updates_view() {
    let mut r = rig(true, FocusView::Local);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
    assert!(r.part.view().paused);
    r.h.external_set_text("x");
    r.tick(300);
    assert!(r.sent_kinds().is_empty());
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(false));
    assert!(!r.part.view().paused);
    r.h.external_set_text("y");
    r.tick(600);
    assert!(matches!(r.sent_kinds()[..], [Message::ClipAnnounce { .. }]));
}

#[test]
fn copy_made_while_paused_is_only_sent_when_requested() {
    let mut r = rig(false, FocusView::Local);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
    r.h.external_set_text("jeda");
    r.tick(300);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(false));
    r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
    r.tick(600);
    assert!(r.host.sent.is_empty());

    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert!(matches!(
        r.sent_kinds().as_slice(),
        [Message::ClipOffer { explicit: true, payload: ClipPayload::Text(text), .. }] if text == "jeda"
    ));
}

#[test]
fn broadcast_does_not_auto_send_but_explicit_does() {
    let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
    r.h.external_set_text("siar");
    r.tick(300);
    assert!(r.sent_kinds().is_empty());
    assert_eq!(r.h.read_count(), 0);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert!(matches!(
        r.host.sent.last().unwrap(),
        (T1, Message::ClipOffer { explicit: true, .. })
    ));
    let v = r.part.view();
    assert_eq!(v.recipient.unwrap().device, T1);
    let o = v.origin.unwrap();
    assert_eq!((o.device, o.name.as_str()), (ME, "saya"));
    assert_eq!(v.status, ClipboardStatus::Sending);
    let Message::ClipOffer { version, .. } = r.host.sent.last().unwrap().1 else {
        unreachable!()
    };
    r.msg(
        T1,
        Message::ClipResult {
            version: version + 1,
            applied: true,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Sending);
    r.msg(
        T1,
        Message::ClipResult {
            version,
            applied: true,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Applied);
    r.msg(
        T1,
        Message::ClipResult {
            version,
            applied: false,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Applied);
}

#[test]
fn startup_clipboard_is_only_sent_when_requested() {
    let mut r = rig_with_clipboard(false, FocusView::Local, MemoryClipboard::with_text("awal"));
    r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
    r.tick(300);
    assert!(r.host.sent.is_empty());
    assert_eq!(r.h.read_count(), 0);

    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert!(matches!(
        r.sent_kinds().as_slice(),
        [Message::ClipOffer { explicit: true, payload: ClipPayload::Text(text), .. }] if text == "awal"
    ));
}

#[test]
fn startup_busy_peek_does_not_share_old_clipboard() {
    let mut r = rig_with_startup_peek(
        false,
        FocusView::Local,
        MemoryClipboard::with_text("awal"),
        true,
    );
    r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
    r.tick(300);
    assert!(r.host.sent.is_empty());
    assert_eq!(r.h.read_count(), 0);

    r.h.external_set_text("baru");
    r.tick(600);
    assert!(matches!(
        r.sent_kinds().as_slice(),
        [Message::ClipOffer { explicit: false, payload: ClipPayload::Text(text), .. }] if text == "baru"
    ));
}

#[test]
fn focus_change_sends_the_copy_made_before_next_poll() {
    let mut r = rig(false, FocusView::Local);
    r.h.external_set_text("lama");
    r.tick(300);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    r.host.sent.clear();

    r.h.external_set_text("baru");
    r.part.on_focus_changed_k2(cx!(r), FocusView::Peer(T1));
    assert!(matches!(
        r.sent_kinds().as_slice(),
        [Message::ClipOffer { explicit: false, payload: ClipPayload::Text(text), .. }] if text == "baru"
    ));
}

#[test]
fn hub_send_error_is_a_notice_with_known_code() {
    let mut r = rig(false, FocusView::Local);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert!(matches!(
        r.host.events[..],
        [EngineEvent::Notice {
            code: "belum_tersedia",
            ..
        }]
    ));
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
}

#[test]
fn text_offer_backpressure_fails_without_retrying() {
    let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
    r.host.reject_offer = true;
    r.h.external_set_text("one copy");
    r.tick(300);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    r.host.reject_offer = false;
    r.tick(90_000);
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    assert!(!r
        .sent_kinds()
        .iter()
        .any(|m| matches!(m, Message::ClipOffer { .. })));
}

#[test]
fn timeout_is_unconfirmed_and_late_results_do_not_retry_or_overwrite() {
    let (mut r, version) = waiting_for_t1();
    let before = r.host.sent.len();
    r.tick(59_999);
    assert_eq!(r.part.view().status, ClipboardStatus::Sending);
    r.tick(60_000);
    assert_eq!(r.part.view().status, ClipboardStatus::Unconfirmed);
    r.msg(
        T1,
        Message::ClipResult {
            version,
            applied: true,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Unconfirmed);
    assert_eq!(r.host.sent.len(), before);
    let (mut r, version) = waiting_for_t1();
    r.host.t0 += Duration::from_secs(60);
    r.msg(
        T1,
        Message::ClipResult {
            version,
            applied: false,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Unconfirmed);
}

#[test]
fn old_text_result_cannot_confirm_new_offer_after_reconnect() {
    let (mut r, old) = waiting_for_t1();
    r.part.session_down_k2(cx!(r), T1);
    r.part.session_up_k2(
        cx!(r),
        T1,
        ClipSession {
            name: "lawan".into(),
            peer_is_controller: false,
            generation: 2,
            caps: Caps::CLIP_TEXT | Caps::CLIP_FILES,
        },
    );
    r.h.external_set_text("new");
    r.tick(600);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    let Some((T1, Message::ClipOffer { version, .. })) = r.host.sent.last() else {
        panic!()
    };
    let version = *version;
    assert_ne!(version, old);
    r.msg(
        T1,
        Message::ClipResult {
            version: old,
            applied: true,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Sending);
    r.msg(
        T1,
        Message::ClipResult {
            version,
            applied: true,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Applied);
}

#[test]
fn new_explicit_send_with_failed_peek_owns_status_even_after_old_result_or_timeout() {
    for result in [Some(true), Some(false), None] {
        let (mut r, version) = waiting_for_t1();
        r.host.clip.first_peek_busy.set(true);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T2 });
        let failed = r.part.view();
        assert_eq!(failed.status, ClipboardStatus::Failed);
        assert_eq!(failed.recipient.as_ref().unwrap().device, T2);
        if let Some(applied) = result {
            r.msg(T1, Message::ClipResult { version, applied });
        }
        r.tick(61_000);
        assert_eq!(r.part.view(), failed);
    }
}

#[test]
fn rejected_clipboard_gives_permission_advice_without_requiring_control() {
    let (mut r, version) = waiting_for_t1();
    r.msg(
        T1,
        Message::ClipResult {
            version,
            applied: false,
        },
    );
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    assert!(r.host.events.iter().any(
        |e| matches!(e, EngineEvent::Notice { message, .. } if message.contains("read and write permissions")
            && !message.to_lowercase().contains("control"))
    ));
}

fn waiting_for_t1() -> (Rig, u64) {
    let mut r = rig(false, FocusView::Broadcast { members: vec![T1] });
    r.h.external_set_text("pertama");
    r.tick(300);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    let Some((T1, Message::ClipOffer { version, .. })) = r.host.sent.last() else {
        panic!("tawaran ke T1");
    };
    let version = *version;
    assert_eq!(r.part.view().status, ClipboardStatus::Sending);
    (r, version)
}

#[test]
fn late_clip_result_preserves_new_local_copy_status() {
    for applied in [false, true] {
        for (text, expected) in [
            ("baru".to_string(), ClipboardStatus::Idle),
            (
                "b".repeat(crate::proto::MAX_CLIP_TEXT_BYTES + 1),
                ClipboardStatus::TooLarge,
            ),
        ] {
            let (mut r, version) = waiting_for_t1();
            r.h.external_set_text(&text);
            r.tick(600);
            let latest = r.part.view();
            assert_eq!(latest.status, expected);
            assert!(latest.origin.is_none() && latest.recipient.is_none());
            r.msg(T1, Message::ClipResult { version, applied });
            assert_eq!(r.part.view(), latest);
        }
    }
}

fn announce_text_from_t2(r: &mut Rig, mesh: bool) {
    r.host.perms.insert(T2, (all(), all()));
    r.part.session_up_k2(
        cx!(r),
        T2,
        ClipSession {
            name: "tujuan kedua".into(),
            peer_is_controller: false,
            generation: 1,
            caps: Caps::CLIP_TEXT | if mesh { Caps::CLIP_MESH } else { Caps::empty() },
        },
    );
    r.msg(
        T2,
        Message::ClipAnnounce {
            version: 1,
            kind: crate::proto::ClipKind::Text { bytes: 4 },
        },
    );
}

#[test]
fn busy_text_read_recovers_once_for_explicit_send_and_remote_fetch() {
    for remote_fetch in [false, true] {
        let mut r = rig(remote_fetch, FocusView::Local);
        r.h.external_set_text("copy");
        r.tick(300);
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        if remote_fetch {
            r.msg(HUB, Message::ClipFetch { version: 1 });
        } else {
            r.part
                .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        }
        r.tick(350);
        r.host.clip.read_error = None;
        r.tick(400);
        r.tick(450);
        assert_eq!(r.h.read_count(), 1);
        assert!(r.host.events.is_empty());
        if remote_fetch {
            assert!(
                matches!(r.host.sent.last(), Some((HUB, Message::ClipData { text, .. })) if text == "copy")
            );
        } else {
            assert!(matches!(
                r.host.sent.last(),
                Some((T1, Message::ClipOffer { explicit: true, .. }))
            ));
        }
    }
}

#[test]
fn busy_text_read_stops_on_new_copy_pause_revocation_or_timeout() {
    for stop in 0..4 {
        let mut r = rig(true, FocusView::Local);
        r.h.external_set_text("original");
        r.tick(300);
        r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
        r.msg(HUB, Message::ClipFetch { version: 1 });
        r.host.clip.read_error = None;
        match stop {
            0 => {
                r.h.external_set_text("replacement");
            }
            1 => {
                r.part
                    .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
            }
            2 => r.host.perms.get_mut(&HUB).unwrap().0.clip_read = false,
            _ => {}
        }
        r.tick(if stop == 3 { 6000 } else { 350 });
        assert_eq!(r.h.read_count(), 0);
        assert!(r.part.pending_text.is_none());
        assert!(!r
            .sent_kinds()
            .iter()
            .any(|msg| matches!(msg, Message::ClipData { .. })));
    }
}

#[test]
fn busy_text_read_exhausts_retries_then_allows_manual_retry() {
    let mut r = rig(false, FocusView::Local);
    r.h.external_set_text("original");
    r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
    let send = EngineCommand::ClipboardSend { peer: T1 };
    r.part.on_command_k2(cx!(r), &send);
    for time in [50, 100, 150, 200] {
        r.tick(time);
    }
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    assert_eq!(r.host.events.len(), 1);
    assert!(r.host.sent.is_empty());
    r.host.clip.read_error = None;
    r.part.on_command_k2(cx!(r), &send);
    assert_eq!(r.part.view().status, ClipboardStatus::Sending);
}

#[test]
fn clipboard_regression_legacy_fetch_response_does_not_wait_for_a_result() {
    let mut r = rig(true, FocusView::Local);
    r.h.external_set_text("local");
    r.tick(300);
    r.msg(HUB, Message::ClipFetch { version: 1 });
    assert!(matches!(
        r.host.sent.last(),
        Some((HUB, Message::ClipData { .. }))
    ));
    assert_eq!(r.part.view().status, ClipboardStatus::Idle);
}

#[test]
fn clipboard_regression_pause_or_permission_loss_ends_fetch_and_discards_reply() {
    for pause in [true, false] {
        let mut r = rig(false, FocusView::Local);
        announce_text_from_t2(&mut r, true);
        if pause {
            r.part
                .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(true));
            r.part
                .on_command_k2(cx!(r), &EngineCommand::ClipboardPause(false));
            assert_eq!(r.part.view().status, ClipboardStatus::Idle);
            assert!(r.part.view().origin.is_none());
        } else {
            r.host.perms.get_mut(&T2).unwrap().0.clip_write = false;
            r.tick(1);
            assert_eq!(r.part.view().status, ClipboardStatus::Failed);
        }
        r.msg(
            T2,
            Message::ClipData {
                version: 1,
                text: "late".into(),
            },
        );
        assert!(r.h.writes().is_empty());
    }
}

#[test]
fn clipboard_regression_local_format_changes_do_not_require_restart() {
    let mut r = rig(true, FocusView::Local);
    r.h.set_caps(crate::ports::ClipCaps::default());
    r.msg(HUB, offer_text(1, true, "unsupported"));
    assert!(r.h.writes().is_empty());
    r.h.set_caps(crate::ports::ClipCaps {
        text: true,
        files: false,
    });
    r.msg(HUB, offer_text(2, true, "supported"));
    assert_eq!(r.h.content(), ClipContent::Text("supported".into()));
}

#[test]
fn remote_fetch_survives_our_own_busy_retry_but_not_a_subsequent_local_edit() {
    for edit in [false, true] {
        let mut r = rig(false, FocusView::Local);
        r.host.clip.write_busy = true;
        r.msg(T1, offer_text(1, true, "older"));
        announce_text_from_t2(&mut r, true);
        r.host.clip.write_busy = false;
        r.tick(300);
        assert_eq!(r.h.content(), ClipContent::Text("older".into()));
        if edit {
            r.h.external_set_text("local");
        }
        r.msg(
            T2,
            Message::ClipData {
                version: 1,
                text: "next".into(),
            },
        );
        assert_eq!(
            r.h.content(),
            ClipContent::Text(if edit { "local" } else { "next" }.into())
        );
    }
}

#[test]
fn clipboard_regression_new_local_copy_wins_during_remote_fetch_before_poll() {
    for mesh in [false, true] {
        let mut r = rig(false, FocusView::Local);
        r.tick(0);
        announce_text_from_t2(&mut r, mesh);
        assert!(matches!(
            r.host.sent.last(),
            Some((T2, Message::ClipFetch { .. }))
        ));
        r.h.external_set_text("local edit");
        r.msg(
            T2,
            Message::ClipData {
                version: 1,
                text: "late".into(),
            },
        );
        assert_eq!(r.h.content(), ClipContent::Text("local edit".into()));
        assert!(r.h.writes().is_empty());
        r.tick(300);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        assert!(matches!(
            r.host.sent.last(),
            Some((T1, Message::ClipOffer { payload: ClipPayload::Text(text), .. })) if text == "local edit"
        ));
    }
}

#[test]
fn clipboard_regression_sensitive_marker_invalidates_cached_local_text() {
    let (mut r, _) = waiting_for_t1();
    let sent = r.host.sent.len();
    r.h.set_sensitive(true);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert_eq!(r.host.sent.len(), sent);
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    r.h.external_set_text("shareable");
    r.h.set_sensitive(false);
    r.part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    assert!(matches!(
        r.host.sent.last(),
        Some((T1, Message::ClipOffer { payload: ClipPayload::Text(text), .. })) if text == "shareable"
    ));
}

#[test]
fn clipboard_regression_disconnected_source_cannot_leave_receiving_stuck() {
    let mut r = rig(false, FocusView::Local);
    announce_text_from_t2(&mut r, true);
    assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
    r.part.session_down_k2(cx!(r), T2);
    r.tick(10_000);
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
}

#[test]
fn busy_mesh_retry_keeps_its_local_status_after_relay_rejection_or_timeout() {
    for reject in [true, false] {
        let mut r = rig(false, FocusView::Peer(T1));
        announce_text_from_t2(&mut r, true);
        r.host.clip.write_busy = true;
        r.msg(
            T2,
            Message::ClipData {
                version: 1,
                text: "baru".into(),
            },
        );
        let Some(&(T1, Message::ClipOffer { version, .. })) = r.host.sent.last() else {
            panic!("expected a relay to T1");
        };
        assert_eq!(r.part.view().status, ClipboardStatus::Sending);

        r.host.clip.write_busy = false;
        r.tick(300);
        assert_eq!(r.h.content(), ClipContent::Text("baru".into()));
        let local = r.part.view();
        assert_eq!(local.origin.as_ref().unwrap().device, T2);
        assert_eq!(local.recipient.as_ref().unwrap().device, ME);
        assert_eq!(local.status, ClipboardStatus::Applied);
        if reject {
            r.msg(
                T1,
                Message::ClipResult {
                    version,
                    applied: false,
                },
            );
        }
        r.tick(61_000);
        assert_eq!(r.part.view(), local);
        assert!(r.host.events.is_empty());
    }
}

#[test]
fn local_publish_and_forward_waits_for_recipient_ack() {
    for (local_write_fails, applied) in [(false, false), (true, true)] {
        let mut r = rig(false, FocusView::Local);
        announce_text_from_t2(&mut r, false);
        r.part
            .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
        r.h.set_fail_io(local_write_fails);
        r.msg(
            T2,
            Message::ClipData {
                version: 1,
                text: "baru".into(),
            },
        );
        assert_eq!(
            r.h.content() == ClipContent::Text("baru".into()),
            !local_write_fails
        );
        let view = r.part.view();
        assert_eq!(view.origin.unwrap().device, T2);
        assert_eq!(view.recipient.unwrap().device, T1);
        assert_eq!(view.status, ClipboardStatus::Sending);
        let (T1, Message::ClipOffer { version, .. }) = r.host.sent.last().unwrap() else {
            panic!("tawaran ke T1");
        };
        r.msg(
            T1,
            Message::ClipResult {
                version: *version,
                applied,
            },
        );
        let expected = if applied {
            ClipboardStatus::Applied
        } else {
            ClipboardStatus::Failed
        };
        assert_eq!(r.part.view().status, expected);
    }
}

#[test]
fn late_clip_result_preserves_new_fetch_and_publication_route() {
    for applied in [false, true] {
        for after_publish in [false, true] {
            let (mut r, version) = waiting_for_t1();
            announce_text_from_t2(&mut r, false);
            r.part.on_focus_changed_k2(cx!(r), FocusView::Local);
            if after_publish {
                r.msg(
                    T2,
                    Message::ClipData {
                        version: 1,
                        text: "baru".into(),
                    },
                );
            }
            let latest = r.part.view();
            assert_eq!(latest.origin.as_ref().unwrap().device, T2);
            assert_eq!(latest.recipient.as_ref().unwrap().device, ME);
            assert_eq!(
                latest.status,
                if after_publish {
                    ClipboardStatus::Applied
                } else {
                    ClipboardStatus::Receiving
                }
            );
            r.msg(T1, Message::ClipResult { version, applied });
            assert_eq!(r.part.view(), latest);
        }
    }
}

#[test]
fn losing_the_pending_recipient_finishes_only_its_send() {
    for how in ["disconnect", "revoke", "permission", "unrelated"] {
        let (mut r, version) = waiting_for_t1();
        match how {
            "disconnect" => {
                r.part.session_down_k2(cx!(r), T1);
            }
            "revoke" => {
                r.part.revoke_k2(cx!(r), T1);
            }
            "permission" => {
                r.host.perms.get_mut(&T1).unwrap().1.clip_write = false;
                r.tick(600);
            }
            _ => {
                r.part.session_down_k2(cx!(r), [4; 32]);
            }
        }
        let expected = if how == "unrelated" {
            ClipboardStatus::Sending
        } else {
            ClipboardStatus::Failed
        };
        assert_eq!(r.part.view().status, expected, "{how}");
        r.msg(
            T1,
            Message::ClipResult {
                version,
                applied: true,
            },
        );
        let expected = if how == "unrelated" {
            ClipboardStatus::Applied
        } else {
            ClipboardStatus::Failed
        };
        assert_eq!(r.part.view().status, expected, "{how}");
    }
}

#[test]
fn marker_from_history_is_new_copy_but_own_echo_and_bounce_are_not() {
    let mut r = rig(true, FocusView::Local);
    r.msg(HUB, offer_text(1, true, "dari-hub"));
    let own = r.h.token();
    // gema tulisan kita sendiri
    r.tick(300);
    assert_eq!(r.h.token(), own);
    assert!(r
        .sent_kinds()
        .iter()
        .all(|m| matches!(m, Message::ClipResult { .. })));
    // instans lain di host sama menulis (ours, token asing) tepat sesudahnya: tidak memantul
    r.h.external_set_text("tulisan-instans-2");
    r.h.set_ours(true);
    r.tick(600);
    assert!(r
        .sent_kinds()
        .iter()
        .all(|m| !matches!(m, Message::ClipAnnounce { .. })));
    // pengguna menyalin ulang dari riwayat (penanda ours lama) jauh sesudahnya: salinan baru
    r.h.external_set_text("dari-riwayat");
    r.h.set_ours(true);
    r.tick(10_000);
    let Some((HUB, Message::ClipAnnounce { version, .. })) = r.host.sent.last() else {
        panic!("salinan riwayat harus diumumkan");
    };
    let version = *version;
    r.msg(HUB, Message::ClipFetch { version });
    assert!(matches!(
        r.host.sent.last(),
        Some((HUB, Message::ClipData { version: sent, text })) if *sent == version && text == "dari-riwayat"
    ));
}

#[test]
fn changed_token_never_overwrites_local_copy() {
    let mut r = rig(true, FocusView::Local);
    let offer = [5; 16];
    r.msg(HUB, offer_files(1, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
    assert!(r.part.staging_key(HUB, 1, offer).is_some());
    // salinan lokal baru, polling belum jalan: tulis ber-token harapan usang gagal
    r.h.external_set_text("lokal");
    r.part.file_terminal(
        cx!(r),
        key,
        Endpoint::Peer(HUB),
        1,
        Ok(vec![PathBuf::from("/tmp/a")]),
    );
    assert_eq!(r.h.content(), ClipContent::Text("lokal".into()));
    assert!(r.h.writes().is_empty());
    assert!(matches!(
        r.host.sent.last().unwrap().1,
        Message::ClipResult { applied: false, .. }
    ));
}

#[test]
fn local_copy_cancels_file_publication() {
    let mut r = rig(true, FocusView::Local);
    let offer = [5; 16];
    r.msg(HUB, offer_files(1, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    r.h.external_set_text("lokal");
    let reqs = r.tick(300);
    assert!(reqs
        .iter()
        .any(|q| matches!(q, ClipReqK2::CancelFiles { offer: o, .. } if *o == offer)));
    assert!(r.part.staging_key(HUB, 1, offer).is_none());
    r.part.file_terminal(
        cx!(r),
        key,
        Endpoint::Peer(HUB),
        1,
        Ok(vec![PathBuf::from("/tmp/a")]),
    );
    assert!(r.h.writes().is_empty());
}

#[test]
fn files_ready_writes_files_and_reports_ready() {
    let mut r = rig(true, FocusView::Local);
    let offer = [6; 16];
    r.msg(HUB, offer_files(4, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    assert_eq!(r.part.view().status, ClipboardStatus::Receiving);
    let paths = vec![PathBuf::from("/tmp/x"), PathBuf::from("/tmp/y")];
    r.part
        .file_terminal(cx!(r), key, Endpoint::Peer(HUB), 1, Ok(paths.clone()));
    assert_eq!(r.h.writes(), vec![ClipContent::Files(paths)]);
    assert_eq!(r.part.view().status, ClipboardStatus::Applied);
    assert!(matches!(
        r.host.sent.last().unwrap().1,
        Message::ClipResult {
            version: 4,
            applied: true
        }
    ));
    assert_eq!(r.part.view().origin.unwrap().name, "asal-b");
}

#[test]
fn lease_end_cancels_implicit_file_offer_and_rejects_later_implicit_text() {
    let mut r = rig(true, FocusView::Local);
    r.part
        .on_target_lease_changed_k2(cx!(r), Some((HUB, LeasePurpose::Focus)));
    let offer = [8; 16];
    r.msg(HUB, offer_files(1, false, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    let reqs = r.part.on_target_lease_changed_k2(cx!(r), None);
    assert!(matches!(
        reqs.as_slice(),
        [ClipReqK2::CancelFiles { peer: Endpoint::Peer(HUB), offer: o }] if *o == offer
    ));
    assert!(r.part.staging_key(HUB, 1, offer).is_none());
    assert_eq!(r.part.view().status, ClipboardStatus::Idle);

    r.part.file_terminal(
        cx!(r),
        key,
        Endpoint::Peer(HUB),
        1,
        Ok(vec![PathBuf::from("/tmp/late")]),
    );
    r.msg(HUB, offer_text(2, false, "terlambat"));
    assert!(r.h.writes().is_empty());
    assert_eq!(
        r.host.sent,
        [1, 2].map(|version| (
            HUB,
            Message::ClipResult {
                version,
                applied: false
            }
        ))
    );

    // Izin clipboard tetap berlaku untuk kiriman eksplisit dari sesi yang sama.
    r.msg(HUB, offer_text(3, true, "eksplisit"));
    assert_eq!(r.h.content(), ClipContent::Text("eksplisit".into()));
}

#[test]
fn a_file_announcement_cannot_be_reused_after_permissions_are_restored() {
    let mut r = rig(true, FocusView::Local);
    r.h.external_set_files(vec!["/tmp/first".into()]);
    r.tick(300);
    let key = RequestKey {
        hub: HUB,
        generation: 1,
        offer: [5; 16],
    };
    assert!(r.part.request_token(cx!(r), key, 1).is_ok());
    r.host.perms.get_mut(&HUB).unwrap().1.files_receive = false;
    r.tick(600);
    assert!(!r.part.announced.contains_key(&HUB));
    r.host.sent.clear();
    r.h.external_set_files(vec!["/tmp/while-denied".into()]);
    r.tick(900);
    r.host.perms.get_mut(&HUB).unwrap().1.files_receive = true;
    r.tick(1200);
    assert!(r.host.sent.is_empty());
    for version in [1, 2] {
        assert!(r.part.request_token(cx!(r), key, version).is_err());
    }
    r.h.external_set_files(vec!["/tmp/new".into()]);
    r.tick(1500);
    assert!(r.part.request_token(cx!(r), key, 3).is_ok());
}

#[test]
fn a_controller_cannot_fetch_text_copied_while_it_declined_writes() {
    let mut r = rig(true, FocusView::Local);
    r.host.perms.get_mut(&HUB).unwrap().1.clip_write = false;
    r.tick(300);
    r.h.external_set_text(SECRET);
    r.tick(600);
    r.host.perms.get_mut(&HUB).unwrap().1.clip_write = true;
    r.tick(900);
    r.msg(HUB, Message::ClipFetch { version: 1 });
    assert!(r.host.sent.is_empty());
    r.h.external_set_text("new");
    r.tick(1200);
    r.msg(HUB, Message::ClipFetch { version: 2 });
    assert!(matches!(r.sent_kinds()[..], [
        Message::ClipAnnounce { version: 2, .. },
        Message::ClipData { version: 2, text }
    ] if text == "new"));
}

#[test]
fn granting_file_access_cannot_restart_an_old_incoming_announcement() {
    let mut r = rig(false, FocusView::Local);
    let announce = |version| Message::ClipAnnounce {
        version,
        kind: crate::proto::ClipKind::Files {
            count: 1,
            total: 32,
        },
    };
    assert!(matches!(
        &r.msg(T1, announce(1))[..],
        [ClipReqK2::NeedFiles { .. }]
    ));
    r.host.perms.get_mut(&T1).unwrap().0.files_receive = false;
    r.tick(300);
    assert!(!r.part.sync().has_latest());
    assert!(r.msg(T1, announce(2)).is_empty());
    r.host.perms.get_mut(&T1).unwrap().0.files_receive = true;
    assert!(r.tick(600).is_empty());
    assert!(r.msg(T1, announce(2)).is_empty());
    assert!(matches!(
        &r.msg(T1, announce(3))[..],
        [ClipReqK2::NeedFiles { .. }]
    ));
}

#[test]
fn k2_request_retries_only_live_key() {
    let mut r = rig(true, FocusView::Local);
    let paths = vec![PathBuf::from("/tmp/item")];
    r.h.external_set_files(paths.clone());
    r.tick(300);
    let key = RequestKey {
        hub: HUB,
        generation: 1,
        offer: [1; 16],
    };
    r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
    for _ in 0..2 {
        assert_eq!(
            r.part.begin_request(cx!(r), key, 1, T1),
            ReadState::PendingRetry
        );
    }
    assert!(matches!(
        r.part.begin_request(cx!(r), key, 1, T2),
        ReadState::Failed(_)
    ));
    r.part.cancel_request(key);
    r.host.clip.read_error = None;
    let now = r.at(301);
    assert!(r.part.tick_k2(cx!(r), now).is_empty());
    let key = RequestKey {
        offer: [2; 16],
        ..key
    };
    r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
    assert_eq!(
        r.part.begin_request(cx!(r), key, 1, T1),
        ReadState::PendingRetry
    );
    r.host.clip.read_error = None;
    assert!(
        matches!(&r.part.tick_k2(cx!(r),now)[..],[ClipReqK2::RequestFilesReady(k,p)] if *k==key && *p==paths)
    );
    assert!(r.part.tick_k2(cx!(r), now).is_empty());
}

#[test]
fn k2_local_busy_exhausts_then_explicit_retry_succeeds() {
    let mut r = rig(false, FocusView::Peer(T1));
    r.h.external_set_files(vec![PathBuf::from("/tmp/item")]);
    r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
    let now = r.at(300);
    for _ in 0..3 {
        assert!(r.part.tick_k2(cx!(r), now).is_empty());
        assert_eq!(r.part.status, ClipboardStatus::Receiving);
    }
    assert!(r.part.tick_k2(cx!(r), now).is_empty());
    assert_eq!(r.part.status, ClipboardStatus::Failed);
    r.host.clip.read_error = None;
    let reqs = r
        .part
        .on_command_k2(cx!(r), &EngineCommand::ClipboardSend { peer: T1 });
    let [ClipReqK2::NeedFiles { job, .. }] = reqs.as_slice() else {
        panic!()
    };
    assert!(job.explicit && job.id > 1);
    assert!(r.part.reserve(cx!(r), job.id - 1, [5; 16]).is_none());
    r.part.fail_start(cx!(r), job.id - 1, "job lama");
    assert_eq!(r.part.status, ClipboardStatus::Receiving);
    let offer = [6; 16];
    r.part.reserve(cx!(r), job.id, offer).unwrap();
    let key = FileKey::Job(job.id, offer);
    let prog = FileProgress::Preparing {
        entries: 1,
        bytes: 4,
    };
    assert!(!r
        .part
        .file_progress(cx!(r), key, Endpoint::Peer(T1), 2, prog));
    assert!(r
        .part
        .file_progress(cx!(r), key, Endpoint::Peer(T1), 1, prog));
    assert!(!r
        .part
        .file_progress(cx!(r), key, Endpoint::Peer(T1), 1, prog));
    for phase in [FileProgress::Manifest, FileProgress::TransferDone] {
        assert!(r
            .part
            .file_progress(cx!(r), key, Endpoint::Peer(T1), 1, phase));
    }
    assert_eq!(
        r.part
            .file_terminal(cx!(r), key, Endpoint::Peer(T1), 1, Err("gagal"))
            .len(),
        1
    );
    assert!(r
        .part
        .file_terminal(cx!(r), key, Endpoint::Peer(T1), 1, Err("gagal"))
        .is_empty());
}

#[test]
fn k3_missing_file_permission_explains_and_recovers() {
    let mut r = rig(false, FocusView::Peer(T1));
    let mut mine = all();
    mine.files_send = false;
    r.host.perms.insert(T1, (mine, all()));
    r.h.external_set_files(vec![PathBuf::from("/tmp/item")]);
    assert!(r.tick(300).is_empty());
    assert_eq!(r.part.status, ClipboardStatus::Failed);
    assert!(r.host.events.iter().any(
        |e| matches!(e,EngineEvent::Notice {message,..} if message.contains("permission to send files"))
    ));
    r.host.perms.insert(T1, (all(), all()));
    assert!(r.tick(600).is_empty(), "old files stay local after a grant");
    r.h.external_set_files(vec![PathBuf::from("/tmp/fresh")]);
    assert!(matches!(&r.tick(900)[..], [ClipReqK2::NeedFiles { .. }]));
}

#[test]
fn k2_read_failure_supersedes_receiving_and_focus_cancels_busy_read() {
    let mut r = rig(false, FocusView::Peer(T1));
    r.host.clip.read_error = Some(io::ErrorKind::Other);
    r.h.external_set_files(vec!["/tmp/item".into()]);
    let now = r.at(300);
    assert!(r.part.tick_k2(cx!(r), now).is_empty());
    assert_eq!(r.part.status, ClipboardStatus::Failed);
    r.host.clip.read_error = Some(io::ErrorKind::WouldBlock);
    r.h.external_set_files(vec!["/tmp/new".into()]);
    let now = r.at(600);
    assert!(r.part.tick_k2(cx!(r), now).is_empty());
    assert_eq!(r.part.status, ClipboardStatus::Receiving);
    r.part.on_focus_changed_k2(cx!(r), FocusView::Local);
    r.host.clip.read_error = None;
    assert!(r.part.tick_k2(cx!(r), now).is_empty());
    assert_eq!(r.part.status, ClipboardStatus::Idle);
}

#[test]
fn k2_progress_extends_only_current_phase_until_clip_result() {
    let mut r = rig(true, FocusView::Local);
    let offer = [1; 16];
    r.msg(HUB, offer_files(4, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    let leg = Endpoint::Peer(HUB);
    r.host.t0 += Duration::from_secs(59);
    assert!(r.part.file_progress(
        cx!(r),
        key,
        leg,
        1,
        FileProgress::Preparing {
            entries: 2,
            bytes: 1
        }
    ));
    r.host.t0 += Duration::from_secs(59);
    let now = r.host.t0;
    r.part.tick_k2(cx!(r), now);
    assert!(r.part.staging_key(HUB, 1, offer).is_some());
    assert!(!r.part.file_progress(
        cx!(r),
        key,
        leg,
        1,
        FileProgress::Preparing {
            entries: 1,
            bytes: 10
        }
    ));
    assert!(r
        .part
        .file_progress(cx!(r), key, leg, 1, FileProgress::Manifest));
    r.host.t0 += Duration::from_secs(120);
    let now = r.host.t0;
    r.part.tick_k2(cx!(r), now);
    assert!(r
        .part
        .file_progress(cx!(r), key, leg, 1, FileProgress::TransferDone));
    r.part
        .file_terminal(cx!(r), key, leg, 2, Ok(vec!["/tmp/stale".into()]));
    assert!(r.h.writes().is_empty());
    r.part
        .file_terminal(cx!(r), key, leg, 1, Ok(vec!["/tmp/verified".into()]));
    assert_eq!(r.h.writes().len(), 1);
    assert_eq!(r.part.status, ClipboardStatus::Applied);
}

#[test]
fn k2_revoked_file_permission_prevents_verified_publication() {
    let mut r = rig(true, FocusView::Local);
    let offer = [4; 16];
    r.msg(HUB, offer_files(1, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    let mut mine = all();
    mine.files_receive = false;
    r.host.perms.insert(HUB, (mine, all()));
    let reqs = r.part.file_terminal(
        cx!(r),
        key,
        Endpoint::Peer(HUB),
        1,
        Ok(vec!["/tmp/item".into()]),
    );
    assert!(matches!(&reqs[..], [ClipReqK2::CancelFiles { .. }]));
    assert!(r.h.writes().is_empty());
    assert_eq!(r.part.status, ClipboardStatus::Failed);
    assert!(r.host.events.iter().any(
        |e| matches!(e,EngineEvent::Notice {message,..} if message.contains("permission to receive files"))
    ));
}

#[test]
fn k2_busy_publication_matches_key_and_os_owner() {
    let mut r = rig(true, FocusView::Local);
    let offer = [4; 16];
    let leg = Endpoint::Peer(HUB);
    let paths = vec![PathBuf::from("/tmp/verified")];
    r.msg(HUB, offer_files(1, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    r.host.clip.write_busy = true;
    r.part.file_terminal(cx!(r), key, leg, 1, Ok(paths.clone()));
    assert!(r.part.publication_pending(offer));
    assert!(r.part.cache_in_use(offer, r.h.token()));
    assert!(!r.part.cache_in_use([8; 16], r.h.token()));
    r.part.file_terminal(cx!(r), key, leg, 2, Err("lama"));
    assert!(r.part.publication_pending(offer));
    r.host.clip.write_busy = false;
    let now = r.at(300);
    r.part.tick_k2(cx!(r), now);
    assert!(!r.part.publication_pending(offer));
    assert!(r.part.cache_in_use(offer, r.h.token()));
    r.msg(HUB, offer_text(2, true, "teks"));
    assert!(!r.part.cache_in_use(offer, r.h.token()));
    r.msg(HUB, offer_files(3, true, offer));
    let newer = r.part.staging_key(HUB, 1, offer).unwrap();
    r.host.clip.write_busy = true;
    r.part.file_terminal(cx!(r), newer, leg, 1, Ok(paths));
    r.part.file_terminal(cx!(r), key, leg, 1, Err("lama"));
    assert!(r.part.publication_pending(offer));
    r.h.external_set_text("salinan baru");
    for _ in 0..2 {
        r.part.file_terminal(cx!(r), newer, leg, 1, Err("batal"));
    }
    assert!(!r.part.cache_in_use(offer, r.h.token()));
    r.host.clip.write_busy = false;
    let now = r.at(600);
    r.part.tick_k2(cx!(r), now);
    assert_eq!(r.h.content(), ClipContent::Text("salinan baru".into()));
    assert_eq!(
        r.host
            .sent
            .iter()
            .filter(|(_, m)| matches!(
                m,
                Message::ClipResult {
                    version: 3,
                    applied: false
                }
            ))
            .count(),
        1
    );
}

#[test]
fn k2_new_text_supersedes_busy_text() {
    let mut r = rig(true, FocusView::Local);
    r.host.clip.write_busy = true;
    r.msg(HUB, offer_text(1, true, "lama"));
    r.msg(HUB, offer_text(2, true, "baru"));
    r.host.clip.write_busy = false;
    for ms in [300, 600] {
        let now = r.at(ms);
        r.part.tick_k2(cx!(r), now);
    }
    assert_eq!(r.h.content(), ClipContent::Text("baru".into()));
    let results: Vec<_> = r
        .host
        .sent
        .iter()
        .filter_map(|(peer, m)| match m {
            Message::ClipResult { version, applied } if *peer == HUB => Some((*version, *applied)),
            _ => None,
        })
        .collect();
    assert_eq!(results, [(1, false), (2, true)]);
}

#[test]
fn k2_new_text_supersedes_busy_file_before_late_cancel() {
    let mut r = rig(true, FocusView::Local);
    let offer = [7; 16];
    r.msg(HUB, offer_files(1, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    r.host.clip.write_busy = true;
    r.part.file_terminal(
        cx!(r),
        key,
        Endpoint::Peer(HUB),
        1,
        Ok(vec!["/verified".into()]),
    );
    r.host.clip.write_busy = false;
    r.msg(HUB, offer_text(2, true, "baru"));
    assert!(!r.part.publication_pending(offer));
    let token = r.h.token();
    r.part
        .file_terminal(cx!(r), key, Endpoint::Peer(HUB), 1, Err("lama"));
    r.tick(600);
    assert_eq!(r.h.token(), token);
    assert_eq!(r.part.status, ClipboardStatus::Applied);
    assert_eq!(r.h.content(), ClipContent::Text("baru".into()));
}

#[test]
fn k2_idle_file_offer_fails_once() {
    let mut r = rig(true, FocusView::Local);
    let offer = [7; 16];
    r.msg(HUB, offer_files(1, true, offer));
    assert!(r.part.staging_key(HUB, 1, offer).is_some());
    let now = r.at(60_000);
    r.part.tick_k2(cx!(r), now);
    r.part.tick_k2(cx!(r), now);
    assert!(r.part.staging_key(HUB, 1, offer).is_none());
    assert_eq!(
        r.host
            .sent
            .iter()
            .filter(|(_, m)| matches!(
                m,
                Message::ClipResult {
                    version: 1,
                    applied: false
                }
            ))
            .count(),
        1
    );
}

#[test]
fn files_failed_answers_hub_and_stops_expecting() {
    let mut r = rig(true, FocusView::Local);
    let offer = [3; 16];
    r.msg(HUB, offer_files(2, true, offer));
    let key = r.part.staging_key(HUB, 1, offer).unwrap();
    r.part
        .file_terminal(cx!(r), key, Endpoint::Peer(HUB), 1, Err("gagal"));
    assert!(r.part.staging_key(HUB, 1, offer).is_none());
    assert_eq!(r.part.view().status, ClipboardStatus::Failed);
    assert!(matches!(
        r.host.sent.last().unwrap().1,
        Message::ClipResult {
            version: 2,
            applied: false
        }
    ));
    r.part.file_terminal(
        cx!(r),
        key,
        Endpoint::Peer(HUB),
        1,
        Ok(vec![PathBuf::from("/tmp/a")]),
    );
    assert!(r.h.writes().is_empty());
}

#[test]
fn hub_local_files_need_files_carries_local_paths() {
    let mut r = rig(false, FocusView::Peer(T1));
    let paths = vec![PathBuf::from("/tmp/p1")];
    r.h.external_set_files(paths.clone());
    let reqs = r.tick(300);
    match &reqs[..] {
        [ClipReqK2::NeedFiles {
            job:
                FileJob {
                    source: Endpoint::Local,
                    dst: Endpoint::Peer(T1),
                    ..
                },
            paths: p,
            ..
        }] => assert_eq!(p, &paths),
        other => panic!("tak terduga: {other:?}"),
    }
}

#[test]
fn permission_revoked_is_picked_up_without_permschanged() {
    let mut r = rig(true, FocusView::Local);
    let mut p = all();
    p.clip_write = false;
    r.host.perms.insert(HUB, (p, all()));
    r.msg(HUB, offer_text(1, true, "tolak"));
    assert!(r.h.writes().is_empty());
}

#[test]
fn files_for_request_matches_version_and_token() {
    let mut r = rig(true, FocusView::Local);
    r.tick(0);
    let paths = vec![PathBuf::from("/tmp/req1")];
    r.h.external_set_files(paths.clone());
    r.tick(300);
    let version = r
        .host
        .sent
        .iter()
        .find_map(|(_, m)| match m {
            Message::ClipAnnounce { version, .. } => Some(*version),
            _ => None,
        })
        .expect("pengumuman berkas");
    let key = RequestKey {
        hub: HUB,
        generation: 1,
        offer: [1; 16],
    };
    assert_eq!(
        r.part.begin_request(cx!(r), key, version, T1),
        ReadState::Ready(paths)
    );
    assert!(matches!(
        r.part.begin_request(cx!(r), key, version + 1, T1),
        ReadState::Failed(_)
    ));
    // Salinan lokal baru: versi lama tidak lagi dilayani.
    r.h.external_set_text("lain");
    r.tick(600);
    assert!(matches!(
        r.part.begin_request(cx!(r), key, version, T1),
        ReadState::Failed(_)
    ));
}
