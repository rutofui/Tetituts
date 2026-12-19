import { deviceLabel } from "./device-label.js";

// PeerView reports the last Hello, not a delivery receipt. Keep direction,
// reachability and advertised support separate, including older snapshots.
const supports = (caps, name) => !Array.isArray(caps) || caps.includes(name);

export function clipboardAccess(peer, localCaps) {
  const text = supports(localCaps, "clip_text");
  const files = supports(localCaps, "clip_files");
  return {
    connected: !!peer.online && !peer.pending_pair,
    outgoing: !!(peer.my_perms?.clip_read && peer.their_perms?.clip_write),
    incoming: !!(peer.their_perms?.clip_read && peer.my_perms?.clip_write),
    local: text || files,
    text: text && supports(peer.caps, "clip_text"),
    files: files && supports(peer.caps, "clip_files"),
    mesh: supports(localCaps, "clip_mesh") && supports(peer.caps, "clip_mesh"),
  };
}

// The switch controls pausing. Who may receive text is a separate, live condition.
export function clipboardScope(state) {
  if (!state?.clipboard) return { kind: "unknown", summary: "Checking clipboard status…" };
  if (state.clipboard.paused) return {
    kind: "paused", summary: "Sharing paused. Copies made while paused stay local when you resume.",
  };
  const caps = state.backends?.caps;
  if (!supports(caps, "clip_text")) {
    const help = state.backends.session === "wayland" ? " Check Wayland access in Settings." : "";
    return { kind: "unsupported", summary: `Text sharing is unavailable on this computer.${help}` };
  }
  const peers = (state.peers ?? []).map(p => ({ id: p.id, ...clipboardAccess(p, caps) })).filter(p => p.connected);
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

export function sharingName(state, id, origin) {
  return deviceLabel(state, id, `device ${String(id ?? "").slice(0, 8)}`, [origin]);
}

export function routeName(state, peer, other) {
  return peer?.name && deviceLabel(state, peer.device, peer.name, [peer, other]);
}

// Only the controller can relay a file offer. Prefer an online direct route
// even when a relay route is also advertised for that device.
export function fileRecipients(state) {
  const nameOf = id => sharingName(state, id);
  if (!state) return [];
  // An offline peer may still have a usable route via the controller.
  const roster = state.me?.controller ? [] : state.roster ?? [];
  const relayIds = new Set(roster.map((r) => r.id));
  const direct = (state.peers ?? []).filter((p) => p.online || !relayIds.has(p.id)).map((p) => {
    const name = nameOf(p.id);
    const fix = p.online && !p.my_perms?.files_send;
    let why = null;
    if (p.pending_pair) why = "finish pairing first";
    else if (!p.online) why = "device disconnected";
    else if (fix) why = `Please allow this computer to send files to ${name}.`;
    else if (p.their_perms?.files_receive === false || (Array.isArray(p.caps) && !p.caps.includes("file_receive"))) {
      why = "this device is not accepting files";
    }
    return { id: p.id, name, label: p.receive_label, why, fix: fix && !p.pending_pair, connect: !p.online || !!p.pending_pair };
  });
  if (state.me?.controller) return direct;

  // The engine sends to connected peers directly, even if neither controls input.
  const directIds = new Set(direct.map((p) => p.id));
  const relayed = roster.filter((r) => !directIds.has(r.id)).map((r) => ({
    id: r.id, name: nameOf(r.id), label: r.receive_label, relayed: true,
    ...(r.via && { via: { ...r.via }, controller: nameOf(r.via.controller) }),
    why: !r.files_receive ? "this device is not accepting files on this route" : null,
  }));
  return direct.concat(relayed);
}
