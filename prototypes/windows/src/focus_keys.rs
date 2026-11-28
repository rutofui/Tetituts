use std::cell::Cell;

#[derive(Default)]
pub struct FocusKeys {
    f8_held: Cell<bool>,
}

impl FocusKeys {
    pub fn f8_down(&self, was_down: bool) {
        if !was_down {
            self.f8_held.set(true);
        }
    }

    pub fn f8_up(&self) -> bool {
        self.f8_held.replace(false)
    }

    pub fn reset(&self) {
        self.f8_held.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::FocusKeys;

    #[test]
    fn release_requires_a_fresh_press_since_the_last_reset() {
        let keys = FocusKeys::default();
        assert!(!keys.f8_up());
        keys.f8_down(true);
        assert!(!keys.f8_up());

        keys.f8_down(false);
        keys.reset();
        assert!(!keys.f8_up());

        keys.f8_down(false);
        keys.f8_down(true);
        assert!(keys.f8_up());
        assert!(!keys.f8_up());
    }
}
