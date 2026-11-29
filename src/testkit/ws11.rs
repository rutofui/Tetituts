//! Pembantu tes milik WS-11 (G-1): nonce deterministik dan sertifikat palsu
//! untuk mesin status pairing (`pair_sas`, `pairing`). Hanya dengan fitur `net`.
#![cfg(feature = "net")]

use std::collections::VecDeque;
use std::io;

use rustls::pki_types::CertificateDer;

use std::time::Instant;

use crate::pair_sas::{encode_pair, Abort, NonceSource, PairMsg, PairNonce};
use crate::pairing::{
    fingerprint, CandidateView, InboundId, OutboundPairing, Paired, PairingWindow,
};

/// Nonce berurutan dari daftar; habis -> galat `Other`.
#[derive(Clone, Debug, Default)]
pub struct FixedNonces(pub VecDeque<PairNonce>);

impl FixedNonces {
    pub fn new(nonces: impl IntoIterator<Item = PairNonce>) -> Self {
        FixedNonces(nonces.into_iter().collect())
    }
}

impl NonceSource for FixedNonces {
    fn nonce(&mut self) -> io::Result<PairNonce> {
        self.0
            .pop_front()
            .ok_or_else(|| io::Error::other("FixedNonces exhausted"))
    }
}

/// Nonce byte berurutan `start, start+1, ...` (32 byte), seperti vektor K-2.
pub fn seq32(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start.wrapping_add(i as u8))
}

/// Sertifikat palsu (byte acak-deterministik), fingerprint = SHA-256 byte-nya.
pub fn fake_cert(tag: u8) -> CertificateDer<'static> {
    CertificateDer::from(vec![tag; 64])
}

/// Satu koneksi uji: sisi pemrakarsa (`out`) dan id sesinya di jendela lawan.
pub struct Conn {
    pub out: OutboundPairing,
    pub id: InboundId,
    /// `Commit` pertama pemrakarsa (belum dikirim ke jendela).
    pub commit: PairMsg,
}

/// Sertifikat sisi jendela pada tes (`fake_cert(0xA0)`).
pub fn window_cert() -> CertificateDer<'static> {
    fake_cert(0xA0)
}

/// Jendela uji untuk perangkat `window_cert()`.
pub fn new_window() -> PairingWindow {
    PairingWindow::new(fingerprint(&window_cert()), "tujuan".into())
}

/// Koneksi `pair/1` dari perangkat `tag` (sertifikat `fake_cert(tag)`, exporter
/// `seq32(tag)`) ke `win`: `accept` di jendela + `OutboundPairing::new`.
/// Nonce pemrakarsa `seq32(tag+1)`, nonce penjawab `seq32(tag+2)`; `tag` harus
/// berbeda dari `0xA0`. Pesan belum dikirim.
pub fn connect(win: &mut PairingWindow, tag: u8, now: Instant) -> Result<Conn, Abort> {
    let exporter = seq32(tag);
    let mut rng_r = FixedNonces::new([seq32(tag.wrapping_add(2))]);
    let id = win.accept(fake_cert(tag), exporter, now, &mut rng_r)?;
    let mut rng_i = FixedNonces::new([seq32(tag.wrapping_add(1))]);
    let (out, commit) = OutboundPairing::new(
        window_cert(),
        exporter,
        fingerprint(&fake_cert(tag)),
        format!("perangkat-{tag}"),
        &mut rng_i,
    )
    .expect("outbound pairing");
    Ok(Conn { out, id, commit })
}

/// Hasil `pump`.
#[derive(Debug, Default)]
pub struct Pump {
    pub win_prompt: Option<CandidateView>,
    pub out_prompt: Option<CandidateView>,
    pub win_paired: Option<Paired>,
    pub out_paired: Option<Paired>,
    pub win_err: Option<Abort>,
    pub out_err: Option<Abort>,
    /// Semua pesan yang dikeluarkan jendela / pemrakarsa selama pompa.
    pub win_sent: Vec<PairMsg>,
    pub out_sent: Vec<PairMsg>,
}

/// Memompa pesan antara `c.out` dan sesi `c.id` di `win` sampai diam. Kedua
/// antrean awal boleh kosong. `Abort` lokal yang punya `to_send()` diteruskan
/// ke lawan; pesan untuk sisi yang sudah terhenti dibuang. Setiap pesan
/// diperiksa lolos `encode_pair` (<= 512 byte).
pub fn pump(
    c: &mut Conn,
    win: &mut PairingWindow,
    to_win: Vec<PairMsg>,
    to_out: Vec<PairMsg>,
    now: Instant,
) -> Pump {
    let mut r = Pump::default();
    let mut qw: VecDeque<PairMsg> = to_win.into();
    let mut qo: VecDeque<PairMsg> = to_out.into();
    let (mut win_dead, mut out_dead) = (false, false);
    let check = |m: &PairMsg| {
        let b = encode_pair(m).expect("message must encode");
        assert!(b.len() <= crate::proto::MAX_PAIR_MSG_BYTES);
    };
    while !qw.is_empty() || !qo.is_empty() {
        if let Some(m) = qw.pop_front() {
            check(&m);
            if !win_dead {
                match win.step(c.id, m, now) {
                    Ok(p) => {
                        r.win_sent.extend(p.send.iter().cloned());
                        qo.extend(p.send);
                        r.win_prompt = p.prompt.or(r.win_prompt.take());
                        r.win_paired = p.paired.or(r.win_paired.take());
                    }
                    Err(a) => {
                        win_dead = true;
                        r.win_err = Some(a);
                        if let Some(m) = a.to_send() {
                            r.win_sent.push(m.clone());
                            qo.push_back(m);
                        }
                    }
                }
            }
        }
        if let Some(m) = qo.pop_front() {
            check(&m);
            if !out_dead {
                match c.out.step(m, now) {
                    Ok(p) => {
                        r.out_sent.extend(p.send.iter().cloned());
                        qw.extend(p.send);
                        r.out_prompt = p.prompt.or(r.out_prompt.take());
                        r.out_paired = p.paired.or(r.out_paired.take());
                    }
                    Err(a) => {
                        out_dead = true;
                        r.out_err = Some(a);
                        if let Some(m) = a.to_send() {
                            r.out_sent.push(m.clone());
                            qw.push_back(m);
                        }
                    }
                }
            }
        }
    }
    r
}

/// `pump` dengan `Commit` pertama pemrakarsa.
pub fn start(c: &mut Conn, win: &mut PairingWindow, now: Instant) -> Pump {
    let commit = c.commit.clone();
    pump(c, win, vec![commit], vec![], now)
}
