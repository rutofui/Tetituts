/* Fixture-scale geometry only; production validation belongs to the Rust core. */
const Geometry = (() => {
  const overlap = (a, b) =>
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
  const collisions = (monitors) =>
    monitors.some((a, i) => monitors.slice(i + 1).some((b) => overlap(a, b)));
  const contacts = (monitors) => {
    const result = [];
    monitors.forEach((a, i) =>
      monitors.slice(i + 1).forEach((b) => {
        if (a.pc === b.pc || a.offline || b.offline) return;
        const top = Math.max(a.y, b.y),
          bottom = Math.min(a.y + a.h, b.y + b.h);
        const left = Math.max(a.x, b.x),
          right = Math.min(a.x + a.w, b.x + b.w);
        if ((a.x + a.w === b.x || b.x + b.w === a.x) && top < bottom)
          result.push({
            x1: a.x + a.w === b.x ? b.x : a.x,
            y1: top,
            x2: a.x + a.w === b.x ? b.x : a.x,
            y2: bottom,
          });
        if ((a.y + a.h === b.y || b.y + b.h === a.y) && left < right)
          result.push({
            x1: left,
            y1: a.y + a.h === b.y ? b.y : a.y,
            x2: right,
            y2: a.y + a.h === b.y ? b.y : a.y,
          });
      }),
    );
    return result;
  };
  // ponytail: nearest edge within 10 fixture units; revisit for real monitor scales.
  const snap = (monitors, pc) => {
    const moving = monitors.filter((m) => m.pc === pc),
      others = monitors.filter((m) => m.pc !== pc);
    let bestX = 11,
      bestY = 11;
    for (const a of moving)
      for (const b of others) {
        if (Math.max(a.y, b.y) < Math.min(a.y + a.h, b.y + b.h))
          for (const d of [b.x - (a.x + a.w), b.x + b.w - a.x])
            if (Math.abs(d) < Math.abs(bestX)) bestX = d;
        if (Math.max(a.x, b.x) < Math.min(a.x + a.w, b.x + b.w))
          for (const d of [b.y - (a.y + a.h), b.y + b.h - a.y])
            if (Math.abs(d) < Math.abs(bestY)) bestY = d;
      }
    if (Math.abs(bestX) <= 10 && Math.abs(bestX) <= Math.abs(bestY))
      moving.forEach((m) => (m.x += bestX));
    else if (Math.abs(bestY) <= 10) moving.forEach((m) => (m.y += bestY));
    return monitors;
  };
  const safeSnap = (monitors, pc, width, height) => {
    const candidate = snap(
      monitors.map((m) => ({ ...m })),
      pc,
    );
    const outside = candidate.some(
      (m) => m.x < 0 || m.y < 0 || m.x + m.w > width || m.y + m.h > height,
    );
    return outside || (!collisions(monitors) && collisions(candidate))
      ? monitors
      : candidate;
  };
  return { overlap, collisions, contacts, snap, safeSnap };
})();
if (typeof module !== "undefined") module.exports = Geometry;
