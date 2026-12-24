import { element, liveStatus } from "../lib/dom.js";
// Panel "onboarding": status izin OS, panduan macOS terarah, dan tombol minta izin. Semua lewat ctx.ipc.
import { waitForRead } from "../lib/ipc.js";
import { availableBackends, localOs } from "../lib/support.js";
import { macInputNeeds, macInputRoles, WAYLAND_REMOTE_UNAVAILABLE } from "../lib/control.js";

const PERMS = [
  ["post_events", "Mouse and keyboard control", "Lets other devices use their mouse and keyboard on this computer."],
  ["listen_events", "Input Monitoring", "Reads your mouse and keyboard input to control other devices."],
  ["accessibility", "Accessibility", "Lets Tetituts control other apps on macOS."],
  ["local_network", "Local Network", "Finds and connects to computers on the same network."],
  ["bluetooth", "Bluetooth", "Finds nearby devices over Bluetooth."],
  ["pasteboard", "Clipboard", "Syncs copied text and files between devices."],
];
const SETTINGS_ONLY = new Set(["local_network", "bluetooth", "pasteboard"]);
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
  let recheck_result = null; // hasil Periksa ulang, diprioritaskan sampai state berubah
  let last_state = null; // os_permissions terakhir dari state
  let recheck_base = null; // isi os_permissions di state saat Periksa ulang
  let pollTimer = null;
  let statusBusy = false;
  let access;
  const requesting = new Set();
  const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

  const el = (tag, attrs = {}, text) => {
    const e = element(doc, tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (v !== null && v !== undefined && v !== false) e.setAttribute(k, v === true ? "" : v);
    }
    if (text !== undefined) e.textContent = text;
    return e;
  };

  const heading = el("h2", {}, "System permissions");
  const summary = el("p", { "data-role": "summary", "aria-live": "polite" });
  const message = el("p", { ...liveStatus, "data-role": "message" });
  const guide = el("section", { class: "onb-macos-guide panel-group", "data-macos-guide": true, hidden: true });
  const network = el("section", { class: "onb-network panel-group", "aria-labelledby": "onb-network-title", hidden: true });
  const networkTitle = el("h3", { id: "onb-network-title", class: "group-title", "data-icon": "network" });
  const networkDesc = el("p", { "data-role": "network-instruction" });
  const networkSettings = el("button", { type: "button", "data-action": "network-settings" }, "Open Local Network settings");
  const networkDevices = el("button", { type: "button", "data-action": "network-devices" }, "View devices in Network");
  const networkActions = el("div", { class: "onb-macos-actions" });
  networkActions.append(networkSettings, networkDevices);
  const networkHelp = el("details", { class: "onb-macos-help" });
  networkHelp.append(
    el("summary", {}, "Tetituts missing from the list?"),
    el("p", {}, "Open Tetituts on both computers and connect them to the same Wi-Fi or wired network. In Settings → Network, you can also enter the target computer’s IP address and select Check connection. If macOS asks for local network access, choose Allow."),
    el("p", {}, "If the Local Network settings show a + button, use it to select Tetituts from the Applications folder."),
  );
  let openedNetworkSettings = false;
  const networkMessage = el("p", { ...liveStatus, "data-role": "network-message" });
  network.append(networkTitle, networkDesc, networkActions, networkMessage, networkHelp);
  networkSettings.addEventListener("click", () => runOnce("local_network", networkSettings, async () => {
    if (network.hidden) return;
    networkMessage.textContent = "";
    try {
      await call("os_permissions_request", { which: "local_network" });
      if (dead) return;
      openedNetworkSettings = true;
      networkMessage.textContent = "";
      renderNetwork();
    } catch {
      if (!dead) networkMessage.textContent = "Open System Settings → Privacy & Security → Local Network and turn on Tetituts.";
    }
  }));
  networkDevices.addEventListener("click", () => ctx.show("connect"));
  const otherTitle = el("div", { class: "onb-actions onb-other", hidden: true });
  otherTitle.append(el("h3", {}, "Other permissions"));
  const list = el("ul", { class: "onb-list", "data-role": "list" });
  const actions = el("div", { class: "onb-actions" });
  const recheckBtn = el("button", { type: "button", "data-action": "recheck" }, "Recheck");
  actions.append(heading);
  if (isMac) {
    recheckBtn.textContent = "Recheck other permissions";
    otherTitle.append(recheckBtn);
  } else {
    actions.append(recheckBtn);
  }

  function stateOf(k) {
    const v = perms?.[k];
    return Object.hasOwn(LABEL, v) ? v : "unknown";
  }

  const isMissing = (s) => s === "denied" || s === "not_determined";
  const inputRoles = () => requestedRoles ?? configuredRoles;
  const reqMissing = () => isMac && macInputNeeds(perms, inputRoles()).label;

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
    if (dead || statusBusy) return;
    statusBusy = true;
    recheckBtn.setAttribute("aria-busy", "true");
    recheckBtn.setAttribute("aria-disabled", "true");
    const base = last_state;
    waitForRead(call("os_permissions_status")).then((r) => {
      if (dead || !same(last_state, base)) return;
      if (r && typeof r === "object") {
        recheck_result = r;
        recheck_base = base;
        if (!same(perms, r)) {
          perms = r;
          render();
        }
      }
    }, (e) => {
      if (!silent && same(last_state, base)) fail(e);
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

  function updatePoll() {
    const visible = !dead && !root.hasAttribute("hidden") && !doc.hidden;
    if (!isMac || !visible || !reqMissing()) {
      stopPoll();
      return;
    }
    if (pollTimer === null) {
      pollTimer = setInterval(() => refreshStatus(true), POLL_MS);
      pollTimer?.unref?.();
    }
  }

  function renderMacGuide() {
    if (!isMac || !perms || typeof perms !== "object") {
      guide.hidden = true;
      guide.replaceChildren();
      return;
    }
    const helpOpen = guide.querySelector('[data-role="macos-help"]')?.hasAttribute("open") ?? false;
    guide.hidden = false;
    const roles = inputRoles();
    const { accessibility: accMissing, monitoring: listenMissing } = macInputNeeds(perms, roles);

    const help = el("details", { class: "onb-macos-help", "data-role": "macos-help" });
    if (helpOpen) help.setAttribute("open", "");
    help.append(
      el("summary", {}, "Mouse or keyboard control isn’t working?"),
      el("p", {}, roles.target && !roles.source
        ? "To receive mouse and keyboard input, turn on Tetituts in System Settings → Privacy & Security → Accessibility."
        : "To control another computer, turn on Tetituts under Accessibility and Input Monitoring in System Settings → Privacy & Security. If Tetituts is missing, use the + button to add it from the Applications folder."),
      el("p", {}, "After changing permissions, choose Retry input capture in Settings if available. Restart Tetituts if macOS asks you to."),
    );
    const inputActions = el("div", { class: "onb-macos-actions" });
    if (accMissing) {
      const b = el("button", { type: "button", "data-action": "guide-accessibility" }, "Open Accessibility");
      b.addEventListener("click", () => request(isMissing(stateOf("accessibility")) ? "accessibility" : "post_events", "Accessibility", b));
      inputActions.append(b);
    }
    if (listenMissing) {
      const b = el("button", { type: "button", "data-action": "guide-listen" }, "Open Input Monitoring");
      b.addEventListener("click", () => request("listen_events", "Input Monitoring", b));
      inputActions.append(b);
    }
    const revealBtn = el("button", { type: "button", "data-action": "reveal-app" }, "Show app in Finder");
    revealBtn.addEventListener("click", () => runOnce("reveal", revealBtn, async () => {
      message.textContent = "";
      const p = await call("app_reveal_location");
      if (!dead) message.textContent = p ? `Opened app location: ${p}` : "Opened the app location.";
    }));
    const relaunchBtn = el("button", { type: "button", "data-action": "relaunch-app" }, "Restart app");
    relaunchBtn.addEventListener("click", () => runOnce("relaunch", relaunchBtn, () => {
      message.textContent = "";
      return call("app_relaunch");
    }));
    const helpActions = el("div", { class: "onb-macos-actions" });
    helpActions.append(revealBtn, relaunchBtn);
    help.append(helpActions);
    guide.replaceChildren();
    inputActions.children[0]?.setAttribute("data-primary", ""); // izin input yang hilang adalah langkah berikutnya
    if (accMissing || listenMissing) guide.append(el("h3", { class: "group-title", "data-icon": "input" }, "Enable mouse and keyboard permissions"), inputActions);
    guide.append(help);
  }

  let lanVisible = false;
  let guideFirst = false; // izin input yang hilang tampil di atas kartu jaringan
  function renderNetwork() {
    const status = stateOf("local_network");
    network.hidden = !isMac || !perms || status === "not_applicable";
    if (network.hidden) return;
    const detected = lanVisible && status !== "denied";
    const ready = detected || status === "granted";
    if (detected) networkTitle.textContent = "Devices found on the local network";
    else if (ready) networkTitle.textContent = "Local network access granted";
    else networkTitle.textContent = "Connect over the local network";
    if (ready) networkDesc.textContent = "Open Settings → Network to see available computers and choose a target device.";
    else if (openedNetworkSettings) networkDesc.textContent = "In Privacy & Security → Local Network, turn on Tetituts. Then select “View devices in Network” to find the target computer.";
    else networkDesc.textContent = "Turn on Tetituts in Local Network settings. If it’s already on, select “View devices in Network”.";
    if (ready && networkSettings === doc.activeElement) networkDevices.focus?.({ preventScroll: true });
    networkSettings.hidden = ready;
    networkHelp.hidden = ready;
    networkMessage.hidden = ready;
    const nextIsDevices = ready || openedNetworkSettings;
    networkSettings.removeAttribute("data-primary");
    networkDevices.removeAttribute("data-primary");
    if (!reqMissing()) (nextIsDevices ? networkDevices : networkSettings).setAttribute("data-primary", "");
  }

  function btnTextFor(k, s) {
    if (isMac && SETTINGS_ONLY.has(k) && (isMissing(s) || s === "unknown")) {
      return "Open System Settings";
    }
    return BTN[s];
  }

  function render() {
    if (dead) return;
    const act = doc.activeElement;
    const inGuide = act && guide.contains(act);
    const guideAction = inGuide ? act.getAttribute("data-action") : null;
    const keepPerm = act && root.contains(act) ? act?.closest?.("[data-perm]")?.getAttribute?.("data-perm") : null;
    const keepAction = keepPerm ? act.getAttribute("data-action") : null;
    if (!perms || typeof perms !== "object") {
      summary.textContent = "Loading permission status…";
      guide.hidden = true;
      network.hidden = true;
      otherTitle.hidden = true;
      summary.hidden = false;
      guide.replaceChildren();
      list.replaceChildren();
      stopPoll();
      return;
    }
    renderMacGuide();
    renderNetwork();
    const first = !!reqMissing();
    if (isMac && first !== guideFirst) {
      // Hanya saat urutan berubah, agar fokus tidak lepas pada setiap pemeriksaan berkala.
      guideFirst = first;
      root.replaceChildren(actions, summary, ...(first ? [guide, network, otherTitle] : [network, otherTitle, guide]), message, list);
      if (act && root.contains(act)) {
        (act === networkSettings && networkSettings.hidden ? networkDevices : act).focus?.();
      }
    }
    otherTitle.hidden = !isMac;
    summary.hidden = isMac;

    let need = 0, unknown = 0, granted = 0, retry = 0, waiting = 0, paused = 0;
    const rows = PERMS.filter(([k]) => (network.hidden || k !== "local_network") && (bleAvailable || k !== "bluetooth")).map(([k, name, why]) => {
      const s = stateOf(k);
      const live = accessStatus(access?.[k]);
      const portal = !live && os === "linux" && (k === "post_events" || k === "listen_events") && s === "not_determined";
      const btnText = portal || live ? null : btnTextFor(k, s);
      if (live?.retry) retry++;
      else if (live?.state === "pending") waiting++;
      else if (live?.state === "paused") paused++;
      else if (live?.state === "granted" || (!live && s === "granted")) granted++;
      else if (!live && !portal && isMissing(s)) need++;
      else if (!live && s === "unknown") unknown++;
      const li = el("li", { class: "onb-row panel-group", "data-perm": k });
      const info = el("div");
      info.append(
        el("strong", { "data-role": "name" }, name),
        el("p", { "data-role": "why" }, portal ? "Wayland asks for approval when a control session starts." : isMac && k === "bluetooth" ? "Optional for Bluetooth connections." : why),
      );
      const optional = isMac && isMissing(s) && ((k === "listen_events" && !inputRoles().source) ||
        (k === "post_events" && !inputRoles().target) || (k === "accessibility" && !inputRoles().source && !inputRoles().target));
      li.append(info, el("span", { class: "onb-state", "data-state": live?.state ?? s, "data-role": "state" },
        live?.text ?? (portal ? "When a session starts" : optional ? "Optional" : LABEL[s])));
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
    } else if (inGuide) {
      const again = guideAction ? guide.querySelector(`[data-action="${guideAction}"]`) : guide.querySelector("summary");
      (again ?? guide.querySelector('[data-action="guide-accessibility"]') ?? guide.querySelector('[data-action="guide-listen"]') ?? guide.querySelector("summary"))?.focus?.();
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
    updatePoll();
  }

  recheckBtn.addEventListener("click", () => {
    message.textContent = "";
    refreshStatus(false);
  });

  const onFocus = () => {
    if (!isMac || dead || root.hidden || !perms) return;
    refreshStatus(true);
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

  root.replaceChildren(actions, summary, ...(isMac ? [network, otherTitle, guide] : []), message, list);
  function hasLanDevice(state) {
    return !!state?.candidates?.some((c) => c.source === "lan")
      || !!state?.peers?.some((p) => p.online && p.route?.kind === "lan");
  }
  const initial = ctx.state?.get?.();
  access = linuxAccess(initial);
  lanVisible = hasLanDevice(initial);
  bleAvailable = availableBackends(initial?.support, os, initial?.backends).ble;
  perms = last_state = initial?.os_permissions ?? null;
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
      const changed = (isMac && !requestedRoles && !same(roles, configuredRoles)) || !same(access, input);
      access = input;
      configuredRoles = roles;
      const detected = hasLanDevice(state);
      if (lanVisible !== detected) {
        lanVisible = detected;
        renderNetwork();
      }
      const sp = state?.os_permissions ?? null;
      last_state = sp;
      const { ble } = availableBackends(state?.support, os, state?.backends);
      const keepRecheck = recheck_result && same(sp, recheck_base);
      if (!keepRecheck) recheck_result = null;
      if (!changed && bleAvailable === ble && (keepRecheck || same(sp, perms))) return;
      bleAvailable = ble;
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
