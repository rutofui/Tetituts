//! Finder copy drags. Geometry uses Quartz global points, never Retina pixels.
use std::sync::Mutex;
use tetituts::ports::{SharedDragSource, SharedMotion};
use tetituts::{layout_doc::SideName, proto::MonitorInfo};

pub(crate) static SHARED: SharedDragSource = SharedDragSource::new();

#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
pub use native::run;

pub struct Edge<T> {
    pub monitor: MonitorInfo,
    pub side: SideName,
    pub start: u32,
    pub end: u32,
    pub binding: T,
    pub continuous: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Held,
    Released,
    Cancelled,
    Unavailable,
}

pub struct Gesture {
    pub along: u16,
    shared: Option<SharedMotion>,
    motion: Mutex<(Phase, f64, f64)>,
}

impl Gesture {
    fn new(along: u16) -> Self {
        Self {
            along,
            shared: SHARED.bind(),
            motion: Mutex::new((Phase::Held, 0., 0.)),
        }
    }
    pub fn unavailable(&self) -> bool {
        self.motion.lock().unwrap_or_else(|p| p.into_inner()).0 == Phase::Unavailable
    }
    pub fn sample(&self) -> (Phase, i32, i32) {
        let mut m = self.motion.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(shared) = &self.shared {
            return match shared.sample(m.0 == Phase::Released) {
                Some((dx, dy)) => (m.0, dx, dy),
                None => (Phase::Cancelled, 0, 0),
            };
        }
        let (x, y) = (m.1.round() as i32, m.2.round() as i32);
        m.1 -= f64::from(x);
        m.2 -= f64::from(y);
        (m.0, x, y)
    }
    pub(crate) fn motion(&self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let mut m = self.motion.lock().unwrap_or_else(|p| p.into_inner());
        if m.0 == Phase::Held {
            m.1 += x;
            m.2 += y;
        }
    }
    pub(crate) fn end(&self, phase: Phase) {
        let mut m = self.motion.lock().unwrap_or_else(|p| p.into_inner());
        if m.0 == Phase::Held {
            m.0 = phase;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Strip {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    vertical: bool,
}

impl Strip {
    fn new(m: &MonitorInfo, side: SideName, start: u32, end: u32) -> Option<Self> {
        const THICK: f64 = 6.;
        let vertical = matches!(side, SideName::Left | SideName::Right);
        if end <= start.saturating_add(6)
            || end > if vertical { m.h } else { m.w }
            || m.w < 6
            || m.h < 6
        {
            return None;
        }
        let (x, y) = (f64::from(m.x), f64::from(m.y));
        let begin = f64::from(start) + 3.;
        let length = f64::from(end - start) - 6.;
        let (x, y, w, h) = match side {
            SideName::Left => (x, y + begin, THICK, length),
            SideName::Right => (x + f64::from(m.w) - THICK, y + begin, THICK, length),
            SideName::Top => (x + begin, y, length, THICK),
            SideName::Bottom => (x + begin, y + f64::from(m.h) - THICK, length, THICK),
        };
        Some(Self {
            x,
            y,
            w,
            h,
            vertical,
        })
    }
    fn near(&self, x: f64, y: f64, pad: f64) -> bool {
        x >= self.x - pad
            && x < self.x + self.w + pad
            && y >= self.y - pad
            && y < self.y + self.h + pad
    }
    fn along(&self, x: f64, y: f64) -> u16 {
        let (d, n) = if self.vertical {
            (y - self.y, self.h)
        } else {
            (x - self.x, self.w)
        };
        (((d + 3.) / (n + 6.)).clamp(0., 1.) * 65535.).round() as u16
    }
    fn cocoa_y(&self, primary_h: f64) -> f64 {
        primary_h - self.y - self.h
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strip_on_negative_retina_monitor_uses_points_and_top_left_coordinates() {
        let m = MonitorInfo {
            id: "retina".into(),
            x: -1440,
            y: -150,
            w: 1440,
            h: 900,
            scale_milli: 2000,
            primary: false,
        };
        let s = Strip::new(&m, SideName::Right, 100, 800).unwrap();
        assert_eq!((s.x, s.y, s.w, s.h), (-6., -47., 6., 694.));
        assert_eq!(s.cocoa_y(1080.), 433.);
        assert!(s.near(-1., 300., 0.));
        assert!(!s.near(-1., -50., 0.));
        assert_eq!(s.along(-1., 300.), 32768);
        assert_eq!(Strip::new(&m, SideName::Left, 0, 900).unwrap().x, -1440.);
        let top = Strip::new(&m, SideName::Top, 0, 1440).unwrap();
        assert_eq!(top.cocoa_y(1080.), 1224.);
        assert_eq!(top.along(-720., -149.), 32768);
        assert_eq!(Strip::new(&m, SideName::Bottom, 0, 1440).unwrap().y, 744.);
        assert!(Strip::new(&m, SideName::Left, 0, 901).is_none());
        assert!(Strip::new(&m, SideName::Top, 10, 15).is_none());
    }
    #[test]
    fn motion_preserves_fractions_and_only_one_terminal_event() {
        let g = Gesture::new(9);
        for _ in 0..4 {
            g.motion(0.3, -0.4);
        }
        assert_eq!(g.sample(), (Phase::Held, 1, -2));
        g.motion(0.4, 0.2);
        g.end(Phase::Released);
        g.end(Phase::Cancelled);
        g.motion(100., 100.);
        assert_eq!(g.sample(), (Phase::Released, 1, 1));
        let g = Gesture::new(0);
        g.end(Phase::Cancelled);
        g.end(Phase::Released);
        assert_eq!(g.sample(), (Phase::Cancelled, 0, 0));
    }
}
