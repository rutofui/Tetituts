//! Pairing kode 6 digit (ALPN `pair/1`, K-2 `PairMsg`, D-08): codec pesan dan
//! mesin status commit-reveal tanpa I/O.
//!
//! Pesan di `pair/1` datang SEBELUM autentikasi aplikasi, jadi decoder
//! berbatas: total <= [`MAX_PAIR_MSG_BYTES`] (512), `name` <= 63 byte (dicek
//! sebelum `String` dialokasikan, lewat `proto::bounded`), byte sisa ditolak,
//! varian tak dikenal ditolak. Urutan varian = format kawat. Galat decoder
//! selalu `InvalidData`.
//!
//! # Spesifikasi protokol SAS commit-reveal
//!
//! Istilah: `I` = pemrakarsa (yang men-dial, `PairWith`), `R` = penjawab
//! (jendela pemasangan terbuka). `E` = exporter TLS 32 byte
//! ([`EXPORTER_PAIR`], konteks kosong) dari koneksi `pair/1` itu. `fp_i` dan
//! `fp_r` = SHA-256 sertifikat pemrakarsa dan penjawab; di KEDUA sisi `fp_i`
//! selalu fingerprint pemrakarsa dan `fp_r` penjawab. `N_i`, `N_r` = nonce 32
//! byte acak masing-masing sisi. Kedua sisi sudah saling membuktikan kunci
//! lewat jabat tangan TLS sebelum pesan pertama.
//!
//! ## Urutan pesan
//!
//! ```text
//! I -> R : Commit  { version, name_i, commit }
//! R -> I : Nonce   { version, name_r, nonce = N_r }
//! I -> R : Reveal  { nonce = N_i }
//! (kedua sisi menghitung kode; pengguna membandingkan dan memutuskan)
//! X -> Y : Confirm            (X = sisi yang penggunanya menerima)
//! Y -> X : ConfirmAck         (setelah Y menerima Confirm DAN Y sendiri confirm)
//! kapan saja : Abort { why }  (penghentian)
//! ```
//!
//! ## Rumus
//!
//! * `commit = SHA-256("tetituts-pair-commit-v1" || E || fp_i || fp_r || N_i)`
//!   ([`COMMIT_LABEL`], [`commitment`]).
//! * `d = SHA-256("tetituts-pair-sas-v1" || E || fp_i || fp_r || N_i || N_r)`;
//!   `kode = u64_be(d[0..8]) mod 1_000_000`, ditampilkan 6 digit dengan nol di
//!   depan ([`SAS_LABEL`], [`sas_code`], [`SasCode`]).
//! * Label ASCII tanpa terminator; semua masukan panjang tetap, jadi
//!   penyambungan tidak ambigu.
//!
//! Vektor (`E` = 00..1f, `fp_i` = 20..3f, `fp_r` = 40..5f, `N_i` =
//! 60..7f): `commit` = `2250131786ef...b8aa979a`; `N_r` = 80..9f -> `914556`;
//! `N_r` = `0c 00` + 30 byte `00` -> `029303`. Keduanya diuji di modul tes.
//!
//! ## Isi transkrip (apa yang diikat kode)
//!
//! Kode mengikat `E` (sesi TLS ini, dan dengan itu kedua sertifikat),
//! kedua fingerprint (urutan peran tetap), dan kedua nonce. Komitmen mengikat
//! `E`, kedua fingerprint, dan `N_i`. `name` hanyalah metadata tampilan
//! (bukan bagian transkrip, bukan otorisasi).
//!
//! ## Langkah per peran
//!
//! * `I`: `new` mengambil `N_i` dan menghasilkan `Commit`. Menerima `Nonce`
//!   (sekali) -> simpan `N_r`, hitung kode, keluarkan `Reveal{N_i}`. `N_i`
//!   TIDAK PERNAH keluar sebelum `Nonce` diterima.
//! * `R`: `new` mengambil `N_r`. Menerima `Commit` (sekali) -> simpan commit,
//!   keluarkan `Nonce{N_r}`, mulai tenggat [`REVEAL_TIMEOUT`] (2 s). Menerima
//!   `Reveal` -> bila `now >= deadline`: Timeout; bila
//!   `commitment(E, fp_i, fp_r, N_i)` (banding constant-time) beda dengan commit:
//!   Mismatch; selain itu hitung kode.
//!
//! ## Kondisi gagal
//!
//! | Kondisi | `PairAbortReason` (lokal) |
//! |---|---|
//! | `version` di `Commit`/`Nonce` != [`PAIR_VERSION`] | `VersionMismatch` |
//! | `Reveal` tidak cocok dengan commit | `Mismatch` |
//! | `Reveal` pada/lewat tenggat 2 s; `poll` lewat tenggat | `Timeout` |
//! | pengguna lokal menolak (`decide(false)`) | `UserRejected` |
//! | pesan di luar urutan, berulang, `ConfirmAck` tanpa syarat, `decide` di luar `Compare`/dua kali, `name` > 63 byte | `Protocol` |
//! | `Abort{why}` dari lawan | `Abort::remote(why)` (jangan dibalas) |
//!
//! `Busy` hanya dipakai pemanggil (jendela tertutup/penuh); mesin ini tidak
//! menghasilkannya. Setelah `Aborted`, setiap `step`/`decide`/`poll`
//! mengembalikan `Err` dengan `Abort` yang SAMA, dan `code()` menjadi `None`
//! (UI tidak menampilkan kode sesi mati).
//!
//! ## Konfirmasi: `Confirm`/`ConfirmAck`, `Pending`/`Complete`
//!
//! Hanya di fase `Compare`. `decide(true)` mengeluarkan `Confirm` (ditambah
//! `ConfirmAck` bila `Confirm` lawan sudah diterima); `decide(false)` ->
//! `Abort::local(UserRejected)`; `decide` ulang setelah confirm lokal ->
//! `Err(local Protocol)` tanpa mengubah sesi. Menerima `Confirm` lawan (sekali) dicatat;
//! bila lokal sudah confirm, dibalas `ConfirmAck`. `ConfirmAck` sah hanya bila
//! `Confirm` lokal sudah terkirim DAN `Confirm` lawan sudah diterima; selain itu
//! `Protocol`. Setelah `Confirm` lokal + `Confirm` lawan + `ConfirmAck` lawan ->
//! fase `Done`.
//!
//! [`Confirmation`]: `None` bila belum confirm lokal atau sesi `Aborted`
//! (Abort apa pun, termasuk `UserRejected` dari lawan) atau bila `Confirm` lawan
//! belum diterima; `Pending` bila `Confirm` lokal terkirim DAN `Confirm` lawan
//! diterima tetapi belum `Done` (entri disimpan bertanda menunggu; koneksi
//! putus di sini -> `Paired { pending: true }`); `Complete` bila `Done`. Di `Done` pesan apa pun
//! (termasuk `Abort`) dijawab `Err(local Protocol)`, tetapi sesi TIDAK
//! berubah: fase tetap `Done` dan `confirmation()` tetap `Complete`.
//!
//! ## Mengapa commit-reveal (penyerang di tengah tidak bisa memilih kode)
//!
//! Penyerang `M` memegang dua sesi TLS terpisah (`I<->M` dan `M<->R`) dengan
//! `E` dan fingerprint berbeda, jadi kode kedua sesi dihitung dari transkrip
//! berbeda dan `M` ingin keduanya menghasilkan kode yang sama. Sisi yang
//! memilih nonce terakhir menentukan kode bila ia tahu nonce lawan, sehingga
//! `I` mengomit `N_i` lebih dulu: pada tiap sesi, `M` harus mengikatkan
//! nonce-nya (mengomit atau memilih `N_r`) sebelum mengetahui nonce lawan yang
//! sudah dikomit, dan komitmen tidak bisa diputar ke sesi lain (terikat `E`
//! dan fingerprint). Jadi kode sisi lain tidak dapat dipilih; peluang menang
//! sekitar 10^-6 per sesi.
//!
//! ## Batas modul
//!
//! Kuota percobaan BUKAN urusan modul ini: `PairingWindow` membebankan satu
//! percobaan sebelum `Nonce` dilepas (sejak itu pemrakarsa memegang semua
//! masukan kode). Modul ini juga tidak melakukan I/O, tidak membaca jam
//! (waktu `now` diberikan pemanggil), dan tidak menyimpan kepercayaan.

use std::io;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::proto::{self, bounded, MAX_NAME_BYTES, MAX_PAIR_MSG_BYTES};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairAbortReason {
    Mismatch,
    Timeout,
    UserRejected,
    Busy,
    VersionMismatch,
    Protocol,
}

/// Pesan pairing (ALPN `pair/1`). Rumus dan urutan pesan: D-08.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairMsg {
    Commit {
        version: u16,
        /// <= [`MAX_NAME_BYTES`].
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        commit: [u8; 32],
    },
    Nonce {
        version: u16,
        /// <= [`MAX_NAME_BYTES`].
        #[serde(deserialize_with = "bounded::name")]
        name: String,
        nonce: [u8; 32],
    },
    Reveal {
        nonce: [u8; 32],
    },
    Confirm,
    ConfirmAck,
    Abort {
        why: PairAbortReason,
    },
}

/// Encode postcard. Galat bila hasil > [`MAX_PAIR_MSG_BYTES`] atau `name` > 63 byte
/// (pesan yang decoder lawan pasti tolak tidak boleh dikirim).
pub fn encode_pair(msg: &PairMsg) -> io::Result<Vec<u8>> {
    if let PairMsg::Commit { name, .. } | PairMsg::Nonce { name, .. } = msg {
        if name.len() > MAX_NAME_BYTES {
            return Err(proto::invalid("pair name exceeds 63 bytes"));
        }
    }
    let bytes = postcard::to_stdvec(msg).expect("PairMsg serialization is infallible");
    if bytes.len() > MAX_PAIR_MSG_BYTES {
        return Err(proto::invalid("pair message exceeds MAX_PAIR_MSG_BYTES"));
    }
    Ok(bytes)
}

/// Menolak: > [`MAX_PAIR_MSG_BYTES`] (sebelum decode), byte sisa, varian tak
/// dikenal, `name` > 63 byte, data terpotong.
pub fn decode_pair(bytes: &[u8]) -> io::Result<PairMsg> {
    proto::decode_limited(bytes, MAX_PAIR_MSG_BYTES)
}

/// Versi protokol di `Commit`/`Nonce` (sama dengan [`proto::PROTO_VERSION`]).
pub const PAIR_VERSION: u16 = proto::PROTO_VERSION;
/// Label exporter TLS untuk `E` (konteks kosong; 32 byte). WS-30 memanggil
/// `Connection::exporter(EXPORTER_PAIR, b"")`.
pub const EXPORTER_PAIR: &[u8] = b"EXPORTER-Tetituts-Pair-v1";
/// Label komitmen (ASCII, tanpa terminator).
pub const COMMIT_LABEL: &[u8] = b"tetituts-pair-commit-v1";
/// Label kode SAS (ASCII, tanpa terminator).
pub const SAS_LABEL: &[u8] = b"tetituts-pair-sas-v1";
/// Tenggat `Nonce` terkirim -> `Reveal` diterima (penjawab).
pub const REVEAL_TIMEOUT: Duration = Duration::from_secs(2);

/// Nonce 32 byte acak.
pub type PairNonce = [u8; 32];

/// `SHA-256(COMMIT_LABEL || E || fp_i || fp_r || N_i)`.
pub fn commitment(
    exporter: &[u8; 32],
    fp_i: &[u8; 32],
    fp_r: &[u8; 32],
    n_i: &PairNonce,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(COMMIT_LABEL);
    h.update(exporter);
    h.update(fp_i);
    h.update(fp_r);
    h.update(n_i);
    h.finalize().into()
}

/// `d = SHA-256(SAS_LABEL || E || fp_i || fp_r || N_i || N_r)`;
/// kode = `u64_be(d[0..8]) mod 1_000_000`.
pub fn sas_code(
    exporter: &[u8; 32],
    fp_i: &[u8; 32],
    fp_r: &[u8; 32],
    n_i: &PairNonce,
    n_r: &PairNonce,
) -> SasCode {
    let mut h = Sha256::new();
    h.update(SAS_LABEL);
    h.update(exporter);
    h.update(fp_i);
    h.update(fp_r);
    h.update(n_i);
    h.update(n_r);
    let d: [u8; 32] = h.finalize().into();
    let head = u64::from_be_bytes(d[0..8].try_into().expect("8 bytes"));
    SasCode((head % 1_000_000) as u32)
}

/// Kode 6 digit (0..=999_999). `Display` = 6 digit dengan nol di depan;
/// `Debug` disamarkan (`SasCode(******)`) agar tidak bocor ke log.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SasCode(u32);

impl std::fmt::Debug for SasCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SasCode(******)")
    }
}

impl SasCode {
    /// Nilai numerik (< 1_000_000).
    pub fn value(self) -> u32 {
        self.0
    }
    /// Teks 6 digit, mis. `"029303"`.
    pub fn digits(self) -> String {
        format!("{:06}", self.0)
    }
}

impl std::fmt::Display for SasCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:06}", self.0)
    }
}

/// Sumber nonce. Produksi: [`OsNonces`]; tes: `testkit::ws11::FixedNonces`.
pub trait NonceSource {
    fn nonce(&mut self) -> io::Result<PairNonce>;
}

/// Nonce dari OS (`getrandom`).
#[derive(Clone, Copy, Debug, Default)]
pub struct OsNonces;

impl NonceSource for OsNonces {
    fn nonce(&mut self) -> io::Result<PairNonce> {
        let mut n = [0u8; 32];
        getrandom::fill(&mut n).map_err(|_| io::Error::other("could not generate a nonce"))?;
        Ok(n)
    }
}

/// Penghentian sesi pairing. `remote == true`: lawan yang mengirim
/// `PairMsg::Abort` (jangan dibalas). `remote == false`: keputusan lokal;
/// pemanggil mengirim [`Abort::to_send`] lalu menutup koneksi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Abort {
    pub why: PairAbortReason,
    pub remote: bool,
}

impl Abort {
    pub fn local(why: PairAbortReason) -> Self {
        Abort { why, remote: false }
    }
    pub fn remote(why: PairAbortReason) -> Self {
        Abort { why, remote: true }
    }
    /// Pesan yang dikirim ke lawan (hanya untuk penghentian lokal).
    pub fn to_send(&self) -> Option<PairMsg> {
        (!self.remote).then_some(PairMsg::Abort { why: self.why })
    }
}

/// Tahap sesi SAS (sama untuk kedua peran).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SasPhase {
    /// Pemrakarsa: `Commit` terkirim, menunggu `Nonce`.
    AwaitNonce,
    /// Penjawab: menunggu `Commit`.
    AwaitCommit,
    /// Penjawab: `Nonce` terkirim, menunggu `Reveal` (tenggat [`REVEAL_TIMEOUT`]).
    AwaitReveal,
    /// Kode tersedia; menunggu keputusan lokal dan/atau `Confirm`/`ConfirmAck` lawan.
    Compare,
    /// Kedua `Confirm` dan `ConfirmAck` lawan diterima, `Confirm` lokal terkirim.
    Done,
    /// Terminal: sesi dihentikan.
    Aborted(Abort),
}

/// Status konfirmasi untuk hasil `Paired { pending }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    /// Pengguna lokal belum menerima (atau sesi dihentikan): TIDAK dipasangkan.
    None,
    /// `Confirm` lokal terkirim, tetapi `Confirm` + `ConfirmAck` lawan belum
    /// keduanya diterima: bila koneksi putus -> `Paired { pending: true }`.
    Pending,
    /// Lengkap: `Paired { pending: false }`.
    Complete,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Initiator,
    Responder,
}

/// Mesin status bersama kedua peran.
struct Core {
    role: Role,
    exporter: [u8; 32],
    fp_self: [u8; 32],
    fp_peer: [u8; 32],
    name: String,
    n_self: PairNonce,
    /// Penjawab: commit pemrakarsa.
    commit_peer: Option<[u8; 32]>,
    peer_name: Option<String>,
    phase: SasPhase,
    code: Option<SasCode>,
    deadline: Option<Instant>,
    local_confirmed: bool,
    peer_confirmed: bool,
}

fn protocol() -> Abort {
    Abort::local(PairAbortReason::Protocol)
}

impl Core {
    fn new(
        role: Role,
        exporter: [u8; 32],
        fp_self: [u8; 32],
        fp_peer: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<Self> {
        if fp_self == fp_peer {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pair peer fingerprint equals own",
            ));
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pair name exceeds 63 bytes",
            ));
        }
        let n_self = rng.nonce()?;
        Ok(Core {
            role,
            exporter,
            fp_self,
            fp_peer,
            name,
            n_self,
            commit_peer: None,
            peer_name: None,
            phase: match role {
                Role::Initiator => SasPhase::AwaitNonce,
                Role::Responder => SasPhase::AwaitCommit,
            },
            code: None,
            deadline: None,
            local_confirmed: false,
            peer_confirmed: false,
        })
    }

    /// (fp_i, fp_r) menurut peran.
    fn fps(&self) -> (&[u8; 32], &[u8; 32]) {
        match self.role {
            Role::Initiator => (&self.fp_self, &self.fp_peer),
            Role::Responder => (&self.fp_peer, &self.fp_self),
        }
    }

    fn abort(&mut self, a: Abort) -> Abort {
        self.phase = SasPhase::Aborted(a);
        self.code = None;
        self.deadline = None;
        a
    }

    fn fail(&mut self, why: PairAbortReason) -> Abort {
        self.abort(Abort::local(why))
    }

    fn check_peer(&mut self, version: u16, name: &str) -> Result<(), Abort> {
        if version != PAIR_VERSION {
            return Err(self.fail(PairAbortReason::VersionMismatch));
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(self.fail(PairAbortReason::Protocol));
        }
        Ok(())
    }

    fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Vec<PairMsg>, Abort> {
        match self.phase {
            SasPhase::Aborted(a) => return Err(a),
            // Sesi selesai tidak berubah (fase dan confirmation() tetap).
            SasPhase::Done => return Err(protocol()),
            _ => {}
        }
        if let PairMsg::Abort { why } = msg {
            return Err(self.abort(Abort::remote(why)));
        }
        match (self.role, self.phase, msg) {
            (
                Role::Initiator,
                SasPhase::AwaitNonce,
                PairMsg::Nonce {
                    version,
                    name,
                    nonce,
                },
            ) => {
                self.check_peer(version, &name)?;
                let (fp_i, fp_r) = self.fps();
                self.code = Some(sas_code(&self.exporter, fp_i, fp_r, &self.n_self, &nonce));
                self.peer_name = Some(crate::tailscale::sanitize_name(&name));
                self.phase = SasPhase::Compare;
                Ok(vec![PairMsg::Reveal { nonce: self.n_self }])
            }
            (
                Role::Responder,
                SasPhase::AwaitCommit,
                PairMsg::Commit {
                    version,
                    name,
                    commit,
                },
            ) => {
                self.check_peer(version, &name)?;
                self.commit_peer = Some(commit);
                self.peer_name = Some(crate::tailscale::sanitize_name(&name));
                // Gagal tertutup bila `now` ekstrem: tenggat = now (langsung Timeout).
                self.deadline = Some(now.checked_add(REVEAL_TIMEOUT).unwrap_or(now));
                self.phase = SasPhase::AwaitReveal;
                Ok(vec![PairMsg::Nonce {
                    version: PAIR_VERSION,
                    name: self.name.clone(),
                    nonce: self.n_self,
                }])
            }
            (Role::Responder, SasPhase::AwaitReveal, PairMsg::Reveal { nonce }) => {
                if self.deadline.is_some_and(|d| now >= d) {
                    return Err(self.fail(PairAbortReason::Timeout));
                }
                let (fp_i, fp_r) = self.fps();
                let expected = commitment(&self.exporter, fp_i, fp_r, &nonce);
                let commit = self.commit_peer.unwrap_or([0; 32]);
                if !bool::from(expected.ct_eq(&commit)) {
                    return Err(self.fail(PairAbortReason::Mismatch));
                }
                self.code = Some(sas_code(&self.exporter, fp_i, fp_r, &nonce, &self.n_self));
                self.deadline = None;
                self.phase = SasPhase::Compare;
                Ok(Vec::new())
            }
            (_, SasPhase::Compare, PairMsg::Confirm) => {
                if self.peer_confirmed {
                    return Err(self.fail(PairAbortReason::Protocol));
                }
                self.peer_confirmed = true;
                if self.local_confirmed {
                    Ok(vec![PairMsg::ConfirmAck])
                } else {
                    Ok(Vec::new())
                }
            }
            (_, SasPhase::Compare, PairMsg::ConfirmAck) => {
                if !(self.local_confirmed && self.peer_confirmed) {
                    return Err(self.fail(PairAbortReason::Protocol));
                }
                self.phase = SasPhase::Done;
                Ok(Vec::new())
            }
            _ => Err(self.fail(PairAbortReason::Protocol)),
        }
    }

    fn decide(&mut self, accept: bool) -> Result<Vec<PairMsg>, Abort> {
        match self.phase {
            SasPhase::Aborted(a) => return Err(a),
            SasPhase::Done => return Err(protocol()),
            // Keputusan ulang setelah confirm lokal: ditolak, sesi TIDAK berubah
            // (kesalahan UI lokal tidak boleh menggugurkan `Pending`).
            SasPhase::Compare if self.local_confirmed => return Err(protocol()),
            SasPhase::Compare => {}
            _ => return Err(self.fail(PairAbortReason::Protocol)),
        }
        if !accept {
            return Err(self.fail(PairAbortReason::UserRejected));
        }
        self.local_confirmed = true;
        let mut out = vec![PairMsg::Confirm];
        if self.peer_confirmed {
            out.push(PairMsg::ConfirmAck);
        }
        Ok(out)
    }

    fn poll(&mut self, now: Instant) -> Result<(), Abort> {
        match self.phase {
            SasPhase::Aborted(a) => Err(a),
            SasPhase::AwaitReveal if self.deadline.is_some_and(|d| now >= d) => {
                Err(self.fail(PairAbortReason::Timeout))
            }
            _ => Ok(()),
        }
    }

    fn code(&self) -> Option<SasCode> {
        match self.phase {
            SasPhase::Compare | SasPhase::Done => self.code,
            _ => None,
        }
    }

    fn confirmation(&self) -> Confirmation {
        match self.phase {
            SasPhase::Done => Confirmation::Complete,
            SasPhase::Aborted(_) => Confirmation::None,
            // simpan (menunggu) hanya setelah confirm lokal DAN Confirm lawan.
            _ if self.local_confirmed && self.peer_confirmed => Confirmation::Pending,
            _ => Confirmation::None,
        }
    }

    fn debug(&self, f: &mut std::fmt::Formatter<'_>, name: &str) -> std::fmt::Result {
        // Tanpa nonce, E, fingerprint, atau kode.
        f.debug_struct(name)
            .field("phase", &self.phase)
            .field("local_confirmed", &self.local_confirmed)
            .field("peer_confirmed", &self.peer_confirmed)
            .finish_non_exhaustive()
    }
}

/// Pemrakarsa (yang men-dial, `PairWith`).
pub struct SasInitiator {
    core: Core,
}

impl SasInitiator {
    /// Membuat sesi dan pesan pertama (`Commit`). `fp_self` = fp_i,
    /// `fp_peer` = fp_r. Galat `InvalidInput` bila `fp_self == fp_peer` atau
    /// `name` > 63 byte; galat rng diteruskan.
    pub fn new(
        exporter: [u8; 32],
        fp_self: [u8; 32],
        fp_peer: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<(Self, PairMsg)> {
        let core = Core::new(Role::Initiator, exporter, fp_self, fp_peer, name, rng)?;
        let commit = commitment(&core.exporter, &core.fp_self, &core.fp_peer, &core.n_self);
        let msg = PairMsg::Commit {
            version: PAIR_VERSION,
            name: core.name.clone(),
            commit,
        };
        Ok((SasInitiator { core }, msg))
    }
}

impl std::fmt::Debug for SasInitiator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.core.debug(f, "SasInitiator")
    }
}

/// Penjawab (jendela terbuka). TIDAK membebankan kuota sendiri: pemanggil
/// (`PairingWindow`) membebankan percobaan sebelum `Nonce` dilepas.
pub struct SasResponder {
    core: Core,
}

impl SasResponder {
    /// `fp_self` = fp_r, `fp_peer` = fp_i. `N_r` diambil dari `rng` di sini.
    pub fn new(
        exporter: [u8; 32],
        fp_self: [u8; 32],
        fp_peer: [u8; 32],
        name: String,
        rng: &mut dyn NonceSource,
    ) -> io::Result<Self> {
        Ok(SasResponder {
            core: Core::new(Role::Responder, exporter, fp_self, fp_peer, name, rng)?,
        })
    }
}

impl std::fmt::Debug for SasResponder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.core.debug(f, "SasResponder")
    }
}

/// Antarmuka bersama kedua peran.
pub trait SasSession {
    /// Proses satu pesan lawan pada waktu monoton `now`. `Err` = terminal
    /// (semua panggilan berikutnya mengembalikan `Err` yang sama). Pengecualian:
    /// di fase `Done` pesan apa pun -> `Err(local Protocol)` tanpa mengubah
    /// sesi (fase tetap `Done`, `confirmation()` tetap `Complete`).
    fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Vec<PairMsg>, Abort>;
    /// Keputusan pengguna lokal (hanya di `Compare`, sekali).
    /// `true` -> `[Confirm]` (+ `ConfirmAck` bila `Confirm` lawan sudah tiba);
    /// `false` -> `Err(Abort::local(UserRejected))`.
    fn decide(&mut self, accept: bool) -> Result<Vec<PairMsg>, Abort>;
    /// Periksa tenggat tanpa pesan (penjawab: `Reveal` terlambat -> Timeout).
    fn poll(&mut self, now: Instant) -> Result<(), Abort>;
    /// Tenggat berikutnya (penjawab di `AwaitReveal`).
    fn deadline(&self) -> Option<Instant>;
    /// Kode; `Some` hanya setelah input kode lengkap dan terverifikasi
    /// (pemrakarsa: setelah `Nonce`; penjawab: setelah `Reveal` cocok), dan
    /// hanya di `Compare`/`Done` (`None` setelah `Aborted`).
    fn code(&self) -> Option<SasCode>;
    /// Nama tampilan lawan (dari `Commit`/`Nonce`); metadata, bukan otorisasi.
    fn peer_name(&self) -> Option<&str>;
    fn phase(&self) -> SasPhase;
    fn confirmation(&self) -> Confirmation;
}

macro_rules! impl_session {
    ($t:ty) => {
        impl SasSession for $t {
            fn step(&mut self, msg: PairMsg, now: Instant) -> Result<Vec<PairMsg>, Abort> {
                self.core.step(msg, now)
            }
            fn decide(&mut self, accept: bool) -> Result<Vec<PairMsg>, Abort> {
                self.core.decide(accept)
            }
            fn poll(&mut self, now: Instant) -> Result<(), Abort> {
                self.core.poll(now)
            }
            fn deadline(&self) -> Option<Instant> {
                match self.core.phase {
                    SasPhase::AwaitReveal => self.core.deadline,
                    _ => None,
                }
            }
            fn code(&self) -> Option<SasCode> {
                self.core.code()
            }
            fn peer_name(&self) -> Option<&str> {
                self.core.peer_name.as_deref()
            }
            fn phase(&self) -> SasPhase {
                self.core.phase
            }
            fn confirmation(&self) -> Confirmation {
                self.core.confirmation()
            }
        }
    };
}

impl_session!(SasInitiator);
impl_session!(SasResponder);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::ws11::{seq32, FixedNonces};
    use sha2::{Digest, Sha256};

    fn all() -> Vec<PairMsg> {
        vec![
            PairMsg::Commit {
                version: 2,
                name: "laptop".into(),
                commit: [7; 32],
            },
            PairMsg::Nonce {
                version: 2,
                name: "x".repeat(63),
                nonce: [9; 32],
            },
            PairMsg::Reveal { nonce: [1; 32] },
            PairMsg::Confirm,
            PairMsg::ConfirmAck,
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            PairMsg::Abort {
                why: PairAbortReason::Timeout,
            },
            PairMsg::Abort {
                why: PairAbortReason::UserRejected,
            },
            PairMsg::Abort {
                why: PairAbortReason::Busy,
            },
            PairMsg::Abort {
                why: PairAbortReason::VersionMismatch,
            },
            PairMsg::Abort {
                why: PairAbortReason::Protocol,
            },
        ]
    }

    #[test]
    fn roundtrip_all() {
        for m in all() {
            let b = encode_pair(&m).unwrap();
            assert!(b.len() <= MAX_PAIR_MSG_BYTES);
            assert_eq!(decode_pair(&b).unwrap(), m);
        }
    }

    #[test]
    fn every_truncation_rejected() {
        for m in all() {
            let b = encode_pair(&m).unwrap();
            for n in 0..b.len() {
                assert!(decode_pair(&b[..n]).is_err(), "{m:?} prefix {n}");
            }
        }
    }

    #[test]
    fn trailing_bytes_rejected() {
        for m in all() {
            let mut b = encode_pair(&m).unwrap();
            b.push(0);
            assert!(decode_pair(&b).is_err());
        }
    }

    #[test]
    fn over_512_rejected() {
        let mut b = encode_pair(&PairMsg::Confirm).unwrap();
        b.resize(MAX_PAIR_MSG_BYTES + 1, 0);
        assert!(decode_pair(&b).is_err());
        // tepat 512 byte tapi bukan pesan valid: tetap ditolak (sisa byte)
        b.truncate(MAX_PAIR_MSG_BYTES);
        assert!(decode_pair(&b).is_err());
        assert!(decode_pair(&vec![0u8; 100_000]).is_err());
    }

    #[test]
    fn name_64_rejected() {
        let m = PairMsg::Commit {
            version: 2,
            name: "a".repeat(64),
            commit: [0; 32],
        };
        assert!(encode_pair(&m).is_err());
        // bytes mentah (encode tanpa pemeriksaan)
        let raw = postcard::to_stdvec(&m).unwrap();
        assert!(decode_pair(&raw).is_err());
        let ok = PairMsg::Commit {
            version: 2,
            name: "a".repeat(63),
            commit: [0; 32],
        };
        assert_eq!(decode_pair(&encode_pair(&ok).unwrap()).unwrap(), ok);
    }

    #[test]
    fn huge_fake_name_len_rejected() {
        // varian Commit (0), version 2, panjang name u32::MAX, lalu sedikit byte
        let mut b = vec![0u8, 2];
        b.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
        b.extend_from_slice(&[b'a'; 100]);
        assert!(decode_pair(&b).is_err());
    }

    #[test]
    fn unknown_variant_rejected() {
        assert!(decode_pair(&[6]).is_err());
        assert!(decode_pair(&[200]).is_err());
        assert!(decode_pair(&[]).is_err());
    }

    // ---------------- protokol SAS ----------------

    const COMMIT_K2: &str = "2250131786ef2633f290cc1e0defa8bf8b6d78b670b7e2ed03b69b92b8aa979a";

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn nr_029303() -> PairNonce {
        let mut n = [0u8; 32];
        n[0] = 0x0c;
        n
    }

    fn proto_err(why: PairAbortReason) -> Abort {
        Abort::local(why)
    }

    struct Pair {
        i: SasInitiator,
        r: SasResponder,
        t0: Instant,
    }

    /// Sesi I/R baru dengan E=seq32(0), fp_i=seq32(32), fp_r=seq32(64),
    /// N_i=seq32(96), N_r diberikan; belum ada pesan yang dipertukarkan.
    fn fresh(n_r: PairNonce) -> (SasInitiator, PairMsg, SasResponder) {
        let e = seq32(0);
        let (i, commit) = SasInitiator::new(
            e,
            seq32(32),
            seq32(64),
            "laptop".into(),
            &mut FixedNonces::new([seq32(96)]),
        )
        .unwrap();
        let r = SasResponder::new(
            e,
            seq32(64),
            seq32(32),
            "desktop".into(),
            &mut FixedNonces::new([n_r]),
        )
        .unwrap();
        (i, commit, r)
    }

    /// Jalankan sampai kedua sisi di Compare.
    fn to_compare(n_r: PairNonce) -> Pair {
        let (mut i, commit, mut r) = fresh(n_r);
        let t0 = Instant::now();
        let nonce = r.step(commit, t0).unwrap();
        assert_eq!(nonce.len(), 1);
        let reveal = i.step(nonce.into_iter().next().unwrap(), t0).unwrap();
        assert_eq!(reveal.len(), 1);
        let out = r
            .step(
                reveal.into_iter().next().unwrap(),
                t0 + Duration::from_millis(5),
            )
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(i.phase(), SasPhase::Compare);
        assert_eq!(r.phase(), SasPhase::Compare);
        Pair { i, r, t0 }
    }

    #[test]
    fn k2_vectors_functions() {
        let (e, fi, fr, ni) = (seq32(0), seq32(32), seq32(64), seq32(96));
        assert_eq!(hex(&commitment(&e, &fi, &fr, &ni)), COMMIT_K2);
        let c = sas_code(&e, &fi, &fr, &ni, &seq32(128));
        assert_eq!(c.value(), 914556);
        assert_eq!(c.digits(), "914556");
        let c = sas_code(&e, &fi, &fr, &ni, &nr_029303());
        assert_eq!(c.value(), 29303);
        assert_eq!(c.digits(), "029303");
        assert_eq!(c.to_string(), "029303");
    }

    #[test]
    fn k2_vectors_through_machine() {
        for (nr, want) in [(seq32(128), "914556"), (nr_029303(), "029303")] {
            let (mut i, commit, mut r) = fresh(nr);
            match &commit {
                PairMsg::Commit {
                    version,
                    name,
                    commit,
                } => {
                    assert_eq!(*version, PAIR_VERSION);
                    assert_eq!(name, "laptop");
                    assert_eq!(hex(commit), COMMIT_K2);
                }
                m => panic!("bukan Commit: {m:?}"),
            }
            let t = Instant::now();
            let nonce = r.step(commit, t).unwrap();
            assert_eq!(r.code(), None, "penjawab belum punya kode sebelum Reveal");
            assert_eq!(r.peer_name(), Some("laptop"));
            let reveal = i.step(nonce[0].clone(), t).unwrap();
            assert_eq!(i.peer_name(), Some("desktop"));
            assert_eq!(i.code().unwrap().digits(), want);
            r.step(reveal[0].clone(), t).unwrap();
            assert_eq!(r.code().unwrap().digits(), want);
        }
    }

    #[test]
    fn mitm_codes_differ_and_cannot_be_chosen() {
        // Dua sesi TLS berbeda: E/fp berbeda.
        let (e1, fi, fm1) = (seq32(0), seq32(32), seq32(64)); // I <-> M
        let (e2, fm2, fr) = (seq32(10), seq32(70), seq32(100)); // M <-> R
        let n_i = seq32(96);
        let n_r = seq32(130);
        let n_mi = seq32(160); // nonce yang M komit ke R lebih dulu

        // Sisi M<->R: M bertindak sebagai pemrakarsa dengan nonce tetap.
        let (mut m_to_r, c2) =
            SasInitiator::new(e2, fm2, fr, "m".into(), &mut FixedNonces::new([n_mi])).unwrap();
        let mut r =
            SasResponder::new(e2, fr, fm2, "r".into(), &mut FixedNonces::new([n_r])).unwrap();
        let t = Instant::now();
        let nonce_r = r.step(c2, t).unwrap();
        let reveal_m = m_to_r.step(nonce_r[0].clone(), t).unwrap();
        r.step(reveal_m[0].clone(), t).unwrap();
        let code_r = r.code().unwrap();

        // Sisi I<->M: untuk tiap pilihan N_m' (berpengetahuan N_r dan N_mi),
        // I bernonce tetap N_i tersembunyi sampai Nonce dikirim M.
        let mut matches = 0u32;
        let mut first_code = None;
        for k in 0u32..2000 {
            let mut h = Sha256::new();
            h.update(k.to_be_bytes());
            h.update(n_r);
            h.update(n_mi);
            let n_m: PairNonce = h.finalize().into();
            let (mut i, _commit) =
                SasInitiator::new(e1, fi, fm1, "i".into(), &mut FixedNonces::new([n_i])).unwrap();
            i.step(
                PairMsg::Nonce {
                    version: PAIR_VERSION,
                    name: "m".into(),
                    nonce: n_m,
                },
                t,
            )
            .unwrap();
            let code_i = i.code().unwrap();
            first_code.get_or_insert(code_i);
            if code_i == code_r {
                matches += 1;
            }
        }
        // Dengan nonce tetap kedua kode berbeda; di 2000 percobaan ekspektasi
        // kecocokan ~0,002 (10^-6 per percobaan).
        assert_ne!(first_code.unwrap(), code_r);
        eprintln!("mitm: {matches}/2000 pilihan menyamai kode sisi lain");
        assert!(matches <= 2, "terlalu banyak kecocokan: {matches}");
    }

    #[test]
    fn initiator_never_leaks_n_i_before_nonce() {
        let n_i = seq32(96);
        let contains = |m: &PairMsg| {
            let b = postcard::to_stdvec(m).unwrap();
            b.windows(32).any(|w| w == n_i)
        };
        let (i0, commit) = SasInitiator::new(
            seq32(0),
            seq32(32),
            seq32(64),
            "a".into(),
            &mut FixedNonces::new([n_i]),
        )
        .unwrap();
        assert!(matches!(commit, PairMsg::Commit { .. }));
        assert!(!contains(&commit), "Commit membocorkan N_i");
        assert!(!format!("{i0:?}").contains("96"), "Debug membocorkan");
        // Semua pesan selain Nonce yang sah: tidak ada yang menghasilkan keluaran.
        let t = Instant::now();
        let bad = [
            PairMsg::Reveal { nonce: [0; 32] },
            PairMsg::Commit {
                version: PAIR_VERSION,
                name: "x".into(),
                commit: [0; 32],
            },
            PairMsg::Confirm,
            PairMsg::ConfirmAck,
            PairMsg::Nonce {
                version: 1,
                name: "x".into(),
                nonce: [0; 32],
            },
        ];
        for m in bad {
            let (mut i, _) = SasInitiator::new(
                seq32(0),
                seq32(32),
                seq32(64),
                "a".into(),
                &mut FixedNonces::new([n_i]),
            )
            .unwrap();
            assert!(i.step(m, t).is_err());
        }
        // Nonce sah baru melepaskan N_i.
        let (mut i, _) = SasInitiator::new(
            seq32(0),
            seq32(32),
            seq32(64),
            "a".into(),
            &mut FixedNonces::new([n_i]),
        )
        .unwrap();
        let out = i
            .step(
                PairMsg::Nonce {
                    version: PAIR_VERSION,
                    name: "b".into(),
                    nonce: [5; 32],
                },
                t,
            )
            .unwrap();
        assert_eq!(out, vec![PairMsg::Reveal { nonce: n_i }]);
    }

    #[test]
    fn tampered_reveal_is_mismatch() {
        let (mut i, commit, mut r) = fresh(seq32(128));
        let t = Instant::now();
        let nonce = r.step(commit, t).unwrap();
        let mut reveal = i.step(nonce[0].clone(), t).unwrap();
        if let PairMsg::Reveal { nonce } = &mut reveal[0] {
            nonce[31] ^= 1;
        }
        let e = r.step(reveal[0].clone(), t).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::Mismatch));
        assert_eq!(r.code(), None);
        assert_eq!(r.phase(), SasPhase::Aborted(e));
    }

    #[test]
    fn replayed_commit_from_other_session_is_mismatch() {
        // Commit sah dari sesi E_a diputar ke penjawab sesi E_b.
        let (_, commit_a, _) = fresh(seq32(128));
        let n_i = seq32(96);
        let mut r_b = SasResponder::new(
            seq32(1), // E berbeda
            seq32(64),
            seq32(32),
            "desktop".into(),
            &mut FixedNonces::new([seq32(128)]),
        )
        .unwrap();
        let t = Instant::now();
        r_b.step(commit_a, t).unwrap();
        // Pemrakarsa jujur sesi A membuka N_i yang sama.
        let e = r_b.step(PairMsg::Reveal { nonce: n_i }, t).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::Mismatch));
    }

    #[test]
    fn out_of_order_is_protocol() {
        let t = Instant::now();
        // Reveal sebelum Commit (penjawab)
        let (_, _, mut r) = fresh(seq32(128));
        assert_eq!(
            r.step(PairMsg::Reveal { nonce: [0; 32] }, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Reveal sebelum Nonce (pemrakarsa)
        let (mut i, _, _) = fresh(seq32(128));
        assert_eq!(
            i.step(PairMsg::Reveal { nonce: [0; 32] }, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Commit ke pemrakarsa
        let (mut i, commit, _) = fresh(seq32(128));
        assert_eq!(
            i.step(commit.clone(), t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Nonce ke penjawab
        let (_, _, mut r) = fresh(seq32(128));
        let nonce = PairMsg::Nonce {
            version: PAIR_VERSION,
            name: "x".into(),
            nonce: [0; 32],
        };
        assert_eq!(
            r.step(nonce, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Confirm sebelum kode tersedia (kedua peran)
        let (mut i, commit, mut r) = fresh(seq32(128));
        assert_eq!(
            i.step(PairMsg::Confirm, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        r.step(commit, t).unwrap();
        assert_eq!(
            r.step(PairMsg::Confirm, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
    }

    #[test]
    fn repeated_messages_are_protocol() {
        let t = Instant::now();
        // Commit ganda
        let (_, commit, mut r) = fresh(seq32(128));
        r.step(commit.clone(), t).unwrap();
        assert_eq!(
            r.step(commit, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Nonce ganda dan Reveal ganda
        let (mut i, commit, mut r) = fresh(seq32(128));
        let nonce = r.step(commit, t).unwrap().remove(0);
        let reveal = i.step(nonce.clone(), t).unwrap().remove(0);
        assert_eq!(
            i.step(nonce, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        r.step(reveal.clone(), t).unwrap();
        assert_eq!(
            r.step(reveal, t).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Confirm ganda
        let mut p = to_compare(seq32(128));
        p.r.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(
            p.r.step(PairMsg::Confirm, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // ConfirmAck ganda: pertama sah, kedua di Done -> Protocol (tetap Done)
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.step(PairMsg::ConfirmAck, p.t0).unwrap();
        assert_eq!(p.i.phase(), SasPhase::Done);
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        assert_eq!(p.i.phase(), SasPhase::Done);
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
    }

    #[test]
    fn wrong_version_is_version_mismatch() {
        let t = Instant::now();
        let (_, _, mut r) = fresh(seq32(128));
        let e = r
            .step(
                PairMsg::Commit {
                    version: PAIR_VERSION + 1,
                    name: "x".into(),
                    commit: [0; 32],
                },
                t,
            )
            .unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::VersionMismatch));
        let (mut i, _, _) = fresh(seq32(128));
        let e = i
            .step(
                PairMsg::Nonce {
                    version: 1,
                    name: "x".into(),
                    nonce: [0; 32],
                },
                t,
            )
            .unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::VersionMismatch));
        assert_eq!(
            e.to_send(),
            Some(PairMsg::Abort {
                why: PairAbortReason::VersionMismatch
            })
        );
    }

    #[test]
    fn reveal_timeout_boundary() {
        let ms = Duration::from_millis;
        // 1 ms sebelum tenggat: lolos
        let (mut i, commit, mut r) = fresh(seq32(128));
        let t0 = Instant::now();
        assert_eq!(r.deadline(), None);
        let nonce = r.step(commit, t0).unwrap().remove(0);
        assert_eq!(r.deadline(), Some(t0 + REVEAL_TIMEOUT));
        let reveal = i.step(nonce, t0).unwrap().remove(0);
        r.step(reveal.clone(), t0 + REVEAL_TIMEOUT - ms(1)).unwrap();
        assert_eq!(r.phase(), SasPhase::Compare);
        assert_eq!(r.deadline(), None);
        // tepat di tenggat dan sesudahnya: Timeout
        for late in [ms(0), ms(1), ms(500)] {
            let (mut i, commit, mut r) = fresh(seq32(128));
            let nonce = r.step(commit, t0).unwrap().remove(0);
            let reveal = i.step(nonce, t0).unwrap().remove(0);
            let e = r.step(reveal, t0 + REVEAL_TIMEOUT + late).unwrap_err();
            assert_eq!(e, proto_err(PairAbortReason::Timeout));
            assert_eq!(r.code(), None);
        }
    }

    #[test]
    fn poll_timeout() {
        let (_, commit, mut r) = fresh(seq32(128));
        let t0 = Instant::now();
        r.poll(t0 + REVEAL_TIMEOUT * 10).unwrap(); // belum ada tenggat
        r.step(commit, t0).unwrap();
        r.poll(t0 + REVEAL_TIMEOUT - Duration::from_millis(1))
            .unwrap();
        let e = r.poll(t0 + REVEAL_TIMEOUT).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::Timeout));
        assert_eq!(r.deadline(), None);
        // terminal, Abort sama
        assert_eq!(r.poll(t0).unwrap_err(), e);
        assert_eq!(r.decide(true).unwrap_err(), e);
        assert_eq!(r.step(PairMsg::Confirm, t0).unwrap_err(), e);
    }

    #[test]
    fn confirm_either_order_completes() {
        // Lokal (I) duluan
        let mut p = to_compare(seq32(128));
        let a = p.i.decide(true).unwrap();
        assert_eq!(a, vec![PairMsg::Confirm]);
        // belum ada Confirm lawan -> belum Pending.
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.r.confirmation(), Confirmation::None);
        let r_out = p.r.step(a[0].clone(), p.t0).unwrap();
        assert!(r_out.is_empty());
        let b = p.r.decide(true).unwrap();
        assert_eq!(b, vec![PairMsg::Confirm, PairMsg::ConfirmAck]);
        assert_eq!(p.r.confirmation(), Confirmation::Pending);
        let i_out = p.i.step(b[0].clone(), p.t0).unwrap();
        assert_eq!(i_out, vec![PairMsg::ConfirmAck]);
        assert_eq!(p.i.confirmation(), Confirmation::Pending);
        assert!(p.i.step(b[1].clone(), p.t0).unwrap().is_empty());
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
        assert!(p.r.step(i_out[0].clone(), p.t0).unwrap().is_empty());
        assert_eq!(p.r.confirmation(), Confirmation::Complete);
        assert_eq!(p.i.phase(), SasPhase::Done);
        assert_eq!(p.r.phase(), SasPhase::Done);
        assert!(p.i.code().is_some() && p.r.code().is_some());

        // Serempak: keduanya confirm sebelum menerima apa pun
        let mut p = to_compare(seq32(128));
        let a = p.i.decide(true).unwrap();
        let b = p.r.decide(true).unwrap();
        assert_eq!(a, vec![PairMsg::Confirm]);
        assert_eq!(b, vec![PairMsg::Confirm]);
        let i_ack = p.i.step(b[0].clone(), p.t0).unwrap();
        let r_ack = p.r.step(a[0].clone(), p.t0).unwrap();
        assert_eq!(i_ack, vec![PairMsg::ConfirmAck]);
        assert_eq!(r_ack, vec![PairMsg::ConfirmAck]);
        p.i.step(r_ack[0].clone(), p.t0).unwrap();
        p.r.step(i_ack[0].clone(), p.t0).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
        assert_eq!(p.r.confirmation(), Confirmation::Complete);
    }

    #[test]
    fn disconnect_between_confirms_is_pending_vs_none() {
        // Confirm lokal saja (Confirm lawan belum diterima): None.
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap(); // Confirm tidak sampai
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.r.confirmation(), Confirmation::None);
        // Confirm lokal + Confirm lawan, ConfirmAck belum: Pending.
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        p.r.decide(true).unwrap();
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Pending);
        // Urutan terbalik: Confirm lawan lebih dulu, lalu confirm lokal: Pending.
        let mut p = to_compare(seq32(128));
        p.r.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(p.r.confirmation(), Confirmation::None);
        p.r.decide(true).unwrap();
        assert_eq!(p.r.confirmation(), Confirmation::Pending);
    }

    #[test]
    fn unconditional_confirm_ack_is_protocol() {
        // Tanpa apa pun
        let mut p = to_compare(seq32(128));
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Confirm lokal ada, Confirm lawan belum
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        // Confirm lawan ada, lokal belum
        let mut p = to_compare(seq32(128));
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        assert_eq!(
            p.i.step(PairMsg::ConfirmAck, p.t0).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        assert_eq!(p.i.confirmation(), Confirmation::None);
    }

    #[test]
    fn peer_user_rejected_after_local_confirm_is_none() {
        let mut p = to_compare(seq32(128));
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.decide(true).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Pending);
        let e =
            p.i.step(
                PairMsg::Abort {
                    why: PairAbortReason::UserRejected,
                },
                p.t0,
            )
            .unwrap_err();
        assert_eq!(e, Abort::remote(PairAbortReason::UserRejected));
        assert_eq!(e.to_send(), None);
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.i.code(), None);
        assert_eq!(p.i.phase(), SasPhase::Aborted(e));
    }

    #[test]
    fn decide_semantics() {
        let mut p = to_compare(seq32(128));
        let e = p.i.decide(false).unwrap_err();
        assert_eq!(e, proto_err(PairAbortReason::UserRejected));
        assert_eq!(
            e.to_send(),
            Some(PairMsg::Abort {
                why: PairAbortReason::UserRejected
            })
        );
        assert_eq!(p.i.confirmation(), Confirmation::None);
        assert_eq!(p.i.decide(true).unwrap_err(), e);
        // decide ulang setelah confirm -> Protocol, sesi tidak berubah
        let mut p = to_compare(seq32(128));
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.decide(true).unwrap();
        for again in [true, false] {
            let e = p.i.decide(again).unwrap_err();
            assert_eq!(e, proto_err(PairAbortReason::Protocol));
            assert_eq!(p.i.phase(), SasPhase::Compare);
            assert_eq!(p.i.confirmation(), Confirmation::Pending);
        }
        p.i.step(PairMsg::ConfirmAck, p.t0).unwrap();
        assert_eq!(p.i.confirmation(), Confirmation::Complete);
        // decide di luar Compare
        let (mut i, _, mut r) = fresh(seq32(128));
        assert_eq!(
            i.decide(true).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
        assert_eq!(
            r.decide(false).unwrap_err(),
            proto_err(PairAbortReason::Protocol)
        );
    }

    #[test]
    fn done_is_sticky() {
        let mut p = to_compare(seq32(128));
        p.i.decide(true).unwrap();
        p.i.step(PairMsg::Confirm, p.t0).unwrap();
        p.i.step(PairMsg::ConfirmAck, p.t0).unwrap();
        for m in [
            PairMsg::Confirm,
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            PairMsg::Reveal { nonce: [0; 32] },
        ] {
            assert_eq!(
                p.i.step(m, p.t0).unwrap_err(),
                proto_err(PairAbortReason::Protocol)
            );
            assert_eq!(p.i.phase(), SasPhase::Done);
            assert_eq!(p.i.confirmation(), Confirmation::Complete);
            assert!(p.i.code().is_some());
        }
        assert!(p.i.decide(true).is_err());
        assert_eq!(p.i.phase(), SasPhase::Done);
        p.i.poll(p.t0).unwrap();
    }

    #[test]
    fn remote_abort_is_terminal_and_stable() {
        let t = Instant::now();
        let (mut i, _, mut r) = fresh(seq32(128));
        let abort = PairMsg::Abort {
            why: PairAbortReason::Busy,
        };
        let e = i.step(abort.clone(), t).unwrap_err();
        assert_eq!(e, Abort::remote(PairAbortReason::Busy));
        assert_eq!(e.to_send(), None);
        for _ in 0..3 {
            assert_eq!(i.step(PairMsg::Confirm, t).unwrap_err(), e);
            assert_eq!(i.decide(true).unwrap_err(), e);
            assert_eq!(i.poll(t).unwrap_err(), e);
        }
        assert_eq!(i.code(), None);
        assert_eq!(i.deadline(), None);
        // Abort lawan di AwaitCommit dan AwaitReveal; code() None di Compare->Abort
        assert_eq!(r.step(abort, t).unwrap_err(), e);
        let mut p = to_compare(seq32(128));
        assert!(p.i.code().is_some());
        p.i.step(
            PairMsg::Abort {
                why: PairAbortReason::Mismatch,
            },
            p.t0,
        )
        .unwrap_err();
        assert_eq!(p.i.code(), None);
    }

    #[test]
    fn constructor_validation() {
        let mut rng = FixedNonces::new([seq32(0), seq32(1)]);
        // fp sama
        let e = SasInitiator::new(seq32(0), seq32(5), seq32(5), "a".into(), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let e = SasResponder::new(seq32(0), seq32(5), seq32(5), "a".into(), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        // nama 64 byte ditolak, 63 diterima
        let e =
            SasInitiator::new(seq32(0), seq32(5), seq32(6), "a".repeat(64), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let e =
            SasResponder::new(seq32(0), seq32(5), seq32(6), "a".repeat(64), &mut rng).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let (_, m) =
            SasInitiator::new(seq32(0), seq32(5), seq32(6), "a".repeat(63), &mut rng).unwrap();
        encode_pair(&m).unwrap();
        // galat rng diteruskan
        let mut empty = FixedNonces::new([]);
        assert!(SasInitiator::new(seq32(0), seq32(5), seq32(6), "a".into(), &mut empty).is_err());
        assert!(SasResponder::new(seq32(0), seq32(5), seq32(6), "a".into(), &mut empty).is_err());
    }

    #[test]
    fn os_nonces_differ() {
        let mut o = OsNonces;
        let a = o.nonce().unwrap();
        let b = o.nonce().unwrap();
        assert_ne!(a, b);
        assert_ne!(a, [0; 32]);
    }

    #[test]
    fn debug_redacts_secrets() {
        let (i, _commit, r) = fresh(seq32(128));
        for s in [format!("{i:?}"), format!("{r:?}")] {
            assert!(!s.contains("nonce") && !s.contains("exporter") && !s.contains("fp_"));
        }
        let p = to_compare(seq32(128));
        let s = format!("{:?}", p.i);
        assert!(!s.contains("914556"));
    }

    #[test]
    fn all_outputs_fit_512() {
        // Nama 63 byte multibyte maksimum (63 byte) di kedua sisi.
        let name = "é".repeat(31); // 62 byte
        let e = seq32(0);
        let mut check = |m: &PairMsg| {
            let b = encode_pair(m).unwrap();
            assert!(b.len() <= MAX_PAIR_MSG_BYTES);
        };
        let (mut i, commit) = SasInitiator::new(
            e,
            seq32(32),
            seq32(64),
            name.clone(),
            &mut FixedNonces::new([seq32(96)]),
        )
        .unwrap();
        check(&commit);
        let mut r = SasResponder::new(
            e,
            seq32(64),
            seq32(32),
            name,
            &mut FixedNonces::new([seq32(128)]),
        )
        .unwrap();
        let t = Instant::now();
        let mut flow: Vec<PairMsg> = r.step(commit, t).unwrap();
        flow.iter().for_each(&mut check);
        let reveal = i.step(flow.remove(0), t).unwrap();
        reveal.iter().for_each(&mut check);
        r.step(reveal[0].clone(), t).unwrap();
        for m in i
            .decide(true)
            .unwrap()
            .into_iter()
            .chain(r.decide(true).unwrap())
        {
            check(&m);
        }
        check(&PairMsg::Abort {
            why: PairAbortReason::Busy,
        });
    }
}
