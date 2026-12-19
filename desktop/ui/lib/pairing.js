export const PAIR_EXPIRED = "The pairing code expired. Select Allow pairing on the receiving device and compare the new code on both devices.";
export const PAIR_ACCESS_CHANGED = "Pairing stopped because you changed access or forgot this device.";
export const PAIR_SAVE_FAILED = "Could not save the pairing. Check storage and try again.";
export const PAIR_REVIEW = "Check the pairing code on both computers and finish the current request.";
export const BROADCAST_NEEDS_CONTROL = "Broadcast also needs permission to control this computer.";

// Each checkbox names the local decision. The other computer makes its own
// choice. In particular, files_send here needs files_receive there.
export const PERMS = [
  ["control", (n) => `Allow ${n} to control this computer`, "Mouse and keyboard"],
  ["broadcast", (n) => `Allow ${n} to broadcast mouse and keyboard input to this computer`],
  ["clip_read", (n) => `Allow ${n} to read this computer’s clipboard`, "Clipboard"],
  ["clip_write", (n) => `Allow ${n} to write to this computer’s clipboard`],
  ["files_send", (n) => `Allow this computer to send files to ${n}`, "Files"],
  ["files_receive", (n) => `Allow ${n} to send files to this computer`],
];

export const allPerms = (v) => Object.fromEntries(PERMS.map(([k]) => [k, !!v?.[k]]));

// Devices and Network use the same outgoing pairing slot. The IPC reply only
// assigns an attempt number. Keep the slot until that attempt actually ends.
export function pairingRequests(ctx, root) {
  const group = ctx.pairRequests ??= { roots: new Set(), request: null };
  group.roots.add(root);
  // Opening again resets the pairing window and can interrupt a connection.
  // Both panels must wait for the same transition, even after a redraw.
  function syncWindow(open) {
    if (group.change && group.change.open === open) {
      clearTimeout(group.change.timer);
      group.change = null;
    }
    for (const panel of group.roots) {
      for (const action of ["pairing-open", "pairing-close"]) {
        const button = panel.querySelector(`[data-action="${action}"]`);
        if (group.change) button?.setAttribute("aria-disabled", "true");
        else button?.removeAttribute("aria-disabled");
      }
    }
  }
  async function setWindow(open) {
    if (group.change || !group.roots.has(root)) return;
    const change = group.change = { open };
    syncWindow();
    try {
      await ctx.ipc.invoke(open ? "pairing_open" : "pairing_close");
      if (group.change !== change) return;
      change.timer = setTimeout(() => {
        if (group.change !== change) return;
        group.change = null;
        syncWindow();
        ctx.notify?.("The pairing window status was not confirmed. Check Devices before trying again.");
      }, 5000);
      change.timer.unref?.();
    } catch (e) {
      if (group.change !== change) return;
      group.change = null;
      syncWindow();
      throw e;
    }
  }
  function refresh() {
    for (const panel of group.roots) {
      for (const b of panel.querySelectorAll('[data-action="pair"]')) {
        if (group.request) {
          b.setAttribute("aria-disabled", "true");
          b.setAttribute("data-tooltip", "Finish the current pairing request first.");
        } else {
          b.removeAttribute("aria-disabled");
          b.removeAttribute("data-tooltip");
        }
      }
    }
  }
  function finish(ev) {
    const req = group.request;
    if (!req || ev?.type !== "pairing_result") return;
    if (req.attempt == null) { req.early.set(ev.attempt, ev); return; }
    if (ev.attempt !== req.attempt) return;
    group.request = null;
    refresh();
    if (group.roots.has(req.root)) req.onResult?.(ev);
  }
  group.stop ??= ctx.ipc.listen(ctx.ipc.EVENTS.pairing, finish);
  return {
    syncWindow, setWindow,
    pending: () => !!group.request,
    ignores: attempt => group.request?.attempt != null && group.request.attempt !== attempt,
    refresh,
    async start(endpoint, onSent, onResult) {
      if (group.request || !group.roots.has(root)) return;
      const req = group.request = { root, onResult, early: new Map() };
      refresh();
      try {
        await group.stop.ready;
        if (group.request !== req) return;
        const reply = await ctx.ipc.invoke("pair_with", { endpoint });
        if (group.request !== req) return;
        req.attempt = reply?.attempt;
        const result = req.early.get(req.attempt);
        req.early.clear();
        if (result) finish(result);
        else if (group.roots.has(root)) onSent?.();
      } finally {
        // Command errors and older backends without attempt IDs have no
        // matching result to wait for.
        if (req.attempt == null && group.request === req) {
          group.request = null;
          refresh();
        }
      }
    },
    stop() {
      group.roots.delete(root);
      if (group.roots.size) return;
      clearTimeout(group.change?.timer);
      group.change = null;
      group.stop();
      group.request = null;
      delete ctx.pairRequests;
    },
  };
}

export const pairingChoices = [
  ["none", "Pair only"], ["control", "Mouse & keyboard"],
  ["text", "Clipboard"], ["files", "Files"], ["shared", "Shared pointer"],
];

// Each shortcut changes only its own direction. Classic and shared control
// are alternatives. Keep any independent reverse-direction grant intact.
const directional = (d, key) => key === "text"
  ? (d.initiator ? "clip_read" : "clip_write")
  : (d.initiator ? "files_send" : "files_receive");

export function pairingSelected(d, key) {
  if (key === "none") return !d.mode && !d.make && !Object.values(d.perms).some(Boolean);
  if (key === "control" || key === "shared") return d.mode === key;
  return d.perms[directional(d, key)];
}

export function togglePairingChoice(d, key, controller) {
  if (key === "none") {
    d.perms = allPerms({});
    d.mode = null;
    d.make = false;
  } else if (key === "text" || key === "files") {
    const permission = directional(d, key);
    d.perms[permission] = !d.perms[permission];
  } else {
    if (d.initiator && d.mode === "shared") d.perms.control = d.reverseControl;
    d.mode = d.mode === key ? null : key;
    d.make = d.initiator && d.mode === "control" && !controller;
    if (!d.initiator) d.perms.control = !!d.mode;
    else if (d.mode === "shared") {
      d.reverseControl = d.perms.control;
      d.perms.control = true;
    }
  }
}

export function editPairingPermission(d, key, value) {
  if (key === "make_controller") {
    if (d.mode === "shared" && value) d.perms.control = d.reverseControl;
    d.make = value;
    if (value || d.mode === "control") d.mode = value ? "control" : null;
  } else {
    d.perms[key] = value;
    if (key === "control") {
      if (!d.initiator) d.mode = value ? (d.review?.shared_pointer && !d.unsupportedShared ? "shared" : "control") : null;
      else if (!value && d.mode === "shared") d.mode = null;
    }
  }
}

// Never send raw local grants, e.g. Broadcast or reverse clipboard access.
export function pairingRequest(d) {
  return {
    control: d.mode === "control", clipboard: d.perms.clip_read,
    files: d.perms.files_send, shared_pointer: d.mode === "shared",
  };
}

export function reviewPairingRequest(d, request, sharedSupported) {
  d.waiting = false;
  if (!request) return; // A bare Confirm asks for manual setup.
  const shared = request.shared_pointer === true;
  d.review = request;
  d.unsupportedShared = shared && !sharedSupported;
  // A repeat pairing starts from this device's saved grants, even when the
  // other computer forgot us. A new request is only a point of comparison.
  if (d.existing) {
    if (shared && sharedSupported && d.perms.control) d.mode = "shared";
    return;
  }
  d.mode = shared ? (sharedSupported ? "shared" : null) : request.control === true ? "control" : null;
  d.perms = allPerms({ control: !!d.mode, clip_write: request.clipboard === true, files_receive: request.files === true });
}

// These labels describe the receiver's perspective. Include reverse grants
// and Broadcast even though they cannot be requested by the initiator.
export function pairingComparison(d) {
  const r = d.review;
  const s = d.saved;
  const list = items => items.filter(Boolean).join(" · ");
  return {
    requested: list([r.control && "Mouse & keyboard", r.shared_pointer && "Shared pointer",
      r.clipboard && "Receive clipboard text", r.files && "Receive files"]) || "Pair only",
    saved: list([s.control && "Mouse & keyboard", s.broadcast && "Receive broadcasts",
      s.clip_write && "Receive clipboard text", s.clip_read && "Share clipboard",
      s.files_receive && "Receive files", s.files_send && "Send files"]) || "No access",
  };
}

// Keep the full disclosure outside the expandable checkboxes. A preset must
// never obscure a grant, even if the user edits and collapses the details.
export function pairingSummary(d) {
  const who = d.name || "the other computer";
  if (d.loading) return "Checking saved permissions before pairing…";
  if (d.waiting) return `Waiting for ${who} to choose what to share. You’ll have up to 2 minutes to review the request when it arrives.`;
  const lines = PERMS.filter(([key]) => d.perms[key]).map(([, label]) => label(who) + ".");
  if (d.perms.broadcast && !d.perms.control) lines.push(BROADCAST_NEEDS_CONTROL);
  if (d.mode === "control" && d.initiator) {
    lines.push(`Use this keyboard and mouse to control ${who} if it allows control.`);
  }
  if (d.make) lines.push("Enable “Control other devices” for this computer. This also applies to other paired devices that allow control.");
  if (d.mode === "shared") lines.push("Allow control on both computers and turn on shared pointer in Settings on each one.");
  if (!lines.length) lines.push("Pair without granting access. You can change permissions in Devices later.");
  if (d.existing) lines.push("Pairing again replaces this device’s previous permissions with these choices.");
  return lines.join("\n");
}

export function pairingDecision(event, state, saving = false) {
  const fingerprint = String(event.fingerprint ?? "");
  const loading = saving || !Array.isArray(state?.peers);
  // The engine supplies the full peer fingerprint in lowercase hex. A name or
  // abbreviated ID is never enough to inherit permissions.
  const known = /^[0-9a-f]{64}$/.test(fingerprint) && state?.peers?.find(p => p.id === fingerprint);
  const saved = known ? allPerms(known.my_perms) : null;
  const coordinated = event.supports_requests === true;
  return {
    attempt: event.attempt, name: String(event.name ?? ""), code: String(event.code ?? ""),
    initiator: !!event.initiator, fingerprint, existing: !!known,
    perms: allPerms(saved), saved, make: false,
    mode: !event.initiator && known?.my_perms?.control ? "control" : null,
    coordinated,
    loading: loading ? event : null,
    waiting: loading || (coordinated && !event.initiator),
  };
}
