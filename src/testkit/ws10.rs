//! Pembantu tes milik WS-10: pasangan `Connection` dalam memori di atas
//! `BlockingDuplex` (lewat `duplex_pair`), dengan jabat tangan TLS asli
//! (`accept_any` / `connect_trusted`). Hanya ada dengan fitur `net`.
#![cfg(feature = "net")]

use super::duplex::{duplex_pair_with_handle, DuplexHandle, DuplexOpts};
use crate::identity::Identity;
use crate::link::NbConnection;
use crate::ports::DuplexIo;
use crate::proto::{OfferId, Perms};
use crate::transport::{
    accept_any, connect_trusted, Accepted, Channel, Connection, PairAcceptGate,
};
use crate::trust::{TrustStore, TrustedPeer};
use std::io;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

type BoxErr = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, BoxErr>;

/// Tenggat penyiapan bawaan pembantu (longgar; tes yang butuh tenggat pendek
/// memakai varian `*_timeout`).
pub const SETUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Dunia uji: dua identitas yang saling tepercaya (klien dan server).
pub struct Ws10World {
    pub server: Arc<Identity>,
    pub client: Arc<Identity>,
    pub server_store: TrustStore,
    pub client_store: TrustStore,
}

impl Default for Ws10World {
    fn default() -> Self {
        Self::new()
    }
}

fn peer_of(id: &Identity) -> TrustedPeer {
    TrustedPeer::new(id.certificate().clone(), "peer", Perms::default())
        .expect("sertifikat uji valid")
}

impl Ws10World {
    pub fn new() -> Self {
        let server = Arc::new(Identity::generate().expect("identitas server"));
        let client = Arc::new(Identity::generate().expect("identitas klien"));
        let server_store = TrustStore::new();
        server_store.insert(peer_of(&client));
        let client_store = TrustStore::new();
        client_store.insert(peer_of(&server));
        Self {
            server,
            client,
            server_store,
            client_store,
        }
    }

    /// Pasangan `(klien, server)` untuk `channel` (Control atau Data) di atas
    /// `duplex_pair(opts)`; jabat tangan server berjalan di thread lain.
    pub fn connection_pair(
        &self,
        channel: Channel,
        opts: DuplexOpts,
    ) -> Result<(Connection, Connection)> {
        self.connection_pair_timeout(channel, opts, SETUP_TIMEOUT)
    }

    /// Seperti [`Self::connection_pair`] dengan tenggat penyiapan `timeout`.
    pub fn connection_pair_timeout(
        &self,
        channel: Channel,
        opts: DuplexOpts,
        timeout: Duration,
    ) -> Result<(Connection, Connection)> {
        let (c, s, _) = self.connection_pair_with_handle_timeout(channel, opts, timeout)?;
        Ok((c, s))
    }

    /// Seperti [`Self::connection_pair`] dan mengembalikan `DuplexHandle` untuk memutus.
    pub fn connection_pair_with_handle(
        &self,
        channel: Channel,
        opts: DuplexOpts,
    ) -> Result<(Connection, Connection, DuplexHandle)> {
        self.connection_pair_with_handle_timeout(channel, opts, SETUP_TIMEOUT)
    }

    pub fn connection_pair_with_handle_timeout(
        &self,
        channel: Channel,
        opts: DuplexOpts,
        timeout: Duration,
    ) -> Result<(Connection, Connection, DuplexHandle)> {
        let (a, b, handle) = duplex_pair_with_handle(opts);
        let (a, b): (Box<dyn DuplexIo>, Box<dyn DuplexIo>) = (Box::new(a), Box::new(b));
        let window = PairAcceptGate::default();
        let server_id = self.server.fingerprint();
        let (client, server) = thread::scope(|scope| {
            let server =
                scope.spawn(|| accept_any(b, &self.server, &self.server_store, &window, timeout));
            let client = connect_trusted(
                a,
                &self.client,
                &self.client_store,
                server_id,
                channel,
                timeout,
            );
            (client, server.join().expect("thread server panik"))
        });
        let server = match server? {
            Accepted::Trusted { conn, .. } => conn,
            Accepted::Pairing { .. } => {
                return Err(io::Error::other("diharapkan Trusted, dapat Pairing").into())
            }
        };
        Ok((client?, server, handle))
    }

    /// Kendali + data terikat (klien membuka data, server menerima), semuanya
    /// di atas duplex dalam memori dengan `opts`. Koneksi data memakai tenggat
    /// penyiapan `data_timeout`.
    pub fn bound_data_pair(
        &self,
        opts: DuplexOpts,
        offer: OfferId,
        data_timeout: Duration,
    ) -> Result<BoundDataPair> {
        let (cc, cs) = self.connection_pair(Channel::Control, opts.clone())?;
        let control_client = cc.into_nonblocking()?;
        let control_server = cs.into_nonblocking()?;
        let (mut data_client, mut data_server) =
            self.connection_pair_timeout(Channel::Data, opts, data_timeout)?;
        thread::scope(|scope| -> Result<()> {
            let server = scope.spawn(|| -> Result<()> {
                let got = data_server.read_data_offer()?;
                if got != offer {
                    return Err(io::Error::other("tawaran tidak sama").into());
                }
                data_server.bind_data_with(&control_server.binding, offer)
            });
            data_client.send_data_offer(offer)?;
            data_client.bind_data_with(&control_client.binding, offer)?;
            server.join().expect("thread server panik")
        })?;
        Ok(BoundDataPair {
            control_client,
            control_server,
            data_client,
            data_server,
        })
    }
}

/// Dua koneksi kendali (non-blocking; memegang token umur) dan sepasang
/// koneksi data yang sudah terikat padanya. Jatuhkan `control_*` memutus data.
pub struct BoundDataPair {
    pub control_client: NbConnection,
    pub control_server: NbConnection,
    pub data_client: Connection,
    pub data_server: Connection,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::NbIo;
    use crate::testkit::duplex::CutKind;
    use crate::transport::MAX_FRAME_BYTES;
    use std::time::Instant;

    const OFFER: OfferId = [9; 16];

    fn mtu(n: usize) -> DuplexOpts {
        DuplexOpts {
            mtu: Some(n),
            ..DuplexOpts::default()
        }
    }

    fn pattern(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    #[test]
    fn frame_kecil_dan_besar_utuh_dengan_mtu_kecil() {
        let w = Ws10World::new();
        for m in [23usize, 64] {
            let (mut c, mut s) = w.connection_pair(Channel::Control, mtu(m)).unwrap();
            let sizes = [1usize, 100, 5000, MAX_FRAME_BYTES];
            thread::scope(|scope| {
                let echo = scope.spawn(|| {
                    for _ in 0..sizes.len() {
                        let f = s.read_frame().unwrap();
                        s.write_frame(&f).unwrap();
                    }
                });
                for (i, n) in sizes.iter().enumerate() {
                    let f = pattern(*n, i as u8);
                    c.write_frame(&f).unwrap();
                    assert_eq!(c.read_frame().unwrap(), f, "mtu {m}, ukuran {n}");
                }
                echo.join().unwrap();
            });
        }
    }

    #[test]
    fn frame_dengan_jitter_dan_mtu_kecil_utuh() {
        let w = Ws10World::new();
        let opts = DuplexOpts {
            mtu: Some(64),
            jitter: Some((Duration::from_millis(2), 7)),
            ..DuplexOpts::default()
        };
        let (mut c, mut s) = w.connection_pair(Channel::Control, opts).unwrap();
        let f = pattern(3000, 3);
        thread::scope(|scope| {
            let r = scope.spawn(|| s.read_frame().unwrap());
            c.write_frame(&f).unwrap();
            assert_eq!(r.join().unwrap(), f);
        });
    }

    #[test]
    fn putus_saat_baca_menghasilkan_galat_terbatas() {
        let w = Ws10World::new();
        for kind in [CutKind::Eof, CutKind::Reset] {
            let (mut c, _s, handle) = w
                .connection_pair_with_handle(Channel::Control, mtu(23))
                .unwrap();
            let t = Instant::now();
            let err = thread::scope(|scope| {
                scope.spawn(|| {
                    thread::sleep(Duration::from_millis(100));
                    handle.cut(kind);
                });
                c.read_frame().unwrap_err()
            });
            assert_ne!(err.kind(), io::ErrorKind::TimedOut, "{kind:?}: {err}");
            assert!(t.elapsed() < Duration::from_secs(3), "{kind:?} menggantung");
            // koneksi sudah gagal: galat berikutnya cepat dan tetap galat
            assert!(c.read_frame().is_err());
            assert!(c.write_frame(b"x").is_err());
        }
    }

    #[test]
    fn putus_saat_tulis_menghasilkan_galat_terbatas() {
        let w = Ws10World::new();
        for kind in [CutKind::Eof, CutKind::Reset] {
            let (mut c, _s, handle) = w
                .connection_pair_with_handle(Channel::Control, mtu(64))
                .unwrap();
            handle.cut(kind);
            let t = Instant::now();
            let err = c.write_frame(&pattern(4000, 1)).unwrap_err();
            assert_ne!(err.kind(), io::ErrorKind::TimedOut, "{kind:?}: {err}");
            assert!(t.elapsed() < Duration::from_secs(3), "{kind:?} menggantung");
        }
    }

    #[test]
    fn putus_di_tengah_frame_besar_menurut_jumlah_byte() {
        let w = Ws10World::new();
        for kind in [CutKind::Eof, CutKind::Reset] {
            let opts = DuplexOpts {
                mtu: Some(64),
                // jauh di atas byte jabat tangan, jauh di bawah satu frame penuh
                cut_after_bytes: Some((20 * 1024, kind)),
                ..DuplexOpts::default()
            };
            let (mut c, mut s) = w.connection_pair(Channel::Control, opts).unwrap();
            let t = Instant::now();
            thread::scope(|scope| {
                let r = scope.spawn(|| s.read_frame());
                let wr = c.write_frame(&vec![0xAB; MAX_FRAME_BYTES]);
                assert!(wr.is_err(), "{kind:?}: tulis seharusnya gagal");
                assert!(
                    r.join().unwrap().is_err(),
                    "{kind:?}: baca seharusnya gagal"
                );
            });
            assert!(t.elapsed() < Duration::from_secs(3), "{kind:?} menggantung");
        }
    }

    #[test]
    fn shutdown_handle_membangunkan_pembaca_yang_menunggu() {
        let w = Ws10World::new();
        let (mut c, _s) = w.connection_pair(Channel::Control, mtu(64)).unwrap();
        let h = c.shutdown_handle().unwrap();
        let t = Instant::now();
        let err = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                h.shutdown().unwrap();
            });
            c.read_frame().unwrap_err()
        });
        assert_ne!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn tenggat_io_data_setelah_set_io_timeout() {
        let w = Ws10World::new();
        // set_io_timeout pada data belum terikat ditolak
        let (_dc, mut ds) = w.connection_pair(Channel::Data, mtu(64)).unwrap();
        let e = ds.set_io_timeout(Duration::from_millis(100)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);

        let mut p = w
            .bound_data_pair(mtu(64), OFFER, Duration::from_secs(10))
            .unwrap();
        assert_eq!(
            p.data_server
                .set_io_timeout(Duration::ZERO)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let limit = Duration::from_millis(400);
        p.data_server.set_io_timeout(limit).unwrap();

        // Siapkan tiap frame sebelum membaca agar waktu penjadwalan pengirim
        // tidak menghabiskan tenggat baca.
        let first = pattern(500, 0);
        p.data_client.write_frame(&first).unwrap();
        assert_eq!(p.data_server.read_frame().unwrap(), first);

        // Tunggu sampai tenggat pertama lewat sebelum mengirim frame kedua.
        // Pembacaan ini hanya berhasil jika tenggat diperbarui per frame.
        thread::sleep(limit);
        let second = pattern(500, 1);
        p.data_client.write_frame(&second).unwrap();
        assert_eq!(p.data_server.read_frame().unwrap(), second);

        // peer diam: TimedOut sekitar tenggat
        let t = Instant::now();
        let err = p.data_server.read_frame().unwrap_err();
        let took = t.elapsed();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        assert!(
            took >= Duration::from_millis(300),
            "terlalu cepat: {took:?}"
        );
        assert!(took < Duration::from_secs(2), "terlalu lama: {took:?}");
        // setelah galat, koneksi gagal
        assert!(p.data_server.read_frame().is_err());
    }

    #[test]
    fn anggaran_penyiapan_absolut_berlaku_di_jalur_duplex() {
        let w = Ws10World::new();
        let setup = Duration::from_millis(1500);
        let (_dc, mut ds) = w
            .connection_pair_timeout(Channel::Data, mtu(64), setup)
            .unwrap();
        // peer menunda sebelum membuka data; sisa anggaran dihitung sejak accept
        thread::sleep(Duration::from_millis(1200));
        let t = Instant::now();
        let err = ds.read_data_offer().unwrap_err();
        let took = t.elapsed();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        // anggaran 1,5 s memberi ruang jabat tangan TLS di mesin sibuk;
        // per frame berarti ~1500 ms lagi; absolut berarti paling banyak ~300 ms
        assert!(
            took < Duration::from_millis(900),
            "tenggat per frame? {took:?}"
        );
        assert!(ds.read_data_offer().is_err());
    }

    #[test]
    fn into_nonblocking_kendali_dupleks_ok_dan_data_ditolak() {
        let w = Ws10World::new();
        let (c, s) = w.connection_pair(Channel::Control, mtu(64)).unwrap();
        let nb = c.into_nonblocking().unwrap();
        assert!(matches!(nb.io, NbIo::Generic(_)));
        assert_eq!(nb.peer, w.server.fingerprint());
        let nb_s = s.into_nonblocking().unwrap();
        assert!(matches!(nb_s.io, NbIo::Generic(_)));
        assert_eq!(nb_s.peer, w.client.fingerprint());

        let (dc, _ds) = w.connection_pair(Channel::Data, mtu(64)).unwrap();
        let err = dc.into_nonblocking().err().expect("data harus ditolak");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn koneksi_data_mati_bila_kendali_dijatuhkan() {
        let w = Ws10World::new();
        let BoundDataPair {
            control_client,
            control_server,
            mut data_client,
            data_server: _data_server,
        } = w
            .bound_data_pair(mtu(64), OFFER, Duration::from_secs(10))
            .unwrap();
        drop(control_client);
        drop(control_server);
        let e = data_client.write_frame(b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    }
}
