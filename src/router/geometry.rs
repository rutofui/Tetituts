//! Koordinat OS dan tata letak, lintasan antarmonitor, serta barrier capture.

use super::*;

fn os_rect(m: &MonitorInfo) -> Rect {
    Rect {
        x: i64::from(m.x),
        y: i64::from(m.y),
        width: i64::from(m.w),
        height: i64::from(m.h),
    }
}

pub(super) fn contains(r: &Rect, p: Pt) -> bool {
    p.0 >= r.x && p.0 < r.x + r.width && p.1 >= r.y && p.1 < r.y + r.height
}

pub(super) fn clamp_into(r: &Rect, p: Pt) -> Pt {
    (
        p.0.clamp(r.x, r.x + r.width - 1),
        p.1.clamp(r.y, r.y + r.height - 1),
    )
}

fn dist2(a: Pt, b: Pt) -> i128 {
    let dx = i128::from(a.0 - b.0);
    let dy = i128::from(a.1 - b.1);
    dx * dx + dy * dy
}

pub(super) fn nearest_surface(surfaces: &[Surface], point: Pt) -> Option<(Pt, &Surface)> {
    surfaces
        .iter()
        .map(|s| (clamp_into(&s.rect, point), s))
        .min_by_key(|(clamped, _)| dist2(*clamped, point))
}

impl LocalMon {
    pub(super) fn layout_point(&self, x: i32, y: i32) -> Pt {
        (i64::from(x) + self.tx, i64::from(y) + self.ty)
    }
}

pub(super) fn on_edge(edge: &DirectedEdge, point: Pt) -> bool {
    let seg = edge.segment();
    at_boundary(edge.side(), edge.boundary(), point)
        && (seg.start..seg.end).contains(&along(edge.side(), point))
}

fn at_boundary(side: Side, boundary: i64, g: Pt) -> bool {
    match side {
        Side::Right => g.0 >= boundary - 1,
        Side::Left => g.0 <= boundary,
        Side::Bottom => g.1 >= boundary - 1,
        Side::Top => g.1 <= boundary,
    }
}

pub(super) fn along(side: Side, g: Pt) -> i64 {
    match side {
        Side::Left | Side::Right => g.1,
        Side::Top | Side::Bottom => g.0,
    }
}

pub(super) fn outward(side: Side, d: Pt) -> i64 {
    match side {
        Side::Right => d.0,
        Side::Left => -d.0,
        Side::Bottom => d.1,
        Side::Top => -d.1,
    }
}

pub(super) fn norm_in(r: &Rect, p: Pt) -> (u16, u16) {
    let conv = |c: i64, origin: i64, span: i64| {
        let local = (c - origin).clamp(0, i64::from(i32::MAX)) as i32;
        normalize(local, span.clamp(0, i64::from(u32::MAX)) as u32)
    };
    (conv(p.0, r.x, r.width), conv(p.1, r.y, r.height))
}

pub(super) fn to_i32(v: i64) -> Option<i32> {
    i32::try_from(v).ok()
}

impl Router {
    fn rect_of(&self, id: &MonitorId) -> Option<Rect> {
        self.geometry
            .as_ref()?
            .monitors()
            .iter()
            .find(|m| &m.id == id)
            .and_then(|m| m.rect)
    }

    fn local_mon(&self, info: &MonitorInfo) -> Option<LocalMon> {
        let id = MonitorId {
            device: self.self_hex.clone(),
            monitor: info.id.clone(),
        };
        let rect = self.rect_of(&id)?;
        Some(LocalMon {
            rect,
            tx: rect.x - i64::from(info.x),
            ty: rect.y - i64::from(info.y),
        })
    }

    fn monitor_at(&self, x: i32, y: i32) -> Option<&MonitorInfo> {
        let point = (i64::from(x), i64::from(y));
        self.local_monitors
            .iter()
            .find(|m| contains(&os_rect(m), point))
    }

    pub(super) fn local_monitor_at(&self, x: i32, y: i32) -> Option<LocalMon> {
        self.local_mon(self.monitor_at(x, y)?)
    }

    pub(super) fn local_monitor_for_rect(&self, rect: Rect) -> Option<LocalMon> {
        self.local_monitors
            .iter()
            .filter_map(|m| self.local_mon(m))
            .find(|lm| lm.rect == rect)
    }

    fn monitor_index(&self, dev: &DeviceId, monitor: &str) -> Option<u16> {
        let pos = self
            .peer_monitors
            .get(dev)?
            .iter()
            .position(|m| m.id == monitor)?;
        u16::try_from(pos).ok()
    }

    /// Monitor tujuan yang online, tertempatkan, dan dikenal peer; cermin
    /// (persegi sama) digabung.
    pub(super) fn peer_surfaces(&self, peer: DeviceId) -> Vec<Surface> {
        let Some(geo) = self.geometry.as_ref() else {
            return Vec::new();
        };
        let hex = hexid::encode(&peer);
        let mut out: Vec<Surface> = Vec::new();
        for m in geo.monitors() {
            if m.id.device != hex || m.availability != Availability::Online {
                continue;
            }
            let Some(rect) = m.rect else { continue };
            let Some(index) = self.monitor_index(&peer, &m.id.monitor) else {
                continue;
            };
            if out.iter().any(|s| s.rect == rect) {
                continue;
            }
            out.push(Surface { rect, index });
        }
        out
    }

    pub(super) fn rebuild_edges(&mut self) {
        self.edges.clear();
        let Some(geo) = self.geometry.as_ref() else {
            return;
        };
        for e in geo.routes() {
            let (Some(src_rect), Some(dst_rect)) = (
                geo.monitors()
                    .iter()
                    .find(|m| &m.id == e.source())
                    .and_then(|m| m.rect),
                geo.monitors()
                    .iter()
                    .find(|m| &m.id == e.destination())
                    .and_then(|m| m.rect),
            ) else {
                continue;
            };
            let Ok(dst_dev) = hexid::decode::<32>(&e.destination().device) else {
                continue;
            };
            self.edges.push(Edge {
                edge: e.clone(),
                src_dev: e.source().device.clone(),
                src_rect,
                dst_dev,
                dst_rect,
            });
        }
    }

    /// Tujuan lintas lewat `e` pada posisi `pos` sepanjang tepi, atau `None`
    /// bila tak dapat dialamatkan (peer offline, monitor tak dikenal, di luar segmen).
    pub(super) fn edge_target(&self, e: &Edge, pos: i64) -> Option<Target> {
        let p = e.edge.entry_point(pos)?;
        if e.dst_dev == self.self_id {
            let info = self
                .local_monitors
                .iter()
                .find(|m| m.id == e.edge.destination().monitor)?;
            let x = i64::from(info.x) + p.x.clamp(0, i64::from(info.w).max(1) - 1);
            let y = i64::from(info.y) + p.y.clamp(0, i64::from(info.h).max(1) - 1);
            return Some(Target::Local {
                at: (to_i32(x)?, to_i32(y)?),
            });
        }
        if !self.reachable(&e.dst_dev)
            || self
                .monitor_index(&e.dst_dev, &e.edge.destination().monitor)
                .is_none()
        {
            return None;
        }
        Some(Target::Peer {
            to: e.dst_dev,
            cursor: (e.dst_rect.x + p.x, e.dst_rect.y + p.y),
        })
    }

    // ------------------------------------------------------------- barriers

    fn compute_barriers(&self) -> (Vec<Barrier>, Vec<usize>) {
        let mut list = Vec::new();
        let mut map = Vec::new();
        if self.method != Method::Barriers || self.barriers_suspended {
            return (list, map);
        }
        for (i, e) in self.edges.iter().enumerate() {
            if e.src_dev != self.self_hex {
                continue;
            }
            // A move to another local display belongs to the compositor.
            if e.dst_dev == self.self_id
                || !self.reachable(&e.dst_dev)
                || self
                    .monitor_index(&e.dst_dev, &e.edge.destination().monitor)
                    .is_none()
            {
                continue;
            }
            let Some(lm) = self.local_monitor_for_rect(e.src_rect) else {
                continue;
            };
            let side = e.edge.side();
            let vertical = matches!(side, Side::Left | Side::Right);
            let seg = e.edge.segment();
            let (normal, along) = if vertical {
                (lm.tx, lm.ty)
            } else {
                (lm.ty, lm.tx)
            };
            // Portal barriers lie on the left/top of the named pixel. The
            // normal coordinate is the boundary itself on all four sides.
            // Only the segment's second endpoint needs to be inclusive.
            let boundary = e.edge.boundary() - normal;
            let Some(b) = to_i32(boundary) else { continue };
            let outside = if matches!(side, Side::Left | Side::Top) {
                boundary - 1
            } else {
                boundary
            };
            let mut spans = vec![(seg.start - along, seg.end - along)];
            for m in &self.local_monitors {
                let r = os_rect(m);
                let (x, y, w, h) = if vertical {
                    (r.x, r.y, r.width, r.height)
                } else {
                    (r.y, r.x, r.height, r.width)
                };
                if !(x..x + w).contains(&outside) || h == 0 {
                    continue;
                }
                // Only exposed parts of the real desktop perimeter can
                // receive an InputCapture barrier, even if a second local
                // display isn't in the user's shared layout.
                spans = spans
                    .into_iter()
                    .flat_map(|(a, b)| [(a, b.min(y)), (a.max(y + h), b)])
                    .filter(|(a, b)| a < b)
                    .collect();
            }
            for (start, end) in spans {
                let (Some(a), Some(z)) = (to_i32(start), to_i32(end - 1)) else {
                    continue;
                };
                let (x1, y1, x2, y2) = if vertical { (b, a, b, z) } else { (a, b, z, b) };
                list.push(Barrier {
                    id: list.len() as u32 + 1,
                    x1,
                    y1,
                    x2,
                    y2,
                });
                map.push(i);
            }
        }
        (list, map)
    }

    /// A locked session must not grab the pointer, even briefly. Keep tracking
    /// layout changes while paused and install only the current edges on resume.
    #[cfg(feature = "net")]
    pub(crate) fn suspend_barriers(&mut self, suspend: bool) -> Vec<RouterOut> {
        let mut out = Vec::new();
        if self.barriers_suspended != suspend {
            self.barriers_suspended = suspend;
            self.apply_barriers(false, &mut out);
        }
        out
    }

    pub(super) fn apply_barriers(&mut self, force: bool, out: &mut Vec<RouterOut>) {
        if self.method != Method::Barriers {
            return;
        }
        let (list, map) = self.compute_barriers();
        if !force && list == self.barriers_cur {
            self.barrier_edges = map;
            return;
        }
        self.barrier_rev = self.barrier_rev.wrapping_add(1);
        self.barriers_cur = list.clone();
        self.barrier_edges = map;
        out.push(RouterOut::SetBarriers {
            rev: self.barrier_rev,
            barriers: list,
        });
    }

    pub(super) fn local_start(&self) -> Option<(Rect, Pt)> {
        let pos = self.home.or(self.last_pos);
        let info = pos
            .and_then(|(x, y)| self.monitor_at(x, y))
            .or_else(|| self.local_monitors.iter().find(|m| m.primary))
            .or_else(|| self.local_monitors.first())?;
        let mon = os_rect(info);
        let cursor = pos
            .map(|(x, y)| (i64::from(x), i64::from(y)))
            .filter(|&p| contains(&mon, p))
            .unwrap_or((mon.x + mon.width / 2, mon.y + mon.height / 2));
        Some((mon, cursor))
    }
}
