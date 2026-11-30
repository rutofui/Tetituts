//! Menanam Info.plist (NSBluetoothAlwaysUsageDescription) ke contoh macOS. Tanpa kunci ini TCC
//! mematikan proses begitu CoreBluetooth dipakai. Hanya untuk `--examples`; pustaka tidak tersentuh.

use std::{env, fs, path::PathBuf};

const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>id.tetituts.ble-smoke</string>
  <key>CFBundleName</key><string>ble_smoke</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSBluetoothAlwaysUsageDescription</key>
  <string>Tetituts memakai Bluetooth LE untuk menemukan dan menyambung ke perangkat Tetituts lain.</string>
  <key>NSBluetoothPeripheralUsageDescription</key>
  <string>Tetituts memakai Bluetooth LE untuk menemukan dan menyambung ke perangkat Tetituts lain.</string>
</dict>
</plist>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("ble_smoke_Info.plist");
    fs::write(&path, PLIST).unwrap();
    println!(
        "cargo:rustc-link-arg-examples=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        path.display()
    );
}
