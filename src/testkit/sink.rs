//! `RecordingSink`: `InputSink` perekam (murni).

use super::lock;
use crate::lease::{Control, Input};
use crate::ports::{InputSink, SinkCaps};
use crate::proto::MonitorInfo;
use std::io;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    None,
    Once,
    Always,
}

struct State {
    caps: SinkCaps,
    inputs: Vec<Input>,
    monitors: Vec<Vec<MonitorInfo>>,
    unsupported: u64,
    failure: Failure,
    dispatch_errors: u64,
    cleanup_pending: bool,
    cleanup_fails: bool,
    finish_cleanup_calls: u64,
}

/// Sink yang merekam semua masukan yang diterimanya.
///
/// Kontrol yang tidak didukung `caps` (MoveTo tanpa `pointer_absolute`, tombol
/// papan ketik tanpa `keyboard`, tombol mouse tanpa `buttons`, Scroll tanpa
/// `scroll`) dihitung di `unsupported_count` dan TIDAK direkam di `inputs`.
/// `Motion` selalu didukung.
pub struct RecordingSink {
    shared: Arc<Mutex<State>>,
}

/// Pegangan bersama; tetap berlaku setelah sink dipindah ke `Box<dyn InputSink>`.
#[derive(Clone)]
pub struct SinkHandle {
    shared: Arc<Mutex<State>>,
}

impl RecordingSink {
    /// Semua kapabilitas aktif.
    pub fn new() -> Self {
        Self::with_caps(SinkCaps {
            pointer_absolute: true,
            keyboard: true,
            buttons: true,
            scroll: true,
        })
    }

    pub fn with_caps(caps: SinkCaps) -> Self {
        Self {
            shared: Arc::new(Mutex::new(State {
                caps,
                inputs: Vec::new(),
                monitors: Vec::new(),
                unsupported: 0,
                failure: Failure::None,
                dispatch_errors: 0,
                cleanup_pending: false,
                cleanup_fails: false,
                finish_cleanup_calls: 0,
            })),
        }
    }

    /// Sink beserta pegangan bersama.
    pub fn pair() -> (Self, SinkHandle) {
        let sink = Self::new();
        let handle = sink.handle();
        (sink, handle)
    }

    pub fn handle(&self) -> SinkHandle {
        SinkHandle {
            shared: self.shared.clone(),
        }
    }
}

impl Default for RecordingSink {
    fn default() -> Self {
        Self::new()
    }
}

fn supported(caps: &SinkCaps, input: &Input) -> bool {
    match input {
        Input::Motion { .. } => true,
        Input::MoveTo { .. } => caps.pointer_absolute,
        Input::Scroll { .. } => caps.scroll,
        Input::Down(c) | Input::Up(c) => match c {
            Control::Key(_) => caps.keyboard,
            Control::Button(_) => caps.buttons,
        },
    }
}

impl InputSink for RecordingSink {
    fn caps(&self) -> SinkCaps {
        lock(&self.shared).caps
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        lock(&self.shared).monitors.push(monitors.to_vec());
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        let mut s = lock(&self.shared);
        match s.failure {
            Failure::Always => {
                s.dispatch_errors += 1;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected dispatch failure",
                ));
            }
            Failure::Once => {
                s.failure = Failure::None;
                s.dispatch_errors += 1;
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected dispatch failure",
                ));
            }
            Failure::None => {}
        }
        if supported(&s.caps, &input) {
            s.inputs.push(input);
        } else {
            s.unsupported += 1;
        }
        Ok(())
    }

    fn unsupported_count(&self) -> u64 {
        lock(&self.shared).unsupported
    }

    fn cleanup_pending(&self) -> bool {
        lock(&self.shared).cleanup_pending
    }

    fn finish_cleanup(&mut self) -> io::Result<()> {
        let mut s = lock(&self.shared);
        s.finish_cleanup_calls += 1;
        if s.cleanup_fails {
            return Err(io::Error::other("injected cleanup failure"));
        }
        s.cleanup_pending = false;
        Ok(())
    }
}

impl SinkHandle {
    /// Semua masukan yang diterima (didukung) sejauh ini.
    pub fn inputs(&self) -> Vec<Input> {
        lock(&self.shared).inputs.clone()
    }

    /// Ambil dan kosongkan rekaman masukan.
    pub fn take_inputs(&self) -> Vec<Input> {
        std::mem::take(&mut lock(&self.shared).inputs)
    }

    /// Riwayat panggilan `set_monitors`, satu entri per panggilan.
    pub fn monitor_history(&self) -> Vec<Vec<MonitorInfo>> {
        lock(&self.shared).monitors.clone()
    }

    pub fn last_monitors(&self) -> Option<Vec<MonitorInfo>> {
        lock(&self.shared).monitors.last().cloned()
    }

    pub fn unsupported(&self) -> u64 {
        lock(&self.shared).unsupported
    }

    pub fn set_caps(&self, caps: SinkCaps) {
        lock(&self.shared).caps = caps;
    }

    /// `dispatch` berikutnya gagal sekali (PermissionDenied), lalu normal.
    pub fn fail_next_dispatch(&self) {
        lock(&self.shared).failure = Failure::Once;
    }

    /// Semua `dispatch` gagal sampai `clear_failure`.
    pub fn fail_all_dispatch(&self) {
        lock(&self.shared).failure = Failure::Always;
    }

    pub fn clear_failure(&self) {
        lock(&self.shared).failure = Failure::None;
    }

    /// Banyaknya `dispatch` yang digagalkan injeksi.
    pub fn dispatch_errors(&self) -> u64 {
        lock(&self.shared).dispatch_errors
    }

    pub fn set_cleanup_pending(&self, pending: bool) {
        lock(&self.shared).cleanup_pending = pending;
    }

    /// `finish_cleanup` mengembalikan Err (dan status tetap tertunda).
    pub fn set_cleanup_fails(&self, fails: bool) {
        lock(&self.shared).cleanup_fails = fails;
    }

    pub fn finish_cleanup_calls(&self) -> u64 {
        lock(&self.shared).finish_cleanup_calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            x: 0,
            y: 0,
            w: 100,
            h: 50,
            scale_milli: 1000,
            primary: true,
        }
    }

    #[test]
    fn records_inputs_and_monitors_through_box() {
        let (sink, h) = RecordingSink::pair();
        let mut boxed: Box<dyn InputSink> = Box::new(sink);
        boxed.set_monitors(&[mon("a")]);
        boxed.set_monitors(&[mon("a"), mon("b")]);
        boxed.dispatch(Input::Motion { dx: 1, dy: 2 }).unwrap();
        boxed.dispatch(Input::Down(Control::Key(4))).unwrap();
        assert_eq!(
            h.inputs(),
            [Input::Motion { dx: 1, dy: 2 }, Input::Down(Control::Key(4))]
        );
        assert_eq!(h.monitor_history().len(), 2);
        assert_eq!(h.last_monitors().unwrap().len(), 2);
        assert_eq!(h.take_inputs().len(), 2);
        assert!(h.inputs().is_empty());
    }

    #[test]
    fn unsupported_controls_are_counted_not_failed() {
        let sink = RecordingSink::with_caps(SinkCaps {
            pointer_absolute: false,
            keyboard: true,
            buttons: false,
            scroll: false,
        });
        let h = sink.handle();
        let mut s = sink;
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 1,
            y: 1,
        })
        .unwrap();
        s.dispatch(Input::Scroll { dx: 0, dy: 120 }).unwrap();
        s.dispatch(Input::Down(Control::Button(1))).unwrap();
        s.dispatch(Input::Down(Control::Key(1))).unwrap();
        assert_eq!(s.unsupported_count(), 3);
        assert_eq!(h.unsupported(), 3);
        assert_eq!(h.inputs(), [Input::Down(Control::Key(1))]);
        h.set_caps(SinkCaps {
            pointer_absolute: true,
            ..s.caps()
        });
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 1,
            y: 1,
        })
        .unwrap();
        assert_eq!(h.inputs().len(), 2);
    }

    #[test]
    fn failure_injection_once_and_always() {
        let (mut s, h) = RecordingSink::pair();
        h.fail_next_dispatch();
        assert!(s.dispatch(Input::Motion { dx: 1, dy: 1 }).is_err());
        s.dispatch(Input::Motion { dx: 2, dy: 2 }).unwrap();
        h.fail_all_dispatch();
        assert!(s.dispatch(Input::Motion { dx: 3, dy: 3 }).is_err());
        assert!(s.dispatch(Input::Motion { dx: 4, dy: 4 }).is_err());
        h.clear_failure();
        s.dispatch(Input::Motion { dx: 5, dy: 5 }).unwrap();
        assert_eq!(h.dispatch_errors(), 3);
        assert_eq!(
            h.inputs(),
            [
                Input::Motion { dx: 2, dy: 2 },
                Input::Motion { dx: 5, dy: 5 }
            ]
        );
    }

    #[test]
    fn cleanup_status() {
        let (mut s, h) = RecordingSink::pair();
        assert!(!s.cleanup_pending());
        h.set_cleanup_pending(true);
        h.set_cleanup_fails(true);
        assert!(s.finish_cleanup().is_err());
        assert!(s.cleanup_pending());
        h.set_cleanup_fails(false);
        s.finish_cleanup().unwrap();
        assert!(!s.cleanup_pending());
        assert_eq!(h.finish_cleanup_calls(), 2);
    }
}
