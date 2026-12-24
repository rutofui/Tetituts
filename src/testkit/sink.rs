//! `RecordingSink`: `InputSink` perekam (murni).

use super::{lock, SourceHandle};
use crate::layout::denormalize;
use crate::lease::{Control, Input};
use crate::ports::{CaptureMode, InputSink, SinkCaps};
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
    remote_input: Option<crate::ports::RemoteInputStatus>,
    inputs: Vec<Input>,
    monitors: Vec<Vec<MonitorInfo>>,
    unsupported: u64,
    failure: Failure,
    dispatch_errors: u64,
    cleanup_pending: bool,
    cleanup_fails: bool,
    finish_cleanup_calls: u64,
    /// Model pointer OS; `None` sampai monitor diketahui.
    pointer: Option<(i32, i32)>,
    /// Sumber host yang sama (`SinkHandle::guard`).
    guard: Option<SourceHandle>,
    suppressed_dispatches: u64,
}

fn inside(m: &MonitorInfo, (x, y): (i32, i32)) -> bool {
    x >= m.x && y >= m.y && x < m.x + m.w as i32 && y < m.y + m.h as i32
}

impl State {
    /// Posisi `to`, dijepit ke gabungan monitor terakhir: titik di luar semua
    /// monitor dijepit ke monitor yang memuat posisi lama (atau yang pertama).
    fn clamp(&self, from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
        let mons = self.monitors.last().map_or(&[][..], Vec::as_slice);
        if mons.iter().any(|m| inside(m, to)) {
            return to;
        }
        match mons.iter().find(|m| inside(m, from)).or(mons.first()) {
            Some(m) => (
                to.0.clamp(m.x, m.x + m.w as i32 - 1),
                to.1.clamp(m.y, m.y + m.h as i32 - 1),
            ),
            None => to,
        }
    }

    /// Posisi awal: tengah monitor utama (atau pertama).
    fn home(&self) -> Option<(i32, i32)> {
        let mons = self.monitors.last()?;
        let m = mons.iter().find(|m| m.primary).or(mons.first())?;
        Some((m.x + m.w as i32 / 2, m.y + m.h as i32 / 2))
    }

    fn track(&mut self, input: &Input) {
        match *input {
            Input::Motion { dx, dy } => {
                if let Some(p) = self.pointer.or_else(|| self.home()) {
                    self.pointer = Some(self.clamp(p, (p.0 + dx, p.1 + dy)));
                }
            }
            Input::MoveTo { monitor, x, y } => {
                let at = self
                    .monitors
                    .last()
                    .and_then(|l| l.get(usize::from(monitor)))
                    .map(|m| (m.x + denormalize(x, m.w), m.y + denormalize(y, m.h)));
                if at.is_some() {
                    self.pointer = at;
                }
            }
            _ => {}
        }
    }
}

/// Sink yang merekam semua masukan yang diterimanya.
///
/// Kontrol yang tidak didukung `caps` (MoveTo tanpa `pointer_absolute`, tombol
/// papan ketik tanpa `keyboard`, tombol mouse tanpa `buttons`, Scroll tanpa
/// `scroll`) dihitung di `unsupported_count` dan TIDAK direkam di `inputs`.
/// `Motion` selalu didukung.
pub struct RecordingSink {
    shared: Arc<Mutex<State>>,
    drag: Arc<crate::ports::SharedDragSource>,
}

/// Pegangan bersama; tetap berlaku setelah sink dipindah ke `Box<dyn InputSink>`.
#[derive(Clone)]
pub struct SinkHandle {
    shared: Arc<Mutex<State>>,
    pub drag: Arc<crate::ports::SharedDragSource>,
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
            drag: Arc::default(),
            shared: Arc::new(Mutex::new(State {
                caps,
                remote_input: None,
                inputs: Vec::new(),
                monitors: Vec::new(),
                unsupported: 0,
                failure: Failure::None,
                dispatch_errors: 0,
                cleanup_pending: false,
                cleanup_fails: false,
                finish_cleanup_calls: 0,
                pointer: None,
                guard: None,
                suppressed_dispatches: 0,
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
            drag: self.drag.clone(),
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
    fn shared_drag(&self) -> Option<&crate::ports::SharedDragSource> {
        Some(&self.drag)
    }

    fn caps(&self) -> SinkCaps {
        lock(&self.shared).caps
    }

    fn remote_input_status(&self) -> Option<crate::ports::RemoteInputStatus> {
        lock(&self.shared).remote_input
    }

    fn retry_remote_input(&mut self) -> io::Result<()> {
        let mut state = lock(&self.shared);
        if !state
            .remote_input
            .is_some_and(crate::ports::RemoteInputStatus::can_retry)
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        state.remote_input = Some(crate::ports::RemoteInputStatus::Starting);
        Ok(())
    }

    fn set_monitors(&mut self, monitors: &[MonitorInfo]) {
        lock(&self.shared).monitors.push(monitors.to_vec());
    }

    fn dispatch(&mut self, input: Input) -> io::Result<()> {
        let mut s = lock(&self.shared);
        if s.guard.as_ref().and_then(SourceHandle::last_mode) == Some(CaptureMode::Suppress) {
            s.suppressed_dispatches += 1;
        }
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
            s.track(&input);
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

    fn pointer(&self) -> Option<(i32, i32)> {
        self.handle().pointer()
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

    pub fn set_remote_input(&self, status: crate::ports::RemoteInputStatus) {
        lock(&self.shared).remote_input = Some(status);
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

    /// Pasang penjaga invarian pointer bersama: `dispatch` yang tiba selagi
    /// `source` (sumber host yang sama) menahan input (`Suppress`) dihitung.
    pub fn guard(&self, source: SourceHandle) {
        lock(&self.shared).guard = Some(source);
    }

    /// Banyaknya `dispatch` (apa pun) yang tiba selagi sumber penjaga `Suppress`.
    pub fn suppressed_dispatches(&self) -> u64 {
        lock(&self.shared).suppressed_dispatches
    }

    /// Posisi model pointer (sama dengan `InputSink::pointer`).
    pub fn pointer(&self) -> Option<(i32, i32)> {
        let s = lock(&self.shared);
        s.pointer.or_else(|| s.home())
    }

    /// Letakkan model pointer (dijepit ke gabungan monitor).
    pub fn set_pointer(&self, x: i32, y: i32) {
        let mut s = lock(&self.shared);
        let from = s.pointer.or_else(|| s.home()).unwrap_or((x, y));
        s.pointer = Some(s.clamp(from, (x, y)));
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
    fn pointer_model_integrates_and_clamps_to_monitor_union() {
        let (mut s, h) = RecordingSink::pair();
        assert_eq!(s.pointer(), None, "tanpa monitor belum ada posisi");
        s.dispatch(Input::Motion { dx: 5, dy: 5 }).unwrap();
        assert_eq!(h.pointer(), None);
        // Dua monitor 100x50 berdampingan: a = [0,100), b = [100,200).
        let b = MonitorInfo {
            id: "b".into(),
            x: 100,
            primary: false,
            ..mon("a")
        };
        s.set_monitors(&[mon("a"), b]);
        assert_eq!(s.pointer(), Some((50, 25)), "awal: tengah monitor utama");
        s.dispatch(Input::Motion { dx: 60, dy: -5 }).unwrap();
        assert_eq!(h.pointer(), Some((110, 20)), "menyeberang ke monitor b");
        s.dispatch(Input::Motion { dx: 500, dy: 500 }).unwrap();
        assert_eq!(h.pointer(), Some((199, 49)), "dijepit ke tepi gabungan");
        s.dispatch(Input::MoveTo {
            monitor: 0,
            x: 0,
            y: u16::MAX,
        })
        .unwrap();
        assert_eq!(h.pointer(), Some((0, 49)));
        s.dispatch(Input::MoveTo {
            monitor: 9,
            x: 0,
            y: 0,
        })
        .unwrap();
        assert_eq!(h.pointer(), Some((0, 49)), "monitor tak dikenal diabaikan");
        s.dispatch(Input::Motion { dx: -1, dy: 0 }).unwrap();
        assert_eq!(h.pointer(), Some((0, 49)), "tepi luar menahan");
        h.set_pointer(150, 10);
        assert_eq!(s.pointer(), Some((150, 10)));
        h.set_pointer(-7, 10);
        assert_eq!(h.pointer(), Some((100, 10)), "dijepit ke monitor asal");
    }

    #[test]
    fn guard_counts_dispatches_while_the_source_suppresses() {
        use crate::ports::InputSource;
        use crate::testkit::ScriptedSource;
        let (mut s, h) = RecordingSink::pair();
        let mut source = ScriptedSource::observing();
        h.guard(source.handle());
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let cap = source.start(tx).unwrap();
        s.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
        cap.set_mode(CaptureMode::Suppress).unwrap();
        s.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
        s.dispatch(Input::Up(Control::Key(4))).unwrap();
        cap.set_mode(CaptureMode::Observe).unwrap();
        s.dispatch(Input::Motion { dx: 1, dy: 1 }).unwrap();
        assert_eq!(h.suppressed_dispatches(), 2);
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
