// A connected device can also be in the controller's roster. Compare IDs,
// never positions in those lists, and keep the ID itself as the action target.
const devices = (state) => [state?.me, ...(state?.peers ?? []), ...(state?.roster ?? [])].filter(Boolean);
const clean = name => (name ?? "").replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, "").trim();
const key = (name) => clean(name).normalize("NFKC").toLowerCase().replace(/\s+/g, " ");

function code(all, id) {
  if (!id) return "";
  let length = 8;
  while (length < id.length && all.some((p) => p.id && p.id !== id && p.id.startsWith(id.slice(0, length)))) length += 4;
  return id.slice(0, length);
}

export function deviceCode(state, id) {
  return code(devices(state), id);
}

export function deviceLabel(state, id, fallbackName, route = []) {
  const all = devices(state);
  // Keep names recorded with a transfer, even for a sender outside our roster.
  for (const p of route) if (p?.device && p.name) all.unshift({ id: p.device, name: p.name });
  const device = id && all.find((p) => p.id === id);
  const name = clean(device ? device.name : fallbackName) || "Unnamed device";
  if (!id) return name;
  const match = key(name);
  const duplicate = all.some((p) => p.id && p.id !== id && key(p.name?.trim() || "Unnamed device") === match);
  return duplicate ? `${name} · ID ${code(all, id)}` : name;
}
