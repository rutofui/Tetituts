//! Some compositors report a crossing without identifying the barrier.
//! Use the last accepted portal zones, in the compositor's own coordinates.
use ashpd::desktop::input_capture::{ActivatedBarrier, Zones};
use tetituts::{layout::Rect, ports::Barrier};

/// Mutter 46–48 discards the EIS seat on Disable. The portal cannot
/// reconnect that seat within the same grant. Keep the physical edges
/// during a temporary suspension and reject crossings before routing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Desktop {
    Standard,
    LegacyMutter,
    PlasmaV1,
}

impl Desktop {
    fn for_gnome(version: &str) -> Self {
        match version
            .split('.')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
        {
            Some(46..=48) => Self::LegacyMutter,
            _ => Self::Standard,
        }
    }

    pub(super) async fn detect(ic: &ashpd::desktop::input_capture::InputCapture) -> Self {
        if ic.version() != 1 {
            return Self::Standard;
        }
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let has = |name| desktop.split(':').any(|d| d.eq_ignore_ascii_case(name));
        if has("KDE") || has("Plasma") {
            return Self::PlasmaV1;
        }
        if !has("GNOME") {
            return Self::Standard;
        }
        // Only query an existing Shell. This is optional even in a GNOME
        // session, and must neither start a service nor delay a broken bus.
        let read_version = async {
            let bus = zbus::fdo::DBusProxy::new(ic.connection()).await?;
            let owner = bus.get_name_owner("org.gnome.Shell".try_into()?).await?;
            let shell = zbus::Proxy::new(
                ic.connection(),
                owner,
                "/org/gnome/Shell",
                "org.gnome.Shell",
            )
            .await?;
            shell.get_property::<String>("ShellVersion").await
        };
        super::bounded(std::time::Duration::from_millis(400), async {
            read_version.await.map_err(std::io::Error::other)
        })
        .await
        .as_deref()
        .map(Self::for_gnome)
        .unwrap_or(Self::Standard)
    }
}

pub(super) struct Armed {
    zones: Vec<Rect>,
    barriers: Vec<Barrier>,
}

impl Armed {
    pub(super) fn new(zones: &Zones, barriers: &[Barrier]) -> Self {
        Self {
            zones: zones
                .regions()
                .iter()
                .map(|region| Rect {
                    x: i64::from(region.x_offset()),
                    y: i64::from(region.y_offset()),
                    width: i64::from(region.width()),
                    height: i64::from(region.height()),
                })
                .filter(|z| z.width > 0 && z.height > 0)
                .collect(),
            barriers: barriers.to_vec(),
        }
    }

    pub(super) fn matches(&self, next: &[Barrier]) -> bool {
        self.barriers == next
    }

    /// Omit or renumber a subset of the installed segments without asking
    /// older Mutter to disable and rebuild the EIS seat.
    pub(super) fn covers(&self, next: &[Barrier]) -> bool {
        next.len() <= self.barriers.len()
            && next.iter().all(|b| {
                super::machine::matching_id(b, &self.barriers).is_some()
                    && super::machine::matching_id(b, next).is_some()
            })
    }

    pub(super) fn current_id(&self, physical: u32, current: &[Barrier]) -> Option<u32> {
        let segment = self.barriers.iter().find(|b| b.id == physical)?;
        super::machine::matching_id(segment, current)
    }

    pub(super) fn resolve(
        &self,
        reported: Option<ActivatedBarrier>,
        position: Option<(f32, f32)>,
        desktop: Desktop,
    ) -> Option<u32> {
        match reported {
            Some(ActivatedBarrier::Barrier(id)) => return Some(id.get()),
            Some(ActivatedBarrier::UnknownBarrier) => {}
            // A missing ID normally means a non-barrier activation. The
            // Plasma 6.6 v1 portal omits it even on an actual edge crossing.
            None if desktop == Desktop::PlasmaV1 => {}
            None => return None,
        }
        let (x, y) = position?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        // A fast movement can overshoot the edge by many logical pixels.
        // Require a point outside *all* monitors and a single outward-facing
        // segment that covers the coordinate along that edge.
        let (x, y) = (x.floor() as i64, y.floor() as i64);
        if self
            .zones
            .iter()
            .any(|z| (z.x..z.x + z.width).contains(&x) && (z.y..z.y + z.height).contains(&y))
        {
            return None;
        }
        let mut candidates = self.barriers.iter().filter(|b| {
            let (x1, x2) = (i64::from(b.x1), i64::from(b.x2));
            let (y1, y2) = (i64::from(b.y1), i64::from(b.y2));
            self.zones.iter().any(|z| {
                (x1 == x2
                    && (y1.min(y2)..=y1.max(y2)).contains(&y)
                    && (z.y..z.y + z.height).contains(&y)
                    && ((x1 == z.x && x < x1) || (x1 == z.x + z.width && x >= x1)))
                    || (y1 == y2
                        && (x1.min(x2)..=x1.max(x2)).contains(&x)
                        && (z.x..z.x + z.width).contains(&x)
                        && ((y1 == z.y && y < y1) || (y1 == z.y + z.height && y >= y1)))
            })
        });
        let id = candidates.next()?.id;
        candidates.next().is_none().then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    #[test]
    fn retained_physical_edges_never_reuse_ids_for_a_different_destination() {
        let installed = desk();
        let mut lower = installed.barriers[1];
        lower.id = installed.barriers[0].id;
        assert!(installed.covers(&[lower]));
        assert!(installed.covers(&[]));
        assert!(installed.covers(&installed.barriers));
        assert_eq!(installed.current_id(5, &[lower]), None);
        assert_eq!(installed.current_id(6, &[lower]), Some(5));
        assert_eq!(installed.current_id(6, &[]), None);
        assert_eq!(installed.current_id(44, &[lower]), None);
        let duplicate = Barrier { id: 3, ..lower };
        assert!(!installed.covers(&[lower, duplicate]));
        assert_eq!(installed.current_id(6, &[lower, duplicate]), None);
        lower.y1 += 1;
        assert!(!installed.covers(&[lower]));
        assert_eq!(installed.current_id(6, &[lower]), None);
    }

    #[test]
    fn only_the_affected_mutter_releases_keep_their_eis_seat() {
        for version in ["46", "46.2", "47.1", "48.8"] {
            assert!(Desktop::for_gnome(version) == Desktop::LegacyMutter);
        }
        for version in ["45.2", "49.0", "50.1", "", "unknown"] {
            assert!(Desktop::for_gnome(version) == Desktop::Standard);
        }
    }

    fn desk() -> Armed {
        Armed {
            zones: vec![Rect {
                x: -160,
                y: -20,
                width: 1600,
                height: 920,
            }],
            barriers: vec![
                Barrier {
                    id: 5,
                    x1: 1440,
                    y1: 0,
                    x2: 1440,
                    y2: 449,
                },
                Barrier {
                    id: 6,
                    x1: 1440,
                    y1: 450,
                    x2: 1440,
                    y2: 899,
                },
                Barrier {
                    id: 7,
                    x1: -160,
                    y1: -20,
                    x2: -160,
                    y2: 899,
                },
                Barrier {
                    id: 8,
                    x1: -160,
                    y1: -20,
                    x2: 1439,
                    y2: -20,
                },
                Barrier {
                    id: 9,
                    x1: -160,
                    y1: 900,
                    x2: 1439,
                    y2: 900,
                },
            ],
        }
    }

    #[test]
    fn plasma_without_id_requires_a_single_exterior_crossing() {
        let desk = desk();
        // Recorded Plasma 6.6 activation after a 15 px motion at x=1439.
        let pos = Some((1454.0, 450.0));
        assert_eq!(desk.resolve(None, pos, Desktop::PlasmaV1), Some(6));
        assert_eq!(desk.resolve(None, pos, Desktop::Standard), None);
        assert_eq!(
            desk.resolve(
                Some(ActivatedBarrier::UnknownBarrier),
                pos,
                Desktop::Standard
            ),
            Some(6)
        );
        assert_eq!(
            desk.resolve(None, Some((1440.0, 449.75)), Desktop::PlasmaV1),
            Some(5)
        );
        assert_eq!(
            desk.resolve(None, Some((-160.1, 15.0)), Desktop::PlasmaV1),
            Some(7)
        );
        assert_eq!(
            desk.resolve(None, Some((-120.0, -32.0)), Desktop::PlasmaV1),
            Some(8)
        );
        assert_eq!(
            desk.resolve(None, Some((1439.25, 901.0)), Desktop::PlasmaV1),
            Some(9)
        );
        for p in [
            (1439.5, 450.0),
            (1454.0, -15.0),
            (1480.0, 902.0),
            (f32::NAN, 0.0),
            (0.0, f32::INFINITY),
        ] {
            assert_eq!(desk.resolve(None, Some(p), Desktop::PlasmaV1), None);
        }
        assert_eq!(desk.resolve(None, None, Desktop::PlasmaV1), None);
        let explicit = ActivatedBarrier::Barrier(NonZeroU32::new(5).unwrap());
        assert_eq!(
            desk.resolve(Some(explicit), None, Desktop::Standard),
            Some(5)
        );
    }

    #[test]
    fn never_guess_between_monitors_or_across_overlapping_segments() {
        let mut desk = desk();
        let pos = Some((1454.0, 450.0));
        desk.zones.push(Rect {
            x: 1440,
            y: 0,
            width: 1920,
            height: 1080,
        });
        assert_eq!(desk.resolve(None, pos, Desktop::PlasmaV1), None);
        desk.zones.pop();
        desk.barriers.push(Barrier {
            id: 10,
            x1: 1440,
            y1: 800,
            x2: 1440,
            y2: 0,
        });
        assert_eq!(desk.resolve(None, pos, Desktop::PlasmaV1), None);
        desk.zones.clear();
        assert_eq!(desk.resolve(None, pos, Desktop::PlasmaV1), None);
    }
}
