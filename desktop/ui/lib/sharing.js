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

// Scope of permitted text sharing, never an assertion of automatic delivery.
export function clipboardSummary(state) {
  if (!state?.clipboard) return "Checking clipboard status…";
  if (state.clipboard.paused) return "Sharing paused. Copies made while paused stay local when you resume.";
  const peers = (state.peers ?? []).map(p => ({ id: p.id, ...clipboardAccess(p) })).filter(p => p.connected);
  if (!peers.length) return "No paired device is connected.";
  const supported = peers.filter(p => p.text);
  if (!supported.length) return "No connected device supports clipboard text.";
  const allowed = supported.filter(p => p.outgoing);
  if (!allowed.length) return "No connected device has permission to receive text.";
  const names = allowed.slice(0, 2).map(p => deviceLabel(state, p.id)).join(", ");
  const more = allowed.length > 2 ? ` + ${allowed.length - 2} more` : "";
  return `Allowed to receive text · ${names}${more}`;
}
