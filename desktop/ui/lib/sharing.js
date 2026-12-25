import { connectionIssue, connectionState, deviceLabel } from "./device-label.js";
import { isOngoing, isTerminal } from "./transfers.js";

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
  if (state.session_blocked) return {
    kind: "suspended", summary: "Sharing is paused until the system confirms this desktop is active and unlocked. New copies stay local.",
  };
  if (state.clipboard.paused) return {
    kind: "paused", summary: "Sharing paused. Copies made while paused stay local when you resume.",
  };
  const caps = state.backends?.caps;
  if (!supports(caps, "clip_text")) {
    const help = state.backends.session === "wayland" ? " Check Wayland access in Settings." : "";
    return { kind: "unsupported", summary: `Text sharing is unavailable on this computer.${help}` };
  }
  const peers = (state.peers ?? []).map(p => ({ id: p.id, ...clipboardAccess(p, caps) })).filter(p => p.connected);
  if (!peers.length) {
    if (state.peers?.some(p => connectionState(p) === "connecting")) {
      return { kind: "connecting", summary: "Connecting… New copies stay local until a computer is ready." };
    }
    return { kind: "offline", summary: "No paired computer is connected." };
  }
  const supported = peers.filter(p => p.text);
  if (!supported.length) return { kind: "unsupported", summary: "No connected computer supports clipboard text." };
  // Describe each pair of grants separately. An outbound grant for B and
  // an inbound grant for C must never look like two-way access to either.
  const both = supported.filter(p => p.outgoing && p.incoming);
  const send = supported.filter(p => p.outgoing && !p.incoming);
  const receive = supported.filter(p => !p.outgoing && p.incoming);
  if (!both.length && !send.length && !receive.length) return {
    kind: "blocked", summary: "No text access. Review access on both computers.", review: true,
  };
  const local = deviceLabel(state, state.me?.id);
  const lines = [];
  function direction(group, label, arrow) {
    if (!group.length) return;
    const names = group.slice(0, 2).map(p => deviceLabel(state, p.id)).join(", ");
    const more = group.length > 2 ? ` + ${group.length - 2} more` : "";
    lines.push(`${label} · ${local} ${arrow} ${names}${more}`);
  }
  direction(both, "Both ways", "↔");
  direction(send, "Send only", "→");
  direction(receive, "Receive only", "←");
  const limited = supported.some(p => (p.outgoing || p.incoming) && !p.mesh);
  if (limited) lines.push("Automatic text sharing may require an update. Check both computers.");
  return {
    kind: both.length || send.length ? "allowed" : "receive",
    summary: lines.join("\n"),
    automatic: supported.some(p => p.outgoing && p.mesh),
    review: limited || both.length !== supported.length || both.length > 2,
  };
}

export function clipboardSummary(state) {
  return clipboardScope(state).summary;
}

export function sharingName(state, id, origin) {
  return deviceLabel(state, id, `computer ${String(id ?? "").slice(0, 8)}`, [origin]);
}

export function routeName(state, peer, other) {
  return peer?.name && deviceLabel(state, peer.device, peer.name, [peer, other]);
}

// The connection can terminate at a controller. Only name a direct
// sender or final recipient when this transfer identifies it.
export function transferDirection(state, t) {
  const source = t.origin?.device !== t.peer ? t.origin : null;
  const peer = sharingName(state, t.peer, source);
  const other = t.counterparty;
  const done = t.state?.type === "done";
  const stopped = !done && isTerminal(t);
  if (!other) {
    // Older snapshots only carry the connection and, sometimes, the origin.
    if (t.direction !== "receive") return `${done ? "Sent" : stopped ? "Transfer" : "Sending"} via ${peer}`;
    const verb = done ? "Received" : stopped ? "Transfer" : "Receiving";
    if (t.origin?.device === t.peer) return `${verb} from ${peer}`;
    return `${verb} via ${peer}` + (source?.name ? `, from ${routeName(state, source)}` : "");
  }
  const name = other === t.peer ? peer : sharingName(state, other, source);
  if (t.relay && t.direction === "send") {
    const verb = done ? "Forwarded" : stopped ? "Transfer" : "Forwarding";
    return `${verb} from ${peer} to ${name}`;
  }
  const via = other === t.peer ? "" : ` via ${peer}`;
  if (t.direction === "receive") {
    const verb = done ? "Received" : stopped ? "Transfer" : "Receiving";
    return `${verb} from ${name}${via}`;
  }
  const verb = done ? "Sent" : stopped ? "Transfer" : "Sending";
  return `${verb} to ${name}${via}`;
}

// One line for every other view. Totals are only combined when each transfer
// reports its size, so the percentage never jumps back as files are counted.
export function ongoingTransfers(state, transfers) {
  const list = (transfers ?? []).filter(isOngoing);
  if (!state || !list.length) return null;
  const sized = list.every(t => Number.isFinite(t.total) && t.total > 0 && Number.isFinite(t.done) && t.done >= 0);
  const sum = key => list.reduce((n, t) => n + Math.min(t[key], t.total), 0);
  const percent = sized ? Math.floor(100 * sum("done") / sum("total")) : null;
  const [first] = list;
  const phase = list.length > 1 ? "" : { offered: "Waiting for an answer", suspended: "Disconnected" }[first.state.type];
  return {
    count: list.length, offer: first.offer, percent,
    text: list.length > 1 ? `${list.length} transfers in progress` : transferDirection(state, first),
    note: phase || (percent === null ? "" : `${percent}%`),
  };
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
    // A disconnected peer may still carry the last session's folder and
    // permissions. Wait for a fresh hello before offering either for review.
    const issue = connectionIssue(p);
    if (issue) return { id: p.id, name, why: issue, connect: true, connecting: connectionState(p) === "connecting" };
    const fix = !p.my_perms?.files_send;
    let why = null;
    if (fix) why = `Please allow this computer to send files to ${name}.`;
    else if (p.their_perms?.files_receive === false || (Array.isArray(p.caps) && !p.caps.includes("file_receive"))) {
      why = "that computer is not accepting files";
    }
    return { id: p.id, name, label: p.receive_label, ...(p.session && { session: p.session }), why, fix };
  });
  if (state.me?.controller) return direct;

  // The engine sends to connected peers directly, even if neither controls input.
  const directIds = new Set(direct.map((p) => p.id));
  const relayed = roster.filter((r) => !directIds.has(r.id)).map((r) => ({
    id: r.id, name: nameOf(r.id), label: r.receive_label, relayed: true,
    ...(r.via && { via: { ...r.via }, controller: nameOf(r.via.controller) }),
    why: !r.files_receive ? "that computer is not accepting files on this route" : null,
  }));
  return direct.concat(relayed);
}
