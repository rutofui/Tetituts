import * as ipc from "./lib/ipc.js";
import * as state from "./lib/state.js";
import { availableBackends, localOs } from "./lib/support.js";

import { controlRequests, macInputNeeds, macInputRoles } from "./lib/control.js";
import { mountNavigation, parentMenu } from "./lib/navigation.js";
import { deviceLabel } from "./lib/device-label.js";
import { mountFeedback } from "./lib/feedback.js";

export { MENUS } from "./lib/navigation.js";
export const PANELS = ["home", "devices", "onboarding", "layout", "transfer", "broadcast", "connect", "settings"];

export async function start(doc = globalThis.document) {
  const drops = new Map();
  const feedback = mountFeedback(doc);
  const sections = {};
  for (const s of doc.querySelectorAll("[data-panel]")) sections[s.getAttribute("data-panel")] = s;
  const noticeEl = doc.querySelector("[data-notice]");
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
  let noticeTimer = null;
  let noticeSeq = 0; // identitas pemberitahuan yang sedang tampil
  let noticeOffer = null;
  let noticePanel = null;
  let listenNotice = 0;
  const listenerMismatch = s => s?.settings?.listening && s.me && (!s.me.listening || s.me.port !== s.settings.port);
  const clearNotice = () => {
    clearTimeout(noticeTimer);
    noticeTimer = null;
    noticeOffer = null;
    noticePanel = null;
    if (noticeEl) noticeEl.textContent = "";
  };

  let currentKnown = false;
  let retrying = false;
  const recovery = doc.querySelector("[data-state-recovery]");
  const retryState = doc.querySelector("[data-retry-state]");
  async function connectState() {
    if (retrying) return;
    retrying = true;
    main?.setAttribute("aria-busy", "true");
    if (retryState) retryState.disabled = true;
    try {
      await state.start(() => {
        currentKnown = false;
        if (recovery) recovery.hidden = false;
      });
    } finally {
      retrying = false;
      main?.removeAttribute("aria-busy");
      if (retryState) retryState.disabled = false;
    }
  }
  retryState?.addEventListener("click", connectState);
  let ready;
  const firstState = new Promise(resolve => { ready = resolve; });
  const ctx = {
    os: localOs(doc.defaultView?.navigator) ?? localOs(),
    firstState,
    ipc: { ...ipc, invoke(cmd, args) {
      if (!currentKnown && (["app_update_install", "files_send", "transfer_drag", "clipboard_send", "broadcast_start", "transfer_resolve"].includes(cmd)
        || (cmd === "focus_set" && args?.target?.type !== "local")
        || (cmd === "transfer_answer" && args?.accept))) {
        return Promise.reject(new Error("Current device state is unavailable. Retry the connection before sharing."));
      }
      return ipc.invoke(cmd, args);
    } },
    state,
    toast: feedback.toast,
    show(name, opts) { return show(name, true, opts); },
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
      if (show("transfer", true)) mounted.transfer?.showPicker();
    },
    toggleClipboard() { return mounted.transfer?.toggleClipboard(); },
    clipboardPending() { return !!mounted.transfer?.clipboardPending(); },
    refreshClipboard() { mounted.home?.refreshClipboard(); },
    on_file_drop(fn, onDrag, onMove) {
      drops.set(fn, { onDrag, onMove });
      return () => drops.delete(fn);
    },
    // Kembalikan identitas pemberitahuan; dismiss_notice(id) hanya menutupnya bila masih tampil.
    dismiss_notice(id) {
      if (id && id === noticeSeq) clearNotice();
    },
    update_available(version) {
      updateVersion = version;
      settingsAttention();
      navigation.sync();
    },
    notify(text, opts) {
      if (!noticeEl || (opts?.ifIdle && noticeEl.textContent)) return 0;
      const id = ++noticeSeq;
      clearTimeout(noticeTimer);
      noticeTimer = null;
      noticePanel = opts?.panel ?? null;
      noticeOffer = opts?.offer ?? null;
      const msg = String(text ?? "");
      noticeEl.textContent = msg;
      if (!msg) return id;
      const target = opts?.panel;
      if (typeof target === "string" && sections[target]) {
        const b = doc.createElement("button");
        b.setAttribute("type", "button");
        b.setAttribute("data-action", "notice-open");
        b.textContent = opts?.label || "Open";
        b.addEventListener("click", () => {
          show(target, true, opts);
        });
        noticeEl.append(b);
      } else {
        noticeTimer = setTimeout(() => {
          noticeTimer = null;
          noticeEl.textContent = "";
        }, Math.max(6000, msg.length * 70)); // pesan panjang butuh waktu baca lebih lama
        noticeTimer?.unref?.();
      }
      const x = doc.createElement("button");
      x.setAttribute("type", "button");
      x.setAttribute("data-action", "notice-dismiss");
      x.setAttribute("aria-label", "Dismiss notification");
      x.setAttribute("data-tooltip", "Dismiss notification");
      x.textContent = "×";
      x.addEventListener("click", clearNotice);
      noticeEl.append(x);
      return id;
    },
  };

  const mounted = {};
  const requests = controlRequests(ctx, () => {
    navigation.updateSession();
    mounted.home?.update(state.get());
    mounted.devices?.updateControl();
  });
  const { controlPeer, recover, recheck, pendingControl } = requests;
  Object.assign(ctx, { controlPeer, recover, recheck, pendingControl });
  const navigation = mountNavigation(doc, show, ctx);
  const onboardingNav = doc.querySelector('[data-view="onboarding"]');
  for (const name of PANELS) {
    const root = sections[name];
    if (!root) continue;
    try {
      const mod = await import(`./panels/${name}.js`);
      mounted[name] = mod.mount(root, ctx);
    } catch (e) {
      ctx.notify(`Could not open ${root.getAttribute("aria-label") ?? name}. ${e?.message ?? e}`);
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
    if (name === noticePanel) clearNotice();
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
      } else if (name === "devices" && opts.add) {
        dest = mounted.devices?.showAddDevice() ?? dest;
      } else if (name === "devices" && opts.device) {
        dest = mounted.devices?.showDevice(opts.device) ?? dest;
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
      } else if (name === "settings" && opts.control) {
        dest = dest.querySelector('[data-field="controller"]') ?? dest;
      } else if (name === "settings" && opts.wayland) {
        const wayland = dest.querySelector('[data-field="exp_wayland"]');
        const unavailable = wayland?.closest("details");
        if (unavailable) {
          unavailable.open = true;
          dest = unavailable.querySelector("summary") ?? dest;
        } else if (wayland && !wayland.disabled) dest = wayland;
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

  const push = (s) => {
    currentKnown = !!s;
    if (currentKnown) ready();
    requests.reconcile(s);
    if (recovery) recovery.hidden = currentKnown;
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
    if (onboardingNav) {
      const isMac = (ctx.os ?? localOs()) === "macos";
      const p = s?.os_permissions;
      const needPerm = isMac && macInputNeeds(p, macInputRoles(s)).label;
      // Di Windows/Linux tanpa izin yang perlu ditindaklanjuti, menu ini hanya berisi
      // "Tidak berlaku": sembunyikan agar navigasi tidak menambah pilihan kosong.
      const { ble } = availableBackends(s?.support, ctx.os, s?.backends);
      const nothingToDo = !isMac && p && Object.entries(p).every(([key, v]) =>
        (key === "bluetooth" && !ble) || v === "granted" || v === "not_applicable");
      if (nothingToDo) onboardingNav.setAttribute("data-unavailable", "");
      else onboardingNav.removeAttribute("data-unavailable");
      onboardingNav.hidden = !!nothingToDo || parentMenu(currentPanel) !== "settings";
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
    if (transferNav) {
      if (noticeOffer && !pending.some(t => t.offer === noticeOffer)) clearNotice();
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
    for (const fn of [...drops.keys()]) fn(paths, currentKnown ? position : undefined);
  }, (active) => {
    for (const { onDrag } of [...drops.values()]) onDrag?.(active);
  }, (position) => {
    for (const { onMove } of [...drops.values()]) onMove?.(currentKnown ? position : undefined);
  });

  // Dialog baru bisa menerima fokus setelah panelnya terlihat.
  const focusDialog = () => {
    const d = sections.devices?.querySelector('[role="dialog"]');
    d?.focus?.();
    return !!d;
  };
  const stopPairing = ipc.listen(ipc.EVENTS.pairing, (ev) => {
    if (ev?.type !== "pairing_prompt") return;
    show("devices", true);
    if (!focusDialog()) queueMicrotask(focusDialog); // pendengar panel bisa berjalan setelah pendengar ini
  });
  const stopOpenTransfers = ipc.listen("tetituts://open-transfers", (offer) => {
    if (!show("transfer", true, {offer})) ctx.notify("Finish pairing to view the transfer.", { panel: "transfer", label: "View transfer", offer });
  });
  const stopNotice = ipc.listen(ipc.EVENTS.notice, (ev) => {
    if (typeof ev === "object" && ev?.code === "identify") return;
    if (ev?.code === "shortcut_restored") return navigation.shortcutRestored();
    const msg = typeof ev === "string" ? ev : ev?.message;
    if (!msg) return;
    if (ev?.code === "edge_send") return ctx.notify(msg, { panel: "transfer", label: "Open Sharing" });
    if (ev?.code === "shortcut_failed") return navigation.shortcutFailed(msg);
    if (ev?.code === "listen_gagal" && mounted.settings) {
      mounted.settings.listenFailed(msg);
      if (sections.settings.hidden && listenerMismatch(state.get())) {
        listenNotice = ctx.notify(msg, { panel: "settings", network: true, label: "Open Settings" });
      }
      return;
    }
    if (typeof ev === "object" && ev?.code === "capture_berhenti") ctx.notify(msg, { panel: "onboarding" });
    else ctx.notify(msg);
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
      clearTimeout(noticeTimer);
      noticeTimer = null;
      retryState?.removeEventListener("click", connectState);
      feedback.stop();
      navigation.stop();
      requests.stop();
      stopState();
      state.reset();
      stopDrop();
      stopPairing();
      stopNotice();
      stopOpenTransfers();
      for (const p of Object.values(mounted)) p.unmount();
    },
  };
}

if (globalThis.document?.querySelector?.("[data-panel]")) {
  start().catch((e) => console.error(e)); // eslint-disable-line no-console
}
