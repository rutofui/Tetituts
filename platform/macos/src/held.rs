//! Decides whether input the OS reports as held may block a pointer handoff.
//!
//! The Quartz key table can keep a key marked down after its release was lost,
//! for example when the key was let go while its keyboard was disabled. Such an
//! entry never clears on its own. Treating it as a finger on a key blocks every
//! handoff until the user happens to press that same key again.
//!
//! The OS exposes no per-key timestamp, only the time since the last key-down
//! of any key. A key found down while nobody has typed is therefore remembered
//! as stale until it is seen up again.
//!
//! Known limits, accepted because a pointer that cannot leave the screen is
//! worse than a handoff with a key down:
//! - a key held longer than [`KEY_ACTIVITY`] without repeating stops counting;
//! - a stale key that is pressed again and kept down before any check saw it
//!   up stays ignored until it is released.

use crate::event_flags::FLAG_FN;
use crate::keymap::{FLAG_ALT, FLAG_CTRL, FLAG_META, FLAG_SHIFT};
use std::time::{Duration, Instant};
use tetituts::ports::{HeldSummary, TapEvent};

pub(crate) struct Decision {
    pub blocked: bool,
    pub summary: HeldSummary,
    added: u32,
    released: u32,
}

impl Decision {
    pub fn report_changes(&self, mut log: impl FnMut(TapEvent)) {
        if self.added != 0 {
            log(TapEvent::StaleAdded(self.added));
        }
        if self.released != 0 {
            log(TapEvent::StaleReleased(self.released));
        }
    }
}

#[derive(Default)]
pub(crate) struct SuppressLog(Option<Instant>);

impl SuppressLog {
    pub fn due(&mut self, now: Instant) -> bool {
        if self
            .0
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(1))
        {
            return false;
        }
        self.0 = Some(now);
        true
    }
}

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

/// Remembers which keys were found stale, so later typing on another key
/// cannot make a stale entry block again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HeldFilter {
    /// Bit `k`: key code `k` was reported down with no key activity behind it.
    stale: u128,
}

impl HeldFilter {
    pub(crate) const fn new() -> Self {
        Self { stale: 0 }
    }

    #[cfg(test)]
    fn blocks(&mut self, now: &HeldSnapshot) -> bool {
        self.probe(now).blocked
    }

    pub(crate) fn probe(&mut self, now: &HeldSnapshot) -> Decision {
        let before = self.stale;
        let mut summary = HeldSummary {
            button: now.button,
            ..HeldSummary::default()
        };
        // A key seen up again is an ordinary key from then on.
        self.stale &= now.keys;
        let mut blocked = now.button;
        for code in (0..128).filter(|&code| code != CAPS_LOCK && now.keys & (1 << code) != 0) {
            let flag = modifier_flag(code);
            if flag.is_none() {
                summary.non_modifiers += 1;
            }
            match flag {
                // A modifier that is really down also shows in the flags.
                Some(flag) => {
                    let active = now.flags & flag != 0;
                    summary.modifiers += u32::from(active);
                    blocked |= active;
                }
                None if self.stale & (1 << code) != 0 => {}
                // Without recent key activity the entry is stale, not a held key.
                None if now.since_key_down >= KEY_ACTIVITY => self.stale |= 1 << code,
                // Recent activity, or an interval that cannot be trusted.
                None => blocked = true,
            }
        }
        summary.stale = self.stale.count_ones();
        Decision {
            blocked,
            summary,
            added: (self.stale & !before).count_ones(),
            released: (before & !self.stale).count_ones(),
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
    const KEY_S: u16 = 1;
    const LEFT_SHIFT: u16 = 56;
    const RIGHT_COMMAND: u16 = 54;
    const FN: u16 = 63;

    /// Keys reported down while nobody has typed for a long time.
    fn keys(codes: &[u16]) -> HeldSnapshot {
        HeldSnapshot {
            keys: codes.iter().fold(0, |mask, code| mask | 1 << code),
            since_key_down: f64::INFINITY,
            ..HeldSnapshot::default()
        }
    }

    fn typed(codes: &[u16], since_key_down: f64) -> HeldSnapshot {
        HeldSnapshot {
            since_key_down,
            ..keys(codes)
        }
    }

    fn blocks(now: HeldSnapshot) -> bool {
        HeldFilter::new().blocks(&now)
    }

    #[test]
    fn probe_exposes_counts_only_and_reports_each_transition_once() {
        let mut filter = HeldFilter::new();
        let snapshot = HeldSnapshot {
            button: true,
            flags: FLAG_SHIFT,
            ..keys(&[87, 104, LEFT_SHIFT, RIGHT_COMMAND, CAPS_LOCK])
        };
        let first = filter.probe(&snapshot);
        let mut events = Vec::new();
        first.report_changes(|event| events.push(event));
        filter
            .probe(&snapshot)
            .report_changes(|event| events.push(event));
        let next = filter.probe(&typed(&[87, 89], 0.1));
        next.report_changes(|event| events.push(event));
        let last = filter.probe(&keys(&[]));
        last.report_changes(|event| events.push(event));
        let output = format!("{:?} {:?} {events:?}", first.summary, next.summary);
        for code in [87, 104, 89, LEFT_SHIFT, RIGHT_COMMAND, CAPS_LOCK] {
            assert!(!output.contains(&code.to_string()), "key code leaked");
        }
        assert!(first.blocked && next.blocked && !last.blocked);
        assert_eq!(
            first.summary,
            HeldSummary {
                non_modifiers: 2,
                stale: 2,
                modifiers: 1,
                button: true
            }
        );
        assert_eq!(
            next.summary,
            HeldSummary {
                non_modifiers: 2,
                stale: 1,
                ..HeldSummary::default()
            }
        );
        assert_eq!(
            events,
            [
                TapEvent::StaleAdded(2),
                TapEvent::StaleReleased(1),
                TapEvent::StaleReleased(1)
            ]
        );
    }

    #[test]
    fn suppression_refusals_are_rate_limited() {
        let mut log = SuppressLog::default();
        let now = Instant::now();
        assert!(log.due(now));
        assert!(!log.due(now + Duration::from_millis(999)));
        assert!(log.due(now + Duration::from_secs(1)));
    }

    #[test]
    fn nothing_held_does_not_block() {
        assert!(!blocks(keys(&[])));
        // Recent typing alone is not a held key.
        assert!(!blocks(typed(&[], 0.0)));
    }

    #[test]
    fn stale_key_entry_does_not_block() {
        // The field report: key code 0 down in every sample, nobody typing.
        assert!(!blocks(typed(&[KEY_A], 600.0)));
        assert!(!blocks(typed(&[KEY_A], KEY_ACTIVITY)));
    }

    #[test]
    fn unreadable_interval_keeps_the_key_blocking() {
        let mut filter = HeldFilter::new();
        assert!(filter.blocks(&typed(&[KEY_A], f64::NAN)));
        // It is not remembered as stale either.
        assert_eq!(filter, HeldFilter::new());
        assert!(filter.blocks(&typed(&[KEY_A], -1.0)));
    }

    #[test]
    fn key_with_recent_activity_blocks() {
        assert!(blocks(typed(&[KEY_A], 0.01)));
        // Still repeating at the slowest system rate.
        assert!(blocks(typed(&[KEY_A], 1.8)));
        assert!(blocks(typed(&[127], 0.01)));
    }

    #[test]
    fn stale_key_stays_ignored_while_other_keys_are_typed() {
        let mut filter = HeldFilter::new();
        assert!(!filter.blocks(&typed(&[KEY_A], 30.0)));
        // Typing elsewhere must not bring the stale entry back.
        assert!(!filter.blocks(&typed(&[KEY_A], 0.1)));
        // A second key that is really down still blocks.
        assert!(filter.blocks(&typed(&[KEY_A, KEY_S], 0.1)));
        assert!(!filter.blocks(&typed(&[KEY_A], 0.1)));
    }

    #[test]
    fn key_seen_up_counts_again() {
        let mut filter = HeldFilter::new();
        assert!(!filter.blocks(&typed(&[KEY_A], 30.0)));
        assert!(!filter.blocks(&typed(&[], 0.1)));
        assert_eq!(filter, HeldFilter::new());
        assert!(filter.blocks(&typed(&[KEY_A], 0.1)));
    }

    #[test]
    fn held_key_is_not_marked_stale_while_it_blocks() {
        let mut filter = HeldFilter::new();
        assert!(filter.blocks(&typed(&[KEY_A], 0.1)));
        assert!(filter.blocks(&typed(&[KEY_A], 1.0)));
        assert_eq!(filter, HeldFilter::new());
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
            let mut filter = HeldFilter::new();
            assert!(filter.blocks(&held), "{code}");
            // Modifiers are judged by their flag every time, never remembered.
            assert_eq!(filter, HeldFilter::new(), "{code}");
            // A different modifier's flag does not vouch for this key.
            let other = if flag == FLAG_SHIFT {
                FLAG_CTRL
            } else {
                FLAG_SHIFT
            };
            assert!(
                !blocks(HeldSnapshot {
                    flags: other,
                    ..held
                }),
                "{code}"
            );
            // Recent typing does not vouch for a modifier either.
            assert!(
                !blocks(HeldSnapshot {
                    flags: 0,
                    since_key_down: 0.0,
                    ..held
                }),
                "{code}"
            );
        }
    }

    #[test]
    fn caps_lock_never_blocks() {
        let mut filter = HeldFilter::new();
        assert!(!filter.blocks(&HeldSnapshot {
            flags: 1 << 16,
            ..typed(&[CAPS_LOCK], 0.0)
        }));
        assert_eq!(filter, HeldFilter::new());
    }

    #[test]
    fn mouse_button_always_blocks() {
        assert!(blocks(HeldSnapshot {
            button: true,
            ..keys(&[])
        }));
        // A button does not hide a stale key from the filter.
        let mut filter = HeldFilter::new();
        assert!(filter.blocks(&HeldSnapshot {
            button: true,
            ..keys(&[KEY_A])
        }));
        assert!(!filter.blocks(&typed(&[KEY_A], 0.1)));
    }

    #[test]
    fn real_key_blocks_next_to_a_stale_modifier() {
        assert!(blocks(typed(&[LEFT_SHIFT, KEY_A], 0.2)));
    }
}
