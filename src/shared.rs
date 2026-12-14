//! Pointer bersama: keyakinan "siapa pemegang pointer" beserta aturan klaim,
//! ikut (follow) dan coba-ulang. Murni: tanpa I/O, tanpa utas, waktu disuntik.
//! Dimiliki utas pengendali, yang hanya (1) menyuapkan peristiwa dan
//! (2) menjalankan [`Act`] yang dikembalikan, urut.
//!
//! Hanya dua penulis keyakinan: (W1) perangkat mengklaim untuk DIRINYA
//! ([`Shared::claim`]); (W2) pemegang lama setelah serah-terima tepi selesai
//! ([`Shared::handed_off`]). Selebihnya hanya mengadopsi yang lebih tinggi.
//! Mematikan mode bersama menghapus keyakinan lama.

use crate::proto::{DenyReason, DeviceId, EndReason};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Gerakan yang masih antre dari masa Suppress dibuang selama ini sejak Local.
const CLAIM_GUARD: Duration = Duration::from_millis(150);
/// Jeda yang memutus akumulasi gerakan klaim.
const CLAIM_GAP: Duration = Duration::from_millis(250);
/// Piksel (|dx|+|dy|) yang harus terkumpul sebelum gerakan dianggap niat.
const CLAIM_PX: u32 = 8;
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// Follow yang bertahan lebih lama dari ini mengembalikan backoff ke awal.
const FOLLOW_STABLE: Duration = Duration::from_secs(2);

/// Urutan turunan: epoch lebih tinggi menang, lalu `None < Some`, lalu id
/// lebih tinggi. JANGAN ubah urutan field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Belief {
    pub epoch: u64,
    pub holder: Option<DeviceId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Kirim `Message::Holder` ke peer bersama `to`.
    Announce { to: DeviceId, belief: Belief },
    /// Suapkan `RouterIn::Follow { peer }`. Router mengabaikannya diam-diam
    /// bila sedang Switching/Broadcast; coba-ulang sudah dijadwalkan.
    Follow(DeviceId),
    /// Kembali ke Local (TANPA klaim), lalu panggil `on_became_local`.
    Local,
    /// Untuk UI. `None` bila mode bersama mati.
    HolderChanged(Option<DeviceId>),
}

/// Alasan akhir lease pada pemegang yang membuatnya "hilang keras": tidak
/// dicoba ulang, mouse berikutnya yang disentuh mengklaim.
pub fn hard_end(reason: EndReason) -> bool {
    match reason {
        EndReason::Released | EndReason::MonitorsChanged | EndReason::Error => false,
        EndReason::Takeover
        | EndReason::Locked
        | EndReason::Sleep
        | EndReason::Revoked
        | EndReason::Expired => true,
    }
}

/// Sama seperti [`hard_end`] untuk penolakan.
pub fn hard_deny(reason: DenyReason) -> bool {
    match reason {
        DenyReason::Busy => false,
        DenyReason::NoPermission
        | DenyReason::Locked
        | DenyReason::TakenOver
        | DenyReason::Unsupported => true,
    }
}

#[derive(Debug)]
pub struct Shared {
    me: DeviceId,
    /// Setelan sendiri menyala. Mati = tidak ada `Act` selain `HolderChanged(None)`.
    enabled: bool,
    /// Terkunci ATAU tidur: tanpa klaim, tanpa follow.
    locked: bool,
    belief: Belief,
    /// Lease saya pada pemegang yang diyakini berakhir keras.
    hard_lost: bool,
    /// Peer bersama yang online.
    peers: BTreeSet<DeviceId>,
    /// Pemegang yang sedang diikuti dan sejak kapan.
    following: Option<(DeviceId, Instant)>,
    local_since: Option<Instant>,
    acc: u32,
    last_motion: Option<Instant>,
    retry_at: Option<Instant>,
    backoff: Duration,
    /// `HolderChanged` terakhir yang dipancarkan.
    shown: Option<DeviceId>,
}

impl Shared {
    pub fn new(me: DeviceId) -> Self {
        Self {
            me,
            enabled: false,
            locked: false,
            belief: Belief::default(),
            hard_lost: false,
            peers: BTreeSet::new(),
            following: None,
            local_since: None,
            acc: 0,
            last_motion: None,
            retry_at: None,
            backoff: RETRY_MIN,
            shown: None,
        }
    }

    pub fn belief(&self) -> Belief {
        self.belief
    }

    pub fn holder(&self) -> Option<DeviceId> {
        self.belief.holder
    }

    pub fn following(&self) -> Option<DeviceId> {
        self.following.map(|(peer, _)| peer)
    }

    /// `h` peer bersama yang online dan tidak hilang keras.
    pub fn usable(&self, h: DeviceId) -> bool {
        self.peers.contains(&h) && !self.hard_lost
    }

    /// Tenggat coba-ulang follow; panggil [`Shared::tick`] saat tercapai.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.retry_at
    }

    // ------------------------------------------------------------ peristiwa

    pub fn set_enabled(&mut self, on: bool, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.enabled == on {
            return acts;
        }
        self.enabled = on;
        self.retry_at = None;
        self.backoff = RETRY_MIN;
        if on {
            self.announce_all(&mut acts);
            self.try_follow(now, &mut acts);
        } else {
            self.belief = Belief::default();
            self.following = None;
            self.hard_lost = false;
            self.acc = 0;
            self.last_motion = None;
        }
        self.show(&mut acts);
        acts
    }

    /// Kunci DAN tidur. Saat terbuka: pemegang mengumumkan lagi keyakinannya
    /// (`reassert`, TANPA epoch baru: bangun/terbuka bukan klaim, jadi klaim
    /// sungguhan yang dibuat selagi ia tak terjangkau tetap menang) supaya
    /// pengikut yang lease-nya berakhir `Locked`/`Sleep` kembali ikut; selain
    /// itu aturan follow dievaluasi lagi.
    pub fn set_locked(&mut self, locked: bool, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.locked == locked {
            return acts;
        }
        self.locked = locked;
        self.retry_at = None;
        self.backoff = RETRY_MIN;
        if !locked {
            acts = self.reassert();
            self.try_follow(now, &mut acts);
        }
        acts
    }

    /// Peer BERSAMA online. Keyakinan selalu dikirim, juga bila masih `None`.
    /// Sesi baru ke pemegang menghapus `hard_lost` (lease lama mati bersama
    /// sesi lama) dan langsung mencoba follow.
    pub fn peer_up(&mut self, id: DeviceId, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        self.peers.insert(id);
        if !self.enabled {
            return acts;
        }
        acts.push(Act::Announce {
            to: id,
            belief: self.belief,
        });
        if self.belief.holder == Some(id) {
            self.hard_lost = false;
            self.backoff = RETRY_MIN;
            self.try_follow(now, &mut acts);
        }
        acts
    }

    pub fn peer_down(&mut self, id: DeviceId) {
        self.peers.remove(&id);
    }

    /// `Message::Holder` dari `from`. Hanya diterima dari peer bersama.
    /// Lebih tinggi: adopsi (tanpa meneruskan). Lebih rendah: balas dengan
    /// keyakinan saya. Sama dan dari pemegangnya sendiri: ia masih memegang dan
    /// terjangkau lagi (`reassert`), jadi "hilang keras" dihapus.
    pub fn on_holder_msg(&mut self, from: DeviceId, other: Belief, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        if !self.enabled || !self.peers.contains(&from) {
            return acts;
        }
        if other > self.belief {
            // A claim comes from its owner. A handoff is announced by the previous
            // owner after the Focus lease has been granted. Other peers can only
            // reiterate an existing belief, not nominate a new owner.
            let handoff = self.belief.holder == Some(from)
                && other.epoch == self.belief.epoch.saturating_add(1)
                && other.holder.is_some();
            // A disconnected spoke can learn who took over, but never follow
            // an unconnected device. Preserve the epoch for its next local claim.
            if other.epoch == 0
                || other.epoch >= u64::MAX - 1
                || other.epoch.saturating_sub(self.belief.epoch) > 1_000_000
                || (other.holder != Some(from)
                    && !handoff
                    && !(self.belief.epoch == 0 && other.holder == Some(self.me)))
            {
                return acts;
            }
            self.belief = other;
            self.hard_lost = false;
            self.retry_at = None;
            self.backoff = RETRY_MIN;
            self.acc = 0;
            if other.holder == Some(self.me) && self.following.is_some() {
                acts.push(Act::Local);
            }
            self.try_follow(now, &mut acts);
            self.show(&mut acts);
        } else if other < self.belief {
            acts.push(Act::Announce {
                to: from,
                belief: self.belief,
            });
        } else if self.hard_lost && other.holder == Some(from) {
            self.hard_lost = false;
            self.try_follow(now, &mut acts);
        }
        acts
    }

    /// Router masuk `Remote{follow}` ke `peer` (follow dikabulkan, atau masuk
    /// lewat tepi ke peer bersama).
    pub fn on_following(&mut self, peer: DeviceId, now: Instant) {
        self.following = Some((peer, now));
        // Grant lama dari peer yang BUKAN (lagi) pemegang: coba-ulang ke
        // pemegang tetap hidup, supaya host ini tidak menempel di sana.
        if self.belief.holder == Some(peer) {
            self.retry_at = None;
        } else {
            self.arm_if_wanted(now);
        }
    }

    /// Router kembali ke `State::Local` dari Remote, apa pun sebabnya. Bila
    /// pemegang masih bisa dipakai, coba-ulang dijadwalkan (tanpa klaim).
    pub fn on_became_local(&mut self, now: Instant) {
        self.landed(now);
        self.arm_if_wanted(now);
    }

    /// Lease Follow/Focus saya pada `peer` ditolak atau berakhir. `hard`:
    /// lihat [`hard_end`]/[`hard_deny`]; kegagalan `set_mode(Suppress)`
    /// (WouldBlock/PermissionDenied) dan `Unavailable` = `false`. Urutan
    /// terhadap `on_became_local` bebas.
    pub fn on_follow_ended(&mut self, peer: DeviceId, hard: bool, now: Instant) {
        if self.following() == Some(peer) {
            self.landed(now);
        }
        if hard && self.belief.holder == Some(peer) {
            self.hard_lost = true;
            self.retry_at = None;
        } else {
            self.arm_if_wanted(now);
        }
    }

    /// C1. HANYA `Captured::Input{Motion}` dari jembatan capture (bukan
    /// `Captured::Pointer`, bukan umpan Injected). `idle_local` = router
    /// `is_local()`, capture Observe, sumber berjalan. Butuh peer bersama yang
    /// online ATAU pemegang yang pernah dikenal: sentuhan selagi pemegang (satu-
    /// satunya peer) tak terjangkau tetap klaim, sehingga sesi barunya tidak
    /// merebut input pengguna yang sedang bekerja di sini.
    pub fn on_physical_motion(
        &mut self,
        dx: i32,
        dy: i32,
        at: Instant,
        idle_local: bool,
    ) -> Vec<Act> {
        let lost = self
            .belief
            .holder
            .is_none_or(|h| h != self.me && !self.usable(h));
        let fresh = self.local_since.is_none_or(|since| {
            at.checked_duration_since(since)
                .is_some_and(|d| d >= CLAIM_GUARD)
        });
        if !(self.enabled
            && !self.locked
            && idle_local
            && self.following.is_none()
            && (!self.peers.is_empty() || self.belief.holder.is_some())
            && lost
            && fresh)
        {
            self.acc = 0;
            return Vec::new();
        }
        if self
            .last_motion
            .is_some_and(|last| at.saturating_duration_since(last) >= CLAIM_GAP)
        {
            self.acc = 0;
        }
        self.last_motion = Some(at);
        self.acc = self
            .acc
            .saturating_add(dx.unsigned_abs())
            .saturating_add(dy.unsigned_abs());
        if self.acc < CLAIM_PX {
            return Vec::new();
        }
        self.claim()
    }

    /// W1: C1, serta C2 (chord darurat) dan C3 (pengguna meminta kembali ke
    /// sini) yang dipanggil eksplisit SETELAH router kembali Local. Mati
    /// selagi terkunci atau mode bersama mati.
    pub fn claim(&mut self) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.enabled && !self.locked {
            self.write(self.me, &mut acts);
        }
        acts
    }

    /// Lease seorang pengikut pada saya kedaluwarsa (tautan senyap). Bagi pengikut
    /// itu `Expired` = hilang keras, jadi pemegang mengumumkan lagi keyakinannya:
    /// `Holder` antre di sesi yang sama dan pengikut ikut lagi begitu tautan
    /// pulih (lihat `on_holder_msg`), tanpa menunggu mouse-nya disentuh. TANPA
    /// epoch baru: klaim sungguhan yang dibuat selama tautan senyap tetap menang.
    pub fn reassert(&mut self) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.enabled && !self.locked && self.belief.holder == Some(self.me) {
            self.announce_all(&mut acts);
        }
        acts
    }

    /// W2: serah-terima tepi ke peer bersama `to` selesai (`FocusChanged(Peer)`
    /// untuk lease Focus sudah diterapkan). Saya kini mengikuti `to`.
    pub fn handed_off(&mut self, to: DeviceId, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.enabled {
            self.on_following(to, now);
            self.write(to, &mut acts);
        }
        acts
    }

    /// Saya menolak LeaseRequest `to` karena tidak sepakat: kirim keyakinan.
    pub fn denied_request(&self, to: DeviceId) -> Option<Act> {
        (self.enabled && self.peers.contains(&to)).then_some(Act::Announce {
            to,
            belief: self.belief,
        })
    }

    /// Coba-ulang follow yang jatuh tempo: umumkan keyakinan ke pemegang
    /// (memperbaiki `Holder` yang hilang lewat balasan-bila-basi), lalu follow.
    pub fn tick(&mut self, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        if self.retry_at.is_some_and(|at| at <= now) {
            self.retry_at = None;
            if let Some(h) = self.want_follow() {
                acts.push(Act::Announce {
                    to: h,
                    belief: self.belief,
                });
                self.try_follow(now, &mut acts);
            }
        }
        acts
    }

    // -------------------------------------------------------------- internal

    /// Epoch saya selalu = epoch tertinggi yang pernah terlihat (yang lebih
    /// tinggi pasti diadopsi), jadi `+1` di sini = `max(terlihat) + 1`.
    /// Local control takes precedence even if older state exhausted the counter.
    fn write(&mut self, holder: DeviceId, acts: &mut Vec<Act>) {
        let epoch = self
            .belief
            .epoch
            .checked_add(1)
            .filter(|n| *n < u64::MAX - 1)
            .unwrap_or(1);
        if holder == self.me {
            self.following = None;
        }
        self.belief = Belief {
            epoch,
            holder: Some(holder),
        };
        self.hard_lost = false;
        self.retry_at = None;
        self.backoff = RETRY_MIN;
        self.acc = 0;
        self.announce_all(acts);
        self.show(acts);
    }

    fn announce_all(&self, acts: &mut Vec<Act>) {
        let belief = self.belief;
        acts.extend(self.peers.iter().map(|&to| Act::Announce { to, belief }));
    }

    fn show(&mut self, acts: &mut Vec<Act>) {
        let holder = self.belief.holder.filter(|_| self.enabled);
        if holder != self.shown {
            self.shown = holder;
            acts.push(Act::HolderChanged(holder));
        }
    }

    fn want_follow(&self) -> Option<DeviceId> {
        let h = self.belief.holder.filter(|h| *h != self.me)?;
        (self.enabled && !self.locked && self.usable(h) && self.following() != Some(h)).then_some(h)
    }

    /// Setiap percobaan menjadwalkan percobaan berikutnya; `on_following`
    /// membatalkannya. Jadi follow yang diabaikan router tetap dicoba ulang.
    fn try_follow(&mut self, now: Instant, acts: &mut Vec<Act>) {
        if let Some(h) = self.want_follow() {
            acts.push(Act::Follow(h));
            self.arm(now);
        }
    }

    fn arm(&mut self, now: Instant) {
        self.retry_at = Some(now + self.backoff);
        self.backoff = (self.backoff * 2).min(RETRY_MAX);
    }

    fn arm_if_wanted(&mut self, now: Instant) {
        if self.retry_at.is_none() && self.want_follow().is_some() {
            self.arm(now);
        }
    }

    fn landed(&mut self, now: Instant) {
        if let Some((_, since)) = self.following.take() {
            if now.saturating_duration_since(since) > FOLLOW_STABLE {
                self.backoff = RETRY_MIN;
            }
        }
        self.local_since = Some(now);
        self.acc = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const A: DeviceId = [1; 32];
    const B: DeviceId = [2; 32];
    const C: DeviceId = [3; 32];

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn b(epoch: u64, holder: Option<DeviceId>) -> Belief {
        Belief { epoch, holder }
    }

    fn ann(to: DeviceId, epoch: u64, holder: Option<DeviceId>) -> Act {
        Act::Announce {
            to,
            belief: b(epoch, holder),
        }
    }

    /// `me` menyala dengan `peers` online; `Act` awal dibuang.
    fn node(me: DeviceId, peers: &[DeviceId], t: Instant) -> Shared {
        let mut s = Shared::new(me);
        s.set_enabled(true, t);
        for &p in peers {
            s.peer_up(p, t);
        }
        s
    }

    #[test]
    fn belief_order() {
        assert!(b(1, None) > b(0, Some(C)));
        assert!(b(1, Some(A)) > b(1, None));
        assert!(b(1, Some(B)) > b(1, Some(A)));
        assert_eq!(Belief::default(), b(0, None));
    }

    #[test]
    fn reasons() {
        use DenyReason as D;
        use EndReason as E;
        let hard = [E::Takeover, E::Locked, E::Sleep, E::Revoked, E::Expired];
        assert!(hard.into_iter().all(hard_end));
        assert!(![E::Released, E::MonitorsChanged, E::Error]
            .into_iter()
            .any(hard_end));
        let hard = [D::NoPermission, D::Locked, D::TakenOver, D::Unsupported];
        assert!(hard.into_iter().all(hard_deny));
        assert!(!hard_deny(D::Busy));
    }

    #[test]
    fn peer_up_announces_even_none_and_disabled_is_silent() {
        let t = Instant::now();
        let mut s = Shared::new(A);
        assert_eq!(s.peer_up(B, t), vec![]);
        assert_eq!(s.claim(), vec![]);
        assert_eq!(s.on_holder_msg(B, b(5, Some(B)), t), vec![]);
        assert_eq!(s.on_physical_motion(50, 0, t, true), vec![]);
        assert_eq!(s.handed_off(B, t), vec![]);
        assert_eq!(s.denied_request(B), None);
        assert_eq!(s.belief(), b(0, None));
        // menyala: umumkan ke semua, juga keyakinan None
        assert_eq!(s.set_enabled(true, t), vec![ann(B, 0, None)]);
        assert_eq!(s.peer_up(C, t), vec![ann(C, 0, None)]);
        assert_eq!(s.denied_request(C), Some(ann(C, 0, None)));
        assert_eq!(s.denied_request([9; 32]), None);
    }

    #[test]
    fn merge_adopts_higher_replies_to_lower_ignores_strangers() {
        let t = Instant::now();
        let mut s = node(A, &[B], t);
        // bukan peer bersama: diabaikan
        assert_eq!(s.on_holder_msg(C, b(9, Some(C)), t), vec![]);
        // lebih tinggi: adopsi + follow + UI, tanpa meneruskan
        assert_eq!(
            s.on_holder_msg(B, b(3, Some(B)), t),
            vec![Act::Follow(B), Act::HolderChanged(Some(B))]
        );
        // sama: diam
        assert_eq!(s.on_holder_msg(B, b(3, Some(B)), t), vec![]);
        // lebih rendah: balas
        assert_eq!(
            s.on_holder_msg(B, b(2, Some(B)), t),
            vec![ann(B, 3, Some(B))]
        );
        assert_eq!(s.belief(), b(3, Some(B)));
        // W1 memakai epoch tertinggi yang terlihat + 1
        assert_eq!(
            s.claim(),
            vec![ann(B, 4, Some(A)), Act::HolderChanged(Some(A))]
        );
    }

    #[test]
    fn adopting_self_while_following_returns_local() {
        let t = Instant::now();
        let mut s = node(A, &[B, C], t);
        s.on_holder_msg(C, b(1, Some(C)), t);
        s.on_following(C, t);
        assert!(s.on_holder_msg(B, b(2, Some(A)), t).is_empty());
        assert_eq!(
            s.on_holder_msg(C, b(2, Some(A)), t),
            vec![Act::Local, Act::HolderChanged(Some(A))]
        );
    }

    #[test]
    fn claim_overflow_and_w2() {
        let t = Instant::now();
        let mut s = node(A, &[B, C], t);
        s.claim();
        assert_eq!(
            s.handed_off(B, t),
            vec![
                ann(B, 2, Some(B)),
                ann(C, 2, Some(B)),
                Act::HolderChanged(Some(B))
            ]
        );
        assert_eq!(s.following(), Some(B));
        assert_eq!(s.next_deadline(), None);
        // epoch penuh: tidak ada tulisan, tidak panik
        s.on_became_local(t);
        s.on_holder_msg(B, b(u64::MAX, Some(B)), t);
        assert_eq!(s.belief(), b(2, Some(B)));
        s.claim();
        assert_eq!(s.belief(), b(3, Some(A)));
        assert!(s.tick(t + RETRY_MAX).is_empty());
        s.belief = b(u64::MAX, Some(B));
        s.claim();
        assert_eq!(s.holder(), Some(A));
    }

    #[test]
    fn c1_accumulation_and_guards() {
        let t = Instant::now();
        let mut s = node(A, &[], t);
        // tanpa peer bersama: tidak ada klaim
        assert_eq!(s.on_physical_motion(50, 0, t, true), vec![]);
        s.peer_up(B, t);
        // di bawah ambang
        assert_eq!(s.on_physical_motion(3, -4, t, true), vec![]);
        // jeda >= 250 ms memutus akumulasi
        assert_eq!(s.on_physical_motion(7, 0, t + ms(250), true), vec![]);
        // tidak idle-local: akumulasi dibuang
        assert_eq!(s.on_physical_motion(50, 0, t + ms(260), false), vec![]);
        assert_eq!(s.on_physical_motion(4, 0, t + ms(270), true), vec![]);
        assert_eq!(
            s.on_physical_motion(0, -4, t + ms(500), true),
            vec![ann(B, 1, Some(A)), Act::HolderChanged(Some(A))]
        );
        // sudah pemegang: tidak mengklaim lagi
        assert_eq!(s.on_physical_motion(50, 0, t + ms(510), true), vec![]);
    }

    #[test]
    fn c1_needs_unusable_holder_guard_and_unlocked() {
        let t = Instant::now();
        let mut s = node(A, &[B], t);
        s.on_holder_msg(B, b(1, Some(B)), t);
        s.on_following(B, t);
        // pemegang bisa dipakai: gerakan tidak mengklaim
        s.on_became_local(t + ms(100));
        assert_eq!(s.on_physical_motion(50, 0, t + ms(400), true), vec![]);
        // hilang keras: 150 ms pertama setelah Local dibuang (antrean Suppress)
        s.on_follow_ended(B, true, t + ms(100));
        assert!(!s.usable(B));
        assert_eq!(s.next_deadline(), None);
        assert_eq!(s.on_physical_motion(50, 0, t + ms(249), true), vec![]);
        assert_eq!(s.on_physical_motion(50, 0, t + ms(50), true), vec![]);
        // terkunci: tidak ada klaim, juga lewat chord
        s.set_locked(true, t);
        assert_eq!(s.on_physical_motion(50, 0, t + ms(300), true), vec![]);
        assert_eq!(s.claim(), vec![]);
        s.set_locked(false, t);
        assert_eq!(
            s.on_physical_motion(50, 0, t + ms(300), true),
            vec![ann(B, 2, Some(A)), Act::HolderChanged(Some(A))]
        );
        assert!(s.usable(B));
    }

    #[test]
    fn retry_backoff_doubles_to_cap_and_resets_after_stable_follow() {
        let t = Instant::now();
        let mut s = node(A, &[B], t);
        s.on_holder_msg(B, b(1, Some(B)), t);
        let mut now = t;
        let mut gaps = Vec::new();
        for _ in 0..7 {
            s.on_follow_ended(B, false, now); // Busy: tenggat tidak berubah
            let at = s.next_deadline().unwrap();
            gaps.push((at - now).as_secs());
            assert_eq!(s.tick(at - ms(1)), vec![]);
            assert_eq!(s.tick(at), vec![ann(B, 1, Some(B)), Act::Follow(B)]);
            now = at;
        }
        assert_eq!(gaps, [1, 2, 4, 8, 16, 30, 30]);
        // follow singkat tidak mengembalikan backoff
        s.on_following(B, now);
        assert_eq!(s.next_deadline(), None);
        s.on_became_local(now + ms(500));
        assert_eq!(s.next_deadline(), Some(now + ms(500) + RETRY_MAX));
        // follow > 2 s mengembalikannya, urutan dua panggilan bebas
        s.on_following(B, now);
        s.on_follow_ended(B, false, now + ms(2001));
        s.on_became_local(now + ms(2001));
        assert_eq!(s.next_deadline(), Some(now + ms(3001)));
    }

    #[test]
    fn hard_lost_stops_retry_until_adopt_or_new_session() {
        let t = Instant::now();
        let mut s = node(A, &[B, C], t);
        s.on_holder_msg(B, b(1, Some(B)), t);
        s.on_following(B, t);
        // akhir lease pada peer yang BUKAN pemegang tidak berarti apa-apa
        s.on_follow_ended(C, true, t);
        assert!(s.usable(B));
        s.on_follow_ended(B, true, t);
        s.on_became_local(t);
        assert!(!s.usable(B));
        assert_eq!(s.next_deadline(), None);
        // keyakinan tidak pernah kembali ke None
        assert_eq!(s.belief(), b(1, Some(B)));
        // sesi baru ke pemegang: coba lagi
        assert_eq!(s.peer_up(B, t), vec![ann(B, 1, Some(B)), Act::Follow(B)]);
        s.on_follow_ended(B, true, t);
        // adopsi menghapusnya
        assert_eq!(
            s.on_holder_msg(C, b(2, Some(C)), t),
            vec![Act::Follow(C), Act::HolderChanged(Some(C))]
        );
    }

    #[test]
    fn locked_never_follows_and_unlock_reevaluates() {
        let t = Instant::now();
        let mut s = node(A, &[B], t);
        s.on_holder_msg(B, b(1, Some(B)), t);
        s.on_following(B, t);
        assert_eq!(s.set_locked(true, t), vec![]);
        s.on_became_local(t);
        assert_eq!(s.next_deadline(), None);
        // adopsi tetap jalan selagi terkunci, follow tidak
        assert_eq!(s.on_holder_msg(B, b(2, Some(B)), t), vec![]);
        assert_eq!(s.peer_up(B, t), vec![ann(B, 2, Some(B))]);
        assert_eq!(s.tick(t + ms(60_000)), vec![]);
        assert_eq!(s.set_locked(false, t), vec![Act::Follow(B)]);
        // pemegang yang membuka kunci menegaskan ulang dirinya
        let mut h = node(B, &[A], t);
        h.claim();
        h.set_locked(true, t);
        // ... TANPA epoch baru (seperti `reassert`)
        assert_eq!(h.set_locked(false, t), vec![ann(A, 1, Some(B))]);
        assert_eq!(h.belief(), b(1, Some(B)));
    }

    #[test]
    fn following_a_non_holder_keeps_the_retry_toward_the_holder() {
        let t = Instant::now();
        let mut s = node(B, &[A, C], t);
        // Follow(A) masih di jalan ketika keyakinan lebih baru (C) tiba; router
        // (Switching) mengabaikan Follow(C).
        s.on_holder_msg(A, b(1, Some(A)), t);
        assert_eq!(
            s.on_holder_msg(C, b(2, Some(C)), t),
            vec![Act::Follow(C), Act::HolderChanged(Some(C))]
        );
        // Grant A tiba: mengikuti A, yang BUKAN pemegang. Coba-ulang tetap hidup.
        s.on_following(A, t);
        let at = s.next_deadline().expect("coba-ulang ke pemegang hilang");
        assert_eq!(s.tick(at), vec![ann(C, 2, Some(C)), Act::Follow(C)]);
        s.on_following(C, at);
        assert_eq!(s.next_deadline(), None);
    }

    #[test]
    fn c1_claims_when_the_known_holder_is_gone_even_with_no_peer_online() {
        let t = Instant::now();
        let mut s = node(B, &[A], t);
        s.on_holder_msg(A, b(1, Some(A)), t);
        s.on_following(A, t);
        // Sesi ke pemegang (satu-satunya peer) putus.
        s.peer_down(A);
        s.on_became_local(t);
        s.on_follow_ended(A, true, t);
        assert_eq!(
            s.on_physical_motion(10, 0, t + ms(200), true),
            vec![Act::HolderChanged(Some(B))]
        );
        // Sesi baru: klaim itu diumumkan dan menang atas keyakinan lama A.
        assert_eq!(s.peer_up(A, t), vec![ann(A, 2, Some(B))]);
        assert_eq!(
            s.on_holder_msg(A, b(1, Some(A)), t),
            vec![ann(A, 2, Some(B))]
        );
    }

    #[test]
    fn holder_reasserts_after_a_follower_expiry_and_the_follower_follows_again() {
        let t = Instant::now();
        let mut h = node(A, &[B], t);
        // bukan pemegang (belum ada klaim): tidak ada yang diumumkan
        assert_eq!(h.reassert(), vec![]);
        h.claim();
        // epoch TIDAK naik
        assert_eq!(h.reassert(), vec![ann(B, 1, Some(A))]);
        // pengikut yang lease-nya kedaluwarsa (keras) ikut lagi; yang masih
        // mengikuti, atau pengumuman sama dari pihak ketiga, tidak berbuat apa-apa
        let mut f = node(B, &[A, C], t);
        f.on_holder_msg(A, b(1, Some(A)), t);
        f.on_following(A, t);
        assert_eq!(f.on_holder_msg(A, b(1, Some(A)), t), vec![]);
        f.on_follow_ended(A, true, t);
        assert!(!f.usable(A));
        assert_eq!(f.on_holder_msg(C, b(1, Some(A)), t), vec![]);
        assert!(!f.usable(A));
        assert_eq!(f.on_holder_msg(A, b(1, Some(A)), t), vec![Act::Follow(A)]);
        // klaim pengikut selama tautan senyap menang atas pengumuman ulang itu
        let mut g = node(B, &[A], t);
        g.on_holder_msg(A, b(1, Some(A)), t);
        g.on_follow_ended(A, true, t);
        g.claim();
        assert_eq!(
            g.on_holder_msg(A, b(1, Some(A)), t),
            vec![ann(A, 2, Some(B))]
        );
        assert_eq!(h.on_holder_msg(B, b(2, Some(B)), t)[0], Act::Follow(B));
        // terkunci atau bukan pemegang lagi: diam
        assert_eq!(h.reassert(), vec![]);
        let mut l = node(A, &[B], t);
        l.claim();
        l.set_locked(true, t);
        assert_eq!(l.reassert(), vec![]);
    }

    #[test]
    fn holder_changed_tracks_enabled() {
        let t = Instant::now();
        let mut s = node(A, &[B], t);
        s.on_holder_msg(B, b(1, Some(B)), t);
        assert_eq!(s.set_enabled(false, t), vec![Act::HolderChanged(None)]);
        assert_eq!(s.next_deadline(), None);
        assert_eq!(s.set_enabled(true, t), vec![ann(B, 0, None)]);
    }

    // ------------------------------------------------------------- simulasi

    /// N `Shared` dirangkai dengan antrean pesan dalam memori. Model router/
    /// lease: Follow dikabulkan bila ada tautan dan target tidak terkunci
    /// serta tidak sedang mengikuti (router Local); perangkat yang berhenti
    /// menjadi pemegang mengakhiri semua lease pengikutnya.
    struct Sim {
        now: Instant,
        nodes: Vec<Shared>,
        links: BTreeSet<(usize, usize)>,
        queue: VecDeque<(usize, usize, Belief)>,
        /// Satu `Announce` (dari, ke) berikutnya hilang.
        drop: Option<(usize, usize)>,
        /// Jumlah `Act` selain `HolderChanged` per node.
        acts: Vec<usize>,
    }

    fn id(i: usize) -> DeviceId {
        [i as u8 + 1; 32]
    }

    fn idx(d: DeviceId) -> usize {
        d[0] as usize - 1
    }

    fn fresh(i: usize, now: Instant) -> Shared {
        let mut s = Shared::new(id(i));
        s.set_enabled(true, now);
        s
    }

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Up(usize, usize),
        Down(usize, usize),
        /// Gerakan fisik 10 px.
        Touch(usize),
        /// Dua gerakan fisik sebelum pesan apa pun terkirim.
        Both(usize, usize),
        Chord(usize),
        Lock(usize),
        Unlock(usize),
        Restart(usize),
        /// Serah-terima tepi dari pemegang ke peer (W2).
        Handoff(usize, usize),
        /// Local tak sengaja (ForceLocal / akhir lease sementara).
        Kick(usize),
        Drop(usize, usize),
        Wait(u64),
        /// `Wait` tanpa satu pun `Act` dari node mana pun.
        Quiet(u64),
        /// Persis node-node ini yang tidak mengikuti siapa pun; setiap
        /// pengikut mengikuti pemegang yang ia yakini dan yang yakin dirinya
        /// pemegang.
        Local(&'static [usize]),
        /// Semua node meyakini pemegang ini pada epoch ini.
        Holder(usize, u64),
    }

    impl Sim {
        fn new(n: usize) -> Self {
            let now = Instant::now();
            Self {
                now,
                nodes: (0..n).map(|i| fresh(i, now)).collect(),
                links: BTreeSet::new(),
                queue: VecDeque::new(),
                drop: None,
                acts: vec![0; n],
            }
        }

        fn linked(&self, a: usize, b: usize) -> bool {
            self.links.contains(&(a.min(b), a.max(b)))
        }

        fn apply(&mut self, i: usize, acts: Vec<Act>) {
            for act in acts {
                if !matches!(act, Act::HolderChanged(_)) {
                    self.acts[i] += 1;
                }
                match act {
                    Act::HolderChanged(_) => {}
                    Act::Announce { to, belief } => {
                        let to = idx(to);
                        if self.drop == Some((i, to)) {
                            self.drop = None;
                        } else {
                            self.queue.push_back((i, to, belief));
                        }
                    }
                    Act::Follow(h) => {
                        let t = idx(h);
                        let target = &self.nodes[t];
                        if self.linked(i, t) && !target.locked && target.following.is_none() {
                            self.nodes[i].on_following(h, self.now);
                            self.cease(i, false);
                        } else {
                            let hard = target.locked;
                            self.nodes[i].on_follow_ended(h, hard, self.now);
                        }
                    }
                    Act::Local => self.nodes[i].on_became_local(self.now),
                }
            }
        }

        /// `i` berhenti menjadi pemegang: lease para pengikutnya berakhir.
        fn cease(&mut self, i: usize, hard: bool) {
            let now = self.now;
            for f in &mut self.nodes {
                if f.following() == Some(id(i)) {
                    f.on_became_local(now);
                    f.on_follow_ended(id(i), hard, now);
                }
            }
        }

        fn pump(&mut self) {
            let mut n = 0;
            while let Some((from, to, belief)) = self.queue.pop_front() {
                n += 1;
                assert!(n < 1000, "pesan tidak pernah reda");
                if self.linked(from, to) {
                    let acts = self.nodes[to].on_holder_msg(id(from), belief, self.now);
                    self.apply(to, acts);
                }
            }
        }

        fn touch(&mut self, i: usize) {
            let idle = self.nodes[i].following.is_none();
            let acts = self.nodes[i].on_physical_motion(10, 0, self.now, idle);
            self.apply(i, acts);
        }

        fn down(&mut self, a: usize, b: usize) {
            self.links.remove(&(a.min(b), a.max(b)));
            for (x, y) in [(a, b), (b, a)] {
                self.nodes[x].peer_down(id(y));
                if self.nodes[x].following() == Some(id(y)) {
                    self.nodes[x].on_became_local(self.now);
                    self.nodes[x].on_follow_ended(id(y), true, self.now);
                }
            }
        }

        fn wait(&mut self, millis: u64) {
            let end = self.now + ms(millis);
            while let Some(at) = self
                .nodes
                .iter()
                .filter_map(Shared::next_deadline)
                .filter(|at| *at <= end)
                .min()
            {
                self.now = self.now.max(at);
                for i in 0..self.nodes.len() {
                    let acts = self.nodes[i].tick(self.now);
                    self.apply(i, acts);
                }
                self.pump();
            }
            self.now = end;
        }

        fn run(&mut self, op: Op) {
            match op {
                Op::Up(a, b) => {
                    self.links.insert((a.min(b), a.max(b)));
                    for (x, y) in [(a, b), (b, a)] {
                        let acts = self.nodes[x].peer_up(id(y), self.now);
                        self.apply(x, acts);
                    }
                }
                Op::Down(a, b) => self.down(a, b),
                Op::Touch(i) => self.touch(i),
                Op::Both(a, b) => {
                    self.touch(a);
                    self.touch(b);
                }
                Op::Chord(i) => {
                    if self.nodes[i].following.is_some() {
                        self.nodes[i].on_became_local(self.now);
                    }
                    let acts = self.nodes[i].claim();
                    self.apply(i, acts);
                }
                Op::Lock(i) => {
                    let acts = self.nodes[i].set_locked(true, self.now);
                    self.apply(i, acts);
                    if self.nodes[i].following.is_some() {
                        self.nodes[i].on_became_local(self.now);
                    }
                    self.cease(i, true);
                }
                Op::Unlock(i) => {
                    let acts = self.nodes[i].set_locked(false, self.now);
                    self.apply(i, acts);
                }
                Op::Restart(i) => {
                    for p in 0..self.nodes.len() {
                        if self.linked(i, p) {
                            self.down(i, p);
                        }
                    }
                    self.queue.retain(|&(from, to, _)| from != i && to != i);
                    self.nodes[i] = fresh(i, self.now);
                }
                Op::Handoff(a, b) => {
                    // b menyerah (yield, tanpa klaim) lalu mengabulkan Focus
                    if self.nodes[b].following() == Some(id(a)) {
                        self.nodes[b].on_became_local(self.now);
                    }
                    let acts = self.nodes[a].handed_off(id(b), self.now);
                    self.apply(a, acts);
                    self.cease(a, false);
                }
                Op::Kick(i) => {
                    let h = self.nodes[i].following().expect("Kick butuh pengikut");
                    self.nodes[i].on_became_local(self.now);
                    self.nodes[i].on_follow_ended(h, false, self.now);
                }
                Op::Drop(a, b) => self.drop = Some((a, b)),
                Op::Wait(millis) => self.wait(millis),
                Op::Quiet(millis) => {
                    let before = self.acts.clone();
                    self.wait(millis);
                    assert_eq!(self.acts, before, "ada aktivitas selagi diam");
                }
                Op::Local(want) => {
                    let mut local = Vec::new();
                    for (i, s) in self.nodes.iter().enumerate() {
                        let Some(h) = s.following() else {
                            local.push(i);
                            continue;
                        };
                        assert_eq!(s.holder(), Some(h), "node {i} mengikuti bukan pemegang");
                        assert_eq!(self.nodes[idx(h)].holder(), Some(h));
                        assert_eq!(self.nodes[idx(h)].following(), None);
                    }
                    assert_eq!(local, want);
                }
                Op::Holder(h, epoch) => {
                    for s in &self.nodes {
                        assert_eq!(s.belief(), b(epoch, Some(id(h))));
                    }
                }
            }
            self.pump();
        }
    }

    #[test]
    fn simulation_converges_to_one_holder() {
        use Op::*;
        const MESH: [Op; 3] = [Up(0, 1), Up(0, 2), Up(1, 2)];
        let table: &[(&str, usize, &[Op], &[Op])] = &[
            (
                "mulai + sentuhan pertama (2)",
                2,
                &[Up(0, 1)],
                &[Local(&[0, 1]), Touch(1), Local(&[1]), Holder(1, 1)],
            ),
            (
                "mulai + sentuhan pertama (3)",
                3,
                &MESH,
                &[Touch(0), Local(&[0]), Holder(0, 1), Quiet(120_000)],
            ),
            (
                "klaim serentak (2): id lebih tinggi menang",
                2,
                &[Up(0, 1)],
                &[Both(0, 1), Local(&[1]), Holder(1, 1)],
            ),
            (
                "klaim serentak (3)",
                3,
                &MESH,
                &[Both(2, 0), Local(&[2]), Holder(2, 1), Quiet(120_000)],
            ),
            (
                "restart (epoch nol) mengadopsi keyakinan lebih tinggi",
                2,
                &[Up(0, 1)],
                &[
                    Touch(0),
                    Chord(1),
                    Chord(0),
                    Holder(0, 3),
                    Restart(0),
                    Local(&[0, 1]),
                    Up(0, 1),
                    Local(&[0]),
                    Holder(0, 3),
                ],
            ),
            (
                "pemegang terkunci: mouse berikutnya mengklaim",
                3,
                &MESH,
                &[
                    Touch(0),
                    Lock(0),
                    Local(&[0, 1, 2]),
                    Quiet(120_000),
                    Touch(1),
                    Local(&[0, 1]),
                    Holder(1, 2),
                    Unlock(0),
                    Local(&[1]),
                ],
            ),
            (
                "pemegang terkunci lalu terbuka tanpa klaim lain",
                2,
                &[Up(0, 1)],
                &[
                    Touch(0),
                    Lock(0),
                    Local(&[0, 1]),
                    Unlock(0),
                    Local(&[0]),
                    Holder(0, 1),
                ],
            ),
            (
                "pemegang bangun setelah klaim lain: klaim itu menang (id pemegang lebih tinggi)",
                3,
                &MESH,
                &[
                    Touch(2),
                    Lock(2),
                    Down(2, 0),
                    Down(2, 1),
                    Wait(200),
                    Touch(1),
                    Local(&[1, 2]),
                    Unlock(2),
                    Up(2, 0),
                    Up(2, 1),
                    Local(&[1]),
                    Holder(1, 2),
                ],
            ),
            (
                "tautan pemegang putus (3)",
                3,
                &MESH,
                &[
                    Touch(0),
                    Down(0, 1),
                    Down(0, 2),
                    Local(&[0, 1, 2]),
                    Quiet(120_000),
                    Touch(1),
                    Local(&[0, 1]),
                    Up(0, 1),
                    Up(0, 2),
                    Local(&[1]),
                    Holder(1, 2),
                ],
            ),
            (
                "tautan pemegang putus (2): sesi baru diikuti lagi",
                2,
                &[Up(0, 1)],
                &[
                    Touch(0),
                    Down(0, 1),
                    Wait(200),
                    Local(&[0, 1]),
                    Up(0, 1),
                    Local(&[0]),
                    Holder(0, 1),
                ],
            ),
            (
                "tautan pemegang putus (2): sentuhan selama putus mengklaim",
                2,
                &[Up(0, 1)],
                &[
                    Touch(0),
                    Down(0, 1),
                    Wait(200),
                    Touch(1),
                    Local(&[0, 1]),
                    Up(0, 1),
                    Local(&[1]),
                    Holder(1, 2),
                ],
            ),
            (
                "local tak sengaja: gerakan tidak mengklaim, coba-ulang mengikuti",
                2,
                &[Up(0, 1)],
                &[
                    Touch(0),
                    Wait(2001), // follow stabil: backoff kembali 1 s
                    Kick(1),
                    Wait(200),
                    Touch(1),
                    Local(&[0, 1]),
                    Holder(0, 1),
                    Wait(800),
                    Local(&[0]),
                    Holder(0, 1),
                ],
            ),
            (
                "klaim chord",
                3,
                &MESH,
                &[Touch(0), Chord(2), Local(&[2]), Holder(2, 2)],
            ),
            (
                "serah-terima W2: node ketiga mengikuti pemegang baru",
                3,
                &MESH,
                &[
                    Touch(0),
                    Handoff(0, 1),
                    Local(&[1]),
                    Holder(1, 2),
                    Quiet(120_000),
                ],
            ),
            (
                "Holder hilang diperbaiki pengumuman coba-ulang",
                3,
                &MESH,
                &[
                    Touch(0),
                    Wait(2001),
                    Drop(0, 1),
                    Handoff(0, 2),
                    Local(&[1, 2]),
                    Wait(1000),
                    Local(&[2]),
                    Holder(2, 2),
                ],
            ),
            (
                "hub (C hanya melihat A): C local tanpa bolak-balik",
                3,
                &[Up(0, 1), Up(0, 2)],
                &[
                    Touch(0),
                    Wait(2001),
                    Local(&[0]),
                    Chord(1),
                    Local(&[1, 2]),
                    Wait(1000),
                    Local(&[1, 2]),
                    Quiet(120_000),
                ],
            ),
        ];
        for &(name, n, setup, ops) in table {
            let mut sim = Sim::new(n);
            for (step, &op) in setup.iter().chain(ops).enumerate() {
                let run = std::panic::AssertUnwindSafe(|| sim.run(op));
                if let Err(e) = std::panic::catch_unwind(run) {
                    eprintln!("skenario \"{name}\" gagal di langkah {step}: {op:?}");
                    std::panic::resume_unwind(e);
                }
            }
        }
    }
}
