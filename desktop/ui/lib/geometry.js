// Geometri murni editor tata letak: benturan, snap visual, model tampilan.
// Tanpa DOM, tanpa impor, tanpa kontak/rute antar-perangkat (rute selalu dari backend).
// Persegi = { x, y, w, h }; monitor editor = { device, id, x, y, w, h }. Tepi bersentuhan BUKAN tumpang tindih.

export const overlap = (a, b) =>
  a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

// Monitor satu device boleh bertumpuk (cermin); hanya device berbeda yang dihitung.
export const collisions = (rects) =>
  rects.some((a, i) =>
    rects.some((b, j) => j > i && a.device !== b.device && overlap(a, b)),
  );

export const globalRects = (doc) =>
  doc.devices.flatMap((d) =>
    d.monitors.map((m) => ({
      device: d.device,
      id: m.id,
      x: d.x + m.x,
      y: d.y + m.y,
      w: m.w,
      h: m.h,
    })),
  );

export function bounds(rects) {
  if (!rects.length) return null;
  const x = Math.min(...rects.map((r) => r.x));
  const y = Math.min(...rects.map((r) => r.y));
  return {
    x,
    y,
    w: Math.max(...rects.map((r) => r.x + r.w)) - x,
    h: Math.max(...rects.map((r) => r.y + r.h)) - y,
  };
}

export const moveDevice = (rects, device, dx, dy) =>
  rects.map((r) =>
    r.device === device ? { ...r, x: r.x + dx, y: r.y + dy } : { ...r },
  );

// Geser terkecil kelompok `device` agar tepinya menempel tepi kelompok lain (|d| <= threshold, satuan logis).
// Tidak pernah menimbulkan benturan baru: tepi tiap pasangan yang bertumpang di sumbu tegak lurus adalah
// kandidat, jadi |d| terpilih tidak melebihi celah mana pun (fuzz 300.000 kasus, review WS-51).
export function snap(rects, device, threshold, direction = null) {
  const moving = rects.filter((r) => r.device === device);
  const others = rects.filter((r) => r.device !== device);
  // Saat memakai panah, hanya tepi di depan gerakan yang dapat menghentikannya.
  const gaps = (near, far, axis) => {
    if (!direction) return [near, far];
    if (direction[axis] > 0 && near >= 0) return [near];
    if (direction[axis] < 0 && far <= 0) return [far];
    return [];
  };
  let bestX = Infinity;
  let bestY = Infinity;
  for (const a of moving)
    for (const b of others) {
      if (Math.max(a.y, b.y) < Math.min(a.y + a.h, b.y + b.h))
        for (const d of gaps(b.x - (a.x + a.w), b.x + b.w - a.x, 0))
          if (Math.abs(d) < Math.abs(bestX)) bestX = d;
      if (Math.max(a.x, b.x) < Math.min(a.x + a.w, b.x + b.w))
        for (const d of gaps(b.y - (a.y + a.h), b.y + b.h - a.y, 1))
          if (Math.abs(d) < Math.abs(bestY)) bestY = d;
    }
  if (Math.abs(bestX) <= threshold && Math.abs(bestX) <= Math.abs(bestY))
    return { dx: bestX, dy: 0 };
  if (Math.abs(bestY) <= threshold) return { dx: 0, dy: bestY };
  return { dx: 0, dy: 0 };
}

// Skala otomatis tanpa batas tetap; `rectsOrBounds` = array persegi atau satu {x,y,w,h}.
export function fitView(rectsOrBounds, viewport, padding) {
  const b = Array.isArray(rectsOrBounds) ? bounds(rectsOrBounds) : rectsOrBounds;
  if (!b) return { scale: 1, ox: padding, oy: padding, bx: 0, by: 0 };
  const scale = Math.max(
    Math.min(
      (viewport.w - 2 * padding) / Math.max(b.w, 1),
      (viewport.h - 2 * padding) / Math.max(b.h, 1),
    ),
    1e-6,
  );
  return {
    scale,
    ox: (viewport.w - b.w * scale) / 2,
    oy: (viewport.h - b.h * scale) / 2,
    bx: b.x,
    by: b.y,
  };
}

export const toView = (r, v) => ({
  x: v.ox + (r.x - v.bx) * v.scale,
  y: v.oy + (r.y - v.by) * v.scale,
  w: r.w * v.scale,
  h: r.h * v.scale,
});

export const toLogical = (dxView, dyView, v) => ({
  dx: Math.round(dxView / v.scale),
  dy: Math.round(dyView / v.scale),
});
