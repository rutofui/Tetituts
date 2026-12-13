import { deviceLabel } from "./device-label.js";

// PeerView reports the last Hello, not a delivery receipt. Keep direction,
// reachability and advertised support separate, including older snapshots.
export function clipboardAccess(peer) {
  const has = name => !Array.isArray(peer.caps) || peer.caps.includes(name);
  return {
    connected: !!peer.online && !peer.pending_pair,
    outgoing: !!(peer.my_perms?.clip_read && peer.their_perms?.clip_write),
    incoming: !!(peer.their_perms?.clip_read && peer.my_perms?.clip_write),
    text: has("clip_text"),
    files: has("clip_files"),
    mesh: has("clip_mesh"),
  };
}

// The switch controls pausing. Who may receive text is a separate, live condition.
export function clipboardScope(state) {
  if (!state?.clipboard) return { kind: "unknown", summary: "Checking clipboard status…" };
  if (state.clipboard.paused) return {
    kind: "paused", summary: "Sharing paused. Copies made while paused stay local when you resume.",
  };
  const peers = (state.peers ?? []).map(p => ({ id: p.id, ...clipboardAccess(p) })).filter(p => p.connected);
  if (!peers.length) return { kind: "offline", summary: "No paired device is connected." };
  const supported = peers.filter(p => p.text);
  if (!supported.length) return { kind: "unsupported", summary: "No connected device supports clipboard text." };
  const allowed = supported.filter(p => p.outgoing);
  if (!allowed.length) return {
    kind: "blocked", summary: "No connected device has permission to receive text.",
    canReceive: supported.some(p => p.incoming),
  };
  const names = allowed.slice(0, 2).map(p => deviceLabel(state, p.id)).join(", ");
  const more = allowed.length > 2 ? ` + ${allowed.length - 2} more` : "";
  return { kind: "allowed", summary: `Allowed to receive text · ${names}${more}` };
}

export function clipboardSummary(state) {
  return clipboardScope(state).summary;
}
