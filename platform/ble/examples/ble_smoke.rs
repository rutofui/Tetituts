//! Uji asap BLE (dijalankan MANUSIA): cetak status adaptor, iklan 5 detik, scan 5 detik.
//! MEMBUAT manager CoreBluetooth => memicu dialog izin Bluetooth. Lihat
//! `.orchestrator/.../rincian/WS-74-H2-uji-asap.md`. Hanya macOS.

#[cfg(target_os = "macos")]
fn main() -> std::io::Result<()> {
    use platform_ble::{BleCentral, BlePeripheral};
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};
    use tetituts::ports::BleTransport;

    let central = BleCentral::new()?;
    let peripheral = BlePeripheral::new()?;
    println!(
        "Managers created. Initial state: central={} peripheral={}",
        central.adapter_state(),
        peripheral.adapter_state()
    );

    let (itx, irx) = channel();
    println!("advertise(true) ...");
    match peripheral.advertise(true, itx) {
        Ok(()) => println!(
            "Advertising for 5 seconds. Look for Tetituts from another device or nRF Connect."
        ),
        Err(e) => println!("Advertising failed: {} ({:?})", e, e.kind()),
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if let Ok(pipe) = irx.recv_timeout(Duration::from_millis(200)) {
            println!("Central connected, MTU={}", pipe.mtu());
        }
    }
    peripheral.advertise(false, channel().0)?;
    println!("advertise(false); status: {}", peripheral.adapter_state());

    let (ftx, frx) = channel();
    match central.browse(true, ftx) {
        Ok(()) => println!("Scanning for 5 seconds…"),
        Err(e) => println!("Browsing failed: {} ({:?})", e, e.kind()),
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) {
        if let Ok(c) = frx.recv_timeout(Duration::from_millis(200)) {
            println!("Candidate: ID={} name={:?} RSSI={:?}", c.id, c.name, c.rssi);
        }
    }
    central.browse(false, channel().0)?;
    println!("Finished. Status: {}", central.adapter_state());
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("ble_smoke runs only on macOS");
}
