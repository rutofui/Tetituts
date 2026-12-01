//! Testkit (K-3, dibuat WS-00; diisi WS-00/S4). Bagian murni selalu dikompilasi
//! (tanpa fitur `net`, tidak menyentuh mio/rustls); bagian `net` ada di
//! `testkit::net`. Berkas `wsNN.rs` milik WS-10..WS-16 (G-1); pemiliknya boleh
//! menggerbangi isinya sendiri dengan `#![cfg(feature = "net")]`.
//!
//! Isi bagian murni:
//! - [`RecordingSink`] / [`SinkHandle`]: `InputSink` perekam, injeksi gagal.
//! - [`ScriptedSource`] / [`SourceHandle`]: `InputSource` berskrip, mode penghalang.
//! - [`MemoryClipboard`] / [`ClipHandle`]: `ClipboardBackend` dalam memori.
//! - [`FixedMonitors`], [`ManualSession`], [`GrantedPermissions`], [`NoPower`].
//! - [`duplex_pair`] / [`MemDuplex`]: pasangan `DuplexIo` (MTU, laju, jitter, putus).
//! - [`pipe_pair`] / [`MemPipe`] / [`FakeBle`]: pipa pesan GATT tiruan dan radio BLE dalam memori (WS-74).
//! - [`ManualClock`]: jam manual (dipakai duplex dan `net::TestClock`).
//!
//! Bagian `net` (`testkit::net`): `TestClock`, pasangan Connection/NbConnection, `MemoryStore`,
//! rig engine (`TestPeer`, `TcpRelay`). Tambahan WS-31 (aditif): `PeerOpts::{sharing, limits}`,
//! `TestPeer::{sharing_view, wait_sharing, transfer_history}` (membaca tampilan berbagi dari
//! `State` parsial kait ATAU `State` engine penuh), `TcpRelay::{freeze_existing, throttle,
//! refuse, hold_new}`, `clone_identity`.
#![allow(dead_code)]

pub mod ble;
pub mod clipboard;
pub mod clock;
pub mod duplex;
pub mod misc;
pub mod sink;
pub mod source;

#[cfg(feature = "net")]
pub mod net;

#[cfg(test)]
pub mod ws10;
#[cfg(test)]
pub mod ws11;
#[cfg(test)]
pub mod ws12;
#[cfg(test)]
pub mod ws13;
#[cfg(test)]
pub mod ws14;
#[cfg(test)]
pub mod ws15;
#[cfg(test)]
pub mod ws16;

pub use ble::{pipe_pair, FakeBle, MemPipe, PipeHandle, PipeOpts};
pub use clipboard::{ClipHandle, MemoryClipboard};
pub use clock::ManualClock;
pub use duplex::{
    duplex_pair, duplex_pair_with_handle, CutKind, DuplexHandle, DuplexOpts, MemDuplex,
};
pub use misc::{
    FixedMonitors, GrantedPermissions, ManualSession, MonitorsHandle, NoPower, PermissionsHandle,
    SessionHandle,
};
#[cfg(feature = "net")]
pub use net::TempDir;
pub use sink::{RecordingSink, SinkHandle};
pub use source::{ScriptedSource, SourceHandle};

use std::sync::{Mutex, MutexGuard};

/// Kunci yang tidak ikut meracuni tes lain bila satu tes panik.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
