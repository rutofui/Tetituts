import { globalRects } from "./geometry.js";
import { localOs } from "./support.js";
import { sessionView, sharedPointerEnabled } from "./session.js";
import { deviceLabel } from "./device-label.js";

const idOf = (s, id) => id === "self" ? s.me.id : id;
// Only the applied layout can supply edge hints. Manual control can still
// work without a direct crossing, including with an isolated display.
export function crossing(s, target, source = s.me.id) {
  const route = s.layout?.routes?.find(r => idOf(s, r.from[0]) === source &&
    idOf(s, r.to[0]) === target && r.end > r.start);
  if (!route || !s.layout.doc?.devices) return "";
  const displays = s.layout.detected?.find(d => idOf(s, d.device) === source)?.monitors;
  const index = displays?.findIndex(m => m.id === route.from[1]) ?? -1;
  if (index < 0) return "";
  const rect = globalRects(s.layout.doc).find(r => r.id === route.from[1] && idOf(s, r.device) === source);
  if (!rect) return "";
  const vertical = ["left", "right"].includes(route.side);
  const pos = vertical ? rect.y : rect.x;
  const size = vertical ? rect.h : rect.w;
  if (size <= 0 || route.start < pos || route.end > pos + size) return "";
  const part = route.start > pos || route.end < pos + size;
  const mid = Math.round(((route.start + route.end) / 2 - pos) * 100 / size);
  const position = part ? `, about ${mid}% ${vertical ? "from the top" : "from the left"}` : "";
  return `Try moving across the ${route.side} edge of Display ${index + 1}${position}.`;
}

// An explicit switch has different prerequisites than crossing a screen edge.
export function showControl(state, peer, os) {
  return !!peer?.online && !!state?.me?.id && !state.session_blocked &&
    !state.controlled_by?.peer && !state.shared_controllers?.length && !state.pointer_on &&
    !sharedPointerEnabled(state, os) && ["local", "remote"].includes(state.focus?.mode) &&
    !(state?.focus?.mode === "remote" && state.focus.peer === peer.id);
}

// Capture and injection are independent. A Mac that only receives input
// can leave Input Monitoring off. Shared pointer uses both adapters.
export function macInputRoles(state) {
  const shared = !!state?.settings?.shared_pointer;
  const peers = state?.peers ?? [];
  return {
    source: shared || !!state?.me?.controller || peers.some(p => p.my_perms?.files_send &&
      (p.options?.files?.edge_send || p.options?.files?.cross_screen)),
    target: shared || peers.some(p => p.my_perms?.control ||
      (p.my_perms?.files_receive && p.options?.files?.allow_drop)),
  };
}

export function macInputNeeds(perms, { source, target }) {
  const missing = key => ["denied", "not_determined"].includes(perms?.[key]);
  const accessibility = ((source || target) && missing("accessibility")) || (target && missing("post_events"));
  const monitoring = source && missing("listen_events");
  const label = [accessibility && "Accessibility", monitoring && "Input Monitoring"].filter(Boolean).join(" and ");
  return { accessibility, monitoring, label };
}

export function missingControlPermission(state, os = localOs()) {
  if (os !== "macos" || !state?.me?.controller) return "";
  return macInputNeeds(state.os_permissions, { source: true, target: false }).label;
}

export function hasDisplay(state, peer) {
  if (!state.layout?.doc) return true; // Compatibility with snapshots without geometry.
  const placed = state.layout.doc.devices?.find(d => d.device === peer.id)?.monitors ?? [];
  const detected = state.layout.detected?.find(d => d.device === peer.id)?.monitors ?? peer.monitors;
  return placed.some(m => !detected || detected.some(d => d.id === m.id));
}

export function controlReason(state, peer, os) {
  if (!peer) return "Device unavailable.";
  if (peer.pending_pair) return "Waiting for pairing confirmation.";
  if (!peer.online) return peer.connecting ? "Connecting…" : "Connect this device first.";
  if (!state?.me?.controller) return "Turn on “Control other devices” in Settings.";
  const permission = missingControlPermission(state, os);
  if (permission) return `Allow ${permission} on this Mac to control other devices.`;
  const name = deviceLabel(state, peer.id, peer.name);
  if (!peer.their_perms?.control) return `Allow this computer to control ${name} in that device’s permissions.`;
  if (peer.caps?.length && !peer.caps.includes("control_target")) return `${name} cannot receive input in this session.`;
  if (!hasDisplay(state, peer)) return `Place a display for ${name} in Arrange displays.`;
  return "";
}

// Keep request IDs distinct across retries and webview reloads. The engine
// echoes the last finished request in snapshots, even if focus stayed local.
let lastRequestId = 0;
function nextRequestId(s) {
  lastRequestId = Math.max(Date.now(), lastRequestId + 1);
  if (lastRequestId === s?.focus_request_finished) lastRequestId++;
  return lastRequestId;
}

// A command reply only acknowledges dispatch. An unrelated snapshot or
// a failure notice without a matching request ID must not release a request.
export function controlRequests(ctx, render) {
  let pending, timer;
  // Taking back shared input can leave both focus and pointer unchanged.
  // Keep the action pending until the last shared controller leaves.
  const key = s => JSON.stringify([!!s?.session_blocked, !!s?.shared_controllers?.length,
    s?.controlled_by?.peer, s?.pointer_on, s?.focus?.mode, s?.focus?.peer]);
  function clear() {
    clearTimeout(timer);
    pending = null;
  }
  async function request(command, label, recovering) {
    if (!command || (pending && (!recovering || pending.recovering && !pending.expired))) return false;
    clear();
    const req = pending = { label, recovering, before: key(ctx.state.get()), id: command[1]?.request_id };
    timer = setTimeout(() => { req.expired = true; render(); }, 4500);
    timer.unref?.();
    render();
    try {
      await ctx.ipc.invoke(...command);
      return true;
    } catch (e) {
      if (req === pending) {
        clear();
        render();
        ctx.notify(`${recovering ? "Could not return control" : "Could not switch devices"}. ${e?.message ?? e}`);
      }
      return false;
    }
  }
  return {
    pendingControl: () => pending,
    controlPeer(id) {
      const s = ctx.state.get();
      const peer = s?.peers?.find(p => p.id === id);
      if (!showControl(s, peer, ctx.os) || controlReason(s, peer, ctx.os)) return Promise.resolve(false);
      return request(["focus_set", { target: { type: "peer", peer: id }, request_id: nextRequestId(s) }],
        `Requesting control of ${deviceLabel(s, id)}…`, false);
    },
    recover() {
      return request(sessionView(ctx.state.get(), ctx.os).command, "Returning control…", true);
    },
    async recheck() {
      const req = pending;
      try {
        await ctx.state.refresh();
        if (req && req === pending && req.expired) {
          clear();
          render();
          ctx.notify("No change in control was confirmed. Check the other device before trying again.");
        }
      } catch (e) { ctx.notify(`Could not check device status. ${e?.message ?? e}`); }
    },
    reconcile(s) {
      if (!pending) return;
      if (pending.before !== key(s) || (pending.id && s?.focus_request_finished === pending.id)) clear();
    },
    stop: clear,
  };
}
