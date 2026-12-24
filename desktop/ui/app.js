import * as ipc from "./lib/ipc.js";
import * as state from "./lib/state.js";
import { availableBackends, localOs, sessionOs } from "./lib/support.js";

import { controlRequests, macInputNeeds, macInputRoles } from "./lib/control.js";
import { mountNavigation } from "./lib/navigation.js";
import { deviceLabel } from "./lib/device-label.js";
import { watchPairing } from "./lib/pairing.js";
import { preventRepeatedEnter } from "./lib/dom.js";
import { mountFeedback } from "./lib/feedback.js";
import { mountNotices } from "./lib/notices.js";
import { guardRestarts } from "./lib/restart.js";

export { MENUS } from "./lib/navigation.js";
export const PANELS = ["home", "devices", "onboarding", "layout", "transfer", "broadcast", "connect", "settings"];

export async function start(doc = globalThis.document) {
  const drops = new Map();
  const feedback = mountFeedback(doc);
  const sections = {};
  for (const s of doc.querySelectorAll("[data-panel]")) sections[s.getAttribute("data-panel")] = s;
  const main = doc.querySelector("main");
  const local = doc.querySelector("[data-local]");
  const localName = doc.querySelector("[data-local-name]");
  const localStatus = doc.querySelector("[data-local-status]");
  let currentPanel;
  const history = [];
  let updateVersion, permissionsNeeded = false;
  function settingsAttention() {
    const labels = [];
    if (permissionsNeeded) labels.push("system permissions need attention");
    if (updateVersion) labels.push(`version ${updateVersion} available`);
    if (labels.length) {
      settingsNav?.setAttribute("data-attention", "true");
      settingsNav?.setAttribute("aria-label", `Settings, ${labels.join(", ")}`);
    } else {
      settingsNav?.removeAttribute("data-attention");
      settingsNav?.removeAttribute("aria-label");
    }
  }

  const transferNav = doc.querySelector('[data-nav="transfer"]');
  const settingsNav = doc.querySelector('[data-nav="settings"]');
  const pairingDialog = () => sections.devices?.querySelector('[role="dialog"]');
  const notices = mountNotices(doc, sections, show, () => sections[currentPanel]);
  const mounted = {};
  const restarts = guardRestarts(doc, mounted, sections, notices.notify);
  let captureNotice;
  let bluetoothNotice;
  let listenNotice = 0;
  let loginNotice = 0;
  const listenerMismatch = s => s?.settings?.listening && s.me && (!s.me.listening || s.me.port !== s.settings.port);

  let currentKnown = false;
  const startup = doc.querySelector("[data-startup]");
  function focusWorkspace() {
    const target = sections[currentPanel] ?? main;
    target?.setAttribute("tabindex", "-1");
    target?.focus?.({ preventScroll: true });
  }
  function revealWorkspace() {
    if (!startup || startup.hidden) return;
    const restoreFocus = startup.contains(doc.activeElement);
    startup.hidden = true;
    doc.querySelector("body").removeAttribute("data-starting");
    for (const selector of ["[data-sidebar]", "[data-toolbar]"]) {
      doc.querySelector(selector)?.removeAttribute("inert");
    }
    if (restoreFocus) focusWorkspace();
  }
  let retrying = false;
  const recovery = doc.querySelector("[data-state-recovery]");
  const stateStatus = doc.querySelector("[data-state-status]");
  const retryState = doc.querySelector("[data-retry-state]");
  const recoverControl = doc.querySelector("[data-recover-control]");
  const recoverStatus = doc.querySelector("[data-recover-status]");
  // Preserve keyboard focus while waiting. Native disabled buttons drop
  // focus to the document before the user can read a failure or retry.
  function waiting(button, busy) {
    for (const attr of ["aria-disabled", "aria-busy"]) {
      if (busy) button?.setAttribute(attr, "true");
      else button?.removeAttribute(attr);
    }
  }
  let stopped = false;
  async function recoverWithoutState() {
    if (stopped || currentKnown || recoverControl.hasAttribute("aria-busy")) return;
    waiting(recoverControl, true);
    // Keep the fallback visible even if the request never settles. Retrying a
    // status read is safe while a control request may still take effect.
    recoverStatus.textContent = "Requesting control… You can also use the return shortcut on the controlling computer.";
    try {
      const requested = await ipc.invoke("recover_control");
      if (stopped || currentKnown) return;
      recoverStatus.textContent = requested ? "Return requested." : "No active control session was found.";
      await connectState();
    } catch {
      if (!stopped && !currentKnown) {
        recoverStatus.textContent = "Could not request control. Use the return shortcut on the controlling computer.";
      }
    } finally {
      waiting(recoverControl, false);
    }
  }
  for (const action of [retryState, recoverControl]) action?.addEventListener("keydown", preventRepeatedEnter);
  recoverControl?.addEventListener("click", recoverWithoutState);
  async function connectState() {
    if (stopped || currentKnown || retrying) return;
    retrying = true;
    const retry = recovery && !recovery.hidden;
    // Mark only the button busy on a retry. The live messages inside main
    // must stay readable while either request is pending.
    if (!retry) main?.setAttribute("aria-busy", "true");
    if (retry && stateStatus) stateStatus.textContent = "Checking device status…";
    waiting(retryState, true);
    try {
      await state.start(() => {
        currentKnown = false;
        revealWorkspace();
        if (recovery) recovery.hidden = false;
        if (retry && stateStatus) {
          stateStatus.textContent = "Device status is still unavailable. Retry the connection or check the Tetituts menu.";
        }
      });
    } finally {
      retrying = false;
      if (!retry) main?.removeAttribute("aria-busy");
      waiting(retryState, false);
    }
  }
  retryState?.addEventListener("click", connectState);
  let ready;
  const firstState = new Promise(resolve => { ready = resolve; });
  const ctx = {
    os: localOs(doc.defaultView?.navigator) ?? localOs(),
    firstState,
    idleOnLaunch: restarts.idle,
    ipc: { ...ipc, invoke(cmd, args) {
      if (!currentKnown && (["app_update_install", "files_send", "transfer_drag", "clipboard_send", "broadcast_start", "transfer_resolve"].includes(cmd)
        || (cmd === "focus_set" && args?.target?.type !== "local")
        || (cmd === "transfer_answer" && args?.accept))) {
        return Promise.reject(new Error("Current device state is unavailable. Retry the connection before sharing."));
      }
      if (cmd === "app_relaunch" || cmd === "app_update_install") {
        return restarts.run(() => ipc.invoke(cmd, args));
      }
      return ipc.invoke(cmd, args);
    } },
    state,
    toast: feedback.toast,
    show(name, opts) { return show(name, true, opts); },
    canComparePairing: () => !!mounted.devices && !!sections.devices?.querySelector('[data-slot="dialog"]'),
    showPairing() {
      revealWorkspace();
      show("devices", true);
    },
    back() {
      const previous = history.at(-1);
      if (!previous || !show(previous.name, false, { back: true })) return;
      if (main) main.scrollTop = previous.scroll;
      const section = sections[previous.name];
      section.setAttribute("tabindex", "-1");
      const target = previous.key
        ? Array.from(section.querySelectorAll("[data-fk]")).find(el => el.getAttribute("data-fk") === previous.key)
        : previous.element;
      if (target && doc.contains(target) && !target.closest?.("[hidden]") && !target.disabled) target.focus?.({ preventScroll: true });
      if (!target || doc.activeElement !== target) section.focus?.({ preventScroll: true });
    },
    chooseFiles() {
      if (restarts.pending()) return ctx.notify("Wait for the restart to finish before choosing files.");
      if (show("transfer", true)) mounted.transfer?.showPicker();
    },
    toggleClipboard() { return mounted.transfer?.toggleClipboard(); },
    clipboardPending() { return !!mounted.transfer?.clipboardPending(); },
    clipboardRecovery() { return mounted.transfer?.clipboardRecovery(); },
    checkClipboard() { return mounted.transfer?.checkClipboard(); },
    refreshClipboard() { mounted.home?.refreshClipboard(); },
    on_file_drop(fn, onDrag, onMove) {
      drops.set(fn, { onDrag, onMove });
      return () => drops.delete(fn);
    },
    notify: notices.notify,
    dismiss_notice: notices.dismiss,
    update_available(version) {
      updateVersion = version;
      settingsAttention();
      navigation.sync();
    },
  };

  const requests = controlRequests(ctx, () => {
    navigation.updateSession();
    mounted.home?.update(state.get());
    mounted.devices?.updateControl();
  });
  const { controlPeer, recover, recheck, pendingControl } = requests;
  // The toolbar and the panel share one Stop, including a cancellation
  // sent before the first active snapshot. Keep recovery available even
  // if the Broadcast panel failed to load.
  Object.assign(ctx, {
    controlPeer, recheck,
    recover: () => mounted.broadcast?.stopActive() ?? recover(),
    pendingControl: () => pendingControl() ?? mounted.broadcast?.pendingStop(),
    updateBroadcastStop: () => navigation.updateSession(),
  });
  const navigation = mountNavigation(doc, show, ctx);
  const onboardingNav = doc.querySelector('[data-view="onboarding"]');
  const pairing = watchPairing(ctx);
  // Fetch the panel graphs together but mount them in a stable order. The
  // navigation and the first device snapshot must see all mounted panels.
  const names = PANELS.filter(name => sections[name]);
  const modules = await Promise.allSettled(names.map(name =>
    ipc.waitForRead(import(`./panels/${name}.js`), 15000)));
  for (const [i, name] of names.entries()) {
    const root = sections[name];
    const result = modules[i];
    try {
      if (result.status === "rejected") throw result.reason;
      mounted[name] = result.value.mount(root, ctx);
    } catch {
      const error = doc.createElement("p");
      error.setAttribute("aria-live", "assertive");
      error.setAttribute("aria-atomic", "true");
      error.textContent = `Could not open ${root.getAttribute("aria-label") ?? name}. Save any drafts in other views before reloading.`;
      const reload = doc.createElement("a");
      reload.setAttribute("href", "index.html");
      reload.setAttribute("data-reload-panel", "");
      reload.textContent = "Reload workspace";
      root.replaceChildren(error, reload);
    }
  }

  function show(name, focus = false, opts = {}) {
    if (!sections[name] || (name !== "devices" && pairingDialog())) return false;
    if (name === "onboarding" && onboardingNav?.hasAttribute("data-unavailable")) return show("settings", focus);
    if (opts.back) history.pop();
    else if (!focus || opts.offer || opts.update) history.length = 0;
    else if (currentPanel && currentPanel !== name) {
      // One breadcrumb per destination. Keep only the live part of the path
      // when a permission or setup shortcut returns to an earlier panel.
      const visited = history.findIndex(entry => entry.name === name);
      if (visited >= 0) history.length = visited;
      else history.push({
        name: currentPanel, scroll: main?.scrollTop ?? 0,
        element: doc.activeElement, key: doc.activeElement?.getAttribute?.("data-fk"),
      });
    }
    if (currentPanel !== name) feedback.hide();
    currentPanel = name;
    notices.opened(name, opts);
    const changed = sections[name].hidden;
    for (const [n, el] of Object.entries(sections)) {
      if (n === name) el.removeAttribute("hidden");
      else el.setAttribute("hidden", "");
    }
    navigation.select(name, !!history.length);
    if (name === "onboarding") mounted.onboarding?.setInputRoles(opts.inputRoles);
    // The window may have been resized while the map was hidden.
    if (changed && name === "home") mounted.home?.resize();
    if (main && changed) main.scrollTop = 0;
    if (focus) {
      sections[name].setAttribute("tabindex", "-1");
      let dest = sections[name];
      if (name === "layout" && opts.device) {
        dest = mounted.layout?.showDevice(opts.device) ?? dest;
      } else if (name === "connect" && opts.manual) {
        dest = mounted.connect?.showManual() ?? dest;
      } else if (name === "connect" && opts.bluetooth) {
        dest = mounted.connect?.showBluetooth() ?? dest;
      } else if (name === "devices" && opts.add) {
        dest = mounted.devices?.showAddDevice() ?? dest;
      } else if (name === "devices" && opts.device) {
        dest = mounted.devices?.showDevice(opts.device, opts.permission) ?? dest;
      } else if (name === "devices" && opts.clipboardFor) {
        dest = mounted.devices?.showClipboardPermission(opts.clipboardFor, opts.direction) ?? dest;
      } else if (name === "devices" && opts.filesFor) {
        dest = mounted.devices?.showFilePermission(opts.filesFor) ?? dest;
      } else if (name === "transfer" && opts.clipboard) {
        dest = dest.querySelector("[data-clipboard-title]") ?? dest;
      } else if (name === "transfer") {
        const review = opts.review && dest.querySelector("[data-send-review]");
        if (!opts.offer && review && !review.hidden) {
          dest = review;
        } else {
          const item = opts.offer
            ? Array.from(dest.querySelectorAll("[data-transfer]")).find(row => row.getAttribute("data-transfer") === opts.offer)
            : dest.querySelector("[data-awaiting]");
          const offer = item?.getAttribute("data-transfer");
          const accept = item?.querySelector(`[data-fk="t:${offer}|accept"]`);
          // Enter on the badge must never carry through to an offer decision.
          dest = opts.pending ? item || dest : accept || item?.querySelector("input") || item || dest;
          if (currentKnown && opts.offer && !item?.hasAttribute("data-awaiting")) ctx.notify("This offer is no longer pending.");
        }
      } else if (name === "settings" && opts.destination) {
        dest = dest.querySelector('[data-action="pick-dir"]') ?? dest;
      } else if (name === "settings" && opts.login) {
        const retry = dest.querySelector('[data-action="retry-autostart"]');
        dest = retry && !retry.hidden && !retry.disabled ? retry : dest.querySelector('[data-field="autostart"]') ?? dest;
      } else if (name === "settings" && opts.shortcut) {
        const key = dest.querySelector('[data-field="chord_key"]');
        const details = key?.closest("details");
        if (details) details.open = true;
        dest = key ?? dest;
      } else if (name === "settings" && opts.network) {
        dest = dest.querySelector('[data-field="port"]') ?? dest;
        const editor = dest.closest("details");
        if (editor) editor.open = true;
      } else if (name === "settings" && opts.listening) {
        dest = dest.querySelector('[data-field="listening"]') ?? dest;
      } else if (name === "settings" && opts.sharedPointer) {
        const help = dest.querySelector('[data-role="shared-pointer-note"]')?.closest("details");
        if (help) help.open = true;
        dest = dest.querySelector('[data-field="shared_pointer"]') ?? dest;
      } else if (name === "settings" && (opts.control || opts.capture)) {
        const retry = dest.querySelector('[data-action="retry-capture"]');
        dest = opts.capture && retry && !retry.closest("[hidden]") ? retry : dest.querySelector('[data-field="controller"]') ?? dest;
      } else if (name === "settings" && (opts.wayland || opts.bluetooth || opts.drag)) {
        const field = opts.wayland ? "wayland" : opts.bluetooth ? "ble" : "drag_native";
        const toggle = dest.querySelector(`[data-field="exp_${field}"]`);
        const retry = opts.remoteInput && dest.querySelector('[data-action="retry-remote-input"]');
        const unavailable = toggle?.closest("details");
        if (retry && !retry.disabled && !retry.closest("[hidden]")) dest = retry;
        else if (unavailable) {
          unavailable.open = true;
          dest = unavailable.querySelector("summary") ?? dest;
        } else if (toggle && !toggle.disabled) dest = toggle;
      } else if (name === "settings" && opts.update) {
        const updates = dest.querySelector("[data-app-updates]");
        if (updates && !updates.hidden) dest = updates;
      }
      dest.focus?.();
      if (dest !== sections[name]) dest.scrollIntoView?.({ block: opts.clipboard ? "start" : "nearest" });
    }
    return true;
  }
  show(sections.home ? "home" : "devices");
  pairing.ready();

  const push = (s) => {
    currentKnown = !!s;
    pairing.update(s);
    if (currentKnown) {
      revealWorkspace();
      ready();
    }
    requests.reconcile(s);
    if (recovery) {
      const restoreFocus = currentKnown && !recovery.hidden && recovery.contains(doc.activeElement);
      recovery.hidden = currentKnown;
      if (currentKnown && recoverStatus) recoverStatus.textContent = "";
      if (restoreFocus) focusWorkspace();
    }
    if (listenNotice && s?.me && s.settings && !listenerMismatch(s)) {
      ctx.dismiss_notice(listenNotice);
      listenNotice = 0;
    }
    if (local && localName) {
      const name = s?.me?.name ? deviceLabel(s, s.me.id, s.me.name) : "";
      if (localName.textContent !== name) localName.textContent = name;
      if (localStatus) {
        const peers = s?.peers ?? [];
        const online = peers.filter(p => p.online && !p.pending_pair).length;
        const status = online ? `${online} of ${peers.length} connected` :
          peers.some(p => p.pending_pair) ? "Pairing…" :
          peers.some(p => p.connecting) ? "Connecting…" :
          peers.length ? "No connections" : "Local only";
        if (localStatus.textContent !== status) localStatus.textContent = status;
        localStatus.setAttribute("data-online", String(online > 0));
      }
      local.hidden = !name;
    }
    if (bluetoothNotice && s && (!s.settings?.experimental?.ble || s.backends?.radio)) {
      ctx.dismiss_notice(bluetoothNotice);
      bluetoothNotice = null;
    }
    if (captureNotice && (s?.capture === "running" || (!s?.settings?.shared_pointer && !s?.me?.controller))) {
      ctx.dismiss_notice(captureNotice);
      captureNotice = null;
    }
    if (onboardingNav) {
      const isMac = sessionOs(s?.backends, ctx.os) === "macos";
      const p = s?.os_permissions;
      const needPerm = isMac && macInputNeeds(p, macInputRoles(s)).label;
      // Di Windows/Linux tanpa izin yang perlu ditindaklanjuti, menu ini hanya berisi
      // "Tidak berlaku": sembunyikan agar navigasi tidak menambah pilihan kosong.
      const { ble } = availableBackends(s?.support, ctx.os, s?.backends);
      const portalIssue = s?.backends?.wayland && [s.remote_input, s.capture].some(v => v === "permission_denied" || v === "failed");
      const nothingToDo = !isMac && !portalIssue && p && Object.entries(p).every(([key, v]) =>
        (key === "bluetooth" && !ble) || v === "granted" || v === "not_applicable");
      navigation.setPermissionAvailability(!nothingToDo);
      permissionsNeeded = !!needPerm;
      settingsAttention();
      if (needPerm) {
        onboardingNav.setAttribute("data-attention", "true");
        onboardingNav.setAttribute("aria-label", "System permissions need attention");
      } else {
        onboardingNav.removeAttribute("data-attention");
        onboardingNav.removeAttribute("aria-label");
      }
    }
    const pending = (s?.transfers ?? []).filter(t => t.direction === "receive" && ["offered", "conflict"].includes(t.state?.type));
    if (currentKnown) notices.reconcile(pending);
    if (transferNav) {
      const count = pending.length;
      if (count) {
        transferNav.setAttribute("data-pending", String(count));
        transferNav.setAttribute("aria-label", `Sharing, ${count} pending transfer${count === 1 ? "" : "s"}`);
      } else {
        transferNav.removeAttribute("data-pending");
        transferNav.removeAttribute("aria-label");
      }
    }
    const prior = doc.activeElement;
    navigation.update(s, pending.length);
    if (prior?.hidden && (prior.hasAttribute("data-session-return") || prior.hasAttribute("data-check-session"))) {
      const panel = sections[currentPanel];
      panel.setAttribute("tabindex", "-1");
      panel.focus?.({ preventScroll: true });
    }
    for (const p of Object.values(mounted)) {
      try {
        p.update(s);
      } catch (e) {
        ctx.notify(`Could not update this panel. ${e?.message ?? e}`);
      }
    }
  };
  const stopState = state.subscribe(push);
  const stopDrop = ipc.onFileDrop((paths, position) => {
    restarts.markActive();
    if (restarts.pending()) return ctx.notify("Wait for the restart to finish, then drop the files again.");
    for (const fn of [...drops.keys()]) fn(paths, currentKnown ? position : undefined);
  }, (active) => {
    if (active) restarts.markActive();
    for (const { onDrag } of [...drops.values()]) onDrag?.(active);
  }, (position) => {
    for (const { onMove } of [...drops.values()]) onMove?.(currentKnown ? position : undefined);
  });

  const stopOpenTransfers = ipc.listen("tetituts://open-transfers", (offer) => {
    if (!show("transfer", true, {offer})) ctx.notify("Finish pairing to view the transfer.", { panel: "transfer", label: "View transfer", offer });
  });
  const stopNotice = ipc.listen(ipc.EVENTS.notice, (ev) => {
    if (typeof ev === "object" && ev?.code === "identify") return;
    if (ev?.code === "shortcut_restored") return navigation.shortcutRestored();
    const msg = typeof ev === "string" ? ev : ev?.message;
    if (!msg) return;
    if (ev?.code === "profile_devices" || ev?.code === "peers_rusak") {
      return ctx.notify(msg, { panel: "devices", label: "Review devices" });
    }
    if (ev?.code === "profile_settings") return ctx.notify(msg, { panel: "settings", label: "Review settings" });
    if (ev?.code === "profile_layout") return ctx.notify(msg, { panel: "layout", label: "Review layout" });
    if (ev?.code === "folder_penerimaan") {
      return ctx.notify(msg, { panel: "settings", destination: true, label: "Review destination" });
    }
    if (ev?.code === "autostart_failed" || ev?.code === "autostart_restored") {
      const failed = ev.code === "autostart_failed";
      mounted.settings?.loginIssue(failed ? msg : "");
      if (loginNotice) ctx.dismiss_notice(loginNotice);
      loginNotice = failed && sections.settings.hidden
        ? ctx.notify(msg, { panel: "settings", login: true, label: "Review sign-in" }) : 0;
      return;
    }
    if (ev?.code === "shortcut_reset") {
      return ctx.notify(msg, { panel: "settings", shortcut: true, label: "Review shortcut" });
    }
    if (ev?.code === "edge_send") return ctx.notify(msg, { panel: "transfer", label: "Open Sharing" });
    if (ev?.code === "shortcut_failed") return navigation.shortcutFailed(msg);
    if (ev?.code === "listen_gagal" && mounted.settings) {
      mounted.settings.listenFailed(msg);
      if (sections.settings.hidden && listenerMismatch(state.get())) {
        listenNotice = ctx.notify(msg, { panel: "settings", network: true, label: "Open Settings" });
      }
      return;
    }
    if (ev?.code === "ble") {
      const s = state.get();
      if (!s?.backends?.radio) {
        bluetoothNotice = ctx.notify(msg, { panel: "connect", bluetooth: true, label: "Open Bluetooth" });
      }
      return;
    }
    if (ev?.code === "capture_berhenti") {
      const s = state.get();
      const needsPermission = sessionOs(s?.backends, ctx.os) === "macos" && macInputNeeds(s?.os_permissions, { source: true }).label;
      const previous = captureNotice;
      captureNotice = ctx.notify(msg, needsPermission
        ? { panel: "onboarding", inputRoles: { source: true }, label: "System permissions" }
        : { panel: "settings", capture: true, label: "Input settings" });
      if (previous !== captureNotice) ctx.dismiss_notice(previous);
    } else ctx.notify(msg);
  });
  // Register before app_state emits startup notices, but an optional notice
  // listener must never leave the workspace waiting indefinitely.
  await ipc.waitForRead(stopNotice.ready, 2000).catch(() => {});
  await connectState();

  return {
    ctx,
    show,
    mounted,
    stop() {
      restarts.stop();
      notices.stop();
      stopped = true;
      for (const action of [retryState, recoverControl]) action?.removeEventListener("keydown", preventRepeatedEnter);
      retryState?.removeEventListener("click", connectState);
      recoverControl?.removeEventListener("click", recoverWithoutState);
      feedback.stop();
      navigation.stop();
      requests.stop();
      stopState();
      state.reset();
      stopDrop();
      pairing.stop();
      stopNotice();
      stopOpenTransfers();
      for (const p of Object.values(mounted)) p.unmount();
    },
  };
}

if (globalThis.document?.querySelector?.("[data-panel]")) {
  start().catch(() => {
    const status = document.querySelector("[data-startup-status]");
    if (status) status.textContent = "Could not open your workspace.";
    const help = document.querySelector("[data-startup] details");
    if (help) help.open = true;
  });
}
