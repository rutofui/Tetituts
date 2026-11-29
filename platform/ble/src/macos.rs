//! Kerangka BLE macOS (CoreBluetooth lewat objc2). Belum ada logika; pengisi: WS-74.
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `BleCentral::new() -> io::Result<BleCentral>` dan
//! `BlePeripheral::new() -> io::Result<BlePeripheral>` (didefinisikan di `lib.rs`).
//! Pengisi: WS-74. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::marker::PhantomData;

use objc2::rc::Retained;
use objc2_core_bluetooth::CBUUID;

/// Bukti dependensi terkompilasi; WS-74 menggantinya dengan keadaan CoreBluetooth sungguhan.
#[allow(dead_code)]
pub(crate) struct Backend(PhantomData<fn() -> Retained<CBUUID>>);
