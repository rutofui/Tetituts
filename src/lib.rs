//! Core components for the Tetituts desktop application.
//!
//! Registri modul (beku setelah G-0b). Modul murni selalu dikompilasi;
//! modul yang butuh `ring`/`rustls`/`mdns-sd`/`mio`, atau yang memakai modul
//! ber-`net`, digerbangi fitur `net` (bawaan aktif).

// ---------- murni (tanpa fitur net) ----------
pub mod ble_fragments;
pub mod ble_link;
pub mod broadcast;
pub mod clip_sync;
pub mod clipboard;
pub mod layout;
pub mod layout_doc;
pub mod layout_sync;
pub mod lease;
pub mod ports;
pub mod priority;
pub mod proto;
pub mod router;
pub mod routes;
pub mod shared;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
pub mod transfer_manifest;
pub mod transfer_storage;

// ---------- fitur net ----------
#[cfg(feature = "net")]
pub mod control_session;
#[cfg(feature = "net")]
pub mod discovery;
#[cfg(feature = "net")]
pub mod engine;
#[cfg(feature = "net")]
pub mod identity;
#[cfg(feature = "net")]
pub mod link;
#[cfg(feature = "net")]
pub mod netdiag;
#[cfg(feature = "net")]
pub mod pair_sas;
#[cfg(feature = "net")]
pub mod pairing;
#[cfg(feature = "net")]
pub mod session;
#[cfg(feature = "net")]
pub mod tailscale;
#[cfg(feature = "net")]
pub mod transfer_channel;
#[cfg(feature = "net")]
pub mod transfer_mgr;
#[cfg(feature = "net")]
pub mod transport;
#[cfg(feature = "net")]
pub mod trust;
