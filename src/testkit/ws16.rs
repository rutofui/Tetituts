//! Pembantu tes milik WS-16 (G-1): fixture JSON `tailscale status --json` (data fiktif; hanya
//! alamat 100.x dan fd7a:115c:a1e0::, nama fiktif). Hanya konstanta, jadi aman tanpa fitur `net`.

/// Daemon mati: `BackendState` "Stopped", tanpa alamat.
pub const TS_STOPPED: &str = r#"{
  "Version": "1.78.1-t0123456789",
  "TUN": true,
  "BackendState": "Stopped",
  "HaveNodeKey": true,
  "AuthURL": "",
  "TailscaleIPs": null,
  "Self": {
    "ID": "nSELF000000000001",
    "HostName": "meja-kerja",
    "DNSName": "meja-kerja.contoh-tailnet.ts.net.",
    "OS": "macOS",
    "Online": false
  },
  "Peer": null,
  "CurrentTailnet": null
}"#;

/// Belum masuk (login): `BackendState` "NeedsLogin" dengan `AuthURL`.
pub const TS_NEEDS_LOGIN: &str = r#"{
  "Version": "1.78.1-t0123456789",
  "TUN": true,
  "BackendState": "NeedsLogin",
  "HaveNodeKey": false,
  "AuthURL": "https://login.tailscale.example/a/0123456789ab",
  "TailscaleIPs": null,
  "Self": {
    "ID": "nSELF000000000001",
    "HostName": "meja-kerja",
    "DNSName": "",
    "OS": "macOS",
    "Online": false
  },
  "Peer": null
}"#;

/// Berjalan, tanpa peer lain (`Peer` tidak ada).
pub const TS_RUNNING_NO_PEERS: &str = r#"{
  "Version": "1.78.1-t0123456789",
  "TUN": true,
  "BackendState": "Running",
  "HaveNodeKey": true,
  "AuthURL": "",
  "TailscaleIPs": ["100.101.102.1", "fd7a:115c:a1e0::1"],
  "Self": {
    "ID": "nSELF000000000001",
    "PublicKey": "nodekey:0000000000000000000000000000000000000000000000000000000000000001",
    "HostName": "meja-kerja",
    "DNSName": "meja-kerja.contoh-tailnet.ts.net.",
    "OS": "macOS",
    "UserID": 1001,
    "TailscaleIPs": ["100.101.102.1", "fd7a:115c:a1e0::1"],
    "Relay": "sin",
    "Online": true,
    "InNetworkMap": true,
    "InMagicSock": true,
    "InEngine": true
  },
  "CurrentTailnet": {"Name": "contoh@example.test", "MagicDNSSuffix": "contoh-tailnet.ts.net", "MagicDNSEnabled": true},
  "MagicDNSSuffix": "contoh-tailnet.ts.net"
}"#;

/// Berjalan dengan tiga peer: `laptop-ani` online langsung (`CurAddr`), `tablet-budi` offline,
/// `ponsel-cici` online lewat relay DERP (tanpa `CurAddr`). Kunci peer sengaja tidak terurut
/// menurut nama; `ponsel-cici` tanpa IPv6 dan `tablet-budi` tanpa `OS`.
pub const TS_RUNNING_PEER_OFFLINE: &str = r#"{
  "Version": "1.78.1-t0123456789",
  "TUN": true,
  "BackendState": "Running",
  "HaveNodeKey": true,
  "AuthURL": "",
  "TailscaleIPs": ["100.101.102.1", "fd7a:115c:a1e0::1"],
  "Self": {
    "ID": "nSELF000000000001",
    "HostName": "meja-kerja",
    "DNSName": "meja-kerja.contoh-tailnet.ts.net.",
    "OS": "macOS",
    "TailscaleIPs": ["100.101.102.1", "fd7a:115c:a1e0::1"],
    "Relay": "sin",
    "Online": true
  },
  "Peer": {
    "nodekey:0000000000000000000000000000000000000000000000000000000000000c03": {
      "ID": "nPEER000000000003",
      "HostName": "tablet-budi",
      "DNSName": "tablet-budi.contoh-tailnet.ts.net.",
      "TailscaleIPs": ["100.101.102.20", "fd7a:115c:a1e0::20"],
      "Relay": "",
      "CurAddr": "",
      "Online": false,
      "LastSeen": "2026-11-28T21:14:03Z"
    },
    "nodekey:0000000000000000000000000000000000000000000000000000000000000b02": {
      "ID": "nPEER000000000002",
      "HostName": "ponsel-cici",
      "DNSName": "ponsel-cici.contoh-tailnet.ts.net.",
      "OS": "android",
      "TailscaleIPs": ["100.101.102.30"],
      "Relay": "sin",
      "CurAddr": "",
      "Online": true,
      "Active": true
    },
    "nodekey:0000000000000000000000000000000000000000000000000000000000000a01": {
      "ID": "nPEER000000000001",
      "HostName": "laptop-ani",
      "DNSName": "laptop-ani.contoh-tailnet.ts.net.",
      "OS": "windows",
      "TailscaleIPs": ["100.101.102.10", "fd7a:115c:a1e0::10"],
      "Relay": "sin",
      "CurAddr": "192.0.2.10:41641",
      "Online": true,
      "Active": true,
      "RxBytes": 1024,
      "TxBytes": 2048
    }
  }
}"#;

/// Berjalan dengan dua peer "berbahaya" (nilai dikendalikan peer): `HostName` berisi bidi U+202E,
/// BEL, baris baru, dan `<script>`; `TailscaleIPs` berisi alamat bukan Tailscale dan duplikat;
/// `DNSName` berspasi. Peer kedua: `HostName` hanya karakter kontrol/bidi, `DNSName` sah
/// (`mac.tail1.ts.net.`), sehingga nama tampil harus "mac".
pub const TS_RUNNING_HOSTILE: &str = r#"{
  "BackendState": "Running",
  "Self": {"HostName": "diri", "DNSName": "diri.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"], "Online": true},
  "Peer": {
    "nodekey:aaa": {
      "HostName": "x\u202e\u0007\nevil<script>",
      "DNSName": "bad name with spaces.",
      "TailscaleIPs": ["192.168.1.1", "100.64.0.1", "100.64.0.1"],
      "Online": true
    },
    "nodekey:bbb": {
      "HostName": "\u202e\u0007\n\r\t\u200f\u2066",
      "DNSName": "mac.tail1.ts.net.",
      "TailscaleIPs": ["100.64.0.2"],
      "Online": true
    }
  }
}"#;

/// Berjalan dengan `n` peer online (`p0`..`p{n-1}`), masing-masing satu IP 100.64.x.y; untuk tes
/// batas jumlah peer/kandidat.
pub fn ts_running_many_peers(n: usize) -> String {
    ts_running_peers(n, 0)
}

/// Seperti [`ts_running_many_peers`], tetapi peer dengan indeks < `online_from` offline.
pub fn ts_running_peers(n: usize, online_from: usize) -> String {
    let mut s = String::from(r#"{"BackendState":"Running","Peer":{"#);
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            r#""nodekey:{i:06}":{{"HostName":"p{i}","TailscaleIPs":["100.64.{}.{}"],"Online":{}}}"#,
            (i / 256) % 256,
            i % 256,
            i >= online_from
        ));
    }
    s.push_str("}}");
    s
}
