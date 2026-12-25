// Check layout replies before the editor uses them. These functions hold no state
// and never touch the DOM. `deviceKey` maps this computer's own ID to "self".
import { utf8Length } from "./validation.js";

const int32 = n => Number.isInteger(n) && n >= -2147483648 && n <= 2147483647;
const uint32 = n => Number.isInteger(n) && n >= 0 && n <= 4294967295;
const counter = n => Number.isSafeInteger(n) && n >= 0;
const peerId = id => typeof id === "string" && /^[0-9a-f]{64}$/.test(id);
const deviceRef = id => id === "self" || peerId(id);
const monitorRef = value => Array.isArray(value) && value.length === 2 && deviceRef(value[0]) && typeof value[1] === "string";
const sizePair = value => Array.isArray(value) && value.length === 2 && value.every(uint32);
function validConflict(c) {
  switch (c?.type) {
    case "overlap": return monitorRef(c.a) && monitorRef(c.b);
    case "monitor_resized": return monitorRef(c.monitor) && sizePair(c.was) && sizePair(c.now);
    case "monitor_unplaced": case "duplicate_monitor": case "invalid_rect": return monitorRef(c.monitor);
    case "device_unplaced": case "duplicate_device": return deviceRef(c.device);
    default: return typeof c?.type === "string" && c.type.length > 0;
  }
}

// The engine can place a newly detected monitor relative to the first
// matching screen on that computer. Resolve references without creating any
// routes in the editor. Only a backend response may supply a crossing.
export function routeScreens(doc, detected, conflicts, deviceKey) {
  const screens = new Map();
  const key = (device, id) => deviceKey(device) + ":" + id;
  const unplaced = new Set(doc.unplaced_monitors.map(m => key(m.device, m.id)));
  const sizes = new Map(conflicts.filter(c => c.type === "monitor_resized").map(c => [key(...c.monitor), c.now]));
  const live = new Map(detected.map(d => [deviceKey(d.device), d.monitors]));
  for (const d of doc.devices) {
    const current = live.get(deviceKey(d.device)) ?? [];
    const byId = new Map(current.map(m => [m.id, m]));
    let offset;
    for (const m of d.monitors) {
      const id = key(d.device, m.id);
      if (!m.id || screens.has(id)) continue;
      const [w, h] = sizes.get(id) ?? [m.w, m.h];
      const x = d.x + m.x, y = d.y + m.y;
      screens.set(id, { x, y, w, h });
      const found = byId.get(m.id);
      if (!offset && found?.w && found.h) offset = { x: x - found.x, y: y - found.y };
    }
    const origin = offset ?? d;
    for (const m of current) {
      const id = key(d.device, m.id);
      if (m.id && !screens.has(id) && !unplaced.has(id)) {
        screens.set(id, { x: origin.x + m.x, y: origin.y + m.y, w: m.w, h: m.h });
      }
    }
  }
  return ref => screens.get(key(...ref));
}

export function validPreview({ routes, conflicts }, doc, detected, deviceKey) {
  if (!Array.isArray(routes) || !Array.isArray(conflicts) || !conflicts.every(validConflict)) return false;
  if (!routes.length) return true;
  const screen = routeScreens(doc, detected, conflicts, deviceKey);
  return routes.every(r => {
    if (!monitorRef(r?.from) || !monitorRef(r.to) || deviceKey(r.from[0]) === deviceKey(r.to[0]) ||
        !Number.isSafeInteger(r.start) || !Number.isSafeInteger(r.end) || r.start >= r.end) return false;
    const a = screen(r.from), b = screen(r.to);
    if (!a?.w || !a.h || !b?.w || !b.h) return false;
    const within = (left, right) => left <= r.start && r.end <= right;
    const vertical = within(Math.max(a.y, b.y), Math.min(a.y + a.h, b.y + b.h));
    const horizontal = within(Math.max(a.x, b.x), Math.min(a.x + a.w, b.x + b.w));
    switch (r.side) {
      case "left": return a.x === b.x + b.w && vertical;
      case "right": return a.x + a.w === b.x && vertical;
      case "top": return a.y === b.y + b.h && horizontal;
      case "bottom": return a.y + a.h === b.y && horizontal;
      default: return false;
    }
  });
}

// Preserve legitimate conflicts such as zero-sized saved monitors. Check
// metadata before it can enter the next layout_apply as a revision or base.
const positioned = item => int32(item?.x) && int32(item.y);
const validScreens = (group, detected = false) => deviceRef(group?.device) && Array.isArray(group.monitors)
  && group.monitors.every(m => typeof m?.id === "string" && positioned(m) && uint32(m.w) && uint32(m.h)
    && (!detected || (utf8Length(m.id) <= 64 && uint32(m.scale_milli) && typeof m.primary === "boolean")));
const validSync = sync => sync == null || (counter(sync.revision) && counter(sync.updated_at_ms)
  && peerId(sync.origin) && (sync.auto === undefined || typeof sync.auto === "boolean"));
const validProfile = p => p == null || (counter(p.count) && typeof p.remembered === "boolean" && typeof p.restored === "boolean");
export function validLayout(view, deviceKey, fallbackDetected) {
  const doc = view?.doc;
  const detected = view?.detected === undefined ? fallbackDetected : view.detected;
  return doc?.version === 2 && validSync(doc.sync) && validProfile(view.profile)
    && Array.isArray(doc.devices) && doc.devices.every(d => positioned(d) && validScreens(d))
    && Array.isArray(doc.unplaced) && doc.unplaced.every(peerId)
    && Array.isArray(doc.unplaced_monitors)
    && doc.unplaced_monitors.every(m => deviceRef(m?.device) && typeof m.id === "string")
    && Array.isArray(detected) && detected.every(d => validScreens(d, true))
    && validPreview(view, doc, detected, deviceKey);
}
