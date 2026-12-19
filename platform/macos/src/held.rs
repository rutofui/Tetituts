//! Decides whether input the OS reports as held may block a pointer handoff.
//!
//! The Quartz key table can keep a key marked down after its release was lost,
//! for example when the key was let go while its keyboard was disabled. Such an
//! entry never clears on its own. Treating it as a finger on a key blocks every
//! handoff until the user happens to press that same key again.

use crate::event_flags::FLAG_FN;
use crate::keymap::{FLAG_ALT, FLAG_CTRL, FLAG_META, FLAG_SHIFT};

/// A key that is really down was pressed or repeated within this window. The
/// slowest system repeat setting fires every 1.8 s.
pub(crate) const KEY_ACTIVITY: f64 = 2.5;

const CAPS_LOCK: u16 = 57;

/// One read of the OS tables, kept apart from the decision so it can be tested.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct HeldSnapshot {
    /// Bit `k` is set when key code `k` (0..=127) is reported down.
    pub keys: u128,
    /// A mouse button is reported down.
    pub button: bool,
    /// Modifier flags of the same event source state.
    pub flags: u64,
    /// Seconds since the last key-down in that state, repeats included.
    pub since_key_down: f64,
}

impl HeldSnapshot {
    pub(crate) fn blocks(&self) -> bool {
        self.button || (0..128).any(|code| self.key_blocks(code))
    }

    fn key_blocks(&self, code: u16) -> bool {
        if code == CAPS_LOCK || self.keys & (1 << code) == 0 {
            return false;
        }
        match modifier_flag(code) {
            // A modifier that is really down also shows in the flags.
            Some(flag) => self.flags & flag != 0,
            // Without recent key activity the entry is stale, not a held key.
            None => self.since_key_down < KEY_ACTIVITY,
        }
    }
}

fn modifier_flag(code: u16) -> Option<u64> {
    Some(match code {
        54 | 55 => FLAG_META,
        56 | 60 => FLAG_SHIFT,
        58 | 61 => FLAG_ALT,
        59 | 62 => FLAG_CTRL,
        63 => FLAG_FN,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: u16 = 0;
    const LEFT_SHIFT: u16 = 56;
    const RIGHT_COMMAND: u16 = 54;
    const FN: u16 = 63;

    fn keys(codes: &[u16]) -> HeldSnapshot {
        HeldSnapshot {
            keys: codes.iter().fold(0, |mask, code| mask | 1 << code),
            since_key_down: f64::INFINITY,
            ..HeldSnapshot::default()
        }
    }

    #[test]
    fn nothing_held_does_not_block() {
        assert!(!keys(&[]).blocks());
        // Recent typing alone is not a held key.
        assert!(!HeldSnapshot {
            since_key_down: 0.0,
            ..keys(&[])
        }
        .blocks());
    }

    #[test]
    fn stale_key_entry_does_not_block() {
        // The field report: key code 0 down in every sample, nobody typing.
        let stale = HeldSnapshot {
            since_key_down: 600.0,
            ..keys(&[KEY_A])
        };
        assert!(!stale.blocks());
        assert!(!HeldSnapshot {
            since_key_down: KEY_ACTIVITY,
            ..stale
        }
        .blocks());
        assert!(!HeldSnapshot {
            since_key_down: f64::NAN,
            ..stale
        }
        .blocks());
    }

    #[test]
    fn key_with_recent_activity_blocks() {
        let pressed = HeldSnapshot {
            since_key_down: 0.01,
            ..keys(&[KEY_A])
        };
        assert!(pressed.blocks());
        // Still repeating at the slowest system rate.
        assert!(HeldSnapshot {
            since_key_down: 1.8,
            ..pressed
        }
        .blocks());
        assert!(HeldSnapshot {
            since_key_down: 0.01,
            ..keys(&[127])
        }
        .blocks());
    }

    #[test]
    fn modifier_blocks_only_with_its_flag() {
        for (code, flag) in [
            (LEFT_SHIFT, FLAG_SHIFT),
            (RIGHT_COMMAND, FLAG_META),
            (58, FLAG_ALT),
            (62, FLAG_CTRL),
            (FN, FLAG_FN),
        ] {
            let held = HeldSnapshot {
                flags: flag,
                ..keys(&[code])
            };
            assert!(held.blocks(), "{code}");
            // A different modifier's flag does not vouch for this key.
            let other = if flag == FLAG_SHIFT {
                FLAG_CTRL
            } else {
                FLAG_SHIFT
            };
            assert!(
                !HeldSnapshot {
                    flags: other,
                    ..held
                }
                .blocks(),
                "{code}"
            );
            // Recent typing does not vouch for a modifier either.
            assert!(
                !HeldSnapshot {
                    flags: 0,
                    since_key_down: 0.0,
                    ..held
                }
                .blocks(),
                "{code}"
            );
        }
    }

    #[test]
    fn caps_lock_never_blocks() {
        assert!(!HeldSnapshot {
            flags: 1 << 16,
            since_key_down: 0.0,
            ..keys(&[CAPS_LOCK])
        }
        .blocks());
    }

    #[test]
    fn mouse_button_always_blocks() {
        assert!(HeldSnapshot {
            button: true,
            ..keys(&[])
        }
        .blocks());
    }

    #[test]
    fn real_key_blocks_next_to_a_stale_modifier() {
        assert!(HeldSnapshot {
            since_key_down: 0.2,
            ..keys(&[LEFT_SHIFT, KEY_A])
        }
        .blocks());
    }
}
