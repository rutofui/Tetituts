//! Penjaga aktivitas Linux (`PowerHint`) lewat inhibitor logind (`Manager.Inhibit`, bus sistem).
//!
//! KONSTRUKTOR BEKU: `power::Guard::new(opts: &AdapterOpts) -> io::Result<Guard>`  (impl `PowerHint`)
//!
//! KEPUTUSAN (paritas macOS D-17): `what` = `"idle"` saja, mode `"block"`: layar/sistem tidak masuk
//! tidur karena diam saat sesi dikendalikan, tetapi tidur yang diminta pengguna TIDAK diblokir
//! (`"sleep"` akan menahan tombol suspend; tidur memang mengakhiri lease). `who` = `"Tetituts"`,
//! `why` = [`reason_text`] (`"tetituts:<profil>: <alasan>"`, profil kosong -> `default`, seperti macOS).
//! `hold_active` memegang fd inhibitor yang dikembalikan logind; menutupnya (drop token) melepas penjaga.
//! `new()` mengembalikan `Err` tanpa bus sistem/logind dan di non-Linux (lalu komponen nol); bila
//! `Inhibit` gagal belakangan, token kosong (tanpa penjaga) dan tidak panik.

use crate::AdapterOpts;
use std::io;
use tetituts::ports::PowerHint;

/// Teks alasan inhibitor (murni).
pub fn reason_text(profile: &str, reason: &str) -> String {
    let profile = if profile.is_empty() {
        "default"
    } else {
        profile
    };
    format!("tetituts:{profile}: {reason}")
}

pub struct Guard {
    profile: String,
    #[cfg(target_os = "linux")]
    conn: zbus::blocking::Connection,
}

impl Guard {
    #[cfg(target_os = "linux")]
    pub fn new(opts: &AdapterOpts) -> io::Result<Guard> {
        Ok(Guard {
            profile: opts.profile.clone(),
            conn: crate::session::logind::connect()?,
        })
    }

    /// Non-Linux: tidak ada logind; pemanggil memakai komponen nol.
    #[cfg(not(target_os = "linux"))]
    pub fn new(_opts: &AdapterOpts) -> io::Result<Guard> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "power: logind hanya di Linux",
        ))
    }
}

impl PowerHint for Guard {
    #[cfg(target_os = "linux")]
    fn hold_active(&self, reason: &str) -> Box<dyn Send> {
        let why = reason_text(&self.profile, reason);
        let fd: Result<zbus::zvariant::OwnedFd, _> = crate::session::logind::manager(&self.conn)
            .map_err(|e| e.to_string())
            .and_then(|m| {
                m.call("Inhibit", &("idle", "Tetituts", why.as_str(), "block"))
                    .map_err(|e| e.to_string())
            });
        match fd {
            Ok(fd) => Box::new(fd),
            Err(_) => Box::new(()),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        let _ = &self.profile;
        Box::new(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_includes_profile_or_default() {
        assert_eq!(
            reason_text("kerja", "kendali aktif"),
            "tetituts:kerja: kendali aktif"
        );
        assert_eq!(reason_text("", "x"), "tetituts:default: x");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn host_new_is_err() {
        assert!(Guard::new(&AdapterOpts::new("tes")).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "butuh wadah tanpa logind: platform/linux/tests/xvfb/jalankan.sh"]
    fn xvfb_power_new_fails_fast_without_logind() {
        crate::session::logind::without_system_bus(|| {
            let t = std::time::Instant::now();
            if Guard::new(&AdapterOpts::new("tes")).is_ok() {
                panic!("wadah uji seharusnya tanpa logind");
            }
            assert!(
                t.elapsed() < std::time::Duration::from_secs(6),
                "{:?}",
                t.elapsed()
            );
        });
    }
}
