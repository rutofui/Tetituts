//! A native file drag may be driven by another computer's shared pointer.
//! Its movement never appears as local hardware input. Bind a copy-only
//! motion stream to one press, only after Explorer or Finder supplies files.
#[cfg(feature = "net")]
use crate::proto::DeviceId;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct SharedDragSource(Mutex<Option<Press>>);

struct Press {
    #[cfg(feature = "net")]
    owner: DeviceId,
    bound: Option<SharedMotion>,
}

#[derive(Clone, Default)]
pub struct SharedMotion(Arc<Mutex<Delta>>);

#[derive(Default)]
struct Delta {
    dx: i32,
    dy: i32,
    released: Option<bool>,
}

impl SharedDragSource {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn bind(&self) -> Option<SharedMotion> {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let press = slot.as_mut()?;
        Some(
            press
                .bound
                .get_or_insert_with(SharedMotion::default)
                .clone(),
        )
    }

    #[cfg(feature = "net")]
    pub(crate) fn press(&self, owner: DeviceId) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.take() {
            // Ambiguous ownership: neither device can commit this gesture.
            old.finish(false);
        } else {
            *slot = Some(Press { owner, bound: None });
        }
    }

    #[cfg(feature = "net")]
    pub(crate) fn motion(&self, owner: DeviceId, dx: i32, dy: i32) {
        let slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = slot.as_ref().filter(|p| p.owner == owner) {
            if let Some(m) = &p.bound {
                let mut d = m.0.lock().unwrap_or_else(|e| e.into_inner());
                d.dx = d.dx.saturating_add(dx);
                d.dy = d.dy.saturating_add(dy);
            }
        }
    }

    #[cfg(feature = "net")]
    pub(crate) fn end(&self, owner: DeviceId, released: bool) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = slot.take_if(|p| p.owner == owner) {
            p.finish(released);
        }
    }
}

#[cfg(feature = "net")]
impl Press {
    fn finish(self, released: bool) {
        if let Some(m) = self.bound {
            m.0.lock().unwrap_or_else(|e| e.into_inner()).released = Some(released);
        }
    }
}

impl SharedMotion {
    /// The operating system still has to report a native Drop. A cleanup
    /// button-up (timeout, disconnect, takeover) never authorizes a copy.
    pub fn sample(&self, native_drop: bool) -> Option<(i32, i32)> {
        let mut d = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if d.released == Some(false) || (native_drop && d.released != Some(true)) {
            return None;
        }
        Some((std::mem::take(&mut d.dx), std::mem::take(&mut d.dy)))
    }
}
