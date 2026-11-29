//! Kerangka BLE Linux (BlueZ lewat D-Bus, crate `zbus`). Belum ada logika; pengisi: WS-74.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `BleCentral::new() -> io::Result<BleCentral>` dan
//! `BlePeripheral::new() -> io::Result<BlePeripheral>` (didefinisikan di `lib.rs`).
//! Pengisi: WS-74. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::marker::PhantomData;

use zbus::Connection;

/// Bukti dependensi terkompilasi; WS-74 menggantinya dengan koneksi D-Bus sungguhan.
#[allow(dead_code)]
pub(crate) struct Backend(PhantomData<fn() -> Connection>);
