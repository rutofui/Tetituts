import { globalRects } from "./geometry.js";
import { sessionOs } from "./support.js";
import { sessionView, sharedPointerEnabled } from "./session.js";
import { deviceLabel } from "./device-label.js";
import { displayIndex } from "./displays.js";

export const WAYLAND_REMOTE_UNAVAILABLE = "To receive mouse and keyboard input, update your desktop and its RemoteDesktop portal for EIS support, or sign in to an X11 session.";

const idOf = (s, id) => id === "self" ? s.me.id : id;
// Only the applied layout can supply edge hints. Manual control can still
// work without a direct crossing, including with an isolated display.
export function edgeSpan(rect, { side, start, end }) {
  if (!["left", "right", "top", "bottom"].includes(side)) return null;
  const vertical = side === "left" || side === "right";
  const pos = vertical ? rect.y : rect.x;
  const size = vertical ? rect.h : rect.w;
  if (![pos, size, start, end].every(Number.isFinite) ||
      size <= 0 || start < pos || end > pos + size || start >= end) return null;
  const offset = (start - pos) / size;
  const fraction = (end - start) / size;
  return { vertical, offset, fraction, midpoint: offset + fraction / 2 };
}

export function crossingGuide(s, target, source = s.me.id) {
  if (!s.layout?.doc?.devices || !s.layout?.routes?.length) return null;
  const rects = globalRects(s.layout.doc);
  const displays = displayIndex(s);
  const live = (device, id) => s.layout.detected?.some(d =>
    idOf(s, d.device) === device && d.monitors.some(m => m.id === id));
  for (const route of s.layout.routes) {
    const { from, to, side } = route;
    if (idOf(s, from[0]) !== source || idOf(s, to[0]) !== target ||
        !live(source, from[1]) || !live(target, to[1])) continue;
    const rect = rects.find(r => r.id === from[1] && idOf(s, r.device) === source);
    const span = rect && edgeSpan(rect, route);
    if (!span) continue;
    // Use the same physical numbers as Home, including on the way back.
    const number = displays.number(source, from[1]);
    const destination = displays.number(target, to[1]);
    const { vertical, midpoint, fraction } = span;
    const near = midpoint < 1 / 3 ? (vertical ? "top" : "left") :
      midpoint > 2 / 3 ? (vertical ? "bottom" : "right") : "middle";
    const position = fraction < 1 ? `, near the ${near}` : "";
    const text = `Move across the ${side} edge of Display ${number}${position}.`;
    return { ...span, side, number, destination, text };
  }
  return null;
}

export function crossing(s, target, source = s.me.id) {
  return crossingGuide(s, target, source)?.text ?? "";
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

// How far the setup for mouse and keyboard is. Something that could not be read
// is never counted as done.
export function macInputProgress(perms, roles) {
  const needs = macInputNeeds(perms, roles);
  const steps = [];
  if (roles.source || roles.target) steps.push(!needs.accessibility && perms?.accessibility === "granted");
  if (roles.source) steps.push(perms?.listen_events === "granted");
  return { done: steps.filter(Boolean).length, total: steps.length };
}

export function missingControlPermission(state, os) {
  if (sessionOs(state?.backends, os) !== "macos" || !state?.me?.controller) return "";
  return macInputNeeds(state.os_permissions, { source: true, target: false }).label;
}

export function captureFailed(state) {
  return ["permission_denied", "failed"].includes(state?.capture);
}

export function captureIssue(state) {
  if (state?.capture === "starting") return "Waiting for input capture. Complete any system prompt on this computer.";
  if (state?.capture === "permission_denied") return "Input capture needs system permission. Retry in Settings → Mouse & keyboard.";
  if (captureFailed(state)) return "Input capture stopped. Retry in Settings → Mouse & keyboard.";
  return "";
}

// Wayland InputCapture starts at a compositor barrier. A remote session has
// already crossed it and can switch targets without losing that activation.
export function needsWaylandEdge(state) {
  return state?.backends?.session === "wayland" && state.focus?.mode === "local";
}

export function waylandCaptureReason(state) {
  if (!needsWaylandEdge(state)) return "";
  const { wayland, caps } = state.backends;
  if (wayland === false) return "Wayland input capture is off. Turn on Wayland in Settings → Advanced, then restart Tetituts.";
  if (Array.isArray(caps) && !caps.includes("control_source"))
    return "Wayland input capture is unavailable. Check the InputCapture portal and system permissions.";
  return "";
}

export function waylandEdgeHint(state, target) {
  const guide = crossing(state, target);
  return guide ? `Wayland starts control at a screen edge. ${guide}`
    : "On Wayland, connect these screens in Arrange displays and cross their shared edge.";
}

export const SHARED_START = "Move a mouse on either computer to choose the starting screen.";

export function sharedInputReason(state, os) {
  const missing = sessionOs(state?.backends, os) === "macos" && macInputNeeds(state.os_permissions, { source: true, target: true }).label;
  if (missing) return `Allow ${missing} on this Mac to share a pointer.`;
  const issue = captureIssue(state);
  if (issue) return issue;
  const caps = state.backends?.caps;
  if (Array.isArray(caps) && !caps.includes("shared_pointer"))
    return "Shared pointer needs input access on this computer. Check system permissions.";
  return "";
}

export function hasDisplay(state, peer) {
  if (!state.layout?.doc) return true; // Compatibility with snapshots without geometry.
  const placed = state.layout.doc.devices?.find(d => d.device === peer.id)?.monitors ?? [];
  const detected = state.layout.detected?.find(d => d.device === peer.id)?.monitors ?? peer.monitors;
  return placed.some(m => !detected || detected.some(d => d.id === m.id));
}

export function controlReason(state, peer, os) {
  if (!peer) return "Computer unavailable.";
  if (peer.pending_pair) return "Waiting for pairing confirmation.";
  if (!peer.online) return peer.connecting ? "Connecting…" : "Not connected. Open Tetituts on that computer.";
  if (!state?.me?.controller) return "Turn on “Control other computers” in Settings.";
  const permission = missingControlPermission(state, os);
  if (permission) return `Allow ${permission} on this Mac to control other computers.`;
  const issue = captureIssue(state);
  if (issue) return issue;
  const wayland = waylandCaptureReason(state);
  if (wayland) return wayland;
  const caps = state?.backends?.caps;
  if (Array.isArray(caps) && !caps.includes("control_source"))
    return "This computer cannot capture input. Check system permissions.";
  const name = deviceLabel(state, peer.id, peer.name);
  if (!peer.their_perms?.control) return `Allow this computer to control ${name} in Devices on that computer.`;
  if (Array.isArray(peer.caps) && !peer.caps.includes("control_target")) {
    const help = peer.os === "macos" ? "Check Accessibility in System Settings on that Mac."
      : peer.os === "linux" ? "Check input access in Settings on that computer. On Wayland, choose Request remote input access if available."
      : "Check input access in Settings on that computer.";
    return `${name} cannot receive input right now. ${help}`;
  }
  if (!hasDisplay(state, peer)) return `Place a display for ${name} in Arrange displays.`;
  return "";
}

// A shared pointer needs both grants, but does not require classic controller
// mode. Only suggest crossing from the screen that actually holds the pointer.
export function sharedCrossingReason(s, peer, os) {
  if (!peer.my_perms?.control || !peer.their_perms?.control)
    return "Shared pointer needs control in both directions. Review access on both computers.";
  if (peer.os === "linux") return "Shared pointer isn’t supported on Linux.";
  const local = sharedInputReason(s, os);
  if (local) return local;
  if (!peer.caps?.includes("shared_pointer"))
    return `Check Shared pointer and system permissions on ${deviceLabel(s, peer.id)}.`;
  if (!hasDisplay(s, peer)) return `Place a display for ${deviceLabel(s, peer.id)} in Arrange displays.`;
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
    s?.controlled_by?.peer, s?.pointer_on, s?.focus?.mode, s?.focus?.peer,
    s?.focus?.mode === "broadcast" ? s.broadcast_finished ?? 0 : null]);
  function clear() {
    clearTimeout(timer);
    pending = null;
  }
  async function request(command, label, recovering) {
    if (!command || (pending && (!recovering || pending.recovering && !pending.expired))) return false;
    clear();
    const req = pending = { label, recovering, before: key(ctx.state.get()), id: command[1]?.request_id };
    const broadcast = command[0] === "broadcast_stop";
    timer = setTimeout(() => {
      req.expired = true;
      render();
      // Fallback when the Broadcast panel is unavailable. Never repeat Stop.
      if (broadcast) ctx.state.refresh().catch(() => {});
    }, broadcast ? 5000 : 4500);
    timer.unref?.();
    render();
    try {
      await ctx.ipc.invoke(...command);
      return true;
    } catch (e) {
      if (req === pending) {
        clear();
        render();
        ctx.notify(`${recovering ? "Could not return control" : "Could not switch computers"}. ${e?.message ?? e}`,
          { help: recovering ? "regain" : "control" });
      }
      return false;
    }
  }
  return {
    pendingControl: () => pending,
    controlPeer(id) {
      const s = ctx.state.get();
      const peer = s?.peers?.find(p => p.id === id);
      if (!showControl(s, peer, ctx.os) || needsWaylandEdge(s) || controlReason(s, peer, ctx.os)) return Promise.resolve(false);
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
          ctx.notify("No change in control was confirmed. Check the other computer before trying again.",
            { help: req.recovering ? "regain" : "control" });
        }
      } catch (e) { ctx.notify(`Could not check the status. ${e?.message ?? e}`, { help: "regain" }); }
    },
    reconcile(s) {
      if (!pending) return;
      if (pending.before !== key(s) || (pending.id && s?.focus_request_finished === pending.id)) clear();
    },
    stop: clear,
  };
}
