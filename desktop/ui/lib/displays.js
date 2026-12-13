import { deviceLabel } from "./device-label.js";

// The engine numbers physical displays in layout.detected order. A monitor ID
// is unique only within its computer. Reserve the physical numbers first, then
// number saved positions so offline computers never displace a live display.
export function displayIndex(state, layout = state?.layout) {
  const local = state?.me?.id;
  const canonical = id => id === "self" ? local ?? "self" : id;
  const known = new Set([canonical("self"), ...(state?.peers ?? []).map(p => p.id),
    ...(state?.roster ?? []).map(p => p.id)]);
  const detected = new Map();
  const numbers = new Map();
  const key = (device, id) => `${canonical(device)}:${id}`;
  function add(device, id) {
    const k = key(device, id);
    if (!numbers.has(k)) numbers.set(k, numbers.size + 1);
  }
  for (const { device, monitors } of layout?.detected ?? []) {
    known.add(canonical(device));
    detected.set(canonical(device), new Set(monitors.map(m => m.id)));
    for (const m of monitors) add(device, m.id);
  }
  // A peer snapshot may arrive before its matching layout.
  for (const p of state?.peers ?? []) {
    if (p.online) for (const m of p.monitors ?? []) add(p.id, m.id);
  }
  const saved = layout?.doc?.devices ?? [];
  const unknown = device => !!local && Array.isArray(state.peers) && !known.has(canonical(device));
  const ordered = [...saved].sort((a, b) => Number(unknown(a.device)) - Number(unknown(b.device)));
  for (const d of ordered) for (const m of d.monitors) add(d.device, m.id);
  for (const m of layout?.doc?.unplaced_monitors ?? []) add(m.device, m.id);
  const unnamed = ordered.filter(d => unknown(d.device)).map(d => d.device);
  return {
    number: (device, id) => numbers.get(key(device, id)),
    name(device) {
      const fallback = canonical(device) === canonical("self") ? "This computer" :
        unnamed.length > 1 && unnamed.includes(device) ? `Saved computer ${unnamed.indexOf(device) + 1}` : "Saved computer";
      return deviceLabel(state, canonical(device), fallback);
    },
    unknown,
    missing(device, id) {
      if (unknown(device)) return true;
      const live = detected.get(canonical(device));
      // An empty list or an offline computer is not evidence of a removal.
      const connected = canonical(device) === canonical("self") ||
        state?.peers?.some(p => p.id === device && p.online);
      return !!(connected && live?.size && !live.has(id));
    },
  };
}
