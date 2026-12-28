import { element, liveStatus } from "../lib/dom.js";
// "System permissions": what the operating system allows Tetituts to do, and the
// way to change it. macOS has its own ordered list in onboarding/mac.js.
import { helpButton } from "../lib/help.js";
import { waitForRead } from "../lib/ipc.js";
import { availableBackends, localOs } from "../lib/support.js";
import { captureFailed, macInputNeeds, macInputRoles, WAYLAND_REMOTE_UNAVAILABLE } from "../lib/control.js";
import { macChecklist } from "./onboarding/mac.js";

const PERMS = [
  ["post_events", "Mouse and keyboard control", "Lets other computers use their mouse and keyboard on this computer."],
  ["listen_events", "Input Monitoring", "Reads your mouse and keyboard input to control other computers."],
  ["accessibility", "Accessibility", "Lets Tetituts control other apps."],
  ["local_network", "Local Network", "Finds and connects to computers on the same network."],
  ["bluetooth", "Bluetooth", "Finds nearby computers over Bluetooth."],
  ["pasteboard", "Clipboard", "Syncs copied text and files between computers."],
];
const LABEL = {
  granted: "Granted",
  denied: "Permission needed",
  not_determined: "Not requested",
  not_applicable: "Not applicable on this system",
  unknown: "Unknown",
};

const BTN = { denied: "Allow", not_determined: "Request permission" };
const POLL_MS = 2500;

// The permission probe reports whether a portal exists. Only a live session
// can tell us if the user granted access or needs to request it again.
function linuxAccess(state) {
  const session = state?.backends?.session;
  if (state?.session_blocked && ["x11", "wayland"].includes(session)) {
    return { post_events: "paused", listen_events: "paused" };
  }
  if (session !== "wayland" || !state.backends.wayland) return null;
  return { post_events: state.remote_input, listen_events: state.capture };
}

function accessStatus(status) {
  switch (status) {
    case "ready":
    case "running": return { text: "Granted for this session", state: "granted" };
    case "starting": return { text: "Waiting for the desktop", state: "pending" };
    case "unsupported": return { text: "Unavailable on this desktop", state: "not_applicable" };
    case "paused": return { text: "Paused", state: "paused" };
    case "permission_denied": return { text: "Permission needed", state: "denied", retry: true };
    case "failed": return { text: "Session stopped", state: "failed", retry: true };
    default: return null;
  }
}

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const os = ctx.os ?? localOs();
  const isMac = os === "macos";
  let dead = false;
  let perms = null;
  let configuredRoles = macInputRoles(ctx.state?.get?.());
  let requestedRoles;
  let bleAvailable;
  let recheckResult = null; // A manual check wins until the snapshot changes.
  let lastState = null; // os_permissions from the latest snapshot
  let recheckBase = null; // os_permissions in the snapshot at the time of the check
  let pollTimer = null;
  let statusBusy = false;
  let access;
  let captureStopped = false;
  let openedInput = false; // Input settings were opened from here…
  let returned = false; // …and the permission is still missing after coming back.
  const requesting = new Set();
  const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
  const el = (tag, attrs = {}, text) => element(doc, tag, attrs, text);

  const heading = el("h2", {}, "System permissions");
  const summary = el("p", { "data-role": "summary", "aria-live": "polite" });
  const message = el("p", { ...liveStatus, "data-role": "message" });
  const list = el("ul", { class: "onb-list ui-rows panel-group", "data-role": "list" });
  const actions = el("div", { class: "onb-actions" });
  const recheckBtn = el("button", { type: "button", "data-action": "recheck" }, "Check again");
  actions.append(heading, recheckBtn, helpButton(doc, ctx, "permissions", "system permissions"));

  const mac = isMac ? macChecklist({
    doc, el, summary,
    request(which, button, place) {
      const input = place === "Accessibility" || place === "Input Monitoring";
      runOnce(which, button, async () => {
        message.textContent = "";
        try {
          await call("os_permissions_request", { which });
          if (dead) return;
          if (input) openedInput = true;
          message.textContent = `In System Settings → ${place}, turn on Tetituts.`;
        } catch {
          if (!dead) message.textContent = `Couldn’t open System Settings. Open Privacy & Security → ${place} and turn on Tetituts.`;
        }
      });
    },
    reveal: button => runOnce("reveal", button, async () => {
      message.textContent = "";
      const path = await call("app_reveal_location");
      if (!dead) message.textContent = path ? `Opened app location: ${path}` : "Opened the app location.";
    }),
    relaunch: button => runOnce("relaunch", button, () => {
      message.textContent = "";
      return call("app_relaunch");
    }),
    connect: () => ctx.show("connect"),
  }) : null;

  function stateOf(k) {
    const v = perms?.[k];
    return Object.hasOwn(LABEL, v) ? v : "unknown";
  }

  const isMissing = (s) => s === "denied" || s === "not_determined";
  const inputRoles = () => requestedRoles ?? configuredRoles;
  const inputMissing = () => isMac && macInputNeeds(perms, inputRoles()).label;

  // macOS applies some changes only to a new process. Say so when it matters:
  // after a visit to System Settings, or when capture failed with everything on.
  function restartReason() {
    if (inputMissing()) return returned ? "Already turned it on? Restart Tetituts once. If access is still missing, use Show app in Finder to check which copy needs permission." : "";
    return captureStopped && inputRoles().source ? "The permissions are on, but mouse and keyboard capture isn’t running. Restart Tetituts to apply them." : "";
  }

  function call(cmd, args) {
    let p;
    try { p = Promise.resolve(ctx.ipc.invoke(cmd, args)); } catch (e) { p = Promise.reject(e); }
    return p;
  }

  function fail(e) {
    if (dead) return;
    message.textContent = (e && typeof e.message === "string" && e.message) || "Something went wrong.";
  }

  async function runOnce(key, button, action) {
    if (dead || requesting.has(key) || button.hidden || !root.contains(button)) return;
    requesting.add(key);
    button.setAttribute("aria-busy", "true");
    button.setAttribute("aria-disabled", "true");
    try {
      await action();
    } catch (error) {
      fail(error);
    } finally {
      requesting.delete(key);
      button.removeAttribute("aria-busy");
      button.removeAttribute("aria-disabled");
    }
  }

  function request(k, name, button) {
    return runOnce(k, button, async () => {
      message.textContent = "";
      await call("os_permissions_request", { which: k });
      if (!dead && stateOf(k) !== "granted") message.textContent = `Requested permission for ${name}.`;
    });
  }

  function refreshStatus(silent) {
    if (dead || statusBusy) return Promise.resolve();
    statusBusy = true;
    recheckBtn.setAttribute("aria-busy", "true");
    recheckBtn.setAttribute("aria-disabled", "true");
    const base = lastState;
    return waitForRead(call("os_permissions_status")).then((r) => {
      if (dead || !same(lastState, base)) return;
      if (r && typeof r === "object") {
        recheckResult = r;
        recheckBase = base;
        if (!same(perms, r)) {
          perms = r;
          render();
        }
      }
    }, (e) => {
      if (!silent && same(lastState, base)) fail(e);
    }).finally(() => {
      statusBusy = false;
      recheckBtn.removeAttribute("aria-busy");
      recheckBtn.removeAttribute("aria-disabled");
    });
  }

  function stopPoll() {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  // System Settings can stay open next to this window, so do not wait for focus.
  function updatePoll() {
    const visible = !dead && !root.hasAttribute("hidden") && !doc.hidden;
    if (!isMac || !visible || !inputMissing()) {
      stopPoll();
      return;
    }
    if (pollTimer === null) {
      pollTimer = setInterval(() => refreshStatus(true), POLL_MS);
      pollTimer?.unref?.();
    }
  }

  let lanVisible = false;

  function render() {
    if (dead) return;
    const ready = !!perms && typeof perms === "object";
    if (!ready) {
      summary.textContent = "Loading permission status…";
      if (mac) mac.node.hidden = true;
      list.replaceChildren();
      stopPoll();
      return;
    }
    if (mac) {
      if (!inputMissing()) openedInput = returned = false;
      mac.render(perms, { roles: inputRoles(), lan: lanVisible, ble: bleAvailable, restartReason: restartReason() });
      updatePoll();
      return;
    }
    renderList();
  }

  function renderList() {
    const act = doc.activeElement;
    const keepPerm = act && root.contains(act) ? act?.closest?.("[data-perm]")?.getAttribute?.("data-perm") : null;
    const keepAction = keepPerm ? act.getAttribute("data-action") : null;
    let need = 0, unknown = 0, granted = 0, retry = 0, waiting = 0, paused = 0;
    const rows = PERMS.filter(([k]) => bleAvailable || k !== "bluetooth").map(([k, name, why]) => {
      const s = stateOf(k);
      const live = accessStatus(access?.[k]);
      const portal = !live && os === "linux" && (k === "post_events" || k === "listen_events") && s === "not_determined";
      const btnText = portal || live ? null : BTN[s];
      if (live?.retry) retry++;
      else if (live?.state === "pending") waiting++;
      else if (live?.state === "paused") paused++;
      else if (live?.state === "granted" || (!live && s === "granted")) granted++;
      else if (!live && !portal && isMissing(s)) need++;
      else if (!live && s === "unknown") unknown++;
      const li = el("li", { class: "onb-row", "data-perm": k });
      const info = el("div");
      info.append(
        el("strong", { "data-role": "name" }, name),
        el("p", { "data-role": "why" }, portal ? "Wayland asks for approval when a control session starts." : why),
      );
      li.append(info, el("span", { class: "onb-state", "data-state": live?.state ?? s, "data-role": "state" },
        live?.text ?? (portal ? "When a session starts" : LABEL[s])));
      if (live?.retry) {
        const b = el("button", { type: "button", "data-action": "input-settings" },
          k === "post_events" ? "Open Wayland settings" : "Open input settings");
        b.addEventListener("click", () => {
          if (!dead && root.contains(b)) ctx.show("settings", k === "post_events" ? { wayland: true, remoteInput: true } : { capture: true });
        });
        li.append(b);
      } else if (btnText) {
        const b = el("button", {
          type: "button",
          "data-action": "request",
          "aria-label": `${btnText} ${name}`,
        }, btnText);
        b.addEventListener("click", () => request(k, name, b));
        li.append(b);
      }
      return li;
    });
    list.replaceChildren(...rows);
    if (keepPerm) {
      const again = list.querySelector(`[data-perm="${keepPerm}"]`)?.querySelector(`[data-action="${keepAction}"]`);
      (again ?? recheckBtn).focus?.();
    }
    const notes = [];
    if (need) notes.push(`${need} permission${need === 1 ? "" : "s"} still needed.`);
    if (unknown) notes.push(`Check ${unknown} permission${unknown === 1 ? "" : "s"} in system settings.`);
    if (paused) notes.push("Return to your desktop and unlock it. If input stays paused, check that the system login service (logind) is running. Tetituts will retry automatically.");
    if (access?.post_events === "unsupported") notes.push(WAYLAND_REMOTE_UNAVAILABLE);
    if (retry) notes.push("Open the input settings below to try again.");
    if (waiting) notes.push("Check for a Wayland permission prompt.");
    const sessionPermission = os === "linux" && ["listen_events", "post_events"].some(k => !accessStatus(access?.[k]) && stateOf(k) === "not_determined");
    summary.textContent = notes.join(" ") || (sessionPermission ? "Input permissions are requested when a control session starts." : granted ? `${granted} permission${granted === 1 ? "" : "s"} granted.` : "This system requires no additional permissions.");
  }

  recheckBtn.addEventListener("click", () => {
    message.textContent = "";
    refreshStatus(false);
  });

  const onFocus = async () => {
    if (!isMac || dead || root.hidden || !perms) return;
    await refreshStatus(true);
    // Back from System Settings and still missing: a restart may be what is left.
    if (dead || !openedInput || returned || !inputMissing()) return;
    returned = true;
    render();
  };
  const onVis = () => {
    updatePoll();
    if (!doc.hidden) onFocus();
  };
  if (isMac) {
    globalThis.addEventListener?.("focus", onFocus);
    doc.addEventListener?.("visibilitychange", onVis);
  }
  let stopWatch = () => {};
  if (typeof globalThis.MutationObserver === "function") {
    const mo = new globalThis.MutationObserver(updatePoll);
    mo.observe(root, { attributes: true, attributeFilter: ["hidden"] });
    stopWatch = () => mo.disconnect();
  }

  root.replaceChildren(actions, ...(mac ? [message, mac.node] : [summary, message, list]));
  function hasLanDevice(state) {
    return !!state?.candidates?.some((c) => c.source === "lan")
      || !!state?.peers?.some((p) => p.online && p.route?.kind === "lan");
  }
  const initial = ctx.state?.get?.();
  access = linuxAccess(initial);
  captureStopped = captureFailed(initial);
  lanVisible = hasLanDevice(initial);
  bleAvailable = availableBackends(initial?.support, os, initial?.backends).ble;
  perms = lastState = initial?.os_permissions ?? null;
  render();

  return {
    setInputRoles(roles) {
      if (!isMac || same(requestedRoles, roles)) return;
      requestedRoles = roles;
      render();
    },
    update(state) {
      const roles = macInputRoles(state);
      const input = linuxAccess(state);
      const lan = hasLanDevice(state), stopped = captureFailed(state);
      const { ble } = availableBackends(state?.support, os, state?.backends);
      const changed = !same(access, input) || bleAvailable !== ble ||
        (isMac && (lan !== lanVisible || stopped !== captureStopped || (!requestedRoles && !same(roles, configuredRoles))));
      access = input;
      configuredRoles = roles;
      lanVisible = lan;
      captureStopped = stopped;
      bleAvailable = ble;
      const sp = state?.os_permissions ?? null;
      lastState = sp;
      const keepRecheck = recheckResult && same(sp, recheckBase);
      if (!keepRecheck) recheckResult = null;
      if (!changed && (keepRecheck || same(sp, perms))) return;
      if (!keepRecheck) perms = sp;
      render();
    },
    unmount() {
      dead = true;
      stopPoll();
      stopWatch();
      if (isMac) {
        globalThis.removeEventListener?.("focus", onFocus);
        doc.removeEventListener?.("visibilitychange", onVis);
      }
      root.replaceChildren();
    },
  };
}
