//! Injeksi input Wayland (portal RemoteDesktop + libei). Kerangka WS-01: caps semua false,
//! `dispatch` -> `Ok(())` + hitung `unsupported_count` (seperti komponen nol; F-5, bukan `Err`).
//!
//! KONSTRUKTOR BEKU (K-8, WS-01): `wayland::inject::Sink::arm() -> io::Result<Sink>`  (impl `InputSink`)
//! Pengisi: WS-72. Mengubah tanda tangan ini butuh tiket/prosedur perubahan kontrak.

use std::io;
use tetituts::lease::Input;
use tetituts::ports::{InputSink, SinkCaps};
use tetituts::proto::MonitorInfo;

pub struct Sink {
    monitors: Vec<MonitorInfo>,
    unsupported: u64,
}

impl Sink {
    pub fn arm() -> io::Result<Sink> {
        Ok(Sink {
            monitors: Vec::new(),
            unsupported: 0,
        })
    }
}

impl InputSink for Sink {
    fn caps(&self) -> SinkCaps {
        SinkCaps::default()
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        self.monitors = monitors.to_vec();
    }

    fn dispatch(&mut self, _input: Input) -> io::Result<()> {
        self.unsupported += 1;
        Ok(())
    }

    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }

    fn cleanup_pending(&self) -> bool {
        false
    }

    fn finish_cleanup(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetituts::lease::Control;

    #[test]
    fn skeleton_counts_everything() {
        let mut s = Sink::arm().unwrap();
        assert_eq!(s.caps(), SinkCaps::default());
        s.set_monitors(&[]);
        s.dispatch(Input::Down(Control::Key(4))).unwrap();
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 1,
            y: 1,
        })
        .unwrap();
        assert_eq!(s.unsupported_count(), 2);
        assert!(!s.cleanup_pending());
        s.finish_cleanup().unwrap();
        assert!(s.monitors.is_empty());
    }
}
